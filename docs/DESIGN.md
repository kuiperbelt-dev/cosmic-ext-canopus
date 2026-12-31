# Design

Canopus makes backups with BorgBackup and shows past ones: what a folder held at any backup, the versions of a file, what
changed when. It gets files back. How backups are made: [MAKING-BACKUPS.md](MAKING-BACKUPS.md).

## Read only

The app never writes to a repository itself. The one exception is what a server's own borg may do when it opens a
repository over SSH, below. What enforces the rest:

- `backups-core/src/exec.rs` is the only place that starts programs. What it can start is the enum `Run`: `borg
  --version`, `borg list`, `borg extract`, and the reader helper; besides, `ssh -O exit`, which ends this app's own SSH
  connection, and the system's thumbnailers, which get a copy of one file and never see the repository. A subcommand or
  option of borg cannot be passed as text.
  `clippy.toml` refuses `Command::new` anywhere else.
- The reader helper (`backups-core/helper/reader.py`) opens repositories with borg's shared lock. Locally, every method of
  borg's repository class that writes is replaced by one that refuses. Over SSH, only the calls `negotiate`, `open` for
  reading, `get` and `load_key` are ever sent.
- `tests/safety.rs` compares every file of a repository before and after all operations, and asks the helper to write.

### Locks of others

Borg removes a lock when it sees no process with the lock's number on this computer. A backup in a container or Flatpak has
the same host name and process numbers of its own, so its lock can look dead while it runs. The helper therefore takes
every lock for a living one and never removes any, except those of its own earlier processes: the app started them, saw them
killed, and passes on their exact numbers and when they ended. A lock written after that is somebody else's with the same
number. A dead lock of anybody else is reported as `Error::Busy`; the next backup removes
it, or `borg break-lock`.

This holds for a repository in a folder. On a server, and for the plain `borg` command, borg decides by its own rule.

### What a read leaves behind

In the repository, on the computer or server where it is:

| When | What is there |
|---|---|
| While reading | `lock.roster`, with one entry for this reader. `lock.exclusive/` for a moment at each start and end |
| After reading | Nothing. The time of the repository's folder changes, because the lock files came and went |
| The reader crashed or was killed | Its entry in `lock.roster`, or `lock.exclusive/` if it was at that moment. The next reader of the same session removes both; so does the next borg that runs on the same computer as the reader did, since it sees that the process is gone |
| The SSH connection ended, or the reader behind it was killed | Nothing: `borg serve` on the server notices the end of its input, removes its lock and stops |
| The network went away without a word | The lock stays until the server gives the connection up. That is up to the server's SSH settings (`ClientAliveInterval`) or TCP: about 15 minutes if it was sending, about 2 hours if not. This app holds the lock for less than a second at a time, so the cut must fall into that second |
| The computer with the repository lost power | The entry stays. After the restart, borg removes it when its process number is not in use |

With a repository on a network drive, other computers cannot look at the killed process, so for them its entry stays until
borg runs on this computer again, or until `borg break-lock`. This is the same for `borg list`.

On this computer, borg's own notes about known repositories (address, last time of the list of archives) go to
`~/.local/share/cosmic-ext-canopus/known` and `~/.cache/cosmic-ext-canopus/borg`, apart from the user's. Borg may create an
empty `~/.config/borg/keys`.

### Exceptions, on servers

Over SSH the server's own borg opens the repository, and this app cannot keep it from writing in two cases:

- A backup was cut off at the wrong moment, and the repository's index is behind its data. Borg repairs that the next time
  anything opens the repository, also for reading. No backup data is touched.
- It sees no process for a lock. It removes that lock, as above.

`borg list` over SSH does the same. So a repository behind SSH (`Location::is_remote`) is not opened before the caller says
`Session::allow_ssh`; until then the answer is `Error::SshNotAllowed` and nothing is started. The window
calls it for the repository the user imports or opens. In a folder the helper stops
with `Error::NeedsRecovery` in the first case, and changes nothing. The plain `borg` command does both everywhere.

### Keeping out of the way of backups

