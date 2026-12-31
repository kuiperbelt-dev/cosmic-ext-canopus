# Menus and keys
menu-file = File
menu-edit = Edit
menu-view = View
menu-other = Open backups…
menu-bring = Bring files from an old computer…
menu-read-again = Refresh
menu-in-files = Show in Files
menu-close = Close window
menu-quit = Quit
menu-select-all = Select all
menu-find = Search…
menu-hidden = Show hidden files
menu-history-3d = 3D history
menu-what-changed = What changed…
menu-apps = Installed apps…
menu-settings = Settings…
menu-shortcuts = Keyboard shortcuts…
menu-about = About { $name }…
key-up = Move up
key-down = Move down
key-open = Open
key-parent = Parent folder, or back
key-check = Select or deselect
key-earlier = Previous version of this folder
key-later = Next version of this folder
key-undo = Undo restore
key-escape = Close or go back
key-name-escape = Esc
shortcuts-title = Keyboard shortcuts
shortcuts-browse = Past backups and restore
powered-by = Powered by BorgBackup
about-repository = Source code
about-feedback = Send feedback
about-borg = BorgBackup website
settings-title = Settings
settings-backups = Backups
settings-place = Location
settings-general = General
change = Change…
none-open = None
series-about = { $count ->
    [one] 1 backup from { $host }
   *[other] { $count } backups from { $host }
  }

# First run
looking = Searching…
import-section = Import from another app
profile-about = { $name } · { $place }
import = Import
address-placeholder = Folder, or a server such as anna@nas:backups
choose-folder = Choose folder…
passphrase = Recovery key or password
location = Location
open = Open
connecting = Connecting…
back = Back
back-tip = Back (Esc)
cancel = Cancel
close = Close
import-from = Import from { $program }
import-now = Import
no-repository = No backups
no-repository-text = This profile has no backup location.
no-address = No location
no-address-text = Enter a folder or address.
choose-repository = Choose the folder with the backups
choose-destination = Restore to

# Past backups
opening = Opening…
past-backups = Past backups
home-folder = Home folder
all-files = All files
folder-changed = Folder changes:
earlier = Earlier
later = Later
show-backups = Backups
show-files = Files
no-files = Could not show the backup in Files.
no-fuse = Can’t show backups in Files. Install the “fuse3” package first
column-name = Name
column-size = Size
column-changed = Modified
column-now = Current version
column-seen = Last seen
column-versions = Versions
select-name = Select { $name }
folder-missing = This folder is not in this backup.
folder-empty = Empty folder
nothing-read = No backups loaded
first-running = The first backup is still running
selected = { $count } selected, { $size }
preview = Preview
versions = Versions
restore-more = Restore…
now = Now
today = Today
yesterday = Yesterday
this-month = This month
not-read-yet = { $when }, not loaded
moment-changed = { $when }, changed
moment-same = { $when }, no changes
same-as-now = Unchanged
changed-since = Changed
deleted-since = Deleted
new-since = New
cannot-compare = Unknown
kind-folder = folder
kind-file = file
kind-link = link
kind-other = special file

# One file through time
version-count = { $count ->
    [one] 1 version
   *[other] { $count } versions
  }
older-unread = Older backups are still loading
restore-version = Restore this version…
now-here = Current version
now-size = { $size } · modified { $when }
now-gone = Not on this computer
versions-help = Only backups with changes are listed.
life-already-there = oldest backup
life-same-as-now = same as the current version
life-added = added
life-changed = modified
life-touched = date changed only
life-permissions = permissions changed
life-replaced = replaced by another type
life-deleted = deleted
deleted-here = The file did not exist in this backup.
folder-version = Folder, { $size }
no-versions = Not found in any backup

# Preview
preview-loading = Loading preview…
preview-empty = Empty file
preview-cut = Preview shortened
preview-too-big = Too large to preview ({ $size })
no-preview = No preview available
show-detail = Show details
hide-detail = Hide details

# Search
search-placeholder = Search backups
searching = Searching…
search-title = { $count ->
    [one] 1 result for “{ $text }”
   *[other] { $count } results for “{ $text }”
  }
search-in = { $count ->
    [one] 1 backup, { $when }
   *[other] { $count } backups since { $when }
  }
