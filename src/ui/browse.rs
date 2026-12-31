//! Past backups: the folder at a time with its timeline, one file through time, and search.

use cosmic::iced::{Alignment, Length};
use cosmic::widget::{self, button, column, row};
use cosmic::{Element, theme};

use backups_core::{Difference, Kind, Time};

use super::app::{App, Message};
use super::more;
use super::pieces::{back_button, check_place, segment, working, working_bar};
use super::scroll_to::marked_row;
use super::style::{self, Tone, caption, card, line};
use crate::fl;
use crate::keys::Command;
use crate::model::*;
use crate::timeline;
use crate::words;
use cosmic_ext_parts::empty;

const SIZE_WIDTH: f32 = 80.0;
const WHEN_WIDTH: f32 = 160.0;
const DIFF_WIDTH: f32 = 130.0;
/// Below this width of the page, the list loses its date column.
const WIDE: f32 = 960.0;
/// Below this it loses the column that compares with now too.
const NARROW: f32 = 520.0;
/// What the list of backups takes from the page beside the list of files.
const TIMES_WIDTH: f32 = 210.0;
/// Below this the list has no room for Preview and Versions beside Restore.
const FEW_ACTIONS: f32 = 360.0;
/// Below this Show in Files is its icon, so that the longest date stays on one line.
const ROOMY: f32 = 900.0;
/// From this width the buttons that step through backups are named as what changes the folder.
const NAMED_STEPS: f32 = 1040.0;
/// Below this the date and the buttons of past backups do not fit beside each other.
const BESIDE: f32 = 780.0;

fn icon<'a>(kind: Kind) -> Element<'a, Message> {
    let name = match kind {
        Kind::Folder => "folder-symbolic",
        Kind::File => "text-x-generic-symbolic",
        Kind::Symlink => "emblem-symbolic-link",
        Kind::Other => "application-x-executable-symbolic",
    };
    widget::icon::from_name(name).size(16).into()
}

fn badge<'a>(difference: Difference) -> Element<'a, Message> {
    let text = words::difference(difference);
    match difference {
        Difference::Same => caption(text),
        Difference::ChangedSince | Difference::NewSince => style::badge(text, Tone::Accent),
        Difference::DeletedSince => style::badge(text, Tone::Danger),
        Difference::Unreadable => style::badge(text, Tone::Warning),
    }
}

fn step_button<'a>(
    label: String,
    icon: &'static str,
    msg: Option<Message>,
) -> Element<'a, Message> {
    button::standard(label)
        .leading_icon(widget::icon::from_name(icon).size(16))
        .on_press_maybe(msg)
        .into()
}

/// The switch between the list and the 3D history, at the same place in both.
fn switch<'a>(app: &'a App) -> Element<'a, Message> {
    let (icon, name) = if app.depth.is_some() {
        ("view-list-symbolic", fl!("depth-list"))
    } else {
        ("view-coverflow-symbolic", fl!("menu-history-3d"))
    };
    let room = app.room_for_depth();
    let tip = if room {
        name.clone()
    } else {
        fl!("depth-too-small")
    };
    button::icon(widget::icon::from_name(icon))
        .class(theme::Button::Standard)
        .name(name)
        .tooltip(tip)
        .on_press_maybe(room.then_some(Message::Command(Command::History3d)))
        .into()
}

fn crumbs<'a>(app: &'a App) -> Element<'a, Message> {
    let crumbs = app.model.folder_words(&app.model.browse.folder);
    let last = crumbs.len() - 1;
    let mut line = row::with_capacity(crumbs.len() * 2).align_y(Alignment::Center);
    for (n, (name, path)) in crumbs.into_iter().enumerate() {
        if n > 0 {
            line = line.push(caption("›"));
        }
        line = line.push(if n == last {
            let sp = theme::spacing();
            let here = widget::container(widget::text::heading(name));
            Element::from(here.padding([sp.space_xxxs, sp.space_xxs]))
        } else {
            button::text(name)
                .on_press(Message::Model(Msg::Browse(BrowseMsg::Folder(path))))
                .into()
        });
    }
    line.wrap().into()
}

