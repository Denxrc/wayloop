//! Screen capture implementation via the `zwlr-screencopy-v1` protocol.

use crate::error::{CaptureError, CaptureResult};
use crate::pixel::{self, ShmPixelFormat};
use crate::{CaptureBackend, CapturedFrame};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::os::fd::AsFd;
use std::os::unix::fs::OpenOptionsExt;
use tracing::{debug, warn};
use wayland_client::globals::GlobalListContents;
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_shm::{self, Format as WlFormat, WlShm};
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_frame_v1::{
    self, Flags, ZwlrScreencopyFrameV1,
};
use wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1;

/// Screen capture backend based on the `zwlr-screencopy-v1` protocol.
#[derive(Debug, Default)]
pub struct WlrScreencopyBackend;

impl WlrScreencopyBackend {
    /// Creates a new screencopy backend instance.
    pub fn new() -> Self {
        Self
    }
}

impl CaptureBackend for WlrScreencopyBackend {
    fn name(&self) -> &'static str {
        "zwlr-screencopy-v1"
    }

    fn capture_screen(&self) -> CaptureResult<CapturedFrame> {
        debug!("Connecting to Wayland display for screen capture...");
        let conn = Connection::connect_to_env().map_err(|err| {
            CaptureError::Connection(format!("Failed to connect to Wayland display: {}", err))
        })?;

        let (globals, mut event_queue) =
            wayland_client::globals::registry_queue_init::<AppState>(&conn).map_err(|err| {
                CaptureError::Connection(format!(
                    "Wayland registry queue initialization failed: {}",
                    err
                ))
            })?;

        let qh = event_queue.handle();

        // Bind zwlr_screencopy_manager_v1
        let screencopy_manager: ZwlrScreencopyManagerV1 = globals
            .bind(&qh, 1..=3, ())
            .map_err(|_| CaptureError::UnsupportedProtocol)?;

        // Bind wl_shm
        let shm: WlShm = globals.bind(&qh, 1..=1, ()).map_err(|err| {
            CaptureError::WaylandProtocol(format!("wl_shm is unavailable: {}", err))
        })?;

        // Discover active outputs
        let mut outputs = Vec::new();
        for global in globals.contents().clone_list() {
            if global.interface == WlOutput::interface().name {
                let output: WlOutput =
                    globals
                        .registry()
                        .bind(global.name, global.version.min(4), &qh, ());
                outputs.push(output);
            }
        }

        if outputs.is_empty() {
            return Err(CaptureError::NoOutputsFound);
        }

        // Target primary active output
        let target_output = &outputs[0];

        let mut state = AppState {
            shm,
            screencopy_manager,
            frame_state: FrameCaptureState::default(),
        };

        // Capture frame with overlay_cursor = 0 (no cursor overlay)
        debug!("Invoking capture_output (overlay_cursor = false)...");
        let frame = state
            .screencopy_manager
            .capture_output(0, target_output, &qh, ());

        // Event loop until frame buffer metadata is received (Event::Buffer)
        while state.frame_state.buffer_info.is_none() && !state.frame_state.failed {
            event_queue.blocking_dispatch(&mut state).map_err(|err| {
                CaptureError::WaylandProtocol(format!(
                    "Dispatch error while waiting for frame buffer metadata: {}",
                    err
                ))
            })?;
        }

        if state.frame_state.failed {
            return Err(CaptureError::CaptureFailed {
                output: "primary".to_string(),
                reason: "Compositor rejected capture_output request".to_string(),
            });
        }

        let (format, width, height, stride) = match state.frame_state.buffer_info {
            Some(info) => info,
            None => {
                return Err(CaptureError::WaylandProtocol(
                    "Compositor did not provide screencopy buffer format".to_string(),
                ));
            }
        };

        debug!(
            format = ?format,
            width, height, stride,
            "Received screencopy buffer parameters"
        );

        // Allocate shared memory file
        let buffer_size = (stride as u64) * (height as u64);
        let shm_file = create_shm_file(buffer_size)?;

        // Create wl_shm_pool and wl_buffer
        let pool = state
            .shm
            .create_pool(shm_file.as_fd(), buffer_size as i32, &qh, ());
        let buffer = pool.create_buffer(
            0,
            width as i32,
            height as i32,
            stride as i32,
            format,
            &qh,
            (),
        );

        state.frame_state.shm_file = Some(shm_file);

        // Copy screencopy frame content into shared memory buffer
        frame.copy(&buffer);

        // Event loop until frame content is ready (Event::Ready)
        while !state.frame_state.ready && !state.frame_state.failed {
            event_queue.blocking_dispatch(&mut state).map_err(|err| {
                CaptureError::WaylandProtocol(format!(
                    "Dispatch error while waiting for frame ready event: {}",
                    err
                ))
            })?;
        }

        if state.frame_state.failed {
            return Err(CaptureError::CaptureFailed {
                output: "primary".to_string(),
                reason: "Failed to copy screencopy frame content".to_string(),
            });
        }

        // Read raw bytes from shared memory
        let mut file = state
            .frame_state
            .shm_file
            .ok_or_else(|| CaptureError::WaylandProtocol("Lost shm file descriptor".to_string()))?;

        file.seek(SeekFrom::Start(0))
            .map_err(|err| CaptureError::Io {
                context: "Seeking to start of shm frame file".to_string(),
                source: err,
            })?;

        let mut raw_bytes = vec![0u8; buffer_size as usize];
        file.read_exact(&mut raw_bytes)
            .map_err(|err| CaptureError::Io {
                context: "Reading shm frame buffer data".to_string(),
                source: err,
            })?;

        // Destroy Wayland buffer resources
        buffer.destroy();
        pool.destroy();
        frame.destroy();

        // Normalize raw buffer into RGBA8
        let pixel_format = ShmPixelFormat::try_from(format)?;
        let rgba = pixel::normalize_to_rgba8(
            &raw_bytes,
            width,
            height,
            stride,
            pixel_format,
            state.frame_state.y_invert,
        )?;

        debug!(
            width,
            height, "Screen frame captured and normalized successfully"
        );
        Ok(CapturedFrame::new(rgba, width, height))
    }
}

