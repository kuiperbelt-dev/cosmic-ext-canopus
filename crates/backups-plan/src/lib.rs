//! What decides about backups: the settings, the status, when a backup is due, which ones are kept, what is left out.
//! Nothing here starts borg or writes to a repository. The window, the applet and the runner share it.

pub mod apps;
pub mod clock;
mod due;
mod folders;
pub mod gvfs;
mod handover;
mod keep;
mod keyring;
mod left;
pub mod logind;
mod measure;
mod mounts;
mod name;
pub mod network;
mod notified;
mod notify;
mod pattern;
mod recovery;
mod settings;
mod skip;
pub mod sleep;
mod standing;
mod status;
mod unread;
mod words;

pub use due::*;
pub use folders::*;
pub use handover::{other_writes, their_schedules};
pub use keep::*;
pub use keyring::Keyring;
pub use left::Left;
pub use measure::*;
pub use mounts::*;
pub use name::*;
pub use notified::{APPLET_BUS_NAME, Notified};
pub use notify::notify;
pub use recovery::{new_key, recovery_note};
pub use settings::*;
pub use skip::*;
pub use standing::*;
pub use status::*;
pub use unread::Unread;
pub use words::*;

/// The desktop knows the app by this ID. Folders and systemd units have the package's name, `cosmic-ext-canopus`.
pub const APP_ID: &str = "dev.kuiperbelt.Canopus";

/// The name people see.
pub const APP_NAME: &str = "Canopus";
