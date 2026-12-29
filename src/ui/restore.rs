//! The restore dialog.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

use cosmic::iced::{Alignment, Length};
use cosmic::widget::{self, button, column, row};
use cosmic::{Element, theme};

use backups_core::{ExtractProgress, Kind, Waiting};
use backups_restore::{
    Blocked, Choice, Done, Failure, Item, Outcome, Plan, Report, RestoreProgress, labeled,
};

use super::app::{App, ChoiceMenu, Message};
use super::pieces::{working, working_bar};
use super::style::{caption, line, muted};
use crate::fl;
use crate::model::*;
use crate::words;
use cosmic_ext_parts::named::alone;

fn msg(msg: RestoreMsg) -> Message {
    Message::Model(Msg::Restore(msg))
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn choice_words(choice: Choice) -> String {
    match choice {
        Choice::KeepBoth => fl!("keep-both"),
        Choice::Replace => fl!("replace"),
        Choice::Skip => fl!("skip"),
    }
}

/// A dropdown of what to do about a file that is there. Its list is the window's to open and close, so that Esc
/// closes the list and not the dialog under it.
fn dropdown<'a>(
    app: &'a App,
    which: ChoiceMenu,
    current: Option<Choice>,
    name: &str,
    make: impl Fn(Choice) -> RestoreMsg,
) -> Element<'a, Message> {
    let sp = theme::spacing();
    let shown = current.map_or_else(|| fl!("mixed"), choice_words);
    let open = app.choice_menu == Some(which);
    let button = button::standard(shown.clone())
        .trailing_icon(widget::icon::from_name("pan-down-symbolic"))
        .description(format!("{shown}: {name}"))
        .width(Length::Fixed(150.0))
        .on_press(Message::ChoiceMenu(Some(which)));
    let mut popover = widget::popover(button)
        .position(widget::popover::Position::Bottom)
        .on_close(Message::ChoiceMenu(None));
    if open {
        let mut list = column::with_capacity(3).spacing(sp.space_xxxs);
        for choice in [Choice::KeepBoth, Choice::Replace, Choice::Skip] {
            list = list.push(
                button::custom(widget::text::body(choice_words(choice)))
                    .class(theme::Button::MenuItem)
                    .padding([sp.space_xxxs, sp.space_xs])
                    .width(Length::Fixed(150.0))
                    .on_press(msg(make(choice))),
            );
        }
        popover = popover.popup(
            widget::container(list)
                .padding(sp.space_xxs)
                .class(theme::Container::Dropdown),
        );
    }
    popover.into()
}

fn blocked_words(why: Blocked) -> String {
    match why {
        Blocked::NoPermission => fl!("blocked-permission"),
        Blocked::NoFolder => fl!("blocked-folder"),
        Blocked::FolderThere => fl!("blocked-folder-there"),
        Blocked::BadName => fl!("blocked-name"),
    }
}

/// What is in the way of one thing, with its choice.
fn conflict<'a>(app: &'a App, n: usize, item: &'a Item) -> Element<'a, Message> {
    let now = app.model.now;
    let name = file_name(&item.dest);
    let Some(found) = &item.conflict else {
        return widget::Space::new().into();
    };
    let backup = item
        .mtime
        .map(|t| words::moment(t, now))
        .unwrap_or_default();
    let current = words::moment(found.mtime, now);
    let mut about = if item.kind == Kind::Folder {
        fl!("conflict-folder")
    } else {
        fl!("conflict-times", backup = backup, now = current)
    };
    if found.same {
        about = fl!("conflict-same");
    }
    let text = column::with_capacity(3)
        .push(line(name.clone()))
        .push(caption(about))
        .width(Length::Fill);
    let control = dropdown(app, ChoiceMenu::One(n), Some(item.choice), &name, |c| {
        RestoreMsg::Choose(n, c)
    });
    row::with_capacity(2)
        .spacing(8)
        .align_y(Alignment::Center)
        .push(text)
        .push(control)
        .into()
}

/// How tall everything between the dialog's heading and its buttons is, the same while choosing, restoring and
/// telling what failed, so that the dialog does not move.
fn body_height(app: &App) -> Length {
    Length::Fixed((app.window_height - 230.0).clamp(200.0, 360.0))
}

