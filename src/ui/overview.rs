//! The Overview: how the backups are doing, and what needs the user.

use std::time::Instant;

use cosmic::iced::{Alignment, Length};
use cosmic::widget::{self, button, column, row, settings};
use cosmic::{Element, Theme, theme};
use cosmic_ext_parts::motion::{self, CheckLook, Done};

use super::app::{App, Message};
use super::pieces::{
    BAR, arrow_row, ends, key_box, page, tall, told, value_row, warning_icon, working_bar,
};
use super::style::{self, card};
use crate::fl;
use crate::model::*;
use crate::summary::Mood;
use crate::words;

fn msg(msg: BackupsMsg) -> Message {
    Message::Model(Msg::Backups(msg))
}

fn act(act: &Act) -> Message {
    msg(match act {
        Act::BackUpNow => BackupsMsg::BackUpNow,
        Act::Stop => BackupsMsg::Stop,
        Act::TurnOn => BackupsMsg::TurnOn,
        Act::TryAgain => BackupsMsg::BackUpNow,
        Act::TurnOnSchedule => BackupsMsg::Schedule(backups_plan::Schedule::Hourly),
        Act::ChooseFolders => return Message::Model(Msg::Page(Page::BackedUp)),
        Act::MakeHere | Act::SwitchFromVorta => BackupsMsg::MadeByUs(true),
        Act::OpenVorta => BackupsMsg::OpenVorta,
        Act::LetVorta => BackupsMsg::LetVorta,
        Act::OpenProgram(program) => BackupsMsg::OpenProgram(*program),
        Act::Dismiss(program) => BackupsMsg::Dismiss(*program),
        Act::KeepFewer => return Message::OpenSettings { keeping: true },
        Act::CheckDisk => BackupsMsg::CheckDisk,
        Act::ChoosePlace | Act::StartNew => return Message::Model(Msg::Setup(SetupMsg::Show)),
        Act::StopBackingUp(folder) => BackupsMsg::StopBackingUp(folder.clone()),
        Act::FewerIsFine(backup) => BackupsMsg::FewerIsFine(*backup),
        Act::ShouldBeEmpty(folder, last) => BackupsMsg::ShouldBeEmpty(folder.clone(), *last),
        Act::MayBeAway(folder) => BackupsMsg::MayBeAway(folder.clone()),
        Act::DoNotCount(backups) => BackupsMsg::DoNotCount(backups.clone()),
        Act::RemoveOld(_) => BackupsMsg::RemoveOld,
        Act::Unlock => BackupsMsg::Unlock,
        Act::Details => BackupsMsg::Details,
        Act::SignIn => return Message::Model(Msg::Setup(SetupMsg::AskPassword)),
    })
}

/// The panel's sign for a run: a round arrow with one that goes up.
const RUNNING: &[u8] = include_bytes!("../../res/icons/panel-running-symbolic.svg");
/// Room at the end of the bar for `100 %`, so that its length stays when the percent comes.
const PERCENT: f32 = 44.0;
/// The width of the names in `Details`.
const NAMES: f32 = 120.0;

/// The large sign. The green check of `Mood::Fine` draws itself from `finished`, and otherwise stands drawn.
fn mood_icon<'a>(mood: Mood, finished: Option<Instant>) -> Element<'a, Message> {
    let named = |name| widget::icon::from_name(name).size(32).icon();
    let icon = match mood {
        Mood::Fine => {
            let t = theme::active();
            let cosmic = t.cosmic();
            let look = CheckLook {
                ring: cosmic.success_color().into(),
                fill: cosmic.success_color().into(),
                mark: cosmic.success.on.into(),
                ring_width: 2.0,
            };
            let done = finished.map_or(Done::Long, Done::Now);
            return motion::check(32.0, look, Some(done));
        }
        Mood::Running => {
            widget::icon(widget::icon::from_svg_bytes(RUNNING).symbolic(true)).size(32)
        }
        Mood::NeedsYou => named("dialog-warning-symbolic"),
        Mood::Paused => named("media-playback-pause-symbolic"),
    };
    icon.class(theme::Svg::Custom(std::rc::Rc::new(move |t: &Theme| {
        let cosmic = t.cosmic();
        let color = match mood {
            Mood::Running => cosmic.accent_color(),
            Mood::NeedsYou => cosmic.destructive_color(),
            _ => cosmic.background(false).component.on,
        };
        cosmic::iced::widget::svg::Style {
            color: Some(color.into()),
        }
    })))
    .into()
}

