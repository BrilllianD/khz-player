//! What was heard of the track that plays, and when that makes it a play.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::App;
use super::transport::Backend;
use crate::audio::PlayerState;
use crate::library::{PlayStat, db};

/// How far the position may run ahead of the time played, summed over a session.
const SLACK_MAX: Duration = Duration::from_secs(1);
/// No track needs more than this to count, and one of unknown length needs exactly this.
const THRESHOLD_MAX: Duration = Duration::from_secs(240);

/// The player as one step sees it.
pub(super) struct Seen {
    pub pos: Duration,
    pub speed: f32,
    pub playing: bool,
    pub length: Option<Duration>,
}

struct Session {
    path: PathBuf,
    /// The positions heard: sorted, disjoint, touching ranges merged.
    heard: Vec<(Duration, Duration)>,
    last: Duration,
    at: Instant,
    speed: f32,
    /// What is left of `SLACK_MAX`; only time played refills it.
    slack: Duration,
    counted: bool,
    /// False after `leave`, until the session is continued.
    attached: bool,
}

impl Session {
    fn hear(&mut self, mut from: Duration, mut to: Duration) {
        if from == to {
            return;
        }
        // The ranges that overlap or touch the new one.
        let first = self.heard.partition_point(|&(_, end)| end < from);
        let after = self.heard.partition_point(|&(start, _)| start <= to);
        if first < after {
            from = from.min(self.heard[first].0);
            to = to.max(self.heard[after - 1].1);
        }
        self.heard.splice(first..after, [(from, to)]);
    }

    fn total(&self) -> Duration {
        self.heard.iter().map(|&(from, to)| to - from).sum()
    }
}

/// One listening session. It has no clock of its own: every `Instant` is an argument.
#[derive(Default)]
pub(super) struct PlayMeter {
    session: Option<Session>,
}

impl PlayMeter {
    /// The file under observation.
    pub(super) fn path(&self) -> Option<&Path> {
        let session = self.session.as_ref().filter(|s| s.attached)?;
        Some(&session.path)
    }

    /// Observes `path` from its beginning. With `continues`, a session of the same file goes on.
    pub(super) fn start(&mut self, path: &Path, continues: bool, now: Instant) {
        match &mut self.session {
            Some(s) if continues && s.path == path => {
                s.last = Duration::ZERO;
                s.at = now;
                s.attached = true;
            }
            _ => {
                self.session = Some(Session {
                    path: path.to_owned(),
                    heard: Vec::new(),
                    last: Duration::ZERO,
                    at: now,
                    speed: 0.0,
                    slack: SLACK_MAX,
                    counted: false,
                    attached: true,
                });
            }
        }
    }

    /// Stops observing and keeps what a continuation needs.
    pub(super) fn leave(&mut self) {
        if let Some(s) = &mut self.session {
            s.attached = false;
        }
    }

    /// Takes in the player at `now`. True once per session, when it has become a play.
    pub(super) fn step(&mut self, now: Instant, seen: Seen) -> bool {
        let Some(s) = self.session.as_mut().filter(|s| s.attached) else {
            return false;
        };
        if seen.playing {
            let speed = f64::from(s.speed.max(seen.speed).max(0.0));
            let played = now.saturating_duration_since(s.at).mul_f64(speed);
            let allowed = played + s.slack;
            match seen.pos.checked_sub(s.last) {
                Some(moved) if moved <= allowed => {
                    s.hear(s.last, seen.pos);
                    s.slack = SLACK_MAX.min(allowed - moved);
                }
                // A jump: nothing was heard, but the time still counts as played.
                _ => s.slack = SLACK_MAX.min(allowed),
            }
        }
        s.last = seen.pos;
        s.speed = seen.speed;
        s.at = s.at.max(now);

        let threshold = match seen.length {
            Some(length) if !length.is_zero() => THRESHOLD_MAX.min(length / 2),
            _ => THRESHOLD_MAX,
        };
        let reached = !s.counted && s.total() >= threshold;
        s.counted |= reached;
        reached
    }

    /// The position was moved: the next step is measured from `to`.
    pub(super) fn jump(&mut self, to: Duration) {
        if let Some(s) = &mut self.session {
            s.last = to;
        }
    }
}

/// What `App` keeps to count plays.
#[derive(Default)]
pub(super) struct Listening {
    meter: PlayMeter,
    /// The next start of the same file goes on with the session.
    pub(super) continues: bool,
    /// Added to the time of each step.
    #[cfg(test)]
    pub(super) skew: Duration,
}

impl Listening {
    fn now(&self) -> Instant {
        let now = Instant::now();
        #[cfg(test)]
        let now = now + self.skew;
        now
    }
}

impl App {
    /// Shows the meter the player as it is now.
    pub(super) fn tick_play(&mut self) {
        self.step_play(false);
    }

    /// The position was moved to `to`: what lies between was not heard.
    pub(super) fn play_jumped(&mut self, to: Duration) {
        self.listening.meter.jump(to);
    }

    /// The observed track is about to lose its player: a last step, then no more.
    pub(super) fn play_left(&mut self) {
        self.tick_play();
        self.listening.meter.leave();
    }

    /// The track ran to its end: the rest of it counts, under the rule of every step.
    pub(super) fn finish_play(&mut self) {
        self.step_play(true);
    }

    /// A track started; `gapless` when the player went on to it by itself.
    pub(super) fn start_play(&mut self, path: &Path, gapless: bool) {
        // Taken also for a gapless start, so that it does not wait for a later one.
        let continues = std::mem::take(&mut self.listening.continues) || gapless;
        let now = self.listening.now();
        self.listening.meter.start(path, continues, now);
    }

    fn step_play(&mut self, at_end: bool) {
        let Some(path) = self.listening.meter.path() else {
            return;
        };
        let length = self
            .now
            .as_ref()
            .filter(|n| n.path == path)
            .and_then(|n| n.duration);
        let (pos, playing) = if at_end {
            let Some(end) = length else {
                return;
            };
            (end, true)
        } else {
            (self.position(), self.state == PlayerState::Playing)
        };
        let speed = match self.backend {
            Backend::Engine => self.audio.speed(),
            Backend::Video => self.cfg.speed,
        };
        let seen = Seen {
            pos,
            speed,
            playing,
            length,
        };
        let now = self.listening.now();
        if self.listening.meter.step(now, seen)
            && let Some(path) = self.listening.meter.path().map(Path::to_owned)
        {
            self.count(&path);
        }
    }