search-none = No results
more = More
what-changed = What changed
what-changed-in = What changed in { $folder }
compare-from = From
compare-to = To
compare-everything = Everything
compare-added = { $count } added
compare-changed = { $count } changed
compare-deleted = { $count } deleted
compare-larger = { $size } larger
compare-smaller = { $size } smaller
compare-same-size = same size
compare-all = All
compare-badge-added = Added
compare-badge-changed = Changed
compare-badge-deleted = Deleted
compare-first = Showing the largest { $count }
compare-first-backup = There is no earlier backup
compare-not-read = That backup is not read yet
compare-other = These backups cannot be compared
compare-none = No changes
compare-attributes =
    { $count ->
        [one] 1 file changed only its permissions or date
       *[other] { $count } files changed only their permissions or date
    }
comparing = Comparing…
search-more = Too many results. Refine your search.
search-help = Searches file names only.
show-in-folder = Show in folder
filter-everything = All
filter-deleted = Deleted
filter-changed = Changed

# Reading
reading-list = Loading backups…
reading-left = Loading { $done } of { $total }…
up-to-date = All backups loaded
waiting-backup = Waiting for a backup to finish…
waiting-left-lock = Another program is using these backups
waiting-due = Waiting for the next backup…
try-again = Try again
unlock = Unlock

# Restore
restore = Restore
restore-title = Restore { $what }
restore-from = From { $when } ({ $size })
items = { $count ->
    [one] 1 item
   *[other] { $count } items
  }
target-original = Original location
target-next-to = Original location, as copies
target-next-to-help = Named like “{ $example }”
target-folder = Another folder…
in-the-way = { $count ->
    [one] 1 file already exists
   *[other] { $count } files already exist
  }
for-all = All:
keep-both = Keep both
replace = Replace
mixed = Mixed
skip = Skip
conflict-times = Backup: { $backup } · Now: { $now }
conflict-folder = A folder with this name exists
conflict-same = Identical
same-left = { $count ->
    [one] 1 identical file will be skipped.
   *[other] { $count } identical files will be skipped.
  }
replaced-to-trash = Replaced files are moved to the Trash.
blocked-permission = permission denied
blocked-folder = a file is in the way of a folder
blocked-folder-there = a folder with this name is here already, so it stays
blocked-name = invalid file name in the backup
short-of-space = Not enough space. { $size } more is needed.
nothing-to-restore = Nothing to restore
restoring = Restoring { $what }
restore-starting = Starting…
restore-getting = Copying { $done } of { $total } files, { $size } of { $of }
restore-placing = Moving { $done } of { $total }
restore-incomplete = Restore incomplete
restore-stopped = Restore canceled
restored-files = { $count ->
    [0] Restored
    [one] 1 file restored
   *[other] { $count } files restored
  }
restored-renamed = { $count } under a new name
restore-failed = Restore failed
result-restored = { $count } restored
result-skipped = { $count } skipped
result-failed = { $count } failed
result-not-done = { $count } not restored
done-restored = Restored
done-replaced = Restored. The previous version is in the Trash.
done-skipped = Skipped
done-renamed = Restored under a new name, because this disk ignores upper and lower case
failed-disk = this disk can’t replace files safely
undo-ask = Undo the restore?
undo-modified = { $count ->
    [one] 1 restored file has been modified:
   *[other] { $count } restored files have been modified:
  }
undo-keep = Keep modified files
undo-move = Trash them too
undo-kept = { $count ->
    [one] 1 modified file kept
   *[other] { $count } modified files kept
  }
undo-incomplete = Undo incomplete
done-failed = Failed: { $why }
done-not = Canceled
failed-full = the disk is full
failed-missing = not in the backup
failed-read = could not be read: { $why }
failed-trash = the current file could not be moved to the Trash
failed-link = a shortcut (link) is where the folder should go
failed-changed = the folder changed during the restore
undo = Undo
undoing = Undoing…
undo-done = Restore undone

