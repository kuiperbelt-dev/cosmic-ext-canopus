//! The window's state against the real core and the made-up fixture, without any widgets.

#![allow(clippy::disallowed_methods)]

#[path = "../crates/backups-import/tests/common/mod.rs"]
mod vorta_db;

use std::collections::VecDeque;
use std::fs;
use std::process::Command;

use backups_core::{AppDirs, BackupPath, Difference, LifeChange, LiveRoot, Location, Secret, Time};
use backups_fixture::{ARCHIVES, Fixture, HOME, PASSPHRASE};
use backups_import::Homes;
use backups_plan::{Place, Set};
use backups_restore::{Choice, Done};
use cosmic_ext_canopus::engine::Engine;
use cosmic_ext_canopus::model::*;
use cosmic_ext_canopus::settings::Settings;

/// March 10, 2027, 15:00 UTC.
const NOW: Time = Time(1_804_690_800_000_000_000);

struct Window {
    dir: tempfile::TempDir,
    fixture: Fixture,
    engine: Engine,
    model: Model,
    /// What the window was told to say, `None` for taking it down.
    said: Vec<Option<Notice>>,
}

impl Window {
    fn new() -> Window {
        let dir = tempfile::tempdir().unwrap();
        let fixture = Fixture::copy(&dir.path().join("fix"));
        let borg_home = fixture.dir.join("home");
        let mut engine = Engine::new(
            AppDirs::below(&dir.path().join("app")),
            LiveRoot::new(fixture.live()),
            dir.path().join("share"),
            Some(Homes {
                home: dir.path().join("user"),
                data: dir.path().join("share"),
                config: dir.path().join("config"),
                root: dir.path().join("root"),
                scratch: dir.path().join("scratch"),
            }),
        );
        engine.env = vec![
            ("HOME".into(), borg_home.clone().into()),
            ("BORG_BASE_DIR".into(), borg_home.join("borg").into()),
        ];
        let model = Model::new(Settings::default(), BackupPath::from(HOME), NOW);
        Window {
            dir,
            fixture,
            engine,
            model,
            said: Vec::new(),
        }
    }

    /// What is on screen at the bottom of the window.
    fn toast(&self) -> Option<(&str, bool)> {
        let notice = self.said.last()?.as_ref()?;
        Some((&notice.text, notice.undo))
    }

    /// Runs the work and everything that follows from its answers, one piece at a time.
    fn work(&mut self, effects: Vec<Effect>) {
        let mut todo: VecDeque<Effect> = effects.into();
        while let Some(effect) = todo.pop_front() {
            if let Effect::Toast(notice) = &effect {
                self.said.push(notice.clone());
            }
            let mut answers = Vec::new();
            self.engine.run(effect, &mut |msg| answers.push(msg));
            for msg in answers {
                todo.extend(self.model.update(msg));
            }
        }
    }

    fn send(&mut self, msg: Msg) {
        let effects = self.model.update(msg);
        self.work(effects);
    }

    fn open(&mut self, passphrase: &str) {
        let effects = self.model.start();
        self.work(effects);
        let repo = self.fixture.repo().display().to_string();
        self.send(Msg::Setup(SetupMsg::Address(repo)));
        self.send(Msg::Setup(SetupMsg::Passphrase(passphrase.into())));
        self.send(Msg::Setup(SetupMsg::Open));
        // The page that tells of the backups found there.
        self.send(Msg::Setup(SetupMsg::Look));
    }

    fn opened() -> Window {
        let mut w = Window::new();
        w.open(PASSPHRASE);
        assert_eq!(
            w.model.screen,
            Screen::Browse,
            "{:?}",
            w.model.reading.problem
        );
        w.send(Msg::Page(Page::Past));
        w
    }

    /// Opens the fixture's backups as those of an old computer.
    fn old_backups(&mut self) {
        self.send(Msg::Bring(BringMsg::Start));
        let repo = self.fixture.repo().display().to_string();
        self.send(Msg::Setup(SetupMsg::Address(repo)));
        self.send(Msg::Setup(SetupMsg::Passphrase(PASSPHRASE.into())));
        self.send(Msg::Setup(SetupMsg::Open));
    }

    fn folder(&mut self, below_home: &str) {
        let path = BackupPath::from(HOME).join(below_home);
        self.send(Msg::Browse(BrowseMsg::Folder(path)));
    }

    fn names(&self) -> Vec<String> {
        self.model.browse.rows.iter().map(Row::name).collect()
    }

