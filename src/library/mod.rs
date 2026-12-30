pub mod adder;
pub mod art;
pub mod db;
mod matroska;
pub mod scanner;
#[cfg_attr(not(test), expect(dead_code, reason = "called by the tag editor"))]
pub mod tag_write;
pub mod tags;
pub mod views;

use std::path::PathBuf;
use std::time::Duration;

/// ReplayGain values, from the file tags or measured by the player; `None` when absent or
/// unparsable.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ReplayGain {
    pub track_gain_db: Option<f32>,
    pub track_peak: Option<f32>,
    pub album_gain_db: Option<f32>,
    pub album_peak: Option<f32>,
}

impl ReplayGain {
    /// Whether the track or album gain is a finite number.
    pub fn has_gain(&self) -> bool {
        [self.track_gain_db, self.album_gain_db]
            .iter()
            .any(|g| g.is_some_and(f32::is_finite))
    }
}

/// Where a track's metadata came from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Meta {
    /// Built from a path only (`Track::from_path`, M3U entry, playlist item with no library row).
    #[default]
    Unread,
    /// Tags read (or attempted) from a file with this modification stamp (seconds since epoch).
    Read { mtime: i64 },
    /// Library row marked for re-read (db v6 marker).
    Stale,
    /// The file could not be stat'ed when the track was built.
    Missing,
}

impl Meta {
    /// The `tracks.mtime` column value; `None` for states that are never stored.
    pub fn db_mtime(self) -> Option<i64> {
        match self {
            Meta::Read { mtime } => Some(mtime),
            Meta::Stale => Some(-1),
            Meta::Unread | Meta::Missing => None,
        }
    }

    /// Inverse for a stored column value: -1 -> Stale, m -> Read{mtime: m}.
    pub fn from_db(mtime: i64) -> Meta {
        match mtime {
            -1 => Meta::Stale,
            m => Meta::Read { mtime: m },
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Track {
    pub path: PathBuf,
    pub meta: Meta,
    pub size: i64,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub track_no: Option<u32>,
    pub disc_no: Option<u32>,
    pub year: Option<u32>,
    pub genre: Option<String>,
    pub duration_ms: Option<u64>,
    pub bitrate: Option<u32>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u8>,
    pub replay_gain: ReplayGain,
    /// Measured by the player for this version of the file, set only by the readers of the
    /// database; never stored from here.
    pub measured: ReplayGain,
    /// Unix seconds when the track first entered the library; `None` for tracks not in the
    /// library and for library rows not re-read since the v7 migration.
    pub added_at: Option<i64>,
}

impl Track {
    /// Bare track with only a path; title falls back to the file stem.
    pub fn from_path(path: PathBuf) -> Self {
        Self {
            path,
            ..Default::default()
        }
    }

    pub fn file_stem(&self) -> String {
        self.path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.to_string_lossy().into_owned())
    }

    pub fn display_title(&self) -> String {
        match &self.title {
            Some(t) if !t.trim().is_empty() => t.clone(),
            _ => self.file_stem(),
        }
    }

    /// "Artist - Title", or just the title when the artist is unknown.
    pub fn display_name(&self) -> String {
        match &self.artist {
            Some(a) if !a.trim().is_empty() => format!("{a} - {}", self.display_title()),
            _ => self.display_title(),
        }
    }

    /// The gain to play with: the file's own values when they hold a gain, else the measured
    /// ones; never a mix of both.
    pub fn gain(&self) -> ReplayGain {
        if self.replay_gain.has_gain() {
            self.replay_gain
        } else {
            self.measured
        }
    }

    pub fn duration(&self) -> Option<Duration> {
        self.duration_ms.map(Duration::from_millis)
    }

    /// Artist used for library grouping: album artist first, then track artist.
    pub fn group_artist(&self) -> &str {
        self.album_artist
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(self
                .artist
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()))
            .unwrap_or("Unknown Artist")
    }

    pub fn group_album(&self) -> &str {
        self.album
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Unknown Album")
    }

    /// The album of the library grouping as `(artist, album)` keys; `None` without an album.
    pub fn album_key(&self) -> Option<(String, String)> {
        self.album.as_deref().filter(|a| !a.trim().is_empty())?;
        Some((
            group_key(self.group_artist()),
            group_key(self.group_album()),
        ))
    }
}

/// How often a file was played. `last_played` is in unix seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayStat {
    pub plays: u32,
    pub last_played: i64,
}

/// Library grouping and sort key: trimmed, lowercase.
pub fn group_key(s: &str) -> String {
    s.trim().to_lowercase()
}

pub fn format_duration(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meta_db_round_trip() {
        for m in [
            Meta::Read { mtime: 0 },
            Meta::Read {
                mtime: 1_700_000_000,
            },
            Meta::Stale,
        ] {
            assert_eq!(Meta::from_db(m.db_mtime().unwrap()), m);
        }
        assert_eq!(Meta::Unread.db_mtime(), None);
        assert_eq!(Meta::Missing.db_mtime(), None);
        assert_eq!(Track::from_path(PathBuf::from("/a.mp3")).meta, Meta::Unread);
    }

    #[test]
    fn a_gain_of_the_file_beats_a_measured_one() {
        let rg = |track: Option<f32>, album: Option<f32>, peak: Option<f32>| ReplayGain {
            track_gain_db: track,
            track_peak: peak,
            album_gain_db: album,
            album_peak: peak,
        };
        let measured = rg(Some(-7.0), Some(-8.0), Some(0.5));
        let none = ReplayGain::default();
        let cases = [
            (
                "track gain only",
                rg(Some(-1.0), None, None),
                measured,
                true,
            ),
            (
                "album gain only",
                rg(None, Some(-2.0), None),
                measured,
                true,
            ),
            (
                "both",
                rg(Some(-1.0), Some(-2.0), Some(0.9)),
                measured,
                true,
            ),
            ("only a peak", rg(None, None, Some(0.9)), measured, false),
            (
                "not finite",
                rg(Some(f32::NAN), Some(f32::INFINITY), None),
                measured,
                false,
            ),
            ("neither has a gain", none, none, false),
        ];
        for (name, file, measured, from_file) in cases {
            let t = Track {
                replay_gain: file,
                measured,
                ..Default::default()
            };
            assert_eq!(file.has_gain(), from_file, "{name}");
            let want = if from_file { file } else { measured };
            assert_eq!(t.gain(), want, "{name}");
        }
    }
}
