//! The reader helper as a set of calls: one process, one request at a time, and never the lock for long.

use std::io::{BufRead, BufReader, Read, Write};
use std::ops::{Deref, DerefMut};
use std::process::{Child, ChildStdin, ChildStdout, ExitStatus};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::exec::{self, Exec, Run, escaped};
use crate::giving_way::GivingWay;
use crate::pipe::{self, Pipe};
use crate::{ArchiveId, Cancel, Error, PassphraseSource, Result, Time};

/// The borg versions whose modules the helper was tested with.
pub(crate) const TESTED: [&str; 2] = ["1.4.4", "1.4.5"];

/// How long one try for the lock lasts, in seconds.
const TRY: f64 = 0.2;
/// How long a server that was there may be away before that is said.
const AWAY: Duration = Duration::from_secs(120);

/// The pause before the next try to reach a server: none at first, then twice as long each time, 15 seconds at most.
/// `None` when it has been away for too long.
fn retry_after(tries: u32, away: Duration, limit: Duration) -> Option<Duration> {
    if away >= limit {
        return None;
    }
    let seconds = match tries {
        0 => 0,
        n => (1u64 << (n - 1).min(4)).min(15),
    };
    Some(Duration::from_secs(seconds).min(limit - away))
}

/// Id of a piece of data in the repository.
pub(crate) type ChunkId = [u8; 32];

pub(crate) struct ArchiveInfo {
    pub name: String,
    pub id: ArchiveId,
    pub time: Time,
    /// When the backup ended, where the listing says so.
    pub end: Option<Time>,
}

pub(crate) struct ArchiveMeta {
    pub end: Option<Time>,
    pub host: String,
    pub user: String,
    /// The pieces of the archive's file list, in order.
    pub items: Vec<ChunkId>,
}

/// What to do while another program holds the repository.
pub(crate) struct Wait<'a> {
    pub cancel: &'a Cancel,
    /// Give up with `Error::Busy` after this long.
    pub at_most: Option<Duration>,
    /// Called with the start of the wait at each failed try.
    pub notice: &'a dyn Fn(SystemTime),
    /// This is the reading of many archives, which makes room for a backup that is due.
    pub long: bool,
}

pub(crate) struct Link {
    exec: Exec,
    secrets: Arc<dyn PassphraseSource>,
    /// `None` while a request is under way.
    state: Mutex<Option<State>>,
    /// Told when the state is back.
    free: Condvar,
    /// Bytes a second that `fetch` got lately.
    rate: AtomicU64,
    /// Calls waiting for `state`. A long run of requests steps aside when there are any.
    waiting: AtomicUsize,
    pub giving: Arc<GivingWay>,
    /// The repository was opened at least once.
    reached: AtomicBool,
    /// How long a server that was there may be away before that is an error, in milliseconds.
    away: AtomicU64,
    /// The latest helper, for when it has to be stopped while a request still has it.
    child: Mutex<Option<Arc<Mutex<Child>>>>,
    /// The request under way only sets attributes of extracted files, and holds no lock.
    attributing: AtomicBool,
}

#[derive(Default)]
struct State {
    helper: Option<Helper>,
    /// The process ids of helpers that were killed, and so may have left a lock, and when they ended, in seconds since
    /// 1970. Forgotten once a next one has opened the repository, which removes such locks.
    killed: Vec<(u32, f64)>,
}

/// Waits, unless canceled first.
fn sleep(time: Duration, cancel: &Cancel) -> Result<()> {
    let end = Instant::now() + time;
    loop {
        if cancel.is_canceled() {
            return Err(Error::Canceled);
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        std::thread::sleep(left.min(Duration::from_millis(100)));
    }
}

/// The state, for one request.
struct Turn<'a> {
    link: &'a Link,
    state: Option<State>,
}

impl Deref for Turn<'_> {
    type Target = State;

    fn deref(&self) -> &State {
        self.state.as_ref().expect("taken in `drop` only")
    }
}

impl DerefMut for Turn<'_> {
    fn deref_mut(&mut self) -> &mut State {
        self.state.as_mut().expect("taken in `drop` only")
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let mut state = self.link.state.lock().unwrap_or_else(|e| e.into_inner());
        *state = self.state.take();
        self.link.free.notify_all();
    }
}

