//! What the Overview says, apart from drawing it.

use std::path::PathBuf;

use backups_core::{ArchiveId, Time};
use backups_import::{Program, Rival};
use backups_plan::{Button, By, Line, Maker, Problem, Standing, State, Step, standing};

use super::Model;
use crate::fl;
use crate::model::Page;
use crate::summary::{self, Mood};

/// A button of the Overview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    BackUpNow,
    Stop,
    TurnOn,
    TryAgain,
    ChooseFolders,
    /// Back up every hour from now on, where it was only by hand.
    TurnOnSchedule,
    /// Set up backups by this app, when no program makes them.
    MakeHere,
    /// The same, with what Vorta does now taken over.
    SwitchFromVorta,
    OpenVorta,
    LetVorta,
    OpenProgram(Program),
    /// Not to say again that this program backs up too.
    Dismiss(Program),
    KeepFewer,
    ChoosePlace,
    /// The same, to leave damaged backups behind.
    StartNew,
    CheckDisk,
    StopBackingUp(PathBuf),
    /// The answer to a backup with far fewer files.
    FewerIsFine(ArchiveId),
    /// The answer to a folder that has no files, with the time of its last backup.
    ShouldBeEmpty(PathBuf, Option<Time>),
    /// The answer to a disk that is not in its folder.
    MayBeAway(PathBuf),
    RemoveOld(u32),
    /// The answer to backups dated in the future.
    DoNotCount(Vec<ArchiveId>),
    Unlock,
    Details,
    /// Signs in to a server that does not let this computer in.
    SignIn,
}

impl Act {
    pub fn words(&self) -> String {
        match self {
            Act::BackUpNow => fl!("back-up-now"),
            Act::Stop => fl!("stop"),
            Act::TurnOn | Act::TurnOnSchedule => fl!("turn-on"),
            Act::TryAgain => fl!("try-again"),
            Act::ChooseFolders => fl!("choose-folders"),
            Act::MakeHere => fl!("make-here"),
            Act::SwitchFromVorta => fl!("switch-from-vorta"),
            Act::OpenVorta => fl!("open-vorta"),
            Act::LetVorta => fl!("let-vorta"),
            Act::OpenProgram(program) => fl!("open-app", name = program.name()),
            Act::Dismiss(_) => fl!("dismiss"),
            Act::KeepFewer => fl!("keep-fewer"),
            Act::ChoosePlace => fl!("choose-place"),
            Act::StartNew => fl!("start-new"),
            Act::CheckDisk => fl!("check-disk"),
            Act::StopBackingUp(_) => fl!("stop-backing-up"),
            Act::FewerIsFine(_) => fl!("fewer-is-fine"),
            Act::ShouldBeEmpty(..) => fl!("should-be-empty"),
            Act::MayBeAway(_) => fl!("may-be-away"),
            Act::RemoveOld(count) => fl!("remove-old", count = (*count as usize)),
            Act::DoNotCount(_) => fl!("do-not-count"),
            Act::Unlock => fl!("unlock-more"),
            Act::Details => fl!("details"),
            Act::SignIn => fl!("enter-password"),
        }
    }
}

/// What is wrong or waited for, with what can be done about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Callout {
    pub text: String,
    pub buttons: Vec<Act>,
    /// A field for the passphrase is under the text.
    pub passphrase: bool,
    /// It has the warning sign.
    pub warning: bool,
    /// Borg's words, shown after `Details`.
    pub details: Option<String>,
}

