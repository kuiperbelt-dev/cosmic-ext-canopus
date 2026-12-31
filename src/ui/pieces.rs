//! Parts that the backup pages share.

use cosmic::iced::{Alignment, Length};
use cosmic::widget::{self, button, column, row, settings};
use cosmic::{Element, theme};

use backups_plan::{Group, Schedule};

use super::app::{App, ChoiceMenu, Message};
use super::hand::Hand;
use crate::fl;
use crate::words;

/// The height of the bar.
pub const BAR: f32 = 4.0;

/// The warning sign beside words.
pub fn warning_icon<'a>() -> Element<'a, Message> {
    widget::icon::from_name("dialog-warning-symbolic")
        .size(16)
        .icon()
        .class(theme::Svg::Custom(std::rc::Rc::new(|t: &cosmic::Theme| {
            cosmic::iced::widget::svg::Style {
                color: Some(t.cosmic().warning_color().into()),
            }
        })))
        .into()
}

/// `content` in a row that is, with the `pad` its button adds above and below, at least as high as COSMIC's buttons.
pub fn tall<'a>(content: impl Into<Element<'a, Message>>, pad: u16) -> Element<'a, Message> {
    let least = theme::spacing().space_l.saturating_sub(2 * pad);
    row::with_capacity(2)
        .align_y(Alignment::Center)
        .push(content)
        .push(widget::Space::new().height(Length::Fixed(f32::from(least))))
        .into()
}

/// A check box that takes clicks on a place as high as a button and no narrower than 24, also beside its mark.
pub fn check_place<'a>(
    check: impl Into<Element<'a, Message>>,
    on_press: Message,
) -> Element<'a, Message> {
    let height = f32::from(theme::spacing().space_l.max(24));
    let place = widget::container(check)
        .center_x(Length::Fixed(24.0))
        .center_y(Length::Fixed(height));
    widget::mouse_area(place).on_press(on_press).into()
}

/// The height of an entry of a menu or of a dropdown's list.
fn entry_height() -> f32 {
    let sp = theme::spacing();
    // One line of body text is 21 high.
    f32::from(sp.space_l.max(21 + 2 * sp.space_xxxs))
}

/// An entry of a menu or of a dropdown's list.
pub fn menu_entry<'a>(label: String, width: f32) -> button::Button<'a, Message> {
    let sp = theme::spacing();
    button::custom(tall(widget::text::body(label.clone()), sp.space_xxxs))
        .class(theme::Button::MenuItem)
        .name(label)
        .padding([sp.space_xxxs, sp.space_xs])
        .width(Length::Fixed(width))
}

/// A page in the middle of the window, which scrolls when it has to.
pub fn page<'a>(content: impl Into<Element<'a, Message>>, width: f32) -> Element<'a, Message> {
    let sp = theme::spacing();
    widget::scrollable(
        widget::container(widget::container(content).max_width(width))
            .center_x(Length::Fill)
            .padding([sp.space_xxs, sp.space_s, sp.space_s, sp.space_s]),
    )
    .height(Length::Fill)
    .into()
}

/// Where the key's buttons are.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Room {
    Wide,
    Narrow,
    /// The drawer of Settings.
    Drawer,
}

/// The buttons of a new or saved key. A long one stays where it was pressed: "I saved it" comes after the others,
/// under them where the room is narrow, and in the drawer each has its own line.
fn key_buttons<'a>(
    hand: &Hand,
    room: Room,
    confirm: Option<Message>,
    copy: Message,
    save: Message,
) -> Element<'a, Message> {
    let sp = theme::spacing();
    let confirm = confirm.map(|m| button::standard(fl!("key-is-saved")).on_press(m));
    let copy = button::standard(hand.words()).on_press(hand.press(copy));
    let save = button::standard(fl!("save-to-file")).on_press(save);
    let buttons = row::with_capacity(3)
        .spacing(sp.space_xxs)
        .align_y(Alignment::Center);
    if !hand.long() {
        return buttons.push_maybe(confirm).push(copy).push(save).into();
    }
    let lines = column::with_capacity(3).spacing(sp.space_xxs);
    match room {
        Room::Wide => buttons.push(copy).push(save).push_maybe(confirm).into(),
        Room::Narrow => lines
            .push(buttons.push(copy).push(save))
            .push_maybe(confirm)
            .into(),
        Room::Drawer => lines.push(copy).push(save).push_maybe(confirm).into(),
    }
}

