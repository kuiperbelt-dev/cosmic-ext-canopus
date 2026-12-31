//! The panel applet: an icon in one of four states, and a popup with the last good backup, the next one, `Back up
//! now` or `Stop`, and the way into the app. It sleeps until `status.json` changes or a notification is clicked.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use backups_core::Time;
use backups_plan::{
    APPLET_BUS_NAME, By, Folders, Maker, Notified, Settings, State, StateDir, Status, other_writes,
    read_status, stale,
};
use cosmic::app::{Core, Task};
use cosmic::iced::core::window;
use cosmic::iced::futures::channel::mpsc;
use cosmic::iced::futures::{SinkExt, StreamExt};
use cosmic::iced::{Length, Rectangle, Subscription};
use cosmic::surface::action::{app_popup, destroy_popup};
use cosmic::widget::{self, button, column, text};
use cosmic::{Application, Element, Theme, theme};
use cosmic_ext_canopus::clicks::{Click, Clicks, Signal};
use cosmic_ext_canopus::summary::{self, Mood};
use cosmic_ext_canopus::{APP_ID, APP_NAME, fl, units};
use cosmic_launch::{CustomExecutable, Launcher};
use notify::{RecursiveMode, Watcher};

#[derive(Clone, Debug)]
enum Message {
    /// `status.json` changed, or it is time to look again.
    Look,
    /// A click on a notification of the runner, with the token that lets the window take the focus.
    Clicked(Option<String>),
    PopupClosed(window::Id),
    Surface(cosmic::surface::Action<Message>),
    BackUpNow,
    Stop,
    Done(Result<(), String>),
    Open {
        past: bool,
    },
}

struct Applet {
    core: Core,
    state: Option<PathBuf>,
    status: Status,
    by: By,
    now: Time,
    popup: Option<window::Id>,
}

fn now() -> Time {
    // `BACKUPS_NOW` stops the clock, for screenshots.
    let fixed = std::env::var("BACKUPS_NOW")
        .ok()
        .and_then(|v| v.parse().ok());
    let secs = fixed.unwrap_or_else(|| {
        let since = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        since.as_secs() as i64
    });
    Time::from_secs(secs)
}

fn icon(mood: Mood) -> widget::icon::Handle {
    let bytes: &'static [u8] = match mood {
        Mood::Fine => include_bytes!("../../res/icons/panel-fine-symbolic.svg"),
        Mood::Running => include_bytes!("../../res/icons/panel-running-symbolic.svg"),
        Mood::NeedsYou => include_bytes!("../../res/icons/panel-alert-symbolic.svg"),
        Mood::Paused => include_bytes!("../../res/icons/panel-paused-symbolic.svg"),
    };
    let mut handle = widget::icon::from_svg_bytes(bytes);
    handle.symbolic = true;
    handle
}

/// The icon's color says the same as its shape.
fn tint(mood: Mood) -> theme::Svg {
    theme::Svg::Custom(std::rc::Rc::new(move |t: &Theme| {
        let cosmic = t.cosmic();
        let mut color: cosmic::iced::Color = match mood {
            Mood::Running => cosmic.accent_color().into(),
            Mood::NeedsYou => cosmic.destructive_color().into(),
            Mood::Fine | Mood::Paused => cosmic.background(false).on.into(),
        };
        if mood == Mood::Paused {
            color.a = 0.5;
        }
        cosmic::iced::widget::svg::Style { color: Some(color) }
    }))
}

/// Tells when something in the folder `state` changes.
fn changes(state: &std::path::Path) -> impl cosmic::iced::futures::Stream<Item = Message> + use<> {
    let state = state.to_owned();
    cosmic::iced::stream::channel(1, async move |mut out: mpsc::Sender<Message>| {
        let (send, mut receive) = mpsc::unbounded();
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            // Reading the files is an event too, and must not count.
            if event.is_ok_and(|e| !e.kind.is_access()) {
                let _ = send.unbounded_send(());
            }
        });
        let mut watcher = match watcher {
            Ok(watcher) => watcher,
            Err(_) => {
                cosmic_ext_log::error!(
                    "watch-failed",
                    "The applet cannot watch the backups' status"
                );
                return;
            }
        };
        if watcher.watch(&state, RecursiveMode::NonRecursive).is_err() {
            cosmic_ext_log::error!(
                "watch-failed",
                "The applet cannot watch the backups' status"
            );
            return;
        }
        let _ = out.send(Message::Look).await;
        while receive.next().await.is_some() {
            let _ = out.send(Message::Look).await;
        }
    })
}

