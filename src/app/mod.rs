use std::collections::{HashMap, HashSet};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::Receiver;
use rusqlite::Connection;

use crate::audio::sink_watch::{Follow, SinkWatch};
use crate::audio::spectrum::Spectrum;
use crate::audio::{AudioHandle, Event, PlayerState, TrackInfo};
use crate::config::{Config, Visualization};
use crate::dialog::{self, Purpose};
use crate::eq_presets::{self, Preset};
use crate::job::{Job, Poll};
use crate::library::adder::{self, AddEvent};
use crate::library::scanner::{self, ScanEvent, ScanRequest};
use crate::library::{Meta, PlayStat, Track, db, tags};
use crate::library_watch::{self, LibraryWatcher, Limit, WatchEvent};
use crate::loudness::LoudnessEvent;
use crate::mpris::{self, Caps, Mpris, MprisAction, MprisUpdate};
use crate::paths::{current_folder, resolve};
use crate::playlist::{Playlist, Removed};
use crate::shortcuts::{self, Action};
use crate::theme::Theme;
use crate::theme_watch::{self, ThemeWatcher};
use crate::ui;
use crate::ui::settings::Section;
use crate::video::{Closer, MpvPort, VideoEvent};
use crate::{fonts, m3u};

mod downloads;
mod eq;
mod events;
mod opening;
mod persist;
mod playback;
mod player;
mod playlists;
mod stats;
mod tag_edit;
mod transport;
mod ui_state;

pub(crate) use crate::paths::expand_roots;
#[cfg(test)]
pub(crate) use crate::paths::expand_tilde;
pub use downloads::{DownloadRow, DownloadState};
pub(crate) use persist::TOO_SMALL;
use persist::should_save;
use playlists::{AddJob, AddRequest, AddTarget, DeadCheck, Removal};
pub use tag_edit::{TagReport, TagRunId};
// Nothing names `Modals` through `app` yet; yman 208 puts it next to `UiState` for the UI.
#[expect(unused_imports)]
pub use ui_state::Modals;
pub use ui_state::Severity;
pub use ui_state::UiState;
pub use ui_state::{Act, ScrollMode, TreeKey, tree_key};

pub const DOUBLE_ZOOM: f32 = 2.0;
/// Longest wait after a start, a zoom change or a resize request for the window to reach its
/// target size.
const ZOOM_SETTLE: Duration = Duration::from_secs(2);
const TOAST_TIME: Duration = Duration::from_secs(5);
/// A press on the seek bar of a file that names no length.
pub(crate) const NO_BAR_SEEK: &str = "This file does not tell its length, so the bar cannot seek. Use the left and right arrow keys.";

/// Text prompt shown as a modal (no native file dialogs).
#[derive(Debug, Clone, PartialEq)]
pub enum PromptKind {
    AddPath,
    ImportM3u,
    ExportM3u,
    NewPlaylist,
    RenamePlaylist(usize),
    SavePreset,
    Download,
}

#[derive(Debug, Clone)]
pub struct Prompt {
    pub kind: PromptKind,
    pub text: String,
    pub focus: bool,
}

/// A destructive playlist action waiting for the user's yes (D5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirm {
    DeletePlaylist(usize),
    ClearPlaylist(usize),
}

/// State of the open "Jump to file" dialog (J).
#[derive(Debug, Default)]
pub struct JumpState {
    pub query: String,
    pub cursor: usize,
    pub focus: bool,
    /// Rows of the active playlist matching `query`, valid for `hits_key`.
    pub hits: Vec<usize>,
    /// How many rows match `query` in all, those not in `hits` too; valid for `hits_key`.
    pub total: usize,
    /// (active playlist, its length, query) `hits` were computed for; `None` forces a recompute.
    pub hits_key: Option<(usize, usize, String)>,
}

impl JumpState {
    pub fn invalidate(&mut self) {
        self.hits_key = None;
    }
}

/// Longest wait at quit for the tag write of the file in work.
const TAG_QUIT_WAIT: Duration = Duration::from_secs(5);

/// The loudness measurement that runs.
pub(crate) struct Measuring {
    job: Job<LoudnessEvent>,
    /// Files finished, out of those the run measures.
    pub(crate) progress: (usize, usize),
    /// Cancel was asked and the job has not ended yet.
    pub(crate) cancelling: bool,
}

impl Measuring {
    fn new(job: Job<LoudnessEvent>) -> Self {
        Self {
            job,
            progress: (0, 0),
            cancelling: false,
        }
    }

    /// One with no thread; the test sends its events.
    #[cfg(test)]
    pub(crate) fn fake() -> (crossbeam_channel::Sender<LoudnessEvent>, Self) {
        let (tx, job) = crate::job::fake();
        (tx, Self::new(job))
    }
}

pub struct App {
    ctx: egui::Context,
    pub cfg: Config,
    /// Last and first unsaved change to the config or a playlist.
    cfg_changed: Option<Instant>,
    cfg_first_change: Option<Instant>,
    /// A playlist save failed and the user was told; reset by a good save.
    save_failed: bool,
    /// Same for the config file.
    cfg_save_failed: bool,
    pub theme: Theme,
    theme_watch: Option<ThemeWatcher>,
    pub nerd_font: bool,

    audio: AudioHandle,
    /// mpv window player, created on the first video track.
    video: Option<Box<dyn MpvPort>>,
    /// Creates `video`; tests give a fake.
    open_video: OpenVideo,
    /// Closes the players of `open_video` and counts the stuck ones.
    closer: Closer,
    /// Which backend owns the current track.
    backend: transport::Backend,
    video_cur: Option<transport::VideoCur>,
    /// Load tokens issued to the engine, to drop its stale events.
    tokens: transport::LoadTokens,
    /// Why video playback is unavailable; set once per session.
    video_error: Option<String>,
    /// Whether a file has video, probed once per session.
    video_probe: HashMap<PathBuf, bool>,
    /// Running video probes, one per path, superseded ones included; with `hung` at most
    /// `transport::MAX_PROBES`.
    probes: Vec<(PathBuf, Instant, Job<transport::Probed>)>,
    /// Probes that passed the deadline: their paths play as audio until the blocked thread
    /// answers.
    hung: Vec<(PathBuf, Job<transport::Probed>)>,
    /// `transport::PROBE_DEADLINE`; tests shorten it.
    probe_deadline: Duration,
    /// Set: probes run no thread and are recorded here with the sender of their answer.
    #[cfg(test)]
    fake_probes: Option<Vec<(PathBuf, crossbeam_channel::Sender<transport::Probed>)>>,
    /// The load, resume or reenable waiting for its probe; a newer load or a stop replaces it.
    deferred: Option<transport::Deferred>,
    /// The gapless successor waiting for its probe.
    prefetch_wait: Option<PathBuf>,
    /// The file being opened, until it starts, fails or is given up.
    opening: Option<opening::Opening>,
    /// The start position restored at startup, until a track loads; `save_now` stores it
    /// while its row is the current one.
    unrestored: Option<(PathBuf, u64)>,
    /// Polls the pulse default sink while "System default" is selected.
    sink_watch: SinkWatch,
    /// The follow decision: the last default sink name a reopen acted on.
    sink_follow: Follow,
    /// The dead audio engine was reported; never reported twice.
    engine_stop_reported: bool,
    pub spectrum: Spectrum,
    pub state: PlayerState,
    /// Decoder info of the loaded track.
    pub now: Option<TrackInfo>,
    /// Stop when the current track ends; cleared when it fires.
    stop_after: bool,
    sleep: playback::Sleep,
    /// Sleep-fade gain of the engine and mpv; written only by `set_sleep_gain`.
    sleep_gain: f32,
    /// Tag info of the loaded track (for the marquee).
    pub now_track: Option<Track>,
    track_counter: u64,
    /// Cover of the current track (C7); None until its lookup answers.
    pub cover: Option<PathBuf>,
    cover_tx: crossbeam_channel::Sender<events::CoverAnswer>,
    cover_rx: Receiver<events::CoverAnswer>,
    /// Requests to the one cover-lookup thread; `None` when it could not be started.
    cover_req: Option<crossbeam_channel::Sender<events::CoverRequest>>,
    cover_gens: events::CoverGens,

    db: Option<Connection>,
    /// False when the DB opened but the playlists failed to load: no playlist
    /// or session-key saves for the whole session.
    playlists_writable: bool,
    pub playlists: Vec<Playlist>,
    /// Playlist shown in the playlist panel.
    pub active: usize,
    /// Playlist the playing track belongs to.
    pub playing_list: usize,
    /// Files that failed to load this session (shown muted in the playlist).
    pub failed: HashSet<PathBuf>,
    /// Tracks skipped in a row because they failed to load.
    load_failures: usize,

    pub library: Vec<Track>,
    pub library_gen: u64,
    /// Plays by path, as the database holds them; kept for the run without one.
    pub play_stats: HashMap<PathBuf, PlayStat>,
    /// Grows with each counted play.
    pub play_stats_gen: u64,
    listening: stats::Listening,
    scan: Option<Job<ScanEvent>>,
    pub(crate) loudness: Option<Measuring>,
    /// The library database the jobs open; tests point it at their own file.
    pub(crate) db_path: PathBuf,
    /// The one scan that waits for the running one.
    scan_queued: Option<playlists::ScanAsk>,
    /// The running scan shows nothing unless it fails.
    scan_quiet: bool,
    /// Roots of the running scan.
    scan_roots: Vec<PathBuf>,
    /// What the running scan reads: the roots, or the paths of a scan of paths.
    scan_scope: Vec<PathBuf>,
    /// Watches the library folders; `None` while the switch is off.
    library_watch: Option<LibraryWatcher>,
    /// `cfg.library_roots` as last given to the watcher.
    watch_roots: Vec<PathBuf>,
    /// A quiet full scan waits for the watcher; it starts at the latest at this time.
    start_scan: Option<Instant>,
    /// The one notice about folders that cannot be watched was shown.
    watch_limit_told: bool,
    /// Scans started, for tests.
    #[cfg(test)]
    pub(crate) scans_started: usize,
    /// Those of them that were full ones, for tests.
    #[cfg(test)]
    full_scans: usize,
    pub scan_progress: Option<(usize, usize)>,
    /// An EQ slider is still held from before the track changed: its drag must not erase the new preset.
    eq_hold: bool,

    dialog: Option<Receiver<dialog::Picked>>,
    add_queue: std::collections::VecDeque<AddRequest>,
    add_job: Option<AddJob>,
    dead_checks: Vec<DeadCheck>,
    /// Removed rows and deleted lists that Ctrl+Z brings back, oldest first; in memory only.
    removals: std::collections::VecDeque<Removal>,
    dl: downloads::Downloads,
    tags: tag_edit::TagRuns,

    mpris: Mpris,
    /// Set by the `signals` thread; `handle_quit` closes the window once when it sees it.
    quit_asked: Arc<AtomicBool>,
    last_mpris_pos: Instant,
    mpris_caps: Option<Caps>,
    /// The program that opens a link or a folder; tests give their own.
    pub(crate) link_opener: PathBuf,
    /// Failures of the opener, sent by its threads.
    opener_tx: crossbeam_channel::Sender<String>,
    opener_rx: Receiver<String>,

    pub builtin_presets: Vec<Preset>,
    pub user_presets: Vec<Preset>,

    pub ui: UiState,
    last_frame: Instant,
    zoom_pending: bool,
    zoom_settle: Option<Instant>,
    /// Until then every size the window takes counts as the compositor's, even after the requested
    /// one was reached. `None` once it is over.
    start_hold: Option<Instant>,
    /// The wait began with a start or a zoom change: the library is pinned while it lasts.
    settle_pins: bool,
    /// The zoom changed since the start; cleared when the window has settled after it.
    zoom_changed: bool,
    /// Content size when settling last ended, per axis; `None` once the user changed that axis.
    held: [Option<f32>; 2],
    /// Width to ask for instead of the saved one, in points: that of a window narrower than
    /// `MAIN_W` at the last panel switch. Never saved; a zoom change or a settling width of
    /// `MAIN_W` or more drops it.
    narrow_w: Option<f32>,
    /// Monitor size in points at zoom 1.0.
    monitor: Option<egui::Vec2>,
    /// Zoom factor of the previous `sync_zoom`.
    last_zoom: f32,
    /// Calls of `after_playlist_edit`.
    #[cfg(test)]
    pub(crate) playlist_edits: usize,
}

