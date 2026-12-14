#!/usr/bin/env bash
# Install the khz-player icons into a hicolor theme directory.
#
#   scripts/install-icons.sh <hicolor dir>
set -euo pipefail

if [[ $# -ne 1 || -z "$1" ]]; then
    echo "usage: $0 <hicolor dir>" >&2
    exit 2
fi
dest="$1"
icons="$(CDPATH= cd "$(dirname "$0")/.." && pwd)/assets/icons"

for s in 16 24 32; do
    install -Dm644 -- "$icons/dark-small/png/khz-icon-dark-small-$s.png" "$dest/${s}x${s}/apps/khz-player.png"
done
for s in 48 64 128 256 512; do
    install -Dm644 -- "$icons/dark/png/khz-icon-dark-$s.png" "$dest/${s}x${s}/apps/khz-player.png"
done
install -Dm644 -- "$icons/dark-small/khz-icon-dark-small.svg" "$dest/scalable/apps/khz-player.svg"
