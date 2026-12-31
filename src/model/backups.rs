//! The backups this computer makes: the set in `backups.json`, how the runner is doing, and what the Overview,
//! the Folders page and Settings change.

use std::path::PathBuf;

use backups_core::{ArchiveInfo, Secret, Time};
use backups_import::{Install, Rival};
use backups_plan::{Group, Held, Keep, Maker, Problem, Schedule, Set, State, Status, plan};
use chrono::TimeZone;

use super::{Auth, DeleteAsk, Effect, Model};
use crate::fl;
use crate::model::msg::{BackupsMsg, KeepChoice, KeepField, Work};
use crate::model::restore::Notice;
use crate::words;

/// A rule under which backups are removed, waiting for a yes.
/// How close presses of − and + are to count as one change.
const ONE_CHANGE: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    pub keep: Keep,
    pub remove: usize,
    /// For backups that a confirmed rule would take: when the oldest and the newest of them were made. The rule is the
    /// one there is, and the yes is all that is new.
    pub old: Option<Option<(Time, Time)>>,
}

/// What a rule would do with the backups there are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub kept: usize,
    pub total: usize,
    /// When the backups that go were made, newest first.
    pub removed: Vec<Time>,
}

/// `last` as `Status::last_with` has it.
pub fn preview<Tz: TimeZone>(keep: &Keep, ours: &[ArchiveInfo], last: &[Time], tz: &Tz) -> Preview {
    let plan = plan(keep, ours, last, tz);
    let mut removed: Vec<Time> = ours
        .iter()
        .filter(|a| plan.remove.contains(&a.id))
        .map(|a| a.time)
        .collect();
    removed.sort_by_key(|t| std::cmp::Reverse(*t));
    Preview {
        kept: plan.keep.len(),
        total: ours.len(),
        removed,
    }
}

#[derive(Default)]
pub struct Backups {
    pub set: Option<Set>,
    /// `backups.json` cannot be used. Nothing is written over it.
    pub broken: bool,
    pub status: Status,
    /// Whether the other program's schedule is on for our place; `None` while that is not known.
    pub theirs_on: Option<bool>,
    /// The other programs that back up on their own now.
    pub rivals: Vec<Rival>,
    /// Vorta made the backups, and no Vorta runs that could make one.
    pub vorta_stopped: bool,
    pub disk_tool: bool,
    /// The other program's last backup, as its own records say.
    pub theirs_last: Option<Time>,
    /// The schedule of the other program, when it has one that is on.
    pub theirs_every: Option<backups_import::Schedule>,
    pub free: Option<u64>,
    /// Our full backups, for the keep preview.
    pub ours: Vec<ArchiveInfo>,
    /// Names of files the last backup could not read.
    pub unread: Vec<String>,
    pub unread_open: bool,
    pub details_open: bool,
    /// The program whose dialog about backing up too is up.
    pub other_open: Option<backups_import::Program>,
    pub removals_open: bool,
    /// Whether the applet is on the panel; `None` when the panel's list cannot be read.
    pub panel: Option<bool>,
    /// "Past versions" in the menu of Files; `None` when that menu is out of reach.
    pub files_menu: Option<crate::files_menu::State>,
    /// The passphrase typed on the Overview.
    pub passphrase: String,
    pub ask: Option<Ask>,
    /// "Delete this backup…" is asking.
    pub delete: Option<DeleteAsk>,
    /// The text of the rule being added.
    pub rule: Option<String>,
    /// "Custom" was chosen for what is kept: the numbers show even where they match a choice by name.
    pub custom: bool,
    /// The number fields of Settings while they are typed in.
    pub numbers: [Option<String>; 4],
    /// The set before the last change that can be undone.
    pub undo: Option<Set>,
    /// Said after backups were handed back to the other program.
    pub handed_back: Option<Vec<String>>,
    pub sizes: Option<Sizes>,
    /// The key was copied and the user has not said that it is saved.
    pub copied: bool,
    /// When a number of what is kept was last stepped, while that is the change that Undo takes back.
    stepped: Option<std::time::Instant>,
    /// The next run was asked for and has not shown in the status yet.
    pub starting: bool,
    /// The run was asked to stop and still shows.
    pub stopping: bool,
}

