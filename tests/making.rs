//! What the window does about making backups: both ways in, held, every state of the Overview, Undo and the keep
//! preview. No widgets, no borg and no desktop: messages in, effects out.

use std::path::PathBuf;

use backups_core::{
    AppDirs, ArchiveId, ArchiveInfo, BackupPath, LiveRoot, Location, Secret, Series, SeriesId, Time,
};
use backups_import::{Install, Program, Rival, Rule, Source};
use backups_plan::{
    Disk, Good, Held, Keep, Maker, Place, Problem, Schedule, Set, SetId, State, Status, Step,
    Trouble, removal,
};
use cosmic_ext_canopus::engine::Engine;
use cosmic_ext_canopus::model::*;
use cosmic_ext_canopus::settings::Settings;
use cosmic_ext_canopus::summary::Mood;
use cosmic_ext_canopus::words::Problem as Shown;

/// March 10, 2027, 15:00 UTC.
const NOW: Time = Time(1_804_690_800_000_000_000);

fn ago(hours: i64) -> Time {
    Time::from_secs(NOW.secs() - hours * 3600)
}

fn set() -> Set {
    let place = Place {
        location: Location::new("/made/up/Backups-tern"),
        disk: None,
        on: None,
    };
    let mut set = Set::new(
        place,
        vec!["/home/ada".into(), "/srv/music".into()],
        "machine".into(),
        "tern".into(),
    );
    set.id = SetId("abcd1234".into());
    set.key_saved = true;
    set
}

fn vorta() -> Source {
    Source {
        program: Program::Vorta,
        install: Install::Package,
        path: "/made/up/settings.db".into(),
    }
}

fn model(set: Option<Set>) -> Model {
    Model::new(Settings::default(), BackupPath::from("home/ada"), NOW).with_set(set, false)
}

fn status() -> Status {
    Status {
        tick: ago(0),
        next: Some(Time::from_secs(NOW.secs() + 3600)),
        last_good: Some(Good {
            time: ago(1),
            archive: ArchiveId([1; 32]),
            files: 100,
            unread: 0,
            unread_folders: 0,
            took: None,
            size: Some((1_200_000_000_000, 264_000_000)),
        }),
        ..Status::default()
    }
}

/// A model that makes backups, with this status.
fn showing(status: Status) -> Model {
    let mut model = model(Some(set()));
    model.start();
    feed(&mut model, status, false);
    model
}

fn feed(model: &mut Model, status: Status, theirs_on: bool) {
    model.update(Msg::Backups(BackupsMsg::Status {
        status: Box::new(status),
        theirs_on: Some(theirs_on),
        theirs_last: None,
        theirs_every: None,
        free: None,
        unread: Vec::new(),
    }));
}

/// What a look finds while Vorta makes the backups and made one two hours ago.
fn polled(model: &mut Model, theirs_on: bool) {
    model.update(Msg::Backups(BackupsMsg::Status {
        status: Box::default(),
        theirs_on: Some(theirs_on),
        theirs_last: Some(ago(2)),
        theirs_every: None,
        free: None,
        unread: Vec::new(),
    }));
}

fn backups(model: &mut Model, msg: BackupsMsg) -> Vec<Effect> {
    model.update(Msg::Backups(msg))
}

fn saved(effects: &[Effect]) -> Option<&Set> {
    effects.iter().find_map(|e| match e {
        Effect::Backups(Work::Save(set) | Work::Answer(set)) => Some(&**set),
        _ => None,
    })
}

fn toast(effects: &[Effect]) -> Option<(&str, bool)> {
    effects.iter().find_map(|e| match e {
        Effect::Toast(Some(notice)) => Some((notice.text.as_str(), notice.undo)),
        _ => None,
    })
}

fn texts(model: &Model) -> Vec<(String, Vec<Act>)> {
    model
        .overview()
        .callouts
        .into_iter()
        .map(|c| (c.text, c.buttons))
        .collect()
}

