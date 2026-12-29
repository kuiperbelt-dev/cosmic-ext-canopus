//! The last step of setting up: what is backed up and where to, filled in and all of it changeable later.

use std::path::Path;

use cosmic::iced::{Alignment, Length};
use cosmic::widget::{self, button, column, row, settings};
use cosmic::{Element, theme};

use super::app::{App, Message};
use super::pieces::{
    ends, key_box, main_height, page, root_name, schedule_rows, title, told, warning_icon, working,
    working_bar,
};
use super::style::{card, danger};
use crate::fl;
use crate::model::*;
use crate::words;

/// What a backup beside the files is not safe from, and the way to another place.
fn same_disk<'a>() -> Element<'a, Message> {
    let sp = theme::spacing();
    column::with_capacity(2)
        .spacing(sp.space_xxs)
        .push(
            row::with_capacity(2)
                .spacing(sp.space_xxs)
                .push(warning_icon())
                .push(widget::text::body(fl!("same-disk")).width(Length::Fill)),
        )
        .push(button::standard(fl!("choose-another-place")).on_press(msg(NewMsg::Elsewhere)))
        .into()
}

fn msg(msg: NewMsg) -> Message {
    Message::Model(Msg::New(msg))
}

fn passphrase_field<'a>(new: &'a New, typed: &'a str) -> Element<'a, Message> {
    let error = new
        .problem
        .as_ref()
        .filter(|p| p.ask_passphrase)
        .map(|p| p.title.clone());
    let mut field = widget::secure_input(String::new(), typed, None, true).label(fl!("passphrase"));
    if let Some(error) = &error {
        field = field.error(error.clone());
    }
    let field = field
        .on_input(|s| msg(NewMsg::Passphrase(s)))
        .on_focus(Message::TextFocus(true))
        .on_unfocus(Message::TextFocus(false))
        .on_submit(|_| msg(NewMsg::Start))
        .width(Length::Fill);
    column::with_capacity(2)
        .spacing(theme::spacing().space_xxxs)
        .push(field)
        .push_maybe(error.map(|e| widget::text::caption(e).class(theme::Text::Custom(danger))))
        .into()
}

/// The width of one end of the way from the files to their place.
const END: f32 = 230.0;

/// One end of the way: a picture, its name, a line under it, and a way to change it.
struct End {
    icon: &'static str,
    name: String,
    /// In the tooltip of the name.
    full: String,
    detail: String,
    counting: bool,
    change: String,
    on_press: Message,
}

/// Smaller in a narrow window, where the ends are under one another.
fn end<'a>(end: End, narrow: bool) -> Element<'a, Message> {
    let End {
        icon,
        name,
        full,
        detail,
        counting,
        change,
        on_press,
    } = end;
    let sp = theme::spacing();
    let picture = widget::icon::from_name(icon)
        .size(if narrow { 32 } else { 64 })
        .icon()
        .class(theme::Svg::Custom(std::rc::Rc::new(|t: &cosmic::Theme| {
            cosmic::iced::widget::svg::Style {
                color: Some(t.cosmic().accent_color().into()),
            }
        })));
    let name = widget::text::heading(name).align_x(Alignment::Center);
    let detail = widget::text::caption(detail).align_x(Alignment::Center);
    let under = widget::container(working(
        widget::container(detail).center_x(Length::Fill),
        counting,
    ))
    .width(Length::Fixed(150.0));
    column::with_capacity(4)
        .spacing(if narrow { sp.space_xxxs } else { sp.space_xxs })
        .align_x(Alignment::Center)
        .width(Length::Fixed(END))
        .push(picture)
        .push(told(name, full))
        .push(under)
        .push(button::text(change).on_press(on_press))
        .into()
}

/// What is backed up: the folders by name, their size, and what is left out.
fn files(new: &New, narrow: bool) -> Element<'_, Message> {
    let roots = &new.set.roots;
    let home = std::env::var_os("HOME");
    let is_home = |root: &Path| home.as_deref().is_some_and(|h| root == Path::new(h));
    let first = roots.first().map(|r| root_name(r)).unwrap_or_default();
    let name = match roots.len() {
        0 | 1 => first,
        n => {
            let count = n - 1;
            fl!("and-more", name = first, count = count)
        }
    };
    let all: Vec<String> = roots.iter().map(|r| r.display().to_string()).collect();
    let icon = match roots.first().is_some_and(|r| is_home(r)) {
        true => "user-home-symbolic",
        false => "folder-symbolic",
    };
    let sizes = new.sizes.as_ref();
    let counting = sizes.is_none_or(|s| !s.done);
    let total: u64 = sizes.map_or(0, |s| s.roots.iter().map(|(_, bytes)| bytes).sum());
    let size = match (counting, total) {
        (true, 0) => fl!("counting"),
        (true, _) => fl!("so-far", size = words::size(total)),
        (false, _) => words::size(total),
    };
    let what = End {
        icon,
        name,
        full: all.join("\n"),
        detail: size,
        // The bar under the button says more once the backup starts.
        counting: counting && !new.starting,
        change: fl!("exclude-more"),
        on_press: msg(NewMsg::ShowSkipped),
    };
    end(what, narrow)
}

