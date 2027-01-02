# `khz-player` design — Winamp-classic style music player in Rust (egui/eframe)

## Context

This was the v1 plan. The sections below that name code (Module layout, Threading, Audio engine, UI layout, config in Persistence) are kept in sync with it; Phases and Verification are the v1 history.

Decisions made with user:
- Stack: Rust + egui/eframe (glow renderer).
- Theme: auto-read Omarchy `colors.toml` with live reload; built-in Winamp-classic dark palette fallback.
- Playlists: multiple named playlists (tabs), M3U/M3U8 import/export.
- Extras in v1: spectrum visualizer, MPRIS D-Bus, library scan of `~/Music`, 10-band EQ with Winamp presets + saved user presets.
- Library/playlist persistence: SQLite via `rusqlite` (bundled).

## Dependencies (`Cargo.toml`)

Crates and versions are in `Cargo.toml`. Video support is the default feature `video` (`libmpv2`).

Key choices: glow over wgpu (compile time, binary size); own audio engine (symphonia + cpal + rtrb ring) instead of rodio (need accurate seek, post-EQ spectrum tap, gapless prefetch); `mpris-server` over souvlaki (full spec: Position, Seeked, LoopStatus, Shuffle); playlists stored in SQLite, M3U only import/export; hand-rolled M3U parser (~40 lines); library search in memory (1200 tracks). `rfd` (xdg-portal) backs the file dialog (`src/dialog.rs`), `image` decodes covers (`src/ui/cover.rs`), and Opus goes through `symphonia-adapter-libopus`.

## Module layout

```
src/
  log_file.rs        log file in the state directory: open, trim at start-up (module of the binary)
  main.rs            tracing init, load config, spawn engine/mpris/theme-watcher, eframe::run_native
  lib.rs             library crate: every module except the entry point, so benches can reach it
  app/mod.rs         App (eframe::App): owns state, frame loop, dispatches to ui/*; `audio` and `video` are private, ui/* reaches playback only through App methods (`t_*`, `position`, `speed`)
  app/downloads.rs   FIFO queue, one running job, library upsert or playlist-only, flush after scan
  app/eq.rs          per-track AUTO preset memory
  app/events.rs      drains engine, video, scan and cover events; output loss and reopen
  app/persist.rs     debounced config save, window size, session restore
  app/playback.rs    sleep timer, stop-after, ReplayGain publish, volume and balance inputs
  app/playlists.rs   add jobs, scan start, play queue, entry refresh
  app/tag_edit.rs    tag writes: the queue of runs, the `tag-write` job, and showing the new tags
  app/stats.rs       play counting: `PlayMeter` (what was heard of the playing track) and the `App` calls that feed it
  app/player.rs      `Player` trait, `EnginePlayer` and `MpvPlayer` adapters: load, resume, play, pause, stop, seek, speed, volume, sleep gain
  app/transport.rs   `Backend` Engine/Video, `LoadTokens`, `t_*` transport calls, only place that sends engine commands
  app/ui_state.rs    `UiState`, `Modals`: per-frame UI state and modal open flags
  job.rs             shared background job: named thread, event channel, cancel, `Poll::Lost`
  download.rs        yt-dlp argv, `KHZ|` line parser, process-group cancel, per-job temp dir, moves finished files into the download folder, tool probe
  ytdlp/khz_links.py yt-dlp plugin: fallback for pages with audio links, unpacked for every download
  ytdlp/khz_mailru.py yt-dlp plugin: Mail.ru Music
  ytdlp/khz_bilibili.py yt-dlp plugin: Bilibili with a language in the address
  proxy.rs           proxy variables for yt-dlp from the GNOME settings, through `gsettings`
  dialog.rs          portal file and folder dialogs on their own thread
  video/mod.rs       VideoPlayer API, VideoEvent
  video/events.rs    pure mpv event mapping, window keys, volume and device mapping
  video/fake.rs      test only: `MpvPort` that logs calls and replays queued events
  video/player.rs    libmpv core with its own window, app-id `khz-player-video`; stub without feature `video`
  video/hypr.rs      focuses the video window through Hyprland's control socket
  config.rs          Config (serde) load/save ~/.config/khz-player/config.toml via `directories`
  paths.rs           resolves a path from outside, tells whether it is below a folder
  theme.rs           Theme struct, lenient Omarchy colors.toml parser, Winamp fallback, apply to egui Style
  library_watch.rs   watches the library folders (notify, one watch per folder) and the mount table; hands over what changed and which of it was seen leaving
  theme_watch.rs     notify watcher on ~/.local/state/omarchy/current/ (parent dir, not symlink target), 250ms debounce
  fonts.rs           system Nerd Font path probe -> FontDefinitions; fallback egui bundled Hack
  audio/mod.rs       Command/Event enums, LoadToken, PlayerState, AudioHandle
  audio/shared.rs    Arc<Shared>: atomics (position_frames, flush, DspParams, generation)
  audio/engine.rs    decode thread: state machine, decoder lifecycle, prefetch next, seek, feed ring
  audio/lent.rs      one thread per open file, which keeps its decoder: `Reader` (jobs and answers, bounded wait)
  audio/decoder.rs   symphonia 0.6 wrapper: open (own CodecRegistry with libopus adapter), next_frames (interleaved f32), seek
  audio/mp4.rs       hides an mp4's non-audio tracks from symphonia; reads audio edit lists and sample sizes
  audio/chain.rs     speed chain of one track: varispeed resampling, or Tempo time-stretch then rate conversion; ReplayGain
  audio/resample.rs  rubato Fft wrapper, bypass when track rate == device rate
  audio/stretch.rs   streaming stereo time-stretcher (Signalsmith Stretch), library latency dropped
  audio/output.rs    cpal stream at device default rate; realtime callback: ring -> EQ -> vol/bal -> spectrum tap
  audio/sink_watch.rs follows the default sink: `sink-watch` poll thread, `Follow` decides when to reopen
  audio/sink_pin.rs  keeps a named output's stream on its sink when the default changes (`sink-pin` thread)
  audio/dsp.rs       Biquad (RBJ peaking), Equalizer (10 bands x 2 ch, preamp, smoothing), volume/balance
  audio/spectrum.rs  UI-side FFT: Hann, realfft 2048, 20 log bands, dB, fall-off + peak hold; FFT only in Bars mode; recent(n) for the scope
  eq_presets.rs      Winamp preset table, user presets TOML load/save
  library/mod.rs     Track, ReplayGain, grouping and duration helpers
  library/db.rs      rusqlite open/migrate, tracks + playlists CRUD, + `upsert_one`
  library/scanner.rs on `job::Job`: walkdir, mtime/size compare, lofty, batched inserts, progress
  library/adder.rs   on `job::Job`: expands files, folders and M3U lists into tracks for a playlist
  library/tag_write.rs the only code that writes to a music file: a checked copy beside it takes its place
  library/tag_write/raw.rs tag items and the bytes outside the tag, read without lofty, for that check
  library/tags.rs    lofty -> Track (title fallback = file stem), + `source_url`, `has_video`
  library/art.rs     cover lookup: embedded front/first picture (cached by hash) or cover/folder/front.jpg|png; cache ~/.cache/khz-player/art
  library/views.rs   pure view models of the library panel: which tracks a view holds and how it groups them
  ui/cover.rs        image decode (jpeg/png, <=256 px) off the UI thread, CoverTexture
  playlist.rs        in-memory Playlist (Vec<Track>, cursor, shuffle order, repeat, play queue (session only)), next/prev
  loudness.rs        on `job::Job`: decodes whole library files and stores what it measures, one file at a time
  m3u.rs             parse/write M3U/M3U8 (#EXTM3U/#EXTINF, relative paths)
  mpris.rs           thread: mpris-server Player, zbus::block_on, `MprisAction` sender + async_channel updates, desktop notification on track change (org.freedesktop.Notifications)
  shortcuts.rs       key map -> Action
  signals.rs         SIGTERM, SIGINT, SIGHUP close the window like Quit
  ui/mod.rs          layout root: main / eq / playlist stack, library panel at the right or in the playlist's place
  ui/main_panel.rs   title strip, digits, marquee, spectrum, kbps/kHz, seek, vol/bal, transport, toggles
  ui/widgets.rs      custom painters: lcd, digits (seven-segment LCD), marquee, spectrum, scope, led_toggle, button, bar, small_label
  ui/eq_panel.rs     ON/AUTO, preamp + 10 vertical sliders, presets ComboBox, save/delete preset
  ui/playlist_panel.rs tabs, list, ADD/REM/SEL/MISC/LIST menus, drag-drop, dbl-click
  ui/dialog_frame.rs the frame every dialog uses: modal with width and title, scrolled body, shared controls
  ui/confirm_dialog.rs confirm modal for deleting a playlist and clearing a non-empty one
  ui/tag_dialog.rs   "Edit tags…" for several files (selection or group menu of the library): the paths fixed at the opening, ticked fields, the `tag-read` job, confirmation, progress with Stop, report
  ui/info_dialog.rs  File info modal (Alt+3, row menus, Source row, Edit with Save through `write_tags`, Copy path and Open folder) over a cloned Track; second CoverTexture
  ui/library_panel.rs search, rescan + progress, Artist > Album > Track tree, add to playlist
  ui/library_select.rs library row selection: stable keys, anchor, cursor, double-click snapshot
  ui/jobs_dialog.rs  Downloads modal: rows newest first, Cancel, Retry, Clear, tool versions
  ui/about_dialog.rs About modal: version, licence, project link, tool versions, main keys
  ui/jump_dialog.rs  J or the search button by the tabs: filter current playlist, count all hits, show the first 200; Enter plays
  ui/search.rs       search terms shared by the jump dialog and the library panel
  ui/prompt_dialog.rs text prompt modal, one dialog for every `PromptKind`
  ui/settings.rs     Ctrl+P Modal: section list (Library + clear cover cache, Playback + video toggle, Audio + output device, Appearance + show cover + visualization + interface scale + double size, Downloads), one fn per section
```

