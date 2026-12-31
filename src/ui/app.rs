//! The window's loop: messages in, the model's work onto threads of its own.

use std::collections::HashMap;
use std::os::unix::fs::MetadataExt;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use backups_core::Time;
use cosmic::app::{Core, Task};
use cosmic::iced::core::keyboard::{Key, Modifiers, key::Named};
use cosmic::iced::event::{self, Event};
use cosmic::iced::futures::StreamExt;
use cosmic::iced::futures::channel::mpsc;
use cosmic::iced::{Subscription, keyboard};
use cosmic::widget::menu::{self, KeyBind};
use cosmic::widget::nav_bar;
use cosmic::widget::toaster::{self, Toast, ToastId, Toasts};
use cosmic::{Application, ApplicationExt, Element, widget};
use cosmic_launch::{CustomExecutable, Launcher};

use crate::engine::Engine;
use crate::keys::{self, Command};
use crate::model::*;
use crate::places::{self, Picked};
use crate::summary::Mood;
use crate::{fl, ui};
use cosmic_ext_parts::feedback::feedback_link;
use cosmic_ext_parts::menus::Menus;
use cosmic_ext_parts::{drawer, search};

use super::depth::{Depth, DepthMsg, time_key};
use super::hand::{Hand, HandMsg};
use super::keeping::keeping_id;
use super::more::More;
use super::scroll_to::ShowSection;

/// Two clicks on a row this close together open it.
const DOUBLE_CLICK: Duration = Duration::from_millis(450);

pub struct Flags {
    pub engine: Arc<Engine>,
    pub model: Model,
    /// Time stands still, for tests and screenshots.
    pub fixed_now: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drawer {
    Settings,
    About,
    Shortcuts,
    Apps,
}

/// What the sidebar takes of a wide window, with the space beside it.
const SIDEBAR_WIDTH: f32 = 302.0;
/// The narrowest the past backups are still of use with the drawer beside them: the list and the timeline.
const PAST_NEEDS: f32 = 560.0;
/// The same for the other pages, which are one column.
const PAGE_NEEDS: f32 = 440.0;
/// A field that has just been asked for takes the keyboard once it is drawn.
const DRAWN_AFTER: Duration = Duration::from_millis(30);
/// Longer than a field's word of an Escape and the key itself are apart, shorter than two presses.
const LEFT_BY_ESCAPE: Duration = Duration::from_millis(150);

/// How long a toast stays up.
const TOAST_FOR: Duration = Duration::from_secs(10);

/// A dropdown whose list is open: in the restore dialog the choice of one item or the one for all, on "What changed"
/// one of the two sides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChoiceMenu {
    One(usize),
    All,
    From,
    To,
}

#[derive(Clone, Debug)]
pub enum Message {
    ChoiceMenu(Option<ChoiceMenu>),
    /// Opens or closes a menu of one backup.
    More(Option<More>),
    /// An entry of such a menu.
    MorePick(Box<Msg>),
    ToastClose(ToastId),
    /// The magnifier of a narrow window.
    SearchButton,
    ToastUndo(ToastId),
    /// The time of the toast of this number is up.
    ToastExpired(u64, ToastId),
    Model(Msg),
    Command(Command),
    Key {
        key: Key,
        modifiers: Modifiers,
        captured: bool,
    },
    /// A click on a row of the list on screen.
    Row(usize),
    CloseDrawer,
    ToggleDrawer(Drawer),
    /// A link to the settings, `keeping` when it is about what is kept.
    OpenSettings {
        keeping: bool,
    },
    Surface(cosmic::surface::Action<Message>),
    Link(String),
    CopyCommand(String),
    /// Shows or hides the list of backups in a narrow window.
    Timeline,
    Detail,
    Clock,
    /// Asks the repository's side how it stands.
    Status,
    /// A text field has the keyboard, or gave it up.
    TextFocus(bool),
    /// Asks how the runner is doing.
    Poll,
    /// Looks for disks again.
    Disks,
    /// Handing the recovery key to the password manager.
    Hand(HandMsg),
    Depth(DepthMsg),
    OpenPanelSettings,
    Nothing,
}

pub struct App {
    core: Core,
    pub model: Model,
    pub(super) engine: Arc<Engine>,
    fixed_now: bool,
    pub drawer: Option<Drawer>,
    pub about: cosmic::widget::about::About,
    pub keybinds: HashMap<KeyBind, MenuAction>,
    pub(crate) menus: Menus<Message>,
    pub search_id: widget::Id,
    /// The first field of the page for a server, and of the one for older backups.
    pub server_id: widget::Id,
    pub address_id: widget::Id,
    pub passphrase_id: widget::Id,
    /// The search box of a narrow window was asked for.
    pub search_asked: bool,
    pub passphrase_visible: bool,
    /// In a narrow window, the list of backups is what shows.
    pub timeline_open: bool,
    /// A program's own words about a trouble are shown.
    pub detail_open: bool,
    last_click: Option<(usize, Instant)>,
    /// When a backup last finished with the window open: the Overview's check draws itself from then.
    pub(super) finished: Option<Instant>,
    /// The start of the newest good backup as of when no run was on screen. A run that ends with another one made it.
    good_at_rest: Option<backups_core::Time>,
    pub window_width: f32,
    pub window_height: f32,
    pub choice_menu: Option<ChoiceMenu>,
    pub more: Option<More>,
    /// The main button of the dialog that is up.
    pub main_id: widget::Id,
    /// The field for a rule of the user's own.
    pub rule_id: widget::Id,
    pub password_id: widget::Id,
    /// The dialog whose main button was given the keyboard.
    focused: Option<Dialog>,
    toasts: Toasts<Message>,
    /// Counts what was said, so that the timer of an earlier toast does not take down a later one.
    said: u64,
    pub(super) hand: Hand,
    /// Keys go into a text field.
    typing: bool,
    /// When a field last gave up the keyboard.
    field_left: Option<Instant>,
    /// The sidebar.
    nav: nav_bar::Model,
    /// The past in perspective, only while it is on screen.
    pub(super) depth: Option<Depth>,
}

