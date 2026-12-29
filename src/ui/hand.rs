//! The recovery key handed to the password manager on this computer: the key is copied and the program opened. Nothing
//! is put into its vault from here.

use std::time::Duration;

use backups_core::{Secret, say};
use backups_import::{Homes, Manager, password_manager};
use cosmic::Task;
use cosmic::iced::platform_specific::shell::commands::activation;
use cosmic::widget::{self, button, column, row};
use cosmic::{Element, theme};
use cosmic_launch::{CustomExecutable, Launcher};

use super::app::{App, Message};
use super::pieces::ends;
use super::style::card;
use crate::fl;
use crate::model::{Msg, NewMsg};

/// How long the copied key stays for a plain "Copy".
const COPIED_FOR: Duration = Duration::from_secs(60);
/// And where a vault has to be unlocked and an entry made first.
const HANDED_FOR: Duration = Duration::from_secs(5 * 60);
/// How long the compositor has to give a token before the program is started without one.
const TOKEN_WAIT: Duration = Duration::from_millis(200);

#[derive(Clone, Debug)]
pub enum HandMsg {
    Found(Option<Manager>),
    /// A "Copy and open" button, with the message that copies.
    Press(Box<Message>),
    Token(Option<String>),
    Opened(bool),
    Focused(bool),
    /// The user says that Vorta's password is saved.
    TheirsSaved,
}

/// Vorta's password on the page of switching from it.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Theirs {
    #[default]
    Offered,
    Copied,
    Saved,
}

pub struct Hand {
    manager: Option<Manager>,
    /// The next note for the clipboard is for the manager.
    pressed: bool,
    /// What was copied last went to the manager.
    handed: bool,
    failed: bool,
    /// Where the backups of that key are kept.
    place: String,
    theirs: Theirs,
    /// Waits for its token.
    launch: Option<Manager>,
    focused: bool,
    /// Its time on the clipboard ran out while another window had the keyboard, when it cannot be taken back.
    overdue: Option<Secret>,
}

impl Default for Hand {
    fn default() -> Self {
        Hand {
            manager: None,
            pressed: false,
            handed: false,
            failed: false,
            place: String::new(),
            theirs: Theirs::Offered,
            launch: None,
            focused: true,
            overdue: None,
        }
    }
}

impl Hand {
    /// What the button that copies says.
    pub fn words(&self) -> String {
        match &self.manager {
            Some(manager) => fl!("copy-and-open", name = manager.name),
            None => fl!("copy"),
        }
    }

    /// Whether that is too long to stand beside other words.
    pub fn long(&self) -> bool {
        self.manager.is_some()
    }

    /// What the button sends: `copy`, on its way to the manager when there is one.
    pub fn press(&self, copy: Message) -> Message {
        match self.manager {
            Some(_) => Message::Hand(HandMsg::Press(Box::new(copy))),
            None => copy,
        }
    }

    /// What to do with the key that was copied for the manager.
    pub fn told(&self) -> Option<String> {
        let name = self.manager.as_ref().filter(|_| self.handed)?.name;
        Some(match self.failed {
            true => fl!("hand-failed-key", name = name),
            false => fl!("hand-paste-key", name = name),
        })
    }

    /// Where the backups are, under what to do with the key, so that it can go into the entry too.
    pub fn place<'a>(&self) -> Option<Element<'a, Message>> {
        self.told()?;
        // The caption's size and line, which the selectable widget has no preset for.
        let line = cosmic::iced::core::text::LineHeight::Absolute(17.0.into());
        let place = widget::selectable_text(self.place.clone())
            .size(12.0)
            .line_height(line);
        Some(place.into())
    }

    /// Another page of setting up: nothing has been copied there.
    pub fn fresh(&mut self) {
        (self.handed, self.failed, self.theirs) = (false, false, Theirs::Offered);
    }
}

/// Looks for the password manager, off the thread that draws.
pub fn look() -> Task<cosmic::Action<Message>> {
    cosmic::task::future(async {
        let found = tokio::task::spawn_blocking(|| password_manager(&Homes::from_env()?)).await;
        Message::Hand(HandMsg::Found(found.ok().flatten()))
    })
}

/// Clears the clipboard if it still holds `note`.
fn clear(note: Secret) -> Task<cosmic::Action<Message>> {
    cosmic::iced::clipboard::read()
        .map(move |now| cosmic::Action::App(Message::ClipboardNow(note.clone(), now)))
}

/// Starts the manager as the desktop would, with a token so that its window comes to the front.
fn start(manager: Manager, token: Option<String>) -> Task<cosmic::Action<Message>> {
    cosmic::task::future(async move {
        let program = CustomExecutable::new(manager.id.to_owned(), manager.exec);
        let token = token.map(|token| ("XDG_ACTIVATION_TOKEN".to_owned(), token));
        let launcher = Launcher::new(&program).env_vars(token);
        let started = launcher.spawn_detached(&[] as &[&str]).await;
        if let Err(e) = &started {
            say!("{} no password manager: {e}", crate::clock());
        }
        Message::Hand(HandMsg::Opened(started.is_ok()))
    })
}

