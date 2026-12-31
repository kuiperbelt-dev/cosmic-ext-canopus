//! "What changed": the two backups, one line that sums them up, and the files.

use cosmic::iced::{Alignment, Length};
use cosmic::widget::{self, button, column, row};
use cosmic::{Element, theme};

use backups_core::{Between, Changed, FileChange, What};

use super::app::{App, ChoiceMenu, Message};
use super::pieces::{back_button, dropdown, segment, working};
use super::scroll_to::marked_row;
use super::style::{self, Tone, caption, card, line};
use crate::fl;
use crate::model::*;
use crate::words;
use cosmic_ext_parts::empty;

const SIZE_WIDTH: f32 = 90.0;
const BADGE_WIDTH: f32 = 90.0;
/// Below this width of the page the badge goes under the name.
const NARROW: f32 = 520.0;

fn msg(msg: CompareMsg) -> Message {
    Message::Model(Msg::Compare(msg))
}

fn backup_words(model: &Model, to: To) -> String {
    let time = match to {
        To::Now => return fl!("now"),
        To::Backup(id) => model
            .library
            .as_ref()
            .and_then(|l| l.archive(id))
            .map(|a| a.time),
    };
    time.map(|t| words::moment(t, model.now))
        .unwrap_or_default()
}

/// The two sides, each with the backups to choose from.
fn sides<'a>(app: &'a App, view: &'a Compare) -> Element<'a, Message> {
    let sp = theme::spacing();
    let model = &app.model;
    let backups: Vec<To> = model
        .library
        .iter()
        .flat_map(|l| &l.archives)
        .filter(|a| a.state != backups_core::ArchiveState::Failed)
        .map(|a| To::Backup(a.id))
        .collect();
    let item = |to: To, msg_of: CompareMsg| (backup_words(model, to), msg(msg_of));
    let from: Vec<(String, Message)> = backups
        .iter()
        .filter_map(|to| match to {
            To::Backup(id) => Some(item(*to, CompareMsg::From(*id))),
            To::Now => None,
        })
        .collect();
    let now = model.comparable_with_now().map(|_| To::Now);
    let to: Vec<(String, Message)> = now
        .into_iter()
        .chain(backups.iter().copied())
        .map(|to| item(to, CompareMsg::To(to)))
        .collect();
    let shown_from = view
        .from
        .map(|id| backup_words(model, To::Backup(id)))
        .unwrap_or_default();
    let choice = |label: String, which: ChoiceMenu, shown: String, items| {
        row::with_capacity(2)
            .spacing(sp.space_xxs)
            .align_y(Alignment::Center)
            .push(widget::text::body(label.clone()))
            .push(dropdown(app, which, shown, &label, 230.0, items))
    };
    row::with_capacity(2)
        .spacing(sp.space_s)
        .push(choice(
            fl!("compare-from"),
            ChoiceMenu::From,
            shown_from,
            from,
        ))
        .push(choice(
            fl!("compare-to"),
            ChoiceMenu::To,
            backup_words(model, view.to),
            to,
        ))
        .wrap()
        .into()
}

/// `3 added · 1 changed · 2 deleted · 4.1 MB larger`.
fn summary(changed: &Changed) -> String {
    let size = words::size(changed.grown.unsigned_abs());
    let grown = match changed.grown {
        0 => fl!("compare-same-size"),
        n if n > 0 => fl!("compare-larger", size = size),
        _ => fl!("compare-smaller", size = size),
    };
    [
        fl!("compare-added", count = changed.added),
        fl!("compare-changed", count = changed.changed),
        fl!("compare-deleted", count = changed.deleted),
        grown,
    ]
    .join(" · ")
}

fn what_words(what: What) -> String {
    match what {
        What::Added => fl!("compare-badge-added"),
        What::Changed => fl!("compare-badge-changed"),
        What::Deleted => fl!("compare-badge-deleted"),
    }
}

