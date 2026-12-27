//! Unit tests for `wayloop::daemon::socket`.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use crate::daemon::tests::get_test_paths;

#[test]
fn test_flock_prevents_duplicate_daemon() {
    let (lock_path, _) = get_test_paths();

    let lock1 = acquire_daemon_lock(&lock_path).expect("First lock must succeed");
    assert!(lock1.is_some());

    let lock2 = acquire_daemon_lock(&lock_path).expect("Check must not fail with IO error");
    assert!(
        lock2.is_none(),
        "Second process must receive None due to busy lock"
    );

    drop(lock1);

    let lock3 = acquire_daemon_lock(&lock_path).expect("Lock must be available again");
    assert!(lock3.is_some());
}

#[tokio::test]
async fn test_secure_socket_creation_and_peercred() {
    let (_, sock_path) = get_test_paths();

    let listener = bind_secure_socket(&sock_path)
        .await
        .expect("Socket binding must succeed");
    assert!(sock_path.exists());

    use std::os::unix::fs::MetadataExt;
    let meta = fs::metadata(&sock_path).expect("Socket metadata query");
    assert_eq!(meta.mode() & 0o777, 0o600);

    let client_stream = UnixStream::connect(&sock_path)
        .await
        .expect("Client connects successfully");
    let (server_stream, _) = listener.accept().await.expect("Server accepts connection");

    check_peer_credentials(&server_stream).expect("SO_PEERCRED must confirm matching process UID");

    drop(client_stream);
    drop(server_stream);
    let _ = fs::remove_file(&sock_path);
}

#[tokio::test]
async fn test_bind_secure_socket_refuses_regular_file() {
    let (_, sock_path) = get_test_paths();
    fs::write(&sock_path, b"do_not_delete").expect("create regular file");

    let res = bind_secure_socket(&sock_path).await;
    assert!(
        res.is_err(),
        "bind_secure_socket must refuse to overwrite a regular file"
    );
    assert_eq!(
        fs::read(&sock_path).expect("file must remain intact"),
        b"do_not_delete"
    );

    let _ = fs::remove_file(&sock_path);
}
