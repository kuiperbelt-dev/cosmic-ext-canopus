//! Our passphrases in the desktop keyring: `application=cosmic-ext-canopus`, `set=<id>`.

use std::collections::HashMap;

use backups_core::{Error, Location, PassphraseSource, Result, Secret};
use backups_import::{KeyringProblem, SecretBus};

use crate::{APP_NAME, SetId};

const APPLICATION: &str = "cosmic-ext-canopus";

/// The passphrase of one set.
pub struct Keyring {
    set: SetId,
    bus: SecretBus,
}

impl Keyring {
    /// On the session bus. A locked keyring is unlocked by asking the user.
    pub fn new(set: SetId) -> Keyring {
        Keyring {
            set,
            bus: SecretBus {
                bus: None,
                encrypted: true,
                unlock: true,
            },
        }
    }

    /// Asks the keyring on the bus at `address`. Without `encrypted` the passphrase crosses that bus in the clear,
    /// which only a test's stand-in should ask for.
    pub fn on_bus(mut self, address: impl Into<String>, encrypted: bool) -> Keyring {
        self.bus.bus = Some(address.into());
        self.bus.encrypted = encrypted;
        self
    }

    /// Never asks the user to unlock the keyring: a locked one is `KeyringProblem::Locked`.
    pub fn never_ask(mut self) -> Keyring {
        self.bus.unlock = false;
        self
    }

    fn attributes(&self) -> HashMap<&str, &str> {
        HashMap::from([("application", APPLICATION), ("set", self.set.0.as_str())])
    }

    /// Saves under the label `Canopus: <place>`, and reads it back.
    pub fn save(&self, place: &str, key: &Secret) -> std::result::Result<(), KeyringProblem> {
        let label = format!("{APP_NAME}: {place}");
        self.bus.save(&label, self.attributes(), key)?;
        match self.bus.find(self.attributes())? {
            Some(saved) if saved.expose() == key.expose() => Ok(()),
            _ => Err(KeyringProblem::Failed),
        }
    }
}

impl PassphraseSource for Keyring {
    fn passphrase(&self, _location: &Location) -> Result<Option<Secret>> {
        self.bus
            .find(self.attributes())
            .map_err(|problem| Error::PassphraseUnavailable {
                detail: problem.detail().into(),
            })
    }
}
