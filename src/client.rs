//! Клиентский транспорт IPC для командной строки Wayloop.

use anyhow::{Context, Result};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::time::timeout;
use wayloop_core::{FRAME_HEADER_LEN, IpcMessage, IpcResponse, decode_ipc_frame, encode_ipc_frame};

/// Таймаут на подключение и обмен сообщениями с сокетом демона.
const SOCKET_TIMEOUT: Duration = Duration::from_secs(3);

/// Отправляет IPC-сообщение демону и ожидает ответ.
pub async fn send_ipc_request(
    sock_path: &Path,
    message: &IpcMessage,
    max_payload_bytes: u32,
) -> Result<IpcResponse> {
    let connect_future = UnixStream::connect(sock_path);
    let mut stream = timeout(SOCKET_TIMEOUT, connect_future)
        .await
        .context("Таймаут подключения к сокету демона")?
        .with_context(|| {
            format!(
                "Не удалось подключиться к сокету демона {:?} (возможно, демон не запущен)",
                sock_path
            )
        })?;

    let frame = encode_ipc_frame(message).context("Сбой сериализации кадра IPC сообщения")?;

    timeout(SOCKET_TIMEOUT, stream.write_all(&frame))
        .await
        .context("Таймаут отправки данных демону")?
        .context("Сбой записи кадра в сокет демона")?;

    let mut header = [0u8; FRAME_HEADER_LEN];
    timeout(SOCKET_TIMEOUT, stream.read_exact(&mut header))
        .await
        .context("Таймаут ожидания ответа от демона")?
        .context("Сбой чтения заголовка кадра ответа")?;

    let payload_len = u32::from_be_bytes(header);
    if payload_len > max_payload_bytes {
        anyhow::bail!(
            "Размер ответа демона ({} байт) превышает допустимый лимит ({} байт)",
            payload_len,
            max_payload_bytes
        );
    }

    let mut payload = vec![0u8; payload_len as usize];
    timeout(SOCKET_TIMEOUT, stream.read_exact(&mut payload))
        .await
        .context("Таймаут чтения тела ответа от демона")?
        .context("Сбой чтения тела кадра ответа от демона")?;

    let mut full_frame = Vec::with_capacity(FRAME_HEADER_LEN + payload.len());
    full_frame.extend_from_slice(&header);
    full_frame.extend_from_slice(&payload);

    let response: IpcResponse = decode_ipc_frame(&full_frame, max_payload_bytes)
        .context("Сбой десериализации ответа демона")?;

    Ok(response)
}
