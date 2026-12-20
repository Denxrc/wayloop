//! Screen capture implementation via the `zwlr-screencopy-v1` protocol.

use crate::error::{CaptureError, CaptureResult};
use crate::pixel::{self, OutputTransform, ShmPixelFormat};
use crate::{CaptureBackend, CapturedFrame, CapturedOutput};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::os::fd::AsFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use tracing::{debug, warn};

static SHM_FILE_COUNTER: AtomicU64 = AtomicU64::new(1);
use wayland_client::globals::GlobalListContents;
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_output::{self, WlOutput};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_shm::{self, Format as WlFormat, WlShm};
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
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
        let (mut event_queue, mut state) = init_capture_session()?;
        let qh = event_queue.handle();

        let Some(first) = state.outputs.first().cloned() else {
            return Err(CaptureError::NoOutputsFound);
        };
        let label = first
            .name
            .clone()
            .unwrap_or_else(|| format!("output-{}", first.global_name));

        capture_single_output(
            &mut event_queue,
            &qh,
            &mut state,
            &first.wl_output,
            &label,
            first.transform,
        )
    }

    fn capture_all_outputs(&self) -> CaptureResult<Vec<CapturedOutput>> {
        let (mut event_queue, mut state) = init_capture_session()?;
        let qh = event_queue.handle();

        let outputs = state.outputs.clone();
        if outputs.is_empty() {
            return Err(CaptureError::NoOutputsFound);
        }

        let mut captured = Vec::with_capacity(outputs.len());
        for meta in outputs {
            let label = meta
                .name
                .clone()
                .unwrap_or_else(|| format!("output-{}", meta.global_name));
            let frame = capture_single_output(
                &mut event_queue,
                &qh,
                &mut state,
                &meta.wl_output,
                &label,
                meta.transform,
            )?;

            let logical_size = meta.logical_size();
            captured.push(CapturedOutput {
                output_name: meta.name,
                global_name: meta.global_name,
                logical_position: meta.logical_position,
                logical_size,
                scale_factor: meta.scale_factor.max(1),
                transform: meta.transform,
                frame,
            });
        }

        Ok(captured)
    }
}

fn init_capture_session() -> CaptureResult<(EventQueue<AppState>, AppState)> {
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

    let screencopy_manager: ZwlrScreencopyManagerV1 = globals
        .bind(&qh, 1..=3, ())
        .map_err(|_| CaptureError::UnsupportedProtocol)?;

    let shm: WlShm = globals
        .bind(&qh, 1..=1, ())
        .map_err(|err| CaptureError::WaylandProtocol(format!("wl_shm is unavailable: {}", err)))?;

    let mut outputs = Vec::new();
    let mut output_index_by_global = HashMap::new();
    for global in globals.contents().clone_list() {
        if global.interface == WlOutput::interface().name {
            let wl_output: WlOutput =
                globals
                    .registry()
                    .bind(global.name, global.version.min(4), &qh, global.name);
            let idx = outputs.len();
            output_index_by_global.insert(global.name, idx);
            outputs.push(OutputMeta::new(global.name, wl_output));
        }
    }

    if outputs.is_empty() {
        return Err(CaptureError::NoOutputsFound);
    }

    let mut state = AppState {
        shm,
        screencopy_manager,
        outputs,
        output_index_by_global,
        frame_state: FrameCaptureState::default(),
    };

    // Roundtrip once so wl_output metadata (Name, Geometry/Transform, Mode, Scale) arrives.
    event_queue.roundtrip(&mut state).map_err(|err| {
        CaptureError::WaylandProtocol(format!(
            "Failed to collect wl_output metadata during roundtrip: {}",
            err
        ))
    })?;

    Ok((event_queue, state))
}

