#!/bin/bash
# Restores into another folder, chosen in the system's folder dialog: a virtual desktop's stand-in portal answers for
# the user. Checks what is on disk, there and at the original place. Needs `cargo build --workspace`.
#
#   tools/folder.sh [SHOTDIR]    with SHOTDIR, a screenshot of each step goes there
set -euo pipefail
REPO=$(cd "$(dirname "$0")/.." && pwd)
export VDESK_NAME=${VDESK_NAME:-backups-folder}
source "$REPO/tools/desk.sh"
SHOTS=${1:-}
[ -z "$SHOTS" ] || mkdir -p "$SHOTS"
step() { [ -z "$SHOTS" ] || shot "$SHOTS/$1.png"; }
tree() { (cd "$1" && find . -type f -exec sha256sum {} + | LC_ALL=C sort -k2); }

desk_start
vdesk portal > /dev/null 2>&1 || fail "no stand-in portal"
theme dark
start_app --past
open_fields
type_text "$FIX/repo"
key Tab; key Tab
type_text "made-up-passphrase"
key Return
just_look
sidebar_off

OUT="$WORK/chosen folder"
mkdir -p "$OUT"
tree "$LIVE" > "$WORK/before"

# Documents, Restore, Another folder…, but the folder dialog is canceled: nothing is chosen and nothing starts.
click 300 192
vdesk choose --cancel > /dev/null
chord ctrl r; pause 3
step 01-dialog
click 272 280; pause 3
step 02-canceled
[ -z "$(ls -A "$OUT")" ] || fail "something was restored without a folder"
kill -0 "$APP_PID" 2> /dev/null || fail "the app went away when the folder dialog was canceled"

# Again, now with a folder.
vdesk choose "$OUT" > /dev/null
click 272 280; pause 3
step 03-chosen
key Return; pause 6
step 04-restored
[ -f "$OUT/Documents/Garden/Garden plan.md" ] || fail "not in the chosen folder: $(cd "$OUT" && find . | head)"
grep -q "Bed 1" "$OUT/Documents/Garden/Garden plan.md" || fail "the restored file holds something else"
tree "$LIVE" | cmp -s - "$WORK/before" || fail "the original place changed"
say "ok: restored into the chosen folder, the original place untouched"

# Undo takes it out again.
chord ctrl z; pause 4
step 05-undone
[ -z "$(find "$OUT" -type f)" ] || fail "Undo left files: $(find "$OUT" -type f | head -3)"
tree "$LIVE" | cmp -s - "$WORK/before" || fail "Undo changed the original place"
say "PASS"
