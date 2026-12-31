//! The dialogs of the backup pages.

use cosmic::Element;
use cosmic::iced::Length;
use cosmic::widget::{self, button};

use super::app::{App, Message};
use super::pieces::{groups, working};
use crate::fl;
use crate::model::*;
use crate::words;
use backups_import::Program;
use cosmic_ext_parts::named::alone;

fn msg(msg: BackupsMsg) -> Message {
    Message::Model(Msg::Backups(msg))
}

pub fn dialog(app: &App) -> Option<Element<'_, Message>> {
    if let Some(ask) = &app.model.backups.ask {
        // Removed backups do not come back, so the keyboard starts on Cancel.
        let mut dialog = widget::dialog().title(fl!("remove-ask", count = ask.remove));
        if let Some(Some((oldest, newest))) = ask.old {
            let day = |t| words::day(t, app.model.now);
            dialog = dialog.body(fl!(
                "remove-dates",
                oldest = day(oldest),
                newest = day(newest)
            ));
        }
        return Some(
            dialog
                .primary_action(
                    button::destructive(fl!("remove")).on_press(msg(BackupsMsg::ConfirmKeep(true))),
                )
                .secondary_action(alone(
                    button::standard(fl!("cancel"))
                        .id(app.main_id.clone())
                        .on_press(msg(BackupsMsg::ConfirmKeep(false))),
                ))
                .into(),
        );
    }
    if let Some(ask) = app.model.backups.delete {
        return Some(delete(app, ask));
    }
    // A window of its own, so that the page under it neither grows nor scrolls.
    if let Some(new) = app.model.new.as_ref().filter(|n| n.skipped_open) {
        let set = &new.set;
        let sizes = new.sizes.as_ref();
        return Some(
            widget::dialog()
                .title(fl!("skipped"))
                .control(working(
                    groups(
                        |g| set.skip.on(g),
                        |g| sizes.and_then(|s| s.group(g)),
                        |g, on| Message::Model(Msg::New(NewMsg::Group(g, on))),
                    ),
                    sizes.is_none_or(|s| !s.done),
                ))
                .primary_action(alone(
                    button::suggested(fl!("done"))
                        .id(app.main_id.clone())
                        .on_press(Message::Model(Msg::New(NewMsg::ShowSkipped))),
                ))
                .into(),
        );
    }
    if let Some(program) = app.model.backups.other_open {
        return Some(other(app, program));
    }
    if app.model.new.as_ref().is_some_and(|n| n.ask_key) {
        return Some(ask_key(app));
    }
    let rule = app.model.backups.rule.as_ref()?;
    Some(
        widget::dialog()
            .title(fl!("add-rule-title"))
            .control(alone(
                widget::text_input(fl!("rule-hint"), rule.as_str())
                    .id(app.rule_id.clone())
                    .on_input(|s| msg(BackupsMsg::RuleText(s)))
                    .on_focus(Message::TextFocus(true))
                    .on_unfocus(Message::TextFocus(false))
                    .on_submit(|_| msg(BackupsMsg::SaveRule))
                    .width(Length::Fill),
            ))
            .primary_action(
                button::suggested(fl!("add"))
                    .on_press_maybe((!rule.trim().is_empty()).then(|| msg(BackupsMsg::SaveRule))),
            )
            .secondary_action(button::standard(fl!("cancel")).on_press(msg(BackupsMsg::CloseRule)))
            .into(),
    )
}

/// "Delete the backup from …?" The keyboard starts on Cancel: it cannot be undone.
fn delete(app: &App, ask: DeleteAsk) -> Element<'_, Message> {
    let model = &app.model;
    let library = model.library.as_ref();
    let time = library.and_then(|l| l.archive(ask.archive)).map(|a| a.time);
    // The date itself, also for today: "the backup from Today" reads badly.
    let when = time.map_or_else(String::new, |t| {
        format!("{}, {}", words::day(t, model.now), words::clock_time(t))
    });
    let loss = ask.loss.map(|(files, bytes)| match files {
        0 => fl!("delete-nothing-lost"),
        _ => fl!("delete-lost", count = files, size = words::size(bytes)),
    });
    let body = loss.into_iter().chain([fl!("delete-for-good")]);
    widget::dialog()
        .title(fl!("delete-ask", when = when))
        .body(body.collect::<Vec<_>>().join(" "))
        .primary_action(button::destructive(fl!("delete")).on_press(msg(BackupsMsg::Delete(true))))
        .secondary_action(alone(
            button::standard(fl!("cancel"))
                .id(app.main_id.clone())
                .on_press(msg(BackupsMsg::Delete(false))),
        ))
        .into()
}

/// "Save the recovery key first?"
fn ask_key(app: &App) -> Element<'_, Message> {
    let copy = button::standard(app.hand.words())
        .on_press(app.hand.press(Message::Model(Msg::New(NewMsg::CopyKey))));
    let dialog = widget::dialog()
        .title(fl!("ask-key"))
        .body(fl!("key-needed"))
        .primary_action(
            button::suggested(fl!("save-to-file"))
                .id(app.main_id.clone())
                .on_press(msg(BackupsMsg::SaveKey)),
        )
        .tertiary_action(
            button::standard(fl!("start-anyway"))
                .on_press(Message::Model(Msg::New(NewMsg::StartAnyway))),
        );
    // Three buttons with a long one do not fit side by side in a narrow window.
    match app.narrow() && app.hand.long() {
        true => dialog.control(copy),
        false => dialog.secondary_action(copy),
    }
    .into()
}

/// Another program's backups: what that means, and the way to it.
fn other(app: &App, program: Program) -> Element<'_, Message> {
    let (title, body) = app.model.other_backups(program);
    let close = button::suggested(fl!("close"))
        .id(app.main_id.clone())
        .on_press(msg(BackupsMsg::ShowOther(None)));
    let dialog = widget::dialog()
        .title(title)
        .body(body)
        .primary_action(close)
        .tertiary_action(button::standard(fl!("hide")).on_press(msg(BackupsMsg::Dismiss(program))));
    let open = match program {
        Program::Vorta => Some(BackupsMsg::OpenVorta),
        // It has no window.
        Program::Borgmatic => None,
        program => Some(BackupsMsg::OpenProgram(program)),
    };
    match open {
        Some(open) => dialog.secondary_action(
            button::standard(fl!("open-app", name = program.name())).on_press(msg(open)),
        ),
        None => dialog,
    }
    .into()
}
