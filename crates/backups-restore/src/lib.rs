//! Gets files back: plans what goes where, extracts into a private staging folder, then moves into place.
//!
//! Nothing is ever overwritten or deleted. What has to make way goes to the Trash, and when that is not possible the
//! file is left as it is. See [`Restorer::run`] for the rules.

mod copy;
mod fsat;
mod home;
mod journal;
mod plan;
mod run;
mod staging;
mod trash;
mod types;

pub use fsat::{free_space, labeled};
pub use home::{Group, OldHome, homes, moved};
pub use plan::{Listing, plan};
pub use run::{Extract, Restorer};
pub use types::*;

/// What one part of a large restore holds at most, in bytes and in files; a single larger file is a part by itself.
const PART: u64 = 512 << 20;
const PART_FILES: u64 = 20_000;
