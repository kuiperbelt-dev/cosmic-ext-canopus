//! The pictures of the sheets. One thread lists a folder from the index and draws the list off screen, the nearest
//! sheets first, and ends with the view.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Instant;

use backups_core::{BackupPath, Time};
use backups_depth::{BEHIND, Picture};
use cosmic::iced::core::renderer::{Headless, Style};
use cosmic::iced::core::{Event, clipboard, mouse, window};
use cosmic::iced::runtime::user_interface::{Cache, UserInterface};
use cosmic::iced::{Color, Length, Pixels, Size};
use cosmic::{Element, Theme, widget};

use super::{Message, sheet};
use crate::engine::Engine;
use crate::model::Browse;
use crate::sheets::Sheet;
use crate::ui::browse::folder_list;
use crate::words;

/// All pictures together take no more than this. The furthest go first.
const MEMORY: usize = 48 << 20;
/// Sheets nearer than this keep the full-size picture.
const SHARP: usize = 4;
/// More rows than fit on any sheet. The rest is not drawn.
const ROWS: usize = 120;

/// What the sheets show.
#[derive(Clone)]
pub struct Subject {
    pub folder: BackupPath,
    pub hidden: bool,
    pub sheets: Arc<Vec<Sheet>>,
    pub now: Time,
}

/// How they look. Another look makes all pictures again.
#[derive(Clone)]
pub struct Look {
    /// The front sheet, in logical pixels.
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    pub theme: Theme,
}

impl PartialEq for Look {
    fn eq(&self, other: &Look) -> bool {
        let of = |l: &Look| {
            let c = l.theme.cosmic();
            (
                (l.width, l.height, l.scale),
                (c.is_dark, c.corner_radii.radius_s, c.spacing.space_s),
                (
                    c.bg_color(),
                    c.on_bg_color(),
                    c.accent_color(),
                    c.background(false).component.base,
                ),
            )
        };
        of(self) == of(other)
    }
}

#[derive(Clone)]
pub struct Painted {
    pub sheet: Arc<Picture>,
    pub label: Arc<Picture>,
    /// What the label is about: days before now, or the sheet itself where the label says the time.
    pub day: i64,
}

/// The front sheet as the list shows it.
struct Front {
    at: usize,
    browse: Browse,
    pointed: bool,
}

struct State {
    /// The most bytes all pictures take.
    memory: usize,
    subject: Option<Subject>,
    look: Option<Look>,
    /// Counts up when what is drawn changes, so that a picture that was begun before is thrown away.
    edition: u64,
    /// The sheet the viewer is at or flies to.
    center: usize,
    front: Option<Front>,
    blank: Option<Arc<Picture>>,
    pictures: HashMap<usize, Painted>,
    /// Pictures that show until their sheet's new one is made.
    stale: HashSet<usize>,
    /// There is no memory for sheets this far from the center or further.
    reach: Option<usize>,
    /// Counts up with each picture.
    version: u64,
    over: bool,
}

enum Job {
    Blank,
    Front(Box<Front>),
    Sheet(usize),
}

impl State {
    fn new(memory: usize) -> State {
        State {
            memory,
            subject: None,
            look: None,
            edition: 0,
            center: 0,
            front: None,
            blank: None,
            pictures: HashMap::new(),
            stale: HashSet::new(),
            reach: None,
            version: 0,
            over: false,
        }
    }

    fn forget(&mut self) {
        self.edition += 1;
        self.version += 1;
        self.blank = None;
        self.reach = None;
        self.pictures.clear();
        self.stale.clear();
    }

    /// The same folder with other sheets, as more backups are read. A sheet that is still there keeps its picture
    /// under its new number.
    fn renew(&mut self, subject: Subject, center: usize) {
        let old = self.subject.replace(subject);
        self.edition += 1;
        self.version += 1;
        self.reach = None;
        self.front = None;
        self.center = center;
        let pictures = std::mem::take(&mut self.pictures);
        let stale = std::mem::take(&mut self.stale);
        let (Some(old), Some(new)) = (old, &self.subject) else {
            return;
        };
        for (n, mut painted) in pictures {
            let Some(was) = old.sheets.get(n) else {
                continue;
            };
            let Some(at) = new.sheets.iter().position(|s| s.holds(was.archives[0])) else {
                continue;
            };
            if painted.day < 0 {
                painted.day = -1 - at as i64;
            }
            if new.sheets[at] != *was || stale.contains(&n) {
                self.stale.insert(at);
            }
            self.pictures.insert(at, painted);
        }
    }

