# Sourced by the window checks: the window in a virtual desktop on the made-up fixture, never on the live one.
# Needs REPO set. Everything lives below $WORK.
export VDESK_NAME=${VDESK_NAME:-backups-window}
SIZE_W=${SIZE_W:-1100}
SIZE_H=${SIZE_H:-720}
# March 10, 2027, 15:00 UTC: "now" in the fixture's story.
NOW=1804690800
BIN=${BIN:-$REPO/target/debug/cosmic-ext-canopus}
MAKE=${MAKE_FIXTURE:-$REPO/target/debug/make-fixture}
APP_PID=""
WORK=""

say() { echo "$(date +%H:%M:%S.%3N) $*" >&2; }
fail() { say "FAIL: $*"; [ -z "$WORK" ] || [ -z "${SHOTS:-}" ] || cp "$WORK/app.log" "$SHOTS/failed.log" 2> /dev/null; [ -z "${SHOTS:-}" ] || vdesk shot "$SHOTS/failed.png" > /dev/null 2>&1; [ -n "$WORK" ] && tail -20 "$WORK/app.log" >&2; exit 1; }

desk_stop() {
    local code=0 ENDING=1
    stop_app || code=1
    [ -z "${POINTER_PID:-}" ] || kill "$POINTER_PID" 2> /dev/null || true
    vdesk stop > /dev/null 2>&1 || true
    [ -z "$WORK" ] || { chmod -R u+w "$WORK" 2> /dev/null; rm -rf -- "$WORK"; }
    return "$code"
}

# desk_end [COMMAND]: for the EXIT trap. Runs the command, stops everything and keeps the script's own exit code.
desk_end() {
    local code=$?
    ${1:-true} || true
    desk_stop || code=1
    exit "$code"
}

desk_start() {
    [ -x "$BIN" ] && [ -x "$MAKE" ] || fail "build first: cargo build --workspace"
    WORK=$(mktemp -d "${TMPDIR:-/tmp}/backups-desk.XXXXXX")
    trap desk_end EXIT
    env -u WAYLAND_DISPLAY -u DISPLAY -u DBUS_SESSION_BUS_ADDRESS "$MAKE" "$WORK/fix" > "$WORK/fixture.log" 2>&1 \
        || { cat "$WORK/fixture.log" >&2; fail "no fixture"; }
    FIX=$WORK/fix
    LIVE=$FIX/live/home/ada
    vdesk start "${SIZE_W}x${SIZE_H}" > /dev/null 2>&1 || fail "vdesk did not start"
    local env_file=$XDG_RUNTIME_DIR/vdesk-$VDESK_NAME/env
    SOCK=$XDG_RUNTIME_DIR/$(sed -n 's/^WAYLAND_DISPLAY=//p' "$env_file")
    BUS=$(sed -n 's/^DBUS_SESSION_BUS_ADDRESS=//p' "$env_file")
    # One pointer for the whole run: what a pointer sends just before it goes away can be lost.
    coproc POINTER { python3 -I "$REPO/tools/vinput.py" "$SOCK" "$SIZE_W" "$SIZE_H"; }
}

# theme dark|light
theme() {
    local dir=$WORK/config/cosmic/com.system76.CosmicTheme.Mode/v1 v=false
    [ "$1" = dark ] && v=true
    mkdir -p "$dir"
    echo -n "$v" > "$dir/is_dark"
    echo -n false > "$dir/auto_switch"
}

start_app() {
    : > "$WORK/app.log"
    # APP_PATH puts stand-ins before the real programs; APP_ENV adds variables.
    env -i KUIPERBELT_LOG=stderr PATH="${APP_PATH:-$PATH}" BACKUPS_DISKS= BACKUPS_ROOT="$WORK/root" ${APP_ENV:-} HOME="$LIVE" XDG_DATA_HOME="$WORK/data" XDG_CONFIG_HOME="$WORK/config" \
        XDG_CACHE_HOME="$WORK/cache" XDG_STATE_HOME="$WORK/state" XDG_RUNTIME_DIR="${APP_RUNTIME:-$XDG_RUNTIME_DIR}" BORG_BASE_DIR="$FIX/home/borg" \
        WAYLAND_DISPLAY="$SOCK" DBUS_SESSION_BUS_ADDRESS="$BUS" DBUS_SYSTEM_BUS_ADDRESS="unix:path=$WORK/no-system-bus" COSMIC_DISABLE_DIRECT_SCANOUT=1 LANG=en_US.UTF-8 \
        TZ=UTC BACKUPS_NOW=$NOW BACKUPS_LIVE_ROOT="${LIVE_ROOT-$FIX/live}" "$BIN" "$@" > "$WORK/app.log" 2>&1 &
    APP_PID=$!
    for _ in $(seq 600); do grep -q started "$WORK/app.log" && break; sleep 0.1; done
    pause 2
    kill -0 "$APP_PID" 2> /dev/null || fail "the app did not stay up"
}