impl State {
    /// Ends the helper, and notes its id when it did not end by itself.
    fn end_helper(&mut self, patience: Duration) {
        self.end_helper_in(patience, ENDING);
    }

    /// The same, with the time it has after being told to stop.
    fn end_helper_in(&mut self, patience: Duration, stopping: Duration) {
        if let Some(mut helper) = self.helper.take()
            && !helper.end(patience, stopping).is_some_and(|s| s.success())
        {
            let ended = helper.ended.get().copied().unwrap_or_else(SystemTime::now);
            let ended = ended.duration_since(UNIX_EPOCH).unwrap_or_default();
            self.killed.push((helper.id, ended.as_secs_f64()));
        }
    }
}

struct Helper {
    child: Arc<Mutex<Child>>,
    id: u32,
    /// Set as soon as it has ended.
    ended: Arc<OnceLock<SystemTime>>,
    input: Option<Pipe<ChildStdin>>,
    output: BufReader<Pipe<ChildStdout>>,
    borg: String,
}

/// How long the helper may take to end by itself, and again when it is told to. To give the lock up it needs two
/// seconds at most.
const ENDING: Duration = Duration::from_millis(2300);
/// The same after a cancel, when it hangs.
const AT_ONCE: Duration = Duration::from_millis(500);
/// How long an answer may still take after a cancel.
const GRACE: Duration = Duration::from_millis(500);

/// An answer with an error in it.
struct Refusal {
    name: String,
    text: String,
    printed: String,
}

enum Failed {
    /// The helper is gone.
    Dead,
    /// The caller canceled, and the helper has not answered.
    Canceled,
    Said(Refusal),
}

impl From<std::io::Error> for Failed {
    fn from(e: std::io::Error) -> Self {
        if pipe::is_canceled(&e) {
            return Failed::Canceled;
        }
        Failed::Dead
    }
}

type Answer = std::result::Result<(Value, Vec<u8>), Failed>;

impl Helper {
    fn ask(&mut self, request: &Value, payload: &[u8]) -> Answer {
        let input = self.input.as_mut().ok_or(Failed::Dead)?;
        let mut line = request.to_string().into_bytes();
        line.push(b'\n');
        input.write_all(&line)?;
        input.write_all(payload)?;
        input.flush()?;
        self.answer()
    }

    fn answer(&mut self) -> Answer {
        let mut line = Vec::new();
        self.output.read_until(b'\n', &mut line)?;
        let head: Value = serde_json::from_slice(&line).map_err(|_| Failed::Dead)?;
        if let Some(name) = head["error"].as_str() {
            let text = |k: &str| head[k].as_str().unwrap_or_default().to_string();
            return Err(Failed::Said(Refusal {
                name: name.to_string(),
                text: text("text"),
                printed: text("printed"),
            }));
        }
        let mut data = vec![0; head["len"].as_u64().unwrap_or(0) as usize];
        self.output.read_exact(&mut data)?;
        Ok((head, data))
    }
}

impl Helper {
    /// Closing its input makes the helper let go of the lock and end. It is given a moment, then told to stop, which
    /// lets go of the lock too. Then it is killed, with the SSH it started.
    fn end(&mut self, patience: Duration, stopping: Duration) -> Option<ExitStatus> {
        self.input = None;
        // The thread in `reap` needs the child as well, but only when it has ended.
        let mut child = self.child.lock().unwrap_or_else(|e| e.into_inner());
        match exec::ends_within(&mut child, patience) {
            Ok(None) => exec::stop(&mut child, stopping).ok(),
            Ok(status) => status,
            Err(_) => None,
        }
    }

    /// Whose cancel ends the waiting for an answer from now on.
    fn heed(&mut self, cancel: Option<&Cancel>) {
        self.output.get_mut().heed(cancel);
        if let Some(input) = &mut self.input {
            input.heed(cancel);
        }
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        self.end(ENDING, ENDING);
    }
}