fn callout<'a>(app: &'a App, callout: &Callout) -> Element<'a, Message> {
    let sp = theme::spacing();
    let buttons = callout
        .buttons
        .iter()
        .map(|a| Element::from(button::standard(a.words()).on_press(act(a))));
    let text: Element<'a, Message> = if callout.warning {
        row::with_capacity(2)
            .spacing(sp.space_xxs)
            .align_y(Alignment::Center)
            .push(warning_icon())
            .push(widget::text::body(callout.text.clone()).width(Length::Fill))
            .into()
    } else {
        widget::text::body(callout.text.clone()).into()
    };
    let mut block = column::with_capacity(4).spacing(sp.space_xs);
    // Without words, the card holds what belongs to the large line: a button, or the passphrase's field.
    // Two buttons take more width than a narrow window has beside or under the words.
    block = if callout.text.is_empty() {
        block.push_maybe(
            (!callout.buttons.is_empty())
                .then(|| row::with_children(buttons.collect::<Vec<_>>()).spacing(sp.space_xxs)),
        )
    } else if app.narrow() && callout.buttons.len() > 1 {
        let under = column::with_children(buttons.collect::<Vec<_>>()).spacing(sp.space_xxs);
        block.push(text).push(under)
    } else {
        let end = row::with_children(buttons.collect::<Vec<_>>()).spacing(sp.space_xxs);
        block.push(ends(text, end))
    };
    if callout.passphrase {
        block = block.push(
            row::with_capacity(2)
                .spacing(sp.space_xs)
                .align_y(Alignment::Center)
                .push(
                    widget::secure_input(
                        fl!("passphrase"),
                        app.model.backups.passphrase.as_str(),
                        None,
                        true,
                    )
                    .on_input(|s| msg(BackupsMsg::Passphrase(s)))
                    .on_focus(Message::TextFocus(true))
                    .on_unfocus(Message::TextFocus(false))
                    .on_submit(|_| msg(BackupsMsg::SubmitPassphrase))
                    .width(Length::Fixed(280.0)),
                )
                .push(button::suggested(fl!("unlock")).on_press(msg(BackupsMsg::SubmitPassphrase))),
        );
    }
    if app.model.backups.details_open
        && let Some(details) = &callout.details
    {
        block = block.push(widget::text::monotext(details.clone()));
    }
    card(block).padding(sp.space_s).width(Length::Fill).into()
}

/// The bar of a run and the line under it, which keep their height whatever is known.
fn run_bar<'a>(bar: &crate::summary::Bar) -> Element<'a, Message> {
    let sp = theme::spacing();
    let drawn: Element<'a, Message> = match bar.part {
        Some(part) => widget::determinate_linear(part)
            .width(Length::Fill)
            .girth(Length::Fixed(BAR))
            .into(),
        None => working_bar(),
    };
    let percent = bar
        .part
        .map_or_else(|| " ".to_owned(), |p| format!("{}%", (p * 100.0) as u32));
    let top = row::with_capacity(2)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center)
        .push(drawn)
        .push(
            widget::container(widget::text::body(percent))
                .width(Length::Fixed(PERCENT))
                .align_x(Alignment::End),
        );
    column::with_capacity(2)
        .spacing(sp.space_xxxs)
        .padding([sp.space_xxs, 0, 0, 0])
        .push(top)
        .push(widget::text::body(
            bar.line.clone().unwrap_or_else(|| " ".to_owned()),
        ))
        .into()
}

