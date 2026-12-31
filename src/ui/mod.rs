//! The window: libcosmic around the [`Model`](crate::model::Model).

mod app;
mod apps;
mod backed_up;
mod bring;
mod browse;
mod compare;
mod depth;
mod dialogs;
mod hand;
mod keeping;
mod more;
mod overview;
mod pieces;
mod restore;
mod scroll_to;
mod second;
mod setup;
mod style;
mod view;

pub use app::{App, Flags, Message};
