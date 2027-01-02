use super::playlists::{ScanAsk, keep_length, refresh_entries};
use super::*;
use crate::audio::OutputNotice;
use crate::config::is_blank;
use crate::library::art;
use crate::loudness::LoudnessReport;
use crate::paths::{config_folder, current_folder, resolve};
use crate::playlist::Repeat;
use transport::Backend;

/// The longest a start waits for the watcher before it scans.
const START_SCAN_WAIT: Duration = Duration::from_secs(10);

pub(super) const DEVICE_FALLBACK_MSG: &str = "Output device not found, using the system default";
pub(super) const ENGINE_STOPPED_MSG: &str = "Audio engine stopped";

/// True exactly once, on the first call with `stopped`.
fn engine_stop_due(stopped: bool, reported: &mut bool) -> bool {
    if !stopped || *reported {
        return false;
    }
    *reported = true;
    true
}

impl App {
    pub(super) fn handle_audio_events(&mut self) {
        while let Ok(ev) = self.audio.events.try_recv() {
            if !engine_event_applies(self.backend, &ev) || !self.tokens.accept(&ev) {
                continue;
            }
            match ev {
                Event::Loaded { info, .. } => self.on_track_started(info, false),
                Event::Advanced { info, .. } => {
                    self.load_failures = 0;
                    self.on_track_started(info, true);
                }
                Event::StateChanged(s) => {
                    self.set_state(s);
                    if s != PlayerState::Stopped {
                        self.end_reopening();
                    }
                }
                Event::TrackEnded { .. } => self.on_track_end(),
                Event::Seeked { pos, .. } => {
                    self.play_jumped(pos);
                    self.mpris_seeked(pos);
                }
                Event::LoadFailed {
                    path, msg, play, ..
                } => self.on_load_failed(&path, msg, play),
                Event::Error { path, msg } => {
                    let name = path
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .map(|n| n.to_string_lossy().into_owned());
                    // A held arrow key, or repeat one on a broken file, repeats it.
                    let msg = match name {
                        Some(n) => format!("{n}: {msg}"),
                        None => msg,
                    };
                    self.say_once(&msg, Severity::Failure);
                }
            }
        }
    }

    /// Reports a dead engine thread once: stopped player, one toast.
    pub(super) fn check_engine(&mut self) {
        // Every frame: a pick made after the engine died never opens either.
        if self.audio.engine_stopped() && self.backend == Backend::Engine && !self.pick_parked() {
            self.stop_opening();
        }
        if !engine_stop_due(self.audio.engine_stopped(), &mut self.engine_stop_reported) {
            return;
        }
        // Events sent just before the thread died would otherwise apply next frame and override Stopped.
        self.handle_audio_events();
        if self.backend == Backend::Engine {
            self.set_state(PlayerState::Stopped);
        }
        self.toast(ENGINE_STOPPED_MSG);
    }

    /// Applies a player state: marquee restart, MPRIS status and position.
    pub(super) fn set_state(&mut self, s: PlayerState) {
        // Under the old state: the time up to now was spent in it.
        self.tick_play();
        if s == PlayerState::Playing && self.state != s {
            // The marquee holds still when not playing; restart its scroll.
            self.ui.marquee_start = Instant::now();
        }
        self.state = s;
        self.mpris.send(MprisUpdate::Status(s));
        self.mpris
            .send(MprisUpdate::Position(if s == PlayerState::Stopped {
                Duration::ZERO
            } else {
                self.mpris_position()
            }));
    }

    /// The current track ended: stop as asked, or play the next one.
    pub(super) fn on_track_end(&mut self) {
        self.load_failures = 0;
        self.finish_play();
        let (repeat, shuffle) = self.play_order();
        self.playing();
        let next = playback::advance_after_end(
            &mut self.stop_after,
            &mut self.playlists[self.playing_list],
            repeat,
            shuffle,
            self.sleep,
        );
        if let Some(i) = next {
            self.play_index(self.playing_list, i);
        }
        // A start the player makes itself: the same file goes on with its session.
        self.listening.continues = next.is_some();
    }

    /// A file of either backend failed to load: report it, stop showing it and, when the
    /// load asked to play, skip on.
    pub(super) fn on_load_failed(&mut self, path: &Path, msg: String, play: bool) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        self.toast(format!("{name}: {msg}"));
        self.failed.insert(path.to_path_buf());
        // Before the skip, which can begin a new opening.
        self.end_opening(path);
        // The backend forgot the failed file; Play reloads the shown row.
        self.now = None;
        self.now_track = None;
        self.sync_title();
        if play {
            self.skip_failed(path);
        }
    }

    pub(super) fn handle_video_events(&mut self) {
        let evs = match &self.video {
            Some(v) => v.poll(),
            None => return,
        };
        self.apply_video_events(evs);
    }

    pub(super) fn apply_video_events(&mut self, evs: Vec<VideoEvent>) {
        // mpv can send many lengths a frame: rows are filled once for the batch.
        let mut length_changed = false;
        for ev in evs {
            let cur_path = self.video_cur.as_ref().map(|c| c.path.clone());
            if self.backend != Backend::Video || !video_event_applies(&ev, cur_path.as_deref()) {
                continue;
            }
            match ev {
                VideoEvent::Started(p) => {
                    let Some(c) = &mut self.video_cur else {
                        continue;
                    };
                    c.answered = true;
                    // Stopped or given up while it opened.
                    if !c.loaded {
                        continue;
                    }
                    let initial = c.initial;
                    let info = self.video_track_info(&p);
                    self.on_track_started(info, false);
                    self.set_state(initial);
                }
                VideoEvent::Paused(true) => {
                    if self.state == PlayerState::Playing {
                        self.set_state(PlayerState::Paused);
                    }
                }
                VideoEvent::Paused(false) => {
                    if self.video_cur.as_ref().is_some_and(|c| c.loaded) {
                        self.set_state(PlayerState::Playing);
                    }
                }
                VideoEvent::Duration(d) => {
                    if let Some(n) = &mut self.now
                        && Some(&n.path) == cur_path.as_ref()
                    {
                        n.duration = Some(d);
                        length_changed = true;
                    }
                }
                VideoEvent::Seeked(pos) => {
                    self.play_jumped(pos);
                    self.mpris_seeked(pos);
                }
                VideoEvent::Ended { path, error: None } => {
                    // Stopped or given up: an end still queued moves nothing on.
                    let Some(c) = &mut self.video_cur else {
                        continue;
                    };
                    let opened = std::mem::replace(&mut c.answered, true);
                    if !std::mem::take(&mut c.loaded) {
                        continue;
                    }
                    let play = c.play;
                    self.set_state(PlayerState::Stopped);
                    // A parked pick is newer than the video that ended.
                    if self.pick_parked() {
                        continue;
                    }
                    if opened {
                        self.end_opening(&path);
                        self.sync_title();
                        self.on_track_end();
                    } else {
                        // mpv never opened the file.
                        self.on_load_failed(&path, "The file cannot be played".into(), play);
                    }
                }
                VideoEvent::Ended {
                    path,
                    error: Some(msg),
                } => {
                    let Some(c) = &mut self.video_cur else {
                        continue;
                    };
                    c.answered = true;
                    if !std::mem::take(&mut c.loaded) {
                        continue;
                    }
                    let play = c.play;
                    self.set_state(PlayerState::Stopped);
                    // Last, so the skip to the next row runs on the stopped state.
                    self.on_load_failed(&path, msg, play);
                }
                VideoEvent::WindowClosed => {
                    self.video = None;
                    if let Some(c) = &mut self.video_cur {
                        c.answered = true;
                        c.loaded = false;
                    }
                    if !self.pick_parked() {
                        self.stop_opening();
                    }
                    self.set_state(PlayerState::Stopped);
                    break;
                }
                VideoEvent::Key(a) => {
                    let ctx = self.ctx.clone();
                    self.dispatch(&ctx, a);
                    // Read after the action: the text shows the new value.
                    if let Some(v) = &self.video
                        && let Some(text) = key_text(a, &self.cfg)
                    {
                        v.show_text(&text);
                    }
                }
            }
        }
        self.close_idle_video();
        if length_changed {
            self.fill_length();
        }
    }

    /// Shows and applies what the audio output reports, one notice a call.
    pub(super) fn handle_output(&mut self) {
        if let Some(n) = self.audio.tick() {
            self.on_output_notice(n);
        }
    }

    fn on_output_notice(&mut self, n: OutputNotice) {
        match n {
            OutputNotice::Unavailable(e) => self.toast(format!("Audio output unavailable: {e}")),
            OutputNotice::Fallback => self.notice(DEVICE_FALLBACK_MSG),
            OutputNotice::Lost => self.toast("Audio device lost, retrying"),
            OutputNotice::Opened {
                rate,
                fallback,
                restored,
            } => {
                self.spectrum = Spectrum::new(rate);
                if let Some(v) = &self.video {
                    v.set_device(self.cfg.output_device.as_deref());
                }
                if fallback {
                    self.notice(DEVICE_FALLBACK_MSG);
                } else if restored {
                    self.notice("Audio output restored");
                }
            }
        }
    }

    /// Moves playback to `cfg.output_device`; the caller has already written it.
    pub fn switch_output(&mut self) {
        self.audio.switch_output(self.cfg.output_device.as_deref());
        self.handle_output();
    }

    /// Lets the output follow the default sink while "System default" is selected.
    pub(super) fn follow_default_sink(&mut self) {
        let system_default = self.cfg.output_device.is_none();
        self.sink_watch.set_active(system_default);
        let seen = self.sink_watch.latest().map(str::to_owned);
        if self.audio.follow_sink(
            &mut self.sink_follow,
            seen.as_deref(),
            system_default,
            self.backend == Backend::Video,
        ) {
            self.handle_output();
        }
    }

    /// Moves on from a track that could not be loaded, unless repeat one holds it or every
    /// track of the list has failed in a row.
    pub(super) fn skip_failed(&mut self, path: &Path) {
        if self.cfg.repeat == Repeat::One {
            return;
        }
        let pl = self.playing();
        let current = pl.current_track().map(|t| t.path.clone());
        let len = pl.len();
        if skip_after_failure(current.as_deref(), path, len, &mut self.load_failures) {
            // The player skips by itself: what `next` says of a pick does not hold.
            let continues = self.listening.continues;
            let failures = self.load_failures;
            let sleep = self.sleep;
            self.next();
            self.listening.continues = continues;
            self.load_failures = failures;
            self.sleep = sleep;
        }
    }

    /// Asks the cover thread for the art of `path` in `slot`; no thread means no art, answered
    /// at once.
    pub(super) fn request_cover(&mut self, slot: CoverSlot, path: PathBuf) {
        let generation = self.cover_gens.bump(slot);
        let sent = match &self.cover_req {
            Some(tx) => tx.send((slot, generation, path.clone())).is_ok(),
            None => false,
        };
        if !sent {
            let _ = self.cover_tx.send((slot, generation, path, None));
        }
    }

    /// A started lookup, for tests of what is painted while it runs.
    #[cfg(test)]
    pub(crate) fn request_now_cover(&mut self, path: PathBuf) {
        self.request_cover(CoverSlot::Now, path);
    }

    #[cfg(test)]
    pub(crate) fn answer_covers(&mut self) {
        self.handle_cover_events();
    }

    /// The cover of the named track is not known yet: its lookup has not answered, or none
    /// was made, as during an open and after a pick stopped before it started.
    pub(crate) fn cover_pending(&self) -> bool {
        self.cover_gens.now_done != self.cover_gens.now
            || (self.now.is_none() && (self.opening.is_some() || self.now_track.is_some()))
    }

    pub(super) fn handle_cover_events(&mut self) {
        let done = fresh_answers(&self.cover_gens, self.cover_rx.try_iter().collect());
        for (slot, generation, path, cover) in done {
            match slot {
                CoverSlot::Now => {
                    // Marked here: `on_cover_ready` drops the answer of a failed load.
                    self.cover_gens.now_done = generation;
                    self.on_cover_ready(&path, cover);
                }
                CoverSlot::Info => {
                    if self.ui.modals.info.as_ref().is_some_and(|t| t.path == path) {
                        self.ui.info_art = cover;
                    }
                }
            }
        }
    }

    /// Called once per started track, only while it is current; sends the cover and the notification.
    pub(super) fn on_cover_ready(&mut self, track: &Path, cover: Option<PathBuf>) {
        if self.now.as_ref().is_none_or(|n| n.path != track) {
            return;
        }
        self.cover = cover.clone();
        // MPRIS names the opening file, which this cover is not of.
        if self.opening_track().is_none() {
            self.mpris.send(MprisUpdate::Art(cover.clone()));
        }
        let focused = self.ctx.input(|i| i.viewport().focused);
        if mpris::should_notify(self.cfg.notify_track_change, focused)
            && let Some(t) = self.now_track.as_ref().filter(|t| t.path == track)
        {
            self.mpris.send(MprisUpdate::Notify {
                summary: t.display_title(),
                body: mpris::notify_body(t.artist.as_deref(), t.album.as_deref()),
                icon: cover,
            });
        }
    }

    /// MPRIS metadata of the playing track `t`, under the current track id.
    pub(super) fn mpris_track(&self, t: &Track, info: &TrackInfo) -> MprisUpdate {
        MprisUpdate::Track {
            id: self.track_counter,
            title: t.display_title(),
            artist: t.artist.clone(),
            album: t.album.clone(),
            length: info.duration.or(t.duration()),
            path: info.path.clone(),
        }
    }

    pub(super) fn on_track_started(&mut self, info: TrackInfo, gapless: bool) {
        self.failed.remove(&info.path);
        // Before the opening ends.
        let reopened = self.reopens(&info.path);
        self.end_opening(&info.path);
        if gapless && self.playing_list < self.playlists.len() {
            let (repeat, shuffle) = self.play_order();
            sync_gapless(
                &mut self.playlists[self.playing_list],
                repeat,
                shuffle,
                &info.path,
            );
        }
        let track = self
            .playlists
            .get(self.playing_list)
            .and_then(|p| p.current_track())
            .filter(|t| t.path == info.path)
            .cloned()
            .unwrap_or_else(|| self.track_for(&info.path));
        // Before `now` is replaced: the finished track's length is in it.
        if gapless {
            self.finish_play();
        }
        self.start_play(&info.path, gapless);
        self.track_counter += 1;
        // An older video may start while a newer pick is shown: MPRIS keeps naming the pick.
        if self.opening_track().is_none() {
            self.mpris.send(self.mpris_track(&track, &info));
        }
        self.request_cover(CoverSlot::Now, info.path.clone());
        self.auto_eq_for(&info.path);
        self.now_track = Some(track);
        self.now = Some(info);
        self.sync_title();
        self.ui.marquee_start = Instant::now();
        // A seek popup of the old track would show the new one at 0:00.
        self.ui.seek_key_at = None;
        // A press held while Play loads the same track anew stays with it.
        if !reopened {
            self.ui.drop_seek_press();
        }
        self.ui.scroll_to = self
            .playlists
            .get(self.playing_list)
            .filter(|_| self.playing_list == self.active)
            .and_then(|p| p.current)
            .map(|c| (c, ScrollMode::Third));
        self.mark_cfg();
        self.refresh_prefetch();
    }

    pub(crate) fn handle_scan_events(&mut self) {
        let Some(job) = &mut self.scan else { return };
        let polled = job.poll();
        for ev in polled {
            let ev = match ev {
                Poll::Event(ev) => ev,
                Poll::Lost => {
                    self.toast("Library scan stopped unexpectedly".to_string());
                    self.end_scan(false);
                    continue;
                }
            };
            match ev {
                ScanEvent::Progress { done, total } => {
                    if !self.scan_quiet {
                        self.scan_progress = Some((done, total));
                    }
                }
                ScanEvent::Done {
                    tracks,
                    updated,
                    removed,
                    errors,
                } => {
                    if let Some(first) = errors.first() {
                        let msg =
                            format!("Library scan: {} problem(s), first: {first}", errors.len());
                        if self.scan_quiet {
                            tracing::warn!("{msg}");
                        } else {
                            self.toast(msg);
                        }
                    }
                    // A new generation rebuilds the library views, so only a change makes one.
                    if tracks != self.library {
                        self.library = tracks;
                        self.library_gen += 1;
                    }
                    // Also without a change: an entry can be older than the library.
                    self.refresh_playlist_metadata();
                    self.recheck_grey_rows();
                    if updated + removed > 0 {
                        tracing::info!("library: {updated} updated, {removed} removed");
                    }
                    self.end_scan(true);
                }
                ScanEvent::Error(e) => {
                    self.toast(format!("Library scan failed: {e}"));
                    self.end_scan(false);
                }
            }
        }
    }

    /// The one scan of a start, and the watcher. A scan that was cut off, or one the library
    /// needs, starts at once; otherwise a watched library gets a quiet one when the watcher is
    /// ready, for what changed while the player was closed.
    pub(super) fn start_library(&mut self) {
        let roots = self.library_roots();
        let cut_off = self
            .db
            .as_ref()
            .filter(|_| !roots.is_empty())
            .and_then(|db| {
                db::open_scan(db).unwrap_or_else(|e| {
                    tracing::error!("database: {e}");
                    None
                })
            });
        let force =
            cut_off.or_else(|| needs_rescan(&self.library, || live_roots(&roots)).then_some(false));
        if let Some(force) = force {
            self.request_scan(ScanRequest::Full { force }, false);
        }
        if self.cfg.watch_library && self.db.is_some() {
            self.watch_library(force.is_none());
        }
    }

    /// Starts watching the library folders; with `scan`, one quiet full scan follows.
    fn watch_library(&mut self, scan: bool) {
        self.watch_roots = self.cfg.library_roots.clone();
        self.library_watch = library_watch::start(self.library_roots(), self.ctx.clone());
        self.start_scan =
            (scan && self.library_watch.is_some()).then(|| Instant::now() + START_SCAN_WAIT);
    }

    /// The "Watch folders" switch.
    pub fn set_watch_library(&mut self, on: bool) {
        self.update_cfg(|c| c.watch_library = on);
        // Without a database every reported change would be a failed scan.
        if on && self.db.is_some() {
            self.watch_library(true);
        } else {
            self.library_watch = None;
            self.start_scan = None;
        }
    }

    /// Gives the watcher a changed folder list and scans what it reports.
    pub(super) fn handle_library_watch(&mut self, now: Instant) {
        let Some(watcher) = &self.library_watch else {
            return;
        };
        if self.cfg.library_roots != self.watch_roots {
            self.watch_roots = self.cfg.library_roots.clone();
            watcher.set_roots(self.library_roots());
        }
        let events: Vec<WatchEvent> = watcher.events.try_iter().collect();
        // First, so that changes reported with `Ready` wait for this scan.
        let ready = events.contains(&WatchEvent::Ready);
        if self.start_scan.is_some_and(|latest| ready || now >= latest) {
            self.request_scan(ScanRequest::Full { force: false }, true);
        }
        for event in events {
            match event {
                WatchEvent::Ready => {}
                // Only what was found, which matters to a request that waits.
                WatchEvent::Changed(changes)
                    if changes.paths.is_empty() && self.scan_queued.is_none() => {}
                WatchEvent::Changed(changes) => {
                    self.request_scan(ScanRequest::Paths(changes), true);
                }
                WatchEvent::Overflow => self.request_scan(ScanRequest::Full { force: false }, true),
                WatchEvent::Limited(limit) => self.tell_watch_limit(limit),
            }
        }
    }

    fn tell_watch_limit(&mut self, limit: Limit) {
        if std::mem::replace(&mut self.watch_limit_told, true) {
            return;
        }
        match limit {
            Limit::Inotify => self.notice(
                "Not all music folders can be watched (system limit): \
                 new files may need Rescan in Settings, Library",
            ),
            Limit::NoEvents(root) => self.notice(format!(
                "{} is a network folder: files added by another computer may need \
                 Rescan in Settings, Library",
                root.display()
            )),
        }
    }

    /// Ends the running scan; runs a queued one, or one for roots changed during a finished scan.
    fn end_scan(&mut self, done: bool) {
        let now = self.library_roots();
        let again = rescan_after(self.scan_queued.take(), done, &self.scan_roots, &now);
        self.scan = None;
        self.scan_progress = None;
        self.scan_quiet = false;
        if self.tags_busy() {
            // Told when it was asked for; it runs after the tag runs.
            self.scan_queued = again;
        } else if let Some(ask) = again {
            self.request_scan(ask.request, ask.quiet);
        }
    }

    pub(super) fn handle_loudness_events(&mut self) {
        let Some(run) = &mut self.loudness else {
            return;
        };
        for item in run.job.poll() {
            match item {
                Poll::Event(LoudnessEvent::Progress { done, total }) => {
                    if let Some(run) = &mut self.loudness {
                        run.progress = (done, total);
                    }
                }
                Poll::Event(LoudnessEvent::Done(report)) => {
                    self.loudness = None;
                    self.end_loudness(report);
                }
                Poll::Lost => {
                    self.loudness = None;
                    self.toast("Measuring loudness stopped unexpectedly");
                    // Rows may have been stored before.
                    self.owe_reload();
                }
            }
        }
    }

    /// Tells what a measurement did, and has the library reloaded when it stored a value.
    fn end_loudness(&mut self, report: LoudnessReport) {
        let LoudnessReport {
            measured,
            failed,
            cancelled,
            error,
        } = report;
        if measured > 0 {
            self.owe_reload();
        }
        let s = if measured == 1 { "" } else { "s" };
        let failures = match failed.len() {
            0 => String::new(),
            n => format!(", {n} failed (see the log)"),
        };
        if let Some(e) = error {
            self.toast(format!("Measuring loudness failed: {e}"));
        } else if cancelled {
            self.notice(format!(
                "Measuring cancelled: {measured} track{s} measured{failures}"
            ));
        } else if measured == 0 && failed.is_empty() {
            self.notice("Nothing to measure: every track has a gain or was measured before");
        } else {
            self.notice(format!("Loudness measured: {measured} track{s}{failures}"));
        }
    }

    /// Replaces playlist entries' metadata with fresh library data after a scan or a reload.
    pub(super) fn refresh_playlist_metadata(&mut self) {
        // The library has an older row than the entry for a file that is still to be written.
        let unwritten = self.dl.unwritten();
        let now = self.now.as_ref().map(|n| n.path.clone());
        let mut r = refresh_entries(
            &mut self.playlists,
            now.as_deref().filter(|p| !unwritten.contains(p)),
            &self.library,
            |old, new| old != new && !unwritten.contains(old.path.as_path()),
        );
        // A playing track that stays as it is must not be published at every scan.
        if let Some(old) = &self.now_track {
            r.now = r.now.map(|mut new| {
                keep_length(old, &mut new);
                new
            });
            r.now = r.now.filter(|new| new != old);
        }
        self.after_entries_refreshed(r);
    }

    /// Window title follows the current track, like Winamp's "Artist - Title - Winamp".
    pub(super) fn sync_title(&self) {
        let title = match (self.opening_track(), &self.now_track) {
            (Some(t), _) => format!("Opening: {} - khz-player", t.display_name()),
            (None, Some(t)) => format!("{} - khz-player", t.display_name()),
            (None, None) => "khz-player".into(),
        };
        self.ctx
            .send_viewport_cmd(egui::ViewportCommand::Title(title));
    }

    pub(super) fn handle_mpris(&mut self, ctx: &egui::Context) {
        while let Ok(a) = self.mpris.actions.try_recv() {
            match a {
                MprisAction::Raise => ctx.send_viewport_cmd(egui::ViewportCommand::Focus),
                MprisAction::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                // It would act on the old track, or skip past the pick.
                MprisAction::Seek(_) | MprisAction::SetPosition(_)
                    if self.opening_track().is_some() => {}
                MprisAction::OpenUri(uri) => match mpris::path_from_file_url(&uri) {
                    Some(p) => {
                        let play =
                            open_plays(Opener::MprisOpenUri, self.state, self.play_add_pending());
                        self.add_paths(vec![p], play);
                    }
                    None => {
                        self.toast(format!("Cannot open {uri}: only local files are supported"))
                    }
                },
                MprisAction::Forward(uris) => {
                    let (requests, bad) =
                        forward_requests(&uris, self.state, self.play_add_pending());
                    for uri in bad {
                        self.toast(format!("Cannot open {uri}: only local files are supported"));
                    }
                    for (paths, play) in requests {
                        self.add_paths(paths, play);
                    }
                }
                other => {
                    if let Some(act) = mpris_to_action(&other) {
                        self.dispatch(ctx, act);
                    }
                }
            }
        }
        // The position and length of the old track are not the opening file's.
        let opening = self.opening_track().is_some();
        if !opening
            && self.state == PlayerState::Playing
            && self.last_mpris_pos.elapsed() > Duration::from_millis(500)
        {
            self.last_mpris_pos = Instant::now();
            self.mpris.send(MprisUpdate::Position(self.position()));
        }
        let nonempty = |l: Option<&Playlist>| l.is_some_and(|p| !p.is_empty());
        let play_list = self.playlists.get(self.playing_list);
        let caps = Caps {
            play: self.now.is_some() || nonempty(self.playlists.get(self.active)),
            seek: !opening
                && self.state != PlayerState::Stopped
                && self.now.as_ref().is_some_and(|n| n.duration.is_some()),
            next: nonempty(play_list),
            prev: nonempty(play_list),
        };
        if self.mpris_caps != Some(caps) {
            self.mpris_caps = Some(caps);
            self.mpris.send(MprisUpdate::Caps(caps));
        }
    }

    pub(super) fn handle_theme(&mut self, ctx: &egui::Context) {
        let changed = self
            .theme_watch
            .as_ref()
            .is_some_and(|w| w.changed.try_recv().is_ok());
        if changed && self.cfg.follow_omarchy_theme {
            tracing::debug!("theme files changed, reloading");
            let t = Theme::load();
            if t != self.theme {
                tracing::info!("theme changed: {}", t.name);
                t.apply(ctx);
                self.theme = t;
            }
        }
    }

    pub(super) fn handle_drops(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if dropped.is_empty() {
            return;
        }
        self.add_paths(dropped, false);
    }

    /// True while a native dialog is open.
    pub fn dialog_open(&self) -> bool {
        self.dialog.is_some()
    }

    pub fn open_dialog(&mut self, purpose: Purpose) {
        if self.dialog.is_some() {
            return;
        }
        let start_dir = self
            .library_roots()
            .into_iter()
            .next()
            .filter(|d| d.is_dir());
        self.dialog = Some(dialog::spawn(purpose, start_dir, self.ctx.clone()));
    }

    pub(super) fn handle_dialog(&mut self) {
        let Some(rx) = &self.dialog else { return };
        match rx.try_recv() {
            Ok(picked) => {
                self.dialog = None;
                match picked.purpose {
                    Purpose::AddFiles | Purpose::AddFolder if !picked.paths.is_empty() => {
                        self.add_paths(picked.paths, false);
                    }
                    Purpose::LibraryRoot => {
                        let (added, refused) =
                            add_library_roots(&mut self.cfg.library_roots, picked.paths);
                        if added {
                            self.mark_cfg();
                        }
                        for p in refused {
                            self.toast(format!(
                                "Folder not added, its path is not valid UTF-8: {}",
                                p.display()
                            ));
                        }
                        if added {
                            // During a scan this queues one more, whatever the end of that one.
                            self.rescan();
                        }
                    }
                    _ => {}
                }
            }
            Err(crossbeam_channel::TryRecvError::Empty) => {}
            Err(crossbeam_channel::TryRecvError::Disconnected) => self.dialog = None,
        }
    }
}

