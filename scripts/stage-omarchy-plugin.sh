#!/usr/bin/env bash
# Copy the Omarchy plugin, as packages carry it, into a directory: the files the
# plugin needs at run time and its install.sh.
#
#   scripts/stage-omarchy-plugin.sh <dir>
set -euo pipefail

if [[ $# -ne 1 || -z "$1" ]]; then
    echo "usage: $0 <dir>" >&2
    exit 2
fi
dest="$1"
src="$(CDPATH='' cd "$(dirname "$0")/.." && pwd)/contrib/omarchy-plugin"

for f in manifest.json BarWidget.qml Panel.qml Model.js i18n/en.json; do
    install -Dm644 -- "$src/$f" "$dest/$f"
done
install -Dm755 -- "$src/install.sh" "$dest/install.sh"
