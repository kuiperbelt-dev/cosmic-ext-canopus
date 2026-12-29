//! The recovery key, which is the passphrase.

use std::fmt::Write as _;

use backups_core::Secret;
use zeroize::Zeroizing;

use crate::settings::random_bytes;
use crate::{APP_NAME, Set};

/// 32 random characters (160 bits, without look-alikes) in groups of four.
pub fn new_key() -> Secret {
    // Crockford's base32 has no I, L, O or U.
    const LETTERS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let random = Zeroizing::new(random_bytes::<32>());
    let mut key = Zeroizing::new(Vec::with_capacity(39));
    for (i, b) in random.iter().enumerate() {
        if i > 0 && i % 4 == 0 {
            key.push(b'-');
        }
        key.push(LETTERS[(b % 32) as usize]);
    }
    Secret::new(key.to_vec())
}

/// What to keep in a password manager or a file: name, place, key, how to open the backups, and the exported key.
pub fn recovery_note(set: &Set, key: &Secret, exported: Option<&str>) -> Zeroizing<String> {
    let computer = set.hosts.last().map_or("", String::as_str);
    let place = match &set.place.disk {
        Some(disk) => format!("the disk {}, folder {}", disk.label, disk.folder.display()),
        None => set.place.location.url.clone(),
    };
    let mut note = Zeroizing::new(String::with_capacity(4096));
    let text = std::str::from_utf8(key.expose()).unwrap_or_default();
    let _ = write!(
        note,
        "{APP_NAME}: recovery key\n\n\
         Computer: {computer}\n\
         Place: {place}\n\
         Recovery key: {text}\n\n\
         If this computer is lost: install {APP_NAME} on another one, choose \u{201c}Bring files from an old \
         computer\u{201d}, pick the place and type the key. To only look through the backups, choose \u{201c}Use \
         earlier backups\u{2026}\u{201d}.\n\
         With borg alone the key is the passphrase: borg list PLACE\n"
    );
    if let Some(exported) = exported {
        let _ = write!(
            note,
            "\nThe repository\u{2019}s key, for `borg key import`, should the one in the repository be lost:\n\n{exported}\n"
        );
    }
    note
}
