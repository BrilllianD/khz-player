# Changelog

## Unreleased

- The video window closes after Stop and after the last video of the list; it stayed open, black
  and over the player.
- Shuffle plays a track that was only loaded or stopped later in the round; it was left out.
- A file without sound, or one that breaks before its first sound, gives a message and counts as
  a file that cannot be played.
- Repeat one stops with a message at a file that fails or has no sound; a list of only such files
  stops too.
- Tracks shown grey turn normal again when their folder comes back.
- Removing duplicate songs from a very long list no longer holds the window.
- Absurd track lengths no longer give a wrong total.

## 0.9.2 — 2027-01-02

- The man page names the log file, `XDG_STATE_HOME`, the proxy variables and the keys of the
  library and the jump dialog. README and man page say that saving the settings replaces a linked
  `config.toml` with a regular file.
- Previous, play/pause and next in the Omarchy panel have tooltips.
- On a vertical bar the Omarchy widget is one bar wide: a note button below play/pause stands for
  the title, which is its tooltip.
- The Omarchy panel can be opened by mouse when there is no track title: "khz-player" then stands
  for the title.
- In the Omarchy panel a held play, pause, previous, next, stop or speed key acts once, as in
  the window.
- The end of a video no longer shows "Paused" for a moment.
- With the output on "System default", a default device that changes just while the player starts
  is followed too.
- A ReplayGain change while a track plays no longer clicks.
- A track that is cut short because its sound cannot be converted now gives a message.
- An exported M3U list keeps file names with a blank at the start or end, with `\` or like a
  Windows drive letter; some are written as `file://` addresses. A name with a line break is left
  out of the list and the message says so.
- WebM, MKV and MKA files show their artist, album, sample rate and channel count. Files already
  in the library show them after "Re-read all tags".
- Adding a folder to a playlist no longer adds the music of folders above it through a link.
- Tracks of a folder that went away and came back at once stay in the library.
- Tags, length and cover of `.oga` files with Vorbis or Opus, and of Opus files named `.ogg`, are
  shown (of FLAC in `.oga` only the length), and the tags of an `.oga` with Vorbis or Opus can be
  edited. Files already in the library show them after "Re-read all tags".
- A tag edit no longer changes a Matroska, CAF, QuickTime or MPEG program stream file under the
  name `.mp3`, also with an ID3v2 tag or zeros in front of it, and "Edit" is no longer offered for
  ASF and AVI files under that name.
- The file manager offers the player for WebM, MP4, Opus and MKA files too.
- MKA files are found in folders and in the library, and an MKV file with sound only can be added
  by picking, dropping or naming it, or through an M3U list.
- The seek bar says so when a file does not name its length. A drag on it that began on one track
  no longer seeks the next one.
- A file that cannot be played says why in plain words: missing, empty, no permission, no sound,
  damaged or not supported.
- The line under the time shows "--" for a sample rate or channel count that is not known, instead
  of "0 kHz" or "stereo". The README names the limits of AAC and Opus.
- In a narrow and low window the library stands below the player instead of covering its
  controls.
- Showing or hiding a panel no longer widens a window that is narrower than 560 points.
- A deleted equalizer preset no longer stays shown when a built-in preset has its name; the
  equalizer says "Presets" and no preset is active.
- Equalizer presets without a name or with a repeated one are left out when the list is loaded,
  named in a message, and the original file is copied to `.broken`.
- "Reset" in the equalizer sets the zero curve without the name "Flat" when a user preset named
  "Flat" holds another curve.
- File info opens at once for a file on a slow or dead disk, and "Edit" waits for the file without
  stopping the window.
- A click beside a text prompt no longer closes it and loses what was typed: the field keeps the
  keyboard, and Escape and "Cancel" close the prompt.
- Messages show above every dialog. A click on a message leaves the dialog open and presses
  nothing under it, and "Details" of a failed download opens Downloads above the open dialog.
- The buttons of "Delete playlist" and "Clear playlist" stay in a small window when the playlist
  has a very long name.
- The sleep timer still pauses when a track ends in its fade, and the next track plays at the
  faded volume instead of starting loud.
- A logout, a shutdown, a closed terminal or `kill` ends the player like Quit: the place in the
  track is saved, a running download is ended, and the sound stops at once on exit.
- A track picked after several files failed to open is no longer given up too early.
- The place in the last track is kept when its file cannot be opened at the start.
- With shuffle on, a queued or picked track no longer makes the player skip unplayed ones.
- Two fast clicks with Ctrl or Shift on a library track no longer replace the playlist, and on
  a playlist row they no longer start it.
- Only the left mouse button drags playlist rows, Escape cancels the drag, and a list held at
  its edge scrolls at the same speed on every screen.
- A playlist that was cleared and filled again opens at its top; the tab of the active playlist
  scrolls into view after a switch; a new playlist keeps its place when it is first saved; Crop is
  off while nothing is selected, where it removed every track.
- A new library search starts at its first hit.
- With the library tree focused, Right opens and Left closes the group under the cursor; on a track
  they still seek.
- A file or playlist opened by a relative path, or one with `..`, plays after a start from another
  folder and is found in the library.
- A relative `library_roots` entry or `[download] folder` in the config counts from your home
  folder, wherever the player was started; a library folder that is a single file keeps its track.
- Stopping a download no longer leaves a cut file or removes an older one. A file with the same
  name from another address is kept; the new one is saved as `name (2)`.
- Retry no longer adds a file to the playlist a second time.
- One broken site plugin no longer disables the others, and a failed download names it.
- A line break in a page title no longer confuses a download, and a download folder with `$` in
  its name is used as written.
- A number typed in Settings takes effect when Enter, Tab or a click elsewhere confirms it;
  Escape keeps the old one, and a warning about a font file goes once the file is replaced.
