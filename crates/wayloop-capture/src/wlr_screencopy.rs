//! Реализация захвата экрана через протокол `zwlr-screencopy-v1`.

use crate::error::{CaptureError, CaptureResult};
use crate::pixel::{self, ShmPixelFormat};
use crate::{CaptureBackend, CapturedFrame};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::os::fd::AsFd;
use std::os::unix::fs::OpenOptionsExt;
use tracing::{debug, info, warn};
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

/// Бэкенд захвата экрана на базе протокола `zwlr-screencopy-v1`.
#[derive(Debug, Default)]
pub struct WlrScreencopyBackend;

impl WlrScreencopyBackend {
    /// Создает новый экземпляр бэкенда.
    pub fn new() -> Self {
        Self
    }
}

impl CaptureBackend for WlrScreencopyBackend {
    fn name(&self) -> &'static str {
        "zwlr-screencopy-v1"
    }

    fn capture_screen(&self) -> CaptureResult<CapturedFrame> {
        info!("Подключение к Wayland дисплею для захвата экрана...");
        let conn = Connection::connect_to_env().map_err(|err| {
            CaptureError::Connection(format!(
                "Не удалось подключиться к Wayland дисплею: {}",
                err
            ))
        })?;

        let (globals, mut event_queue) =
            wayland_client::globals::registry_queue_init::<AppState>(&conn).map_err(|err| {
                CaptureError::Connection(format!("Ошибка инициализации реестра Wayland: {}", err))
            })?;

        let qh = event_queue.handle();

        // Проверяем наличие протокола screencopy
        let screencopy_manager: ZwlrScreencopyManagerV1 = globals
            .bind(&qh, 1..=3, ())
            .map_err(|_| CaptureError::UnsupportedProtocol)?;

        // Проверяем наличие shm
        let shm: WlShm = globals
            .bind(&qh, 1..=1, ())
            .map_err(|err| CaptureError::WaylandProtocol(format!("wl_shm недоступен: {}", err)))?;

        // Получаем доступные мониторы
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

        // Выбираем первый доступный активный монитор
        let target_output = &outputs[0];

        let mut state = AppState {
            shm,
            screencopy_manager,
            frame_state: FrameCaptureState::default(),
        };

        // Запрашиваем захват кадра с overlay_cursor = 0 (без наложения курсора)
        debug!("Запуск capture_output (overlay_cursor = false)...");
        let frame = state
            .screencopy_manager
            .capture_output(0, target_output, &qh, ());

        // Крутим цикл событий до получения метаданных буфера (Event::Buffer)
        while state.frame_state.buffer_info.is_none() && !state.frame_state.failed {
            event_queue.blocking_dispatch(&mut state).map_err(|err| {
                CaptureError::WaylandProtocol(format!(
                    "Ошибка dispatch при ожидании метаданных кадра: {}",
                    err
                ))
            })?;
        }

        if state.frame_state.failed {
            return Err(CaptureError::CaptureFailed {
                output: "primary".to_string(),
                reason: "Композитор отклонил запрос capture_output".to_string(),
            });
        }

        let (format, width, height, stride) = match state.frame_state.buffer_info {
            Some(info) => info,
            None => {
                return Err(CaptureError::WaylandProtocol(
                    "Композитор не передал формат буфера screencopy".to_string(),
                ));
            }
        };

        debug!(
            format = ?format,
            width, height, stride,
            "Получены параметры буфера screencopy"
        );

        // Создаем анонимный файл разделяемой памяти memfd
        let buffer_size = (stride as u64) * (height as u64);
        let shm_file = create_shm_file(buffer_size)?;

        // Создаем wl_shm_pool и wl_buffer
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

        // Передаем буфер композитору для копирования кадра
        frame.copy(&buffer);

        // Крутим цикл событий до готовности кадра (Event::Ready)
        while !state.frame_state.ready && !state.frame_state.failed {
            event_queue.blocking_dispatch(&mut state).map_err(|err| {
                CaptureError::WaylandProtocol(format!(
                    "Ошибка dispatch при ожидании готовности кадра: {}",
                    err
                ))
            })?;
        }

        if state.frame_state.failed {
            return Err(CaptureError::CaptureFailed {
                output: "primary".to_string(),
                reason: "Сбой копирования содержимого кадра screencopy".to_string(),
            });
        }

        // Читаем сырые байты из разделяемой памяти
        let mut file = state.frame_state.shm_file.ok_or_else(|| {
            CaptureError::WaylandProtocol("Потерян дескриптор файла shm".to_string())
        })?;

        file.seek(SeekFrom::Start(0))
            .map_err(|err| CaptureError::Io {
                context: "seek к началу shm файла кадра".to_string(),
                source: err,
            })?;

        let mut raw_bytes = vec![0u8; buffer_size as usize];
        file.read_exact(&mut raw_bytes)
            .map_err(|err| CaptureError::Io {
                context: "чтение данных shm буфера кадра".to_string(),
                source: err,
            })?;

        // Освобождаем Wayland ресурсы буфера
        buffer.destroy();
        pool.destroy();
        frame.destroy();

        // Нормализуем пиксели в RGBA8
        let pixel_format = ShmPixelFormat::try_from(format)?;
        let rgba = pixel::normalize_to_rgba8(
            &raw_bytes,
            width,
            height,
            stride,
            pixel_format,
            state.frame_state.y_invert,
        )?;

        info!(width, height, "Кадр экрана успешно захвачен и нормализован");
        Ok(CapturedFrame::new(rgba, width, height))
    }
}

/// Состояние для обработки событий Wayland.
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

// Реализация Dispatch для WlRegistry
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

/// Создает анонимный файл разделяемой памяти memfd или временный файл в /dev/shm.
fn create_shm_file(size: u64) -> CaptureResult<File> {
    // 1. Пробуем memfd_create
    let memfd_res = rustix::fs::memfd_create(
        "wayloop-screencopy",
        rustix::fs::MemfdFlags::CLOEXEC | rustix::fs::MemfdFlags::ALLOW_SEALING,
    );

    let file = match memfd_res {
        Ok(fd) => File::from(fd),
        Err(err) => {
            warn!(error = %err, "memfd_create не сработал, откат к файлу в /dev/shm");
            let temp_path =
                std::env::temp_dir().join(format!(".wayloop_shm_{}.tmp", std::process::id()));
            OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&temp_path)
                .map_err(|e| CaptureError::Io {
                    context: format!("создание временного файла shm {:?}", temp_path),
                    source: e,
                })?
        }
    };

    file.set_len(size).map_err(|err| CaptureError::Io {
        context: format!("установка размера файла shm {} байт", size),
        source: err,
    })?;

    Ok(file)
}
