#!/bin/bash
# The window and the applet against the real runner and the real borg, in a virtual desktop: a first backup to a new
# disk, a second one after a change, a restored file, the way from Vorta and back, and a click on a notification.
# The disk is a file system made in a namespace; HOME, borg's folders, the keyring and every file are made up.
# Only the user's systemd, the notification service and Vorta itself are stand-ins. Needs `cargo build --workspace`.
#
#   tools/real.sh [SHOTDIR]
set -euo pipefail
REPO=$(cd "$(dirname "$0")/.." && pwd)
export VDESK_NAME=${VDESK_NAME:-backups-real}
SHOTS=${1:-}
# The repository's path is shown on a page that is clicked on: always as long, so always as many lines.
export TMPDIR=/tmp
source "$REPO/tools/desk.sh"
source "$REPO/tools/making-desk.sh"
# The real clock, for the app as for the runner.
NOW=
RUNNER_BIN=$REPO/target/debug/cosmic-ext-canopus-run
APPLET=$REPO/target/debug/cosmic-ext-canopus-applet
[ -z "$SHOTS" ] || mkdir -p "$SHOTS"
step() { say "$1"; [ -z "$SHOTS" ] || shot "$SHOTS/$1.png"; }
until_true() {
    local what=$1
    shift
    for _ in $(seq 600); do "$@" > /dev/null 2>&1 && return; sleep 0.1; done
    tail -20 "$WORK/systemd.log" >&2
    cat "$STATE/status.json" >&2 || true
    fail "$what"
}
# json FILE EXPRESSION, with the file's content as `d`.
json() { python3 -I -c 'import json,sys
d = json.load(open(sys.argv[1]))
v = eval(sys.argv[2], {"d": d})
assert v is not None and v is not False
print(v)' "$1" "$2"; }
settings() { json "$WORK/config/cosmic-ext-canopus/backups.json" "$1"; }
status() { json "$STATE/status.json" "$1"; }
# A backup that is not the one named has been made and the runner is done.
backup_after() { status "d['state'] == 'Idle' and d['last_good'] is not None and str(d['last_good']['archive']) != '$1'"; }
last_archive() { status "str(d['last_good']['archive'])"; }
# borg_on REPOSITORY ARGUMENT...: the real borg, with the passphrase that the window put in the keyring.
borg_on() {
    local repo=$1 command=$2
    shift 2
    env -i PATH="$PATH" HOME="$WORK/check" BORG_BASE_DIR="$WORK/check/borg" DBUS_SESSION_BUS_ADDRESS="$BUS" \
        BORG_PASSCOMMAND="python3 -I $WORK/passphrase.py $(settings "d['sets'][0]['id']")" \
        BORG_RELOCATED_REPO_ACCESS_IS_OK=yes "${IN[@]}" borg "$command" "$@" "$repo"
}
# borg_extract ARCHIVE PATH: the file to stdout. borg wants the path after the archive.
borg_extract() {
    env -i PATH="$PATH" HOME="$WORK/check" BORG_BASE_DIR="$WORK/check/borg" DBUS_SESSION_BUS_ADDRESS="$BUS" \
        BORG_PASSCOMMAND="python3 -I $WORK/passphrase.py $(settings "d['sets'][0]['id']")" \
        BORG_RELOCATED_REPO_ACCESS_IS_OK=yes "${IN[@]}" borg extract --stdout "$1" "$2"
}
# The last backup of ours, as borg names it.
newest() { borg_on "$1" list --short --glob-archives 'Backups-*' | tail -1; }

desk_start
HOLDER_PID=""
APPLET_PID=""
NOTIFY_PID=""
cleanup() {
    [ -z "$APPLET_PID" ] || kill "$APPLET_PID" 2> /dev/null || true
    [ -z "$NOTIFY_PID" ] || kill "$NOTIFY_PID" 2> /dev/null || true
    making_stop
    stop_app
    [ -z "$HOLDER_PID" ] || kill "$HOLDER_PID" 2> /dev/null || true
    desk_stop
}
trap cleanup EXIT
theme dark
mkdir -p "$WORK/disk/Archive" "$WORK/check"
cat > "$WORK/passphrase.py" << 'EOF'
import sys
import secretstorage

bus = secretstorage.dbus_init()
item = next(secretstorage.search_items(bus, {"application": "cosmic-ext-canopus", "set": sys.argv[1]}))
sys.stdout.write(item.get_secret().decode())
EOF
# A computer called tern with one more disk, which only what runs in here sees.
unshare --user --map-current-user --keep-caps --mount --uts sh -c '
    hostname tern
    mount -t tmpfs none /dev/disk
    mkdir /dev/disk/by-uuid
    : > /dev/disk/fakedisk
    ln -s /dev/disk/fakedisk /dev/disk/by-uuid/Archive
    mount -t tmpfs /dev/disk/fakedisk "$1"
    echo ready
    exec sleep 900' sh "$WORK/disk/Archive" > "$WORK/holder.log" 2>&1 &
HOLDER_PID=$!
for _ in $(seq 100); do grep -q ready "$WORK/holder.log" && break; sleep 0.1; done
grep -q ready "$WORK/holder.log" || fail "no namespace: $(cat "$WORK/holder.log")"
IN=(nsenter -t "$HOLDER_PID" -U -m -u --preserve-credentials)
DISK_REPO=$WORK/disk/Archive/Backups-tern

# What is backed up: the fixture's home, with a git repository inside the caches.
printf 'first version\n' > "$LIVE/Documents/notes.txt"
mkdir -p "$LIVE/.cache/tool/project" "$LIVE/.cache/thumbnails"
printf 'made up\n' > "$LIVE/.cache/thumbnails/picture"
git init -q "$LIVE/.cache/tool/project"
printf 'work in progress\n' > "$LIVE/.cache/tool/project/idea.txt"

RUNNER=(env -i KUIPERBELT_LOG=stderr PATH="$PATH" HOME="$LIVE" XDG_DATA_HOME="$WORK/data" XDG_CONFIG_HOME="$WORK/config"
    XDG_CACHE_HOME="$WORK/cache" XDG_STATE_HOME="$WORK/state" XDG_RUNTIME_DIR="$WORK/run"
    BORG_BASE_DIR="$FIX/home/borg" DBUS_SESSION_BUS_ADDRESS="$BUS"
    DBUS_SYSTEM_BUS_ADDRESS="unix:path=$WORK/no-system-bus" LANG=en_US.UTF-8 TZ=UTC "$RUNNER_BIN")
[ -x "$RUNNER_BIN" ] && [ -x "$APPLET" ] || fail "build first: cargo build --workspace"
APP_BIN=$BIN
making_start
# Paths in the backups are the real ones here.
LIVE_ROOT=

say "setup"
start_app
step 01-where
click 540 186; pause 6
step 02-second-page
click 554 463; pause 2
# The key is not saved: asked first.
click 352 414
until_true "no first backup" backup_after none
pause 4
step 03-first-backup
FIRST=$(last_archive)
NAME=$(newest "$DISK_REPO")
borg_on "$DISK_REPO::$NAME" list --short > "$WORK/files"
grep -q "/Documents/notes.txt$" "$WORK/files" || fail "the file is not in the first backup"
grep -q "/.cache/tool/project/idea.txt$" "$WORK/files" || fail "the git repository in the caches is not in the first backup"
! grep -q "/.cache/thumbnails/picture$" "$WORK/files" || fail "the rest of the caches is in the backup"
say "ok: first backup, with the git repository in the caches and without the rest of them"

say "a change and a second backup"
printf 'second version\n' > "$LIVE/Documents/notes.txt"
click 994 135
until_true "no second backup" backup_after "$FIRST"
pause 4
step 04-second-backup
NAME=$(newest "$DISK_REPO")
[ "$(borg_on "$DISK_REPO" list --short | wc -l)" = 2 ] || fail "not two backups"
[ "$(cd "$WORK/check" && borg_extract "$DISK_REPO::$NAME" "${LIVE#/}/Documents/notes.txt")" = "second version" ] \
    || fail "the second backup does not have the change"
say "ok: the change is in the second backup"
stop_app

say "restore"
cp "$LIVE/Documents/notes.txt" "$WORK/expected"
rm -- "$LIVE/Documents/notes.txt"
start_app --path "$LIVE/Documents/notes.txt"
pause 8
step 05-versions
chord ctrl r; pause 4
step 06-restore-dialog
key Return; pause 6
step 07-restored
cmp "$LIVE/Documents/notes.txt" "$WORK/expected" || fail "the restored file is not the backed up one"
say "ok: restored the deleted file, the same bytes"
stop_app

say "a notification and its click"
env -i PATH="$PATH" DBUS_SESSION_BUS_ADDRESS="$BUS" python3 -I "$REPO/tools/fake-notifications.py" "$WORK/fifo" \
    > "$WORK/notifications.log" 2>&1 &
NOTIFY_PID=$!
until_true "no notification service" grep -q ready "$WORK/notifications.log"
# The window that a click starts is the real one, and writes down with what it was started.
printf '#!/bin/sh\necho "window token=$XDG_ACTIVATION_TOKEN" >> %q\necho $$ > %q\nexec %q "$@" >> %q 2>&1\n' \
    "$WORK/opened.log" "$WORK/clicked.pid" "$APP_BIN" "$WORK/clicked-app.log" > "$WORK/stand-in/cosmic-ext-canopus"
chmod +x "$WORK/stand-in/cosmic-ext-canopus"
: > "$WORK/opened.log"
env -i KUIPERBELT_LOG=stderr PATH="$WORK/stand-in:$PATH" HOME="$LIVE" XDG_DATA_HOME="$WORK/data" XDG_CONFIG_HOME="$WORK/config" \
    XDG_CACHE_HOME="$WORK/cache" XDG_STATE_HOME="$WORK/state" XDG_RUNTIME_DIR="$WORK/run" WAYLAND_DISPLAY="$SOCK" \
    DBUS_SESSION_BUS_ADDRESS="$BUS" DBUS_SYSTEM_BUS_ADDRESS="unix:path=$WORK/no-system-bus" BORG_BASE_DIR="$FIX/home/borg" \
    LANG=en_US.UTF-8 TZ=UTC "${IN[@]}" "$APPLET" > "$WORK/applet.log" 2>&1 &
APPLET_PID=$!
until_true "the applet did not start" grep -q "applet started" "$WORK/applet.log"
pause 3
# The disk is no longer known, and was last seen eight days ago.
"${IN[@]}" rm /dev/disk/by-uuid/Archive
python3 -I -c 'import json,sys,time
d = json.load(open(sys.argv[1]))
for s in d["sets"].values():
    s["disk_seen"] = (int(time.time()) - 8 * 86400) * 10**9
    s["notified"] = None
json.dump(d, open(sys.argv[1], "w"))' "$WORK/data/cosmic-ext-canopus/state.json"
# Asked for, so that the run is due.
: > "$STATE/now"
"${IN[@]}" "${RUNNER[@]}" > "$WORK/notify-run.log" 2>&1 || fail "the runner failed: $(cat "$WORK/notify-run.log")"
until_true "no notification with a button" grep -q "Plug in Archive.*'Open'" "$WORK/notifications.log"
step 08-waiting-for-the-disk
NUMBER=$(sed -n 's/^notify \([0-9]*\) .*/\1/p' "$WORK/notifications.log" | tail -1)
echo "click $NUMBER" > "$WORK/fifo"
until_true "the click opened no window" grep -q "started" "$WORK/clicked-app.log"
grep -qx "window token=made-up-token" "$WORK/opened.log" || fail "not once, with the token: $(cat "$WORK/opened.log")"
pause 6
step 09-opened-by-the-click
say "ok: the click opened the window"
# That window was started by the applet and is nobody's child here: by the id it wrote down.
kill "$(cat "$WORK/clicked.pid")" 2> /dev/null || true
kill "$APPLET_PID" 2> /dev/null || true
APPLET_PID=""

say "the way from Vorta"
rm -rf -- "$WORK/config/cosmic-ext-canopus" "$WORK/data" "$STATE"
python3 -I "$REPO/tools/vorta-db.py" "$WORK/data/Vorta" "$FIX/repo" "$REPO/crates/backups-import/tests/common/mod.rs"
python3 -I -c 'import sqlite3, sys
d = sqlite3.connect(sys.argv[1]); d.execute("UPDATE sourcedirmodel SET dir = ?", (sys.argv[2],)); d.commit()' \
    "$WORK/data/Vorta/settings.db" "$LIVE/Documents"
env -u WAYLAND_DISPLAY -u DISPLAY -u DBUS_SESSION_BUS_ADDRESS HOME="$FIX/home" BORG_BASE_DIR="$FIX/home/borg" \
    BORG_PASSPHRASE=made-up-passphrase borg list --short "$FIX/repo" > "$WORK/vortas"
start_app
step 10-where-with-vorta
click 540 357
wait_log "read 12 backups"
step 11-made-by-vorta
click 966 109; pause 6
step 12-switch
click 554 568
until_true "no settings" settings "d['sets'][0]['maker'] == 'Us'"
pause 4
step 13-set-vorta-manual
click 1006 212
until_true "Vorta was not opened" grep -q vorta "$WORK/opened.log"
python3 -I -c 'import sqlite3, sys
d = sqlite3.connect(sys.argv[1]); d.execute("UPDATE backupprofilemodel SET schedule_mode = \"off\""); d.commit()' \
    "$WORK/data/Vorta/settings.db"
# Turning it off there is enough: the backup comes by itself.
until_true "no backup into Vorta's repository" backup_after none
pause 6
step 14-first-after-vorta
borg_on "$FIX/repo" list --short > "$WORK/after"
[ "$(grep -c '^_\?Backups-tern-' "$WORK/after")" = 1 ] || fail "not one backup of ours: $(cat "$WORK/after")"
[ "$(grep -v '^_\?Backups-tern-' "$WORK/after")" = "$(cat "$WORK/vortas")" ] || fail "Vorta's backups changed"
say "ok: ours beside Vorta's, which are all there"
stop_app
start_app --past
pause 8
step 15-one-timeline
# The window's index: our backup is on the series of Vorta's, not on one of its own.
python3 -I -c 'import glob, sqlite3, sys
for name in glob.glob(sys.argv[1] + "/*/index.sqlite"):
    d = sqlite3.connect(name)
    count, series = d.execute("SELECT count(*), count(DISTINCT series) FROM archive").fetchone()
    if count == 13:
        sys.exit(0 if series == 1 else "%d series" % series)
sys.exit("no index with the thirteen backups")' "$WORK/data/cosmic-ext-canopus/index" || fail "not one timeline"
say "ok: one timeline"
chord ctrl comma; pause 3
wheel 915 500 30; pause 2
click 990 375; pause 2
click 970 332
until_true "not handed back" settings "'Other' in d['sets'][0]['maker']"
pause 3
step 16-handed-back
say "PASS"