/// `Details` of the run, closed until asked for and then remembered.
fn run_details<'a>(app: &App, rows: &[(String, String)]) -> Element<'a, Message> {
    let sp = theme::spacing();
    let open = app.model.settings.run_details;
    let arrow = if open {
        "go-down-symbolic"
    } else {
        "go-next-symbolic"
    };
    let words = row::with_capacity(2)
        .spacing(sp.space_xxs)
        .align_y(Alignment::Center)
        .push(widget::icon::from_name(arrow).size(16))
        .push(widget::text::body(fl!("details")));
    let toggle = button::custom(tall(words, sp.space_xxxs))
        .class(theme::Button::ListItem(style::row_radius()))
        .name(fl!("details"))
        .padding([sp.space_xxxs, 0])
        .on_press(msg(BackupsMsg::RunDetails));
    let mut all = column::with_capacity(rows.len() + 1)
        .spacing(sp.space_xxxs)
        .push(toggle);
    if open {
        for (name, value) in rows {
            let narrow = app.narrow();
            let name = style::caption(name.clone());
            let value = style::line(value.clone()).width(Length::Fill);
            let line: Element<'a, Message> = if narrow {
                column::with_capacity(2).push(name).push(value).into()
            } else {
                row::with_capacity(2)
                    .spacing(sp.space_xs)
                    .align_y(Alignment::Center)
                    .push(widget::container(name).width(Length::Fixed(NAMES)))
                    .push(value)
                    .into()
            };
            all = all.push(line);
        }
    }
    all.into()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let sp = theme::spacing();
    let overview = app.model.overview();
    let narrow = app.narrow();
    let mut facts = column::with_capacity(4)
        .spacing(sp.space_xxxs)
        .width(Length::Fill)
        .push(widget::text::title3(overview.title.clone()));
    if let Some(bar) = &overview.bar {
        facts = facts.push(run_bar(bar));
    }
    for line in &overview.lines {
        let text = widget::text::body(line.clone());
        facts = match &overview.place {
            Some((place, full)) if place == line => facts.push(told(text, full.clone())),
            _ => facts.push(text),
        };
    }
    let main = overview.main.as_ref().map(|a| {
        let button = if *a == Act::Stop {
            button::standard(a.words())
        } else {
            button::suggested(a.words())
        };
        button.on_press_maybe((!overview.busy).then(|| act(a)))
    });
    let link = overview
        .link
        .as_ref()
        .map(|a| button::standard(a.words()).on_press(act(a)));
    let main: Option<Element<'_, Message>> = match (main, link) {
        (None, None) => None,
        (main, link) => Some(
            row::with_capacity(2)
                .spacing(sp.space_s)
                .align_y(Alignment::Center)
                .push_maybe(main)
                .push_maybe(link)
                .into(),
        ),
    };
    let top = row::with_capacity(3)
        .spacing(sp.space_s)
        .align_y(Alignment::Center)
        .push(mood_icon(overview.mood, app.finished))
        .push(facts);
    let hero: Element<'_, Message> = if narrow {
        column::with_capacity(2)
            .spacing(sp.space_xs)
            .push(top)
            .push_maybe(main)
            .into()
    } else {
        top.push_maybe(main).into()
    };
    let details = (!overview.run.is_empty()).then(|| run_details(app, &overview.run));
    let hero = column::with_capacity(2)
        .spacing(sp.space_xs)
        .push(hero)
        .push_maybe(details);
    let mut content = column::with_capacity(5)
        .spacing(sp.space_s)
        .push(card(hero).padding(sp.space_m).width(Length::Fill));
    for c in &overview.callouts {
        content = content.push(callout(app, c));
    }
    // The box of the last step of setting up: it stands out until the key is saved.
    if overview.key_unsaved {
        content = content.push(key_box(
            &app.hand,
            narrow,
            false,
            app.model.backups.copied,
            msg(BackupsMsg::CopyKey),
            msg(BackupsMsg::SaveKey),
            msg(BackupsMsg::KeyIsSaved),
        ));
    }
    let schedule = overview.schedule.as_ref().map(|often| {
        value_row(
            fl!("schedule"),
            Some(often.clone()),
            Message::OpenSettings { keeping: false },
        )
    });
    let others = overview.others.iter().map(|(program, words)| {
        value_row(
            fl!("other-backups"),
            Some(words.clone()),
            msg(BackupsMsg::ShowOther(Some(*program))),
        )
    });
    for row in schedule.into_iter().chain(others) {
        content = content.push(settings::section().add(row));
    }

    let mut rows = settings::section();
    let mut any = false;
    if overview.unread > 0 {
        any = true;
        let text = words::unread(overview.unread, overview.unread_folders);
        rows = rows.add(arrow_row(text, msg(BackupsMsg::ShowUnread)));
        if app.model.backups.unread_open {
            let mut names = column::with_capacity(20).spacing(sp.space_xxxs);
            for name in app.model.backups.unread.iter().take(100) {
                names = names.push(style::line(name.clone()));
            }
            rows = rows.add(widget::container(widget::scrollable(names)).max_height(200.0));
        }
    }
    if let Some(tested) = &overview.tested {
        any = true;
        rows = rows.add(widget::text::body(tested.clone()));
    }
    if any {
        content = content.push(rows);
    }
    page(content, 800.0)
}
