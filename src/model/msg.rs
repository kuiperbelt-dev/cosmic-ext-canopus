//! What goes into the model and what comes out of it.

use backups_import::{Install, Program, Rival};
use backups_plan::apps::AppList;
use std::path::PathBuf;
use std::sync::Arc;

use backups_plan::Place;

use backups_core::{
    ArchiveId, BackupPath, Between, Cancel, Difference, Life, Location, Progress, Search,
    SearchResults, Secret, SeriesId, Status, Time, Updated, Versions,
};
use backups_import::{Profile, Source};
use backups_plan::{Group, Schedule, Set, Status as RunStatus};

use backups_restore::{Choice, Plan, Report, Request, RestoreProgress, Undone};

use super::{
    BringRow, Candidate, CompareMsg, DiskFound, FoundProfile, Library, Looked, Notice, Page, Row,
    Sizes, TargetKind, To,
};
use crate::model::Filter;
use crate::settings::Settings;
use crate::words::Problem;

/// Where the passphrase of a repository comes from.
#[derive(Clone, Debug)]
pub enum Auth {
    /// None is known yet.
    None,
    Typed(Secret),
    /// As Vorta saved it.
    Vorta(Source),
    /// Our own entry in the keyring.
    Ours(backups_plan::SetId),
}

/// A change of which backups are to be deleted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unwanted {
    Delete(ArchiveId),
    /// It stays after all.
    Keep(ArchiveId),
    /// These are deleted.
    Done(Vec<ArchiveId>),
}

