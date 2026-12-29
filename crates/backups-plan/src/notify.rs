//! The call that shows a notification, under the app's name and icon.

use std::collections::HashMap;

use zbus::Variant;

use crate::{APP_ID, APP_NAME};

/// Asks the notification service on `connection` to show `title` and `text`. The answer holds the notification's
/// number.
pub async fn notify(
    connection: &zbus::Connection,
    title: &str,
    text: &str,
    actions: &[&str],
) -> zbus::Result<zbus::Message> {
    let mut hints: HashMap<&str, Variant> = HashMap::new();
    hints.insert("desktop-entry", Variant::from(APP_ID));
    connection
        .call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "Notify",
            &(APP_NAME, 0u32, APP_ID, title, text, actions, hints, -1i32),
        )
        .await
}
