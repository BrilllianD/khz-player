//! What was heard of the track that plays, and when that makes it a play.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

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