- The control that has the keyboard after Tab is now framed: buttons, toggles, bars, sliders
  and rows show a ring, and the title bar and the resize corner are no longer Tab stops.
- An Ogg file that starts at a later time, such as a recorded part of a stream, shows its real
  length and can be seeked. The library shows the new length after "Re-read all tags".
- A chained Ogg file whose end is cut off shows the length of all its parts and can be seeked in
  each.
- An M4A file that plays only a part of a long recording starts at once, and the next track follows
  without a wait.
- A damaged place in a file is silent and no longer shifts the position behind it. MP3, MP2 and
  raw AAC files do not say where their sound belongs, so there the position can still shift.
- Left and Right in the video window move exactly 5 s, where they jumped to the nearest
  keyframe.

## 0.9.1 — 2026-12-31

- Seeking back in the last seconds of an M4A that is the last track works; playback stopped with
  an error.
- After a seek, MP3, M4A and Opus play the right sound from the first moment, and an Opus file
  no longer lands 6.5 ms early.
- Opus in MP4 files no longer loses its first 13.5 ms.
- Seeking works in WebM files with Opus, and in MKV videos with Opus that play without a video
  window; it failed or landed seconds away. A WebM or MKV file deleted while it plays can no
  longer seek; it plays on.
- The playlist, the library and the questions before a playlist is deleted or cleared say
  "1 track", not "1 tracks".
- An empty path from the folder dialog is no longer added as a music folder; one that is already
  in the settings is dropped at the start.
- A start in a tile no longer replaces the saved size of the floating window.
- A track picked after a file on a disk or network mount that does not answer starts at once, not
  after 5 s.
- The Downloads list shows the newest download first, and opens at the top after a new download.
- A download of several files that fails for some of them says how many were saved.
- "Clear" in Downloads removes the finished, failed and cancelled downloads from the list. Files
  stay on disk, and waiting or running downloads go on.
- "Details" of a failed download also works while Downloads is open: it moves the list to that
  download. It closed the list before.
- The keys of the Omarchy panel work with a non-English keyboard layout, such as Russian.
- The Omarchy panel has keys and buttons for shuffle (`S`) and repeat (`R`), `Backspace` for normal
  speed, and `+`/`-` for the volume.
- Downloads from Mail.ru Music work: songs, search, playlists, albums and artists of
  `my.mail.ru/music`.
- Bilibili addresses with a language, such as `bilibili.com/en/video/...`, are downloaded.
- A page that yt-dlp does not support is searched for links to audio files, and all of them are
  downloaded.
- A downloaded audio file keeps its own title and date; the file name and the date on the server
  replaced them.
- A download of a WAV or AIFF file is saved as FLAC with the cover and the tags; it ended with an
  error before.
- Downloads work behind a proxy when the player is started from a launcher: without proxy
  variables in its environment, it gives yt-dlp the HTTP proxy of the GNOME settings
  (`org.gnome.system.proxy`, mode "manual"). A proxy in the yt-dlp config still wins.
- Messages, the cause of a failed download among them, are also written to
  `~/.local/state/khz-player/khz-player.log`.

## 0.9.0 — 2026-12-30

- "Edit tags…", in the menu of several selected library rows or of a group, changes the artist,
  album, album artist, year and genre of all those files at once. Only the ticked fields are
  written, after a confirmation; a ticked empty field is removed from the files. The report names
  every file that could not be changed, with its reason. There is no undo.
- The selection in the library survives a reload of the library, for example after a scan found
  changes: the selected tracks that are still there stay selected.
- "Edit" in File info changes the title, artist, album, album artist, track, year and genre of
  a file and writes them into it. Old tags beside the main one (ID3v1 or APE in an MP3, the INFO
  list of a WAV) stay as they are, so another program can still show the old values.
- "Measure loudness", in the library panel and in Settings, Library, computes ReplayGain for
  library tracks without ReplayGain tags, track and album. The gain is kept in the library and the
  files are not changed; tags win. The next run takes what a cancelled one left. The gain for
  untagged tracks now applies only to tracks with neither tags nor a measured gain.
- **Breaking:** the library database moves to schema 9 at the first start. 0.8 refuses the
  upgraded database. To be able to go back, copy `library.db`, and `library.db-wal` if there
  is one, before the update, while the player is closed (README, Files).

## 0.8.0 — 2026-12-30

- The library has four new views: Recently added, Recently played, Most played (200 tracks each
  at most) and Never played. A track counts as played once half of it, at most 4 minutes, was
  heard; counting starts with this version.
- In a narrow window the long name of a library view no longer runs under Rescan; it is cut with
  an ellipsis, and the menu shows it in full.
- New, changed, renamed and removed files in the music folders reach the library by themselves,
  without a rescan, and a start looks once for changes made while the player was closed. On by
  default; switch it off in Settings, Library, "Watch folders" (`watch_library`).
- A library scan that was cut off, for example by closing the player, is made up at the next
  start.
- A rescan that finds nothing new keeps the selection in the library. Before, every rescan
  cleared it.
- The equalizer preset that AUTO remembers for a track is kept when a scan does not find the
  file, for example while its drive is not connected. Before, it was forgotten.
- **Breaking:** the library database moves to schema 8 at the first start. 0.7 refuses the
  upgraded database. To be able to go back, copy `library.db`, and `library.db-wal` if there
  is one, before the update, while the player is closed (README, Files).

## 0.7.3 — 2026-12-30

- A disk or network mount that stops answering during a track or a seek no longer blocks the
  player: another track can be picked at once, and after 10 seconds it says so and stops.
- A window of 820 points or wider in which the library has less room than its chosen width opens
  as wide as it was closed, and a panel switch or a scale change no longer widens it.
- In a tiled window the library's edge can be dragged right after a panel switch.
- "Details" in the message about a failed download opens Downloads at that download, also when
  the list is longer than the window. Before, it opened the list where it was last left.

## 0.7.2 — 2026-12-29