/// The sidebar's rows.
fn nav() -> nav_bar::Model {
    let mut nav = nav_bar::Model::default();
    for (page, name, icon) in [
        (Page::Overview, fl!("nav-overview"), "user-home-symbolic"),
        (
            Page::Past,
            fl!("past-backups"),
            "document-open-recent-symbolic",
        ),
        (Page::BackedUp, fl!("nav-backed-up"), "view-list-symbolic"),
    ] {
        nav.insert()
            .text(name)
            .icon(widget::icon::from_name(icon))
            .data(page);
    }
    nav
}

/// A dialog with a main button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dialog {
    Preview,
    Choose,
    Result,
    AskUndo,
    Ask,
    Delete,
    Rule,
    /// Another program's backups.
    Other,
    Skipped,
    Key,
    Password,
    Repair,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MenuAction(pub Command);

impl menu::Action for MenuAction {
    type Message = Message;

    fn message(&self) -> Message {
        Message::Command(self.0)
    }
}

fn now() -> Time {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    Time::from_secs(since.as_secs() as i64)
}

fn about() -> cosmic::widget::about::About {
    let repository = env!("CARGO_PKG_REPOSITORY");
    cosmic::widget::about::About::default()
        .name(crate::APP_NAME)
        .icon(widget::icon::from_svg_bytes(
            include_bytes!("../../res/dev.kuiperbelt.Canopus.svg").as_slice(),
        ))
        .version(env!("CARGO_PKG_VERSION"))
        .author("Preston Brown")
        .comments(fl!("powered-by"))
        .license(env!("CARGO_PKG_LICENSE"))
        .license_url("https://spdx.org/licenses/GPL-3.0-or-later.html")
        .links([
            (fl!("about-repository"), repository.to_owned()),
            (
                fl!("about-feedback"),
                feedback_link("backups", env!("CARGO_PKG_VERSION")),
            ),
            (fl!("about-borg"), "https://www.borgbackup.org".to_owned()),
        ])
}

impl Application for App {
    type Executor = cosmic::executor::Default;
    type Flags = Flags;
    type Message = Message;
    const APP_ID: &'static str = crate::APP_ID;

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(core: Core, flags: Flags) -> (Self, Task<Message>) {
        let keybinds = keys::table()
            .into_iter()
            .map(|(command, bind)| (bind, MenuAction(command)))
            .collect();
        let (menus, menu_actions) = Menus::new("backups-menu");
        let good_at_rest = flags
            .model
            .backups
            .status
            .last_good
            .as_ref()
            .map(|g| g.time);
        let mut app = App {
            core,
            model: flags.model,
            engine: flags.engine,
            fixed_now: flags.fixed_now,
            drawer: None,
            about: about(),
            keybinds,
            menus,
            search_id: widget::Id::new("search"),
            server_id: widget::Id::new("server"),
            address_id: widget::Id::new("address"),
            passphrase_id: widget::Id::new("passphrase"),
            search_asked: false,
            passphrase_visible: false,
            timeline_open: false,
            detail_open: false,
            last_click: None,
            finished: None,
            good_at_rest,
            window_width: 1100.0,
            window_height: 720.0,
            choice_menu: None,
            more: None,
            main_id: widget::Id::new("main"),
            rule_id: widget::Id::new("rule"),
            password_id: widget::Id::new("server-password"),
            focused: None,
            toasts: Toasts::new(Message::ToastClose),
            said: 0,
            hand: Hand::default(),
            typing: false,
            field_left: None,
            nav: nav(),
            depth: None,
        };
        app.sync_nav();
        app.set_header_title(String::new());
        let title = match app.core.main_window_id() {
            Some(id) => app.set_window_title(crate::APP_NAME.into(), id),
            None => Task::none(),
        };
        let engine = app.engine.clone();
        // Staging folders a crash left behind.
        std::thread::spawn(move || engine.restorer().clean_up());
        let effects = app.model.start();
        let start = app.perform(effects);
        cosmic_ext_log::debug!("window-ready", "The window started");
        let poll = Task::done(cosmic::Action::App(Message::Poll));
        let manager = ui::hand::look();
        (
            app,
            Task::batch([menu_actions, title, start, poll, manager]),
        )
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        let work = self.handle(message);
        Task::batch([work, self.sync_depth()])
    }

    fn nav_model(&self) -> Option<&nav_bar::Model> {
        self.model.page().map(|_| &self.nav)
    }

    fn on_nav_select(&mut self, id: nav_bar::Id) -> Task<Message> {
        match self.nav.data::<Page>(id).copied() {
            Some(page) => self.update(Message::Model(Msg::Page(page))),
            None => Task::none(),
        }
    }

    fn on_close_requested(&self, id: cosmic::iced::window::Id) -> Option<Message> {
        self.menus.closed(id);
        None
    }

