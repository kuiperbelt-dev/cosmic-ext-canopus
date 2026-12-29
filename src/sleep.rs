//! The window's part of sleeping: its engine lets go of every repository, see [`backups_plan::sleep`].

use std::sync::Arc;
use std::time::Duration;

use backups_plan::sleep::{self, Holds};

use crate::engine::Engine;

impl Holds for Engine {
    fn is_open(&self) -> bool {
        Engine::is_open(self)
    }

    fn suspend(&self, within: Duration) {
        Engine::suspend(self, within);
    }

    fn resume(&self) {
        Engine::resume(self);
    }
}

/// Watches for sleep on the system bus, or on the one at `bus`.
pub fn watch(engine: &Arc<Engine>, bus: Option<&str>) {
    let settle = sleep::watch(Arc::downgrade(engine), bus);
    let _ = engine.on_sessions.set(Box::new(settle));
}