- In a window narrower than 820 points the library no longer squeezes the player: when the window
  is high enough, it takes the playlist's place below the player and the equalizer. There PL and
  Alt+E close the library to show the playlist, and the PL light is off. A window that the monitor
  keeps narrow is made high enough for the library, as far as the monitor allows.
- The row numbers of the playlist and their dots are no longer cut at the left. Titles start a
  little further right for it.
- An empty library says what to do, with a button to add a music folder, to rescan or to open the
  folders in Settings. A search without hits says so and offers to clear it. No message sends you
  to the config file for music folders any more.
- A music folder added in Settings is scanned at once, or right after the scan that is running. A
  folder already listed with `~` is not added a second time.
- A title too long for its row in the playlist or the library ends in "…" and shows in full when
  the pointer rests on it. Tooltips of library lines no longer appear for a line that the keyboard
  or a rescan brought under a resting pointer.
- "Copy path" and "Open folder" in the playlist's row menu and in File info.
- A link that cannot be opened now says so also when the opener fails.
- Row, tree and footer menus show keys at the right edge of the menu. The footer buttons ADD, REM,
  SEL, MISC and LIST have tooltips. The library tree's "File info" no longer names a key, which
  acted on the playlist's track.
- Tooltips of the LIB, PL and EQ buttons with their keys; the empty playlist names F1, the list of
  all keys.
- The new volume is shown over the volume bar while the keys or the wheel change it.
- A dim note stands in the cover box of the player when the track has no cover.
- In a narrow player the SHUF and REP buttons no longer cover the next and eject buttons; they
  shrink to their symbols.
- The rails of the sliders, the outlines of switches such as SHUF and AUTO, and the outlines of the
  seek, volume and balance bars stand out from the panel in every theme. In light themes they were
  almost invisible. A slider's knob has the text colour, so it stands out from its rail.
- In light themes the text of a pressed or keyboard-focused button is readable, and the + button
  beside the playlist tabs and the lit play and pause symbols are clearer.
- About, File info, Downloads, Jump to file and Settings show a thin scroll bar at once when there
  is more than fits. Before, the bar appeared only near the mouse.
- In Jump to file the marked row spans the whole list, a title too long for it ends in "…" and
  shows in full on hover, and the line of keys has the size of the other text. PgDn and PgUp move by
  the rows in view, and a new query brings its first hit into view.
- A search button at the right of the playlist tabs opens Jump to file. When a search has more than
  the 200 hits the dialog lists, it says so, as in "200 of 1340 shown".
- In a narrow window the list of equalizer presets no longer covers AUTO.
- Downloads shows the title of a download first, its address below, and for a failed one the whole
  reason.
- Messages appear at the bottom of the window, away from the title and the time. A failed download
  says why in plain words, and Details opens Downloads.
- Ctrl+Z also brings back a deleted playlist, in its place and with its tracks, until the player is
  closed. A message says so after the deletion.
- The question before a playlist is deleted or cleared has Cancel first, and the other button names
  what it does and has the warning colour.
- A playlist renamed to the old name of another renamed playlist is saved. Before, when both were
  renamed within a second, the save could fail with an error and wait for the next change.

## 0.7.1 — 2026-12-28

- The library no longer squeezes the player: it can be at most as wide as leaves the player 560
  points, and in a narrower window it is 260 wide. A dragged edge stops at that limit, and a wider
  choice returns when the window grows.
- The margins of the player, equalizer and playlist are even, and the close button ends on the same
  line. The download label stands apart from the totals, and labels and values in Settings, About,
  File info and Downloads share their columns.
- The equalizer's sliders stand on their labels and the curve, the bands fill the panel at every
  width, and the preset box no longer covers AUTO. A double click on a slider sets it to 0 dB.
- Jump to file, File info, Downloads, the yes/no questions and the text prompts fit a small or
  tiled window; what does not fit scrolls inside the dialog.
- Video in Tempo mode at a speed other than 1x stretches the sound with mpv's `rubberband` filter
  where libmpv has it, against choppy music at slow speeds. Moving to or from 1x, or switching the
  speed mode, during playback now makes a very short break in the sound.
- A fragmented mp4 shows the bitrate of its sound, no longer a figure that can count the picture.
  Files already in the library show it once they are read again.
- An output device you picked by name keeps the music when the system default output changes;
  moving the player's stream in a mixer still works. Video sound is not covered: see the README.
- Shift+F10 opens the context menu of the cursor row, in the playlist and in the library tree;
  arrows, Enter and Esc work in it. The README shows how to make the Menu key send Shift+F10.
- A row's context menu closes when its row leaves the selection (a removal elsewhere in the list,
  a drag, the arrow keys), so "Queue / unqueue" and "Remove selected" never act on another row.
  A library menu closes when the search changes.
- Rows removed from a playlist (Del, crop, clear, missing files, duplicates) fade out while the
  rest slide up. "Playlist row effects" in Settings, Appearance turns this off (`row_effects` in
  `config.toml`).
- Moving through the playlist with the keyboard briefly enlarges the row under the cursor.
- The release archive and the Arch packages carry the Omarchy plugin, installed on request:
  `./install.sh --omarchy` from the archive, `/usr/share/khz-player/omarchy-plugin/install.sh`
  from a package. With a package the plugin is a link, so upgrades reach it.
- The archive's `install.sh` updates a copy of the plugin that is already installed, and
  `./install.sh --uninstall` now removes that copy and its bar entry.
- The Omarchy plugin always goes to `~/.config`, where Omarchy looks for it, also when
  `XDG_CONFIG_HOME` points elsewhere. Its `install.sh` takes `--uninstall` and refuses to run as
  root.
- The plugin's `install.sh` no longer writes or removes files through a link inside the plugin
  directory.

## 0.7.0 — 2026-12-28