#[test]
fn a_new_disk_goes_to_the_second_page_and_starting_to_the_overview() {
    let mut model = model(None);
    model.host = "tern".into();
    model.start();
    let disk = DiskFound {
        uuid: "1111-2222".into(),
        label: "Field Disk".into(),
        mount: "/media/ada/Field Disk".into(),
        root: "/".into(),
        free: 1_800_000_000_000,
    };
    model.update(Msg::Setup(SetupMsg::Disks(vec![disk])));
    let effects = model.update(Msg::Setup(SetupMsg::Disk(0)));
    let Some(Effect::Backups(Work::Probe { candidate, .. })) = effects.first() else {
        panic!("{effects:?}");
    };
    let place = &candidate.place;
    assert_eq!(place.location.url, "/media/ada/Field Disk/Backups-tern");
    assert_eq!(
        place.disk,
        Some(Disk {
            uuid: "1111-2222".into(),
            label: "Field Disk".into(),
            folder: "/Backups-tern".into(),
        })
    );
    let effects = model.update(Msg::Setup(SetupMsg::Probed {
        candidate: Box::new(candidate.clone()),
        result: Ok(false),
    }));
    assert!(
        matches!(
            effects.first(),
            Some(Effect::Backups(Work::Prepare {
                new_place: true,
                from: None,
                ..
            }))
        ),
        "{effects:?}"
    );
    let mut new = set();
    new.key_saved = false;
    model.update(Msg::New(NewMsg::Prepared {
        set: Box::new(new),
        key: Some(Secret::new("k3y")),
        same_disk: false,
        panel: true,
        vorta: None,
        stays: Vec::new(),
        ask: false,
        found: None,
    }));
    assert_eq!(model.screen, Screen::New);
    // A key that is not saved is asked about, not insisted on.
    assert!(model.update(Msg::New(NewMsg::Start)).is_empty());
    assert!(model.new.as_ref().is_some_and(|n| n.ask_key));
    let effects = model.update(Msg::New(NewMsg::StartAnyway));
    assert!(
        matches!(
            effects.first(),
            Some(Effect::Backups(Work::Start {
                key: Some(_),
                panel: true,
                ..
            }))
        ),
        "{effects:?}"
    );
    assert!(model.update(Msg::New(NewMsg::Start)).is_empty());
    let effects = model.update(Msg::New(NewMsg::Started(Ok(()))));
    assert_eq!(model.screen, Screen::Overview);
    assert!(effects.iter().any(|e| matches!(e, Effect::Save(_))));
    assert!(model.overview().key_unsaved);
}

/// Picks a folder that holds backups; returns what is done to open them.
fn pick_backups(model: &mut Model) -> Vec<Effect> {
    let effects = model.update(Msg::Setup(SetupMsg::PlaceChosen {
        folder: "/mnt/shelf".into(),
        same_disk: false,
    }));
    let (candidate, _) = probe(&effects);
    model.update(Msg::Setup(SetupMsg::Probed {
        candidate: Box::new(candidate),
        result: Ok(true),
    }))
}

/// Answers the newest request for the backups' list with `hosts`, the first of them shown.
fn listed(model: &mut Model, effects: &[Effect], hosts: &[&str]) -> Vec<Effect> {
    let ticket = effects.iter().rev().find_map(|e| match e {
        Effect::Library { ticket, .. } => Some(*ticket),
        _ => None,
    });
    let series: Vec<Series> = hosts
        .iter()
        .enumerate()
        .map(|(n, host)| Series {
            id: SeriesId(n as i64),
            label: host.to_string(),
            host: host.to_string(),
            archives: 3,
            newest: ago(5),
        })
        .collect();
    let asked = model.settings.series.clone();
    let current = hosts.iter().position(|h| asked.as_deref() == Some(*h));
    model.update(Msg::Library {
        ticket: ticket.expect("the list was asked for"),
        result: Ok(Some(Library {
            current: SeriesId(current.unwrap_or(0) as i64),
            series,
            archives: Vec::new(),
        })),
    })
}

