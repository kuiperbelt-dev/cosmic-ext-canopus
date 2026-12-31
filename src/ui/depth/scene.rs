//! Where the viewer is, and what the window shows from there.

use std::time::{Duration, Instant};

use backups_depth::{BEHIND, Canvas, Flight, Rect, Stage};
use cosmic::Theme;
use cosmic::iced::core::image::Handle;
use cosmic::iced::platform_specific::shell::subsurface_widget::SubsurfaceBuffer;
use cosmic::iced::{Point, Size};

use super::easel::{Easel, Look, Subject};
use super::film::Film;
use super::view::{Colors, View};

/// A touchpad moves one sheet for so many pixels.
const PIXELS: f32 = 90.0;
/// A touchpad that says nothing for this long has stopped.
const PAUSE: Duration = Duration::from_millis(160);
/// While moving, no more pixels than this are put together; a denser screen gets half as many each way and the
/// compositor enlarges them.
const MOVING_PIXELS: f32 = 1_300_000.0;

/// The numbers of one flight, for the log.
#[derive(Default)]
struct Numbers {
    /// Milliseconds between frames.
    gaps: Vec<f32>,
    /// Milliseconds spent putting a frame together.
    work: Vec<f32>,
    widest: f32,
    back: usize,
}

struct Drawn {
    position: f32,
    version: u64,
    size: (u32, u32),
    look: Look,
    handle: Handle,
}

pub struct Scene {
    pub flight: Flight,
    pub easel: Easel,
    count: usize,
    size: Size,
    last: Option<Instant>,
    /// Part of a notch of a fine wheel.
    notch: f32,
    pub settle_at: Option<Instant>,
    arrived: bool,
    drawn: Option<Drawn>,
    film: Film,
    canvas: Canvas,
    /// Where the dates are, for clicks.
    dates: Vec<(Rect, usize)>,
    numbers: Option<Numbers>,
}

impl Scene {
    pub fn new(easel: Easel) -> Scene {
        Scene {
            flight: Flight::new(0, 0),
            easel,
            count: 0,
            size: Size::ZERO,
            last: None,
            notch: 0.0,
            settle_at: None,
            arrived: true,
            drawn: None,
            film: Film::default(),
            canvas: Canvas::new(0, 0, [0; 4]),
            dates: Vec::new(),
            numbers: std::env::var_os("BACKUPS_FRAMES").map(|_| Numbers::default()),
        }
    }

    pub fn show(&mut self, subject: Subject, at: usize) {
        self.count = subject.sheets.len();
        self.flight = Flight::new(at, self.count);
        self.arrived = true;
        self.easel.show(subject, at);
    }

    /// The sheets of the same folder changed while it is on screen. `by` is how far the one in front moved down.
    pub fn renew(&mut self, subject: Subject, by: isize) {
        self.count = subject.sheets.len();
        self.flight.shift(by, self.count);
        self.easel.renew(subject, self.flight.target());
    }

    /// Ends a move at once: what moves lies over the whole window, a dialog included.
    pub fn land(&mut self) {
        if !self.flight.at_rest() {
            self.settle_at = None;
            self.flight.cut();
            self.arrived = false;
        }
    }

    pub fn resize(&mut self, size: Size) {
        self.size = size;
    }

    pub fn stage(&self) -> Stage {
        Stage::new(self.size.width, self.size.height)
    }

    pub fn front_width(&self) -> f32 {
        self.stage().front.width
    }

    /// The wheel by lines, away from the user for older.
    pub fn wheel(&mut self, lines: f32) {
        self.notch += lines;
        let whole = self.notch.trunc();
        self.notch -= whole;
        if whole != 0.0 {
            self.flight.go_by(whole as i32);
        }
    }

    pub fn drag(&mut self, pixels: f32, now: Instant) {
        self.flight.drag(pixels / PIXELS);
        self.settle_at = Some(now + PAUSE);
    }

    /// Moves on to `now`. Says which sheet is in front when that is where it stops.
    pub fn tick(&mut self, now: Instant) -> Option<usize> {
        if self.settle_at.is_some_and(|at| at <= now) {
            self.settle_at = None;
            self.flight.settle();
        }
        self.easel.moving(!self.flight.still());
        if self.flight.still() {
            self.last = None;
            return self.arrive();
        }
        self.arrived = false;
        let before = self.flight.position();
        let toward = self.flight.target() as f32 - before;
        let gap = self.last.map(|last| now.duration_since(last));
        // The first frame moves too, as if there had been one before it.
        self.flight
            .step(gap.map_or(1.0 / 60.0, |g| g.as_secs_f32()));
        if let Some(numbers) = &mut self.numbers {
            let moved = self.flight.position() - before;
            numbers.back += usize::from(moved * toward < 0.0);
            numbers.widest = numbers.widest.max(moved.abs());
            numbers.gaps.extend(gap.map(|g| g.as_secs_f32() * 1000.0));
        }
        self.last = Some(now);
        // At once: after the last step no other frame comes by itself.
        self.arrive()
    }

