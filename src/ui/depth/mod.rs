//! The past of a folder in perspective: a sheet for each state it was in, the newest in front, older ones behind it
//! toward the upper right. The front sheet is the list of the normal view.
//!
//! Exists only while it is on screen. `easel` makes the pictures of the sheets, `scene` moves them, `view` draws them from
//! one place, `film` hands the frames of a move to the compositor, `stage` is the widget.

mod easel;
mod film;
mod scene;
mod stage;
mod view;

use std::cell::RefCell;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use backups_core::{Archive, ArchiveId, BackupPath, Time};
use cosmic::app::Task;
use cosmic::iced::core::keyboard::{Key, Modifiers, key::Named};
use cosmic::iced::futures::StreamExt;
use cosmic::iced::futures::channel::mpsc;
use cosmic::iced::{Alignment, Border, Color, Length};
use cosmic::widget::{self, column, row};
use cosmic::{Element, Theme, theme};

use super::app::{App, Message};
use super::browse;
use super::style;
use crate::engine::Engine;
use crate::fl;
use crate::keys::Command;
use crate::model::*;
use crate::sheets::{Sheet, sheets};
use easel::{Easel, Subject};
use scene::Scene;

/// Below this size of the page there is no room for the sheets, and the list shows.
const LEAST_WIDTH: f32 = 600.0;
const LEAST_HEIGHT: f32 = 480.0;

#[derive(Clone, Copy, Debug)]
pub enum DepthMsg {
    /// Older by so many sheets; negative is newer.
    By(i32),
    To(usize),
    Oldest,
    /// The wheel moved the sheets.
    Moved,
    /// The sheets came to rest with this one in front.
    Arrived(usize),
    /// Out of the view.
    Back,
    /// Pictures are ready.
    Painted,
}

pub struct Depth {
    scene: Rc<RefCell<Scene>>,
    folder: BackupPath,
    hidden: bool,
    sheets: Arc<Vec<Sheet>>,
    /// The backup the list showed last.
    shown: Option<ArchiveId>,
    /// What the picture of the front sheet was made from.
    front: u64,
}

impl Depth {
    fn new(engine: Arc<Engine>) -> (Depth, Task<Message>) {
        let (send, receive) = mpsc::unbounded();
        let easel = Easel::new(engine, move || {
            let _ = send.unbounded_send(());
        });
        let depth = Depth {
            scene: Rc::new(RefCell::new(Scene::new(easel))),
            folder: BackupPath::root(),
            hidden: false,
            sheets: Arc::default(),
            shown: None,
            front: 0,
        };
        let painted = Task::run(receive.map(|()| Message::Depth(DepthMsg::Painted)), |m| {
            cosmic::Action::App(m)
        });
        (depth, painted)
    }

    fn target(&self) -> Option<&Sheet> {
        self.sheets.get(self.scene.borrow().flight.target())
    }

    /// The time the page's title names: of the card a move ends at. `shown` is the backup the list is of.
    pub fn time(&self, shown: Option<&Archive>) -> Option<Time> {
        match (self.target(), shown) {
            (Some(sheet), Some(shown)) if sheet.holds(shown.id) => Some(shown.time),
            (Some(sheet), _) => Some(sheet.newest),
            (None, shown) => shown.map(|a| a.time),
        }
    }

    /// What the buttons Later and Earlier do: nothing where there is no further card.
    pub fn steps(&self) -> (Option<Message>, Option<Message>) {
        let at = self.scene.borrow().flight.target();
        let step = |by| Message::Depth(DepthMsg::By(by));
        (
            (at > 0).then(|| step(-1)),
            (at + 1 < self.sheets.len()).then(|| step(1)),
        )
    }

    /// Takes over what the model shows.
    fn follow(&mut self, model: &Model) {
        let browse = &model.browse;
        let (Some(library), false) = (&model.library, browse.loading) else {
            return;
        };
        let hidden = model.settings.show_hidden;
        let mut scene = self.scene.borrow_mut();
        let now = sheets(&library.archives, &browse.marks);
        let index = |of: &[Sheet], id: Option<ArchiveId>| {
            of.iter().position(|s| id.is_some_and(|id| s.holds(id)))
        };
        let same = self.folder == browse.folder && self.hidden == hidden;
        if !same || *self.sheets != now {
            // Where the card in front is now, if it is still the same folder.
            let target = scene.flight.target();
            let moved = self
                .sheets
                .get(target)
                .filter(|_| same)
                .and_then(|sheet| index(&now, Some(sheet.archives[0])))
                .map(|at| at as isize - target as isize);
            self.folder = browse.folder.clone();
            self.hidden = hidden;
            self.sheets = Arc::new(now);
            self.front = 0;
            let subject = Subject {
                folder: self.folder.clone(),
                hidden,
                sheets: self.sheets.clone(),
                now: model.now,
            };
            match moved {
                Some(by) => scene.renew(subject, by),
                None => {
                    self.shown = browse.archive;
                    let at = index(&self.sheets, browse.archive).unwrap_or(0);
                    scene.show(subject, at);
                }
            }
        }
        if self.shown != browse.archive {
            self.shown = browse.archive;
            if let Some(at) = index(&self.sheets, browse.archive) {
                scene.flight.go_to(at);
            }
        }
        // The front sheet leaves as the list looks at that moment.
        let mut all = DefaultHasher::new();
        (browse.cursor, &browse.checked, browse.archive).hash(&mut all);
        for row in &browse.rows {
            (row.difference as u8).hash(&mut all);
        }
        let front = all.finish() | 1;
        if front != self.front
            && let Some(at) = index(&self.sheets, browse.archive)
        {
            self.front = front;
            scene.easel.front(at, browse, true);
        }
    }