#[test]
fn a_place_with_backups_is_opened_and_gone_on_with_as_this_computers_never_written_over() {
    let mut model = model(None);
    model.host = "tern".into();
    model.start();
    let effects = pick_backups(&mut model);
    assert!(
        matches!(&effects[..], [Effect::Connect { location, .. }] if location.url == "/mnt/shelf/Backups-tern"),
        "{effects:?}"
    );
    // A wrong key, a damaged place or one in use: nothing to go on with.
    model.update(Msg::Connected {
        result: Err(Shown::new("Incorrect".into(), String::new())),
    });
    assert!(model.update(Msg::Setup(SetupMsg::Continue)).is_empty());
    model.update(Msg::Setup(SetupMsg::Passphrase("right".into())));
    let effects = model.update(Msg::Setup(SetupMsg::Open));
    assert!(matches!(
        &effects[..],
        [Effect::Connect {
            auth: Auth::Typed(_),
            ..
        }]
    ));
    let effects = model.update(Msg::Connected { result: Ok(()) });
    assert_eq!(model.screen, Screen::Setup);
    let effects = listed(&mut model, &effects, &["wren", "tern"]);
    listed(&mut model, &effects, &["wren", "tern"]);
    // Not before the list is whole.
    assert!(model.update(Msg::Setup(SetupMsg::Continue)).is_empty());
    let effects = model.update(Msg::Updated(Err(None)));
    listed(&mut model, &effects, &["wren", "tern"]);
    let effects = model.update(Msg::Setup(SetupMsg::Continue));
    let Some(Effect::Backups(Work::Prepare {
        new_place: false,
        from: None,
        continues: Some((host, _)),
        ..
    })) = effects.first()
    else {
        panic!("{effects:?}");
    };
    assert_eq!(host, "tern");

    // The backups' own folder picked again is those backups, not a free place inside them.
    let temp = tempfile::tempdir().unwrap();
    let own = temp.path().join("Backups-tern");
    std::fs::create_dir_all(own.join("data")).unwrap();
    std::fs::write(own.join("config"), "[repository]\n").unwrap();
    let dirs = AppDirs::below(temp.path());
    let mut engine = Engine::new(dirs, LiveRoot::new(temp.path()), temp.path().into(), None);
    engine.env = vec![("XDG_RUNTIME_DIR".into(), temp.path().into())];
    let picked = model.update(Msg::Setup(SetupMsg::PlaceChosen {
        folder: own.clone(),
        same_disk: false,
    }));
    let mut found = Vec::new();
    for effect in picked {
        engine.run(effect, &mut |msg| found.push(msg));
    }
    assert!(
        matches!(&found[..], [Msg::Setup(SetupMsg::Probed { candidate, result: Ok(true) })]
            if candidate.place.location.local_path() == Some(own.as_path())),
        "{found:?}"
    );

    // Backups that were only looked at, then left, do not take the place of the ones that were open.
    let mut model = showing(status());
    model.settings.location = Some(set().place.location);
    model.settings.vorta = Some("/made/up/settings.db".into());
    model.update(Msg::Setup(SetupMsg::Show));
    pick_backups(&mut model);
    let effects = model.update(Msg::Connected { result: Ok(()) });
    assert!(!effects.iter().any(|e| matches!(e, Effect::Save(_))));
    // A view setting changed while looking is saved with the place that was open.
    let effects = model.update(Msg::ShowHidden(true));
    let saved = effects.iter().find_map(|e| match e {
        Effect::Save(settings) => Some(settings.location.clone()),
        _ => None,
    });
    assert_eq!(saved, Some(Some(set().place.location)), "{effects:?}");
    let effects = model.update(Msg::Setup(SetupMsg::Back));
    assert!(
        matches!(&effects[..], [Effect::Connect { location, .. }] if *location == set().place.location),
        "{effects:?}"
    );
    assert_eq!(model.settings.location, Some(set().place.location));
    assert_eq!(model.settings.vorta, Some("/made/up/settings.db".into()));
}

#[test]
fn where_another_program_backs_up_its_settings_come_over_and_it_is_named() {
    let mut model = model(None);
    model.host = "tern".into();
    model.start();
    let mut theirs = profile(false);
    theirs.location = Some(Location::new("/mnt/shelf/Backups-tern"));
    model.update(Msg::Setup(SetupMsg::Looked {
        found: vec![FoundProfile {
            source: vorta(),
            profile: Some(Box::new(theirs)),
            problem: None,
        }],
    }));
    let effects = pick_backups(&mut model);
    assert!(matches!(
        &effects[..],
        [Effect::Connect {
            auth: Auth::Vorta(_),
            ..
        }]
    ));
    let effects = model.update(Msg::Connected { result: Ok(()) });
    listed(&mut model, &effects, &["tern"]);
    let effects = model.update(Msg::Updated(Err(None)));
    listed(&mut model, &effects, &["tern"]);
    let effects = model.update(Msg::Setup(SetupMsg::Continue));
    assert!(
        matches!(
            effects.first(),
            Some(Effect::Backups(Work::ReadProfile { .. }))
        ),
        "{effects:?}"
    );
    model.update(Msg::New(NewMsg::Prepared {
        set: Box::new(set()),
        key: None,
        same_disk: false,
        panel: true,
        vorta: None,
        stays: Vec::new(),
        ask: false,
        found: None,
    }));
    others(
        &mut model,
        vec![rival(Program::Pika, "/made/up/Backups-tern", "shelf")],
        false,
    );
    assert_eq!(model.writes_there(), Some(Program::Pika));
}

