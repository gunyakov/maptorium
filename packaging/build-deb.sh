#!/bin/sh
# Builds a .deb from an already-compiled release binary and the built web UI.
# Usage: packaging/build-deb.sh [target/release/maptorium] [output-dir]
# Needs: dpkg-deb and objdump (binutils). Version is read from Cargo.toml.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
package=maptorium
bin=${1:-"$root/target/release/$package"}
outdir=${2:-"$root/dist"}

if [ ! -x "$bin" ]; then
    echo "error: binary not found or not executable: $bin" >&2
    echo "hint: run 'cargo build --release' first" >&2
    exit 1
fi

version=$(grep -m1 '^version' "$root/Cargo.toml" | sed 's/.*"\(.*\)".*/\1/')
case "$(uname -m)" in
    x86_64) debarch=amd64 ;;
    aarch64|arm64) debarch=arm64 ;;
    *) echo "error: unsupported architecture: $(uname -m)" >&2; exit 1 ;;
esac
# The newest glibc symbol the binary uses: depends on the build machine.
glibc=$(objdump -T "$bin" | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' | sort -uV | tail -1)

stagedir=$(mktemp -d)
trap 'rm -rf "$stagedir"' EXIT INT TERM
pkg="$stagedir/$package"
doc="$pkg/usr/share/doc/$package"

sh "$here/install-files.sh" "$bin" "$pkg/usr"
# mkdir -p made the upper folders under the umask of the build machine.
find "$pkg" -type d -exec chmod 755 {} +
install -Dm644 "$root/README.md" "$doc/README.md"
cat > "$doc/copyright" <<COPYRIGHT
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Source: https://github.com/gunyakov/maptorium

Files: *
Copyright: Gunyakov
License: GPL-3.0-only
 The full text is in /usr/share/common-licenses/GPL-3.
COPYRIGHT
chmod 644 "$doc/copyright"

# Pure Rust apart from SQLite and Lua, which are built in: the tray talks
# D-Bus itself and TLS is rustls; https sources are checked against
# ca-certificates.
mkdir -p "$pkg/DEBIAN"
cat > "$pkg/DEBIAN/control" <<CONTROL
Package: $package
Version: $version
Section: utils
Priority: optional
Architecture: $debarch
Maintainer: Gunyakov <web@gunyakov.pro>
Installed-Size: $(du -sk "$pkg/usr" | cut -f1)
Homepage: https://github.com/gunyakov/maptorium
Depends: libc6 (>= $glibc), libgcc-s1
Recommends: ca-certificates
Description: Offline map tile server with a web interface
 Downloads map tiles from online sources (described by Lua scripts) and
 keeps them in a local cache, SAS.Planet folders or MBTiles files, so maps
 work without the internet. Serves a web interface to any browser: base
 maps and overlays, vector styles, contour lines, POI, GPS tracking,
 download and generate jobs over a drawn area, users with their own
 POI. Sits in the tray.
CONTROL

mkdir -p "$outdir"
deb="$outdir/${package}_${version}_${debarch}.deb"
dpkg-deb -Zxz --root-owner-group --build "$pkg" "$deb" >/dev/null
echo "Built $deb"