- `F1` or a click on the version in the title bar opens an About window with the version, the
  licence, a link to the project, the versions of yt-dlp, ffmpeg and mpv, and the main keys.
- A yt-dlp or ffmpeg that does not answer no longer leaves the Downloads window and Settings at
  "Checking…"; it is reported after 5 seconds.
- `Shift+Backspace` switches the speed mode between varispeed and tempo.
- The title bar shows the version, left of the settings button.
- Dragging the seek bar or seeking with `←` and `→` shows the new time and the track length
  over the bar.
- `Ctrl+Z` brings back the tracks last removed from a playlist: Del, crop, missing files,
  duplicates and Clear, up to 20 removals, until the player is closed. A deleted playlist and a
  playlist replaced from the library do not come back.
- The current track stands out in the playlist: a bar in the accent colour at the left edge and,
  in place of its number, a triangle while playing, two bars while paused or a square while
  stopped. A current track whose file is missing or failed is greyed.
- Every other row of the playlist and the library is faintly striped, and the row under the
  pointer is visibly marked in every theme. Row texts too weak to read on their row are
  lightened or darkened.
- Selected items are visible in themes whose selection colour is almost the background, such as
  rose-pine: the colour is moved toward the text colour. Text on that colour (hovered buttons
  and menu entries, the active playlist tab, the cursor row of Jump to file) is lightened or
  darkened where it would be too weak to read.
- The playlist's menus and tooltips, and its prompts (new, rename, type a path, import, export,
  download), follow the playlist text size; a menu higher than the window scrolls.
- At playlist text sizes above 12 the footer puts the track totals and the selection on a second
  row when they do not fit beside the buttons.
- In a very low window the playlist rows no longer run over the buttons under the list.
- Settings, Appearance has a "Playlist text" slider from 9 to 24 for the size of the playlist:
  rows, tabs, footer and the empty hint (`playlist_text_size` in `config.toml`, default 12), with
  its own Reset. At large sizes a low window grows so that five rows still show.
- Settings, Appearance has an "Interface scale" slider from 0.75x to 2x (`ui_scale` in
  `config.toml`). Double size doubles the chosen scale, `Ctrl+0` returns to 1 with double size
  off, and Settings now fits a small window.
- Double size, a restart and showing or hiding the equalizer, playlist or library no longer
  replace the saved window size when the window is tiled or does not fit the screen.
- The titles of Settings and the other dialogs are readable: they were almost as dark as the
  dialog itself.
- Opening a track on a network mount that does not answer no longer freezes the player: another
  track can be played meanwhile. A file that gives no answer for 10 seconds is reported and
  playback stops there; pick it again to retry.
- With several files on a hung network mount, a video could play once as sound only, and a
  video that ended could replace the track just picked; both are fixed.
- A track that takes long to open, for example from a network mount, is named in the window title
  and in media controls while it opens. The main panel shows `Opening:` and the name of the new
  track when opening takes longer than a moment.
- The spectrum bars and the scope come to rest when no sound arrives, for example while a slow
  file opens, instead of standing still.
- A stuck video no longer freezes the window when another file is picked or the player is closed.
- A video that does not open within 10 seconds is reported and playback stops; pick it again to
  retry.
- While four videos wait for a disk or network mount that does not answer, further videos are
  refused with a message; music still plays.

## 0.6.2 — 2026-12-27

- Gapless tracks no longer click at the join when the output runs at another sample rate, such as
  44.1 kHz files on a 48 kHz device, or at a speed other than 1x.
- Turning on stop-after-current, turning off gapless playback or changing the order just as the
  next track begins no longer cuts that track to silence: it keeps playing and is shown as the
  current track.
- With the tempo speed mode, stop-after-current turned on in the last moments of a track no longer
  cuts its end and no longer stalls the output for a second.
- A file on a hung network mount no longer stops gapless playback for the tracks after it. A file
  whose video check got no answer within 5 seconds plays as audio without waiting again. It is
  still joined to the previous track without a gap if it opens in time, and once the mount
  answers, a video file opens in the video window again the next time it starts.
- The Omarchy plugin now finds the running player; before, its widget never appeared on the bar.
- In the Omarchy panel `X` now restarts the playing track and `C` no longer starts a stopped
  one, as in the window.
- Playlist tabs, library sort headers, dropdown items and jump dialog rows no longer grow and
  push their neighbours when the pointer is over them.
- The playlist footer text no longer runs over the ADD to LIST buttons: when space is short it
  leaves out the download progress, then the selection, and shows the full text in a tooltip.
- A download that makes no progress for 5 minutes now ends with the last error yt-dlp reported, and
  the next one starts; before, a stream of retry messages could keep it going for hours. Retries of
  the media file are now shown in the download list, and long silent work such as merging a big
  video or recording a live stream is no longer cut off while its file grows.
- Left and Right (and relative seeks from other programs) now move a video by exactly 5 seconds
  (or the time asked for); before, they jumped to the nearest keyframe.
- Messages now appear in the top right corner, below the window buttons, and only failures have the
  red frame; confirmations such as "Saved …" have a neutral one.
- `.mkv` and `.webm` files now show their length in the playlist, and desktop media controls get it
  too. For `.webm` files already in the library, use Settings > Library > Re-read all tags once.
- The bitrate of an mp4 video now counts only its sound, with the video window on or off;
  before, it also counted the picture. For files already in the library, use Settings >
  Library > Re-read all tags once.
- `.mkv` and `.webm` files with a title in their tags now show it instead of the file name, in
  the playlist, on the track display and in desktop media controls. For `.webm` files already in
  the library, use Settings > Library > Re-read all tags once.
- Downloaded YouTube videos no longer come as 360p: they now have the best resolution up to the
  limit. The limit counts the smaller side of the picture, so a portrait video may be 1080x1920,
  and a video that exists only above the limit is downloaded at its smallest size. Above 1080, and
  for very wide videos, the file may be VP9 or AV1 instead of H.264.
