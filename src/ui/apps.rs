//! The list of installed apps of a backup.

use cosmic::iced::{Alignment, Length};
use cosmic::widget::{self, button, column, settings};
use cosmic::{Element, theme};

use super::app::{App, Message};
use super::style::muted;
use crate::fl;
use crate::model::{AppsFound, Shown};
use backups_plan::apps::{self, Kind};

/// What the drawer holds.
pub fn view(app: &App) -> Element<'_, Message> {
    let note = |text: String| -> Element<'_, Message> {
        widget::text::body(text)
            .class(theme::Text::Custom(muted))
            .into()
    };
    match app.model.apps.as_ref().map(|a| &a.shown) {
        None | Some(Shown::Reading) => note(fl!("apps-reading")),
        Some(Shown::None) => note(fl!("apps-none")),
        Some(Shown::Failed(problem)) => super::view::problem_block(app, problem),
        Some(Shown::Found(found)) => list(found),
    }
}

/// The apps of a list, those that are not on this computer first.
pub fn list(found: &AppsFound) -> Element<'_, Message> {
    let mut all = column::with_capacity(4).spacing(theme::spacing().space_m);
    let here = |app: &&apps::App| !found.missing.contains(app);
    let groups = [
        (fl!("apps-not-here"), found.missing.iter().collect(), true),
        (
            fl!("apps-here"),
            found.list.apps.iter().filter(here).collect::<Vec<_>>(),
            false,
        ),
    ];
    for (title, mut group, missing) in groups {
        if group.is_empty() {
            continue;
        }
        group.sort_by_key(|a| (a.name.to_lowercase(), a.id.clone()));
        let command = apps::install_command(&found.missing).filter(|_| missing && found.apt);
        let mut section = settings::section();
        for app in group {
            section = section.add(row(app, missing));
        }
        let copy = command.map(|command| {
            button::standard(fl!("apps-copy")).on_press(Message::CopyCommand(command))
        });
        let head = widget::row::with_capacity(2)
            .align_y(Alignment::Center)
            .push(widget::text::heading(title).width(Length::Fill))
            .push_maybe(copy);
        let under = column::with_capacity(2).spacing(theme::spacing().space_xs);
        all = all.push(under.push(head).push(section));
    }
    if found.list.apps.is_empty() {
        all = all.push(widget::text::body(fl!("apps-empty")).class(theme::Text::Custom(muted)));
    }
    all.into()
}

/// One app: its name, where it is from, and for a Flatpak that is missing, the way to the store.
fn row(app: &apps::App, missing: bool) -> Element<'_, Message> {
    let about = match app.kind {
        Kind::Flatpak => app.source.clone(),
        Kind::Package => Some(app.id.clone()),
    };
    let mut words = column::with_capacity(2).push(widget::text::body(app.name.as_str()));
    if let Some(about) = about {
        words = words.push(widget::text::caption(about).class(theme::Text::Custom(muted)));
    }
    let mut row = widget::row::with_capacity(2)
        .align_y(Alignment::Center)
        .spacing(theme::spacing().space_xs)
        .push(words.width(Length::Fill));
    if missing && app.kind == Kind::Flatpak {
        let store = format!("appstream:{}", app.id);
        row = row.push(button::standard(fl!("apps-get")).on_press(Message::Link(store)));
    }
    row.into()
}
