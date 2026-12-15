#!/bin/sh
# Builds the web UI from a maptorium-ui checkout into public_html/ of this
# repo, where the packages take it from.
# Usage: packaging/build-ui.sh [path to maptorium-ui, default ../maptorium-ui]
# Needs: Node.js 20 or newer with npm.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
ui=$(cd "${1:-"$root/../maptorium-ui"}" && pwd)

command -v npm >/dev/null 2>&1 || {
    echo "error: npm not found (Node.js 20 or newer)" >&2
    exit 1
}
rm -rf "$root/public_html"
(cd "$ui" && npm ci --no-audit --no-fund && npx quasar build)
# quasar.config.ts writes to ../maptorium/public_html: the UI checkout must
# sit next to this repo, under the name maptorium.
[ -f "$root/public_html/index.html" ] || {
    echo "error: the UI build did not reach $root/public_html (is $ui next to this repo, named maptorium-ui?)" >&2
    exit 1
}
echo "Built $root/public_html"
