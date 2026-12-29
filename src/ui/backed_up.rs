//! The Folders page: the folders, what is excluded, and the user's own rules for that.

use cosmic::iced::{Alignment, Length};
use cosmic::widget::{self, button, column, row, settings};
use cosmic::{Element, theme};

use super::app::{App, Message};
use super::pieces::{groups, heading, main_height, page, root_name, working};
use crate::fl;
use crate::model::*;
use crate::words;

fn msg(msg: BackupsMsg) -> Message {
    Message::Model(Msg::Backups(msg))
}

fn remove<'a>(name: String, message: Message) -> Element<'a, Message> {
    button::icon(widget::icon::from_name("edit-delete-symbolic").size(16))
        .name(fl!("remove-named", name = name))
        .on_press(message)
        .into()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let sp = theme::spacing();
    let Some(set) = &app.model.backups.set else {
        let (title, act) = app.model.made_elsewhere();
        return page(
            column::with_capacity(2)
                .spacing(sp.space_s)
                .align_x(Alignment::Center)
                .push(widget::text::body(title))
                .push(
                    button::suggested(act.words())
                        .height(main_height())
                        .on_press(msg(BackupsMsg::MadeByUs(true))),
                )
                .width(Length::Fill),
            600.0,
        );
    };
    let sizes = app.model.backups.sizes.as_ref();

    let mut folders = settings::section();
    for (n, root) in set.roots.iter().enumerate() {
        let name = root_name(root);
        let mut about = root.display().to_string();
        if let Some(missing) = app.model.missing(root) {
            about = format!("{missing} · {about}");
        } else if let Some(size) = words::root_size(sizes, root) {
            about = format!("{size} · {about}");
        }
        let words = column::with_capacity(2)
            .width(Length::Fill)
            .push(widget::text::body(name.clone()))
            .push(widget::text::caption(about));
        let row = row::with_capacity(2)
            .spacing(sp.space_xs)
            .align_y(Alignment::Center)
            .push(words)
            .push(remove(name, msg(BackupsMsg::RemoveRoot(n))));
        folders = folders.add(row);
    }
    folders =
        folders.add(button::standard(fl!("add-folder")).on_press(msg(BackupsMsg::ChooseRoot)));

    let mut rules = settings::section();
    for (n, rule) in set.skip.rules.iter().enumerate() {
        rules = rules.add(
            settings::item::builder(rule.text.clone()).control(
                row::with_capacity(2)
                    .spacing(sp.space_xs)
                    .align_y(Alignment::Center)
                    .push(
                        widget::toggler(rule.enabled)
                            .on_toggle(move |on| msg(BackupsMsg::RuleOn(n, on))),
                    )
                    .push(remove(rule.text.clone(), msg(BackupsMsg::RemoveRule(n)))),
            ),
        );
    }
    rules = rules.add(button::standard(fl!("add-more")).on_press(msg(BackupsMsg::AddRule)));

    let skipped = groups(
        |g| set.skip.on(g),
        |g| sizes.and_then(|s| s.group(g)),
        |g, on| msg(BackupsMsg::Group(g, on)),
    );

    page(
        settings::view_column(vec![
            heading(
                fl!("folders"),
                working(folders, sizes.is_none_or(|s| !s.done)),
            ),
            heading(fl!("skipped"), skipped),
            heading(fl!("own-rules"), rules),
        ]),
        800.0,
    )
}
