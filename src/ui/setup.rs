//! The first run.

use cosmic::iced::{Alignment, Length};
use cosmic::widget::{self, button, column, row, settings};
use cosmic::{Element, theme};

use backups_import::Install;

use super::app::{App, Message};
use super::pieces::{ends, main_height, title, told, working};
use super::style::{caption, card, danger, muted, row_button};
use crate::fl;
use crate::model::*;
use crate::words;

fn msg(msg: SetupMsg) -> Message {
    Message::Model(Msg::Setup(msg))
}

/// What is wrong with the passphrase, to be said under its field.
fn passphrase_error(app: &App) -> Option<String> {
    let setup = &app.model.setup;
    let problem = setup.problem.as_ref()?;
    // Before a key was tried, the page of the backups that were found asks without calling it a mistake.
    let untried = matches!(setup.part, Part::Found { .. }) && setup.passphrase.is_empty();
    (problem.ask_passphrase && !untried).then(|| {
        if problem.text.is_empty() {
            problem.title.clone()
        } else {
            format!("{}. {}", problem.title, problem.text)
        }
    })
}

/// The passphrase with its name over it and, under it, what was wrong with it.
fn passphrase_field<'a>(
    app: &'a App,
    placeholder: String,
    submit: SetupMsg,
) -> Element<'a, Message> {
    let error = passphrase_error(app);
    let mut field =
        widget::secure_input(placeholder, app.model.setup.passphrase.as_str(), None, true)
            .label(fl!("passphrase"))
            .id(app.passphrase_id.clone());
    if let Some(error) = &error {
        field = field.error(error.clone());
    }
    let field = field
        .on_input(|s| msg(SetupMsg::Passphrase(s)))
        .on_focus(Message::TextFocus(true))
        .on_unfocus(Message::TextFocus(false))
        .on_submit(move |_| msg(submit.clone()))
        .width(Length::Fill);
    column::with_capacity(2)
        .spacing(theme::spacing().space_xxxs)
        .push(field)
        .push_maybe(error.map(|e| widget::text::caption(e).class(theme::Text::Custom(danger))))
        .into()
}

/// A new server's key to compare, or the way in to one that refuses.
fn server_help<'a>(app: &'a App, help: &'a words::ServerHelp) -> Element<'a, Message> {
    let sp = theme::spacing();
    let block = column::with_capacity(3).spacing(sp.space_xs);
    match &help.new_key {
        Some(key) => block
            .push(widget::text::heading(fl!("your-server")))
            .push(widget::text::monotext(key.fingerprint.clone()))
            .push(button::standard(fl!("connect")).on_press(msg(SetupMsg::Trust))),
        None => {
            let setup = &app.model.setup;
            let tried = setup.there.as_ref().or(setup.probed.as_ref());
            // A place with a key of the app's own is offered that one alone: another key to copy does not help.
            let own = tried.is_some_and(|c| c.place.location.ssh_key.is_some());
            block
                .push(widget::text::heading(fl!("server-refuses")))
                .push(button::standard(fl!("enter-password")).on_press(msg(SetupMsg::AskPassword)))
                .push_maybe((!own).then(|| {
                    button::link(fl!("copy-public-key")).on_press(msg(SetupMsg::CopyPublicKey))
                }))
        }
    }
    .into()
}

fn status<'a>(app: &'a App) -> Option<Element<'a, Message>> {
    let setup = &app.model.setup;
    if setup.connecting.is_some() {
        return Some(working(
            row::with_capacity(2)
                .spacing(8)
                .align_y(Alignment::Center)
                .push(
                    widget::text::body(match app.model.status.waiting {
                        Some(why) => words::waiting(why),
                        None => fl!("connecting"),
                    })
                    .width(Length::Fill),
                )
                .push(button::standard(fl!("cancel")).on_press(msg(SetupMsg::Cancel))),
            true,
        ));
    }
    setup
        .problem
        .as_ref()
        .filter(|p| !p.ask_passphrase)
        .map(|p| {
            let block = match &p.server {
                Some(help) => server_help(app, help),
                None => super::view::problem_block(app, p),
            };
            card(block)
                .padding(theme::spacing().space_s)
                .width(Length::Fill)
                .into()
        })
}