    /// One more play of `path`, in memory and in the database.
    fn count(&mut self, path: &Path) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let stat = self.play_stats.entry(path.to_owned()).or_insert(PlayStat {
            plays: 0,
            last_played: now,
        });
        stat.plays = stat.plays.saturating_add(1);
        stat.last_played = stat.last_played.max(now);
        self.play_stats_gen += 1;
        if let Some(conn) = &self.db
            && let Err(e) = db::count_play(conn, path, now)
        {
            tracing::warn!("play count: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn secs(secs: u64) -> Duration {
        Duration::from_secs(secs)
    }

    /// A meter with a started session and the time of a test.
    struct Rig {
        meter: PlayMeter,
        now: Instant,
        speed: f32,
        length: Option<Duration>,
    }

    impl Rig {
        fn new(length: Option<Duration>) -> Self {
            let mut rig = Self {
                meter: PlayMeter::default(),
                now: Instant::now(),
                speed: 1.0,
                length,
            };
            rig.start("a", false);
            rig
        }

        fn start(&mut self, path: &str, continues: bool) {
            self.meter.start(Path::new(path), continues, self.now);
        }

        fn step_as(&mut self, after: Duration, pos: Duration, playing: bool) -> bool {
            self.now += after;
            let seen = Seen {
                pos,
                speed: self.speed,
                playing,
                length: self.length,
            };
            self.meter.step(self.now, seen)
        }

        fn step(&mut self, after: Duration, pos: Duration) -> bool {
            self.step_as(after, pos, true)
        }

        /// Plays on from the last position for `time` in steps of `frame`; the answers that
        /// said "a play".
        fn play(&mut self, time: Duration, frame: Duration) -> usize {
            let mut plays = 0;
            let mut left = time;
            while !left.is_zero() {
                let after = frame.min(left);
                left -= after;
                let pos = self.session().last + after.mul_f64(f64::from(self.speed));
                plays += usize::from(self.step(after, pos));
            }
            plays
        }

        fn session(&self) -> &Session {
            self.meter.session.as_ref().expect("a session")
        }

        fn heard(&self) -> Duration {
            self.session().total()
        }
    }

    #[test]
    fn plain_playing_is_heard_at_every_speed() {
        for (speed, track) in [(0.5, 5), (1.0, 10), (2.0, 20)] {
            let mut rig = Rig::new(Some(secs(600)));
            rig.speed = speed;
            rig.play(secs(10), ms(20));
            assert_eq!(rig.heard(), secs(track), "speed {speed}");
        }
    }

    #[test]
    fn a_pause_adds_nothing() {
        let mut rig = Rig::new(Some(secs(600)));
        rig.play(secs(10), ms(100));
        for _ in 0..600 {
            rig.step_as(secs(1), secs(10), false);
        }
        assert_eq!(rig.heard(), secs(10));
        // A seek while paused.
        rig.step_as(secs(1), secs(300), false);
        assert_eq!(rig.heard(), secs(10));
        rig.play(secs(10), ms(100));
        assert_eq!(rig.heard(), secs(20));
    }

    #[test]
    fn late_frames_are_heard_in_full() {
        let mut rig = Rig::new(Some(secs(600)));
        rig.play(secs(30), secs(5));
        assert_eq!(rig.heard(), secs(30));
    }

    #[test]
    fn the_larger_speed_of_two_steps_is_allowed() {
        for (first, second) in [(2.0, 0.5), (0.5, 2.0)] {
            let mut rig = Rig::new(Some(secs(600)));
            rig.speed = first;
            rig.step(Duration::ZERO, Duration::ZERO);
            rig.speed = second;
            rig.step(secs(5), secs(10));
            assert_eq!(rig.heard(), secs(10), "from {first} to {second}");
        }
    }

    #[test]
    fn a_time_before_the_last_step_is_no_time() {
        let mut rig = Rig::new(Some(secs(600)));
        rig.play(secs(10), secs(1));
        let now = rig.now;
        rig.now -= secs(5);
        rig.step(Duration::ZERO, secs(14));
        assert_eq!(rig.heard(), secs(10));
        // The earlier time must not give the next step 5 s more.
        rig.now = now;
        rig.step(Duration::ZERO, secs(19));
        assert_eq!(rig.heard(), secs(10));
    }

    #[test]
    fn a_passage_heard_twice_adds_once() {
        let mut rig = Rig::new(Some(secs(600)));
        for _ in 0..10 {
            rig.meter.jump(Duration::ZERO);
            rig.play(secs(30), ms(100));
        }
        assert_eq!(rig.heard(), secs(30));
        assert_eq!(rig.session().heard, [(Duration::ZERO, secs(30))]);
    }

    #[test]
    fn heard_ranges_stay_sorted_and_merge() {
        let mut rig = Rig::new(Some(secs(600)));
        for from in [100, 20, 60] {
            rig.meter.jump(secs(from));
            rig.play(secs(10), secs(1));
        }
        let at = |from, to| (secs(from), secs(to));
        assert_eq!(rig.session().heard, [at(20, 30), at(60, 70), at(100, 110)]);
        // Touching the first, over the second, short of the third.
        rig.meter.jump(secs(30));
        rig.play(secs(50), secs(1));
        assert_eq!(rig.session().heard, [at(20, 80), at(100, 110)]);
    }

    #[test]
    fn a_far_move_forward_adds_nothing() {
        let mut rig = Rig::new(Some(secs(600)));
        rig.play(secs(10), ms(100));
        assert!(!rig.step(ms(100), secs(300)));
        assert_eq!(rig.heard(), secs(10));
        rig.play(secs(10), ms(100));
        assert_eq!(rig.heard(), secs(20));
    }

    #[test]
    fn a_move_backward_changes_only_the_last_position() {
        let mut rig = Rig::new(Some(secs(600)));
        rig.play(secs(10), ms(100));
        rig.step(ms(100), secs(2));
        assert_eq!(rig.session().last, secs(2));
        assert_eq!(rig.session().heard, [(Duration::ZERO, secs(10))]);
    }

    #[test]
    fn after_a_jump_the_time_since_the_last_step_is_allowed() {
        let mut rig = Rig::new(Some(secs(600)));
        rig.play(secs(10), ms(100));
        rig.now += secs(5);
        rig.meter.jump(secs(100));
        rig.step(Duration::ZERO, secs(105));
        assert_eq!(rig.heard(), secs(15));
    }

    #[test]
    fn small_seeks_in_a_row_add_one_second_at_most() {
        let mut rig = Rig::new(Some(secs(600)));
        let mut pos = Duration::ZERO;
        for _ in 0..300 {
            pos += ms(900);
            rig.step(ms(10), pos);
        }
        let heard = rig.heard();
        assert!(heard <= secs(3) + SLACK_MAX, "heard {heard:?}");
    }

    #[test]
    fn a_play_counts_exactly_at_the_threshold() {
        let cases = [
            (None, secs(240)),
            (Some(Duration::ZERO), secs(240)),
            (Some(secs(1)), ms(500)),
            (Some(secs(200)), secs(100)),
            (Some(secs(480)), secs(240)),
            (Some(secs(600)), secs(240)),
        ];
        for (length, threshold) in cases {
            let mut rig = Rig::new(length);
            let under = threshold - ms(1);
            assert!(!rig.step(under, under), "{length:?}: 1 ms under");
            assert!(rig.step(ms(1), threshold), "{length:?}: at");
            assert_eq!(rig.play(secs(300), secs(1)), 0, "{length:?}: again");
            assert!(rig.heard() > threshold, "{length:?}: still tracked");
        }
    }

    #[test]
    fn a_length_known_late_counts_at_once() {
        let mut rig = Rig::new(None);
        assert_eq!(rig.play(secs(150), secs(1)), 0);
        rig.length = Some(secs(200));
        assert!(rig.step_as(secs(1), secs(150), false));
    }

    #[test]
    fn a_continued_session_keeps_what_was_heard() {
        let mut rig = Rig::new(Some(secs(200)));
        assert_eq!(rig.play(secs(60), secs(1)), 0);
        rig.meter.leave();
        assert_eq!(rig.meter.path(), None);
        rig.now += secs(30);
        rig.start("a", true);
        assert_eq!(rig.meter.path(), Some(Path::new("a")));
        assert_eq!(rig.session().last, Duration::ZERO);
        // The same passage again, then past it.
        assert_eq!(rig.play(secs(99), secs(1)), 0);
        assert_eq!(rig.play(secs(1), secs(1)), 1);
        rig.start("a", true);
        assert_eq!(rig.play(secs(150), secs(1)), 0, "counted once");
    }

    #[test]
    fn a_continued_session_gets_no_time_from_before_it() {
        let mut rig = Rig::new(Some(secs(600)));
        rig.play(secs(10), secs(1));
        rig.now += secs(30);
        rig.start("a", true);
        rig.step(Duration::ZERO, secs(30));
        assert_eq!(rig.heard(), secs(10));
    }

    #[test]
    fn a_new_session_starts_with_nothing_heard() {
        for (path, continues) in [("a", false), ("b", true), ("b", false)] {
            let mut rig = Rig::new(Some(secs(200)));
            assert_eq!(rig.play(secs(101), secs(1)), 1);
            rig.start(path, continues);
            assert_eq!(rig.heard(), Duration::ZERO, "{path} {continues}");
            assert_eq!(rig.play(secs(101), secs(1)), 1, "{path} {continues}");
        }
    }

    #[test]
    fn nothing_is_observed_without_a_session() {
        let mut meter = PlayMeter::default();
        let seen = |pos| Seen {
            pos,
            speed: 1.0,
            playing: true,
            length: Some(secs(1)),
        };
        let now = Instant::now();
        meter.leave();
        meter.jump(secs(1));
        assert_eq!(meter.path(), None);
        assert!(!meter.step(now, seen(secs(1))));

        meter.start(Path::new("a"), true, now);
        meter.leave();
        assert!(!meter.step(now + secs(1), seen(secs(1))));
    }
}

#[cfg(test)]
mod app_tests {
    use super::*;
    use crate::app::TestPorts;
    use crate::audio::{Command, Event, TrackInfo};
    use crate::config::Config;
    use crate::library::Track;
    use crate::playlist::{Playlist, Repeat};
    use crate::video::VideoEvent;
    use std::sync::atomic::Ordering;