/// Waits for the helper from a thread of its own, so that it is gone as soon as it ends, also when nobody asks for
/// anything. Until then borg takes it for alive, and would not remove a lock that it left behind.
fn reap(child: Arc<Mutex<Child>>, id: u32, when: Arc<OnceLock<SystemTime>>) {
    std::thread::spawn(move || {
        // SAFETY: `info` is written by the call only. WNOWAIT leaves the process for `try_wait`, so that its id stays
        // its own while the mutex is not held.
        let ended = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            libc::waitid(libc::P_PID, id, &mut info, libc::WEXITED | libc::WNOWAIT)
        };
        let _ = when.set(SystemTime::now());
        if ended == 0 {
            let _ = child.lock().unwrap_or_else(|e| e.into_inner()).try_wait();
        }
    });
}

impl Link {
    pub fn new(exec: Exec, secrets: Arc<dyn PassphraseSource>, giving: Arc<GivingWay>) -> Link {
        Link {
            exec,
            secrets,
            state: Mutex::new(Some(State::default())),
            free: Condvar::new(),
            rate: AtomicU64::new(4_000_000),
            waiting: AtomicUsize::new(0),
            giving,
            reached: AtomicBool::new(false),
            away: AtomicU64::new(AWAY.as_millis() as u64),
            child: Mutex::new(None),
            attributing: AtomicBool::new(false),
        }
    }

    /// Lets go of the repository before the computer sleeps: no new opening, the request under way ends, the helper
    /// gives up the lock and ends, and so does the connection to a server. Returns when that is done, after `within` at
    /// most; a helper whose request is not done by two thirds of it is stopped. Calls wait until `resume`.
    pub fn suspend(&self, within: Duration) {
        let until = Instant::now() + within;
        let left = || until.saturating_duration_since(Instant::now());
        self.giving.set_asleep(true);
        let late = until - within / 3;
        let turn = self.turn(|| (Instant::now() >= late).then_some(Error::Busy), false);
        match turn {
            Ok(mut state) => {
                let half = left() / 2;
                state.end_helper_in(half, half);
            }
            Err(_) if !self.attributing.load(Ordering::SeqCst) => {
                let child = self.child.lock().unwrap_or_else(|e| e.into_inner()).clone();
                if let Some(child) = child {
                    let mut child = child.lock().unwrap_or_else(|e| e.into_inner());
                    let _ = exec::stop(&mut child, left());
                }
            }
            Err(_) => {}
        }
        self.exec.end_line();
    }

    pub fn resume(&self) {
        self.giving.set_asleep(false);
        self.free.notify_all();
    }

    pub fn set_away_limit(&self, limit: Duration) {
        self.away.store(limit.as_millis() as u64, Ordering::Relaxed);
    }

    fn away_limit(&self) -> Duration {
        Duration::from_millis(self.away.load(Ordering::Relaxed))
    }

    /// Starts the helper if it is not running and returns borg's version.
    pub fn start(&self, cancel: &Cancel) -> Result<String> {
        let mut state = self.lock_unless(Some(cancel))?;
        self.helper(&mut state).map(|h| h.borg.clone())
    }