impl Backups {
    /// The runner knows a set from before, and finds no settings.
    pub fn settings_gone(&self) -> bool {
        self.set.is_none() && self.status.troubles().any(|t| t.what == Problem::Settings)
    }
}

/// Sizes of the folders and of what each group leaves out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sizes {
    pub roots: Vec<(PathBuf, u64)>,
    pub groups: Vec<(Group, u64)>,
    /// Git repositories inside what is left out.
    pub kept: Vec<PathBuf>,
    /// Room left where the backups go, when that is a folder or disk that is there.
    pub free: Option<u64>,
    /// Everything was walked.
    pub done: bool,
}

impl Sizes {
    /// Takes in what one folder was measured to hold.
    pub(crate) fn add(&mut self, root: &std::path::Path, found: &backups_plan::Sizes) {
        self.roots.push((root.to_owned(), found.included.bytes));
        for (group, size) in &found.per_group {
            match self.groups.iter_mut().find(|(g, _)| g == group) {
                Some(entry) => entry.1 += size.bytes,
                None => self.groups.push((*group, size.bytes)),
            }
        }
        self.kept.extend(found.kept_repos.iter().cloned());
    }

    pub fn group(&self, group: Group) -> Option<u64> {
        self.groups
            .iter()
            .find(|(g, _)| *g == group)
            .map(|(_, s)| *s)
    }

    /// Whether the folder's size may still grow: the folders are measured one after the other, so it is the last
    /// one or one that has not started.
    pub fn counting(&self, root: &std::path::Path) -> bool {
        !self.done
            && (self.root(root).is_none() || self.roots.last().is_some_and(|(r, _)| r == root))
    }

    pub fn root(&self, root: &std::path::Path) -> Option<u64> {
        self.roots.iter().find(|(r, _)| r == root).map(|(_, s)| *s)
    }

    pub fn skipped(&self) -> u64 {
        self.groups.iter().map(|(_, s)| s).sum()
    }
}

impl Model {
    /// The rule that the page shows: the one being asked about while a dialog asks, the saved one otherwise.
    pub fn shown_keep(&self, set: &Set) -> Keep {
        self.backups.ask.as_ref().map_or(set.keep, |ask| ask.keep)
    }

    /// Whether this window's set is the one that makes the backups.
    pub fn making(&self) -> bool {
        self.backups
            .set
            .as_ref()
            .is_some_and(|s| s.maker == Maker::Us)
    }

    pub(super) fn save_set(&mut self) -> Effect {
        Effect::Backups(Work::Save(Box::new(
            self.backups.set.clone().expect("a set"),
        )))
    }

    /// Changes the set, saves it and offers to take it back.
    fn change(&mut self, what: String, change: impl FnOnce(&mut Set)) -> Vec<Effect> {
        let Some(set) = &mut self.backups.set else {
            return Vec::new();
        };
        let before = set.clone();
        change(set);
        if *set == before {
            return Vec::new();
        }
        self.backups.stepped = None;
        self.backups.undo = Some(before);
        vec![
            self.save_set(),
            Effect::Toast(Some(Notice {
                text: what,
                undo: true,
            })),
        ]
    }

    /// Changes the set and saves it, for what a switch shows by itself.
    fn keep_change(&mut self, change: impl FnOnce(&mut Set)) -> Vec<Effect> {
        let Some(set) = &mut self.backups.set else {
            return Vec::new();
        };
        let before = set.clone();
        change(set);
        if *set == before {
            return Vec::new();
        }
        vec![self.save_set()]
    }

    /// Takes back the last change of the set. `None` when there is none.
    pub(super) fn undo_set(&mut self) -> Option<Vec<Effect>> {
        let mut before = self.backups.undo.take()?;
        // What is to be deleted has its own way back.
        if let Some(set) = &mut self.backups.set {
            before.unwanted = std::mem::take(&mut set.unwanted);
        }
        self.backups.set = Some(before);
        Some(vec![self.save_set(), Effect::Toast(None)])
    }

