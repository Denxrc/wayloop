//! Протокол IPC для взаимодействия CLI, демона и оверлея поверх Unix-сокета.

use crate::config::{CaptureAction, CaptureMode};
use crate::error::{CoreError, CoreResult};
use serde::{Deserialize, Serialize};

use std::path::PathBuf;

/// Стандартный лимит размера полезной нагрузки IPC (50 МБ).
pub const DEFAULT_MAX_IPC_PAYLOAD_BYTES: u32 = 50 * 1024 * 1024;

/// Длина заголовка кадра IPC (4 байта u32 big-endian).
pub const FRAME_HEADER_LEN: usize = 4;

/// Возвращает путь к изолированной директории выполнения (runtime directory).
/// Приоритет: $XDG_RUNTIME_DIR -> /run/user/<UID> -> /tmp/wayloop-<UID>.
pub fn get_runtime_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            let path = PathBuf::from(trimmed);
            if path.exists() {
                return path;
            }
        }
    }

    let uid = rustix::process::getuid().as_raw();
    let run_user = PathBuf::from(format!("/run/user/{}", uid));
    if run_user.exists() {
        return run_user;
    }

    let fallback = std::env::temp_dir().join(format!("wayloop-{}", uid));
    let _ = std::fs::create_dir_all(&fallback);
    fallback
}

/// Стандартный путь к файлу блокировки демона `wayloop.lock`.
pub fn default_lock_path() -> PathBuf {
    get_runtime_dir().join("wayloop.lock")
}

/// Стандартный путь к Unix-сокету IPC демона `wayloop.sock`.
pub fn default_socket_path() -> PathBuf {
    get_runtime_dir().join("wayloop.sock")
}

/// Сообщения, отправляемые клиентами (CLI или оверлеем) демону.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum IpcMessage {
    /// Запуск или переключение состояния оверлея захвата.
    TriggerCapture {
        /// Режим выделения (если переопределен в CLI).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<CaptureMode>,

        /// Целевое действие над вырезкой (если переопределено в CLI).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<CaptureAction>,

        /// Флаг показа верхней капсулы.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        show_toolbar: Option<bool>,
    },

    /// Передача метаданных вырезанного фрагмента от оверлея демону.
    /// Непосредственные байты PNG следуют в сокете сразу за этим сообщением.
    SubmitCrop {
        /// Выполняемое действие.
        action: CaptureAction,
        /// Ширина вырезки в пикселях.
        width: u32,
        /// Высота вырезки в пикселях.
        height: u32,
        /// Длина последующего бинарного блока PNG в байтах.
        byte_len: u32,
    },

    /// Запрос текущего состояния фонового демона.
    StatusRequest,

    /// Запрос на корректное завершение работы демона.
    StopRequest,
}

/// Ответы демона вызывающему клиенту.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status")]
pub enum IpcResponse {
    /// Успешное выполнение запроса со статусом.
    #[serde(rename = "ok")]
    Ok {
        /// Состояние операции (например, "overlay_started", "overlay_cancelled").
        state: String,
    },

    /// Детальный статус фонового демона.
    #[serde(rename = "status_info")]
    StatusInfo(DaemonStatus),

    /// Ошибка выполнения операции.
    #[serde(rename = "error")]
    Error {
        /// Описание ошибки.
        message: String,
    },
}

/// Детальная информация о состоянии процесса демона.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonStatus {
    /// Идентификатор процесса (PID).
    pub pid: u32,
    /// Активен ли в данный момент оверлей экрана.
    pub overlay_active: bool,
    /// Удерживает ли демон в данный момент изображение в буфере обмена.
    pub has_clipboard_data: bool,
    /// Время работы демона в секундах.
    pub uptime_secs: u64,
}

/// Кодирует сериализуемое сообщение в кадр IPC с 4-байтовым заголовком длины (big-endian).
pub fn encode_ipc_frame<T: Serialize>(payload: &T) -> CoreResult<Vec<u8>> {
    let json_bytes = serde_json::to_vec(payload).map_err(|err| {
        CoreError::Serialization(format!("сбой сериализации JSON кадра IPC: {}", err))
    })?;

    let len = json_bytes.len() as u32;
    let mut frame = Vec::with_capacity(FRAME_HEADER_LEN + json_bytes.len());
    frame.extend_from_slice(&len.to_be_bytes());
    frame.extend_from_slice(&json_bytes);

    Ok(frame)
}

