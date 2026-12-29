//! `make-fixture FOLDER`: makes the made-up files and backups in a new folder.

// The fixture does not build on backups-core, whose tests build on it.
#[path = "../../backups-core/src/say.rs"]
mod say;

fn main() {
    let Some(dir) = std::env::args_os().nth(1).map(std::path::PathBuf::from) else {
        say!("usage: make-fixture NEW-FOLDER");
        std::process::exit(2);
    };
    if dir.exists() {
        say!("{} exists already", dir.display());
        std::process::exit(2);
    }
    let f = backups_fixture::Fixture::create(&std::path::absolute(dir).unwrap());
    answer!("repository  {}", f.repo().display());
    answer!("files now   {}", f.live().display());
    answer!("passphrase  {}", backups_fixture::PASSPHRASE);
}
