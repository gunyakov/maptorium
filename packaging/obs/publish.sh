#!/bin/sh
# Sends a version of Maptorium to its openSUSE Build Service package, which
# builds the rpms and publishes them in its repositories. Makes the two
# source tarballs (the project at <ref> plus the built web UI, and its crates
# from cargo vendor, since OBS builds offline and has no Node.js), puts them
# with the spec into an osc checkout and commits it.
# Usage: packaging/obs/publish.sh <osc checkout of the package> [git ref, default HEAD]
#   e.g. osc checkout home:GoodZon:maptorium maptorium   (once)
#        packaging/build-ui.sh                            (the UI of this release)
#        packaging/obs/publish.sh home:GoodZon:maptorium/maptorium v5.0.0
# Needs: git, cargo, xz, osc logged in to the project.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
checkout=$(cd "$1" && pwd)
ref=${2:-HEAD}
package=maptorium

[ -f "$root/public_html/index.html" ] || {
    echo "error: $root/public_html has no built web UI; run packaging/build-ui.sh" >&2
    exit 1
}
version=$(git -C "$root" show "$ref:Cargo.toml" | grep -m1 '^version' | sed 's/.*"\(.*\)".*/\1/')
name=$package-$version
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT INT TERM

git -C "$root" archive --format=tar --prefix="$name/" "$ref" | tar -x -C "$work"
cp -R "$root/public_html" "$work/$name/public_html"
# The config cargo vendor prints points cargo at vendor/ (--quiet would
# drop it, and the build would try to go online).
(cd "$work/$name" && cargo vendor --locked --versioned-dirs vendor > cargo-config.toml)
grep -q vendored-sources "$work/$name/cargo-config.toml" || {
    echo "error: cargo vendor printed no source config" >&2
    exit 1
}

# Fixed order, times, owners and modes: sending the same sources twice
# changes nothing.
pack() {
    tar -c -C "$work" --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner \
        --mode=u+rwX,go+rX,go-w "$@" | xz -T1 -6
}
rm -f "$checkout/$package"-*.tar.xz
pack --exclude="$name/vendor" --exclude="$name/cargo-config.toml" "$name" > "$checkout/$name.tar.xz"
pack "$name/vendor" "$name/cargo-config.toml" > "$checkout/$name-vendor.tar.xz"
sed "s/^Version:.*/Version:        $version/" "$here/$package.spec" > "$checkout/$package.spec"

cd "$checkout"
osc addremove
osc commit -m "$package $version ($(git -C "$root" rev-parse --short "$ref"))"