    /// The sheet whose list is loaded, with its number.
    fn loaded(&self, browse: &Browse) -> Option<(usize, &Sheet)> {
        let archive = browse
            .archive
            .filter(|_| !browse.loading && self.folder == browse.folder)?;
        self.sheets
            .iter()
            .enumerate()
            .find(|(_, s)| s.holds(archive))
    }
}

impl App {
    /// Whether the page is large enough for the cards. A smaller one shows the list.
    pub(super) fn room_for_depth(&self) -> bool {
        !self.core_ref().is_condensed()
            && self.page_width() >= LEAST_WIDTH
            && self.window_height >= LEAST_HEIGHT
    }

    /// Makes the view when it is wanted and there is room, and gives all of it up when not.
    pub(super) fn sync_depth(&mut self) -> Task<Message> {
        let wanted = self.model.settings.history_3d
            && self.model.screen == Screen::Browse
            && self.model.browse.archive.is_some()
            && self.room_for_depth();
        if !wanted {
            self.depth = None;
            return Task::none();
        }
        let mut made = Task::none();
        if self.depth.is_none() {
            let (depth, painted) = Depth::new(self.engine.clone());
            self.depth = Some(depth);
            made = painted;
        }
        let covered = self.has_dialog();
        if let Some(depth) = &mut self.depth {
            depth.follow(&self.model);
            if covered {
                depth.scene.borrow_mut().land();
            }
        }
        made
    }

    pub(super) fn depth_message(&mut self, msg: DepthMsg) -> Task<Message> {
        let Some(depth) = &mut self.depth else {
            return Task::none();
        };
        match msg {
            DepthMsg::By(by) => depth.scene.borrow_mut().flight.go_by(by),
            DepthMsg::To(n) => depth.scene.borrow_mut().flight.go_to(n),
            DepthMsg::Oldest => {
                let last = depth.sheets.len().saturating_sub(1);
                depth.scene.borrow_mut().flight.go_to(last);
            }
            DepthMsg::Arrived(n) => {
                let sheet = depth.sheets.get(n);
                let shown = self.model.browse.archive;
                if let Some(sheet) = sheet
                    && !shown.is_some_and(|id| sheet.holds(id))
                {
                    let pick = Msg::Browse(BrowseMsg::PickArchive(sheet.archives[0]));
                    let effects = self.model.update(pick);
                    return self.perform(effects);
                }
            }
            DepthMsg::Back => return self.command(Command::History3d),
            DepthMsg::Moved | DepthMsg::Painted => {}
        }
        Task::none()
    }
}

/// What a key does in time. Every other key works on the front sheet's files as it does in the list, where the
/// marked row says which one.
pub fn time_key(key: &Key, modifiers: Modifiers) -> Option<DepthMsg> {
    if !modifiers.is_empty() {
        return None;
    }
    let Key::Named(named) = key else { return None };
    Some(match named {
        Named::ArrowRight => DepthMsg::By(1),
        Named::ArrowLeft => DepthMsg::By(-1),
        Named::PageUp => DepthMsg::By(5),
        Named::PageDown => DepthMsg::By(-5),
        Named::Home => DepthMsg::To(0),
        Named::End => DepthMsg::Oldest,
        _ => return None,
    })
}

/// A sheet: a strip with its date and how much changed, over the list.
fn sheet<'a>(
    title: String,
    changes: Option<u64>,
    list: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let sp = theme::spacing();
    let strip = row::with_capacity(2)
        .align_y(Alignment::Center)
        .push(widget::container(style::line(title)).width(Length::Fill))
        .push_maybe(changes.map(|count| {
            widget::text::caption(fl!("sheet-changes", count = count)).class(theme::Text::Accent)
        }));
    widget::container(
        column::with_capacity(3)
            .push(widget::container(strip).padding([sp.space_xxs, sp.space_s]))
            .push(widget::divider::horizontal::default())
            .push(
                widget::container(list)
                    .padding(sp.space_xxs)
                    .height(Length::Fill),
            ),
    )
    .style(sheet_style)
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// The card of the normal view with an edge, so that sheets are told apart where they overlap.
fn sheet_style(t: &Theme) -> widget::container::Style {
    let cosmic = t.cosmic();
    let component = &cosmic.background(false).component;
    let (base, on): (Color, Color) = (component.base.into(), component.on.into());
    // Solid, so that the live sheet over its picture looks the same as the picture.
    let mix = |a: f32, b: f32| a + (b - a) * 0.25;
    let edge = Color::from_rgb(mix(base.r, on.r), mix(base.g, on.g), mix(base.b, on.b));
    widget::container::Style {
        icon_color: Some(on),
        text_color: Some(on),
        background: Some(base.into()),
        border: Border {
            radius: cosmic.corner_radii.radius_s.into(),
            width: 1.0,
            color: edge,
        },
        ..Default::default()
    }
}

pub fn page<'a>(app: &'a App, depth: &'a Depth) -> Element<'a, Message> {
    let browse = &app.model.browse;
    let now: Time = app.model.now;
    let front = depth.loaded(browse).map(|(n, shown)| {
        let width = depth.scene.borrow().front_width();
        let list = browse::folder_list(browse, now, false, width, true);
        (n, sheet(shown.title(now), shown.changes, list))
    });
    stage::stage(depth.scene.clone(), front)
}