The user never has to think about when to open the app. Another program having the repository is a normal state.

**Holds.** Borg waits one second for a lock unless told otherwise, Vorta does not tell it otherwise, and it tries every 0.2
seconds (`borg/locking.py`, `Lock.acquire`). So after every release the lock stays free for 0.3 seconds at least, and a
hold should be half a second at most. A hold lasts from taking the lock until it has been free for 0.3 seconds without a
break, so a release and a new take in quick succession count as one; once it is as old as its budget, the next take waits
the gap out. Every hold is measured. The lock is kept over
requests for 0.3 seconds, each request is meant to take 0.15, and after a hold of 0.45 seconds or more both are halved and
the gap grows, to 2 seconds at most. Eight holds of 0.4 seconds or less give a step back (`pace.rs`).

**Slow openings.** When holds stay long with the requests at their smallest, or one passes 0.8 seconds, opening alone is
too slow (a large index, a slow disk or server). Then each opening serves one request, is followed by three times as long
free, 2 seconds at least, and none is made in the minutes a backup is due. A borg that starts at the beginning of an
opening longer than its one second of patience still fails; spacing the openings only makes that rare.

**While a backup runs** every call waits, for as long as it takes, trying after 0.7, 1.5, 3 and then every 5 seconds.
Cancel ends the wait. What was read stays usable. The window says so after 1.5 seconds. When nothing but the lock files of
a folder repository changes for 35 minutes (borg writes a checkpoint every 30), the window says that a lock seems to have
been left behind; the next backup clears it. On a server the files cannot be seen, so this is never said there.
`Session::set_patience` makes `check` and `read_file` give up with `Error::Busy` instead, for the command line.

**Sleep.** A computer that sleeps during a hold would leave the lock on a server until the server gives the connection up.
So while a repository is open, the window holds a logind delay inhibitor. On `PrepareForSleep` it lets go: no new opening,
the request under way ends, the helper releases and ends, and the shared SSH connection is closed; then the inhibitor is
closed. This takes three fifths of `InhibitDelayMaxUSec` at most, 3 seconds as logind comes; a helper whose request is
not done after two thirds of that is stopped. Calls wait, and after waking go on with a new connection, with the whole time
for a server that is away. A plain `borg` command that is running is not stopped; over SSH it loses its connection and its
call fails. Without logind nothing of this happens.

The key is made from the passphrase while the lock is free, and attributes of extracted files are set without it. The
helper lets go by itself when the time of a hold is up or no request comes. When the app does not take an answer, because
it was stopped or hangs, the lock is let go after 0.3 seconds of waiting and the answer stays in memory. To give its lock
up, borg needs the exclusive lock for a moment. When another program has that one, the helper tries for two seconds, every
0.05 seconds. Then it ends: borg does not wait for the lock of a dead process. A `borg serve` on a server ends with its
connection in the same case.

The repository's own index, which takes longer to load the larger the repository is, stays in memory until a backup writes
a new one. On a server it is loaded at each opening.

### When a backup is due

From Vorta's schedule, read again at each opening of backups imported from it: an interval counts from the end of the last
backup, a daily time is one of this computer's. A schedule of "off" means by hand. Without a schedule, the last nine archives
give a rhythm when seven steps of ten are alike. By hand, or with no rhythm, nothing is due (`due.rs`).

The long reading of archives pauses around each due time, from a minute before it until a new transaction is in the
repository, or four minutes after without one. A pause takes at most a fifth of the time between two backups, so with
backups every few minutes it is shorter and reading still gets on. The listing before it, previews and restores do not
pause, unless openings are slow. On a server a new transaction cannot be seen, so each pause lasts its full time.

### What is recorded

The system log gets a line for each finished backup and cleanup, with counts and durations, and one for each problem.
With `KUIPERBELT_LOG=debug`, each reading too: how many archives, how long, how many holds, the longest, how many waits
and how long. Never names or addresses.

## Readers

**Borg's own modules** are the normal way: a Python process that imports borg, with a small line protocol over pipes. It
is used only with borg versions it was tested with (`TESTED` in `link.rs`). It fetches and decrypts pieces of data; Rust
does the rest.