pub fn window_size(cfg: &Config) -> egui::Vec2 {
    let main_w = cfg.window.w.map_or(ui::MAIN_W, |w| w.max(ui::MAIN_W));
    let w = main_w
        + if cfg.show_library {
            // As narrow as it was shown in the saved window, so that window comes back.
            let chosen = ui::library_w(cfg);
            cfg.window
                .library_shown
                .map_or(chosen, |s| s.max(ui::LIBRARY_MIN_W).min(chosen))
        } else {
            0.0
        };
    let mut h = ui::MAIN_H;
    if cfg.show_eq {
        h += ui::EQ_H;
    }
    if cfg.show_playlist {
        h += cfg.window.h.map_or(ui::PLAYLIST_H, |saved| {
            (saved - ui::MAIN_H - if cfg.show_eq { ui::EQ_H } else { 0.0 })
                .max(ui::playlist_panel::min_height(cfg.playlist_text_size))
        });
    }
    egui::vec2(w, h)
}

/// The zoom factor: the interface scale, doubled by double size.
pub fn zoom(cfg: &Config) -> f32 {
    cfg.ui_scale * if cfg.double_size { DOUBLE_ZOOM } else { 1.0 }
}

/// Content size, in points, at which the shown main panel, equalizer, playlist and library all
/// fit.
pub fn needed_size(cfg: &Config) -> egui::Vec2 {
    let mut size = egui::vec2(ui::MAIN_W, ui::MAIN_H);
    if cfg.show_library {
        size.x += ui::LIBRARY_MIN_W;
    }
    if cfg.show_eq {
        size.y += ui::EQ_H;
    }
    if cfg.show_playlist {
        size.y += ui::playlist_panel::min_height(cfg.playlist_text_size);
    }
    size
}

/// Creation size and minimum size of the window: the 1x sizes times the zoom, because eframe
/// creates the window before `App::new` sets the zoom.
pub fn initial_viewport(cfg: &Config) -> (egui::Vec2, egui::Vec2) {
    let z = zoom(cfg);
    (window_size(cfg) * z, egui::vec2(ui::MAIN_W, ui::MAIN_H) * z)
}

/// Zoom set-up of a fresh context: keyboard zoom off, the configured zoom.
pub(crate) fn init_zoom(ctx: &egui::Context, cfg: &Config) {
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
    ctx.set_zoom_factor(zoom(cfg));
}

type OpenVideo = Box<dyn Fn(egui::Context) -> anyhow::Result<Box<dyn MpvPort>>>;

/// The `OpenVideo` of this build; every player it opens is closed through `closer`.
fn video_opener(closer: Closer) -> OpenVideo {
    Box::new(move |ctx| crate::video::open(ctx, closer.clone()))
}

/// Everything `App::build` needs to assemble an `App`; `App::new` and `App::for_test`
/// provide the parts, the latter inert.
struct Parts {
    ctx: egui::Context,
    cfg: Config,
    theme: Theme,
    theme_watch: Option<ThemeWatcher>,
    nerd_font: bool,
    audio: AudioHandle,
    db: Option<Connection>,
    session: Session,
    mpris: Mpris,
    user_presets: Vec<Preset>,
    cover_tx: crossbeam_channel::Sender<events::CoverAnswer>,
    cover_rx: Receiver<events::CoverAnswer>,
    cover_req: Option<crossbeam_channel::Sender<events::CoverRequest>>,
    sink_watch: SinkWatch,
    open_video: OpenVideo,
    closer: Closer,
    link_opener: PathBuf,
}

/// The ports a test owns instead of a device: sent commands, MPRIS updates, engine clock.
#[cfg(test)]
pub(crate) struct TestPorts {
    pub commands: crossbeam_channel::Receiver<crate::audio::Command>,
    pub mpris: async_channel::Receiver<MprisUpdate>,
    pub shared: std::sync::Arc<crate::audio::Shared>,
    pub video: crate::video::FakeMpv,
}

#[cfg(test)]
impl App {
    /// Feeds the app engine events as the engine thread would.
    pub(crate) fn feed_engine(&mut self, events: impl IntoIterator<Item = Event>) {
        let (tx, rx) = crossbeam_channel::unbounded();
        self.audio.events = rx;
        for ev in events {
            tx.send(ev).unwrap();
        }
        self.handle_audio_events();
    }
}

impl App {
    fn build(p: Parts) -> Self {
        let Parts {
            ctx,
            cfg,
            theme,
            theme_watch,
            nerd_font,
            audio,
            db,
            session,
            mpris,
            user_presets,
            cover_tx,
            cover_rx,
            cover_req,
            sink_watch,
            open_video,
            closer,
            link_opener,
        } = p;
        let Session {
            library,
            mut playlists,
            playlists_writable,
            ..
        } = session;
        let (active, current) = persist::restore_point(
            &playlists,
            cfg.last_playlist.as_deref(),
            cfg.last_track_index,
        );
        playlists[active].current = current;
        let spectrum = Spectrum::new(audio.out_rate());
        let play_stats = match db.as_ref().map(db::load_play_stats) {
            Some(Ok(stats)) => stats,
            Some(Err(e)) => {
                tracing::warn!("play statistics: {e}");
                HashMap::new()
            }
            None => HashMap::new(),
        };
        let (opener_tx, opener_rx) = crossbeam_channel::unbounded();
        Self {
            ctx,
            builtin_presets: eq_presets::builtin(),
            user_presets,
            cfg,
            cfg_changed: None,
            cfg_first_change: None,
            save_failed: false,
            cfg_save_failed: false,
            theme,
            theme_watch,
            nerd_font,
            audio,
            video: None,
            open_video,
            closer,
            backend: transport::Backend::Engine,
            video_cur: None,
            tokens: transport::LoadTokens::new(),
            video_error: None,
            video_probe: HashMap::new(),
            probes: Vec::new(),
            hung: Vec::new(),
            probe_deadline: transport::PROBE_DEADLINE,
            #[cfg(test)]
            fake_probes: None,
            deferred: None,
            prefetch_wait: None,
            opening: None,
            unrestored: None,
            sink_watch,
            sink_follow: Follow::default(),
            engine_stop_reported: false,
            spectrum,
            state: PlayerState::Stopped,
            now: None,
            stop_after: false,
            sleep: playback::Sleep::Off,
            sleep_gain: 1.0,
            now_track: None,
            track_counter: 0,
            cover: None,
            cover_tx,
            cover_rx,
            cover_req,
            cover_gens: events::CoverGens::default(),
            db,
            playlists_writable,
            playlists,
            active,
            playing_list: active,
            failed: HashSet::new(),
            load_failures: 0,
            library,
            library_gen: 0,
            play_stats,
            play_stats_gen: 0,
            listening: Default::default(),
            scan: None,
            loudness: None,
            db_path: db::default_path(),
            scan_queued: None,
            scan_quiet: false,
            scan_roots: Vec::new(),
            scan_scope: Vec::new(),
            library_watch: None,
            watch_roots: Vec::new(),
            start_scan: None,
            watch_limit_told: false,
            #[cfg(test)]
            scans_started: 0,
            #[cfg(test)]
            full_scans: 0,
            dialog: None,
            scan_progress: None,
            eq_hold: false,
            add_queue: Default::default(),
            add_job: None,
            dead_checks: Vec::new(),
            removals: Default::default(),
            dl: Default::default(),
            tags: Default::default(),
            mpris,
            quit_asked: Arc::new(AtomicBool::new(false)),
            last_mpris_pos: Instant::now(),
            mpris_caps: None,
            link_opener,
            opener_tx,
            opener_rx,
            ui: UiState::default(),
            last_frame: Instant::now(),
            zoom_pending: false,
            // A start settles too: the size the window opens with is not the user's choice.
            zoom_settle: Some(Instant::now() + ZOOM_SETTLE),
            start_hold: Some(Instant::now() + ZOOM_SETTLE),
            settle_pins: true,
            zoom_changed: false,
            held: [None; 2],
            narrow_w: None,
            monitor: None,
            last_zoom: 0.0,
            #[cfg(test)]
            playlist_edits: 0,
        }
    }

    /// Waits for the running scan's thread. False without a scan or when it does not end.
    #[cfg(test)]
    pub(crate) fn wait_for_scan(&mut self) -> bool {
        let wait = Duration::from_secs(10);
        self.scan.as_mut().is_some_and(|s| s.wait_finished(wait))
    }

    /// Whether there is a watcher, and a scan that waits for it.
    #[cfg(test)]
    pub(crate) fn watching(&self) -> (bool, bool) {
        (self.library_watch.is_some(), self.start_scan.is_some())
    }

    #[cfg(test)]
    pub(crate) fn for_test(cfg: Config, db: Option<Connection>) -> (App, TestPorts) {
        let ctx = egui::Context::default();
        let (audio, commands, shared) = AudioHandle::for_test(ctx.clone());
        let session = load_session(db.as_ref());
        let (up_tx, up_rx) = async_channel::unbounded();
        let (act_tx, act_rx) = crossbeam_channel::unbounded();
        drop(act_tx);
        let (cover_tx, cover_rx) = crossbeam_channel::unbounded();
        let video = crate::video::FakeMpv::default();
        let fake = video.clone();
        let app = Self::build(Parts {
            ctx,
            cfg,
            theme: Theme::winamp(),
            theme_watch: None,
            nerd_font: false,
            audio,
            db,
            session,
            mpris: Mpris {
                updates: up_tx,
                actions: act_rx,
            },
            user_presets: Vec::new(),
            cover_tx,
            cover_rx,
            cover_req: None,
            sink_watch: SinkWatch::inert(),
            open_video: Box::new(move |_| Ok(Box::new(fake.port()) as Box<dyn MpvPort>)),
            closer: Closer::default(),
            link_opener: "/nonexistent/khz-opener".into(),
        });
        let ports = TestPorts {
            commands,
            mpris: up_rx,
            shared,
            video,
        };
        (app, ports)
    }

    pub fn new(
        cc: &eframe::CreationContext<'_>,
        cfg: Config,
        args: Vec<PathBuf>,
        cfg_error: Option<String>,
    ) -> Self {
        let ctx = cc.egui_ctx.clone();
        init_zoom(&ctx, &cfg);
        let nerd_font = fonts::install(&ctx, cfg.font_path.as_deref());
        let theme = if cfg.follow_omarchy_theme {
            Theme::load()
        } else {
            Theme::winamp()
        };
        theme.apply(&ctx);
        let theme_watch = theme_watch::start(ctx.clone());

        let audio = AudioHandle::start(
            cfg.volume,
            cfg.balance,
            cfg.output_device.as_deref(),
            ctx.clone(),
        );
        audio.set_speed_mode(cfg.speed_mode);
        audio.set_speed(cfg.speed);

        let mut db_error = None;
        let db = match db::open(&db::default_path()) {
            Ok(c) => Some(c),
            Err(e) => {
                tracing::error!("database: {e}");
                db_error = Some(e.to_string());
                None
            }
        };
        let mut session = load_session(db.as_ref());
        let errors = std::mem::take(&mut session.errors);

        let mpris = mpris::start(ctx.clone());
        let (user_presets, presets_error) = eq_presets::load_user();

        let (cover_tx, cover_rx) = crossbeam_channel::unbounded();
        let cover_req = events::start_cover_worker(cover_tx.clone(), ctx.clone());
        let sink_watch = SinkWatch::spawn(ctx.clone());
        let closer = Closer::default();
        let open_video = video_opener(closer.clone());
        let mut app = Self::build(Parts {
            ctx,
            cfg,
            theme,
            theme_watch,
            nerd_font,
            audio,
            db,
            session,
            mpris,
            user_presets,
            cover_tx,
            cover_rx,
            cover_req,
            sink_watch,
            open_video,
            closer,
            link_opener: "xdg-open".into(),
        });
        app.push_eq();
        app.publish_replay_gain();
        app.publish_mpris_state();
        // The bad file was set aside; write the loaded values back soon so a
        // crash before exit does not leave only the `.broken` copy.
        if cfg_error.is_some() {
            app.mark_cfg();
        }
        if let Some(e) = db_error {
            app.toast(format!(
                "Library database unavailable, playlists and session are not saved: {e}"
            ));
        }
        for e in errors {
            app.toast(e);
        }
        for e in cfg_error.into_iter().chain(presets_error) {
            app.toast(e);
        }
        if !args.is_empty() {
            app.add_paths(args, true);
        } else {
            app.restore_last_track();
        }
        // Entries outside the library have no cached tags; read them off the UI thread,
        // after the command-line request so its first file plays first.
        let mut untagged: Vec<PathBuf> = Vec::new();
        let mut seen: std::collections::HashSet<&Path> = std::collections::HashSet::new();
        for t in app.playlists.iter().flat_map(|p| p.tracks.iter()) {
            if matches!(t.meta, Meta::Unread | Meta::Missing) && seen.insert(t.path.as_path()) {
                untagged.push(t.path.clone());
            }
        }
        if !untagged.is_empty() {
            app.add_queue.push_back(AddRequest {
                paths: untagged,
                target: AddTarget::Fill,
                play: false,
            });
            app.start_next_add();
        }
        app.start_library();
        app
    }