/// The place where a choice between the list and another view of time goes.
fn heading<'a>(app: &'a App) -> Element<'a, Message> {
    let sp = theme::spacing();
    let model = &app.model;
    let shown = model
        .browse
        .archive
        .and_then(|id| model.library.as_ref()?.archive(id));
    let time = match &app.depth {
        Some(depth) => depth.time(shown),
        None => shown.map(|a| a.time),
    };
    let title = time.map_or_else(|| fl!("past-backups"), |t| words::heading(t, model.now));
    let names = column::with_capacity(2)
        .push(widget::text::title3(title))
        .push(crumbs(app))
        .width(Length::Fill);
    let mut steps = row::with_capacity(7)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center);
    if app.page_width() >= NAMED_STEPS {
        steps = steps.push(caption(fl!("folder-changed")));
    }
    if app.narrow() {
        steps = steps.push(
            button::standard(if app.timeline_open {
                fl!("show-files")
            } else {
                fl!("show-backups")
            })
            .on_press(Message::Timeline),
        );
    }
    let browse = &model.browse;
    // Among the cards a step goes from the card a move ends at, so that clicks in a row add up.
    let (later, earlier) = match &app.depth {
        Some(depth) => depth.steps(),
        None => (
            browse
                .later
                .map(|_| Message::Model(Msg::Browse(BrowseMsg::Later))),
            browse
                .earlier
                .map(|_| Message::Model(Msg::Browse(BrowseMsg::Earlier))),
        ),
    };
    steps = steps
        .push(step_button(fl!("later"), "go-up-symbolic", later))
        .push(step_button(fl!("earlier"), "go-down-symbolic", earlier));
    let in_files = model.in_files().map(|_| BrowseMsg::ShowInFiles);
    // A small page has no room for the words.
    steps = steps.push(if app.page_width() < ROOMY {
        Element::from(
            button::icon(widget::icon::from_name("folder-open-symbolic").size(16))
                .name(fl!("menu-in-files"))
                .tooltip(fl!("menu-in-files"))
                .on_press_maybe(in_files.map(|m| Message::Model(Msg::Browse(m)))),
        )
    } else {
        step_button(
            fl!("menu-in-files"),
            "folder-open-symbolic",
            in_files.map(|m| Message::Model(Msg::Browse(m))),
        )
    });
    steps = steps.push(switch(app)).push(more::heading_button(app));
    if app.page_width() < BESIDE {
        column::with_capacity(2)
            .spacing(sp.space_xxs)
            .push(names)
            .push(steps.wrap())
            .into()
    } else {
        row::with_capacity(2)
            .align_y(Alignment::Center)
            .push(names)
            .push(steps)
            .into()
    }
}

fn columns<'a>(
    width: f32,
    check: Element<'a, Message>,
    name: Element<'a, Message>,
    size: Element<'a, Message>,
    when: Element<'a, Message>,
    diff: Element<'a, Message>,
) -> Element<'a, Message> {
    let sp = theme::spacing();
    let mut line = row::with_capacity(5)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center)
        .push(widget::container(check).width(Length::Fixed(24.0)))
        .push(widget::container(name).width(Length::Fill))
        .push(
            widget::container(size)
                .width(Length::Fixed(SIZE_WIDTH))
                .align_x(Alignment::End),
        );
    if width >= WIDE {
        line = line.push(widget::container(when).width(Length::Fixed(WHEN_WIDTH)));
    }
    if width >= NARROW {
        line = line.push(widget::container(diff).width(Length::Fixed(DIFF_WIDTH)));
    }
    line.into()
}