/// Scan to start after one ended: a queued full one, else a plain rescan when a finished scan
/// ran over roots that have changed since, else whatever is queued.
fn rescan_after(
    queued: Option<ScanAsk>,
    done: bool,
    started: &[PathBuf],
    now: &[PathBuf],
) -> Option<ScanAsk> {
    let full = matches!(&queued, Some(a) if matches!(a.request, ScanRequest::Full { .. }));
    if !full && done && started != now {
        return Some(ScanAsk {
            request: ScanRequest::Full { force: false },
            quiet: false,
        });
    }
    queued
}

/// What a cover answer is for: the now-playing display or the open info dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CoverSlot {
    Now,
    Info,
}

/// Slot, generation, track path.
pub(super) type CoverRequest = (CoverSlot, u64, PathBuf);
/// Slot, generation, track path, cover image path.
pub(super) type CoverAnswer = (CoverSlot, u64, PathBuf, Option<PathBuf>);

/// Newest request generation of each slot; an answer applies only when its generation is current.
#[derive(Debug, Default)]
pub(super) struct CoverGens {
    now: u64,
    info: u64,
    /// The generation of the last `Now` answer.
    now_done: u64,
}

impl CoverGens {
    /// Starts a new request for `slot`; returns its generation (previous + 1).
    pub(super) fn bump(&mut self, slot: CoverSlot) -> u64 {
        let g = match slot {
            CoverSlot::Now => &mut self.now,
            CoverSlot::Info => &mut self.info,
        };
        *g += 1;
        *g
    }

    /// The one staleness rule: an answer applies only if `gen` is its slot's newest.
    pub(super) fn is_current(&self, slot: CoverSlot, generation: u64) -> bool {
        generation
            == match slot {
                CoverSlot::Now => self.now,
                CoverSlot::Info => self.info,
            }
    }
}

/// Keeps, in input order, only the answers `gens` holds current.
fn fresh_answers(gens: &CoverGens, answers: Vec<CoverAnswer>) -> Vec<CoverAnswer> {
    answers
        .into_iter()
        .filter(|(s, g, ..)| gens.is_current(*s, *g))
        .collect()
}

/// Answers cover requests one at a time. Of the requests waiting, only the last one of each
/// slot is looked up: skipping through tracks leaves a single lookup for the now-playing cover
/// without dropping an info request. Now is served first. Returns when `rx` closes.
fn cover_worker(
    rx: Receiver<CoverRequest>,
    out: crossbeam_channel::Sender<CoverAnswer>,
    find: impl Fn(&Path) -> Option<PathBuf>,
    wake: impl Fn(),
) {
    while let Ok(req) = rx.recv() {
        let mut batch = vec![req];
        batch.extend(rx.try_iter());
        for slot in [CoverSlot::Now, CoverSlot::Info] {
            let Some((_, generation, path)) = batch.iter().rev().find(|(s, ..)| *s == slot) else {
                continue;
            };
            let cover = find(path);
            let _ = out.send((slot, *generation, path.clone(), cover));
            wake();
        }
    }
}

/// Starts the cover thread; `None` (logged) when it cannot be spawned.
pub(super) fn start_cover_worker(
    out: crossbeam_channel::Sender<CoverAnswer>,
    ctx: egui::Context,
) -> Option<crossbeam_channel::Sender<CoverRequest>> {
    let (tx, rx) = crossbeam_channel::unbounded();
    let spawned = std::thread::Builder::new()
        .name("cover".into())
        .spawn(move || cover_worker(rx, out, art::find, || ctx.request_repaint()));
    match spawned {
        Ok(_) => Some(tx),
        Err(e) => {
            tracing::warn!("cover thread: {e}");
            None
        }
    }
}

/// Engine events are stale while mpv owns the track, except failures worth a toast.
fn engine_event_applies(backend: Backend, ev: &Event) -> bool {
    backend == Backend::Engine || matches!(ev, Event::Error { .. } | Event::LoadFailed { .. })
}

/// What the video shows after a window key's action.
fn key_text(a: Action, cfg: &Config) -> Option<String> {
    match a {
        Action::SpeedDelta(_) | Action::SpeedReset => Some(format!("Speed: {:.2}x", cfg.speed)),
        Action::VolumeDelta(_) => Some(format!("Volume: {:.0}%", cfg.volume * 100.0)),
        _ => None,
    }
}

/// Whether a video event concerns the track `cur` that the app believes is loaded. A key of
/// the video window applies to any loaded track.
fn video_event_applies(ev: &VideoEvent, cur: Option<&Path>) -> bool {
    match ev {
        VideoEvent::Started(p) | VideoEvent::Ended { path: p, .. } => cur == Some(p.as_path()),
        VideoEvent::WindowClosed => true,
        _ => cur.is_some(),
    }
}

/// Adds picked folders to the roots; returns whether any was added and the
/// refused ones. TOML cannot store a non-UTF-8 path, so saving would fail
/// forever with one in the config. A listed root keeps its spelling and a pick
/// is stored resolved, so `~`, `.` and `..` are compared by what they stand for.
/// An empty path, or one of white space, is no folder: it is neither added nor
/// refused.
fn add_library_roots(roots: &mut Vec<PathBuf>, picked: Vec<PathBuf>) -> (bool, Vec<PathBuf>) {
    let (mut added, mut refused) = (false, Vec::new());
    for p in picked {
        if is_blank(&p) {
            tracing::info!("empty path from the folder dialog ignored");
        } else if p.to_str().is_none() {
            refused.push(p);
        } else {
            let p = resolve(&p, &current_folder());
            if !roots.iter().any(|r| config_folder(r) == p) {
                roots.push(p);
                added = true;
            }
        }
    }
    (added, refused)
}

/// MPRIS `OpenUri` starts the file "if the playback is stopped". `play_pending` covers an
/// earlier add request that will start a track: the engine reports `Playing` only later.
fn open_uri_plays(state: PlayerState, play_pending: bool) -> bool {
    state == PlayerState::Stopped && !play_pending
}

/// Who asks to open files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opener {
    MprisOpenUri,
    SecondLaunch,
}

/// A second launch always starts its first file; plain `OpenUri` follows `open_uri_plays`.
fn open_plays(by: Opener, state: PlayerState, play_pending: bool) -> bool {
    match by {
        Opener::SecondLaunch => true,
        Opener::MprisOpenUri => open_uri_plays(state, play_pending),
    }
}

/// Decoded paths of a forward in input order, and the URIs that are not local files.
fn forward_paths(uris: &[String]) -> (Vec<PathBuf>, Vec<String>) {
    let mut paths = Vec::new();
    let mut bad = Vec::new();
    for u in uris {
        match mpris::path_from_file_url(u) {
            Some(p) => paths.push(p),
            None => bad.push(u.clone()),
        }
    }
    (paths, bad)
}

/// The add requests of a forward: one request with all paths, so the first row added starts.
fn forward_requests(
    uris: &[String],
    state: PlayerState,
    play_pending: bool,
) -> (Vec<(Vec<PathBuf>, bool)>, Vec<String>) {
    let (paths, bad) = forward_paths(uris);
    let requests = if paths.is_empty() {
        Vec::new()
    } else {
        vec![(paths, open_plays(Opener::SecondLaunch, state, play_pending))]
    };
    (requests, bad)
}

/// The `dispatch` action of an MPRIS request; `None` for requests handled in `handle_mpris`.
fn mpris_to_action(a: &MprisAction) -> Option<Action> {
    match a {
        MprisAction::PlayPause => Some(Action::TogglePlay),
        MprisAction::Play => Some(Action::Resume),
        MprisAction::Pause => Some(Action::Pause),
        MprisAction::Stop => Some(Action::Stop),
        MprisAction::Next => Some(Action::Next),
        MprisAction::Previous => Some(Action::Prev),
        MprisAction::Seek(us) => Some(Action::SeekOrNext(*us)),
        MprisAction::SetPosition(us) => {
            Some(Action::SeekTo(Duration::from_micros((*us).max(0) as u64)))
        }
        MprisAction::Volume(v) => Some(Action::SetVolume(*v as f32)),
        MprisAction::Shuffle(b) => Some(Action::SetShuffle(*b)),
        MprisAction::Repeat(r) => Some(Action::SetRepeat(*r)),
        MprisAction::SetRate(r) => mpris::rate_request(*r).map(Action::SetSpeed),
        MprisAction::Raise
        | MprisAction::Quit
        | MprisAction::OpenUri(_)
        | MprisAction::Forward(_) => None,
    }
}

/// The engine moved on by itself; advance the playlist pointer to match.
fn sync_gapless(pl: &mut Playlist, repeat: Repeat, shuffle: bool, path: &Path) {
    let expected = pl.peek_next(repeat, shuffle, true);
    if expected
        .and_then(|i| pl.tracks.get(i))
        .map(|t| t.path.as_path())
        == Some(path)
    {
        pl.next(repeat, shuffle, true);
    } else if let Some(i) = pl.tracks.iter().position(|t| t.path == path) {
        pl.set_current(i);
    }
}

/// Whether to move on after a failed load: only for the current track, and
/// not once every track of the list has failed in a row.
fn skip_after_failure(
    current: Option<&Path>,
    failed: &Path,
    len: usize,
    failures: &mut usize,
) -> bool {
    if current != Some(failed) {
        return false;
    }
    *failures += 1;
    if *failures < len {
        true
    } else {
        *failures = 0;
        false
    }
}

#[cfg(test)]
mod routing_tests {
    use super::*;

    #[test]
    fn dead_engine_reported_once() {
        let h = crate::audio::AudioHandle::without_output(egui::Context::default());
        let mut reported = false;
        assert!(!engine_stop_due(h.engine_stopped(), &mut reported));
        assert!(!reported);
        h.tx.send(crate::audio::Command::Shutdown).unwrap();
        let start = Instant::now();
        while !h.engine_stopped() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "engine thread did not end"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(engine_stop_due(h.engine_stopped(), &mut reported));
        assert!(!engine_stop_due(h.engine_stopped(), &mut reported));
        assert!(!engine_stop_due(h.engine_stopped(), &mut reported));
        assert_eq!(ENGINE_STOPPED_MSG, "Audio engine stopped");
    }

