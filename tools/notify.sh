#!/bin/bash
# A click on the runner's notification, in a virtual desktop: the applet opens the window, once, and only for a
# click from the notification service. The notification service is a stand-in (tools/fake-notifications.py).
# Needs `cargo build --workspace`.
set -euo pipefail
REPO=$(cd "$(dirname "$0")/.." && pwd)
export VDESK_NAME=${VDESK_NAME:-backups-notify}
APPLET=${APPLET:-$REPO/target/debug/cosmic-ext-canopus-applet}
say() { echo "$(date +%H:%M:%S.%3N) $*" >&2; }
fail() {
    say "FAIL: $*"
    [ -z "${WORK:-}" ] || tail -20 "$WORK"/*.log >&2
    exit 1
}
[ -x "$APPLET" ] || fail "build first: cargo build --workspace"
WORK=$(mktemp -d "${TMPDIR:-/tmp}/backups-notify.XXXXXX")
PIDS=()
stop() {
    [ ${#PIDS[@]} -eq 0 ] || kill "${PIDS[@]}" 2> /dev/null || true
    vdesk stop > /dev/null 2>&1 || true
    rm -rf -- "$WORK"
}
trap stop EXIT
vdesk start 800x600 > /dev/null 2>&1 || fail "vdesk did not start"
ENV_FILE=$XDG_RUNTIME_DIR/vdesk-$VDESK_NAME/env
SOCK=$XDG_RUNTIME_DIR/$(sed -n 's/^WAYLAND_DISPLAY=//p' "$ENV_FILE")
BUS=$(sed -n 's/^DBUS_SESSION_BUS_ADDRESS=//p' "$ENV_FILE")
mkdir -p "$WORK/home" "$WORK/state/cosmic-ext-canopus" "$WORK/run" "$WORK/bin"
chmod 700 "$WORK/run"
STATE=$WORK/state/cosmic-ext-canopus
# The window is a stand-in that writes down how it was started.
printf '#!/bin/sh\necho "opened $* token=$XDG_ACTIVATION_TOKEN" >> %q\n' "$WORK/opened.log" > "$WORK/bin/cosmic-ext-canopus"
chmod +x "$WORK/bin/cosmic-ext-canopus"
: > "$WORK/opened.log"

env -i PATH="$PATH" DBUS_SESSION_BUS_ADDRESS="$BUS" python3 -I "$REPO/tools/fake-notifications.py" "$WORK/fifo" \
    > "$WORK/notifications.log" 2>&1 &
PIDS+=($!)

# wait_for FILE PATTERN COUNT
wait_for() {
    for _ in $(seq 100); do [ "$(grep -c -- "$2" "$1" 2> /dev/null)" -ge "$3" ] && return; sleep 0.1; done
    fail "not $3 times '$2' in ${1##*/}"
}
wait_for "$WORK/notifications.log" ready 1
# The runner's own sending, built once and run on the bus of the virtual desktop.
TEST=$(cd "$REPO" && env -u DBUS_SESSION_BUS_ADDRESS cargo test -p backups-make --lib --no-run --message-format=short 2>&1 \
    | sed -n 's/.*Executable.*(\(.*\))$/\1/p')
[ -x "$REPO/$TEST" ] || fail "no test program"
send() {
    env -i PATH="$PATH" HOME="$WORK/home" DBUS_SESSION_BUS_ADDRESS="$BUS" BACKUPS_NOTIFY_STATE="$STATE" \
        "$REPO/$TEST" --ignored --exact notify::tests::sends_one > "$WORK/send.log" 2>&1 || fail "could not send"
}

say "without the applet: no button"
send
wait_for "$WORK/notifications.log" "notify 1 .*actions=\[\]" 1
[ ! -e "$STATE/notifications.json" ] || fail "a notification without a button was written down"

say "with two applets, as on two screens"
for n in 1 2; do
    env -i KUIPERBELT_LOG=stderr PATH="$WORK/bin:$PATH" HOME="$WORK/home" XDG_STATE_HOME="$WORK/state" XDG_CONFIG_HOME="$WORK/home/config" \
        XDG_DATA_HOME="$WORK/home/data" XDG_CACHE_HOME="$WORK/home/cache" XDG_RUNTIME_DIR="$WORK/run" \
        WAYLAND_DISPLAY="$SOCK" DBUS_SESSION_BUS_ADDRESS="$BUS" DBUS_SYSTEM_BUS_ADDRESS="unix:path=$WORK/no-system-bus" \
        "$APPLET" > "$WORK/applet$n.log" 2>&1 &
    PIDS+=($!)
    wait_for "$WORK/applet$n.log" "applet started" 1
done
sleep 2
send
wait_for "$WORK/notifications.log" "notify 2 .*actions=\['default', 'Open'\]" 1
grep -q '"id":2' "$STATE/notifications.json" || fail "the notification was not written down"

say "a click from another sender with the same id"
echo "forged 2" > "$WORK/fifo"
wait_for "$WORK/notifications.log" "sent forged 2" 1
sleep 2
[ ! -s "$WORK/opened.log" ] || fail "a forged click opened the window"

say "a click"
echo "click 2" > "$WORK/fifo"
wait_for "$WORK/opened.log" "opened" 1
sleep 2
[ "$(cat "$WORK/opened.log")" = "opened  token=made-up-token" ] || fail "not opened once with the token"
grep -q '"id":2' "$STATE/notifications.json" && fail "a closed notification is still remembered"
say "PASS"
