//! The file being opened: one wait for the user, from the pick through the video probe to the
//! engine's or mpv's open.

use super::*;

/// How long an open runs before it is shown, so that fast local opens do not flicker.
pub(super) const OPENING_DELAY: Duration = Duration::from_millis(300);

#[derive(Debug)]
pub struct Opening {
    track: Track,
    since: Instant,
    /// The panel, the window title and MPRIS name `track`.
    shown: bool,
    /// Play on a stopped engine track: `Playing` or `Paused` ends the wait too, as a track
    /// that is still loaded sends no `Loaded`.
    by_play: bool,
}

impl App {
    /// Records that `path` is being opened; the same path again continues the same wait.
    pub(super) fn begin_opening(&mut self, path: &Path, by_play: bool) {
        // A pick: the track a held press began on is over. Play reopens the same one.
        if !by_play {
            self.ui.drop_seek_press();
        }
        let track = self
            .playlists
            .get(self.playing_list)
            .and_then(|p| p.current_track())
            .filter(|t| t.path == path)
            .cloned()
            // Not `track_for`: it may read tags from a hung disk.
            .unwrap_or_else(|| Track::from_path(path.to_path_buf()));
        let old = self.opening.take();
        let was_shown = old.as_ref().is_some_and(|o| o.shown);
        let same = old.filter(|o| o.track.path == path);
        let keep = same.is_some();
        self.opening = Some(Opening {
            track,
            since: same.as_ref().map_or_else(Instant::now, |o| o.since),
            shown: same.is_some_and(|o| o.shown),
            by_play,
        });
        // Something is already shown as opening: the new pick takes its place at once.
        if was_shown && !keep {
            self.show_opening();
        }
        self.ctx.request_repaint_after(OPENING_DELAY);
    }

    /// The file being opened, once the wait is long enough to be shown.
    pub fn opening_track(&self) -> Option<&Track> {
        self.opening.as_ref().filter(|o| o.shown).map(|o| &o.track)
    }

    /// Play on a stopped track is loading `path` anew.
    pub(super) fn reopens(&self, path: &Path) -> bool {
        self.opening
            .as_ref()
            .is_some_and(|o| o.by_play && o.track.path == path)
    }

    /// `path` started or failed; the opening of another file goes on.
    pub(super) fn end_opening(&mut self, path: &Path) {
        if self.opening.as_ref().is_some_and(|o| o.track.path == path) {
            self.opening = None;
        }
    }

    /// The open was given up. A picked file stays named, as the stopped track, so that Play
    /// does not load the previous one.
    pub(super) fn stop_opening(&mut self) {
        let Some(o) = self.opening.take() else {
            return;
        };
        if o.by_play {
            self.restore_mpris(o.shown);
        } else {
            // A shown pick is already published.
            if !o.shown {
                self.publish_opening(o.track.clone());
            }
            self.now = None;
            self.now_track = Some(o.track);
            // The cover is the previous track's.
            self.cover = None;
        }
        self.sync_title();
    }

    /// The engine reports the reopened track playing or paused: the wait that Play began
    /// is over.
    pub(super) fn end_reopening(&mut self) {
        let Some(o) = self.opening.take_if(|o| o.by_play) else {
            return;
        };
        self.restore_mpris(o.shown);
        self.sync_title();
    }

    /// A shown reopen published the track without its length and cover, and it may end
    /// without a `Loaded`.
    fn restore_mpris(&self, shown: bool) {
        if shown && let (Some(t), Some(info)) = (&self.now_track, &self.now) {
            self.mpris.send(self.mpris_track(t, info));
            self.mpris.send(MprisUpdate::Art(self.cover.clone()));
        }
    }

    /// The position MPRIS is told: a shown opening is at its start, whatever still sounds.
    pub(super) fn mpris_position(&self) -> Duration {
        if self.opening_track().is_some() {
            Duration::ZERO
        } else {
            self.position()
        }
    }

    /// A seek while an opening is shown is the old track's and is not published.
    pub(super) fn mpris_seeked(&self, pos: Duration) {
        if self.opening_track().is_none() {
            self.mpris.send(MprisUpdate::Seeked(pos));
        }
    }

