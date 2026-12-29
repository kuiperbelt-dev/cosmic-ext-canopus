//! What a signal of the notification service means for the applet.

use backups_plan::Notified;

/// The parts of the three signals that matter.
#[derive(Clone, Copy, Debug)]
pub enum Signal<'a> {
    /// `ActivationToken`: comes before the action, and lets the window take the focus.
    Token(&'a str),
    /// `ActionInvoked`
    Action(&'a str),
    /// `NotificationClosed`
    Closed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Click {
    /// Open the window.
    Open(Option<String>),
    /// The notification is gone.
    Forget(Notified),
}

#[derive(Default)]
pub struct Clicks {
    token: Option<(u32, String)>,
}

impl Clicks {
    /// `ours` are the notifications that the runner sent. A signal about any other, from another sender or with
    /// another id, means nothing.
    pub fn signal(
        &mut self,
        ours: &[Notified],
        sender: &str,
        id: u32,
        signal: Signal,
    ) -> Option<Click> {
        let one = ours.iter().find(|n| n.server == sender && n.id == id)?;
        match signal {
            Signal::Token(token) => {
                self.token = Some((id, token.to_string()));
                None
            }
            Signal::Action("default") => {
                let token = self.token.take().filter(|(of, _)| *of == id);
                Some(Click::Open(token.map(|(_, token)| token)))
            }
            Signal::Action(_) => None,
            Signal::Closed => Some(Click::Forget(one.clone())),
        }
    }
}
