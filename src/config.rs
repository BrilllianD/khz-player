use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::playlist::Repeat;

pub const BANDS: usize = 10;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EqConfig {
    pub enabled: bool,
    pub auto: bool,
    pub preamp: f32,
    pub bands: [f32; BANDS],
    pub preset: String,
}

impl Default for EqConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            auto: false,
            preamp: 0.0,
            bands: [0.0; BANDS],
            preset: String::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReplayGainMode {
    #[default]
    Off,
    Track,
    Album,
    /// Album gain, track gain while shuffling.
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Visualization {
    #[default]
    Bars,
    Scope,
    Off,
}

impl Visualization {
    pub fn next(self) -> Self {
        match self {
            Self::Bars => Self::Scope,
            Self::Scope => Self::Off,
            Self::Off => Self::Bars,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LibraryView {
    #[default]
    ArtistAlbum,
    AlbumList,
    FolderTree,
    TrackList,
    GenreArtistAlbum,
    RecentlyAdded,
    RecentlyPlayed,
    MostPlayed,
    NeverPlayed,
}

impl LibraryView {
    pub const ALL: [Self; 9] = [
        Self::ArtistAlbum,
        Self::AlbumList,
        Self::FolderTree,
        Self::TrackList,
        Self::GenreArtistAlbum,
        Self::RecentlyAdded,
        Self::RecentlyPlayed,
        Self::MostPlayed,
        Self::NeverPlayed,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ArtistAlbum => "Artist / Album",
            Self::AlbumList => "Albums",
            Self::FolderTree => "Folders",
            Self::TrackList => "Tracks",
            Self::GenreArtistAlbum => "Genre / Artist / Album",
            Self::RecentlyAdded => "Recently added",
            Self::RecentlyPlayed => "Recently played",
            Self::MostPlayed => "Most played",
            Self::NeverPlayed => "Never played",
        }
    }

    /// What the view holds depends on what was played.
    pub fn uses_plays(self) -> bool {
        match self {
            Self::RecentlyPlayed | Self::MostPlayed | Self::NeverPlayed => true,
            Self::ArtistAlbum
            | Self::AlbumList
            | Self::FolderTree
            | Self::TrackList
            | Self::GenreArtistAlbum
            | Self::RecentlyAdded => false,
        }
    }

    /// A flat list in an order of its own, of the tracks that belong to it.
    pub fn is_ranked(self) -> bool {
        match self {
            Self::RecentlyAdded | Self::RecentlyPlayed | Self::MostPlayed | Self::NeverPlayed => {
                true
            }
            Self::ArtistAlbum
            | Self::AlbumList
            | Self::FolderTree
            | Self::TrackList
            | Self::GenreArtistAlbum => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TrackSort {
    #[default]
    Artist,
    Title,
    Album,
    Duration,
    Added,
}

impl TrackSort {
    pub const ALL: [Self; 5] = [
        Self::Artist,
        Self::Title,
        Self::Album,
        Self::Duration,
        Self::Added,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Artist => "Artist",
            Self::Title => "Title",
            Self::Album => "Album",
            Self::Duration => "Duration",
            Self::Added => "Added",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReplayGainConfig {
    pub mode: ReplayGainMode,
    /// Added to the chosen gain.
    pub preamp_db: f32,
    /// Gain for tracks with neither a usable ReplayGain tag nor a measured gain.
    pub untagged_db: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowConfig {
    /// Width of the main column (player, EQ, playlist), without the library panel.
    pub w: Option<f32>,
    pub h: Option<f32>,
    /// Width of the library panel.
    pub library_w: Option<f32>,
    /// Width the library had in the window whose size was saved, when that was less than its
    /// chosen width.
    pub library_shown: Option<f32>,
}

pub const MIN_VIDEO_HEIGHT: u32 = 144;
pub const MAX_VIDEO_HEIGHT: u32 = 4320;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadConfig {
    /// Download folder; None = `<first library root>/Downloads`.
    pub folder: Option<PathBuf>,
    /// Keep the video stream (prompt checkbox default); false = audio only.
    pub keep_video: bool,
    /// Preferred highest resolution of a video, counted on the smaller side, in pixels.
    pub max_height: u32,
    /// Download a whole playlist from a playlist URL; false = the single item only.
    pub playlist: bool,
}

impl Default for DownloadConfig {
    fn default() -> Self {
        Self {
            folder: None,
            keep_video: false,
            max_height: 1080,
            playlist: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoConfig {
    /// Play video files in the mpv window; false = they play as audio through the engine.
    pub enabled: bool,
}

impl Default for VideoConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// Range and slider step of `Config::ui_scale`.
pub const UI_SCALE_MIN: f32 = 0.75;
pub const UI_SCALE_MAX: f32 = 2.0;
pub const UI_SCALE_STEP: f32 = 0.05;
/// Range, slider step and default of `Config::playlist_text_size`.
pub const PLAYLIST_TEXT_MIN: f32 = 9.0;
pub const PLAYLIST_TEXT_MAX: f32 = 24.0;
pub const PLAYLIST_TEXT_STEP: f32 = 1.0;
pub const PLAYLIST_TEXT_DEFAULT: f32 = 12.0;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub library_roots: Vec<PathBuf>,
    /// Watch the library folders, so that new files appear by themselves (Settings, Library).
    pub watch_library: bool,
    pub font_path: Option<PathBuf>,
    pub volume: f32,
    pub balance: f32,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub last_playlist: Option<String>,
    pub last_track_index: Option<usize>,
    /// Position in the last track when khz-player quit while playing or paused.
    pub last_position_ms: Option<u64>,
    pub show_eq: bool,
    pub show_playlist: bool,
    pub show_library: bool,
    pub time_remaining: bool,
    /// Use the current Omarchy theme and follow its changes; false = Winamp colours.
    pub follow_omarchy_theme: bool,
    /// Repaint rate while playing (spectrum, marquee). Each frame costs CPU.
    pub animation_fps: u32,
    /// Announce the next track to the engine so it starts without a gap.
    pub gapless: bool,
    /// Playback speed, 0.5 to 2.0 in steps of 0.05; 1.0 is normal.
    pub speed: f32,
    /// How a speed other than 1.0 affects pitch: resample (Varispeed) or time-stretch (Tempo).
    pub speed_mode: crate::audio::SpeedMode,
    /// Sleep timer length in minutes (Ctrl+S).
    pub sleep_minutes: u32,
    /// Desktop notification on each started track while the window is unfocused.
    pub notify_track_change: bool,
    /// Cover of the current track at the right of the spectrum (Settings, Appearance).
    pub show_cover: bool,
    /// Spectrum row: bars, scope or off; click the row to cycle.
    pub visualization: Visualization,
    /// Library panel view (header switch).
    pub library_view: LibraryView,
    /// Track list sort column.
    pub library_sort: TrackSort,
    /// Track list sorts descending.
    pub library_sort_desc: bool,
    /// Interface scale, `UI_SCALE_MIN` to `UI_SCALE_MAX`; window sizes stay saved at 1x.
    pub ui_scale: f32,
    /// Playlist text size in points, before the interface scale.
    pub playlist_text_size: f32,
    /// Short effects on playlist rows (Settings, Appearance).
    pub row_effects: bool,
    /// The interface at twice `ui_scale` (Ctrl+D).
    pub double_size: bool,
    /// Output device as a cpal `DeviceId` string (`pulseaudio:<sink>`); None = system default.
    pub output_device: Option<String>,
    pub eq: EqConfig,
    /// Loudness normalisation from the file tags (Settings, Audio).
    pub replaygain: ReplayGainConfig,
    pub window: WindowConfig,
    /// Downloads through yt-dlp (Settings, Download).
    pub download: DownloadConfig,
    /// Video playback in the mpv window.
    pub video: VideoConfig,
}

impl Default for Config {
    fn default() -> Self {
        let music = directories::UserDirs::new()
            .and_then(|u| u.audio_dir().map(|p| p.to_path_buf()))
            .or_else(|| directories::BaseDirs::new().map(|b| b.home_dir().join("Music")));
        Self {
            library_roots: music.into_iter().collect(),
            watch_library: true,
            font_path: None,
            volume: 0.8,
            balance: 0.0,
            shuffle: false,
            repeat: Repeat::Off,
            last_playlist: None,
            last_track_index: None,
            last_position_ms: None,
            show_eq: true,
            show_playlist: true,
            show_library: false,
            time_remaining: false,
            follow_omarchy_theme: true,
            animation_fps: 30,
            gapless: true,
            speed: 1.0,
            speed_mode: crate::audio::SpeedMode::Varispeed,
            sleep_minutes: 30,
            notify_track_change: false,
            show_cover: false,
            visualization: Visualization::Bars,
            library_view: LibraryView::ArtistAlbum,
            library_sort: TrackSort::Artist,
            library_sort_desc: false,
            ui_scale: 1.0,
            playlist_text_size: PLAYLIST_TEXT_DEFAULT,
            row_effects: true,
            double_size: false,
            output_device: None,
            eq: EqConfig::default(),
            replaygain: ReplayGainConfig::default(),
            window: WindowConfig::default(),
            download: DownloadConfig::default(),
            video: VideoConfig::default(),
        }
    }
}

/// Project directories under the user's home; none under tests so no unit test can
/// write the user's config, DB or caches (the temp fallback applies).
#[cfg(not(test))]
pub fn project_dirs() -> Option<directories::ProjectDirs> {
    directories::ProjectDirs::from("", "", "khz-player")
}

#[cfg(test)]
pub fn project_dirs() -> Option<directories::ProjectDirs> {
    None
}

/// Moves each `(from, to)` directory pair. A directory is only moved when
/// the new one does not exist yet, so a fresh install or an already migrated
/// setup is untouched.
pub fn migrate_dirs(pairs: &[(PathBuf, PathBuf)]) {
    for (from, to) in pairs {
        if !from.is_dir() || to.exists() {
            continue;
        }
        if let Some(parent) = to.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::rename(from, to) {
            Ok(()) => tracing::info!("moved {} to {}", from.display(), to.display()),
            Err(e) => tracing::warn!("could not move {} to {}: {e}", from.display(), to.display()),
        }
    }
}

/// One-time move of the pre-rename `rmp` config and data directories to their `khz-player` locations.
pub fn migrate_legacy_dirs() {
    let Some(new) = project_dirs() else { return };
    let Some(old) = directories::ProjectDirs::from("", "", "rmp") else {
        return;
    };
    let pairs = [
        (
            old.config_dir().to_path_buf(),
            new.config_dir().to_path_buf(),
        ),
        (old.data_dir().to_path_buf(), new.data_dir().to_path_buf()),
    ];
    migrate_dirs(&pairs);
}

/// Where config and data go when the platform gives no home directory.
fn fallback_dir() -> PathBuf {
    fallback_in(std::env::temp_dir())
}

/// `tmp/khz-player`, with `/tmp` standing in for a relative `tmp` (a relative `TMPDIR`).
fn fallback_in(tmp: PathBuf) -> PathBuf {
    let tmp = if tmp.is_absolute() {
        tmp
    } else {
        PathBuf::from("/tmp")
    };
    tmp.join("khz-player")
}

pub fn config_dir() -> PathBuf {
    project_dirs()
        .map(|d| d.config_dir().to_path_buf())
        .unwrap_or_else(fallback_dir)
}

pub fn data_dir() -> PathBuf {
    project_dirs()
        .map(|d| d.data_dir().to_path_buf())
        .unwrap_or_else(fallback_dir)
}

impl Config {
    pub fn path() -> PathBuf {
        config_dir().join("config.toml")
    }

    /// Loads the config: defaults or partial values, plus a message for the
    /// user when the file could not be read or held bad values.
    pub fn load() -> (Self, Option<String>) {
        Self::load_from(&Self::path())
    }

    /// Config for a load that failed: no library folders, so the scanner does
    /// not fall back to `~/Music` and prune the library against it.
    fn no_roots() -> Self {
        Config {
            library_roots: Vec::new(),
            ..Default::default()
        }
    }

    pub fn load_from(path: &Path) -> (Self, Option<String>) {
        let mut unknown = Vec::new();
        let (mut cfg, mut err) = match std::fs::read_to_string(path) {
            Ok(s) if s.trim().is_empty() => {
                (Self::no_roots(), Some(set_aside(path, &"file is empty")))
            }
            Ok(s) => {
                if let Ok(t) = s.parse::<toml::Table>() {
                    unknown_keys(&t, &schema(), "", &mut unknown);
                    unknown.retain(|k| !LEGACY_KEYS.contains(&k.as_str()));
                }
                match toml::from_str::<Config>(&s) {
                    Ok(c) => (c, None),
                    Err(e) => Self::load_partial(path, &s, e),
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Self::default(), None),
            Err(e) => (Self::no_roots(), Some(set_aside(path, &e))),
        };
        if !unknown.is_empty() {
            let name = path
                .file_name()
                .map_or_else(|| "config".into(), |n| n.to_string_lossy());
            let msg = format!(
                "{name}: unknown key(s) ignored and dropped on the next save: {}",
                unknown.join(", ")
            );
            err = Some(match err {
                Some(e) => format!("{e}; {msg}"),
                None => msg,
            });
        }
        let clamped = cfg.clamp();
        if !clamped.is_empty() {
            let name = path
                .file_name()
                .map_or_else(|| "config".into(), |n| n.to_string_lossy());
            let msg = format!(
                "{name}: out-of-range value(s) pulled into range: {}",
                clamped.join(", ")
            );
            err = Some(match err {
                Some(e) => format!("{e}; {msg}"),
                None => msg,
            });
        }
        (cfg, err)
    }

    /// Whole-struct parse failed: keep every key that is valid on its own.
    fn load_partial(path: &Path, text: &str, e: toml::de::Error) -> (Self, Option<String>) {
        let whole = |e: &dyn std::fmt::Display| (Self::no_roots(), Some(set_aside(path, e)));
        let Ok(mut t) = text.parse::<toml::Table>() else {
            return whole(&e);
        };
        let bad = drop_bad_keys(&mut t);
        if bad.is_empty() {
            return whole(&e);
        }
        let roots_read = t.contains_key("library_roots");
        match t.try_into::<Config>() {
            Ok(mut c) => {
                if !roots_read {
                    c.library_roots.clear();
                }
                let msg = format!("invalid value for {}, other settings kept", bad.join(", "));
                (c, Some(set_aside(path, &msg)))
            }
            Err(e2) => whole(&e2),
        }
    }

    pub fn save(&self) -> anyhow::Result<()> {
        self.save_to(&Self::path())
    }

    pub fn save_to(&self, path: &Path) -> anyhow::Result<()> {
        write_atomic(path, &toml::to_string_pretty(self)?)
    }

    /// Pulls hand-edited values back into range. Returns the keys whose value
    /// changed (a NaN counts as changed). Blank entries of `library_roots` are
    /// dropped without being returned.
    pub fn clamp(&mut self) -> Vec<&'static str> {
        let same = |a: f32, b: f32| a.to_bits() == b.to_bits();
        let before = self.clone();
        let d = Self::default();
        self.volume = in_range(self.volume, 0.0, 1.0, d.volume);
        self.balance = in_range(self.balance, -1.0, 1.0, 0.0);
        self.speed = crate::audio::snap_speed(self.speed);
        self.animation_fps = self.animation_fps.clamp(10, 60);
        self.ui_scale = in_range(self.ui_scale, UI_SCALE_MIN, UI_SCALE_MAX, 1.0);
        self.playlist_text_size = in_range(
            self.playlist_text_size,
            PLAYLIST_TEXT_MIN,
            PLAYLIST_TEXT_MAX,
            PLAYLIST_TEXT_DEFAULT,
        );
        self.sleep_minutes = self.sleep_minutes.clamp(1, 480);
        self.output_device = self.output_device.take().filter(|s| !s.trim().is_empty());
        let max = crate::eq_presets::MAX_DB;
        self.eq.preamp = in_range(self.eq.preamp, -max, max, 0.0);
        for b in &mut self.eq.bands {
            *b = in_range(*b, -max, max, 0.0);
        }
        self.replaygain.preamp_db = in_range(self.replaygain.preamp_db, -15.0, 15.0, 0.0);
        self.replaygain.untagged_db = in_range(self.replaygain.untagged_db, -15.0, 15.0, 0.0);
        for v in [
            &mut self.window.w,
            &mut self.window.h,
            &mut self.window.library_w,
            &mut self.window.library_shown,
        ] {
            *v = v.filter(|x| x.is_finite() && *x > 0.0);
        }
        self.download.max_height = self
            .download
            .max_height
            .clamp(MIN_VIDEO_HEIGHT, MAX_VIDEO_HEIGHT);
        self.download.folder = self.download.folder.take().filter(|p| !is_blank(p));
        let roots = self.library_roots.len();
        self.library_roots.retain(|p| !is_blank(p));
        if self.library_roots.len() < roots {
            tracing::warn!("empty entries of library_roots ignored");
        }
        let mut changed = Vec::new();
        let mut note = |key: &'static str, hit: bool| {
            if hit {
                changed.push(key);
            }
        };
        note("volume", !same(before.volume, self.volume));
        note("balance", !same(before.balance, self.balance));
        note("speed", !same(before.speed, self.speed));
        note("animation_fps", before.animation_fps != self.animation_fps);
        note("ui_scale", !same(before.ui_scale, self.ui_scale));
        note(
            "playlist_text_size",
            !same(before.playlist_text_size, self.playlist_text_size),
        );
        note("sleep_minutes", before.sleep_minutes != self.sleep_minutes);
        note("eq.preamp", !same(before.eq.preamp, self.eq.preamp));
        note(
            "eq.bands",
            !before
                .eq
                .bands
                .iter()
                .zip(&self.eq.bands)
                .all(|(&a, &b)| same(a, b)),
        );
        note(
            "replaygain.preamp_db",
            !same(before.replaygain.preamp_db, self.replaygain.preamp_db),
        );
        note(
            "replaygain.untagged_db",
            !same(before.replaygain.untagged_db, self.replaygain.untagged_db),
        );
        note(
            "download.max_height",
            before.download.max_height != self.download.max_height,
        );
        changed
    }
}

/// Keys of removed settings; old files load without an unknown-key message and
/// the next save drops them.
const LEGACY_KEYS: [&str; 3] = ["version", "window.x", "window.y"];

/// Every key `Config` knows, as a table. Every `Option` field must be set
/// here, or its key is reported as unknown.
fn schema() -> toml::Table {
    let c = Config {
        font_path: Some(PathBuf::from("f")),
        last_playlist: Some(String::new()),
        last_track_index: Some(0),
        last_position_ms: Some(0),
        output_device: Some(String::new()),
        window: WindowConfig {
            w: Some(0.0),
            h: Some(0.0),
            library_w: Some(0.0),
            library_shown: Some(0.0),
        },
        download: DownloadConfig {
            folder: Some(PathBuf::from("d")),
            ..Default::default()
        },
        ..Default::default()
    };
    toml::to_string(&c)
        .expect("Config serializes")
        .parse::<toml::Table>()
        .expect("own output parses")
}

/// Dotted names of the keys in `file` that `schema` lacks. Descends only
/// where both sides are tables; arrays are leaves.
fn unknown_keys(file: &toml::Table, schema: &toml::Table, prefix: &str, out: &mut Vec<String>) {
    for (k, v) in file {
        match (v, schema.get(k)) {
            (_, None) => out.push(format!("{prefix}{k}")),
            (toml::Value::Table(a), Some(toml::Value::Table(b))) => {
                unknown_keys(a, b, &format!("{prefix}{k}."), out);
            }
            _ => {}
        }
    }
}

/// Removes the keys that do not deserialize on their own and returns their
/// dotted names, so one bad value does not reset every setting.
fn drop_bad_keys(table: &mut toml::Table) -> Vec<String> {
    fn ok(k: &str, v: &toml::Value) -> bool {
        let mut t = toml::Table::new();
        t.insert(k.to_owned(), v.clone());
        t.try_into::<Config>().is_ok()
    }
    let mut bad = Vec::new();
    let keys: Vec<String> = table.keys().cloned().collect();
    for k in keys {
        let v = table[&k].clone();
        if ok(&k, &v) {
            continue;
        }
        if let toml::Value::Table(mut sub) = v {
            let mark = bad.len();
            let subkeys: Vec<String> = sub.keys().cloned().collect();
            for sk in subkeys {
                let mut one = toml::Table::new();
                one.insert(sk.clone(), sub[&sk].clone());
                if !ok(&k, &toml::Value::Table(one)) {
                    sub.remove(&sk);
                    bad.push(format!("{k}.{sk}"));
                }
            }
            if ok(&k, &toml::Value::Table(sub.clone())) {
                table.insert(k, toml::Value::Table(sub));
                continue;
            }
            // Not a table field: report the key once, not its sub-keys.
            bad.truncate(mark);
        }
        table.remove(&k);
        bad.push(k);
    }
    bad
}

/// Whether `p` names no folder: it is empty or white space only.
pub(crate) fn is_blank(p: &Path) -> bool {
    p.as_os_str().to_string_lossy().trim().is_empty()
}

/// Clamps a finite `v` into `lo..=hi`; non-finite gives `fallback`.
pub(crate) fn in_range(v: f32, lo: f32, hi: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        fallback
    }
}

/// A free `<name>.broken` (or `<name>.broken.1`, `.2`, ... when that exists)
/// sibling of `path`, so neither the next save nor an earlier broken copy is
/// overwritten.
fn free_broken_path(path: &Path) -> (String, String, PathBuf) {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut n = 0u32;
    loop {
        let broken_name = if n == 0 {
            format!("{name}.broken")
        } else {
            format!("{name}.broken.{n}")
        };
        let broken = path.with_file_name(&broken_name);
        if std::fs::symlink_metadata(&broken).is_err() {
            return (name, broken_name, broken);
        }
        n += 1;
    }
}

/// Renames a file that failed to parse to `<name>.broken` (or `<name>.broken.1`, `.2`, ... when
/// that exists), so neither the next save nor an earlier broken copy is overwritten. Returns a
/// message for the user.
pub fn set_aside(path: &Path, err: &dyn std::fmt::Display) -> String {
    let (name, broken_name, broken) = free_broken_path(path);
    match std::fs::rename(path, &broken) {
        Ok(()) => format!("{name} could not be read, moved to {broken_name}: {err}"),
        Err(e) => format!("{name} could not be read ({err}); moving it aside failed: {e}"),
    }
}

/// Copies `bytes` to a free `<name>.broken` sibling, syncs the copy and its
/// directory, leaving `path` in place. Returns the user message, or an error
/// message when the copy failed.
pub fn copy_aside(
    path: &Path,
    bytes: &[u8],
    err: &dyn std::fmt::Display,
) -> Result<String, String> {
    use std::io::Write;
    let (name, broken_name, broken) = free_broken_path(path);
    let copy = || -> std::io::Result<()> {
        let source = existing_regular_file(path);
        let mut f = create_private_tmp(&broken, source.as_ref())?;
        let res = f
            .write_all(bytes)
            .and_then(|()| match &source {
                Some(meta) => f.set_permissions(meta.permissions()),
                None => Ok(()),
            })
            .and_then(|()| f.sync_all());
        drop(f);
        if res.is_err() {
            let _ = std::fs::remove_file(&broken);
        }
        res
    };
    match copy() {
        Ok(()) => {
            let dir = broken.parent().unwrap_or(Path::new("."));
            sync_dir(dir);
            Ok(format!(
                "{name} could not be read, copied to {broken_name}: {err}"
            ))
        }
        Err(e) => Err(format!(
            "{name} could not be read ({err}); copying it aside failed: {e}"
        )),
    }
}

/// Metadata of `path` when it is an existing regular file; symlinks are not
/// followed.
fn existing_regular_file(path: &Path) -> Option<std::fs::Metadata> {
    std::fs::symlink_metadata(path)
        .ok()
        .filter(|meta| meta.file_type().is_file())
}

/// Creates `tmp` exclusively. When `source` is an existing regular file, the
/// new file is created with mode 0600 so its bytes are never readable by
/// others before the source's permission bits are applied.
fn create_private_tmp(
    tmp: &Path,
    source: Option<&std::fs::Metadata>,
) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    if source.is_some() {
        opts.mode(0o600);
    }
    let f = opts.open(tmp)?;
    #[cfg(test)]
    CREATED_MODE.with(|slot| {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = f.metadata() {
            slot.set(Some(meta.permissions().mode() & 0o777));
        }
    });
    Ok(f)
}

#[cfg(test)]
thread_local! {
    static SYNC_TRACE: std::cell::RefCell<Vec<&'static str>> = const { std::cell::RefCell::new(Vec::new()) };
    static CREATED_MODE: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
    static FAIL_NEXT_WRITE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Makes the next `write_atomic` call fail; test builds only.
#[cfg(test)]
pub(crate) fn fail_next_write_atomic() {
    FAIL_NEXT_WRITE.with(|f| f.set(true));
}

/// Records sync order in tests; a no-op otherwise.
fn trace(step: &'static str) {
    #[cfg(test)]
    SYNC_TRACE.with(|t| t.borrow_mut().push(step));
    let _ = step;
}

static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Unique hidden sibling of `path` for `write_atomic`.
fn tmp_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let n = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    path.with_file_name(format!(".{name}.{}.{n}.tmp", std::process::id()))
}

/// Directories from the deepest missing ancestor of `dir` up to `dir`, in the
/// order `create_dir_all` will create them.
fn missing_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut missing = Vec::new();
    let mut cur = dir;
    while !cur.as_os_str().is_empty() && std::fs::symlink_metadata(cur).is_err() {
        missing.push(cur.to_path_buf());
        let Some(parent) = cur.parent() else { break };
        cur = parent;
    }
    missing.reverse();
    missing
}

/// Writes through a temporary file and a rename, so a crash never leaves a
/// half-written file behind.
pub fn write_atomic(path: &Path, bytes: impl AsRef<[u8]>) -> anyhow::Result<()> {
    write_atomic_with(path, bytes.as_ref(), true)
}

/// Like `write_atomic`, but does not create a missing parent directory: the
/// write fails with `NotFound` instead.
pub(crate) fn write_atomic_in_existing_dir(
    path: &Path,
    bytes: impl AsRef<[u8]>,
) -> anyhow::Result<()> {
    write_atomic_with(path, bytes.as_ref(), false)
}

fn write_atomic_with(path: &Path, bytes: &[u8], create_dirs: bool) -> anyhow::Result<()> {
    #[cfg(test)]
    if FAIL_NEXT_WRITE.with(|f| f.replace(false)) {
        anyhow::bail!("injected write failure");
    }
    let mut created = Vec::new();
    if create_dirs && let Some(dir) = path.parent() {
        created = missing_dirs(dir);
        std::fs::create_dir_all(dir)?;
    }
    write_via(&tmp_path(path), path, bytes, &created)
}

/// Syncs a directory, logging failures.
fn sync_dir(dir: &Path) {
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    match std::fs::File::open(dir).and_then(|d| d.sync_all()) {
        Ok(()) => trace("dir_sync"),
        Err(e) => tracing::warn!("could not sync directory {}: {e}", dir.display()),
    }
}

/// Writes `bytes` to `tmp` (which must not exist), syncs it, renames it onto
/// `path`, syncs the parent directory and the parent of each directory
/// `create_dir_all` created. Removes `tmp` on failure only when this call
/// created it.
fn write_via(
    tmp: &Path,
    path: &Path,
    bytes: &[u8],
    created_dirs: &[PathBuf],
) -> anyhow::Result<()> {
    use std::io::Write;
    let existing = existing_regular_file(path);
    let mut f = create_private_tmp(tmp, existing.as_ref())?;
    let res = f
        .write_all(bytes)
        .and_then(|()| match &existing {
            Some(meta) => f.set_permissions(meta.permissions()),
            None => Ok(()),
        })
        .and_then(|()| f.sync_all());
    if let Err(e) = res {
        let _ = std::fs::remove_file(tmp);
        return Err(e.into());
    }
    trace("file_sync");
    drop(f);
    if let Err(e) = std::fs::rename(tmp, path) {
        let _ = std::fs::remove_file(tmp);
        return Err(e.into());
    }
    trace("rename");
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    sync_dir(dir);
    for created in created_dirs {
        if let Some(parent) = created.parent() {
            sync_dir(parent);
        }
    }
    Ok(())
}

/// A fresh empty directory for tests, removed when the calling test ends. Call it on the test's
/// own thread, with a name no other test uses.
#[cfg(test)]
pub fn test_dir(name: &str) -> PathBuf {
    use std::collections::BTreeMap;
    use std::sync::{Mutex, PoisonError};
    use std::thread::{self, ThreadId};

    static USERS: Mutex<BTreeMap<String, ThreadId>> = Mutex::new(BTreeMap::new());
    let me = thread::current().id();
    let user = *USERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(name.to_owned())
        .or_insert(me);
    assert!(user == me, "two tests use test_dir({name:?})");
    let d = std::env::temp_dir().join(format!("khz-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    remove_at_test_end(&d);
    d
}

/// Removes `dir` when the calling thread ends. The test harness runs each test on a thread of
/// its own and joins it, also with `--test-threads=1`.
#[cfg(test)]
pub(crate) fn remove_at_test_end(dir: &Path) {
    struct Dirs(std::cell::RefCell<Vec<PathBuf>>);
    impl Drop for Dirs {
        fn drop(&mut self) {
            for d in self.0.get_mut() {
                let _ = std::fs::remove_dir_all(d);
            }
        }
    }
    thread_local! {
        static DIRS: Dirs = const { Dirs(std::cell::RefCell::new(Vec::new())) };
    }
    DIRS.with(|t| t.0.borrow_mut().push(dir.to_owned()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tests_never_use_the_user_dirs() {
        assert!(project_dirs().is_none());
        assert!(Config::path().starts_with(std::env::temp_dir()));
    }

    #[test]
    fn test_dir_is_removed_with_its_thread() {
        let dir = std::thread::spawn(|| {
            let dir = test_dir("dir-removed");
            std::fs::write(dir.join("f"), "x").unwrap();
            let again = test_dir("dir-removed");
            assert_eq!(std::fs::read_dir(&again).unwrap().count(), 0);
            std::fs::write(again.join("f"), "x").unwrap();
            again
        })
        .join()
        .unwrap();
        assert!(!dir.exists());
    }

    #[test]
    fn test_dir_refuses_the_name_of_another_test() {
        let file = test_dir("dir-claimed").join("f");
        std::fs::write(&file, "x").unwrap();
        let other = std::thread::spawn(|| test_dir("dir-claimed")).join();
        assert!(other.is_err());
        assert!(file.exists());
    }

    /// Set, to `parallel` or `single`, only on the child that runs the peers.
    const PEERS: &str = "KHZ_TEST_DIR_PEERS";

    /// Files of one peer, each with its bytes as just written: `name` in the
    /// `test_dir` of the peer and a fixture whose name both peers use.
    fn peer_files(name: &str, secs: &str) -> Vec<(PathBuf, Vec<u8>)> {
        use crate::audio::decoder::fixtures::ffmpeg_fixture;

        let own = test_dir(name).join("own");
        std::fs::write(&own, name).unwrap();
        let sine = format!("sine=duration={secs}");
        let fixture = ffmpeg_fixture(&["-f", "lavfi", "-i", &sine], "peer.wav");
        std::iter::once(own)
            .chain(fixture)
            .map(|p| {
                let bytes = std::fs::read(&p).unwrap();
                (p, bytes)
            })
            .collect()
    }

    fn assert_kept(files: &[(PathBuf, Vec<u8>)]) {
        for (path, bytes) in files {
            let read = std::fs::read(path);
            assert!(
                read.as_ref().is_ok_and(|r| r == bytes),
                "not kept: {} ({:?})",
                path.display(),
                read.map(|r| r.len())
            );
        }
    }

    fn wait_for(what: &str, done: impl Fn() -> bool) {
        use std::time::{Duration, Instant};

        let start = Instant::now();
        while !done() {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "waited 20 s for {what}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    #[ignore = "run by tests_keep_their_directories_until_they_end"]
    fn dir_peer_1_ends_first() {
        let Ok(mode) = std::env::var(PEERS) else {
            return;
        };
        let files = peer_files("peer-1", "0.1");
        let signals = std::env::temp_dir();
        let list: String = files
            .iter()
            .map(|(p, _)| format!("{}\n", p.display()))
            .collect();
        std::fs::write(signals.join("part"), list).unwrap();
        std::fs::rename(signals.join("part"), signals.join("peer-1")).unwrap();
        if mode == "parallel" {
            wait_for("the files of peer 2", || signals.join("peer-2").exists());
        }
        assert_kept(&files);
    }

    #[test]
    #[ignore = "run by tests_keep_their_directories_until_they_end"]
    fn dir_peer_2_ends_last() {
        if std::env::var_os(PEERS).is_none() {
            return;
        }
        let files = peer_files("peer-2", "0.2");
        let signals = std::env::temp_dir();
        wait_for("the files of peer 1", || signals.join("peer-1").exists());
        let list = std::fs::read_to_string(signals.join("peer-1")).unwrap();
        let first: Vec<PathBuf> = list.lines().map(PathBuf::from).collect();
        assert_eq!(first.len(), files.len());
        std::fs::write(signals.join("peer-2"), "").unwrap();
        wait_for("the end of peer 1", || {
            first.iter().all(|p| !p.parent().unwrap().exists())
        });
        assert_kept(&files);
    }

    #[test]
    fn tests_keep_their_directories_until_they_end() {
        for (mode, threads) in [("parallel", "2"), ("single", "1")] {
            let tmp = test_dir("dir-peers");
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["config::tests::dir_peer_", "--ignored", "--test-threads"])
                .arg(threads)
                .env("TMPDIR", &tmp)
                .env(PEERS, mode)
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success(), "{mode}: {stdout}");
            assert!(stdout.contains("2 passed"), "{mode}: {stdout}");
            let left: Vec<_> = std::fs::read_dir(&tmp)
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .filter(|n| n.to_string_lossy().starts_with("khz-"))
                .collect();
            assert!(left.is_empty(), "{mode}: left {left:?}");
        }
    }

    #[test]
    fn write_via_syncs_file_then_dir() {
        let dir = test_dir("atomic-sync-order");
        let p = dir.join("config.toml");
        SYNC_TRACE.with(|t| t.borrow_mut().clear());
        write_atomic(&p, "x").unwrap();
        let steps = SYNC_TRACE.with(|t| t.borrow().clone());
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(steps, ["file_sync", "rename", "dir_sync"]);
    }

    #[test]
    fn temp_is_created_private_when_target_is_regular() {
        use std::os::unix::fs::PermissionsExt;
        let dir = test_dir("atomic-private-tmp");
        let p = dir.join("config.toml");
        std::fs::write(&p, "old").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();

        CREATED_MODE.with(|m| m.set(None));
        write_atomic(&p, "new").unwrap();
        let created = CREATED_MODE.with(std::cell::Cell::get);
        assert_eq!(created, Some(0o600));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "new");
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );

        let msg = copy_aside(&p, b"copy", &"bad").unwrap();
        assert!(msg.contains("copied to"), "{msg}");
        let created = CREATED_MODE.with(std::cell::Cell::get);
        let broken = dir.join("config.toml.broken");
        assert_eq!(created, Some(0o600));
        assert_eq!(std::fs::read_to_string(&broken).unwrap(), "copy");
        assert_eq!(
            std::fs::metadata(&broken).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_atomic_syncs_parents_of_created_dirs() {
        let dir = test_dir("atomic-mkdir");
        let p = dir.join("a/b/config.toml");
        SYNC_TRACE.with(|t| t.borrow_mut().clear());
        write_atomic(&p, "x").unwrap();
        let steps = SYNC_TRACE.with(|t| t.borrow().clone());
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            steps,
            ["file_sync", "rename", "dir_sync", "dir_sync", "dir_sync"]
        );
    }

    #[test]
    fn write_via_keeps_a_preexisting_tmp() {
        let d = test_dir("atomic-tmp-exists");
        let tmp = d.join(".x.tmp");
        std::fs::write(&tmp, "other").unwrap();
        assert!(write_via(&tmp, &d.join("x"), b"new", &[]).is_err());
        assert_eq!(std::fs::read_to_string(&tmp).unwrap(), "other");
    }

    #[test]
    fn migrate_dirs_moves_into_missing_parent() {
        let d = test_dir("migrate-move");
        let from = d.join("old/cfg");
        let to = d.join("new/deep/cfg");
        std::fs::create_dir_all(&from).unwrap();
        std::fs::write(from.join("a"), "x").unwrap();
        migrate_dirs(&[(from.clone(), to.clone())]);
        assert_eq!(std::fs::read_to_string(to.join("a")).unwrap(), "x");
        assert!(!from.exists());
    }

    #[test]
    fn migrate_dirs_keeps_both_when_target_exists() {
        let d = test_dir("migrate-both");
        let from = d.join("old");
        let to = d.join("new");
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(from.join("a"), "old").unwrap();
        std::fs::write(to.join("a"), "new").unwrap();
        migrate_dirs(&[(from.clone(), to.clone())]);
        assert_eq!(std::fs::read_to_string(from.join("a")).unwrap(), "old");
        assert_eq!(std::fs::read_to_string(to.join("a")).unwrap(), "new");
    }

    #[test]
    fn migrate_dirs_keeps_source_when_target_is_empty_dir() {
        let d = test_dir("migrate-empty-target");
        let from = d.join("old");
        let to = d.join("new");
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(from.join("a"), "old").unwrap();
        migrate_dirs(&[(from.clone(), to.clone())]);
        assert_eq!(std::fs::read_to_string(from.join("a")).unwrap(), "old");
        assert!(!to.join("a").exists());
    }

    #[test]
    fn migrate_dirs_skips_missing_source() {
        let d = test_dir("migrate-missing");
        let from = d.join("old");
        let to = d.join("new");
        migrate_dirs(&[(from, to.clone())]);
        assert!(!to.exists());
    }

    fn dotted(t: &toml::Table, prefix: &str, out: &mut Vec<String>) {
        for (k, v) in t {
            match v {
                toml::Value::Table(sub) => dotted(sub, &format!("{prefix}{k}."), out),
                _ => out.push(format!("{prefix}{k}")),
            }
        }
    }

    /// G3.1: any key added or renamed updates this list in the same commit.
    #[test]
    fn config_keys_pinned() {
        let mut v = Vec::new();
        dotted(&schema(), "", &mut v);
        v.sort();
        let want = [
            "animation_fps",
            "balance",
            "double_size",
            "download.folder",
            "download.keep_video",
            "download.max_height",
            "download.playlist",
            "eq.auto",
            "eq.bands",
            "eq.enabled",
            "eq.preamp",
            "eq.preset",
            "follow_omarchy_theme",
            "font_path",
            "gapless",
            "last_playlist",
            "last_position_ms",
            "last_track_index",
            "library_roots",
            "library_sort",
            "library_sort_desc",
            "library_view",
            "notify_track_change",
            "output_device",
            "playlist_text_size",
            "repeat",
            "replaygain.mode",
            "replaygain.preamp_db",
            "replaygain.untagged_db",
            "row_effects",
            "show_cover",
            "show_eq",
            "show_library",
            "show_playlist",
            "shuffle",
            "sleep_minutes",
            "speed",
            "speed_mode",
            "time_remaining",
            "ui_scale",
            "video.enabled",
            "visualization",
            "volume",
            "watch_library",
            "window.h",
            "window.library_shown",
            "window.library_w",
            "window.w",
        ];
        assert_eq!(v, want);
    }

    #[test]
    fn legacy_keys_not_reported() {
        let dir = test_dir("legacy-keys");
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "version = 1\nx = 1\n[window]\nx = 10.0\ny = 20.0\nw = 700.0\n",
        )
        .unwrap();
        let (cfg, msg) = Config::load_from(&path);
        assert_eq!(
            msg.as_deref(),
            Some("config.toml: unknown key(s) ignored and dropped on the next save: x")
        );
        assert_eq!(cfg.window.w, Some(700.0));
        assert!(!dir.join("config.toml.broken").exists());
    }

    #[test]
    fn upgraded_file_loads_silently_and_keeps_values() {
        let mut bands = [0.0; BANDS];
        bands[2] = 3.5;
        let orig = Config {
            library_roots: vec![PathBuf::from("/m/a")],
            watch_library: false,
            font_path: Some(PathBuf::from("/f.ttf")),
            volume: 0.5,
            balance: -0.25,
            shuffle: true,
            repeat: Repeat::One,
            last_playlist: Some("p".into()),
            last_track_index: Some(3),
            last_position_ms: Some(1234),
            show_eq: false,
            show_playlist: false,
            show_library: true,
            time_remaining: true,
            follow_omarchy_theme: false,
            animation_fps: 45,
            gapless: false,
            speed: 1.25,
            speed_mode: crate::audio::SpeedMode::Tempo,
            sleep_minutes: 90,
            notify_track_change: true,
            show_cover: false,
            visualization: Visualization::Off,
            library_view: LibraryView::FolderTree,
            library_sort: TrackSort::Added,
            library_sort_desc: true,
            ui_scale: 1.15,
            playlist_text_size: 15.0,
            row_effects: false,
            double_size: true,
            output_device: Some("pulseaudio:x".into()),
            eq: EqConfig {
                enabled: true,
                auto: true,
                preamp: 1.5,
                bands,
                preset: "Rock".into(),
            },
            replaygain: ReplayGainConfig {
                mode: ReplayGainMode::Track,
                preamp_db: 2.5,
                untagged_db: -3.5,
            },
            window: WindowConfig {
                w: Some(700.0),
                h: Some(500.0),
                library_w: Some(300.0),
                library_shown: Some(280.0),
            },
            download: DownloadConfig {
                folder: Some(PathBuf::from("/m/dl")),
                keep_video: true,
                max_height: 720,
                playlist: true,
            },
            video: VideoConfig { enabled: false },
        };
        let mut table = toml::to_string(&orig)
            .unwrap()
            .parse::<toml::Table>()
            .unwrap();
        let (mut have, mut want) = (Vec::new(), Vec::new());
        dotted(&table, "", &mut have);
        dotted(&schema(), "", &mut want);
        assert_eq!(have, want);

        table.insert("version".into(), toml::Value::Integer(1));
        let window = table
            .get_mut("window")
            .and_then(|w| w.as_table_mut())
            .unwrap();
        window.insert("x".into(), toml::Value::Float(10.0));
        window.insert("y".into(), toml::Value::Float(20.0));
        let dir = test_dir("config-legacy");
        let path = dir.join("config.toml");
        std::fs::write(&path, toml::to_string(&table).unwrap()).unwrap();

        let (loaded, msg) = Config::load_from(&path);
        assert_eq!(msg, None);
        assert!(!dir.join("config.toml.broken").exists());
        assert_eq!(
            toml::to_string(&loaded).unwrap(),
            toml::to_string(&orig).unwrap()
        );

        loaded.save_to(&path).unwrap();
        let saved = std::fs::read_to_string(&path)
            .unwrap()
            .parse::<toml::Table>()
            .unwrap();
        assert!(!saved.contains_key("version"));
        let window = saved["window"].as_table().unwrap();
        assert!(!window.contains_key("x"));
        assert!(!window.contains_key("y"));
        assert!(window.contains_key("w"));
    }

    #[test]
    fn bad_window_sizes_load_as_none() {
        let dir = test_dir("config-window-sizes");
        let path = dir.join("config.toml");
        std::fs::write(&path, "[window]\nw = 0.0\nh = -1.0\nlibrary_w = inf\n").unwrap();
        let (c, msg) = Config::load_from(&path);
        assert_eq!(msg, None);
        assert_eq!(
            (c.window.w, c.window.h, c.window.library_w),
            (None, None, None)
        );

        for bad in ["nan", "inf", "0.0", "-1.0"] {
            std::fs::write(&path, format!("[window]\nlibrary_shown = {bad}\n")).unwrap();
            let (c, msg) = Config::load_from(&path);
            assert_eq!(msg, None, "{bad}");
            assert_eq!(c.window.library_shown, None, "{bad}");
        }
        assert!(
            !toml::to_string(&Config::default())
                .unwrap()
                .contains("library_shown")
        );

        std::fs::write(&path, "[window]\nw = 0.5\nh = 400.0\n").unwrap();
        let (c, msg) = Config::load_from(&path);
        assert_eq!(msg, None);
        assert_eq!((c.window.w, c.window.h), (Some(0.5), Some(400.0)));
    }

    #[test]
    fn unknown_key_named_and_values_kept() {
        let dir = test_dir("unknown-key");
        let p = dir.join("config.toml");
        std::fs::write(
            &p,
            "volume = 0.5\nvolme = 0.5\n[eq]\nenabled = true\nbogus = 1\n",
        )
        .unwrap();
        let (cfg, msg) = Config::load_from(&p);
        assert_eq!(cfg.volume, 0.5);
        assert!(cfg.eq.enabled);
        assert_eq!(
            msg.as_deref(),
            Some(
                "config.toml: unknown key(s) ignored and dropped on the next save: eq.bogus, volme"
            )
        );
        assert!(!dir.join("config.toml.broken").exists());
    }

    #[test]
    fn all_known_keys_load_silently() {
        let dir = test_dir("all-known");
        let p = dir.join("config.toml");
        std::fs::write(&p, toml::to_string(&schema()).unwrap()).unwrap();
        assert_eq!(Config::load_from(&p).1, None);
    }

    #[test]
    fn unknown_and_bad_keys_joined() {
        let dir = test_dir("unknown-and-bad");
        let p = dir.join("config.toml");
        std::fs::write(&p, "volume = \"loud\"\nvolme = 1\n").unwrap();
        let msg = Config::load_from(&p).1.unwrap();
        let (bad, unk) = msg.split_once("; ").unwrap();
        assert!(bad.contains("invalid value for volume"));
        assert!(bad.contains("config.toml.broken"));
        assert!(unk.ends_with("unknown key(s) ignored and dropped on the next save: volme"));
    }

    #[test]
    fn roundtrip() {
        let mut c = Config::default();
        c.eq.bands[3] = 4.5;
        c.repeat = Repeat::One;
        c.output_device = Some("pulseaudio:alsa_output.x".into());
        let s = toml::to_string_pretty(&c).unwrap();
        let back: Config = toml::from_str(&s).unwrap();
        assert_eq!(back.eq.bands[3], 4.5);
        assert_eq!(back.repeat, Repeat::One);
        assert_eq!(
            back.output_device.as_deref(),
            Some("pulseaudio:alsa_output.x")
        );
    }

    #[test]
    fn output_device_empty_loads_as_none() {
        let dir = test_dir("config-output-device");
        let path = dir.join("config.toml");
        std::fs::write(&path, "output_device = \"\"\n").unwrap();
        let (c, err) = Config::load_from(&path);
        assert!(err.is_none());
        assert_eq!(c.output_device, None);
        std::fs::write(&path, "output_device = \"pulseaudio:x\"\n").unwrap();
        let (c, _) = Config::load_from(&path);
        assert_eq!(c.output_device.as_deref(), Some("pulseaudio:x"));
    }

    #[test]
    fn old_config_follows_theme() {
        let c: Config = toml::from_str("volume = 0.5\n").unwrap();
        assert!(c.follow_omarchy_theme);
    }

    #[test]
    fn partial_file_uses_defaults() {
        let c: Config = toml::from_str("volume = 0.3\n[eq]\nenabled = true\n").unwrap();
        assert_eq!(c.volume, 0.3);
        assert!(c.eq.enabled);
        assert!(c.show_playlist);
        assert!(c.gapless);
        assert_eq!(c.sleep_minutes, 30);
        assert!(!c.notify_track_change);
        assert!(!c.show_cover);
        assert_eq!(c.visualization, Visualization::Bars);
        assert!(!c.double_size);
        assert_eq!(c.ui_scale, 1.0);
        assert_eq!(c.playlist_text_size, 12.0);
        assert_eq!(c.output_device, None);
        assert_eq!(c.replaygain, ReplayGainConfig::default());
    }

    #[test]
    fn double_size_loads() {
        let c: Config = toml::from_str("double_size = true\n").unwrap();
        assert!(c.double_size);
    }

    #[test]
    fn visualization_loads_and_cycles() {
        let c: Config = toml::from_str("visualization = \"scope\"\n").unwrap();
        assert_eq!(c.visualization, Visualization::Scope);
        assert_eq!(Visualization::Bars.next(), Visualization::Scope);
        assert_eq!(
            Visualization::Bars.next().next().next(),
            Visualization::Bars
        );
    }

    #[test]
    fn library_view_keys_load_and_bad_value_defaults() {
        let c: Config = toml::from_str(
            "library_view = \"genre-artist-album\"\nlibrary_sort = \"duration\"\nlibrary_sort_desc = true\n",
        )
        .unwrap();
        assert_eq!(c.library_view, LibraryView::GenreArtistAlbum);
        assert_eq!(c.library_sort, TrackSort::Duration);
        assert!(c.library_sort_desc);

        let dir = test_dir("config-library-view");
        let path = dir.join("config.toml");
        std::fs::write(&path, "library_view = \"nope\"\nshuffle = true\n").unwrap();
        let (c, msg) = Config::load_from(&path);
        assert_eq!(c.library_view, LibraryView::ArtistAlbum);
        assert!(c.shuffle);
        assert!(msg.is_some_and(|m| m.contains("library_view")));

        assert_eq!(LibraryView::ALL.len(), 9);
        assert_eq!(
            LibraryView::ALL[5..],
            [
                LibraryView::RecentlyAdded,
                LibraryView::RecentlyPlayed,
                LibraryView::MostPlayed,
                LibraryView::NeverPlayed,
            ]
        );
        for (value, view) in [
            ("recently-added", LibraryView::RecentlyAdded),
            ("recently-played", LibraryView::RecentlyPlayed),
            ("most-played", LibraryView::MostPlayed),
            ("never-played", LibraryView::NeverPlayed),
        ] {
            let line = format!("library_view = \"{value}\"");
            std::fs::write(&path, &line).unwrap();
            let (c, msg) = Config::load_from(&path);
            assert_eq!((c.library_view, msg), (view, None), "{value}");
            let saved = toml::to_string(&c).unwrap();
            assert!(saved.lines().any(|l| l == line), "{value}: {saved}");
        }
        let labels: Vec<&str> = LibraryView::ALL.iter().map(|v| v.label()).collect();
        assert!(labels.iter().all(|l| !l.is_empty()));
        let mut sorted = labels.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), labels.len());
    }

    #[test]
    fn show_cover_loads() {
        let c: Config = toml::from_str("show_cover = true\n").unwrap();
        assert!(c.show_cover);
    }

    #[test]
    fn notify_track_change_loads() {
        let c: Config = toml::from_str("notify_track_change = true\n").unwrap();
        assert!(c.notify_track_change);
    }

    #[test]
    fn write_atomic_rename_failure_removes_tmp() {
        let dir = test_dir("atomic-rename");
        let target = dir.join("config.toml");
        std::fs::create_dir_all(target.join("inner")).unwrap();
        assert!(write_atomic(&target, "x").is_err());
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names, ["config.toml"]);
    }

    #[test]
    fn write_atomic_failure_keeps_old_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = test_dir("atomic-ro");
        let path = dir.join("config.toml");
        std::fs::write(&path, "old").unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        if std::fs::File::create(dir.join("probe")).is_ok() {
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
            return;
        }
        let res = write_atomic(&path, "new");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let content = std::fs::read_to_string(&path).unwrap();
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(res.is_err());
        assert_eq!(content, "old");
        assert_eq!(names, ["config.toml"]);
    }

    #[test]
    fn write_atomic_replaces_and_tmp_names_unique() {
        let dir = test_dir("atomic-replace");
        let p = dir.join("config.toml");
        write_atomic(&p, "a").unwrap();
        write_atomic(&p, "b").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "b");
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names, ["config.toml"]);
        let (t1, t2) = (tmp_path(&p), tmp_path(&p));
        assert_ne!(t1, t2);
        for t in [&t1, &t2] {
            assert_eq!(t.parent(), Some(dir.as_path()));
            assert!(
                t.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(".config.toml.")
            );
        }
    }

    #[test]
    fn watch_library_is_on_unless_saved_off() {
        let path = test_dir("config-watch").join("config.toml");
        std::fs::write(&path, "library_roots = []\n").unwrap();
        let (mut cfg, err) = Config::load_from(&path);
        assert_eq!(err, None);
        assert!(cfg.watch_library, "a file without the key");
        cfg.watch_library = false;
        cfg.save_to(&path).unwrap();
        assert!(!Config::load_from(&path).0.watch_library);
    }

    #[test]
    fn empty_config_is_not_defaults() {
        let dir = test_dir("config-empty");
        let path = dir.join("config.toml");
        std::fs::write(&path, "").unwrap();
        let (cfg, err) = Config::load_from(&path);
        assert!(cfg.library_roots.is_empty());
        assert!(err.is_some_and(|e| e.contains("config.toml")));
        assert!(dir.join("config.toml.broken").exists());

        std::fs::write(&path, "\n  \n").unwrap();
        let (cfg, err) = Config::load_from(&path);
        assert!(cfg.library_roots.is_empty());
        assert!(err.is_some_and(|e| e.contains("config.toml")));
        assert!(dir.join("config.toml.broken.1").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_aside_keeps_earlier_broken() {
        let dir = test_dir("config-bad-twice");
        let path = dir.join("config.toml");
        std::fs::write(&path, "volume = oops\n").unwrap();
        let _ = Config::load_from(&path);
        std::fs::write(&path, "volume = nope\n").unwrap();
        let (_, err) = Config::load_from(&path);
        assert!(err.is_some_and(|e| e.contains("config.toml.broken.1")));
        assert_eq!(
            std::fs::read_to_string(dir.join("config.toml.broken")).unwrap(),
            "volume = oops\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("config.toml.broken.1")).unwrap(),
            "volume = nope\n"
        );
    }

    #[test]
    fn bad_file_is_renamed_not_overwritten() {
        let dir = test_dir("config-bad");
        let path = dir.join("config.toml");
        let text = "library_roots = [\"/my/music\"]\nvolume = oops\n";
        std::fs::write(&path, text).unwrap();
        let (cfg, err) = Config::load_from(&path);
        assert!(err.is_some_and(|e| e.contains("config.toml.broken")));
        assert!(cfg.library_roots.is_empty());
        assert_eq!(cfg.volume, Config::default().volume);
        cfg.save_to(&path).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("config.toml.broken")).unwrap(),
            text
        );
        let (_, err) = Config::load_from(&path);
        assert!(err.is_none());
    }

    #[test]
    fn inline_table_in_scalar_key_reported_once() {
        let mut t: toml::Table = toml::from_str("volume = {a = 1}\nshuffle = true\n").unwrap();
        assert_eq!(drop_bad_keys(&mut t), vec!["volume".to_owned()]);
        assert!(!t.contains_key("volume"));
    }

    #[test]
    fn missing_file_loads_defaults_silently() {
        let dir = test_dir("config-missing");
        let (cfg, err) = Config::load_from(&dir.join("config.toml"));
        assert!(err.is_none());
        assert_eq!(cfg.library_roots, Config::default().library_roots);
        assert!(!dir.join("config.toml.broken").exists());
    }

    #[test]
    fn unreadable_file_is_set_aside() {
        let dir = test_dir("config-nonutf8");
        let path = dir.join("config.toml");
        let bytes = b"volume = 0.5\n# \xff\n";
        std::fs::write(&path, bytes).unwrap();
        let (cfg, err) = Config::load_from(&path);
        assert!(err.is_some_and(|e| e.contains("config.toml.broken")));
        assert_eq!(
            std::fs::read(dir.join("config.toml.broken")).unwrap(),
            bytes
        );
        assert!(cfg.library_roots.is_empty());

        let dir = test_dir("config-isdir");
        let path = dir.join("config.toml");
        std::fs::create_dir(&path).unwrap();
        let (cfg, err) = Config::load_from(&path);
        assert!(err.is_some());
        assert!(cfg.library_roots.is_empty());
    }

    #[test]
    fn one_bad_key_keeps_the_rest() {
        let dir = test_dir("config-badkey");
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "library_roots = [\"/my/music\"]\nvolume = \"loud\"\nshuffle = true\n\
             [eq]\nenabled = true\nbands = [1.0, 2.0]\n",
        )
        .unwrap();
        let (cfg, err) = Config::load_from(&path);
        let err = err.unwrap();
        assert!(
            err.contains("volume")
                && err.contains("eq.bands")
                && err.contains("config.toml.broken")
        );
        assert!(cfg.shuffle);
        assert!(cfg.eq.enabled);
        assert_eq!(cfg.eq.bands, [0.0; BANDS]);
        assert_eq!(cfg.volume, Config::default().volume);
        assert_eq!(cfg.library_roots, vec![PathBuf::from("/my/music")]);

        let dir = test_dir("config-badroots");
        let path = dir.join("config.toml");
        std::fs::write(&path, "library_roots = 5\nshuffle = true\n").unwrap();
        let (cfg, err) = Config::load_from(&path);
        assert!(err.is_some_and(|e| e.contains("library_roots")));
        assert!(cfg.library_roots.is_empty());
        assert!(cfg.shuffle);
    }

    #[test]
    fn values_clamped_on_load() {
        let dir = test_dir("config-clamp");
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "volume = 3.0\nbalance = -7.0\nanimation_fps = 500\nsleep_minutes = 9999\n[eq]\npreamp = 40.0\nbands = [-50,0,0,0,0,0,0,0,0,nan]\n[replaygain]\nmode = \"album\"\npreamp_db = 40.0\nuntagged_db = -99.0\n",
        )
        .unwrap();
        let (c, err) = Config::load_from(&path);
        assert_eq!(
            err.as_deref(),
            Some(
                "config.toml: out-of-range value(s) pulled into range: volume, balance, animation_fps, sleep_minutes, eq.preamp, eq.bands, replaygain.preamp_db, replaygain.untagged_db"
            )
        );
        assert_eq!(c.volume, 1.0);
        assert_eq!(c.balance, -1.0);
        assert_eq!(c.animation_fps, 60);
        assert_eq!(c.sleep_minutes, 480);
        assert_eq!(c.eq.preamp, 12.0);
        assert_eq!(c.eq.bands[0], -12.0);
        assert_eq!(c.eq.bands[9], 0.0);
        assert_eq!(c.replaygain.mode, ReplayGainMode::Album);
        assert_eq!(c.replaygain.preamp_db, 15.0);
        assert_eq!(c.replaygain.untagged_db, -15.0);
    }

    #[test]
    fn ui_scale_is_clamped_or_dropped_alone() {
        for (text, want) in [("5.0", 2.0), ("0.1", 0.75), ("nan", 1.0)] {
            let dir = test_dir("config-ui-scale");
            let path = dir.join("config.toml");
            std::fs::write(&path, format!("ui_scale = {text}\n")).unwrap();
            let (c, msg) = Config::load_from(&path);
            assert_eq!(c.ui_scale, want, "{text}");
            assert_eq!(
                msg.as_deref(),
                Some("config.toml: out-of-range value(s) pulled into range: ui_scale"),
                "{text}"
            );
        }

        let dir = test_dir("config-ui-scale-type");
        let path = dir.join("config.toml");
        std::fs::write(&path, "ui_scale = \"big\"\nvolume = 0.5\n").unwrap();
        let (c, msg) = Config::load_from(&path);
        assert_eq!((c.ui_scale, c.volume), (1.0, 0.5));
        let msg = msg.unwrap();
        assert!(msg.contains("invalid value for ui_scale"), "{msg}");
    }

    #[test]
    fn playlist_text_size_is_clamped_or_dropped_alone() {
        for (text, want) in [("5.0", 9.0), ("99.0", 24.0), ("nan", 12.0)] {
            let dir = test_dir("config-playlist-text");
            let path = dir.join("config.toml");
            std::fs::write(&path, format!("playlist_text_size = {text}\n")).unwrap();
            let (c, msg) = Config::load_from(&path);
            assert_eq!(c.playlist_text_size, want, "{text}");
            assert_eq!(
                msg.as_deref(),
                Some("config.toml: out-of-range value(s) pulled into range: playlist_text_size"),
                "{text}"
            );
            std::fs::remove_dir_all(&dir).unwrap();
        }
        let dir = test_dir("config-playlist-text");
        let path = dir.join("config.toml");
        std::fs::write(&path, "playlist_text_size = \"big\"\nvolume = 0.5\n").unwrap();
        let (c, msg) = Config::load_from(&path);
        assert_eq!((c.playlist_text_size, c.volume), (12.0, 0.5));
        let msg = msg.unwrap();
        assert!(
            msg.contains("invalid value for playlist_text_size"),
            "{msg}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn speed_snaps_on_load() {
        let cases: [(&str, f32); 6] = [
            ("speed = 3.0\n", 2.0),
            ("speed = 1.37\n", 1.35),
            ("speed = 0.37\n", 0.5),
            ("speed = nan\n", 1.0),
            ("speed = -inf\n", 1.0),
            ("", 1.0),
        ];
        for (text, want) in cases {
            let mut c: Config = toml::from_str(text).unwrap();
            let changed = c.clamp();
            assert_eq!(c.speed, want, "{text:?} loads {want}");
            let want_changed: &[&str] = if text.is_empty() { &[] } else { &["speed"] };
            assert_eq!(changed, want_changed, "{text:?} clamp notice");
        }

        let dir = test_dir("config-speed-clamp");
        let path = dir.join("config.toml");
        std::fs::write(&path, "speed = 3.0\n").unwrap();
        let (c, err) = Config::load_from(&path);
        assert_eq!(c.speed, 2.0);
        assert!(
            err.as_deref()
                .is_some_and(|e| e.ends_with("pulled into range: speed")),
            "{err:?}"
        );
    }

    #[test]
    fn grid_speeds_load_silently() {
        for k in 10..=40 {
            let text = format!("speed = {}\n", f64::from(k) / 20.0);
            let mut c: Config = toml::from_str(&text).unwrap();
            assert!(c.clamp().is_empty(), "{text:?} reported a change");
            assert_eq!(c.speed, k as f32 / 20.0, "{text:?}");
        }
    }

    #[test]
    fn speed_mode_loads() {
        use crate::audio::SpeedMode;
        let dir = test_dir("config-speed-mode");
        let path = dir.join("config.toml");

        std::fs::write(&path, "speed_mode = \"tempo\"\n").unwrap();
        let (c, msg) = Config::load_from(&path);
        assert_eq!(c.speed_mode, SpeedMode::Tempo);
        assert_eq!(msg, None);

        std::fs::write(&path, "speed_mode = \"chipmunk\"\n").unwrap();
        let (c, msg) = Config::load_from(&path);
        assert_eq!(c.speed_mode, SpeedMode::Varispeed);
        assert!(
            msg.as_deref().is_some_and(|m| m.contains("speed_mode")),
            "{msg:?}"
        );

        let c: Config = toml::from_str("volume = 0.5\n").unwrap();
        assert_eq!(c.speed_mode, SpeedMode::Varispeed);
    }

    #[test]
    fn fallback_dir_is_absolute() {
        assert!(fallback_dir().is_absolute());
        assert_eq!(
            fallback_in("rel/tmp".into()),
            PathBuf::from("/tmp/khz-player")
        );
        assert_eq!(
            fallback_in("/var/t".into()),
            PathBuf::from("/var/t/khz-player")
        );
    }

    #[test]
    fn sleep_minutes_zero_clamps_to_one() {
        let mut c: Config = toml::from_str("sleep_minutes = 0\n").unwrap();
        assert_eq!(c.clamp(), ["sleep_minutes"]);
        assert_eq!(c.sleep_minutes, 1);
        assert!(Config::default().clamp().is_empty());
    }

    #[test]
    fn bad_window_widths_load_as_none() {
        let dir = test_dir("config-window-w");
        let path = dir.join("config.toml");
        std::fs::write(&path, "[window]\nw = -5.0\nlibrary_w = nan\n").unwrap();
        let (c, err) = Config::load_from(&path);
        assert!(err.is_none());
        assert_eq!(c.window.w, None);
        assert_eq!(c.window.library_w, None);
    }

    #[test]
    fn download_and_video_default_when_missing() {
        let c: Config = toml::from_str("volume = 0.5\n").unwrap();
        assert_eq!(c.download, DownloadConfig::default());
        assert_eq!(c.download.max_height, 1080);
        assert!(!c.download.keep_video);
        assert!(!c.download.playlist);
        assert_eq!(c.download.folder, None);
        assert!(c.video.enabled);
    }

    #[test]
    fn download_and_video_roundtrip() {
        let mut c = Config::default();
        c.download.folder = Some("/m/dl".into());
        c.download.keep_video = true;
        c.download.max_height = 720;
        c.download.playlist = true;
        c.video.enabled = false;
        let s = toml::to_string_pretty(&c).unwrap();
        assert!(s.contains("[download]") && s.contains("[video]"));
        let back: Config = toml::from_str(&s).unwrap();
        assert_eq!(back.download, c.download);
        assert_eq!(back.video, c.video);
    }

    #[test]
    fn download_max_height_clamped_on_load() {
        let dir = test_dir("config-dl-height");
        let path = dir.join("config.toml");
        for (written, want) in [(0, 144), (99999, 4320), (480, 480)] {
            std::fs::write(&path, format!("[download]\nmax_height = {written}\n")).unwrap();
            let (c, err) = Config::load_from(&path);
            assert_eq!(err.is_some(), written != 480);
            if written != 480 {
                assert!(err.unwrap().contains("download.max_height"), "{written}");
            }
            assert_eq!(c.download.max_height, want);
        }
    }

    #[test]
    fn download_empty_folder_loads_as_none() {
        let dir = test_dir("config-dl-folder");
        let path = dir.join("config.toml");
        for (written, want) in [
            ("", None),
            ("  ", None),
            ("/m/dl", Some(PathBuf::from("/m/dl"))),
        ] {
            std::fs::write(&path, format!("[download]\nfolder = \"{written}\"\n")).unwrap();
            let (c, err) = Config::load_from(&path);
            assert!(err.is_none());
            assert_eq!(c.download.folder, want);
        }
    }

    #[test]
    fn empty_library_roots_are_dropped_on_load() {
        let dir = test_dir("config-empty-roots");
        let path = dir.join("config.toml");
        for (written, bad, want) in [
            (r#"["", "/music"]"#, "", vec![PathBuf::from("/music")]),
            (r#"["", "  "]"#, "", Vec::new()),
            (
                r#"["", "/music"]"#,
                "volume = \"loud\"\n",
                vec![PathBuf::from("/music")],
            ),
        ] {
            std::fs::write(&path, format!("library_roots = {written}\n{bad}")).unwrap();
            let (c, err) = Config::load_from(&path);
            assert_eq!(c.library_roots, want, "{written} {bad}");
            if bad.is_empty() {
                assert_eq!(err, None, "{written}");
            } else {
                let err = err.unwrap();
                assert!(err.contains("invalid value for volume"), "{err}");
                assert!(!err.contains("library_roots"), "{err}");
            }
        }
    }

    #[test]
    fn bad_download_key_keeps_the_rest() {
        let dir = test_dir("config-dl-bad");
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "[download]\nmax_height = \"big\"\nkeep_video = true\n[video]\nenabled = false\n",
        )
        .unwrap();
        let (c, err) = Config::load_from(&path);
        assert!(err.is_some_and(|e| e.contains("download.max_height")));
        assert!(c.download.keep_video);
        assert_eq!(c.download.max_height, 1080);
        assert!(!c.video.enabled);
    }
}