#[test]
fn from_vorta_the_second_page_says_switch_and_hands_vorta_on() {
    let settings = Settings {
        location: Some(Location::new("/made/up/vorta-repo")),
        vorta: Some("/made/up/settings.db".into()),
        ..Settings::default()
    };
    let mut model = Model::new(settings, BackupPath::from("home/ada"), NOW);
    model.start();
    model.screen = Screen::Overview;
    model.backups.theirs_last = Some(ago(2));
    let view = model.overview();
    assert_eq!(view.title, "Vorta currently backs up this computer");
    assert_eq!(view.main, Some(Act::SwitchFromVorta));
    polled(&mut model, false);
    let view = model.overview();
    assert_eq!(view.title, "This computer isn\u{2019}t being backed up");
    assert_eq!(view.mood, Mood::NeedsYou);
    assert_eq!(view.main, Some(Act::MakeHere));
    polled(&mut model, true);
    assert_eq!(
        model.overview().title,
        "Vorta currently backs up this computer"
    );
    let effects = backups(&mut model, BackupsMsg::MadeByUs(true));
    let Some(Effect::Backups(Work::ReadProfile { candidate, source })) = effects.first() else {
        panic!("{effects:?}");
    };
    assert_eq!(candidate.place.location.url, "/made/up/vorta-repo");
    let effects = model.update(Msg::New(NewMsg::Profile {
        source: source.clone(),
        candidate: candidate.clone(),
        profile: None,
    }));
    assert!(
        matches!(
            effects.first(),
            Some(Effect::Backups(Work::Prepare {
                new_place: false,
                ..
            }))
        ),
        "{effects:?}"
    );
    model.update(Msg::New(NewMsg::Prepared {
        set: Box::new(set()),
        key: None,
        same_disk: false,
        panel: true,
        vorta: Some(vorta()),
        stays: vec!["Command before a backup".into()],
        ask: false,
        found: None,
    }));
    let effects = model.update(Msg::New(NewMsg::Start));
    assert!(
        matches!(
            effects.first(),
            Some(Effect::Backups(Work::Start {
                key: None,
                vorta: Some(_),
                ..
            }))
        ),
        "{effects:?}"
    );
}

#[test]
fn while_vortas_schedule_is_on_the_overview_asks_for_manual_only() {
    let mut model = showing(status());
    feed(&mut model, status(), true);
    let view = model.overview();
    assert_eq!(view.main, None);
    assert_eq!(
        texts(&model),
        [(
            "Vorta still backs up too. In Vorta: Schedule, then Manual only".to_owned(),
            vec![Act::OpenVorta]
        )]
    );
    let running = Status {
        state: State::Running {
            step: Step::BackingUp,
            files: 1,
            new_bytes: 1,
            left: None,
            read: 0,
            total: 0,
        },
        ..status()
    };
    feed(&mut model, running, true);
    assert_eq!(model.overview().main, Some(Act::Stop));
    feed(&mut model, status(), false);
    assert_eq!(model.overview().main, Some(Act::BackUpNow));
    assert!(texts(&model).is_empty());
}

#[test]
fn held_is_paused_with_no_next_and_no_run_button() {
    let held = Status {
        state: State::Held(Program::Vorta),
        ..status()
    };
    let view = showing(held.clone()).overview();
    assert_eq!(view.title, "Paused");
    assert_eq!(view.main, None);
    assert_eq!(
        view.lines,
        [
            "Last backup: Today, 9:00 AM",
            "264 MB new · 1.2 TB in all",
            "In /made/up/Backups-tern"
        ]
    );
    let late = Status {
        overdue: true,
        ..held
    };
    assert!(
        showing(late)
            .overview()
            .title
            .starts_with("No backup since ")
    );
}

#[test]
fn a_place_on_a_disk_is_found_again_by_the_runner() {
    let disk = DiskFound {
        uuid: "1234-abcd".into(),
        label: "Field Disk".into(),
        mount: "/media/ada/Field Disk".into(),
        root: "/".into(),
        free: 0,
    };
    let place = cosmic_ext_canopus::model::on_disk(&disk, "tern");
    let line = br"40 23 8:49 / /media/ada/Field\040Disk rw - ext4 /dev/sdd1 rw";
    let mounts = backups_plan::Mounts::parse(line, &|_| Some("1234-abcd".into()));
    assert_eq!(place.find(&mounts), Some(place.location.clone()));
}