    fn on_window_resize(&mut self, id: cosmic::iced::window::Id, width: f32, height: f32) {
        if self.core.main_window_id() == Some(id) {
            self.window_width = width;
            self.window_height = height;
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut all = vec![
            event::listen_with(|event, status, _| match event {
                Event::Window(cosmic::iced::window::Event::Focused) => {
                    Some(Message::Hand(HandMsg::Focused(true)))
                }
                Event::Window(cosmic::iced::window::Event::Unfocused) => {
                    Some(Message::Hand(HandMsg::Focused(false)))
                }
                Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
                    Some(Message::Key {
                        key,
                        modifiers,
                        captured: status == event::Status::Captured,
                    })
                }
                _ => None,
            }),
            cosmic::iced::time::every(Duration::from_secs(30)).map(|_| Message::Clock),
        ];
        // A disk may be plugged in while the page that lists them is open.
        if self.model.screen == Screen::Setup {
            all.push(cosmic::iced::time::every(Duration::from_secs(2)).map(|_| Message::Disks));
        }
        if self.model.page().is_some() || self.model.screen == Screen::New {
            all.push(cosmic::iced::time::every(Duration::from_secs(2)).map(|_| Message::Poll));
        }
        if self.model.may_wait() {
            all.push(
                cosmic::iced::time::every(Duration::from_millis(500)).map(|_| Message::Status),
            );
        }
        Subscription::batch(all)
    }

    fn header_start(&self) -> Vec<Element<'_, Message>> {
        ui::view::header_start(self)
    }

    fn header_center(&self) -> Vec<Element<'_, Message>> {
        ui::view::header_center(self)
    }

    fn header_end(&self) -> Vec<Element<'_, Message>> {
        ui::view::header_end(self)
    }

    fn dialog(&self) -> Option<Element<'_, Message>> {
        if self.model.password.is_some() || self.model.setup.repair_ask {
            return Some(ui::setup::dialog(self));
        }
        if self.model.backups.ask.is_some()
            || self.model.backups.delete.is_some()
            || self.model.backups.rule.is_some()
            || self.model.backups.other_open.is_some()
            || self.skipped_up()
            || self.key_asked()
        {
            return ui::dialogs::dialog(self);
        }
        if self.model.restore.is_some() {
            return Some(ui::restore::dialog(self));
        }
        // In the versions of a file the preview is part of the page.
        (self.model.screen != Screen::Versions && self.model.preview.is_some())
            .then(|| ui::view::preview_dialog(self))
    }

    fn view(&self) -> Element<'_, Message> {
        let content = toaster::toaster(&self.toasts, ui::view::content(self));
        let open = self.drawer.map(|which| ui::view::drawer(self, which));
        drawer::with(content, open, drawer::place(self.room(), self.needs()))
    }
}