## Threading

| Thread | Role | Communication |
|---|---|---|
| UI (eframe) | drains engine `Event`, `VideoEvent`, job `Poll`s (`ScanEvent`, `AddEvent`, `DownloadEvent`, `LoudnessEvent`, `TagEvent`, `Upserted`, `Probed`, `DeadPaths`), `MprisAction`, the theme-watch signal, dialog `Picked`, cover results, the default sink name; sends `Command`, `MprisUpdate` | crossbeam-channel, `async_channel` for mpris |
| `signals` | waits for the first signal | flag + repaint to `App::logic` |
| `audio-engine` | `recv_timeout(2-5ms)` loop, has the file's thread decode, resample, push to `rtrb::Producer<f32>` | sends `Event` + `ctx.request_repaint()` |
| `track-open` | one per picked file (`Load`, `Resume`, Play after Stop): opens the decoder, then stays with its file: it decodes, seeks and closes it. A pick with no answer after 10 s is reported; with 8 opens waiting, a folder that has one of them gets no other | returns it with the id of the pick |
| `prefetch` | one per `PrefetchNext`: opens the decoder, under the same limit of 8, then stays with its file like `track-open` | returns it with its generation |
| `track-reopen` | one per reopen in the gapless window: opens the predecessor and seeks it, hands it to the engine and then serves it like `track-open` | returns it with the position reached |
| cpal callback | `rtrb::Consumer` -> DSP -> out; spectrum tap `rtrb::Producer` (cap 8192, drop if full) | reads `Arc<Shared>` atomics only; no locks/alloc/log |
| `audio-close` | drops an old stream, bounded wait | none |
| `sink-watch` | polls the pulse server's default sink every second while active | sends the name over crossbeam + repaint; the UI reads it (`SinkWatch::latest`) and calls `AudioHandle::follow_sink`, which reopens the output on the UI thread and queues the notice that `AudioHandle::tick` returns |
| `sink-watch-deadline` | watchdog per connect handshake, those of `sink-watch` and `sink-pin`: shuts the socket down when it overruns | expiry flag returned through `join` |
| `sink-pin` | one per named PulseAudio output: subscribes to server and sink-input events and moves our stream back to its sink until it stays; leaves a mixer move alone; ends on any pulse error or when the output is dropped, and closes its connections then | two server connections of its own, one for events and one for requests (`MoveSinkInput`) |
| `library-scan` | job for a `ScanRequest::{Full, Paths}`; own rusqlite Connection, WAL, 200-row transactions | `ScanEvent::{Progress, Done(Vec<Track>, walk errors), Error}` |
| `loudness` | job; decodes library files one at a time at nice 19 and stores what it measures; own rusqlite Connection; cancel acts between two packets | `LoudnessEvent::{Progress, Done}` |
| `tag-write` | job; one run at a time writes tags file by file, takes each into the database (own rusqlite Connection) and loads the library at the end; cancel acts between two files | `TagEvent::{File, Done}` |
| `playlist-add` | job; expands files, folders and M3U lists | `AddEvent` |
| `remove-dead` | job; checks which files of a list are gone | `DeadPaths` |
| `download` | job; yt-dlp child in its own process group, two pipe reader threads | `DownloadEvent` via `job::Sink` |
| `library-upsert` | job; upserts downloaded tracks into the DB and reloads the library | `Upserted` |
| `tool-probe` | one job per tool; asks `yt-dlp` and `ffmpeg` for their version, 5 s limit, and mpv through libmpv, no limit; the two programs are killed on exit | `Probed` |
| `khz-probe` | job, one per path; checks whether a file has video (`tags::has_video`); a request waits only for the probe of its own path, or for a free place when 5 are unanswered; after the deadline that path plays as audio and the thread is left waiting; at most 5 are unanswered in all, those of files no longer wanted included | `Probed` |
| `cover` | cover lookup for the started track | result channel + repaint |
| `cover-decode` | decodes the cover image | result channel + repaint |
| `file-dialog` | portal file and folder pickers (`rfd`) | `Picked` |
| `mpv-events` | long-lived, not a job; mpv event loop | `VideoEvent` over crossbeam + repaint |
| `mpv-close` | closes an mpv core, bounded wait; left waiting while mpv is stuck | none |
| `hypr-raise` | short-lived Hyprland focus request | none |
| `mpris` | `zbus::block_on(zip(player.run(), update_loop))` | sends `MprisAction`; receives `async_channel::Receiver<MprisUpdate>` |
| `theme-watch` | notify callback, debounce | `crossbeam_channel::bounded::<()>(1)` + repaint |
| `library-watch` | owns the watcher of the library folders and all its file system calls; hands over after 2 s of quiet, at the latest after 60 s; ends when the app drops the `LibraryWatcher` | `WatchEvent::{Ready, Changed, Overflow, Limited}` + repaint; new roots come in over a channel |