fn capture_single_output(
    event_queue: &mut EventQueue<AppState>,
    qh: &QueueHandle<AppState>,
    state: &mut AppState,
    target_output: &WlOutput,
    output_label: &str,
    transform: OutputTransform,
) -> CaptureResult<CapturedFrame> {
    state.frame_state = FrameCaptureState::default();

    // Capture frame with overlay_cursor = 0 (no cursor overlay)
    debug!(
        output = output_label,
        transform = ?transform,
        "Invoking capture_output (overlay_cursor = false)..."
    );
    let frame = state
        .screencopy_manager
        .capture_output(0, target_output, qh, ());
    let waits_for_buffer_done = frame.version() >= 3;

    // Event loop until buffer negotiation completes (BufferDone on v3, first Buffer on v1/v2)
    while !state
        .frame_state
        .is_buffer_negotiation_complete(waits_for_buffer_done)
    {
        event_queue.blocking_dispatch(state).map_err(|err| {
            CaptureError::WaylandProtocol(format!(
                "Dispatch error while waiting for frame buffer metadata: {}",
                err
            ))
        })?;
    }

    if state.frame_state.failed {
        frame.destroy();
        return Err(CaptureError::CaptureFailed {
            output: output_label.to_string(),
            reason: "Compositor rejected capture_output request".to_string(),
        });
    }

    let (format, width, height, stride) = state.frame_state.resolve_buffer()?;

    debug!(
        output = output_label,
        format = ?format,
        width, height, stride,
        "Received screencopy buffer parameters"
    );

    let (buffer_size, pool_size_i32, width_i32, height_i32, stride_i32) =
        validate_shm_params(width, height, stride)?;

    let shm_file = create_shm_file(buffer_size)?;
    let pool = state
        .shm
        .create_pool(shm_file.as_fd(), pool_size_i32, qh, ());
    let buffer = pool.create_buffer(0, width_i32, height_i32, stride_i32, format, qh, ());

    state.frame_state.shm_file = Some(shm_file);
    frame.copy(&buffer);

    while !state.frame_state.ready && !state.frame_state.failed {
        event_queue.blocking_dispatch(state).map_err(|err| {
            CaptureError::WaylandProtocol(format!(
                "Dispatch error while waiting for frame ready event: {}",
                err
            ))
        })?;
    }

    if state.frame_state.failed {
        buffer.destroy();
        pool.destroy();
        frame.destroy();
        return Err(CaptureError::CaptureFailed {
            output: output_label.to_string(),
            reason: "Failed to copy screencopy frame content".to_string(),
        });
    }

    let mut file = state
        .frame_state
        .shm_file
        .take()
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

    buffer.destroy();
    pool.destroy();
    frame.destroy();

    let pixel_format = ShmPixelFormat::try_from(format)?;
    let normalized = pixel::normalize_to_rgba8(
        &raw_bytes,
        width,
        height,
        stride,
        pixel_format,
        state.frame_state.y_invert,
    )?;

    let (upright_rgba, upright_w, upright_h) =
        pixel::apply_output_transform(&normalized, width, height, transform)?;

    debug!(
        output = output_label,
        width = upright_w,
        height = upright_h,
        "Screen frame captured, normalized, and oriented successfully"
    );
    Ok(CapturedFrame::new(upright_rgba, upright_w, upright_h))
}

#[derive(Debug, Clone)]
struct OutputMeta {
    global_name: u32,
    wl_output: WlOutput,
    name: Option<String>,
    logical_position: (i32, i32),
    mode_size: Option<(i32, i32)>,
    scale_factor: i32,
    transform: OutputTransform,
}

impl OutputMeta {
    fn new(global_name: u32, wl_output: WlOutput) -> Self {
        Self {
            global_name,
            wl_output,
            name: None,
            logical_position: (0, 0),
            mode_size: None,
            scale_factor: 1,
            transform: OutputTransform::Normal,
        }
    }

    fn logical_size(&self) -> Option<(i32, i32)> {
        let (mode_w, mode_h) = self.mode_size?;
        let (rot_w, rot_h) = match self.transform {
            OutputTransform::Rotate90
            | OutputTransform::Rotate270
            | OutputTransform::Flipped90
            | OutputTransform::Flipped270 => (mode_h, mode_w),
            OutputTransform::Normal
            | OutputTransform::Rotate180
            | OutputTransform::Flipped
            | OutputTransform::Flipped180 => (mode_w, mode_h),
        };
        let scale = self.scale_factor.max(1);
        Some((rot_w / scale, rot_h / scale))
    }
}

/// Application state for handling Wayland events.
struct AppState {
    shm: WlShm,
    screencopy_manager: ZwlrScreencopyManagerV1,
    outputs: Vec<OutputMeta>,
    output_index_by_global: HashMap<u32, usize>,
    frame_state: FrameCaptureState,
}