#[test]
fn buttons_of_a_trouble_change_the_set() {
    let trouble = |what| Status {
        trouble: Some(Trouble {
            what,
            since: ago(1),
        }),
        ..status()
    };
    let music = PathBuf::from("/srv/music");
    let looks =
        |effects: &[Effect]| matches!(effects.first(), Some(Effect::Backups(Work::Answer(_))));
    let mut model = showing(trouble(Problem::FolderGone(music.clone())));
    let effects = backups(&mut model, BackupsMsg::StopBackingUp(music.clone()));
    assert!(looks(&effects));
    assert_eq!(saved(&effects).unwrap().roots, [PathBuf::from("/home/ada")]);
    assert_eq!(toast(&effects), Some(("music removed", true)));
    model.update(Msg::Restore(RestoreMsg::Undo));
    assert_eq!(model.backups.set.as_ref().unwrap().roots.len(), 2);

    let mut model = showing(trouble(Problem::FarFewer(ArchiveId([7; 32]))));
    let effects = backups(&mut model, BackupsMsg::FewerIsFine(ArchiveId([7; 32])));
    assert_eq!(saved(&effects).unwrap().fewer_ok, Some(ArchiveId([7; 32])));
    assert!(looks(&effects));

    let mut model = showing(status());
    let odd = vec![ArchiveId([8; 32]), ArchiveId([9; 32])];
    let effects = backups(&mut model, BackupsMsg::DoNotCount(odd.clone()));
    assert_eq!(saved(&effects).unwrap().not_counted, odd);
    assert!(looks(&effects));
    assert_eq!(toast(&effects), Some(("Not counted", true)));

    let disk = PathBuf::from("/home/ada/Media");
    let mut model = showing(status());
    let effects = backups(&mut model, BackupsMsg::MayBeAway(disk.clone()));
    assert_eq!(saved(&effects).unwrap().may_be_away, [disk]);
    assert!(looks(&effects));
    assert_eq!(toast(&effects), Some(("Media may be away", true)));

    let empty = || Problem::FolderEmpty {
        folder: "/srv/music".into(),
        last: Some(ago(50)),
    };
    let mut model = showing(trouble(empty()));
    let fine = BackupsMsg::ShouldBeEmpty(music.clone(), Some(ago(50)));
    let effects = backups(&mut model, fine);
    assert_eq!(
        saved(&effects).unwrap().empty_ok,
        [(music.clone(), ago(50))]
    );
    let mut model = showing(trouble(empty()));
    let effects = backups(&mut model, BackupsMsg::StopBackingUp(music));
    assert_eq!(saved(&effects).unwrap().roots, [PathBuf::from("/home/ada")]);

    // Removed backups do not come back: the button only asks.
    let mut model = showing(Status {
        held: vec![Held::Unconfirmed(35)],
        ..status()
    });
    let keep = model.backups.set.as_ref().unwrap().keep;
    let effects = backups(&mut model, BackupsMsg::RemoveOld);
    assert!(saved(&effects).is_none());
    assert_eq!(model.backups.ask.as_ref().map(|a| a.remove), Some(35));
    let effects = backups(&mut model, BackupsMsg::ConfirmKeep(false));
    assert!(effects.is_empty(), "{effects:?}");
    backups(&mut model, BackupsMsg::RemoveOld);
    let effects = backups(&mut model, BackupsMsg::ConfirmKeep(true));
    let set = saved(&effects).unwrap();
    assert_eq!(set.keep_confirmed, Some(keep));
    // A rule that changed now would be held for an hour.
    assert_eq!(set.keep_changed, None);
}

/// Forty backups, one a day, the newest an hour old.
fn forty() -> Vec<ArchiveInfo> {
    (0..40u8)
        .map(|n| ArchiveInfo {
            id: ArchiveId([n; 32]),
            name: format!("Backups-tern-abcd1234-{n}"),
            host: "tern".into(),
            user: "ada".into(),
            time: ago(1 + 24 * i64::from(n)),
            end: None,
        })
        .collect()
}

#[test]
fn the_keep_preview_is_what_the_removal_takes() {
    for keep in [
        Keep::LESS,
        Keep {
            daily: 2,
            weekly: 0,
            monthly: 0,
            hourly: 0,
            ..Keep::STANDARD
        },
    ] {
        let shown = keep_preview(&keep, &forty(), &[], &chrono::Utc);
        let mut set = set();
        set.keep = keep;
        set.keep_confirmed = Some(keep);
        let taken = removal(&set, &forty(), NOW, None, &[], &chrono::Utc).unwrap();
        let dates: Vec<Time> = forty()
            .iter()
            .filter(|a| taken.contains(&a.id))
            .map(|a| a.time)
            .collect();
        assert!(!dates.is_empty());
        assert_eq!(shown.removed, dates);
        assert_eq!(shown.kept + dates.len(), 40);
    }
}

