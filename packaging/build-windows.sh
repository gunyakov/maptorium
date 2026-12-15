#!/bin/sh
# Builds Maptorium's Windows downloads from an already-compiled release exe
# and the built web UI: an installer (Inno Setup) and a portable zip. Both
# hold the exe with the installed files beside it (maps, styles, fonts,
# public_html), where the server looks for them.
# Usage: packaging/build-windows.sh [target/release/maptorium.exe] [output-dir]
# Needs: Git Bash on Windows, 7z (7-Zip) and Inno Setup 6 (ISCC.exe).
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
exe=maptorium.exe
bin=${1:-"$root/target/release/$exe"}
outdir=${2:-"$root/dist"}

if [ ! -f "$bin" ]; then
    echo "error: binary not found: $bin" >&2
    echo "hint: run 'cargo build --release' first" >&2
    exit 1
fi
[ -f "$root/public_html/index.html" ] || {
    echo "error: $root/public_html has no built web UI; run packaging/build-ui.sh" >&2
    exit 1
}
command -v 7z >/dev/null 2>&1 || {
    echo "error: 7z not found (https://www.7-zip.org)" >&2
    exit 1
}
iscc=$(command -v iscc 2>/dev/null || echo "/c/Program Files (x86)/Inno Setup 6/ISCC.exe")
[ -f "$iscc" ] || {
    echo "error: Inno Setup's ISCC.exe not found (https://jrsoftware.org/isinfo.php)" >&2
    exit 1
}
# Git Bash would turn /-arguments into paths under its own folder; the
# Windows programs here take them as they are.
export MSYS_NO_PATHCONV=1 MSYS2_ARG_CONV_EXCL='*'

version=$(grep -m1 '^version' "$root/Cargo.toml" | sed 's/.*"\(.*\)".*/\1/')
mkdir -p "$outdir"
outdir=$(cd "$outdir" && pwd)
workdir=$(mktemp -d)
trap 'rm -rf "$workdir"' EXIT INT TERM
folder="maptorium-${version}-windows-x86_64"
app="$workdir/$folder"
mkdir "$app"
cp "$bin" "$app/$exe"
for dir in maps styles fonts; do
    cp -R "$root/share/$dir" "$app/$dir"
done
cp -R "$root/public_html" "$app/public_html"
cp "$root/README.md" "$root/LICENSE" "$app/"

"$iscc" -Q "-DVersion=$version" "-DSource=$(cygpath -w "$app")" \
    "-DOutputName=$folder-setup" "-DOutputDir=$(cygpath -w "$outdir")" \
    "$(cygpath -w "$here/windows/maptorium.iss")"
echo "Built $outdir/$folder-setup.exe"

zip="$outdir/$folder-portable.zip"
rm -f "$zip"
# 7z is a Windows program: give it the Windows path.
(cd "$workdir" && 7z a -tzip -bso0 "$(cygpath -w "$zip")" "$folder")
[ -f "$zip" ] || { echo "error: 7z did not write $zip" >&2; exit 1; }
echo "Built $zip"