- The speed and volume keys and the wheel in the video window now act through the player, with
  its steps, and the video shows the new value; the shown speed and volume stay right. `{`, `}`,
  `m` and the mute key do nothing there.

## 0.6.1 — 2026-12-24

- A playlist line `#EXTINF:nan` (or `inf`, or a negative fraction such as `-0.5`) no longer gives
  the entry a length of 0:00, and an absurdly large length reported by a file or by mpv no longer
  crashes the player.
- The khz-player-git Arch package now depends on fontconfig and installs the license file, like
  the khz-player package.
- End in the playlist with no row focused now goes to the last row, as in the library, instead of
  the first.
- Following the system default output no longer stops for good when the sound server stalls, and
  no longer leaves a background thread and socket behind each time the server connection is
  retried.
- "Remove missing files" no longer freezes the window on a large or slow list, and edits made while
  it checks are kept.
- A finished download no longer stalls the window while its tags are read and the library is
  updated.
- Tempo mode no longer repeats the last fraction of a second of a track when the next track (or a
  mid-track stream change) has a different sample rate, or when the next track is started after the
  previous one ended.
- Starting a track, editing a playlist or changing settings no longer stalls the window while
  khz-player checks whether a file has video; the check runs in the background and its
  answer is kept for the session. A check that does not answer within 5 seconds (a hung network mount) no longer
  holds the track back: it plays as audio.
- Adding a single file or an M3U entry that is neither audio nor video (for example `notes.txt`)
  now reports a problem instead of adding an unplayable row; video files such as `.mkv` still add.
- Sort and Randomize keep the playing row, the cursor and queued rows on the same entry when a
  track appears more than once; two queued copies stay queued.
- The sleep timer now fades the volume of video playback too, and a video that fails to load no
  longer stays named as the playing track in the window title and track display.
- The system media controls keep the cover and the playback position when the tags of the playing
  track are re-read, and one failed capability update no longer skips the others.
- The bitrate shown for M4A and MP4 files with a readable audio sample size table (`stsz`)
  counts only the audio, not the video, cover art or container, so a video file no longer shows
  the video bitrate. Fragmented MP4 files, files with a compact table (`stz2`) and tracks of
  unknown media duration still use the whole file size.
- AAC in M4A and MP4 files no longer plays the encoder's priming silence and end padding, so
  gapless AAC tracks join without a gap and the length and seek positions count from the first
  real sample.
- A downloaded file goes to the playlist that was open when the download was requested, not to
  the one open when the file arrives. If that playlist was deleted meanwhile, the file goes to the
  current one and a notice says so.
- Quitting during a download now stops the yt-dlp process group and removes its temporary
  directory within 1.5 seconds; leftover `job-*` temporary directories from an earlier session
  are removed at start-up.
- A download no longer stays Running forever when yt-dlp exits while a child process still holds
  its output, or when yt-dlp prints nothing for 300 seconds: the job's process group is killed
  and its temporary directory is removed.
- Config, playlist export (M3U), cover cache and EQ presets are saved atomically: a crash or a
  full disk mid-save leaves the old file intact. A replaced file keeps its permissions.
- If the playlists could not be loaded from the database at start-up, the session is no longer
  saved over them on exit.
- One malformed EQ preset no longer discards the others: the good presets are kept, and the
  original file is copied to `.broken` before it is rewritten.
- Corrupt audio with non-finite or out-of-range samples no longer produces loud noise or a
  stuck output; such samples are cleaned before they reach the speakers.
- Gapless playback: a failed seek near the end of a track no longer drops the queued next
  track, and playback stops exactly at the end when the queued next track is withdrawn.
- Changing the speed, the speed mode or the output device no longer drops the queued next track, so
  the following transition stays gapless.
- The README now describes the `speed_mode` setting (whether the pitch follows the speed or stays)
  instead of saying the pitch always follows, and the man page lists every key, including Ctrl+F,
  Ctrl+PgDn / Ctrl+PgUp, `]` / `[` and Backspace.

## 0.6.0 — 2026-12-22

Playback speed with a pitch-keeping tempo mode, an Omarchy shell plugin, wider font coverage,
and System default output that follows the mixer.

- Playback speed from 0.5x to 2x in steps of 0.05: `]` and `[` change it, `Backspace` resets
  it, the speed mark under the time returns to 1x on click, and Settings > Playback has a speed
  slider applied on release. The speed is kept across restarts.
- Two speed modes: Varispeed (pitch follows the speed) and Tempo (time-stretch, pitch kept).
  Tempo keeps position, gapless transitions and ReplayGain, and changes speed in place without
  a gap.
- MPRIS publishes the speed as `Rate` (0.5 to 2) and accepts writes to it; video in mpv plays
  at the same speed.
- An Omarchy shell plugin (`contrib/omarchy-plugin`) adds a bar widget and a hotkey popup that
  control khz-player over MPRIS.
- Fonts are found in the XDG font folders as well as the Arch paths, with Nerd Font families
  preferred; titles in Japanese, Chinese, Korean, Thai or Arabic fall back to a matching system
  font.
- With System default output selected, playback follows a default-sink change made in the mixer.
- Ctrl+V edge cases: V stays muted across rejected chords and suspended frames, and a queued
  stop-after survives an unmatched release.
- The release script checks that it packages the khz-player repository itself.

## 0.5.0 — 2026-12-21

Library views and multi-select, keyboard reach across the window, a clearer downloads dialog,
and video that comes back when it is switched on again mid-track.

- The library panel has five views, picked in its header: Artist > Album > Track, Album list,
  Folder tree, Track list (sortable by column, click again to reverse) and Genre > Artist >
  Album. The view, sort and search query are kept across switches and restarts.
- Library rows can be multi-selected with Ctrl+click and Shift+click; "Add selection to
  playlist", "Enqueue selection" and a double click on a selected row add every selected track
  once, in tree order.
