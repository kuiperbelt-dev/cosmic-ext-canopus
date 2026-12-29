//! Settings: the place, the schedule, what is kept, the recovery key and the panel.

use cosmic::iced::{Alignment, Length};
use cosmic::widget::{self, button, column, row, settings};
use cosmic::{Element, theme};

use backups_plan::{ALL, Keep, Maker};

use super::app::{App, Message};
use super::pieces::{arrow_row, key_row, main_height, schedule_rows};
use super::style::caption;
use crate::files_menu::State;
use crate::fl;
use crate::model::*;
use crate::words;

fn msg(msg: BackupsMsg) -> Message {
    Message::Model(Msg::Backups(msg))
}

/// The section of what is kept, for the links that lead to it.
pub fn keeping_id() -> widget::Id {
    widget::Id::new("settings-keeping")
}

/// A number of the rule: a field with one less and one more beside it.
fn number<'a>(app: &'a App, field: KeepField, value: u32, label: String) -> Element<'a, Message> {
    let typed = app.model.backups.numbers[field as usize].clone();
    let text = typed.unwrap_or_else(|| {
        if value == ALL {
            String::new()
        } else {
            value.to_string()
        }
    });
    let input = widget::text_input(
        if field == KeepField::Monthly {
            fl!("all")
        } else {
            "0".to_owned()
        },
        text,
    )
    .on_input(move |s| msg(BackupsMsg::KeepText(field, s)))
    .on_focus(Message::TextFocus(true))
    .on_unfocus(Message::TextFocus(false))
    .on_submit(|_| msg(BackupsMsg::KeepSubmit))
    .width(Length::Fixed(96.0));
    let less = button::icon(widget::icon::from_name("list-remove-symbolic"))
        .name(fl!("one-less"))
        .on_press_maybe((value != 0).then(|| msg(BackupsMsg::KeepStep(field, false))));
    let more = button::icon(widget::icon::from_name("list-add-symbolic"))
        .name(fl!("one-more"))
        .on_press_maybe((value != ALL).then(|| msg(BackupsMsg::KeepStep(field, true))));
    let control = row::with_capacity(3)
        .spacing(theme::spacing().space_xxs)
        .align_y(Alignment::Center)
        .push(less)
        .push(input)
        .push(more);
    settings::item::builder(label).control(control).into()
}

fn keeping<'a>(app: &'a App, keep: Keep) -> Element<'a, Message> {
    let sp = theme::spacing();
    let choices = [
        (
            fl!("keep-everything"),
            Keep::EVERYTHING,
            KeepChoice::Everything,
        ),
        (fl!("keep-standard"), Keep::STANDARD, KeepChoice::Standard),
        (fl!("keep-less"), Keep::LESS, KeepChoice::Less),
    ];
    let named = choices.iter().position(|(_, k, _)| *k == keep);
    // Everything stays chosen while it holds, also after "Custom" was chosen and then refused.
    let selected = match named {
        Some(n) if !app.model.backups.custom || keep.everything => n,
        _ => 3,
    };
    let mut names: Vec<String> = choices.iter().map(|c| c.0.clone()).collect();
    names.push(fl!("keep-custom"));
    let mut section = settings::section().title(fl!("keep-title")).add(
        settings::item::builder(fl!("keep")).control(widget::dropdown(
            names,
            Some(selected),
            |n| {
                msg(BackupsMsg::Keep(match n {
                    0 => KeepChoice::Everything,
                    1 => KeepChoice::Standard,
                    2 => KeepChoice::Less,
                    _ => KeepChoice::Custom,
                }))
            },
        )),
    );
    if selected == 3 {
        for (field, value, label) in [
            (KeepField::Hourly, keep.hourly, fl!("hourly")),
            (KeepField::Daily, keep.daily, fl!("daily")),
            (KeepField::Weekly, keep.weekly, fl!("weekly")),
            (KeepField::Monthly, keep.monthly, fl!("monthly")),
        ] {
            section = section.add(number(app, field, value, label));
        }
    }
    let ours = &app.model.backups.ours;
    if !ours.is_empty() {
        let last = app.model.backups.status.last_with();
        let preview = keep_preview(&keep, ours, &last, &chrono::Local);
        let mut lines = column::with_capacity(3)
            .spacing(sp.space_xxs)
            .push(widget::text::body(fl!(
                "keeps",
                kept = preview.kept,
                total = preview.total
            )));
        if !preview.removed.is_empty() {
            lines = lines.push(arrow_row(
                fl!("will-be-removed", count = preview.removed.len()),
                msg(BackupsMsg::ShowRemovals),
            ));
            if app.model.backups.removals_open {
                let mut dates = column::with_capacity(preview.removed.len());
                for time in preview.removed.iter().take(500) {
                    dates = dates.push(caption(words::moment(*time, app.model.now)));
                }
                lines = lines.push(
                    widget::container(widget::scrollable(dates.width(Length::Fill)))
                        .max_height(160.0),
                );
            }
        }
        section = section.add(lines);
    }
    widget::container(section).id(keeping_id()).into()
}

