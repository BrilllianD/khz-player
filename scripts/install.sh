#!/usr/bin/env bash
# Install khz-player from an unpacked release tarball.
#
#   ./install.sh                  install to ~/.local
#   PREFIX=/usr/local sudo -E ./install.sh
#   ./install.sh --omarchy        also install the Omarchy plugin (without sudo)
#   ./install.sh --uninstall      remove what install.sh put in place,
#                                 the Omarchy plugin included
#   ./install.sh -h | --help      show this help
#
# A plain install also updates a copy of the plugin that is already installed.
set -euo pipefail

usage() { sed -n '2,/^set /{/^set /d;s/^# \{0,1\}//;p}' "$0"; }
uninstall=0
omarchy=0
for arg in "$@"; do
    case "$arg" in
        --uninstall) uninstall=1 ;;
        --omarchy) omarchy=1 ;;
        -h | --help) usage; exit 0 ;;
        *) echo "install.sh: unknown argument: $arg" >&2; usage >&2; exit 2 ;;
    esac
done
if ((omarchy && !uninstall)) && [[ "$(id -u)" -eq 0 ]]; then
    echo "install.sh: --omarchy cannot run as root: install the player with sudo, then run" >&2
    echo "share/khz-player/omarchy-plugin/install.sh as your own user" >&2
    exit 1
fi

cd "$(dirname "$0")"
prefix="${PREFIX:-$HOME/.local}"
files=(bin/khz-player share/applications/khz-player.desktop share/metainfo/io.github.brillliand.khz_player.metainfo.xml share/man/man1/khz-player.1)
while IFS= read -r f; do files+=("$f"); done < <(find share/icons -type f | sort)

if ((uninstall)); then
    for f in "${files[@]}"; do rm -f "$prefix/$f"; done
    echo "khz-player removed from $prefix"
else
    for f in "${files[@]}"; do
        mode=644
        [[ "$f" == bin/* ]] && mode=755
        install -Dm"$mode" "$f" "$prefix/$f"
    done
    echo "khz-player installed to $prefix"
    case ":$PATH:" in
        *":$prefix/bin:"*) ;;
        *) echo "note: $prefix/bin is not on your PATH" ;;
    esac
fi

command -v update-desktop-database >/dev/null && update-desktop-database "$prefix/share/applications" || true
command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q "$prefix/share/icons/hicolor" 2>/dev/null || true

# The Omarchy plugin is not in `files`: with the default prefix
# $prefix/share/khz-player is the player's data directory, and creating it would
# stop the player from moving an old library there. The plugin's own script
# writes to the home.
plugin=share/khz-player/omarchy-plugin/install.sh
id=brillliand.khz-player
dest="${HOME:-}/.config/omarchy/plugins/$id"
ours=0
[[ ! -L "$dest" && -f "$dest/manifest.json" ]] && ours=1

if [[ "$(id -u)" -eq 0 ]]; then
    flag=""
    ((uninstall)) && flag=" --uninstall"
    echo "note: if you have the Omarchy plugin, run this without sudo: $PWD/$plugin$flag"
elif ((uninstall)); then
    if ((ours)); then
        bash "$plugin" --uninstall
    elif [[ -L "$dest" ]]; then
        echo "note: $dest is a link to $(readlink -- "$dest"), which this archive did not make;"
        echo "remove it with these two commands, in this order:"
        echo "  omarchy plugin disable $id"
        echo "  omarchy plugin remove $id"
    fi
elif ((omarchy)); then
    bash "$plugin"
elif ((ours)); then
    bash "$plugin" || echo "warning: the player is installed, but the Omarchy plugin was not updated" >&2
fi