    #[test]
    fn lost_output_returns_with_one_notice_each() {
        use crate::audio::{Command, output};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let (mut app, ports) = App::for_test(Config::default(), None);
        app.audio.set_retry(Duration::ZERO);
        let up = Arc::new(AtomicBool::new(false));
        let device = up.clone();
        app.audio.set_opener(Box::new(move |_, _, _| {
            if !device.load(Ordering::Relaxed) {
                anyhow::bail!("gone");
            }
            Ok(output::test_parts(48000, None, false))
        }));
        let state = app.state;
        let toasts = |app: &App, text: &str| app.ui.toasts.iter().filter(|t| t.0 == text).count();
        // The generation of every ring handed to the engine since the last call.
        let handed = || -> Vec<u64> {
            std::iter::from_fn(|| ports.commands.try_recv().ok())
                .filter_map(|c| match c {
                    Command::SetOutput {
                        rate, generation, ..
                    } => {
                        assert_eq!(rate, 48000);
                        Some(generation)
                    }
                    _ => None,
                })
                .collect()
        };

        let mut generations = Vec::new();
        for cycle in 1..=2 {
            up.store(false, Ordering::Relaxed);
            app.audio.simulate_loss();
            for _ in 0..5 {
                app.handle_output();
            }
            assert_eq!(toasts(&app, "Audio device lost, retrying"), cycle);
            assert_eq!(toasts(&app, "Audio output restored"), cycle - 1);
            assert!(handed().is_empty());

            up.store(true, Ordering::Relaxed);
            app.handle_output();
            assert_eq!(toasts(&app, "Audio output restored"), cycle);
            let new = handed();
            assert_eq!(new.len(), 1);
            generations.extend(new);

            app.handle_output();
            app.handle_output();
            assert_eq!(app.ui.toasts.len(), 2 * cycle);
            assert!(handed().is_empty());
            assert_eq!(app.state, state);
        }
        assert!(generations[0] < generations[1], "{generations:?}");
    }

    #[test]
    fn video_window_keys_act_through_the_player() {
        use crate::config::LibraryView;
        use crate::library::ReplayGain;
        use crate::playlist::Move;
        use crate::video::MpvCall;

        let (mut app, ports) = App::for_test(Config::default(), None);
        let v = PathBuf::from("/m/v.mkv");
        app.video_probe.insert(v.clone(), true);
        app.t_load(v, true, ReplayGain::default());
        ports.video.take_calls();
        let updates = || std::iter::from_fn(|| ports.mpris.try_recv().ok()).collect::<Vec<_>>();
        updates();
        let press = |app: &mut App, a: Action| {
            ports.video.emit(VideoEvent::Key(a));
            app.handle_video_events();
            ports.video.take_calls()
        };
        let text = |t: &str| MpvCall::ShowText(t.to_string());

        let calls = press(&mut app, Action::SpeedDelta(1));
        assert_eq!(app.cfg.speed, 1.05);
        assert!(
            matches!(&calls[..], [MpvCall::SetSpeed { speed, .. }, t]
                if *speed == 1.05 && *t == text("Speed: 1.05x")),
            "{calls:?}"
        );
        let rate = mpris::rate_of(1.05);
        assert!(
            updates()
                .iter()
                .any(|u| matches!(u, MprisUpdate::Rate(r) if *r == rate))
        );

        let before = app.cfg.volume;
        assert_eq!(app.ui.volume_key_at, None);
        let calls = press(&mut app, Action::VolumeDelta(-0.02));
        // The player shows its volume box for a key of the video window too.
        assert!(app.ui.volume_key_at.is_some());
        assert!((before - app.cfg.volume - 0.02).abs() < 1e-6);
        assert!(
            matches!(&calls[..], [MpvCall::SetVolume { volume, .. }, t]
                if *volume == app.cfg.volume && *t == text("Volume: 78%")),
            "{calls:?}"
        );
        assert!(
            updates()
                .iter()
                .any(|u| matches!(u, MprisUpdate::Volume(_)))
        );

        app.speed_action(Action::SetSpeed(2.0));
        ports.video.take_calls();
        assert_eq!(
            press(&mut app, Action::SpeedDelta(1)),
            [text("Speed: 2.00x")]
        );

        app.set_volume(0.5);
        app.speed_action(Action::SpeedReset);
        app.for_each_player(|p| p.set_sleep_gain(0.5, 0.5));
        let calls = ports.video.take_calls();
        assert!(
            !calls.is_empty() && !calls.iter().any(|c| matches!(c, MpvCall::ShowText(_))),
            "{calls:?}"
        );

        for ms in [-5000, 5000] {
            assert_eq!(press(&mut app, Action::SeekRel(ms)), [MpvCall::SeekRel(ms)]);
        }

        // Paused, with the tree focused on a closed group, which Right would open: still a seek.
        app.cfg.library_view = LibraryView::ArtistAlbum;
        app.library = vec![Track {
            path: "/m/a.mp3".into(),
            artist: Some("A".into()),
            ..Default::default()
        }];
        app.library_gen += 1;
        app.ui.library_focus = true;
        let ctx = app.ctx.clone();
        app.route_key(&ctx, Action::Cursor(Move::First, false));
        app.set_state(PlayerState::Paused);
        ports.video.take_calls();
        for ms in [-5000, 5000] {
            assert_eq!(
                press(&mut app, Action::SeekRel(ms)),
                [MpvCall::SeekRel(ms)],
                "paused, tree focused"
            );
        }
        assert_eq!(app.state, PlayerState::Paused);

        let (speed, volume) = (app.cfg.speed, app.cfg.volume);
        let cur = app.video_cur.take();
        for a in [
            Action::SpeedDelta(1),
            Action::VolumeDelta(0.02),
            Action::SeekRel(5000),
        ] {
            assert_eq!(press(&mut app, a), [], "no loaded video");
        }
        app.video_cur = cur;
        app.backend = Backend::Engine;
        for a in [
            Action::SpeedDelta(1),
            Action::VolumeDelta(0.02),
            Action::SeekRel(5000),
        ] {
            assert_eq!(press(&mut app, a), [], "audio backend");
        }
        assert_eq!((app.cfg.speed, app.cfg.volume), (speed, volume));
    }

    #[test]
    fn a_silent_file_stops_and_an_error_skips() {
        use crate::audio::Command;

        let mut cfg = Config::default();
        cfg.video.enabled = false;
        cfg.repeat = Repeat::All;
        let (mut app, ports) = App::for_test(cfg, None);
        let paths = ["/m/a.opus", "/m/b.opus", "/m/c.opus"].map(PathBuf::from);
        let mut list = Playlist::new("A");
        list.add(paths.clone().map(Track::from_path));
        app.playlists = vec![list];
        // The files sent to the engine to play or to follow, since the last call.
        let sent = || -> Vec<PathBuf> {
            std::iter::from_fn(|| ports.commands.try_recv().ok())
                .filter_map(|c| match c {
                    Command::Load { path, .. } => Some(path),
                    Command::PrefetchNext(Some((path, ..))) => Some(path),
                    Command::Play => Some(PathBuf::new()),
                    _ => None,
                })
                .collect()
        };

        // A track was shown before the pick, so a successor could be announced.
        app.on_track_started(info("/m/c.opus"), false);
        sent();
        app.play_index(0, 0);
        assert_eq!(sent(), [paths[0].clone()]);
        app.on_load_failed(&paths[0], "no answer".into(), false);
        app.refresh_prefetch();
        app.set_shuffle(true);
        app.set_shuffle(false);
        app.set_repeat(Repeat::One);
        app.set_repeat(Repeat::All);
        assert_eq!(sent(), Vec::<PathBuf>::new());
        assert!(app.failed.contains(&paths[0]));

        app.play_index(0, 0);
        assert_eq!(sent(), [paths[0].clone()]);
        app.on_track_started(info("/m/a.opus"), false);
        assert!(!app.failed.contains(&paths[0]));

        // Control: a file that answered with an error is skipped.
        app.play_index(0, 0);
        sent();
        app.on_load_failed(&paths[0], "bad".into(), true);
        assert_eq!(sent().first(), Some(&paths[1]));
    }

    #[test]
    fn a_pick_counts_failures_anew() {
        use crate::audio::Command;

        let mut cfg = Config::default();
        cfg.video.enabled = false;
        cfg.repeat = Repeat::Off;
        let (mut app, ports) = App::for_test(cfg, None);
        let paths = ["/m/0.opus", "/m/1.opus", "/m/2.opus", "/m/3.opus"].map(PathBuf::from);
        let mut list = Playlist::new("A");
        list.add(paths[..3].iter().cloned().map(Track::from_path));
        app.playlists = vec![list];
        // The files sent to the engine to play, since the last call.
        let loads = || -> Vec<PathBuf> {
            std::iter::from_fn(|| ports.commands.try_recv().ok())
                .filter_map(|c| match c {
                    Command::Load { path, .. } => Some(path),
                    _ => None,
                })
                .collect()
        };

        let mut all = Vec::new();
        app.play_index(0, 1);
        all.extend(loads());
        app.on_load_failed(&paths[1], "bad".into(), true);
        all.extend(loads());
        app.on_load_failed(&paths[2], "bad".into(), true);
        all.extend(loads());
        app.playlists[0].add([Track::from_path(paths[3].clone())]);
        app.play_index(0, 1);
        all.extend(loads());
        app.on_load_failed(&paths[1], "bad".into(), true);
        all.extend(loads());
        app.on_load_failed(&paths[2], "bad".into(), true);
        all.extend(loads());
        assert_eq!(
            all,
            vec![
                paths[1].clone(),
                paths[2].clone(),
                paths[1].clone(),
                paths[2].clone(),
                paths[3].clone(),
            ]
        );

        app.set_repeat(Repeat::All);
        app.play_index(0, 0);
        loads();
        for p in &paths {
            app.on_load_failed(p, "bad".into(), true);
        }
        let more = loads();
        assert_eq!(
            more,
            vec![paths[1].clone(), paths[2].clone(), paths[3].clone()]
        );
    }

    #[test]
    fn a_video_that_ends_keeps_the_parked_pick() {
        // A video on row 0 of three, with `pick` run while it plays; then it ends.
        let ended = |armed: bool, pick: &dyn Fn(&mut App)| -> App {
            let (mut app, _ports) = App::for_test(Config::default(), None);
            let mut list = Playlist::new("A");
            list.add(
                ["/m/0.mkv", "/m/1.mkv", "/m/2.mkv"].map(|p| Track::from_path(PathBuf::from(p))),
            );
            list.set_current(0);
            app.playlists = vec![list];
            app.playing_list = 0;
            app.backend = Backend::Video;
            app.video_cur = Some(transport::VideoCur {
                path: "/m/0.mkv".into(),
                gain: Default::default(),
                loaded: true,
                play: true,
                initial: PlayerState::Playing,
                filled_ms: None,
                since: Instant::now(),
                at: Duration::ZERO,
                answered: true,
            });
            app.stop_after = armed;
            pick(&mut app);
            app.apply_video_events(vec![VideoEvent::Ended {
                path: "/m/0.mkv".into(),
                error: None,
            }]);
            app
        };
        let parked = |app: &App| match &app.deferred {
            Some(
                transport::Deferred::Load { path, .. } | transport::Deferred::Resume { path, .. },
            ) => Some(path.clone()),
            _ => None,
        };
        let row1 = Some(PathBuf::from("/m/1.mkv"));

        for (resume, armed) in [(false, false), (false, true), (true, false), (true, true)] {
            let app = ended(armed, &|app| {
                app.play_index(0, 1);
                if resume {
                    app.t_resume(
                        "/m/1.mkv".into(),
                        Duration::from_secs(7),
                        Default::default(),
                    );
                }
            });
            assert_eq!(parked(&app), row1, "{resume} {armed}");
            assert_eq!(app.playlists[0].current, Some(1), "{resume} {armed}");
            assert_eq!(app.stop_after, armed, "{resume} {armed}");
        }

        // Control: with nothing parked the next row starts.
        let app = ended(false, &|_| {});
        assert_eq!(parked(&app), row1);
        assert_eq!(app.playlists[0].current, Some(1));
    }

    #[test]
    fn video_load_error_clears_now() {
        let (mut app, _ports) = App::for_test(Config::default(), None);
        let path = PathBuf::from("/m/v.mkv");
        app.on_track_started(info("/m/v.mkv"), false);
        app.backend = Backend::Video;
        app.video_cur = Some(transport::VideoCur {
            path: path.clone(),
            gain: Default::default(),
            loaded: true,
            play: false,
            initial: PlayerState::Playing,
            filled_ms: None,
            since: Instant::now(),
            at: Duration::ZERO,
            answered: true,
        });
        app.apply_video_events(vec![VideoEvent::Ended {
            path: path.clone(),
            error: Some("bad".into()),
        }]);
        assert!(app.now.is_none());
        assert!(app.now_track.is_none());
        assert!(app.state == PlayerState::Stopped);
        assert!(app.failed.contains(&path));
        let toast = app.ui.toasts.last().map(|t| t.0.as_str());
        assert_eq!(toast, Some("v.mkv: bad"));
    }

    /// Stands in for the MPRIS player: keeps the published metadata and notes a Position reset.
    #[derive(Default)]
    struct Recorder {
        metadata: std::cell::RefCell<mpris_server::Metadata>,
        reset: std::cell::Cell<bool>,
    }

    impl crate::mpris::MetadataSink for Recorder {
        fn metadata(&self) -> mpris_server::Metadata {
            self.metadata.borrow().clone()
        }

        fn reset_position(&self) {
            self.reset.set(true);
        }

        async fn set_metadata(&self, m: mpris_server::Metadata) -> mpris_server::zbus::Result<()> {
            *self.metadata.borrow_mut() = m;
            Ok(())
        }
    }

    /// Publishes the App's queued MPRIS updates to `player` as `serve` does and returns, for
    /// every `Track` update, whether Position was reset.
    fn fold(ports: &crate::app::TestPorts, player: &Recorder) -> Vec<bool> {
        let mut resets = Vec::new();
        for u in std::iter::from_fn(|| ports.mpris.try_recv().ok()) {
            futures_lite::future::block_on(crate::mpris::publish_metadata(player, &u))
                .expect("recorder never fails");
            let reset = player.reset.take();
            if matches!(u, MprisUpdate::Track { .. }) {
                resets.push(reset);
            } else {
                assert!(!reset, "only a Track update resets Position");
            }
        }
        resets
    }