/// The three places to restore to. Each line is there whatever is chosen, so none moves.
fn targets<'a>(app: &'a App, restore: &'a Restore) -> Element<'a, Message> {
    let radio = |label: String, kind: TargetKind| {
        widget::radio(
            widget::text::body(label),
            kind,
            Some(restore.target),
            |kind| msg(RestoreMsg::Target(kind)),
        )
    };
    let help = |text: String| widget::container(caption_line(text)).padding([0, 0, 0, 28]);
    let mut folder = row::with_capacity(3)
        .align_y(Alignment::Center)
        .height(Length::Fixed(32.0))
        .push(radio(fl!("target-folder"), TargetKind::Folder))
        .push(widget::Space::new().width(Length::Fill));
    if restore.target == TargetKind::Folder {
        folder = folder
            .push(button::standard(fl!("choose-folder")).on_press(msg(RestoreMsg::ChooseFolder)));
    }
    let chosen = restore
        .folder
        .as_ref()
        .filter(|_| restore.target == TargetKind::Folder)
        .map_or_else(|| " ".into(), |f| f.display().to_string());
    column::with_capacity(5)
        .spacing(theme::spacing().space_xxs)
        .push(radio(fl!("target-original"), TargetKind::Original))
        .push(
            column::with_capacity(2)
                .push(radio(fl!("target-next-to"), TargetKind::NextTo))
                .push(help(fl!(
                    "target-next-to-help",
                    example = copy_name(app, restore)
                ))),
        )
        .push(column::with_capacity(2).push(folder).push(help(chosen)))
        .into()
}

/// What the copy of the first chosen item beside the original would be called.
fn copy_name(app: &App, restore: &Restore) -> String {
    let first = restore.paths.first();
    let name = first.map(|p| OsStr::from_bytes(p.name()));
    let folder = app
        .model
        .browse
        .rows
        .iter()
        .any(|r| first == Some(&r.entry.path) && r.entry.kind == Kind::Folder);
    let label = words::label(restore.time);
    name.map_or_else(String::new, |name| {
        labeled(name, &label, 1, folder)
            .to_string_lossy()
            .into_owned()
    })
}

fn caption_line<'a>(text: String) -> Element<'a, Message> {
    use cosmic::iced::core::text::{Ellipsize, EllipsizeHeightLimit, Wrapping};
    widget::text::caption(text)
        .wrapping(Wrapping::None)
        .ellipsize(Ellipsize::Middle(EllipsizeHeightLimit::Lines(1)))
        .class(theme::Text::Custom(muted))
        .into()
}

/// What is in the way, and what else there is to know before restoring.
fn found<'a>(app: &'a App, restore: &'a Restore) -> Element<'a, Message> {
    let sp = theme::spacing();
    let mut all = column::with_capacity(8).spacing(sp.space_xs);
    let Some(plan) = &restore.plan else {
        if restore.target != TargetKind::Folder || restore.folder.is_some() {
            all = all.push(working(caption(fl!("looking")), true));
        }
        return all.into();
    };
    // Copies go beside what is there, so there is nothing to choose.
    let copies = restore.target == TargetKind::NextTo;
    // For what is the same there is nothing to choose either.
    let conflicts: Vec<(usize, &Item)> = plan
        .items
        .iter()
        .enumerate()
        .filter(|(_, i)| !copies && i.blocked.is_none())
        .filter(|(_, i)| i.conflict.as_ref().is_some_and(|c| !c.same))
        .collect();
    if !conflicts.is_empty() {
        all = all.push(widget::divider::horizontal::default());
        let mut head = row::with_capacity(3)
            .spacing(sp.space_xs)
            .align_y(Alignment::Center)
            .push(
                widget::text::heading(fl!("in-the-way", count = conflicts.len()))
                    .width(Length::Fill),
            );
        if conflicts.len() > 1 {
            let first = conflicts[0].1.choice;
            let common = conflicts
                .iter()
                .all(|(_, i)| i.choice == first)
                .then_some(first);
            head = head.push(caption(fl!("for-all"))).push(dropdown(
                app,
                ChoiceMenu::All,
                common,
                &fl!("all-files"),
                RestoreMsg::ChooseAll,
            ));
        }
        all = all.push(head);
        for (n, item) in conflicts {
            all = all.push(conflict(app, n, item));
        }
        all = all.push(caption(fl!("replaced-to-trash")));
    }
    let same = plan
        .conflicts()
        .filter(|i| i.conflict.as_ref().is_some_and(|c| c.same))
        .count();
    if same > 0 && !copies {
        all = all.push(caption(fl!("same-left", count = same)));
    }
    for item in plan.items.iter().filter(|i| i.blocked.is_some()).take(5) {
        all = all.push(caption(format!(
            "{}: {}",
            file_name(&item.dest),
            item.blocked.map(blocked_words).unwrap_or_default()
        )));
    }
    if let Some(missing) = plan.short_of_space() {
        all = all.push(widget::text::body(fl!(
            "short-of-space",
            size = words::size(missing)
        )));
    }
    if !plan.items.iter().any(Plan::takes) {
        all = all.push(widget::text::body(fl!("nothing-to-restore")));
    }
    all.into()
}