/// A choice of page one; one click goes on.
fn choice<'a>(title: String, about: Option<String>, on_press: Message) -> Element<'a, Message> {
    let sp = theme::spacing();
    let mut words = column::with_capacity(2)
        .width(Length::Fill)
        .push(widget::text::body(title.clone()));
    if let Some(about) = about {
        words = words.push(caption(about));
    }
    let content = row::with_capacity(2)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center)
        .push(words)
        .push(widget::icon::from_name("go-next-symbolic").size(16));
    row_button(content, false, title, on_press)
}

/// The fields that open backups by their address.
fn existing<'a>(app: &'a App, go: String) -> Element<'a, Message> {
    let sp = theme::spacing();
    let setup = &app.model.setup;
    let address = row::with_capacity(2)
        .spacing(sp.space_xs)
        .align_y(Alignment::End)
        .push(
            widget::text_input(fl!("address-placeholder"), setup.address.as_str())
                .label(fl!("location"))
                .id(app.address_id.clone())
                .on_input(|s| msg(SetupMsg::Address(s)))
                .on_focus(Message::TextFocus(true))
                .on_unfocus(Message::TextFocus(false))
                .on_submit(|_| msg(SetupMsg::Open))
                .width(Length::Fill),
        )
        .push(button::standard(fl!("choose-folder")).on_press(msg(SetupMsg::ChooseFolder)));
    let secret = passphrase_field(app, String::new(), SetupMsg::Open);
    column::with_capacity(3)
        .spacing(sp.space_xs)
        .push(address)
        .push(secret)
        .push(
            button::suggested(go)
                .height(main_height())
                .on_press_maybe(setup.connecting.is_none().then_some(msg(SetupMsg::Open))),
        )
        .into()
}

/// A server picked in Files, or typed.
fn server<'a>(app: &'a App) -> Element<'a, Message> {
    let sp = theme::spacing();
    let setup = &app.model.setup;
    let (address, folder) = &setup.server;
    let busy = setup.probing.is_some() || setup.mending;
    let typed = !address.is_empty() || !folder.is_empty();
    let field = |label: String, hint: String, value: &'a str, on: fn(String) -> SetupMsg| {
        widget::text_input(hint, value)
            .label(label)
            .on_input(move |s| msg(on(s)))
            .on_focus(Message::TextFocus(true))
            .on_unfocus(Message::TextFocus(false))
            .on_submit(|_| msg(SetupMsg::ServerConnect))
            .width(Length::Fill)
    };
    // One main button: the picker until something is typed.
    let main = |label: String, main: bool, press: SetupMsg| {
        let button = match main {
            true => button::suggested(label),
            false => button::standard(label),
        };
        button
            .height(main_height())
            .on_press_maybe((!busy).then(|| msg(press)))
    };
    let files = row::with_capacity(2)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center)
        .push(main(
            fl!("choose-in-files"),
            !typed,
            SetupMsg::ChooseNetwork,
        ))
        .push(button::link(fl!("open-files")).on_press(msg(SetupMsg::OpenFiles)));
    let mut page = column::with_capacity(8)
        .spacing(sp.space_xs)
        .push(widget::text::body(fl!("connect-in-files")))
        .push(files);
    if setup.mending {
        page = page.push(working(caption(fl!("looking")), true));
    }
    page.push(widget::text::heading(fl!("or-address")))
        .push(
            field(
                fl!("server-address"),
                fl!("server-address-hint"),
                address,
                SetupMsg::ServerAddress,
            )
            .id(app.server_id.clone()),
        )
        .push(field(
            fl!("server-folder"),
            String::new(),
            folder,
            SetupMsg::ServerFolder,
        ))
        .push(main(fl!("connect"), typed, SetupMsg::ServerConnect))
        .into()
}