Unnamed helper threads are the download pipe readers (`src/download.rs`) and the `fc-match` stdout reader (`src/fonts.rs`).

Ring buffer: stereo interleaved f32 at output rate, ~300 ms capacity. Engine upmixes mono / downmixes >2ch before push. AAC (LC only, no HE-AAC) and Opus decode with one or two channels; more are refused.

## Audio engine

```rust
pub type LoadToken = u64;
pub enum SpeedMode { Varispeed, Tempo }
pub enum Command { Load { path, play, gain, token }, Resume { path, at, gain, token }, Play, Pause, Stop,
                   Seek(Duration), SeekRelMs(i64), PrefetchNext(Option<(PathBuf, ReplayGain, LoadToken)>),
                   SetOutput { ring, rate, generation }, SetSpeed(f32), SetSpeedMode(SpeedMode),
                   Shutdown }
pub enum Event { Loaded { info, token }, Advanced { info, token }, StateChanged(PlayerState),
                 TrackEnded { token }, Seeked { pos, token },
                 LoadFailed { path, msg, play, token }, Error { path, msg } }
```
- Tokens: the app assigns them in `src/app/transport.rs` (`LoadTokens`); the engine only stores and echoes them. The app drops `Loaded`, `LoadFailed`, `TrackEnded` and `Seeked` whose token is not current, and `Advanced` whose token is not the announced successor's.
- Position read by UI from `position_frames / out_rate` each frame (no events).
- States: Stopped / Playing / Paused. Pause = stop pushing; callback outputs silence when ring empty, stream never paused.
- Seek: `reader.seek(SeekMode::Accurate, SeekTo::Timestamp{..})` to one lead before the target, `decoder.reset()`, resampler reset, set `flush` flag, wait (<=120 ms) for callback to drain ring, set `position_frames`, the decoder drops the frames up to the target, so the first frame it gives is the one at the returned position (`Timing` in `decoder.rs` places the packets; position 0 of an Opus file is its first sample after the pre-skip). The lead is decoded and dropped while the codec settles: 0.2 s for MP3 and AAC, 0.4 s for Opus, which needs longer to come back to the straight decode, and 2.5 s for MPEG audio below 32 kHz, where a frame can take its bits from many frames back. In WebM and MKV each seek opens the file anew and sends the new reader 33,767 of the file's ticks (34 s at the usual 1 ms) before the lead (near the start it reads from the start), as symphonia's mkv reader gives wrong packet times after a seek and keeps old packets. The seek runs on the file's thread and the engine waits 50 ms for it. A later answer is applied when it comes; until then the ring plays on and a failed seek still changes nothing. A seek after the ring was dropped (speed, mode or output change, start position) that is late moves the clock to the target at once, and back to the decoder position if it fails.
- Load: the engine silences the old track, opens the file on a `track-open` thread and goes on handling commands; only the newest pick's answer is used, and `Stop` drops the pick. Until the answer, `Play`, `Pause`, `Seek` and `SeekRelMs` set the state and position the file opens with; speed and output changes apply as usual, and `PrefetchNext` sets or drops the pick's successor. A file that fails with an error is skipped if it was asked to play; one with no answer after 10 s sends `LoadFailed` with `play: false`, so playback stops and its successor is dropped. At most 8 open threads can be stuck, plus one per further folder; a held-back pick starts when one returns, a held-back successor is not prefetched.
- A read, seek or reopen that does not return: the engine waits 50 ms on the spot, then goes on and takes the late answer as a wake-up. What was decoded keeps playing, then there is silence and the state stays `Playing`; there is no `TrackEnded` and no gapless switch; while a reopen is out, the successor's mark is not announced either. `Load`, `Resume`, `Stop`, `Pause` and `Shutdown` act at once; seeks (the newest target, a relative one counted from the target that is out), `Play` while playing, prefetches and speed and output changes wait for the answer, and a pick applies the held speed and output. After 10 s without an answer `LoadFailed` with `play: false` reports the file and playback stops. A thread still stuck in an open, a read, a seek or a close counts toward the limit of 8. When the reopen of a predecessor gets no answer, playback stops although the successor would play.
- Gapless gate: `App::refresh_prefetch` sends `PrefetchNext(None)` when `gapless` is off or stop-after-current is armed. Sleep timer: `Shared::sleep_gain` is multiplied into the volume target in the callback and into mpv's volume (`mpv_sleep_volume`); 10 s fade, then Pause, then 1.0.
- Video speed mode: mpv stretches, not our engine; in Tempo at a speed other than 1.0 the player adds mpv's `rubberband` filter under the label `@khz-tempo` where libmpv has it (else mpv's default stretches), and removes only that label.
- ReplayGain: each `Current` keeps its track's raw `ReplayGain` (sent with `Load`, `Resume`, `PrefetchNext`). The gain sent is `Track::gain`: the file's own values or, when the file has no gain, the measured ones, never a mix; the untagged gain is for tracks with neither. A measured gain (`loudness.rs`) is -18 LUFS minus the integrated loudness of what the decoder gives (ReplayGain 2; a mono file as one channel, more than two after the downmix), its peak the largest absolute sample. An album (`Track::album_key`, the grouping of the library tree) has one gain from the loudness of all its files together and the largest of their peaks; videos, unreadable and undecodable members are left out, as is a file whose version is not the one the library has read (its row gets no album values, so it asks again after the next scan), and a track without an album tag has no album gain. An album is measured whole, and only when a member without gain tags has no fresh row, or one with a peak and no track gain, or one with a track gain and no album gain; its rows are stored in one transaction, without the members that changed meanwhile. `fill` computes `Shared::rg_factor` (mode, preamp, untagged gain from atomics) per iteration and the speed chain (`audio/chain.rs`) applies it once per frame, in both modes to the decoded frames, before the resampler or stretcher, so a gapless successor's gain starts at the join, smoothed over the resampler's filter (a few ms). A settings change is heard, in varispeed, after about 0.3 s (the ring buffer draining); in Tempo, only after the ring buffer and the audio already inside the stretcher, which still has the old gain, have played. Auto resolves to album/track in the App from the shuffle flag.
- Gapless: `PrefetchNext` opens the successor on a `prefetch` thread. At EOF the engine swaps decoders without a flush and queues a transition. `Advanced { info, token }` is sent when the successor's first frame is heard (the callback's consumed mark). `TrackEnded` is sent only when nothing follows. Inside the window before the swap is heard, `Seek`, `SeekRelMs` and `Play` (while playing) reopen the predecessor and seek it on a `track-reopen` thread, and only then make it current and announce the successor again (only if the reopen succeeds; otherwise, also when the limit of stuck threads allows its folder no further open, `seek` advances to the successor), so the seek lands in the audible track (`Seeked` carries the predecessor's token); a failed seek of the reopened predecessor changes nothing, the successor follows at its mark; `PrefetchNext(None)` revokes the successor, the callback stops at the mark (`Shared::play_until`) and the leftover is flushed at `TrackEnded`, so the predecessor ends with `TrackEnded` and no `Advanced`. A revoke that arrives after the callback has passed the mark leaves the successor playing and `Advanced` follows; commit and revoke meet in one compare-exchange on `Shared::play_until`. Speed, speed-mode and output changes keep the prefetched successor.
- symphonia 0.6 API: `probe(&hint, mss, fmt_opts, meta_opts)`, `default_track(TrackType::Audio)`, `codec_params.audio()`, `make_audio_decoder`, `next_packet -> Result<Option<Packet>>`, `decode -> GenericAudioBufferRef`, `copy_to_vec_interleaved`. `enable_gapless: true`.
- cpal 0.18 API: `default_output_config()` (expect 48000), force 2 ch, `BufferSize::Fixed(1024)` with Default fallback, request f32 else iterate `supported_output_configs`; `build_output_stream(config, cb, err, None)`, `stream.start()`.
- cpal host: `cpal::default_host()` (PulseAudio via the pure-Rust `pulseaudio` crate, ALSA fallback; init timeout 2 s, so `reopen` can block the UI for up to 2 s while the server is gone). The host is logged on every open. `output_device` (`DeviceId` string) is resolved against `output_devices()` of the current host on every open; an unknown id or one of another host opens the default with a warning and a toast. A settings change reopens through `App::switch_output`, which calls `AudioHandle::switch_output`; the loss retry, the sink follow and this switch share one reopen inside the handle, reported through `AudioHandle::tick`.
- rubato 5: `Fft::<f32>::new(in_rate, out_rate, 1024, 2, FixedSync::Input)` with interleaved adapters; accumulate 1024-frame input chunks; reset on seek. Fallback: reopen stream at track rate.

### EQ (`audio/dsp.rs`)
Bands Hz `[60,170,310,600,1000,3000,6000,12000,14000,16000]`, ±12 dB, Q = 1.2, clamp f0 to `min(f, out_rate*0.45)`. RBJ peaking:
```
A = 10^(g/40); w0 = 2πf0/fs; α = sin(w0)/(2Q)
b0 = 1+αA   b1 = -2cos(w0)   b2 = 1-αA
a0 = 1+α/A  a1 = -2cos(w0)   a2 = 1-α/A   (normalize by a0)
```
Transposed DF2 per channel. Smoothing: every 64 frames `cur += (target-cur)*0.15`, recompute coeffs when `|Δ|>0.01`. Preamp linear, smoothed. Volume: 50 dB taper, `g = 10^(50(v-1)/20)`, 0 at `v = 0`; balance `l = vol*min(1,1-bal)`, `r = vol*min(1,1+bal)`.

Presets: XMMS/Audacious Winamp table (±20 scale) × 0.6 → ±12: Classical, Club, Dance, Full Bass, Full Bass & Treble, Full Treble, Laptop Speakers/Headphones, Large Hall, Live, Party, Pop, Reggae, Rock, Ska, Soft, Soft Rock, Techno (values as in agent table, e.g. Rock `8 4.8 -5.6 -8 -3.2 4 8.8 11.2 11.2 11.2`). User presets → `~/.config/khz-player/eq_presets.toml` `[[preset]] name, preamp, bands=[..10]`.

### Spectrum (`audio/spectrum.rs`, UI thread)
Drain tap into rolling 2048-sample buffer; Hann; realfft; 20 log bands 50 Hz–16 kHz (`f_k = 50*(320)^(k/20)`), max magnitude per band; dB `[-60,0] → [0,1]`; divide by `vol_lin` (floor 0.05) before dB; fall 0.08/frame, peak hold 15 frames then 0.02/frame; `request_repaint_after(1/animation_fps)` while playing (default 30).

## UI layout (logical points, Winamp 275×116 ≈ ×2)

```
Main 560×206 (always)
  title strip 560×20 "kHz" + [download] + version + [gear][_][x]; drag -> ViewportCommand::StartDrag, click on the version -> About, close -> Close
  [digits 180×60 "-02:34"] [marquee 340×20 title]
                           [spectrum 340×60, 20 bars | scope | off; click cycles]
  [kbps][kHz] [mono/stereo LED]  vol 220  bal 100
  [seek 540×12]
  [|<][>][||][■][>|] [open]   [shuffle][repeat] [EQ][PL]
EQ 560×200 (toggle Alt+G / EQ): [ON][AUTO] preamp vslider | 10 vsliders | Presets ComboBox
Playlist 560×fill min 200, more at large playlist text (toggle Alt+E / PL): tabs [Default][Rock][+] scrolling left of the search button (jump dialog) at the right end; ScrollArea rows
  "1. Artist - Title   3:45" (a long title ends in "…"); [ADD v][REM v][SEL v][MISC v][LIST v]  total
Library right panel 420, or below the player and equalizer in the playlist's place (Alt+L): search, rescan + ProgressBar, Artist > Album > Track tree (when empty: a hint with buttons)
```
The library stands below the player, in the playlist's place, while it is on and the window is narrower than `MAIN_W` (560 points), or narrower than `MAIN_W` + `LIBRARY_MIN_W` (820 points) and there is room for it below the player and equalizer (`in_place_h`: their height plus 200), the window's sizes rounded to whole points first; `ui::library_in_place` computes this each frame from the config and the window's size. In a lower window it stays at the right from 560 points on. In a window narrower than `MAIN_W` and lower than `MAIN_H` + `EQ_H` + `PLAYLIST_MIN_H` (606 points) the library takes the equalizer's place too (`ui::library_in_eq_place`): the equalizer is not painted and its light is off, and Alt+G and the EQ switch close the library to show the equalizer. In the playlist's place the playlist is not painted and takes no keys, though it keeps its focus flag for a wider window; a click or Ctrl+F gives the library the keys, as at the right. Nothing is saved by it: the panel switches and the saved sizes stay as they are. PL and Alt+E then close the library and turn the playlist on; the PL light is off meanwhile.
While a file takes longer than 300 ms to open, the title line reads `Opening:` and its name, and time, kbps, kHz and the seek bar are blank and inert.
Viewport: `with_inner_size(size).with_min_inner_size(min).with_decorations(false).with_app_id("khz-player")`. `size` comes from `window_size(cfg)` (the saved `[window]` w/h/library_w, else the `ui/mod.rs` constants; with the library shown its part is `library_shown`, when saved, but not more than `library_w`), `min` is always `MAIN_W`×`MAIN_H`, and `app::initial_viewport` multiplies both by the zoom.
Zoom: `app::zoom` = `ui_scale` (Settings, Appearance; 0.75 to 2.0 in steps of 0.05, applied on release) times 2.0 with double size (Ctrl+D); Ctrl+0 returns to scale 1 with double size off; keyboard zoom off. `App::sync_zoom` applies a change. Sizes are saved in 1x points. The player's width is saved as shown; `library_shown` is saved only when the library had less room than its chosen width, and nothing about the width is saved where the player would be narrower than 560 (always so while the library stands in the playlist's place). `app::initial_viewport` multiplies the creation sizes (`main.rs` only calls it), while viewport commands take points. A size the window took by itself after a start, a zoom change or a panel toggle (tiled, clamped, rounded to whole pixels) is held and not saved until the user changes that axis or drags the library edge. For 2 s after a start (`start_hold`) every size counts as one of these, also when an earlier frame had the requested one: some compositors send the size of the tile only after the first frame. The library's width is pinned while the window settles after a start or a zoom change, not after a panel switch. No size above the monitor is requested; where the monitor keeps the window under 820 points wide with the library on, the request is high enough for the library below the player, as far as the monitor allows. When the shown panels do not fit at a zoom above 1, a notice and a line in Settings say so; a library in the place of a hidden playlist needs only the player's width. A panel switch or a playlist text size in a window narrower than 560 points asks for the width the window has (`App::narrow_w`, taken at the switch while the window is not settling) instead of the saved one; that width is not saved, and a zoom change drops it. The minimum inner size is only a hint: a tiling compositor ignores it, and a compositor may give a floating window less as well.
Playlist text: `playlist_text_size` (Settings, Appearance; 9 to 24 points in steps of 1, applied at once; Reset returns to 12) sets the text size of the playlist, its menus and its prompts: row height, fonts, page size, scroll targets and drag edge zone of the list (`RowMetrics`; the number column is as wide as the digits and the dot plus one text size, and the ghosts of removed rows keep the width of the list they left), and the tabs, footer and empty hint, which scale by size / 12 (`scale_style`). Its tab, row and footer menus and its tooltips scale the same way, inside their content only (`scaled_menu`, `scaled_hover`; the window's style never changes), and above size 12 a menu higher than the window scrolls. The prompts for New, Rename, Type a path, Import, Export and Download scale too, their width 420 times size / 12 but no more than the window less 32 (never under 420). "Save EQ preset as", File info, Downloads, the file pickers and the delete and clear confirmations keep their normal size. Above size 12 the footer takes a second row for the totals and the selection when the widest line the list can show (every track selected, plus the download label) does not fit right of the menus (`footer_rows`); the selection, the "adding…" note and download progress never change the number of rows. The download label is then at the right of the first row, or with the totals when it does not fit there. A window so low that the list would get less than 40 points keeps one row. Zoom multiplies it. A size change keeps the cursor row, else the current track's row, in view if it was in view, otherwise the top row stays on top. The playlist's least height (`playlist_panel::min_height`) is 200 up to size 15, then room for five rows, tabs and two footer rows, 312 at 24; a lower window grows without replacing the saved height and shrinks back with the text.

Rows (playlist and library): `Theme::row_fill` gives each row at most one fill, first match wins: selected (`selection`), hovered (`row_hover`), current track (`row_current`), odd index (`row_alt`), none; `widgets::row_ground` paints it over the list background (`bg_darker` in the playlist, `bg` in the library) and returns the resulting ground. The cursor outline is painted on top. Parity comes from the row's index in the list (in the library the line of the open tree, group headers included), not from its place in view, so a stripe stays on its row while scrolling. A selected row does not change under the pointer. Every text colour on a row goes through `Theme::readable` against that ground: names to at least 4.5:1; numbers, durations, queue tags, arrows, greyed names and the cursor outline to at least 3:1. A colour that already passes is unchanged. The current track of the playing list also has an accent bar at the left edge, a quarter of the text size wide, and in place of its number a painted mark 0.55 of the text size square: a triangle playing, two bars paused, a square stopped. Both stay when the row is selected or hovered, and are at least 3:1 on its ground. A current row whose file is missing or failed has its name and duration greyed. A title or group name wider than its row is cut with "…" (`widgets::elided`), and only rows in view are laid out. A cut playlist title shows in full in a tooltip, scaled like the others; a cut library title is the first line of the line's tooltip, above the album and path, and a cut group name is its own tooltip. A row or line shows a tooltip only when the pointer reached it by its own movement or the wheel (`widgets::row_tip`), so none appears during a drag or for a row that came under a resting pointer (except a row that returns under it after leaving no row there, such as the last row removed and restored).

Row motion (playlist): after a removal from the shown list (Del, Remove selected, crop, clear, missing files, duplicates) the panel paints every kept row where it was and slides it to its new place in 150 ms, while painted copies of the removed rows in view shrink and fade (`ui::row_motion`, geometry only). If more rows were removed above the view than fit in it, nothing slides and the new rows brighten from 30 % to full. Another edit of a list, undo, a tab switch, a scroll, a text size change, a list height change on a later frame, deleting a list or hiding the playlist ends the effect; a new removal starts from the resting places. A footer that the removal itself shrinks from two rows to one makes the list taller on the first frame, and the effect is made for that height. Only painting moves: clicks, drops and the drop line use the resting places. A repaint is requested only while an effect runs. `row_effects` (Settings, Appearance) turns it off.

Row magnifier (playlist): a key that moves the cursor (arrows, Shift+arrows, Page, Home, End) paints its row a second time over its neighbours, at 1.25 times the font size in whole points and with the height that size gives, moved inside the list at its edges. It stays so for 0.4 s after the last move and returns within 150 ms. A mouse press, a change of the row count or of the cursor, or a list that was not painted in the last pass ends it. It is paint only: hits, drops and row places do not change. The pause needs one wake-up; frames are requested only during the return. `row_effects` turns it off.

Stock egui: Slider (seek/vol/bal/`Slider::vertical()` EQ), Button, SelectableLabel, ComboBox, ScrollArea, CollapsingHeader, TextEdit, menu_button, ProgressBar. Custom paint via `allocate_painter`: `lcd`, `digits` (seven-segment, dim unlit segments), `marquee` (clipped galley, 40 px/s), `spectrum` bars (gradient lo→hi, 2px peak line), `scope`, `led_toggle`, `button`, `bar`, `small_label`. Style: `Visuals::dark()` + overrides, `CornerRadius::ZERO`, tight spacing → flat Winamp look.

Fonts: try `config.font_path`, JetBrainsMono NF, CaskaydiaMono NF, then `fc-match -f '%{file}' monospace`; insert as first in Monospace and Proportional families; `set_fonts` once at startup.

### Theme
```rust
pub struct Theme { bg, bg_dark, bg_darker, panel, frame, text, text_dim, text_bright, digits,
                   accent, selection, selection_text, muted, spectrum_lo, spectrum_hi, peak, warn: Color32, dark: bool, control: Color32,
                   row_alt, row_hover, row_current: Color32 }
```
`row_alt`, `row_hover` and `row_current` are translucent row tints computed when the theme is built, not read from the file: `text`, `text` and `accent`, each made just opaque enough to move both list backgrounds (`bg`, `bg_darker`) by 12, 28 and 44 (Euclidean distance in 8-bit sRGB), at most half opaque. A `selection` closer than 20 to any plain, striped, hovered or current ground is then moved toward `text` until it is not, so the loaded value may differ from the file's. `selection_text` is the colour of text painted on `selection` outside the list rows (hovered buttons and menu entries, selected tabs and other selectables, selected text in a text field): `text_bright` through `Theme::readable` against `selection` over `bg`, at 4.5:1. `control` paints the rails of sliders (`widgets::slider`), the outlines of switches (`led_toggle`), the outlines of the seek, volume and balance bars (`widgets::bar`) and the scroll bar handles of dialogs (`widgets::scroll_body`): `frame`, pushed toward white or black until it has 3:1 on each of `bg`, `bg_dark`, `panel` and `bg_darker`. It is not read from the file. egui paints a resting slider knob like its rail, so `widgets::slider` repaints it in `text`. Text on the accent fill of a pressed or focused button is `bg_darker` through `Theme::readable` at 4.5:1; an accent symbol on `panel` (the + tab, the lit play or pause button) goes through it at 3:1. The control that has the keyboard after Tab is framed by a two-point ring inside its rect (`widgets::focus_ring`), in the accent colour or one that reaches `Theme::MARK_CONTRAST` on each ground under it; egui's own widgets keep their own focus look. `Theme::visuals` sets no `override_text_color`, which would beat the hovered text colour; a label with no selection ground under it that a pressed or focused widget would recolour (checkbox, collapsing header) sets `text` itself.

Omarchy mapping: bg=background, bg_dark=dark_background, bg_darker=darker_background, panel=lighter_background, frame=muted, text=foreground, text_dim=dark_foreground, text_bright=bright_foreground, digits/accent=accent, selection=selection, spectrum_lo=green, spectrum_hi=bright_yellow, peak=light_foreground, warn=red. Parse as `toml::Table`, accept only `#rrggbb[aa]` strings, skip others (e.g. `hyprland_active_border = "rgba(...) 45deg"`), per-role fallback. Winamp fallback: bg `#000000`, panel `#1e2a3a`, frame `#3b4b6b`, text/digits/accent `#00ff00`, selection `#0000c6`, muted `#5a6a8a`, spectrum `#00ff00`→`#ffff00`, peak `#c0c0c0`.

Watch parent `~/.local/state/omarchy/current/` NonRecursive (symlink swapped atomically); re-resolve path on each reload.

### Shortcuts (only when `!ctx.wants_keyboard_input()`)
Z prev, X play, C pause, V stop, B next, Space toggle, L add files (file dialog), J jump dialog, Ctrl+F library search, Ctrl+PgDn / Ctrl+PgUp next / previous playlist, Ctrl+Z bring back the tracks last removed from a playlist or the playlist last deleted, Ctrl+P settings, F1 about, +/= and - vol ±2%, Left/Right ±5 s (tree focused, cursor on a group: close/open it), Up/Down vol ±2% when the playlist is not focused (while focused: Up/Down cursor, Shift extends, PgUp/PgDn page, Home/End ends, Ctrl+Up/Down reorder selected, Delete remove selected, Enter play the cursor row (or first selected), Q queue, Ctrl+A select all; `PLAYLIST_BINDINGS`, consumed first; focus is set by a primary press in the CentralPanel while the playlist is painted there), R repeat cycle Off/All/One, S shuffle, Alt+G EQ (while the library has the equalizer's place, it closes the library and shows the equalizer), Alt+E playlist (while the library stands below the player, it closes the library and shows the playlist), Alt+L library, Alt+3 file info, Ctrl+T elapsed/remaining time, Ctrl+V stop after current (fired on the V release when no plain V press preceded it: egui-winit turns the press into Paste), Ctrl+S sleep timer, Ctrl+D double size, Ctrl+0 interface scale 1 and double size off, Ctrl+L download URL, ] / [ speed ±0.05 (pitch per `speed_mode`), Backspace speed 1.0, Shift+Backspace speed mode, Alt+V raise video window. In the video window mpv gets the keys; `WINDOW_KEYS` (`video/events.rs`) is the table of those sent to the app or ignored. Toggles ignore key repeat (only seek, volume, cursor and block moves repeat).

Shift+F10 (playlist or library tree focused) opens the context menu of the cursor row: in the playlist the cursor row (or first selected), in the tree the cursor line. It selects as a right click on that row would. While this menu is open no shortcut fires; arrows, Tab, Home, End, Enter, Space and Escape act in the menu. A row menu, opened by key or mouse, never scrolls the list behind it. A playlist menu closes when its row is no longer selected, a tree menu when the search changes. A row, tree or footer menu entry with a key shows the key of the binding table (`key_of`) at the right edge of the menu, in the colour of the name (`key_menu::menu_button`); the tree's File info shows none, as Alt+3 there acts on the playlist's track. Each footer menu button has a tooltip that says what its menu holds.

Copy path and Open folder (playlist row menu, File info) act on the row or track they belong to (`App::copy_path`, `App::open_folder`). The path is made absolute; one that is not valid UTF-8 cannot be copied. Folders and links go to `xdg-open` without a shell, from a thread named `opener` that checks that the folder can be listed, waits for the program and sends failures back as messages (`handle_opener`). A failed exit later than 10 seconds after the start is only logged, as some file managers exit with an error when closed.

Ctrl+Z takes from a stack of at most 20 removals, in memory only. An entry holds either rows removed from a list, which it names by number, or a deleted playlist with its place. Entries are never renumbered or dropped when a list is deleted: the deletion is an entry itself and new lists are only appended, so by the time an older entry is on top the lists are numbered as when it was recorded. Removed rows are re-inserted into the list as it is now, never an old copy of the list swapped in, so later additions survive. A deleted list is moved into its entry and back to its old place, and the numbers held by adds, checks, downloads and the playing list move up with it. Deleting the last list pushes an empty "Default"; if that one is still empty, keeps its name and nothing is on its way to it, the restored list takes its place and database row, otherwise it stays behind the restored list. An undone deletion is saved at once. Undo does not change playback, and what the deletion cancelled stays cancelled.

## Persistence

SQLite `~/.local/share/khz-player/library.db`, WAL, `user_version` migrations:
```sql
CREATE TABLE tracks (path TEXT PRIMARY KEY, mtime INTEGER NOT NULL, size INTEGER NOT NULL,
  title TEXT, artist TEXT, album TEXT, album_artist TEXT, track_no INTEGER, disc_no INTEGER,
  year INTEGER, genre TEXT, duration_ms INTEGER, bitrate INTEGER, sample_rate INTEGER,
  channels INTEGER, seen INTEGER NOT NULL DEFAULT 1, rg_track_gain REAL, rg_track_peak REAL,
  rg_album_gain REAL, rg_album_peak REAL, added_at INTEGER);
CREATE TABLE playlists (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, position INTEGER NOT NULL);
CREATE TABLE playlist_items (playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
  position INTEGER NOT NULL, path TEXT NOT NULL, PRIMARY KEY (playlist_id, position));
CREATE TABLE eq_auto (path TEXT PRIMARY KEY, preset TEXT NOT NULL);
CREATE TABLE play_stats (path BLOB PRIMARY KEY, plays INTEGER NOT NULL, last_played INTEGER NOT NULL);
CREATE TABLE library_state (key TEXT PRIMARY KEY, value INTEGER NOT NULL);
CREATE TABLE track_loudness (path BLOB PRIMARY KEY, mtime INTEGER NOT NULL, size INTEGER NOT NULL,
  track_gain_db REAL, track_peak REAL, album_gain_db REAL, album_peak REAL);
```
Scanner: clear `seen`, set per visit, delete `seen=0`. Rows under the written spelling of a folder stay while the config holds that entry, and go with the first full scan after it is written plainly or removed. A walk error with a path (dangling symlink, unreadable folder) keeps the rows at and under that path; one without a path keeps the whole root. A forced scan (Re-read all tags) ignores the stamps. A folder added in Settings is scanned at once, or after the running scan; the rows of a removed folder go with the next scan that finds music. Playlist item metadata resolved from `tracks` by path, else lofty on demand. A full scan holds `scan_open` from its start to its successful end. A scan of paths (`ScanRequest::Paths`) reads only the listed files and folders under a root, walks no root that is not listed, and leaves `scan_open` alone. A missing path takes the rows at and under it along only when the nearest folder above it that still exists, not above the root, reads up to an audio file without error; an emptied listed folder keeps its rows until a full scan. A path seen leaving (`Changes::left`: a file reported as deleted, or a file or folder reported as renamed away; never a root, nor a link to a folder, as what it leads to may only be away) and still missing at the scan takes the rows at and under it along at once, whatever the folders above it hold; rows under a root inside it stay, unless they were seen leaving themselves. An unmount cannot trigger that: the kernel reports no deletion or rename of the files on the drive, and the removal of its folder afterwards is a removed folder, which does not count as seen leaving (the files of a folder deleted with its content are reported one by one). A path is forgotten as seen leaving when something is found after that at it, under it or above it: by the watcher before the hand-over, and in a waiting request by a later report merged into it. For that a report carries every path found on disk since the last one (`Changes::found`), not cut to the top folders, and also when the path is missing again by then or its drive went; a report of a created file or folder, or of one renamed to a path, counts as found whatever is on disk when it is read. A report with only such paths starts no scan. The scan itself keeps the row of every file that is there. A listed audio file that is on disk also takes along the rows of missing files directly in its folder (`NotFound` only, never rows in subfolders, none when the folder or one above it in the root cannot be read), so a refilled folder keeps no old tracks. One scan runs at a time and one request waits, into which later ones are merged: a full scan takes in paths, forced if either was, and more than 1000 paths become a full scan. A folder list changed during a scan brings a full scan after it, also when only paths wait. A quiet scan (`App::request_scan`) shows only its failures; Rescan during one queues a visible scan, as does a merge with any visible request. A scan that found no change leaves the library and the selection in it as they are. After every scan, and after the library reload that follows an upsert, the playlist entries are refreshed from the library, as an entry can be older than it (M3U import with the drive away, undo, a download); a playing track that stays the same is not published again. The exception is a file whose own upsert waits or runs: the library still has its older row, so its entries and the playing track stay until that upsert has ended. The end of a loudness measurement that stored a value, or whose job was lost, owes the same reload as an upsert; a reload that was owed is not paid by one that could have read the database earlier. The library watcher asks for quiet scans: of the paths it reports, and a full one when its events were lost (`Overflow`); it also gets every change of `library_roots`, and the folder added is scanned by the pick alone. It does not hand over a mount point that went away and whose folder is missing too, nor any missing path at, under or above it, so a drive that is away keeps its rows. A scan deletes only `tracks` rows, so measured loudness (`track_loudness`) stays. The EQ choices (`eq_auto`) are keyed by path and stay, so music that was away has them again; only choosing no preset or deleting the preset removes them.
Schema v6 adds ReplayGain columns (filled from the `REPLAYGAIN_*` tags, NULL when absent or unparsable) and sets `mtime = -1`. -1 matches no file stamp, so the start (`App::start_library`, `needs_rescan`) runs one background rescan that re-reads every row. A start makes exactly one scan: an unfinished one (`scan_open`, with its force flag) or the one `needs_rescan` asks for, at once and visible, even with `watch_library` off; else, with it on, a quiet full scan at the watcher's `Ready` or after 10 s. A full scan asked for before that takes its place. A build older than the DB schema refuses to open it.
Schema v7 adds `added_at` (filled from `mtime` for rows with a real stamp), used by the Added sort.
Schema v8 adds `play_stats` (plays and the unix time of the last one, by path) and `library_state` (`scan_open`: a full scan that did not end, its value the force flag). Like `eq_auto` they have no tie to `tracks`: no scan or migration deletes from `play_stats`.
Schema v9 adds `track_loudness`: the ReplayGain values the player measured, by path, apart from the tag values in `tracks`, with the `(mtime, size)` of the measured file. A row counts only while that pair equals the one of the `tracks` row; a stale row stays until the file is measured again. A row without a track gain and without a track peak means that none could be measured (silence, shorter than 400 ms, cannot be decoded); in an album such a row can still hold the album gain and peak, so that the track plays at the level of its album. A track peak without a track gain is an unfinished row and is measured again. No scan, prune, re-read or upsert touches the table. After the player writes tags, `db::tags_written` updates the `tracks` row when there is one, and moves a loudness row of the old stamp to the new one, dropping its album gain and peak when the album key (album artist or artist, and album) changed or there was no library row. `SCHEMA_VERSION` is 9.

Writing tags (`library/tag_write.rs`) never changes a file in place. In order: resolve symlinks, so a link stays and its target is replaced; refuse what is not a regular file, has a second hard link, or is not writable, itself or its folder; copy into the same folder as `.khz-tag-<pid>-<n>.tmp`, created new with mode 0600; edit the copy; give it the owner, group, mode and extended attributes (ACLs are among them) of the original, or refuse; check the copy against the original; sync it; refuse if the device, inode, size, mtime or ctime of the original is no longer what it was before the copy, or if the name of the copy no longer names the file that was written; rename over the original; sync the folder, where a failure is only logged. An error or a refusal before the rename leaves the original as it was and removes the copy. After a kill the copy stays. Inode flags, creation time and shared extents are not carried over, and a write by another program between that last comparison and the rename is lost.

The check of the copy compares: the audio packets of every track, one by one, with their times and trims, and the codec set-up and length of the tracks; every byte outside the tag, and the chain of pages of an Ogg file and the chunk offsets of an MP4 file, as equal packets alone do not show a lost last page, nor equal bytes alone a broken offset; every item and picture of the tag, listed from the raw bytes, where only the edited fields differ (and the vendor string of a FLAC file, which goes with its comment block when the last comment is cleared); and what the player reads of the copy. Refused are: files that are damaged, truncated or fragmented; MP4 files with a `saio` or `iloc` box in the parts that are listed, as their file offsets are not moved; bytes behind the tag in the ID3 chunk of a WAV or AIFF file or behind the comments of a FLAC comment block, unless they are zero padding (a Vorbis comment packet may hold its one framing byte and zeros); a gap in the page numbers of an Ogg file; tags that cannot be kept as they are (two frames that only one may be, empty or broken entries, compressed or encrypted frames); chained Ogg; video; `.webm`; FLAC or Speex in `.oga`; Opus or FLAC under the name `.ogg`, and any content that the extension does not name; MP1 at 44.1 kHz; an AAC file without an ID3v2 tag whose estimated duration would change with one.

`write` sets or clears title, artist, album, album artist, genre, year and track number in MP3, MP2, MP1, AAC, WAV, AIFF, FLAC, Ogg Vorbis, Opus (also in `.oga`, as Vorbis) and MP4, when the content is what the extension says, has no video and is not a chained Ogg. An ID3v2.2 or 2.3 tag is written as 2.3, or as 2.4 when it holds a frame only 2.4 has; a file without the tag of its format gets one holding what the shown tag held.

The app writes tags only through `App::write_tags` (`app/tag_edit.rs`): a queue of runs and one job, `tag-write`, which writes the files of a run in their order and calls `db::tags_written` after each; one failure does not stop the others. `write_tags` returns the run's `TagRunId`; its progress (`tag_run`, `tag_run_waits`), cancel (`cancel_tag_run`, which lets the file in work end) and report (`take_tag_report`) go by that id, so a window never sees or stops another's run, and the report of a forgotten run (`forget_tag_run`) is not kept. There is no undo. Video, WebM, missing, read-only, hard-linked and unsupported files fail with their reason. The "Edit tags…" window writes exactly the `TagEdit` its confirmation shows, to the paths taken when it opened; it reads the present values in the `tag-read` job, never on the UI thread. Scans, upserts and tag runs never overlap: a run starts only when no scan and no upsert are active, and while a run is active or waits, a scan is queued and an upsert or owed reload is held, so a waiting run goes before them. A measurement may overlap. At the end of a run the library is loaded once from the database, and playlists, the playing track, window title and MPRIS follow; files outside the library, or whose row could not be written, are followed in the playlists from what was read from the file. Tracks read before a write, in a pending upsert or a running add job, are replaced by the written ones. The playing track is not loaded again. Closing the player drops waiting runs and lets the file in work end, for 5 s at most.

A play is counted by `app/stats.rs` for both players. Heard is the union of the track positions played while the state is `Playing`; a session counts once, when that reaches half the length or 240 s (240 s without a length). A step of the position counts when it goes forward by no more than the time since the last step times the speed, plus what is left of an allowance of 1 s that belongs to the session and refills only with time played; any other step is a jump, as is every seek. At a natural end the rest up to the length counts under the same rule. A session belongs to a started track. It goes on when the player starts the same file itself: a gapless successor, or a start for which `Listening::continues` is set, which `on_track_end` (repeat) and turning video off or on do; `skip_failed` leaves the flag as it found it, and `play_index`, `t_stop` and Play after a stop clear it. Previous or Play on a playing track is a seek.

The library views Recently added, Recently played, Most played and Never played are flat lists from `views::members`, which limits all but Never played to 200 before the search, so a search looks inside the view. A new `play_stats_gen` rebuilds the tree only in the last three, and the scroll offset, the selection and the cursor stay. A new view of these four opens at its top. A new `library_gen` keeps the selection too: `refresh` moves the track keys to the new indices by path (`Selection::remap`), drops the gone tracks from the selection, cursor and anchor. Group keys are ids: those of the built view whose group is not in its tree of the whole library leave too (a group the search hides stays), and those of another view are checked when that view is next built, so a group whose artist or album was edited is no longer selected.

Paths from outside are made absolute and plain by text: `.` and `..` are removed and links are not followed, so `..` after a linked folder is the folder that holds the link.

`~/.config/khz-player/config.toml`, in struct order: `library_roots`, `watch_library` (default true), `font_path`, `volume` (0-1, default 0.8), `balance` (-1..1, default 0), `shuffle`, `repeat` (off|all|one), `last_playlist`, `last_track_index`, `last_position_ms`, `show_eq` and `show_playlist` (default true), `show_library`, `time_remaining`, `follow_omarchy_theme` (default true), `animation_fps` (10-60, default 30), `gapless` (default true), `speed` (0.5-2.0, step 0.05, default 1.0), `speed_mode` (varispeed|tempo, default varispeed), `sleep_minutes` (1-480, default 30), `notify_track_change`, `show_cover`, `visualization` (bars|scope|off, default bars), `library_view` (artist-album|album-list|folder-tree|track-list|genre-artist-album|recently-added|recently-played|most-played|never-played, default artist-album), `library_sort` (artist|title|album|duration|added, default artist), `library_sort_desc`, `ui_scale` (0.75-2.0, default 1.0), `playlist_text_size` (9-24, default 12), `row_effects` (default true), `double_size`, `output_device` (default: system default), `[eq] enabled, auto, preamp, bands[10], preset` (gains within ±12 dB), `[replaygain] mode (off|track|album|auto, default off), preamp_db (±15), untagged_db (±15)`, `[window] w h library_w library_shown` (`version`, `window.x`, `window.y` from older files are accepted silently and dropped on the next save), `[download] folder, keep_video, max_height (144-4320, default 1080), playlist`, `[video] enabled` (default true). `max_height` limits the smaller side of the picture ("1080p"), so a portrait video may be 1080x1920; when everything is bigger, the smallest is taken. Relative `library_roots` and `[download] folder` count from the home folder, whatever the current folder is, and the text is not rewritten. Save debounced 1 s + on exit.

## Phases (each ends runnable)

1. **Skeleton + theme + fonts**: Cargo.toml, main/app/config/theme/theme_watch/fonts, static ui/mod.rs with all panels and dummy values, title strip drag/close.
2. **Audio one file**: audio/{shared,decoder,resample,output,engine,mod}; open-path TextEdit + L (removed in 0.3.0; L opens the file dialog); play/pause/stop/seek; digits; kbps/kHz.
3. **Playlist**: playlist.rs, m3u.rs, db.rs (playlist tables), playlist_panel; prev/next/shuffle/repeat; gapless prefetch; auto-advance; drag-drop (`i.raw.dropped_files`); tabs CRUD; M3U import/export; persist.
4. **EQ**: dsp.rs, eq_presets.rs, eq_panel, DspParams atomics.
5. **Spectrum + marquee**: spectrum.rs, callback tap, widgets.
6. **Library + SQLite scan**: scanner/tags/db tracks table, library_panel, progress, incremental rescan, search, add to playlist.
7. **MPRIS**: mpris.rs.
8. **Polish**: remaining shortcuts, J dialog, window/volume persistence, EQ AUTO, time-remaining toggle, error toasts, optional `rfd`, clippy `-D warnings`, release build.

## Verification

- P1: `cargo run` opens window on Hyprland with Nerd Font and osaka-jade colors; switch theme via Omarchy theme menu → recolors in ~0.3 s without restart; temporarily break `colors.toml` → green Winamp fallback. `RUST_LOG=khz_player=debug`.
- P2: `cargo run -- "$HOME/Music/Nero - Satisfy.mp3"` plays; seek lands within ~0.1 s, no click; pause/resume exact; flac + m4a play; pitch matches `mpv` (resampler 44.1k→48k correct); `pw-top` shows stream.
- P3: drop a dir from file manager → tracks appear (if Wayland DnD fails in winit, fall back to typed path / library add; note it); dbl-click plays; B/Z navigate; two album tracks back-to-back without gap; export M3U, restart, playlist restored; `mpv --playlist=x.m3u` reads it.
- P4: toggle ON audible; fast slider drags no clicks; Full Bass obviously bassy; save user preset, restart, present; preamp -12 quieter.
- P5: bars move, fall smoothly, peaks hold; stop → decay to zero; CPU < 5% while playing.
- P6: first scan of ~1218 files finishes in seconds with progress; `sqlite3 ~/.local/share/khz-player/library.db 'select count(*) from tracks'`; touch one mp3 → rescan updates only it; delete file → row gone; search filters live.
- P7: `busctl --user list | grep mpris` shows `org.mpris.MediaPlayer2.khz-player`; `busctl --user call ... PlayPause`; install `playerctl` (`sudo pacman -S playerctl`) → `playerctl -p khz-player status|metadata|next`; waybar mpris + media keys work.
- P8: `cargo clippy -- -D warnings`, `cargo build --release`.

## Risks / gotchas

- Wayland drag-and-drop in winit may be unsupported on Hyprland; don't block on it.
- Hyprland tiling ignores `InnerSize`; document float rule `^(khz-player)$`.
- cpal 0.18 and symphonia 0.6 have breaking API changes vs older examples; verify against `cargo doc`.
- Realtime callback: no Mutex/alloc/logging; flush must happen in callback, not engine.
- `mpris-server` Player is `!Send` → dedicated thread; 0.10 docs.rs build failed, pin 0.9 if needed.
- rusqlite bundled compiles SQLite C once (~30–60 s). First dev build several minutes.
- Winamp preset tables published in ±20 scale → ×0.6.
- Theme `theme` is a symlink swapped on switch → watch parent dir, re-resolve.
