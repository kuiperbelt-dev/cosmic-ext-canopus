# Making backups

How backups are made. Adds to `DESIGN.md`.
Facts about borg marked (p) were tried on 2026-12-25 with 1.4.4 and throwaway repositories; the rest is from its manual,
source or changelog.

Terms: a **set** is one folder list, one place, one schedule. 0.1.0 has one set; the file holds a list. The **runner** is
`cosmic-ext-canopus-run`, the only program that writes to a repository. The window and the applet never do.

## 1. First run

Two pages. Nothing is written before the button of page 2.

**Page 1, "Back up this computer"** One list, one click goes on:
- each plugged-in USB disk: `Field Disk · 1.8 TB free`
- `On the network…`: a page of its own. `Choose in Files…` picks a folder of a server that Files connected (an `sftp://`
  one becomes its SSH address; shares are refused; a dead folder of connected servers is repaired first, after a question
  where that disconnects), or an address and folder are typed (`user@host:port` for another port). "Connect" runs
  `Session::check`: "not there" is the good answer. A server that refuses this computer is asked for its password once,
  and gets a key of the app's own for that folder; the Overview offers the same when a server refuses later
- `Another folder…`: the folder chooser. A folder on the home folder's own disk works, and page 2 warns of it
- `Import from Vorta` for each profile found
- `Use earlier backups…` (an address and the passphrase, or a chosen folder), then "Continue these backups" or "Just look at them"

Every page reached from another has the way back at the top left, beside its title; Escape goes back too.

In a disk or folder the repository is a new subfolder `Backups-<computer>`. Where borg's files are there already, the
page `There are already backups here` comes instead. It also comes where only another computer's `Backups-<name>` folder
is there, with "Start new backups instead".

**Page 2, the last step** (`Ready for the first backup`), filled in, all of it changeable later:
- what is backed up with its size and `Exclude…` (the switches of section 7), an arrow, the place and `Change…`. Sizes
  count up while the page is open; starting does not wait for them
- `Back up: Every hour`; encrypted always, for a new place
- the recovery key of a new place, in a box that stands out until it is copied and confirmed, or saved to a file
- `Start the first backup`. With the key not saved it asks first: `Copy`, `Save to a file…`, `Start anyway`
- the panel applet is turned on where there is a panel; Settings turns it off
- "Past versions" is added to the right-click menu of Files (`docs/PAST-VERSIONS.md`); Settings takes it out

### Going on with earlier backups