fn start<'a>(app: &'a App) -> Element<'a, Message> {
    let sp = theme::spacing();
    let setup = &app.model.setup;
    let mut list = settings::section();
    if setup.disks.is_empty() {
        // Gray, as high as a disk's row and replaced by it when one appears.
        let words = widget::text::body(fl!("plug-in-disk")).class(theme::Text::Custom(muted));
        list = list.add(widget::container(words).padding([sp.space_xxs, sp.space_xs]));
    }
    for (n, disk) in setup.disks.iter().enumerate() {
        let title = fl!(
            "disk-free",
            name = disk.label.clone(),
            size = words::size(disk.free)
        );
        list = list.add(choice(title, None, msg(SetupMsg::Disk(n))));
    }
    list = list.add(choice(fl!("server-more"), None, msg(SetupMsg::Server)));
    list = list.add(choice(fl!("folder-more"), None, msg(SetupMsg::PlaceFolder)));
    let found = setup.found.iter().enumerate();
    for (n, profile) in found.filter(|_| !setup.bring) {
        let program = profile.source.program.name();
        let title = if profile.source.install == Install::Flatpak {
            format!("{program} (Flatpak)")
        } else {
            program.to_string()
        };
        match &profile.profile {
            Some(p) => {
                let place = p
                    .location
                    .as_ref()
                    .map_or_else(|| fl!("no-repository"), |l| words::place(l, None));
                let about = fl!("profile-about", name = p.name.clone(), place = place);
                let row = choice(
                    fl!("import-from", program = title),
                    Some(about),
                    msg(SetupMsg::Choose(n)),
                );
                list = match &p.location {
                    Some(l) => list.add(told(row, l.url.clone())),
                    None => list.add(row),
                };
            }
            None => {
                list = list.add(
                    settings::item::builder(title)
                        .description(profile.problem.clone().unwrap_or_default())
                        .control(widget::Space::new()),
                );
            }
        }
    }
    // The other main choice: a new computer gets the files of the one before.
    let bring = (!setup.bring).then(|| {
        settings::section().add(choice(
            fl!("bring-choice"),
            None,
            Message::Model(Msg::Bring(BringMsg::Start)),
        ))
    });
    // Apart from the places: these are about backups that are there already.
    let older = settings::section().add(choice(
        fl!("use-earlier"),
        None,
        msg(SetupMsg::ContinueEarlier),
    ));

    let (heading, words) = if setup.bring {
        (fl!("bring-title"), fl!("bring-where"))
    } else {
        (fl!("setup-title"), fl!("setup-choose"))
    };
    let mut page = column::with_capacity(7)
        .spacing(sp.space_s)
        .push(title(
            heading,
            (setup.can_leave || setup.bring).then(|| msg(SetupMsg::Back)),
        ))
        .push(widget::text::body(words))
        .push(list)
        .push_maybe(bring)
        .push(older);
    if setup.looking {
        page = page.push(working(caption(fl!("looking")), true));
    }
    answers(app, page).into()
}

/// What is said about a place that was picked: the look at it, the backups there, what went wrong.
fn answers<'a>(
    app: &'a App,
    mut page: widget::Column<'a, Message, cosmic::Theme>,
) -> widget::Column<'a, Message, cosmic::Theme> {
    let setup = &app.model.setup;
    if setup.probing.is_some() {
        let cancel = button::standard(fl!("cancel")).on_press(msg(SetupMsg::Cancel));
        page = page.push(working(
            ends(widget::text::body(fl!("connecting")), cancel),
            true,
        ));
    }
    page.push_maybe(status(app))
}

/// A page reached from the list: its title with the way back, then what it is for.
fn sub_page<'a>(words: String) -> widget::Column<'a, Message, cosmic::Theme> {
    column::with_capacity(5)
        .spacing(theme::spacing().space_s)
        .push(title(words, Some(msg(SetupMsg::Back))))
}

/// An import on its way. The passphrase is asked for only when the saved one did not do.
fn chosen<'a>(app: &'a App, found: &'a FoundProfile) -> Element<'a, Message> {
    let setup = &app.model.setup;
    let program = found.source.program.name();
    let place = found.profile.as_ref().and_then(|p| p.location.as_ref());
    let mut page = sub_page(fl!("import-from", program = program))
        .push_maybe(place.map(|l| told(widget::text::body(words::place(l, None)), l.url.clone())))
        .push_maybe(status(app));
    if setup.connecting.is_none() {
        let field = passphrase_field(app, String::new(), SetupMsg::Import);
        page = page.push(field).push(ends(
            widget::Space::new(),
            button::suggested(fl!("import-now"))
                .height(main_height())
                .on_press(msg(SetupMsg::Import)),
        ));
    }
    page.into()
}

