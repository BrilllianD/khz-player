#!/usr/bin/env bash
# Install or remove the khz-player Omarchy plugin for the current user. From a
# checkout or an unpacked archive the plugin files are copied; from the system
# directory of a package the user's plugin directory is linked there, so that a
# package upgrade reaches the plugin. Putting the widget on the bar is opt-in
# with --enable.
set -euo pipefail

id="brillliand.khz-player"
files=(manifest.json BarWidget.qml Panel.qml Model.js i18n/en.json)
src="$(CDPATH='' cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
# Omarchy looks for user plugins here only and ignores XDG_CONFIG_HOME.
dest="${HOME:?HOME is not set}/.config/omarchy/plugins/$id"
system_dir=/usr/share/khz-player/omarchy-plugin
bind_line='o.bind("SUPER + ALT + M", "khz-player", { panel = "brillliand.khz-player" })'
enable=0
uninstall=0

usage() {
  cat >&2 <<'USAGE'
Usage: install.sh [--enable | --uninstall]

Installs the khz-player Omarchy plugin into ~/.config/omarchy/plugins.

  --enable     also put the widget on the bar (changes the shell's bar layout)
  --uninstall  remove the plugin and its bar entry
USAGE
}

for arg in "$@"; do
  case "$arg" in
    --enable) enable=1 ;;
    --uninstall) uninstall=1 ;;
    *) usage; exit 2 ;;
  esac
done
if [ "$enable" -eq 1 ] && [ "$uninstall" -eq 1 ]; then usage; exit 2; fi

# `id -u` and not $EUID, so that the tests can fake it.
if [ "$(id -u)" -eq 0 ]; then
  printf 'error: the plugin belongs to one user; run this as your own user, without sudo\n' >&2
  exit 1
fi

rescan() {
  omarchy-shell shell rescanPlugins || printf 'warning: plugin rescan failed\n' >&2
}

# Removes the plugin's own files from $dest by name, never anything else.
remove_files() {
  local file
  # The manifest, first in the list, goes last: while it is there the copy still
  # counts as ours, and a second run finishes an interrupted removal.
  for file in "${files[@]:1}" "${files[0]}"; do
    # Through a linked i18n the file would be in the link's target.
    if [ "$file" = i18n/en.json ] && [ -L "$dest/i18n" ]; then continue; fi
    rm -f -- "${dest:?}/${file:?}"
  done
}

uninstall_plugin() {
  local reply
  if [ ! -e "$dest" ] && [ ! -L "$dest" ]; then
    printf 'The plugin is not installed: nothing at %s\n' "$dest"
    return 0
  fi
  if [ ! -L "$dest" ] && [ ! -d "$dest" ]; then
    printf 'error: %s is not a plugin directory\n' "$dest" >&2
    return 1
  fi

  # Not `omarchy plugin remove`: it leaves a backup directory and fails without
  # a running shell.
  if command -v omarchy-shell >/dev/null 2>&1; then
    reply=$(omarchy-shell shell setPluginEnabled "$id" false) || reply=
    if [ "$reply" != ok ]; then
      printf 'warning: the bar entry may remain; remove it with:\n' >&2
      printf '  omarchy plugin disable %s\n' "$id" >&2
    fi
  fi

  if [ -L "$dest" ]; then
    # Only the link: its target may be a package directory or a checkout.
    rm -f -- "${dest:?}"
  else
    remove_files
    if [ -L "$dest/i18n" ]; then
      printf 'Kept the link %s; nothing in its target was removed.\n' "$dest/i18n"
    elif [ -d "$dest/i18n" ]; then
      rmdir --ignore-fail-on-non-empty -- "$dest/i18n"
    fi
    rmdir --ignore-fail-on-non-empty -- "$dest"
  fi
  if [ -e "$dest" ]; then
    printf 'Other files were kept in %s\n' "$dest"
  else
    printf 'Removed %s\n' "$dest"
  fi

  if command -v omarchy-shell >/dev/null 2>&1; then rescan; fi
}

if [ "$uninstall" -eq 1 ]; then
  uninstall_plugin
  exit