- The library tree takes keyboard focus on click (accent border): cursor keys, Shift to extend
  the selection, Home, End, PgUp, PgDn, and Enter to append the selection.
- Ctrl+F opens the library with the caret in search, Ctrl+PgUp and Ctrl+PgDn switch playlist
  tabs (wrapping), Tab reaches the EQ sliders and Up and Down move them, and the jump dialog
  accepts PgUp, PgDn, Ctrl+Home and Ctrl+End.
- Downloads show a progress bar with size, speed and time left, an activity indicator in the
  main window title strip that opens the Jobs dialog, the real yt-dlp error as the failure
  cause, retry warnings as state, a Retry button and per-row details.
- Turning Settings > Video back on during a video track reopens the mpv window at the current
  position, playing or paused as before.
- The library database moves to schema 7 and records when each track was added (taken from the
  file time for existing tracks); 0.4.0 refuses the upgraded database with a clear message.
- AppStream metainfo is installed by the tarball, `install.sh` and the Arch packages, so
  software centres list the player; the desktop file no longer claims folders.
- Internal cleanup with no behaviour change: UI state split out of `App`, settings written
  through one setter, one cover pipeline, MPRIS actions routed through the shortcut actions,
  and the whole tree formatted with `cargo fmt` (checked in CI).

## 0.4.0 — 2026-12-17

Native Opus playback, downloads with yt-dlp, video in a separate mpv window, ReplayGain, a
choice of output device, a play queue, a sleep timer and cover art.

- MP2 and AIFC files open from the file manager and from desktop media controls, a `~/...` path
  handed to an already running player opens from the home folder, and a lost session bus or
  notification service is logged as a warning.
- `install.sh` from the release tarball refuses an unknown argument instead of installing.
- The sleep timer no longer returns to full volume when its pause did not take; it pauses again.
- Short accented titles that mix plain Latin and accented letters ("Ça été") are no longer
  mistaken for Russian text, out-of-range ReplayGain tags are ignored, playlist files that list
  folders or other playlists skip those entries with a message, unreadable entries in an added
  folder are reported, and deleting a playlist stops a folder still being added to it.
- A library folder on an unplugged or unmounted drive no longer makes every start rescan the
  whole library.
- The playlist no longer checks files on disk while it is drawn, so it does not stall on a slow
  network mount; a missing file is greyed once the startup tag read finds it gone. Jump to file
  (J) filters only when the text or the playlist changes.
- A chained Ogg file (several Vorbis or Opus recordings joined end to end) now shows the total
  length of all its parts instead of only the first. Files already in the library show it
  after their tags are re-read. Seeking in such a file reaches any point, also back into an
  earlier part.
- Settings: hovering the section list or the Visualization choices no longer moves anything.
- The sleep timer and stop-after indicator sits in a dimmer, smaller line under the time
  digits, so it no longer blends into them.
- Clear cover cache keeps the cover shown now, a second unreadable settings file no longer
  overwrites the first `.broken` copy, and a failed settings save leaves no temporary file.
- `man khz-player`: a man page with the options, keys and file locations; the release tarball
  installs it.
- Arch Linux: `packaging/arch/PKGBUILD` builds a `khz-player-git` package with video
  support and the man page.
- Opus plays natively: `.opus` files and Opus in `.webm`.
- `Ctrl+L` downloads a URL with yt-dlp: audio in its original codec, or `.mp4`
  video. Downloads queue, the footer shows progress, and a Downloads window
  (ADD > "Downloads…") lists them with Cancel. Finished files enter the library
  and the playlist. Settings has a new Downloads section; your yt-dlp config
  applies.
- The file info dialog shows a "Source" row with the URL a file was downloaded from.
- Video files play in a separate mpv window (`Alt+V` raises it), with a toggle
  in Settings > Playback. Their sound goes through mpv, so EQ, ReplayGain,
  balance, spectrum and gapless do not apply; closing the window stops the track.
- The release tarball is built without video support: video files play as audio.
- Building needs `cmake` and libmpv (mpv 0.35+), or `--no-default-features`.
- A play queue: `Q` queues the selected tracks (or the cursor track) to play next, in order;
  queued rows show their place as `[n]`, and `Ctrl+Enter` in the jump dialog queues the match.
- `Ctrl+V` stops after the current track, and `Ctrl+S` starts a sleep timer that fades out over
  10 s and then pauses; its length is set in Settings > Playback.
- ReplayGain: track, album or auto (album gain, track gain when shuffling), with a preamp and
  a gain for untagged tracks. Peaks are never clipped, and a track without a peak tag is never
  boosted above unity. The library is rescanned once after the upgrade to read the tags.
- Audio goes through PulseAudio (`pipewire-pulse`) when it is available and ALSA otherwise.
  Settings > Audio picks the output device: any PulseAudio sink, or the system default.
- The volume control follows a decibel curve over 50 dB and is silent at 0, so the low end
  of the slider is usable.
- Covers: the embedded cover, or a `cover`, `folder` or `front` image next to the file, is
  published to desktop media controls, and can be shown in the main window next to the
  spectrum (Settings > Appearance, off by default). Settings > Library clears the cover cache.
- "Notify on track change" (Settings > Playback, off by default): while the window is
  unfocused, each new track shows a desktop notification with title, artist, album and cover.
- The file info dialog (`Alt+3` or right-click on a row) shows tags, format, ReplayGain and
  cover.
- The time display uses seven-segment LCD digits, the visualization can be bars, scope or
  off, and `Ctrl+D` doubles the window size.
- The settings window has sections: Library, Playback, Audio, Appearance and Downloads.
  Gapless playback can be turned off in Playback.
- A downloaded file that cannot be written to the library database no longer keeps the
  other finished downloads out of the library; each such file gets its own message.
