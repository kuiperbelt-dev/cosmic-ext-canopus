#!/bin/bash
# Drives the real window in a virtual desktop with clicks and keys, on the made-up fixture, and checks what is on disk.
# Needs `cargo build --workspace`. Never touches the live desktop or anything of the user's.
#
#   tools/e2e.sh [SHOTDIR]    with SHOTDIR, a screenshot of each step goes there
set -euo pipefail
REPO=$(cd "$(dirname "$0")/.." && pwd)
export VDESK_NAME=${VDESK_NAME:-backups-e2e}
source "$REPO/tools/desk.sh"
SHOTS=${1:-}
[ -z "$SHOTS" ] || mkdir -p "$SHOTS"
step() { [ -z "$SHOTS" ] || shot "$SHOTS/$1.png"; }
holds() { [ "$(cat "$1")" = "$2" ] || fail "$3: $(head -c 200 "$1")"; }

NOW_PLAN=$'# Garden plan, new\n\n- Bed 1: beans\n- Bed 7: squash along the fence'
LAST_PLAN=$'# Garden plan, new\n\n- Bed 1: beans'
OLD_PLAN=$'# Garden plan\n\n## North beds\n- Bed 1: peas, then beans\n- Bed 2: carrots\n- Bed 3: garlic (planted Oct 18)\n\n## To do\n- Order seed potatoes\n- Fix the hose reel'

desk_start
theme dark
start_app --past
GARDEN=$LIVE/Documents/Garden
TRASH=$WORK/data/Trash/files
step 01-first-run

# Open backups by address: type the address, Tab to the passphrase field.
open_fields
type_text "$FIX/repo"
key Tab; key Tab
# A wrong passphrase is said under its field, beside where the Open button was.
WORDS=40x12+275+270
plain $WORDS || fail "the first screen changed: something is under the passphrase"
type_text "not-the-passphrase"
key Return; pause 8
step 01a-wrong-passphrase
! plain $WORDS || fail "nothing said under the passphrase"
chord ctrl a
STOPPED=$(grep -c stopped "$WORK/app.log") || true
type_text "made-up-passphrase"
# A backup is running while the window opens them: it waits, and goes on by itself when that one ends.
: > "$WORK/holding"
env -u WAYLAND_DISPLAY -u DISPLAY -u DBUS_SESSION_BUS_ADDRESS HOME="$FIX/home" BORG_BASE_DIR="$FIX/home/borg" \
    borg with-lock "$FIX/repo" sh -c "touch '$WORK/held'; while [ -e '$WORK/holding' ]; do sleep 0.2; done" &
BACKUP_PID=$!
for _ in $(seq 100); do [ -e "$WORK/held" ] && break; sleep 0.1; done
[ -e "$WORK/held" ] || fail "no backup to wait for"
key Return
pause 14
step 01b-waiting
! grep -q "read .* backups" "$WORK/app.log" && [ "$(grep -c stopped "$WORK/app.log")" = "$STOPPED" ] || fail "it did not wait for the backup"
rm -- "$WORK/holding"
wait "$BACKUP_PID" || fail "the backup that was running failed"
just_look
grep -q " reading: 12 read, 0 failed, " "$WORK/state/cosmic-ext-canopus/reading.log" || fail "no line in the app's log"
! grep -q "Garden\|tern\|fix" "$WORK/state/cosmic-ext-canopus/reading.log" || fail "a name in the app's log"
say "ok: waited for a running backup, then read"
sidebar_off
step 02-home
SETTINGS=$(find "$WORK/data" -name window.json)
grep -q "$FIX/repo" "$SETTINGS" || fail "the place was not remembered"
! grep -rq "made-up-passphrase" "$WORK/data" "$WORK/config" "$WORK/cache" "$WORK/app.log" || fail "the passphrase was written"
! grep -q "Garden\|Documents" "$WORK/app.log" || fail "a file name in the log"
say "ok: opened by address; no passphrase and no file name written"

# Double clicks into Documents and Garden, a click on Garden plan.md, Ctrl+R, Replace, Restore.
then_folder click 300 192 2
then_folder click 300 231 2
step 03-garden
click 300 390
# Preview, Enter for its main button, then Esc takes away one thing at a time.
LIST=600x300+20+340
look "$WORK/list.png" $LIST
key space; pause 3; look "$WORK/preview.png" $LIST
key Return; pause 3
step 04-restore-from-preview
key Escape; pause 3; look "$WORK/now.png" $LIST
alike "$WORK/preview.png" "$WORK/now.png" || fail "Esc did not leave the preview under the restore dialog"
key Escape; pause 3; look "$WORK/now.png" $LIST
alike "$WORK/list.png" "$WORK/now.png" || fail "Esc did not close the preview"
say "ok: Enter and Esc on the preview and the dialog over it"