    /// Restores the last track without starting playback; paused at the old position if
    /// khz-player quit mid-track.
    fn restore_last_track(&mut self) {
        let Some(t) = self.playlists[self.active].current_track() else {
            return;
        };
        let path = t.path.clone();
        let gain = t.gain();
        match self.cfg.last_position_ms {
            Some(ms) => {
                self.unrestored = Some((path.clone(), ms));
                self.t_resume(path, Duration::from_millis(ms), gain);
            }
            None => self.t_load(path, false, gain),
        }
    }

    /// Whether there is a library to measure and a database to keep the result in.
    pub(crate) fn can_measure(&self) -> bool {
        self.db.is_some() && !self.library.is_empty()
    }

    /// Measures the loudness of the library on a job; no effect while one runs.
    pub fn start_loudness(&mut self) {
        if self.loudness.is_some() || !self.can_measure() {
            return;
        }
        let tracks = self.library.clone();
        let job = crate::loudness::start(tracks, self.db_path.clone(), self.ctx.clone());
        self.loudness = Some(Measuring::new(job));
    }

    /// Ends the running measurement; what it has stored stays.
    pub fn cancel_loudness(&mut self) {
        if let Some(run) = &mut self.loudness {
            run.job.cancel();
            run.cancelling = true;
        }
    }

    /// A failure: shown and logged at warn.
    pub fn toast(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        tracing::warn!("{msg}");
        self.ui
            .toasts
            .push((msg, Instant::now(), Severity::Failure));
    }

    /// A failed download: `raw` is logged at warn, the message names its cause in plain words
    /// and offers Downloads at row `id`.
    pub(super) fn download_failed(&mut self, id: u64, raw: &str) {
        tracing::warn!("Download failed: {raw}");
        let msg = format!("Download failed: {}", crate::download::plain_cause(raw));
        self.ui
            .toasts
            .push((msg, Instant::now(), Severity::DownloadFailed(id)));
    }

    /// A non-failure message: shown like a toast, logged at info.
    pub fn notice(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        tracing::info!("{msg}");
        self.ui.toasts.push((msg, Instant::now(), Severity::Notice));
    }

    /// `toast` or `notice` by `severity`, unless `msg` already stands: then it is shown anew.
    pub fn say_once(&mut self, msg: &str, severity: Severity) {
        if let Some(said) = self.ui.toasts.iter_mut().find(|t| t.0 == msg) {
            said.1 = Instant::now();
        } else if severity == Severity::Notice {
            self.notice(msg);
        } else {
            self.toast(msg);
        }
    }

    /// The settings MPRIS clients read, published once at start-up.
    fn publish_mpris_state(&self) {
        self.mpris.send(MprisUpdate::Volume(self.cfg.volume as f64));
        self.mpris
            .send(MprisUpdate::Rate(mpris::rate_of(self.cfg.speed)));
        self.mpris.send(MprisUpdate::Shuffle(self.cfg.shuffle));
        self.mpris.send(MprisUpdate::Repeat(self.cfg.repeat));
    }

    pub fn mark_cfg(&mut self) {
        let now = Instant::now();
        self.cfg_first_change.get_or_insert(now);
        self.cfg_changed = Some(now);
    }

    pub fn set_follow_theme(&mut self, on: bool) {
        self.cfg.follow_omarchy_theme = on;
        let theme = if on { Theme::load() } else { Theme::winamp() };
        theme.apply(&self.ctx);
        self.theme = theme;
        if on && self.theme_watch.is_none() {
            self.theme_watch = theme_watch::start(self.ctx.clone());
        }
        self.mark_cfg();
    }

    /// Opens the text prompt modal with the given kind and initial text.
    pub fn open_prompt(&mut self, kind: PromptKind, text: impl Into<String>) {
        if kind == PromptKind::Download {
            self.ui.prompt_keep_video = self.cfg.download.keep_video;
        }
        self.ui.modals.prompt = Some(Prompt {
            kind,
            text: text.into(),
            focus: true,
        });
    }

    /// Runs a submitted text prompt; false (nothing done) when `text` is blank.
    pub fn submit_prompt(&mut self, kind: PromptKind, text: &str, keep_video: bool) -> bool {
        let text = text.trim();
        if text.is_empty() {
            return false;
        }
        match kind {
            PromptKind::AddPath => self.add_paths(vec![PathBuf::from(text)], false),
            PromptKind::ImportM3u => self.import_m3u_as_new(Path::new(text)),
            PromptKind::ExportM3u => self.export_m3u(Path::new(text)),
            PromptKind::NewPlaylist => {
                self.new_playlist(text.to_string());
            }
            PromptKind::RenamePlaylist(i) => self.rename_playlist(i, text.to_string()),
            PromptKind::SavePreset => self.save_user_preset(text.to_string()),
            PromptKind::Download => self.start_download(text, keep_video),
        }
        true
    }

    /// Opens the settings dialog.
    pub fn open_settings(&mut self) {
        self.ui.modals.settings_open = true;
    }

    /// Opens the settings dialog at `section`, also when it is already open.
    pub(crate) fn open_settings_at(&mut self, section: Section) {
        self.ui.modals.settings_section = Some(section);
        self.open_settings();
    }

    /// Opens the downloads dialog.
    pub fn open_jobs(&mut self) {
        if !self.ui.modals.jobs_open {
            self.ui.modals.jobs_newest = self.dl.queue.newest();
        }
        self.ui.modals.jobs_open = true;
        self.ui.modals.jobs_row = None;
    }

    /// Opens the downloads dialog at row `id`, unless that download is done, cancelled or unknown.
    pub(crate) fn open_jobs_at(&mut self, id: u64) {
        self.open_jobs();
        let wanted = self.downloads().iter().any(|r| {
            r.id == id && !matches!(r.state, DownloadState::Done | DownloadState::Cancelled)
        });
        self.ui.modals.jobs_row = wanted.then_some(id);
    }

    /// Opens the About dialog.
    pub fn open_about(&mut self) {
        self.ui.modals.about_open = true;
    }

    /// Opens `url` with the desktop's opener. Failures arrive as messages.
    pub fn open_link(&mut self, url: &str) {
        self.launch(Target::Link(url.to_string()));
    }

    /// Puts the absolute path on the clipboard and says so; false when it is not valid text.
    pub fn copy_path(&mut self, ctx: &egui::Context, path: &Path) -> bool {
        let Some(text) = path_text(path) else {
            self.toast(PATH_NOT_TEXT);
            return false;
        };
        ctx.copy_text(text);
        self.notice("Path copied");
        true
    }

    /// Opens the folder of `path` in the file manager. Failures arrive as messages.
    pub fn open_folder(&mut self, path: &Path) {
        let full = absolute(path);
        let folder = full.parent().unwrap_or(&full).to_path_buf();
        self.launch(Target::Folder(folder));
    }

    /// Runs the opener in its own thread, so neither a dead disk nor the opener holds up
    /// the window.
    fn launch(&mut self, target: Target) {
        let opener = self.link_opener.clone();
        let tx = self.opener_tx.clone();
        let ctx = self.ctx.clone();
        let what = target.what();
        let thread = std::thread::Builder::new()
            .name("opener".into())
            .spawn(move || {
                run_opener(&opener, &target, |msg| {
                    // Fails only when the app is gone.
                    let _ = tx.send(msg);
                    ctx.request_repaint();
                });
            });
        if let Err(e) = thread {
            self.toast(format!("Cannot open {what}: {e}"));
        }
    }

    pub(crate) fn handle_opener(&mut self) {
        while let Ok(msg) = self.opener_rx.try_recv() {
            self.toast(msg);
        }
    }

    /// Opens the jump-to-track dialog with an empty query.
    pub fn open_jump(&mut self) {
        self.ui.modals.jump = Some(JumpState {
            focus: true,
            ..Default::default()
        });
    }

    pub fn dispatch(&mut self, ctx: &egui::Context, a: Action) {
        match a {
            Action::SpeedDelta(_) | Action::SpeedReset | Action::SetSpeed(_) => {
                self.speed_action(a)
            }
            Action::Prev => self.prev(),
            Action::Play => self.play(),
            Action::PauseToggle => match self.state {
                PlayerState::Playing => self.t_pause(),
                PlayerState::Paused => {
                    self.sleep_user_start();
                    self.t_play();
                }
                PlayerState::Stopped => {}
            },
            Action::Stop => self.t_stop(),
            Action::Next => self.next(),
            Action::TogglePlay => {
                if self.state == PlayerState::Playing {
                    self.t_pause();
                } else {
                    self.play();
                }
            }
            Action::SeekRel(ms) => {
                self.ui.seek_key_at = Some(Instant::now());
                self.t_seek_rel(ms);
            }
            Action::VolumeDelta(d) => self.nudge_volume(d),
            Action::ToggleSpeedMode => self.toggle_speed_mode(),
            Action::About => self.open_about(),
            Action::CycleRepeat => self.set_repeat(self.cfg.repeat.cycle()),
            Action::ToggleShuffle => self.set_shuffle(!self.cfg.shuffle),
            // The library has the equalizer's place: closing it shows the equalizer.
            Action::ToggleEq if self.library_in_eq_place(ctx) => {
                self.cfg.show_library = false;
                self.cfg.show_eq = true;
                self.resize_window(ctx);
            }
            Action::ToggleEq => {
                self.cfg.show_eq = !self.cfg.show_eq;
                self.resize_window(ctx);
            }
            // The library stands where the playlist would show: closing it shows the list.
            Action::TogglePlaylist if self.library_in_place(ctx) => {
                self.cfg.show_library = false;
                self.cfg.show_playlist = true;
                self.resize_window(ctx);
            }
            Action::TogglePlaylist => {
                self.cfg.show_playlist = !self.cfg.show_playlist;
                if !self.cfg.show_playlist {
                    self.ui.playlist_focus = false;
                    // Or an effect not yet painted would start when the list is shown again.
                    self.ui.row_motion = Default::default();
                }
                self.resize_window(ctx);
            }
            Action::ToggleLibrary => {
                self.cfg.show_library = !self.cfg.show_library;
                self.resize_window(ctx);
            }
            Action::Cursor(mv, extend) => {
                let rows = self.ui.playlist_page_rows;
                let pl = &mut self.playlists[self.active];
                let from = pl.cursor;
                if let Some(c) = pl.move_cursor(mv, rows, extend) {
                    self.ui.scroll_to = Some((c, ScrollMode::Nearest));
                    // A hidden list would magnify the row only when it is shown again.
                    if from != Some(c) && self.cfg.show_playlist {
                        self.ui.cursor_moved = Some(c);
                    }
                }
            }
            Action::MoveSelected(dir) => {
                if self.playlists[self.active].nudge_selected(dir) {
                    self.after_playlist_edit();
                    let pl = &self.playlists[self.active];
                    if let Some(c) = pl.cursor.or_else(|| pl.selected.first().copied()) {
                        self.ui.scroll_to = Some((c, ScrollMode::Nearest));
                    }
                }
            }
            Action::AddFiles => self.open_dialog(Purpose::AddFiles),
            Action::Jump => self.open_jump(),
            Action::RemoveSelected => self.remove_selected(),
            Action::UndoRemove => self.undo_removal(),
            Action::ContextMenu => self.ui.key_menu.ask(),
            Action::EnqueueSelected => self.enqueue_selected(),
            Action::StopAfterCurrent => self.toggle_stop_after(),
            Action::SleepTimer => self.toggle_sleep(),
            Action::PlaySelected => {
                if let Some(i) = self.playlists[self.active].target_row() {
                    self.play_index(self.active, i);
                }
            }
            Action::ShowVideo => self.show_video(),
            Action::DownloadUrl => self.open_prompt(PromptKind::Download, ""),
            Action::FileInfo => {
                let pl = &self.playlists[self.active];
                let t = pl
                    .target_row()
                    .and_then(|i| pl.tracks.get(i).cloned())
                    .or_else(|| self.now_track.clone());
                if let Some(t) = t {
                    self.open_info(t);
                }
            }
            Action::SelectAll => self.playlists[self.active].select_all(),
            Action::Settings => self.open_settings(),
            Action::ToggleTimeDisplay => {
                self.cfg.time_remaining = !self.cfg.time_remaining;
                self.mark_cfg();
            }
            Action::ToggleDoubleSize => {
                self.cfg.double_size = !self.cfg.double_size;
                self.mark_cfg();
            }
            Action::ResetScale => self.reset_scale(),
            Action::Resume => {
                if self.state != PlayerState::Playing {
                    self.play();
                }
            }
            Action::Pause => self.t_pause(),
            Action::SeekOrNext(us) => {
                let len = self.now.as_ref().and_then(|n| n.duration);
                if mpris::seek_past_end(self.position(), us, len) {
                    self.next();
                } else {
                    self.t_seek_rel(us / 1000);
                }
            }
            Action::SeekTo(d) => self.t_seek(d),
            Action::SetVolume(v) => self.set_volume(v),
            Action::SetShuffle(on) => self.set_shuffle(on),
            Action::SetRepeat(r) => self.set_repeat(r),
            Action::FocusLibrarySearch => {
                if !self.cfg.show_library {
                    self.cfg.show_library = true;
                    self.resize_window(ctx);
                }
                self.ui.playlist_focus = false;
                self.ui.library_focus = true;
                self.ui.library_search_focus = true;
            }
            Action::NextPlaylist | Action::PrevPlaylist => {
                let to = playlists::cycled(
                    self.active,
                    self.playlists.len(),
                    matches!(a, Action::NextPlaylist),
                );
                if to != self.active {
                    self.active = to;
                    self.mark_cfg();
                }
            }
        }
    }