/// The work for the backups this computer makes.
#[derive(Clone, Debug)]
pub enum Work {
    /// Reads `status.json`, the other program's schedule and last backup where `theirs` names it, and the room
    /// left at `place`.
    Poll {
        theirs: Option<(Source, Location)>,
        place: Option<Box<Place>>,
    },
    Save(Box<Set>),
    /// Counts what only this backup of the repository at `location` has.
    Loss {
        location: Location,
        archive: ArchiveId,
        /// Those that are being deleted already.
        going: Vec<ArchiveId>,
    },
    /// Changes which backups are to be deleted: `Set::unwanted` in the file, and nothing else there. `Save` leaves
    /// that alone, so another window's older copy brings no wish back.
    Unwanted {
        set: backups_plan::SetId,
        change: Unwanted,
    },
    /// Saves the set, and then has the runner look at once: a question was answered.
    Answer(Box<Set>),
    /// Saves the set, and then backs up with it.
    SaveAndRun(Box<Set>),
    /// The set's own backups, from the index.
    Ours(Box<Set>),
    RunNow,
    /// Starts the runner to look, without asking for a backup.
    Tick,
    Stop,
    /// Turns the timer on or off.
    Timer(bool),
    /// Adds the applet to the panel or takes it out.
    Panel(bool),
    /// Reads whether the applet is in the panel and our action in the menu of Files.
    PanelState,
    /// Adds "Past versions" to the menu of Files or takes it out.
    FilesMenu(bool),
    Disks,
    /// Looks whether backups are at the place already.
    Probe {
        candidate: Candidate,
        cancel: Cancel,
    },
    ReadProfile {
        source: Source,
        candidate: Candidate,
    },
    /// Fills in the second page.
    Prepare {
        candidate: Candidate,
        from: Option<(Source, Box<Profile>)>,
        continues: Option<(String, String)>,
        /// No backups are at the place yet: it gets a new key.
        new_place: bool,
    },
    Measure(Box<Set>),
    /// Saves the passphrase, the set and turns the schedule on.
    Start {
        set: Box<Set>,
        key: Option<Secret>,
        /// The passphrase typed to open these backups.
        typed: Option<Secret>,
        vorta: Option<Source>,
        panel: bool,
    },
    /// The recovery note of the saved passphrase, to the clipboard or to `file`.
    Note {
        set: Box<Set>,
        file: Option<PathBuf>,
        /// For the clipboard: the key alone.
        bare: bool,
    },
    /// The same before anything is saved.
    NewNote {
        set: Box<Set>,
        secret: Secret,
        file: PathBuf,
    },
    CopyNewNote {
        set: Box<Set>,
        secret: Secret,
        bare: bool,
    },
    /// The password of the backups taken over from Vorta, for the clipboard.
    TheirNote {
        set: Box<Set>,
        source: Source,
        typed: Option<Secret>,
    },
    /// Asks the keyring to unlock.
    Unlock(Box<Set>),
    /// Saves a passphrase that opens the backups.
    SavePassphrase {
        set: Box<Set>,
        secret: Secret,
    },
    /// Adds a server's key to the known hosts.
    /// Repairs the folder of connected servers if it is dead; with `agreed` also where that disconnects them.
    Mend {
        agreed: bool,
    },
    /// Puts the app's own key on the server of `location`, for `folder`.
    Install {
        location: Location,
        folder: String,
        password: Secret,
        ticket: u64,
        cancel: backups_core::Cancel,
    },
    /// The file manager, where servers are connected.
    OpenFiles,
    Trust {
        url: String,
        key: backups_core::HostKey,
    },
    PublicKey {
        url: String,
    },
    /// The window does these.
    CopyText(String),
    ChooseKeyFile,
    ChooseRoot,
    /// Puts the recovery note on the clipboard, marked secret, for a while.
    Copy(Secret),
    /// Starts another backup program.
    OpenProgram(Program, Install),
    /// Opens the disk program, at the disk with this file system id when it is one.
    OpenDisks(Option<String>),
    OpenVorta,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeepChoice {
    Everything,
    Standard,
    Less,
    /// The numbers of the user's own.
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeepField {
    Hourly,
    Daily,
    Weekly,
    Monthly,
}

impl KeepField {
    pub const ALL: [KeepField; 4] = [
        KeepField::Hourly,
        KeepField::Daily,
        KeepField::Weekly,
        KeepField::Monthly,
    ];
}

#[derive(Clone, Debug)]
pub enum BackupsMsg {
    /// What other backup programs do.
    Others {
        rivals: Vec<Rival>,
        vorta_stopped: bool,
        /// There is a program that checks disks.
        disk_tool: bool,
    },
    /// The line about another program is not wanted again.
    Dismiss(Program),
    /// "Delete this backup…" was chosen.
    DeleteAsk(ArchiveId),
    /// What would be lost: the question is put.
    DeleteLoss {
        archive: ArchiveId,
        loss: Option<(u64, u64)>,
    },
    /// The answer to it.
    Delete(bool),
    /// One that still waits to be deleted stays after all.
    DeleteNot(ArchiveId),
    /// Puts up the dialog of the program's row, or takes it down.
    ShowOther(Option<Program>),
    /// Opens or closes `Details` of the run under way.
    RunDetails,
    OpenProgram(Program),
    CheckDisk,
    Status {
        status: Box<RunStatus>,
        theirs_on: Option<bool>,
        theirs_last: Option<Time>,
        /// The schedule it backs up by, when it has one that is on.
        theirs_every: Option<backups_import::Schedule>,
        /// Room left where the backups are, when that is a folder or disk that is there.
        free: Option<u64>,
        unread: Vec<String>,
    },
    Ours(Vec<backups_core::ArchiveInfo>),
    Panel(Option<bool>),
    Sizes(Sizes),
    /// Something asked for did not happen.
    Failed(String),
    BackUpNow,
    Stop,
    TurnOn,
    OpenVorta,
    LetVorta,
    /// `Backups made by`: this app, or Vorta.
    MadeByUs(bool),
    StopBackingUp(PathBuf),
    /// The backup may have so few files.
    FewerIsFine(backups_core::ArchiveId),
    /// The folder may be without files. With the time of its last backup.
    ShouldBeEmpty(PathBuf, Option<backups_core::Time>),
    /// The disk of this folder comes and goes.
    MayBeAway(PathBuf),
    /// These backups are left out of the rule for keeping.
    DoNotCount(Vec<backups_core::ArchiveId>),
    /// Yes to removing what the rule takes.
    RemoveOld,
    Unlock,
    Passphrase(String),
    SubmitPassphrase,
    Details,
    ShowUnread,
    ShowRemovals,
    Schedule(Schedule),
    Metered(bool),
    Keep(KeepChoice),
    KeepText(KeepField, String),
    KeepSubmit,
    /// One more (`true`) or one less of a number.
    KeepStep(KeepField, bool),
    ConfirmKeep(bool),
    ShowInPanel(bool),
    FilesMenu(Option<crate::files_menu::State>),
    ShowInFilesMenu(bool),
    CopyKey,
    SaveKey,
    KeyFile(PathBuf),
    /// The key was saved to a file and read back; perhaps on the disk that the backups are on.
    KeyKept {
        on_backup_disk: bool,
    },
    /// The user says that the copied key is saved.
    KeyIsSaved,
    /// The recovery note, for the clipboard.
    Clip(Secret),
    Group(Group, bool),
    ChooseRoot,
    RootChosen(PathBuf),
    RemoveRoot(usize),
    AddRule,
    RuleText(String),
    SaveRule,
    CloseRule,
    RuleOn(usize, bool),
    RemoveRule(usize),
}

#[derive(Clone, Debug)]
pub enum NewMsg {
    Profile {
        source: Source,
        candidate: Candidate,
        profile: Option<Box<Profile>>,
    },
    Prepared {
        set: Box<Set>,
        key: Option<Secret>,
        same_disk: bool,
        panel: bool,
        vorta: Option<Source>,
        stays: Vec<String>,
        /// The backups there are encrypted, and no key to them was found.
        ask: bool,
        /// The key to the backups there, still in the keyring.
        found: Option<Secret>,
    },
    Passphrase(String),
    Back,
    /// To the first page, for another place than this one.
    Elsewhere,
    Schedule(Schedule),
    ShowSkipped,
    Group(Group, bool),
    CopyKey,
    /// Vorta's password, to keep somewhere else.
    CopyTheirs,
    /// The main button. A new key that is not saved is asked about first.
    Start,
    /// Start although the new key is not saved.
    StartAnyway,
    CloseKeyAsk,
    Started(Result<(), Problem>),
}

#[derive(Clone, Debug)]
pub enum Effect {
    /// Looks for the settings of other backup programs.
    Look,
    /// Sets up the repository. With `check`, also opens it, to see that it works.
    Connect {
        location: Location,
        auth: Auth,
        check: Option<Cancel>,
        /// The user's click for reading with the plain borg command.
        slow: bool,
    },
    Save(Settings),
    Library {
        ticket: u64,
        series: Option<String>,
    },
    Update {
        cancel: Cancel,
    },
    Folder {
        ticket: u64,
        series: SeriesId,
        archive: ArchiveId,
        folder: BackupPath,
        hidden: bool,
        /// Stops the looking into subfolders once another folder is asked for.
        cancel: Cancel,
    },
    Versions {
        ticket: u64,
        series: SeriesId,
        path: BackupPath,
    },
    /// What differs below `folder` between two backups, or with `To::Now` between a backup and the disk, leaving out
    /// there what the backups of `set` leave out.
    Compare {
        ticket: u64,
        from: ArchiveId,
        to: To,
        folder: BackupPath,
        set: Option<Box<Set>>,
        cancel: Cancel,
    },
    Preview {
        ticket: u64,
        archive: ArchiveId,
        path: BackupPath,
        size: u64,
        cancel: Cancel,
    },
    Search {
        ticket: u64,
        search: Search,
    },
    Plan {
        ticket: u64,
        request: Request,
        cancel: Cancel,
    },
    /// What the backup `archive` holds for the home folder `to`.
    Bring {
        ticket: u64,
        archive: ArchiveId,
        /// The old home, where there are several.
        home: Option<BackupPath>,
        to: BackupPath,
        label: String,
        cancel: Cancel,
    },
    Restore {
        plan: Plan,
        cancel: Cancel,
    },
    /// `edited_too` says what to do with what was changed since the restore; without it, that is asked first.
    Undo {
        edited_too: Option<bool>,
    },
    /// Asks for a folder with the desktop's file chooser; the window does this one.
    ChooseFolder(FolderFor),
    Backups(Work),
    /// Shows a folder of a backup in the file manager.
    ShowInFiles {
        archive: ArchiveId,
        folder: BackupPath,
    },
    /// Reads the list of installed apps out of a backup.
    AppList {
        ticket: u64,
        series: SeriesId,
        archive: ArchiveId,
        cancel: Cancel,
    },
    /// The window does this one.
    OpenFolder(std::path::PathBuf),
    /// Takes down what was said at the bottom of the window and says this instead; the window does this one too.
    Toast(Option<Notice>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderFor {
    Repository,
    RestoreInto,
    /// Where new backups go.
    Place,
    /// A folder to back up.
    Root,
}

#[derive(Clone, Debug)]
pub enum Msg {
    AppList {
        ticket: u64,
        result: Result<Option<Arc<AppsFound>>, Problem>,
    },
    Tick(Time),
    /// What the repository's side says now.
    Status(Status),
    /// Read with the plain borg command after all.
    ReadSlowly,
    StopReading,
    Connected {
        result: Result<(), Problem>,
    },
    Library {
        ticket: u64,
        result: Result<Option<Library>, Problem>,
    },
    Progress(Progress),
    /// An error of `None` is a canceled reading.
    Updated(Result<Updated, Option<Problem>>),
    ReadAgain,
    PassphraseInput(String),
    SubmitPassphrase,
    PickSeries(SeriesId),
    ShowHidden(bool),
    Setup(SetupMsg),
    Backups(BackupsMsg),
    New(NewMsg),
    Page(Page),
    /// The settings came on screen.
    OpenSettings,
    Browse(BrowseMsg),
    Versions(VersionsMsg),
    Compare(CompareMsg),
    Compared {
        ticket: u64,
        result: Result<Box<Between>, Problem>,
    },
    Search(SearchMsg),
    Restore(RestoreMsg),
    Bring(BringMsg),
    /// Where the file manager finds the folder, once it is there.
    InFiles(Result<std::path::PathBuf, NotShown>),
    Folder {
        ticket: u64,
        result: Result<Box<FolderView>, Problem>,
    },
    Deep {
        ticket: u64,
        path: BackupPath,
        difference: Difference,
    },
    VersionsLoaded {
        ticket: u64,
        result: Result<Box<(Life, Versions, Option<Current>)>, Problem>,
    },
    Preview {
        ticket: u64,
        content: Content,
    },
    ClosePreview,
    Found {
        ticket: u64,
        result: Result<Arc<SearchHits>, Problem>,
    },
}

/// A folder of one backup, with what the timeline needs.
#[derive(Clone, Debug)]
pub struct FolderView {
    pub rows: Vec<Row>,
    /// The folder is not in this backup.
    pub missing: bool,
    pub marks: Vec<backups_core::Mark>,
    pub earlier: Option<ArchiveId>,
    pub later: Option<ArchiveId>,
}

/// A file as it is on this computer now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Current {
    pub size: u64,
    pub mtime: Time,
}

/// The list of installed apps of a backup, held against this computer.
#[derive(Debug)]
pub struct AppsFound {
    pub list: AppList,
    /// The apps of the list that are not installed here.
    pub missing: Vec<backups_plan::apps::App>,
    /// Whether packages can be installed here with apt.
    pub apt: bool,
}

#[derive(Clone, Debug)]
pub struct SearchHits {
    pub results: SearchResults,
    /// How each result stands against the disk, in the same order.
    pub now: Vec<Difference>,
}

#[derive(Clone, Debug)]
pub struct Preview {
    pub path: BackupPath,
    pub content: Content,
}

#[derive(Clone, Debug)]
pub enum Content {
    Loading,
    Text {
        text: Arc<str>,
        /// Only the beginning.
        cut: bool,
    },
    Picture(Arc<[u8]>),
    Drawing(Arc<[u8]>),
    TooBig(u64),
    /// A file with nothing in it.
    Empty,
    /// Not text and not a picture.
    None,
    Failed(Problem),
}

/// The page that brings another computer's files.
#[derive(Clone, Debug)]
pub enum BringMsg {
    /// From the first page or the menu.
    Start,
    /// Shows or hides the other backups.
    Backups,
    Archive(ArchiveId),
    /// One of several old homes.
    Home(BackupPath),
    Tick(BringRow),
    Looked {
        ticket: u64,
        result: Result<Box<Looked>, Problem>,
    },
    Go,
    /// Back to the page, for what did not come.
    Rest,
    /// The ordinary way to look through the backups.
    LookAround,
    /// `Back up this computer too`.
    BackUpHere,
    Back,
}

#[derive(Clone, Debug)]
pub enum SetupMsg {
    Looked {
        found: Vec<FoundProfile>,
    },
    Disks(Vec<DiskFound>),
    Disk(usize),
    Server,
    ServerAddress(String),
    ServerFolder(String),
    ServerConnect,
    /// "Yes, this is my server": its key is kept, and the server is tried again.
    Trust,
    Trusted(Result<(), Problem>),
    CopyPublicKey,
    PublicKey(String),
    PlaceFolder,
    /// "Choose in Files…": the folder of a server that Files connected.
    ChooseNetwork,
    /// Yes or no to repairing the folder of connected servers.
    Repair(bool),
    Mended(backups_plan::gvfs::Gvfs),
    PlaceServer {
        folder: backups_plan::network::ServerFolder,
        is_repository: bool,
        others: Vec<String>,
    },
    /// A picked folder that backups cannot go to.
    Refused(Problem),
    /// Nothing is at the looked-at place, but another computer's backups are beside it.
    Others {
        candidate: Box<Candidate>,
        there: PathBuf,
    },
    /// New backups of this computer's own, beside the ones found.
    NewBeside,
    /// This computer gets in only while somebody is logged in.
    NeedsAgent {
        candidate: Box<Candidate>,
        /// Backups are there.
        there: bool,
    },
    AskPassword,
    Password(String),
    ShowPassword,
    SignIn,
    SignedIn {
        ticket: u64,
        result: Result<PathBuf, Problem>,
    },
    PasswordClose,
    OpenFiles,
    PlaceChosen {
        folder: PathBuf,
        same_disk: bool,
    },
    Probed {
        candidate: Box<Candidate>,
        result: Result<bool, Problem>,
    },
    /// The page for going on with earlier backups by where they are.
    ContinueEarlier,
    /// Another computer's backups of the ones found.
    Computer(SeriesId),
    /// Goes on with the backups that were found.
    Continue,
    /// Opens the backups that were found, to look only.
    Look,
    /// Imports this profile.
    Choose(usize),
    /// Tries the chosen profile again, with the passphrase if one was typed.
    Import,
    Back,
    Address(String),
    Passphrase(String),
    ChooseFolder,
    FolderChosen(PathBuf),
    Open,
    Cancel,
    /// From the menu: other backups than the open ones.
    Show,
}

#[derive(Clone, Debug)]
pub enum BrowseMsg {
    PickArchive(ArchiveId),
    Earlier,
    Later,
    Folder(BackupPath),
    Up,
    /// Puts the keyboard's row here.
    Point(usize),
    Move(isize),
    Toggle(usize),
    ToggleCursor,
    SelectAll,
    Clear,
    /// Opens a folder, or a file's versions.
    Open(usize),
    OpenCursor,
    Preview,
    Versions,
    ShowInFiles,
}

/// Why the folders could not be shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotShown {
    /// The package `fuse3` is not installed.
    NoFuse,
    Failed,
}

#[derive(Clone, Debug)]
pub enum VersionsMsg {
    Pick(usize),
    Move(isize),
    Back,
}

#[derive(Clone, Debug)]
pub enum SearchMsg {
    Text(String),
    Filter(Filter),
    Point(usize),
    Move(isize),
    Open(usize),
    OpenCursor,
    ShowInFolder,
    Preview,
    Close,
}

#[derive(Clone, Debug)]
pub enum RestoreMsg {
    /// The dialog for what is selected.
    Ask,
    Target(TargetKind),
    ChooseFolder,
    FolderChosen(PathBuf),
    Choose(usize, Choice),
    ChooseAll(Choice),
    Start,
    Cancel,
    Close,
    Undo,
    /// Undo found restored things that were changed since.
    Edited(Vec<PathBuf>),
    /// The answer to that: whether they move too.
    UndoEdited(bool),
    Planned {
        ticket: u64,
        result: Result<Arc<Plan>, Problem>,
    },
    Progress(RestoreProgress),
    Done(Result<Arc<Report>, Problem>),
    Undone(Result<Arc<Undone>, Problem>),
}

impl Msg {
    /// Whether this says that a backup on screen was removed from the repository meanwhile.
    pub(super) fn says_gone(&self) -> bool {
        let problem = match self {
            Msg::Folder { result: Err(p), .. } => p,
            Msg::VersionsLoaded { result: Err(p), .. } => p,
            Msg::Compared { result: Err(p), .. } => p,
            Msg::Preview {
                content: Content::Failed(p),
                ..
            } => p,
            Msg::Restore(RestoreMsg::Planned { result: Err(p), .. })
            | Msg::Restore(RestoreMsg::Done(Err(p))) => p,
            _ => return false,
        };
        problem.gone
    }
}
