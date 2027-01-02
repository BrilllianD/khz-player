# khz-player

A Winamp-classic style music player for Linux, written in Rust.

![khz-player with the equalizer and playlist open](assets/screenshots/khz-player.png)

- Main window with time display, scrolling title, spectrum analyzer or oscilloscope (click to switch, or off), volume and balance.
- 10-band equalizer with presets (built-in and your own) and AUTO mode, which
  remembers the preset chosen for each track.
- Several playlists, stored in SQLite; M3U import and export; a play queue (Q).
- Media library scanned from your music folders, with a search box; new files appear in it by
  themselves; an empty library says what to do. Among its views are Recently added, Recently
  played, Most played and Never played.
- Gapless playback (can be turned off); MP3 (and MP1/MP2), FLAC, Ogg Vorbis, Opus (`.opus`, and
  Opus in `.webm`), AAC and ALAC in M4A/MP4, WAV and AIFF, and Matroska audio (`.mka`). An `.mkv`
  with sound only plays when the file itself is added; a folder does not pick it up. WavPack, APE
  and Musepack are not supported.
  AAC plays as AAC-LC with one or two channels. HE-AAC is not supported: such a file does not play,
  or plays without its high tones. AAC and Opus with more than two channels do not play; FLAC,
  Vorbis, ALAC and WAV with more channels play mixed to stereo.
- Download from YouTube and other sites with yt-dlp (Ctrl+L): audio keeps its original codec
  (Opus, AAC), or keep the video as `.mp4`; finished files join the library and the playlist.
- Video files play in a separate mpv window (Alt+V raises it); their sound goes through mpv, so
  EQ, ReplayGain, balance, spectrum and gapless do not apply to them.
- ReplayGain (track, album or auto) with preamp; peaks are never clipped (a track without a
  peak value is never boosted above unity). "Measure loudness", in the library panel and in
  Settings > Library, computes the gain of library tracks that have no ReplayGain tags and keeps
  it in the library; the files are not changed. Tags win over a measured gain, and the gain for
  untagged tracks is for tracks with neither. The next run takes what a cancelled one left. The
  playing track keeps its level until it is loaded again. A library panel that is too narrow does
  not have the button.
- Output device choice (Settings, Audio): any PulseAudio sink, or the system default.
  A named device keeps the sound when the system default changes. A mixer move can be undone if its target
  becomes the default within half a second before or after the move. In tests on one busy computer
  with silent null sinks, PipeWire lost some moves made by a single `pactl move-sink-input`; if a
  move does not hold, repeat it. Video sound is mpv's own stream: it follows the default while the
  named device is the default; `wpctl settings --save linking.follow-default-target false` stops
  that for all programs.
- MPRIS, so media keys and desktop widgets can control it, with cover art.
- File info dialog (Alt+3 or right-click): tags, format, ReplayGain and cover, with buttons to
  edit the tags, copy the path and open the folder.
- "Edit tags…" in the library changes artist, album, album artist, year and genre of several
  files at once.
- Optional cover of the current track in the main window (off by default).
- Uses the current Omarchy theme colors and follows theme switches;
  falls back to the classic Winamp palette elsewhere.

## Install a release