/// The row of the recovery key. In a narrow window the buttons go under its name. (A row that wraps by itself is
/// measured shorter than it is drawn, which moves what can be clicked below it.) With `saved`, the key was copied
/// and the row asks whether it is saved.
pub fn key_row<'a>(
    hand: &Hand,
    narrow: bool,
    saved: Option<Message>,
    copy: Message,
    save: Message,
) -> Element<'a, Message> {
    let sp = theme::spacing();
    // The line for the manager stays in the row also where the key was saved before.
    let note = hand
        .told()
        .or_else(|| saved.is_some().then(|| fl!("key-copied-paste")));
    let room = if narrow { Room::Drawer } else { Room::Wide };
    let buttons = key_buttons(hand, room, saved, copy, save);
    if narrow {
        let mut under = column::with_capacity(4)
            .spacing(sp.space_xxxs)
            .push(widget::text::body(fl!("recovery-key")));
        if let Some(note) = note {
            under = under.push(widget::text::caption(note));
        }
        return under
            .push_maybe(hand.place())
            .push(buttons)
            .width(Length::Fill)
            .into();
    }
    let mut item = settings::item::builder(fl!("recovery-key"));
    if let Some(note) = note {
        item = item.description(note);
    }
    item.control(buttons).into()
}

/// The box of a new recovery key. It stands out until the key is saved, and is quiet with a check mark after. With
/// `copied` the key is on the clipboard only, and the box asks the user to say that it is saved, with `confirm`.
pub fn key_box<'a>(
    hand: &Hand,
    narrow: bool,
    saved: bool,
    copied: bool,
    copy: Message,
    save: Message,
    confirm: Message,
) -> Element<'a, Message> {
    let sp = theme::spacing();
    let icon = |name: &'static str| {
        widget::icon::from_name(name)
            .size(24)
            .icon()
            .class(theme::Svg::Custom(std::rc::Rc::new(
                move |t: &cosmic::Theme| cosmic::iced::widget::svg::Style {
                    color: Some(match saved {
                        true => t.cosmic().success_color().into(),
                        false => t.cosmic().warning_color().into(),
                    }),
                },
            )))
    };
    if saved {
        let row = row::with_capacity(2)
            .spacing(sp.space_xs)
            .align_y(Alignment::Center)
            .push(icon("object-select-symbolic"))
            .push(widget::text::body(fl!("key-saved")).width(Length::Fill));
        return super::style::card(row)
            .padding(sp.space_s)
            .width(Length::Fill)
            .into();
    }
    let under = if copied {
        hand.told().unwrap_or_else(|| fl!("key-copied-paste"))
    } else {
        fl!("key-needed")
    };
    let words = column::with_capacity(3)
        .width(Length::Fill)
        .push(widget::text::body(fl!("save-key")))
        .push(widget::text::caption(under))
        // Its room is there before, so that the buttons stay where they were pressed.
        .push_maybe(hand.long().then(|| match hand.place().filter(|_| copied) {
            Some(place) => place,
            None => widget::Space::new().height(Length::Fixed(17.0)).into(),
        }));
    let top = row::with_capacity(3)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center)
        .push(icon("dialog-password-symbolic"))
        .push(words);
    let room = if narrow { Room::Narrow } else { Room::Wide };
    let buttons = key_buttons(hand, room, copied.then_some(confirm), copy, save);
    let content: Element<'a, Message> = if narrow || copied || hand.long() {
        column::with_capacity(2)
            .spacing(sp.space_xs)
            .push(top)
            .push(buttons)
            .width(Length::Fill)
            .into()
    } else {
        top.push(buttons).into()
    };
    widget::container(content)
        .padding(sp.space_s)
        .width(Length::Fill)
        .style(|t: &cosmic::Theme| {
            let cosmic = t.cosmic();
            widget::container::Style {
                background: Some(cosmic::iced::Color::from(cosmic.primary(false).base).into()),
                border: cosmic::iced::Border {
                    color: cosmic.warning_color().into(),
                    width: 1.5,
                    radius: cosmic.corner_radii.radius_s.into(),
                },
                ..Default::default()
            }
        })
        .into()
}

/// A row of words and what goes at their end.
pub fn ends<'a>(
    words: impl Into<Element<'a, Message>>,
    end: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    row::with_capacity(2)
        .spacing(theme::spacing().space_xs)
        .align_y(Alignment::Center)
        .push(widget::container(words).width(Length::Fill))
        .push(end)
        .into()
}