    fn lock(&self) -> Turn<'_> {
        self.lock_unless(None).expect("nobody can cancel this")
    }

    /// Waits for the requests of other threads. With a `cancel`, for a call that may open the repository, also while
    /// the computer is going to sleep.
    fn lock_unless(&self, cancel: Option<&Cancel>) -> Result<Turn<'_>> {
        let canceled = || {
            cancel
                .is_some_and(Cancel::is_canceled)
                .then_some(Error::Canceled)
        };
        self.turn(canceled, cancel.is_some())
    }

    fn turn(&self, give_up: impl Fn() -> Option<Error>, not_asleep: bool) -> Result<Turn<'_>> {
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let turn = loop {
            if let Some(why) = give_up() {
                break Err(why);
            }
            if !(not_asleep && self.giving.asleep())
                && let Some(state) = state.take()
            {
                break Ok(Turn {
                    link: self,
                    state: Some(state),
                });
            }
            let waited = self.free.wait_timeout(state, Duration::from_millis(100));
            state = waited.unwrap_or_else(|e| e.into_inner()).0;
        };
        drop(state);
        self.waiting.fetch_sub(1, Ordering::SeqCst);
        turn
    }

    /// Lets another thread that waits go first.
    pub fn step_aside(&self) {
        if self.waiting.load(Ordering::SeqCst) > 0 {
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn helper<'s>(&self, state: &'s mut State) -> Result<&'s mut Helper> {
        if state.helper.is_none() {
            let borg = self.exec.borg()?;
            // A second try, because a start can also fail for a passing reason, such as too little memory.
            let started = match self.start_helper(&borg, state)? {
                Err(_) => self.start_helper(&borg, state)?,
                started => started,
            };
            state.helper = Some(started.or_else(|why| {
                Err(Error::ModulesUnusable {
                    borg: crate::command::version(&self.exec)?,
                    why,
                })
            })?);
        }
        Ok(state.helper.as_mut().expect("just set"))
    }

    /// `Ok(Err(why))` when borg's modules cannot be used.
    fn start_helper(
        &self,
        borg: &std::path::Path,
        state: &State,
    ) -> Result<std::result::Result<Helper, String>> {
        let Some(python) = Exec::borg_python(borg) else {
            return Ok(Err("it is not a Python program here".into()));
        };
        let secret = self.secrets.passphrase(&self.exec.location)?;
        let command = self
            .exec
            .command(&Run::Helper { python }, secret.as_ref())?;
        let mut child = match self.exec.start(command) {
            Ok(child) => child,
            Err(e) => return Ok(Err(format!("the reader did not start: {}", e.kind()))),
        };
        let id = child.id();
        let mut helper = Helper {
            input: Some(Pipe::new(
                child.stdin.take().expect("asked for in exec"),
                GRACE,
            )?),
            output: BufReader::with_capacity(
                1 << 18,
                Pipe::new(child.stdout.take().expect("asked for in exec"), GRACE)?,
            ),
            child: Arc::new(Mutex::new(child)),
            id,
            ended: Arc::default(),
            borg: String::new(),
        };
        reap(helper.child.clone(), id, helper.ended.clone());
        *self.child.lock().unwrap_or_else(|e| e.into_inner()) = Some(helper.child.clone());
        let hello =
            json!({"op": "hello", "url": escaped(&self.exec.location.url), "ended": state.killed});
        match helper.ask(&hello, b"") {
            Ok((head, _)) => helper.borg = head["borg"].as_str().unwrap_or_default().to_string(),
            Err(Failed::Dead | Failed::Canceled) => {
                return Ok(Err("its modules could not be loaded".into()));
            }
            Err(Failed::Said(r)) => {
                return Err(self
                    .exec
                    .settle(cause(r, self.exec.location.remote_borg.as_deref())));
            }
        }
        if !TESTED.contains(&helper.borg.as_str()) {
            return Ok(Err(format!(
                "this app was tested with borg {} only",
                TESTED.join(", ")
            )));
        }
        Ok(Ok(helper))
    }

    /// Notes the holds that an answer tells of.
    fn holds(&self, head: &Value) {
        for held in head["holds"].as_array().into_iter().flatten() {
            self.giving
                .held(Duration::from_secs_f64(held.as_f64().unwrap_or(0.0)));
        }
    }

    /// Runs `work` with the repository open. Waits for the lock as `wait` says; lets go of it afterwards when its time
    /// is up.
    fn opened<T>(
        &self,
        wait: &Wait,
        mut work: impl FnMut(&mut Helper) -> std::result::Result<T, Failed>,
    ) -> Result<T> {
        self.opened_with(false, wait, |h, _| work(h))
    }

    /// Like `opened`, with borg's answer to the opening. `fresh` opens it anew, to see what others did since.
    fn opened_with<T>(
        &self,
        fresh: bool,
        wait: &Wait,
        work: impl FnMut(&mut Helper, &Value) -> std::result::Result<T, Failed>,
    ) -> Result<T> {
        self.open_and(fresh, wait, work)
    }

    fn open_and<T>(
        &self,
        fresh: bool,
        wait: &Wait,
        mut work: impl FnMut(&mut Helper, &Value) -> std::result::Result<T, Failed>,
    ) -> Result<T> {
        let mut since: Option<SystemTime> = None;
        // The helper ended without an answer since it was started again. In a long wait it may end several times.
        let mut restarted = false;
        let mut waiter = self.giving.waiter(wait.long);
        // Failures to reach a server that was there before: since when, and how many. `Instant` stands still while the
        // computer sleeps, and a sleep starts the count anew.
        let mut away: Option<(Instant, u32)> = None;
        let mut seen = self.giving.sleeps();
        loop {
            // A caller with a limit does not sit out a due backup.
            while wait.at_most.is_none() && waiter.pause_for_due() {
                sleep(Duration::from_millis(500), wait.cancel)?;
            }
            let (budget, gap) = self.giving.budget_and_gap();
            let mut state = self.lock_unless(Some(wait.cancel))?;
            let slept = self.giving.sleeps();
            // After a sleep the waiting starts over: the network may take a while to come back.
            if std::mem::replace(&mut seen, slept) != slept {
                (away, since, restarted) = (None, None, false);
            }
            let helper = self.helper(&mut state)?;
            // The sleep may have begun while the reader started. It must not open the repository then.
            if self.giving.asleep() {
                state.end_helper(ENDING);
                continue;
            }
            helper.heed(Some(wait.cancel));
            let request = json!({"op": "open", "lock_wait": TRY, "fresh": fresh,
                "budget": budget.as_secs_f64(), "gap": gap.as_secs_f64()});
            let done = helper.ask(&request, b"").and_then(|(head, _)| {
                self.holds(&head);
                if let Some(left) = head["wait"].as_f64() {
                    return Ok(Err(Duration::from_secs_f64(left)));
                }
                waiter.got_in();
                let before = Instant::now();
                let out = work(helper, &head)?;
                let held = Duration::from_secs_f64(head["held"].as_f64().unwrap_or(0.0));
                if held + before.elapsed() >= budget {
                    let (head, _) = helper.ask(&json!({"op": "release"}), b"")?;
                    self.holds(&head);
                }
                Ok(Ok(out))
            });
            match done {
                Ok(Ok(out)) => {
                    state.killed.clear();
                    self.reached.store(true, Ordering::Relaxed);
                    return Ok(out);
                }
                Ok(Err(left)) => {
                    restarted = false;
                    drop(state);
                    sleep(left, wait.cancel)?;
                }
                // The helper ends by itself after a while without requests; then a new one does the work.
                Err(Failed::Dead) => {
                    state.end_helper(ENDING);
                    if restarted {
                        return Err(Error::ServerAway {
                            detail: "the reader stopped".into(),
                        });
                    }
                    restarted = true;
                }
                Err(Failed::Said(r)) if r.name == "NotOpen" => {}
                Err(Failed::Said(r)) if r.name == "LockTimeout" => {
                    drop(state);
                    let start = *since.get_or_insert_with(SystemTime::now);
                    (wait.notice)(start);
                    if wait
                        .at_most
                        .is_some_and(|m| start.elapsed().unwrap_or_default() >= m)
                    {
                        return Err(Error::Busy);
                    }
                    // The server answered.
                    away = None;
                    restarted = false;
                    let mut pause = waiter.locked_out();
                    if let Some(most) = wait.at_most {
                        pause = pause.min(most.saturating_sub(start.elapsed().unwrap_or_default()));
                    }
                    sleep(pause, wait.cancel)?;
                }
                Err(Failed::Canceled) => {
                    self.abandon(&mut state);
                    return Err(Error::Canceled);
                }
                Err(Failed::Said(r)) => {
                    let e = self
                        .exec
                        .settle(cause(r, self.exec.location.remote_borg.as_deref()));
                    if !matches!(e, Error::ServerAway { .. }) {
                        return Err(e);
                    }
                    state.end_helper(ENDING);
                    self.exec.end_line();
                    drop(state);
                    // A server that was there before is waited for: the network may be gone for a moment.
                    if !self.reached.load(Ordering::Relaxed) {
                        return Err(e);
                    }
                    let (since, tries) = away.get_or_insert((Instant::now(), 0));
                    let limit = self.away_limit();
                    let limit = wait.at_most.map_or(limit, |most| most.min(limit));
                    let Some(pause) = retry_after(*tries, since.elapsed(), limit) else {
                        return Err(e);
                    };
                    *tries += 1;
                    sleep(pause, wait.cancel)?;
                }
            }
        }
    }

    /// Ends a helper that does not answer, and the connection it may be waiting for.
    fn abandon(&self, state: &mut State) {
        self.exec.end_line();
        state.end_helper(AT_ONCE);
    }

    /// Opens the repository, which checks the passphrase.
    pub fn check(&self, wait: &Wait) -> Result<()> {
        self.opened(wait, |_| Ok(()))
    }

    /// The id of the repository and the archives it has now.
    pub fn archives(&self, wait: &Wait) -> Result<(String, Vec<ArchiveInfo>)> {
        let (repository, head) = self.opened_with(true, wait, |h, opened| {
            let id = opened["repo"].as_str().unwrap_or_default().to_string();
            Ok((id, h.ask(&json!({"op": "archives"}), b"")?.0))
        })?;
        let archives = head["archives"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|a| {
                Some(ArchiveInfo {
                    name: a[0].as_str()?.to_string(),
                    id: a[1].as_str()?.parse().ok()?,
                    time: Time(a[2].as_i64()?),
                    end: None,
                })
            })
            .collect::<Option<_>>()
            .ok_or_else(garbled)?;
        Ok((repository, archives))
    }

    /// Whether an archive was deleted. Asked when some of its data is not there, before that is called damage.
    pub fn is_gone(&self, id: ArchiveId, wait: &Wait) -> Result<bool> {
        Ok(!self.archives(wait)?.1.iter().any(|a| a.id == id))
    }

    pub fn archive(&self, id: ArchiveId, wait: &Wait) -> Result<ArchiveMeta> {
        let (head, data) = self.opened(wait, |h| {
            h.ask(&json!({"op": "archive", "id": id.to_string()}), b"")
        })?;
        let (items, rest) = data.as_chunks::<32>();
        if !rest.is_empty() {
            return Err(garbled());
        }
        let text = |k: &str| head[k].as_str().unwrap_or_default().to_string();
        Ok(ArchiveMeta {
            end: head["end"].as_i64().map(Time),
            host: text("host"),
            user: text("user"),
            items: items.to_vec(),
        })
    }

    /// How many pieces of about `size` bytes to ask for in one go, on this connection.
    pub fn window(&self, size: u64) -> usize {
        let bytes = self.rate.load(Ordering::Relaxed) as f64 * self.giving.slice().as_secs_f64();
        ((bytes / size.max(1) as f64) as usize).clamp(1, 256)
    }

    /// Pieces of data, in the order asked for. Use `window` for how many: the lock is held for all of it.
    pub fn fetch(&self, ids: &[ChunkId], wait: &Wait) -> Result<Vec<Vec<u8>>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let names: Vec<String> = ids.iter().map(|i| ArchiveId(*i).to_string()).collect();
        let request = json!({"op": "fetch", "ids": names});
        self.opened(wait, |h| {
            let start = Instant::now();
            let mut out: Vec<Vec<u8>> = Vec::with_capacity(ids.len());
            out.push(h.ask(&request, b"")?.1);
            while out.len() < ids.len() {
                out.push(h.answer()?.1);
            }
            let bytes = out.iter().map(|d| d.len() as u64).sum::<u64>() as f64;
            let now = (bytes / start.elapsed().as_secs_f64().max(1e-6)) as u64;
            // Few bytes say little about the connection.
            if bytes >= 50_000.0 {
                self.rate.store(
                    (self.rate.load(Ordering::Relaxed) + now) / 2,
                    Ordering::Relaxed,
                );
            }
            Ok(out)
        })
    }

    /// Gives extracted files their permissions, times and attributes, and makes links, pipes and folders. `items` is a
    /// run of borg's file entries. Does not touch the repository. Returns the number of each entry that failed, with
    /// the reason and whether it is there all the same.
    pub fn attributes(
        &self,
        root: &std::path::Path,
        items: &[u8],
        cancel: &Cancel,
    ) -> Result<Vec<(usize, String, bool)>> {
        use std::os::unix::ffi::OsStrExt;
        let request =
            json!({"op": "attrs", "root": base64(root.as_os_str().as_bytes()), "len": items.len()});
        for _ in 0..2 {
            let mut state = self.lock_unless(Some(cancel))?;
            let helper = self.helper(&mut state)?;
            helper.heed(Some(cancel));
            self.attributing.store(true, Ordering::SeqCst);
            let answer = helper.ask(&request, items);
            self.attributing.store(false, Ordering::SeqCst);
            match answer {
                Ok((head, _)) => {
                    let failed = head["failed"].as_array().into_iter().flatten();
                    return failed
                        .map(|f| {
                            let why = f[1].as_str()?.to_string();
                            Some((f[0].as_u64()? as usize, why, f[2].as_bool()?))
                        })
                        .collect::<Option<_>>()
                        .ok_or_else(garbled);
                }
                Err(Failed::Dead) => state.end_helper(ENDING),
                Err(Failed::Canceled) => {
                    self.abandon(&mut state);
                    return Err(Error::Canceled);
                }
                Err(Failed::Said(r)) => {
                    return Err(self
                        .exec
                        .settle(cause(r, self.exec.location.remote_borg.as_deref())));
                }
            }
        }
        Err(Error::Borg {
            code: None,
            message: "the reader stopped".into(),
        })
    }

    /// The longest time borg's lock was held, with everything that happened meanwhile. Lets go of the lock.
    pub fn longest_hold(&self) -> Duration {
        let mut state = self.lock();
        let release = json!({"op": "release"});
        if let Some(Ok((head, _))) = state.helper.as_mut().map(|h| h.ask(&release, b"")) {
            self.holds(&head);
        }
        self.giving.status().tally.longest
    }

    /// The process id of the running helper.
    pub fn helper_id(&self) -> Option<u32> {
        self.lock().helper.as_ref().map(|h| h.id)
    }
}