    fn row(&self, name: &str) -> usize {
        self.names()
            .iter()
            .position(|n| n == name)
            .unwrap_or_else(|| panic!("no {name}"))
    }

    fn difference(&self, name: &str) -> Difference {
        self.model.browse.rows[self.row(name)].difference
    }

    /// Which backup of the story is on screen, 0 the oldest.
    fn at(&self) -> usize {
        let id = self.model.browse.archive.unwrap();
        let name = &self
            .model
            .library
            .as_ref()
            .unwrap()
            .archive(id)
            .unwrap()
            .name;
        ARCHIVES.iter().position(|(n, _)| n == name).unwrap()
    }

    fn live(&self, below_home: &str) -> std::path::PathBuf {
        self.fixture.live().join(HOME).join(below_home)
    }

    fn read(&self, below_home: &str) -> String {
        fs::read_to_string(self.live(below_home)).unwrap()
    }

    /// What the last restore that changed something did.
    fn report(&self) -> &backups_restore::Report {
        match &self
            .model
            .undoable
            .as_ref()
            .expect("nothing restored")
            .stage
        {
            Stage::Done(report) => report,
            other => panic!("not done: {other:?}"),
        }
    }
}

#[test]
fn opening_by_hand_shows_the_home_folder_now_and_remembers_no_passphrase() {
    let w = Window::opened();
    assert_eq!(w.model.library.as_ref().unwrap().archives.len(), 12);
    assert_eq!(w.at(), 11);
    assert_eq!(
        w.names(),
        [
            "Documents",
            "Links",
            "Mail",
            "Music",
            "Notes",
            "Pictures",
            "Projects",
            "Videos",
            "empty file"
        ]
    );
    // Only something far below Documents differs.
    assert_eq!(w.difference("Documents"), Difference::ChangedSince);
    assert_eq!(w.difference("Music"), Difference::Same);
    assert!(w.model.reading.running.is_none());
    assert_eq!(w.model.reading.problem, None);
    let saved = fs::read_to_string(w.dir.path().join("app/data/window.json")).unwrap();
    assert!(saved.contains("repo"), "{saved}");
    assert!(!saved.contains(PASSPHRASE));
}

#[test]
fn a_wrong_passphrase_or_an_empty_place_stays_on_the_first_screen() {
    let mut w = Window::new();
    w.open("not it");
    assert_eq!(w.model.screen, Screen::Setup);
    let problem = w.model.setup.problem.clone().unwrap();
    assert_eq!(problem.title, "Wrong recovery key or password");
    assert!(w.model.settings.location.is_none());

    let empty = w.dir.path().join("nothing");
    fs::create_dir(&empty).unwrap();
    w.send(Msg::Setup(SetupMsg::ContinueEarlier));
    w.send(Msg::Setup(SetupMsg::Address(empty.display().to_string())));
    w.send(Msg::Setup(SetupMsg::Open));
    let title = w.model.setup.problem.clone().unwrap().title;
    assert_eq!(title, "These backups can’t be opened here");
    assert!(!w.dir.path().join("app/data/window.json").exists());
}

/// It would replace the right one, which may be saved nowhere else.
#[test]
fn a_wrong_recovery_key_is_never_saved() {
    // With no saved passwords to reach, a key that gets as far as them is told as that instead.
    const NOWHERE: &str = "unix:path=/nowhere";
    if std::env::var("DBUS_SESSION_BUS_ADDRESS").as_deref() != Ok(NOWHERE) {
        let out = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "a_wrong_recovery_key_is_never_saved"])
            .env("DBUS_SESSION_BUS_ADDRESS", NOWHERE)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && said.contains("1 passed"), "{said}");
        return;
    }
    let w = Window::new();
    let place = Place {
        location: Location::new(w.fixture.repo().to_str().unwrap()),
        disk: None,
        on: None,
    };
    let set = Set::new(place, vec![], "machine".into(), "tern".into());
    let set = Box::new(set);
    let wrong = Secret::new("not it");
    for work in [
        Work::SavePassphrase {
            set: set.clone(),
            secret: wrong.clone(),
        },
        Work::Start {
            set,
            key: None,
            typed: Some(wrong),
            vorta: None,
            panel: false,
        },
    ] {
        let mut said = String::new();
        let effect = Effect::Backups(work);
        w.engine.run(effect, &mut |msg| said += &format!("{msg:?}"));
        assert!(said.contains("Wrong recovery key or password"), "{said}");
    }
}