    fn set_keep(&mut self, keep: Keep) -> Vec<Effect> {
        let now = self.now;
        let last = self.backups.status.last_with();
        let preview = preview(&keep, &self.backups.ours, &last, &chrono::Local);
        let removed = preview.removed.len();
        // Removed backups do not come back, so a rule that takes many is asked about first.
        let many = removed * 2 > preview.total;
        if removed > 0 && (keep == Keep::LESS || many) {
            self.backups.ask = Some(Ask {
                keep,
                remove: removed,
                old: None,
            });
            return Vec::new();
        }
        self.change(fl!("keep-changed"), |set| {
            set.keep = keep;
            set.keep_changed = Some(now);
        })
    }

    pub(super) fn backups_update(&mut self, msg: BackupsMsg) -> Vec<Effect> {
        let now = self.now;
        match msg {
            BackupsMsg::Status {
                status,
                theirs_on,
                theirs_last,
                theirs_every,
                free,
                unread,
            } => {
                self.backups.stopping &= matches!(status.state, State::Running { .. });
                self.backups.theirs_last = theirs_last;
                self.backups.theirs_every = theirs_every;
                self.backups.free = free;
                if status.tick != self.backups.status.tick
                    || status.state != self.backups.status.state
                {
                    self.backups.starting = false;
                }
                let new_good = status.last_good != self.backups.status.last_good;
                let ran = matches!(self.backups.status.state, State::Running { .. })
                    && !matches!(status.state, State::Running { .. });
                // The other schedule was just turned off: a run now takes the hold off, not the next tick.
                let released = self.backups.theirs_on == Some(true)
                    && theirs_on != Some(true)
                    && matches!(status.state, State::Held(_));
                let deleted = status.deleted != self.backups.status.deleted;
                self.backups.status = *status;
                self.backups.theirs_on = theirs_on;
                self.backups.unread = unread;
                let mut effects = Vec::new();
                if released {
                    effects.push(Effect::Backups(Work::Tick));
                }
                if new_good {
                    effects.extend(self.refresh_backups());
                }
                if ran || new_good || deleted {
                    effects.extend(self.read_new_backups());
                }
                if deleted {
                    effects.extend(self.drop_deleted());
                }
                return effects;
            }
            BackupsMsg::Others {
                rivals,
                vorta_stopped,
                disk_tool,
            } => {
                self.backups.disk_tool = disk_tool;
                self.backups.rivals = rivals;
                self.backups.vorta_stopped = vorta_stopped;
            }
            BackupsMsg::DeleteAsk(archive) => return self.ask_delete(archive),
            BackupsMsg::DeleteLoss { archive, loss } => {
                if self.stays(archive).is_none() {
                    self.backups.delete = Some(DeleteAsk { archive, loss });
                }
            }
            BackupsMsg::Delete(yes) => return self.answer_delete(yes),
            BackupsMsg::DeleteNot(archive) => return self.delete_not(archive),
            BackupsMsg::ShowOther(program) => self.backups.other_open = program,
            BackupsMsg::Dismiss(program) => {
                self.backups.other_open = None;
                if !self.settings.quiet.contains(&program) {
                    self.settings.quiet.push(program);
                    return vec![Effect::Save(self.settings.clone())];
                }
            }
            BackupsMsg::OpenProgram(program) => {
                self.backups.other_open = None;
                let rival = self.backups.rivals.iter().find(|r| r.program == program);
                let install = rival.map_or(Install::Package, |r| r.install);
                return vec![Effect::Backups(Work::OpenProgram(program, install))];
            }
            BackupsMsg::CheckDisk => {
                let disk = self
                    .backups
                    .set
                    .as_ref()
                    .and_then(|s| s.place.disk.as_ref());
                let uuid = disk.map(|d| d.uuid.clone());
                return vec![Effect::Backups(Work::OpenDisks(uuid))];
            }
            BackupsMsg::Ours(ours) => self.backups.ours = ours,
            BackupsMsg::Panel(panel) => self.backups.panel = panel,
            BackupsMsg::FilesMenu(state) => self.backups.files_menu = state,
            BackupsMsg::Sizes(sizes) => {
                // What was found in skipped folders is backed up all the same.
                if let Some(new) = &mut self.new {
                    if sizes.done {
                        new.set.skip.kept = sizes.kept.clone();
                    }
                    new.sizes = Some(sizes);
                } else {
                    let kept = sizes.done.then(|| sizes.kept.clone());
                    self.backups.sizes = Some(sizes);
                    if let Some(kept) = kept {
                        return self.keep_change(|set| set.skip.kept = kept);
                    }
                }
            }
            BackupsMsg::Failed(text) => {
                self.backups.starting = false;
                return vec![Effect::Toast(Some(Notice { text, undo: false }))];
            }
            BackupsMsg::BackUpNow => {
                self.backups.starting = true;
                return vec![Effect::Backups(Work::RunNow)];
            }
            BackupsMsg::Stop => {
                self.backups.stopping = true;
                return vec![Effect::Backups(Work::Stop)];
            }
            BackupsMsg::TurnOn => return vec![Effect::Backups(Work::Timer(true))],
            BackupsMsg::OpenVorta => {
                self.backups.other_open = None;
                return vec![Effect::Backups(Work::OpenVorta)];
            }
            BackupsMsg::LetVorta => return self.made_by(false),
            BackupsMsg::MadeByUs(us) => return self.made_by(us),
            BackupsMsg::StopBackingUp(folder) => {
                let name = folder_name(&folder);
                let effects = self.change(fl!("folder-removed", name = name), |set| {
                    set.roots.retain(|r| *r != folder)
                });
                return answered(effects);
            }
            BackupsMsg::FewerIsFine(backup) => {
                return answered(self.keep_change(|set| set.fewer_ok = Some(backup)));
            }
            BackupsMsg::ShouldBeEmpty(folder, last) => {
                return answered(self.keep_change(|set| {
                    set.empty_ok.retain(|(of, _)| *of != folder);
                    set.empty_ok.push((folder, last.unwrap_or_default()));
                }));
            }
            BackupsMsg::MayBeAway(folder) => {
                let name = folder_name(&folder);
                let effects = self.change(fl!("away-is-fine", name = name), |set| {
                    set.may_be_away.push(folder);
                });
                return answered(effects);
            }
            BackupsMsg::DoNotCount(backups) => {
                let effects = self.change(fl!("not-counted"), |set| {
                    set.not_counted.extend(backups);
                });
                let mut effects = answered(effects);
                effects.extend(self.refresh_backups());
                return effects;
            }
            BackupsMsg::RemoveOld => {
                let waiting = self.backups.status.held.iter().find_map(|h| match h {
                    Held::Unconfirmed(count) => Some(*count as usize),
                    _ => None,
                });
                if let (Some(set), Some(remove)) = (&self.backups.set, waiting) {
                    let last = self.backups.status.last_with();
                    let preview = preview(&set.keep, &self.backups.ours, &last, &chrono::Local);
                    // Newest first. None before the backups are read.
                    let dates = preview.removed.last().zip(preview.removed.first());
                    self.backups.ask = Some(Ask {
                        keep: set.keep,
                        remove,
                        old: Some(dates.map(|(a, b)| (*a, *b))),
                    });
                }
            }
            BackupsMsg::Unlock => {
                if let Some(set) = &self.backups.set {
                    return vec![Effect::Backups(Work::Unlock(Box::new(set.clone())))];
                }
            }
            BackupsMsg::Passphrase(text) => self.backups.passphrase = text,
            BackupsMsg::SubmitPassphrase => {
                if let Some(set) = &self.backups.set
                    && !self.backups.passphrase.is_empty()
                {
                    let secret = Secret::new(std::mem::take(&mut self.backups.passphrase));
                    return vec![Effect::Backups(Work::SavePassphrase {
                        set: Box::new(set.clone()),
                        secret,
                    })];
                }
            }
            BackupsMsg::Details => self.backups.details_open ^= true,
            BackupsMsg::RunDetails => {
                self.settings.run_details ^= true;
                return vec![Effect::Save(self.settings.clone())];
            }
            BackupsMsg::ShowUnread => self.backups.unread_open ^= true,
            BackupsMsg::ShowRemovals => self.backups.removals_open ^= true,
            BackupsMsg::Schedule(schedule) => {
                let off = schedule == Schedule::Manual;
                let mut effects = self.keep_change(|set| set.schedule = schedule);
                if !effects.is_empty() && self.making() {
                    let on = !off || self.deletion_pending();
                    effects.push(Effect::Backups(Work::Timer(on)));
                }
                return effects;
            }
            BackupsMsg::Metered(on) => return self.keep_change(|set| set.metered = on),
            BackupsMsg::Keep(choice) => {
                self.backups.numbers = Default::default();
                self.backups.custom = choice == KeepChoice::Custom;
                let keep = match choice {
                    KeepChoice::Everything => Keep::EVERYTHING,
                    KeepChoice::Standard => Keep::STANDARD,
                    KeepChoice::Less => Keep::LESS,
                    // The numbers on screen start to count.
                    KeepChoice::Custom => {
                        let Some(set) = &self.backups.set else {
                            return Vec::new();
                        };
                        if !set.keep.everything {
                            return Vec::new();
                        }
                        Keep {
                            everything: false,
                            ..set.keep
                        }
                    }
                };
                return self.set_keep(keep);
            }
            BackupsMsg::KeepText(field, text) => {
                if text.chars().all(|c| c.is_ascii_digit()) && text.len() <= 5 {
                    self.backups.numbers[field as usize] = Some(text);
                }
            }
            BackupsMsg::KeepSubmit => return self.submit_numbers(),
            BackupsMsg::KeepStep(field, up) => return self.step_number(field, up),
            BackupsMsg::ConfirmKeep(yes) => {
                let Some(ask) = self.backups.ask.take() else {
                    return Vec::new();
                };
                if yes && ask.old.is_some() {
                    return answered(self.keep_change(|set| set.keep_confirmed = Some(set.keep)));
                }
                if yes {
                    return self.keep_change(|set| {
                        set.keep = ask.keep;
                        set.keep_confirmed = Some(ask.keep);
                        set.keep_changed = Some(now);
                    });
                }
            }
            BackupsMsg::ShowInPanel(on) => {
                return vec![Effect::Backups(Work::Panel(on))];
            }
            BackupsMsg::ShowInFilesMenu(on) => {
                return vec![Effect::Backups(Work::FilesMenu(on))];
            }
            BackupsMsg::CopyKey => {
                if let Some(set) = &self.backups.set {
                    return vec![Effect::Backups(Work::Note {
                        set: Box::new(set.clone()),
                        file: None,
                        bare: self.bare_key,
                    })];
                }
            }
            BackupsMsg::SaveKey => {
                if let Some(new) = &mut self.new {
                    new.ask_key = false;
                }
                return vec![Effect::Backups(Work::ChooseKeyFile)];
            }
            BackupsMsg::KeyFile(file) => {
                if let Some(set) = self
                    .new
                    .as_ref()
                    .map(|n| &n.set)
                    .or(self.backups.set.as_ref())
                {
                    let secret = self.new.as_ref().and_then(|n| n.key.clone());
                    return vec![Effect::Backups(match secret {
                        Some(secret) => Work::NewNote {
                            set: Box::new(set.clone()),
                            secret,
                            file,
                        },
                        None => Work::Note {
                            set: Box::new(set.clone()),
                            file: Some(file),
                            bare: false,
                        },
                    })];
                }
            }
            BackupsMsg::KeyKept { on_backup_disk } => {
                let mut effects = self.key_kept();
                if on_backup_disk {
                    effects.push(Effect::Toast(Some(Notice {
                        text: fl!("key-on-backup-disk"),
                        undo: false,
                    })));
                }
                return effects;
            }
            BackupsMsg::KeyIsSaved => return self.key_kept(),
            BackupsMsg::Clip(note) => {
                // What is only on the clipboard is not saved: the row asks until the user says it is.
                let saved = match (&mut self.new, &self.backups.set) {
                    (Some(new), _) => {
                        new.copied = !new.set.key_saved;
                        new.set.key_saved
                    }
                    (None, set) => {
                        let saved = set.as_ref().is_some_and(|s| s.key_saved);
                        self.backups.copied = !saved;
                        saved
                    }
                };
                let mut effects = vec![Effect::Backups(Work::Copy(note))];
                if saved {
                    effects.push(Effect::Toast(Some(Notice {
                        text: fl!("key-copied"),
                        undo: false,
                    })));
                }
                return effects;
            }
            BackupsMsg::Group(group, on) => {
                return self.keep_change(|set| {
                    set.skip.groups.insert(group, on);
                });
            }
            BackupsMsg::ChooseRoot => return vec![Effect::Backups(Work::ChooseRoot)],
            BackupsMsg::RootChosen(folder) => {
                return self.keep_change(|set| {
                    if !set.roots.contains(&folder) {
                        set.roots.push(folder);
                    }
                });
            }
            BackupsMsg::RemoveRoot(n) => {
                let Some(root) = self.backups.set.as_ref().and_then(|s| s.roots.get(n)) else {
                    return Vec::new();
                };
                let name = folder_name(root);
                return self.change(fl!("folder-removed", name = name), |set| {
                    set.roots.remove(n);
                });
            }
            BackupsMsg::AddRule => self.backups.rule = Some(String::new()),
            BackupsMsg::RuleText(text) => {
                if self.backups.rule.is_some() {
                    self.backups.rule = Some(text);
                }
            }
            BackupsMsg::CloseRule => self.backups.rule = None,
            BackupsMsg::SaveRule => {
                // Borg's rules have no leading slash.
                let text = self
                    .backups
                    .rule
                    .as_deref()
                    .unwrap_or_default()
                    .trim()
                    .trim_start_matches('/')
                    .to_owned();
                if text.is_empty() {
                    return Vec::new();
                }
                self.backups.rule = None;
                return self.keep_change(|set| {
                    if !set.skip.rules.iter().any(|r| r.text == text) {
                        set.skip.rules.push(backups_import::Rule {
                            text,
                            enabled: true,
                        });
                    }
                });
            }
            BackupsMsg::RuleOn(n, on) => {
                return self.keep_change(|set| {
                    if let Some(rule) = set.skip.rules.get_mut(n) {
                        rule.enabled = on;
                    }
                });
            }
            BackupsMsg::RemoveRule(n) => {
                return self.change(fl!("rule-removed"), |set| {
                    if n < set.skip.rules.len() {
                        set.skip.rules.remove(n);
                    }
                });
            }
        }
        Vec::new()
    }