    fn job(&mut self) -> Option<Job> {
        self.look.as_ref()?;
        let count = self.subject.as_ref()?.sheets.len();
        if self.blank.is_none() {
            return Some(Job::Blank);
        }
        if let Some(front) = self.front.take() {
            return Some(Job::Front(Box::new(front)));
        }
        // Outward from the center to where nothing is seen any more, and two on the way back.
        let behind = (0..=BEHIND).map(|d| self.center + d);
        let mut near: Vec<usize> = behind.filter(|n| *n < count).collect();
        for d in 1..=2 {
            if let Some(n) = self.center.checked_sub(d) {
                near.insert((2 * d).min(near.len()), n);
            }
        }
        near.into_iter()
            .filter(|n| self.reach.is_none_or(|r| n.abs_diff(self.center) < r))
            .find(|n| match self.pictures.get(n) {
                None => true,
                Some(p) => {
                    self.stale.contains(n) || n.abs_diff(self.center) < SHARP && !p.sheet.is_whole()
                }
            })
            .map(Job::Sheet)
    }

    fn keep(&mut self, at: usize, painted: Painted) {
        self.pictures.insert(at, painted);
        self.stale.remove(&at);
        self.version += 1;
        let center = self.center;
        for (n, p) in &mut self.pictures {
            if n.abs_diff(center) >= SHARP && p.sheet.is_whole() {
                p.sheet = Arc::new(p.sheet.without_full_size());
            }
        }
        while self.bytes() > self.memory {
            let Some(furthest) = self
                .pictures
                .keys()
                .copied()
                .max_by_key(|n| n.abs_diff(center))
            else {
                break;
            };
            self.pictures.remove(&furthest);
            self.reach = Some(furthest.abs_diff(center));
        }
    }

    fn bytes(&self) -> usize {
        self.pictures
            .values()
            .map(|p| p.sheet.bytes() + p.label.bytes())
            .sum()
    }
}

struct Shared {
    state: Mutex<State>,
    work: Condvar,
    /// Frames follow each other, so nobody has to be told of a picture.
    moving: AtomicBool,
    /// Somebody was told and has not looked yet.
    told: AtomicBool,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub struct Easel {
    shared: Arc<Shared>,
}

impl Drop for Easel {
    fn drop(&mut self) {
        self.shared.state().over = true;
        self.shared.work.notify_all();
    }
}

impl Easel {
    /// `done` is called on the easel's thread when there are new pictures and no frame is coming anyway.
    pub fn new(engine: Arc<Engine>, done: impl Fn() + Send + 'static) -> Easel {
        let shared = Arc::new(Shared {
            state: Mutex::new(State::new(MEMORY)),
            work: Condvar::new(),
            moving: AtomicBool::new(false),
            told: AtomicBool::new(false),
        });
        let theirs = shared.clone();
        std::thread::spawn(move || work(&theirs, &engine, &done));
        Easel { shared }
    }

    pub fn show(&self, subject: Subject, at: usize) {
        let mut state = self.shared.state();
        state.forget();
        state.front = None;
        state.subject = Some(subject);
        state.center = at;
        self.shared.work.notify_all();
    }

    pub fn renew(&self, subject: Subject, at: usize) {
        self.shared.state().renew(subject, at);
        self.shared.work.notify_all();
    }

    /// The picture of the front sheet is made again from the list on screen.
    pub fn front(&self, at: usize, browse: &Browse, pointed: bool) {
        let mut browse = browse.clone();
        browse.rows.truncate(ROWS);
        self.shared.state().front = Some(Front {
            at,
            browse,
            pointed,
        });
        self.shared.work.notify_all();
    }

    /// Says how the sheets look and which are near.
    pub fn want(&self, look: &Look, center: usize) {
        let mut state = self.shared.state();
        let new_look = state.look.as_ref() != Some(look);
        if new_look {
            state.forget();
            state.look = Some(look.clone());
        }
        if new_look || state.center != center {
            state.center = center;
            state.reach = None;
            self.shared.work.notify_all();
        }
    }

    pub fn moving(&self, on: bool) {
        self.shared.moving.store(on, Ordering::Relaxed);
    }

    /// Counts up with each new picture.
    pub fn version(&self) -> u64 {
        self.shared.told.store(false, Ordering::Relaxed);
        self.shared.state().version
    }

    pub fn blank(&self) -> Option<Arc<Picture>> {
        self.shared.state().blank.clone()
    }

    pub fn picture(&self, at: usize) -> Option<Painted> {
        self.shared.state().pictures.get(&at).cloned()
    }