    fn secs(secs: u64) -> Duration {
        Duration::from_secs(secs)
    }

    fn info(path: &Path, length: Option<Duration>) -> TrackInfo {
        TrackInfo {
            path: path.to_owned(),
            sample_rate: Some(48_000),
            channels: Some(2),
            duration: length,
            kbps: None,
            codec: String::new(),
        }
    }

    /// An app over a list of files that are each 200 s long, played by one of the backends.
    struct Rig {
        app: App,
        ports: TestPorts,
        /// Where the test has put the player.
        pos: Duration,
        token: u64,
    }

    impl Rig {
        fn new(video: bool, rows: usize) -> Self {
            Self::with_db(video, rows, Some(db::open_memory().unwrap()))
        }

        fn with_db(video: bool, rows: usize, conn: Option<rusqlite::Connection>) -> Self {
            let mut cfg = Config::default();
            cfg.video.enabled = video;
            let (mut app, ports) = App::for_test(cfg, conn);
            let ext = if video { "mkv" } else { "mp3" };
            let mut list = Playlist::new("A");
            list.add((0..rows).map(|i| Track::from_path(format!("/m/{i}.{ext}").into())));
            app.playlists = vec![list];
            app.active = 0;
            app.playing_list = 0;
            for i in 0..rows {
                if video {
                    app.video_probe.insert(format!("/m/{i}.mkv").into(), true);
                }
            }
            Self {
                app,
                ports,
                pos: Duration::ZERO,
                token: 0,
            }
        }

        fn path(&self, row: usize) -> PathBuf {
            self.app.playlists[0].tracks[row].path.clone()
        }

        fn current(&self) -> PathBuf {
            self.app.playlists[0].current_track().unwrap().path.clone()
        }

        fn engine(&mut self, events: impl IntoIterator<Item = Event>) {
            let (tx, rx) = crossbeam_channel::unbounded();
            self.app.audio.events = rx;
            for ev in events {
                tx.send(ev).unwrap();
            }
            self.app.handle_audio_events();
        }

        /// Puts the player at `pos` without a frame.
        fn set_pos(&mut self, pos: Duration) {
            self.pos = pos;
            if self.app.backend == Backend::Video {
                self.ports.video.set_position(pos);
            } else {
                let shared = &self.ports.shared;
                let rate = f64::from(shared.out_rate.load(Ordering::Relaxed));
                let frames = pos.as_secs_f64() * rate / f64::from(shared.speed.load());
                shared.consumed.store(frames as u64, Ordering::Release);
            }
        }

        fn wait(&mut self, time: Duration) {
            self.app.listening.skew += time;
        }

        /// Plays on to `to` with no frame on the way.
        fn run_to(&mut self, to: u64) {
            self.wait(secs(to).saturating_sub(self.pos));
            self.set_pos(secs(to));
        }

        /// Plays on to `to` and shows a frame there.
        fn play_to(&mut self, to: u64) {
            self.run_to(to);
            self.app.tick_play();
        }

        /// The player answers the newest load or resume with a start.
        fn started(&mut self) {
            let path = self.current();
            let commands: Vec<Command> = self.ports.commands.try_iter().collect();
            for c in commands {
                if let Command::Load { token, .. } | Command::Resume { token, .. } = c {
                    self.token = token;
                }
            }
            if self.app.backend == Backend::Video {
                self.ports.video.set_position(Duration::ZERO);
                self.pos = Duration::ZERO;
                self.app.apply_video_events(vec![
                    VideoEvent::Started(path),
                    VideoEvent::Duration(secs(200)),
                ]);
            } else {
                self.set_pos(Duration::ZERO);
                let info = info(&path, Some(secs(200)));
                let token = self.token;
                self.engine([
                    Event::Loaded { info, token },
                    Event::StateChanged(PlayerState::Playing),
                ]);
            }
        }

