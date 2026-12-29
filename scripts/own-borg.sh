#!/bin/bash
# The BorgBackup that the package brings for Ubuntu 24.04 and Pop!_OS 24.04, whose own is 1.2.
#   own-borg.sh fetch       downloads the source release into .own-borg and checks it
#   own-borg.sh build ROOT  builds it with this system's Python into ROOT/usr/lib/cosmic-ext-canopus/borg
#
# The folder is a Python environment on top of the system's, so its interpreter finds this borg first, and msgpack and
# packaging in the system's packages. Its bytecode is made here: nobody can write to the folder later.
#
# For a new version, change VERSION and SHA256 (from https://pypi.org/project/borgbackup/#files), run the tests with it,
# and add it to TESTED in crates/backups-core/src/link.rs.
set -euo pipefail
VERSION=1.4.5
SHA256=4f9a5fe584c504b15485841236750dea16aa7cd2ddbc4a594e9d2ce5c49c4508
URL=https://files.pythonhosted.org/packages/source/b/borgbackup/borgbackup-$VERSION.tar.gz
HOME_DIR=/usr/lib/cosmic-ext-canopus/borg

cd "$(dirname "$0")/.."
source=.own-borg/borgbackup-$VERSION.tar.gz

fetch() {
    mkdir -p .own-borg
    if [ ! -f "$source" ]; then
        curl -fsSL --retry 3 -o "$source.part" "$URL"
        mv "$source.part" "$source"
    fi
    echo "$SHA256  $source" | sha256sum --check --quiet
}

build() {
    local root python own lib said
    root=$(realpath -m "$1")
    fetch
    work=$(mktemp -d)  # not local: the trap runs after this function
    trap 'rm -rf "$work"' EXIT
    tar -xzf "$source" -C "$work" --strip-components=1
    # Everything setup.py needs is in the script itself. The project file asks for newer build tools than 24.04 has,
    # and only for making a wheel.
    rm "$work/pyproject.toml"
    python=python$(/usr/bin/python3 -I -c 'import sys; print("%d.%d" % sys.version_info[:2])')
    (cd "$work" && "/usr/bin/$python" setup.py --quiet build_ext --build-lib built)

    own=$root$HOME_DIR
    lib=$own/lib/$python/site-packages
    rm -rf "$own"
    mkdir -p "$own/bin" "$lib"
    cp -r "$work/src/borg" "$lib/"
    cp -r "$work/built/borg" "$lib/"
    find "$lib" -type f \( -name '*.c' -o -name '*.h' -o -name '*.pyx' \) -delete
    # Borg runs these three each time it starts. The rest of its tests stay out.
    find "$lib/borg/testsuite" -mindepth 1 -maxdepth 1 \
        ! -name __init__.py ! -name hashindex.py ! -name crypto.py ! -name chunker.py -exec rm -r {} +
    find "$lib" -type d -empty -delete
    find "$lib" -type f -exec chmod 644 {} +
    printf 'home = /usr/bin\ninclude-system-site-packages = true\n' > "$own/pyvenv.cfg"
    ln -s "/usr/bin/$python" "$own/bin/python3"
    cat > "$own/bin/borg" <<END
#!$HOME_DIR/bin/python3 -I
import sys
from borg.archiver import main
sys.exit(main())
END
    chmod 755 "$own/bin/borg"
    "/usr/bin/$python" -m compileall -q --invalidation-mode unchecked-hash -s "$root" -p / "$lib"

    # It has to start before it goes into a package.
    said=$("$own/bin/python3" -I "$own/bin/borg" --version)
    [ "$said" = "borg $VERSION" ] || { echo "own-borg.sh: built '$said', not $VERSION" >&2; exit 1; }
}

case "${1-}" in
    fetch) fetch ;;
    build) build "${2:?usage: own-borg.sh build ROOT}" ;;
    *) echo "usage: own-borg.sh fetch | build ROOT" >&2; exit 2 ;;
esac