- In the Downloads window, long titles and failure messages get a fixed-width column and
  are elided with "…", so they no longer collapse to a few characters, and Cancel stays
  inside the window.
- Picking a track just as the previous one ends no longer skips past the pick, and a
  file that fails to load is no longer what Play retries while another title is shown.
  Seeking or pressing Play in the last third of a second of a track acts on the track you
  hear, not the next one, and "stop after current" with gapless off no longer plays one more
  track.
- Ctrl+V (stop after the current track) no longer stops the track when Ctrl is released
  before V.
- Keys pressed with Shift or Alt no longer trigger the plain-key shortcut (Shift+Z no longer
  skips back); Shift++ still raises the volume.
- At output rates below 44.1 kHz the equalizer skips the bands it cannot place instead of piling
  them onto one frequency, the spectrum bars no longer repeat each other at 96 kHz and above, and
  a file whose size cannot be read shows its tag bitrate instead of 0 kbps.
- Importing an M3U from a bad path says why instead of opening an empty tab, a rescan asked for
  during a scan runs after it, an EQ slider held across a track change no longer erases the new
  track's AUTO preset, a focused button no longer blocks the keys, an empty prompt stays open,
  and right-clicking Stop arms stop after current.
- A config value outside its range is named in the start notice instead of being changed silently.
- Right-click menus in the playlist and library stay on the row they were opened on when the
  list scrolls or changes; a dragged row released outside the playlist no longer moves; a
  library header click during a search that holds it open no longer changes it for later.
- Titles with line breaks scroll on one line; a capitalised light `mode` in the Omarchy theme
  is no longer drawn dark; Settings says when no usable Omarchy colors are found; the EQ scale
  shows the real range; a slow `fc-match` holds start-up at most 2 s; a missing configured
  font is logged.
- The Settings window keeps one size for every section, and each section lines its labels and
  controls up in two columns; long content scrolls.
- Seeking now works in downloaded mp4 videos played as audio, including files with chapters.
- Track-change notifications show the album cover on notification servers that read it from
  the image hint (such as quickshell on Omarchy).
- Opening files with `khz-player FILE` while the player runs starts the first file at once,
  also while another track is playing or paused. MPRIS `OpenUri` still only appends while
  something plays.
- On Hyprland, `Alt+V` now brings the video window to the front and focuses it; elsewhere it
  raises it as before. `Alt+V` pressed inside the video window no longer reaches mpv.
- While a video track plays, the spectrum falls flat instead of freezing on the last audio
  it showed.

## 0.3.1 — 2026-11-15

Playback survives a PipeWire restart, seeking no longer clicks, and the
playlist works from the keyboard.

- Playback no longer goes silent for good after a PipeWire restart: when the
  audio output stops taking sound for a second, the player reopens it and
  carries on at the same position ("Audio output restored").