    /// Runs one egui pass and returns the window titles the App asked for since the last one.
    fn titles(app: &App) -> Vec<String> {
        let mut out = app.ctx.run_ui(Default::default(), |_| {});
        // Nothing paints in a test; egui panics on a dropped, unapplied texture delta.
        out.textures_delta.clear();
        out.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .filter_map(|c| match c {
                egui::ViewportCommand::Title(t) => Some(t.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_track_start_drops_the_seek_popup() {
        let (mut app, _ports) = App::for_test(Config::default(), None);
        app.ui.seek_key_at = Some(Instant::now());
        app.on_track_started(info("/m/next.opus"), true);
        assert_eq!(app.ui.seek_key_at, None);
    }

    #[test]
    fn refresh_failure_and_fade_never_leave_stale_state() {
        let (mut app, ports) = App::for_test(Config::default(), None);
        let mut a = Track::from_path(PathBuf::from("/m/a.opus"));
        a.title = Some("old".into());
        let mut list = Playlist::new("A");
        list.add([a.clone(), Track::from_path(PathBuf::from("/m/b.opus"))]);
        list.set_current(0);
        app.playlists = vec![list];
        app.playing_list = 0;
        let player = Recorder::default();
        let m = || player.metadata.borrow().clone();

        // A tag refresh of the playing track keeps the cover and the position.
        app.on_track_started(info("/m/a.opus"), false);
        app.on_cover_ready(Path::new("/m/a.opus"), Some("/c/a.jpg".into()));
        let mut fresh = a;
        fresh.title = Some("new".into());
        app.after_entries_refreshed(crate::app::playlists::Refreshed {
            changed: false,
            now: Some(fresh),
        });
        let resets = fold(&ports, &player);
        assert_eq!(m().title(), Some("new"));
        assert_eq!(m().art_url().as_deref(), Some("file:///c/a.jpg"));
        assert_eq!(resets, [true, false]);
        let title = app.now_track.as_ref().and_then(|t| t.title.as_deref());
        assert_eq!(title, Some("new"));
        assert_eq!(titles(&app).last().unwrap(), "new - khz-player");

        // The next track drops the old cover and starts at zero.
        app.on_track_started(info("/m/b.opus"), false);
        let resets = fold(&ports, &player);
        assert_eq!(m().art_url(), None);
        assert_eq!(resets, [true]);
        assert_eq!(titles(&app).last().unwrap(), "b - khz-player");

        // A failed load stops showing the track; MPRIS keeps its metadata and cover (D13).
        app.on_cover_ready(Path::new("/m/b.opus"), Some("/c/b.jpg".into()));
        assert!(fold(&ports, &player).is_empty());
        let before = m();
        assert_eq!(before.art_url().as_deref(), Some("file:///c/b.jpg"));
        app.on_load_failed(Path::new("/m/b.opus"), "x".into(), false);
        assert!(app.now.is_none());
        assert!(app.now_track.is_none());
        assert!(fold(&ports, &player).is_empty());
        assert_eq!(m(), before);
        assert_eq!(titles(&app), ["khz-player"]);

        // A volume change in the middle of the sleep fade keeps the fade gain.
        app.set_state(PlayerState::Playing);
        let t0 = Instant::now();
        app.sleep = crate::app::playback::Sleep::Armed { deadline: t0 };
        app.handle_sleep(t0);
        app.handle_sleep(t0 + Duration::from_secs(5));
        app.set_volume(0.6);
        assert_eq!(app.sleep_gain, 0.25);
        assert_eq!(ports.shared.sleep_gain.load(), 0.25);
    }

    #[test]
    fn a_refresh_that_finds_nothing_different_has_no_effect() {
        let (mut app, ports) = App::for_test(Config::default(), None);
        let mut a = Track::from_path(PathBuf::from("/m/a.opus"));
        a.title = Some("old".into());
        app.library = vec![a.clone()];
        // The length is from playback: the library has none.
        let played = Track {
            duration_ms: Some(60_000),
            ..a
        };
        let mut list = Playlist::new("A");
        list.add([played, Track::from_path(PathBuf::from("/m/b.opus"))]);
        list.set_current(0);
        app.playlists = vec![list];
        app.playing_list = 0;
        app.on_track_started(info("/m/a.opus"), false);
        while ports.mpris.try_recv().is_ok() {}
        while ports.commands.try_recv().is_ok() {}
        titles(&app);

        let scan = |app: &mut App| {
            let (tx, job) = crate::job::fake::<ScanEvent>();
            app.scan = Some(job);
            tx.send(ScanEvent::Done {
                tracks: app.library.clone(),
                updated: 0,
                removed: 0,
                errors: Vec::new(),
            })
            .unwrap();
            app.handle_scan_events();
        };
        scan(&mut app);
        assert!(ports.mpris.try_recv().is_err());
        assert!(ports.commands.try_recv().is_err());
        assert!(titles(&app).is_empty());
        let length = app.now_track.as_ref().and_then(|t| t.duration_ms);
        assert_eq!(length, Some(60_000));

        // A difference is still published.
        app.library[0].title = Some("new".into());
        scan(&mut app);
        assert!(matches!(
            ports.mpris.try_recv(),
            Ok(MprisUpdate::Track { .. })
        ));
        assert_eq!(titles(&app), ["new - khz-player"]);
    }

    #[test]
    fn mpris_names_the_opening_file() {
        let mut cfg = Config::default();
        cfg.video.enabled = false;
        let (mut app, ports) = App::for_test(cfg, None);
        let mut list = Playlist::new("A");
        list.add(["/m/a.opus", "/m/b.opus"].map(|p| Track::from_path(PathBuf::from(p))));
        app.playlists = vec![list];
        app.playing_list = 0;
        let player = Recorder::default();
        let m = || player.metadata.borrow().clone();
        let updates = || std::iter::from_fn(|| ports.mpris.try_recv().ok()).collect::<Vec<_>>();
        let caps = |app: &mut App| {
            app.mpris_caps = None;
            app.handle_mpris(&egui::Context::default());
        };
        let long = |p: &str| TrackInfo {
            duration: Some(Duration::from_secs(60)),
            ..info(p)
        };

        app.play_index(0, 0);
        app.on_track_started(long("/m/a.opus"), false);
        app.set_state(PlayerState::Playing);
        fold(&ports, &player);
        let old_id = m().trackid();
        titles(&app);

        app.play_index(0, 1);
        app.tick_opening(Instant::now() + Duration::from_secs(1));
        let got = updates();
        let [
            track @ MprisUpdate::Track { length: None, .. },
            MprisUpdate::Position(Duration::ZERO),
        ] = &got[..]
        else {
            panic!("{}", got.len());
        };
        futures_lite::future::block_on(crate::mpris::publish_metadata(&player, track)).unwrap();
        assert_eq!(m().title(), Some("b"));
        assert_ne!(m().trackid(), old_id);
        assert_eq!(titles(&app).last().unwrap(), "Opening: b - khz-player");

        // Nothing of the old track replaces it: position, seeking, tags, cover, a late start.
        app.last_mpris_pos = Instant::now() - Duration::from_secs(1);
        caps(&mut app);
        let got = updates();
        assert!(
            matches!(&got[..], [MprisUpdate::Caps(c)] if !c.seek),
            "{}",
            got.len()
        );
        app.set_state(PlayerState::Playing);
        assert!(
            updates()
                .iter()
                .any(|u| matches!(u, MprisUpdate::Position(Duration::ZERO)))
        );
        let fresh = app.now_track.clone();
        app.after_entries_refreshed(crate::app::playlists::Refreshed {
            changed: false,
            now: fresh,
        });
        app.on_cover_ready(Path::new("/m/a.opus"), Some("/c/a.jpg".into()));
        app.on_track_started(long("/m/a.opus"), false);
        assert!(
            !updates()
                .iter()
                .any(|u| matches!(u, MprisUpdate::Track { .. } | MprisUpdate::Art(_)))
        );
        assert_eq!(titles(&app).last().unwrap(), "Opening: b - khz-player");

        app.on_track_started(long("/m/b.opus"), false);
        fold(&ports, &player);
        assert_eq!(m().title(), Some("b"));
        assert_eq!(m().length().map(|l| l.as_secs()), Some(60));
        assert_eq!(titles(&app).last().unwrap(), "b - khz-player");

        // A slow reopen by Play publishes the length again, when it ends or is stopped.
        for stop in [false, true] {
            app.set_state(PlayerState::Stopped);
            app.t_play();
            app.tick_opening(Instant::now() + Duration::from_secs(1));
            fold(&ports, &player);
            assert!(m().length().is_none(), "{stop}");
            if stop {
                app.t_stop();
            } else {
                app.end_reopening();
            }
            fold(&ports, &player);
            assert_eq!(m().length().map(|l| l.as_secs()), Some(60), "{stop}");
        }
    }

    #[test]
    fn matroska_title_reaches_display_and_mpris() {
        let args = [
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=1",
            "-c:a",
            "aac",
            "-metadata",
            "title=Clip",
        ];
        let Some(path) = crate::audio::decoder::fixtures::ffmpeg_fixture(&args, "events-clip.mkv")
        else {
            return;
        };
        let (mut app, ports) = App::for_test(Config::default(), None);
        // A playlist row after a restart: the path only.
        let mut list = Playlist::new("A");
        list.add([Track::from_path(path.clone())]);
        list.set_current(0);
        app.playlists = vec![list];
        app.playing_list = 0;
        let player = Recorder::default();

        app.on_track_started(info(path.to_str().unwrap()), false);
        fold(&ports, &player);
        assert_eq!(player.metadata.borrow().title(), Some("events-clip"));

        app.fill_metadata(vec![app.track_for(&path)]);
        let _ = std::fs::remove_file(&path);
        fold(&ports, &player);
        let row = app.playlists[0].tracks[0].title.as_deref();
        assert_eq!(row, Some("Clip"));
        let now = app.now_track.as_ref().and_then(|t| t.title.as_deref());
        assert_eq!(now, Some("Clip"));
        assert_eq!(titles(&app).last().unwrap(), "Clip - khz-player");
        assert_eq!(player.metadata.borrow().title(), Some("Clip"));
    }

    #[test]
    fn video_length_fills_rows_and_mpris() {
        let (mut app, ports) = App::for_test(Config::default(), None);
        let row = |p: &str| Track::from_path(PathBuf::from(p));
        let own = Track {
            duration_ms: Some(7000),
            ..row("/m/v.mkv")
        };
        let mut a = Playlist::new("A");
        a.add([row("/m/v.mkv"), row("/m/other.mkv")]);
        a.set_current(0);
        let mut b = Playlist::new("B");
        b.add([row("/m/v.mkv"), own.clone()]);
        app.playlists = vec![a, b];
        app.playing_list = 0;
        app.backend = Backend::Video;
        let cur = |path: &str| {
            Some(transport::VideoCur {
                path: path.into(),
                gain: Default::default(),
                loaded: true,
                play: true,
                initial: PlayerState::Playing,
                filled_ms: None,
                since: Instant::now(),
                at: Duration::ZERO,
                answered: true,
            })
        };
        let lengths = |app: &App| -> Vec<Vec<Option<u64>>> {
            app.playlists
                .iter()
                .map(|p| p.tracks.iter().map(|t| t.duration_ms).collect())
                .collect()
        };
        let secs = |s: f64| VideoEvent::Duration(Duration::from_secs_f64(s));
        let micros = |s: f64| Some((s * 1e6) as i64);
        let player = Recorder::default();
        let m = || player.metadata.borrow().clone();
        let length = || m().length().map(|l| l.as_micros());

        app.video_cur = cur("/m/v.mkv");
        app.on_track_started(info("/m/v.mkv"), false);
        app.on_cover_ready(Path::new("/m/v.mkv"), Some("/c/v.jpg".into()));
        assert_eq!(fold(&ports, &player), [true]);
        let id = m().trackid();

        app.apply_video_events(vec![secs(90.021)]);
        assert_eq!(
            lengths(&app),
            [vec![Some(90021), None], vec![Some(90021), Some(7000)]]
        );
        assert_eq!(fold(&ports, &player), [false]);
        assert_eq!(length(), micros(90.021));
        assert_eq!(m().trackid(), id);
        assert_eq!(m().art_url().as_deref(), Some("file:///c/v.jpg"));

        app.apply_video_events(vec![secs(90.021)]);
        assert!(fold(&ports, &player).is_empty());

        app.apply_video_events(vec![secs(91.5)]);
        assert_eq!(
            lengths(&app),
            [vec![Some(91500), None], vec![Some(91500), Some(7000)]]
        );
        assert_eq!(fold(&ports, &player), [false]);
        assert_eq!(length(), micros(91.5));
        assert_eq!(m().trackid(), id);

        // The playing row is gone from the lists: a new load still publishes the length.
        app.playlists = vec![Playlist::new("A")];
        app.video_cur = cur("/m/v.mkv");
        app.on_track_started(info("/m/v.mkv"), false);
        fold(&ports, &player);
        app.apply_video_events(vec![secs(30.0)]);
        assert_eq!(fold(&ports, &player), [false]);
        assert_eq!(length(), micros(30.0));

        // A track that starts with a length keeps it.
        let mut list = Playlist::new("A");
        list.add([own]);
        list.set_current(0);
        app.playlists = vec![list];
        app.video_cur = cur("/m/v.mkv");
        let mut started = info("/m/v.mkv");
        started.duration = Some(Duration::from_secs(7));
        app.on_track_started(started, false);
        fold(&ports, &player);
        app.apply_video_events(vec![secs(30.0)]);
        assert_eq!(lengths(&app), [vec![Some(7000)]]);
        assert!(fold(&ports, &player).is_empty());

        // A newer load is waiting to start: the shown track's length is not its length.
        app.playlists[0].add([row("/m/v.mkv"), row("/m/w.mkv")]);
        app.video_cur = cur("/m/w.mkv");
        app.apply_video_events(vec![secs(40.0)]);
        app.fill_length();
        assert_eq!(lengths(&app), [vec![Some(7000), None, None]]);
        assert!(fold(&ports, &player).is_empty());
    }

    #[test]
    fn open_uri_play_rule() {
        assert!(open_uri_plays(PlayerState::Stopped, false));
        assert!(!open_uri_plays(PlayerState::Stopped, true));
        assert!(!open_uri_plays(PlayerState::Playing, false));
        assert!(!open_uri_plays(PlayerState::Paused, false));
        assert!(open_plays(
            Opener::SecondLaunch,
            PlayerState::Playing,
            false
        ));
        assert!(!open_plays(
            Opener::MprisOpenUri,
            PlayerState::Playing,
            false
        ));
    }

    #[test]
    fn second_launch_plays_in_every_state() {
        for s in [
            PlayerState::Playing,
            PlayerState::Paused,
            PlayerState::Stopped,
        ] {
            for pending in [false, true] {
                assert!(
                    open_plays(Opener::SecondLaunch, s, pending),
                    "{s:?} pending={pending}"
                );
            }
        }
    }

    #[test]
    fn plain_open_uri_never_interrupts() {
        assert!(!open_plays(
            Opener::MprisOpenUri,
            PlayerState::Playing,
            false
        ));
        assert!(!open_plays(
            Opener::MprisOpenUri,
            PlayerState::Paused,
            false
        ));
        assert!(open_plays(
            Opener::MprisOpenUri,
            PlayerState::Stopped,
            false
        ));
        assert!(!open_plays(
            Opener::MprisOpenUri,
            PlayerState::Stopped,
            true
        ));
    }

    #[test]
    fn forward_paths_keep_order() {
        let uris = vec![
            "file:///m/b.mp3".to_string(),
            "http://x/y".to_string(),
            "file:///m/a%20b.mp3".to_string(),
        ];
        let (paths, bad) = forward_paths(&uris);
        assert_eq!(
            paths,
            vec![PathBuf::from("/m/b.mp3"), PathBuf::from("/m/a b.mp3")]
        );
        assert_eq!(bad, vec!["http://x/y".to_string()]);
    }

    #[test]
    fn forward_is_one_playing_request() {
        let uris = vec!["file:///m/b.mp3".to_string(), "file:///m/a.mp3".to_string()];
        let (reqs, bad) = forward_requests(&uris, PlayerState::Playing, true);
        assert!(bad.is_empty());
        assert_eq!(
            reqs,
            vec![(
                vec![PathBuf::from("/m/b.mp3"), PathBuf::from("/m/a.mp3")],
                true
            )]
        );
        assert!(
            forward_requests(&[], PlayerState::Stopped, false)
                .0
                .is_empty()
        );
    }

    /// Repeat one on a file that breaks at its first packet reports it again and again.
    #[test]
    fn a_repeated_message_about_a_file_is_shown_anew() {
        let (mut app, _ports) = App::for_test(Config::default(), None);
        app.feed_engine((0..4).map(|_| Event::Error {
            path: Some("/nonexistent/khz/a.wav".into()),
            msg: "no way".into(),
        }));
        let said: Vec<_> = app.ui.toasts.iter().map(|t| (t.0.as_str(), t.2)).collect();
        assert_eq!(said, [("a.wav: no way", Severity::Failure)]);
    }

    #[test]
    fn a_repeated_message_without_a_file_is_shown_anew() {
        let (mut app, _ports) = App::for_test(Config::default(), None);
        let error = |msg: &str| Event::Error {
            path: None,
            msg: msg.into(),
        };
        app.feed_engine([error("no way")]);
        let first = app.ui.toasts[0].1;
        std::thread::sleep(Duration::from_millis(2));
        app.feed_engine((0..4).map(|_| error("no way")));
        assert_eq!(app.ui.toasts.len(), 1, "{:?}", app.ui.toasts);
        assert!(app.ui.toasts[0].1 > first);
        app.feed_engine([error("other")]);
        let said: Vec<_> = app.ui.toasts.iter().map(|t| (t.0.as_str(), t.2)).collect();
        assert_eq!(
            said,
            [("no way", Severity::Failure), ("other", Severity::Failure)]
        );
    }

    fn ev_all() -> Vec<Event> {
        vec![
            Event::Loaded {
                info: info("/a"),
                token: 1,
            },
            Event::Advanced {
                info: info("/a"),
                token: 1,
            },
            Event::StateChanged(PlayerState::Stopped),
            Event::TrackEnded { token: 1 },
            Event::Seeked {
                pos: Duration::ZERO,
                token: 1,
            },
            Event::Error {
                path: None,
                msg: "x".into(),
            },
            Event::LoadFailed {
                path: "/a".into(),
                msg: "x".into(),
                play: true,
                token: 1,
            },
        ]
    }

    /// A list of files without sound ends by itself; repeat one stops at the first.
    #[test]
    fn a_list_without_sound_stops_after_one_pass() {
        use crate::audio::Command;

        for (repeat, rows, loads) in [
            (Repeat::One, 3, 1),
            (Repeat::All, 3, 3),
            (Repeat::All, 1, 1),
            (Repeat::Off, 3, 3),
        ] {
            for shuffle in [false, true] {
                let case = format!("{repeat:?}, {rows} rows, shuffle {shuffle}");
                let mut cfg = Config::default();
                cfg.video.enabled = false;
                cfg.repeat = repeat;
                cfg.shuffle = shuffle;
                let (mut app, ports) = App::for_test(cfg, None);
                let mut list = Playlist::new("A");
                list.add((0..rows).map(|i| Track::from_path(format!("/m/{i}.wav").into())));
                app.playlists = vec![list];
                app.play_index(0, 0);
                let mut seen = Vec::new();
                while seen.len() < 20 {
                    let next = std::iter::from_fn(|| ports.commands.try_recv().ok())
                        .filter_map(|c| match c {
                            Command::Load { path, .. } => Some(path),
                            _ => None,
                        })
                        .last();
                    let Some(path) = next else {
                        break;
                    };
                    seen.push(path.clone());
                    // The engine opens the file and then finds no frame in it.
                    app.on_track_started(info(path.to_str().unwrap()), false);
                    app.on_load_failed(&path, "The file has no sound".into(), true);
                }
                assert_eq!(seen.len(), loads, "{case}: {seen:?}");
                if repeat == Repeat::One {
                    assert!(app.failed.contains(&seen[0]), "{case}");
                    assert!(
                        app.ui
                            .toasts
                            .iter()
                            .any(|t| t.0 == "0.wav: The file has no sound"),
                        "{case}"
                    );
                }
            }
        }
    }

    fn info(p: &str) -> TrackInfo {
        TrackInfo {
            path: p.into(),
            sample_rate: None,
            channels: Some(2),
            duration: None,
            kbps: None,
            codec: String::new(),
        }
    }

    #[test]
    fn engine_events_filtered_while_video() {
        for ev in ev_all() {
            assert!(engine_event_applies(Backend::Engine, &ev));
            let failure = matches!(ev, Event::Error { .. } | Event::LoadFailed { .. });
            assert_eq!(engine_event_applies(Backend::Video, &ev), failure, "{ev:?}");
        }
    }

    #[test]
    fn video_events_filtered_by_path() {
        let (a, b) = (PathBuf::from("/a"), PathBuf::from("/b"));
        let started = VideoEvent::Started(a.clone());
        let ended = VideoEvent::Ended {
            path: a.clone(),
            error: None,
        };
        for ev in [&started, &ended] {
            assert!(video_event_applies(ev, Some(&a)));
            assert!(!video_event_applies(ev, Some(&b)));
            assert!(!video_event_applies(ev, None));
        }
        for ev in [
            VideoEvent::Paused(true),
            VideoEvent::Duration(Duration::ZERO),
            VideoEvent::Seeked(Duration::ZERO),
            VideoEvent::Key(Action::SpeedReset),
        ] {
            assert!(video_event_applies(&ev, Some(&a)));
            assert!(!video_event_applies(&ev, None));
        }
        assert!(video_event_applies(&VideoEvent::WindowClosed, None));
    }

    fn rows(paths: &[&str]) -> Playlist {
        let mut p = Playlist::new("t");
        p.add(paths.iter().map(|s| Track::from_path(PathBuf::from(s))));
        p
    }

    fn three(current: usize) -> Playlist {
        let mut p = rows(&["/m/0.mp3", "/m/1.mp3", "/m/2.mp3"]);
        p.set_current(current);
        p
    }

    #[test]
    fn gapless_sync_follows_engine() {
        let mut p = three(0);
        sync_gapless(&mut p, Repeat::Off, false, Path::new("/m/1.mp3"));
        assert_eq!(p.current, Some(1));

        let mut p = rows(&["/m/a", "/m/b", "/m/a"]);
        p.set_current(1);
        sync_gapless(&mut p, Repeat::Off, false, Path::new("/m/a"));
        assert_eq!(p.current, Some(2));

        let mut p = three(0);
        p.enqueue(2);
        sync_gapless(&mut p, Repeat::Off, false, Path::new("/m/2.mp3"));
        assert_eq!(p.current, Some(2));
        assert_eq!(p.queue_pos(2), None);

        let mut p = three(0);
        sync_gapless(&mut p, Repeat::Off, false, Path::new("/m/2.mp3"));
        assert_eq!(p.current, Some(2));

        let mut p = three(2);
        sync_gapless(&mut p, Repeat::One, false, Path::new("/m/2.mp3"));
        assert_eq!(p.current, Some(2));

        // Repeat::One on the second of two equal paths keeps that row.
        let mut p = rows(&["/m/a", "/m/b", "/m/a"]);
        p.set_current(2);
        sync_gapless(&mut p, Repeat::One, false, Path::new("/m/a"));
        assert_eq!(p.current, Some(2));

        let mut p = three(0);
        sync_gapless(&mut p, Repeat::Off, false, Path::new("/x"));
        assert_eq!(p.current, Some(0));

        let mut p = three(2);
        sync_gapless(&mut p, Repeat::All, false, Path::new("/m/0.mp3"));
        assert_eq!(p.current, Some(0));
        let mut p = three(2);
        sync_gapless(&mut p, Repeat::Off, false, Path::new("/m/0.mp3"));
        assert_eq!(p.current, Some(0));
    }

    #[test]
    fn skip_after_failure_counts_streak() {
        let cur = Path::new("/m/1.mp3");
        let mut n = 0;
        assert!(!skip_after_failure(
            Some(Path::new("/other")),
            cur,
            3,
            &mut n
        ));
        assert_eq!(n, 0);
        assert!(!skip_after_failure(None, cur, 3, &mut n));
        assert_eq!(n, 0);
        assert!(skip_after_failure(Some(cur), cur, 3, &mut n));
        assert!(skip_after_failure(Some(cur), cur, 3, &mut n));
        assert!(!skip_after_failure(Some(cur), cur, 3, &mut n));
        assert_eq!(n, 0);
    }

    /// A shuffle round of six rows with loaded, stopped, paused, queued and picked rows,
    /// and in every second round an undone removal of the current one, plays each row once.
    #[test]
    fn key_check_every_row_once() {
        use crate::library::Track;
        use crate::playlist::Playlist;
        use rand::Rng;
        use rand::seq::IndexedRandom;

        /// The engine reports the current row as started, then `state`.
        fn start(app: &mut App, state: PlayerState) -> usize {
            let row = app.playlists[0].current.expect("a current row");
            let path = app.playlists[0].tracks[row].path.to_str().unwrap();
            app.on_track_started(info(path), false);
            app.set_state(state);
            row
        }

        let mut rng = rand::rng();
        for round in 0..300 {
            let mut cfg = Config {
                shuffle: true,
                repeat: Repeat::Off,
                ..Config::default()
            };
            cfg.video.enabled = false;
            let (mut app, _ports) = App::for_test(cfg, None);
            let mut list = Playlist::new("a");
            list.add((0..6).map(|i| Track::from_path(format!("/k/{i}.mp3").into())));
            list.current = Some(rng.random_range(0..6));
            app.playlists = vec![list];
            app.active = 0;
            app.playing_list = 0;
            // Loaded, not played.
            start(&mut app, PlayerState::Stopped);
            app.playlists[0].peek_next(Repeat::Off, true, true);

            let mut heard: Vec<usize> = Vec::new();
            let mut unheard = |app: &App, heard: &[usize]| -> usize {
                let rows: Vec<usize> = (0..6)
                    .filter(|r| !heard.contains(r) && app.playlists[0].current != Some(*r))
                    .collect();
                *rows.choose(&mut rng).expect("an unheard row")
            };
            for state in [
                PlayerState::Stopped,
                PlayerState::Paused,
                PlayerState::Playing,
                PlayerState::Playing,
            ] {
                let row = unheard(&app, &heard);
                app.play_index(0, row);
                start(&mut app, state);
                if state == PlayerState::Playing {
                    heard.push(row);
                }
            }

            let queued = unheard(&app, &heard);
            app.playlists[0].enqueue(queued);
            app.next();
            assert_eq!(
                start(&mut app, PlayerState::Playing),
                queued,
                "round {round}"
            );
            heard.push(queued);

            if round % 2 == 1 {
                app.remove_rows(0, |p| p.remove(&[queued].into()));
                app.undo_removal();
                assert_eq!(app.playlists[0].current, Some(queued), "round {round}");
                heard = vec![queued];
            }

            let mut stopped = false;
            for _ in 0..12 {
                let before = app.playlists[0].current;
                app.set_state(PlayerState::Stopped);
                app.on_track_end();
                if app.playlists[0].current == before {
                    stopped = true;
                    break;
                }
                heard.push(start(&mut app, PlayerState::Playing));
            }
            assert!(stopped, "round {round}: playback goes on: {heard:?}");
            let mut rows = heard.clone();
            rows.sort_unstable();
            assert_eq!(rows, [0, 1, 2, 3, 4, 5], "round {round}: heard {heard:?}");
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::config::test_dir;
    use std::collections::BTreeSet;
    use std::os::unix::ffi::OsStrExt;

    #[test]
    fn cover_pending_ends_with_the_newest_answer() {
        let (mut app, _ports) = App::for_test(Config::default(), None);
        // A worker that never answers: the test sends each answer itself.
        let (tx, _requests) = crossbeam_channel::unbounded();
        app.cover_req = Some(tx);
        let answer = |app: &mut App, slot, generation| {
            let path = PathBuf::from("/m/a.mp3");
            app.cover_tx.send((slot, generation, path, None)).unwrap();
            app.handle_cover_events();
        };
        assert!(!app.cover_pending());
        app.request_cover(CoverSlot::Now, "/m/a.mp3".into());
        assert!(app.cover_pending());
        app.request_cover(CoverSlot::Now, "/m/a.mp3".into());
        app.request_cover(CoverSlot::Info, "/m/a.mp3".into());
        answer(&mut app, CoverSlot::Now, 1);
        assert!(app.cover_pending(), "an older answer");
        answer(&mut app, CoverSlot::Info, 1);
        assert!(app.cover_pending(), "an answer for the info window");
        // As after a failed load: the answer finds no current track.
        assert!(app.now.is_none());
        answer(&mut app, CoverSlot::Now, 2);
        assert!(!app.cover_pending(), "the newest answer");
    }

    #[test]
    fn stale_cover_answer_is_dropped() {
        let mut g = CoverGens::default();
        let a = g.bump(CoverSlot::Now);
        let b = g.bump(CoverSlot::Now);
        let older = (
            CoverSlot::Now,
            a,
            PathBuf::from("/m/a.mp3"),
            Some(PathBuf::from("/c/a.jpg")),
        );
        let newer = (
            CoverSlot::Now,
            b,
            PathBuf::from("/m/b.mp3"),
            Some(PathBuf::from("/c/b.jpg")),
        );

        let got = fresh_answers(&g, vec![older.clone(), newer.clone()]);
        assert_eq!(
            got,
            vec![newer.clone()],
            "older answer before the newer one"
        );

        let got = fresh_answers(&g, vec![newer.clone(), older.clone()]);
        assert_eq!(got, vec![newer], "stale answer after the newer one");

        let future = (CoverSlot::Now, b + 1, PathBuf::from("/m/c.mp3"), None);
        assert!(
            fresh_answers(&g, vec![future]).is_empty(),
            "an answer newer than every request is not current"
        );
    }

    #[test]
    fn cover_slots_have_separate_generations() {
        let mut g = CoverGens::default();
        let info = g.bump(CoverSlot::Info);
        let first_now = g.bump(CoverSlot::Now);
        let second_now = g.bump(CoverSlot::Now);
        let info_answer = (CoverSlot::Info, info, PathBuf::from("/m/i.mp3"), None);
        let stale_now = (CoverSlot::Now, first_now, PathBuf::from("/m/n.mp3"), None);

        // Now requests do not invalidate the Info slot.
        assert!(g.is_current(CoverSlot::Info, info));
        assert_eq!(
            fresh_answers(&g, vec![info_answer.clone()]),
            vec![info_answer]
        );
        // Within the Now slot only the newest generation is current.
        assert!(!g.is_current(CoverSlot::Now, first_now));
        assert!(g.is_current(CoverSlot::Now, second_now));
        assert!(fresh_answers(&g, vec![stale_now]).is_empty());
    }

    #[test]
    fn cover_worker_answers_last_request_per_slot() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let (out_tx, out_rx) = crossbeam_channel::unbounded();
        for req in [
            (CoverSlot::Now, 1, PathBuf::from("/m/a.mp3")),
            (CoverSlot::Info, 1, PathBuf::from("/m/x.mp3")),
            (CoverSlot::Now, 2, PathBuf::from("/m/b.mp3")),
            (CoverSlot::Info, 2, PathBuf::from("/m/y.mp3")),
            (CoverSlot::Now, 3, PathBuf::from("/m/c.mp3")),
        ] {
            tx.send(req).unwrap();
        }
        drop(tx);
        let looked = std::cell::RefCell::new(Vec::new());
        cover_worker(
            rx,
            out_tx,
            |p| {
                looked.borrow_mut().push(p.to_path_buf());
                None
            },
            || {},
        );
        let got: Vec<_> = out_rx.try_iter().collect();
        assert_eq!(
            got,
            vec![
                (CoverSlot::Now, 3, PathBuf::from("/m/c.mp3"), None),
                (CoverSlot::Info, 2, PathBuf::from("/m/y.mp3"), None),
            ]
        );
        assert_eq!(
            *looked.borrow(),
            vec![PathBuf::from("/m/c.mp3"), PathBuf::from("/m/y.mp3")],
            "one lookup per answered slot"
        );
    }

    #[test]
    fn cover_worker_looks_up_only_the_last_waiting_request() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let (out_tx, out_rx) = crossbeam_channel::unbounded();
        for id in 1..=3 {
            tx.send((CoverSlot::Now, id, PathBuf::from(format!("/m/{id}.mp3"))))
                .unwrap();
        }
        drop(tx);
        let looked = std::cell::RefCell::new(Vec::new());
        cover_worker(
            rx,
            out_tx,
            |p| {
                looked.borrow_mut().push(p.to_path_buf());
                None
            },
            || {},
        );
        let got: Vec<_> = out_rx.try_iter().collect();
        assert_eq!(
            got,
            vec![(CoverSlot::Now, 3, PathBuf::from("/m/3.mp3"), None)]
        );
        assert_eq!(looked.borrow().len(), 1);
    }

    #[test]
    fn rescan_after_cases() {
        let a = [PathBuf::from("/a")];
        let b = [PathBuf::from("/b")];
        assert_eq!(rescan_after(full(true), true, &a, &a), full(true), "forced");
        assert_eq!(rescan_after(full(false), false, &a, &b), full(false));
        assert_eq!(rescan_after(None, true, &a, &b), full(false));
        assert_eq!(rescan_after(None, true, &a, &a), None);
        assert_eq!(rescan_after(None, false, &a, &b), None);

        let paths = Some(ScanAsk {
            request: ScanRequest::Paths(vec![PathBuf::from("/a/x.mp3")].into()),
            quiet: true,
        });
        assert_eq!(rescan_after(paths.clone(), true, &a, &b), full(false));
        assert_eq!(rescan_after(paths.clone(), false, &a, &b), paths);
        assert_eq!(rescan_after(paths.clone(), true, &a, &a), paths);
        let quiet = full(false).map(|a| ScanAsk { quiet: true, ..a });
        assert_eq!(rescan_after(quiet.clone(), true, &a, &b), quiet);
    }

    /// A visible full scan, as a queued one.
    fn full(force: bool) -> Option<ScanAsk> {
        Some(ScanAsk {
            request: ScanRequest::Full { force },
            quiet: false,
        })
    }

    #[test]
    fn a_pick_in_another_spelling_is_not_added_twice() {
        let mut roots = vec![PathBuf::from("~/m"), PathBuf::from("/x/a/../b")];
        let keep = roots.clone();
        let picks = vec![expand_tilde(Path::new("~/m")), PathBuf::from("/x/b")];
        let (added, refused) = add_library_roots(&mut roots, picks);
        assert_eq!((added, refused), (false, Vec::new()));
        assert_eq!(roots, keep);
    }

    #[test]
    fn non_utf8_root_refused() {
        let bad = PathBuf::from(std::ffi::OsStr::from_bytes(b"/m\xffusic"));
        let a = PathBuf::from("/a");
        let mut roots = Vec::new();
        let (added, refused) =
            add_library_roots(&mut roots, vec![bad.clone(), a.clone(), a.clone()]);
        assert!(added);
        assert_eq!(roots, vec![a.clone()]);
        assert_eq!(refused, vec![bad]);
        let (added, _) = add_library_roots(&mut roots, vec![a]);
        assert!(!added);

        // The picker gives the full path of a folder the config spells with `~`.
        let mut roots = vec![PathBuf::from("~/m")];
        let (added, _) = add_library_roots(&mut roots, vec![expand_tilde(Path::new("~/m"))]);
        assert!(!added);
        assert_eq!(roots, [PathBuf::from("~/m")]);
    }

    /// An app whose only music folders are `roots`, never the user's own.
    fn app_with_roots(roots: Vec<PathBuf>) -> (App, crate::app::TestPorts) {
        let cfg = Config {
            library_roots: roots,
            ..Config::default()
        };
        App::for_test(cfg, None)
    }

    /// Delivers `paths` as the answer of the music folder picker.
    fn pick(app: &mut App, paths: Vec<PathBuf>) {
        let (tx, rx) = crossbeam_channel::unbounded();
        app.dialog = Some(rx);
        let purpose = Purpose::LibraryRoot;
        tx.send(crate::dialog::Picked { purpose, paths }).unwrap();
        app.handle_dialog();
    }

    fn queued_notices(app: &App) -> usize {
        let queued = |t: &&(String, _, _)| t.0 == "Library scan queued";
        app.ui.toasts.iter().filter(queued).count()
    }

    #[test]
    fn a_picked_folder_is_scanned_at_once() {
        let (a, b) = (test_dir("pick-a"), test_dir("pick-b"));
        let bad = PathBuf::from(std::ffi::OsStr::from_bytes(b"/m\xffusic"));
        let (mut app, _ports) = app_with_roots(Vec::new());
        pick(&mut app, vec![a.clone(), bad, b.clone()]);
        assert!(app.scan.is_some() && app.scan_progress.is_some());
        assert_eq!(app.scan_roots, [a, b]);
        assert_eq!(app.scan_queued, None, "one scan for the whole pick");
        assert_eq!(queued_notices(&app), 0);
        assert!(app.cfg_changed.is_some());
    }

    #[test]
    fn an_empty_pick_adds_no_folder() {
        for picked in [Vec::new(), vec![""], vec!["  "]] {
            let what = format!("{picked:?}");
            let (mut app, _ports) = app_with_roots(Vec::new());
            let toasts = app.ui.toasts.len();
            pick(&mut app, picked.into_iter().map(PathBuf::from).collect());
            assert!(app.cfg.library_roots.is_empty(), "{what}");
            assert!(app.scan.is_none(), "{what}");
            assert_eq!(app.scan_queued, None, "{what}");
            assert_eq!(app.cfg_changed, None, "{what}");
            assert_eq!(app.ui.toasts.len(), toasts, "{what}");
        }

        let a = test_dir("empty-pick-a");
        let (mut app, _ports) = app_with_roots(Vec::new());
        pick(&mut app, vec![PathBuf::new(), a.clone()]);
        assert!(app.scan.is_some());
        assert_eq!(app.scan_roots, std::slice::from_ref(&a));
        assert_eq!(app.cfg.library_roots, std::slice::from_ref(&a));

        let old = test_dir("empty-pick-old");
        let (mut app, _ports) = app_with_roots(vec![old.clone()]);
        let (_tx, job) = crate::job::fake::<ScanEvent>();
        app.scan = Some(job);
        app.scan_progress = Some((0, 0));
        app.scan_roots = vec![old];
        pick(&mut app, vec![PathBuf::new()]);
        assert_eq!(app.scan_queued, None, "during a scan");
    }

    #[test]
    fn a_folder_added_during_a_scan_is_scanned_after_it() {
        let (old, new) = (test_dir("during-old"), test_dir("during-new"));
        // Every case runs before the verdict, so a failure names all the ends it breaks.
        let mut wrong = Vec::new();
        for end in ["done", "error", "lost"] {
            for before in [None, full(true)] {
                let what = format!("{end}, queued {before:?}");
                let (mut app, _ports) = app_with_roots(vec![old.clone()]);
                let (tx, job) = crate::job::fake::<ScanEvent>();
                app.scan = Some(job);
                app.scan_progress = Some((0, 0));
                app.scan_roots = vec![old.clone()];
                app.scan_queued = before.clone();
                pick(&mut app, vec![new.clone()]);
                let kind = full(before.is_some());
                if app.scan_queued != kind || queued_notices(&app) != 1 {
                    wrong.push(format!("{what}: queued {:?} at the pick", app.scan_queued));
                }
                assert_eq!(app.scan_roots, std::slice::from_ref(&old), "{what}");

                match end {
                    "done" => tx
                        .send(ScanEvent::Done {
                            tracks: Vec::new(),
                            updated: 0,
                            removed: 0,
                            errors: Vec::new(),
                        })
                        .unwrap(),
                    "error" => tx.send(ScanEvent::Error("broken".into())).unwrap(),
                    _ => drop(tx),
                }
                app.handle_scan_events();
                let both = [old.clone(), new.clone()];
                if app.scan.is_none() || app.scan_roots != both || app.scan_queued.is_some() {
                    wrong.push(format!("{what}: the new folder is not scanned after it"));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn a_pick_that_adds_nothing_starts_no_scan() {
        let old = test_dir("nothing-old");
        // A folder that does not exist, so that even a wrong scan of it reads no music.
        let tilde = PathBuf::from("~/khz-test-no-such-folder");
        let roots = vec![old.clone(), tilde.clone()];
        let bad = PathBuf::from(std::ffi::OsStr::from_bytes(b"/m\xffusic"));
        for picked in [
            Vec::new(),
            vec![old.clone()],
            vec![expand_tilde(&tilde)],
            vec![bad],
        ] {
            for scanning in [false, true] {
                let what = format!("{picked:?}, scanning {scanning}");
                let (mut app, _ports) = app_with_roots(roots.clone());
                let fake = scanning.then(crate::job::fake::<ScanEvent>);
                let (_tx, job) = fake.unzip();
                app.scan = job;
                pick(&mut app, picked.clone());
                assert_eq!(app.scan.is_some(), scanning, "{what}");
                assert_eq!(app.scan_queued, None, "{what}");
                assert_eq!(app.cfg.library_roots, roots, "{what}");
            }
        }

        // A folder inside a listed one is added, and so scanned.
        let inner = old.join("inner");
        std::fs::create_dir(&inner).unwrap();
        let (mut app, _ports) = app_with_roots(vec![old]);
        pick(&mut app, vec![inner]);
        assert!(app.scan.is_some());

        // A removal starts none.
        let (mut app, _ports) = app_with_roots(roots);
        app.update_cfg(|c| {
            c.library_roots.remove(0);
        });
        assert!(app.scan.is_none() && app.scan_queued.is_none());
    }

    fn done(tracks: Vec<Track>, errors: Vec<String>) -> ScanEvent {
        ScanEvent::Done {
            tracks,
            updated: 0,
            removed: 0,
            errors,
        }
    }

    /// Feeds the scan's events to the app until `until` holds.
    #[track_caller]
    fn pump(app: &mut App, until: impl Fn(&App) -> bool) {
        let start = Instant::now();
        while !until(app) {
            assert!(start.elapsed() < Duration::from_secs(10), "the scan hangs");
            app.handle_scan_events();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn the_end_of_a_measurement_is_told_and_stored_values_are_reloaded() {
        use crate::app::Measuring;
        use crate::loudness::{LoudnessEvent, LoudnessReport};

        let report = |measured, failed: usize| LoudnessReport {
            measured,
            failed: vec![("/m/a".into(), "gone".into()); failed],
            ..Default::default()
        };
        let cancelled = |measured, failed| LoudnessReport {
            cancelled: true,
            ..report(measured, failed)
        };
        let broken = |measured| LoudnessReport {
            error: Some("disk full".into()),
            ..report(measured, 0)
        };
        let nothing = "Nothing to measure: every track has a gain or was measured before";
        // (the report, or none for a lost job; the message; a failure; a reload)
        let cases = [
            (
                Some(report(12, 0)),
                "Loudness measured: 12 tracks",
                false,
                true,
            ),
            (
                Some(report(1, 2)),
                "Loudness measured: 1 track, 2 failed (see the log)",
                false,
                true,
            ),
            (
                Some(report(0, 2)),
                "Loudness measured: 0 tracks, 2 failed (see the log)",
                false,
                false,
            ),
            (Some(report(0, 0)), nothing, false, false),
            (
                Some(cancelled(12, 0)),
                "Measuring cancelled: 12 tracks measured",
                false,
                true,
            ),
            (
                Some(cancelled(0, 1)),
                "Measuring cancelled: 0 tracks measured, 1 failed (see the log)",
                false,
                false,
            ),
            (
                Some(broken(3)),
                "Measuring loudness failed: disk full",
                true,
                true,
            ),
            (
                Some(broken(0)),
                "Measuring loudness failed: disk full",
                true,
                false,
            ),
            (None, "Measuring loudness stopped unexpectedly", true, true),
        ];
        for (report, message, failure, reload) in cases {
            let db = db::open_memory().unwrap();
            let (mut app, _ports) = App::for_test(Config::default(), Some(db));
            let (tx, run) = Measuring::fake();
            app.loudness = Some(run);
            tx.send(LoudnessEvent::Progress { done: 3, total: 12 })
                .unwrap();
            app.handle_loudness_events();
            assert_eq!(app.loudness.as_ref().unwrap().progress, (3, 12));
            match report {
                Some(report) => tx.send(LoudnessEvent::Done(report)).unwrap(),
                None => drop(tx),
            }
            app.handle_loudness_events();
            assert!(app.loudness.is_none(), "{message}");
            let toasts: Vec<_> = app
                .ui
                .toasts
                .iter()
                .map(|t| (t.0.as_str(), t.2 == Severity::Failure))
                .collect();
            assert_eq!(toasts, [(message, failure)]);
            app.handle_download_events();
            assert_eq!(
                app.dl.upserts_started.len(),
                usize::from(reload),
                "{message}"
            );
        }
    }

    #[test]
    fn a_track_is_played_at_the_level_that_ffmpeg_measures() {
        use crate::audio::decoder::fixtures::ffmpeg_fixture;
        use crate::audio::{Command, RG_ALBUM, RG_TRACK, replay_gain_factor};
        use crate::library::ReplayGain;
        use crate::loudness::{ffmpeg_lufs, ffmpeg_peak};

        const UNTAGGED_DB: f32 = -9.0;
        let dir = test_dir("rg-through-app");
        let root = dir.join("music");
        std::fs::create_dir(&root).unwrap();
        // A 1 kHz sine of `volume` times an eighth of full scale, put into the library.
        let put = |name: &str, volume: &str, secs: &str, tags: &[&str]| {
            let source = format!("sine=frequency=1000:duration={secs},volume={volume}");
            let mut args = vec!["-f", "lavfi", "-i", &source, "-sample_fmt", "s16"];
            args.extend(tags.iter().flat_map(|tag| ["-metadata", tag]));
            let made = ffmpeg_fixture(&args, name)?;
            let file = root.join(name);
            std::fs::copy(made, &file).unwrap();
            Some(file)
        };
        let album = "album=One";
        let tags = [
            album,
            "REPLAYGAIN_TRACK_GAIN=-5.00 dB",
            "REPLAYGAIN_TRACK_PEAK=0.25",
        ];
        let (Some(loud), Some(quiet), Some(tagged), Some(alone)) = (
            put("loud.flac", "4", "10", &[album]),
            put("quiet.flac", "1.2", "10", &[album]),
            put("tagged.flac", "2", "10", &tags),
            put("alone.flac", "3", "10", &[]),
        ) else {
            return;
        };

        // The factor that the measurement of ffmpeg asks for.
        let gain_of = |lufs: f64| Some((-18.0 - lufs) as f32);
        let lufs = |file: &Path| ffmpeg_lufs(&["-i".as_ref(), file.as_os_str()], None, "");
        let inputs: Vec<_> = [&loud, &quiet, &tagged]
            .iter()
            .flat_map(|f| ["-i".as_ref(), f.as_os_str()])
            .collect();
        let album_gain = gain_of(ffmpeg_lufs(&inputs, Some("concat=n=3:v=0:a=1,"), ""));
        let album_peak = [&loud, &quiet, &tagged]
            .map(|f| ffmpeg_peak(f, ""))
            .into_iter()
            .fold(0.0, f32::max);
        let measured = |file: &Path, in_album: bool| ReplayGain {
            track_gain_db: gain_of(lufs(file)),
            track_peak: Some(ffmpeg_peak(file, "")),
            album_gain_db: album_gain.filter(|_| in_album),
            album_peak: in_album.then_some(album_peak),
        };
        let from_tags = ReplayGain {
            track_gain_db: Some(-5.0),
            track_peak: Some(0.25),
            ..Default::default()
        };
        let mut expected = vec![
            (loud.clone(), measured(&loud, true)),
            (quiet.clone(), measured(&quiet, true)),
            (tagged.clone(), from_tags),
            (alone.clone(), measured(&alone, false)),
        ];
        let factor = |gain: &ReplayGain, mode| replay_gain_factor(gain, mode, 0.0, UNTAGGED_DB);
        // The peak cap would hide a wrong loudness, and album mode must have something to change.
        for (file, gain) in &expected {
            for mode in [RG_TRACK, RG_ALBUM] {
                let peak = gain.track_peak.unwrap().max(gain.album_peak.unwrap_or(0.0));
                assert!(factor(gain, mode) < 0.99 / peak, "{file:?} is capped");
            }
        }
        for (file, gain) in &expected[..2] {
            let apart = factor(gain, RG_TRACK) / factor(gain, RG_ALBUM);
            assert!(apart.log10().abs() * 20.0 > 1.0, "{file:?}: {apart}");
        }

        let mut cfg = Config {
            library_roots: vec![root.clone()],
            ..Config::default()
        };
        cfg.video.enabled = false;
        let db_path = dir.join("library.db");
        let (mut app, ports) = App::for_test(cfg, Some(db::open(&db_path).unwrap()));
        app.db_path = db_path;
        app.rescan();
        pump(&mut app, |a| a.scan.is_none());
        app.playlists[0].add(app.library.clone());
        assert_eq!(app.playlists[0].len(), 4);

        app.start_loudness();
        let start = Instant::now();
        while app.loudness.is_some() {
            assert!(start.elapsed() < Duration::from_secs(20), "it hangs");
            app.handle_loudness_events();
            std::thread::sleep(Duration::from_millis(1));
        }
        app.handle_download_events();
        crate::app::downloads::finish_upserts(&mut app);

        let check = |app: &mut App, expected: &[(PathBuf, ReplayGain)], when: &str| {
            for (file, want) in expected {
                let row = app.playlists[0].tracks.iter().position(|t| &t.path == file);
                app.play_index(0, row.unwrap());
                let loaded = ports.commands.try_iter().filter_map(|c| match c {
                    Command::Load { path, gain, .. } => Some((path, gain)),
                    _ => None,
                });
                let (path, gain) = loaded.last().expect("nothing loaded");
                assert_eq!(&path, file);
                for mode in [RG_TRACK, RG_ALBUM] {
                    let (have, want) = (factor(&gain, mode), factor(want, mode));
                    let off = (have / want).log10().abs() * 20.0;
                    assert!(
                        off <= 0.1,
                        "{when}, {file:?}, mode {mode}: {have}, not {want}"
                    );
                }
            }
        };
        check(&mut app, &expected, "measured");

        assert!(put("alone.flac", "2", "3", &[]).is_some());
        app.rescan();
        pump(&mut app, |a| a.scan.is_none());
        expected[3].1 = ReplayGain::default();
        check(&mut app, &expected, "replaced and scanned");

        app.reread_tags();
        pump(&mut app, |a| a.scan.is_none());
        check(&mut app, &expected, "tags re-read");
    }

    #[test]
    fn one_measurement_runs_at_a_time() {
        let dir = test_dir("loudness-one");
        let track = Track {
            path: dir.join("gone.wav"),
            ..Default::default()
        };
        let pump = |app: &mut App| {
            let start = Instant::now();
            while app.loudness.is_some() {
                assert!(start.elapsed() < Duration::from_secs(10), "it hangs");
                app.handle_loudness_events();
                std::thread::sleep(Duration::from_millis(1));
            }
        };

        // Without a database, and with an empty library, there is nothing to start.
        for (database, tracks) in [(false, vec![track.clone()]), (true, Vec::new())] {
            let db = database.then(|| db::open_memory().unwrap());
            let (mut app, _ports) = App::for_test(Config::default(), db);
            app.db_path = dir.join("library.db");
            app.library = tracks;
            assert!(!app.can_measure(), "database {database}");
            app.start_loudness();
            assert!(app.loudness.is_none(), "database {database}");
        }

        let cfg = Config {
            library_roots: vec![dir.clone()],
            ..Config::default()
        };
        let (mut app, _ports) = App::for_test(cfg, Some(db::open_memory().unwrap()));
        app.db_path = dir.join("library.db");
        app.library = vec![track];
        app.start_loudness();
        app.cancel_loudness();
        app.start_loudness();
        assert!(app.loudness.as_ref().unwrap().cancelling, "a second job");
        pump(&mut app);
        app.start_loudness();
        assert!(!app.loudness.as_ref().unwrap().cancelling);
        pump(&mut app);

        // A scan and a change of the music folders leave it alone, and it them.
        let (tx, run) = crate::app::Measuring::fake();
        app.loudness = Some(run);
        app.rescan();
        app.update_cfg(|c| c.library_roots.clear());
        assert!(app.scan.is_some() && app.loudness.is_some());
        assert!(app.wait_for_scan());

        eframe::App::on_exit(&mut app, None);
        assert!(app.loudness.as_ref().unwrap().cancelling);
        drop(tx);
    }

    #[test]
    fn a_quiet_scan_speaks_only_when_it_fails() {
        let root = test_dir("quiet-speaks");
        for (end, messages) in [("done", 0), ("problems", 0), ("error", 1), ("lost", 1)] {
            let (mut app, _ports) = app_with_roots(vec![root.clone()]);
            let (tx, job) = crate::job::fake::<ScanEvent>();
            app.scan = Some(job);
            app.scan_quiet = true;
            app.scan_roots = vec![root.clone()];
            tx.send(ScanEvent::Progress { done: 1, total: 2 }).unwrap();
            app.handle_scan_events();
            assert_eq!(app.scan_progress, None, "{end}");
            match end {
                "done" => tx.send(done(Vec::new(), Vec::new())).unwrap(),
                "problems" => tx.send(done(Vec::new(), vec!["denied".into()])).unwrap(),
                "error" => tx.send(ScanEvent::Error("broken".into())).unwrap(),
                _ => drop(tx),
            }
            app.handle_scan_events();
            assert!(app.scan.is_none(), "{end}");
            assert_eq!(app.scan_progress, None, "{end}");
            assert_eq!(app.ui.toasts.len(), messages, "{end}");
        }

        let (mut app, _ports) = app_with_roots(Vec::new());
        app.request_scan(ScanRequest::Full { force: false }, true);
        assert!(app.scan.is_none() && app.scan_queued.is_none());
        assert!(app.ui.toasts.is_empty());
    }

    #[test]
    fn rescan_during_a_quiet_scan_is_shown() {
        let dir = test_dir("quiet-rescan");
        let root = dir.join("music");
        std::fs::create_dir(&root).unwrap();
        let (mut app, _ports) = app_with_roots(vec![root.clone()]);
        app.db_path = dir.join("library.db");
        app.request_scan(ScanRequest::Paths(vec![root.join("a.wav")].into()), true);
        assert!(app.scan.is_some() && app.scan_progress.is_none());
        app.rescan();
        assert_eq!(queued_notices(&app), 1);
        assert_eq!(app.scan_queued, full(false));

        pump(&mut app, |a| a.scan_queued.is_none());
        assert!(app.scan.is_some() && app.scan_progress.is_some());
        // Its progress is followed, not only announced.
        let (tx, job) = crate::job::fake::<ScanEvent>();
        let mut real = app.scan.replace(job).unwrap();
        // It writes into the test directory, so it ends before that is removed.
        assert!(real.wait_finished(Duration::from_secs(10)));
        tx.send(ScanEvent::Progress { done: 1, total: 2 }).unwrap();
        app.handle_scan_events();
        assert_eq!(app.scan_progress, Some((1, 2)));
    }

    #[test]
    fn a_quiet_scan_of_paths_adds_the_file() {
        let dir = test_dir("quiet-adds");
        let root = dir.join("music");
        std::fs::create_dir(&root).unwrap();
        let file = root.join("a.wav");
        crate::library::scanner::tests::write_wav(&file, 800);
        let (mut app, _ports) = app_with_roots(vec![root]);
        app.db_path = dir.join("library.db");
        app.request_scan(ScanRequest::Paths(vec![file.clone()].into()), true);
        pump(&mut app, |a| a.scan.is_none());
        let found: Vec<&Path> = app.library.iter().map(|t| t.path.as_path()).collect();
        assert_eq!(found, [file.as_path()]);
        assert!(app.ui.toasts.is_empty());
        assert!(app.db_path.is_file());
    }

    #[test]
    fn a_scan_turns_the_rows_of_returned_files_normal() {
        use crate::library::Meta;
        use crate::library::scanner::tests::write_wav;

        let dir = test_dir("grey-return");
        let root = dir.join("music");
        let (album, album2) = (root.join("album"), root.join("album2"));
        std::fs::create_dir_all(&album).unwrap();
        std::fs::create_dir(&album2).unwrap();
        let (a, b, gone) = (
            album.join("a.wav"),
            album.join("b.wav"),
            album.join("gone.wav"),
        );
        // Beside the album: one by name, one whose folder starts like the album's.
        let (other, x) = (root.join("other.wav"), album2.join("x.wav"));
        std::fs::write(&other, b"junk").unwrap();
        write_wav(&x, 800);
        let (mut app, _ports) = app_with_roots(vec![root]);
        app.db_path = dir.join("library.db");
        let rows = [&a, &b, &gone, &other, &x].map(|p| Track::from_path(p.clone()));
        app.playlists[app.active].add(rows.to_vec());
        let grey = |app: &mut App| {
            let failed = [&a, &gone, &other, &x];
            app.failed = failed.into_iter().cloned().collect();
            let active = app.active;
            app.playlists[active].tracks[1] = Track {
                meta: Meta::Missing,
                ..Track::from_path(b.clone())
            };
        };
        grey(&mut app);
        write_wav(&a, 800);
        write_wav(&b, 800);

        let settle = |app: &mut App, request: ScanRequest| {
            app.request_scan(request, true);
            let start = Instant::now();
            while app.scan.is_some() || app.adding() {
                assert!(start.elapsed() < Duration::from_secs(10), "the scan hangs");
                app.handle_scan_events();
                app.handle_add_events();
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        // The second scan of the album finds no change.
        for (what, request, mut want) in [
            (
                "paths",
                ScanRequest::Paths(vec![album.clone()].into()),
                vec![&gone, &other, &x],
            ),
            (
                "no change",
                ScanRequest::Paths(vec![album.clone()].into()),
                vec![&gone, &other, &x],
            ),
            ("full", ScanRequest::Full { force: false }, vec![&gone]),
        ] {
            grey(&mut app);
            settle(&mut app, request);
            let mut failed: Vec<&PathBuf> = app.failed.iter().collect();
            failed.sort();
            want.sort();
            assert_eq!(failed, want, "{what}");
            let row = &app.playlists[app.active].tracks[1];
            assert!(matches!(row.meta, Meta::Read { .. }), "{what}: {row:?}");
        }
    }

    #[test]
    fn grey_rows_are_asked_once_each() {
        use crate::app::playlists::AddJob;
        use crate::library::Meta;
        use crate::playlist::Playlist;

        let (mut app, _ports) = App::for_test(Config::default(), None);
        let (one, two) = (PathBuf::from("/m/one.mp3"), PathBuf::from("/m/two.mp3"));
        app.scan_scope = vec![PathBuf::from("/m")];
        app.playlists[0].add(vec![
            Track::from_path(one.clone()),
            Track {
                meta: Meta::Missing,
                ..Track::from_path(two.clone())
            },
        ]);
        // The same path in a second list.
        let mut second = Playlist::new("second");
        second.add(vec![Track::from_path(one.clone())]);
        app.playlists.push(second);
        app.failed.insert(one.clone());
        // A job that runs, so that requests wait.
        let (_tx, job) = AddJob::fake(0);
        app.add_job = Some(job);
        let waiting = |app: &App| -> Vec<Vec<PathBuf>> {
            app.add_queue.iter().map(|r| r.paths.clone()).collect()
        };
        let both = vec![one.clone(), two];

        app.recheck_grey_rows();
        assert_eq!(waiting(&app), std::slice::from_ref(&both), "a new request");

        app.add_queue[0].paths = vec![one];
        app.recheck_grey_rows();
        assert_eq!(waiting(&app), [both], "merged into the waiting one");

        app.add_job = None;
        app.add_queue.clear();
        app.failed.clear();
        app.playlists[0].tracks[1].meta = Meta::Unread;
        app.recheck_grey_rows();
        assert!(!app.adding(), "no grey row");
    }

    #[test]
    fn a_scan_without_a_change_changes_nothing() {
        use crate::config::LibraryView;
        use crate::playlist::Move;

        fn track(name: &str) -> Track {
            Track {
                path: format!("/m/{name}.mp3").into(),
                artist: Some(name.into()),
                title: Some(name.into()),
                ..Default::default()
            }
        }
        for quiet in [false, true] {
            for changed in [false, true] {
                let what = format!("quiet {quiet}, changed {changed}");
                let cfg = Config {
                    library_view: LibraryView::TrackList,
                    library_sort: crate::config::TrackSort::Artist,
                    library_sort_desc: false,
                    library_roots: Vec::new(),
                    ..Config::default()
                };
                let (mut app, _ports) = App::for_test(cfg, None);
                app.library = vec![track("A"), track("B"), track("C")];
                app.library_gen += 1;
                let entry = Track {
                    title: Some("old".into()),
                    ..track("B")
                };
                app.playlists[app.active].add(vec![entry]);
                app.ui.library_focus = true;
                let ctx = app.ctx.clone();
                app.route_key(&ctx, Action::Cursor(Move::Last, false));
                let generation = app.library_gen;

                let mut tracks = app.library.clone();
                if changed {
                    tracks[1].title = Some("new".into());
                }
                let (tx, job) = crate::job::fake::<ScanEvent>();
                app.scan = Some(job);
                app.scan_quiet = quiet;
                tx.send(done(tracks, Vec::new())).unwrap();
                app.handle_scan_events();
                app.route_key(&ctx, Action::PlaySelected);

                let pl = &app.playlists[app.active];
                let title = pl.tracks[0].title.as_deref();
                assert_eq!(app.library_gen, generation + u64::from(changed), "{what}");
                // The entry was older than the library: every scan brings it up to date.
                assert_eq!(title, Some(if changed { "new" } else { "B" }), "{what}");
                // The selected track is added, after a change too: the selection stays.
                assert_eq!(pl.len(), 2, "{what}");
            }
        }
    }

    /// An app with its own database, whose only music folder is an empty one in `name`.
    fn app_with_library(name: &str) -> (App, crate::app::TestPorts, PathBuf) {
        let dir = test_dir(name);
        let root = dir.join("music");
        std::fs::create_dir(&root).unwrap();
        let (mut app, ports) = app_with_roots(vec![root.clone()]);
        app.db_path = dir.join("library.db");
        app.db = Some(db::open(&app.db_path).unwrap());
        (app, ports, root)
    }

    /// Puts a watcher that the test drives in place of a real one.
    fn fake_watch(
        app: &mut App,
    ) -> (
        crossbeam_channel::Sender<WatchEvent>,
        crossbeam_channel::Receiver<Vec<PathBuf>>,
    ) {
        let (watcher, events, roots) = library_watch::fake();
        app.library_watch = Some(watcher);
        app.watch_roots = app.cfg.library_roots.clone();
        (events, roots)
    }

    fn quiet_full() -> Option<ScanAsk> {
        full(false).map(|a| ScanAsk { quiet: true, ..a })
    }

    fn quiet_paths(paths: &[PathBuf]) -> Option<ScanAsk> {
        Some(ScanAsk {
            request: ScanRequest::Paths(paths.to_vec().into()),
            quiet: true,
        })
    }

    #[test]
    fn one_scan_at_a_start() {
        let dir = test_dir("start-table");
        let root = dir.join("music");
        std::fs::create_dir(&root).unwrap();
        let mut case = 0;
        for marker in [None, Some(false), Some(true)] {
            for filled in [false, true] {
                for switch in [false, true] {
                    for folders in [true, false] {
                        let what = format!(
                            "marker {marker:?}, filled {filled}, switch {switch}, folders {folders}"
                        );
                        case += 1;
                        let start = |running: bool| {
                            let db_path = dir.join(format!("{case}-{running}.db"));
                            let db = db::open(&db_path).unwrap();
                            db::set_open_scan(&db, marker).unwrap();
                            let cfg = Config {
                                library_roots: folders.then(|| root.clone()).into_iter().collect(),
                                watch_library: switch,
                                ..Config::default()
                            };
                            let (mut app, ports) = App::for_test(cfg, Some(db));
                            app.db_path = db_path;
                            if filled {
                                app.library = vec![Track {
                                    path: root.join("a.wav"),
                                    ..Default::default()
                                }];
                            }
                            let job = running.then(crate::job::fake::<ScanEvent>);
                            let (tx, job) = job.unzip();
                            app.scan = job;
                            app.start_library();
                            (app, ports, tx)
                        };
                        let flag = marker.filter(|_| folders);
                        let force = flag.or((!filled).then_some(false));

                        // Behind a running scan, the request of the start can be read.
                        let (app, _ports, _tx) = start(true);
                        let asked = force.and_then(full);
                        assert_eq!(app.scan_queued, asked, "{what}");

                        let (mut app, _ports, _tx) = start(false);
                        assert_eq!(app.library_watch.is_some(), switch, "{what}");
                        let waits = switch && force.is_none();
                        let waiting = app.start_scan.is_some();
                        let now = usize::from(folders && force.is_some());
                        assert_eq!(app.scans_started, now, "{what}");
                        assert!(!app.scan_quiet, "{what}");
                        let told = usize::from(!folders && force.is_some());
                        assert_eq!(app.ui.toasts.len(), told, "{what}");

                        // Past the latest time, still one scan in all.
                        if app.scan.is_some() {
                            assert!(app.wait_for_scan(), "{what}");
                        }
                        app.scan = None;
                        app.handle_library_watch(Instant::now() + Duration::from_secs(11));
                        let all = usize::from(folders && (force.is_some() || switch));
                        assert_eq!(app.scans_started, all, "{what}");
                        assert_eq!(waiting, waits, "{what}");
                        assert_eq!(app.scan_quiet, folders && waits, "{what}");
                        assert_eq!(app.start_scan, None, "{what}");
                        if app.scan.is_some() {
                            assert!(app.wait_for_scan(), "{what}");
                        }
                    }
                }
            }
        }
    }

    /// The database did not open: a watcher would report every change as a failed scan.
    #[test]
    fn without_a_database_there_is_no_watcher() {
        let dir = test_dir("start-no-db");
        let root = dir.join("music");
        std::fs::create_dir(&root).unwrap();
        for filled in [false, true] {
            for switch in [false, true] {
                for folders in [true, false] {
                    let what = format!("filled {filled}, switch {switch}, folders {folders}");
                    let cfg = Config {
                        library_roots: folders.then(|| root.clone()).into_iter().collect(),
                        watch_library: switch,
                        ..Config::default()
                    };
                    let (mut app, _ports) = App::for_test(cfg, None);
                    app.db_path = dir.join("library.db");
                    if filled {
                        app.library = vec![Track {
                            path: root.join("a.wav"),
                            ..Default::default()
                        }];
                    }
                    app.start_library();
                    assert!(app.library_watch.is_none(), "{what}");
                    assert_eq!(app.start_scan, None, "{what}");
                    let scans = usize::from(folders && !filled);
                    assert_eq!(app.scans_started, scans, "{what}");
                    if app.scan.is_some() {
                        assert!(app.wait_for_scan(), "{what}");
                    }

                    app.set_watch_library(!switch);
                    app.set_watch_library(true);
                    assert!(app.cfg.watch_library, "{what}");
                    assert!(app.library_watch.is_none(), "{what}");
                    assert_eq!(app.start_scan, None, "{what}");
                }
            }
        }
    }

    #[test]
    fn the_start_scan_waits_10_s_for_the_watcher() {
        let (mut app, _ports, _root) = app_with_library("start-wait");
        app.zoom_settle = None;
        assert_eq!(app.repaint_delay(false), None);
        let before = Instant::now();
        app.watch_library(true);
        let latest = app.start_scan.unwrap();
        assert!(latest >= before + Duration::from_secs(10));
        assert!(latest <= Instant::now() + Duration::from_secs(10));
        assert_eq!(app.repaint_delay(false), Some(Duration::from_millis(250)));

        let (_events, _roots) = fake_watch(&mut app);
        app.handle_library_watch(latest - Duration::from_millis(1));
        assert_eq!(app.scans_started, 0);
        app.handle_library_watch(latest);
        assert_eq!((app.scans_started, app.scan_quiet), (1, true));
        assert_eq!(app.start_scan, None);
        assert!(app.wait_for_scan());
    }

    #[test]
    fn ready_starts_the_scan_before_the_changes_of_its_frame() {
        let (mut app, _ports, root) = app_with_library("watch-ready");
        let (events, _roots) = fake_watch(&mut app);
        let now = Instant::now();
        app.start_scan = Some(now + Duration::from_secs(10));
        let file = root.join("a.wav");
        events.send(WatchEvent::Ready).unwrap();
        events
            .send(WatchEvent::Changed(vec![file.clone()].into()))
            .unwrap();
        app.handle_library_watch(now);
        assert_eq!((app.scans_started, app.scan_quiet), (1, true));
        assert_eq!(app.scan_queued, quiet_paths(&[file]));
        assert!(app.wait_for_scan());

        // With no start scan waiting, `Ready` asks for nothing.
        app.scan = None;
        app.scan_queued = None;
        events.send(WatchEvent::Ready).unwrap();
        app.handle_library_watch(now);
        assert!(app.scan.is_none() && app.scan_queued.is_none());
    }

    #[test]
    fn reported_changes_are_scanned_quietly() {
        let (mut app, _ports, root) = app_with_library("watch-changes");
        let (events, _roots) = fake_watch(&mut app);
        let file = root.join("a.wav");
        crate::library::scanner::tests::write_wav(&file, 800);
        events
            .send(WatchEvent::Changed(vec![file.clone()].into()))
            .unwrap();
        app.handle_library_watch(Instant::now());
        assert_eq!((app.scans_started, app.scan_quiet), (1, true));
        pump(&mut app, |a| a.scan.is_none());
        let found: Vec<&Path> = app.library.iter().map(|t| t.path.as_path()).collect();
        assert_eq!(found, [file.as_path()]);

        for (event, asked) in [
            (
                WatchEvent::Changed(vec![file.clone()].into()),
                quiet_paths(&[file]),
            ),
            (WatchEvent::Overflow, quiet_full()),
        ] {
            let (_tx, job) = crate::job::fake::<ScanEvent>();
            app.scan = Some(job);
            app.scan_queued = None;
            events.send(event).unwrap();
            app.handle_library_watch(Instant::now());
            assert_eq!(app.scan_queued, asked);
            assert!(app.ui.toasts.is_empty(), "no notice of a quiet scan");
        }

        app.scan = None;
        app.scan_queued = None;
        events.send(WatchEvent::Overflow).unwrap();
        app.handle_library_watch(Instant::now());
        assert_eq!((app.scans_started, app.scan_quiet), (2, true));
        assert!(app.wait_for_scan());
    }

    #[test]
    fn what_was_only_found_starts_no_scan_and_reaches_the_one_that_waits() {
        use crate::library::scanner::Changes;

        let (mut app, _ports, root) = app_with_library("watch-found");
        let (events, _roots) = fake_watch(&mut app);
        let file = root.join("a.wav");
        let found = WatchEvent::Changed(Changes {
            found: vec![file.clone()],
            ..Changes::default()
        });
        events.send(found.clone()).unwrap();
        app.handle_library_watch(Instant::now());
        assert_eq!((app.scans_started, app.scan_queued.is_none()), (0, true));

        let (_tx, job) = crate::job::fake::<ScanEvent>();
        app.scan = Some(job);
        events.send(found.clone()).unwrap();
        app.handle_library_watch(Instant::now());
        assert_eq!(app.scan_queued, None);

        let gone = Changes {
            paths: vec![file.clone()],
            left: vec![file.clone()],
            found: Vec::new(),
        };
        events.send(WatchEvent::Changed(gone)).unwrap();
        events.send(found).unwrap();
        app.handle_library_watch(Instant::now());
        assert_eq!(app.scan_queued, quiet_paths(&[file]));
    }

    #[test]
    fn a_full_scan_asked_for_before_ready_is_the_start_scan() {
        for how in ["rescan", "pick"] {
            let (mut app, _ports, _root) = app_with_library(&format!("watch-early-{how}"));
            let (events, roots) = fake_watch(&mut app);
            app.start_scan = Some(Instant::now() + Duration::from_secs(10));
            if how == "rescan" {
                app.rescan();
            } else {
                let added = test_dir("watch-early-added");
                pick(&mut app, vec![added.clone()]);
                app.handle_library_watch(Instant::now());
                assert_eq!(roots.try_recv().unwrap().last(), Some(&added), "{how}");
            }
            events.send(WatchEvent::Ready).unwrap();
            app.handle_library_watch(Instant::now() + Duration::from_secs(11));
            assert_eq!((app.scans_started, app.scan_quiet), (1, false), "{how}");
            assert_eq!(app.scan_queued, None, "{how}");
            assert!(app.wait_for_scan(), "{how}");
        }
    }

    #[test]
    fn a_removed_folder_reaches_the_watcher() {
        let (kept, gone) = (test_dir("watch-kept"), test_dir("watch-gone"));
        let (mut app, _ports) = app_with_roots(vec![kept.clone(), gone]);
        let (_events, roots) = fake_watch(&mut app);
        app.handle_library_watch(Instant::now());
        assert!(roots.try_recv().is_err(), "nothing changed");
        // What "Remove" in Settings does.
        app.update_cfg(|c| {
            c.library_roots.remove(1);
        });
        app.handle_library_watch(Instant::now());
        assert_eq!(roots.try_recv().ok(), Some(vec![kept]));
        app.handle_library_watch(Instant::now());
        assert!(roots.try_recv().is_err(), "sent once");
        assert_eq!(app.scans_started, 0);
    }

    #[test]
    fn a_watch_limit_is_told_once() {
        for (limit, text) in [
            (
                Limit::Inotify,
                "Not all music folders can be watched (system limit): \
                 new files may need Rescan in Settings, Library",
            ),
            (
                Limit::NoEvents("/net/music".into()),
                "/net/music is a network folder: files added by another computer may need \
                 Rescan in Settings, Library",
            ),
        ] {
            let (mut app, _ports) = app_with_roots(Vec::new());
            let (events, _roots) = fake_watch(&mut app);
            events.send(WatchEvent::Limited(limit.clone())).unwrap();
            events.send(WatchEvent::Limited(Limit::Inotify)).unwrap();
            app.handle_library_watch(Instant::now());
            app.set_watch_library(false);
            app.set_watch_library(true);
            let (events, _roots) = fake_watch(&mut app);
            events.send(WatchEvent::Limited(limit)).unwrap();
            app.handle_library_watch(Instant::now());
            let told: Vec<(&str, Severity)> =
                app.ui.toasts.iter().map(|t| (t.0.as_str(), t.2)).collect();
            assert_eq!(told, [(text, Severity::Notice)]);
        }
    }

    #[test]
    fn the_switch_drops_the_start_scan_and_asks_for_a_new_one() {
        let (mut app, _ports, _root) = app_with_library("watch-switch");
        let (_events, _roots) = fake_watch(&mut app);
        app.start_scan = Some(Instant::now() + Duration::from_secs(10));
        app.set_watch_library(false);
        assert!(!app.cfg.watch_library && app.cfg_changed.is_some());
        assert!(app.library_watch.is_none());
        app.handle_library_watch(Instant::now() + Duration::from_secs(11));
        assert_eq!(app.scans_started, 0);

        app.set_watch_library(true);
        assert!(app.cfg.watch_library && app.library_watch.is_some());
        let latest = app.start_scan.unwrap();
        let start = Instant::now();
        while app.scans_started == 0 {
            assert!(start.elapsed() < Duration::from_secs(10), "no `Ready`");
            // Before the latest time, so only `Ready` can start it.
            app.handle_library_watch(latest - Duration::from_secs(1));
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!((app.scans_started, app.scan_quiet), (1, true));
        assert!(app.wait_for_scan());
    }

    /// The audio files under `roots`, as they are on disk now.
    fn on_disk(roots: &[PathBuf]) -> BTreeSet<PathBuf> {
        roots
            .iter()
            .flat_map(walkdir::WalkDir::new)
            .map(|entry| entry.unwrap().into_path())
            .filter(|path| path.is_file() && crate::library::tags::is_audio(path))
            .collect()
    }

    fn in_library(app: &App) -> BTreeSet<PathBuf> {
        app.library.iter().map(|t| t.path.clone()).collect()
    }

    /// Feeds the watcher's and the scan's events to the app until `scans` more scans ran and the
    /// library holds `expected`.
    #[track_caller]
    fn follow(
        app: &mut App,
        what: &str,
        before: usize,
        scans: usize,
        expected: &BTreeSet<PathBuf>,
    ) {
        let start = Instant::now();
        loop {
            app.handle_scan_events();
            app.handle_library_watch(Instant::now());
            let idle = app.scan.is_none() && app.scan_queued.is_none();
            if idle && app.scans_started >= before + scans && in_library(app) == *expected {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "{what}: {} scans, not in the library: {:?}, not expected: {:?}",
                app.scans_started - before,
                expected.difference(&in_library(app)).collect::<Vec<_>>(),
                in_library(app).difference(expected).collect::<Vec<_>>(),
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(app.scans_started - before, scans, "{what}: scans");
    }

    /// Real events on a real tree. What is new is made in a sibling folder and moved in, so
    /// that it arrives whole.
    #[test]
    fn the_library_follows_a_busy_folder() {
        use lofty::prelude::{Accessor, TagExt};
        use std::fs::{create_dir, create_dir_all, rename};

        let dir = test_dir("busy-folder");
        let (root, staged) = (dir.join("music"), dir.join("staged"));
        let added = dir.join("added");
        create_dir_all(root.join("base")).unwrap();
        create_dir(&staged).unwrap();
        create_dir(&added).unwrap();
        let wav = |path: &Path| crate::library::scanner::tests::write_wav(path, 800);
        let move_in = |name: &str, to: &Path| {
            wav(&staged.join(name));
            rename(staged.join(name), to).unwrap();
        };
        wav(&root.join("base/a.wav"));
        wav(&root.join("base/b.wav"));
        wav(&added.join("c.wav"));

        let (mut app, _ports) = app_with_roots(vec![root.clone()]);
        app.db_path = dir.join("library.db");
        // The switch starts a watcher only with a database.
        app.db = Some(db::open(&app.db_path).unwrap());
        let watcher = library_watch::start_fast(vec![root.clone()]);
        // Changes made before the folders are watched would not be reported.
        let ready = watcher.events.recv_timeout(Duration::from_secs(10));
        assert_eq!(ready, Ok(WatchEvent::Ready));
        app.library_watch = Some(watcher);
        app.watch_roots = app.cfg.library_roots.clone();
        let mut roots = vec![root.clone()];
        app.rescan();
        follow(&mut app, "start", 0, 1, &on_disk(&roots));

        // One change on disk, one scan, and then the library is the disk.
        macro_rules! case {
            ($what:literal, $change:block) => {{
                let before = app.scans_started;
                $change
                follow(&mut app, $what, before, 1, &on_disk(&roots));
            }};
        }

        case!("one new file", {
            move_in("new.wav", &root.join("base/new.wav"));
        });

        let before = app.scans_started;
        let tagged = root.join("base/a.wav");
        let mut tag = lofty::tag::Tag::new(lofty::tag::TagType::Id3v2);
        tag.set_title("Retitled".into());
        tag.save_to_path(&tagged, lofty::config::WriteOptions::default())
            .unwrap();
        follow(&mut app, "changed tags", before, 1, &on_disk(&roots));
        let title = app.library.iter().find(|t| t.path == tagged);
        assert_eq!(title.and_then(|t| t.title.as_deref()), Some("Retitled"));

        case!("removed beside others", {
            rename(root.join("base/b.wav"), staged.join("b.wav")).unwrap();
        });
        case!("renamed", {
            rename(root.join("base/new.wav"), root.join("base/renamed.wav")).unwrap();
        });
        case!("folder with subfolders moved in", {
            create_dir_all(staged.join("album/disc 1")).unwrap();
            create_dir(staged.join("album/disc 2")).unwrap();
            wav(&staged.join("album/intro.wav"));
            wav(&staged.join("album/disc 1/one.wav"));
            wav(&staged.join("album/disc 2/two.wav"));
            rename(staged.join("album"), root.join("album")).unwrap();
        });
        case!("folder created and filled", {
            wav(&staged.join("d.wav"));
            wav(&staged.join("e.wav"));
            create_dir(root.join("made")).unwrap();
            rename(staged.join("d.wav"), root.join("made/d.wav")).unwrap();
            rename(staged.join("e.wav"), root.join("made/e.wav")).unwrap();
        });
        case!("folder renamed", {
            rename(root.join("album"), root.join("album 2")).unwrap();
        });

        let before = app.scans_started;
        for name in ["d.wav", "e.wav"] {
            rename(root.join("made").join(name), staged.join(name)).unwrap();
        }
        follow(&mut app, "folder emptied", before, 1, &on_disk(&roots));

        case!("emptied folder filled again with other files", {
            move_in("f.wav", &root.join("made/f.wav"));
            move_in("g.wav", &root.join("made/g.wav"));
        });

        // "Add folder" in Settings: its one scan, none from the watcher.
        let before = app.scans_started;
        pick(&mut app, vec![added.clone()]);
        roots.push(added);
        follow(
            &mut app,
            "folder added in Settings",
            before,
            1,
            &on_disk(&roots),
        );

        let before = app.scans_started;
        let rows = in_library(&app);
        app.set_watch_library(false);
        move_in("off.wav", &root.join("base/off.wav"));
        let off = Instant::now();
        while off.elapsed() < Duration::from_millis(500) {
            app.handle_scan_events();
            app.handle_library_watch(Instant::now());
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!((app.scans_started, in_library(&app)), (before, rows));

        // On again: the scan at `Ready` finds it, and the new watcher reports the next one.
        app.set_watch_library(true);
        follow(&mut app, "switch on again", before, 1, &on_disk(&roots));
        case!("new file after the switch", {
            move_in("on.wav", &root.join("base/on.wav"));
        });
    }

    /// Real events: what leaves a folder that stays behind without audio leaves the library, and
    /// no full scan is needed for it.
    #[test]
    fn tracks_leave_a_folder_that_stays_behind() {
        use std::fs::{create_dir_all, read_dir, remove_dir_all, remove_file, rename, write};

        let dir = test_dir("folder-stays-behind");
        let (root, trash) = (dir.join("music"), dir.join("trash"));
        for folder in ["one", "two", "single", "parent/album/disc", "nest/album"] {
            create_dir_all(root.join(folder)).unwrap();
        }
        create_dir_all(&trash).unwrap();
        for name in [
            "one/a.wav",
            "one/b.wav",
            "two/c.wav",
            "single/d.wav",
            "parent/album/e.wav",
            "parent/album/disc/f.wav",
            "nest/album/g.wav",
            "nest/album/h.wav",
        ] {
            crate::library::scanner::tests::write_wav(&root.join(name), 800);
        }
        write(root.join("one/cover.jpg"), "x").unwrap();

        let (mut app, _ports) = app_with_roots(vec![root.clone()]);
        app.db_path = dir.join("library.db");
        let watcher = library_watch::start_fast(vec![root.clone()]);
        let ready = watcher.events.recv_timeout(Duration::from_secs(10));
        assert_eq!(ready, Ok(WatchEvent::Ready));
        app.library_watch = Some(watcher);
        app.watch_roots = app.cfg.library_roots.clone();
        let roots = [root.clone()];
        app.rescan();
        follow(&mut app, "start", 0, 1, &on_disk(&roots));
        assert_eq!((app.library.len(), app.full_scans), (8, 1));

        macro_rules! case {
            ($what:literal, $left:literal, $change:block) => {{
                let before = app.scans_started;
                $change
                follow(&mut app, $what, before, 1, &on_disk(&roots));
                assert_eq!((app.library.len(), app.full_scans), ($left, 1), $what);
            }};
        }

        case!("album moved into another", 8, {
            for name in ["a.wav", "b.wav"] {
                rename(root.join("one").join(name), root.join("two").join(name)).unwrap();
            }
        });
        assert_eq!(read_dir(root.join("one")).unwrap().count(), 1);
        case!("last file of a folder deleted", 7, {
            remove_file(root.join("single/d.wav")).unwrap();
        });
        case!("folder moved out of its parent", 5, {
            rename(root.join("parent/album"), trash.join("album")).unwrap();
        });
        case!("folder deleted with its files", 3, {
            remove_dir_all(root.join("nest/album")).unwrap();
        });
        // Not even one track is left to show that the music folder is there.
        case!("the last album moved to the trash", 0, {
            for name in ["a.wav", "b.wav", "c.wav"] {
                rename(root.join("two").join(name), trash.join(name)).unwrap();
            }
        });
        assert!(app.ui.toasts.is_empty(), "nothing is told of it");
    }

    /// The scan that follows a write in a watched folder reads no file: plays, the EQ choice,
    /// `added_at` and the measured gain stay, and a changed album drops its album gain only.
    #[test]
    fn a_scan_after_a_tag_write_of_the_app_keeps_what_was_measured() {
        use crate::library::tag_write::{Change, TagEdit};
        use crate::library::{ReplayGain, tags};
        use lofty::prelude::{Accessor, TagExt};

        let dir = test_dir("watched-app-tag-write");
        let root = dir.join("music");
        std::fs::create_dir_all(&root).unwrap();
        let (a, b) = (root.join("a.wav"), root.join("b.wav"));
        let past = std::time::SystemTime::now() - Duration::from_secs(3600);
        for (path, title) in [(&a, "Old a"), (&b, "Old b")] {
            crate::library::scanner::tests::write_wav(path, 800);
            let mut tag = lofty::tag::Tag::new(lofty::tag::TagType::Id3v2);
            tag.set_title(title.into());
            tag.set_artist("Artist".into());
            tag.set_album("Album".into());
            tag.save_to_path(path, lofty::config::WriteOptions::default())
                .unwrap();
            // So that a write gives the file another time.
            let file = std::fs::File::options().write(true).open(path).unwrap();
            file.set_modified(past).unwrap();
        }

        let (mut app, _ports) = app_with_roots(vec![root.clone()]);
        app.db_path = dir.join("library.db");
        app.db = Some(db::open(&app.db_path).unwrap());
        let watcher = library_watch::start_fast(vec![root.clone()]);
        let ready = watcher.events.recv_timeout(Duration::from_secs(10));
        assert_eq!(ready, Ok(WatchEvent::Ready));
        app.library_watch = Some(watcher);
        app.watch_roots = app.cfg.library_roots.clone();
        let roots = [root.clone()];
        app.rescan();
        follow(&mut app, "start", 0, 1, &on_disk(&roots));

        let conn = db::open(&app.db_path).unwrap();
        let gain = ReplayGain {
            track_gain_db: Some(-4.0),
            track_peak: Some(0.5),
            album_gain_db: Some(-5.0),
            album_peak: Some(0.75),
        };
        let measured: Vec<db::Loudness> = [&a, &b]
            .map(|path| db::Loudness {
                path: path.clone(),
                stamp: tags::file_stamp(path).unwrap(),
                gain,
            })
            .into();
        db::store_loudness(&conn, &measured).unwrap();
        db::eq_auto_set(&conn, &a, Some("Rock")).unwrap();
        db::count_play(&conn, &a, 1_000).unwrap();
        // Every read of a file that reaches its row sets the title.
        conn.execute_batch(
            "CREATE TABLE reads (path BLOB);
             CREATE TRIGGER read_stored AFTER UPDATE OF title ON tracks
             BEGIN INSERT INTO reads VALUES (NEW.path); END;",
        )
        .unwrap();
        let rows = || {
            let mut rows = db::load_tracks(&conn).unwrap();
            rows.sort_by(|x, y| x.path.cmp(&y.path));
            rows
        };
        let before = rows();
        assert_eq!((before[0].measured, before[1].measured), (gain, gain));
        assert!(before[0].added_at.is_some());
        let plays = db::load_play_stats(&conn).unwrap();
        let eq = db::eq_auto_get(&conn, &a).unwrap();
        assert_eq!(eq.as_deref(), Some("Rock"));

        // Writes, and lets the watcher and its scan have their say.
        let write = |app: &mut App, path: &Path, edit: TagEdit| {
            let scans = app.scans_started;
            let run = app
                .write_tags(vec![path.to_path_buf()], edit)
                .expect("a run");
            let start = Instant::now();
            let mut quiet = Instant::now();
            while app.tags_busy()
                || app.scans_started == scans
                || quiet.elapsed() < Duration::from_secs(1)
            {
                app.handle_tag_events();
                app.handle_scan_events();
                app.handle_library_watch(Instant::now());
                if app.tags_busy() || app.scan.is_some() || app.scan_queued.is_some() {
                    quiet = Instant::now();
                }
                std::thread::sleep(Duration::from_millis(1));
                assert!(
                    start.elapsed() < Duration::from_secs(10),
                    "no scan after the write"
                );
            }
            let report = app.take_tag_report(run).expect("a report");
            assert_eq!((report.written, report.failed), (1, Vec::new()));
        };
        let reads = || -> i64 {
            conn.query_row("SELECT count(*) FROM reads", [], |r| r.get(0))
                .unwrap()
        };

        // A file that arrives just before the write: the watcher is in its quiet time.
        let c = root.join("c.wav");
        crate::library::scanner::tests::write_wav(&c, 800);
        let title = TagEdit {
            title: Change::Set("A new title".into()),
            ..Default::default()
        };
        write(&mut app, &a, title);
        assert_eq!(reads(), 1, "one from the write, none from the scan");
        let after = rows();
        assert_eq!(after.len(), 3);
        assert_eq!(after[0].title.as_deref(), Some("A new title"));
        assert_eq!(after[0].added_at, before[0].added_at);
        assert_eq!((after[0].measured, after[1].measured), (gain, gain));

        let album = TagEdit {
            album: Change::Set("Another".into()),
            ..Default::default()
        };
        write(&mut app, &b, album);
        assert_eq!(reads(), 2, "one from each write");
        let after = rows();
        assert_eq!(after[1].album.as_deref(), Some("Another"));
        assert_eq!(after[1].added_at, before[1].added_at);
        let track_only = ReplayGain {
            album_gain_db: None,
            album_peak: None,
            ..gain
        };
        assert_eq!((after[0].measured, after[1].measured), (gain, track_only));
        assert_eq!(db::load_play_stats(&conn).unwrap(), plays);
        assert_eq!(db::eq_auto_get(&conn, &a).unwrap(), eq);
    }

    /// A tag write in a watched folder changes the row of its file and nothing else, and the
    /// copy that is edited is never taken for a track.
    #[test]
    fn a_tag_write_in_a_watched_folder_keeps_the_row() {
        use crate::library::tag_write::{self, Change, Step, TagEdit};
        use lofty::prelude::{Accessor, TagExt};

        let dir = test_dir("watched-tag-write");
        let root = dir.join("music");
        std::fs::create_dir_all(&root).unwrap();
        let (a, b) = (root.join("a.wav"), root.join("b.wav"));
        for (path, title) in [(&a, "Old a"), (&b, "Old b")] {
            crate::library::scanner::tests::write_wav(path, 800);
            let mut tag = lofty::tag::Tag::new(lofty::tag::TagType::Id3v2);
            tag.set_title(title.into());
            tag.save_to_path(path, lofty::config::WriteOptions::default())
                .unwrap();
            // So that the write gives the file another time.
            let file = std::fs::File::options().write(true).open(path).unwrap();
            let past = std::time::SystemTime::now() - Duration::from_secs(3600);
            file.set_modified(past).unwrap();
        }

        let (mut app, _ports) = app_with_roots(vec![root.clone()]);
        app.db_path = dir.join("library.db");
        app.db = Some(db::open(&app.db_path).unwrap());
        let watcher = library_watch::start_fast(vec![root.clone()]);
        let ready = watcher.events.recv_timeout(Duration::from_secs(10));
        assert_eq!(ready, Ok(WatchEvent::Ready));
        app.library_watch = Some(watcher);
        app.watch_roots = app.cfg.library_roots.clone();
        let roots = [root.clone()];
        app.rescan();
        follow(&mut app, "start", 0, 1, &on_disk(&roots));

        let conn = db::open(&app.db_path).unwrap();
        db::eq_auto_set(&conn, &a, Some("Rock")).unwrap();
        db::count_play(&conn, &a, 1_000).unwrap();
        // Records a row for a copy at any time, also one that is gone again.
        conn.execute_batch(
            "CREATE TABLE copies_seen (path BLOB);
             CREATE TRIGGER copy_seen AFTER INSERT ON tracks
             WHEN instr(CAST(NEW.path AS TEXT), '.khz-tag-') > 0
             BEGIN INSERT INTO copies_seen VALUES (NEW.path); END;",
        )
        .unwrap();
        let rows = |conn: &rusqlite::Connection| {
            let mut rows = db::load_tracks(conn).unwrap();
            rows.sort_by(|x, y| x.path.cmp(&y.path));
            rows
        };
        let before = rows(&conn);
        assert_eq!(before.len(), 2);
        assert!(before[0].added_at.is_some());
        let plays = db::load_play_stats(&conn).unwrap();

        // The write waits with its copy whole on disk while the watcher has its say.
        let (held_tx, held) = crossbeam_channel::bounded(1);
        let (go, go_rx) = crossbeam_channel::bounded::<()>(1);
        let target = a.clone();
        let writer = std::thread::spawn(move || {
            tag_write::pause_at(Step::Compare, move || {
                held_tx.send(()).unwrap();
                go_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            });
            let edit = TagEdit {
                title: Change::Set("A new title".into()),
                ..Default::default()
            };
            tag_write::write(&target, &edit).map(drop)
        });
        held.recv_timeout(Duration::from_secs(10)).unwrap();
        let pause = Instant::now();
        while pause.elapsed() < Duration::from_secs(1) || app.scan.is_some() {
            app.handle_scan_events();
            app.handle_library_watch(Instant::now());
            std::thread::sleep(Duration::from_millis(1));
            assert!(pause.elapsed() < Duration::from_secs(10), "a scan goes on");
        }
        go.send(()).unwrap();
        writer.join().unwrap().unwrap();

        let start = Instant::now();
        let title = |app: &App| {
            let track = app.library.iter().find(|t| t.path == a)?;
            track.title.clone()
        };
        while title(&app).as_deref() != Some("A new title") || app.scan.is_some() {
            app.handle_scan_events();
            app.handle_library_watch(Instant::now());
            std::thread::sleep(Duration::from_millis(1));
            assert!(start.elapsed() < Duration::from_secs(10), "no new title");
        }

        let copies: i64 = conn
            .query_row("SELECT count(*) FROM copies_seen", [], |r| r.get(0))
            .unwrap();
        assert_eq!(copies, 0, "a copy entered the library");
        let after = rows(&conn);
        assert_eq!(after.len(), 2);
        assert_eq!((&after[0].path, &after[1].path), (&a, &b));
        assert_eq!(after[0].title.as_deref(), Some("A new title"));
        assert_eq!(after[0].added_at, before[0].added_at);
        assert_eq!(after[1], before[1]);
        assert_eq!(db::eq_auto_get(&conn, &a).unwrap().as_deref(), Some("Rock"));
        assert_eq!(db::load_play_stats(&conn).unwrap(), plays);
    }

    #[test]
    fn mpris_requests_map_to_dispatch_actions() {
        let table: [(MprisAction, Option<Action>); 20] = [
            (MprisAction::PlayPause, Some(Action::TogglePlay)),
            (MprisAction::Play, Some(Action::Resume)),
            (MprisAction::Pause, Some(Action::Pause)),
            (MprisAction::Stop, Some(Action::Stop)),
            (MprisAction::Next, Some(Action::Next)),
            (MprisAction::Previous, Some(Action::Prev)),
            (
                MprisAction::Seek(3_000_000),
                Some(Action::SeekOrNext(3_000_000)),
            ),
            (
                MprisAction::Seek(-2_000_000),
                Some(Action::SeekOrNext(-2_000_000)),
            ),
            (
                MprisAction::SetPosition(1_500_000),
                Some(Action::SeekTo(Duration::from_millis(1500))),
            ),
            (
                MprisAction::SetPosition(-5),
                Some(Action::SeekTo(Duration::ZERO)),
            ),
            (MprisAction::Volume(0.25), Some(Action::SetVolume(0.25))),
            (MprisAction::Shuffle(true), Some(Action::SetShuffle(true))),
            (
                MprisAction::Repeat(Repeat::One),
                Some(Action::SetRepeat(Repeat::One)),
            ),
            (MprisAction::SetRate(1.27), Some(Action::SetSpeed(1.27))),
            (MprisAction::SetRate(0.0), None),
            (MprisAction::SetRate(-1.0), None),
            (MprisAction::Raise, None),
            (MprisAction::Quit, None),
            (MprisAction::OpenUri("file:///a.mp3".into()), None),
            (MprisAction::Forward(vec![]), None),
        ];
        for (input, expected) in table {
            assert_eq!(
                mpris_to_action(&input),
                expected,
                "unexpected mapping for {input:?}"
            );
        }

        assert_ne!(
            mpris_to_action(&MprisAction::Play),
            Some(Action::Play),
            "MPRIS Play must not restart"
        );
        assert!(
            !matches!(
                mpris_to_action(&MprisAction::Seek(1)),
                Some(Action::SeekRel(_))
            ),
            "MPRIS Seek must skip past the end"
        );
    }

    /// An MPRIS `Rate` write is filtered (C6), snapped by `speed_for`, and the published value
    /// equals the expected 0.05-grid value inside `[MinimumRate, MaximumRate]`, including a
    /// non-binary-exact speed such as 1.05.
    #[test]
    fn mpris_rate_reaches_the_grid() {
        let got = |r: f64| {
            mpris_to_action(&MprisAction::SetRate(r)).and_then(|a| playback::speed_for(1.0, a))
        };
        let table = [
            (1.27, Some((1.25f32, 1.25))),
            (1.25, Some((1.25, 1.25))),
            (1.05, Some((1.05, 1.05))),
            (3.0, Some((2.0, 2.0))),
            (0.3, Some((0.5, 0.5))),
            (1e300, Some((2.0, 2.0))),
            (0.0, None),
            (-0.0, None),
            (-1.0, None),
            (f64::NAN, None),
            (f64::INFINITY, None),
            (f64::NEG_INFINITY, None),
        ];
        for (r, want) in table {
            let s = got(r);
            assert_eq!(s, want.map(|(speed, _)| speed), "rate {r}");
            if let (Some(s), Some((_, rate))) = (s, want) {
                assert_eq!(mpris::rate_of(s), rate, "published grid for {r}");
                assert!((0.5..=2.0).contains(&rate), "published range for {r}");
            }
        }
    }
}