impl App {
    pub(super) fn hand_message(&mut self, msg: HandMsg) -> Task<cosmic::Action<Message>> {
        match msg {
            HandMsg::Found(manager) => {
                self.model.bare_key = manager.is_some();
                self.hand.manager = manager;
            }
            HandMsg::Press(copy) => {
                self.hand.pressed = true;
                if matches!(*copy, Message::Model(Msg::New(NewMsg::CopyTheirs))) {
                    self.hand.theirs = Theirs::Copied;
                }
                return cosmic::Application::update(self, *copy);
            }
            HandMsg::Token(token) => {
                if let Some(manager) = self.hand.launch.take() {
                    return start(manager, token);
                }
            }
            HandMsg::Opened(started) => self.hand.failed = !started,
            HandMsg::Focused(focused) => {
                self.hand.focused = focused;
                if !focused {
                    return Task::none();
                }
                // It may have been installed or started since.
                let overdue = self.hand.overdue.take().map_or_else(Task::none, clear);
                return Task::batch([overdue, look()]);
            }
            HandMsg::TheirsSaved => self.hand.theirs = Theirs::Saved,
        }
        Task::none()
    }

    /// The note goes on the clipboard, marked secret, and is cleared later. For the manager it also opens.
    pub(super) fn copy_note(&mut self, note: Secret) -> Task<cosmic::Action<Message>> {
        let manager = self.hand.manager.clone().filter(|_| self.hand.pressed);
        (self.hand.pressed, self.hand.failed) = (false, false);
        self.hand.handed = manager.is_some();
        let set = self.model.new.as_ref().map(|n| &n.set);
        if let Some(set) = set.or(self.model.backups.set.as_ref()) {
            let place = &set.place;
            self.hand.place = crate::words::place(&place.location, place.disk.as_ref());
        }
        let lasts = match manager {
            Some(_) => HANDED_FOR,
            None => COPIED_FOR,
        };
        let later = note.clone();
        let mut tasks = vec![
            cosmic::iced::clipboard::write_data(super::app::SecretText(note)),
            Task::future(async move {
                tokio::time::sleep(lasts).await;
                cosmic::Action::App(Message::ClearClipboard(later))
            }),
        ];
        if let Some(manager) = manager {
            self.hand.launch = Some(manager);
            let window = cosmic::Application::core(self).main_window_id();
            tasks.push(
                activation::request_token(Some(crate::APP_ID.to_owned()), window)
                    .map(|token| cosmic::Action::App(Message::Hand(HandMsg::Token(token)))),
            );
            tasks.push(cosmic::task::future(async {
                tokio::time::sleep(TOKEN_WAIT).await;
                Message::Hand(HandMsg::Token(None))
            }));
        }
        Task::batch(tasks)
    }

    pub(super) fn clear_clipboard(&mut self, note: Secret) -> Task<cosmic::Action<Message>> {
        if self.hand.focused {
            return clear(note);
        }
        self.hand.overdue = Some(note);
        Task::none()
    }
}

/// The card for Vorta's password on the page of switching from it, where the app has that password anyway.
pub fn theirs<'a>(app: &'a App, narrow: bool) -> Option<Element<'a, Message>> {
    let new = app.model.new.as_ref()?;
    let has_it = new.vorta.is_some() && new.key.is_none() && new.passphrase.is_none();
    let name = app.hand.manager.as_ref().filter(|_| has_it)?.name;
    let sp = theme::spacing();
    let msg = |msg| Message::Model(msg);
    if app.hand.theirs == Theirs::Saved {
        let words = widget::text::body(fl!("their-password-saved"));
        return Some(
            card(words)
                .padding(sp.space_s)
                .width(cosmic::iced::Length::Fill)
                .into(),
        );
    }
    let copied = app.hand.theirs == Theirs::Copied && app.hand.handed;
    let line = match (copied, app.hand.failed) {
        (false, _) => fl!("their-password"),
        (true, false) => fl!("hand-paste-password", name = name),
        (true, true) => fl!("hand-failed-password", name = name),
    };
    let place = copied.then(|| app.hand.place()).flatten();
    let copy = button::standard(app.hand.words())
        .on_press(app.hand.press(msg(Msg::New(NewMsg::CopyTheirs))));
    let saved = copied.then(|| {
        button::standard(fl!("key-is-saved")).on_press(Message::Hand(HandMsg::TheirsSaved))
    });
    // At the right end, where it stays when "I saved it" comes beside it.
    let content: Element<'a, Message> = if narrow {
        column::with_capacity(3)
            .spacing(sp.space_xs)
            .push(widget::text::body(line))
            .push_maybe(place)
            .push(copy)
            .push_maybe(saved)
            .into()
    } else {
        let buttons = row::with_capacity(2)
            .spacing(sp.space_xxs)
            .push_maybe(saved)
            .push(copy);
        let words = column::with_capacity(2)
            .spacing(sp.space_xxxs)
            .push(widget::text::body(line))
            .push_maybe(place);
        ends(words, buttons)
    };
    Some(
        card(content)
            .padding(sp.space_s)
            .width(cosmic::iced::Length::Fill)
            .into(),
    )
}