#[test]
fn opening_again_browses_at_once_and_asks_for_the_passphrase() {
    let mut w = Window::opened();
    w.model = Model::new(
        Settings::load(&w.engine.dirs.data),
        BackupPath::from(HOME),
        NOW,
    );
    let effects = w.model.start();
    w.work(effects);
    assert_eq!(w.model.screen, Screen::Overview);
    w.send(Msg::Page(Page::Past));
    assert_eq!(w.names().len(), 9);
    let problem = w.model.reading.problem.clone().expect("asks");
    assert!(problem.ask_passphrase, "{problem:?}");

    w.send(Msg::PassphraseInput(PASSPHRASE.into()));
    w.send(Msg::SubmitPassphrase);
    assert_eq!(w.model.reading.problem, None);
    assert_eq!(w.model.passphrase, "");
}

#[test]
fn one_file_through_time_with_its_contents() {
    let mut w = Window::opened();
    w.folder("Documents/Garden");
    let n = w.row("Frost dates.csv");
    w.send(Msg::Browse(BrowseMsg::Open(n)));
    assert_eq!(w.model.screen, Screen::Versions);
    let view = w.model.versions.as_ref().unwrap();
    let life: Vec<LifeChange> = view.rows.iter().map(|r| r.what).collect();
    assert_eq!(
        life,
        [
            LifeChange::Added,
            LifeChange::Deleted,
            LifeChange::Touched,
            LifeChange::AlreadyThere
        ]
    );
    assert_eq!(view.current.unwrap().size, 41);
    let Some(Preview {
        content: Content::Text { text, cut },
        ..
    }) = &w.model.preview
    else {
        panic!("{:?}", w.model.preview);
    };
    assert_eq!(&**text, "year,last frost\n2025,May 3\n2026,April 28\n");
    assert!(!cut);
    // The step where it was deleted has nothing to show or restore.
    w.send(Msg::Versions(VersionsMsg::Pick(1)));
    assert!(w.model.preview.is_none());
    assert!(w.model.restorable().is_none());
    w.send(Msg::Versions(VersionsMsg::Back));
    assert_eq!(w.model.screen, Screen::Browse);
}

#[test]
fn search_finds_what_is_gone() {
    let mut w = Window::opened();
    w.send(Msg::Search(SearchMsg::Text("seed".into())));
    assert_eq!(w.model.screen, Screen::Search);
    let shown: Vec<_> = w
        .model
        .search
        .shown()
        .iter()
        .map(|(f, now)| (f.entry.path.display(), *now))
        .collect();
    assert_eq!(
        shown,
        [(
            "home/ada/Documents/Garden/Seed order 2027.ods".to_string(),
            Difference::DeletedSince
        )]
    );
    w.send(Msg::Search(SearchMsg::Filter(Filter::Changed)));
    assert!(w.model.search.shown().is_empty());
    w.send(Msg::Search(SearchMsg::Filter(Filter::Deleted)));
    w.send(Msg::Search(SearchMsg::ShowInFolder));
    assert_eq!(w.model.screen, Screen::Browse);
    assert_eq!(
        w.model.browse.current().unwrap().name(),
        "Seed order 2027.ods"
    );
}

#[test]
fn replace_keeps_the_current_file_in_the_trash_and_undo_brings_it_back() {
    let mut w = Window::opened();
    w.folder("Documents/Garden");
    let now = "# Garden plan, new\n\n- Bed 1: beans\n- Bed 7: squash along the fence\n";
    let then = "# Garden plan, new\n\n- Bed 1: beans\n";
    assert_eq!(w.read("Documents/Garden/Garden plan.md"), now);
    let n = w.row("Garden plan.md");
    w.send(Msg::Browse(BrowseMsg::Point(n)));
    w.send(Msg::Restore(RestoreMsg::Ask));
    let plan = w.model.restore.as_ref().unwrap().plan.as_ref().unwrap();
    assert_eq!(plan.items.len(), 1);
    assert_eq!(plan.items[0].choice, Choice::KeepBoth);
    w.send(Msg::Restore(RestoreMsg::Choose(0, Choice::Replace)));
    // Nothing happens before Restore is pressed.
    assert_eq!(w.read("Documents/Garden/Garden plan.md"), now);
    w.send(Msg::Restore(RestoreMsg::Start));
    assert_eq!(w.report().outcomes[0].done, Done::Restored);
    assert_eq!(w.read("Documents/Garden/Garden plan.md"), then);
    let trashed = w.report().outcomes[0].trashed.clone().unwrap();
    assert!(trashed.starts_with(w.dir.path().join("share/Trash/files")));
    assert_eq!(fs::read_to_string(trashed).unwrap(), now);
    // Nothing went wrong, so no window stays: the list says how things stand now, and a toast offers Undo.
    assert!(w.model.restore.is_none());
    assert_eq!(w.toast(), Some(("1 file restored", true)));
    assert_eq!(w.difference("Garden plan.md"), Difference::Same);

    w.send(Msg::Restore(RestoreMsg::Undo));
    assert_eq!(w.read("Documents/Garden/Garden plan.md"), now);
    assert!(w.model.restore.is_none());
    assert_eq!(w.toast(), Some(("Restore undone", false)));
    assert!(w.said.contains(&None), "the toast with Undo stayed up");
    // It is taken back once.
    let said = w.said.len();
    w.send(Msg::Restore(RestoreMsg::Undo));
    assert_eq!(w.said.len(), said);
    assert!(w.model.restore.is_none());
}