pub fn group_name(group: Group) -> String {
    match group {
        Group::Caches => fl!("skip-caches"),
        Group::BrowserCaches => fl!("skip-browser"),
        Group::Trash => fl!("skip-trash"),
        Group::BuildFolders => fl!("skip-build"),
        Group::Downloads => fl!("skip-downloads"),
    }
}

/// The five groups with their switches, and their sizes once measured.
pub fn groups<'a>(
    on: impl Fn(Group) -> bool,
    size: impl Fn(Group) -> Option<u64>,
    toggle: impl Fn(Group, bool) -> Message + 'static + Copy,
) -> settings::Section<'a, Message> {
    let mut section = settings::section();
    for group in Group::ALL {
        let mut item = settings::item::builder(group_name(group));
        if let Some(size) = size(group) {
            item = item.description(words::size(size));
        }
        section = section
            .add(item.control(widget::toggler(on(group)).on_toggle(move |on| toggle(group, on))));
    }
    section
}

fn hour_words(hour: u8) -> String {
    backups_plan::clock::written(hour.into(), 0)
}

/// The schedule as rows: how often, and for a day or a week when.
pub fn schedule_rows<'a>(
    section: settings::Section<'a, Message>,
    schedule: Schedule,
    set: impl Fn(Schedule) -> Message + Send + Sync + 'static + Copy,
) -> settings::Section<'a, Message> {
    let often = vec![
        fl!("every-hour"),
        fl!("every-day"),
        fl!("every-week"),
        fl!("by-hand"),
    ];
    let (selected, hour, minute, weekday) = match schedule {
        Schedule::Hourly => (0, 12, 0, 0),
        Schedule::Daily { hour, minute } => (1, hour, minute, 0),
        Schedule::Weekly {
            weekday,
            hour,
            minute,
        } => (2, hour, minute, weekday),
        Schedule::Manual => (3, 12, 0, 0),
    };
    let mut section = section.add(settings::item::builder(fl!("back-up")).control(
        widget::dropdown(often, Some(selected), move |n| {
            set(match n {
                0 => Schedule::Hourly,
                1 => Schedule::Daily { hour, minute },
                2 => Schedule::Weekly {
                    weekday,
                    hour,
                    minute,
                },
                _ => Schedule::Manual,
            })
        }),
    ));
    if selected == 2 {
        let days: Vec<String> = [
            fl!("monday"),
            fl!("tuesday"),
            fl!("wednesday"),
            fl!("thursday"),
            fl!("friday"),
            fl!("saturday"),
            fl!("sunday"),
        ]
        .into();
        section = section.add(
            settings::item::builder(fl!("day")).control(widget::dropdown(
                days,
                Some(usize::from(weekday)),
                move |n| {
                    set(Schedule::Weekly {
                        weekday: n as u8,
                        hour,
                        minute,
                    })
                },
            )),
        );
    }
    if selected == 1 || selected == 2 {
        let hours: Vec<String> = (0..24).map(hour_words).collect();
        section = section.add(
            settings::item::builder(fl!("time")).control(widget::dropdown(
                hours,
                Some(usize::from(hour)),
                move |n| {
                    let hour = n as u8;
                    set(if selected == 1 {
                        Schedule::Daily { hour, minute: 0 }
                    } else {
                        Schedule::Weekly {
                            weekday,
                            hour,
                            minute: 0,
                        }
                    })
                },
            )),
        );
    }
    section
}

/// The way back from a page, or from what is open in it.
pub fn back_button<'a>(on_press: Message) -> Element<'a, Message> {
    button::icon(widget::icon::from_name("go-previous-symbolic"))
        .name(fl!("back"))
        .tooltip(fl!("back-tip"))
        .on_press(on_press)
        .into()
}

/// A page's title, with the way back on its line when there is one.
pub fn title<'a>(words: String, back: Option<Message>) -> Element<'a, Message> {
    row::with_capacity(2)
        .spacing(theme::spacing().space_xs)
        .align_y(Alignment::Center)
        .push_maybe(back.map(back_button))
        .push(widget::text::title2(words).width(Length::Fill))
        .into()
}

/// The sign that work goes on of which no part is known.
pub fn working_bar<'a>() -> Element<'a, Message> {
    widget::indeterminate_linear()
        .width(Length::Fill)
        .girth(Length::Fixed(BAR))
        .into()
}