fn garbled() -> Error {
    Error::Borg {
        code: None,
        message: "the reader's answer made no sense".into(),
    }
}

/// The cause behind an exception of borg, by its name; for a broken connection, by what SSH printed.
fn cause(r: Refusal, borg: Option<&str>) -> Error {
    let detail = |r: &Refusal| {
        let last = r.printed.lines().map(str::trim).rfind(|l| !l.is_empty());
        last.unwrap_or(&r.text)
            .trim_start_matches("Remote: ")
            .to_string()
    };
    match r.name.as_str() {
        "ConnectionClosed"
        | "ConnectionClosedWithHint"
        | "ConnectionBrokenWithHint"
        | "BrokenPipeError" => crate::command::connection(&r.printed, detail(&r), borg),
        "PathNotAllowed" => crate::command::not_allowed(r.text),
        // Of the files, here or on a server: signing in went well by then.
        "PathPermissionDenied" | "PermissionError" | "LockFailed" => {
            Error::NoPermission { detail: r.text }
        }
        "RPCServerOutdated" => Error::ServerBorgTooOld { detail: r.text },
        "DoesNotExist" => Error::NotThere,
        "InvalidRepository" | "InvalidRepositoryConfig" | "AtticRepository" | "NoManifestError" => {
            Error::NotARepository { detail: r.text }
        }
        "NeedsPassphrase" => Error::PassphraseNeeded,
        "PassphraseWrong" | "PasswordRetriesExceeded" => Error::PassphraseWrong,
        "KeyfileNotFoundError" | "RepoKeyNotFoundError" => Error::KeyMissing,
        "NeedsRecovery" => Error::NeedsRecovery,
        "RepositoryReplay"
        | "EncryptionMethodMismatch"
        | "RepositoryIDNotUnique"
        | "TAMRequiredError"
        | "TAMInvalid" => Error::NotTrusted { detail: r.text },
        "ObjectNotFound" | "IntegrityError" | "ArchiveTAMInvalid" => {
            Error::Damaged { detail: r.text }
        }
        "MandatoryFeatureUnsupported" => Error::BorgUnsupported { version: r.text },
        _ => Error::Borg {
            code: None,
            message: format!("{}: {}", r.name, r.text),
        },
    }
}

fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for part in bytes.chunks(3) {
        let n = part.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - part.len()));
        for i in 0..4 {
            if i <= part.len() {
                out.push(LETTERS[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
#[path = "link_tests.rs"]
mod tests;
