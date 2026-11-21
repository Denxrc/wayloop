//! Фоновый демон Wayloop: эксклюзивная блокировка flock, сокет 0600 и проверка SO_PEERCRED.

use anyhow::{Context, Result};
use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;
use tracing::{debug, error, info, warn};
use wayloop_core::{
    Config, DaemonStatus, FRAME_HEADER_LEN, IpcMessage, IpcResponse, decode_ipc_frame,
    default_lock_path, default_socket_path, encode_ipc_frame,
};

/// Таймаут на чтение запроса от клиента IPC (секунды).
const CLIENT_READ_TIMEOUT: Duration = Duration::from_secs(5);

/// Запуск фонового процесса демона.
pub async fn run_daemon() -> Result<()> {
    let config = Config::load_or_default();
    let lock_path = default_lock_path();
    let sock_path = default_socket_path();

    run_daemon_with_paths(&config, &lock_path, &sock_path).await
}

/// Запуск демона с явным указанием путей к lock-файлу и Unix-сокету (для тестов и кастомизации).
pub async fn run_daemon_with_paths(
    config: &Config,
    lock_path: &Path,
    sock_path: &Path,
) -> Result<()> {
    info!(
        version = env!("CARGO_PKG_VERSION"),
        lock_path = ?lock_path,
        sock_path = ?sock_path,
        "Инициализация фонового демона wayloop"
    );

    // 1. Попытка захвата эксклюзивной блокировки flock
    let _lock_file = match acquire_daemon_lock(lock_path)? {
        Some(file) => file,
        None => {
            info!("Фоновый демон wayloop уже запущен другим процессом. Завершение работы.");
            return Ok(());
        }
    };

    // 2. Поднятие защищенного сокета (права 0600)
    let listener = bind_secure_socket(sock_path)?;

    // 3. Состояние демона
    let start_time = Instant::now();
    let overlay_active = Arc::new(AtomicBool::new(false));
    let has_clipboard_data = Arc::new(AtomicBool::new(false));
    let max_payload_bytes = config.security.max_ipc_payload_mb * 1024 * 1024;

    // Канал уведомления о завершении
    let (shutdown_tx, mut shutdown_rx) = broadcast::channel::<()>(1);

    info!("Фоновый демон wayloop успешно запущен и слушает IPC сокет");

    // 4. Основной цикл приема подключений
    let shutdown_signal_tx = shutdown_tx.clone();
    tokio::select! {
        _ = accept_loop(
            listener,
            start_time,
            overlay_active,
            has_clipboard_data,
            max_payload_bytes,
            shutdown_signal_tx,
        ) => {},
        _ = wait_for_os_signals() => {
            info!("Получен системный сигнал завершения. Остановка демона...");
        },
        _ = shutdown_rx.recv() => {
            info!("Получена команда остановки через IPC. Остановка демона...");
        }
    }

    // 5. Очистка ресурсов при завершении
    if sock_path.exists() {
        let _ = fs::remove_file(sock_path);
        debug!("Удален файл сокета {:?}", sock_path);
    }

    info!("Фоновый демон wayloop корректно остановлен");
    Ok(())
}