/// Clicks on the runner's notifications. There is an applet on every screen: only the one that holds the bus name
/// answers, so that one window opens.
fn clicks(state: &std::path::Path) -> impl cosmic::iced::futures::Stream<Item = Message> + use<> {
    let state = StateDir(state.to_owned());
    cosmic::iced::stream::channel(1, async move |out: mpsc::Sender<Message>| {
        if listen(state, out).await.is_err() {
            cosmic_ext_log::warning!("clicks-not-heard", "Clicks on notifications are not heard");
        }
    })
}

async fn listen(state: StateDir, mut out: mpsc::Sender<Message>) -> zbus::Result<()> {
    let connection = zbus::Connection::session().await?;
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.freedesktop.Notifications")
        .path("/org/freedesktop/Notifications")
        .build()?;
    let mut signals = zbus::MessageStream::for_match_rule(rule, &connection, None).await?;
    // Waits its turn behind the applet of another screen.
    connection
        .request_name_with_flags(APPLET_BUS_NAME, Default::default())
        .await?;
    let bus = zbus::fdo::DBusProxy::new(&connection).await?;
    let mut clicks = Clicks::default();
    while let Some(message) = signals.next().await {
        let message = message?;
        let header = message.header();
        let (Some(sender), Some(member)) = (header.sender(), header.member()) else {
            continue;
        };
        let body = message.body();
        let text: (u32, String);
        let (id, signal) = match member.as_str() {
            "ActivationToken" | "ActionInvoked" => {
                let Ok(said) = body.deserialize::<(u32, String)>() else {
                    continue;
                };
                text = said;
                if member.as_str() == "ActionInvoked" {
                    (text.0, Signal::Action(&text.1))
                } else {
                    (text.0, Signal::Token(&text.1))
                }
            }
            "NotificationClosed" => {
                let Ok((id, _)) = body.deserialize::<(u32, u32)>() else {
                    continue;
                };
                (id, Signal::Closed)
            }
            _ => continue,
        };
        let first = bus
            .get_name_owner(APPLET_BUS_NAME.try_into()?)
            .await
            .ok()
            .is_some_and(|owner| connection.unique_name() == Some(&owner));
        if !first {
            continue;
        }
        match clicks.signal(&Notified::load(&state), sender.as_str(), id, signal) {
            Some(Click::Open(token)) => {
                let _ = out.send(Message::Clicked(token)).await;
            }
            Some(Click::Forget(gone)) => Notified::forget(&state, &gone).unwrap_or_else(|e| {
                cosmic_ext_log::warning!(
                    "notified-save-failed",
                    "The list of notifications cannot be written: {:?}",
                    e.kind()
                );
            }),
            None => {}
        }
    }
    Ok(())
}

/// Starts the window, with the token of the click that asked for it.
fn launch(past: bool, token: Option<String>) -> Task<Message> {
    let exec = if past {
        "cosmic-ext-canopus --past"
    } else {
        "cosmic-ext-canopus"
    };
    let env: Vec<(String, String)> = token
        .into_iter()
        .flat_map(|token| {
            ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"]
                .map(|name| (name.to_string(), token.clone()))
        })
        .collect();
    cosmic::task::future(async move {
        let program = CustomExecutable::new(APP_ID.to_owned(), exec.to_owned());
        let started = Launcher::new(&program)
            .env_vars(env)
            .spawn_detached(&[] as &[&str])
            .await;
        Message::Done(started.map_err(|e| e.to_string()))
    })
}

