## 2026-12-28T10:19:21Z — claude

User decisions 2026-12-28. (1) The plugin update must be built into the installer, not left to a manual step or a pacman message. Way chosen by the main agent: the release archive's install.sh updates an already installed plugin copy by itself; on Arch the plugin's install.sh, run once by the user, makes ~/.config/omarchy/plugins/brillliand.khz-player a link to /usr/share/khz-player/omarchy-plugin, so pacman upgrades reach it without writing into a home. Read in the Omarchy scripts: the shell scan and 'omarchy plugin remove' accept a linked plugin folder; 'omarchy plugin validate' rejects one when given the link, so validate the target. Not run yet. (2) The archive's plain install.sh --uninstall removes the player and the plugin, with its bar entry.

## 2026-12-28T10:40:26Z — claude

slice 14 starts at e2abb89

## 2026-12-28T10:52:58Z — claude

Both tasks on main (852b6b2, 1db2034), slice review running. Never run on the real system yet.

## 2026-12-28T10:59:08Z — claude

The Arch packages and the archive carry the Omarchy plugin; install.sh --omarchy installs it, a plain install updates an existing copy, --uninstall removes it. 852b6b2, 1db2034, a6711f7. Tested with temporary homes only. 0.7.1 hand check for the user: run /usr/share/khz-player/omarchy-plugin/install.sh once after the package upgrade (turns the copy into a link), then omarchy restart shell.