impl App {
    /// After a new status: whether a run has just ended with a backup made and nothing wrong. A run that was stopped
    /// leaves the newest backup as it was.
    fn note_finished(&mut self, before: Mood) {
        let mood = self.model.overview().mood;
        if mood == Mood::Running {
            return;
        }
        let good = self.model.backups.status.last_good.as_ref().map(|g| g.time);
        if before == Mood::Running && mood == Mood::Fine && good != self.good_at_rest {
            self.finished = Some(Instant::now());
        }
        self.good_at_rest = good;
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Depth(msg) => self.depth_message(msg),
            Message::Model(msg) => {
                if let Msg::Backups(BackupsMsg::Status {
                    status,
                    theirs_on,
                    theirs_last,
                    theirs_every,
                    free,
                    unread,
                }) = &msg
                    && **status == self.model.backups.status
                    && *theirs_on == self.model.backups.theirs_on
                    && *theirs_last == self.model.backups.theirs_last
                    && *theirs_every == self.model.backups.theirs_every
                    && *free == self.model.backups.free
                    && *unread == self.model.backups.unread
                {
                    return Task::none();
                }
                if let Msg::Backups(BackupsMsg::Others {
                    rivals,
                    vorta_stopped,
                    disk_tool,
                }) = &msg
                    && *disk_tool == self.model.backups.disk_tool
                    && *rivals == self.model.backups.rivals
                    && *vorta_stopped == self.model.backups.vorta_stopped
                {
                    return Task::none();
                }
                if matches!(msg, Msg::New(NewMsg::Prepared { .. })) {
                    self.hand.fresh();
                }
                let screen = self.model.screen;
                let setup_page = self.setup_page();
                self.detail_open &= !matches!(msg, Msg::Updated(_) | Msg::Connected { .. });
                // A field that goes away never says that it lost the keyboard.
                let submitted = matches!(msg, Msg::SubmitPassphrase);
                let asked = self.model.restore.is_some();
                if matches!(msg, Msg::Search(SearchMsg::Close)) {
                    self.search_asked = false;
                }
                if matches!(msg, Msg::Restore(_) | Msg::Compare(_)) {
                    self.choice_menu = None;
                }
                let before = matches!(msg, Msg::Backups(BackupsMsg::Status { .. }))
                    .then(|| self.model.overview().mood);
                let effects = self.model.update(msg);
                if let Some(before) = before {
                    self.note_finished(before);
                }
                let dialog = !asked && self.model.restore.is_some();
                if submitted
                    || dialog
                    || screen != self.model.screen && self.model.screen != Screen::Search
                {
                    self.typing = false;
                }
                // "Change…" in Settings leads to another page, which the drawer would cover.
                if screen != Screen::Setup && self.model.screen == Screen::Setup {
                    self.close_drawer();
                }
                if !self.searchable() {
                    self.search_asked = false;
                }
                self.sync_nav();
                let apps = self.follow_apps();
                let work = Task::batch([self.perform(effects), apps]);
                let field = self.enter_setup_page(setup_page);
                Task::batch([work, field, self.move_focus()])
            }
            Message::More(open) => {
                self.more = open.filter(|menu| self.more != Some(*menu));
                let Some(menu) = self.more else {
                    return Task::none();
                };
                // The keyboard goes to the menu. A right click picks its row first.
                let focus = drawn().chain(widget::button::focus(self.main_id.clone()));
                match menu {
                    More::Row(id) => {
                        let pick = Msg::Browse(BrowseMsg::PickArchive(id));
                        Task::batch([self.update(Message::Model(pick)), focus])
                    }
                    More::Heading => focus,
                }
            }
            Message::MorePick(msg) => {
                self.more = None;
                self.update(Message::Model(*msg))
            }
            Message::ChoiceMenu(open) => {
                self.choice_menu = open.filter(|menu| self.choice_menu != Some(*menu));
                Task::none()
            }
            Message::ToastClose(id) => {
                self.toasts.remove(id);
                Task::none()
            }
            Message::ToastUndo(id) => {
                self.toasts.remove(id);
                self.command(Command::Undo)
            }
            Message::ToastExpired(said, id) => {
                if said == self.said {
                    self.toasts.remove(id);
                }
                Task::none()
            }
            Message::Status => {
                let status = self.engine.status();
                let shown = &self.model.status;
                // Only what is on screen is worth drawing again.
                if status.waiting == shown.waiting && status.asked == shown.asked {
                    return Task::none();
                }
                let effects = self.model.update(Msg::Status(status));
                self.perform(effects)
            }
            Message::Command(command) => self.command(command),
            Message::Key {
                key,
                modifiers,
                captured,
            } => self.key(key, modifiers, captured),
            Message::Row(n) => {
                let again = self
                    .last_click
                    .is_some_and(|(row, at)| row == n && at.elapsed() < DOUBLE_CLICK);
                self.last_click = (!again).then(|| (n, Instant::now()));
                let msg = match (self.model.screen, again) {
                    (Screen::Search, false) => Msg::Search(SearchMsg::Point(n)),
                    (Screen::Search, true) => Msg::Search(SearchMsg::Open(n)),
                    (_, false) => Msg::Browse(BrowseMsg::Point(n)),
                    (_, true) => Msg::Browse(BrowseMsg::Open(n)),
                };
                self.update(Message::Model(msg))
            }
            Message::CloseDrawer => {
                self.close_drawer();
                Task::none()
            }
            Message::ToggleDrawer(drawer) if self.drawer == Some(drawer) => {
                self.close_drawer();
                Task::none()
            }
            Message::ToggleDrawer(Drawer::Settings) => self.open_settings(false),
            Message::ToggleDrawer(drawer) => {
                self.close_drawer();
                self.drawer = Some(drawer);
                self.follow_apps()
            }
            Message::CopyCommand(command) => Task::batch([
                cosmic::iced::clipboard::write(command),
                self.say(Some(Notice {
                    text: fl!("apps-copied"),
                    undo: false,
                })),
            ]),
            Message::OpenSettings { keeping } => self.open_settings(keeping),
            Message::SearchButton => self.open_search(),
            Message::Surface(action) => {
                self.menus.send(action);
                Task::none()
            }
            Message::Link(url) => {
                if let Err(e) = open::that_detached(url) {
                    cosmic_ext_log::error!(
                        "browser-failed",
                        "The web page could not be opened: {:?}",
                        e.kind()
                    );
                }
                Task::none()
            }
            Message::Timeline => {
                self.timeline_open = !self.timeline_open;
                Task::none()
            }
            Message::Detail => {
                self.detail_open = !self.detail_open;
                Task::none()
            }
            Message::Clock => {
                backups_plan::clock::take_up();
                if !self.fixed_now {
                    self.model.now = now();
                }
                Task::none()
            }
            Message::TextFocus(on) => {
                self.typing = on;
                if !on {
                    self.field_left = Some(Instant::now());
                }
                Task::none()
            }
            Message::Disks => self.perform(vec![Effect::Backups(Work::Disks)]),
            Message::Poll => {
                let theirs = self.model.watched();
                let set = self.model.backups.set.as_ref();
                let place = set.map(|s| Box::new(s.place.clone()));
                self.perform(vec![Effect::Backups(Work::Poll { theirs, place })])
            }
            Message::Hand(msg) => self.hand_message(msg),
            Message::OpenPanelSettings => open_program("cosmic-settings panel-applet", Vec::new()),
            Message::Nothing => Task::none(),
        }
    }

    /// Each piece of work runs on its own thread and reports back as messages.
    pub(super) fn perform(&mut self, effects: Vec<Effect>) -> Task<Message> {
        Task::batch(effects.into_iter().map(|effect| match effect {
            Effect::ChooseFolder(wanted) => choose_folder(wanted),
            Effect::Backups(Work::ChooseRoot) => choose_folder(FolderFor::Root),
            Effect::Backups(Work::ChooseKeyFile) => choose_key_file(),
            Effect::Backups(Work::OpenFiles) => {
                open_program("cosmic-files", vec!["--network".into()])
            }
            Effect::Backups(Work::OpenVorta) => open_program("vorta", Vec::new()),
            Effect::Backups(Work::OpenProgram(program, install)) => {
                use backups_import::{Install, PIKA_ID, Program};
                match (program, install) {
                    (Program::Pika, Install::Package) => open_program("pika-backup", Vec::new()),
                    (Program::Pika, Install::Flatpak) => {
                        open_program("flatpak", vec!["run".into(), PIKA_ID.into()])
                    }
                    (Program::DejaDup, Install::Package) => open_program("deja-dup", Vec::new()),
                    (Program::DejaDup, Install::Flatpak) => {
                        open_program("flatpak", vec!["run".into(), "org.gnome.DejaDup".into()])
                    }
                    _ => Task::none(),
                }
            }
            Effect::Backups(Work::OpenDisks(uuid)) => {
                let args = uuid.map_or_else(Vec::new, |uuid| {
                    vec!["--block-device".into(), format!("/dev/disk/by-uuid/{uuid}")]
                });
                open_program("gnome-disks", args)
            }
            Effect::Backups(Work::CopyText(text)) => cosmic::iced::clipboard::write(text),
            Effect::Backups(Work::Copy(note)) => self.copy_note(note),
            Effect::Toast(notice) => self.say(notice),
            Effect::OpenFolder(folder) => {
                if let Err(e) = open::that_detached(folder) {
                    cosmic_ext_log::error!(
                        "file-manager-failed",
                        "The folder could not be opened: {:?}",
                        e.kind()
                    );
                }
                Task::none()
            }
            effect => {
                let engine = self.engine.clone();
                let (send, receive) = mpsc::unbounded();
                std::thread::spawn(move || {
                    engine.run(effect, &mut |msg| {
                        let _ = send.unbounded_send(msg);
                    });
                });
                Task::run(receive.map(Message::Model), cosmic::Action::App)
            }
        }))
    }

    /// Takes down the toast there is, and puts up this one.
    /// The sidebar's selection follows the page.
    fn sync_nav(&mut self) {
        let page = self.model.page();
        let id = self
            .nav
            .iter()
            .find(|id| self.nav.data::<Page>(*id).copied() == page);
        if let Some(id) = id {
            self.nav.activate(id);
        }
    }

    pub(super) fn say(&mut self, notice: Option<Notice>) -> Task<Message> {
        self.toasts = Toasts::new(Message::ToastClose);
        self.said += 1;
        let Some(notice) = notice else {
            return Task::none();
        };
        let mut toast = Toast::new(notice.text).duration(TOAST_FOR);
        if notice.undo {
            toast = toast.action(fl!("undo"), Message::ToastUndo);
        }
        let said = self.said;
        self.toasts.push(toast).map(move |message| {
            cosmic::Action::App(match message {
                Message::ToastClose(id) => Message::ToastExpired(said, id),
                other => other,
            })
        })
    }

    /// The preview lies over the list; on the page of a file's versions it is part of the page.
    fn preview_up(&self) -> bool {
        self.model.screen != Screen::Versions && self.model.preview.is_some()
    }

    pub(super) fn has_dialog(&self) -> bool {
        // One of restoring has no main button while it cannot start or is under way.
        self.model.restore.is_some() || self.dialog_kind().is_some()
    }

    fn dialog_kind(&self) -> Option<Dialog> {
        if self.model.password.is_some() {
            return Some(Dialog::Password);
        }
        if self.model.setup.repair_ask {
            return Some(Dialog::Repair);
        }
        match &self.model.restore {
            Some(restore) => match restore.stage {
                Stage::Choosing => restore.can_start().then_some(Dialog::Choose),
                Stage::Done(_) | Stage::Undone(_) | Stage::Failed(_) => Some(Dialog::Result),
                Stage::AskUndo(..) => Some(Dialog::AskUndo),
                Stage::Running(_) | Stage::Undoing(_) => None,
            },
            None if self.model.backups.ask.is_some() => Some(Dialog::Ask),
            None if self.model.backups.delete.is_some() => Some(Dialog::Delete),
            None if self.model.backups.rule.is_some() => Some(Dialog::Rule),
            None if self.model.backups.other_open.is_some() => Some(Dialog::Other),
            None if self.skipped_up() => Some(Dialog::Skipped),
            None if self.key_asked() => Some(Dialog::Key),
            None => self.preview_up().then_some(Dialog::Preview),
        }
    }

    /// A dialog's main button gets the keyboard when the dialog opens.
    fn move_focus(&mut self) -> Task<Message> {
        if !self.has_dialog() {
            self.focused = None;
            return Task::none();
        }
        match self.dialog_kind() {
            // Not again for the same dialog: that would take the keyboard from what the user went to.
            Some(kind) if self.focused != Some(kind) => {
                self.focused = Some(kind);
                match kind {
                    Dialog::Rule => widget::button::focus(self.rule_id.clone()),
                    Dialog::Password => focus_once_drawn(self.password_id.clone()),
                    _ => widget::button::focus(self.main_id.clone()),
                }
            }
            _ => Task::none(),
        }
    }

    /// The dialog of what is skipped, on the second page of setting up.
    fn skipped_up(&self) -> bool {
        self.model.new.as_ref().is_some_and(|n| n.skipped_open)
    }

    /// Whether the last step asks to save the recovery key first.
    fn key_asked(&self) -> bool {
        self.model.new.as_ref().is_some_and(|n| n.ask_key)
    }

    /// Enter presses the main button of the dialog that is up.
    fn enter(&mut self) -> Task<Message> {
        if self.model.password.is_some() {
            return self.update(Message::Model(Msg::Setup(SetupMsg::SignIn)));
        }
        // Not without a press: it disconnects servers.
        if self.model.setup.repair_ask {
            return self.update(Message::Model(Msg::Setup(SetupMsg::Repair(false))));
        }
        // Enter never removes backups for good.
        if self.model.backups.ask.is_some() {
            return self.update(Message::Model(Msg::Backups(BackupsMsg::ConfirmKeep(false))));
        }
        if self.model.backups.delete.is_some() {
            return self.update(Message::Model(Msg::Backups(BackupsMsg::Delete(false))));
        }
        if self.model.backups.rule.is_some() {
            return self.update(Message::Model(Msg::Backups(BackupsMsg::SaveRule)));
        }
        if let Some(program) = self.model.backups.other_open {
            let msg = match program {
                backups_import::Program::Vorta => BackupsMsg::OpenVorta,
                backups_import::Program::Borgmatic => BackupsMsg::ShowOther(None),
                program => BackupsMsg::OpenProgram(program),
            };
            return self.update(Message::Model(Msg::Backups(msg)));
        }
        if self.skipped_up() {
            return self.update(Message::Model(Msg::New(NewMsg::ShowSkipped)));
        }
        // Enter never starts without the key.
        if self.key_asked() {
            return self.update(Message::Model(Msg::Backups(BackupsMsg::SaveKey)));
        }
        let msg = match self.model.restore.as_ref().map(|r| &r.stage) {
            Some(Stage::Choosing) => Msg::Restore(RestoreMsg::Start),
            Some(Stage::Done(_) | Stage::Undone(_) | Stage::Failed(_)) => {
                Msg::Restore(RestoreMsg::Close)
            }
            Some(Stage::AskUndo(..)) => Msg::Restore(RestoreMsg::UndoEdited(false)),
            Some(Stage::Running(_) | Stage::Undoing(_)) => return Task::none(),
            None => Msg::Restore(RestoreMsg::Ask),
        };
        self.update(Message::Model(msg))
    }

    pub(super) fn command(&mut self, command: Command) -> Task<Message> {
        use Command::*;
        let screen = self.model.screen;
        let msg = match command {
            OtherBackups => Some(Msg::Setup(SetupMsg::Show)),
            BringFiles => Some(Msg::Bring(BringMsg::Start)),
            Close | Quit => {
                return match self.core.main_window_id() {
                    Some(id) => cosmic::iced::window::close(id),
                    None => cosmic::iced::exit(),
                };
            }
            Find => return self.open_search(),
            SelectAll => (screen == Screen::Browse).then_some(Msg::Browse(BrowseMsg::SelectAll)),
            DeleteBackup => {
                let shown = self.model.shown_to_delete();
                shown.map(|id| Msg::Backups(BackupsMsg::DeleteAsk(id)))
            }
            Hidden => Some(Msg::ShowHidden(!self.model.settings.show_hidden)),
            History3d => {
                self.model.settings.history_3d = !self.model.settings.history_3d;
                return self.perform(vec![Effect::Save(self.model.to_save())]);
            }
            Settings => return self.update(Message::ToggleDrawer(Drawer::Settings)),
            InstalledApps => return self.update(Message::ToggleDrawer(Drawer::Apps)),
            WhatChanged => self
                .model
                .browse
                .archive
                .filter(|_| screen == Screen::Browse)
                .map(|id| Msg::Compare(CompareMsg::Open(id))),
            Shortcuts => return self.update(Message::ToggleDrawer(Drawer::Shortcuts)),
            About => return self.update(Message::ToggleDrawer(Drawer::About)),
            Up | Down => {
                let by = if command == Up { -1 } else { 1 };
                let msg = match screen {
                    Screen::Browse => Msg::Browse(BrowseMsg::Move(by)),
                    Screen::Versions => Msg::Versions(VersionsMsg::Move(by)),
                    Screen::Compare => Msg::Compare(CompareMsg::Move(by)),
                    Screen::Search => Msg::Search(SearchMsg::Move(by)),
                    _ => return Task::none(),
                };
                let work = self.update(Message::Model(msg));
                let scroll = drawn().chain(cosmic::iced::advanced::widget::operate(
                    ShowSection::marked(),
                ));
                return Task::batch([work, scroll]);
            }
            Open => match screen {
                Screen::Browse => Some(Msg::Browse(BrowseMsg::OpenCursor)),
                Screen::Search => Some(Msg::Search(SearchMsg::OpenCursor)),
                Screen::Compare => Some(Msg::Compare(CompareMsg::ShowCursor)),
                _ => None,
            },
            Parent => match screen {
                Screen::Browse => Some(Msg::Browse(BrowseMsg::Up)),
                Screen::Versions => Some(Msg::Versions(VersionsMsg::Back)),
                Screen::Compare => Some(Msg::Compare(CompareMsg::Back)),
                _ => None,
            },
            Check => (screen == Screen::Browse).then_some(Msg::Browse(BrowseMsg::ToggleCursor)),
            Preview if self.model.preview.is_some() && screen != Screen::Versions => {
                Some(Msg::ClosePreview)
            }
            Preview => match screen {
                Screen::Browse => Some(Msg::Browse(BrowseMsg::Preview)),
                Screen::Search => Some(Msg::Search(SearchMsg::Preview)),
                _ => None,
            },
            Versions => (screen == Screen::Browse).then_some(Msg::Browse(BrowseMsg::Versions)),
            Earlier => (screen == Screen::Browse).then_some(Msg::Browse(BrowseMsg::Earlier)),
            Later => (screen == Screen::Browse).then_some(Msg::Browse(BrowseMsg::Later)),
            ShowInFiles => Some(Msg::Browse(BrowseMsg::ShowInFiles)),
            Restore => Some(Msg::Restore(RestoreMsg::Ask)),
            Undo => Some(Msg::Restore(RestoreMsg::Undo)),
            ReadAgain => (self.model.library.is_some() && self.model.reading.running.is_none())
                .then_some(Msg::ReadAgain),
        };
        match msg {
            Some(msg) => self.update(Message::Model(msg)),
            None => Task::none(),
        }
    }

    fn key(&mut self, key: Key, modifiers: Modifiers, captured: bool) -> Task<Message> {
        if key == Key::Named(Named::Escape) {
            return self.escape(captured);
        }
        // A text field or a focused button had it.
        if captured {
            return Task::none();
        }
        if !self.typing
            && !self.has_dialog()
            && self.depth.is_some()
            && let Some(msg) = time_key(&key, modifiers)
        {
            return self.depth_message(msg);
        }
        let Some(command) = keys::command(&key, modifiers) else {
            return Task::none();
        };
        // In a text field, letters, Space and Backspace are text. The arrows still move through the results.
        if self.typing
            && !(modifiers.control() || modifiers.alt())
            && !matches!(command, Command::Up | Command::Down | Command::ReadAgain)
        {
            return Task::none();
        }
        // With a dialog up, only its own keys work.
        if self.has_dialog() {
            let preview = self.model.restore.is_none();
            return match command {
                Command::Open => self.enter(),
                Command::Undo if !preview => self.command(command),
                Command::Preview | Command::Restore if preview => self.command(command),
                _ => Task::none(),
            };
        }
        self.command(command)
    }

    /// Which page of setting up is on screen.
    fn setup_page(&self) -> Option<(Option<usize>, Part, bool)> {
        let setup = &self.model.setup;
        (self.model.screen == Screen::Setup).then(|| (setup.chosen, setup.part, setup.asks_key()))
    }

    /// Another page of setting up than `before`: its first field gets the keyboard.
    fn enter_setup_page(&mut self, before: Option<(Option<usize>, Part, bool)>) -> Task<Message> {
        let now = self.setup_page();
        if now == before {
            return Task::none();
        }
        // The field that had the keyboard is gone with its page.
        let id = match now {
            Some((None, Part::Server, _)) => self.server_id.clone(),
            Some((None, Part::Continue, _)) => self.address_id.clone(),
            Some((_, _, true)) => self.passphrase_id.clone(),
            _ => {
                self.typing = false;
                return Task::none();
            }
        };
        self.typing = true;
        focus_once_drawn(id)
    }

    /// The search box is on the past backups: goes there, opens the box of a narrow window and gives it the keyboard.
    fn open_search(&mut self) -> Task<Message> {
        let go = match self.model.page() {
            Some(Page::Past) | None => Task::none(),
            Some(_) => self.update(Message::Model(Msg::Page(Page::Past))),
        };
        if !self.searchable() {
            return go;
        }
        self.search_asked = true;
        go.chain(focus_once_drawn(self.search_id.clone()))
    }

    /// Whether there are backups on screen to search.
    pub(super) fn searchable(&self) -> bool {
        self.model.library.is_some()
            && matches!(
                self.model.screen,
                Screen::Browse | Screen::Versions | Screen::Search | Screen::Compare
            )
    }

    /// Where the search box is in this window.
    pub(super) fn search_form(&self) -> search::Form {
        let open = self.search_asked || !self.model.search.text.is_empty();
        search::form(self.window_width, open)
    }

    /// Keeps the list of apps the one of the backup on screen.
    fn follow_apps(&mut self) -> Task<Message> {
        if self.drawer != Some(Drawer::Apps) {
            return Task::none();
        }
        if !self.searchable() {
            self.close_drawer();
            return Task::none();
        }
        let effects = self.model.read_apps();
        self.perform(effects)
    }

    fn close_drawer(&mut self) {
        self.model.close_apps();
        // A field that goes away never says that it lost the keyboard.
        if self.drawer.take() == Some(Drawer::Settings) {
            self.typing = false;
        }
    }

    fn open_settings(&mut self, keeping: bool) -> Task<Message> {
        self.drawer = Some(Drawer::Settings);
        let work = self.update(Message::Model(Msg::OpenSettings));
        if !keeping {
            return work;
        }
        let scroll = drawn().chain(cosmic::iced::advanced::widget::operate(ShowSection::new(
            keeping_id(),
        )));
        Task::batch([work, scroll])
    }

    /// The width the page and the drawer have together.
    fn room(&self) -> f32 {
        let sidebar = self.model.page().is_some() && !self.core.is_condensed();
        self.window_width - if sidebar { SIDEBAR_WIDTH } else { 0.0 }
    }

    /// The narrowest the page on screen should get beside the drawer.
    fn needs(&self) -> f32 {
        match self.model.screen {
            Screen::Browse | Screen::Versions | Screen::Search | Screen::Compare => PAST_NEEDS,
            _ => PAGE_NEEDS,
        }
    }

    /// The width the page has.
    pub(super) fn page_width(&self) -> f32 {
        drawer::content_room(self.room(), self.needs(), self.drawer.is_some())
    }

    /// Whether the page has to put things under one another.
    pub(super) fn narrow(&self) -> bool {
        self.core.is_condensed() || self.page_width() < 520.0
    }

    /// Whether this Escape is spent on leaving a field. The field gives the keyboard up by itself and says so
    /// just before the key arrives here.
    fn leaves_field(&mut self) -> bool {
        let left = self.field_left.take();
        std::mem::take(&mut self.typing) || left.is_some_and(|at| at.elapsed() < LEFT_BY_ESCAPE)
    }

    fn escape(&mut self, captured: bool) -> Task<Message> {
        if self.menus.escape(captured) {
            return Task::none();
        }
        if self.choice_menu.take().is_some() || self.more.take().is_some() {
            return Task::none();
        }
        let model = &self.model;
        let msg = if model.password.is_some() {
            Msg::Setup(SetupMsg::PasswordClose)
        } else if model.setup.repair_ask {
            Msg::Setup(SetupMsg::Repair(false))
        } else if model.backups.ask.is_some() {
            Msg::Backups(BackupsMsg::ConfirmKeep(false))
        } else if model.backups.delete.is_some() {
            Msg::Backups(BackupsMsg::Delete(false))
        } else if model.backups.rule.is_some() {
            Msg::Backups(BackupsMsg::CloseRule)
        } else if model.backups.other_open.is_some() {
            Msg::Backups(BackupsMsg::ShowOther(None))
        } else if model.new.as_ref().is_some_and(|n| n.skipped_open) {
            Msg::New(NewMsg::ShowSkipped)
        } else if model.new.as_ref().is_some_and(|n| n.ask_key) {
            Msg::New(NewMsg::CloseKeyAsk)
        } else if model.restore.is_some() {
            Msg::Restore(RestoreMsg::Cancel)
        } else if model.screen != Screen::Versions && model.preview.is_some() {
            Msg::ClosePreview
        } else if self.drawer.is_some() {
            if self.drawer == Some(Drawer::Settings) && self.leaves_field() {
                return Task::none();
            }
            return self.update(Message::CloseDrawer);
        } else if model.screen == Screen::Browse && matches!(self.search_form(), search::Form::Line)
        {
            // An empty box of a narrow window.
            self.search_asked = false;
            return Task::none();
        } else if matches!(model.screen, Screen::Setup | Screen::New) && self.leaves_field() {
            return Task::none();
        } else {
            let model = &self.model;
            let busy = model.setup.connecting.is_some() || model.setup.probing.is_some();
            match model.screen {
                Screen::Setup if busy => Msg::Setup(SetupMsg::Cancel),
                Screen::Versions => Msg::Versions(VersionsMsg::Back),
                Screen::Compare => Msg::Compare(CompareMsg::Back),
                Screen::Search => Msg::Search(SearchMsg::Close),
                Screen::Setup => Msg::Setup(SetupMsg::Back),
                Screen::New => Msg::New(NewMsg::Back),
                Screen::Bring if model.bring.as_ref().is_some_and(|b| b.end.is_none()) => {
                    Msg::Bring(BringMsg::Back)
                }
                Screen::Browse if !model.browse.checked.is_empty() => Msg::Browse(BrowseMsg::Clear),
                Screen::Browse if self.depth.is_some() => {
                    return self.depth_message(DepthMsg::Back);
                }
                _ => return Task::none(),
            }
        };
        self.update(Message::Model(msg))
    }
}

