//! What can be done with one backup: the "…" button of the heading, and a right click in the list of backups.

use cosmic::widget::{self, button, column};
use cosmic::{Element, theme};

use backups_core::ArchiveId;

use super::app::{App, Message};
use super::pieces::menu_entry;
use crate::fl;
use crate::model::*;

/// Which of these menus is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum More {
    Heading,
    /// The one at a backup in the list.
    Row(ArchiveId),
}

/// What can be done with one backup.
fn entries<'a>(app: &App, archive: ArchiveId) -> Element<'a, Message> {
    let sp = theme::spacing();
    let entry = |label: String, msg: Option<Msg>| {
        menu_entry(label, 220.0).on_press_maybe(msg.map(|msg| Message::MorePick(Box::new(msg))))
    };
    let compare = Msg::Compare(CompareMsg::Open(archive));
    let stays = app.model.stays(archive);
    // While it only waits, the user may still think again.
    let delete: Element<'a, Message> = if app.model.deleting(archive) == Some(true) {
        let keep = Msg::Backups(BackupsMsg::DeleteNot(archive));
        entry(fl!("delete-not"), Some(keep)).into()
    } else {
        let ask = Msg::Backups(BackupsMsg::DeleteAsk(archive));
        let delete = entry(fl!("delete-backup"), stays.is_none().then_some(ask));
        match stays {
            None => delete.into(),
            Some(why) => {
                let why = match why {
                    Stays::Newest => fl!("stays-newest"),
                    Stays::NotOurs => fl!("stays-not-ours"),
                    Stays::Theirs => fl!("stays-theirs"),
                    Stays::Damaged => fl!("stays-damaged"),
                    Stays::Asked => fl!("stays-asked"),
                };
                let at = widget::tooltip::Position::Bottom;
                widget::tooltip(delete, widget::text::body(why), at).into()
            }
        }
    };
    let list = column::with_capacity(2)
        .push(entry(fl!("menu-what-changed"), Some(compare)).id(app.main_id.clone()))
        .push(delete);
    let list = widget::container(list)
        .padding(sp.space_xxs)
        .class(theme::Container::Dropdown);
    // A press on the menu that no entry takes must not close it.
    widget::mouse_area(list).on_press(Message::Nothing).into()
}

/// `anchor` with the menu `which` for `archive` under it, while that is open.
pub fn menu<'a>(
    app: &App,
    which: More,
    archive: ArchiveId,
    anchor: Element<'a, Message>,
) -> Element<'a, Message> {
    let mut popover = widget::popover(anchor)
        .position(widget::popover::Position::Bottom)
        .on_close(Message::More(None));
    if app.more == Some(which) {
        popover = popover.popup(entries(app, archive));
    }
    popover.into()
}

/// The "…" button for the backup on screen.
pub fn heading_button<'a>(app: &App) -> Element<'a, Message> {
    let archive = app.model.browse.archive;
    let button: Element<'a, Message> = button::icon(widget::icon::from_name("view-more-symbolic"))
        .class(theme::Button::Standard)
        .name(fl!("more"))
        .tooltip(fl!("more"))
        .on_press_maybe(archive.map(|_| Message::More(Some(More::Heading))))
        .into();
    match archive {
        Some(archive) => menu(app, More::Heading, archive, button),
        None => button,
    }
}

/// A row of the list of backups, which a right click picks and opens the menu of.
pub fn row<'a>(app: &App, archive: ArchiveId, row: Element<'a, Message>) -> Element<'a, Message> {
    let area = widget::mouse_area(row).on_right_press(Message::More(Some(More::Row(archive))));
    menu(app, More::Row(archive), archive, area.into())
}