fi

link=0
if [ "$src" = "$system_dir" ]; then link=1; fi
existed=0
if [ -e "$dest" ] || [ -L "$dest" ]; then existed=1; fi

# Every check comes before the first write.
keep=0
if [ -L "$dest" ]; then
  if [ "$link" -eq 1 ] && [ "$dest" -ef "$system_dir" ]; then
    keep=1
  else
    printf 'error: %s is a link to %s; remove the link and run again\n' "$dest" "$(readlink -- "$dest")" >&2
    exit 1
  fi
elif [ "$link" -eq 0 ] && [ -L "$dest/i18n" ]; then
  # Copying would write into the link's target.
  printf 'error: %s is a link to %s; remove the link and run again\n' "$dest/i18n" "$(readlink -- "$dest/i18n")" >&2
  exit 1
elif [ "$link" -eq 1 ] && [ -e "$dest" ]; then
  # The copy becomes a link, so it must hold nothing but our files.
  extras=()
  if [ -d "$dest" ]; then
    shopt -s nullglob dotglob
    for path in "$dest"/* "$dest"/i18n/*; do
      if [ ! -L "$path" ]; then
        if [ -d "$path" ] && [ "$path" = "$dest/i18n" ]; then continue; fi
        for file in "${files[@]}"; do
          if [ -f "$path" ] && [ "$path" = "$dest/$file" ]; then continue 2; fi
        done
      fi
      extras+=("$path")
    done
    shopt -u nullglob dotglob
  else
    extras=("$dest")
  fi
  if [ "${#extras[@]}" -gt 0 ]; then
    printf 'error: not part of the plugin: %s\n' "${extras[@]}" >&2
    printf 'Move it away and run this again.\n' >&2
    exit 1
  fi
fi

# The source and not $dest: that may be a link, and a bad source must not
# replace a good copy.
if command -v omarchy >/dev/null 2>&1; then
  omarchy plugin validate "$src" || exit 1
else
  printf 'warning: omarchy not found; skipped plugin validation\n' >&2
fi

if [ "$link" -eq 0 ]; then
  mkdir -p "$dest/i18n"
  for file in "${files[@]}"; do
    # -T: a link to a directory in the place of a file is replaced, not entered.
    install -T -m 0644 "$src/$file" "$dest/$file"
  done
elif [ "$keep" -eq 0 ]; then
  # The link is made first, under a name the shell's scan skips (a leading dot),
  # so that a parent that cannot be written fails before anything is removed.
  staged="${dest%/*}/.$id.$$.link"
  mkdir -p "${dest%/*}"
  ln -sT -- "$system_dir" "$staged"
  trap 'rm -f -- "${staged:?}"; printf "Run this script again to repair it.\n" >&2' EXIT
  if [ -d "$dest" ]; then
    remove_files
    if [ -d "$dest/i18n" ]; then rmdir -- "$dest/i18n"; fi
    rmdir -- "$dest"
  fi
  mv -T -- "$staged" "$dest"
  trap - EXIT
fi

bar_manual() {
  printf 'warning: could not change the bar; run it yourself:\n' >&2
  printf '  omarchy bar put %s --section right\n' "$id" >&2
}

if command -v omarchy-shell >/dev/null 2>&1; then
  rescan
  if [ "$enable" -eq 1 ]; then
    omarchy bar put "$id" --section right || bar_manual
  fi
else
  printf 'warning: omarchy-shell not found; the shell loads the plugin on its next start\n' >&2
  if [ "$enable" -eq 1 ]; then bar_manual; fi
fi

if [ "$existed" -eq 1 ]; then
  printf 'Load the new version with: omarchy restart shell\n'
  exit 0
fi

if [ "$enable" -eq 0 ]; then
  printf 'The widget is not on the bar. Put it there with\n'
  printf '  omarchy bar put %s --section right\n\n' "$id"
fi

printf 'To open the panel from a hotkey, add this line to ~/.config/hypr/bindings.lua:\n\n'
printf '  %s\n' "$bind_line"