fn list<'a>(app: &'a App) -> Element<'a, Message> {
    let model = &app.model;
    let first = model.first_running();
    let mut width = app.page_width();
    if !app.narrow() {
        width -= TIMES_WIDTH + f32::from(theme::spacing().space_xs);
    }
    card(folder_list(&model.browse, model.now, first, width, true))
        .padding(theme::spacing().space_xxs)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// The list of a folder at a backup with what can be done with it, `width` wide. Without `pointed`, the keyboard is
/// elsewhere: no row is marked, and only checked rows count as selected.
pub(super) fn folder_list<'a>(
    browse: &'a Browse,
    now: Time,
    first_running: bool,
    width: f32,
    pointed: bool,
) -> Element<'a, Message> {
    let sp = theme::spacing();
    let header = columns(
        width,
        widget::Space::new().into(),
        caption(fl!("column-name")),
        caption(fl!("column-size")),
        caption(fl!("column-changed")),
        caption(fl!("column-now")),
    );
    let empty = if browse.missing {
        Some(fl!("folder-missing"))
    } else if browse.archive.is_none() && first_running {
        Some(fl!("first-running"))
    } else if browse.archive.is_none() {
        Some(fl!("nothing-read"))
    } else if browse.rows.is_empty() {
        Some(if browse.loading {
            fl!("opening")
        } else {
            fl!("folder-empty")
        })
    } else {
        None
    };
    let opening = browse.loading && browse.rows.is_empty() && !browse.missing;
    let rows: Element<'a, Message> = match empty {
        Some(text) if opening && browse.archive.is_some() => {
            let sign = widget::container(working(widget::text::body(text), true)).max_width(240.0);
            widget::container(sign).center(Length::Fill).into()
        }
        Some(text) => empty::page("folder-symbolic", text).view(),
        None => {
            let mut rows = column::with_capacity(browse.rows.len()).spacing(sp.space_xxxs / 2);
            for (n, r) in browse.rows.iter().enumerate() {
                let name = r.name();
                let checked = browse.checked.contains(&r.entry.path);
                let check: Element<'a, Message> = if r.in_backup() {
                    let toggle = Message::Model(Msg::Browse(BrowseMsg::Toggle(n)));
                    let press = toggle.clone();
                    let mark = widget::checkbox(checked)
                        .name(fl!("select-name", name = name.clone()))
                        .on_toggle(move |_| press.clone());
                    check_place(mark, toggle)
                } else {
                    widget::Space::new().into()
                };
                let when = r
                    .entry
                    .mtime
                    .map(|t| words::moment(t, now))
                    .unwrap_or_default();
                let spoken = format!(
                    "{name}, {}, {}, {when}, {}",
                    words::kind(r.entry.kind),
                    words::size(r.entry.size),
                    words::difference(r.difference)
                );
                let text = row::with_capacity(2)
                    .spacing(sp.space_xxs)
                    .align_y(Alignment::Center)
                    .push(icon(r.entry.kind))
                    .push(line(name));
                // Without the column, what differs from now is written under the name.
                let text: Element<'a, Message> =
                    if width < NARROW && r.difference != Difference::Same {
                        column::with_capacity(2)
                            .push(text)
                            .push(badge(r.difference))
                            .into()
                    } else {
                        text.into()
                    };
                // The check box is its own button beside the row.
                let cells = columns(
                    width,
                    widget::Space::new().into(),
                    text,
                    line(words::size(r.entry.size)).into(),
                    caption(when),
                    badge(r.difference),
                );
                let marked = pointed && n == browse.cursor;
                rows = rows.push(marked_row(
                    cosmic::iced::widget::Stack::new()
                        .push(style::row_button(
                            cells,
                            checked || marked,
                            spoken,
                            Message::Row(n),
                        ))
                        .push(
                            // The mark stands where the header's check column is.
                            widget::container(check)
                                .padding([0, sp.space_xs.saturating_sub(4)])
                                .center_y(Length::Fill),
                        ),
                    marked,
                ));
            }
            widget::scrollable(rows).height(Length::Fill).into()
        }
    };
    let current = browse.current().filter(|_| pointed);
    let selection = if pointed || !browse.checked.is_empty() {
        browse.selection()
    } else {
        Vec::new()
    };
    let selected = if browse.checked.is_empty() {
        // The keyboard's row stands in while nothing is checked.
        selection.first().map(|r| r.name()).unwrap_or_default()
    } else {
        fl!(
            "selected",
            count = selection.len(),
            size = words::size(selection.iter().map(|r| r.entry.size).sum())
        )
    };
    let file = current.is_some_and(|r| r.in_backup() && r.entry.kind == Kind::File);
    let mut actions = row::with_capacity(4)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center)
        .push(widget::container(line(selected)).width(Length::Fill));
    if width >= FEW_ACTIONS {
        actions =
            actions
                .push(button::standard(fl!("preview")).on_press_maybe(
                    file.then_some(Message::Model(Msg::Browse(BrowseMsg::Preview))),
                ))
                .push(button::standard(fl!("versions")).on_press_maybe(
                    current.map(|_| Message::Model(Msg::Browse(BrowseMsg::Versions))),
                ));
    }
    actions = actions.push(button::suggested(fl!("restore-more")).on_press_maybe(
        (!selection.is_empty()).then_some(Message::Model(Msg::Restore(RestoreMsg::Ask))),
    ));
    column::with_capacity(3)
        .spacing(sp.space_xxs)
        .push(widget::container(header).padding([sp.space_xxs, sp.space_xs]))
        .push(rows)
        .push(actions)
        .into()
}