    fn step_number(&mut self, field: KeepField, up: bool) -> Vec<Effect> {
        let Some(keep) = self.backups.set.as_ref().map(|s| s.keep) else {
            return Vec::new();
        };
        let saved = match field {
            KeepField::Hourly => keep.hourly,
            KeepField::Daily => keep.daily,
            KeepField::Weekly => keep.weekly,
            KeepField::Monthly => keep.monthly,
        };
        let typed = self.backups.numbers[field as usize].as_ref();
        let now = typed.and_then(|t| t.parse().ok()).unwrap_or(saved);
        let next = match (now, up) {
            (backups_plan::ALL, true) => return Vec::new(),
            // Down from "all": a number high enough to remove next to nothing.
            (backups_plan::ALL, false) => 120,
            (n, true) => n + 1,
            (n, false) => n.saturating_sub(1),
        };
        // Presses that follow each other are one change, with one Undo.
        let since = self.backups.stepped.filter(|at| at.elapsed() < ONE_CHANGE);
        let earlier = since.and_then(|_| self.backups.undo.clone());
        self.backups.numbers[field as usize] = Some(next.to_string());
        let effects = self.submit_numbers();
        // Nothing changed, or it is asked about first: what Undo takes back stays.
        if !effects.is_empty() {
            self.backups.undo = earlier.or(self.backups.undo.take());
            self.backups.stepped = Some(std::time::Instant::now());
        }
        effects
    }