The backups are opened first, which needs their key (Vorta's saved one where Vorta backs up there). Then the page says
whose they are, how many, and when the last was made; of several computers this one's is chosen first. `Continue these
backups` is page 2 with that history: our archives join the chosen series. `Just look at them` writes nothing.

- A set of this app's that is still in the settings for that place comes back as it is, with its id.
- Else the set is new, with a new id. Archives made before, by another computer, another program or this app before it
  was installed again, are not "ours": they are never removed, counted or renamed. Only the new set's archives are thinned.
- Where another program is set to back up to the place, page 2 names it, and the runner waits while it is (`Held`).

**One secret.** The recovery key is the passphrase: 32 random characters from the system (160 bits, base32 without
look-alikes) in groups of four. After "Start backing up" it is put in the keyring and read back before anything else happens. A second key beside
the passphrase would need borg's key exchanged twice, with a state in between that opens with neither. The encryption is
`repokey-blake2`, so borg's own key is in the repository. The runner also keeps `borg key export` in the app's data folder.

**Keeping it.** Copied text is a note for a password manager: name, address, key, how to open, and the exported key if
there is one (needed for `keyfile` repositories, whose key is only on this computer). It is marked secret for clipboard
managers and cleared after a minute. A file is read back and compared; a place inside the backed-up folders or on this disk
is refused with `Choose a place outside this computer`. Until one of the two is done, the Overview has the row
`Recovery key not saved · Save…`. No pasting back. Settings has the same two buttons for good.

### Coming from Vorta

1. `Import` opens the past backups, as now. Vorta goes on making backups, and the Overview says `Vorta currently backs up this computer` (see The large line).
2. `Switch from Vorta…` on the Overview shows page 2 with Vorta's folders, rules, compression, schedule and keeping. What
   cannot come over (commands before and after) is listed. Button: `Switch`.
3. While Vorta's schedule for this place is on, page 2 and then the Overview say `In Vorta: Schedule, then Manual only`,
   with `Open Vorta`. The app reads Vorta's settings every few seconds while that shows, and goes on by itself. It never
   writes them: Vorta keeps its schedule in memory and would not notice.
4. The runner makes the first backup. It reads every file once, because borg's file cache is Vorta's own.

**Who writes** is `maker` in the set: `Us` or `Other(Vorta)`. With `Other` the runner ends at once. With `Us` it reads Vorta's
settings before each run; a schedule that is on for the same place gives the state `Held`: `Vorta uses the same backups. In Vorta: …`,
with `Open Vorta` and `Use Vorta`. When the settings are gone, Vorta is gone. When they cannot be read, two or more
new archives of this computer that are not ours since the last run count as "on".

**Names.** The app's ID, `dev.kuiperbelt.Canopus`, is in the desktop files, metainfo, icons and bus names. Folders, systemd
units and the keyring's `application` have the package's name, `cosmic-ext-canopus`. Up to 0.1.0 the ID was another one:
hidden desktop files under it (`res/before`) keep a pin in the dock and the applet in the panel working until 0.4.0, and the
applet puts its new name in the panel's list. The hash of the machine id begins with `cosmic-ext-canopus` for good: another
text would make every set look like another computer's.

**Vorta's old archives** are never removed. `Remove older backups…` is not built yet.

**Back again:** Settings, `Backups made by`: `Vorta`. A running backup is stopped at a checkpoint, `maker` changes, and the
message `Vorta makes the backups now` has `Undo`; while Vorta's schedule is off the Overview says so, with
`Open Vorta`. When Vorta removes old archives without a prefix it also says
`Vorta also deletes old backups made by Canopus. Check how many it keeps.`.

## 2. The engine

One run, in this order. Any step can end it; what was finished stays.

| Step | Command (all with `--log-json --lock-wait 5`; the runner tries again for 10 minutes) | When |
|---|---|---|
| Make the repository | `init --encryption repokey-blake2`; on a local disk then `config additional_free_space 2G` | only for a set whose repository was never made |
| Keep a copy of the key | `key export` to standard output | once, and after an import |
| Back up | `create --json --list --filter=E --progress --exclude-caches --exclude-if-present pyvenv.cfg --exclude-from FD --compression zstd,3 --checkpoint-interval 900 URL::NAME ROOT…` | due |
| Read the list | `list --json` (exists as `Run::ListArchives`) | after each `create` |
| Check | `check --verbose --repository-only --max-duration 600`; `check --archives-only --last 1` | section 6 |
| Remove old ones | `delete --list URL::NAME NAME…` | once a day, after a good backup; again after the next one until it worked |
| Free the space | `compact` | once a week, after a removal |
| Delete what the user picked | `delete --list URL::NAME NAME…`, then `compact` | at the next tick, due or not (section 5) |

- **`delete` by name, not `prune`.** Our own function picks what goes, so the preview and the removal are the same list, and
  no pattern can match somebody else's archive. `borg delete URL` without a name means the whole repository (p: it asks, and
  with no input it stops), so the type cannot hold an empty list, and `BORG_DELETE_I_KNOW_WHAT_I_AM_DOING` is never set.
- Rules go in through a descriptor (p), so they are not in the process list. Borg reads them as text, so a rule that
  is not UTF-8 or holds a line end is left aside, and what it names is backed up. Roots are absolute and never contain `/./`,
  which borg takes as a cut mark. Rules have no leading slash.
- **A chosen folder is always in.** One that is a link is given to borg as what it points to; the settings keep the chosen
  path. A rule, an excluded group or a tag that would exclude a chosen folder does not hold in that folder; all others do.
  Borg's options for tagged folders cannot spare a root, so when a chosen folder is tagged, the tagged ones that the last
  measurement found are named one by one. A chosen folder inside another is a root of its own only when borg does not
  come to it anyway: it would be in the archive twice.
- No `--one-file-system`: it would exclude Btrfs subvolumes without a word. Instead each run excludes what is
  mounted below the roots over a network or FUSE (from `/proc/self/mountinfo`), and the repository's own folder. Borg does
  not touch an excluded folder, so a dead mount cannot hang it. They are listed under Exclude as `Network folders`.
- The environment is the reader's, with one difference: `BORG_UNKNOWN_UNENCRYPTED_REPO_ACCESS_IS_OK=no`, unless the set was
  imported unencrypted. With `yes`, borg backs up in the clear to an unencrypted repository put in the old one's place (p).
- `ssh` also gets `-o IPQoS=cs1`, background traffic. `BatchMode` and the time limits stay.
- **Borg 1.4 is needed to make backups** (the package asks for it). 1.2 returns only 0, 1 and 2, so causes would have to be
  read from message ids, and before 1.2.5 it accepts forged archives (CVE-2023-36811). With 1.2 the app browses and says
  `Making backups needs BorgBackup 1.4`. A server may have 1.2 or 1.4. Borg 2 is refused. Ubuntu 26.04 has 1.4.4 and
  Debian 13 has 1.4.0. Ubuntu 24.04 and Pop!_OS 24.04 have 1.2.8, so the package brings a borg for them (below). Debian 12
  (1.2.4) is too old.
- **The package's own borg** is in `/usr/lib/cosmic-ext-canopus/borg`, built by `scripts/own-borg.sh` from the source
  release, with modules for Python 3.12. It is used wherever that Python is, before any `borg` on PATH: its version is
  one the reader was tested with. It is not on PATH itself. The package needs either it or the system's borg 1.4, so an
  upgrade to 26.04 brings that in. Other programs may use the same repository with borg 1.2, by turns (p: 1.2.8 and
  1.4.5, both ways, with `check --verify-data`). Fixes in borg reach these systems only with a new version of this package.
- **Two borg faults fixed only in 1.4.6rc1**, so present in every version above (seen in the source of 1.2.8, 1.4.0, 1.4.4):
  - Files cut short without a word (#10565): only with the `fixed` chunker, on short reads. The runner never passes
    `--chunker-params` or `--read-special`, also not from an import. The default chunker reads on until the end.
  - A signal during a read drops that file (#10617). Borg does not save an archive after SIGINT, only the checkpoint, which
    never counts as a backup; the next run reads the file. The runner sends SIGINT only to end a run, and never SIGUSR1
    or SIGINFO to ask for progress.
  The restore test is no answer to either: 20 files would show such a fault only by luck.

### Results

| Code | Meaning here |
|---|---|
| `create` 0 | Good, once the archive's id is in a fresh list |
| `create` 1, 100 to 107 | Good with files not read: those with status `E`, counted and listed. 107 is for a root that went while borg started (p: an empty archive is still made); the look afterward finds it |
| `create` 2 | Not known. After a stop we asked for it is `Stopped` (p: the message is a plain `Error`). A full disk also comes as 2 without a message id (p), so free space is measured afterward |
| `delete` 1 | A name was not there (p). Harmless |
| `check` 1 | **Damage**, not a warning (p). Any code but 0 from `check` is bad |
| 13, 14, 52, 73, 80 to 87, 90 and up | As in `command.rs`; 14 is a new `Error::Full` |
| 128 and up | A signal; everything since the last checkpoint is sent again |

### What can go wrong

`T` is the text on the Overview and in the applet. No text means it is not shown.

| What | The program by itself | The person sees |
|---|---|---|
| Stop, logout, shutdown | One SIGINT: borg writes a checkpoint and ends, in 1.3 s with 900 MB (p). After 60 s SIGTERM. SIGTERM first would lose the work since the last checkpoint (p) | T `Stopped. Next: 3:00 PM` after Stop; otherwise nothing |
| Cut off | Checkpoints are not backups: never counted, never shown. What was sent is not sent again. Ours are removed once a newer full backup exists | Nothing |
| Lock left behind by our own borg, or before the computer started | The runner notes each borg it starts (`started.json`). Borg removes the lock (p) | Nothing |
| Lock with this computer's name whose process is not seen: a Flatpak, a container, or a program that crashed | Borg would remove it (p), so no borg is started while it is there. Waits 10 minutes, then at the next try. It counts as left over once the computer was started again. Locks for reading (`lock.roster`) are left to borg | T `The backups are locked. If no other program is using them, restart the computer` |
| Lock of another program or computer | Looks every few seconds for 10 minutes, then at the next try; Stop ends the wait. Never breaks it (p: borg keeps it for ever) | T `Another program is using the backups`. After a day: `The backups have been locked since Mar 9` |
| Server away | Ends within 30 s. Tries again after 5, 10, 20 and 40 minutes, then hourly | T after 3 tries: `The server does not answer`, with `Try again` |
| Server refuses | No repeat before the next due time | T `The server does not let this computer in` |
| Server's host key unknown or changed | No repeat before the next due time | T `The server’s identity could not be checked`, with `Details` (SSH's line) |
| USB disk not there | Looks every 5 minutes, starts when it is. Found by the file system's id, whatever it is mounted as | T `Plug in Field Disk`. After 7 days one notification: `Plug in Field Disk` |
| Another disk or repository at that place, or the disk is there and the repository is not | Nothing is written unless the repository's id is the known one. In a folder the id is read before borg asks for a passphrase | T `These are not your backups`, with `Choose the place…` |
| Backup disk full | Gives up the 2 GB reserve (p: with it, `delete` is refused too), removes what is due anyway, runs `compact`, takes the reserve again, tries once more. The same on a server, which has no reserve | T `The backup disk is full`, with `Keep fewer backups…`. While something holds removing up, that is said first, with its button, and `Keep fewer backups…` is not offered: it would change nothing |
| This disk full | Less than 1 GB free where borg's cache is: does not start | T `This computer's disk is full` |
| On battery | Waits. Runs anyway when the last good backup is a day old and the charge is over 30% | T `Waiting for power` |
| Metered network, set on a server | Waits; a switch in Settings allows it. `Back up now` always runs | T `Waiting: metered network` |
| Sleep in the middle | A logind delay inhibitor, as in `sleep.rs`. SIGINT; after three fifths of the delay SIGTERM, which closes SSH, so that no lock stays on the server. Goes on at the first tick after waking. On mains power automatic sleep is held off, the user's own is not | Nothing |
| Started twice | One `flock` for all writing. The second ends with 0. `Back up now` during a run joins it | Nothing |
| Clock put back | A last run in the future counts as "due now" | Nothing |
| Clock ahead | Keeping counts backups, not ages, so nothing expires. While our newest archive is dated over a day from now, nothing is removed. One that is not to count (`not_counted`) stays, and the rule goes on as if it were not there. The last good backup is never removed, also when others are dated later | T `Old backups are kept: one is dated Mar 10, 2036`, with `Don't count it` |
| Removing old ones fails | Tried again after the next backup | T `Old backups could not be removed` |
| The rule was changed, over half would go, and nobody said yes | Removes nothing until then | T `35 old backups wait to be removed`, with `Remove` |
| File changes while it is read | Borg keeps what it read and warns; the next backup has it whole | Nothing |
| File or folder cannot be read | Not backed up, the backup is good. Folders are counted as such: what is in them is not known | `3 files could not be read ›` under the last backup |
| A chosen folder is gone, or a link to nothing | The others are backed up. The last backups with its files stay as if no newer one were made | T `Videos is not there`, with `Stop backing it up`. One notification |
| A chosen folder had files and has none, as when its disk is not mounted | The same. Files that a rule excludes are none. When nothing is known of an empty one, because `state.json` and `folders.json` are lost, it is told too, and what the rule kept then stays until the answer | T `Videos has no files. The backup of Mar 9 has them`, with `It should be empty` and `Stop backing it up`. One notification |
| A disk mounted inside a chosen folder is not there | The same, as for a folder that is gone. Meant are disks that `/etc/fstab` mounts at each start, once a backup had files of them. Not meant: a stick that the desktop mounted, `noauto`, on demand, a network or FUSE mount, what is only in memory, what a container or a snap mounted, and what the rules exclude | T `The disk of Media is not there. The backup of Mar 9 has its files`, with `It may be away`, which counts for good. One notification |
| No chosen folder has files, or borg read none | Does not start; an archive without files is never good, and goes like a checkpoint | T `There are no files to back up`, and a line for each folder that is missing |
| Far fewer files than before (under half) | Keeps the backup, removes nothing until it is answered or the files are back | T `This backup has far fewer files than the last`, with `Fewer is fine` |
| Keyring locked, or it answers without our entry | Waits for it, never asks by itself in the background | T `Waiting for the keyring`, with `Unlock…` |
| Wrong passphrase | Tries again at the next due time | T `The saved recovery key does not open these backups`, with a field |
| Damage, or a restore test that failed | Stops removing and compacting, also on a full disk; goes on backing up. Never `--repair`. Damage counts until a whole round of checking, from the first segment to the end, finds none: borg goes on behind damage, so the rest of that round says nothing. Rounds follow one another until then | T `The backups are damaged`, with `Details`, and a notification |
| The restore test or the check is 30 days late, by the date of the last backup | Tried after each backup | T `The backups have not been checked since Nov 3`. One notification |
| The runner is killed in the middle | The next tick finds that a run did not end, notes it in the history and tries again as for a server that is away | T `Backup failed` after 3 in a row |
| Our settings or `state.json` cannot be read, or the settings are gone though the status, `state.json` or `made.json` knows a set | Nothing starts. The last good backup and what else was wrong stay in the status, from which a lost state is made up again | T `The settings of Canopus cannot be used` or `Backup failed`, and a notification each day |
| Anything else | Tries again as for a server that is away | T `Backup failed`, with `Details` (borg's words) |

**Nothing hides anything.** The status has everything that is wrong (`trouble` is the worst, `also` the rest) and every reason
that holds removing up (`held`). The Overview shows a line for each; the applet and a notification say the first. What needs
an answer comes before how the last run ended, and before a full disk what keeps it full. An answer is heard at the next
tick, which the window asks for at once.

**The large line is true by itself** (`standing` in `crates/backups-plan/src/standing.rs`, for the Overview, the applet
and the notifications). `Your files are backed up` only with a backup that is recent for the schedule: a day when hourly,
2 days when daily, 2 weeks when weekly, a week by hand, and the same week for `Vorta currently backs up this computer`. Otherwise:
the cause (`The server does not answer`, `No folders are chosen`, `These backups are damaged`), `No backup since Mar 1`,
`Last backup: 90 days ago` by hand, `Not backed up yet`, or `Backups are not running`. `Backed up, except Media` when a
folder or disk is missing from them. A passing trouble, and what only holds removing or checking, leave the files backed
up. The warning icon shows exactly when the title says what is wrong. A card that would only repeat the title is left out;
its button stands beside the title, or alone in a card where it needs the report or the passphrase field.

**Notifications,** at most one a day and only for: no good backup for 4 hours of waking time on an hourly schedule (2 days
on others), a disk not seen for 7 days, damage, a failed restore test, and what the table names. Title `No backup since 11:00 AM`,
or `No backup yet` when none was ever good; text the T line,
button `Open` while the applet runs: the runner has ended by the time of a click, COSMIC starts nothing by
itself, so the applet hears it. Without the applet there is no button, and a desktop that starts an app from
`desktop-entry` does so. Waking time is counted in ticks, so a night asleep is not a failure.

## 3. What must never happen

Each line with a test starts as that test, failing. "Runner" tests use a borg stand-in or the throwaway repository.

| Never | Prevented by | Test (the failing case) |
|---|---|---|
| The whole repository deleted | `Doomed` cannot be empty; `init`, `delete` and `config` take no text | `an_empty_removal_starts_nothing`; the arguments of every `Write` compared with a list written by hand |
| Another program's archives removed | `Doomed::pick` takes an archive only when prefix, set id, the whole date form and the host all match | `archives_of_vorta_and_of_another_set_stay`: names one character off, same name from another host, `Backups-x-id-notes` |
| A backup the user did not pick is removed | By its id in `unwanted`, and only when it is ours and not the newest; the daily rule is section 5 | `of_what_is_asked_only_ours_but_the_newest_goes_and_the_neighbors_stay_whole`; `nothing_the_user_asked_for_goes_while_the_backups_are_damaged` |
| Too many removed | Counts, never ages. Newest three always stay. If the rule was changed, over half of ours would go and the user did not confirm it, none go | `a_clock_ten_years_ahead_removes_nothing`; `a_changed_rule_waits_for_its_preview`; the plan equals `borg prune --dry-run --list` for six rule sets; `months_of_trouble_never_take_a_backup_that_the_rule_keeps` |
| Good backups pushed out by bad ones | Removal only after a good run, and after the check of that run; stops at "far fewer files" and at damage. The last backups with files of a chosen folder stay | `an_emptied_home_folder_removes_nothing`; `an_emptied_folder_is_told_and_its_last_backups_stay` |
| Two programs making or removing | `maker`, the look at Vorta, names that neither side's rule matches | `vorta_switched_on_again_holds_the_run`; `vortas_prune_leaves_ours`: borg's real `prune` with Vorta's prefix |
| A repository made on the wrong disk | `init` only when neither the settings (`made`) nor `made.json` say that there was a repository, only on the file system noted when the place was chosen, in an empty or missing folder | `an_unplugged_disk_gets_no_folder`; `a_plain_folder_waits_for_its_file_system`; `a_lost_state_makes_no_second_repository_and_forgets_no_warning` |
| Backing up to a stranger's repository | Id compared before `create`; unknown unencrypted ones refused | `a_swapped_repository_gets_nothing`: its files are the same before and after |
| A wrong passphrase kept | Import saves it only after `Session::check` opened with it; a new one is read back before `init` | `a_passphrase_that_does_not_open_is_not_saved` |
| A file cut short or dropped by borg's own faults | The default chunker only; an archive after a stop never counts | `no_run_names_a_chunker` (the argument list); `a_stopped_run_is_not_good`: a stand-in that ends with 0 after SIGINT |
| The passphrase seen | Pipe only (`BORG_PASSPHRASE_FD`); no core dumps of the runner and borg: the limit is 1 byte, with which the kernel gives none to a crash reporter either | the stand-in writes down its arguments and environment; no trace, also not in logs or status |
| Reported good, but is not | Good needs the code, the id in a fresh list, and files; each chosen folder is looked at before and after borg. Only the runner writes `last_good`, after that | `no_archive_in_the_list_is_no_backup`; `killed_after_create_is_not_good`; `check_code_1_is_damage` |
| "Running" for ever after a crash | `Running` counts only while the lock is held | `a_dead_run_is_not_running` |
| Settings lost, defaults used instead | A file that cannot be read, or is newer, stops the runner; one that is gone is told | `broken_settings_start_nothing`; `settings_that_are_gone_are_told` |
| Two computers with a copied home share a set | The set holds a hash of the machine id; on another one a new set id is made, and the old archives stay | `a_copied_home_starts_its_own_set` |

## 4. When it runs

**A systemd user timer, nothing resident.** `cosmic-ext-canopus.timer` ticks every 5 minutes (`OnCalendar=*:0/5`,
`AccuracySec=1min`) and starts the runner, which reads two small files and ends in a few milliseconds unless something is
due. The schedule is data, not a unit file: a retry, a plugged-in disk, a wake-up and a changed clock are one question,
`due()`, which can be tested. A calendar timer that passed during sleep fires on waking.

- Units come with the package in `/usr/lib/systemd/user`. "Start backing up" enables the timer over D-Bus, turning the
  schedule off disables it. The window checks at start that it is enabled and turns it on again if it should be.
- Service: `Type=exec`, `KillMode=mixed`, `KillSignal=SIGINT`, `TimeoutStopSec=90`, `Nice=19`, `CPUWeight=idle`,
  `IOSchedulingClass=idle`, `OOMScoreAdjust=500`. A user's systemd may not weigh disk use (`io` is not delegated), and some
  disks ignore the class, so the effect is measured.
- `Back up now` leaves a file `now` and starts the service. `Stop` stops the service.
- Logged out: the user's systemd ends, with a checkpoint, and nothing runs. The keyring is closed then anyway.
- Hourly: an hour after the start of the last good one. Daily: at a time, 12:00 by default, or the first tick after it.
  Weekly: the same with a weekday. `Only by hand` is there too.
- In 0.1.0 the window's own reading still pauses around our runs: `Session::expect` gets our schedule.

**Status.** `~/.local/state/cosmic-ext-canopus/status.json`, written by the runner to a new file and renamed, every 2 seconds
at most while it runs. Window and applet watch the folder. If the tick itself is over 20 minutes old while the timer
should run, they say `Backups are not running` with `Turn on`. `history.jsonl` beside it has a line per run (times,
counts, code), for Activity; 1,000 lines at most. Names of unreadable files go to `unread.json`, readable by the user only.

## 5. Keeping

Default: 24 hourly, 30 daily, 52 weekly, then every month without end, in local time and as borg counts. An import brings
its own numbers; "everything within 10 hours" becomes at least that many hourly ones.

Settings, `Keep`: `Everything`, `Standard`, `Less` (24 hourly, 7 daily, 4 weekly, 6 monthly) or `Custom`, which shows
four numbers with minus and plus. Under them, from the index and without a server: `Keeps 96 of 131 backups`, and `35 will be removed ›` opens their dates. The change
holds at once with an Undo toast; nothing is removed before the next daily removal, an hour later at the earliest. The
dates shown and the names removed come from the same function. Removed backups cannot come back, so `Less` with something
to remove asks once: `Remove 35 backups?`, `Remove` / `Cancel`. That answer is the confirmation section 3 needs.

**One backup, picked by the user** ("Delete this backup…" on Past backups). The window writes its id to the set's
`unwanted`; only the runner deletes. At the next tick, due or not, it takes from a fresh list exactly the archives whose
id is there and that are ours by the rule above, never `mem.good` and never the newest of ours, and runs `compact` at
once. An id is never matched by name or number. Right before it deletes it says so in the status and
reads `unwanted` again, so what was taken back stays. The window changes only `unwanted` in the file for this, and its
other saves leave that alone. Nothing goes while the repository is damaged or a restore test failed, or
while another program makes the backups; the daily rule, "far fewer files" and the clock have no say. A full disk gives
up the reserve. A run that was cut off is gone on with at the next tick. The status has the ids that the repository no
longer lists (`deleted`); the window then takes them out of `unwanted`. With a schedule by hand the timer stays on while
something is wanted.

## 6. Verifying

| What | How often | Cost |
|---|---|---|
| Restore test: 20 files, 50 MB at most, extracted by `Session` to a private folder, compared byte by byte with the disk. Only files whose size and time are the same as in the backup, chosen at random, half of them from what changed this week. Files that differed come first in the next test, so that another draw does not clear them | Weekly | Seconds; up to 50 MB of download |
| `check --repository-only`, 10 minutes a day, where the last part ended, until through; then a pause until the next month | Monthly round | Reads the repository once, on the server if it is there. Holds the lock for those 10 minutes |
| `check --archives-only --last 1` | After each round | Reads the newest file list |

With a borg whose modules are not used (any but the tested versions), the restore test reads through the plain command.
They run after a good backup and stop when the next backup is due. On battery, and on `Back up now` when there is a
schedule, they are put off until they are 30 days late. A file that
changed during the test is left out. One that differs is read a second time; then it is a failure:
`Restore test failed: 2 of 20 files differ`. Good results are one line on the Overview: `Tested Mar 9`. A partial `check`
compares checksums only; the archive check and the restore test cover the rest.

## 7. Settings and secrets

| File | Writer | Holds |
|---|---|---|
| `~/.config/cosmic-ext-canopus/backups.json` | window | `version`, sets: place, roots, rules, schedule, keep, maker, choices. No secrets |
| `~/.local/share/cosmic-ext-canopus/window.json` | window | as now |
| `~/.local/state/cosmic-ext-canopus/status.json`, `history.jsonl`, `unread.json`, `now` | runner (`now`: window, applet) | section 4 |
| `~/.config/cosmic-ext-canopus/made.json`, `folders.json` | runner | by set, for when `state.json` is lost: the repository's id; the last backup with files of each chosen folder |
| `~/.local/share/cosmic-ext-canopus/installed-apps.json` | runner | the installed apps, below |
| `~/.local/share/cosmic-ext-canopus/state.json`, `started.json`, `key-<set>.txt` | runner | repository id, last removal, compact, check, test; the borgs whose locks may be left; the exported key |
| Keyring | window | the passphrase, `application=cosmic-ext-canopus`, `set=<id>`, label `Canopus: <place>` |

One writer per file, private modes, written aside and renamed. Without a keyring service, setup says `Canopus needs a
keyring` and stops; there is no fallback file. After a switch from Vorta the passphrase is copied to our own entry.

**Names.** The app's ID, `dev.kuiperbelt.Canopus`, is in the desktop files, metainfo, icons and bus names.
Folders, systemd units and the keyring's `application` have the package's name, `cosmic-ext-canopus`. Up to 0.1.0 the ID
was another one: hidden desktop files under it (`res/before`) keep a pin in the dock and the applet in the panel working until
0.4.0, and the applet puts its new name in the panel's list. The hash of the machine id begins with `cosmic-ext-canopus` for good: another text would make every
set look like another computer's.

**Excluded by default,** each a switch, sizes measured: Caches, Browser caches, Trash, Build folders, Flatpak and container
downloads. `node_modules` stays in below a hidden folder of the home and in a `drive_c`: there it is part of an installed program.
Virtual machines are backed up. A git repository inside an excluded folder is found by the
size measurement (at setup, then weekly by the runner) and given to borg as a root of its own (p: this works inside a folder
with `CACHEDIR.TAG`). An import from Vorta keeps exactly its rules; our groups are off there and offered.

**The list of installed apps** (`backups_plan::apps`) is brought up to date before each backup and is in every one:
borg is given an include pattern for this one file ahead of all rules, and its path when no chosen folder leads to it.
Nothing else in that folder is treated differently. It holds Flatpak apps with their remote, and packages installed by
hand that have a menu entry, read from the files of Flatpak, dpkg and apt; no program is started. The file is written
only when the list changed, reading gets 2 seconds, and a failure never ends a backup. Packages without a menu entry
are not listed: what came with the system cannot be told from what a person installed. Snaps, AppImages and rpm
packages are not listed.

## 8. Code

```
crates/backups-plan   no borg, no writing: settings, status, due, keep, skip, keyring entry, handover, recovery note
crates/backups-core   + exec.rs: enum Write; write.rs: Writer. The reading side is unchanged
crates/backups-make   the runner: lib + bin cosmic-ext-canopus-run
src/                  window; src/bin/applet.rs. Depends on backups-plan, never on backups-make
```

`clippy.toml` gets `disallowed-types` for `backups_core::Writer`, allowed only in `backups-make/src/engine.rs`. The rule in
`tests/safety.rs` stays as it is.

```rust
// backups-plan
struct Settings { version: u32, sets: Vec<Set> }   Settings::load(&Path) -> Result<Option<Settings>, Broken>; .save(&Path)
struct Set { id: SetId, machine: String, hosts: Vec<String>, place: Place, roots: Vec<PathBuf>, skip: Skip,
             schedule: Schedule, keep: Keep, maker: Maker, compression: String, metered: bool, unencrypted: bool,
             continues: Option<(String, String)> /* host and label of the series before */ }
struct Place { location: Location, disk: Option<Disk { uuid, label, folder }>, on: Option<String> }   .find(&Mounts) -> Option<Location>
enum  Maker { Us, Other(Source) }
struct Skip { groups: BTreeMap<Group, bool>, rules: Vec<Rule>, kept: Vec<PathBuf>, if_present: Vec<String> }
fn    real(chosen: &Path) -> Option<PathBuf>                        // what a link points to
fn    taking(&Skip, home, roots, &Mounts, marked) -> Taking         // borg's roots, lines for --exclude-from, options
struct SetId;  fn archive_name(&Set, Time) -> String;  fn is_ours(&Set, &ArchiveInfo) -> bool
fn    due(&Schedule, &History, now: Local, &Conditions) -> Due      // Now | At(Time) | Waiting(Why)
fn    plan(&Keep, &[ArchiveInfo], last: &[Time], tz) -> KeepPlan { keep: Vec<(ArchiveId, Reason)>, remove: Vec<ArchiveId> }
struct Status { tick: Time, state: State, last_good: Option<Good>, trouble: Option<Trouble>, also: Vec<Trouble>, next: Option<Time>,
                tested, checked, set, missing: Vec<Missing>, held: Vec<Held>, ahead: Vec<ArchiveId>, told }
enum  State { Idle, Running { step, files, new_bytes, left: Option<Duration> }, Waiting(Why), Held(Program) }
fn    read_status(&StateDir) -> Status                              // Running only while the lock is held
fn    other_writes(&Source, &Location, &Homes) -> Result<bool, ImportError>
struct Keyring;  .save(&SetId, &Secret) -> Result<(), KeyringProblem>;  impl PassphraseSource for Keyring
fn    new_key() -> Secret;  fn recovery_note(&Set, &Secret, exported: Option<&str>) -> Zeroizing<String>

// backups-core
enum  Write { Init, Reserve(bool), ExportKey, Create(NewArchive), Delete(Doomed), Compact, CheckPart, CheckNewest }
struct Doomed(first: String, rest: Vec<String>);  Doomed::pick(&[ArchiveInfo], &dyn Fn(&ArchiveInfo) -> bool) -> Option<Doomed>
Writer::new(AppDirs, Location, Arc<dyn PassphraseSource>, RunLock) -> Writer
  .run(&Write, &Stop, &mut dyn FnMut(WriteEvent)) -> Result<Wrote>  // events: Progress, Unread(path), Log
  .id() -> Result<Option<RepositoryId>>   .archives() -> Result<Vec<ArchiveInfo>>
Location.name: Option<String>                                       // names the index, when a disk's path changes
Session::continue_series(ours: &str, before: (&str, &str))          // our archives join the series before

// backups-make
trait Engine { prepare, create, list, remove, compact, check, test }  // Borg, and Fake for tests
fn    tick(&World, &mut dyn Engine) -> Status                       // World: clock, folders, power, network, mounts, notifier
```

**Reused:** `Exec` (environment, pipe, SSH, stopping), the error table of `command.rs`, `Run::ListArchives`, `Session` for the
test and for `check` in setup, `sleep.rs` (its logind part moves to `backups-plan`), `VortaKeyring`'s bus code for `Keyring`,
`backups-import` for everything about Vorta (compression moves from `not_taken` to the profile), `Settings::save`'s way of
writing, `private_dir`, `words::{size, moment}`, `Problem`, the setup page's passphrase field, `log.rs` for the runner's log.

**Window.** Navigation: `Overview`, `Past backups` (now the whole window) and `What is backed up`. Settings is the drawer at the right (View menu, Ctrl+,). Overview:
last good backup, state with progress, next run, `Back up now` or `Stop`, the T line with its button, tested, recovery key.
`What is backed up`: folders with sizes, the exclude switches, own rules with `Add…`; removing is at once with Undo.
Applet: the icon in four states, last good, next, `Back up now` or `Stop`, `Browse past backups`, `Open Canopus`; the switch adds
or removes its own name in the panel's list. It reads `status.json` only.