chord ctrl r; pause 3
step 04-restore-dialog
# The dialog's top and the places to restore to stay where they are, whatever is chosen.
TOP=320x210+282+80
MENU=170x110+662+410
look "$WORK/top.png" $TOP
CANCEL=80x34+668+580
look "$WORK/cancel.png" $CANCEL
for row in 228 280 199; do
    click 272 "$row"; pause 3
    step "04-target-$row"
    look "$WORK/now.png" $TOP
    alike "$WORK/top.png" "$WORK/now.png" || fail "the dialog moved when the place was chosen (row $row)"
    look "$WORK/now.png" $CANCEL
    alike "$WORK/cancel.png" "$WORK/now.png" || fail "the buttons moved when the place was chosen (row $row)"
    # Copies go beside what is there: nothing is in their way.
    [ "$row" != 228 ] || plain 500x180+282+330 || fail "a choice is offered for copies"
done
say "ok: nothing moves when the place is chosen"
# Esc closes the dropdown's list and not the dialog under it.
look "$WORK/closed.png" $MENU
click 745 390; pause 3; look "$WORK/open.png" $MENU
! alike "$WORK/closed.png" "$WORK/open.png" || fail "the dropdown did not open"
step 04-dropdown
key Escape; pause 3; look "$WORK/now.png" $TOP
alike "$WORK/top.png" "$WORK/now.png" || fail "Esc closed the dialog, not the dropdown"
look "$WORK/now.png" $MENU
! alike "$WORK/open.png" "$WORK/now.png" || fail "Esc did not close the dropdown"
say "ok: Esc closed the dropdown only"
click 745 390; pause 3
click 710 465; pause 2
key Return; pause 4
step 05-restored
holds "$GARDEN/Garden plan.md" "$LAST_PLAN" "Replace did not put the backup in place"
holds "$TRASH/Garden plan.md" "$NOW_PLAN" "the replaced file is not in the Trash"
say "ok: replaced, the current file went to the Trash"
chord ctrl z; pause 3
step 06-undone
holds "$GARDEN/Garden plan.md" "$NOW_PLAN" "Undo did not bring the file back"
say "ok: undone, with no dialog left to do it from"

# Check box on the file that is gone now, Restore…, Enter.
[ ! -e "$GARDEN/Seed order 2027.ods" ] || fail "the fixture changed"
click 44 429; pause 3
click 798 678; pause 5
key Return; pause 4
step 07-brought-back
[ "$(stat -c %s "$GARDEN/Seed order 2027.ods")" = 48000 ] || fail "the deleted file did not come back"
say "ok: a deleted file came back"
key Escape; pause 3

# Both shortcut keys, and "Change…" in Settings, which must not leave the drawer over the page it leads to.
DRAWER=300x40+650+60
look "$WORK/page.png" $DRAWER
for k in question slash; do
    chord ctrl "$k"; pause 3; look "$WORK/now.png" $DRAWER
    ! alike "$WORK/page.png" "$WORK/now.png" || fail "Ctrl and $k did not open the shortcuts"
    key Escape; pause 3; look "$WORK/now.png" $DRAWER
    alike "$WORK/page.png" "$WORK/now.png" || fail "Esc did not close the shortcuts"
done
say "ok: the shortcuts keys"

# Earlier three times reaches 11:00 AM; the plan there is another one. Restore it next to the current file.
then_folder click 940 81
then_folder click 940 81
then_folder click 940 81
step 08-earlier
click 300 351
chord ctrl r; pause 2
click 272 228; pause 2
step 09-next-to
key Return; pause 4
holds "$GARDEN/Garden plan (Mar 10, 11 AM).md" "$OLD_PLAN" "the older version is not beside the current one"
holds "$GARDEN/Garden plan.md" "$NOW_PLAN" "the current file changed"
say "ok: an earlier version restored next to the current one"

# Search, then versions of what was found.
chord ctrl f; type_text "frost"; pause 2
step 10-search
key Return; pause 3
step 11-versions
key Escape; pause 3; key Escape; pause 3
chord ctrl comma; pause 3
# The path of the repository takes one or two lines beside the button, which is centered on them.
click 989 323; pause 3
step 11b-other-backups
plain 60x30+980+310 || fail "the Settings drawer stayed over the page it led to"
say "ok: Change… closed the drawer"
stop_app

# The command line opens one file's versions; restore it from there.
rm -- "$GARDEN/Garden plan (Mar 10, 11 AM).md"
start_app --path "$GARDEN/Garden plan.md"
pause 3
step 12-path
sidebar_off
# After a restart the passphrase is not known: type it in the banner.
click 160 113
type_text "made-up-passphrase"
key Return
wait_log "read 0 backups, 0 failed"
step 13-unlocked
chord ctrl r; pause 2
click 272 228; pause 2
key Return; pause 4
copies=("$GARDEN"/Garden\ plan\ \(*.md)
[ "${#copies[@]}" = 1 ] && [ -f "${copies[0]}" ] || fail "no restore from --path"
# The passphrase is not known after a restart, so it was asked for.
say "ok: --path opened the file's versions"
say "PASS"

# Into another folder, chosen in the folder dialog.
desk_stop
trap - EXIT
VDESK_NAME=backups-folder bash "$REPO/tools/folder.sh" ${SHOTS:+"$SHOTS/folder"}

# The same window against a server, which is this machine's own sshd.
if [ -x /usr/sbin/sshd ]; then
    VDESK_NAME=backups-ssh exec bash "$REPO/tools/ssh.sh" ${SHOTS:+"$SHOTS"}
fi