/// The backups by day, with "now" at the top.
fn times<'a>(app: &'a App, width: Length) -> Element<'a, Message> {
    let sp = theme::spacing();
    let model = &app.model;
    let mut list = column::with_capacity(16).spacing(sp.space_xxxs / 2);
    list = list.push(
        widget::container(
            column::with_capacity(2)
                .push(widget::text::heading(fl!("now")))
                .push(caption(words::moment(model.now, model.now))),
        )
        .padding([sp.space_xxs, sp.space_xs]),
    );
    list = list.push(widget::divider::horizontal::default());
    if let Some(library) = &model.library {
        for group in timeline::groups(&library.archives, &model.browse.marks, model.now) {
            list = list.push(
                widget::container(widget::text::caption_heading(group.title)).padding([
                    sp.space_xs,
                    sp.space_xs,
                    sp.space_xxxs,
                    sp.space_xs,
                ]),
            );
            for moment in group.moments {
                let changed = moment.changed;
                let text: Element<'a, Message> = if moment.ready && changed {
                    line(moment.label.clone()).into()
                } else {
                    line(moment.label.clone())
                        .class(theme::Text::Custom(style::muted))
                        .into()
                };
                let spoken = match (moment.ready, changed) {
                    (false, _) => fl!("not-read-yet", when = moment.label.clone()),
                    (true, true) => fl!("moment-changed", when = moment.label.clone()),
                    (true, false) => fl!("moment-same", when = moment.label.clone()),
                };
                let (text, spoken) = match model.deleting(moment.archive) {
                    None => (text, spoken),
                    Some(waits) => {
                        let said = if waits {
                            fl!("delete-waits")
                        } else {
                            fl!("deleting")
                        };
                        let spoken = format!("{spoken}, {said}");
                        let lines = column::with_capacity(2).push(text).push(caption(said));
                        (lines.into(), spoken)
                    }
                };
                let row = style::row_button(
                    widget::container(text).width(Length::Fill),
                    model.browse.archive == Some(moment.archive),
                    spoken,
                    Message::Model(Msg::Browse(BrowseMsg::PickArchive(moment.archive))),
                );
                list = list.push(more::row(app, moment.archive, row));
            }
        }
    }
    let said = model.reading_words();
    let loading = (!said.is_empty()).then(|| {
        let (icon, name, press) = if model.reading.running.is_some() {
            ("process-stop-symbolic", fl!("cancel"), Msg::StopReading)
        } else {
            ("view-refresh-symbolic", fl!("try-again"), Msg::ReadAgain)
        };
        let action = button::icon(widget::icon::from_name(icon).size(16))
            .extra_small()
            .name(name.clone())
            .tooltip(name)
            .on_press(Message::Model(press));
        column::with_capacity(2)
            .padding([sp.space_xxs, sp.space_xs])
            .push(
                row::with_capacity(2)
                    .align_y(Alignment::Center)
                    .push(widget::container(caption(said)).width(Length::Fill))
                    .push(action),
            )
            .push_maybe(match model.reading_part() {
                Some(part) => Some(
                    widget::determinate_linear(part)
                        .width(Length::Fill)
                        .girth(Length::Fixed(2.0))
                        .into(),
                ),
                None => model.reading.running.is_some().then(working_bar),
            })
    });
    let all = column::with_capacity(2)
        .push(widget::scrollable(list).height(Length::Fill))
        .push_maybe(loading);
    card(all)
        .padding(sp.space_xxs)
        .width(width)
        .height(Length::Fill)
        .into()
}

