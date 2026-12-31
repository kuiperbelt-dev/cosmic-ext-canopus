//! `Bring files from an old computer`: the backup and what of it, then what came.

use cosmic::iced::{Alignment, Length};
use cosmic::widget::{self, button, column, row, settings};
use cosmic::{Element, theme};

use backups_core::{ArchiveState, BackupPath};
use backups_restore::{Done, Group, Outcome};

use super::app::{App, Message};
use super::pieces::{check_place, page, title, working};
use super::restore::outcome_line;
use super::style::{caption, danger};
use crate::fl;
use crate::model::*;
use crate::words;

fn msg(msg: BringMsg) -> Message {
    Message::Model(Msg::Bring(msg))
}

fn text(path: &[u8]) -> String {
    String::from_utf8_lossy(path).into_owned()
}

/// The buttons at the end of a page: the last one is the main one.
fn buttons<'a>(app: &App, all: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    let sp = theme::spacing();
    if app.narrow() {
        let mut under = column::with_capacity(all.len())
            .spacing(sp.space_xxs)
            .align_x(Alignment::Center)
            .width(Length::Fill);
        for button in all.into_iter().rev() {
            under = under.push(button);
        }
        under.into()
    } else {
        let mut line = row::with_capacity(all.len() + 1)
            .spacing(sp.space_xs)
            .align_y(Alignment::Center)
            .push(widget::Space::new().width(Length::Fill));
        for button in all {
            line = line.push(button);
        }
        line.into()
    }
}

/// Which computer and which backup.
fn which<'a>(app: &'a App, bring: &'a Bring, library: &'a Library) -> Element<'a, Message> {
    let sp = theme::spacing();
    let mut block = column::with_capacity(3).spacing(sp.space_xxs);
    if library.series.len() > 1 {
        let mut computers = settings::section();
        for one in &library.series {
            computers = computers.add(
                settings::item::builder(one.host.clone())
                    .description(app.model.moment(one.newest))
                    .control(widget::radio(
                        widget::Space::new(),
                        one.id,
                        Some(library.current),
                        |id| Message::Model(Msg::Setup(SetupMsg::Computer(id))),
                    )),
            );
        }
        block = block.push(computers);
    }
    let Some(archive) = bring.archive.and_then(|id| library.archive(id)) else {
        return block.into();
    };
    let shown = fl!(
        "bring-which",
        computer = archive.host.clone(),
        when = app.model.moment(archive.time)
    );
    let ready = || {
        library
            .archives
            .iter()
            .filter(|a| a.state == ArchiveState::Ready)
    };
    let another = (ready().count() > 1)
        .then(|| button::link(fl!("bring-another")).on_press(msg(BringMsg::Backups)));
    block = block.push(
        row::with_capacity(2)
            .spacing(sp.space_s)
            .align_y(Alignment::Center)
            .push(widget::text::heading(shown).width(Length::Fill))
            .push_maybe(another),
    );
    if bring.choosing_backup {
        let mut list = settings::section();
        for one in ready() {
            let when = app.model.moment(one.time);
            list = list.add(settings::item::builder(when).control(widget::radio(
                widget::Space::new(),
                one.id,
                bring.archive,
                |id| msg(BringMsg::Archive(id)),
            )));
        }
        block = block.push(list);
    }
    block.into()
}

fn tick_row<'a>(
    bring: &Bring,
    row: BringRow,
    name: String,
    about: Option<String>,
    size: u64,
) -> Element<'a, Message> {
    let ticked = bring.ticked(&row);
    let mut words_of = column::with_capacity(2)
        .width(Length::Fill)
        .push(widget::text::body(name.clone()));
    if let Some(about) = about {
        words_of = words_of.push(caption(about));
    }
    let press = row.clone();
    let tick = msg(BringMsg::Tick(press.clone()));
    let mark = widget::checkbox(ticked)
        .name(name)
        .on_toggle(move |_| msg(BringMsg::Tick(press.clone())));
    row::with_capacity(3)
        // The check box's place is 8 wider than its mark.
        .spacing(theme::spacing().space_xs.saturating_sub(4))
        .align_y(Alignment::Center)
        .push(check_place(mark, tick))
        .push(words_of)
        .push(widget::text::body(words::size(size)))
        .into()
}

/// What the old home held.
fn contents<'a>(app: &'a App, bring: &'a Bring, looked: &'a Looked) -> Element<'a, Message> {
    let sp = theme::spacing();
    let Some(home) = looked.old_home() else {
        if looked.homes.is_empty() {
            let around = button::standard(fl!("bring-look")).on_press(msg(BringMsg::LookAround));
            return column::with_capacity(2)
                .spacing(sp.space_s)
                .push(widget::text::body(fl!("bring-no-home")))
                .push(buttons(app, vec![around.into()]))
                .into();
        }
        let mut homes = settings::section();
        for one in &looked.homes {
            let path: BackupPath = one.path.clone();
            homes = homes.add(super::pieces::arrow_row(
                text(one.path.name()),
                msg(BringMsg::Home(path)),
            ));
        }
        return column::with_capacity(2)
            .spacing(sp.space_xs)
            .push(widget::text::body(fl!("bring-whose")))
            .push(homes)
            .into();
    };
    let mut list = settings::section();
    for (group, size) in &home.groups {
        let (name, about) = match group {
            Group::Folder(name) => (text(name), None),
            Group::Files => (fl!("bring-loose"), None),
            Group::Settings => (fl!("bring-settings"), Some(fl!("bring-hidden"))),
        };
        let row = BringRow::Group(group.clone());
        list = list.add(tick_row(bring, row, name, about, *size));
    }
    let outside = (!looked.outside.is_empty()).then(|| {
        let mut section = settings::section().title(fl!("bring-outside"));
        for (n, (path, size)) in looked.outside.iter().enumerate() {
            let name = format!("/{}", text(path.as_bytes()));
            section = section.add(tick_row(bring, BringRow::Outside(n), name, None, *size));
        }
        section
    });
    column::with_capacity(2)
        .spacing(sp.space_s)
        .push(list)
        .push_maybe(outside)
        .into()
}