/// What the settings drawer holds.
pub fn view(app: &App) -> Element<'_, Message> {
    let model = &app.model;
    let set = model.backups.set.as_ref();
    let ours = set.filter(|s| s.maker == Maker::Us);
    // While a place is being set up, or there is none, only what is not about the backups has a meaning.
    let set_up = !matches!(model.screen, Screen::Setup | Screen::New)
        && (set.is_some() || model.settings.location.is_some());

    let location = set
        .map(|s| &s.place.location)
        .or(model.settings.location.as_ref());
    let disk = set.and_then(|s| s.place.disk.as_ref());
    let place = location.map_or_else(|| fl!("none-open"), |l| crate::words::place(l, disk));
    let change =
        button::standard(fl!("change")).on_press(Message::Model(Msg::Setup(SetupMsg::Show)));
    let row: Element<'_, Message> = settings::item::builder(fl!("settings-place"))
        .description(place)
        .control(change)
        .into();
    let full = location.map(|l| l.url.clone()).unwrap_or_default();
    let mut backups = settings::section()
        .title(fl!("settings-backups"))
        .add(super::pieces::told(row, full));
    // One repository can hold the backups of more than one computer or set of folders.
    if let Some(library) = model.library.as_ref().filter(|l| l.series.len() > 1) {
        for series in &library.series {
            backups = backups.add(
                settings::item::builder(series.label.clone())
                    .description(fl!(
                        "series-about",
                        count = series.archives,
                        host = series.host.clone()
                    ))
                    .control(widget::radio(
                        widget::Space::new(),
                        series.id,
                        Some(library.current),
                        |id| Message::Model(Msg::PickSeries(id)),
                    )),
            );
        }
    }
    if set.is_some() && model.vorta_source().is_some() {
        let by_us = usize::from(ours.is_none());
        backups = backups.add(settings::item::builder(fl!("backups-made-by")).control(
            widget::dropdown(
                vec![crate::APP_NAME.to_owned(), "Vorta".to_owned()],
                Some(by_us),
                |n| msg(BackupsMsg::MadeByUs(n == 0)),
            ),
        ));
    }
    if ours.is_some_and(|set| !set.unencrypted) {
        backups = backups.add(key_row(
            &app.hand,
            true,
            app.model
                .backups
                .copied
                .then(|| msg(BackupsMsg::KeyIsSaved)),
            msg(BackupsMsg::CopyKey),
            msg(BackupsMsg::SaveKey),
        ));
    }

    let mut sections = Vec::with_capacity(4);
    if let Some(set) = ours.filter(|_| set_up) {
        let schedule = schedule_rows(
            settings::section().title(fl!("schedule")),
            set.schedule,
            |s| msg(BackupsMsg::Schedule(s)),
        );
        let schedule = schedule
            .add(settings::item::builder(fl!("on-metered")).control(
                widget::toggler(set.metered).on_toggle(|on| msg(BackupsMsg::Metered(on))),
            ));
        sections.push(schedule.into());
    } else if set_up && !model.backups.broken {
        // Where the schedule would be: who backs up now, and the way to have it done here.
        let (title, act) = model.made_elsewhere();
        let turn_on = button::suggested(act.words())
            .height(main_height())
            .on_press(msg(BackupsMsg::MadeByUs(true)));
        let item = column::with_capacity(2)
            .spacing(theme::spacing().space_xxs)
            .push(widget::text::body(title))
            .push(turn_on)
            .width(Length::Fill);
        sections.push(settings::section().title(fl!("schedule")).add(item).into());
    }
    // What is changed more often stands higher.
    if set_up {
        if let Some(set) = ours {
            sections.push(keeping(app, model.shown_keep(set)));
        }
        sections.push(backups.into());
    }
    let panel = settings::item::builder(fl!("show-in-panel"));
    let panel = match model.backups.panel {
        Some(on) => {
            panel.control(widget::toggler(on).on_toggle(|on| msg(BackupsMsg::ShowInPanel(on))))
        }
        None => panel.control(
            button::standard(fl!("open-cosmic-settings")).on_press(Message::OpenPanelSettings),
        ),
    };
    let mut general = settings::section()
        .title(fl!("settings-general"))
        .add(panel);
    if let Some(state) = model.backups.files_menu {
        let row = settings::item::builder(fl!("past-versions-in-files"));
        let row = match state {
            State::Unreadable => row.description(fl!("files-menu-unreadable")),
            State::On | State::Off => row,
        };
        let toggler = widget::toggler(state == State::On).on_toggle_maybe(
            (state != State::Unreadable).then_some(|on| msg(BackupsMsg::ShowInFilesMenu(on))),
        );
        general = general.add(row.control(toggler));
    }
    if set_up {
        general = general.add(
            settings::item::builder(fl!("menu-hidden")).control(
                widget::toggler(model.settings.show_hidden)
                    .on_toggle(|on| Message::Model(Msg::ShowHidden(on))),
            ),
        );
    }
    sections.push(general.into());

    column::with_children(sections)
        .spacing(theme::spacing().space_m)
        .into()
}
