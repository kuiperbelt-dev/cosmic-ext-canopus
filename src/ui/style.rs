//! Looks, all from the theme.

use cosmic::iced::{Border, Length};
use cosmic::widget;
use cosmic::{Element, Theme, theme};

use super::Message;

pub fn muted(t: &Theme) -> cosmic::iced::widget::text::Style {
    let mut color = cosmic::iced::Color::from(t.cosmic().on_bg_color());
    color.a = 0.7;
    cosmic::iced::widget::text::Style {
        color: Some(color),
        ..Default::default()
    }
}

pub fn danger(t: &Theme) -> cosmic::iced::widget::text::Style {
    cosmic::iced::widget::text::Style {
        color: Some(t.cosmic().destructive_text_color().into()),
        ..Default::default()
    }
}

pub fn caption<'a>(text: impl Into<std::borrow::Cow<'a, str>> + 'a) -> Element<'a, Message> {
    widget::text::caption(text)
        .class(theme::Text::Custom(muted))
        .into()
}

/// A second line, in small gray text, that loses its middle when there is no room.
pub fn second_line<'a>(text: impl Into<std::borrow::Cow<'a, str>> + 'a) -> Element<'a, Message> {
    use cosmic::iced::core::text::{Ellipsize, EllipsizeHeightLimit, Wrapping};
    widget::text::caption(text)
        .class(theme::Text::Custom(muted))
        .wrapping(Wrapping::None)
        .ellipsize(Ellipsize::Middle(EllipsizeHeightLimit::Lines(1)))
        .into()
}

/// One line that loses its middle when there is no room.
pub fn line<'a>(text: impl Into<std::borrow::Cow<'a, str>> + 'a) -> widget::Text<'a, Theme> {
    use cosmic::iced::core::text::{Ellipsize, EllipsizeHeightLimit, Wrapping};
    widget::text::body(text)
        .wrapping(Wrapping::None)
        .ellipsize(Ellipsize::Middle(EllipsizeHeightLimit::Lines(1)))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Accent,
    Warning,
    Danger,
}

/// A word or two on a tinted pill.
pub fn badge<'a>(text: String, tone: Tone) -> Element<'a, Message> {
    let sp = theme::spacing();
    widget::container(widget::text::caption(text))
        .padding([sp.space_xxxs / 2, sp.space_xxs])
        .style(move |t: &Theme| {
            let cosmic = t.cosmic();
            let mut back: cosmic::iced::Color = match tone {
                Tone::Accent => cosmic.accent_color(),
                Tone::Warning => cosmic.warning_color(),
                Tone::Danger => cosmic.destructive_color(),
            }
            .into();
            back.a = 0.28;
            widget::container::Style {
                background: Some(back.into()),
                text_color: Some(cosmic.on_bg_color().into()),
                border: Border {
                    radius: cosmic.corner_radii.radius_xl.into(),
                    ..Default::default()
                },
                ..Default::default()
            }
        })
        .into()
}

/// A rounded container the lists sit in.
pub fn card<'a>(content: impl Into<Element<'a, Message>>) -> widget::Container<'a, Message, Theme> {
    widget::container(content).class(theme::Container::Card)
}

/// The corners of a row, which are square where the desktop is.
pub fn row_radius() -> [f32; 4] {
    theme::active().cosmic().corner_radii.radius_s
}

/// A row of a list: highlighted when the keyboard is on it.
pub fn row_button<'a>(
    content: impl Into<Element<'a, Message>>,
    selected: bool,
    name: String,
    on_press: Message,
) -> Element<'a, Message> {
    let sp = theme::spacing();
    widget::button::custom(super::pieces::tall(content, sp.space_xxs))
        .class(theme::Button::ListItem(row_radius()))
        .selected(selected)
        .name(name)
        .padding([sp.space_xxs, sp.space_xs])
        .width(Length::Fill)
        .on_press(on_press)
        .into()
}