#[test]
fn keeping_less_asks_once_and_cancel_changes_nothing() {
    let mut model = showing(status());
    backups(&mut model, BackupsMsg::Ours(forty()));
    let effects = backups(&mut model, BackupsMsg::Keep(KeepChoice::Less));
    assert!(effects.is_empty(), "{effects:?}");
    let ask = model.backups.ask.clone().expect("asks");
    assert!(ask.remove > 0);
    // The page shows the rule that is asked about, so that its numbers are those of the question.
    let saved_set = model.backups.set.clone().unwrap();
    assert_eq!(model.shown_keep(&saved_set), Keep::LESS);
    let effects = backups(&mut model, BackupsMsg::ConfirmKeep(false));
    assert!(saved(&effects).is_none());
    assert_eq!(model.backups.set.as_ref().unwrap().keep, Keep::STANDARD);
    assert_eq!(model.shown_keep(&saved_set), Keep::STANDARD);

    backups(&mut model, BackupsMsg::Keep(KeepChoice::Less));
    let effects = backups(&mut model, BackupsMsg::ConfirmKeep(true));
    let set = saved(&effects).unwrap();
    assert_eq!(set.keep, Keep::LESS);
    assert_eq!(set.keep_confirmed, Some(Keep::LESS));
    assert_eq!(set.keep_changed, Some(NOW));
}

#[test]
fn a_copied_key_counts_only_once_the_user_says_it_is_saved() {
    let mut unsaved = set();
    unsaved.key_saved = false;
    let mut model = model(Some(unsaved));
    model.start();
    assert!(model.overview().key_unsaved);
    let effects = backups(&mut model, BackupsMsg::Clip(Secret::new("note")));
    assert!(matches!(
        effects.first(),
        Some(Effect::Backups(Work::Copy(_)))
    ));
    assert!(saved(&effects).is_none());
    assert!(model.overview().key_unsaved);
    assert!(model.backups.copied);
    let effects = backups(&mut model, BackupsMsg::KeyIsSaved);
    assert!(saved(&effects).unwrap().key_saved);
    assert!(!model.overview().key_unsaved);
    assert!(!model.backups.copied);
}

#[test]
fn a_key_saved_on_the_backup_disk_counts_and_is_warned_of() {
    let mut unsaved = set();
    unsaved.key_saved = false;
    let mut model = model(Some(unsaved));
    model.start();
    let effects = backups(
        &mut model,
        BackupsMsg::KeyKept {
            on_backup_disk: true,
        },
    );
    assert!(saved(&effects).unwrap().key_saved);
    assert_eq!(
        toast(&effects),
        Some((
            "The key is on the backup disk. Keep a copy somewhere else",
            false
        ))
    );
}

#[test]
fn opening_turns_the_timer_on_again_unless_backups_are_by_hand() {
    let timer = |set: Set| {
        model(Some(set))
            .start()
            .iter()
            .any(|e| matches!(e, Effect::Backups(Work::Timer(true))))
    };
    assert!(timer(set()));
    let mut by_hand = set();
    by_hand.schedule = Schedule::Manual;
    assert!(!timer(by_hand));
}

#[test]
fn taking_over_again_keeps_the_set_as_it_was() {
    let mut handed = set();
    handed.maker = Maker::Other(vorta());
    handed.schedule = Schedule::Manual;
    let mut model = model(Some(handed));
    model.settings.location = Some(Location::new("/made/up/Backups-tern"));
    model.settings.vorta = Some("/made/up/settings.db".into());
    model.start();
    backups(&mut model, BackupsMsg::MadeByUs(true));
    let new = model.new.as_ref().expect("the second page");
    assert_eq!(new.set.id, SetId("abcd1234".into()));
    assert_eq!(new.set.schedule, Schedule::Manual);
    assert_eq!(new.set.maker, Maker::Us);
    assert!(new.vorta.is_some());
}

#[test]
fn settings_that_are_gone_are_said_and_can_be_made_again() {
    let mut gone = model(None);
    gone.backups.status = Status {
        trouble: Some(Trouble {
            what: Problem::Settings,
            since: ago(1),
        }),
        next: None,
        ..status()
    };
    // The window opens on it, also when it knows no backups to show.
    gone.start();
    assert_eq!(gone.screen, Screen::Overview);
    let view = gone.overview();
    assert_eq!(view.title, "The settings are gone");
    assert_eq!(view.mood, cosmic_ext_canopus::summary::Mood::NeedsYou);
    assert_eq!(view.main, Some(Act::MakeHere));
    backups(&mut gone, BackupsMsg::MadeByUs(true));
    assert_eq!(gone.screen, Screen::Setup);

    // Settings that are there and cannot be read are not written over.
    let mut broken = model(None).with_set(None, true);
    broken.start();
    assert_eq!(broken.screen, Screen::Overview);
    let view = broken.overview();
    assert_eq!(view.title, "The settings cannot be read");
    assert_eq!(view.main, None);

    let mut new = model(None);
    new.start();
    assert_eq!(new.screen, Screen::Setup);
}