/// What the backups at the place are: of one computer as rows, of several as a choice.
fn facts<'a>(app: &'a App, library: &'a Library) -> Element<'a, Message> {
    let moment = |time| app.model.moment(time);
    let mut section = settings::section();
    if let [one] = library.series.as_slice() {
        let row = |name: String, value: String| {
            settings::item::builder(name).control(widget::text::body(value))
        };
        section = section
            .add(row(fl!("computer"), one.host.clone()))
            .add(row(fl!("backup-count"), words::count(one.archives as u64)))
            .add(row(fl!("last-one"), moment(one.newest)));
    } else {
        let twice = |host: &str| library.series.iter().filter(|s| s.host == host).count() > 1;
        let other = app.model.setup.source();
        for one in listed_order(&library.series, &app.model.host) {
            // What made them only where the computer's name does not tell them apart.
            let computer = one.host.clone();
            let name = match (twice(&one.host), made_by_app(&one.label), &other) {
                (false, ..) => computer,
                (true, true, _) => fl!("series-this-app", computer = computer),
                (true, false, Some(source)) => {
                    let program = source.program.name();
                    fl!("series-by", computer = computer, program = program)
                }
                (true, false, None) => fl!("series-other", computer = computer),
            };
            section = section.add(
                settings::item::builder(name)
                    .description(fl!(
                        "computer-backups",
                        count = one.archives,
                        last = moment(one.newest)
                    ))
                    .control(widget::radio(
                        widget::Space::new(),
                        one.id,
                        Some(library.current),
                        |id| msg(SetupMsg::Computer(id)),
                    )),
            );
        }
    }
    section.into()
}

/// Backups found at a picked place: what they are, and what to do with them.
fn found<'a>(app: &'a App) -> Element<'a, Message> {
    let sp = theme::spacing();
    let setup = &app.model.setup;
    let mut page = sub_page(if setup.bring {
        fl!("bring-title")
    } else {
        fl!("found-title")
    });
    if let Some(there) = &setup.there {
        let place = &there.place;
        let words = words::place(&place.location, place.disk.as_ref());
        page = page.push(told(widget::text::body(words), place.location.url.clone()));
    }
    // The field stays while the key is tried, so that nothing moves and it keeps the keyboard.
    if setup.asks_key() {
        page = page
            .push(widget::text::body(fl!("locked")))
            .push(passphrase_field(app, String::new(), SetupMsg::Open));
    }
    // The place beside these is looked at before new backups are started there.
    page = answers(app, page);
    let reading = app.model.reading.running.is_some();
    let ready = setup.connected && !reading;
    if setup.connected {
        if let Some(library) = &app.model.library {
            page = page.push(facts(app, library));
        }
        if reading {
            page = page.push(working(caption(fl!("looking-backups")), true));
        }
        if let Some(problem) = &app.model.reading.problem {
            page = page.push(super::view::problem_block(app, problem));
        }
    }
    if ready && app.model.keeps_older() {
        page = page.push(caption(fl!("older-kept")));
    }
    let mut elsewhere: Vec<Element<'a, Message>> = vec![
        button::link(fl!("choose-another-place"))
            .on_press(msg(SetupMsg::Show))
            .into(),
    ];
    if setup.beside.is_some() && !setup.bring {
        let new = button::link(fl!("new-instead")).on_press(msg(SetupMsg::NewBeside));
        elsewhere.push(new.into());
    }
    let mut buttons: Vec<Element<'a, Message>> = Vec::new();
    if setup.connected {
        buttons.push(
            button::standard(fl!("just-look"))
                .on_press_maybe(ready.then(|| msg(SetupMsg::Look)))
                .into(),
        );
        buttons.push(
            button::suggested(fl!("continue-these"))
                .height(main_height())
                .on_press_maybe(ready.then(|| msg(SetupMsg::Continue)))
                .into(),
        );
    } else if setup.connecting.is_none() && setup.asks_key() {
        buttons.push(
            button::suggested(fl!("continue-button"))
                .height(main_height())
                .on_press(msg(SetupMsg::Open))
                .into(),
        );
    }
    if app.narrow() {
        let mut under = column::with_capacity(3)
            .spacing(sp.space_xxs)
            .align_x(Alignment::Center)
            .width(Length::Fill);
        for button in buttons.into_iter().rev() {
            under = under.push(button);
        }
        for link in elsewhere.into_iter().rev() {
            under = under.push(link);
        }
        page.push(under).into()
    } else {
        let mut line = row::with_capacity(5)
            .spacing(sp.space_xs)
            .align_y(Alignment::Center);
        for link in elsewhere {
            line = line.push(link);
        }
        line = line.push(widget::Space::new().width(Length::Fill));
        for button in buttons {
            line = line.push(button);
        }
        page.push(line).into()
    }
}