    fn submit_numbers(&mut self) -> Vec<Effect> {
        let Some(mut keep) = self.backups.set.as_ref().map(|s| s.keep) else {
            return Vec::new();
        };
        let numbers = std::mem::take(&mut self.backups.numbers);
        for (field, text) in KeepField::ALL.into_iter().zip(numbers) {
            let Some(text) = text else { continue };
            // An empty field of months is every month; of the others, none.
            let empty = if field == KeepField::Monthly {
                backups_plan::ALL
            } else {
                0
            };
            let n = text.parse().unwrap_or(empty);
            match field {
                KeepField::Hourly => keep.hourly = n,
                KeepField::Daily => keep.daily = n,
                KeepField::Weekly => keep.weekly = n,
                KeepField::Monthly => keep.monthly = n,
            }
        }
        if Some(keep) == self.backups.set.as_ref().map(|s| s.keep) {
            return Vec::new();
        }
        keep.everything = false;
        self.set_keep(keep)
    }

    /// The recovery key was saved.
    fn key_kept(&mut self) -> Vec<Effect> {
        self.backups.copied = false;
        if let Some(new) = &mut self.new {
            new.copied = false;
            new.set.key_saved = true;
            return Vec::new();
        }
        self.keep_change(|set| set.key_saved = true)
    }