#[test]
fn a_file_that_could_not_be_restored_keeps_the_window_open() {
    let mut w = Window::opened();
    w.folder("Documents/Garden");
    let seeds = w.row("Seed order 2027.ods");
    let plan = w.row("Garden plan.md");
    w.send(Msg::Browse(BrowseMsg::Toggle(seeds)));
    w.send(Msg::Browse(BrowseMsg::Toggle(plan)));
    w.send(Msg::Restore(RestoreMsg::Ask));
    w.send(Msg::Restore(RestoreMsg::ChooseAll(Choice::Replace)));
    // A folder turns up where the missing file is to go.
    fs::create_dir(w.live("Documents/Garden/Seed order 2027.ods")).unwrap();
    w.send(Msg::Restore(RestoreMsg::Start));
    let restore = w.model.restore.as_ref().expect("the window stays");
    let Stage::Done(report) = &restore.stage else {
        panic!("{:?}", restore.stage);
    };
    assert!(
        report
            .outcomes
            .iter()
            .any(|o| matches!(o.done, Done::Failed(_))),
        "{report:?}"
    );
    assert!(w.toast().is_none());
    // Closing it keeps Undo for what did go through.
    w.send(Msg::Restore(RestoreMsg::Close));
    w.send(Msg::Restore(RestoreMsg::Undo));
    assert!(w.read("Documents/Garden/Garden plan.md").contains("squash"));
    assert_eq!(w.toast(), Some(("Restore undone", false)));
}

#[test]
fn undo_asks_before_moving_what_was_edited_since_the_restore() {
    let mut w = Window::opened();
    w.folder("Documents/Garden");
    let n = w.row("Garden plan.md");
    w.send(Msg::Browse(BrowseMsg::Toggle(n)));
    w.send(Msg::Restore(RestoreMsg::Ask));
    w.send(Msg::Restore(RestoreMsg::ChooseAll(Choice::Replace)));
    w.send(Msg::Restore(RestoreMsg::Start));
    let plan = w.live("Documents/Garden/Garden plan.md");
    fs::write(&plan, "my own words since").unwrap();

    w.send(Msg::Restore(RestoreMsg::Undo));
    let stage = &w.model.restore.as_ref().unwrap().stage;
    assert!(
        matches!(stage, Stage::AskUndo(_, edited) if *edited == [plan.clone()]),
        "{stage:?}"
    );
    // Not after all: the question goes, and Ctrl+Z asks it again.
    w.send(Msg::Restore(RestoreMsg::Cancel));
    assert!(w.model.restore.is_none());
    w.send(Msg::Restore(RestoreMsg::Undo));
    w.send(Msg::Restore(RestoreMsg::UndoEdited(false)));
    assert_eq!(fs::read_to_string(&plan).unwrap(), "my own words since");
    assert!(w.model.restore.is_none());
    assert_eq!(
        w.toast(),
        Some(("Restore undone · 1 modified file kept", false))
    );
}

