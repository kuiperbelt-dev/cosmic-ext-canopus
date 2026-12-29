//! The restore dialog: what, where to, the conflicts, progress, the result and taking it back.

use std::path::PathBuf;
use std::sync::Arc;

use backups_core::{ArchiveId, BackupPath, Cancel, Time};
use backups_restore::{Done, Plan, Report, Request, RestoreProgress, Target, Undone};

use super::{Effect, FolderFor, Model, RestoreMsg, Screen};
use crate::fl;
use crate::words::{self, Problem};

/// What is said at the bottom of the window once something is over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    /// It offers Undo.
    pub undo: bool,
}

/// Whether something could not be restored, which a window has to say.
fn failed(report: &Report) -> bool {
    report
        .outcomes
        .iter()
        .any(|o| matches!(o.done, Done::Failed(_)))
}

/// What a restore that went through says of itself.
fn restored_words(restore: &Restore, report: &Report) -> String {
    let placed = |done: &Done| matches!(done, Done::Restored | Done::Renamed);
    // A folder that was not there is one item with many files.
    let files: u64 = report
        .outcomes
        .iter()
        .filter(|o| placed(&o.done))
        .map(|o| {
            restore
                .plan
                .iter()
                .flat_map(|p| &p.items)
                .find(|i| i.path == o.path)
                .map_or(1, |i| i.files)
        })
        .sum();
    let renamed = report
        .outcomes
        .iter()
        .filter(|o| o.done == Done::Renamed)
        .count();
    let mut words = Vec::new();
    if report.canceled {
        words.push(fl!("restore-stopped"));
    }
    if files > 0 || !report.canceled {
        words.push(fl!("restored-files", count = files));
    }
    if renamed > 0 {
        words.push(fl!("restored-renamed", count = renamed));
    }
    words.join(" · ")
}

