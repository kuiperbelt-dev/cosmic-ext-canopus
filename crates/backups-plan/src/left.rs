//! How long a running backup has still to go. borg does not say how much there is to read, so what the last good
//! backup read stands for it, or before the first one what was counted.
//!
//! A backup takes time for every byte and for every file, so a folder of small files goes by far more slowly than the
//! same bytes in large ones. Both costs are fitted to the run as it goes, and what is left of each is priced by them.

use std::time::Duration;

/// Nothing is said before this.
const SETTLING: f64 = 90.0;
/// The run is fitted over pieces of this length, and the speed is told from the last one.
const PIECE: f64 = 20.0;
/// After this long a piece counts half as much.
const HALF: f64 = 1800.0;
/// What a byte and a file are taken to cost before the run shows it, in seconds, and how firmly.
const BYTE: f64 = 1.0 / 60e6;
const FILE: f64 = 0.005;
const FIRMLY: f64 = 10.0;
/// The units the fit counts in.
const BYTES: f64 = 1e8;
const FILES: f64 = 1000.0;
/// How long the estimate takes to move most of the way to what the fit says.
const EASE: f64 = 60.0;
/// The first time is said once the estimates of the last minute are this close.
const STEADY: f64 = 1.5;
/// How long a shorter and a longer time have to hold before they are said.
const DOWN: f64 = 30.0;
const UP: f64 = 120.0;
/// The times that are said, in minutes.
const STEPS: [f64; 26] = [
    0.5, 1.0, 2.0, 3.0, 4.0, 5.0, 7.0, 10.0, 15.0, 20.0, 30.0, 45.0, 60.0, 90.0, 120.0, 180.0,
    240.0, 300.0, 360.0, 480.0, 600.0, 720.0, 960.0, 1200.0, 1440.0, 2880.0,
];

#[derive(Clone, Debug)]
pub struct Left {
    bytes: u64,
    files: u64,
    /// Where the piece being read began: seconds into the run, bytes and files read.
    from: Option<(f64, u64, u64)>,
    /// Sums of the pieces for the least squares of `seconds = a * bytes + b * files`.
    sums: [f64; 5],
    speed: Option<u64>,
    /// The estimate in seconds, and when it was made.
    estimate: Option<(f64, f64)>,
    /// The estimates of the last minute, until a first time is said.
    early: Vec<(f64, f64)>,
    /// The step that is said, in seconds, and since when a shorter or a longer one has been due.
    said: Option<f64>,
    shorter: Option<f64>,
    longer: Option<f64>,
}

impl Left {
    /// The bytes and files there are to read as far as is known, 0 when they are not.
    pub fn new(bytes: u64, files: u64) -> Self {
        Self {
            bytes,
            files,
            from: None,
            sums: [0.0; 5],
            speed: None,
            estimate: None,
            early: Vec::new(),
            said: None,
            shorter: None,
            longer: None,
        }
    }

    /// Bytes read a second, of late.
    pub fn speed(&self) -> Option<u64> {
        self.speed
    }

    /// The time left, in rough steps, `elapsed` into the run with so much read. `None` while it cannot be told: at the
    /// start, while the estimates disagree, and when there turns out to be more than was thought.
    pub fn after(&mut self, elapsed: Duration, bytes: u64, files: u64) -> Option<Duration> {
        if bytes == 0 {
            return None;
        }
        let now = elapsed.as_secs_f64();
        self.learn(now, bytes, files);
        // The speed says that a first piece of the run has been fitted.
        if self.speed.is_none() || self.bytes == 0 || bytes >= self.bytes {
            return None;
        }
        let (a, b) = self.costs();
        let rest_files = self.files.saturating_sub(files) as f64;
        let fitted = (a * (self.bytes - bytes) as f64 / BYTES + b * rest_files / FILES).max(1.0);
        // What was estimated counts down, and drifts toward what the fit says now.
        let estimate = match self.estimate {
            Some((then, was)) => {
                let passed = (now - then).max(0.0);
                let part = 1.0 - (-passed / EASE).exp();
                ((was - passed).max(1.0).ln() * (1.0 - part) + fitted.ln() * part).exp()
            }
            None => fitted,
        };
        self.estimate = Some((now, estimate));
        self.say(now, estimate)
            .map(|s| Duration::from_secs(s as u64))
    }

    fn learn(&mut self, now: f64, bytes: u64, files: u64) {
        // Without a count of the files the bytes stand for all of the time.
        let files = if self.files == 0 { 0 } else { files };
        let &mut (then, had_bytes, had_files) = self.from.get_or_insert((now, bytes, files));
        if now - then < PIECE {
            return;
        }
        let read = bytes.saturating_sub(had_bytes);
        self.speed = Some((read as f64 / (now - then)) as u64);
        // A stall says little of what reading costs.
        let took = (now - then).min(3.0 * PIECE);
        let x = read as f64 / BYTES;
        let y = files.saturating_sub(had_files) as f64 / FILES;
        let keep = 0.5_f64.powf(took / HALF);
        for (sum, new) in self
            .sums
            .iter_mut()
            .zip([x * x, x * y, y * y, x * took, y * took])
        {
            *sum = *sum * keep + new;
        }
        self.from = Some((now, bytes, files));
    }

    /// Seconds for each unit of bytes and of files.
    fn costs(&self) -> (f64, f64) {
        let (a0, b0) = (BYTE * BYTES, FILE * FILES);
        let [xx, xy, yy, xt, yt] = self.sums;
        let (xx, yy) = (xx + FIRMLY, yy + FIRMLY);
        let (xt, yt) = (xt + FIRMLY * a0, yt + FIRMLY * b0);
        let det = xx * yy - xy * xy;
        let mut a = (xt * yy - xy * yt) / det;
        let mut b = (xx * yt - xy * xt) / det;
        // Neither costs less than nothing: the other then carries the time.
        if a < a0 * 0.05 {
            a = a0 * 0.05;
            b = (yt - xy * a) / yy;
        }
        if b < b0 * 0.05 {
            b = b0 * 0.05;
            a = (xt - xy * b) / xx;
        }
        (a.max(a0 * 0.05), b.max(b0 * 0.05))
    }

    fn say(&mut self, now: f64, estimate: f64) -> Option<f64> {
        let step = STEPS
            .iter()
            .map(|m| m * 60.0)
            .min_by(|a, b| {
                let off = |s: f64| (estimate.max(30.0) / s).ln().abs();
                off(*a).total_cmp(&off(*b))
            })
            .unwrap_or(estimate);
        let Some(said) = self.said else {
            self.early.push((now, estimate));
            self.early.retain(|(t, _)| *t >= now - 60.0);
            let low = self.early.iter().map(|e| e.1).fold(f64::MAX, f64::min);
            let high = self.early.iter().map(|e| e.1).fold(0.0, f64::max);
            if now < SETTLING || high > low * STEADY {
                return None;
            }
            self.said = Some(step);
            return self.said;
        };
        if step < said {
            self.longer = None;
            if now - *self.shorter.get_or_insert(now) >= DOWN {
                (self.said, self.shorter) = (Some(step), None);
            }
        } else if step > said && estimate > said * 1.3 {
            // Not at the edge between two steps. Far more is not waited out for as long.
            self.shorter = None;
            let wait = if estimate > said * 2.5 { UP / 4.0 } else { UP };
            if now - *self.longer.get_or_insert(now) >= wait {
                (self.said, self.longer) = (Some(step), None);
            }
        } else {
            (self.shorter, self.longer) = (None, None);
        }
        self.said
    }
}