# Troubles
borg-missing = A part of Canopus is missing
borg-missing-text = Install Canopus again to add it.
borg-old = The backup program on this computer has the wrong version
borg-old-text = Install Canopus again.
borg-unusable = This version of the backup program is not tested
borg-unusable-text = Loading will be slow, and a backup that runs meanwhile may fail. Don’t continue while another program is backing up to the same place.
read-slowly = Load anyway
no-connection = Can’t connect to the server
no-connection-text = Check your network connection and try again.
refused = Sign-in failed
refused-text = The server does not let this computer in. Enter its password to set this computer up again, or add this computer’s key to your account there.
server-unknown = The server’s identity could not be checked
server-unknown-text = This computer does not know the server, or the server was replaced. Ask whoever runs it. If it is your own new server, open the backups again with “Use earlier backups…” and confirm it there.
server-folder-not-allowed = The server does not allow this folder
server-folder-not-allowed-text = This computer may only use certain folders there. Choose one of those, or allow { $folder } on the server.
server-folder-not-allowed-unnamed = This computer may only use certain folders there. Choose one of those.
server-not-ready = { $name } cannot take backups yet
server-not-ready-unnamed = The server cannot take backups yet
server-not-ready-install = Something has to be installed on it first.
server-not-ready-install-details = Install BorgBackup on the server, then try again.
server-not-ready-update = Something on it has to be updated first.
server-not-ready-update-details = Update BorgBackup on the server, then try again.
folder-no-permission = No permission to use this folder
folder-no-permission-text = Check that you may read and change files there, and that the disk is not full or read-only.
network-folders-broken = Network folders are not working
network-folders-broken-text = Log out and log in again, then try once more.
network-folders-repaired = Network folders were repaired
network-folders-repaired-text = Connect to your server again in Files.
network-folders-ask = Network folders need a repair
network-folders-ask-text = This disconnects your servers and stops copies in progress.
share-windows = Backups can’t go to a Windows share yet
share-device = Backups can’t go to this device yet
share-other = Backups can’t go to this kind of network folder yet
share-text = Choose a disk, or a folder on a server. In Files, connect to the server with an address that starts with sftp://.
address-unusable = This server’s address can’t be used
address-unusable-text = Type the address yourself instead.
folder-unusable = This folder’s name can’t be used
folder-unusable-text = Choose or make another folder.
set-up-server = Set up this computer on the server
set-up-server-text = Type the password for { $server } once. Canopus then adds its own key there, for this folder only.
only-unlocked = Backups may fail while you are away
only-unlocked-text = This computer only gets in at { $server } while you are logged in and unlocked.
password-wrong = Wrong password
password-wrong-text = The server did not take it. Try again.
password-none = The server does not take passwords
password-none-text = This computer has to be added on the server instead.
password-unsafe = The password can’t be sent safely
password-unsafe-text = Another computer on the way has the same name as the server. Add this computer on the server instead.
code-needed = The server also asks for a code
code-needed-text = Add this computer on the server instead.
not-added = This computer could not be added
not-added-text = Nothing was changed on the server.
not-added-details = .ssh/authorized_keys on the server cannot be changed.
not-added-full-text = The server’s disk may be full. Nothing was changed there.
other-path = The server shows this folder under another path
other-path-text = Nothing was changed there. Type the address with the folder’s full path on the server instead.
no-commands = This account cannot be set up
no-commands-text = The server does not let it run commands.
added-refused = The server still does not let this computer in
added-refused-text = It was added, but the server does not use it. Some network drives set this on their own web page.
added-refused-details = The key is in .ssh/authorized_keys there. The server may look elsewhere, or the home folder’s permissions are too open.
not-set-up = This computer could not be set up
not-set-up-text = Try again.
busy = Backups in use
busy-text = Another program is using it. Try again later.
not-there = No backups found there
not-there-text = Check the location, and that the disk is connected.
not-backups = These backups can’t be opened here
not-backups-text = Canopus opens what Canopus, Vorta, Pika Backup or BorgBackup 1 made.
passphrase-needed = Enter the recovery key for these backups

passphrase-wrong = Wrong recovery key or password
keyring-locked = Saved passwords are locked
keyring-locked-text = Unlock them and try again, or enter the recovery key.
keyring-none = Saved passwords are not available
keyring-none-text = Enter the recovery key instead.
key-missing = These backups need a key file
key-missing-text = It is on the computer that made them. Copy it from there.
not-trusted = These are not the same backups as before
not-trusted-text = They are other backups or an older copy, so they were not opened.
index-newer = A newer version of Canopus was used
index-newer-text = Update Canopus, or close it and open it again.
damaged = These backups are damaged
damaged-text = Some of their data is missing or can’t be read. Start new backups in another place.
unfinished = Interrupted backup
unfinished-text = The last backup did not finish. Run a new backup, then try again.
backup-gone = Backup not found
backup-gone-text = It has been deleted.
went-wrong = That didn’t work
went-wrong-text = Try again, or see the details.
path-not-backed-up = This file is not backed up.
reading-stopped = Loading canceled
undo-away = { $count ->
    [one] 1 file was skipped because its disk is not connected.
   *[other] { $count } files were skipped because their disk is not connected.
  }

