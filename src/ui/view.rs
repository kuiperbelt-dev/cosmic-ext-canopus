//! The header, the page and what lies over it.

use cosmic::iced::{Alignment, Length};
use cosmic::widget::menu::{self, Item};
use cosmic::widget::{self, button, column, row};
use cosmic::{Element, theme};

use super::app::{App, Drawer, MenuAction, Message};
use super::pieces::working;
use super::style::{self, caption, muted};
use crate::fl;
use crate::keys::{self, Command};
use crate::model::*;
use crate::words::{self, Problem};
use cosmic_ext_parts::named::alone;
use cosmic_ext_parts::{drawer, search};

pub fn header_start(app: &App) -> Vec<Element<'_, Message>> {
    let open = app.model.library.is_some();
    let item = |command: Command, enabled: bool| {
        if enabled {
            Item::Button(command.words(), None, MenuAction(command))
        } else {
            Item::ButtonDisabled(command.words(), None, MenuAction(command))
        }
    };
    let file = vec![
        item(Command::OtherBackups, true),
        item(Command::BringFiles, app.model.restore.is_none()),
        item(
            Command::ReadAgain,
            open && app.model.reading.running.is_none(),
        ),
        Item::Divider,
        item(Command::Restore, app.model.restorable().is_some()),
        item(Command::ShowInFiles, app.model.in_files().is_some()),
        Item::Divider,
        item(Command::Quit, true),
    ];
    let edit = vec![
        item(Command::Undo, app.model.undoable.is_some()),
        Item::Divider,
        item(Command::SelectAll, app.model.screen == Screen::Browse),
        item(Command::DeleteBackup, app.model.shown_to_delete().is_some()),
        Item::Divider,
        item(Command::Find, open),
    ];
    let view = vec![
        Item::CheckBox(
            Command::Hidden.words(),
            None,
            app.model.settings.show_hidden,
            MenuAction(Command::Hidden),
        ),
        Item::Divider,
        if app.room_for_depth() {
            Item::CheckBox(
                Command::History3d.words(),
                None,
                app.model.settings.history_3d,
                MenuAction(Command::History3d),
            )
        } else {
            item(Command::History3d, false)
        },
        Item::Divider,
        item(
            Command::WhatChanged,
            app.model.screen == Screen::Browse && app.model.browse.archive.is_some(),
        ),
        item(Command::InstalledApps, app.searchable()),
        Item::Divider,
        item(Command::Settings, true),
        item(Command::Shortcuts, true),
        Item::Divider,
        item(Command::About, true),
    ];
    let bar = widget::responsive_menu_bar()
        .item_width(menu::ItemWidth::Uniform(280))
        // Dividers take their own height, not a whole row.
        .item_height(menu::ItemHeight::Dynamic(40));
    vec![bar.into_element(
        app.core_ref(),
        &app.keybinds,
        app.menus.id(),
        Message::Surface,
        vec![
            (fl!("menu-file"), file),
            (fl!("menu-edit"), edit),
            (fl!("menu-view"), view),
        ],
    )]
}

/// The box of `search::field`, with what that one cannot say: Enter opens the result, and whether it has the
/// keyboard.
fn search_field(app: &App, form: search::Form) -> Element<'_, Message> {
    let text = app.model.search.text.as_str();
    let width = match form {
        search::Form::Header(w) => Length::Fixed(w),
        search::Form::Button | search::Form::Line => Length::Fill,
    };
    let input = widget::search_input(fl!("search-placeholder"), text)
        .id(app.search_id.clone())
        .on_focus(Message::TextFocus(true))
        .on_unfocus(Message::TextFocus(false))
        .on_submit(|_| Message::Command(Command::Open))
        .on_input(|s| Message::Model(Msg::Search(SearchMsg::Text(s))))
        .width(width);
    // The cross of a narrow window's box also closes it.
    alone(if text.is_empty() && form != search::Form::Line {
        input
    } else {
        input.on_clear(Message::Model(Msg::Search(SearchMsg::Close)))
    })
}

pub fn header_center(app: &App) -> Vec<Element<'_, Message>> {
    match app.search_form() {
        form @ search::Form::Header(_) if app.searchable() => vec![search_field(app, form)],
        _ => Vec::new(),
    }
}

/// A narrow window has the magnifier that opens the box.
pub fn header_end(app: &App) -> Vec<Element<'_, Message>> {
    if !app.searchable() || matches!(app.search_form(), search::Form::Header(_)) {
        return Vec::new();
    }
    let tip = format!("{} (Ctrl+F)", Command::Find.words().trim_end_matches('…'));
    vec![search::magnifier(tip, Message::SearchButton)]
}