        fn pick(&mut self, row: usize) {
            self.app.play_index(0, row);
            self.started();
        }

        fn plays(&self, row: usize) -> u32 {
            let path = self.path(row);
            let memory = self.app.play_stats.get(&path).map_or(0, |s| s.plays);
            if let Some(conn) = &self.app.db {
                let stored = db::load_play_stats(conn).unwrap();
                assert_eq!(stored.get(&path).map_or(0, |s| s.plays), memory);
            }
            memory
        }
    }

    const BOTH: [bool; 2] = [false, true];

    #[test]
    fn statistics_are_loaded_at_the_start_and_added_to() {
        let conn = db::open_memory().unwrap();
        let path = Path::new("/m/0.mp3");
        db::count_play(&conn, path, 50).unwrap();
        let mut rig = Rig::with_db(false, 1, Some(conn));
        assert_eq!(rig.plays(0), 1);
        assert_eq!(rig.app.play_stats_gen, 0);
        rig.pick(0);
        rig.play_to(101);
        assert_eq!(rig.plays(0), 2);
        assert_eq!(rig.app.play_stats_gen, 1);
        assert!(rig.app.play_stats[path].last_played > 50);
    }

    #[test]
    fn a_play_is_counted_without_a_usable_database() {
        let no_table = |conn: rusqlite::Connection| {
            conn.execute_batch("DROP TABLE play_stats").unwrap();
            conn
        };
        // No database at all; a table that cannot be read at the start.
        for conn in [None, Some(no_table(db::open_memory().unwrap()))] {
            let mut rig = Rig::with_db(false, 1, conn);
            assert!(rig.app.play_stats.is_empty());
            rig.pick(0);
            rig.play_to(101);
            assert_eq!(rig.app.play_stats[Path::new("/m/0.mp3")].plays, 1);
            assert_eq!(rig.app.play_stats_gen, 1);
        }
        // A write that fails.
        let mut rig = Rig::new(false, 1);
        rig.app
            .db
            .as_ref()
            .unwrap()
            .execute_batch("DROP TABLE play_stats")
            .unwrap();
        rig.pick(0);
        rig.play_to(101);
        assert_eq!(rig.app.play_stats[Path::new("/m/0.mp3")].plays, 1);
        assert_eq!(rig.app.play_stats_gen, 1);
    }

    #[test]
    fn a_path_that_is_not_utf8_is_counted() {
        use std::os::unix::ffi::OsStringExt;
        let mut rig = Rig::new(false, 1);
        let bad = PathBuf::from(std::ffi::OsString::from_vec(
            b"/elsewhere/\xff.wav".to_vec(),
        ));
        rig.app.playlists[0].tracks[0].path = bad;
        rig.pick(0);
        rig.play_to(101);
        assert_eq!(rig.plays(0), 1);
    }

    #[test]
    fn a_track_counts_after_half_of_it_on_both_backends() {
        for video in BOTH {
            let mut rig = Rig::new(video, 1);
            rig.pick(0);
            rig.play_to(99);
            assert_eq!(rig.plays(0), 0, "video {video}");
            rig.play_to(101);
            assert_eq!(rig.plays(0), 1, "video {video}");
        }
    }

    #[test]
    fn the_time_before_a_pause_counts() {
        for video in BOTH {
            let mut rig = Rig::new(video, 1);
            rig.pick(0);
            rig.play_to(96);
            rig.run_to(101);
            if video {
                rig.app.apply_video_events(vec![VideoEvent::Paused(true)]);
            } else {
                rig.engine([Event::StateChanged(PlayerState::Paused)]);
            }
            assert_eq!(rig.plays(0), 1, "video {video}");
        }
    }

    #[test]
    fn the_length_of_another_file_is_not_used() {
        let mut rig = Rig::new(false, 1);
        rig.pick(0);
        rig.app.now = Some(info(Path::new("/m/other.mp3"), Some(secs(10))));
        rig.play_to(101);
        assert_eq!(rig.plays(0), 0);
    }

    #[test]
    fn nothing_is_heard_after_the_mpv_window_closed() {
        let mut rig = Rig::new(true, 1);
        rig.pick(0);
        rig.play_to(60);
        rig.app.apply_video_events(vec![VideoEvent::WindowClosed]);
        rig.wait(secs(100));
        rig.ports
            .shared
            .consumed
            .store(160 * 48_000, Ordering::Release);
        rig.app.tick_play();
        assert_eq!(rig.plays(0), 0);
    }

    #[test]
    fn a_seek_of_the_app_keeps_what_was_heard_before_it() {
        for video in BOTH {
            for relative in [false, true] {
                let mut rig = Rig::new(video, 1);
                rig.pick(0);
                rig.play_to(96);
                rig.run_to(101);
                if relative {
                    rig.app.t_seek_rel(80_000);
                } else {
                    rig.app.t_seek(secs(181));
                }
                assert_eq!(rig.plays(0), 1, "video {video}, relative {relative}");
            }
            // The skipped part does not count.
            let mut rig = Rig::new(video, 1);
            rig.pick(0);
            rig.play_to(60);
            rig.app.t_seek(secs(150));
            rig.set_pos(secs(150));
            rig.app.tick_play();
            rig.play_to(180);
            assert_eq!(rig.plays(0), 0, "video {video}");
        }
    }

    #[test]
    fn a_stop_and_a_speed_change_keep_what_was_heard() {
        for video in BOTH {
            let mut rig = Rig::new(video, 1);
            rig.pick(0);
            rig.play_to(96);
            rig.run_to(101);
            rig.app.t_stop();
            assert_eq!(rig.plays(0), 1, "video {video}");
        }
        let mut rig = Rig::new(true, 1);
        rig.pick(0);
        rig.play_to(96);
        rig.run_to(101);
        rig.app
            .speed_action(crate::shortcuts::Action::SetSpeed(0.5));
        assert_eq!(rig.plays(0), 1);
    }

    #[test]
    fn a_seek_while_paused_adds_nothing() {
        let mut rig = Rig::new(false, 1);
        rig.pick(0);
        rig.play_to(50);
        rig.engine([Event::StateChanged(PlayerState::Paused)]);
        rig.wait(secs(200));
        rig.app.t_seek(secs(150));
        rig.set_pos(secs(150));
        rig.app.tick_play();
        assert_eq!(rig.plays(0), 0);
    }

