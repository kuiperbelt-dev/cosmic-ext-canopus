//! What `status.json` says while a backup runs.

mod common;

use common::*;

#[test]
fn a_set_without_encryption_is_backed_up() {
    let mut rig = Rig::new();
    rig.edit(|set| set.unencrypted = true);
    let status = rig.now();
    assert!(
        status.last_good.is_some(),
        "{:?}",
        status.troubles().collect::<Vec<_>>()
    );
}