impl Callout {
    fn new(text: String, buttons: Vec<Act>) -> Callout {
        Callout {
            text,
            buttons,
            passphrase: false,
            warning: false,
            details: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Overview {
    pub mood: Mood,
    pub title: String,
    pub lines: Vec<String>,
    /// The one of the lines that says where the backups are, and the address.
    pub place: Option<(String, String)>,
    /// Under the title while a run is under way or about to be.
    pub bar: Option<summary::Bar>,
    /// What `Details` shows of the run under way, by name.
    pub run: Vec<(String, String)>,
    /// How often this app backs up, when it does.
    pub schedule: Option<String>,
    /// The main button.
    pub main: Option<Act>,
    /// A button that was pressed has not shown its work yet: the main button waits.
    pub busy: bool,
    /// A gray button beside the main button.
    pub link: Option<Act>,
    pub callouts: Vec<Callout>,
    /// The programs that back up elsewhere, each with the words of its row.
    pub others: Vec<(Program, String)>,
    /// Files and folders the last backup could not read.
    pub unread: u64,
    /// How many of them are folders.
    pub unread_folders: u64,
    pub tested: Option<String>,
    /// The recovery key has not been copied or saved.
    pub key_unsaved: bool,
}

fn callout(line: Line) -> Callout {
    let refused = line.about == Some(Problem::ServerRefused);
    let mut callout = Callout::new(line.text, Vec::new());
    callout.buttons = match line.button {
        None => Vec::new(),
        Some(Button::KeepFewer) => vec![Act::KeepFewer],
        Some(Button::ChoosePlace) => vec![Act::ChoosePlace],
        Some(Button::StopBackingUp(folder)) => vec![Act::StopBackingUp(folder)],
        Some(Button::FewerIsFine(backup)) => vec![Act::FewerIsFine(backup)],
        Some(Button::EmptyFolder(folder, last)) => vec![
            Act::ShouldBeEmpty(folder.clone(), last),
            Act::StopBackingUp(folder),
        ],
        Some(Button::MayBeAway(folder)) => vec![Act::MayBeAway(folder)],
        Some(Button::RemoveOld(count)) => vec![Act::RemoveOld(count)],
        Some(Button::DoNotCount(backups)) => vec![Act::DoNotCount(backups)],
        Some(Button::Unlock) => vec![Act::Unlock],
        Some(Button::Passphrase) => {
            callout.passphrase = true;
            Vec::new()
        }
        Some(Button::Details(details)) => {
            callout.details = Some(details);
            vec![Act::Details]
        }
        Some(Button::Vorta) => {
            callout.warning = true;
            vec![Act::LetVorta, Act::OpenVorta]
        }
        Some(Button::Open(program)) => {
            callout.warning = true;
            vec![Act::OpenProgram(program)]
        }
    };
    if refused {
        callout.buttons.push(Act::SignIn);
    }
    callout
}

impl Model {
    pub fn page(&self) -> Option<Page> {
        use super::Screen::*;
        match self.screen {
            Overview => Some(Page::Overview),
            Browse | Versions | Search | Compare => Some(Page::Past),
            BackedUp => Some(Page::BackedUp),
            Starting | Setup | New | Bring => None,
        }
    }

    /// What is wrong with a chosen folder: it is not there, or has no files.
    pub fn missing(&self, folder: &std::path::Path) -> Option<String> {
        let status = &self.backups.status;
        let missing = status.missing.iter().find(|m| m.folder == folder)?;
        let what = if missing.gone {
            fl!("folder-gone")
        } else {
            fl!("folder-no-files")
        };
        Some(match missing.last {
            Some(last) => {
                let when = crate::words::day(last, self.now);
                fl!("folder-last", what = what, when = when)
            }
            None => what,
        })
    }

    /// Who is to make the backups, with what is known of the other program's.
    pub fn by(&self) -> By {
        let backups = &self.backups;
        match backups.set.as_ref().filter(|s| s.maker == Maker::Us) {
            Some(set) => By::Us(set.schedule),
            None => By::Other {
                on: match backups.vorta_stopped {
                    true => Some(false),
                    false => backups.theirs_on,
                },
                last: self.vorta_source().and(self.their_last()),
            },
        }
    }

    /// The newest backup known of those this app did not make.
    fn their_last(&self) -> Option<Time> {
        let newest = self.library.as_ref().and_then(|l| l.newest_ready());
        newest.map(|a| a.time).max(self.backups.theirs_last)
    }

    /// Under the name of who backs up: how often and when last, as far as both are known.
    fn their_line(&self) -> Option<String> {
        let last = self.their_last();
        // A schedule that is off, or that nothing runs, is said as that instead.
        let running = self.backups.theirs_on == Some(true)
            && !self.backups.vorta_stopped
            // Under a title that says nothing backs up, a schedule would say otherwise.
            && standing(&self.backups.status, self.by(), self.now) == Standing::Theirs;
        let often = self.backups.theirs_every.as_ref();
        let often = often.filter(|_| running && self.vorta_source().is_some());
        match (often.and_then(crate::words::their_often), last) {
            (Some(often), Some(last)) => {
                let when = crate::words::when_in_words(last, self.now);
                Some(fl!("often-last-backup", schedule = often, when = when))
            }
            (Some(often), None) => Some(often),
            (None, last) => {
                last.map(|last| fl!("last-backup", when = summary::age(last, self.now)))
            }
        }
    }

    /// Who backs this computer up while this app does not, and the button for having this app do it.
    pub fn made_elsewhere(&self) -> (String, Act) {
        match standing(&self.backups.status, self.by(), self.now) {
            Standing::Theirs => (fl!("made-by-vorta"), Act::SwitchFromVorta),
            _ => (fl!("none-made-here"), Act::MakeHere),
        }
    }

    /// Another program that backs up to the place of this app's own backups.
    fn sharing(&self) -> Option<&Rival> {
        let set = self.backups.set.as_ref().filter(|s| s.maker == Maker::Us)?;
        let ours = &set.place.location;
        let rivals = self.backups.rivals.iter();
        // Vorta has its own words, by its schedule.
        rivals
            .filter(|r| r.program != Program::Vorta)
            .find(|r| r.places.iter().any(|p| p.same_place(ours)))
    }

    /// The programs that back up elsewhere. Vorta is left out where the page speaks of it anyway.
    fn elsewhere(&self) -> impl Iterator<Item = &Rival> {
        let ours = self.backups.set.as_ref().filter(|s| s.maker == Maker::Us);
        let ours = ours.map(|s| &s.place.location);
        let vorta_named = self.vorta_source().is_some();
        self.backups.rivals.iter().filter(move |r| {
            let same = ours.is_some_and(|ours| r.places.iter().any(|p| p.same_place(ours)));
            !(same || r.program == Program::Vorta && vorta_named)
        })
    }

    /// The rows about other programs, but for the one the page's title names.
    fn other_rows(&self, except: Option<Program>) -> Vec<(Program, String)> {
        self.elsewhere()
            .filter(|r| Some(r.program) != except && !self.settings.quiet.contains(&r.program))
            .map(|r| {
                let name = r.program.name();
                let words = match r.every.as_ref().and_then(crate::words::their_often) {
                    Some(often) => {
                        let mut letters = often.chars();
                        let first = letters.next().into_iter().flat_map(char::to_lowercase);
                        format!("{name}, {}{}", first.collect::<String>(), letters.as_str())
                    }
                    None => name.to_owned(),
                };
                (r.program, words)
            })
            .collect()
    }

    /// What the dialog of the row about `program` says.
    pub fn other_backups(&self, program: Program) -> (String, String) {
        let name = program.name();
        let rival = self.backups.rivals.iter().find(|r| r.program == program);
        let apart = match rival.and_then(|r| r.to.as_ref()) {
            Some(to) => fl!("other-apart-to", name = name, to = to.clone()),
            None => fl!("other-apart", name = name),
        };
        let off = match program {
            Program::Vorta => fl!("other-off-vorta"),
            Program::Borgmatic => fl!("other-off-timer"),
            _ => fl!("other-off", name = name),
        };
        (
            fl!("backs-up-too", name = name),
            format!("{apart}\n\n{off}"),
        )
    }

    pub fn overview(&self) -> Overview {
        let backups = &self.backups;
        let status = &backups.status;
        let mut view = Overview {
            mood: Mood::Paused,
            title: String::new(),
            lines: Vec::new(),
            place: None,
            bar: None,
            run: Vec::new(),
            schedule: None,
            main: None,
            busy: false,
            link: None,
            callouts: Vec::new(),
            others: Vec::new(),
            unread: 0,
            unread_folders: 0,
            tested: None,
            key_unsaved: false,
        };
        let by = self.by();
        let Some(set) = backups.set.as_ref().filter(|s| s.maker == Maker::Us) else {
            let gone = backups.settings_gone();
            let (title, act) = self.made_elsewhere();
            view.mood = match act {
                Act::SwitchFromVorta => Mood::Fine,
                _ => Mood::NeedsYou,
            };
            view.title = if backups.broken {
                view.mood = Mood::NeedsYou;
                fl!("settings-broken")
            } else if gone {
                view.mood = Mood::NeedsYou;
                fl!("settings-gone")
            } else {
                title
            };
            // A program that does back up is named: nothing here would be untrue.
            let other = self
                .elsewhere()
                .find(|_| !backups.broken && !gone && self.vorta_source().is_none());
            if let Some(other) = other {
                view.mood = Mood::Fine;
                view.title = fl!("made-by", name = other.program.name());
            }
            let named = other.map(|r| r.program);
            view.lines.extend(self.their_line());
            view.main = (!backups.broken).then_some(act);
            if self.vorta_source().is_some() {
                let why = if backups.theirs_on == Some(false) {
                    Some(fl!("vorta-off"))
                } else {
                    backups.vorta_stopped.then(|| fl!("vorta-stopped"))
                };
                view.callouts
                    .extend(why.map(|why| Callout::new(why, vec![Act::OpenVorta])));
            }
            // One way into Vorta is enough.
            let open = view.callouts.is_empty().then_some(Act::OpenVorta);
            for said in backups.handed_back.iter().flatten() {
                let buttons = open.clone().into_iter().collect();
                view.callouts.push(Callout::new(said.clone(), buttons));
            }
            view.others = self.other_rows(named);
            return view;
        };
        let now = self.now;
        let found = standing(status, by, now);
        let running = matches!(status.state, State::Running { .. });
        let starting = backups.starting && !running;
        let stopping = backups.stopping && running;
        view.busy = starting || stopping;
        view.key_unsaved = !set.key_saved && !set.unencrypted;
        view.mood = if starting {
            Mood::Running
        } else {
            summary::mood(status, by, now)
        };
        view.title = if stopping {
            fl!("stopping")
        } else if starting {
            summary::starting(status)
        } else {
            summary::headline(status, by, now)
        };
        view.unread = status.last_good.as_ref().map_or(0, |g| g.unread);
        view.unread_folders = status.last_good.as_ref().map_or(0, |g| g.unread_folders);
        view.tested = status
            .tested
            .as_ref()
            .filter(|t| t.differ == 0)
            .map(|t| fl!("tested", when = crate::words::day(t.time, now)));
        view.schedule = Some(crate::words::often(set.schedule));
        // Said at once: the runner finds it only at its next look.
        if !matches!(status.state, State::Held(_))
            && let Some(rival) = self.sharing()
        {
            let mut card = callout(backups_plan::uses_the_same(rival.program));
            // borgmatic's has no button.
            card.warning = true;
            view.callouts.push(card);
        }
        if running || starting {
            if status.last_good.is_none() {
                view.lines.push(fl!("first-takes-longest"));
                view.lines.push(fl!("may-close"));
            }
        } else {
            view.lines.extend(summary::last_good(status, by, now));
            view.lines.extend(summary::last_size(status));
            if backups.theirs_on != Some(true) {
                view.lines.extend(summary::next(status, by, now));
            }
            let line = self.place_line(&set.place);
            view.place = Some((line.clone(), set.place.location.url.clone()));
            view.lines.push(line);
        }
        // The sign that it moves is there from the press on, in the place of the later bar.
        view.bar = match summary::bar(&status.state) {
            None if starting => Some(summary::Bar {
                part: None,
                line: None,
                timed: false,
            }),
            bar => bar.filter(|_| !stopping),
        };
        if running || starting {
            view.run = self.run_details(&set.place);
        }
        if backups.theirs_on == Some(true) && !matches!(status.state, State::Held(_)) {
            view.callouts
                .push(Callout::new(fl!("set-vorta-manual"), vec![Act::OpenVorta]));
            view.main = running.then_some(Act::Stop);
            view.others = self.other_rows(None);
            return view;
        }
        view.main = self.main_button(&found, starting);
        if by == By::Us(backups_plan::Schedule::Manual) && matches!(found, Standing::Old(_)) {
            view.link = Some(Act::TurnOnSchedule);
        }
        view.others = self.other_rows(None);
        if starting {
            return view;
        }
        let cause = match &found {
            Standing::Never(problem) => problem.as_ref(),
            other => summary::cause(other),
        };
        for line in summary::lines(status, by, now) {
            // The time left of a run is part of how it is doing, not something to act on.
            if running && line.button.is_none() {
                // The time left is under the bar.
                let timed = view.bar.as_ref().is_some_and(|b| b.timed);
                let time = matches!(status.state, State::Running { left: Some(left), .. }
                    if timed && line.text == backups_plan::time_left(left));
                if !time {
                    view.lines.push(line.text);
                }
            } else {
                view.callouts.push(callout(line));
            }
        }
        self.way_on(cause, &set.place, &mut view);
        view
    }

    /// What to do about the trouble of the large line where trying again does not help.
    fn way_on(&self, cause: Option<&Problem>, place: &backups_plan::Place, view: &mut Overview) {
        let act = match cause {
            Some(Problem::Damaged(_)) => Act::StartNew,
            // Where the large line says it, no card does.
            Some(Problem::ServerRefused)
                if place.location.is_remote()
                    && !view
                        .callouts
                        .iter()
                        .any(|c| c.buttons.contains(&Act::SignIn)) =>
            {
                Act::SignIn
            }
            Some(Problem::TestFailed { .. }) if place.location.is_remote() => {
                view.lines.push(fl!("check-server-disk"));
                return;
            }
            Some(Problem::TestFailed { .. }) if self.backups.disk_tool => Act::CheckDisk,
            Some(Problem::TestFailed { .. }) => {
                view.lines.push(fl!("check-backup-disk"));
                return;
            }
            Some(Problem::NeedsBorg) => {
                view.lines.push(fl!("reinstall-for-borg"));
                return;
            }
            _ => return,
        };
        match view
            .callouts
            .iter_mut()
            .find(|c| c.details.is_some() && c.text.is_empty())
        {
            Some(card) => card.buttons.insert(0, act),
            None => view
                .callouts
                .insert(0, Callout::new(String::new(), vec![act])),
        }
    }

    /// Only what is known of the run. What appears stays, so that rows do not come and go.
    fn run_details(&self, place: &backups_plan::Place) -> Vec<(String, String)> {
        let status = &self.backups.status;
        let mut rows = Vec::new();
        if let State::Running {
            step: Step::BackingUp,
            files,
            new_bytes,
            read,
            ..
        } = status.state
        {
            if let Some(speed) = status.going.speed {
                let size = crate::words::size(speed);
                rows.push((fl!("run-speed"), fl!("run-speed-value", size = size)));
            }
            if files > 0 {
                rows.push((fl!("run-files"), crate::words::count(files)));
                let sent = crate::words::size(new_bytes);
                let read = crate::words::size(read.max(new_bytes));
                rows.push((
                    fl!("run-sent"),
                    fl!("run-sent-value", sent = sent, read = read),
                ));
            }
            if let Some(folder) = &status.going.folder {
                rows.push((fl!("run-folder"), format!("/{}", folder.display())));
            }
        }
        if let Some(began) = status.going.began {
            rows.push((fl!("run-started"), crate::words::moment(began, self.now)));
        }
        let plain = crate::words::place(&place.location, place.disk.as_ref());
        rows.push((fl!("run-place"), plain));
        rows
    }

    /// `On Archive, in Backups-tern · 66 GB free`
    fn place_line(&self, place: &backups_plan::Place) -> String {
        let plain = crate::words::place(&place.location, place.disk.as_ref());
        match self.backups.free {
            Some(free) => {
                let size = crate::words::size(free);
                fl!("on-place-free", place = plain, size = size)
            }
            None => plain,
        }
    }

    fn main_button(&self, found: &Standing, starting: bool) -> Option<Act> {
        let status = &self.backups.status;
        let cause = match found {
            Standing::Never(problem) => problem.as_ref(),
            other => summary::cause(other),
        };
        let offered = backups_plan::lines(status, crate::words::local(self.now))
            .into_iter()
            .find(|l| cause.is_some() && l.about.as_ref() == cause)
            .and_then(|l| l.button);
        let now = summary::can_run(status, self.by()).then_some(Act::BackUpNow);
        match found {
            Standing::Running(_) => Some(Act::Stop),
            Standing::NotRunning => Some(Act::TurnOn),
            // The runner holds every run until Vorta's schedule is off.
            _ if matches!(status.state, State::Held(_)) => None,
            _ if starting => Some(Act::BackUpNow),
            _ => match (cause, offered) {
                (Some(Problem::NoFiles), _) => Some(Act::ChooseFolders),
                (Some(Problem::ServerAway { .. } | Problem::Locked | Problem::LockUnseen), _) => {
                    now.map(|_| Act::TryAgain)
                }
                // Its card is left out under a title that says the same.
                (_, Some(Button::KeepFewer)) if summary::cause(found).is_some() => {
                    Some(Act::KeepFewer)
                }
                (_, Some(Button::ChoosePlace)) if summary::cause(found).is_some() => {
                    Some(Act::ChoosePlace)
                }
                _ => now,
            },
        }
    }
}
