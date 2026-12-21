#!/usr/bin/env bash
# Install the khz-player Omarchy plugin. Copies the plugin files and validates
# them; putting the widget on the bar is opt-in with --enable.
set -euo pipefail

id="brillliand.khz-player"
src="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
dest="${XDG_CONFIG_HOME:-$HOME/.config}/omarchy/plugins/$id"
bind_line='o.bind("SUPER + ALT + M", "khz-player", { panel = "brillliand.khz-player" })'
enable=0

usage() {
  cat >&2 <<'USAGE'
Usage: install.sh [--enable]

Installs the khz-player Omarchy plugin into the Omarchy plugins directory.

  --enable  also put the widget on the bar (changes the shell's bar layout)
USAGE
}

for arg in "$@"; do
  case "$arg" in
    --enable) enable=1 ;;
    *) usage; exit 2 ;;
  esac
done

mkdir -p "$dest/i18n"
for file in manifest.json BarWidget.qml Panel.qml Model.js; do
  install -m 0644 "$src/$file" "$dest/$file"
done
install -m 0644 "$src/i18n/en.json" "$dest/i18n/en.json"

if command -v omarchy >/dev/null 2>&1; then
  omarchy plugin validate "$dest"
else
  printf 'warning: omarchy not found; skipped plugin validation\n' >&2
fi

bar_manual() {
  printf 'warning: could not change the bar; run it yourself:\n' >&2
  printf '  omarchy bar put %s --section right\n' "$id" >&2
}

if command -v omarchy-shell >/dev/null 2>&1; then
  omarchy-shell shell rescanPlugins || printf 'warning: plugin rescan failed\n' >&2
  if [ "$enable" -eq 1 ]; then
    omarchy bar put "$id" --section right || bar_manual
  fi
else
  printf 'warning: omarchy-shell not found; the shell loads the plugin on its next start\n' >&2
  if [ "$enable" -eq 1 ]; then bar_manual; fi
fi

if [ "$enable" -eq 0 ]; then
  printf 'The widget is not on the bar. Put it there with install.sh --enable or\n'
  printf '  omarchy bar put %s --section right\n\n' "$id"
fi

printf 'To open the panel from a hotkey, add this line to ~/.config/hypr/bindings.lua:\n\n'
printf '  %s\n' "$bind_line"