/// A trouble in one block: what, what to do, and the program's own words on request.
pub fn problem_block<'a>(app: &'a App, problem: &'a Problem) -> Element<'a, Message> {
    let sp = theme::spacing();
    let mut block = column::with_capacity(4)
        .spacing(sp.space_xxs)
        .push(widget::text::heading(problem.title.clone()))
        .push_maybe((!problem.text.is_empty()).then(|| widget::text::body(problem.text.clone())));
    if let Some(detail) = &problem.detail {
        block = block.push(
            button::link(if app.detail_open {
                fl!("hide-detail")
            } else {
                fl!("show-detail")
            })
            .on_press(Message::Detail),
        );
        if app.detail_open {
            block = block.push(widget::text::monotext(detail.clone()));
        }
    }
    if problem.slow {
        block = block
            .push(button::standard(fl!("read-slowly")).on_press(Message::Model(Msg::ReadSlowly)));
    }
    block.into()
}

/// What is being read, or what went wrong with it.
fn banner(app: &App) -> Option<Element<'_, Message>> {
    let sp = theme::spacing();
    let reading = &app.model.reading;
    // Until the first backup is made there is nothing to be wrong with.
    if app.model.first_running() {
        return None;
    }
    if let Some(problem) = &reading.problem {
        let mut actions = row::with_capacity(2)
            .spacing(sp.space_xs)
            .align_y(Alignment::Center);
        if problem.ask_passphrase {
            actions = actions
                .push(
                    widget::secure_input(
                        fl!("passphrase"),
                        app.model.passphrase.as_str(),
                        None,
                        true,
                    )
                    .on_input(|s| Message::Model(Msg::PassphraseInput(s)))
                    .on_focus(Message::TextFocus(true))
                    .on_unfocus(Message::TextFocus(false))
                    .on_submit(|_| Message::Model(Msg::SubmitPassphrase))
                    .width(Length::Fixed(240.0)),
                )
                .push(
                    button::suggested(fl!("unlock"))
                        .on_press(Message::Model(Msg::SubmitPassphrase)),
                );
        } else if reading.running.is_none() {
            actions = actions
                .push(button::standard(fl!("try-again")).on_press(Message::Model(Msg::ReadAgain)));
        }
        let block = column::with_capacity(2)
            .spacing(sp.space_xs)
            .push(problem_block(app, problem))
            .push(actions);
        return Some(
            style::card(block)
                .padding(sp.space_s)
                .width(Length::Fill)
                .into(),
        );
    }
    reading.running.as_ref()?;
    // Once there is something to browse, the list of backups shows the rest loading.
    let usable = app
        .model
        .library
        .as_ref()
        .is_some_and(|l| l.newest_ready().is_some());
    // Among the cards there is no list of backups to show it. A quick look at the repository says nothing there: a
    // banner that came and went would resize every card.
    let quick = app.model.reading.fraction.is_none() && app.model.status.waiting.is_none();
    if usable && !app.narrow() && (app.depth.is_none() || quick) {
        return None;
    }
    let mut line = row::with_capacity(2)
        .spacing(sp.space_s)
        .align_y(Alignment::Center)
        .push(widget::text::body(app.model.reading_words()).width(Length::Fill));
    if let Some(part) = app.model.reading_part() {
        line = line.push(
            widget::determinate_linear(part)
                .width(Length::Fixed(160.0))
                .girth(Length::Fixed(4.0)),
        );
    }
    line = line.push(button::standard(fl!("cancel")).on_press(Message::Model(Msg::StopReading)));
    Some(
        style::card(line)
            .padding([sp.space_xxs, sp.space_s])
            .width(Length::Fill)
            .into(),
    )
}

pub fn content(app: &App) -> Element<'_, Message> {
    let sp = theme::spacing();
    let page = match app.model.screen {
        Screen::Setup => return super::setup::page(app),
        Screen::Starting => {
            let words = widget::text::body(fl!("opening"));
            let sign = widget::container(working(words, true)).max_width(240.0);
            return widget::container(sign).center(Length::Fill).into();
        }
        Screen::Overview => return super::overview::view(app),
        Screen::BackedUp => return super::backed_up::view(app),
        Screen::New => return super::second::view(app),
        Screen::Bring => return super::bring::view(app),
        Screen::Browse => super::browse::page(app),
        Screen::Versions => super::browse::versions(app),
        Screen::Compare => super::compare::page(app),
        Screen::Search => super::browse::search(app),
    };
    let mut content = column::with_capacity(3)
        .spacing(sp.space_xs)
        .padding([0, sp.space_s, sp.space_s, sp.space_s]);
    let form = app.search_form();
    if app.searchable() && form == search::Form::Line {
        content = content.push(search_field(app, form));
    }
    content = content.push_maybe(banner(app)).push(page);
    content.height(Length::Fill).into()
}

