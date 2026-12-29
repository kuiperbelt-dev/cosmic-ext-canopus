//! A repository behind a real SSH server: one of its own, on this computer, with keys made for the test.

#![allow(clippy::disallowed_methods)]

mod common;

use std::time::Duration;

use backups_core::Cancel;
use common::*;

#[test]
fn a_dead_connection_is_given_up_and_made_anew() {
    let w = world();
    let server = Server::start(&w);
    for plain in [false, true] {
        let session = w.session_at(server.location.clone(), backups_fixture::PASSPHRASE);
        if plain {
            session.use_command("a test").unwrap();
        }
        session.check(&Cancel::new()).unwrap();
        // By then it has let go of the lock, which the server would keep otherwise.
        std::thread::sleep(Duration::from_millis(1000));
        server.freeze();
        // It tries once more by itself. Canceled when it takes too long, and that is an error then.
        let cancel = Cancel::new();
        std::thread::spawn({
            let cancel = cancel.clone();
            move || {
                std::thread::sleep(Duration::from_secs(45));
                cancel.cancel();
            }
        });
        session.check(&cancel).unwrap();
    }
}