    /// True while the library stands in the playlist's place, at the window's size of this frame.
    pub(crate) fn library_in_place(&self, ctx: &egui::Context) -> bool {
        ui::library_in_place(&self.cfg, ctx.content_rect().size())
    }

    /// True while the library also has the equalizer's place, at the window's size of this frame.
    pub(crate) fn library_in_eq_place(&self, ctx: &egui::Context) -> bool {
        ui::library_in_eq_place(&self.cfg, ctx.content_rect().size())
    }

    /// One frame of global keys behind the modal gate.
    pub(crate) fn frame_keys(&mut self, ctx: &egui::Context) -> Vec<Action> {
        let modal = self.ui.modals.any_open();
        let shown = self.cfg.show_playlist && !self.library_in_place(ctx);
        let focus = self.ui.rows_focus(shown);
        // A menu opened by the keyboard takes the keys, as a dialog does.
        let menu = !modal && self.ui.key_menu.keys(ctx);
        shortcuts::frame_actions(ctx, modal || menu, &mut self.ui.key_nav, focus)
    }

    pub fn open_info(&mut self, t: Track) {
        self.ui.info_art = None;
        let p = t.path.clone();
        self.ui.modals.info = Some(t);
        self.drop_info_edit();
        self.ui.modals.info_file = None;
        self.request_cover(events::CoverSlot::Info, p);
    }

    /// Closes the info dialog; a pending cover answer for it is dropped.
    pub fn close_info(&mut self) {
        self.ui.modals.info = None;
        self.drop_info_edit();
        self.ui.modals.info_file = None;
        self.ui.info_art = None;
        self.cover_gens.bump(events::CoverSlot::Info);
    }

    /// Closes the fields of File info; a save that still runs keeps no report for them.
    fn drop_info_edit(&mut self) {
        let edit = self.ui.modals.info_edit.take();
        if let Some(id) = edit.and_then(|edit| edit.saving()) {
            self.forget_tag_run(id);
        }
    }

    /// Interface scale 1 with double size off; a scale the slider still holds is dropped.
    pub fn reset_scale(&mut self) {
        self.ui.scale_drag = None;
        if self.cfg.ui_scale != 1.0 || self.cfg.double_size {
            self.update_cfg(|c| {
                c.ui_scale = 1.0;
                c.double_size = false;
            });
        }
    }

    /// Sets the playlist text size and resizes the window when the playlist's least height
    /// changes what it asks for. The saved height stays.
    pub fn set_playlist_text_size(&mut self, ctx: &egui::Context, size: f32) {
        let before = window_size(&self.cfg);
        self.update_cfg(|c| c.playlist_text_size = size);
        if window_size(&self.cfg) != before {
            self.resize_window(ctx);
        }
    }

    pub fn cycle_visualization(&mut self) {
        self.cfg.visualization = self.cfg.visualization.next();
        self.mark_cfg();
    }

    /// A panel switch or a text size asks for the size of the shown panels.
    pub fn resize_window(&mut self, ctx: &egui::Context) {
        // While the window settles its width may be one on the way to another.
        let w = ctx.content_rect().width();
        if !self.window_settling() {
            self.narrow_w = (w.round() < ui::MAIN_W).then_some(w);
        } else if w.round() >= ui::MAIN_W {
            self.narrow_w = None;
        }
        self.request_size(ctx);
    }

    /// Asks for `target_size` and starts the settle wait. Does not take the window's width.
    pub(crate) fn request_size(&mut self, ctx: &egui::Context) {
        // Remember the playlist height so it comes back the same size.
        let size = self.target_size();
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        // The size that comes of this request is not the user's choice.
        self.zoom_settle = Some(Instant::now() + ZOOM_SETTLE);
        self.settle_pins = false;
        self.mark_cfg();
    }

    /// The window size to ask for, in points.
    fn target_size(&self) -> egui::Vec2 {
        let mut size = window_size(&self.cfg);
        if let Some(w) = self.narrow_w {
            size.x = w;
        }
        // A window the monitor keeps narrow gets the height to show the library below the player.
        let width = self.fit_monitor(size).x;
        if ui::library_in_place(&self.cfg, egui::vec2(width, f32::INFINITY)) {
            size.y = size.y.max(ui::in_place_h(&self.cfg));
        }
        self.fit_monitor(size)
    }

    /// The minimum window size to ask for, in points.
    fn min_size(&self) -> egui::Vec2 {
        self.fit_monitor(egui::vec2(ui::MAIN_W, ui::MAIN_H))
    }

    /// `size`, at most the monitor at the configured zoom; as is while the monitor is unknown.
    fn fit_monitor(&self, size: egui::Vec2) -> egui::Vec2 {
        self.monitor.map_or(size, |m| size.min(m / zoom(&self.cfg)))
    }

    /// The delay to the next frame, or None when nothing needs one.
    fn repaint_delay(&self, minimized: bool) -> Option<Duration> {
        let playing = self.state == PlayerState::Playing;
        let video = self.backend == transport::Backend::Video;
        if animates(playing, video, self.spectrum.is_idle()) && !minimized {
            Some(Duration::from_secs_f32(1.0 / self.cfg.animation_fps as f32))
        } else if playing
            || self.cfg_changed.is_some()
            || !self.ui.toasts.is_empty()
            // The settle deadline needs a frame, or a later resize by the user is held.
            || self.window_settling()
            // So does the latest time of the start scan.
            || self.start_scan.is_some()
        {
            Some(Duration::from_millis(250))
        } else {
            None
        }
    }

    /// One key action: to the library tree when it has focus and takes the key, else dispatched.
    pub(crate) fn route_key(&mut self, ctx: &egui::Context, a: Action) {
        if self.ui.library_focus
            && let Action::SeekRel(ms) = a
            && self.ui.library_cache.open_fresh(
                &self.library,
                self.library_gen,
                &self.ui.library_search,
                &ui::library_panel::Spec::from_cfg(
                    &self.cfg,
                    &self.play_stats,
                    self.play_stats_gen,
                ),
                ms > 0,
            )
        {
            return;
        }
        match tree_key(a, self.ui.library_focus) {
            Some(k) => {
                if let Some(act) = self.ui.library_cache.key_fresh(
                    &self.library,
                    self.library_gen,
                    &self.ui.library_search,
                    &ui::library_panel::Spec::from_cfg(
                        &self.cfg,
                        &self.play_stats,
                        self.play_stats_gen,
                    ),
                    k,
                ) {
                    self.apply_library_act(act);
                }
            }
            None => self.dispatch(ctx, a),
        }
    }
}

/// What `copy_path` says of a path that the clipboard cannot hold.
pub(crate) const PATH_NOT_TEXT: &str =
    "Cannot copy this path: it contains characters that are not valid text";
const FOLDER_MISSING: &str =
    "Folder not found: it was moved or deleted, or its disk is not connected";

/// What the opener is asked to open.
enum Target {
    Folder(PathBuf),
    Link(String),
}

impl Target {
    /// Its name in a "Cannot open ..." message.
    fn what(&self) -> String {
        match self {
            Target::Folder(_) => "the folder".into(),
            Target::Link(url) => url.clone(),
        }
    }
}

/// `path` from outside, resolved from the current folder and without `.` or `..`, so the
/// opener cannot read it as an option.
fn absolute(path: &Path) -> PathBuf {
    resolve(path, &current_folder())
}

/// The absolute form of `path` as the clipboard can hold it; `None` when it is not valid
/// text.
pub(crate) fn path_text(path: &Path) -> Option<String> {
    absolute(path).into_os_string().into_string().ok()
}

/// Whether an opener that failed after `ran` is worth a message. A later failure is that
/// of a file manager being closed.
fn reports_exit(ran: Duration) -> bool {
    ran < Duration::from_secs(10)
}

/// Starts `opener` on `target` and waits for it; `fail` gets the message of a failure.
fn run_opener(opener: &Path, target: &Target, fail: impl FnOnce(String)) {
    let mut command = Command::new(opener);
    match target {
        Target::Folder(folder) => {
            use std::io::ErrorKind::{NotADirectory, NotFound};
            // Listed, not just looked up: a file manager shows nothing of a folder it
            // cannot read.
            match std::fs::read_dir(folder) {
                Ok(_) => {}
                Err(e) if matches!(e.kind(), NotFound | NotADirectory) => {
                    return fail(FOLDER_MISSING.into());
                }
                Err(e) => return fail(format!("Cannot open the folder: {e}")),
            }
            command.arg(folder);
        }
        Target::Link(url) => {
            command.arg(url);
        }
    }
    let start = Instant::now();
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(e) => {
            let missing =
                matches!(target, Target::Folder(_)) && e.kind() == std::io::ErrorKind::NotFound;
            let why = if missing {
                format!("{} is not installed", opener.display())
            } else {
                e.to_string()
            };
            return fail(format!("Cannot open {}: {why}", target.what()));
        }
    };
    match child.wait() {
        Ok(status) if status.success() => {}
        Ok(status) => {
            match target {
                Target::Folder(folder) => tracing::warn!("opener, {folder:?}: {status}"),
                Target::Link(url) => tracing::warn!("opener, {url}: {status}"),
            }
            if reports_exit(start.elapsed()) {
                let need = match target {
                    Target::Folder(_) => "a file manager",
                    Target::Link(_) => "a browser",
                };
                fail(format!(
                    "Cannot open {}. Is {need} installed?",
                    target.what()
                ));
            }
        }
        Err(e) => tracing::warn!("opener: {e}"),
    }
}

/// A stand-in for the desktop's opener, for tests.
#[cfg(test)]
pub(crate) mod opener_probe {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use super::{App, Severity};