/// Application state for handling Wayland events.
struct AppState {
    shm: WlShm,
    screencopy_manager: ZwlrScreencopyManagerV1,
    frame_state: FrameCaptureState,
}

#[derive(Default)]
struct FrameCaptureState {
    buffer_info: Option<(WlFormat, u32, u32, u32)>,
    y_invert: bool,
    ready: bool,
    failed: bool,
    shm_file: Option<File>,
}

// Dispatch implementation for WlRegistry
impl Dispatch<WlRegistry, GlobalListContents> for AppState {
    fn event(
        _state: &mut Self,
        _registry: &WlRegistry,
        _event: wl_registry::Event,
        _data: &GlobalListContents,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlShm, ()> for AppState {
    fn event(
        _state: &mut Self,
        _proxy: &WlShm,
        _event: wl_shm::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlOutput, ()> for AppState {
    fn event(
        _state: &mut Self,
        _proxy: &WlOutput,
        _event: wayland_client::protocol::wl_output::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for AppState {
    fn event(
        _state: &mut Self,
        _proxy: &ZwlrScreencopyManagerV1,
        _event: wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_manager_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, ()> for AppState {
    fn event(
        state: &mut Self,
        _proxy: &ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_screencopy_frame_v1::Event::Buffer {
                format: wayland_client::WEnum::Value(wl_format),
                width,
                height,
                stride,
            } => {
                state.frame_state.buffer_info = Some((wl_format, width, height, stride));
            }
            zwlr_screencopy_frame_v1::Event::Flags {
                flags: wayland_client::WEnum::Value(flag_val),
            } => {
                state.frame_state.y_invert = flag_val.contains(Flags::YInvert);
            }
            zwlr_screencopy_frame_v1::Event::Ready { .. } => {
                state.frame_state.ready = true;
            }
            zwlr_screencopy_frame_v1::Event::Failed => {
                state.frame_state.failed = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<WlShmPool, ()> for AppState {
    fn event(
        _state: &mut Self,
        _proxy: &WlShmPool,
        _event: wayland_client::protocol::wl_shm_pool::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlBuffer, ()> for AppState {
    fn event(
        _state: &mut Self,
        _proxy: &WlBuffer,
        _event: wayland_client::protocol::wl_buffer::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

/// Creates an anonymous shared memory memfd file or unlinked temp file in /dev/shm.
fn create_shm_file(size: u64) -> CaptureResult<File> {
    // 1. Prefer anonymous memfd_create
    let memfd_res = rustix::fs::memfd_create(
        "wayloop-screencopy",
        rustix::fs::MemfdFlags::CLOEXEC | rustix::fs::MemfdFlags::ALLOW_SEALING,
    );

    let file = match memfd_res {
        Ok(fd) => File::from(fd),
        Err(err) => {
            warn!(error = %err, "memfd_create failed, falling back to temp file in /dev/shm");
            let temp_path =
                std::env::temp_dir().join(format!(".wayloop_shm_{}.tmp", std::process::id()));
            let f = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&temp_path)
                .map_err(|e| CaptureError::Io {
                    context: format!("creating temporary shm file {:?}", temp_path),
                    source: e,
                })?;
            // Unlink immediately so file is completely anonymous and deleted on close
            let _ = std::fs::remove_file(&temp_path);
            f
        }
    };

    file.set_len(size).map_err(|err| CaptureError::Io {
        context: format!("setting shm file size to {} bytes", size),
        source: err,
    })?;

    Ok(file)
}