/// Who is to make the backups, as the settings and the other program's records say.
fn who() -> By {
    let nobody = By::Other {
        on: None,
        last: None,
    };
    let Some(folders) = Folders::from_env() else {
        return nobody;
    };
    let settings = Settings::load(&folders.settings()).ok().flatten();
    let Some(set) = settings.and_then(|s| s.sets.into_iter().next()) else {
        return nobody;
    };
    let Maker::Other(source) = &set.maker else {
        return By::Us(set.schedule);
    };
    let location = &set.place.location;
    let last = backups_import::last_backup(source, location, &folders.homes);
    By::Other {
        // Its schedule runs only while it does.
        on: match backups_import::running(source.program, &folders.homes) {
            true => other_writes(source, location, &folders.homes).ok(),
            false => Some(false),
        },
        last: last.ok().flatten().map(Time::from_secs),
    }
}

impl Applet {
    fn look(&mut self) {
        self.now = now();
        if let Some(state) = &self.state {
            self.status = read_status(&StateDir(state.clone()));
        }
        self.by = who();
    }

    fn popup_view(&self) -> Element<'_, Message> {
        let sp = theme::spacing();
        let (status, by) = (&self.status, self.by);
        let mut about = column::with_capacity(5)
            .spacing(sp.space_xxxs)
            .push(text::heading(summary::headline(status, by, self.now)));
        let running = matches!(status.state, State::Running { .. });
        for line in [
            summary::last_good(status, by, self.now).filter(|_| !running),
            summary::last_size(status).filter(|_| !running),
            summary::bar(&status.state).and_then(|b| b.line),
            summary::next(status, by, self.now),
            summary::line(status, by, self.now)
                .map(|l| l.text)
                .filter(|_| !running),
        ]
        .into_iter()
        .flatten()
        {
            about = about.push(text::body(line));
        }
        if running {
            let bar: Element<'_, Message> = match summary::bar(&status.state).and_then(|b| b.part) {
                Some(part) => widget::determinate_linear(part).width(Length::Fill).into(),
                None => widget::indeterminate_linear().width(Length::Fill).into(),
            };
            about = about.push(bar);
        }
        let run = if running {
            matches!(by, By::Us(_)).then(|| button::standard(fl!("stop")).on_press(Message::Stop))
        } else {
            summary::can_run(status, by)
                .then(|| button::standard(fl!("back-up-now")).on_press(Message::BackUpNow))
        };
        let row = |name: String, past: bool| {
            cosmic::applet::menu_button(text::body(name)).on_press(Message::Open { past })
        };
        column::with_capacity(5)
            .padding([sp.space_xxs, 0])
            .push(widget::container(about).padding([sp.space_xxs, sp.space_s]))
            .push_maybe(run.map(|run| {
                widget::container(run.width(Length::Fill)).padding([sp.space_xxs, sp.space_s])
            }))
            .push(
                widget::container(widget::divider::horizontal::default())
                    .padding([sp.space_xxs, sp.space_s]),
            )
            .push(row(fl!("browse-past"), true))
            .push(row(fl!("open-app", name = APP_NAME), false))
            .into()
    }
}

impl Application for Applet {
    type Executor = cosmic::SingleThreadExecutor;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = APP_ID;

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(core: Core, _: ()) -> (Self, Task<Message>) {
        let state = Folders::from_env().map(|f| f.state.0);
        if let Some(state) = &state {
            use std::os::unix::fs::DirBuilderExt;
            // There to be watched before the first backup.
            let made = std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(state);
            if let Err(e) = made {
                cosmic_ext_log::error!(
                    "state-folder-failed",
                    "No state folder for the applet: {:?}",
                    e.kind()
                );
            }
        }
        let mut applet = Applet {
            core,
            state,
            status: Status::default(),
            by: By::Other {
                on: None,
                last: None,
            },
            now: now(),
            popup: None,
        };
        applet.look();
        cosmic_ext_log::debug!("applet-ready", "The applet started");
        (applet, Task::none())
    }