/// What happens to files that are here, the space it takes and the button that brings it. It stays below the list.
fn footer<'a>(app: &'a App, bring: &'a Bring, looked: &'a Looked) -> Element<'a, Message> {
    let sp = theme::spacing();
    let (need, short) = bring.space().unwrap_or_default();
    let room: Element<'a, Message> = if short > 0 {
        widget::text::body(fl!("bring-short", size = words::size(short)))
            .class(theme::Text::Custom(danger))
            .into()
    } else if !bring.has_something() {
        widget::text::body(fl!("bring-all-here")).into()
    } else {
        widget::text::body(fl!(
            "bring-space",
            need = words::size(need),
            free = words::size(looked.free)
        ))
        .into()
    };
    let ready = short == 0 && bring.has_something() && app.model.restore.is_none();
    let go = button::suggested(fl!("bring-go")).on_press_maybe(ready.then(|| msg(BringMsg::Go)));
    let last: Element<'a, Message> = if app.narrow() {
        column::with_capacity(2)
            .spacing(sp.space_xxs)
            .align_x(Alignment::Center)
            .width(Length::Fill)
            .push(room)
            .push(go)
            .into()
    } else {
        super::pieces::ends(room, go)
    };
    column::with_capacity(2)
        .spacing(sp.space_xs)
        .push(widget::text::body(fl!("bring-replaces")))
        .push(last)
        .into()
}

/// The last page.
fn end<'a>(app: &'a App, bring: &'a Bring, brought: &'a Brought) -> Element<'a, Message> {
    let sp = theme::spacing();
    let failed = |o: &&Outcome| matches!(o.done, Done::Failed(_));
    let failures = brought.failures;
    let mut content = column::with_capacity(8)
        .spacing(sp.space_s)
        .push(title(
            if failures > 0 {
                fl!("bring-done-part")
            } else {
                fl!("bring-done")
            },
            None,
        ))
        .push(widget::text::body(fl!(
            "bring-done-count",
            count = brought.files,
            files = words::count(brought.files),
            size = words::size(brought.bytes)
        )));
    if failures > 0 {
        let mut list = column::with_capacity(failures.min(100)).spacing(sp.space_xs);
        for outcome in brought.report.outcomes.iter().filter(failed).take(100) {
            list = list.push(outcome_line(outcome));
        }
        content = content
            .push(widget::text::heading(fl!(
                "bring-failed",
                count = failures,
                files = words::count(failures as u64)
            )))
            .push(list);
    }
    content = content
        .push(widget::text::body(fl!("bring-sign-out")))
        .push(widget::text::body(fl!("bring-passwords")))
        .push_maybe(bring.apps.as_deref().map(super::apps::list));
    let mut all: Vec<Element<'a, Message>> = Vec::new();
    if app.model.undoable.is_some() {
        all.push(
            button::standard(fl!("undo"))
                .on_press(Message::Model(Msg::Restore(RestoreMsg::Undo)))
                .into(),
        );
    }
    let back_up = fl!("bring-back-up");
    if brought.again {
        all.push(
            button::standard(back_up)
                .on_press(msg(BringMsg::BackUpHere))
                .into(),
        );
        all.push(
            button::suggested(fl!("bring-rest"))
                .on_press(msg(BringMsg::Rest))
                .into(),
        );
    } else {
        all.push(
            button::suggested(back_up)
                .on_press(msg(BringMsg::BackUpHere))
                .into(),
        );
    }
    content.push(buttons(app, all)).into()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let sp = theme::spacing();
    let Some(bring) = &app.model.bring else {
        return widget::Space::new().into();
    };
    if let Some(brought) = &bring.end {
        return page(end(app, bring, brought), 760.0);
    }
    let mut content = column::with_capacity(6)
        .spacing(sp.space_s)
        .push(title(fl!("bring-title"), Some(msg(BringMsg::Back))));
    if let Some(library) = &app.model.library {
        content = content.push(which(app, bring, library));
    }
    if let Some(files) = bring.stopped {
        content = content.push(widget::text::body(fl!(
            "bring-stopped",
            count = files,
            files = words::count(files)
        )));
    }
    if let Some(problem) = bring
        .problem
        .as_ref()
        .or(app.model.reading.problem.as_ref())
    {
        content = content.push(super::view::problem_block(app, problem));
    }
    // While another backup is picked, the list of backups has the page.
    let looked = bring.looked.as_deref().filter(|_| !bring.choosing_backup);
    match looked {
        Some(looked) => content = content.push(contents(app, bring, looked)),
        None if !bring.choosing_backup
            && bring.problem.is_none()
            && app.model.reading.problem.is_none() =>
        {
            content = content.push(working(caption(fl!("looking-backups")), true));
        }
        None => {}
    }
    let list = page(content, 760.0);
    let Some(looked) = looked.filter(|l| l.old_home().is_some()) else {
        return list;
    };
    let foot = widget::container(widget::container(footer(app, bring, looked)).max_width(760.0))
        .center_x(Length::Fill)
        .padding([sp.space_xxs, sp.space_s, sp.space_s, sp.space_s]);
    column::with_capacity(2).push(list).push(foot).into()
}
