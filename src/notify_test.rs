#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;

#[test]
fn test_notifier_gating_respects_config() {
    let default_notifier = Notifier::new(NotificationsConfig::default(), ResolvedLanguage::En);
    assert!(default_notifier.should_notify_save());
    assert!(default_notifier.should_notify_error());
    assert!(!default_notifier.should_notify_copy());

    let custom_cfg = NotificationsConfig {
        on_error: false,
        on_save: false,
        on_copy: true,
        ..NotificationsConfig::default()
    };
    let custom_notifier = Notifier::new(custom_cfg, ResolvedLanguage::En);
    assert!(!custom_notifier.should_notify_save());
    assert!(!custom_notifier.should_notify_error());
    assert!(custom_notifier.should_notify_copy());
}

#[test]
fn test_notifier_formats_bilingual_saved_message() {
    let path = Path::new("/home/user/Pictures/shot.png");

    let en = Notifier::new(NotificationsConfig::default(), ResolvedLanguage::En);
    let en_body = en.format_saved_body(path);
    assert!(en_body.contains("Saved to:"));
    assert!(en_body.contains("/home/user/Pictures/shot.png"));

    let ru = Notifier::new(NotificationsConfig::default(), ResolvedLanguage::Ru);
    let ru_body = ru.format_saved_body(path);
    assert!(ru_body.contains("Файл сохранён:"));
    assert!(ru_body.contains("/home/user/Pictures/shot.png"));
}

#[test]
fn test_notifier_formats_bilingual_both_message() {
    let path = Path::new("/home/user/Pictures/both.png");

    let en = Notifier::new(NotificationsConfig::default(), ResolvedLanguage::En);
    let en_body = en.format_both_body(path);
    assert!(en_body.contains(en.messages.notify_both_body_prefix));
    assert!(en_body.contains("/home/user/Pictures/both.png"));

    let ru = Notifier::new(NotificationsConfig::default(), ResolvedLanguage::Ru);
    let ru_body = ru.format_both_body(path);
    assert!(ru_body.contains(ru.messages.notify_both_body_prefix));
    assert!(ru_body.contains("/home/user/Pictures/both.png"));
}

#[tokio::test]
async fn test_notifier_disabled_methods_short_circuit_without_dbus() {
    let cfg = NotificationsConfig {
        on_error: false,
        on_save: false,
        on_copy: false,
        ..NotificationsConfig::default()
    };
    let notifier = Notifier::new(cfg, ResolvedLanguage::En);
    let path = Path::new("/tmp/wayloop_disabled_notify.png");

    let start = std::time::Instant::now();
    notifier.notify_saved(path).await;
    notifier.notify_copied().await;
    notifier.notify_both(path).await;
    notifier.notify_error("ignored").await;
    assert!(
        start.elapsed() < std::time::Duration::from_millis(500),
        "disabled notifications must return immediately without D-Bus timeout"
    );
}