fn choosing<'a>(app: &'a App, restore: &'a Restore) -> Element<'a, Message> {
    let sp = theme::spacing();
    column::with_capacity(2)
        .spacing(sp.space_xs)
        .height(body_height(app))
        .push(targets(app, restore))
        .push(
            widget::scrollable(
                widget::container(found(app, restore)).padding([0, sp.space_s, 0, 0]),
            )
            .height(Length::Fill),
        )
        .into()
}

fn progress_words(progress: Option<RestoreProgress>, waiting: Option<Waiting>) -> (String, f32) {
    if let Some(why) = waiting {
        return (words::waiting(why), 0.0);
    }
    match progress {
        None => (fl!("restore-starting"), 0.0),
        Some(RestoreProgress::Extracting(ExtractProgress::WaitingForLock { .. })) => {
            (words::waiting(Waiting::Backup), 0.0)
        }
        Some(RestoreProgress::Extracting(ExtractProgress::Files {
            done,
            total,
            bytes,
            total_bytes,
        })) => (
            fl!(
                "restore-getting",
                done = words::count(done),
                total = words::count(total),
                size = words::size(bytes),
                of = words::size(total_bytes)
            ),
            if total_bytes > 0 {
                bytes as f32 / total_bytes as f32
            } else {
                0.0
            },
        ),
        Some(RestoreProgress::Placing { done, total }) => (
            fl!(
                "restore-placing",
                done = words::count(done as u64),
                total = words::count(total as u64)
            ),
            done as f32 / total.max(1) as f32,
        ),
    }
}

fn failure_words(failure: &Failure) -> String {
    match failure {
        Failure::Blocked(why) => blocked_words(*why),
        Failure::Missing => fl!("failed-missing"),
        Failure::Extract(why) => fl!("failed-read", why = why.clone()),
        Failure::NoTrash(_) => fl!("failed-trash"),
        Failure::LinkInTheWay => fl!("failed-link"),
        Failure::Changed => fl!("failed-changed"),
        Failure::CannotMoveSafely => fl!("failed-disk"),
        // What the system says when a disk is full.
        Failure::Io(why) if why.contains("os error 28") => fl!("failed-full"),
        Failure::Io(why) => why.clone(),
    }
}

pub(super) fn outcome_line<'a>(outcome: &'a Outcome) -> Element<'a, Message> {
    let what = match &outcome.done {
        Done::Failed(why) => fl!("done-failed", why = failure_words(why)),
        _ => fl!("done-not"),
    };
    let folder = outcome.dest.parent().map(|p| p.display().to_string());
    column::with_capacity(3)
        .push(line(file_name(&outcome.dest)))
        .push(caption(what))
        .push_maybe(folder.map(caption))
        .into()
}

