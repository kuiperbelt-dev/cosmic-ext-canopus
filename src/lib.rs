//! Backups for the COSMIC desktop: browse and restore past backups made with BorgBackup.

pub mod backend;
pub mod clicks;
pub mod engine;
pub mod files_menu;
pub mod fl;
pub mod keys;
pub mod log;
pub mod model;
pub mod panel;
pub mod places;
pub mod settings;
pub mod sheets;
pub mod sleep;
pub mod summary;
pub mod thumbnail;
pub mod timeline;
pub mod ui;
pub mod units;
pub mod words;

/// The name shown to people. The same name is in `res/*.desktop` and `res/*.metainfo.xml`.
pub const APP_NAME: &str = "Canopus";

/// The application id, also the cosmic-config id and the D-Bus name of the single running window. No hyphens,
/// because libcosmic turns the id into an object path, which may not hold any.
pub use backups_plan::APP_ID;

pub use backups_core::clock;
