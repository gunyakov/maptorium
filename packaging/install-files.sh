#!/bin/sh
# Installs the program and everything it reads under a prefix: the binary,
# the installed files in share/maptorium (map scripts, styles, fonts, the
# built web UI), the menu entry and the icons. The deb and the rpm share it,
# so both ship the same files.
# Usage: packaging/install-files.sh <binary> <prefix>   (e.g. "$pkg/usr")
# The web UI must be built first: public_html/index.html (see build-ui.sh).
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
bin=$1
prefix=$2
name=maptorium
share="$prefix/share/$name"

[ -f "$root/public_html/index.html" ] || {
    echo "error: $root/public_html has no built web UI; run packaging/build-ui.sh" >&2
    exit 1
}

install -Dm755 "$bin" "$prefix/bin/$name"
for dir in maps styles fonts; do
    mkdir -p "$share/$dir"
    cp -R "$root/share/$dir/." "$share/$dir/"
done
mkdir -p "$share/public_html"
cp -R "$root/public_html/." "$share/public_html/"
# Read-only for everyone, whatever the umask of the build machine.
find "$share" -type d -exec chmod 755 {} +
find "$share" -type f -exec chmod 644 {} +

install -Dm644 "$here/$name.desktop" "$prefix/share/applications/$name.desktop"
for n in 16 24 32 48 64 128 256 512; do
    install -Dm644 "$root/assets/png/$name-$n.png" "$prefix/share/icons/hicolor/${n}x${n}/apps/$name.png"
done