#[derive(Default)]
struct FrameCaptureState {
    supported_buffer: Option<(WlFormat, u32, u32, u32)>,
    last_unsupported_format: Option<String>,
    saw_buffer: bool,
    buffer_done: bool,
    y_invert: bool,
    ready: bool,
    failed: bool,
    shm_file: Option<File>,
}

impl FrameCaptureState {
    fn on_buffer(
        &mut self,
        format: wayland_client::WEnum<WlFormat>,
        width: u32,
        height: u32,
        stride: u32,
    ) {
        self.saw_buffer = true;
        match format {
            wayland_client::WEnum::Value(wl_format) => {
                if ShmPixelFormat::try_from(wl_format).is_ok() {
                    if self.supported_buffer.is_none() {
                        self.supported_buffer = Some((wl_format, width, height, stride));
                    }
                } else {
                    self.last_unsupported_format = Some(format!("{:?}", wl_format));
                }
            }
            wayland_client::WEnum::Unknown(raw) => {
                self.last_unsupported_format = Some(format!("unknown(0x{:08x})", raw));
            }
        }
    }

    fn is_buffer_negotiation_complete(&self, waits_for_buffer_done: bool) -> bool {
        self.failed
            || if waits_for_buffer_done {
                self.buffer_done
            } else {
                self.saw_buffer
            }
    }

    fn resolve_buffer(&self) -> CaptureResult<(WlFormat, u32, u32, u32)> {
        if let Some(info) = self.supported_buffer {
            return Ok(info);
        }
        if let Some(ref fmt) = self.last_unsupported_format {
            return Err(CaptureError::UnsupportedFormat(fmt.clone()));
        }
        Err(CaptureError::WaylandProtocol(
            "Compositor did not provide screencopy buffer format".to_string(),
        ))
    }
}