/// A file as it was, shown over the list.
pub fn preview_dialog(app: &App) -> Element<'_, Message> {
    let name = app
        .model
        .preview
        .as_ref()
        .map(|p| String::from_utf8_lossy(p.path.name()).into_owned())
        .unwrap_or_default();
    widget::dialog()
        .title(name)
        .control(
            widget::container(preview(app))
                .width(Length::Fill)
                .height(Length::Fixed(380.0)),
        )
        .primary_action(alone(
            button::suggested(fl!("restore-more"))
                .id(app.main_id.clone())
                .on_press(Message::Model(Msg::Restore(RestoreMsg::Ask))),
        ))
        .secondary_action(
            button::standard(fl!("close")).on_press(Message::Model(Msg::ClosePreview)),
        )
        .into()
}

/// The contents of the file being previewed.
pub fn preview(app: &App) -> Element<'_, Message> {
    let sp = theme::spacing();
    let note = |text: String| -> Element<'_, Message> {
        widget::container(widget::text::body(text).class(theme::Text::Custom(muted)))
            .center(Length::Fill)
            .into()
    };
    let Some(preview) = &app.model.preview else {
        return note(fl!("no-preview"));
    };
    match &preview.content {
        Content::Loading => {
            let words = match app.model.status.asked {
                Some(why) => words::waiting(why),
                None => fl!("preview-loading"),
            };
            let words = widget::text::body(words).class(theme::Text::Custom(muted));
            let sign = widget::container(working(words, true)).max_width(240.0);
            widget::container(sign).center(Length::Fill).into()
        }
        Content::Text { text, cut } => {
            let mut all = column::with_capacity(2)
                .spacing(sp.space_xs)
                .push(widget::text::monotext(text.to_string()).width(Length::Fill));
            if *cut {
                all = all.push(caption(fl!("preview-cut")));
            }
            widget::scrollable(all.padding(sp.space_xs))
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        }
        Content::Picture(bytes) => widget::container(
            widget::image(widget::image::Handle::from_bytes(bytes.to_vec()))
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .center(Length::Fill)
        .into(),
        Content::Drawing(bytes) => widget::container(
            widget::svg(widget::svg::Handle::from_memory(bytes.to_vec()))
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .center(Length::Fill)
        .into(),
        Content::TooBig(size) => note(fl!("preview-too-big", size = words::size(*size))),
        Content::None => note(fl!("no-preview")),
        Content::Empty => note(fl!("preview-empty")),
        Content::Failed(problem) => widget::container(problem_block(app, problem))
            .padding(sp.space_s)
            .into(),
    }
}

/// The drawer that is open.
pub fn drawer(app: &App, which: Drawer) -> drawer::Drawer<'_, Message> {
    let with = |content| drawer::drawer(content, fl!("close"), Message::CloseDrawer);
    match which {
        Drawer::About => with(widget::about(&app.about, |url| {
            Message::Link(url.to_string())
        })),
        Drawer::Settings => with(super::keeping::view(app)).title(fl!("settings-title")),
        Drawer::Shortcuts => with(shortcuts()).title(fl!("shortcuts-title")),
        Drawer::Apps => with(super::apps::view(app)).title(fl!("apps-title")),
    }
}

/// The keys in boxes, in the order of the menus.
fn shortcuts() -> Element<'static, Message> {
    let table = keys::table();
    let mut all = column::with_capacity(5).spacing(theme::spacing().space_m);
    for (title, commands) in keys::groups() {
        let browsing = title == fl!("shortcuts-browse");
        let mut list = widget::settings::section().title(title);
        for command in commands {
            let chords: Vec<String> = table
                .iter()
                .filter(|(c, _)| *c == command)
                .map(|(_, bind)| keys::shown(bind))
                .collect();
            list = list.add(
                widget::settings::item::builder(command.words())
                    .control(widget::text::body(chords.join(", "))),
            );
        }
        if browsing {
            list = list.add(
                widget::settings::item::builder(fl!("key-escape"))
                    .control(widget::text::body(fl!("key-name-escape"))),
            );
        }
        all = all.push(list);
    }
    let mut past = widget::settings::section().title(fl!("menu-history-3d"));
    for (name, keys) in [
        (fl!("depth-key-step"), "← →"),
        (fl!("depth-key-five"), "Page Up, Page Down"),
        (fl!("depth-key-ends"), "Home, End"),
    ] {
        past = past.add(widget::settings::item::builder(name).control(widget::text::body(keys)));
    }
    all.push(past).into()
}

impl App {
    pub(super) fn core_ref(&self) -> &cosmic::app::Core {
        cosmic::Application::core(self)
    }
}
