//! How a passphrase gets here. It goes on to borg through a pipe, never in arguments, environment or logs.

use std::fmt;
use std::fs::File;
use std::io::Read;
use std::os::fd::OwnedFd;
use std::sync::Mutex;

use zeroize::Zeroizing;

use crate::{Error, Location, Result};

/// A passphrase. Prints as `Secret(..)` and is wiped from memory when dropped.
#[derive(Clone)]
pub struct Secret(Zeroizing<Vec<u8>>);

impl Secret {
    pub fn new(bytes: impl Into<Vec<u8>>) -> Self {
        Secret(Zeroizing::new(bytes.into()))
    }

    pub fn expose(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Secret(..)")
    }
}

/// Where passphrases come from. Asked each time a reader process starts, so it may be called more than once and from
/// any thread. It may block, for example while the user unlocks the keyring.
pub trait PassphraseSource: Send + Sync {
    /// `Ok(None)`: there is none for this repository, which is right for one without encryption.
    /// `Err(Error::PassphraseUnavailable)`: it cannot be read now, such as when the keyring is locked. Never report a
    /// locked keyring as a missing passphrase.
    fn passphrase(&self, location: &Location) -> Result<Option<Secret>>;
}

/// For a repository without encryption.
pub struct NoPassphrase;

impl PassphraseSource for NoPassphrase {
    fn passphrase(&self, _: &Location) -> Result<Option<Secret>> {
        Ok(None)
    }
}

/// A passphrase already in memory, such as one the user typed.
pub struct Fixed(pub Secret);

impl PassphraseSource for Fixed {
    fn passphrase(&self, _: &Location) -> Result<Option<Secret>> {
        Ok(Some(self.0.clone()))
    }
}

/// Reads the passphrase from an open file descriptor, once, up to the first line end.
pub struct FromFd(Mutex<FdState>);

enum FdState {
    Open(OwnedFd),
    Read(Secret),
}

impl FromFd {
    pub fn new(fd: OwnedFd) -> Self {
        FromFd(Mutex::new(FdState::Open(fd)))
    }
}

impl PassphraseSource for FromFd {
    fn passphrase(&self, _: &Location) -> Result<Option<Secret>> {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let FdState::Open(fd) = &*state {
            let fail = |e: std::io::Error| Error::PassphraseUnavailable {
                detail: e.to_string(),
            };
            let mut text = Zeroizing::new(Vec::with_capacity(4096));
            File::from(fd.try_clone().map_err(fail)?)
                .take(4096)
                .read_to_end(&mut text)
                .map_err(fail)?;
            let end = text.iter().position(|b| *b == b'\n').unwrap_or(text.len());
            *state = FdState::Read(Secret::new(&text[..end]));
        }
        match &*state {
            FdState::Read(secret) => Ok(Some(secret.clone())),
            FdState::Open(_) => unreachable!("read above"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn a_descriptor_is_read_once_and_remembered() {
        let (read, mut write) = std::io::pipe().unwrap();
        write.write_all(b"open sesame\nmore").unwrap();
        drop(write);
        let source = FromFd::new(read.into());
        for _ in 0..2 {
            let secret = source.passphrase(&Location::new("/x")).unwrap().unwrap();
            assert_eq!(secret.expose(), b"open sesame");
        }
    }

    #[test]
    fn a_secret_does_not_print() {
        assert_eq!(format!("{:?}", Secret::new("open sesame")), "Secret(..)");
    }
}
