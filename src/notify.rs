//! Localized D-Bus desktop notification sender for Wayloop.

use std::path::Path;
use tracing::debug;
#[cfg(feature = "notify")]
use tracing::warn;
use wayloop_core::{Messages, NotificationsConfig, ResolvedLanguage, get_messages};

/// Timeout for establishing D-Bus session connection and delivering a notification.
#[cfg(feature = "notify")]
const DBUS_NOTIFY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// Dispatches localized desktop notifications respecting user `[notifications]` preferences.
#[derive(Debug, Clone)]
pub struct Notifier {
    config: NotificationsConfig,
    messages: &'static Messages,
}

impl Notifier {
    /// Creates a new `Notifier` for the configured notification settings and resolved language.
    pub fn new(config: NotificationsConfig, lang: ResolvedLanguage) -> Self {
        Self {
            config,
            messages: get_messages(lang),
        }
    }

    /// Returns whether save notifications are enabled.
    pub fn should_notify_save(&self) -> bool {
        self.config.on_save
    }

    /// Returns whether clipboard copy notifications are enabled.
    pub fn should_notify_copy(&self) -> bool {
        self.config.on_copy
    }

    /// Returns whether error notifications are enabled.
    pub fn should_notify_error(&self) -> bool {
        self.config.on_error
    }

    /// Formats the localized notification body for a saved screenshot path.
    pub fn format_saved_body(&self, path: &Path) -> String {
        format!(
            "{} {}",
            self.messages.notify_saved_body_prefix,
            path.display()
        )
    }

    /// Sends a notification when a screenshot has been saved atomically.
    pub async fn notify_saved(&self, path: &Path) {
        if !self.should_notify_save() {
            return;
        }
        let body = self.format_saved_body(path);
        send_desktop_notification(self.messages.notify_saved_title, &body).await;
    }

    /// Sends a notification when a screenshot has been copied to the clipboard.
    pub async fn notify_copied(&self) {
        if !self.should_notify_copy() {
            return;
        }
        send_desktop_notification(
            self.messages.notify_copied_title,
            self.messages.notify_copied_body,
        )
        .await;
    }

    /// Sends an error notification with localized context.
    pub async fn notify_error(&self, detail: &str) {
        if !self.should_notify_error() {
            return;
        }
        send_desktop_notification(self.messages.notify_error_title, detail).await;
    }
}

#[cfg(feature = "notify")]
async fn send_desktop_notification(summary: &str, body: &str) {
    use std::collections::HashMap;
    use zbus::zvariant::Value;

    let fut = async {
        let conn = zbus::Connection::session().await?;
        let actions: Vec<&str> = Vec::new();
        let hints: HashMap<&str, Value<'_>> = HashMap::new();
        let args = (
            "Wayloop",
            0u32,
            "camera-photo",
            summary,
            body,
            actions,
            hints,
            5000i32,
        );

        conn.call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "Notify",
            &args,
        )
        .await?;

        Ok::<(), zbus::Error>(())
    };

    match tokio::time::timeout(DBUS_NOTIFY_TIMEOUT, fut).await {
        Ok(Ok(())) => debug!(summary, "Delivered desktop notification over D-Bus"),
        Ok(Err(err)) => {
            warn!(error = %err, "Failed to deliver desktop notification over D-Bus");
        }
        Err(_) => warn!("Timed out delivering desktop notification over D-Bus"),
    }
}

#[cfg(not(feature = "notify"))]
async fn send_desktop_notification(summary: &str, _body: &str) {
    debug!(
        summary,
        "Desktop notifications disabled at compile time (--no-default-features)"
    );
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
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
}