    #[test]
    fn a_parked_pick_leaves_the_old_track_observed() {
        let mut rig = Rig::new(false, 2);
        rig.app.cfg.video.enabled = true;
        rig.app.playlists[0].tracks[1].path = "/m/unprobed.mkv".into();
        rig.app.video_probe.insert(rig.path(0), false);
        rig.pick(0);
        rig.play_to(95);
        rig.app.play_index(0, 1);
        assert!(rig.app.pick_parked());
        rig.play_to(101);
        assert_eq!(rig.plays(0), 1);
    }

    #[test]
    fn a_seek_made_by_the_player_is_not_heard() {
        // mpv's own keys send only `Seeked`.
        let mut rig = Rig::new(true, 1);
        rig.pick(0);
        rig.play_to(99);
        rig.app
            .apply_video_events(vec![VideoEvent::Seeked(Duration::ZERO)]);
        rig.set_pos(Duration::ZERO);
        rig.play_to(2);
        assert_eq!(rig.plays(0), 0, "the first 2 s again");
        // Forward, to the engine.
        let mut rig = Rig::new(false, 1);
        rig.pick(0);
        rig.play_to(10);
        let token = rig.token;
        rig.engine([Event::Seeked {
            pos: secs(150),
            token,
        }]);
        rig.set_pos(secs(150));
        rig.app.tick_play();
        rig.play_to(200);
        assert_eq!(rig.plays(0), 0);
    }

    #[test]
    fn the_rest_up_to_the_end_counts() {
        for gapless in BOTH {
            // Frames to 198 s of 200 s, then the end.
            let mut rig = Rig::new(false, 1);
            rig.pick(0);
            rig.app.t_seek(secs(99));
            rig.set_pos(secs(99));
            rig.app.tick_play();
            rig.play_to(198);
            assert_eq!(rig.plays(0), 0);
            rig.wait(secs(2));
            let path = rig.path(0);
            if gapless {
                rig.app.on_track_started(info(&path, Some(secs(200))), true);
            } else {
                rig.app.on_track_end();
            }
            assert_eq!(rig.plays(0), 1, "gapless {gapless}");

            // An end at once after a far seek adds nothing.
            let mut rig = Rig::new(false, 1);
            rig.pick(0);
            rig.play_to(50);
            rig.app.t_seek(secs(140));
            rig.set_pos(secs(140));
            rig.app.tick_play();
            if gapless {
                rig.app.on_track_started(info(&path, Some(secs(200))), true);
            } else {
                rig.app.on_track_end();
            }
            assert_eq!(rig.plays(0), 0, "gapless {gapless}");
        }
    }

    #[test]
    fn repeat_one_and_a_one_row_list_continue_the_session() {
        for video in BOTH {
            for repeat in [Repeat::One, Repeat::All] {
                let mut rig = Rig::new(video, 1);
                rig.app.cfg.repeat = repeat;
                rig.pick(0);
                for _ in 0..3 {
                    rig.play_to(200);
                    rig.app.on_track_end();
                    rig.started();
                }
                assert_eq!(rig.plays(0), 1, "video {video}, {repeat:?}");
            }
        }
        // Gapless.
        let mut rig = Rig::new(false, 1);
        rig.app.cfg.repeat = Repeat::One;
        rig.pick(0);
        let path = rig.path(0);
        for _ in 0..3 {
            rig.play_to(200);
            rig.set_pos(Duration::ZERO);
            rig.app.on_track_started(info(&path, Some(secs(200))), true);
        }
        assert_eq!(rig.plays(0), 1);
    }

    #[test]
    fn repeat_one_continues_over_a_probe() {
        let mut rig = Rig::new(true, 1);
        rig.app.cfg.repeat = Repeat::One;
        rig.pick(0);
        rig.play_to(101);
        let path = rig.path(0);
        rig.app.video_probe.clear();
        rig.app.on_track_end();
        assert!(rig.app.pick_parked());
        rig.app.on_probed(path, true);
        rig.started();
        rig.play_to(101);
        assert_eq!(rig.plays(0), 1);
    }

    #[test]
    fn a_pick_of_the_same_row_begins_a_new_session() {
        for video in BOTH {
            let mut rig = Rig::new(video, 1);
            rig.pick(0);
            rig.play_to(101);
            rig.pick(0);
            rig.play_to(101);
            assert_eq!(rig.plays(0), 2, "video {video}");
        }
    }

    #[test]
    fn play_after_a_stop_begins_a_new_session() {
        for video in BOTH {
            let mut rig = Rig::new(video, 1);
            rig.pick(0);
            rig.play_to(101);
            // As after an end the player continued from.
            rig.app.listening.continues = true;
            rig.app.t_stop();
            rig.app.set_state(PlayerState::Stopped);
            rig.app.t_play();
            rig.started();
            rig.play_to(101);
            assert_eq!(rig.plays(0), 2, "video {video}");
        }
    }

    #[test]
    fn play_after_the_end_of_the_list_begins_a_new_session() {
        for video in BOTH {
            let mut rig = Rig::new(video, 1);
            rig.pick(0);
            rig.play_to(200);
            if video {
                let path = rig.path(0);
                rig.app
                    .apply_video_events(vec![VideoEvent::Ended { path, error: None }]);
            } else {
                rig.engine([Event::StateChanged(PlayerState::Stopped)]);
                rig.app.on_track_end();
            }
            rig.app.t_play();
            rig.started();
            rig.play_to(101);
            assert_eq!(rig.plays(0), 2, "video {video}");
        }
    }

    #[test]
    fn an_automatic_skip_over_a_broken_row_keeps_the_session() {
        let mut rig = Rig::new(false, 2);
        rig.app.cfg.repeat = Repeat::All;
        rig.pick(0);
        rig.play_to(101);
        // Row 1 is next and does not load; the list comes back to row 0.
        rig.app.on_track_end();
        let broken = rig.path(1);
        rig.app.on_load_failed(&broken, "broken".into(), true);
        rig.started();
        rig.play_to(101);
        assert_eq!(rig.plays(0), 1);
    }

    #[test]
    fn another_track_in_between_begins_a_new_session() {
        let mut rig = Rig::new(false, 2);
        rig.pick(0);
        rig.play_to(101);
        rig.app.on_track_end();
        rig.started();
        rig.play_to(10);
        rig.app.on_track_end();
        rig.app.play_index(0, 0);
        rig.started();
        rig.play_to(101);
        assert_eq!(rig.plays(0), 2);
    }