/// What is shown with the sign under it while `on`. The room stays when it is done, so that nothing moves.
pub fn working<'a>(content: impl Into<Element<'a, Message>>, on: bool) -> Element<'a, Message> {
    let bar = if on {
        working_bar()
    } else {
        widget::Space::new().height(Length::Fixed(BAR)).into()
    };
    column::with_capacity(2)
        .spacing(theme::spacing().space_xxxs)
        .width(Length::Fill)
        .push(content)
        .push(bar)
        .into()
}

/// Plain words with the whole of it, such as an address, in a tooltip.
pub fn told<'a>(content: impl Into<Element<'a, Message>>, full: String) -> Element<'a, Message> {
    widget::tooltip(
        content,
        widget::text::body(full),
        widget::tooltip::Position::Bottom,
    )
    .into()
}

pub fn heading<'a>(
    title: String,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    column::with_capacity(2)
        .spacing(theme::spacing().space_xxs)
        .push(widget::text::heading(title))
        .push(content)
        .into()
}

/// The name a folder to back up goes by: the home folder, or the folder's own name.
pub fn root_name(root: &std::path::Path) -> String {
    if std::env::var_os("HOME").is_some_and(|home| root == std::path::Path::new(&home)) {
        fl!("home-folder")
    } else {
        crate::model::folder_name(root)
    }
}

/// A row that leads to more: its words in line with the other rows, and the arrow of the first page.
pub fn arrow_row<'a>(words: String, on_press: Message) -> Element<'a, Message> {
    value_row(words, None, on_press)
}

/// The same with what is set now before the arrow.
pub fn value_row<'a>(
    words: String,
    value: Option<String>,
    on_press: Message,
) -> Element<'a, Message> {
    let name = match &value {
        Some(value) => format!("{words}, {value}"),
        None => words.clone(),
    };
    let content = row::with_capacity(3)
        .spacing(theme::spacing().space_xs)
        .align_y(Alignment::Center)
        .push(widget::text::body(words).width(Length::Fill))
        .push_maybe(value.map(widget::text::body))
        .push(widget::icon::from_name("go-next-symbolic").size(16));
    widget::button::custom(tall(content, 0))
        // The list's own look: the transparent one draws no words.
        .class(theme::Button::ListItem(super::style::row_radius()))
        .name(name)
        .padding(0)
        .width(Length::Fill)
        .on_press(on_press)
        .into()
}

/// A button that shows one of a few choices; its list is the window's to open and close, so that Esc closes the list
/// and not what is under it.
pub fn dropdown<'a>(
    app: &App,
    which: ChoiceMenu,
    shown: String,
    name: &str,
    width: f32,
    items: Vec<(String, Message)>,
) -> Element<'a, Message> {
    let sp = theme::spacing();
    let button = button::standard(shown.clone())
        .trailing_icon(widget::icon::from_name("pan-down-symbolic"))
        .description(format!("{shown}: {name}"))
        .width(Length::Fixed(width))
        .on_press(Message::ChoiceMenu(Some(which)));
    let mut popover = widget::popover(button)
        .position(widget::popover::Position::Bottom)
        .on_close(Message::ChoiceMenu(None));
    if app.choice_menu == Some(which) {
        let long = items.len() > 8;
        let mut list = column::with_capacity(items.len()).spacing(sp.space_xxxs);
        for (label, message) in items {
            list = list.push(menu_entry(label, width).on_press(message));
        }
        let list: Element<'a, Message> = if long {
            // Eight entries are in view.
            let height = 8.0 * entry_height() + 7.0 * f32::from(sp.space_xxxs);
            widget::scrollable(list)
                .height(Length::Fixed(height))
                .into()
        } else {
            list.into()
        };
        popover = popover.popup(
            widget::container(list)
                .padding(sp.space_xxs)
                .class(theme::Container::Dropdown),
        );
    }
    popover.into()
}

/// One of a row of choices, of which the current one is highlighted.
pub fn segment<'a>(label: String, selected: bool, on_press: Message) -> Element<'a, Message> {
    let sp = theme::spacing();
    button::custom(tall(widget::text::body(label.clone()), sp.space_xxs))
        .class(theme::Button::ListItem(super::style::row_radius()))
        .selected(selected)
        .name(label)
        .padding([sp.space_xxs, sp.space_s])
        .on_press(on_press)
        .into()
}