Prebuilt binaries for x86_64 Linux are on the
[releases page](https://github.com/BrilllianD/khz-player/releases). They run on
any distribution with glibc 2.35 or newer: Ubuntu 22.04+, Debian 12+, Fedora 36+,
Arch and its derivatives such as Omarchy.

Runtime needs: ALSA (`alsa-lib` on Arch, `libasound2` on Debian and Ubuntu,
`alsa-lib` on Fedora), `pipewire-pulse` or `pulseaudio` for the PulseAudio
backend (without it, audio falls back to ALSA, and on PipeWire that goes
through `pipewire-alsa`) and a Wayland
or X11 desktop with OpenGL. A D-Bus session bus is optional, for MPRIS.

Downloads need `yt-dlp` and `ffmpeg` on `PATH`. Optionally install mutagen
(`python-mutagen` on Arch, `python3-mutagen` on Debian, Ubuntu and Fedora) so yt-dlp can embed
the cover into `.opus` files.

The release tarball is built without video support (Ubuntu 22.04 has only libmpv 1.x), so
video files play as audio there and Settings > Playback says video is unavailable. Build from
source (or use a distribution package) for the video window.

```sh
v=0.9.2
curl -LO https://github.com/BrilllianD/khz-player/releases/download/v$v/khz-player-$v-x86_64-linux.tar.gz
curl -LO https://github.com/BrilllianD/khz-player/releases/download/v$v/khz-player-$v-x86_64-linux.tar.gz.sha256
sha256sum -c khz-player-$v-x86_64-linux.tar.gz.sha256
tar xzf khz-player-$v-x86_64-linux.tar.gz
./khz-player-$v-x86_64-linux/install.sh
```

`install.sh` puts the binary in `~/.local/bin`, plus the desktop entry, icons and
man page under `~/.local/share`, so khz-player shows up in app launchers. For a
system-wide install use `PREFIX=/usr/local sudo -E ./install.sh`. To remove it,
run `./install.sh --uninstall` with the same `PREFIX`. Settings and the library
in `~/.config/khz-player` and `~/.local/share/khz-player` are kept.

`./install.sh --omarchy`, run without `sudo`, also installs the
[Omarchy plugin](#omarchy). Later runs of `install.sh` update an installed copy, and
`--uninstall` removes it with its bar entry. With `PREFIX=/usr/local` and `sudo` the
plugin is left alone: run `share/khz-player/omarchy-plugin/install.sh` from the
unpacked directory as your own user.

## Arch Linux

```sh
git clone https://github.com/BrilllianD/khz-player.git
cd khz-player/packaging/arch
makepkg -si
```

This builds a `khz-player-git` package from the latest `main`, with the video
window. `pipewire-pulse` or `pulseaudio` is optional, for named output devices.

To package your local checkout instead (also with the video window), run
`scripts/package.sh --arch-only` from the repository root and install the result:

```sh
scripts/package.sh --arch-only
sudo pacman -U dist/khz-player-<version>-1-x86_64.pkg.tar.zst
```

The package `khz-player` conflicts with `khz-player-git`.

Both packages carry the [Omarchy plugin](#omarchy), which is installed on request.

## Build and run

Needs Rust 1.98 or newer, plus ALSA development headers (`alsa-lib`), `cmake`, a C and
C++ compiler, libclang (`clang` on Arch, `libclang-dev` on Debian and Ubuntu, `clang-devel` on
Fedora; the bundled libopus and the time-stretch library are built from source), `pkg-config`,
and libmpv with client API 2, i.e. mpv 0.35 or newer (`mpv` on Arch, `libmpv-dev` on Debian 13
and Ubuntu 24.04+, `mpv-devel` on Fedora). Without libmpv, build with
`cargo build --release --no-default-features` (or add `--no-default-features` to
`cargo install`); video files then play as audio.
Audio uses the PulseAudio protocol (`pipewire-pulse`) when it is available and
ALSA otherwise. No libpulse headers are needed.

```sh
cargo run --release -- [files | folders | playlist.m3u]...
```

Arguments are added to the current playlist and the first one starts playing.
Without arguments khz-player loads the last track; if you quit mid-track, it waits
paused at the same spot.

`khz-player --help` lists the options and `--version` prints the version; `man khz-player`
has the options, keys and file locations. `--` makes every
following argument a path, for files whose names start with `-`.

To install for your user:

```sh
cargo install --path . --root ~/.local --locked
install -Dm644 khz-player.desktop ~/.local/share/applications/khz-player.desktop
install -Dm644 khz-player.metainfo.xml ~/.local/share/metainfo/io.github.brillliand.khz_player.metainfo.xml
scripts/install-icons.sh ~/.local/share/icons/hicolor
install -Dm644 khz-player.1 ~/.local/share/man/man1/khz-player.1
update-desktop-database ~/.local/share/applications
```

`--root ~/.local` puts the binary in `~/.local/bin`, which is on the PATH of an
Omarchy session; `~/.cargo/bin` is not, so app launchers would not find `khz-player`
there.

`scripts/package.sh` builds the release tarball into `dist/`. It needs Docker
and compiles inside Ubuntu 22.04, so the binary does not depend on the host's
newer glibc, and without the `video` feature. The script refuses to run unless the
working tree is clean and `HEAD` carries the tag `v<version>` from `Cargo.toml`.
When `makepkg` is installed it then also builds the Arch package `khz-player` from
the local tree, with the video window, into `dist/` (install it with
`sudo pacman -U dist/khz-player-<version>-1-x86_64.pkg.tar.zst`). `--no-arch` skips
the Arch package, `--arch` fails when `makepkg` is missing, and `--arch-only` builds
only the Arch package, with no Docker, from a dirty or untagged tree.

## Keyboard

| Key | Action |
| --- | --- |
| `Z` `X` `C` `V` `B` | Previous, play (restarts when playing), pause / resume, stop, next |
| `Space` | Play / pause |
| `←` `→` | Seek 5 s back / forward (in the library tree, on a group: close / open it) |
| `↑` `↓`, `+` `=` `-` | Volume up / down (`↑` `↓` move the cursor instead while the playlist or the library tree has focus) |
| `R` | Cycle repeat (off, all, one) |
| `S` | Toggle shuffle |
| `L` | Add files (opens the file dialog) |
| `Ctrl+L` | Download a URL with yt-dlp |
| `Ctrl+P` | Open the settings |
| `Ctrl+F` | Focus the library search (shows the library when hidden) |
| `Ctrl+PgDn` `Ctrl+PgUp` | Next / previous playlist (wraps around) |
| `Ctrl+Z` | Bring back the tracks last removed from a playlist, or the playlist last deleted (up to 20 removals, until the player is closed) |
| `]` `[` | Speed up / down by 0.05 (0.5x to 2x); the pitch follows with `speed_mode` `varispeed` (default) and stays with `tempo` |
| `Backspace` | Normal speed (1x) |
| `Shift+Backspace` | Switch the speed mode: varispeed (pitch follows) or tempo (keeps pitch) |
| `Tab` `Shift+Tab` | Move keyboard focus through the buttons, EQ sliders and presets; `↑` `↓` move a focused slider, `Space` `Enter` press a focused button; `Esc` or a click returns the keys to the player |
| `J` | Jump to a track by name (also the search button at the right of the playlist tabs) |
| `↑` `↓` `PgUp` `PgDn` `Ctrl+Home` `Ctrl+End` (jump dialog) | Select a track, move by a page, go to the first / last hit shown |
| `Q` (playlist or library focused) | Queue / unqueue the selected tracks, or the cursor track when none is selected (played next, in order; Ctrl+Enter in the jump dialog); in the library tree, enqueue the selection |
| `↑` `↓` (playlist or library focused) | Move the cursor (in the library tree, through the visible lines) |
| `Shift+↑` `Shift+↓` | Extend the selection (in the library tree, from the cursor's anchor) |
| `PgUp` `PgDn` `Home` `End` (playlist or library focused) | Move the cursor by a page / to the ends |
| `Shift+PgUp` `Shift+PgDn` `Shift+Home` `Shift+End` (playlist or library focused) | Extend the selection by a page / to the ends |
| `Ctrl+↑` `Ctrl+↓` (playlist focused) | Move the selected tracks up / down (nothing in the library tree) |
| `Enter` (playlist or library focused) | Playlist: play the track under the cursor (or the first selected); library tree: append the selection to the playlist (does not play) |
| `Del` (playlist focused) | Remove selected tracks (nothing in the library tree) |
| `Shift+F10` (playlist or library focused) | Open the context menu of the track under the cursor (or the first selected); in the library tree, of the line under the cursor (nothing while a closed group or the search hides it); `↑` `↓` `Tab` `Shift+Tab` `Home` `End` move in it, `Enter` `Space` choose, `Esc` closes |
| `Ctrl+A` (playlist or library focused) | Select all; in the library tree, every visible line |
| `Ctrl+T` | Switch elapsed / remaining time |
| `Ctrl+V` | Stop after the current track (toggle; Ctrl may be released first) |
| `Ctrl+S` | Start / cancel the sleep timer (fades out over 10 s, then pauses) |
| `Ctrl+D` | Double size (toggle) |
| `Ctrl+0` | Interface scale back to 1, double size off |
| `Alt+G` / `Alt+E` / `Alt+L` | Show or hide equalizer / playlist / library (while the library stands below the player, `Alt+E` closes it to show the playlist; in the equalizer's place, `Alt+G` closes it to show the equalizer) |
| `Alt+V` | Raise the video window |
| `Alt+3` | File info of the cursor track (or the playing one), where "Edit" changes its tags |
| `F1` | About window: version, licence, tool versions and the main keys |

The Menu key does not work by itself: the UI toolkit does not report it. To use it, bind it to
`Shift+F10` in your desktop. On Omarchy put this in `~/.config/hypr/bindings.lua`; it sends
`Shift+F10` to the focused window, whichever app that is:

```lua
o.bind("Menu", "Context menu", function()
  hl.dispatch(hl.dsp.send_key_state({ mods = "SHIFT", key = "F10", state = "down" }))
  hl.timer(function()
    hl.dispatch(hl.dsp.send_key_state({ mods = "SHIFT", key = "F10", state = "up" }))
  end, { timeout = 50, type = "oneshot" })
end)
```

In the video window `]` `[` and Backspace change the speed, and `0` `*`, the wheel up and the
volume-up key raise the volume, `9` `/`, the wheel down and the volume-down key lower it, with the
same steps as in the player; the video shows the new value. `←` and `→` there move 5 s back or
forward, as in the player. `{`, `}`, `m` and the mute key do nothing there. `Shift+Backspace`
there undoes the last seek, as in mpv. The window closes after Stop, and after a video when no
other track follows.

Clicking the playlist gives it keyboard focus (its border turns the accent
color); clicking the library gives the tree focus the same way (its border turns
the accent color and the playlist loses it). Ctrl+F also focuses the library tree,
so after Esc leaves the search field the arrows drive the tree. With the tree
focused and the cursor on a group, `←` closes it and `→` opens it; on a track they
seek. Clicking anywhere else or hiding the panel returns the arrows to volume. In a
window narrower than 560 points the library is always below the player, and in one
lower than 606 points it takes the equalizer's place too; `Alt+G` then closes it to
show the equalizer. A window narrower than 560 points keeps its width when a panel is
switched, and the next start uses the saved width. A width is saved only while the player
itself has at least 560 points: not in a window narrower than 560 or, with the library on,
narrower than 820. In a window narrower than 820 points and high enough it is below the
player too: the arrows then change the volume until the library has the focus (a click or
Ctrl+F). Holding a key repeats only seek, volume and cursor or block moves; toggles and
one-shot keys fire once per press.

`Tab` / `Shift+Tab` move keyboard focus through the widgets. While a widget reached this way
holds focus, the global keys wait, so arrows move a focused slider and `Space` / `Enter` press a
focused button or open a focused combo box. `Esc` or a click clears that focus and returns the
keys to the player.

## Mouse

- Double-click a track to play it; right-click for its menu.
- A title too long for its row ends in "…". Rest the pointer on it to see it in full: in the
  playlist the title, in the library the title above what the tooltip shows anyway.
- "Copy path" and "Open folder" in a playlist row's menu, and in File info, act on that track: the
  first puts its full path on the clipboard, the second opens its folder in the file manager.
- "Edit" in File info (`Alt+3` or right-click) turns title, artist, album, album artist, track,
  year and genre into fields; "Save", or `Enter` in a field, writes the changed ones into the
  file, and an emptied field is removed from it. `Esc` or "Cancel" drops the typed text without a
  question. Tags can be written to MP3, MP2, MP1, AAC, WAV, AIFF, FLAC, Ogg Vorbis (`.ogg`),
  Opus, `.oga` with Vorbis or Opus, and M4A/MP4 with sound only; not to video, WebM, `.mka`,
  `.mkv`, FLAC in `.oga` or chained Ogg files. A save waits
  for a running library scan. Only the main tag of the format is written: an old ID3v1 or APE tag
  in an MP3, or the INFO list of a WAV, stays as it is, so another program that reads those can
  still show the old values.
- "Edit tags…", in the menu of several selected library rows or of a group, opens a window for
  their files. Tick "Change …" at each field to write: the text is set in every file, and a ticked
  empty field is removed from the files; unticked fields stay as they are. "Continue" shows what
  will be written and to how many files, and "Write tags" writes it. "Stop" lets the file being
  written finish and leaves the rest. The report, which can be copied, counts the files and names
  each failed one with its reason: video, WebM, missing and read-only files cannot be changed,
  nor can the others that "Edit" refuses. There is no undo.
- Double-click a library track (or right-click > Play now) to replace the active playlist with it and play it; right-click > Add to playlist appends it instead.
- Drag tracks to reorder them; a selection moves as one block.
- Shift-click and Ctrl-click select ranges and single tracks.
- Click the time display to switch between elapsed and remaining.
- Click the speed mark (for example 1.25x, shown under the time when the speed is not 1x) to return to normal speed.
- Hover over the seek bar to see the time under the pointer. Dragging it, or `←` and `→`, shows the new time and the total over the bar. A file that does not name its length has no working bar; `←` and `→` still seek.
- Scroll over the volume bar to change volume; this and the volume keys show the new value over the bar. Double-click the balance bar to center it.
- Drag the title strip to move the window. Click the version in it to open the About window; in a
  narrow window the version may be hidden, use `F1`.
- Dropping files or folders onto the window adds them under X11 only; under
  Wayland it does nothing (winit has no Wayland drag and drop), so use the
  file dialog (`L`, eject button), ADD > "Type a path…" or the library.

The playlist footer shows the count and length of the selected tracks next to
the totals; a narrow window shortens this text, and the full text is in its
tooltip. Its menus hold the rest: ADD, REM (remove missing files,
duplicates by path or by tags), SEL, MISC (sort, reverse, randomize) and LIST
(new, rename, delete, import and export M3U).
Deleting a playlist (LIST or the tab's right-click menu) or clearing it asks first, unless it is empty.
`Ctrl+Z` undoes every REM action, Clear included, and the deletion of a playlist, but not replacing
a playlist from the library.

## Download

`Ctrl+L`, or ADD > "Download URL…", opens the URL prompt. Its checkbox "Keep video
(mp4, up to …p)" keeps the video (the best resolution up to `max_height`, H.264 + AAC preferred
at that resolution; above 1080, and for very wide videos, YouTube may offer only VP9 or AV1);
unchecked, only the audio is downloaded, in the site's own codec (no transcode, except that WAV and
AIFF become FLAC, which can hold the cover and the tags).

- Sites: everything that yt-dlp supports, and by a built-in yt-dlp plugin also Mail.ru Music (songs,
  search, playlists, albums and artists of `my.mail.ru/music`, as many songs as the page shows) and
  pages that yt-dlp does not know but that link to audio files. Of such a page every linked file is
  downloaded, so give the page of the song or album, not the start page of the site. The plugin
  needs yt-dlp from a package manager or pip: the standalone program (`yt-dlp_linux`) does not
  load it.
- One download runs at a time, the rest wait. The footer shows `DL 42%` when there is room; click
  it, or use ADD > "Downloads…", which works whenever the list is not empty, for the list with
  Cancel and the yt-dlp and ffmpeg versions. The newest download is on top. "Clear" removes the
  finished, failed and cancelled ones from the list; their files stay.
- A failed download says why in a message at the bottom of the window; its "Details" opens that
  list at this download, where the whole text and Retry are, unless it was cleared.
- Destination: `[download] folder`, else `<first library folder>/Downloads`, else
  `~/Music/Downloads`. A file inside a library folder goes into the library; every file is
  appended to the playlist that was open when the download was requested, never started (to the
  current playlist if that one was deleted meanwhile, also after the deletion was undone). A file outside every library folder goes
  to the playlist only. The file info dialog shows the "Source" URL. A file with the same name
  from another address is kept: the new one is saved as `name (2)`. Retry downloads everything
  again.
- Your yt-dlp config (`/etc/yt-dlp.conf`, `~/.config/yt-dlp/config`) applies. khz-player always
  passes the options it reads progress from, so a config cannot break it, but options that
  write extra files (`-k`/`--keep-video`, `--write-info-json`, `--write-thumbnail`,
  `--write-subs`) leave those files in the download folder.
- Proxy: `--proxy` in your yt-dlp config wins, then the variables `http_proxy`, `https_proxy` and
  `all_proxy` of the player (the upper case forms `HTTP_PROXY`, `HTTPS_PROXY` and `ALL_PROXY` count
  too), then the GNOME settings (`org.gnome.system.proxy`, mode "manual", HTTP and HTTPS proxy
  without a login). They are read again at every download, so Retry is enough after a change. A
  proxy script (PAC) and a SOCKS-only setting are not used.

## Files

| Path | Contents |
| --- | --- |
| `~/.config/khz-player/config.toml` | Settings, window state, last track and position |
| `~/.config/khz-player/eq_presets.toml` | Your equalizer presets |
| `~/.local/share/khz-player/library.db` | Library, playlists, per-track AUTO presets, play counts, measured loudness |
| `~/.cache/khz-player/art` | Embedded cover cache (Settings > Library > Clear cover cache) |
| `~/.local/state/khz-player/khz-player.log` | Messages of the player; above 1 MiB it is moved to `khz-player.log.old` at the next start |

Changing tags writes a copy beside the music file and puts it in the file's place. If the player
is killed during a write, a hidden copy `.khz-tag-*.tmp` can be left beside the file; delete it
while the player is not running.

A play is counted once half of the track, at most 4 minutes, was heard. Skipped parts, a
passage heard again and time spent paused do not count, and a track on repeat counts once.
The counts and the time of the last play are kept, and the library views Recently played, Most
played and Never played are made from them; they list only tracks of the library. The counts
follow the file's path: a moved or renamed file starts at zero.

A newer version may upgrade `library.db` at its first start, after which older versions refuse
it (0.9 upgrades the file of 0.8 and older). To be able to go back, copy `library.db`, and
`library.db-wal` if there is one, while the player is closed and before the update.
Going back works only with such a copy. Close the player, move `library.db`, `library.db-wal`
and `library.db-shm` to another folder, put the copies in their place, and then start the older
version. What changed since the update is not in the copy.

The directories follow `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_CACHE_HOME` and `XDG_STATE_HOME`
when set.

A pre-rename `~/.config/rmp` or `~/.local/share/rmp` is moved to the new
location automatically on first start.

khz-player rewrites `config.toml` from its own settings on every save (about a second
after a change, and on exit), so comments, unknown keys and edits made while it runs are
lost. Edit the file only while the player is closed. An unknown key is named in a notice
at start. A save puts a new file in the place of `config.toml`. If that is a symbolic link, a
regular file replaces the link and the linked file stops changing. To keep the settings
elsewhere, link the folder `~/.config/khz-player`.

Naming: a key whose value has a unit carries it as a suffix (`last_position_ms`,
`sleep_minutes`, `[replaygain]` `preamp_db` and `untagged_db`). `[eq]` `preamp` and `bands`
are in dB without a suffix, kept from 0.3. Sizes are pixels; `volume` and `balance` are
fractions.

Useful keys in `config.toml`:

- `library_roots`: folders to scan (defaults to your music folder). `~` and a relative path
  count from your home folder.
- `watch_library`: `true` (default) watches those folders, so that new files appear by
  themselves; also in Settings > Library > Watch folders.
- `font_path`: font file to use. khz-player looks for JetBrainsMono (or CaskaydiaMono)
  Nerd Font in `~/.local/share/fonts`, `~/.fonts` and the system font folders, then asks
  fontconfig, and uses its icons when found. Titles in Japanese (and, with a pan-CJK font
  such as Noto CJK, Chinese and Korean), Thai or Arabic use a matching system font found
  through fontconfig.
- `follow_omarchy_theme`: `true` (default) follows the current Omarchy theme; `false`
  uses the Winamp colours.
- `ui_scale`: interface scale, `0.75` to `2.0` (default `1.0`); also in Settings >
  Appearance. Double size doubles it, and `Ctrl+0` returns to `1.0` with double size off.
- `playlist_text_size`: text size of the playlist (rows, tabs, footer, and the menus, tooltips and
  name, path and download prompts) in points, `9` to `24` (default `12`); also in Settings >
  Appearance, where `Reset` returns to `12`. The interface scale multiplies it. Above `15` the playlist's least height grows, up to `312` points at `24`.
- `row_effects`: `true` (default) fades removed playlist rows out while the rest slide up;
  `false` removes them at once. Also in Settings > Appearance. A keyboard move enlarges the row
  under the cursor; `false` turns that off too.
- `speed`: playback speed, `0.5` to `2.0` in steps of `0.05` (default `1.0`); kept
  across tracks and restarts.
- `speed_mode`: `"varispeed"` (default) resamples, so the pitch follows the speed;
  `"tempo"` time-stretches and keeps the pitch. Also in Settings > Playback > Speed mode;
  applies to video played through mpv as well.
- `[download]`: `folder` (default: `<first library folder>/Downloads`; `~` and a relative path
  count from your home folder), `keep_video` (default
  `false`, the prompt checkbox default), `max_height` (default `1080`, 144 to 4320) and
  `playlist` (default `false`: a playlist URL downloads only the linked item). `max_height`
  limits the smaller side of the picture ("1080p"), so a portrait video may be 1080x1920; when
  everything is bigger, the smallest is taken.
- `[video]`: `enabled` (default `true`; `false` plays video files as audio through the
  player's own engine).

`Ctrl+P` (or the gear in the title bar) opens the settings window. It has five
sections: Library (Folders, Watch folders, Rescan now, Re-read all tags, Measure loudness, Clear
cover cache), Playback (Gapless playback, Speed, Speed mode, Video window, Sleep timer,
Notifications), Audio (ReplayGain, Output device), Appearance (Omarchy theme, Interface scale,
Double size, Playlist text, Playlist row effects, Frame rate, Remaining time, Cover,
Visualization, Font file) and Downloads (Folder, Keep video, Highest resolution, Whole playlists,
tool versions).

A music folder added in Settings is scanned at once, or right after the scan that is running. The
tracks of a removed folder leave the library with the next scan that finds music. An empty library
offers "Add music folder…", or "Rescan" and "Music folders…" when folders are set, and a search
without hits offers "Clear search".

While "Watch folders" is on, the music folders and the folders in them are watched: a file that
is added, changed, renamed or removed there reaches the library within seconds. A start also
looks once for the changes made while the player was closed. A scan that was cut off is made up
at the next start, also with the switch off. Limits:

- On a network folder, files added by another computer are not reported: use Rescan.
- A file that arrives while the folders are still being set up for watching (a very large
  library, right after a start) can wait for the next full scan.
- When the player could not see the files go (it was closed, or very many files changed at once),
  a music folder left without any audio file keeps its tracks: its drive may only be away.
- A folder that is moved away or deleted and at once made again empty keeps its tracks until a full
  scan.
- A full scan drops the tracks of a drive that is mounted *inside* a listed folder and is away at
  that moment, also when the player starts that scan itself. List such a drive as a folder of its
  own to keep its tracks.

A rescan reads only files whose size or modification time (whole seconds) changed. After a tag
editor that keeps the file time, use Settings > Library > Re-read all tags.

## Hyprland

khz-player draws its own title bar and is meant to float. With Omarchy's Lua config,
add to `~/.config/hypr/looknfeel.lua`:

```lua
o.window("^(khz-player)$", { float = true, size = { 560, 760 } })
```

Without the Omarchy helper:

```lua
hl.window_rule({ match = { class = "^(khz-player)$" }, float = true, size = { 560, 760 } })
```

The video window has its own app-id, `khz-player-video`:

```lua
o.window("^(khz-player-video)$", { float = true, size = { 960, 540 } })
```

Without the Omarchy helper:

```lua
hl.window_rule({ match = { class = "^(khz-player-video)$" }, float = true, size = { 960, 540 } })
```

## MPRIS

khz-player registers as `org.mpris.MediaPlayer2.khz-player`. The cover (embedded, or
`cover`/`folder`/`front` `.jpg`/`.png` next to the file) is published as `mpris:artUrl`;
embedded covers are cached in `~/.cache/khz-player/art`.

Settings > Playback has "Notifications" (off by default): while the window is
unfocused, each started track shows a desktop notification with title, artist, album and cover.
It needs a notification daemon such as mako or swaync.

The playback speed is published as MPRIS `Rate` (`MinimumRate` 0.5, `MaximumRate` 2).
Writing `Rate` sets the speed, rounded to the nearest 0.05 and kept in range; a rate of 0
or below is ignored.

Running `khz-player FILE…` while it is already open adds the files to the current
playlist of the running window and raises it. The first file starts playing at once, also
while another track plays or is paused. MPRIS `OpenUri` (`playerctl open URI`) only appends,
and starts the file only when the player is stopped. A launch that finds the player still
starting waits up to 10 seconds for it. If the running window does not answer within 5
seconds, the new launch prints an error and exits instead of waiting.

```sh
playerctl -p khz-player play-pause
busctl --user call org.mpris.MediaPlayer2.khz-player /org/mpris/MediaPlayer2 \
    org.mpris.MediaPlayer2.Player PlayPause
busctl --user get-property org.mpris.MediaPlayer2.khz-player /org/mpris/MediaPlayer2 \
    org.mpris.MediaPlayer2.Player Metadata
busctl --user set-property org.mpris.MediaPlayer2.khz-player /org/mpris/MediaPlayer2 \
    org.mpris.MediaPlayer2.Player Rate d 1.25
```

## Omarchy

An Omarchy shell plugin shows play/pause and the current title in the bar and opens a
control panel from a hotkey. It only ever talks to the `khz-player` MPRIS player: with
khz-player not running the widget takes no space and leaves other players alone. A track
without a title shows as `khz-player`. On a bar at the left or right edge a note stands for the
title: its tooltip has the text, and a click on it opens the panel.

Install it with the command for how you got khz-player:

```sh
./install.sh --omarchy                                # release archive, in the unpacked directory
/usr/share/khz-player/omarchy-plugin/install.sh       # Arch package
contrib/omarchy-plugin/install.sh                     # checkout
```

Then put the widget on the bar:

```sh
omarchy bar put brillliand.khz-player --section right
```

The plugin's `install.sh --enable` does both steps. The plugin goes into
`~/.config/omarchy/plugins/brillliand.khz-player`, and the Hyprland config is never edited.

With an Arch package that directory is a link into the package, so package upgrades reach the
plugin. A copy from an earlier version needs one run of the script to become the link. After an
upgrade run `omarchy restart shell`.

To remove the plugin of an Arch package, run
`/usr/share/khz-player/omarchy-plugin/install.sh --uninstall`, then `pacman -R`. If the package
is already gone, run these two commands in this order:

```sh
omarchy plugin disable brillliand.khz-player
omarchy plugin remove brillliand.khz-player
```

A copy from a checkout is removed with `contrib/omarchy-plugin/install.sh --uninstall`.

To open the panel from a hotkey, add this line to `~/.config/hypr/bindings.lua`:

```lua
o.bind("SUPER + ALT + M", "khz-player", { panel = "brillliand.khz-player" })
```

Clicking the play/pause glyph toggles playback; clicking the title opens the panel with
the cover, title, artist, time, seek, transport, shuffle and repeat buttons, and volume. While it is open: `Z`
previous, `X` play (restarts a playing track; one of unknown length keeps playing, because it
cannot be rewound over MPRIS), `C` pause/resume, `V` stop, `B` next, `Space` play/pause,
`S` shuffle, `R` repeat (off, all, one), `←`/`→` seek 5 s, `↑`/`↓` and `+`/`-` (`=` as `+`)
volume, `[`/`]` slower/faster, `Backspace` normal speed, `Escape` close. The speed keys
change khz-player's MPRIS `Rate`, which it publishes from 0.6.0 on. On a layout without Latin
letters, such as Russian, the keys work by their place on a US keyboard; on other Latin layouts by
their letter.

## Logging

Messages go to the standard output and to `~/.local/state/khz-player/khz-player.log`. For more
detail, the lines of yt-dlp included:

```sh
RUST_LOG=khz_player=debug khz-player
```

## License

khz-player is free software, licensed under the GNU General Public License,
version 3 or (at your option) any later version. See `LICENSE`.

Third-party crates keep their own licenses: mostly MIT and Apache-2.0, and
MPL-2.0 for symphonia and mpris-server. The fonts egui embeds are under the
OFL-1.1 and the Ubuntu Font Licence.