# Sidebar and Overview
nav-overview = Overview
browse-past = Browse past backups
open-app = Open { $name }
nav-backed-up = Folders
back-up-now = Back up now
stop = Stop
turn-on = Turn on
make-here = Turn on backups…
switch-from-vorta = Switch from Vorta…
open-vorta = Open Vorta
let-vorta = Use Vorta
keep-fewer = Keep fewer backups…
choose-place = Choose the place…
start-new = Start new backups…
check-disk = Check the disk…
check-backup-disk = Check the disk they are on
check-server-disk = Check the server’s disk
reinstall-for-borg = Install Canopus again to add it
stop-backing-up = Stop backing it up
fewer-is-fine = Fewer is fine
should-be-empty = It should be empty
may-be-away = It may be away
do-not-count = Don’t count it
unlock-more = Unlock…
details = Details
dismiss = Dismiss
backed-up = Your files are backed up
except-one = Backed up, except { $name }
except-two = Backed up, except { $one } and { $two }
except-more = Backed up, except { $count } folders
none-yet = Not backed up yet
not-running = Backups are not running
made-by-vorta = Vorta currently backs up this computer
none-made-here = This computer isn’t being backed up
vorta-off = Vorta’s schedule is off
vorta-stopped = Vorta isn’t running
made-by = { $name } currently backs up this computer
backs-up-too = { $name } backs up too
settings-broken = The settings cannot be read
settings-gone = The settings are gone
set-vorta-manual = Vorta still backs up too. In Vorta: Schedule, then Manual only
vorta-manual = In Vorta: Schedule, then Manual only
other-backups = Other backups
other-apart = { $name } keeps its backups apart from these. There is nothing to do.
other-apart-to = { $name } keeps its backups on { $to }, apart from these. There is nothing to do.
other-off = To turn it off, turn off the schedule in { $name }.
other-off-vorta = To turn it off, in Vorta: Schedule, then Manual only.
other-off-timer = To turn it off, turn off its timer.
hide = Hide from Overview
vorta-makes-now = Vorta makes the backups now
vorta-removes-ours = Vorta also deletes old backups made by Canopus. Check how many it keeps.
last-backup = Last backup: { $when }
last-size = { $new } new · { $all } in all
next = Next: { $when }
took-under-a-minute = took less than a minute
took-minutes = { $count ->
    [one] took 1 minute
   *[other] took { $count } minutes
  }
took-hours = { $count ->
    [one] took 1 hour
   *[other] took { $count } hours
  }
amount-of = { $read } of { $total }
so-far = { $size } so far
counting = Counting files…
counting-so-far = Counting files… { $size }
too-big = { $size }. { $place } has { $free } free.
starting-first = Starting the first backup…
starting-backup = Starting…
stopping = Stopping…
looking-for-changes = Looking for changes…
working-out-time = working out the time
first-takes-longest = The first one takes longest. Later ones only send what changed.
run-speed = Speed
run-speed-value = { $size }/s
run-files = Files so far
run-sent = Sent
run-sent-value = { $sent } of { $read } read
run-folder = Folder
run-started = Started
run-place = Goes to
may-close = You can close this window.
automatic-off = Automatic backups are off
last-backup-days = Last backup: { $days } days ago
no-backup-since = No backup since { $day }
day-ago = { $day } ({ $days } days ago)
stopped-next = Stopped. Next: { $when }
stopped = Stopped
place-on = On { $name }, in { $folder }
place-server = On { $name }
place-in = In { $folder }
on-place-free = { $place } · { $size } free
choose-folders = Choose folders…
tested = Restore tested { $when }
unread = { $count ->
    [one] 1 file could not be read
   *[other] { $number } files could not be read
  }
unread-folders = { $count ->
    [one] 1 folder could not be read
   *[other] { $number } folders could not be read
  }
unread-both = { $files ->
    [one] 1 file
   *[other] { $number } files
  } and { $folders ->
    [one] 1 folder
   *[other] { $foldernumber } folders
  } could not be read
folder-gone = Not there
folder-no-files = No files
folder-last = { $what }, last backed up { $when }
copy = Copy
save-more = Save…
save-to-file = Save to a file…
step-preparing = Preparing
step-backing-up = Backing up
step-removing = Removing old backups
step-freeing = Freeing space
step-checking = Checking
step-testing = Testing a restore
file-count = { $count ->
    [one] 1 file
   *[other] { $number } files
  }
new-bytes = { $size } new