    #[test]
    fn turning_video_off_and_on_goes_on_with_the_session() {
        let mut rig = Rig::new(true, 1);
        rig.pick(0);
        rig.play_to(60);
        for (on, to) in [(false, 101), (true, 200)] {
            rig.app.set_video_enabled(on);
            let at = rig.pos;
            rig.started();
            // The player goes on at the old position and says so.
            rig.app.play_jumped(at);
            rig.set_pos(at);
            rig.app.tick_play();
            rig.play_to(to);
            assert_eq!(rig.plays(0), 1, "video on: {on}");
        }
    }
}

/// Only listening counts: skips, loops and pauses, as the app sees them from both players.
#[cfg(test)]
mod key_check {
    use super::*;
    use crate::app::TestPorts;
    use crate::audio::{Command, Event, LoadToken, TrackInfo};
    use crate::config::{self, Config};
    use crate::library::Track;
    use crate::library::scanner::tests::write_wav;
    use crate::playlist::{Playlist, Repeat};
    use crate::shortcuts::Action;
    use crate::video::{MpvCall, VideoEvent};
    use std::sync::atomic::Ordering;

    const BOTH: [bool; 2] = [false, true];
    const FRAME: Duration = Duration::from_secs(1);

    fn secs(secs: u64) -> Duration {
        Duration::from_secs(secs)
    }

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    /// An app over a list of files, and the player it drives.
    struct Driver {
        app: App,
        ports: TestPorts,
        video: bool,
        /// Seeks are made in the mpv window, so the app sends no command.
        window: bool,
        /// The length the player reports for every file.
        length: Option<Duration>,
        /// Where the player is.
        pos: Duration,
        speed: f32,
        /// The token of the newest load or resume.
        token: LoadToken,
        /// The token of the successor announced last.
        next: LoadToken,
    }

    impl Driver {
        fn new(video: bool, rows: usize, length: Option<Duration>) -> Self {
            let ext = if video { "mkv" } else { "mp3" };
            let paths = (0..rows).map(|i| PathBuf::from(format!("/m/{i}.{ext}")));
            let conn = db::open_memory().unwrap();
            Self::over(video, paths.collect(), length, conn)
        }

        fn over(
            video: bool,
            paths: Vec<PathBuf>,
            length: Option<Duration>,
            conn: rusqlite::Connection,
        ) -> Self {
            let mut cfg = Config {
                library_roots: Vec::new(),
                ..Config::default()
            };
            cfg.video.enabled = video;
            let (mut app, ports) = App::for_test(cfg, Some(conn));
            for path in &paths {
                app.video_probe.insert(path.clone(), video);
            }
            let mut list = Playlist::new("A");
            list.add(paths.into_iter().map(Track::from_path));
            app.playlists = vec![list];
            app.active = 0;
            app.playing_list = 0;
            Self {
                app,
                ports,
                video,
                window: false,
                length,
                pos: Duration::ZERO,
                speed: 1.0,
                token: 0,
                next: 0,
            }
        }

        fn path(&self, row: usize) -> PathBuf {
            self.app.playlists[0].tracks[row].path.clone()
        }

        fn current(&self) -> PathBuf {
            self.app.playlists[0].current_track().unwrap().path.clone()
        }

        fn info(&self, path: PathBuf) -> TrackInfo {
            TrackInfo {
                path,
                sample_rate: Some(48_000),
                channels: Some(2),
                duration: self.length,
                kbps: None,
                codec: String::new(),
            }
        }

        /// Reads the tokens of what the app has sent to the engine.
        fn read_commands(&mut self) -> Vec<Command> {
            let commands: Vec<Command> = self.ports.commands.try_iter().collect();
            for command in &commands {
                match command {
                    Command::Load { token, .. } | Command::Resume { token, .. } => {
                        self.token = *token;
                    }
                    Command::PrefetchNext(Some((_, _, token))) => self.next = *token,
                    _ => {}
                }
            }
            commands
        }

        fn engine(&mut self, events: impl IntoIterator<Item = Event>) {
            let (tx, rx) = crossbeam_channel::unbounded();
            self.app.audio.events = rx;
            for ev in events {
                tx.send(ev).unwrap();
            }
            self.app.handle_audio_events();
            self.read_commands();
        }

        fn mpv(&mut self, events: impl IntoIterator<Item = VideoEvent>) {
            self.app.apply_video_events(events.into_iter().collect());
        }

        /// Puts the player at `pos` without a frame.
        fn set_pos(&mut self, pos: Duration) {
            self.pos = pos;
            if self.app.backend == Backend::Video {
                self.ports.video.set_position(pos);
            } else {
                let shared = &self.ports.shared;
                let rate = f64::from(shared.out_rate.load(Ordering::Relaxed));
                let frames = pos.as_secs_f64() * rate / f64::from(shared.speed.load());
                shared.consumed.store(frames as u64, Ordering::Release);
            }
        }

        fn wait(&mut self, time: Duration) {
            self.app.listening.skew += time;
        }

        fn frame(&mut self) {
            self.app.tick_play();
        }

        /// Plays for `time`, with a frame every `frame`.
        fn play_for(&mut self, time: Duration, frame: Duration) {
            let mut left = time;
            while !left.is_zero() {
                let step = frame.min(left);
                left -= step;
                self.wait(step);
                self.set_pos(self.pos + step.mul_f64(f64::from(self.speed)));
                self.frame();
            }
        }

        /// Plays on to `to` seconds at speed 1.
        fn play_to(&mut self, to: u64) {
            self.play_for(secs(to).saturating_sub(self.pos), FRAME);
        }

        /// The player answers the newest load or resume: a start at `at`.
        fn started_at(&mut self, at: Duration) {
            self.read_commands();
            let path = self.current();
            if self.app.backend == Backend::Video {
                self.set_pos(at);
                let mut events = vec![VideoEvent::Started(path)];
                events.extend(self.length.map(VideoEvent::Duration));
                if !at.is_zero() {
                    events.push(VideoEvent::Seeked(at));
                }
                self.mpv(events);
            } else {
                let token = self.token;
                let info = self.info(path);
                self.set_pos(at);
                let mut events = vec![Event::Loaded { info, token }];
                if !at.is_zero() {
                    events.push(Event::Seeked { pos: at, token });
                }
                events.push(Event::StateChanged(PlayerState::Playing));
                self.engine(events);
            }
        }

        fn started(&mut self) {
            self.started_at(Duration::ZERO);
        }

        fn pick(&mut self, row: usize) {
            self.app.play_index(0, row);
            self.started();
        }

        fn pause(&mut self) {
            if self.video {
                self.mpv([VideoEvent::Paused(true)]);
            } else {
                self.engine([Event::StateChanged(PlayerState::Paused)]);
            }
        }

        fn unpause(&mut self) {
            if self.video {
                self.mpv([VideoEvent::Paused(false)]);
            } else {
                self.engine([Event::StateChanged(PlayerState::Playing)]);
            }
        }