fn result<'a>(app: &'a App, report: &'a Report) -> Element<'a, Message> {
    let sp = theme::spacing();
    let count = |f: fn(&Done) -> bool| report.outcomes.iter().filter(|o| f(&o.done)).count();
    let mut summary = vec![fl!(
        "result-restored",
        count = count(|d| matches!(d, Done::Restored | Done::Renamed))
    )];
    for (n, text) in [
        (
            count(|d| *d == Done::Skipped),
            fl!("result-skipped", count = count(|d| *d == Done::Skipped)),
        ),
        (
            count(|d| matches!(d, Done::Failed(_))),
            fl!(
                "result-failed",
                count = count(|d| matches!(d, Done::Failed(_)))
            ),
        ),
        (
            count(|d| *d == Done::NotDone),
            fl!("result-not-done", count = count(|d| *d == Done::NotDone)),
        ),
    ] {
        if n > 0 {
            summary.push(text);
        }
    }
    let mut list = column::with_capacity(report.outcomes.len()).spacing(sp.space_xs);
    // What went wrong first, then what was not reached. The rest is only counted.
    let failed = |o: &&Outcome| matches!(o.done, Done::Failed(_));
    for outcome in report
        .outcomes
        .iter()
        .filter(failed)
        .chain(report.outcomes.iter().filter(|o| o.done == Done::NotDone))
        .take(200)
    {
        list = list.push(outcome_line(outcome));
    }
    column::with_capacity(2)
        .spacing(sp.space_xs)
        .height(body_height(app))
        .push(widget::text::heading(summary.join(", ")))
        .push(
            widget::scrollable(list.padding([0, sp.space_s, 0, 0]))
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .into()
}

pub fn dialog(app: &App) -> Element<'_, Message> {
    let sp = theme::spacing();
    let Some(restore) = &app.model.restore else {
        return widget::Space::new().into();
    };
    let what = match restore.paths.as_slice() {
        [one] => String::from_utf8_lossy(one.name()).into_owned(),
        many => fl!("items", count = many.len()),
    };
    let when = words::heading(restore.time, app.model.now);
    let from = fl!(
        "restore-from",
        when = when,
        size = words::size(restore.bytes)
    );
    // The buttons beside it differ from step to step.
    let main = |label: String, press: Option<RestoreMsg>| {
        let button = button::suggested(label).id(app.main_id.clone());
        alone(button.on_press_maybe(press.map(msg)))
    };
    let close = || main(fl!("close"), Some(RestoreMsg::Close));
    let dialog = widget::dialog();
    let dialog = match &restore.stage {
        Stage::Choosing => dialog
            .title(fl!("restore-title", what = what))
            .body(from)
            .control(choosing(app, restore))
            .primary_action(main(
                fl!("restore"),
                restore.can_start().then_some(RestoreMsg::Start),
            ))
            .secondary_action(button::standard(fl!("cancel")).on_press(msg(RestoreMsg::Cancel))),
        Stage::Running(progress) => {
            let (text, part) = progress_words(*progress, app.model.status.asked);
            let bringing = app.model.bring.as_ref().is_some_and(|b| b.running());
            dialog
                .title(if bringing {
                    fl!("bring-running")
                } else {
                    fl!("restoring", what = what)
                })
                .body(from)
                .control(
                    column::with_capacity(2)
                        .spacing(sp.space_xs)
                        // As high as the step before it, so that the dialog keeps its size. Bringing files has none.
                        .height(if bringing {
                            Length::Shrink
                        } else {
                            body_height(app)
                        })
                        .push(widget::text::body(text))
                        .push(match part > 0.0 {
                            true => widget::determinate_linear(part).width(Length::Fill).into(),
                            // Getting ready, or waiting: no part of it is known.
                            false => working_bar(),
                        }),
                )
                .secondary_action(button::standard(fl!("cancel")).on_press(msg(RestoreMsg::Cancel)))
        }
        Stage::Done(report) => {
            let mut dialog = dialog
                .title(if report.canceled {
                    fl!("restore-stopped")
                } else {
                    fl!("restore-incomplete")
                })
                .body(from)
                .control(result(app, report))
                .primary_action(close());
            if restore.can_undo() {
                dialog = dialog.secondary_action(
                    button::standard(fl!("undo")).on_press(msg(RestoreMsg::Undo)),
                );
            }
            dialog
        }
        Stage::AskUndo(_, edited) => {
            let mut names: Vec<String> = edited.iter().take(5).map(|p| file_name(p)).collect();
            if edited.len() > names.len() {
                names.push("…".into());
            }
            dialog
                .title(fl!("undo-ask"))
                .body(format!(
                    "{}\n{}",
                    fl!("undo-modified", count = edited.len()),
                    names.join("\n")
                ))
                .primary_action(main(fl!("undo-keep"), Some(RestoreMsg::UndoEdited(false))))
                .secondary_action(
                    button::standard(fl!("undo-move")).on_press(msg(RestoreMsg::UndoEdited(true))),
                )
                .tertiary_action(button::text(fl!("cancel")).on_press(msg(RestoreMsg::Cancel)))
        }
        Stage::Undoing(_) => dialog.title(fl!("undoing")),
        Stage::Undone(undone) => {
            let mut text = Vec::new();
            if !undone.kept.is_empty() {
                text.push(fl!("undo-kept", count = undone.kept.len()));
            }
            if !undone.undecided.is_empty() {
                text.push(fl!("undo-away", count = undone.undecided.len()));
                text.extend(undone.undecided.iter().take(5).map(|p| file_name(p)));
            }
            for (path, why) in undone.failed.iter().take(5) {
                text.push(format!("{}: {why}", file_name(path)));
            }
            dialog
                .title(fl!("undo-incomplete"))
                .body(text.join("\n"))
                .primary_action(close())
        }
        Stage::Failed(problem) => dialog
            .title(fl!("restore-failed"))
            .control(super::view::problem_block(app, problem))
            .primary_action(close()),
    };
    dialog.width(Length::Fixed(620.0)).into()
}