- The cursor stays on a row after deleting tracks instead of vanishing (#108).
- The playlist takes keyboard focus when clicked (its border turns the accent
  color): arrows move a cursor, `PgUp`/`PgDn` and `Home`/`End` jump, `Shift`
  extends the selection, `Ctrl+↑`/`Ctrl+↓` move the selected tracks, and
  `Enter` plays the cursor row (#107, #57). Clicking elsewhere returns the
  arrows to volume.
- `Ctrl+T` switches the time display between elapsed and remaining.
- Hovering over the seek bar shows the time under the pointer.
- The playlist footer shows the count and length of the selected tracks.
- Seeking and switching tracks by hand fade out and back in instead of
  clicking.

## 0.3.0 — 2026-10-14

File dialogs, a settings window, one player per session, and no more freezes
when adding big folders.

- "Add files…" and "Add folder…" in the ADD menu (and the eject button) open
  the desktop's file picker, and so does `L`. The path field under the
  transport buttons is gone; ADD > "Type a path…" still takes a typed path,
  and dropping files onto the window works under X11 only (not under
  Wayland).
- Adding a folder or an M3U list no longer freezes the window: tracks appear
  in batches while the folder is read, and the playlist footer says
  "adding…" until it is done. Tags of files outside the library are now
  filled in at startup even when the library is empty.
- Settings window (`Ctrl+P` or the gear in the title bar): library folders
  (add, remove, rescan), follow the Omarchy theme or use the Winamp colours,
  animation frame rate, remaining-time display, and font file (applies after
  restart). Removing a library folder drops its tracks from the library on
  the next rescan; playlists are not touched.
- Running `khz-player FILE…` while the player is open adds the files to the
  current playlist of the running window and raises it instead of starting a
  second player. The desktop file now offers khz-player for all supported
  audio types and for folders.
- EQ AUTO: saving or picking a preset remembers it for the playing track;
  moving a slider with AUTO on forgets that track's preset; deleting a user
  preset forgets the tracks that used it. A user preset with the same name as
  a built-in one replaces it in the list.
- The seek bar is inactive while stopped.
- The window width and the library panel width are remembered.
- Dropping tracks below the last playlist row moves them to the end.
- The Jump to file window (`J`) keeps its size while you type.

## 0.2.2 — 2026-10-13

Library, playlist and MPRIS fixes.

- Russian tags saved in the old Windows encoding are still repaired, but only
  in MP3 (ID3) tags and only when the text really looks Cyrillic. Accented
  Latin names such as "Café" and FLAC/Ogg tags are left alone.
- Album artist tags get the same cleanup as the other fields.
- Artists and albums that differ only in letter case, including Cyrillic
  ("Кино" / "КИНО"), show as one group in the library.
- A library folder that cannot be read (unmounted drive, missing folder,
  permission error) or turns up no audio files keeps its tracks, and a scan
  toast says what went wrong. Before, a rescan could wipe them.
- Files whose names are not valid UTF-8 are scanned once instead of on every
  rescan. The library database is upgraded in place on first start; older
  versions of khz-player cannot open the upgraded database cleanly, and this
  version refuses a database from a newer one.
- Rescans no longer hold the database while reading tags, so playlist edits
  during a scan do not stall.
- M3U: file names starting with `#`, `file://localhost/` paths, playlists
  saved in the Windows Cyrillic encoding and Windows drive paths now load.
  Titles with line breaks export as one line.
- MPRIS: track URLs are percent-encoded, the position is right after pause
  and stop, seeking past the end goes to the next track, and Next/Previous/
  Play/Pause/Seek are advertised only when they can work.

## 0.2.1 — 2026-10-05

- Sharper app icon at small sizes, such as the 18 px icons in the Omarchy
  menu: a pixel-aligned `kHz` with bigger letters and no glow. Re-run the
  icon lines of the README install block to get it.
- Licensed under GPL-3.0-or-later.
- Prebuilt x86_64 Linux tarball on the GitHub releases page.

## 0.2.0 — 2026-10-05

- App icon: the kHz mark (dark variant) for the window, desktop file and app
  launchers. Re-run the icon lines of the README install block to get it.
  All variants live in `assets/icons/`.
- The title strip no longer shows the Omarchy theme name.

## 0.1.4 — 2026-10-05

No git tag was made for this release (commit `4d0f6ac`); v0.2.0 contains it.

- Renamed to khz-player. The binary, desktop file, Wayland app id and MPRIS
  name (`org.mpris.MediaPlayer2.khz-player`) follow the new name; update any
  Hyprland float rule from `^(rmp)$` to `^(khz-player)$`.
- Existing `~/.config/rmp` and `~/.local/share/rmp` are moved to
  `~/.config/khz-player` and `~/.local/share/khz-player` on first start.

## 0.1.3 — 2026-10-05

Audio fixes.

- Seeking in M4A/AAC files lands where the time display says.
- New formats: ALAC (in M4A/MP4), AIFF, MP1 and MP2. Opus, WavPack, APE and
  Musepack files were listed but never played; `.opus`, `.wv`, `.ape` and
  `.mpc` files now leave the library on the next rescan.
- Chained Ogg streams play to the end, and a sample-rate change in the middle
  of a file keeps the right pitch.
- If the audio device disappears or fails to open, rmp retries every 2 s and
  continues at the same position once a device is back. Paused stays paused.
- The output format is picked from what the device supports, and every
  sample format cpal offers works.
- Volume and balance changes ramp over 10 ms instead of stepping, so fast
  drags no longer crackle. Loud signals (e.g. EQ +12 dB) are soft-clipped
  instead of hard-clipped.
- Lower idle CPU with the EQ on: filter state no longer decays into slow
  denormal numbers in silence.
- The next track is opened in the background, so a slow disk no longer
  stutters the current one.
- Buffer underruns are counted and logged at most every 10 s instead of
  one warning each.

## 0.1.2 — 2026-10-04

- The window title shows the current track: `Artist - Title - rmp`.
- New `animation_fps` setting in `config.toml` (10–60, default 30): how often
  the window repaints while playing. Lower values use less CPU, e.g. about
  11 % at 30 fps and 7 % at 20 fps on a Ryzen 7 4700U.
- The playlist follows the playing track again on auto-advance, Next/Prev
  and jumps. It scrolls only when that track is out of view, so a
  double-click on a visible row leaves the list where it is.
- Playlist and library scroll smoothly, without small jumps, and no longer
  show blank space after the last row.
- The library tree lays out only the rows in view, so a big library no
  longer costs CPU every frame.
- A file that failed to load shows muted even when it has tags.

## 0.1.1 — 2026-10-03

Fixes.

- Removing the playing track keeps it playing and then continues with the
  track that followed it, instead of jumping to the top of the list.
- A file that cannot be opened is skipped instead of stopping playback; it
  shows muted in the playlist. A list where nothing plays stops after one pass.
- Stopping or picking a track right at the end of the previous one no longer
  moves the playlist marker past the track you chose.
- Next and previous work again after deleting the playlist that was playing.
- `C` resumes a paused track (Winamp behaviour); MPRIS Play no longer
  restarts a track that is already playing.
- A `config.toml` or `eq_presets.toml` that rmp cannot read is kept as
  `*.broken` and reported, instead of being overwritten with defaults.
  Out-of-range values in the config are clamped.
- Changing tracks no longer rewrites the whole playlist in the database.
- Settings are saved once you stop changing them (at most every 10 s during
  a long drag), and a failed playlist save no longer retries every second.
- One mouse-wheel notch over VOL changes the volume by 2 %.
- No more busy repainting after a drag released outside the window, and
  the playlist no longer checks every visible file on disk each frame.

## 0.1.0 — 2026-10-03

First release.

- Winamp-classic main window: time display (click for remaining), scrolling
  title, spectrum analyzer, volume, balance, seek bar, transport buttons.
- Own audio engine on symphonia, rubato and cpal: MP3, FLAC, Ogg Vorbis,
  AAC/M4A and WAV, accurate seeking, gapless playback.
- 10-band equalizer with preamp, built-in and user presets, and AUTO mode
  that remembers a preset per track.
- Several playlists stored in SQLite, M3U import and export, sorting,
  reverse, randomize, removal of missing files and of duplicates by path or
  by tags, drag-reorder of rows, jump-to-track dialog.
- Media library scanned from configured folders, incremental rescans,
  search; repairs CP1251 tags read as Latin-1 and ignores tags lost to
  `?` characters.
- Resumes the last track, paused at the saved position.
- MPRIS (`org.mpris.MediaPlayer2.rmp`): play state, metadata, position,
  seek, volume, shuffle, loop status, quit.
- Follows the current Omarchy theme and recolors on theme switches; classic
  Winamp palette elsewhere. Uses JetBrainsMono Nerd Font icons when found.
- Winamp keyboard shortcuts (Z X C V B and more), desktop entry.