        fn set_speed(&mut self, speed: f32) {
            self.app.speed_action(Action::SetSpeed(speed));
            if !self.video {
                // As the engine publishes it.
                self.ports.shared.speed.store(speed);
                self.set_pos(self.pos);
            }
            self.speed = speed;
        }

        /// A seek to `to`: `command`, unless it is made in the mpv window, then a frame that
        /// still sees the old position, one that sees the new one, and `Seeked`.
        fn seek(&mut self, to: Duration, command: impl FnOnce(&mut App)) {
            if !self.window {
                command(&mut self.app);
            }
            self.frame();
            self.set_pos(to);
            self.frame();
            if self.video {
                self.mpv([VideoEvent::Seeked(to)]);
            } else {
                let token = self.token;
                self.engine([Event::Seeked { pos: to, token }]);
            }
            self.frame();
        }

        fn seek_to(&mut self, to: u64) {
            self.seek(secs(to), |app| app.t_seek(secs(to)));
        }

        fn seek_forward(&mut self, by: Duration) {
            let to = self.pos + by;
            self.seek(to, |app| app.t_seek_rel(by.as_millis() as i64));
        }

        /// The track runs to its natural end.
        fn end(&mut self) {
            let length = self.length.expect("a length");
            self.wait(length.saturating_sub(self.pos));
            self.set_pos(length);
            if self.video {
                let path = self.current();
                self.mpv([VideoEvent::Ended { path, error: None }]);
            } else {
                let token = self.token;
                self.engine([
                    Event::StateChanged(PlayerState::Stopped),
                    Event::TrackEnded { token },
                ]);
            }
        }

        /// The engine goes on to the announced successor by itself, 2 s after the last frame.
        fn advance(&mut self) {
            self.wait(secs(2));
            // The clock is the successor's before the event is read.
            self.set_pos(Duration::ZERO);
            let info = self.info(self.current());
            let token = self.next;
            self.engine([Event::Advanced { info, token }]);
        }

        /// `plays` of `path` in memory and in the database, and no change of the statistics
        /// but by a play.
        #[track_caller]
        fn expect(&self, path: &Path, plays: u32, what: &str) {
            let memory = self.app.play_stats.get(path).map_or(0, |s| s.plays);
            assert_eq!(memory, plays, "{what}: plays in memory");
            let stored = db::load_play_stats(self.app.db.as_ref().unwrap()).unwrap();
            assert_eq!(stored, self.app.play_stats, "{what}: database");
            let all: u64 = stored.values().map(|s| u64::from(s.plays)).sum();
            assert_eq!(self.app.play_stats_gen, all, "{what}: generation");
        }
    }

    type Run = fn(&mut Driver);

    /// Rows about one session: name, whether it seeks, length, plays, what happens.
    const ONE_SESSION: &[(&str, bool, Option<u64>, u32, Run)] = &[
        ("0 to 99 s", false, Some(200), 0, |d| d.play_to(99)),
        ("0 to 101 s", false, Some(200), 1, |d| d.play_to(101)),
        ("600 s track, 239 s", false, Some(600), 0, |d| {
            d.play_to(239)
        }),
        ("600 s track, 241 s", false, Some(600), 1, |d| {
            d.play_to(241)
        }),
        ("no length, 239 s", false, None, 0, |d| d.play_to(239)),
        ("no length, 241 s", false, None, 1, |d| d.play_to(241)),
        ("seek to 195 s, natural end", true, Some(200), 0, |d| {
            d.play_to(10);
            d.seek_to(195);
            d.play_to(199);
            d.end();
        }),
        ("20 pauses, 60 s heard", false, Some(200), 0, |d| {
            pauses(d);
        }),
        ("20 pauses, then to 101 s", false, Some(200), 1, |d| {
            pauses(d);
            d.play_to(101);
        }),
        ("the first 30 s ten times", true, Some(200), 0, |d| {
            for _ in 0..10 {
                d.play_to(30);
                d.seek_to(0);
            }
        }),
        ("200 relative seeks", true, Some(200), 0, |d| {
            for _ in 0..200 {
                d.play_for(ms(20), ms(20));
                d.seek_forward(ms(900));
            }
            assert!(d.pos > secs(180), "the seeks moved to {:?}", d.pos);
        }),
        ("speed 0.5, 150 s of time", false, Some(200), 0, |d| {
            d.set_speed(0.5);
            d.play_for(secs(150), FRAME);
        }),
        ("speed 2.0, 51 s of time", false, Some(200), 1, |d| {
            d.set_speed(2.0);
            d.play_for(secs(51), FRAME);
        }),
        ("speed changed, under half", false, Some(200), 0, |d| {
            speed_changes(d);
        }),
        ("speed changed, past half", false, Some(200), 1, |d| {
            speed_changes(d);
            d.play_for(secs(4), FRAME);
        }),
        ("frames 5 s apart", false, Some(200), 1, |d| {
            d.play_for(secs(105), secs(5));
        }),
        ("sleep timer at 90 s", false, Some(200), 0, sleep_at_90),
    ];

    /// 60 s heard in 20 parts, each followed by a pause of a minute.
    fn pauses(d: &mut Driver) {
        for _ in 0..20 {
            d.play_for(secs(3), FRAME);
            d.pause();
            d.wait(secs(60));
            d.frame();
            d.unpause();
        }
        assert_eq!(d.pos, secs(60));
    }

    /// 40 s at 1.0, on to 98 s at 2.0, then 0.5: the position is 99 s.
    fn speed_changes(d: &mut Driver) {
        d.play_to(40);
        d.set_speed(2.0);
        d.play_for(secs(29), FRAME);
        d.set_speed(0.5);
        d.play_for(secs(2), FRAME);
        assert_eq!(d.pos, secs(99));
    }

    fn sleep_at_90(d: &mut Driver) {
        d.play_to(80);
        d.app.toggle_sleep();
        let due = Instant::now() + secs(u64::from(d.app.cfg.sleep_minutes) * 60 + 1);
        d.app.handle_sleep(due);
        d.play_to(90);
        d.read_commands();
        d.ports.video.take_calls();
        d.app.handle_sleep(due + secs(10));
        if d.video {
            assert!(d.ports.video.take_calls().contains(&MpvCall::Pause));
        } else {
            let sent = d.read_commands();
            assert!(sent.iter().any(|c| matches!(c, Command::Pause)), "{sent:?}");
        }
        d.pause();
        for _ in 0..600 {
            d.wait(FRAME);
            d.frame();
        }
    }