fn validate_shm_params(
    width: u32,
    height: u32,
    stride: u32,
) -> CaptureResult<(u64, i32, i32, i32, i32)> {
    if width == 0 || height == 0 || stride == 0 {
        return Err(CaptureError::WaylandProtocol(
            "Screencopy buffer dimensions and stride must be non-zero".to_string(),
        ));
    }

    let buffer_size = (stride as u64).checked_mul(height as u64).ok_or_else(|| {
        CaptureError::WaylandProtocol("Screencopy buffer size overflow".to_string())
    })?;

    let pool_size_i32 = i32::try_from(buffer_size).map_err(|_| {
        CaptureError::WaylandProtocol(format!(
            "Screencopy buffer size ({}) exceeds wl_shm_pool i32 limit",
            buffer_size
        ))
    })?;
    let width_i32 = i32::try_from(width).map_err(|_| {
        CaptureError::WaylandProtocol(format!("Screencopy width ({}) exceeds i32 limit", width))
    })?;
    let height_i32 = i32::try_from(height).map_err(|_| {
        CaptureError::WaylandProtocol(format!("Screencopy height ({}) exceeds i32 limit", height))
    })?;
    let stride_i32 = i32::try_from(stride).map_err(|_| {
        CaptureError::WaylandProtocol(format!("Screencopy stride ({}) exceeds i32 limit", stride))
    })?;

    Ok((
        buffer_size,
        pool_size_i32,
        width_i32,
        height_i32,
        stride_i32,
    ))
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

impl Dispatch<WlOutput, u32> for AppState {
    fn event(
        state: &mut Self,
        _proxy: &WlOutput,
        event: wl_output::Event,
        global_name: &u32,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let Some(&idx) = state.output_index_by_global.get(global_name) else {
            return;
        };
        let Some(meta) = state.outputs.get_mut(idx) else {
            return;
        };

        match event {
            wl_output::Event::Geometry {
                x, y, transform, ..
            } => {
                meta.logical_position = (x, y);
                if let WEnum::Value(t) = transform {
                    meta.transform = OutputTransform::from(t);
                }
            }
            wl_output::Event::Mode {
                flags,
                width,
                height,
                ..
            } => {
                if let WEnum::Value(mode_flags) = flags
                    && mode_flags.contains(wl_output::Mode::Current)
                {
                    meta.mode_size = Some((width, height));
                }
            }
            wl_output::Event::Scale { factor } => {
                meta.scale_factor = factor.max(1);
            }
            wl_output::Event::Name { name } => {
                meta.name = Some(name);
            }
            _ => {}
        }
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
                format,
                width,
                height,
                stride,
            } => {
                state.frame_state.on_buffer(format, width, height, stride);
            }
            zwlr_screencopy_frame_v1::Event::BufferDone => {
                state.frame_state.buffer_done = true;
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
            warn!(error = %err, "memfd_create failed, falling back to exclusive temp file");
            let base_dir = {
                let dev_shm = PathBuf::from("/dev/shm");
                if dev_shm.is_dir() {
                    dev_shm
                } else {
                    std::env::temp_dir()
                }
            };

            let mut opened = None;
            for _ in 0..64 {
                let counter = SHM_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
                let temp_path = base_dir.join(format!(
                    ".wayloop_shm_{}_{}.tmp",
                    std::process::id(),
                    counter
                ));
                match OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&temp_path)
                {
                    Ok(f) => {
                        // Unlink immediately so file is anonymous and reclaimed on close
                        let _ = std::fs::remove_file(&temp_path);
                        opened = Some(f);
                        break;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => {
                        return Err(CaptureError::Io {
                            context: format!("creating temporary shm file {:?}", temp_path),
                            source: e,
                        });
                    }
                }
            }

            opened.ok_or_else(|| {
                CaptureError::WaylandProtocol(
                    "Exhausted attempts to create unique temporary shm file".to_string(),
                )
            })?
        }
    };

    file.set_len(size).map_err(|err| CaptureError::Io {
        context: format!("setting shm file size to {} bytes", size),
        source: err,
    })?;

    Ok(file)
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;
    use wayland_client::WEnum;

    #[test]
    fn test_v3_buffer_negotiation_picks_supported_format_before_buffer_done() {
        let mut state = FrameCaptureState::default();

        // First buffer advertised is unsupported HDR format (10-bit)
        state.on_buffer(WEnum::Value(WlFormat::Xbgr2101010), 1920, 1080, 7680);
        assert!(!state.is_buffer_negotiation_complete(true));

        // Second buffer is supported Xrgb8888
        state.on_buffer(WEnum::Value(WlFormat::Xrgb8888), 1920, 1080, 7680);
        assert!(!state.is_buffer_negotiation_complete(true));

        state.buffer_done = true;
        assert!(state.is_buffer_negotiation_complete(true));

        let resolved = state.resolve_buffer().expect("supported buffer selected");
        assert_eq!(resolved, (WlFormat::Xrgb8888, 1920, 1080, 7680));
    }

    #[test]
    fn test_unknown_format_does_not_hang_v2_or_v3() {
        // v2: completes immediately on saw_buffer and reports UnsupportedFormat
        let mut v2 = FrameCaptureState::default();
        v2.on_buffer(WEnum::Unknown(0x3033_4258), 1920, 1080, 7680);
        assert!(v2.is_buffer_negotiation_complete(false));
        assert!(matches!(
            v2.resolve_buffer(),
            Err(CaptureError::UnsupportedFormat(_))
        ));

        // v3: waits for buffer_done, then reports UnsupportedFormat
        let mut v3 = FrameCaptureState::default();
        v3.on_buffer(WEnum::Unknown(0x3033_4258), 1920, 1080, 7680);
        assert!(!v3.is_buffer_negotiation_complete(true));
        v3.buffer_done = true;
        assert!(v3.is_buffer_negotiation_complete(true));
        assert!(matches!(
            v3.resolve_buffer(),
            Err(CaptureError::UnsupportedFormat(_))
        ));
    }

    #[test]
    fn test_validate_shm_params_rejects_zero_and_i32_overflow() {
        assert!(matches!(
            validate_shm_params(0, 1080, 4),
            Err(CaptureError::WaylandProtocol(_))
        ));
        assert!(matches!(
            validate_shm_params(1920, 0, 7680),
            Err(CaptureError::WaylandProtocol(_))
        ));
        assert!(matches!(
            validate_shm_params(1920, 1080, 0),
            Err(CaptureError::WaylandProtocol(_))
        ));
        assert!(matches!(
            validate_shm_params(100_000, 100_000, 400_000),
            Err(CaptureError::WaylandProtocol(_))
        ));

        let valid = validate_shm_params(1920, 1080, 7680).expect("1080p params must be valid");
        assert_eq!(valid, (1920 * 1080 * 4, 1920 * 1080 * 4, 1920, 1080, 7680));
    }
}