pub fn page(app: &App) -> Element<'_, Message> {
    let sp = theme::spacing();
    let body: Element<'_, Message> = if let Some(depth) = &app.depth {
        super::depth::page(app, depth)
    } else if app.narrow() {
        if app.timeline_open {
            times(app, Length::Fill)
        } else {
            list(app)
        }
    } else {
        row::with_capacity(2)
            .spacing(sp.space_xs)
            .push(list(app))
            .push(times(app, Length::Fixed(TIMES_WIDTH)))
            .into()
    };
    column::with_capacity(2)
        .spacing(sp.space_xs)
        .push(heading(app))
        .push(body)
        .height(Length::Fill)
        .into()
}

pub fn versions(app: &App) -> Element<'_, Message> {
    let sp = theme::spacing();
    let model = &app.model;
    let Some(view) = &model.versions else {
        return widget::Space::new().into();
    };
    let name = String::from_utf8_lossy(view.path.name()).into_owned();
    let folder = view.path.parent().unwrap_or_default();
    let where_ = model
        .folder_words(&folder)
        .into_iter()
        .map(|(name, _)| name)
        .collect::<Vec<_>>()
        .join(" › ");
    let count = fl!("version-count", count = view.versions);
    let mut about = format!("{where_}. {count}");
    if !view.complete {
        about = format!("{about}. {}", fl!("older-unread"));
    }
    let restore = button::suggested(fl!("restore-version")).on_press_maybe(
        view.picked()
            .filter(|r| r.exists())
            .map(|_| Message::Model(Msg::Restore(RestoreMsg::Ask))),
    );
    let top = row::with_capacity(3)
        .spacing(sp.space_s)
        .align_y(Alignment::Center)
        .push(back_button(Message::Model(Msg::Versions(
            VersionsMsg::Back,
        ))))
        .push(
            column::with_capacity(2)
                .push(widget::text::title3(name))
                .push(caption(about))
                .width(Length::Fill),
        )
        .push(restore);

    let mut list = column::with_capacity(view.rows.len() + 3).spacing(sp.space_xxxs / 2);
    let now = match view.current {
        Some(current) => fl!(
            "now-size",
            size = words::size(current.size),
            when = words::moment(current.mtime, model.now)
        ),
        None => fl!("now-gone"),
    };
    list = list.push(
        widget::container(
            column::with_capacity(2)
                .push(widget::text::body(fl!("now-here")))
                .push(caption(now)),
        )
        .padding([sp.space_xxs, sp.space_xs]),
    );
    list = list.push(widget::divider::horizontal::default());
    if view.loading {
        list = list.push(working(caption(fl!("opening")), true));
    }
    for (n, r) in view.rows.iter().enumerate() {
        let what = if r.is_now(view.current.as_ref()) {
            fl!("life-same-as-now")
        } else {
            words::life_change(r.what)
        };
        let about = if r.exists() {
            format!("{} · {what}", words::size(r.size))
        } else {
            what
        };
        let when = words::moment(r.time, model.now);
        let spoken = format!("{when}, {about}");
        list = list.push(style::row_button(
            column::with_capacity(2)
                .push(widget::text::body(when))
                .push(caption(about)),
            n == view.picked,
            spoken,
            Message::Model(Msg::Versions(VersionsMsg::Pick(n))),
        ));
    }
    list = list
        .push(widget::container(caption(fl!("versions-help"))).padding([sp.space_xs, sp.space_xs]));
    let list_width = if app.core_ref().is_condensed() {
        Length::FillPortion(2)
    } else {
        Length::Fixed(260.0)
    };
    let shown: Element<'_, Message> = match view.picked() {
        Some(r) if r.kind == Kind::File && r.exists() => super::view::preview(app),
        Some(r) => {
            let text = if r.exists() {
                fl!("folder-version", size = words::size(r.size))
            } else {
                fl!("deleted-here")
            };
            widget::container(widget::text::body(text))
                .center(Length::Fill)
                .into()
        }
        None => empty::page("document-open-recent-symbolic", fl!("no-versions")).view(),
    };
    let body = row::with_capacity(2)
        .spacing(sp.space_xs)
        .push(
            card(widget::scrollable(list).height(Length::Fill))
                .padding(sp.space_xxs)
                .width(list_width)
                .height(Length::Fill),
        )
        .push(
            card(shown)
                .padding(sp.space_xs)
                .width(Length::FillPortion(3))
                .height(Length::Fill),
        );
    column::with_capacity(2)
        .spacing(sp.space_xs)
        .push(top)
        .push(body)
        .height(Length::Fill)
        .into()
}

