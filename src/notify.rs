//! Localized D-Bus desktop notification sender for Wayloop.

use std::path::Path;
#[cfg(feature = "notify")]
use std::sync::Arc;
#[cfg(feature = "notify")]
use tokio::sync::Mutex;
use tracing::debug;
#[cfg(feature = "notify")]
use tracing::warn;
use wayloop_core::{Messages, NotificationsConfig, ResolvedLanguage, get_messages};

/// Timeout for establishing D-Bus session connection and delivering a notification.
#[cfg(feature = "notify")]
const DBUS_NOTIFY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// Shared cached D-Bus session connection reused across notifications.
#[cfg(feature = "notify")]
pub type SharedDbusConnection = Arc<Mutex<Option<zbus::Connection>>>;

/// Placeholder shared connection type when desktop notifications are disabled at compile time.
#[cfg(not(feature = "notify"))]
pub type SharedDbusConnection = ();

/// Creates an empty shared D-Bus session connection slot.
#[cfg(feature = "notify")]
pub fn new_shared_connection() -> SharedDbusConnection {
    Arc::new(Mutex::new(None))
}

/// Creates a no-op connection slot when desktop notifications are disabled at compile time.
#[cfg(not(feature = "notify"))]
pub fn new_shared_connection() -> SharedDbusConnection {}

/// Dispatches localized desktop notifications respecting user `[notifications]` preferences.
#[derive(Debug, Clone)]
pub struct Notifier {
    config: NotificationsConfig,
    messages: &'static Messages,
    #[cfg(feature = "notify")]
    conn: SharedDbusConnection,
}

impl Notifier {
    /// Creates a new `Notifier` for the configured notification settings and resolved language.
    pub fn new(config: NotificationsConfig, lang: ResolvedLanguage) -> Self {
        Self::with_shared_connection(config, lang, new_shared_connection())
    }

    /// Creates a `Notifier` reusing a shared cached D-Bus session connection.
    pub fn with_shared_connection(
        config: NotificationsConfig,
        lang: ResolvedLanguage,
        #[cfg_attr(not(feature = "notify"), allow(unused_variables))] conn: SharedDbusConnection,
    ) -> Self {
        Self {
            config,
            messages: get_messages(lang),
            #[cfg(feature = "notify")]
            conn,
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

    /// Formats the localized notification body for a screenshot both copied and saved.
    pub fn format_both_body(&self, path: &Path) -> String {
        format!(
            "{} {}",
            self.messages.notify_both_body_prefix,
            path.display()
        )
    }

    /// Sends a notification when a screenshot has been saved atomically.
    pub async fn notify_saved(&self, path: &Path) {
        if !self.should_notify_save() {
            return;
        }
        let body = self.format_saved_body(path);
        self.send_desktop_notification(self.messages.notify_saved_title, &body)
            .await;
    }

    /// Sends a notification when a screenshot has been copied to the clipboard.
    pub async fn notify_copied(&self) {
        if !self.should_notify_copy() {
            return;
        }
        self.send_desktop_notification(
            self.messages.notify_copied_title,
            self.messages.notify_copied_body,
        )
        .await;
    }

    /// Sends a combined notification when a screenshot has been both copied and saved.
    pub async fn notify_both(&self, path: &Path) {
        if !self.should_notify_save() && !self.should_notify_copy() {
            return;
        }
        let body = self.format_both_body(path);
        self.send_desktop_notification(self.messages.notify_both_title, &body)
            .await;
    }

    /// Sends an error notification with localized context.
    pub async fn notify_error(&self, detail: &str) {
        if !self.should_notify_error() {
            return;
        }
        self.send_desktop_notification(self.messages.notify_error_title, detail)
            .await;
    }

    #[cfg(feature = "notify")]
    async fn get_or_connect_session(&self) -> zbus::Result<zbus::Connection> {
        {
            let guard = self.conn.lock().await;
            if let Some(existing) = guard.as_ref() {
                return Ok(existing.clone());
            }
        }

        let fresh = zbus::Connection::session().await?;
        let mut guard = self.conn.lock().await;
        if let Some(existing) = guard.as_ref() {
            return Ok(existing.clone());
        }
        *guard = Some(fresh.clone());
        Ok(fresh)
    }

    #[cfg(feature = "notify")]
    async fn reconnect_session(&self) -> zbus::Result<zbus::Connection> {
        {
            let mut guard = self.conn.lock().await;
            *guard = None;
        }
        let fresh = zbus::Connection::session().await?;
        let mut guard = self.conn.lock().await;
        *guard = Some(fresh.clone());
        Ok(fresh)
    }

    #[cfg(feature = "notify")]
    async fn send_desktop_notification(&self, summary: &str, body: &str) {
        let fut = async {
            let conn = self.get_or_connect_session().await?;
            match call_notify_method(&conn, summary, body).await {
                Ok(()) => Ok(()),
                Err(_err) => {
                    // Cached D-Bus connection may be stale; reconnect once and retry.
                    let fresh_conn = self.reconnect_session().await?;
                    call_notify_method(&fresh_conn, summary, body).await
                }
            }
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
    async fn send_desktop_notification(&self, summary: &str, _body: &str) {
        debug!(
            summary,
            "Desktop notifications disabled at compile time (--no-default-features)"
        );
    }
}

#[cfg(feature = "notify")]
async fn call_notify_method(
    conn: &zbus::Connection,
    summary: &str,
    body: &str,
) -> zbus::Result<()> {
    use std::collections::HashMap;
    use zbus::Variant;

    let actions: Vec<&str> = Vec::new();
    let hints: HashMap<&str, Variant<'_>> = HashMap::new();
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

    Ok(())
}

#[cfg(test)]
#[path = "notify_test.rs"]
mod tests;
