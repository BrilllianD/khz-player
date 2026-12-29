//! The short effect after rows were removed from the shown playlist: where ghosts of the removed
//! rows and the kept rows are painted. Geometry only, no painting. All places are `y` in the
//! content of the list, and layout and hit tests never see them.

use std::ops::Range;

use crate::library::Track;

/// Length of one movement, in seconds.
pub const MOTION: f64 = 0.15;

/// How much of a movement is still to come `age` seconds after its start: 1 at the start,
/// 0 at the end.
pub fn left(age: f64) -> f32 {
    let t = (age / MOTION).clamp(0.0, 1.0) as f32;
    (1.0 - t) * (1.0 - t)
}

/// The effect of one playlist panel.
#[derive(Default)]
pub struct Motion {
    /// Start on the next painted frame.
    pub due: bool,
    /// The running effect.
    pub fade: Option<Fade>,
}

/// What of a list is in view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub list: egui::Id,
    /// Scroll offset.
    pub top: f32,
    pub height: f32,
    pub row_h: f32,
}

/// A removed row that was in view.
pub struct Ghost {
    /// Index of the row now in its place.
    pub at: usize,
    /// Index before the removal.
    pub old: usize,
    pub track: Track,
    /// Place in the queue before the removal, from 0.
    pub queue: Option<usize>,
}

/// One removal on its way from the old picture to the new one.
pub struct Fade {
    start: f64,
    /// The view after the removal.
    after: View,
    /// Rows after the removal.
    n: usize,
    /// In ascending order of `at` and of `old`.
    ghosts: Vec<Ghost>,
    /// How far the rows above the first ghost are from their new place at the start.
    base: f32,
    /// The rows to slide in are too far away: nothing moves, the new ones brighten.
    far: bool,
}

impl Fade {
    /// The effect of removing `removed` (old index and track, ascending) from the list shown as
    /// `before`, which has `n` rows now in a list `height` high: a footer that shrinks with the
    /// removal makes it higher than `before`. `None` when nothing in view changes.
    pub fn new(
        now: f64,
        before: View,
        height: f32,
        n: usize,
        removed: &[(usize, Track)],
    ) -> Option<Self> {
        let h = before.row_h;
        let first = (before.top / h).floor() as usize;
        let end = ((before.top + before.height) / h).ceil() as usize;
        let a = removed.partition_point(|r| r.0 < first);
        let b = removed.partition_point(|r| r.0 < end);
        let top = before.top.min((n as f32 * h - height).max(0.0));
        let mut base = a as f32 * h + top - before.top;
        let far = base > before.height + h;
        let ghosts: Vec<Ghost> = if far {
            base = 0.0;
            Vec::new()
        } else {
            let seen = removed[a..b].iter().enumerate();
            seen.map(|(k, (old, track))| Ghost {
                at: old - a - k,
                old: *old,
                track: track.clone(),
                queue: None,
            })
            .collect()
        };
        if !far && ghosts.is_empty() && base.abs() <= 0.5 {
            return None;
        }
        Some(Self {
            start: now,
            after: View {
                top,
                height,
                ..before
            },
            n,
            ghosts,
            base,
            far,
        })
    }

    /// Gives each ghost its place in the queue: `place` is asked for the old index.
    pub fn set_queue(&mut self, place: impl Fn(usize) -> Option<usize>) {
        for g in &mut self.ghosts {
            g.queue = place(g.old);
        }
    }

    /// Scroll offset after the removal.
    pub fn top(&self) -> f32 {
        self.after.top
    }

    /// `left` of the effect at `now`; `None` once it is over or the view is another one.
    pub fn left(&self, now: f64, view: View) -> Option<f32> {
        let same = |a: f32, b: f32| (a - b).abs() <= 0.5;
        let age = now - self.start;
        (age < MOTION
            && view.list == self.after.list
            && same(view.top, self.after.top)
            && same(view.height, self.after.height)
            && same(view.row_h, self.after.row_h))
        .then(|| left(age))
    }

    /// What is added to the resting `y` of the kept row `row`.
    pub fn shift(&self, row: usize, left: f32) -> f32 {
        if self.far {
            return 0.0;
        }
        let above = self.ghosts.partition_point(|g| g.at <= row);
        (above as f32 * self.after.row_h + self.base) * left
    }

    /// The kept rows whose painted place may be in view.
    pub fn rows(&self, left: f32) -> Range<usize> {
        let View {
            top,
            height,
            row_h: h,
            ..
        } = self.after;
        let low = self.base * left;
        let high = (self.ghosts.len() as f32 * h + self.base) * left;
        // A negative `f32` becomes 0.
        let from = ((top - high) / h).floor() as usize;
        let to = ((top + height - low) / h).ceil() as usize;
        from.min(self.n)..to.min(self.n)
    }

    /// The ghosts with their `y` and height.
    pub fn ghosts(&self, left: f32) -> impl Iterator<Item = (&Ghost, f32, f32)> {
        let h = self.after.row_h;
        self.ghosts.iter().enumerate().map(move |(k, g)| {
            let y = g.at as f32 * h + (k as f32 * h + self.base) * left;
            (g, y, h * left)
        })
    }