#[test]
fn another_place_keeps_what_was_chosen_and_changes_only_the_place() {
    let mut old = set();
    old.schedule = Schedule::Daily {
        hour: 18,
        minute: 0,
    };
    old.keep = Keep::EVERYTHING;
    old.metered = true;
    old.skip.rules.push(backups_import::Rule {
        text: "*.iso".into(),
        enabled: true,
    });
    let mut model = model(Some(old.clone()));
    model.start();
    backups(&mut model, BackupsMsg::Panel(Some(false)));
    // What the page is filled with for a new place, before the model has its say.
    let mut new = set();
    new.id = SetId("newnewne".into());
    new.place.location = Location::new("/other/disk/Backups-tern");
    new.roots = vec!["/home/ada".into()];
    new.key_saved = false;
    model.update(Msg::New(NewMsg::Prepared {
        set: Box::new(new),
        key: Some(Secret::new("k3y")),
        same_disk: false,
        panel: true,
        vorta: None,
        stays: Vec::new(),
        ask: false,
        found: None,
    }));
    let page = model.new.as_ref().unwrap();
    assert_eq!(
        page.set.roots,
        [PathBuf::from("/home/ada"), PathBuf::from("/srv/music")]
    );
    assert_eq!(
        page.set.schedule,
        Schedule::Daily {
            hour: 18,
            minute: 0
        }
    );
    assert_eq!(page.set.keep, Keep::EVERYTHING);
    assert!(page.set.metered);
    assert_eq!(page.set.skip.rules.last().unwrap().text, "*.iso");
    assert!(!page.panel);
    // The place, its id and its key are new.
    assert_eq!(page.set.place.location.url, "/other/disk/Backups-tern");
    assert_eq!(page.set.id, SetId("newnewne".into()));
    assert!(!page.set.key_saved);
}

#[test]
fn turning_backups_on_where_backups_are_asks_for_the_recovery_key() {
    let prepared = |ask: bool, found: Option<Secret>| {
        let mut new = set();
        new.made = true;
        new.key_saved = false;
        Msg::New(NewMsg::Prepared {
            set: Box::new(new),
            key: None,
            same_disk: false,
            panel: false,
            vorta: None,
            stays: Vec::new(),
            ask,
            found,
        })
    };
    let typed = |effects: Vec<Effect>| match effects.first() {
        Some(Effect::Backups(Work::Start { typed, set, .. })) => {
            (typed.as_ref().map(|s| s.expose().to_vec()), set.key_saved)
        }
        other => panic!("{other:?}"),
    };
    let mut asked = model(None);
    asked.start();
    asked.update(prepared(true, None));
    assert_eq!(asked.new.as_ref().unwrap().passphrase.as_deref(), Some(""));
    assert!(asked.update(Msg::New(NewMsg::Start)).is_empty());
    asked.update(Msg::New(NewMsg::Passphrase("1111-2222".into())));
    let effects = asked.update(Msg::New(NewMsg::Start));
    assert_eq!(typed(effects), (Some(b"1111-2222".to_vec()), true));
    // The keyring still had it: no field, and the Overview still asks to keep a copy.
    let mut found = model(None);
    found.start();
    found.update(prepared(false, Some(Secret::new("3333-4444"))));
    assert_eq!(found.new.as_ref().unwrap().passphrase, None);
    let effects = found.update(Msg::New(NewMsg::Start));
    assert_eq!(typed(effects), (Some(b"3333-4444".to_vec()), false));
}

#[test]
fn handing_back_says_that_vorta_deletes_our_backups_only_when_it_does() {
    for (remove_old, said) in [(true, true), (false, false)] {
        let mut model = showing(status());
        model.settings.vorta = Some("/made/up/settings.db".into());
        model.update(Msg::New(NewMsg::Profile {
            source: vorta(),
            candidate: Candidate {
                place: set().place,
                same_disk: false,
            },
            profile: Some(Box::new(profile(remove_old))),
        }));
        backups(&mut model, BackupsMsg::LetVorta);
        polled(&mut model, true);
        let callout = (
            "Vorta also deletes old backups made by Canopus. Check how many it keeps.".to_owned(),
            vec![Act::OpenVorta],
        );
        assert_eq!(texts(&model).contains(&callout), said, "{remove_old}");
    }
}

