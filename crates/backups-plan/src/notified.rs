//! The notifications that the runner sent, for the applet to know a click on one of them. The runner has ended by the
//! time of a click, and COSMIC starts nothing by itself then.

use std::io;

use serde::{Deserialize, Serialize};

use crate::{StateDir, write_private};

const NAME: &str = "notifications.json";

/// The bus name the applet holds while it runs. A notification has a button only then.
pub const APPLET_BUS_NAME: &str = "dev.kuiperbelt.Canopus.Applet";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notified {
    /// The notification service's own name on the bus: ids mean something only there.
    pub server: String,
    pub id: u32,
}

impl Notified {
    /// How many are remembered.
    const KEPT: usize = 8;

    /// Empty when there is no file or it cannot be read.
    pub fn load(state: &StateDir) -> Vec<Notified> {
        std::fs::read(state.0.join(NAME))
            .ok()
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default()
    }

    pub fn add(state: &StateDir, sent: Notified) -> io::Result<()> {
        let mut all = Notified::load(state);
        all.retain(|n| n != &sent);
        all.push(sent);
        let old = all.len().saturating_sub(Notified::KEPT);
        all.drain(..old);
        save(state, &all)
    }

    pub fn forget(state: &StateDir, gone: &Notified) -> io::Result<()> {
        let mut all = Notified::load(state);
        all.retain(|n| n != gone);
        save(state, &all)
    }
}

fn save(state: &StateDir, all: &[Notified]) -> io::Result<()> {
    write_private(&state.0.join(NAME), &serde_json::to_vec(all)?)
}
