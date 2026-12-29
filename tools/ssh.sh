#!/bin/bash
# The window against a server: this machine's own `sshd` on a high port, with keys and settings below a temporary
# folder, serving the made-up repository. Nothing of the user's SSH setup is read or written: the client is a wrapper
# that replaces the configuration, keys and known hosts, and the server takes none of them either.
#
#   tools/ssh.sh [SHOTDIR]    needs `cargo build --workspace` and an installed sshd
set -euo pipefail
REPO=$(cd "$(dirname "$0")/.." && pwd)
export VDESK_NAME=${VDESK_NAME:-backups-ssh}
SHOTS=${1:-}
[ -z "$SHOTS" ] || mkdir -p "$SHOTS"
source "$REPO/tools/desk.sh"
step() { [ -z "$SHOTS" ] || shot "$SHOTS/ssh-$1.png"; }
SSHD_PID=""

# The server's process and everything it started, and only those.
tree() {
    local child
    echo "$1"
    for child in $(pgrep -P "$1" || true); do tree "$child"; done
}
stop_sshd() {
    [ -n "$SSHD_PID" ] || return 0
    local all
    all=$(tree "$SSHD_PID")
    # shellcheck disable=SC2086
    { kill -CONT $all; kill $all; } 2> /dev/null || true
    SSHD_PID=""
}

desk_start
trap 'desk_end stop_sshd' EXIT
theme dark
S=$WORK/ssh
PORT=$((20000 + RANDOM % 20000))
mkdir -p "$S/bin" "$S/server"
chmod 700 "$S"
ssh-keygen -q -t ed25519 -N "" -f "$S/host"
ssh-keygen -q -t ed25519 -N "" -f "$S/user"
cp "$S/user.pub" "$S/authorized_keys"
echo "[127.0.0.1]:$PORT $(cut -d' ' -f1,2 "$S/host.pub")" > "$S/known_hosts"
cat > "$S/sshd_config" <<END
ListenAddress 127.0.0.1
Port $PORT
HostKey $S/host
AuthorizedKeysFile $S/authorized_keys
PidFile $S/sshd.pid
StrictModes no
UsePAM no
PasswordAuthentication no
KbdInteractiveAuthentication no
PermitUserRC no
PermitUserEnvironment no
ForceCommand env -i HOME=$S/server BORG_BASE_DIR=$S/server PATH=/usr/bin:/bin borg serve --restrict-to-path $FIX
END
cat > "$S/bin/ssh" <<END
#!/bin/sh
echo "\$@" >> $S/calls
exec /usr/bin/ssh -F /dev/null -o UserKnownHostsFile=$S/known_hosts -o GlobalKnownHostsFile=/dev/null \\
    -o IdentityFile=$S/user -o IdentitiesOnly=yes -o IdentityAgent=none -o StrictHostKeyChecking=yes "\$@"
END
chmod +x "$S/bin/ssh"
/usr/sbin/sshd -D -f "$S/sshd_config" -E "$S/sshd.log" &
SSHD_PID=$!
sleep 1
kill -0 "$SSHD_PID" 2> /dev/null || { cat "$S/sshd.log" >&2; fail "sshd did not start"; }

export APP_PATH="$S/bin:$PATH"
start_app --past
GARDEN=$LIVE/Documents/Garden

open_fields
type_text "ssh://127.0.0.1:$PORT$FIX/repo"
key Tab; key Tab
type_text "made-up-passphrase"
key Return
just_look
sidebar_off
[ -s "$S/calls" ] || fail "not opened over ssh"
step 3-browse
say "ok: opened and read over SSH"

then_folder click 300 192 2
then_folder click 300 231 2
click 300 390
key space
pause 8
step 4-preview
key Escape
pause 2

chord ctrl r
pause 4
click 745 390
pause 3
click 710 465
pause 2
key Return
pause 10
[ "$(cat "$GARDEN/Garden plan.md")" = $'# Garden plan, new\n\n- Bed 1: beans' ] || fail "nothing restored over SSH"
step 5-restored
say "ok: browsed, previewed and restored"

# The server stops answering, with the connection open.
# shellcheck disable=SC2046
kill -STOP $(tree "$SSHD_PID")
before=$SECONDS
click 300 351
key space
pause 3
step 6-frozen-waiting
# A server that was there is tried for two minutes before that is an error.
for _ in $(seq 200); do grep -q "stopped:" "$WORK/app.log" && break; sleep 1; done
grep -q "stopped:" "$WORK/app.log" || fail "a frozen server is waited for without end"
say "preview against a frozen server: $((SECONDS - before)) s"
pause 2
step 7-frozen-message
key Escape
pause 2
key F5
pause 3
step 8-reading-again
click 1040 671
pause 3
step 9-cancel
stop_sshd
say "PASS"