    fn made_by(&mut self, us: bool) -> Vec<Effect> {
        if us {
            return self.start_switch();
        }
        let Some(source) = self.vorta_source() else {
            return Vec::new();
        };
        let mut effects = vec![Effect::Backups(Work::Stop)];
        let program = fl!("vorta-makes-now");
        effects.extend(self.change(program, |set| set.maker = Maker::Other(source)));
        let takes = self.their_removal_takes_ours();
        self.backups.handed_back = takes.then(|| vec![fl!("vorta-removes-ours")]);
        effects
    }

    pub(super) fn refresh_backups(&mut self) -> Vec<Effect> {
        match &self.backups.set {
            Some(set) => vec![Effect::Backups(Work::Ours(Box::new(set.clone())))],
            None => Vec::new(),
        }
    }

    /// Loads what a run has added to the past backups.
    fn read_new_backups(&mut self) -> Vec<Effect> {
        let Some(set) = self.backups.set.as_ref().filter(|s| s.maker == Maker::Us) else {
            return Vec::new();
        };
        // Nothing was loaded: the repository may not have been there to open.
        if self.library.is_none() {
            return vec![Effect::Connect {
                location: set.place.location.clone(),
                auth: Auth::Ours(set.id.clone()),
                check: None,
                slow: false,
            }];
        }
        if self.reading.running.is_some() {
            self.read_again = true;
            return Vec::new();
        }
        self.start_reading()
    }

    /// The first backup of this computer is being made, and none can be shown yet.
    pub fn first_running(&self) -> bool {
        let status = &self.backups.status;
        let listed = self.library.as_ref().and_then(|l| l.newest_ready());
        self.making()
            && matches!(status.state, State::Running { .. })
            && status.last_good.is_none()
            && listed.is_none()
    }

    /// The T line's words for the text of an empty backup list and the like.
    pub fn moment(&self, time: Time) -> String {
        words::moment(time, self.now)
    }
}

/// The runner looks at once when a question was answered, so that it goes away.
fn answered(mut effects: Vec<Effect>) -> Vec<Effect> {
    for effect in &mut effects {
        if let Effect::Backups(Work::Save(set)) = effect {
            *effect = Effect::Backups(Work::Answer(set.clone()));
        }
    }
    effects
}

/// The last part of a path, as the toasts and rows name it.
pub fn folder_name(path: &std::path::Path) -> String {
    backups_plan::name(path).into_owned()
}