/// Where the backups go.
fn place(new: &New, narrow: bool) -> Element<'_, Message> {
    let place = &new.set.place;
    let icon = match (&place.disk, place.location.server()) {
        (Some(_), _) => "drive-harddisk-system-symbolic",
        (None, Some(_)) => "network-server-symbolic",
        (None, None) => "folder-symbolic",
    };
    let (name, detail) = words::place_parts(&place.location, place.disk.as_ref());
    let there = End {
        icon,
        name,
        full: place.location.url.clone(),
        detail,
        counting: false,
        change: fl!("change-more"),
        on_press: msg(NewMsg::Elsewhere),
    };
    end(there, narrow)
}

/// From the files to their place: side by side, or under one another in a narrow window.
fn way<'a>(new: &'a New, narrow: bool) -> Element<'a, Message> {
    let arrow = widget::icon::from_name(match narrow {
        true => "go-down-symbolic",
        false => "go-next-symbolic",
    })
    .size(if narrow { 20 } else { 32 });
    let way: Element<'a, Message> = if narrow {
        column::with_capacity(3)
            .spacing(theme::spacing().space_xxs)
            .align_x(Alignment::Center)
            .push(files(new, narrow))
            .push(arrow)
            .push(place(new, narrow))
            .into()
    } else {
        row::with_capacity(3)
            .spacing(theme::spacing().space_s)
            .align_y(Alignment::Center)
            .push(files(new, narrow))
            .push(arrow)
            .push(place(new, narrow))
            .into()
    };
    widget::container(way).center_x(Length::Fill).into()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let sp = theme::spacing();
    let Some(new) = &app.model.new else {
        return widget::Space::new().into();
    };
    let set = &new.set;
    let sizes = new.sizes.as_ref();
    let (heading, go) = if new.vorta.is_some() {
        (fl!("ready-switch"), fl!("switch"))
    } else if new.key.is_none() {
        (fl!("ready-continue"), fl!("continue-backing-up"))
    } else if app.model.nothing_yet() {
        (fl!("ready-first"), fl!("start-first"))
    } else {
        (fl!("ready-new"), fl!("start-backing-up"))
    };

    let mut content = column::with_capacity(10)
        .spacing(sp.space_s)
        .push(title(heading, Some(msg(NewMsg::Back))))
        .push(way(new, app.narrow()))
        .push_maybe(new.same_disk.then(same_disk));
    content = content.push(schedule_rows(settings::section(), set.schedule, |s| {
        msg(NewMsg::Schedule(s))
    }));
    if new.key.is_some() {
        content = content.push(key_box(
            &app.hand,
            app.narrow(),
            set.key_saved,
            new.copied,
            msg(NewMsg::CopyKey),
            Message::Model(Msg::Backups(BackupsMsg::SaveKey)),
            Message::Model(Msg::Backups(BackupsMsg::KeyIsSaved)),
        ));
    }
    if let Some(typed) = &new.passphrase {
        content = content.push(passphrase_field(new, typed));
    }
    if !new.stays.is_empty() {
        let mut left = column::with_capacity(new.stays.len() + 1)
            .spacing(sp.space_xxxs)
            .push(widget::text::heading(fl!("not-taken-over")));
        for what in &new.stays {
            left = left.push(widget::text::body(what.clone()));
        }
        content = content.push(card(left).padding(sp.space_s).width(Length::Fill));
    }
    content = content.push_maybe(super::hand::theirs(app, app.narrow()));
    // Gone by itself once the schedule is off.
    if app.model.vorta_still_on() {
        let open = button::standard(fl!("open-vorta"))
            .on_press(Message::Model(Msg::Backups(BackupsMsg::OpenVorta)));
        let row = ends(widget::text::body(fl!("vorta-manual")), open);
        content = content.push(card(row).padding(sp.space_s).width(Length::Fill));
    } else if let Some(program) = app.model.writes_there() {
        let line = backups_plan::uses_the_same(program);
        content = content.push(
            card(widget::text::body(line.text))
                .padding(sp.space_s)
                .width(Length::Fill),
        );
    }
    // A wrong key is said under its field.
    let under_field = |p: &crate::words::Problem| p.ask_passphrase && new.passphrase.is_some();
    if let Some(problem) = new.problem.as_ref().filter(|p| !under_field(p)) {
        content = content.push(
            card(super::view::problem_block(app, problem))
                .padding(sp.space_s)
                .width(Length::Fill),
        );
    }
    let ready = !new.starting && new.passphrase.as_deref() != Some("");
    if let Some((size, free)) = sizes.filter(|s| s.done).and_then(|s| {
        let size: u64 = s.roots.iter().map(|(_, bytes)| bytes).sum();
        s.free.filter(|free| *free < size).map(|free| (size, free))
    }) {
        let (size, free) = (words::size(size), words::size(free));
        let name = words::place_parts(&set.place.location, set.place.disk.as_ref()).0;
        content = content.push(widget::text::body(fl!(
            "too-big",
            size = size,
            place = name,
            free = free
        )));
    }
    content = content.push(
        widget::container(
            button::suggested(go)
                .height(main_height())
                .on_press_maybe(ready.then(|| msg(NewMsg::Start))),
        )
        .center_x(Length::Fill),
    );
    // Under the button, which waits.
    if new.starting {
        content = content.push(working_bar());
    }
    page(content, 640.0)
}