pub fn search(app: &App) -> Element<'_, Message> {
    let sp = theme::spacing();
    let model = &app.model;
    let search = &model.search;
    let shown = search.shown();
    let title = if search.searching && search.hits.is_none() {
        fl!("searching")
    } else {
        fl!(
            "search-title",
            count = shown.len(),
            text = search.text.trim().to_string()
        )
    };
    let since = model
        .library
        .as_ref()
        .and_then(|l| Some((l.archives.len(), l.oldest_time()?)))
        .map(|(count, oldest)| {
            fl!(
                "search-in",
                count = count,
                when = words::day(oldest, model.now)
            )
        })
        .unwrap_or_default();
    let filter = |label: String, filter: Filter| {
        segment(
            label,
            search.filter == filter,
            Message::Model(Msg::Search(SearchMsg::Filter(filter))),
        )
    };
    let names = column::with_capacity(2)
        .push(widget::text::title3(title))
        .push(working(caption(since), search.searching))
        .width(Length::Fill);
    let filters = row::with_capacity(3)
        .spacing(sp.space_xxs)
        .push(filter(fl!("filter-everything"), Filter::Everything))
        .push(filter(fl!("filter-deleted"), Filter::Deleted))
        .push(filter(fl!("filter-changed"), Filter::Changed));
    // A narrow window has no room for the filters beside the title.
    let top: Element<'_, Message> = if app.narrow() {
        column::with_capacity(2)
            .spacing(sp.space_xxs)
            .push(names)
            .push(filters)
            .into()
    } else {
        row::with_capacity(2)
            .align_y(Alignment::Center)
            .push(names)
            .push(filters)
            .into()
    };

    let columns = |name: Element<'static, Message>,
                   size: Element<'static, Message>,
                   seen: Element<'static, Message>,
                   versions: Element<'static, Message>,
                   now: Element<'static, Message>|
     -> Element<'static, Message> {
        let mut line = row::with_capacity(5)
            .spacing(sp.space_xs)
            .align_y(Alignment::Center)
            .push(widget::container(name).width(Length::Fill))
            .push(widget::container(size).width(Length::Fixed(SIZE_WIDTH)));
        if app.page_width() >= WIDE {
            line = line
                .push(widget::container(seen).width(Length::Fixed(WHEN_WIDTH)))
                .push(widget::container(versions).width(Length::Fixed(80.0)));
        }
        line.push(widget::container(now).width(Length::Fixed(DIFF_WIDTH)))
            .into()
    };
    let header = columns(
        caption(fl!("column-name")),
        caption(fl!("column-size")),
        caption(fl!("column-seen")),
        caption(fl!("column-versions")),
        caption(fl!("column-now")),
    );
    let mut rows = column::with_capacity(shown.len() + 1).spacing(sp.space_xxxs / 2);
    for (n, (found, now)) in shown.iter().enumerate() {
        let name = String::from_utf8_lossy(found.entry.name()).into_owned();
        let folder = model
            .folder_words(&found.entry.path.parent().unwrap_or_default())
            .into_iter()
            .map(|(name, _)| name)
            .collect::<Vec<_>>()
            .join(" › ");
        let seen = words::moment(found.last_time, model.now);
        let spoken = format!(
            "{name}, {folder}, {}, {seen}, {}",
            words::size(found.entry.size),
            words::difference(*now)
        );
        let cells = columns(
            column::with_capacity(2)
                .push(line(name))
                .push(caption(folder))
                .into(),
            line(words::size(found.entry.size)).into(),
            caption(seen),
            caption(found.versions.to_string()),
            badge(*now),
        );
        let marked = n == search.cursor;
        let row = style::row_button(cells, marked, spoken, Message::Row(n));
        rows = rows.push(marked_row(row, marked));
    }
    if search.hits.as_ref().is_some_and(|h| h.results.more) {
        rows = rows.push(caption(fl!("search-more")));
    }
    let body: Element<'_, Message> = if let Some(problem) = &search.problem {
        widget::container(super::view::problem_block(app, problem))
            .center(Length::Fill)
            .into()
    } else if shown.is_empty() && !search.searching {
        empty::page("system-search-symbolic", fl!("search-none")).view()
    } else {
        widget::scrollable(rows).height(Length::Fill).into()
    };
    let current = search.current();
    let mut actions = row::with_capacity(5)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center)
        .push(widget::Space::new().width(Length::Fill))
        .push(
            button::standard(fl!("show-in-folder")).on_press_maybe(
                current
                    .is_some()
                    .then_some(Message::Model(Msg::Search(SearchMsg::ShowInFolder))),
            ),
        )
        .push(
            button::standard(fl!("versions")).on_press_maybe(
                current
                    .is_some()
                    .then_some(Message::Model(Msg::Search(SearchMsg::OpenCursor))),
            ),
        );
    if app.page_width() >= 640.0 {
        actions = actions.push(
            button::standard(fl!("preview")).on_press_maybe(
                current
                    .as_ref()
                    .filter(|c| c.3 == Kind::File)
                    .map(|_| Message::Model(Msg::Search(SearchMsg::Preview))),
            ),
        );
    }
    actions = actions.push(
        button::suggested(fl!("restore-more")).on_press_maybe(
            current
                .is_some()
                .then_some(Message::Model(Msg::Restore(RestoreMsg::Ask))),
        ),
    );
    column::with_capacity(3)
        .spacing(sp.space_xs)
        .push(top)
        .push(
            card(
                column::with_capacity(3)
                    .spacing(sp.space_xxs)
                    .push(widget::container(header).padding([sp.space_xxs, sp.space_xs]))
                    .push(body)
                    .push(actions),
            )
            .padding(sp.space_xxs)
            .width(Length::Fill)
            .height(Length::Fill),
        )
        .push(caption(fl!("search-help")))
        .height(Length::Fill)
        .into()
}