fn undone_words(undone: &Undone) -> String {
    let mut words = vec![fl!("undo-done")];
    if !undone.kept.is_empty() {
        words.push(fl!("undo-kept", count = undone.kept.len()));
    }
    words.join(" · ")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetKind {
    NextTo,
    Original,
    Folder,
}

#[derive(Clone, Debug)]
pub enum Stage {
    /// Choosing; `plan` is `None` while it is being worked out.
    Choosing,
    Running(Option<RestoreProgress>),
    Done(Arc<Report>),
    /// Asking about what was changed since it was restored.
    AskUndo(Arc<Report>, Vec<PathBuf>),
    Undoing(Arc<Report>),
    Undone(Arc<Undone>),
    Failed(Problem),
}

#[derive(Clone, Debug)]
pub struct Restore {
    pub archive: ArchiveId,
    pub time: Time,
    pub paths: Vec<BackupPath>,
    pub bytes: u64,
    pub target: TargetKind,
    pub folder: Option<PathBuf>,
    pub plan: Option<Plan>,
    pub stage: Stage,
    pub(super) cancel: Cancel,
}

impl Restore {
    /// The dialog of one made-up file at `stage`.
    #[cfg(test)]
    pub fn at(stage: Stage) -> Restore {
        Restore {
            archive: ArchiveId([1; 32]),
            time: Time(0),
            paths: vec![BackupPath::from("home/ada/list.txt")],
            bytes: 9,
            target: TargetKind::Original,
            folder: None,
            plan: None,
            stage,
            cancel: Cancel::new(),
        }
    }

    /// Whether anything would be restored with the choices as they are.
    pub fn can_start(&self) -> bool {
        matches!(self.stage, Stage::Choosing)
            && self
                .plan
                .as_ref()
                .is_some_and(|p| p.short_of_space().is_none() && p.items.iter().any(Plan::takes))
    }

    /// Whether the last restore changed something, so that there is something to take back.
    pub fn can_undo(&self) -> bool {
        matches!(&self.stage, Stage::Done(report) if report
        .outcomes
        .iter()
        .any(|o| {
            matches!(o.done, Done::Restored | Done::Renamed) || o.trashed.is_some()
        }))
    }

    fn busy(&self) -> bool {
        matches!(self.stage, Stage::Running(_) | Stage::Undoing(_))
    }
}

impl Model {
    /// What "restore" means on the screen there is: the backup, the paths and their size.
    pub fn restorable(&self) -> Option<(ArchiveId, Vec<BackupPath>, u64)> {
        match self.screen {
            Screen::Browse => {
                let rows = self.browse.selection();
                (!rows.is_empty()).then_some(())?;
                Some((
                    self.browse.archive?,
                    rows.iter().map(|r| r.entry.path.clone()).collect(),
                    rows.iter().map(|r| r.entry.size).sum(),
                ))
            }
            Screen::Versions => {
                let view = self.versions.as_ref()?;
                let row = view.picked().filter(|r| r.exists())?;
                Some((row.archive, vec![view.path.clone()], row.size))
            }
            Screen::Search => {
                let (archive, path, size, _) = self.search.current()?;
                Some((archive, vec![path], size))
            }
            _ => None,
        }
    }

    fn plan_restore(&mut self) -> Vec<Effect> {
        let ticket = self.ticket();
        self.tickets.plan = ticket;
        let Some(restore) = &mut self.restore else {
            return Vec::new();
        };
        restore.cancel.cancel();
        restore.cancel = Cancel::new();
        restore.plan = None;
        restore.stage = Stage::Choosing;
        let target = match restore.target {
            TargetKind::NextTo => Target::NextTo,
            TargetKind::Original => Target::Original,
            TargetKind::Folder => match &restore.folder {
                Some(folder) => Target::Folder(folder.clone()),
                None => return Vec::new(),
            },
        };
        vec![Effect::Plan {
            ticket,
            request: Request {
                archive: restore.archive,
                paths: restore.paths.clone(),
                target,
                label: words::label(restore.time),
            },
            cancel: restore.cancel.clone(),
        }]
    }

    /// Reads again what is on screen or behind it, so that it says how the files stand now.
    fn reread(&mut self) -> Vec<Effect> {
        let mut effects = self.load_folder();
        effects.extend(self.search_again());
        effects.extend(self.versions_again());
        effects
    }

    pub(super) fn restore_update(&mut self, msg: RestoreMsg) -> Vec<Effect> {
        // The last restore can be taken back with its dialog long gone.
        if matches!(msg, RestoreMsg::Undo) && self.restore.is_none() {
            self.restore = self.undoable.clone();
        }
        if let RestoreMsg::Ask = msg {
            let Some((archive, paths, bytes)) = self.restorable() else {
                return Vec::new();
            };
            let Some(time) = self
                .library
                .as_ref()
                .and_then(|l| l.archive(archive))
                .map(|a| a.time)
            else {
                return Vec::new();
            };
            self.restore = Some(Restore {
                archive,
                time,
                paths,
                bytes,
                target: TargetKind::Original,
                folder: None,
                plan: None,
                stage: Stage::Choosing,
                cancel: Cancel::new(),
            });
            return self.plan_restore();
        }
        let ticket = self.tickets.plan;
        let Some(restore) = &mut self.restore else {
            return Vec::new();
        };
        let choosing = matches!(restore.stage, Stage::Choosing);
        match msg {
            RestoreMsg::Ask => {}
            RestoreMsg::Target(kind) if choosing => {
                restore.target = kind;
                if kind == TargetKind::Folder && restore.folder.is_none() {
                    let mut effects = self.plan_restore();
                    effects.push(Effect::ChooseFolder(FolderFor::RestoreInto));
                    return effects;
                }
                return self.plan_restore();
            }
            RestoreMsg::ChooseFolder if choosing => {
                return vec![Effect::ChooseFolder(FolderFor::RestoreInto)];
            }
            RestoreMsg::FolderChosen(folder) if choosing => {
                restore.folder = Some(folder);
                restore.target = TargetKind::Folder;
                return self.plan_restore();
            }
            RestoreMsg::Choose(n, choice) if choosing => {
                if let Some(item) = restore.plan.as_mut().and_then(|p| p.items.get_mut(n)) {
                    item.choice = choice;
                }
            }
            RestoreMsg::ChooseAll(choice) if choosing => {
                if let Some(plan) = &mut restore.plan {
                    plan.choose_all(choice);
                }
            }
            RestoreMsg::Planned {
                ticket: answered,
                result,
            } if choosing && answered == ticket => match result {
                Ok(plan) => restore.plan = Some(Arc::unwrap_or_clone(plan)),
                Err(problem) => restore.stage = Stage::Failed(problem),
            },
            RestoreMsg::Start if restore.can_start() => {
                if let Some(plan) = restore.plan.clone() {
                    restore.stage = Stage::Running(None);
                    restore.cancel = Cancel::new();
                    self.undoable = None;
                    return vec![
                        Effect::Toast(None),
                        Effect::Restore {
                            plan,
                            cancel: restore.cancel.clone(),
                        },
                    ];
                }
            }
            RestoreMsg::Progress(progress) => {
                if let Stage::Running(at) = &mut restore.stage {
                    *at = Some(progress);
                }
            }
            RestoreMsg::Done(Ok(report)) if self.bring.as_ref().is_some_and(|b| b.running()) => {
                return self.bring_done(report);
            }
            RestoreMsg::Done(result) => {
                let mut notice = None;
                match result {
                    Ok(report) => {
                        restore.stage = Stage::Done(report.clone());
                        if restore.can_undo() {
                            self.undoable = Some(restore.clone());
                        }
                        if !failed(&report) {
                            notice = Some(Notice {
                                text: restored_words(restore, &report),
                                undo: restore.can_undo(),
                            });
                            self.restore = None;
                        }
                    }
                    Err(problem) => restore.stage = Stage::Failed(problem),
                }
                // The list says how things stand now.
                let mut effects = self.reread();
                effects.extend(notice.map(|n| Effect::Toast(Some(n))));
                return effects;
            }
            RestoreMsg::Edited(edited) => {
                if let Stage::Undoing(report) = &restore.stage {
                    restore.stage = Stage::AskUndo(report.clone(), edited);
                }
            }
            RestoreMsg::UndoEdited(edited_too) => {
                if let Stage::AskUndo(report, _) = &restore.stage {
                    restore.stage = Stage::Undoing(report.clone());
                    return vec![Effect::Undo {
                        edited_too: Some(edited_too),
                    }];
                }
            }
            RestoreMsg::Cancel => {
                // Not undoing after all goes back to what was behind the question.
                if let Stage::AskUndo(report, _) = &restore.stage {
                    if failed(report) {
                        restore.stage = Stage::Done(report.clone());
                    } else {
                        self.restore = None;
                    }
                    return Vec::new();
                }
                restore.cancel.cancel();
                if !restore.busy() {
                    self.restore = None;
                }
            }
            RestoreMsg::Close if !restore.busy() => {
                restore.cancel.cancel();
                self.restore = None;
                if self.bring.as_ref().is_some_and(|b| b.running()) {
                    return self.bring_again();
                }
            }
            RestoreMsg::Undo if restore.can_undo() => {
                if let Stage::Done(report) = &restore.stage {
                    restore.stage = Stage::Undoing(report.clone());
                    return vec![Effect::Toast(None), Effect::Undo { edited_too: None }];
                }
            }
            RestoreMsg::Undone(result) => {
                let mut notice = None;
                match result {
                    // What could not be moved can be tried again, so the restore stays at hand.
                    Ok(undone) if !undone.failed.is_empty() || !undone.undecided.is_empty() => {
                        restore.stage = Stage::Undone(undone);
                    }
                    Ok(undone) => {
                        notice = Some(Notice {
                            text: undone_words(&undone),
                            undo: false,
                        });
                        self.restore = None;
                        self.undoable = None;
                        if self.bring.is_some() {
                            let mut effects = self.bring_undone();
                            effects.extend(notice.map(|n| Effect::Toast(Some(n))));
                            return effects;
                        }
                    }
                    Err(problem) => restore.stage = Stage::Failed(problem),
                }
                let mut effects = self.reread();
                effects.extend(notice.map(|n| Effect::Toast(Some(n))));
                return effects;
            }
            _ => {}
        }
        Vec::new()
    }
}