# Setting up
setup-title = Back up this computer
ready-first = Ready for the first backup
ready-new = Ready to back up
ready-continue = Continue your backups
ready-switch = Switch from Vorta
and-more = { $name } and { $count } more
exclude-more = Exclude…
change-more = Change…
start-first = Start the first backup
continue-backing-up = Continue backing up
ask-key = Save the recovery key first?
start-anyway = Start anyway
setup-choose = Choose where to keep the backups
disk-free = { $name } · { $size } free
usb-disk = USB disk
plug-in-disk = Plug in a USB disk
server-more = On the network…
choose-in-files = Choose in Files…
open-files = Open Files
connect-in-files = Connect to the server in Files first. It is then in the list at the left.
or-address = Or type its address
server-title = Back up over the network
server-address = Server
server-address-hint = anna@nas or anna@nas:2222
server-folder = Folder
connect = Connect
your-server = Is this your server?
server-refuses = The server does not let this computer in
copy-public-key = Copy this computer’s key
public-key-copied = Key copied
server-key-not-saved = The server’s key could not be saved
no-public-key = This computer’s key could not be read
folder-more = Another folder…
found-title = There are already backups here
continue-button = Continue
use-earlier = Use earlier backups…
use-earlier-title = Use earlier backups
new-instead = Start new backups instead
older-kept = Earlier backups made by this app are kept for good.
series-this-app = { $computer } · this app
series-by = { $computer } · { $program }
series-other = { $computer } · another program
password = Password
set-up = Set up
setting-up = Setting up
not-now = Not now
enter-password = Enter the password…
repair = Repair
continue-these = Continue these backups
just-look = Just look at them
locked = Enter the recovery key or password these backups were made with.
computer = Computer
backup-count = Backups
last-one = Last backup
computer-backups = { $count ->
    [one] 1 backup, { $last }
   *[other] { $count } backups, the last { $last }
}
looking-backups = Looking at the backups
skipped = Exclude
done = Done
recovery-key = Recovery key
key-needed = If this computer is lost, only this key opens the backups.
save-key = Save your recovery key
key-saved = Recovery key saved
show-in-panel = Show in the panel
past-versions = Past versions
past-versions-in-files = “Past versions” in the right-click menu of Files
files-menu-unreadable = The list of actions of Files can’t be read, so it stays as it is
start-backing-up = Start backing up
switch = Switch
not-taken-over = Not taken over
same-disk = On the same disk as your files. If it fails, you lose both.
choose-another-place = Choose another place
needs-keyring = The recovery key can’t be saved
needs-keyring-text = This computer has no store for passwords. Install the “gnome-keyring” package, then log out and back in.
not-turned-on = The schedule could not be turned on
not-started = The backup could not be started
not-stopped = The backup could not be stopped
not-saved = The settings could not be saved
panel-failed = The panel could not be changed
files-menu-failed = The menu of Files could not be changed
choose-backup-folder = Choose a folder for backups
choose-root = Choose a folder to back up
choose-outside = Choose a place outside this computer
key-not-saved-there = The key could not be saved there
save-key-title = Save the recovery key
key-file-name = backups-recovery-key.txt
key-copied = Recovery key copied
key-copied-paste = Copied. Paste it somewhere safe.
copy-and-open = Copy and open { $name }
hand-paste-key = In { $name }, make a new entry and paste the key as its password.
hand-paste-password = In { $name }, make a new entry and paste the password.
hand-failed-key = { $name } did not start. The key is copied.
hand-failed-password = { $name } did not start. The password is copied.
their-password = Save Vorta’s password too. It opens the backups made so far.
their-password-saved = Vorta’s password saved
key-is-saved = I saved it
key-on-backup-disk = The key is on the backup disk. Keep a copy somewhere else

# Folders and Settings
folders = Back up
add-folder = Add a folder…
own-rules = Also exclude
add-more = Add…
add = Add
add-rule-title = Exclude
rule-hint = Folder, or a name such as *.iso
remove = Remove
remove-named = Remove { $name }
remove-ask = { $count ->
    [one] Remove 1 backup?
   *[other] Remove { $count } backups?
  }
remove-old = { $count ->
    [one] Remove 1 old backup…
   *[other] Remove { $count } old backups…
  }
remove-dates = The oldest is from { $oldest }, the newest from { $newest }.