    fn arrive(&mut self) -> Option<usize> {
        if !self.flight.at_rest() || self.arrived {
            return None;
        }
        self.arrived = true;
        self.report();
        Some(self.flight.target())
    }

    fn report(&mut self) {
        let bytes = self.easel.bytes();
        let Some(numbers) = self.numbers.as_mut().map(std::mem::take) else {
            return;
        };
        let spread = |mut all: Vec<f32>| {
            all.sort_by(f32::total_cmp);
            let at = |part: f32| {
                let n = (all.len() as f32 * part) as usize;
                all.get(n.min(all.len().saturating_sub(1)))
                    .copied()
                    .unwrap_or_default()
            };
            format!("{:.1} / {:.1} / {:.1}", at(0.5), at(0.95), at(1.0))
        };
        cosmic_ext_log::debug!(
            "flight",
            "flight: {} frames, gap {} ms, work {} ms (median / 95% / longest), widest step {:.2}, {} back, {} shown twice, pictures {} kB",
            numbers.gaps.len() + 1,
            spread(numbers.gaps),
            spread(numbers.work),
            numbers.widest,
            numbers.back,
            std::mem::take(&mut self.film.again),
            bytes / 1024,
        );
    }

    /// The sheet or date at a point, with its number.
    pub fn at(&self, p: Point) -> Option<usize> {
        self.dates
            .iter()
            .find(|(r, _)| r.contains(p.x, p.y))
            .map(|(_, n)| *n)
            .or_else(|| {
                self.stage()
                    .card_at(p.x, p.y, -self.flight.position(), self.count)
            })
    }

    fn look(&self, theme: &Theme, scale: f32) -> Look {
        let front = self.stage().front;
        Look {
            width: front.width,
            height: front.height,
            scale,
            theme: theme.clone(),
        }
    }

    fn want(&self, look: &Look) {
        let (position, target) = (self.flight.position(), self.flight.target());
        // On a long way, the pictures of where it ends are made, not of what flies past.
        let center = if (target as f32 - position).abs() > BEHIND as f32 {
            target
        } else {
            position.round() as usize
        };
        self.easel.want(look, center);
    }

    fn pixels(&self, scale: f32) -> (u32, u32) {
        let pixels = |v: f32| ((v * scale).round() as u32).max(1);
        (pixels(self.size.width), pixels(self.size.height))
    }

    /// Everything from where the viewer rests, one pixel of it for one of the screen.
    pub fn still(&mut self, theme: &Theme, scale: f32) -> Handle {
        self.film.end();
        let look = self.look(theme, scale);
        self.want(&look);
        let version = self.easel.version();
        let position = self.flight.position();
        let size = self.pixels(scale);
        if let Some(drawn) = &self.drawn
            && (drawn.position, drawn.version, drawn.size) == (position, version, size)
            && drawn.look == look
        {
            return drawn.handle.clone();
        }
        let mut canvas = Canvas::new(0, 0, [0; 4]);
        self.dates = self
            .view(theme, scale, scale)
            .compose(&mut canvas, &self.easel);
        let handle = Handle::from_rgba(size.0, size.1, canvas.into_straight_bytes());
        self.drawn = Some(Drawn {
            position,
            version,
            size,
            look,
            handle: handle.clone(),
        });
        handle
    }

    /// Everything from where the viewer is on the way, for the compositor.
    pub fn moving(&mut self, theme: &Theme, scale: f32) -> Option<SubsurfaceBuffer> {
        self.want(&self.look(theme, scale));
        let full = self.pixels(scale);
        let film_scale = if full.0 as f32 * full.1 as f32 > MOVING_PIXELS {
            scale / 2.0
        } else {
            scale
        };
        let start = Instant::now();
        let view = self.view(theme, film_scale, scale);
        self.dates = view.compose(&mut self.canvas, &self.easel);
        let canvas = &self.canvas;
        let see_through = view.colors.see_through();
        let frame = self
            .film
            .frame(view.pixels, see_through, |to| canvas.write_bgra(to));
        if let Some(numbers) = &mut self.numbers {
            numbers.work.push(start.elapsed().as_secs_f32() * 1000.0);
        }
        frame
    }

    fn view(&self, theme: &Theme, scale: f32, picture_scale: f32) -> View {
        View {
            stage: self.stage(),
            pixels: self.pixels(scale),
            scale,
            picture_scale,
            position: self.flight.position(),
            target: self.flight.target(),
            count: self.count,
            colors: Colors::of(theme),
        }
    }
}