fn file_row<'a>(app: &'a App, n: usize, file: &FileChange, selected: bool) -> Element<'a, Message> {
    let sp = theme::spacing();
    let name = String::from_utf8_lossy(file.path.name()).into_owned();
    let folder = app
        .model
        .folder_words(&file.path.parent().unwrap_or_default())
        .into_iter()
        .map(|(name, _)| name)
        .collect::<Vec<_>>()
        .join(" › ");
    let what = what_words(file.what);
    let size = words::size(file.size);
    let more = (file.what == What::Changed && file.grown != 0).then(|| {
        let sign = if file.grown > 0 { "+" } else { "−" };
        format!("{sign}{}", words::size(file.grown.unsigned_abs()))
    });
    let spoken = format!("{name}, {folder}, {what}, {size}");
    let tone = match file.what {
        What::Deleted => Tone::Danger,
        What::Added | What::Changed => Tone::Accent,
    };
    let narrow = app.page_width() < NARROW;
    let mut names = column::with_capacity(3)
        .push(line(name))
        .push(style::second_line(folder));
    if narrow {
        names = names.push(style::badge(what.clone(), tone));
    }
    let sizes = column::with_capacity(2)
        .align_x(Alignment::End)
        .push(widget::text::body(size))
        .push_maybe(more.map(caption));
    let mut cells = row::with_capacity(3)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center)
        .push(widget::container(names).width(Length::Fill));
    if !narrow {
        cells = cells
            .push(widget::container(style::badge(what, tone)).width(Length::Fixed(BADGE_WIDTH)));
    }
    cells = cells.push(
        widget::container(sizes)
            .width(Length::Fixed(SIZE_WIDTH))
            .align_x(Alignment::End),
    );
    style::row_button(cells, selected, spoken, msg(CompareMsg::Show(n)))
}

fn files<'a>(app: &'a App, view: &'a Compare, changed: &Changed) -> Element<'a, Message> {
    let sp = theme::spacing();
    let filter = |label: String, filter: Option<What>| {
        segment(
            label,
            view.filter == filter,
            msg(CompareMsg::Filter(filter)),
        )
    };
    let filters = row::with_capacity(4)
        .spacing(sp.space_xxs)
        .push(filter(fl!("compare-all"), None))
        .push(filter(what_words(What::Added), Some(What::Added)))
        .push(filter(what_words(What::Changed), Some(What::Changed)))
        .push(filter(what_words(What::Deleted), Some(What::Deleted)))
        .wrap();
    let (rows, more) = view.rows();
    let body: Element<'a, Message> = if rows.is_empty() {
        empty::page("folder-symbolic", fl!("search-none")).view()
    } else {
        let mut list = column::with_capacity(rows.len() + 1).spacing(sp.space_xxxs / 2);
        for (n, file) in rows.iter().enumerate() {
            let marked = n == view.cursor;
            list = list.push(marked_row(file_row(app, n, file, marked), marked));
        }
        if more {
            list = list.push(
                widget::container(caption(fl!("compare-first", count = rows.len())))
                    .padding([sp.space_xxs, sp.space_xs]),
            );
        }
        // The scrollbar lies over what is under it.
        widget::scrollable(list.padding([0, sp.space_xs, 0, 0]))
            .height(Length::Fill)
            .into()
    };
    column::with_capacity(3)
        .spacing(sp.space_xs)
        .push(widget::text::body(summary(changed)))
        .push(filters)
        .push(
            card(body)
                .padding(sp.space_xxs)
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .height(Length::Fill)
        .into()
}

pub fn page(app: &App) -> Element<'_, Message> {
    let sp = theme::spacing();
    let model = &app.model;
    let Some(view) = &model.compare else {
        return widget::Space::new().into();
    };
    let folder = model
        .folder_words(&view.folder)
        .pop()
        .map(|(name, _)| name)
        .unwrap_or_default();
    let title = if view.everything {
        fl!("what-changed")
    } else {
        fl!("what-changed-in", folder = folder.clone())
    };
    let mut top = row::with_capacity(3)
        .spacing(sp.space_s)
        .align_y(Alignment::Center)
        .push(back_button(msg(CompareMsg::Back)))
        .push(widget::container(widget::text::title3(title)).width(Length::Fill));
    if !view.folder.is_root() {
        let (label, everything) = if view.everything {
            (folder, false)
        } else {
            (fl!("compare-everything"), true)
        };
        top = top.push(button::standard(label).on_press(msg(CompareMsg::Everything(everything))));
    }
    let said = |text: String| empty::page("folder-symbolic", text).view();
    let body: Element<'_, Message> = match &view.result {
        _ if view.from.is_none() => said(fl!("compare-first-backup")),
        None => {
            let sign = widget::container(working(widget::text::body(fl!("comparing")), true))
                .max_width(240.0);
            widget::container(sign).center(Length::Fill).into()
        }
        Some(Err(problem)) => widget::container(super::view::problem_block(app, problem))
            .center(Length::Fill)
            .into(),
        Some(Ok(between)) => match &**between {
            Between::NotRead => said(fl!("compare-not-read")),
            Between::OtherSeries => said(fl!("compare-other")),
            Between::Changed(changed) if changed.added + changed.changed + changed.deleted == 0 => {
                said(match changed.attributes_only {
                    0 => fl!("compare-none"),
                    count => fl!("compare-attributes", count = count),
                })
            }
            Between::Changed(changed) => files(app, view, changed),
        },
    };
    column::with_capacity(3)
        .spacing(sp.space_xs)
        .push(top)
        .push(sides(app, view))
        .push(body)
        .height(Length::Fill)
        .into()
}