pub fn page(app: &App) -> Element<'_, Message> {
    let sp = theme::spacing();
    let setup = &app.model.setup;
    let page = match setup.chosen.and_then(|n| setup.found.get(n)) {
        Some(found) => chosen(app, found),
        None => match setup.part {
            Part::Places => start(app),
            Part::Server => answers(app, sub_page(fl!("server-title")).push(server(app))).into(),
            Part::Continue => sub_page(fl!("use-earlier-title"))
                .push(existing(app, fl!("continue-button")))
                .push_maybe(status(app))
                .into(),
            Part::Found { .. } => found(app),
        },
    };
    widget::scrollable(
        widget::container(widget::container(page).max_width(760.0))
            .center_x(Length::Fill)
            .padding(sp.space_s),
    )
    .height(Length::Fill)
    .into()
}

/// The password step, or the question before network folders are repaired.
pub fn dialog(app: &App) -> Element<'_, Message> {
    let Some(ask) = &app.model.password else {
        let question = words::network_folders_ask();
        return widget::dialog()
            .title(question.title)
            .body(question.text)
            .primary_action(button::suggested(fl!("repair")).on_press(msg(SetupMsg::Repair(true))))
            .secondary_action(
                button::standard(fl!("cancel"))
                    .id(app.main_id.clone())
                    .on_press(msg(SetupMsg::Repair(false))),
            )
            .into();
    };
    let server = ask.location.server().map(|(host, _)| host.to_owned());
    let server = server.unwrap_or_else(|| ask.location.url.clone());
    let words = match ask.unlocked {
        true => words::only_unlocked(&server),
        false => words::set_up_server(&server),
    };
    let running = ask.running.is_some();
    let mut field = widget::secure_input(
        "",
        ask.text.as_str(),
        Some(msg(SetupMsg::ShowPassword)),
        !ask.shown,
    )
    .label(fl!("password"))
    .id(app.password_id.clone())
    .on_focus(Message::TextFocus(true))
    .on_unfocus(Message::TextFocus(false))
    .width(Length::Fill);
    if !running {
        field = field
            .on_input(|s| msg(SetupMsg::Password(s)))
            .on_submit(|_| msg(SetupMsg::SignIn));
    }
    // What went wrong, or that it is under way, in one place that is always there.
    let under: Element<'_, Message> = match &ask.problem {
        Some(problem) => {
            let said = match problem.text.is_empty() {
                true => problem.title.clone(),
                false => format!("{}. {}", problem.title, problem.text),
            };
            widget::text::caption(said)
                .class(theme::Text::Custom(danger))
                .into()
        }
        None if running => working(caption(fl!("setting-up")), true),
        None => widget::Space::new().into(),
    };
    let ready = !running && !ask.text.is_empty();
    widget::dialog()
        .title(words.title)
        .body(words.text)
        .control(
            column::with_capacity(2)
                .spacing(theme::spacing().space_xxs)
                .push(field)
                .push(widget::container(under).height(Length::Fixed(48.0))),
        )
        .primary_action(
            button::suggested(fl!("set-up")).on_press_maybe(ready.then(|| msg(SetupMsg::SignIn))),
        )
        .secondary_action(
            button::standard(match ask.unlocked && !running {
                true => fl!("not-now"),
                false => fl!("cancel"),
            })
            .on_press(msg(SetupMsg::PasswordClose)),
        )
        .into()
}