stop_app() {
    [ -z "$APP_PID" ] && return
    kill "$APP_PID" 2> /dev/null || true
    wait "$APP_PID" 2> /dev/null || true
    APP_PID=""
    # A panic in a thread of its own leaves the window up, so only the log tells.
    ! grep -a panicked -A2 "$WORK/app.log" >&2 || { [ -z "${ENDING:-}" ] || return 1; fail "the app panicked"; }
}

# wait_log PATTERN: until the app has said it.
wait_log() {
    for _ in $(seq 3000); do grep -q -- "$1" "$WORK/app.log" && { pause 1.5; return; }; sleep 0.1; done
    fail "no '$1' in the log"
}
# The scripts start on the past backups (`--past`) and hide the sidebar, so that the page has the whole width.
# A narrow window has no sidebar to hide.
sidebar_off() { [ "$SIZE_W" -lt 600 ] || { click 31 24; pause 2; }; }
# open_fields: the page for backups that exist, from its row on the first page; the address has the keyboard, and two
# Tabs lead to the passphrase. A narrow window wraps the title.
open_fields() { click $((SIZE_W / 2)) $((SIZE_W < 600 ? 436 : 432)); pause 2; }
# just_look: from "There are already backups here" to the backups themselves, once they are read.
just_look() { wait_log "read .* backups, 0 failed"; click 662 337; pause 3; }
# then_folder COMMAND...: runs it and waits until another folder listing is on screen.
then_folder() {
    local before
    before=$(grep -c "folder of" "$WORK/app.log") || true
    "$@"
    for _ in $(seq 1200); do
        [ "$(grep -c "folder of" "$WORK/app.log")" -gt "$before" ] && { pause 1; return; }
        sleep 0.1
    done
    fail "no folder after: $*"
}
shot() { vdesk shot "$1" > /dev/null; }
# look FILE WxH+X+Y: that part of the screen as it is now.
look() { shot "$WORK/look.png"; magick "$WORK/look.png" -crop "$2" +repage "$1"; }
# plain WxH+X+Y: that part of the screen is one color, so nothing is drawn there.
plain() { look "$WORK/plain.png" "$1"; [ "$(magick "$WORK/plain.png" -format %k info:)" = 1 ]; }
# alike A B: not a pixel differs.
alike() { [ "$(magick compare -metric AE "$1" "$2" null: 2>&1 | cut -d' ' -f1)" = 0 ]; }
# SLOW=3 stretches every wait, for a busy machine.
pause() { sleep "$(awk "BEGIN { print ${1:-0.6} * ${SLOW:-1} }")"; }
# click X Y [times]
click() {
    local cmds="move $(($1 - 1)) $2"$'\n'"wait 0.1"$'\n'"move $1 $2"$'\n'"wait 0.1" line i
    for i in $(seq "${3:-1}"); do cmds+=$'\ndown\nwait 0.05\nup\nwait 0.08'; done
    while IFS= read -r line; do
        echo "$line" >&"${POINTER[1]}"
        read -r -t 60 _ <&"${POINTER[0]}" || fail "pointer"
    done <<< "$cmds"
    pause
}
# wheel X Y NOTCHES: down, with the pointer at X Y.
wheel() {
    local line
    for line in "move $1 $2" "wait 0.1" "scroll $3"; do
        echo "$line" >&"${POINTER[1]}"
        read -r -t 60 _ <&"${POINTER[0]}" || fail "pointer"
    done
    pause
}
type_text() { vdesk type "$1" > /dev/null; pause; }
key() { vdesk key "$1" > /dev/null; pause; }
# chord MOD KEY
chord() { vdesk sh wtype -M "$1" -k "$2" -m "$1" > /dev/null; pause; }