/// Over once what was asked for is on screen.
fn drawn() -> Task<Message> {
    cosmic::task::future(async {
        tokio::time::sleep(DRAWN_AFTER).await;
        Message::Nothing
    })
}

/// Gives a field the keyboard once it is on screen.
fn focus_once_drawn(id: widget::Id) -> Task<Message> {
    drawn().chain(widget::text_input::focus(id))
}

/// The desktop's file chooser.
fn choose_folder(wanted: FolderFor) -> Task<Message> {
    Task::perform(
        async move {
            let title = match wanted {
                FolderFor::Repository => fl!("choose-repository"),
                FolderFor::RestoreInto => fl!("choose-destination"),
                FolderFor::Place => fl!("choose-backup-folder"),
                FolderFor::Root => fl!("choose-root"),
            };
            let chosen = cosmic::dialog::file_chooser::open::Dialog::new()
                .title(title)
                .open_folder()
                .await
                .ok()?;
            let path = chosen.url().to_file_path().ok()?;
            // A folder for backups may be on a server: looking at it can take a while.
            tokio::task::spawn_blocking(move || chosen_folder(wanted, path))
                .await
                .ok()
        },
        |msg| {
            cosmic::Action::App(match msg {
                Some(msg) => Message::Model(msg),
                None => Message::Nothing,
            })
        },
    )
}

