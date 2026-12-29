//! Takes over the settings of another backup program, reading only.
//!
//! The other program's files are never opened for writing: a database is copied first and the copy is read.

mod dconf;
mod keyring;
mod rivals;
mod summary;
mod types;
mod vaults;
mod vorta;

pub use keyring::{KeyringProblem, Lookup, SecretBus, VortaKeyring};
pub use rivals::{PIKA_ID, Rival, rivals, running};
pub use summary::{Left, Summary, summary};
pub use types::*;
pub use vaults::{Manager, password_manager};
pub use vorta::{find, last_backup, looked_for, read};