    /// Shows the opening file once it is due, else asks for a frame at that time.
    pub(crate) fn tick_opening(&mut self, now: Instant) {
        let Some(o) = self.opening.as_ref().filter(|o| !o.shown) else {
            return;
        };
        let left = OPENING_DELAY.saturating_sub(now.saturating_duration_since(o.since));
        if left.is_zero() {
            self.show_opening();
        } else {
            self.ctx.request_repaint_after(left);
        }
    }

    fn show_opening(&mut self) {
        let Some(o) = self.opening.as_mut() else {
            return;
        };
        o.shown = true;
        let t = o.track.clone();
        self.ui.marquee_start = Instant::now();
        self.publish_opening(t);
        self.sync_title();
    }

    /// Names `t` in MPRIS under a new id, with no length and at position 0.
    fn publish_opening(&mut self, t: Track) {
        self.track_counter += 1;
        self.mpris.send(MprisUpdate::Track {
            id: self.track_counter,
            title: t.display_title(),
            artist: t.artist,
            album: t.album,
            length: None,
            path: t.path,
        });
        self.mpris.send(MprisUpdate::Position(Duration::ZERO));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::transport::Backend;
    use crate::audio::{AudioHandle, Command, SpeedMode};
    use crate::ui::main_panel::marquee_text;
    use crate::video::{MpvCall, VideoEvent};

    fn path(name: &str) -> PathBuf {
        PathBuf::from("/nonexistent/khz-opening").join(name)
    }

    fn info(name: &str) -> TrackInfo {
        TrackInfo {
            path: path(name),
            sample_rate: Some(48_000),
            channels: Some(2),
            duration: Some(Duration::from_secs(60)),
            kbps: None,
            codec: String::new(),
        }
    }

    /// An app whose playing list holds `names`; `video` turns the probe and mpv on.
    fn app_with(names: &[&str], video: bool) -> (App, crate::app::TestPorts) {
        let mut cfg = Config::default();
        cfg.video.enabled = video;
        let (mut app, ports) = App::for_test(cfg, None);
        let mut list = Playlist::new("A");
        list.add(names.iter().map(|n| Track::from_path(path(n))));
        app.playlists = vec![list];
        app.active = 0;
        app.playing_list = 0;
        (app, ports)
    }

    /// Ticks past the delay of the current opening.
    fn show(app: &mut App) {
        let since = app.opening.as_ref().expect("an opening").since;
        app.tick_opening(since + OPENING_DELAY);
    }

    fn shown(app: &App) -> Option<PathBuf> {
        app.opening_track().map(|t| t.path.clone())
    }

    fn opening(app: &App) -> Option<PathBuf> {
        app.opening.as_ref().map(|o| o.track.path.clone())
    }

    fn sent(ports: &crate::app::TestPorts) -> Vec<Command> {
        ports.commands.try_iter().collect()
    }

    /// Feeds the app engine events as the engine thread would.
    fn engine(app: &mut App, events: impl IntoIterator<Item = Event>) {
        let (tx, rx) = crossbeam_channel::unbounded();
        app.audio.events = rx;
        for ev in events {
            tx.send(ev).unwrap();
        }
        app.handle_audio_events();
    }

    #[test]
    fn one_wait_from_pick_to_start() {
        let (mut app, _ports) = app_with(&["a.mkv", "b.flac"], true);
        app.play_index(0, 0);
        let since = app.opening.as_ref().unwrap().since;
        app.tick_opening(since + Duration::from_millis(299));
        assert_eq!(shown(&app), None);
        app.tick_opening(since + Duration::from_millis(300));
        assert_eq!(shown(&app), Some(path("a.mkv")));

        // The probe answers and the pick is replayed: the same wait.
        std::thread::sleep(Duration::from_millis(2));
        app.on_probed(path("a.mkv"), false);
        assert!(app.deferred.is_none());
        assert_eq!(shown(&app), Some(path("a.mkv")));
        assert_eq!(app.opening.as_ref().unwrap().since, since);

        app.play_index(0, 1);
        assert_eq!(shown(&app), Some(path("b.flac")));
        app.on_track_started(info("b.flac"), false);
        assert_eq!(opening(&app), None);

        // Starts before the delay: never shown.
        app.play_index(0, 0);
        assert_eq!(shown(&app), None);
        app.on_track_started(info("a.mkv"), false);
        app.tick_opening(Instant::now() + Duration::from_secs(1));
        assert_eq!(shown(&app), None);

        // A newer pick over one not shown yet gets its own delay.
        app.play_index(0, 0);
        let first = app.opening.as_ref().unwrap().since;
        std::thread::sleep(Duration::from_millis(2));
        app.play_index(0, 1);
        app.tick_opening(first + OPENING_DELAY);
        assert_eq!(shown(&app), None);
    }

    #[test]
    fn only_its_own_file_ends_an_opening() {
        let (mut app, _ports) = app_with(&["a.mkv", "b.mkv", "c.mkv"], true);
        app.video_probe.insert(path("a.mkv"), true);
        app.play_index(0, 0);
        app.play_index(0, 1);
        assert!(app.pick_parked());
        show(&mut app);

        app.apply_video_events(vec![VideoEvent::Started(path("a.mkv"))]);
        assert_eq!(shown(&app), Some(path("b.mkv")));
        app.apply_video_events(vec![VideoEvent::Ended {
            path: path("a.mkv"),
            error: Some("bad".into()),
        }]);
        assert_eq!(shown(&app), Some(path("b.mkv")));
        app.apply_video_events(vec![VideoEvent::Ended {
            path: path("a.mkv"),
            error: None,
        }]);
        assert_eq!(shown(&app), Some(path("b.mkv")));

        app.on_load_failed(&path("b.mkv"), "bad".into(), true);
        assert_eq!(opening(&app), Some(path("c.mkv")));
        assert_eq!(shown(&app), None);
    }

    #[test]
    fn stop_keeps_the_pick() {
        let (mut app, ports) = app_with(&["0.flac", "1.flac", "2.flac"], false);
        app.play_index(0, 0);
        app.on_track_started(info("0.flac"), false);
        app.set_state(PlayerState::Playing);
        app.playlists[0].cursor = Some(2);
        app.playlists[0].selected = [2].into_iter().collect();
        app.play_index(0, 1);
        app.t_stop();
        app.set_state(PlayerState::Stopped);
        assert_eq!(shown(&app), None);
        assert_eq!(opening(&app), None);
        assert!(app.now.is_none());
        assert_eq!(app.now_track.as_ref().unwrap().path, path("1.flac"));

        sent(&ports);
        app.play();
        let got = sent(&ports);
        assert!(
            matches!(&got[..], [Command::Load { path: p, .. }] if *p == path("1.flac")),
            "{got:?}"
        );
    }

    #[test]
    fn controls_act_on_the_opening_file() {
        // Play.
        let (mut app, ports) = app_with(&["0.flac", "1.flac"], false);
        app.play_index(0, 0);
        app.playlists[0].cursor = Some(1);
        app.playlists[0].selected = [1].into_iter().collect();
        sent(&ports);
        app.play();
        let got = sent(&ports);
        assert!(matches!(got[..], [Command::Play]), "{got:?}");
        assert_eq!(opening(&app), Some(path("0.flac")));
        // Play while a pick waits for its probe does not restart the stopped track.
        let (mut app, ports) = app_with(&["0.flac", "1.flac"], true);
        app.video_probe.insert(path("0.flac"), false);
        app.play_index(0, 0);
        app.on_track_started(info("0.flac"), false);
        app.play_index(0, 1);
        sent(&ports);
        app.play();
        let got = sent(&ports);
        assert!(got.is_empty(), "{got:?}");
        assert_eq!(opening(&app), Some(path("1.flac")));

        // Previous does not seek the old track back to its start.
        let (mut app, ports) = app_with(&["0.flac", "1.flac"], false);
        app.play_index(0, 1);
        app.set_state(PlayerState::Playing);
        ports
            .shared
            .consumed
            .store(3600 * 48_000, std::sync::atomic::Ordering::Release);
        assert!(app.position() > Duration::from_secs(5));
        sent(&ports);
        app.prev();
        let got = sent(&ports);
        assert!(
            matches!(&got[..], [Command::Load { path: p, .. }] if *p == path("0.flac")),
            "{got:?}"
        );

        // "Video on" does not replace the pick with the previous track.
        let (mut app, ports) = app_with(&["0.mkv", "1.flac"], false);
        app.on_track_started(info("0.mkv"), false);
        app.video_probe.insert(path("0.mkv"), true);
        app.play_index(0, 1);
        sent(&ports);
        app.set_video_enabled(true);
        assert_eq!(ports.video.take_calls(), Vec::<MpvCall>::new());
        let got = sent(&ports);
        assert!(got.is_empty(), "{got:?}");
        assert_eq!(opening(&app), Some(path("1.flac")));

        // Play after Stop reopens the loaded track; `Playing` ends that wait only.
        let (mut app, _ports) = app_with(&["0.flac"], false);
        app.play_index(0, 0);
        engine(&mut app, [Event::StateChanged(PlayerState::Playing)]);
        assert_eq!(opening(&app), Some(path("0.flac")));
        app.on_track_started(info("0.flac"), false);
        for reported in [PlayerState::Playing, PlayerState::Paused] {
            app.set_state(PlayerState::Stopped);
            app.t_play();
            assert_eq!(opening(&app), Some(path("0.flac")));
            show(&mut app);
            engine(&mut app, [Event::StateChanged(PlayerState::Stopped)]);
            assert_eq!(shown(&app), Some(path("0.flac")));
            engine(&mut app, [Event::StateChanged(reported)]);
            assert_eq!(opening(&app), None);
        }
    }

    /// The token of the one engine load of `name` sent since the last call.
    fn load_token(ports: &crate::app::TestPorts, name: &str) -> u64 {
        let got = sent(ports);
        let tokens: Vec<u64> = got
            .iter()
            .filter_map(|c| match c {
                Command::Load { path: p, token, .. } if *p == path(name) => Some(*token),
                _ => None,
            })
            .collect();
        assert_eq!(tokens.len(), 1, "{got:?}");
        tokens[0]
    }

    fn video_error(name: &str) -> VideoEvent {
        VideoEvent::Ended {
            path: path(name),
            error: Some("bad".into()),
        }
    }

    #[test]
    fn every_ending_clears_the_opening() {
        #[derive(Debug, Clone, Copy, PartialEq)]
        enum Ending {
            Loaded,
            Failed,
            FailedAndSkipped,
            Stop,
            VideoStarted,
            VideoError,
            WindowClosed,
            DeadEngine,
            PlayingAfterStop,
        }
        use Ending::*;

        for ending in [
            Loaded,
            Failed,
            FailedAndSkipped,
            Stop,
            VideoStarted,
            VideoError,
            WindowClosed,
            DeadEngine,
            PlayingAfterStop,
        ] {
            for late in [false, true] {
                let row = format!("{ending:?}, after the delay: {late}");
                let video = matches!(ending, VideoStarted | VideoError | WindowClosed);
                let names: &[&str] = match ending {
                    FailedAndSkipped => &["0.flac", "1.flac"],
                    _ if video => &["0.mkv"],
                    _ => &["0.flac"],
                };
                let (mut app, ports) = app_with(names, video);
                if video {
                    app.video_probe.insert(path(names[0]), true);
                }
                app.play_index(0, 0);
                let token = (!video).then(|| load_token(&ports, names[0]));
                if ending == PlayingAfterStop {
                    app.on_track_started(info(names[0]), false);
                    engine(&mut app, [Event::StateChanged(PlayerState::Playing)]);
                    app.t_stop();
                    engine(&mut app, [Event::StateChanged(PlayerState::Stopped)]);
                    app.play();
                }
                assert_eq!(opening(&app), Some(path(names[0])), "{row}");
                if late {
                    show(&mut app);
                    assert!(marquee_text(&app).starts_with("Opening: "), "{row}");
                }

                let failed = |play| Event::LoadFailed {
                    path: path(names[0]),
                    msg: "bad".into(),
                    play,
                    token: token.unwrap(),
                };
                match ending {
                    Loaded => engine(
                        &mut app,
                        [Event::Loaded {
                            info: info(names[0]),
                            token: token.unwrap(),
                        }],
                    ),
                    Failed => engine(&mut app, [failed(false)]),
                    FailedAndSkipped => engine(&mut app, [failed(true)]),
                    Stop => app.t_stop(),
                    VideoStarted => {
                        app.apply_video_events(vec![VideoEvent::Started(path(names[0]))])
                    }
                    VideoError => app.apply_video_events(vec![video_error(names[0])]),
                    WindowClosed => app.apply_video_events(vec![VideoEvent::WindowClosed]),
                    DeadEngine => {
                        app.audio = AudioHandle::without_output(egui::Context::default());
                        app.audio.send(Command::Shutdown);
                        let start = Instant::now();
                        while !app.audio.engine_stopped() {
                            assert!(start.elapsed() < Duration::from_secs(5));
                            std::thread::sleep(Duration::from_millis(1));
                        }
                        app.check_engine();
                        assert_eq!(opening(&app), None, "{row}");
                        // A pick made after the engine was reported dead never opens either.
                        app.play_index(0, 0);
                        app.check_engine();
                    }
                    PlayingAfterStop => {
                        engine(&mut app, [Event::StateChanged(PlayerState::Playing)])
                    }
                }

                app.tick_opening(Instant::now() + Duration::from_secs(1));
                let text = marquee_text(&app);
                if ending == FailedAndSkipped {
                    assert_eq!(shown(&app), Some(path("1.flac")), "{row}");
                    assert_eq!(text, "Opening: 2. 1", "{row}");
                } else {
                    assert_eq!(shown(&app), None, "{row}");
                    assert!(!text.contains("Opening"), "{row}: {text}");
                }
            }
        }
    }

    #[test]
    fn an_older_pick_never_touches_the_opening() {
        #[derive(Debug, Clone, Copy)]
        enum Stale {
            Loaded,
            LoadFailed,
            Playing,
            VideoStarted,
            VideoError,
            VideoEnded,
        }
        use Stale::*;

        for stale in [
            Loaded,
            LoadFailed,
            Playing,
            VideoStarted,
            VideoError,
            VideoEnded,
        ] {
            for late in [false, true] {
                let row = format!("{stale:?}, after the delay: {late}");
                // mpv's events reach the app only while the newer pick waits for its probe.
                let video = matches!(stale, VideoStarted | VideoError | VideoEnded);
                let (a, b) = if video {
                    ("a.mkv", "b.mkv")
                } else {
                    ("a.flac", "b.flac")
                };
                let (mut app, ports) = app_with(&[a, b], video);
                if video {
                    app.video_probe.insert(path(a), true);
                }
                app.play_index(0, 0);
                let old = (!video).then(|| load_token(&ports, a));
                app.play_index(0, 1);
                let new = (!video).then(|| load_token(&ports, b));
                assert_eq!(app.pick_parked(), video, "{row}");
                if late {
                    show(&mut app);
                }

                match stale {
                    Loaded => engine(
                        &mut app,
                        [Event::Loaded {
                            info: info(a),
                            token: old.unwrap(),
                        }],
                    ),
                    LoadFailed => engine(
                        &mut app,
                        [Event::LoadFailed {
                            path: path(a),
                            msg: "bad".into(),
                            play: true,
                            token: old.unwrap(),
                        }],
                    ),
                    Playing => engine(&mut app, [Event::StateChanged(PlayerState::Playing)]),
                    VideoStarted => app.apply_video_events(vec![VideoEvent::Started(path(a))]),
                    VideoError => app.apply_video_events(vec![video_error(a)]),
                    VideoEnded => app.apply_video_events(vec![VideoEvent::Ended {
                        path: path(a),
                        error: None,
                    }]),
                }

                assert_eq!(opening(&app), Some(path(b)), "{row}");
                app.tick_opening(Instant::now() + Duration::from_secs(1));
                assert_eq!(shown(&app), Some(path(b)), "{row}");
                assert_eq!(marquee_text(&app), "Opening: 2. b", "{row}");

                if let Some(token) = new {
                    engine(
                        &mut app,
                        [Event::Loaded {
                            info: info(b),
                            token,
                        }],
                    );
                } else {
                    app.on_probed(path(b), true);
                    app.apply_video_events(vec![VideoEvent::Started(path(b))]);
                }
                assert_eq!(opening(&app), None, "{row}");
                assert!(!marquee_text(&app).contains("Opening"), "{row}");
            }
        }
    }

    fn updates(ports: &crate::app::TestPorts) -> Vec<MprisUpdate> {
        std::iter::from_fn(|| ports.mpris.try_recv().ok()).collect()
    }

    #[test]
    fn an_end_without_a_start_clears_the_opening() {
        let (mut app, _ports) = app_with(&["a.mkv"], true);
        app.video_probe.insert(path("a.mkv"), true);
        app.play_index(0, 0);
        show(&mut app);
        app.apply_video_events(vec![VideoEvent::Ended {
            path: path("a.mkv"),
            error: None,
        }]);
        assert_eq!(opening(&app), None);
        assert!(!marquee_text(&app).contains("Opening"));
    }

    #[test]
    fn stop_during_a_shown_reopen_keeps_the_cover_in_mpris() {
        for stop in [false, true] {
            let (mut app, ports) = app_with(&["0.flac"], false);
            app.play_index(0, 0);
            app.on_track_started(info("0.flac"), false);
            let art = Some(PathBuf::from("/c/0.jpg"));
            app.on_cover_ready(&path("0.flac"), art.clone());
            app.set_state(PlayerState::Stopped);
            app.t_play();
            show(&mut app);
            updates(&ports);
            if stop {
                app.t_stop();
            } else {
                app.end_reopening();
            }
            let got = updates(&ports);
            assert!(
                matches!(
                    &got[..],
                    [MprisUpdate::Track { .. }, MprisUpdate::Art(a), ..] if *a == art
                ),
                "{stop}: {} updates",
                got.len()
            );
        }
    }

    #[test]
    fn nothing_publishes_the_old_position_while_opening() {
        let (mut app, ports) = app_with(&["0.flac", "1.flac", "2.flac"], false);
        app.play_index(0, 0);
        app.on_track_started(info("0.flac"), false);
        app.set_state(PlayerState::Playing);
        ports
            .shared
            .consumed
            .store(3600 * 48_000, std::sync::atomic::Ordering::Release);
        app.play_index(0, 1);
        show(&mut app);
        updates(&ports);
        sent(&ports);

        app.speed_action(Action::SetSpeed(1.5));
        app.set_speed_mode(SpeedMode::Tempo);
        let got = updates(&ports);
        let positions: Vec<Duration> = got
            .iter()
            .filter_map(|u| match u {
                MprisUpdate::Position(p) => Some(*p),
                _ => None,
            })
            .collect();
        assert_eq!(positions, [Duration::ZERO; 2]);

        // The old video's seek does not reach MPRIS.
        app.backend = Backend::Video;
        app.video_cur = Some(crate::app::transport::VideoCur {
            path: path("0.flac"),
            gain: Default::default(),
            loaded: true,
            play: true,
            initial: PlayerState::Playing,
            filled_ms: None,
            since: Instant::now(),
            at: Duration::ZERO,
            answered: true,
        });
        app.apply_video_events(vec![VideoEvent::Seeked(Duration::from_secs(9))]);
        assert!(
            !updates(&ports)
                .iter()
                .any(|u| matches!(u, MprisUpdate::Seeked(_)))
        );
        app.backend = Backend::Engine;
        app.video_cur = None;

        // A client cannot seek: not past the old length into `next`, not within the old track.
        sent(&ports);
        let (tx, rx) = crossbeam_channel::unbounded();
        app.mpris.actions = rx;
        for a in [
            MprisAction::Seek(7_200_000_000),
            MprisAction::Seek(1_000_000),
            MprisAction::SetPosition(1_000_000),
        ] {
            tx.send(a).unwrap();
        }
        app.handle_mpris(&egui::Context::default());
        let got = sent(&ports);
        assert!(got.is_empty(), "{got:?}");
        assert_eq!(opening(&app), Some(path("1.flac")));
    }

    #[test]
    fn stop_drops_the_previous_cover() {
        let (mut app, _ports) = app_with(&["0.flac", "1.flac"], false);
        app.play_index(0, 0);
        app.on_track_started(info("0.flac"), false);
        app.on_cover_ready(&path("0.flac"), Some("/c/0.jpg".into()));
        app.play_index(0, 1);
        app.t_stop();
        assert_eq!(app.cover, None);
    }

    #[test]
    fn stop_before_the_delay_names_the_pick_in_mpris() {
        let (mut app, ports) = app_with(&["0.flac", "1.flac"], false);
        app.play_index(0, 0);
        app.on_track_started(info("0.flac"), false);
        let old_id = app.track_counter;
        updates(&ports);
        app.play_index(0, 1);
        app.t_stop();
        let got = updates(&ports);
        assert!(
            matches!(
                &got[..],
                [
                    MprisUpdate::Track { id, length: None, path: p, .. },
                    MprisUpdate::Position(Duration::ZERO),
                ] if *id != old_id && *p == path("1.flac")
            ),
            "{} updates",
            got.len()
        );
    }

    #[test]
    fn a_stopped_pick_is_saved_with_its_list() {
        let mut cfg = Config::default();
        cfg.video.enabled = false;
        let (mut app, _ports) =
            App::for_test(cfg, Some(crate::library::db::open_memory().unwrap()));
        let list = |name: &str, files: [&str; 2]| {
            let mut l = Playlist::new(name);
            l.add(files.map(|n| Track::from_path(path(n))));
            l
        };
        app.playlists = vec![
            list("A", ["0.flac", "1.flac"]),
            list("B", ["2.flac", "3.flac"]),
        ];
        app.active = 0;
        app.play_index(0, 1);
        app.active = 1;
        app.t_stop();
        app.set_state(PlayerState::Stopped);
        app.save_now();
        assert_eq!(app.cfg.last_playlist.as_deref(), Some("A"));
        assert_eq!(app.cfg.last_track_index, Some(1));
        assert_eq!(app.cfg.last_position_ms, None);
    }

    #[test]
    fn play_does_not_restart_the_old_track_while_a_pick_is_parked() {
        let (mut app, ports) = app_with(&["0.flac", "1.flac"], true);
        app.video_probe.insert(path("0.flac"), false);
        app.play_index(0, 0);
        app.on_track_started(info("0.flac"), false);
        app.set_state(PlayerState::Playing);
        app.play_index(0, 1);
        assert!(app.pick_parked());
        sent(&ports);

        app.play();
        let got = sent(&ports);
        assert!(got.is_empty(), "{got:?}");
        assert_eq!(opening(&app), Some(path("1.flac")));
    }

    #[test]
    fn play_leaves_a_paused_track_paused_while_a_pick_is_parked() {
        for action in [None, Some(Action::Resume), Some(Action::TogglePlay)] {
            let (mut app, ports) = app_with(&["0.flac", "1.flac"], true);
            app.video_probe.insert(path("0.flac"), false);
            app.play_index(0, 0);
            app.on_track_started(info("0.flac"), false);
            app.set_state(PlayerState::Paused);
            app.play_index(0, 1);
            assert!(app.pick_parked());
            sent(&ports);
            match action {
                None => app.play(),
                Some(a) => app.dispatch(&egui::Context::default(), a),
            }
            let got = sent(&ports);
            assert!(got.is_empty(), "{action:?}: {got:?}");
            assert_eq!(opening(&app), Some(path("1.flac")), "{action:?}");

            app.on_probed(path("1.flac"), false);
            let got = sent(&ports);
            assert!(
                matches!(
                    &got[..],
                    [Command::Load { path: p, play: true, .. }, ..] if *p == path("1.flac")
                ),
                "{action:?}: {got:?}"
            );
        }
    }
}