/// What a picked folder comes to.
fn chosen_folder(wanted: FolderFor, path: std::path::PathBuf) -> Msg {
    let setup = |msg| Msg::Setup(msg);
    match wanted {
        FolderFor::RestoreInto => Msg::Restore(RestoreMsg::FolderChosen(path)),
        FolderFor::Root => Msg::Backups(BackupsMsg::RootChosen(path)),
        FolderFor::Place => setup(match places::picked(path) {
            Picked::Folder(folder) => SetupMsg::PlaceChosen {
                same_disk: same_disk(&folder),
                folder,
            },
            Picked::Server {
                folder,
                is_repository,
                others,
            } => SetupMsg::PlaceServer {
                folder,
                is_repository,
                others,
            },
            Picked::Refused(problem) => SetupMsg::Refused(problem),
        }),
        // The folder of the backups, or one that holds those of a computer.
        FolderFor::Repository => setup(match places::picked(path) {
            Picked::Folder(folder) => {
                let inside = (!places::is_repository(&folder))
                    .then(|| places::backups_in(&folder).into_iter().next())
                    .flatten();
                SetupMsg::FolderChosen(inside.unwrap_or(folder))
            }
            Picked::Server {
                folder,
                is_repository,
                others,
            } => {
                let inside = others.first().filter(|_| !is_repository);
                let name = inside.map_or("", String::as_str);
                SetupMsg::Address(folder.location(name).url)
            }
            Picked::Refused(problem) => SetupMsg::Refused(problem),
        }),
    }
}