/// Цикл обработки входящих подключений на Unix сокете.
async fn accept_loop(
    listener: UnixListener,
    start_time: Instant,
    overlay_active: Arc<AtomicBool>,
    has_clipboard_data: Arc<AtomicBool>,
    max_payload_bytes: u32,
    shutdown_tx: broadcast::Sender<()>,
) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let overlay_active = overlay_active.clone();
                let has_clipboard = has_clipboard_data.clone();
                let shutdown_tx = shutdown_tx.clone();

                tokio::spawn(async move {
                    if let Err(err) = handle_client(
                        stream,
                        start_time,
                        overlay_active,
                        has_clipboard,
                        max_payload_bytes,
                        shutdown_tx,
                    )
                    .await
                    {
                        warn!(error = %err, "Ошибка при обработке IPC клиента");
                    }
                });
            }
            Err(err) => {
                error!(error = %err, "Ошибка accept на Unix сокете демона");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

/// Обрабатывает одно подключение клиента IPC с проверкой SO_PEERCRED.
async fn handle_client(
    mut stream: UnixStream,
    start_time: Instant,
    overlay_active: Arc<AtomicBool>,
    has_clipboard_data: Arc<AtomicBool>,
    max_payload_bytes: u32,
    shutdown_tx: broadcast::Sender<()>,
) -> Result<()> {
    // 1. Проверка прав через системный вызов SO_PEERCRED (rustix)
    check_peer_credentials(&stream)?;

    // 2. Чтение 4-байтового заголовка кадра длины с таймаутом
    let mut header = [0u8; FRAME_HEADER_LEN];
    tokio::time::timeout(CLIENT_READ_TIMEOUT, stream.read_exact(&mut header))
        .await
        .context("Таймаут ожидания кадра IPC от клиента")?
        .context("Сбой чтения заголовка кадра IPC")?;

    let payload_len = u32::from_be_bytes(header);
    if payload_len > max_payload_bytes {
        anyhow::bail!(
            "Размер полезной нагрузки клиента ({} байт) превышает лимит ({} байт)",
            payload_len,
            max_payload_bytes
        );
    }

    // 3. Чтение тела сообщения
    let mut payload = vec![0u8; payload_len as usize];
    tokio::time::timeout(CLIENT_READ_TIMEOUT, stream.read_exact(&mut payload))
        .await
        .context("Таймаут чтения тела сообщения IPC")?
        .context("Сбой чтения тела сообщения IPC")?;

    let mut full_frame = Vec::with_capacity(FRAME_HEADER_LEN + payload.len());
    full_frame.extend_from_slice(&header);
    full_frame.extend_from_slice(&payload);

    let message: IpcMessage = decode_ipc_frame(&full_frame, max_payload_bytes)
        .context("Сбой десериализации сообщения IPC")?;

    debug!(message = ?message, "Получено сообщение IPC");

    // 4. Диспетчеризация и ответ
    let (response, should_shutdown) = match message {
        IpcMessage::StatusRequest => {
            let status = DaemonStatus {
                pid: std::process::id(),
                overlay_active: overlay_active.load(Ordering::Relaxed),
                has_clipboard_data: has_clipboard_data.load(Ordering::Relaxed),
                uptime_secs: start_time.elapsed().as_secs(),
            };
            (IpcResponse::StatusInfo(status), false)
        }
        IpcMessage::StopRequest => {
            info!("Получен запрос на остановку демона от доверенного клиента");
            (
                IpcResponse::Ok {
                    state: "daemon_stopping".to_string(),
                },
                true,
            )
        }
        IpcMessage::TriggerCapture {
            mode,
            action,
            show_toolbar,
        } => {
            info!(
                mode = ?mode,
                action = ?action,
                show_toolbar = ?show_toolbar,
                "Запрос на запуск оверлея захвата"
            );
            (
                IpcResponse::Ok {
                    state: "capture_scheduled".to_string(),
                },
                false,
            )
        }
        IpcMessage::SubmitCrop {
            action,
            width,
            height,
            byte_len,
        } => {
            info!(
                action = ?action,
                width, height, byte_len,
                "Получены метаданные кропа от оверлея"
            );
            (
                IpcResponse::Ok {
                    state: "crop_received".to_string(),
                },
                false,
            )
        }
    };

    // 5. Отправка ответа клиенту
    let resp_frame = encode_ipc_frame(&response).context("Сбой кодирования ответа")?;
    stream
        .write_all(&resp_frame)
        .await
        .context("Сбой отправки ответа клиенту")?;

    if should_shutdown {
        let _ = shutdown_tx.send(());
    }

    Ok(())
}

/// Захватывает эксклюзивную неблокирующую блокировку файла `wayloop.lock`.
pub fn acquire_daemon_lock(lock_path: &Path) -> Result<Option<File>> {
    if let Some(parent) = lock_path.parent().filter(|p| !p.exists()) {
        fs::create_dir_all(parent).with_context(|| {
            format!("Не удалось создать директорию для lock-файла {:?}", parent)
        })?;
    }

    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(lock_path)
        .with_context(|| format!("Не удалось открыть lock-файл {:?}", lock_path))?;

    match rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(file)),
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
        Err(err) => Err(anyhow::anyhow!(
            "Ошибка системного вызова flock для {:?}: {}",
            lock_path,
            err
        )),
    }
}

/// Проверяет права подключившегося клиента через системный вызов `SO_PEERCRED`.
pub fn check_peer_credentials(stream: &UnixStream) -> Result<()> {
    let cred = rustix::net::sockopt::get_socket_peercred(stream)
        .context("Не удалось прочитать учетные данные клиента через SO_PEERCRED")?;

    let my_uid = rustix::process::getuid();
    if cred.uid != my_uid {
        anyhow::bail!(
            "Доступ запрещен: UID клиента ({:?}) не совпадает с UID демона ({:?})",
            cred.uid,
            my_uid
        );
    }

    Ok(())
}

/// Создает и привязывает Unix сокет с правами `0600`, предварительно удаляя мертвый сокет.
pub fn bind_secure_socket(sock_path: &Path) -> Result<UnixListener> {
    if let Some(parent) = sock_path.parent().filter(|p| !p.exists()) {
        fs::create_dir_all(parent)
            .with_context(|| format!("Не удалось создать каталог для сокета {:?}", parent))?;
    }

    if sock_path.exists() {
        // Проверяем, жив ли сокет
        match std::os::unix::net::UnixStream::connect(sock_path) {
            Ok(_) => {
                anyhow::bail!("Сокет {:?} уже используется активным процессом", sock_path);
            }
            Err(_) => {
                debug!(
                    "Обнаружен неактивный (мертвый) сокет {:?}, удаление...",
                    sock_path
                );
                let _ = fs::remove_file(sock_path);
            }
        }
    }

    let listener = UnixListener::bind(sock_path)
        .with_context(|| format!("Не удалось привязать Unix сокет к {:?}", sock_path))?;

    // Устанавливаем права 0600 (доступ только владельцу)
    fs::set_permissions(sock_path, fs::Permissions::from_mode(0o600))
        .with_context(|| format!("Не удалось установить права 0600 на сокет {:?}", sock_path))?;

    Ok(listener)
}