    #[test]
    fn one_session_counts_only_what_was_heard() {
        // Every wrong row is named, not only the first.
        let mut wrong = Vec::new();
        for &(name, seeks, length, plays, run) in ONE_SESSION {
            for video in BOTH {
                for window in BOTH {
                    if window && !(video && seeks) {
                        continue;
                    }
                    let mut d = Driver::new(video, 1, length.map(secs));
                    d.window = window;
                    d.pick(0);
                    run(&mut d);
                    let what = format!("{name} (video {video}, window {window})");
                    let got = d.app.play_stats.get(&d.path(0)).map_or(0, |s| s.plays);
                    if got == plays {
                        d.expect(&d.path(0), plays, &what);
                    } else {
                        wrong.push(format!("{what}: {got} plays, not {plays}"));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn five_rounds_of_repeat_one_are_one_play() {
        for (video, gapless) in [(false, false), (false, true), (true, false)] {
            let mut d = Driver::new(video, 1, Some(secs(200)));
            d.app.cfg.repeat = Repeat::One;
            d.app.cfg.gapless = gapless;
            d.pick(0);
            for _ in 0..5 {
                d.play_to(198);
                if gapless {
                    d.advance();
                } else {
                    d.end();
                    d.started();
                }
            }
            let what = format!("repeat one (video {video}, gapless {gapless})");
            d.expect(&d.path(0), 1, &what);
        }
    }

    #[test]
    fn each_pick_of_a_row_counts_by_itself() {
        for video in BOTH {
            for (to, plays) in [(101, 2), (60, 0)] {
                let mut d = Driver::new(video, 1, Some(secs(200)));
                for _ in 0..2 {
                    d.pick(0);
                    d.play_to(to);
                }
                let what = format!("picked twice, to {to} s (video {video})");
                d.expect(&d.path(0), plays, &what);
            }
        }
    }

    #[test]
    fn listening_does_not_add_up_over_a_stop_or_another_track() {
        for video in BOTH {
            let mut d = Driver::new(video, 1, Some(secs(200)));
            d.pick(0);
            d.play_to(60);
            d.app.t_stop();
            if !video {
                // The stopped engine's clock is at 0 when it says so.
                d.set_pos(Duration::ZERO);
                d.engine([Event::StateChanged(PlayerState::Stopped)]);
            }
            d.frame();
            d.app.play();
            d.started();
            d.play_to(60);
            d.expect(&d.path(0), 0, &format!("stop and play (video {video})"));

            let mut d = Driver::new(video, 2, Some(secs(200)));
            for (row, to) in [(0, 60), (1, 10), (0, 60)] {
                d.pick(row);
                d.play_to(to);
            }
            d.expect(&d.path(0), 0, &format!("a, b, a (video {video}): a"));
            d.expect(&d.path(1), 0, &format!("a, b, a (video {video}): b"));
        }
    }

    #[test]
    fn a_track_restored_paused_has_nothing_heard() {
        for video in BOTH {
            let mut d = Driver::new(video, 1, Some(secs(200)));
            d.app.playlists[0].set_current(0);
            let gain = d.app.playlists[0].tracks[0].replay_gain;
            d.app.t_resume(d.path(0), secs(150), gain);
            d.read_commands();
            if video {
                d.set_pos(secs(150));
                let started = VideoEvent::Started(d.path(0));
                d.mpv([
                    started,
                    VideoEvent::Duration(secs(200)),
                    VideoEvent::Seeked(secs(150)),
                ]);
            } else {
                let token = d.token;
                let info = d.info(d.path(0));
                d.set_pos(secs(150));
                d.engine([
                    Event::Loaded { info, token },
                    Event::Seeked {
                        pos: secs(150),
                        token,
                    },
                    Event::StateChanged(PlayerState::Paused),
                ]);
            }
            assert_eq!(d.app.state, PlayerState::Paused, "video {video}");
            d.frame();
            d.wait(secs(300));
            d.frame();
            d.app.t_play();
            d.unpause();
            d.play_to(199);
            d.end();
            d.expect(&d.path(0), 0, &format!("restored (video {video})"));
        }
    }

    #[test]
    fn a_parked_pick_counts_the_track_that_still_sounds() {
        for video in BOTH {
            let mut d = Driver::new(video, 2, Some(secs(200)));
            d.app.cfg.video.enabled = true;
            d.pick(0);
            d.play_to(95);
            let unknown = d.path(1);
            d.app.video_probe.remove(&unknown);
            d.app.play_index(0, 1);
            assert!(d.app.pick_parked(), "video {video}");
            d.play_to(101);
            d.expect(&d.path(0), 1, &format!("parked pick (video {video})"));
            d.expect(&unknown, 0, &format!("parked pick (video {video})"));
        }
    }

    #[test]
    fn video_off_and_on_is_still_one_play() {
        let mut d = Driver::new(true, 1, Some(secs(200)));
        d.pick(0);
        d.play_to(60);
        for on in [false, true] {
            d.app.set_video_enabled(on);
            d.video = on;
            d.started_at(secs(60));
            d.frame();
        }
        assert_eq!(d.app.backend, Backend::Video);
        d.play_to(101);
        d.expect(&d.path(0), 1, "video off and on, to 101 s");
        d.play_to(200);
        d.expect(&d.path(0), 1, "video off and on, to 200 s");
    }

    /// Runs the scan the app has started to its end.
    fn finish_scan(app: &mut App) {
        let start = Instant::now();
        while app.scan.is_some() {
            assert!(start.elapsed() < Duration::from_secs(10), "the scan hangs");
            app.handle_scan_events();
            std::thread::sleep(ms(1));
        }
    }

    #[test]
    fn a_scan_keeps_the_play_of_a_removed_file() {
        let dir = config::test_dir("stats-scan");
        let root = dir.join("music");
        std::fs::create_dir(&root).unwrap();
        let (gone, stays) = (root.join("gone.wav"), root.join("stays.wav"));
        // With another file left, the scan drops the row of the removed one.
        write_wav(&gone, 8000);
        write_wav(&stays, 8000);
        let db_path = dir.join("library.db");
        let conn = db::open(&db_path).unwrap();
        let mut d = Driver::over(false, vec![gone.clone()], Some(secs(200)), conn);
        d.app.cfg.library_roots = vec![root];
        d.app.db_path = db_path.clone();
        d.app.rescan();
        finish_scan(&mut d.app);
        assert_eq!(d.app.library.len(), 2);

        d.pick(0);
        d.play_to(101);
        d.expect(&gone, 1, "before the scan");

        std::fs::remove_file(&gone).unwrap();
        d.app.rescan();
        finish_scan(&mut d.app);
        let left: Vec<&Path> = d.app.library.iter().map(|t| t.path.as_path()).collect();
        assert_eq!(left, [stays.as_path()]);
        d.expect(&gone, 1, "after the scan");

        let cfg = Config {
            library_roots: Vec::new(),
            ..Config::default()
        };
        let (next_start, _ports) = App::for_test(cfg, Some(db::open(&db_path).unwrap()));
        assert_eq!(next_start.play_stats[&gone].plays, 1);
    }
}