Tested, and so accepted: **borg 1.4.4 and 1.4.5**. Its modules are not a stable interface, so another version has to pass the test
suite before it is added to `TESTED`.

**The plain `borg` command** can read with other versions of borg from 1.2 on. The window never turns to it by itself
(the runner's restore test does, since nobody is there to ask): when
the helper does not start, it is tried once more, then the answer is `Error::ModulesUnusable` with the reason, and nothing is
read or indexed until the caller says `Session::use_command`. Its limits:

- borg's own rule for locks applies, so it can remove the lock of a backup that runs in a container
- each archive is read in full, and borg holds its lock for as long as that takes, so a backup that starts then can fail
- names that are not UTF-8 show question marks and can be extracted only with their folder
- a file changed without a new size, time or permission is not seen as changed
- of a file with several names, the first becomes a file of its own when extracted from a backup read this way
- reading one file takes as long as borg needs to go through the archive's file list

## SSH

Borg can end a connection without passing on what SSH said last. When a server seems to be away, SSH is run once by
itself, so that a refused key or an unchecked host key is told as that each time.

`ssh` runs without questions (`BatchMode`), gives up connecting after 10 seconds, and a silent connection after about 20. Then
the shared connection is ended. A server that was reached before is tried again over a new one, at once, then after 1, 2, 4
and 8 seconds and every 15 from then on; after two minutes without success that is an error. A server never reached is an
error at once. The plain `borg` command does not try again. `Cancel` does not wait for that: it ends
the reader and the connection within a few seconds.
A connection holds no lock until a repository is opened over it, so the next one is prepared ahead: opening again is quick.

All of a session goes through one SSH connection (`ControlMaster`), so that a firewall which counts connections does not shut
this computer out, and the backups with it. The options are given on the command line; the user's SSH settings are read and not
changed. The socket is in a new folder in `$XDG_RUNTIME_DIR` that only the user can open, or in `/tmp` without one. The
connection is ended with the session, and by SSH itself 60 seconds after its last use if the app was killed. An SSH command
of the user's own gets the options for sharing and for these limits if its program is called `ssh`; options in it win. Another
program has its own limits or none, and only `Cancel` ends a wait for it.

### A server picked in Files, and a key of the app's own

A folder of a server that Files connected (below `$XDG_RUNTIME_DIR/gvfs`) becomes the SSH address, and Borg talks to
the server itself (`backups-plan/src/network.rs`). Other connected shares are told apart and not used.

Where a server asks for a password, the app can make a key for that place, in its own data (`ssh-keys/`, mode 0600),
never in `~/.ssh`. It signs in once with the password and adds the public half to `~/.ssh/authorized_keys` there, as
`restrict,command="borg serve --restrict-to-path FOLDER"`. Lines that are there stay; a file that cannot be read is
left alone. The password reaches SSH through `SSH_ASKPASS` and a named pipe in a private folder: never in arguments,
environment or files. The host key is checked strictly for this, and only a question about that server is answered. With
such a key SSH offers no key of an agent, and a key that the server no longer takes is an error, never a question.

A gvfs folder that is dead (its program gone, every access `ENOTCONN`) is repaired when the app needs it
(`backups-plan/src/gvfs.rs`): that one mount is taken away, only when `mountinfo` says it is gvfs's, and
`gvfs-daemon.service` is restarted. A folder that answers is never touched.

## Index

An SQLite file per repository in `~/.local/share/cosmic-ext-canopus/index`, readable only by the user. It can be deleted at
any time and is built again. The passphrase and file contents are never in it; names, sizes, times and owners are.

Archives of different computers or profiles in one repository are kept apart as series: the same host, and the same name
without its date. Versions and changes are within one series.

- **One row per version of a file**, with the numbers of the first and last archive that have it. A backup that changed 2,000
  of a million files adds about 2,000 rows.
- **The newest archive first, then older ones.** Each is compared with its indexed neighbor. Borg stores an archive's file
  list in pieces that archives share when nothing in them changed. The index remembers the pieces of the two archives at its
  ends, so only pieces that differ are fetched and read.
- **What an archive costs** goes by the pieces that differ, about 700 names each, not by the number of files. Changed rows are
  visited in the order they have in the file. In any other order, an index larger than SQLite's memory of 32 MB is read
  and written many times over.
- **Where borg's own entry of a version is** (for extracting) is noted when the version is new and when it ends. In between, the
  pieces of the newest archive tell it, so rows that did not change are not written.
- **The newest archive of all is read at the usual priority**, since nothing can be shown before. From then on the thread that
  reads has the lowest processor priority and uses the disk only when nobody else does. The helper and borg keep the usual
  priority, whoever starts them: a process that holds borg's lock and waits for its turn keeps a backup out. With the plain
  `borg` command the thread stays at the usual priority too, since borg holds its lock until it is read.
- **Changes are counted for every folder up to the top** when an archive is added, so a timeline is one lookup.
- **An archive that another program removes** leaves the index: rows that only it had are deleted, and the archive after it
  is compared with the one before it. A renamed archive keeps its rows.
- **An archive dated between indexed ones** starts its series again.
- Each archive is one transaction. A stop loses at most the archive that was being read.
- Archives with `.checkpoint` in their name are left out.
- **An archive that is deleted while it is read** is `Error::NoSuchArchive`, and leaves the index. When data is not there,
  the list of archives is read again before anything is called damaged.

What a file is compared by: contents, size, time to the nanosecond, permissions, owner, extended attributes, flags. A folder
whose only change is its time does not count as changed.

## Extracting

Into an empty staging folder, never over anything. What fails is named in `Extracted::failed`. A file that could not be
written in full is removed again, by the file itself and not by its name; `left` says whether anything of a failed entry is
there. Names that differ only in case, on a disk that ignores it: the first one is extracted, the others fail. Two such
folders do not become one. The plain `borg` command replaces the first by the second and says nothing, so its result is
compared with the index afterwards, and both files are reported as failed.

## Passphrase

From a `PassphraseSource` to borg through a pipe (`BORG_PASSPHRASE_FD`). Never in arguments, environment, files or logs. The
helper keeps the key while it runs, at most two minutes after the last request. It leaves no core dump, and other programs of the user
cannot look into it. When another repository is at the place than before, it ends, and the next one asks for the passphrase.

## Restoring

`backups-restore` plans, extracts into a private staging folder on the disk the files go to, then moves them into place.

- Moves never overwrite (`renameat2` with `RENAME_NOREPLACE`). Keeping both is the default; identical files are skipped.
- A replaced file goes to the Trash first. When it cannot, it stays and that item fails. Nothing is deleted.
- Extracted files are written out to disk (`syncfs`) before the first one moves. The note in the Trash and a journal
  line saying what is about to happen are synced before each move, and both folders after it. At the next start a move
  without its second journal line is decided by what is on the disk: by inode, or by size and time where numbers
  change at each mount. While that disk is away, the app says that it cannot tell.
- Folders made on the way are for the user alone until they get the permissions the archive has for them.
- A disk that cannot rename without overwriting (NFS among them) is said to be one before anything is extracted.
- Only what the extractor says is left of a failed file is removed. On a disk that ignores case, the second of two names
  is extracted again by itself and put under a new name, and the report says so.
- Below the folder being restored into, no link is followed. Names such as `..` from an archive are refused.
- Restored files belong to the user who restores them; owners in the archive are not applied. Set-user-ID and
  set-group-ID bits are taken off files. Folders keep set-group-ID.
- Staging folders are named `.backups-restore-*` and noted in the app's data folder. One left by a crash is removed at
  the next start, only when its note and the marker inside agree. The note stays while the disk is not mounted.

## Another computer's home

`backups-restore/src/home.rs` finds the home folders of an archive (below `home/` and `var/home/`) and holds the one list
of what is never brought, each with its reason. `Target::Moved` maps one folder of the archive to one on this computer;
what is outside it goes where it was. Below the new home a link to a folder is neither followed nor replaced.

A folder that is not here yet is planned file by file when something in it is left out, or when it holds more than one
part. Such a plan (`Plan::in_parts`) is extracted and put in place a part at a time, 512 MB or 20,000 files each, with one
journal for all of it: after a stop, what came is in place and is planned as the same. A file that would be replaced by
one with the same bytes stays.

The journal of such a plan begins with its key: the archive, the old home and the new one. A run with the key of one that was
cut off goes on in its journal, also after the app was closed or killed, and so does one that gets what failed
(`Plan::goes_on`). Undo then takes back all of them. A run after one that came to its end starts a new journal.

A folder that is here is never replaced by a file or a link, and a folder that has to come in pieces does not replace a
file: both are listed as not brought. Of a folder below `/home` that is only the way to others (`/home/company/ada`), the
homes are those a level deeper.

## Backups as folders

`cosmic-ext-canopus-browse` shows the backups of one repository as a read-only file system (FUSE, through `fusermount3`),
one folder per backup. The window starts it for "Show in Files" and opens the folder with the desktop's file manager.

`borg mount` keeps a shared lock on the repository for as long as it is mounted, and every backup fails or waits
meanwhile. This one holds the lock only as the reader does: under half a second at a time, with pauses, and not at all
while a backup runs.

- **Names, sizes, times** come from the index. Looking around needs no borg, no disk and no passphrase.
- **New and deleted backups:** it reads them into the index itself, when borg has written to a repository in a folder,
  and every 2 minutes from a server while the folders are used.
- **Sleep:** it lets go of the repository before the computer sleeps, as the window does (`backups_plan::sleep`). Reads
  that wait, and those that come until it wakes, fail at once: a program that waits in the kernel may keep the computer
  from sleeping.
- **A failed read** is said in a notification, each reason once in 10 minutes.
- **Thumbnails:** the mount is of type `fuse.rclone`, which COSMIC Files takes for remote. In a local one it reads every
  picture of an open folder.
- **Without borg's Python modules** whole files come from the `borg` command, one at a time, 256 MB kept at most; a
  larger file does not open. Only where the person agreed to the command in the window: it holds the repository for a
  whole file or list, and a backup that starts meanwhile can fail. The window passes the agreement on as
  `--plain-agreed`, which also reaches a program that is running already, through a file beside its folder.
- **Attributes:** the `user.` ones and access lists, looked up in the repository only for entries that have them. Other
  attributes, file flags and device numbers are not shown.
- **Contents** come from the repository in borg's pieces, in memory only (up to 128 MB). Reading ahead of a file that is
  read in order, and of small neighbors, makes up for the pauses. While a backup runs, a read waits for up to 120
  seconds, attributes for 10, then it fails, and so does whatever comes in the next 10 seconds: the kernel and programs
  ask again, one after the other.
- **Place:** `$XDG_RUNTIME_DIR/cosmic-ext-canopus/browse/Backups`; another repository at the same time is `Backups 2`.
  Folders are named `2026-12-24 18.00`, in local time. With several series there is a folder for each.
- `.by-id/<number>` in there, which no listing shows, is a link to a backup's folder, for the window.
- Folders that are only the way to the chosen ones are left out. Set-uid and set-gid bits are left out.
- **It ends** after 15 minutes without use, when the compositor goes (it keeps a silent connection to it), when the disk
  goes, and when told. A program that has its working folder in there counts as use. When it is killed,
  `fusermount3` may leave the mount behind, where every access fails at once; the window clears it when it starts, and
  so does the next "Show in Files".
- **Passphrase:** the window hands it over through a pipe. It stays in the process's memory, which no other program of
  the user may read and which is in no core dump.
- A file with damaged pieces does not open. The kernel turns every failed read into "input/output error", so the
  repository is opened, and a wrong passphrase noticed, when the first file is opened.

## Importing

`backups-import` copies the other program's database to a private folder and reads the copy. Exclusions are shown, not
applied. Of extra borg arguments only `--remote-path` is passed on: any other could change what borg does.

