//! Past backups as folders: a read-only file system with one folder per backup, for file managers.
//!
//! Names, sizes and times come from the index, so looking around needs neither the repository nor the passphrase.
//! Contents come from the repository in the pieces that borg stores, through [`backups_core::Session`], which holds
//! borg's lock for a moment at a time and waits while a backup runs.

mod cache;
mod fs;
mod look;
mod mount;
mod names;
mod reading;
mod tell;
mod tree;
mod whole;

pub use mount::{Ended, Options, Served, mount_point, serve};
pub use reading::Reading;
pub use tell::send as notify;
pub use tree::{BY_ID, folder_at, start};
