//! Every key the window handles. The handler looks keys up here, and the shortcuts view lists the same table.

use cosmic::iced::core::keyboard::{Key, Modifiers, key::Named};
use cosmic::widget::menu::KeyBind;
use cosmic::widget::menu::key_bind::Modifier::{self, Alt, Ctrl};

use crate::fl;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Command {
    OtherBackups,
    BringFiles,
    Close,
    Quit,
    Find,
    SelectAll,
    Hidden,
    History3d,
    Settings,
    Shortcuts,
    About,
    Up,
    Down,
    Open,
    Parent,
    Check,
    Preview,
    Versions,
    Earlier,
    Later,
    Restore,
    Undo,
    ReadAgain,
    ShowInFiles,
    InstalledApps,
    DeleteBackup,
    WhatChanged,
}

impl Command {
    pub fn words(self) -> String {
        match self {
            Command::OtherBackups => fl!("menu-other"),
            Command::BringFiles => fl!("menu-bring"),
            Command::Close => fl!("menu-close"),
            Command::Quit => fl!("menu-quit"),
            Command::Find => fl!("menu-find"),
            Command::SelectAll => fl!("menu-select-all"),
            Command::Hidden => fl!("menu-hidden"),
            Command::History3d => fl!("menu-history-3d"),
            Command::Settings => fl!("menu-settings"),
            Command::InstalledApps => fl!("menu-apps"),
            Command::DeleteBackup => fl!("delete-backup"),
            Command::WhatChanged => fl!("menu-what-changed"),
            Command::Shortcuts => fl!("menu-shortcuts"),
            Command::About => fl!("menu-about", name = crate::APP_NAME),
            Command::Up => fl!("key-up"),
            Command::Down => fl!("key-down"),
            Command::Open => fl!("key-open"),
            Command::Parent => fl!("key-parent"),
            Command::Check => fl!("key-check"),
            Command::Preview => fl!("preview"),
            Command::Versions => fl!("versions"),
            Command::Earlier => fl!("key-earlier"),
            Command::Later => fl!("key-later"),
            Command::Restore => fl!("restore-more"),
            Command::Undo => fl!("key-undo"),
            Command::ReadAgain => fl!("menu-read-again"),
            Command::ShowInFiles => fl!("menu-in-files"),
        }
    }
}

fn chord(modifiers: &[Modifier], key: Key) -> KeyBind {
    KeyBind {
        modifiers: modifiers.to_vec(),
        key,
    }
}

/// A binding as the shortcuts view writes it.
pub fn shown(bind: &KeyBind) -> String {
    // Keys as they are printed on them: a sign for an arrow, "Space" once for the space bar.
    let text = bind
        .to_string()
        .replace("ArrowUp", "↑")
        .replace("ArrowDown", "↓")
        .replace("ArrowLeft", "←")
        .replace("ArrowRight", "→")
        .replace(" + ", "+");
    match &bind.key {
        Key::Character(c) if c.as_str() == " " => {
            format!("{}Space", text.trim_end().trim_end_matches("Space"))
        }
        _ => text,
    }
}

/// The boxes of the shortcuts view, with what is in each, in the order of the menus.
pub fn groups() -> [(String, Vec<Command>); 4] {
    use Command::*;
    [
        (
            fl!("menu-file"),
            vec![OtherBackups, ReadAgain, Restore, ShowInFiles, Close, Quit],
        ),
        (fl!("menu-edit"), vec![Undo, SelectAll, Find]),
        (fl!("menu-view"), vec![Hidden, Settings, Shortcuts]),
        (
            fl!("shortcuts-browse"),
            vec![
                Up, Down, Open, Parent, Check, Preview, Versions, Earlier, Later,
            ],
        ),
    ]
}

/// In the order the shortcuts view lists them.
pub fn table() -> Vec<(Command, KeyBind)> {
    use Command::*;
    let ch = |c: &str| Key::Character(c.into());
    let named = Key::Named;
    vec![
        (Find, chord(&[Ctrl], ch("f"))),
        (Up, chord(&[], named(Named::ArrowUp))),
        (Down, chord(&[], named(Named::ArrowDown))),
        (Open, chord(&[], named(Named::Enter))),
        (Parent, chord(&[], named(Named::Backspace))),
        (Parent, chord(&[Alt], named(Named::ArrowUp))),
        (Check, chord(&[Ctrl], ch(" "))),
        (Check, chord(&[], named(Named::Insert))),
        (SelectAll, chord(&[Ctrl], ch("a"))),
        (Preview, chord(&[], ch(" "))),
        (Versions, chord(&[Ctrl], ch("i"))),
        (Earlier, chord(&[Alt], named(Named::ArrowLeft))),
        (Later, chord(&[Alt], named(Named::ArrowRight))),
        (ShowInFiles, chord(&[Ctrl], ch("e"))),
        (Restore, chord(&[Ctrl], ch("r"))),
        (Undo, chord(&[Ctrl], ch("z"))),
        (ReadAgain, chord(&[], named(Named::F5))),
        (Hidden, chord(&[Ctrl], ch("h"))),
        (OtherBackups, chord(&[Ctrl], ch("o"))),
        (Settings, chord(&[Ctrl], ch(","))),
        (Shortcuts, chord(&[Ctrl], ch("?"))),
        (Close, chord(&[Ctrl], ch("w"))),
        (Quit, chord(&[Ctrl], ch("q"))),
    ]
}

pub fn command(key: &Key, modifiers: Modifiers) -> Option<Command> {
    // "?" is Shift and "/" on many keyboards, and Ctrl+/ means the same.
    if let Key::Character(c) = key
        && matches!(c.as_str(), "?" | "/")
        && modifiers.control()
        && !modifiers.alt()
        && !modifiers.logo()
    {
        return Some(Command::Shortcuts);
    }
    table()
        .into_iter()
        .find(|(_, bind)| {
            // Exact: Shift or Super held makes it another key.
            modifiers.control() == bind.modifiers.contains(&Ctrl)
                && modifiers.alt() == bind.modifiers.contains(&Alt)
                && !modifiers.shift()
                && !modifiers.logo()
                && match (&bind.key, key) {
                    (Key::Character(a), Key::Character(b)) => a.eq_ignore_ascii_case(b),
                    (a, b) => a == b,
                }
        })
        .map(|(command, _)| command)
}