    fn on_close_requested(&self, id: window::Id) -> Option<Message> {
        Some(Message::PopupClosed(id))
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut all = Vec::new();
        if let Some(state) = &self.state {
            all.push(Subscription::run_with(state.clone(), |state| {
                changes(state)
            }));
            all.push(Subscription::run_with(state.clone(), |state| clicks(state)));
        }
        // A runner that stops says nothing: one look when the status would be too old.
        if let By::Us(schedule) = self.by
            && self.status.next.is_some()
            && !stale(&self.status, schedule, self.now)
        {
            let age = (self.now.secs() - self.status.tick.secs()).max(0) as u64;
            let wait = Duration::from_secs((20 * 60_u64).saturating_sub(age) + 5);
            all.push(cosmic::iced::time::every(wait).map(|_| Message::Look));
        }
        Subscription::batch(all)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Look => self.look(),
            Message::PopupClosed(id) => {
                if self.popup == Some(id) {
                    self.popup = None;
                }
            }
            Message::Surface(action) => {
                return cosmic::task::message(cosmic::Action::Surface(action));
            }
            Message::BackUpNow => {
                if let Some(state) = self.state.clone() {
                    return cosmic::task::future(
                        async move { Message::Done(units::run_now(&state)) },
                    );
                }
            }
            Message::Stop => {
                if let Some(state) = self.state.clone() {
                    return cosmic::task::future(
                        async move { Message::Done(units::stop_run(&state)) },
                    );
                }
            }
            Message::Done(Err(_)) => {
                cosmic_ext_log::error!("action-failed", "The applet's action did not work")
            }
            Message::Done(Ok(())) => {}
            Message::Clicked(token) => return launch(false, token),
            Message::Open { past } => {
                let launch = launch(past, None);
                let close = self
                    .popup
                    .map(|id| cosmic::task::message(cosmic::Action::Surface(destroy_popup(id))));
                return Task::batch([Some(launch), close].into_iter().flatten());
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let applet = &self.core.applet;
        let mood = summary::mood(&self.status, self.by, self.now);
        let size = applet.suggested_size(true);
        let padding = applet.suggested_padding(true);
        let mut handle = icon(mood);
        handle.symbolic = true;
        let picture = widget::icon(handle)
            .class(tint(mood))
            .width(Length::Fixed(f32::from(size.0)))
            .height(Length::Fixed(f32::from(size.1)));
        let have = self.popup;
        let press = move |offset: cosmic::iced::Vector, bounds: Rectangle| match have {
            Some(id) => Message::Surface(destroy_popup(id)),
            None => Message::Surface(app_popup::<Applet>(
                |_| Default::default(),
                move |state: &mut Applet| {
                    state.look();
                    let id = window::Id::unique();
                    state.popup = Some(id);
                    let parent = state.core.main_window_id().unwrap_or(window::Id::RESERVED);
                    let mut settings = state
                        .core
                        .applet
                        .get_popup_settings(parent, id, None, None, None);
                    settings.positioner.anchor_rect = Rectangle {
                        x: (bounds.x - offset.x) as i32,
                        y: (bounds.y - offset.y) as i32,
                        width: bounds.width as i32,
                        height: bounds.height as i32,
                    };
                    settings
                },
                Some(Box::new(|state: &Applet| {
                    Element::from(state.core.applet.popup_container(state.popup_view()))
                        .map(cosmic::Action::App)
                })),
            )),
        };
        let button = button::custom(picture)
            .class(theme::Button::AppletIcon)
            .padding([padding.1, padding.0])
            .name(APP_NAME)
            .on_press_with_rectangle(press);
        let content = applet.applet_tooltip::<Message>(
            button,
            APP_NAME,
            self.popup.is_some(),
            Message::Surface,
            None,
        );
        applet.autosize_window(content).into()
    }

    fn view_window(&self, _: window::Id) -> Element<'_, Message> {
        widget::space::vertical().height(0).into()
    }

    fn style(&self) -> Option<cosmic::iced::theme::Style> {
        Some(cosmic::applet::style())
    }
}

fn main() {
    cosmic_ext_log::start("cosmic-ext-canopus-applet", env!("CARGO_PKG_VERSION"));
    cosmic_ext_canopus::fl::init();
    backups_plan::clock::take_up();
    if cosmic::applet::run::<Applet>(()).is_err() {
        cosmic_ext_log::error!("applet-failed", "The applet stopped with an error");
        std::process::exit(1);
    }
}
