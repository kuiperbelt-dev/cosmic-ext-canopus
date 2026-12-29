# Sourced after desk.sh: what making backups needs in the virtual desktop. A made-up disk, a made-up keyring, a
# stand-in for systemd and the runner, and a made-up computer name.

# making_start: after desk_start.
# IN, a command prefix, puts the stand-ins and the app into a namespace. RUNNER, a command, makes starting the
# service start the real runner.
making_start() {
    [ -n "${IN+set}" ] || IN=()
    [ -n "${RUNNER+set}" ] || RUNNER=()
    mkdir -p "$WORK/disk/Archive" "$WORK/run" "$WORK/keyring/home" "$WORK/keyring/data" "$WORK/keyring/run"
    chmod 700 "$WORK/run" "$WORK/keyring/run"
    printf made-up-keyring-password | env -i PATH="$PATH" HOME="$WORK/keyring/home" \
        XDG_DATA_HOME="$WORK/keyring/data" XDG_RUNTIME_DIR="$WORK/keyring/run" DBUS_SESSION_BUS_ADDRESS="$BUS" \
        gnome-keyring-daemon --foreground --components=secrets --unlock > /dev/null 2>&1 &
    KEYRING_PID=$!
    STATE=$WORK/state/cosmic-ext-canopus
    env -i PATH="$PATH" DBUS_SESSION_BUS_ADDRESS="$BUS" XDG_RUNTIME_DIR="$WORK/run" \
        "${IN[@]}" python3 -I "$REPO/tools/fake-systemd.py" "$STATE" "${NOW:-0}" "${RUNNER[@]}" > "$WORK/systemd.log" 2>&1 &
    SYSTEMD_PID=$!
    for _ in $(seq 100); do grep -q ready "$WORK/systemd.log" && break; sleep 0.1; done
    # A made-up computer: what runs and is installed on this one is not looked at. A Vorta runs on it.
    mkdir -p "$WORK/root/proc/1"
    printf 'vorta\0' > "$WORK/root/proc/1/cmdline"
    # The computer is called tern, and Vorta is not the real one.
    mkdir -p "$WORK/stand-in"
    printf '#!/bin/sh\necho "vorta $*" >> %q\n' "$WORK/opened.log" > "$WORK/stand-in/vorta"
    cp "$WORK/stand-in/vorta" "$WORK/stand-in/cosmic-settings"
    if [ ${#IN[@]} -eq 0 ]; then
        printf '#!/bin/sh\nexec unshare --user --map-current-user --keep-caps --uts sh -c '\''hostname tern; exec "$0" "$@"'\'' %q "$@"\n' \
            "$BIN" > "$WORK/stand-in/app"
    else
        printf '#!/bin/sh\nexec %s %q "$@"\n' "$(printf '%q ' "${IN[@]}")" "$BIN" > "$WORK/stand-in/app"
    fi
    chmod +x "$WORK/stand-in"/*
    BIN=$WORK/stand-in/app
    APP_PATH=$WORK/stand-in:$PATH
    APP_RUNTIME=$WORK/run
    APP_ENV="BACKUPS_DISKS=Archive=$WORK/disk/Archive RUST_BACKTRACE=1"
}

making_stop() {
    [ -z "${SYSTEMD_PID:-}" ] || kill "$SYSTEMD_PID" 2> /dev/null || true
    [ -z "${KEYRING_PID:-}" ] || kill "$KEYRING_PID" 2> /dev/null || true
}