    /// Makes `app` open with a script that writes down what it is given; returns that file.
    pub(crate) fn record(app: &mut App, name: &str) -> PathBuf {
        let dir = crate::config::test_dir(name);
        let (script, out) = (dir.join("opener"), dir.join("opened"));
        let text = format!(
            "#!/bin/sh\nprintf %s \"$1\" > '{0}.part' && mv '{0}.part' '{0}'\n",
            out.display()
        );
        // Written by `cp`: a test running beside this one could fork while this process
        // holds the script open for writing, and then starting it fails ("Text file busy").
        let source = dir.join("opener.src");
        std::fs::write(&source, text).unwrap();
        let copied = std::process::Command::new("cp")
            .args([&source, &script])
            .status();
        assert!(copied.unwrap().success());
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        app.link_opener = script;
        out
    }

    /// The argument the script of `record` got, once it has run.
    #[track_caller]
    pub(crate) fn opened(app: &mut App, out: &Path) -> PathBuf {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(bytes) = std::fs::read(out) {
                std::fs::remove_file(out).unwrap();
                return OsString::from_vec(bytes).into();
            }
            app.handle_opener();
            assert!(app.ui.toasts.iter().all(|t| t.2 != Severity::Failure));
            assert!(Instant::now() < deadline, "the opener did not run");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl App {
    /// Sets the flag the `signals` thread raises when SIGTERM, SIGINT or SIGHUP arrives.
    pub fn quit_on(&mut self, asked: Arc<AtomicBool>) {
        self.quit_asked = asked;
    }

    /// Closes the window once when a signal asked to quit, like MPRIS Quit.
    fn handle_quit(&mut self, ctx: &egui::Context) {
        if self.quit_asked.swap(false, Ordering::AcqRel) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32().min(0.1);
        self.last_frame = now;

        self.handle_audio_events();
        self.release_eq_hold(ctx.input(|i| i.pointer.any_down()));
        self.check_engine();
        self.handle_video_events();
        self.handle_probe_events();
        self.tick_video_open(now);
        self.tick_play();
        self.tick_opening(now);
        self.handle_cover_events();
        // The old cover does not go with the name of the opening file.
        let show_cover = self.cfg.show_cover && self.opening_track().is_none();
        let want = self.cover.as_deref().filter(|_| show_cover);
        self.ui.cover_tex.sync(ctx, want);
        self.handle_output();
        self.follow_default_sink();
        self.handle_sleep(now);
        self.handle_scan_events();
        // Before the downloads, whose turn starts the reload that a measurement asks for.
        self.handle_loudness_events();
        self.handle_add_events();
        self.handle_dead_events();
        self.handle_download_events();
        self.handle_tag_events();
        self.handle_opener();
        self.handle_dialog();
        self.handle_library_watch(now);
        self.handle_quit(ctx);
        self.handle_mpris(ctx);
        self.handle_theme(ctx);
        self.handle_drops(ctx);

        for a in self.frame_keys(ctx) {
            self.route_key(ctx, a);
        }

        let playing = self.state == PlayerState::Playing;
        let video = self.backend == transport::Backend::Video;
        tick_spectrum(
            &mut self.spectrum,
            self.audio.tap.as_mut(),
            dt,
            playing && self.cfg.visualization == Visualization::Bars,
            video,
        );

        self.ui.toasts.retain(|(_, t, _)| t.elapsed() < TOAST_TIME);
        self.sync_zoom(ctx, now);
        // Without a database or after a failed playlist load, playlists are never
        // saved, so ignore their flag.
        if self.cfg_changed.is_none()
            && self.db.is_some()
            && self.playlists_writable
            // A failed save is retried by the next save of any kind and at exit,
            // not every second.
            && !self.save_failed
            && self.playlists.iter().any(|p| p.dirty)
        {
            self.mark_cfg();
        }
        if should_save(self.cfg_first_change, self.cfg_changed, now) {
            self.save_now();
        }

        // Animation rate only when visible; a minimized window still ticks
        // slowly for MPRIS position updates and pending saves.
        let minimized = ctx.input(|i| i.viewport().minimized == Some(true));
        if let Some(delay) = self.repaint_delay(minimized) {
            ctx.request_repaint_after(delay);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        ui::show(self, ui);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.cancel_running_download();
        // Not waited for: each stored row is complete.
        self.cancel_loudness();
        self.quit_tag_runs();
        self.save_now();
        // After the save, which reads the position the stop would reset.
        self.t_stop();
        self.kill_running_probes();
        self.wait_running_download(crate::download::QUIT_WAIT);
        self.wait_tag_run(TAG_QUIT_WAIT);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        self.theme.bg.to_normalized_gamma_f32()
    }
}

/// What a start-up load got from the database: the library and playlists to
/// show, the errors to toast once, and whether playlists may be saved this session.
pub(crate) struct Session {
    pub(crate) library: Vec<Track>,
    pub(crate) playlists: Vec<Playlist>,
    pub(crate) errors: Vec<String>,
    pub(crate) playlists_writable: bool,
}

/// Loads the library and playlists; a failed load becomes a toast message and
/// keeps playlists writable only when `db` opened and the playlist load succeeded.
pub(crate) fn load_session(db: Option<&Connection>) -> Session {
    let Some(db) = db else {
        return Session {
            library: Vec::new(),
            playlists: vec![playlists::default_playlist()],
            errors: Vec::new(),
            playlists_writable: false,
        };
    };
    let mut errors = Vec::new();
    let library = match db::load_tracks(db) {
        Ok(l) => l,
        Err(e) => {
            let msg = format!("Library could not be loaded, a rescan starts: {e}");
            tracing::error!("{msg}");
            errors.push(msg);
            Vec::new()
        }
    };
    let (mut playlists, playlists_writable) = match db::load_playlists(db) {
        Ok(p) => (p, true),
        Err(e) => {
            let msg = format!(
                "Playlists could not be loaded, playlist changes are not saved this session: {e}"
            );
            tracing::error!("{msg}");
            errors.push(msg);
            (Vec::new(), false)
        }
    };
    if playlists.is_empty() {
        playlists.push(playlists::default_playlist());
    }
    Session {
        library,
        playlists,
        errors,
        playlists_writable,
    }
}

/// Scan on start when the library is empty, or when a schema migration marked rows stale
/// (`Meta::Stale`, db v6) under a reachable root (`live_roots`); the stamp check then
/// re-reads exactly those files. Stale rows under a missing or empty root, or under no
/// root, do not trigger it.
/// `live_roots` runs only when a stale row exists, so a clean start never probes the roots.
pub(crate) fn needs_rescan(library: &[Track], live_roots: impl FnOnce() -> Vec<PathBuf>) -> bool {
    if library.is_empty() {
        return true;
    }
    if !library.iter().any(|t| t.meta == Meta::Stale) {
        return false;
    }
    let live = live_roots();
    library
        .iter()
        .any(|t| t.meta == Meta::Stale && live.iter().any(|r| t.path.starts_with(r)))
}

/// The roots that are a directory whose first entry reads fine (an unmounted mount point is an
/// empty directory). Reads each root once; runs on the UI thread at start.
pub(crate) fn live_roots(roots: &[PathBuf]) -> Vec<PathBuf> {
    roots
        .iter()
        .filter(|r| std::fs::read_dir(r).is_ok_and(|mut d| d.next().is_some_and(|e| e.is_ok())))
        .cloned()
        .collect()
}

/// One frame of the spectrum. While mpv plays a video track the engine tap carries none of it,
/// so the tail is drained and dropped and the bars decay as on stop.
fn tick_spectrum(
    s: &mut Spectrum,
    tap: Option<&mut rtrb::Consumer<f32>>,
    dt: f32,
    bars: bool,
    video: bool,
) {
    if let Some(tap) = tap {
        s.feed(tap);
    }
    if video {
        s.clear_samples();
    }
    s.update(dt, bars && !video);
}

/// Whether to repaint at the animation rate: engine playback or bars still moving.
fn animates(playing: bool, video: bool, idle: bool) -> bool {
    (playing && !video) || !idle
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playlist::Move;
    use egui::{Key, Modifiers};

    #[test]
    fn settling_keeps_frames_coming() {
        let (mut app, _ports) = App::for_test(Config::default(), None);
        assert!(app.window_settling());
        assert_eq!(app.repaint_delay(false), Some(Duration::from_millis(250)));
        app.zoom_settle = None;
        assert_eq!(app.repaint_delay(false), None);
    }

    #[test]
    fn the_last_track_is_restored_with_its_gain() {
        use crate::audio::Command;
        use crate::library::ReplayGain;

        let rg = |v: f32| ReplayGain {
            track_gain_db: Some(v),
            ..Default::default()
        };
        let track = |name: &str, file: ReplayGain| Track {
            replay_gain: file,
            measured: rg(-1.0),
            ..Track::from_path(PathBuf::from(format!("/nonexistent/khz-gain/{name}.flac")))
        };
        let rows = [
            (track("measured", ReplayGain::default()), rg(-1.0)),
            (track("tagged", rg(-5.0)), rg(-5.0)),
        ];
        for (t, want) in rows {
            for position in [Some(3_000), None] {
                let row = format!("{}, {position:?}", t.path.display());
                let mut cfg = Config::default();
                cfg.video.enabled = false;
                cfg.last_position_ms = position;
                let (mut app, ports) = App::for_test(cfg, None);
                app.playlists[0].tracks.push(t.clone());
                app.playlists[0].set_current(0);
                app.restore_last_track();
                let got: Vec<Command> = ports.commands.try_iter().collect();
                match (position, &got[..]) {
                    (Some(_), [Command::Resume { gain, .. }]) => assert_eq!(*gain, want, "{row}"),
                    (
                        None,
                        [
                            Command::Load {
                                gain, play: false, ..
                            },
                        ],
                    ) => assert_eq!(*gain, want, "{row}"),
                    _ => panic!("{row}: {got:?}"),
                }
            }
        }
    }

    #[test]
    fn expand_roots_expands_each_root_in_order() {
        let roots = expand_roots(&[PathBuf::from("~/m"), PathBuf::from("/abs")]);
        assert_eq!(
            roots,
            vec![expand_tilde(Path::new("~/m")), PathBuf::from("/abs")]
        );
    }

    /// One key press through the chain `App::logic` uses: `frame_actions`' focus flag,
    /// `shortcuts::collect`, then `tree_key` splitting tree keys from actions
    /// that would reach `App::dispatch`.
    fn route(ui_state: &UiState, mods: Modifiers, key: Key) -> (Vec<TreeKey>, Vec<Action>) {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            events: vec![
                egui::Event::ModifiersChanged(mods),
                egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                    modifiers: mods,
                },
            ],
            ..Default::default()
        };
        let mut actions = Vec::new();
        ctx.run_ui(input, |ui| {
            actions = shortcuts::collect(ui.ctx(), ui_state.rows_focus(true));
        })
        .drop_without_applying_deltas();
        let mut keys = Vec::new();
        let mut dispatched = Vec::new();
        for a in actions {
            match tree_key(a, ui_state.library_focus) {
                Some(k) => keys.push(k),
                None => dispatched.push(a),
            }
        }
        (keys, dispatched)
    }

    /// Asserts one press's route and that nothing reaching `dispatch` edits the playlist or
    /// changes the volume while the tree has focus.
    fn assert_route(
        ui: &UiState,
        mods: Modifiers,
        key: Key,
        keys: &[TreeKey],
        dispatched: &[Action],
    ) {
        let (got_keys, got_actions) = route(ui, mods, key);
        assert_eq!(got_actions, dispatched, "{key:?}: dispatched actions");
        assert_eq!(got_keys, keys, "{key:?}: tree keys");
        assert!(
            !got_actions.iter().any(|a| matches!(
                a,
                Action::RemoveSelected | Action::MoveSelected(_) | Action::VolumeDelta(_)
            )),
            "{key:?}: playlist edit or volume escaped to dispatch: {got_actions:?}"
        );
    }

    #[test]
    fn for_test_starts_nothing_and_exposes_ports() {
        let (mut app, ports) = App::for_test(Config::default(), Some(db::open_memory().unwrap()));
        assert!(app.ui.toasts.is_empty());
        assert!(app.video.is_none());
        app.check_engine();
        assert!(app.ui.toasts.is_empty());

        app.t_stop();
        assert!(matches!(
            ports.commands.try_recv(),
            Ok(crate::audio::Command::Stop)
        ));

        ports
            .shared
            .consumed
            .store(6 * 48_000, std::sync::atomic::Ordering::Release);
        assert_eq!(app.position(), Duration::from_secs(6));

        app.set_volume(0.5);
        match ports.mpris.try_recv() {
            Ok(MprisUpdate::Volume(v)) => assert_eq!(v, 0.5),
            other => panic!("expected MprisUpdate::Volume(0.5), got {other:?}"),
        }
    }

    /// Runs one pass and counts the Close commands the App asked for.
    fn close_commands(app: &App) -> usize {
        let mut out = app.ctx.run_ui(Default::default(), |_| {});
        out.textures_delta.clear();
        out.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .filter(|c| matches!(c, egui::ViewportCommand::Close))
            .count()
    }

    #[test]
    fn a_signal_closes_the_window_once() {
        let (mut app, _ports) = App::for_test(Config::default(), None);
        let asked = Arc::new(AtomicBool::new(false));
        app.quit_on(asked.clone());
        let ctx = app.ctx.clone();
        app.handle_quit(&ctx);
        assert_eq!(close_commands(&app), 0);
        asked.store(true, Ordering::SeqCst);
        app.handle_quit(&ctx);
        assert_eq!(close_commands(&app), 1);
        app.handle_quit(&ctx);
        assert_eq!(close_commands(&app), 0);
    }

    #[test]
    fn the_sound_stops_before_a_download_is_waited_for() {
        let dir = crate::config::test_dir("exit-order");
        let mut cfg = Config::default();
        cfg.video.enabled = false;
        cfg.download.folder = Some(dir);
        let (mut app, ports) = App::for_test(cfg, Some(db::open_memory().unwrap()));
        let mut pl = Playlist::new("A");
        pl.add([Track::from_path(PathBuf::from("/m/0.mp3"))]);
        pl.set_current(0);
        app.playlists = vec![pl];
        app.on_track_started(
            TrackInfo {
                path: PathBuf::from("/m/0.mp3"),
                sample_rate: Some(48_000),
                channels: Some(2),
                duration: None,
                kbps: None,
                codec: String::new(),
            },
            false,
        );
        app.set_state(PlayerState::Playing);
        // A pick of the playing row: it opens again while `now` still names it.
        app.play_index(0, 0);
        app.start_download("https://e/1", false);
        let tx = app.dl.started[0].tx.clone();
        let commands = ports.commands;
        let saw_stop = Arc::new(AtomicBool::new(false));
        let flag = saw_stop.clone();
        let reader = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                match commands.recv_timeout(left) {
                    Ok(crate::audio::Command::Stop) => {
                        flag.store(true, Ordering::SeqCst);
                        let _ = tx.send(crate::download::DownloadEvent::Cancelled);
                        return;
                    }
                    Ok(_) => {}
                    Err(_) => return,
                }
            }
        });
        let start = Instant::now();
        eframe::App::on_exit(&mut app, None);
        assert!(
            start.elapsed() < crate::download::QUIT_WAIT,
            "on_exit waited for the download before stopping the sound"
        );
        assert!(
            saw_stop.load(Ordering::SeqCst),
            "the sound was not stopped before the wait"
        );
        reader.join().unwrap();
        assert_eq!(app.cfg.last_position_ms, Some(0));
    }

    #[test]
    fn startup_publishes_mpris_state() {
        let mut cfg = Config::default();
        cfg.video.enabled = false;
        cfg.speed = 1.5;
        cfg.volume = 0.25;
        cfg.shuffle = true;
        let (app, ports) = App::for_test(cfg, None);
        app.publish_mpris_state();
        let got: Vec<MprisUpdate> = std::iter::from_fn(|| ports.mpris.try_recv().ok()).collect();
        assert!(
            matches!(
                got[..],
                [
                    MprisUpdate::Volume(v),
                    MprisUpdate::Rate(r),
                    MprisUpdate::Shuffle(true),
                    MprisUpdate::Repeat(rep),
                ] if v == 0.25 && r == 1.5 && rep == app.cfg.repeat
            ),
            "{got:?}"
        );
    }

    #[test]
    fn tree_focus_blocks_playlist_edits_and_volume() {
        let ui = UiState {
            library_focus: true,
            ..UiState::default()
        };

        // The volume keys come first: a routing failure shows up here as `VolumeDelta`.
        assert_route(
            &ui,
            Modifiers::NONE,
            Key::ArrowUp,
            &[TreeKey::Cursor(Move::By(-1), false)],
            &[],
        );
        assert_route(
            &ui,
            Modifiers::NONE,
            Key::ArrowDown,
            &[TreeKey::Cursor(Move::By(1), false)],
            &[],
        );
        assert_route(&ui, Modifiers::NONE, Key::Delete, &[TreeKey::Ignore], &[]);
        assert_route(&ui, Modifiers::CTRL, Key::ArrowUp, &[TreeKey::Ignore], &[]);
        assert_route(
            &ui,
            Modifiers::CTRL,
            Key::ArrowDown,
            &[TreeKey::Ignore],
            &[],
        );
        assert_route(
            &ui,
            Modifiers::SHIFT,
            Key::End,
            &[TreeKey::Cursor(Move::Last, true)],
            &[],
        );
        assert_route(&ui, Modifiers::NONE, Key::Enter, &[TreeKey::Add], &[]);
        assert_route(&ui, Modifiers::NONE, Key::Q, &[TreeKey::Enqueue], &[]);
        assert_route(&ui, Modifiers::CTRL, Key::A, &[TreeKey::SelectAll], &[]);
        assert_route(&ui, Modifiers::NONE, Key::Space, &[], &[Action::TogglePlay]);
        assert_route(
            &ui,
            Modifiers::NONE,
            Key::ArrowLeft,
            &[],
            &[Action::SeekRel(-5000)],
        );
    }

    #[test]
    fn controls_without_tree_focus() {
        let ui = UiState {
            playlist_focus: true,
            ..UiState::default()
        };
        assert_eq!(
            route(&ui, Modifiers::NONE, Key::Delete),
            (vec![], vec![Action::RemoveSelected])
        );
        assert_eq!(
            route(&ui, Modifiers::CTRL, Key::ArrowUp),
            (vec![], vec![Action::MoveSelected(-1)])
        );

        let ui = UiState::default();
        assert!(!ui.rows_focus(true));
        assert_eq!(
            route(&ui, Modifiers::NONE, Key::ArrowUp),
            (vec![], vec![Action::VolumeDelta(0.02)])
        );
    }

    /// A library track with a unique path and an artist that fixes its Track list order.
    fn lib_track(artist: &str) -> Track {
        Track {
            path: format!("/m/{artist}.mp3").into(),
            artist: Some(artist.into()),
            title: Some(artist.into()),
            ..Default::default()
        }
    }

    #[test]
    fn library_focus_routes_keys_to_the_tree_and_back() {
        use crate::config::LibraryView;

        let cfg = Config {
            library_view: LibraryView::TrackList,
            // Artist ascending, set here so a new default cannot reorder A, B, C.
            library_sort: crate::config::TrackSort::Artist,
            library_sort_desc: false,
            library_roots: Vec::new(),
            ..Config::default()
        };
        let (mut app, ports) = App::for_test(cfg, None);
        app.library = vec![lib_track("A"), lib_track("B"), lib_track("C")];
        app.library_gen += 1;
        app.playlists[app.active].add(vec![lib_track("P")]);
        app.ui.library_focus = true;
        let ctx = app.ctx.clone();

        // The tree cache starts empty, as after a rescan: routing has to refresh it.
        app.route_key(&ctx, Action::Cursor(Move::Last, false));
        app.route_key(&ctx, Action::PlaySelected);
        let pl = &app.playlists[app.active];
        assert_eq!(
            pl.tracks.iter().map(|t| t.path.clone()).collect::<Vec<_>>(),
            [PathBuf::from("/m/P.mp3"), PathBuf::from("/m/C.mp3")]
        );
        assert_eq!(pl.cursor, None);
        assert!(ports.commands.try_recv().is_err(), "nothing starts playing");

        app.ui.library_focus = false;
        app.ui.scroll_to = None;
        app.route_key(&ctx, Action::Cursor(Move::First, false));
        assert_eq!(app.playlists[app.active].cursor, Some(0));
        assert_eq!(app.ui.scroll_to, Some((0, ScrollMode::Nearest)));
        assert_eq!(app.ui.library_cache.sel.tracks(&app.ui.library_cache), [2]);
    }

    #[test]
    fn only_a_key_that_moves_the_cursor_magnifies() {
        let (mut app, _ports) = App::for_test(Config::default(), None);
        app.playlists[app.active].add(vec![lib_track("A"), lib_track("B"), lib_track("C")]);
        let ctx = app.ctx.clone();
        let down = Action::Cursor(Move::By(1), false);

        app.dispatch(&ctx, down);
        assert_eq!(app.ui.cursor_moved.take(), Some(0), "from no cursor");
        app.dispatch(&ctx, down);
        assert_eq!(app.ui.cursor_moved.take(), Some(1), "from row 0");
        app.dispatch(&ctx, down);
        app.ui.cursor_moved = None;
        app.dispatch(&ctx, down);
        assert_eq!(app.ui.cursor_moved, None, "Down on the last row");

        app.dispatch(&ctx, Action::MoveSelected(-1));
        assert_eq!(app.ui.cursor_moved, None, "rows moved");
        app.dispatch(&ctx, Action::RemoveSelected);
        assert_eq!(app.ui.cursor_moved, None, "removal");
        app.dispatch(&ctx, Action::UndoRemove);
        assert_eq!(app.ui.cursor_moved, None, "undo");

        app.ui.library_focus = true;
        app.route_key(&ctx, Action::Cursor(Move::First, false));
        assert_eq!(app.ui.cursor_moved, None, "the tree took the key");

        app.cfg.show_playlist = false;
        app.dispatch(&ctx, Action::Cursor(Move::Last, false));
        assert_eq!(app.ui.cursor_moved, None, "hidden list");
    }

    #[test]
    fn stale_tree_cache_does_not_add_a_wrong_track_after_rescan() {
        use crate::config::LibraryView;
        use crate::ui::library_panel::{Cache, Spec, key, refresh};

        let cfg = Config {
            library_view: LibraryView::TrackList,
            // Artist ascending, set here so a new default cannot reorder A, B, C.
            library_sort: crate::config::TrackSort::Artist,
            library_sort_desc: false,
            library_roots: Vec::new(),
            ..Config::default()
        };
        let plays = HashMap::new();
        let spec = Spec::from_cfg(&cfg, &plays, 0);
        // Before the rescan the user selects C, library index 2.
        let before = vec![lib_track("A"), lib_track("B"), lib_track("C")];
        // The rescan drops B and adds D: C moves to index 1, and old index 2 is now D.
        let after = vec![lib_track("A"), lib_track("C"), lib_track("D")];
        let mut cache = Cache::default();
        refresh(&mut cache, &before, 1, "", &spec);
        assert_eq!(
            key(&mut cache, false, TreeKey::Cursor(Move::Last, false)),
            None
        );
        assert_eq!(cache.sel.tracks(&cache), [2], "the user selected C");

        // Enter runs after the rescan replaced the library and bumped the generation.
        match cache.key_fresh(&after, 2, "", &spec, TreeKey::Add) {
            None => {}
            Some(Act::Add(v)) => assert_eq!(
                v.iter().map(|&i| after[i].path.clone()).collect::<Vec<_>>(),
                vec![before[2].path.clone()],
                "Enter may only add the track the user selected, never a shifted index"
            ),
            Some(other) => panic!("Enter produced {other:?}"),
        }
    }

    fn lit_spectrum() -> (Spectrum, rtrb::Producer<f32>, rtrb::Consumer<f32>) {
        let mut s = Spectrum::new(48000);
        let (mut tx, mut rx) = rtrb::RingBuffer::new(4096);
        for i in 0..2048 {
            tx.push(sine(i)).unwrap();
        }
        s.feed(&mut rx);
        s.update(0.033, true);
        assert!(s.bars.iter().any(|&b| b > 0.5));
        (s, tx, rx)
    }

    fn sine(i: usize) -> f32 {
        (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / 48000.0).sin() * 0.25
    }

    #[test]
    fn video_track_drains_and_decays() {
        let (mut s, mut tx, mut rx) = lit_spectrum();
        for f in 0..100 {
            for i in 0..512 {
                tx.push(sine(f * 512 + i)).unwrap();
            }
            tick_spectrum(&mut s, Some(&mut rx), 0.033, true, true);
        }
        assert!(s.is_idle());
        assert!(s.recent(100_000).all(|v| v == 0.0));
    }

    #[test]
    fn engine_track_keeps_bars() {
        let (mut s, mut tx, mut rx) = lit_spectrum();
        for f in 0..100 {
            for i in 0..512 {
                tx.push(sine(f * 512 + i)).unwrap();
            }
            tick_spectrum(&mut s, Some(&mut rx), 0.033, true, false);
        }
        assert!(s.bars.iter().any(|&b| b > 0.5));
    }

    #[test]
    fn animates_rules() {
        assert!(animates(true, false, true));
        assert!(!animates(true, true, true));
        assert!(animates(true, true, false));
        assert!(!animates(false, false, true));
    }

    #[test]
    fn needs_rescan_on_empty_or_stale() {
        let t = |meta, path: &str| Track {
            meta,
            path: PathBuf::from(path),
            ..Default::default()
        };
        let r = |mtime| Meta::Read { mtime };
        let live = || vec![PathBuf::from("/m")];
        assert!(needs_rescan(&[], live));
        assert!(!needs_rescan(
            &[t(r(5), "/m/a.wav"), t(r(6), "/m/b.wav")],
            live
        ));
        assert!(needs_rescan(
            &[t(r(5), "/m/a.wav"), t(Meta::Stale, "/m/a.wav")],
            live
        ));
        assert!(!needs_rescan(&[t(Meta::Stale, "/m/a.wav")], Vec::new));
        let probed = std::cell::Cell::new(false);
        let spy = || {
            probed.set(true);
            vec![PathBuf::from("/m")]
        };
        assert!(!needs_rescan(&[t(r(5), "/m/a.wav")], spy));
        assert!(!probed.get(), "roots probed without a stale row");
        assert!(!needs_rescan(&[t(Meta::Stale, "/other/a.wav")], live));
        assert!(!needs_rescan(&[t(Meta::Stale, "/mx/a.wav")], live));
        assert!(!needs_rescan(&[t(Meta::Unread, "/m/a.wav")], live));
        assert!(!needs_rescan(&[t(Meta::Missing, "/m/a.wav")], live));
    }

    #[test]
    fn live_roots_needs_a_non_empty_dir() {
        let d = crate::config::test_dir("live-roots");
        let full = d.join("full");
        std::fs::create_dir(&full).unwrap();
        std::fs::write(full.join("a.wav"), b"x").unwrap();
        let empty = d.join("empty");
        std::fs::create_dir(&empty).unwrap();
        let gone = d.join("gone");
        assert_eq!(live_roots(&[full.clone(), empty, gone]), [full]);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn startup_rescan_follows_stored_meta() {
        use crate::library::db::{load_tracks, mark_seen_stale, open_memory, upsert_track};
        let d = crate::config::test_dir("rescan-meta");
        let root = d.join("music");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("x.wav"), b"x").unwrap();
        let mut conn = open_memory().unwrap();
        let tx = conn.transaction().unwrap();
        for (n, m) in [("a.wav", 5), ("b.wav", 6)] {
            let t = Track {
                path: root.join(n),
                meta: Meta::Read { mtime: m },
                ..Default::default()
            };
            upsert_track(&tx, &t).unwrap();
        }
        tx.commit().unwrap();
        let roots = [root.clone()];
        assert!(!needs_rescan(&load_tracks(&conn).unwrap(), || live_roots(
            &roots
        )));
        let tx = conn.transaction().unwrap();
        mark_seen_stale(&tx, &root.join("b.wav")).unwrap();
        tx.commit().unwrap();
        assert!(needs_rescan(&load_tracks(&conn).unwrap(), || live_roots(
            &roots
        )));
        std::fs::remove_file(root.join("x.wav")).unwrap();
        assert!(!needs_rescan(&load_tracks(&conn).unwrap(), || live_roots(
            &roots
        )));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn initial_viewport_scales_with_the_zoom() {
        let mut cfg = Config::default();
        let base = (window_size(&cfg), egui::vec2(ui::MAIN_W, ui::MAIN_H));
        assert_eq!(initial_viewport(&cfg), base);
        cfg.double_size = true;
        assert_eq!(initial_viewport(&cfg), (base.0 * 2.0, base.1 * 2.0));
        assert_eq!(window_size(&cfg), base.0);
        cfg.ui_scale = 1.25;
        assert_eq!(zoom(&cfg), 2.5);
        cfg.double_size = false;
        assert_eq!(zoom(&cfg), 1.25);
        assert_eq!(initial_viewport(&cfg), (base.0 * 1.25, base.1 * 1.25));
    }

    #[test]
    fn reset_scale_returns_to_1_and_saves_only_a_change() {
        let ctx = egui::Context::default();
        let (mut app, _ports) = App::for_test(Config::default(), None);
        app.dispatch(&ctx, Action::ResetScale);
        assert!(app.cfg_changed.is_none());
        for (scale, double) in [(1.5, false), (1.0, true), (0.75, true)] {
            app.cfg.ui_scale = scale;
            app.cfg.double_size = double;
            app.cfg_changed = None;
            app.ui.scale_drag = Some(2.0);
            app.dispatch(&ctx, Action::ResetScale);
            assert_eq!((app.cfg.ui_scale, app.cfg.double_size), (1.0, false));
            assert!(app.cfg_changed.is_some(), "{scale}, {double}");
            assert_eq!(app.ui.scale_drag, None);
        }
    }

    #[test]
    fn window_size_uses_saved_widths() {
        let mut cfg = Config {
            show_library: true,
            ..Config::default()
        };
        assert_eq!(window_size(&cfg).x, ui::MAIN_W + ui::LIBRARY_W);
        cfg.window.w = Some(700.0);
        cfg.window.library_w = Some(300.0);
        assert_eq!(window_size(&cfg).x, 1000.0);
        cfg.window.w = Some(100.0);
        assert_eq!(window_size(&cfg).x, ui::MAIN_W + 300.0);
        cfg.show_library = false;
        assert_eq!(window_size(&cfg).x, ui::MAIN_W);

        cfg.window.w = Some(560.0);
        cfg.window.library_w = None;
        for (shown, width) in [(260.0, 820.0), (500.0, 980.0), (100.0, 820.0)] {
            cfg.window.library_shown = Some(shown);
            cfg.show_library = true;
            assert_eq!(window_size(&cfg).x, width, "shown {shown}");
            cfg.show_library = false;
            assert_eq!(window_size(&cfg).x, 560.0, "shown {shown}");
        }
    }

    #[test]
    fn window_size_uses_saved_height() {
        let mut cfg = Config::default();
        assert_eq!(window_size(&cfg).y, ui::MAIN_H + ui::EQ_H + ui::PLAYLIST_H);
        cfg.window.h = Some(ui::MAIN_H + ui::EQ_H + 300.0);
        assert_eq!(window_size(&cfg).y, ui::MAIN_H + ui::EQ_H + 300.0);
        cfg.window.h = Some(ui::MAIN_H);
        assert_eq!(
            window_size(&cfg).y,
            ui::MAIN_H + ui::EQ_H + ui::PLAYLIST_MIN_H
        );
        cfg.show_eq = false;
        cfg.window.h = Some(ui::MAIN_H + 300.0);
        assert_eq!(window_size(&cfg).y, ui::MAIN_H + 300.0);
        cfg.show_playlist = false;
        assert_eq!(window_size(&cfg).y, ui::MAIN_H);
        cfg.show_library = true;
        cfg.window.library_w = Some(100.0);
        assert_eq!(window_size(&cfg).x, ui::MAIN_W + 260.0);
        cfg.show_playlist = true;
        cfg.playlist_text_size = 24.0;
        cfg.window.h = Some(ui::MAIN_H + 200.0);
        assert_eq!(window_size(&cfg).y, ui::MAIN_H + 312.0);
        assert_eq!(needed_size(&cfg).y, ui::MAIN_H + 312.0);
    }

    /// One frame of global keys through `App::frame_keys`, the gate `App::logic` uses.
    fn keys_one_frame(app: &mut App, ctx: &egui::Context, events: Vec<egui::Event>) -> Vec<Action> {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut out = Vec::new();
        ctx.run_ui(input, |ui| out = app.frame_keys(ui.ctx()))
            .drop_without_applying_deltas();
        out
    }

    type Opener = (&'static str, fn(&mut App));

    /// Polls until the opener has said something, then gives every message.
    #[track_caller]
    fn opener_messages(app: &mut App) -> Vec<(String, Severity)> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.ui.toasts.is_empty() {
            assert!(Instant::now() < deadline, "the opener said nothing");
            std::thread::sleep(Duration::from_millis(10));
            app.handle_opener();
        }
        std::thread::sleep(Duration::from_millis(50));
        app.handle_opener();
        app.ui.toasts.drain(..).map(|(m, _, s)| (m, s)).collect()
    }

    #[test]
    fn copy_path_puts_the_absolute_path_on_the_clipboard() {
        use std::os::unix::ffi::OsStrExt;

        let cwd = std::env::current_dir().unwrap();
        let cases = [
            (PathBuf::from("/m/a.flac"), "/m/a.flac".to_string()),
            (PathBuf::from("/m/a/../b.mp3"), "/m/b.mp3".to_string()),
            (
                PathBuf::from("/m/a b/'q' \"r\" %20 #1.mp3"),
                "/m/a b/'q' \"r\" %20 #1.mp3".to_string(),
            ),
            (PathBuf::from("-x.mp3"), format!("{}/-x.mp3", cwd.display())),
        ];
        let (mut app, _ports) = App::for_test(Config::default(), None);
        let ctx = egui::Context::default();
        let copy = |app: &mut App, path: &Path| {
            let mut said = false;
            let out = ctx.run_ui(Default::default(), |ui| {
                said = app.copy_path(ui.ctx(), path);
            });
            let commands = out.platform_output.commands.clone();
            out.drop_without_applying_deltas();
            (said, commands)
        };
        for (path, want) in cases {
            let (said, commands) = copy(&mut app, &path);
            assert!(said, "{path:?}");
            assert_eq!(commands, [egui::OutputCommand::CopyText(want)]);
            let toasts: Vec<_> = app.ui.toasts.drain(..).map(|(m, _, s)| (m, s)).collect();
            assert_eq!(toasts, [("Path copied".to_string(), Severity::Notice)]);
        }

        let path = Path::new(std::ffi::OsStr::from_bytes(b"/m/\xff.mp3"));
        let (said, commands) = copy(&mut app, path);
        assert!(!said);
        assert_eq!(commands, []);
        let toasts: Vec<_> = app.ui.toasts.drain(..).map(|(m, _, s)| (m, s)).collect();
        assert_eq!(toasts, [(PATH_NOT_TEXT.to_string(), Severity::Failure)]);
    }

    #[test]
    fn open_folder_gives_the_opener_the_folder() {
        use std::os::unix::ffi::OsStrExt;

        let (mut app, _ports) = App::for_test(Config::default(), None);
        let out = opener_probe::record(&mut app, "open-folder-probe");
        let root = crate::config::test_dir("open-folder");
        std::fs::write(root.join("a.mp3"), b"").unwrap();
        let folders = [
            root.clone(),
            root.join("with spaces 'q' \"r\" %20 #"),
            root.join("-x"),
            root.join(std::ffi::OsStr::from_bytes(b"\xff")),
        ];
        let mut files = vec![root.join("a.mp3"), root.join("missing.mp3")];
        files.push(root.join("video.mkv"));
        for folder in &folders[1..] {
            std::fs::create_dir(folder).unwrap();
            files.push(folder.join("-a.mp3"));
        }
        for file in files {
            app.open_folder(&file);
            let got = opener_probe::opened(&mut app, &out);
            assert_eq!(got, file.parent().unwrap(), "{file:?}");
        }
        app.open_folder(Path::new("-x.mp3"));
        let got = opener_probe::opened(&mut app, &out);
        assert_eq!(got, std::env::current_dir().unwrap());
        assert!(app.ui.toasts.is_empty());
    }

    #[test]
    fn open_folder_says_why_it_failed() {
        use std::os::unix::fs::PermissionsExt;

        let (mut app, _ports) = App::for_test(Config::default(), None);
        let root = crate::config::test_dir("open-folder-fail");
        std::fs::write(root.join("file"), b"").unwrap();
        let one = |m: &str| vec![(m.to_string(), Severity::Failure)];

        app.link_opener = "true".into();
        for path in [root.join("gone/a.mp3"), root.join("file/a.mp3")] {
            app.open_folder(&path);
            assert_eq!(opener_messages(&mut app), one(FOLDER_MISSING), "{path:?}");
        }
        app.open_folder(&root.join("file/below/a.mp3"));
        assert_eq!(opener_messages(&mut app), one(FOLDER_MISSING));

        app.link_opener = "/nonexistent/khz-opener".into();
        app.open_folder(&root.join("a.mp3"));
        assert_eq!(
            opener_messages(&mut app),
            one("Cannot open the folder: /nonexistent/khz-opener is not installed")
        );

        // A start error other than a missing program.
        app.link_opener = root.join("file");
        app.open_folder(&root.join("a.mp3"));
        let said = opener_messages(&mut app);
        assert!(
            matches!(&said[..], [(m, Severity::Failure)]
                if m.starts_with("Cannot open the folder: ") && m.contains("os error")),
            "{said:?}"
        );

        app.link_opener = "false".into();
        app.open_folder(&root.join("a.mp3"));
        assert_eq!(
            opener_messages(&mut app),
            one("Cannot open the folder. Is a file manager installed?")
        );

        // Root reads every folder, so there is nothing to check for it.
        let closed = root.join("closed");
        std::fs::create_dir_all(closed.join("in")).unwrap();
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::metadata(closed.join("in")).is_err() {
            app.link_opener = "true".into();
            app.open_folder(&closed.join("in/a.mp3"));
            let said = opener_messages(&mut app);
            assert!(
                matches!(&said[..], [(m, Severity::Failure)]
                    if m.starts_with("Cannot open the folder: ")),
                "{said:?}"
            );
        }
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn open_folder_says_when_the_folder_cannot_be_listed() {
        use std::os::unix::fs::PermissionsExt;

        // Root lists every folder, so there is nothing to check for it.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let (mut app, _ports) = App::for_test(Config::default(), None);
        let closed = crate::config::test_dir("open-folder-unlisted").join("closed");
        std::fs::create_dir(&closed).unwrap();
        let mode = |m| std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(m));
        // Reached but not read: the file manager could show nothing of it.
        mode(0o111).unwrap();
        app.link_opener = "true".into();
        let mut said = None;
        run_opener(&app.link_opener, &Target::Folder(closed.clone()), |m| {
            said = Some(m)
        });
        mode(0o755).unwrap();
        let said = said.expect("a folder that cannot be listed gives a message");
        assert!(
            said.starts_with("Cannot open the folder: ") && said.contains("os error"),
            "{said}"
        );
    }

    #[test]
    fn open_folder_is_silent_when_the_opener_succeeds_and_never_waits_for_it() {
        let (mut app, _ports) = App::for_test(Config::default(), None);
        let dir = crate::config::test_dir("open-folder-true");
        // On this thread, so the opener has ended when the call returns.
        let mut said = None;
        run_opener(Path::new("true"), &Target::Folder(dir), |m| said = Some(m));
        assert_eq!(said, None);
        app.link_opener = "sleep".into();
        let start = Instant::now();
        // As a link, "2" keeps "sleep" running: the call must not wait for it.
        app.open_link("2");
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn open_exit_is_reported_for_ten_seconds() {
        assert!(reports_exit(Duration::ZERO));
        assert!(reports_exit(Duration::from_millis(9_999)));
        assert!(!reports_exit(Duration::from_secs(10)));
        assert!(!reports_exit(Duration::from_secs(3600)));
    }

    #[test]
    fn open_link_runs_the_opener() {
        let (mut app, _ports) = App::for_test(Config::default(), None);
        app.open_link("https://example.com");
        let failures = opener_messages(&mut app);
        assert!(
            matches!(&failures[..], [(m, Severity::Failure)]
                if m.starts_with("Cannot open https://example.com: ")),
            "{failures:?}"
        );

        app.link_opener = "false".into();
        app.open_link("https://example.com");
        let want = "Cannot open https://example.com. Is a browser installed?";
        assert_eq!(
            opener_messages(&mut app),
            [(want.to_string(), Severity::Failure)]
        );

        let opened = crate::config::test_dir("open-link").join("opened");
        app.link_opener = "touch".into();
        app.open_link(opened.to_str().unwrap());
        let deadline = Instant::now() + Duration::from_secs(5);
        while !opened.exists() {
            assert!(Instant::now() < deadline, "the opener did not run");
            std::thread::sleep(Duration::from_millis(10));
        }
        app.handle_opener();
        assert!(app.ui.toasts.is_empty());
    }

    #[test]
    fn every_opener_gates_shortcuts() {
        // Press and release: a key still held makes egui mark the next press as a repeat,
        // which no binding fires, so the gated frame would be empty without any gate.
        let space = || {
            [true, false]
                .map(|pressed| egui::Event::Key {
                    key: Key::Space,
                    physical_key: Some(Key::Space),
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                })
                .to_vec()
        };
        let openers: [Opener; 7] = [
            ("settings", |a| a.open_settings()),
            ("jobs", |a| a.open_jobs()),
            ("about", |a| a.open_about()),
            ("jump", |a| a.open_jump()),
            ("prompt", |a| a.open_prompt(PromptKind::NewPlaylist, "")),
            ("info", |a| a.open_info(lib_track("x"))),
            ("confirm", |a| {
                a.playlists[a.active].add([lib_track("x")]);
                a.request_confirm(Confirm::ClearPlaylist(a.active));
            }),
        ];
        let mut leaks = Vec::new();
        for (name, open) in openers {
            let (mut app, _ports) = App::for_test(Config::default(), None);
            let ctx = egui::Context::default();
            assert_eq!(
                keys_one_frame(&mut app, &ctx, space()),
                [Action::TogglePlay],
                "{name}: Space before the opener"
            );
            app.ui.key_nav = true;
            open(&mut app);
            let open_state = app.ui.modals.any_open();
            let fired = keys_one_frame(&mut app, &ctx, space());
            if !open_state || !fired.is_empty() || app.ui.key_nav {
                leaks.push(format!(
                    "{name}: any_open {open_state}, fired {fired:?}, key_nav {}",
                    app.ui.key_nav
                ));
            }
        }
        assert!(leaks.is_empty(), "{leaks:#?}");
    }

    fn ctrl_z() -> Vec<egui::Event> {
        vec![
            egui::Event::ModifiersChanged(Modifiers::CTRL),
            egui::Event::Key {
                key: Key::Z,
                physical_key: Some(Key::Z),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::CTRL,
            },
        ]
    }

    #[test]
    fn ctrl_z_undoes_with_the_tree_focused() {
        let (mut app, _ports) = App::for_test(Config::default(), None);
        app.playlists[app.active].add([lib_track("x")]);
        app.playlists[app.active].selected = [0].into();
        app.remove_selected();
        app.ui.library_focus = true;
        let ctx = egui::Context::default();

        for a in keys_one_frame(&mut app, &ctx, ctrl_z()) {
            app.route_key(&ctx, a);
        }

        assert_eq!(app.playlists[app.active].len(), 1);
    }

    #[test]
    fn ctrl_z_waits_for_an_open_dialog() {
        let (mut app, _ports) = App::for_test(Config::default(), None);
        app.open_prompt(PromptKind::NewPlaylist, "");
        let ctx = egui::Context::default();
        assert_eq!(keys_one_frame(&mut app, &ctx, ctrl_z()), []);
        app.ui.modals.prompt = None;
        // A fresh context: the key is still down in the old one, so it would be a repeat.
        let ctx = egui::Context::default();
        assert_eq!(
            keys_one_frame(&mut app, &ctx, ctrl_z()),
            [Action::UndoRemove]
        );
    }

    #[test]
    fn blank_prompt_does_nothing() {
        let (mut app, _ports) = App::for_test(Config::default(), None);
        let n = app.playlists.len();
        assert!(!app.submit_prompt(PromptKind::NewPlaylist, "   ", false));
        assert_eq!(app.playlists.len(), n);
    }

    #[test]
    fn prompt_submit_routes_each_kind() {
        let dir = crate::config::test_dir("prompt-routes");
        let path = |name: &str| dir.join(name).display().to_string();
        // The comment line is one the exporter never writes, so an export over this file shows.
        let mix = b"#EXTM3U\n# fixture, not written by export\n";
        std::fs::write(dir.join("mix.m3u"), mix).unwrap();
        // One fresh App per case, with the playlist count before the submit. Every case
        // also checks that only a rename changes an existing playlist name and only an
        // export writes a file.
        let run = |kind: PromptKind, text: &str, keep_video: bool| {
            let mut cfg = Config::default();
            cfg.download.folder = Some(dir.clone());
            let (mut app, ports) = App::for_test(cfg, None);
            let names = |app: &App| -> Vec<String> {
                app.playlists.iter().map(|p| p.name.clone()).collect()
            };
            let mut expected = names(&app);
            let n0 = expected.len();
            let download = kind == PromptKind::Download;
            let preset = kind == PromptKind::SavePreset;
            let export = kind == PromptKind::ExportM3u;
            if let PromptKind::RenamePlaylist(i) = kind {
                expected[i] = text.trim().to_string();
            }
            if kind == PromptKind::AddPath {
                // Keeps the add worker busy, so the submitted request stays queued.
                app.add_paths(Vec::new(), false);
            }
            assert!(app.submit_prompt(kind, text, keep_video));
            assert_eq!(names(&app)[..n0], expected[..]);
            assert_eq!(std::fs::read(dir.join("mix.m3u")).unwrap(), mix);
            let mut files: Vec<_> = std::fs::read_dir(&dir)
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect();
            files.sort();
            if export {
                assert_eq!(files, ["mix.m3u", "out.m3u"]);
                std::fs::remove_file(dir.join("out.m3u")).unwrap();
            } else {
                assert_eq!(files, ["mix.m3u"]);
                // A wrong export of a bare name would land in the working directory.
                let bare = Path::new(text.trim());
                assert!(bare.is_absolute() || !bare.exists(), "{bare:?} was written");
            }
            assert_eq!(app.dl.started.len(), usize::from(download));
            assert_eq!(app.user_presets.len(), usize::from(preset));
            (app, ports, n0)
        };

        let padded = format!("  {}  ", path("a.mp3"));
        let (app, _ports, n0) = run(PromptKind::AddPath, &padded, false);
        let queued = app.add_queue.back().map(|r| r.paths.clone());
        assert_eq!(queued, Some(vec![dir.join("a.mp3")]));
        assert_eq!(app.playlists.len(), n0);

        let (app, _ports, n0) = run(PromptKind::ImportM3u, &path("mix.m3u"), false);
        assert_eq!(app.playlists.len(), n0 + 1);
        assert_eq!(app.playlists[app.active].name, "mix");
        assert!(app.adding());

        let padded = format!("  {}  ", path("out.m3u"));
        // `run` asserts that `out.m3u` was written.
        let (app, _ports, n0) = run(PromptKind::ExportM3u, &padded, false);
        assert_eq!(app.playlists.len(), n0);
        assert!(!app.adding());

        let (app, _ports, n0) = run(PromptKind::NewPlaylist, "  Rock  ", false);
        assert_eq!(app.playlists.len(), n0 + 1);
        assert_eq!(app.playlists[app.active].name, "Rock");
        assert!(!app.adding());

        let (app, _ports, n0) = run(PromptKind::RenamePlaylist(0), "Jazz", false);
        assert_eq!(app.playlists[0].name, "Jazz");
        assert_eq!(app.playlists.len(), n0);
        assert!(!app.adding());

        let (app, _ports, n0) = run(PromptKind::SavePreset, "Mine", false);
        assert!(app.user_presets.iter().any(|p| p.name == "Mine"));
        assert_eq!(app.cfg.eq.preset, "Mine");
        assert_eq!(app.playlists.len(), n0);
        assert!(!app.adding());

        for keep_video in [true, false] {
            let (app, _ports, n0) = run(PromptKind::Download, "  https://e/x  ", keep_video);
            assert_eq!(app.dl.started[0].req.url, "https://e/x");
            assert_eq!(app.dl.started[0].req.keep_video, keep_video);
            assert_eq!(app.playlists.len(), n0);
            assert!(!app.adding());
        }
    }
}