/// Декодирует полезную нагрузку из кадра IPC с проверкой лимита памяти до аллокации.
pub fn decode_ipc_frame<T: for<'de> Deserialize<'de>>(
    data: &[u8],
    max_payload_bytes: u32,
) -> CoreResult<T> {
    if data.len() < FRAME_HEADER_LEN {
        return Err(CoreError::Ipc(format!(
            "Недостаточно данных для заголовка кадра (получено {} байт, ожидается {})",
            data.len(),
            FRAME_HEADER_LEN
        )));
    }

    let length_bytes: [u8; 4] = [data[0], data[1], data[2], data[3]];
    let payload_len = u32::from_be_bytes(length_bytes);

    if payload_len > max_payload_bytes {
        return Err(CoreError::PayloadTooLarge {
            size: payload_len as usize,
            limit: max_payload_bytes as usize,
        });
    }

    let total_len = FRAME_HEADER_LEN + payload_len as usize;
    if data.len() < total_len {
        return Err(CoreError::Ipc(format!(
            "Неполный кадр IPC: ожидалось {} байт, получено {}",
            total_len,
            data.len()
        )));
    }

    let payload_bytes = &data[FRAME_HEADER_LEN..total_len];
    serde_json::from_slice(payload_bytes).map_err(|err| {
        CoreError::Serialization(format!("сбой десериализации JSON кадра IPC: {}", err))
    })
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn test_ipc_trigger_encode_decode() {
        let msg = IpcMessage::TriggerCapture {
            mode: Some(CaptureMode::Lasso),
            action: Some(CaptureAction::Lens),
            show_toolbar: Some(false),
        };

        let encoded = encode_ipc_frame(&msg).expect("Успешное кодирование кадра");
        assert!(encoded.len() > FRAME_HEADER_LEN);

        let decoded: IpcMessage = decode_ipc_frame(&encoded, DEFAULT_MAX_IPC_PAYLOAD_BYTES)
            .expect("Успешное декодирование кадра");

        assert_eq!(msg, decoded);
    }

    #[test]
    fn test_ipc_submit_crop_encode_decode() {
        let msg = IpcMessage::SubmitCrop {
            action: CaptureAction::Save,
            width: 1920,
            height: 1080,
            byte_len: 2048500,
        };

        let encoded = encode_ipc_frame(&msg).expect("Кодирование SubmitCrop");
        let decoded: IpcMessage = decode_ipc_frame(&encoded, DEFAULT_MAX_IPC_PAYLOAD_BYTES)
            .expect("Декодирование SubmitCrop");

        assert_eq!(msg, decoded);
    }

    #[test]
    fn test_ipc_response_encode_decode() {
        let resp = IpcResponse::StatusInfo(DaemonStatus {
            pid: 12345,
            overlay_active: false,
            has_clipboard_data: true,
            uptime_secs: 3600,
        });

        let encoded = encode_ipc_frame(&resp).expect("Кодирование ответа");
        let decoded: IpcResponse = decode_ipc_frame(&encoded, DEFAULT_MAX_IPC_PAYLOAD_BYTES)
            .expect("Декодирование ответа");

        assert_eq!(resp, decoded);
    }

    #[test]
    fn test_ipc_payload_limit_enforced() {
        let msg = IpcMessage::StatusRequest;
        let encoded = encode_ipc_frame(&msg).expect("Кодирование");

        // Устанавливаем лимит меньше фактического размера кадра
        let small_limit = 5;
        let result: Result<IpcMessage, _> = decode_ipc_frame(&encoded, small_limit);

        match result {
            Err(CoreError::PayloadTooLarge { size, limit }) => {
                assert!(size > 5);
                assert_eq!(limit, 5);
            }
            _ => panic!("Ожидалась ошибка CoreError::PayloadTooLarge"),
        }
    }

    #[test]
    fn test_runtime_paths() {
        let dir = get_runtime_dir();
        assert!(dir.is_absolute());

        let lock = default_lock_path();
        assert_eq!(lock, dir.join("wayloop.lock"));

        let sock = default_socket_path();
        assert_eq!(sock, dir.join("wayloop.sock"));
    }
}