/// Ожидание сигналов завершения от операционной системы (SIGINT, SIGTERM).
async fn wait_for_os_signals() {
    let ctrl_c = tokio::signal::ctrl_c();

    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut sigterm) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = ctrl_c => {},
                _ = sigterm.recv() => {},
            }
            return;
        }
    }

    let _ = ctrl_c.await;
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicU64;
    use wayloop_core::IpcResponse;

    static TEST_PORT_COUNTER: AtomicU64 = AtomicU64::new(100);

    fn get_test_paths() -> (PathBuf, PathBuf) {
        let counter = TEST_PORT_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "wayloop_daemon_test_{}_{}",
            std::process::id(),
            counter
        ));
        let _ = fs::create_dir_all(&dir);
        (dir.join("test.lock"), dir.join("test.sock"))
    }

    #[test]
    fn test_flock_prevents_duplicate_daemon() {
        let (lock_path, _) = get_test_paths();

        // Первый процесс берет блокировку
        let lock1 = acquire_daemon_lock(&lock_path).expect("Первый lock должен пройти");
        assert!(lock1.is_some());

        // Второй процесс пытается взять ту же блокировку
        let lock2 =
            acquire_daemon_lock(&lock_path).expect("Проверка не должна упасть с IO ошибкой");
        assert!(
            lock2.is_none(),
            "Второй процесс должен получить None из-за занятой блокировки"
        );

        // Освобождаем первую блокировку (drop)
        drop(lock1);

        // Теперь блокировка должна снова стать доступной
        let lock3 = acquire_daemon_lock(&lock_path).expect("Блокировка должна освободиться");
        assert!(lock3.is_some());
    }

    #[tokio::test]
    async fn test_secure_socket_creation_and_peercred() {
        let (_, sock_path) = get_test_paths();

        let listener = bind_secure_socket(&sock_path).expect("Привязка сокета");
        assert!(sock_path.exists());

        // Проверяем права 0600
        use std::os::unix::fs::MetadataExt;
        let meta = fs::metadata(&sock_path).expect("Метаданные сокета");
        assert_eq!(meta.mode() & 0o777, 0o600);

        // Клиент подключается
        let client_stream = UnixStream::connect(&sock_path)
            .await
            .expect("Подключение клиента");
        let (server_stream, _) = listener.accept().await.expect("Прием подключения сервером");

        // Проверка peercred
        check_peer_credentials(&server_stream)
            .expect("SO_PEERCRED должен подтвердить одинаковый UID");

        drop(client_stream);
        drop(server_stream);
        let _ = fs::remove_file(&sock_path);
    }

    #[tokio::test]
    async fn test_daemon_status_and_stop_flow() {
        let (lock_path, sock_path) = get_test_paths();
        let config = Config::default();

        let daemon_lock = lock_path.clone();
        let daemon_sock = sock_path.clone();

        // Запуск демона в фоновой задаче tokio
        let daemon_handle = tokio::spawn(async move {
            run_daemon_with_paths(&config, &daemon_lock, &daemon_sock)
                .await
                .expect("Демон должен отработать без ошибок");
        });

        // Ждем готовности сокета
        let mut retries = 0;
        while !sock_path.exists() && retries < 20 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            retries += 1;
        }
        assert!(sock_path.exists(), "Сокет демона должен быть создан");

        // 1. Отправляем StatusRequest
        let status_resp = crate::client::send_ipc_request(
            &sock_path,
            &IpcMessage::StatusRequest,
            wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES,
        )
        .await
        .expect("Запрос статуса");

        match status_resp {
            IpcResponse::StatusInfo(status) => {
                assert_eq!(status.pid, std::process::id());
                assert!(!status.overlay_active);
            }
            _ => panic!("Ожидался StatusInfo ответ"),
        }

        // 2. Отправляем StopRequest
        let stop_resp = crate::client::send_ipc_request(
            &sock_path,
            &IpcMessage::StopRequest,
            wayloop_core::DEFAULT_MAX_IPC_PAYLOAD_BYTES,
        )
        .await
        .expect("Запрос остановки");

        match stop_resp {
            IpcResponse::Ok { state } => {
                assert_eq!(state, "daemon_stopping");
            }
            _ => panic!("Ожидался Ok ответ на StopRequest"),
        }

        // Демон должен корректно завершиться
        daemon_handle.await.expect("Демон завершился");
        assert!(
            !sock_path.exists(),
            "Сокет должен быть удален при завершении"
        );
    }
}