/// A Vorta profile whose names of archives do not tell its own apart from ours.
fn profile(remove_old: bool) -> backups_import::Profile {
    backups_import::Profile {
        name: "Default".into(),
        location: None,
        repository_name: String::new(),
        encrypted: None,
        folders: Vec::new(),
        archive_name: String::new(),
        compression: String::new(),
        schedule: backups_import::Schedule::Off,
        keep: backups_import::Keep {
            remove_old,
            hourly: 0,
            daily: 7,
            weekly: 0,
            monthly: 0,
            yearly: 0,
            within: None,
            prefix: String::new(),
        },
        exclusions: Default::default(),
        not_taken: Vec::new(),
    }
}

#[test]
fn vortas_folders_rules_and_keeping_come_over() {
    let mut theirs = profile(false);
    theirs.folders = vec!["/home/ada".into(), "/srv/video".into()];
    theirs.exclusions.custom = vec![Rule {
        text: "*.iso".into(),
        enabled: true,
    }];
    let mut ours = set();
    take_profile(&mut ours, &theirs);
    assert_eq!(ours.roots, theirs.folders);
    assert_eq!(ours.skip.rules, theirs.exclusions.custom);
    assert_eq!(
        (ours.keep, ours.prefix.as_str()),
        (Keep::EVERYTHING, "Backups")
    );
    // Vorta removes whatever has a name that begins like this.
    theirs.keep.remove_old = true;
    theirs.keep.prefix = "Backups-".into();
    take_profile(&mut ours, &theirs);
    assert_eq!((ours.keep.daily, ours.prefix.as_str()), (7, "_Backups"));
}

fn rival(program: Program, place: &str, to: &str) -> Rival {
    Rival {
        every: None,
        program,
        install: Install::Package,
        places: vec![Location::new(place)],
        to: Some(to.into()),
    }
}

fn others(model: &mut Model, rivals: Vec<Rival>, vorta_stopped: bool) {
    backups(
        model,
        BackupsMsg::Others {
            rivals,
            vorta_stopped,
            disk_tool: false,
        },
    );
}

#[test]
fn a_vorta_that_does_not_run_backs_nothing_up() {
    let mut model = model(None);
    model.settings.vorta = Some("/made/up/settings.db".into());
    model.screen = Screen::Overview;
    polled(&mut model, true);
    others(&mut model, Vec::new(), true);
    let view = model.overview();
    assert_eq!(view.title, "This computer isn\u{2019}t being backed up");
    assert_eq!(view.main, Some(Act::MakeHere));
    assert_eq!(
        texts(&model),
        [(
            "Vorta isn\u{2019}t running".to_owned(),
            vec![Act::OpenVorta]
        )]
    );
    others(&mut model, Vec::new(), false);
    assert_eq!(
        model.overview().title,
        "Vorta currently backs up this computer"
    );
}

#[test]
fn damaged_backups_are_left_behind_for_new_ones_beside_them() {
    let damaged = Status {
        trouble: Some(Trouble {
            what: Problem::Damaged("bad".into()),
            since: ago(1),
        }),
        ..status()
    };
    for (current, next) in [("tern", "tern-2"), ("tern-2", "tern-3")] {
        let mut old = set();
        old.place.location = Location::new(format!("/mnt/shelf/Backups-{current}"));
        let mut model = model(Some(old));
        model.host = "tern".into();
        model.start();
        feed(&mut model, damaged.clone(), false);
        let buttons: Vec<Act> = texts(&model).into_iter().flat_map(|(_, b)| b).collect();
        assert_eq!(buttons, [Act::StartNew, Act::Details]);
        let effects = model.update(Msg::Setup(SetupMsg::PlaceChosen {
            folder: "/mnt/shelf".into(),
            same_disk: false,
        }));
        let Some(Effect::Backups(Work::Probe { candidate, .. })) = effects.first() else {
            panic!("{effects:?}");
        };
        let wanted = format!("/mnt/shelf/Backups-{next}");
        assert_eq!(candidate.place.location.url, wanted);
    }
}

fn probe(effects: &[Effect]) -> (Candidate, backups_core::Cancel) {
    let Some(Effect::Backups(Work::Probe { candidate, cancel })) = effects.first() else {
        panic!("{effects:?}");
    };
    (candidate.clone(), cancel.clone())
}