/// Whether `folder` is on the disk that holds the home folder.
fn same_disk(folder: &std::path::Path) -> bool {
    let device = |p: &std::path::Path| std::fs::metadata(p).map(|m| m.dev()).ok();
    let home = std::env::var_os("HOME").and_then(|h| device(h.as_ref()));
    home.is_some() && device(folder) == home
}

/// The desktop's dialog for a file to save the recovery key in.
fn choose_key_file() -> Task<Message> {
    Task::perform(
        async {
            let chosen = cosmic::dialog::file_chooser::save::Dialog::new()
                .title(fl!("save-key-title"))
                .file_name(fl!("key-file-name"))
                .save_file()
                .await
                .ok()?;
            chosen.url()?.to_file_path().ok()
        },
        |path| {
            cosmic::Action::App(match path {
                Some(path) => Message::Model(Msg::Backups(BackupsMsg::KeyFile(path))),
                None => Message::Nothing,
            })
        },
    )
}

/// Starts another program, such as Vorta, as the desktop would.
fn open_program(exec: &'static str, args: Vec<String>) -> Task<Message> {
    // On the app's own runtime: starting a program needs its reactor.
    cosmic::task::future(async move {
        let program = CustomExecutable::new(exec.to_owned(), exec.to_owned());
        let started = Launcher::new(&program).spawn_detached(&args).await;
        if started.is_err() {
            cosmic_ext_log::error!("program-failed", "A program could not be started");
        }
        Message::Nothing
    })
}
