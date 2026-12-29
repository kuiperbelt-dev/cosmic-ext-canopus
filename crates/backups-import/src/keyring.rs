//! The passphrase Vorta saved, from the desktop keyring or from Vorta's own file.

use std::collections::HashMap;

use backups_core::{Error, Location, PassphraseSource, Result, Secret};
use secret_service::blocking::{Item, SecretService};
use secret_service::{EncryptionType, Error as ServiceError};

use crate::{Homes, Source, vorta};

/// What looking for a passphrase gave.
#[derive(Clone, Debug)]
pub enum Lookup {
    Found(Secret),
    /// Nothing is saved for this repository.
    NoEntry,
    Problem(KeyringProblem),
}

/// Why the keyring did not answer. None of these means that there is no passphrase.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyringProblem {
    /// Locked, and it could not be unlocked.
    Locked,
    /// No Secret Service is running.
    NoService,
    /// The user closed the question to unlock.
    Dismissed,
    /// The service answered with an error.
    Failed,
}

impl KeyringProblem {
    const ALL: [Self; 4] = [Self::Locked, Self::NoService, Self::Dismissed, Self::Failed];

    /// The `detail` of the [`Error::PassphraseUnavailable`] this becomes.
    pub fn detail(self) -> &'static str {
        match self {
            Self::Locked => "the keyring is locked",
            Self::NoService => "no keyring service is running",
            Self::Dismissed => "unlocking the keyring was canceled",
            Self::Failed => "the keyring gave an error",
        }
    }

    /// Which problem an error from the core stands for, if it is one of these.
    pub fn of(error: &Error) -> Option<Self> {
        match error {
            Error::PassphraseUnavailable { detail } => {
                Self::ALL.into_iter().find(|p| p.detail() == detail)
            }
            _ => None,
        }
    }
}

/// Where Vorta keeps passphrases: asked in the order Vorta asks.
pub struct VortaKeyring {
    homes: Homes,
    source: Option<Source>,
    /// Another bus than the session's.
    bus: Option<String>,
    encrypted: bool,
}

fn problem(error: ServiceError) -> KeyringProblem {
    match error {
        ServiceError::Prompt => KeyringProblem::Dismissed,
        ServiceError::Locked => KeyringProblem::Locked,
        ServiceError::Unavailable => KeyringProblem::NoService,
        ServiceError::Zbus(zbus::Error::MethodError(name, ..))
            if name.ends_with(".ServiceUnknown") || name.ends_with(".NameHasNoOwner") =>
        {
            KeyringProblem::NoService
        }
        ServiceError::Zbus(zbus::Error::FDO(e)) => no_owner(&e),
        ServiceError::ZbusFdo(e) => no_owner(&e),
        _ => KeyringProblem::Failed,
    }
}

/// Whether an error from the bus says that nothing answers to the service's name.
fn no_owner(error: &zbus::fdo::Error) -> KeyringProblem {
    match error {
        zbus::fdo::Error::ServiceUnknown(_) | zbus::fdo::Error::NameHasNoOwner(_) => {
            KeyringProblem::NoService
        }
        _ => KeyringProblem::Failed,
    }
}

impl VortaKeyring {
    /// The keyring on the session bus, and the fallback table in `source`.
    pub fn new(homes: &Homes, source: Option<Source>) -> VortaKeyring {
        VortaKeyring {
            homes: homes.clone(),
            source,
            bus: None,
            encrypted: true,
        }
    }

    /// Asks the keyring on the bus at `address`. Without `encrypted` the passphrase crosses that bus in the clear,
    /// which only a test's stand-in should ask for.
    pub fn on_bus(mut self, address: impl Into<String>, encrypted: bool) -> VortaKeyring {
        self.bus = Some(address.into());
        self.encrypted = encrypted;
        self
    }

    /// May block while the user is asked to unlock the keyring.
    pub fn lookup(&self, location: &Location) -> Lookup {
        // A file that cannot be read leaves only the keyring to ask.
        let fallback = self
            .source
            .as_ref()
            .and_then(|s| vorta::fallback(s, &self.homes, &location.url).ok());
        let (use_keyring, saved) = match fallback {
            Some(f) => (f.use_keyring, f.password),
            None => (true, None),
        };
        if !use_keyring {
            return saved.map_or(Lookup::NoEntry, Lookup::Found);
        }
        match self.ask(&location.url) {
            Ok(Some(secret)) => Lookup::Found(secret),
            Ok(None) => saved.map_or(Lookup::NoEntry, Lookup::Found),
            Err(KeyringProblem::NoService) => {
                saved.map_or(Lookup::Problem(KeyringProblem::NoService), Lookup::Found)
            }
            Err(problem) => Lookup::Problem(problem),
        }
    }