## Deleting one backup
delete-backup = Delete this backup…
delete-not = Do not delete it
delete-begun = Too late: Canopus may have deleted it already
delete-ask = Delete the backup from { $when }?
delete-lost = { $count ->
    [one] 1 file ({ $size }) is only in this backup.
   *[other] { $count } files ({ $size }) are only in this backup.
  }
delete-nothing-lost = Everything in it is also in other backups.
delete-for-good = This cannot be undone.
delete = Delete
deleting = Deleting…
delete-waits = Waiting to delete
stays-newest = The newest backup stays until the next one is made
stays-not-ours = Canopus did not make this backup
stays-theirs = Vorta makes the backups now
stays-damaged = The backups are damaged
stays-asked = It is being deleted
folder-removed = { $name } removed
rule-removed = Rule removed
keep-changed = Changed what is kept
not-counted = Not counted
away-is-fine = { $name } may be away
skip-caches = Temporary files of apps
skip-browser = Temporary files of browsers
skip-trash = Trash
skip-build = Folders that programming tools can make again
skip-downloads = Downloaded apps (Flatpak) and containers
every-hour = Every hour
every-day = Every day
every-week = Every week
by-hand = Only by hand
every-minutes = { $count ->
    [one] Every minute
   *[other] Every { $count } minutes
}
every-hours = { $count ->
    [one] Every hour
   *[other] Every { $count } hours
}
every-days = { $count ->
    [one] Every day
   *[other] Every { $count } days
}
every-weeks = { $count ->
    [one] Every week
   *[other] Every { $count } weeks
}
every-day-at = Every day at { $time }
today-at = today at { $time }
yesterday-at = yesterday at { $time }
on-day = on { $day }
often-last-backup = { $schedule }, last backup { $when }
back-up = Back up
day = Day
time = Time
monday = Monday
tuesday = Tuesday
wednesday = Wednesday
thursday = Thursday
friday = Friday
saturday = Saturday
sunday = Sunday
schedule = Schedule
on-metered = On connections with a data limit, such as a phone hotspot
backups-made-by = Backups made by
keep = Keep
keep-title = Old backups
keep-everything = Everything
keep-standard = Standard
keep-less = Less
keep-custom = Custom
one-less = One less
one-more = One more
hourly = Hourly
daily = Daily
weekly = Weekly
monthly = Monthly
all = Keep all
keeps = Keeps { $kept } of { $total } backups
will-be-removed = { $count ->
    [one] 1 will be removed
   *[other] { $count } will be removed
  }
open-cosmic-settings = Open COSMIC Settings
paused = Paused

sheet-span = { $from } to { $to }
sheet-changes = { $count ->
    [one] 1 change
   *[other] { $count } changes
}
depth-list = List
depth-too-small = 3D history needs a larger window
depth-key-step = Earlier or later
depth-key-five = Five steps
depth-key-ends = Newest or oldest

# Bringing the files of an old computer
bring-choice = Bring files from an old computer
bring-title = Bring files from an old computer
bring-where = Where are the old computer’s backups?
bring-which = { $computer } · { $when }
bring-another = Another backup…
bring-whose = Whose files?
bring-no-home = This backup holds no home folder.
bring-look = Look through the backups
bring-loose = Loose files
bring-settings = App settings
bring-hidden = Hidden files and folders
bring-outside = From outside the home folder
bring-replaces = A different file that is here already is replaced, and the one from here goes to the Trash.
bring-space = { $need } needed · { $free } free
bring-short = Not enough room: { $size } more is needed
bring-all-here = Everything that is ticked is here already.
bring-go = Bring my files
bring-running = Bringing your files
bring-stopped = Stopped. { $count ->
    [one] 1 file is
   *[other] { $files } files are
} here. Bring my files again to get the rest.
bring-done = Your files are here
bring-done-part = Not everything came
bring-rest = Bring the rest
bring-failed = { $count ->
    [one] 1 did not come:
   *[other] { $files } did not come:
}
bring-done-count = { $count ->
    [one] 1 file
   *[other] { $files } files
} · { $size }
bring-sign-out = Sign out so that your apps use their old settings.
bring-passwords = Saved passwords have to be entered again.
bring-back-up = Back up this computer too
bring-nothing = No backups here
bring-nothing-text = Pick the disk, server or folder that holds the old computer’s backups.

apps-title = Installed apps
apps-reading = Reading…
apps-none = This backup has no list of apps.
apps-empty = The list is empty.
apps-not-here = Not on this computer
apps-here = On this computer
apps-get = Get
apps-copy = Copy install command
apps-copied = Copied. Paste it into a terminal.