    pub fn bytes(&self) -> usize {
        self.shared.state().bytes()
    }
}

fn work(shared: &Shared, engine: &Engine, done: &dyn Fn()) {
    // SAFETY: only numbers go in; on Linux this is about the calling thread alone. The frames come first.
    unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 10) };
    let mut brush: Option<Brush> = None;
    loop {
        let mut state = shared.state();
        let job = loop {
            if state.over {
                return;
            }
            if let Some(job) = state.job() {
                break job;
            }
            state = shared.work.wait(state).unwrap_or_else(|e| e.into_inner());
        };
        let edition = state.edition;
        let (Some(subject), Some(look)) = (state.subject.clone(), state.look.clone()) else {
            continue;
        };
        drop(state);
        if brush.is_none() {
            brush = Brush::new();
        }
        let Some(brush) = &mut brush else {
            cosmic_ext_log::warning!("no-renderer", "No pictures of the past: no renderer");
            return;
        };
        let (at, painted) = match job {
            Job::Blank => {
                let blank = brush.sheet(&look, String::new(), None, None);
                let mut state = shared.state();
                if state.edition == edition {
                    state.blank = blank.map(Arc::new);
                    state.version += 1;
                    if state.blank.is_none() {
                        return;
                    }
                }
                continue;
            }
            Job::Front(front) => (
                front.at,
                paint(
                    brush,
                    &subject,
                    &look,
                    front.at,
                    &front.browse,
                    front.pointed,
                ),
            ),
            Job::Sheet(at) => {
                let Some(sheet) = subject.sheets.get(at) else {
                    continue;
                };
                let mut browse = Browse::new(subject.folder.clone());
                browse.archive = Some(sheet.archives[0]);
                match engine.glance(sheet.archives[0], &subject.folder, subject.hidden) {
                    Ok((rows, missing)) => (browse.rows, browse.missing) = (rows, missing),
                    Err(e) => cosmic_ext_log::debug!(
                        "picture-failed",
                        "No picture of a backup: {}",
                        e.code()
                    ),
                }
                browse.rows.truncate(ROWS);
                (at, paint(brush, &subject, &look, at, &browse, false))
            }
        };
        let mut state = shared.state();
        if state.edition != edition {
            continue;
        }
        let Some(painted) = painted else { return };
        state.keep(at, painted);
        drop(state);
        if !shared.moving.load(Ordering::Relaxed) && !shared.told.swap(true, Ordering::Relaxed) {
            done();
        }
    }
}

fn paint(
    brush: &mut Brush,
    subject: &Subject,
    look: &Look,
    at: usize,
    browse: &Browse,
    pointed: bool,
) -> Option<Painted> {
    let sheet = subject.sheets.get(at)?;
    let title = sheet.title(subject.now);
    let list = Some((browse, subject.now, pointed));
    let ago = words::days_ago(sheet.newest, subject.now);
    Some(Painted {
        day: if ago <= 1 { -1 - at as i64 } else { ago },
        sheet: Arc::new(brush.sheet(look, title, sheet.changes, list)?),
        label: Arc::new(brush.label(look, sheet.label(subject.now))?),
    })
}

/// Draws widgets into pictures, in software.
struct Brush {
    renderer: cosmic::Renderer,
}

impl Brush {
    fn new() -> Option<Brush> {
        let made = <cosmic::Renderer as Headless>::new(
            cosmic::font::default(),
            Pixels(14.0),
            Some("tiny-skia"),
        );
        let renderer = cosmic::iced::futures::executor::block_on(made)?;
        Some(Brush { renderer })
    }

    fn sheet(
        &mut self,
        look: &Look,
        title: String,
        changes: Option<u64>,
        list: Option<(&Browse, Time, bool)>,
    ) -> Option<Picture> {
        let size = Size::new(look.width, look.height);
        let inside: Element<'_, Message> = match list {
            Some((browse, now, pointed)) => folder_list(browse, now, false, look.width, pointed),
            None => widget::Space::new().into(),
        };
        self.paint(look, size, sheet(title, changes, inside))
    }

    fn label(&mut self, look: &Look, text: String) -> Option<Picture> {
        let text = widget::container(widget::text::caption(text))
            .center_y(Length::Fill)
            .into();
        self.paint(look, Size::new(LABEL.0, LABEL.1), text)
    }

    /// With a clear edge one pixel wide, which gives soft edges where the picture is drawn between pixels.
    fn paint(&mut self, look: &Look, size: Size, element: Element<'_, Message>) -> Option<Picture> {
        let edge = 1.0 / look.scale;
        let pixels = |v: f32| (v * look.scale).round() as u32 + 2;
        let physical = Size::new(pixels(size.width), pixels(size.height));
        let bounds = Size::new(
            physical.width as f32 / look.scale,
            physical.height as f32 / look.scale,
        );
        let framed = widget::container(element)
            .padding(edge)
            .width(Length::Fill)
            .height(Length::Fill);
        let mut ui = UserInterface::<Message, Theme, cosmic::Renderer>::build(
            framed,
            bounds,
            Cache::new(),
            &mut self.renderer,
        );
        // Widgets find out how they look on the first frame.
        let _ = ui.update(
            &[Event::Window(
                window::Event::RedrawRequested(Instant::now()),
            )],
            mouse::Cursor::Unavailable,
            &mut self.renderer,
            &mut clipboard::Null,
            &mut Vec::new(),
        );
        let on: Color = look.theme.cosmic().on_bg_color().into();
        ui.draw(
            &mut self.renderer,
            &look.theme,
            &Style {
                icon_color: on,
                text_color: on,
                scale_factor: f64::from(look.scale),
            },
            mouse::Cursor::Unavailable,
        );
        let bytes = self
            .renderer
            .screenshot(physical, look.scale, Color::TRANSPARENT);
        Picture::new(physical.width, physical.height, &bytes)
    }
}

/// The size of a date beside the line.
pub const LABEL: (f32, f32) = (132.0, 18.0);