    fn ask(&self, url: &str) -> std::result::Result<Option<Secret>, KeyringProblem> {
        let attributes = HashMap::from([
            ("application", "Vorta"),
            ("service", "vorta-repo"),
            ("repo_url", url),
        ]);
        let bus = SecretBus {
            bus: self.bus.clone(),
            encrypted: self.encrypted,
            unlock: true,
        };
        bus.find(attributes)
    }
}

/// The Secret Service on a bus, asked for items by their attributes.
#[derive(Clone, Debug)]
pub struct SecretBus {
    /// Another bus than the session's.
    pub bus: Option<String>,
    /// Without it a secret crosses the bus in the clear, which only a test's stand-in should ask for.
    pub encrypted: bool,
    /// Ask the user to unlock a locked keyring. Without it a locked one is `KeyringProblem::Locked`.
    pub unlock: bool,
}

impl SecretBus {
    fn connect(&self) -> std::result::Result<SecretService<'static>, KeyringProblem> {
        let builder = match &self.bus {
            Some(address) => zbus::connection::Builder::address(address.as_str()),
            None => zbus::connection::Builder::session(),
        };

        let connection =
            zruntime::block_on(builder.build()).map_err(|_| KeyringProblem::NoService)?;
        let encryption = match self.encrypted {
            true => EncryptionType::Dh,
            false => EncryptionType::Plain,
        };
        SecretService::connect_with_existing(encryption, connection).map_err(problem)
    }

    fn unlocked(
        &self,
        unlock: impl FnOnce() -> std::result::Result<(), ServiceError>,
    ) -> std::result::Result<(), KeyringProblem> {
        if !self.unlock {
            return Err(KeyringProblem::Locked);
        }
        unlock().map_err(|e| match problem(e) {
            KeyringProblem::Failed => KeyringProblem::Locked,
            other => other,
        })
    }

    /// The secret of the first item with these attributes.
    pub fn find(
        &self,
        attributes: HashMap<&str, &str>,
    ) -> std::result::Result<Option<Secret>, KeyringProblem> {
        let service = self.connect()?;
        let read = |item: &Item| -> std::result::Result<Option<Secret>, KeyringProblem> {
            item.get_secret()
                .map(|bytes| Some(Secret::new(bytes)))
                .map_err(problem)
        };

        let mut found = service.search_items(attributes.clone()).map_err(problem)?;
        if found.unlocked.is_empty() && found.locked.is_empty() {
            // Some services show nothing of a locked keyring.
            let collection = match service.get_default_collection() {
                Ok(collection) => collection,
                Err(ServiceError::NoResult) => return Ok(None),
                Err(e) => return Err(problem(e)),
            };
            if !collection.is_locked().map_err(problem)? {
                return Ok(None);
            }
            self.unlocked(|| collection.unlock())?;
            if collection.is_locked().map_err(problem)? {
                return Err(KeyringProblem::Locked);
            }
            found = service.search_items(attributes).map_err(problem)?;
        }
        if let Some(item) = found.unlocked.first() {
            return read(item);
        }
        let Some(item) = found.locked.first() else {
            return Ok(None);
        };
        self.unlocked(|| item.unlock())?;
        if item.is_locked().map_err(problem)? {
            return Err(KeyringProblem::Locked);
        }
        read(item)
    }

    /// Saves a secret in the default keyring, in place of one with the same attributes.
    pub fn save(
        &self,
        label: &str,
        attributes: HashMap<&str, &str>,
        secret: &Secret,
    ) -> std::result::Result<(), KeyringProblem> {
        let service = self.connect()?;
        let collection = service.get_default_collection().map_err(problem)?;
        if collection.is_locked().map_err(problem)? {
            self.unlocked(|| collection.unlock())?;
        }
        collection
            .create_item(label, attributes, secret.expose(), true, "text/plain")
            .map_err(problem)?;
        Ok(())
    }
}

impl PassphraseSource for VortaKeyring {
    fn passphrase(&self, location: &Location) -> Result<Option<Secret>> {
        match self.lookup(location) {
            Lookup::Found(secret) => Ok(Some(secret)),
            Lookup::NoEntry => Ok(None),
            Lookup::Problem(problem) => Err(Error::PassphraseUnavailable {
                detail: problem.detail().into(),
            }),
        }
    }
}