    /// Opacity of the kept rows.
    pub fn opacity(&self, left: f32) -> f32 {
        if self.far { 1.0 - 0.7 * left } else { 1.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: f32 = 17.0;
    /// Ten rows and a half.
    const HEIGHT: f32 = 178.5;

    fn view(top: f32) -> View {
        View {
            list: egui::Id::new("list"),
            top,
            height: HEIGHT,
            row_h: H,
        }
    }

    fn removed(rows: &[usize]) -> Vec<(usize, Track)> {
        rows.iter().map(|&i| (i, Track::default())).collect()
    }

    /// Checks one removal of `gone` from `old` rows seen at `top`.
    #[track_caller]
    fn check(case: &str, old: usize, top: f32, gone: &[usize]) {
        let n = old - gone.len();
        let fade = Fade::new(1.0, view(top), HEIGHT, n, &removed(gone))
            .unwrap_or_else(|| panic!("{case}: no effect"));
        let top_after = top.min((n as f32 * H - HEIGHT).max(0.0));
        assert_eq!(fade.top(), top_after, "{case}");
        assert!(!fade.far, "{case}: far");

        // Old index of every row kept.
        let kept: Vec<usize> = (0..old).filter(|i| !gone.contains(i)).collect();
        let was_seen = |i: usize| (i + 1) as f32 * H > top && (i as f32) * H < top + HEIGHT;
        for (j, &i) in kept.iter().enumerate() {
            if was_seen(i) {
                let y = j as f32 * H + fade.shift(j, 1.0);
                assert!(
                    (y - top_after - (i as f32 * H - top)).abs() < 0.01,
                    "{case}: row {i} moved to {y}"
                );
                assert!(fade.rows(1.0).contains(&j), "{case}: row {i} not painted");
            }
            assert_eq!(fade.shift(j, 0.0), 0.0, "{case}: row {i}");
        }

        for left in [1.0, 0.5, 0.1] {
            let mut bands: Vec<(f32, f32)> = (0..n)
                .map(|j| {
                    let y = j as f32 * H + fade.shift(j, left) - top_after;
                    if y + H > 0.01 && y < HEIGHT - 0.01 {
                        assert!(fade.rows(left).contains(&j), "{case}: {j} at {left}");
                    }
                    (y, y + H)
                })
                .collect();
            bands.extend(
                fade.ghosts(left)
                    .map(|(_, y, h)| (y - top_after, y - top_after + h)),
            );
            bands.retain(|b| b.1 > 0.01 && b.0 < HEIGHT - 0.01);
            bands.sort_by(|a, b| a.0.total_cmp(&b.0));
            assert!(
                bands[0].0 <= 0.01,
                "{case}: gap on top at {left}: {bands:?}"
            );
            for w in bands.windows(2) {
                assert!((w[0].1 - w[1].0).abs() < 0.01, "{case}: at {left}: {w:?}");
            }
            // The view stays full when rows are left to fill it.
            let end = bands[bands.len() - 1].1;
            if n as f32 * H >= HEIGHT {
                assert!(end >= HEIGHT - 0.01, "{case}: ends at {end} at {left}");
            }
        }

        let most = (HEIGHT / H) as usize + 2;
        assert!(fade.ghosts(1.0).count() <= most, "{case}");
        for left in [1.0, 0.5, 0.0] {
            assert!(fade.rows(left).len() <= 2 * most + 2, "{case}");
        }
    }

    #[test]
    fn the_effect_starts_at_the_old_picture_and_ends_at_the_new() {
        check("one row", 200, 0.0, &[3]);
        check("two blocks", 200, 0.0, &[1, 2, 6, 7, 8]);
        let end = 200.0 * H - HEIGHT;
        check("end of a scrolled list", 200, end, &[198, 199]);
        check("fractional offset", 200, 10.4 * H, &[11, 14]);
        check("above only", 200, 50.0 * H, &[2, 3]);
        check("above and inside", 200, 50.3 * H, &[2, 3, 52, 55]);
        check("all rows", 6, 0.0, &[0, 1, 2, 3, 4, 5]);
        check(
            "nothing left to scroll",
            12,
            1.5 * H,
            &[0, 1, 2, 3, 4, 5, 6],
        );
        let many: Vec<usize> = (500..9500).collect();
        check("9,000 of 10,000", 10_000, 500.0 * H, &many);
    }

    #[test]
    fn far_beyond_one_view_and_a_row() {
        let top = 500.0 * H;
        // `HEIGHT + H` is 11.5 rows.
        let near = Fade::new(
            0.0,
            view(top),
            HEIGHT,
            989,
            &removed(&(0..11).collect::<Vec<_>>()),
        )
        .unwrap();
        assert!(!near.far);
        assert_eq!(near.shift(600, 1.0), 11.0 * H);
        assert_eq!(near.opacity(1.0), 1.0);

        let gone: Vec<usize> = (0..12).chain([501, 502]).collect();
        let far = Fade::new(0.0, view(top), HEIGHT, 986, &removed(&gone)).unwrap();
        assert!(far.far);
        assert_eq!(far.ghosts(1.0).count(), 0);
        assert_eq!(far.shift(600, 1.0), 0.0);
        assert_eq!(far.rows(1.0), 500..511);
        assert!((far.opacity(1.0) - 0.3).abs() < 1e-6);
        assert_eq!(far.opacity(0.0), 1.0);
    }

    #[test]
    fn no_effect_when_nothing_in_view_changes() {
        assert!(Fade::new(0.0, view(0.0), HEIGHT, 198, &removed(&[50, 199])).is_none());
    }

    #[test]
    fn over_after_the_motion_or_in_another_view() {
        let fade = Fade::new(1.0, view(0.0), HEIGHT, 199, &removed(&[3])).unwrap();
        let same = view(0.0);
        assert_eq!(fade.left(1.0, same), Some(1.0));
        assert_eq!(fade.left(1.0 + MOTION / 2.0, same), Some(0.25));
        assert_eq!(fade.left(1.01 + MOTION, same), None);
        for other in [
            View {
                list: egui::Id::new("other"),
                ..same
            },
            View { top: 1.0, ..same },
            View {
                height: HEIGHT - 1.0,
                ..same
            },
            View {
                row_h: H + 1.0,
                ..same
            },
        ] {
            assert_eq!(fade.left(1.0, other), None, "{other:?}");
        }
    }
}
