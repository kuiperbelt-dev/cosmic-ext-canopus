//! Which notifications are due, and how one is sent.

use backups_plan::{APPLET_BUS_NAME, Line, Notified, Schedule, StateDir};

/// An hourly schedule tells after this much time awake without a good backup, the others after this much time.
const HOURLY: i64 = 4 * 3600;
const OTHERS: i64 = 2 * 24 * 3600;

/// Whether so long without a good backup is worth telling. `awake` is the time the computer was awake since then,
/// `since` all of it.
pub(crate) fn overdue(schedule: Schedule, awake: i64, since: i64) -> bool {
    match schedule {
        Schedule::Hourly => awake >= HOURLY,
        Schedule::Daily { .. } => since >= OTHERS,
        // Two days past the week.
        Schedule::Weekly { .. } => since >= 7 * 24 * 3600 + OTHERS,
        Schedule::Manual => false,
    }
}

/// Sends a notification with the title and the line's text. Without a notification service nothing happens.
///
/// It has a button only while the applet runs, which opens the window on a click; this program has ended by then.
/// Without one, a desktop that starts the app from `desktop-entry` does so by itself.
pub(crate) fn send(title: &str, line: &Line, state: &StateDir) {
    let _ = zruntime::block_on(async {
        let connection = zbus::Connection::session().await?;
        let applet: bool = connection
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "NameHasOwner",
                &APPLET_BUS_NAME,
            )
            .await?
            .body()
            .deserialize()?;
        let actions: &[&str] = if applet { &["default", "Open"] } else { &[] };
        let reply = backups_plan::notify(&connection, title, line.text.as_str(), actions).await?;
        let server = reply.header().sender().map(ToString::to_string);
        if let Some(server) = server.filter(|_| applet) {
            let id: u32 = reply.body().deserialize()?;
            // Without the record, a click does nothing; the notification is up all the same.
            let _ = Notified::add(state, Notified { server, id });
        }
        zbus::Result::Ok(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "sends to the notification service of the session bus; tools/notify.sh runs it on a bus of its own"]
    fn sends_one() {
        let state = std::env::var_os("BACKUPS_NOTIFY_STATE").expect("run by tools/notify.sh");
        let line = Line::new("The backup disk is full", None);
        send("No backup since 11:00 AM", &line, &StateDir(state.into()));
    }
}
