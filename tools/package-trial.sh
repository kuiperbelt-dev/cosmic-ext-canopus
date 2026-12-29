#!/bin/bash
# Installs a package in a fresh container the way a person would, and makes, checks, restores and reads backups of
# made-up files with what it installed. "Show in Files" is not tried: the AppArmor profile of the computer that runs the
# containers can keep their fusermount3 from working.
#
#   tools/package-trial.sh DEB IMAGE [GROUP...]     IMAGE: ubuntu:24.04, ubuntu:26.04 or debian:13
#                                                   GROUPs of tools/runner-trial.py. Unless given, all but "disk",
#                                                   which needs the disks in /dev that a container does not see.
#
# BINS is the folder of make-fixture and backups, target/debug unless set. Build them where the package was built: they
# have to run in IMAGE. WITH_OLD_BORG=1 also installs the system's own borgbackup, which then reads what the app wrote.
set -euo pipefail
cd "$(dirname "$0")/.."
deb=$(realpath "$1") image=$2
shift 2
bins=$(realpath "${BINS:-target/debug}")

# One case makes a container of its own in there, and one mounts folders.
cpus=$(nproc)
docker run --rm -i --cpus $((cpus < 8 ? cpus : 8)) --cap-add SYS_ADMIN --security-opt apparmor=unconfined \
    --security-opt seccomp=unconfined --security-opt systempaths=unconfined \
    -e OLD="${WITH_OLD_BORG:-}" -e GROUPS_TO_RUN="${*:-main folders places full}" \
    -v "$deb":/package.deb:ro -v "$PWD/tools":/top/tools:ro -v "$bins":/bins:ro "$image" bash -euo pipefail <<'IN'
export DEBIAN_FRONTEND=noninteractive
pkg=$(dpkg-deb -f /package.deb Package)
own=/usr/lib/$pkg/borg
apt-get update -qq
apt-get install -y /package.deb > /tmp/apt.log 2>&1 || { tail -20 /tmp/apt.log; exit 1; }
echo "installed on $(. /etc/os-release; echo "$PRETTY_NAME"): $(dpkg-query -W -f='${Version}, ${Installed-Size} KiB' $pkg)"
echo "borg on PATH: $(borg --version 2>/dev/null || echo none)"
[ ! -x $own/bin/python3 ] || echo "the app's own: $($own/bin/borg --version), start $( { TIMEFORMAT=%R; time $own/bin/borg --version > /dev/null; } 2>&1) s"
for f in /usr/bin/$pkg*; do ! ldd "$f" | grep "not found"; done

[ -z "$OLD" ] || apt-get install -y borgbackup > /dev/null 2>&1
# iproute2 is on every real system. Without it Python, and so borg, takes this computer for another one at each start.
apt-get install -y dbus gnome-keyring iproute2 python3-gi util-linux > /dev/null 2>&1
if ! command -v borg > /dev/null; then
    # The trial looks at the repository with a borg of its own.
    ln -s $own/bin/borg /usr/local/bin/borg
fi
echo "the trial looks with: $(borg --version)"

useradd -m ada
work=/var/tmp/work; install -d -o ada $work
as_ada() { setpriv --reuid=ada --regid=ada --init-groups env HOME=/home/ada USER=ada "$@"; }
as_ada python3 -I /top/tools/runner-trial.py --work $work --runner /usr/bin/cosmic-ext-canopus-run \
    --fixture /bins/make-fixture $GROUPS_TO_RUN

echo "--- browsing"
as_ada /bins/make-fixture $work/fx
backups() {
    as_ada env XDG_DATA_HOME=$work/browse /bins/backups --repo $work/fx/repo --passphrase-fd 9 "$@" 9<<< "made-up-passphrase"
}
# Quick with the borg the reader knows. Otherwise the person is asked first, and the plain command reads.
plain=
backups index > /tmp/out 2>&1 || { cat /tmp/out; plain=--plain; backups --plain index > /tmp/out 2>&1; }
echo "read by: ${plain:-the reader}"
backups $plain archives
as_ada_borg() { as_ada env BORG_BASE_DIR=$work/fx/home/borg BORG_PASSPHRASE=made-up-passphrase borg "$@"; }
name=$(as_ada_borg list --last 1 --format '{archive}' $work/fx/repo)
install -d -o ada $work/extracted
(cd $work/extracted && as_ada_borg extract $work/fx/repo::"$name")
n=0
while IFS= read -r -d '' file; do
    # The plain command cannot name these; docs/DESIGN.md says so.
    [ -z "$plain" ] || iconv -f UTF-8 -t UTF-8 <<< "$file" > /dev/null 2>&1 || continue
    backups $plain cat newest "$file" > /tmp/got
    cmp /tmp/got "$work/extracted/$file"
    n=$((n + 1))
done < <(cd $work/extracted && find home -type f -print0)
[ $n -gt 0 ]
echo "$n files of $name read the same as from borg extract"

echo "--- removing the package"
dpkg -L $pkg > /tmp/files
users_borg=$([ -z "$OLD" ] || /usr/bin/borg --version)
apt-get remove -y $pkg > /dev/null 2>&1
while read -r f; do
    [ ! -f "$f" ] && [ ! -L "$f" ] || { echo "left behind: $f"; exit 1; }
done < /tmp/files
# Also nothing that was made after installing. Debian's note of which user units are turned on goes with a purge.
apt-get purge -y $pkg > /dev/null 2>&1
# The made-up user's folders and dpkg's records stay.
left=$(find / -xdev -path "*${pkg//-/[-_]}*" ! -path '/home/*' ! -path '/var/tmp/*' ! -path '/var/lib/dpkg/*' \
    ! -path '/top/*' ! -path '/bins/*')
[ -z "$left" ] || { echo "left behind: $left"; exit 1; }
[ -z "$OLD" ] || [ "$(/usr/bin/borg --version)" = "$users_borg" ] || { echo "the user's own borg changed"; exit 1; }
echo "all as it should be"
IN
