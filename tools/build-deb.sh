#!/usr/bin/env bash
# Builds the package and leaves it in dist/. The release workflow runs this on Ubuntu 24.04, the only system where the
# package gets its own BorgBackup, so a package built on a developer machine is never what ships.
# Needs root or sudo, and a Rust toolchain new enough for edition 2024 on PATH.
#   tools/build-deb.sh deps   only installs the packages that the build and the tests need
#   tools/build-deb.sh borg   only installs the BorgBackup that the package brings into this system, for the tests
#   tools/build-deb.sh        installs the packages and builds
set -euo pipefail
cd "$(dirname "$0")/.."

SUDO=""
[ "$(id -u)" = 0 ] || SUDO="sudo"

# The largest file the package source takes.
limit=26214400

if [ "${1:-}" = borg ]; then
    scripts/own-borg.sh fetch
    $SUDO pip install --break-system-packages --no-deps .own-borg/borgbackup-*.tar.gz
    # Where a package has it, and where a server's plain PATH finds it.
    $SUDO ln -sf "$(command -v borg)" /usr/bin/borg
    borg --version
    exit 0
fi

# debian/control lists rust-all, which on Ubuntu 24.04 is too old for edition 2024. The rustup toolchain stands in for
# it, so the other Build-Depends are installed by name and dpkg-buildpackage runs with -d.
$SUDO apt-get update
$SUDO env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    build-essential ca-certificates curl debhelper dpkg-dev fakeroot git just pkg-config \
    libacl1-dev liblz4-dev libssl-dev libwayland-dev libxkbcommon-dev libxxhash-dev libzstd-dev \
    python3-dev python3-msgpack python3-packaging python3-pkgconfig python3-setuptools
# What the tests start: the keyring on a bus of its own, an SSH server, mounted folders.
$SUDO env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    dbus-daemon e2fsprogs fuse3 gnome-keyring iproute2 openssh-client openssh-server python3-pip

[ "${1:-}" != deps ] || exit 0

cargo --version
rm -rf dist
mkdir dist
# The package build points cargo at vendored crates, which must not outlive it.
trap 'rm -rf .cargo .cargo-vendor' EXIT
dpkg-buildpackage -us -uc -b -d
mv ../"$(dpkg-parsechangelog -S Source)"_*.deb dist/
ls -l dist
size=$(stat -c %s dist/*.deb)
[ "$size" -le "$limit" ] || { echo "the package has $size bytes, more than $limit"; exit 1; }