#[test]
fn an_import_from_vorta_opens_its_backups_with_its_passphrase() {
    let mut w = Window::new();
    let folder = w.dir.path().join("share/Vorta");
    let repo = w.fixture.repo().display().to_string();
    let rows = format!(
        "DELETE FROM repomodel; DELETE FROM backupprofilemodel; DELETE FROM sourcedirmodel; DELETE FROM exclusionmodel;
         INSERT INTO repomodel VALUES (1, '{repo}', '', '2027-01-01', 'repokey-blake2', NULL, NULL, NULL, NULL, '', '');
         INSERT INTO backupprofilemodel VALUES (1, 'Home', '2027-01-01', 1, NULL, 'lz4', NULL, NULL, 'interval', 1,
           'hours', 3, 42, 3, 42, 1, 1, 3, 0, 3, 1, 2, 7, 4, 6, 0, NULL, 'x', '', 'notify-send go', '', 1);
         INSERT INTO repopassword VALUES (1, '{repo}', '{PASSPHRASE}');
         UPDATE settingsmodel SET value = 0 WHERE key = 'use_system_keyring';"
    );
    vorta_db::database(&folder, &rows);
    let before = fs::read(folder.join("settings.db")).unwrap();

    let effects = w.model.start();
    w.work(effects);
    assert_eq!(w.model.setup.found.len(), 1);
    w.send(Msg::Setup(SetupMsg::Choose(0)));
    assert_eq!(
        w.model.screen,
        Screen::Overview,
        "{:?}",
        w.model.setup.problem
    );
    assert_eq!(w.model.library.as_ref().unwrap().archives.len(), 12);
    assert_eq!(w.model.reading.problem, None);
    assert_eq!(fs::read(folder.join("settings.db")).unwrap(), before);

    // The next start finds the passphrase again.
    w.model = Model::new(
        Settings::load(&w.engine.dirs.data),
        BackupPath::from(HOME),
        NOW,
    );
    let effects = w.model.start();
    w.work(effects);
    assert_eq!(w.model.reading.problem, None);
}

#[test]
fn a_new_computer_with_another_user_name_gets_the_old_home() {
    let mut w = Window::new();
    let file = |path: &str| w.fixture.live().join(path);
    let old = [
        (".config/app.conf", "old setting"),
        (".ssh/authorized_keys", "old key"),
        (".local/share/cosmic-ext-canopus/window.json", "old app"),
        (".local/share/keyrings/login.keyring", "old passwords"),
        ("Desktop", "a file there, a folder here"),
    ];
    for (path, text) in old {
        w.fixture
            .write(&format!("{HOME}/{path}"), text.as_bytes(), 1_800_000_000);
    }
    w.fixture
        .backup("tern-home-2027-03-10T14:30:00", "2027-03-10T14:30:00");
    let plan = fs::read(file("home/ada/Documents/Garden/Garden plan.md")).unwrap();
    // The new computer: another user name, and files of its own where the old ones go.
    fs::remove_dir_all(file("home/ada")).unwrap();
    let here = [
        (".config/app.conf", "here setting"),
        (".ssh/authorized_keys", "here key"),
        (".local/share/cosmic-ext-canopus/window.json", "here app"),
        ("Desktop/made here.txt", "here work"),
    ];
    for (path, text) in here {
        w.fixture
            .write(&format!("home/bo/{path}"), text.as_bytes(), 1_801_000_000);
    }
    w.model = Model::new(Settings::default(), BackupPath::from("home/bo"), NOW);
    w.old_backups();
    w.send(Msg::Bring(BringMsg::Go));

    let end = w.model.bring.as_ref().and_then(|b| b.end.as_ref());
    assert!(end.is_some(), "{:?}", w.model.restore);
    let read = |path: &str| fs::read_to_string(w.fixture.live().join("home/bo").join(path));
    let file = |path: &str| w.fixture.live().join(path);
    assert_eq!(
        fs::read(file("home/bo/Documents/Garden/Garden plan.md")).unwrap(),
        plan
    );
    assert_eq!(read(".config/app.conf").unwrap(), "old setting");
    let trashed = w.dir.path().join("share/Trash/files/app.conf");
    assert_eq!(fs::read_to_string(trashed).unwrap(), "here setting");
    assert_eq!(read(".ssh/authorized_keys").unwrap(), "here key");
    assert_eq!(
        read(".local/share/cosmic-ext-canopus/window.json").unwrap(),
        "here app"
    );
    assert!(read(".local/share/keyrings/login.keyring").is_err());
    assert_eq!(read("Desktop/made here.txt").unwrap(), "here work");
    // Nothing went where the old home was.
    let homes: Vec<_> = fs::read_dir(file("home"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(homes, ["bo"]);
}

#[test]
fn files_come_from_the_newest_backup_though_older_ones_were_seen_before() {
    let mut w = Window::new();
    w.old_backups();
    let name = "tern-home-2027-03-10T14:45:00";
    w.fixture.backup(name, "2027-03-10T14:45:00");
    w.old_backups();
    let shown = w.model.bring.as_ref().unwrap().archive.unwrap();
    let library = w.model.library.as_ref().unwrap();
    assert_eq!(library.archive(shown).unwrap().name, name);
}
