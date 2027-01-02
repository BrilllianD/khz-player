//! MPRIS D-Bus service on its own thread (mpris-server's Player is !Send).

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender};
use mpris_server::builder::PlayerBuilder;
use mpris_server::{LoopStatus, Metadata, PlaybackStatus, Player, Time, TrackId};

// The `interface` macro emits one unprefixed `zbus::message::Flags` path that ignores `crate`.
use mpris_server::zbus;

use crate::audio::PlayerState;
use crate::paths::current_folder;
use crate::playlist::Repeat;

/// Well-known bus name of the running player. The single-instance lock is a file lock in
/// `main`; a second launch waits for this name to get an owner.
pub const BUS_NAME: &str = "org.mpris.MediaPlayer2.khz-player";

/// Private well-known name of the second-launch interface. Never under the
/// `org.mpris.MediaPlayer2.` prefix, which MPRIS clients treat as a player. A 0.3.x instance
/// owns only `BUS_NAME`, so a launch that sees `BUS_NAME` without this name talks to a legacy
/// instance.
pub const INSTANCE_NAME: &str = "org.khz_player.Instance";
const INSTANCE_PATH: &str = "/org/khz_player/Instance";
const INSTANCE_IFACE: &str = "org.khz_player.Instance1";

/// Method-call timeout when handing arguments to a running instance: an owner that never
/// replies must not hang the launch.
pub const FORWARD_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a second launch waits for the first one to claim `INSTANCE_NAME` or, for a
/// legacy instance, `BUS_NAME`.
pub const OWNER_WAIT: Duration = Duration::from_secs(10);

/// Poll interval of that wait.
const OWNER_POLL: Duration = Duration::from_millis(100);

/// Method-call timeout of the notification connection: a daemon that never replies must not stall `update_loop`.
const NOTIFY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// MPRIS `MinimumRate` / `MaximumRate`: the speed range of C2.
const MIN_RATE: f64 = crate::audio::SPEED_MIN as f64;
const MAX_RATE: f64 = crate::audio::SPEED_MAX as f64;

#[derive(Debug, Clone)]
pub enum MprisAction {
    PlayPause,
    Play,
    Pause,
    Stop,
    Next,
    Previous,
    /// Relative seek.
    Seek(i64),
    /// Absolute position in microseconds.
    SetPosition(i64),
    Volume(f64),
    Shuffle(bool),
    Repeat(Repeat),
    /// MPRIS `Rate` write, unfiltered.
    SetRate(f64),
    Raise,
    Quit,
    /// Plain MPRIS `OpenUri` from any client.
    OpenUri(String),
    /// `file://` URLs of one second launch, in argument order; the first one plays.
    Forward(Vec<String>),
}

/// Private D-Bus object a second launch calls to hand over its files.
struct Instance {
    send: Box<dyn Fn(MprisAction) + Send + Sync>,
}

#[mpris_server::zbus::interface(name = "org.khz_player.Instance1", crate = "mpris_server::zbus")]
impl Instance {
    fn open(&self, uris: Vec<String>) {
        (self.send)(MprisAction::Forward(uris));
        (self.send)(MprisAction::Raise);
    }
}

async fn instance_connection(
    send: impl Fn(MprisAction) + Send + Sync + 'static,
) -> mpris_server::zbus::Result<mpris_server::zbus::Connection> {
    mpris_server::zbus::connection::Builder::session()?
        .name(INSTANCE_NAME)?
        .serve_at(
            INSTANCE_PATH,
            Instance {
                send: Box::new(send),
            },
        )?
        .build()
        .await
}

#[derive(Debug, Clone)]
pub enum MprisUpdate {
    Status(PlayerState),
    Track {
        id: u64,
        title: String,
        artist: Option<String>,
        album: Option<String>,
        length: Option<Duration>,
        path: std::path::PathBuf,
    },
    Position(Duration),
    Seeked(Duration),
    Volume(f64),
    Shuffle(bool),
    Repeat(Repeat),
    /// Published playback speed.
    Rate(f64),
    Caps(Caps),
    /// Cover of the current track; None clears mpris:artUrl.
    Art(Option<std::path::PathBuf>),
    /// Desktop notification for a started track (org.freedesktop.Notifications).
    Notify {
        summary: String,
        body: String,
        icon: Option<std::path::PathBuf>,
    },
}

/// What the app can currently do; drives the MPRIS Can* properties.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Caps {
    pub play: bool,
    pub seek: bool,
    pub next: bool,
    pub prev: bool,
}

pub struct Mpris {
    pub updates: async_channel::Sender<MprisUpdate>,
    pub actions: Receiver<MprisAction>,
}

impl Mpris {
    pub fn send(&self, u: MprisUpdate) {
        let _ = self.updates.try_send(u);
    }
}

fn time(d: Duration) -> Time {
    Time::from_micros(i64::try_from(d.as_micros()).unwrap_or(i64::MAX))
}

/// Edge detector for a failure streak: sets `*failing = !ok`, returns `true` only on the
/// first failure after a success.
fn starts_failing(failing: &mut bool, ok: bool) -> bool {
    let first = !*failing && !ok;
    *failing = !ok;
    first
}

/// Failure streak for an update that may not have touched the bus: `None` (no bus call)
/// leaves the streak alone, `Some(ok)` is `starts_failing`.
fn bus_streak(failing: &mut bool, ok: Option<bool>) -> bool {
    ok.is_some_and(|ok| starts_failing(failing, ok))
}

/// MIME types in the MPRIS root; `khz-player.desktop` lists the same ones.
const MIME_TYPES: &[&str] = &[
    "audio/mpeg",
    "audio/mp2",
    "audio/flac",
    "audio/x-flac",
    "audio/ogg",
    "audio/x-vorbis+ogg",
    "audio/mp4",
    "audio/aac",
    "audio/x-m4a",
    "audio/x-aiff",
    "audio/x-aifc",
    "audio/x-wav",
    "audio/x-opus+ogg",
    "audio/x-flac+ogg",
    "audio/vnd.wave",
    "audio/matroska",
    "audio/x-matroska",
    "video/webm",
    "video/mp4",
    "audio/x-mpegurl",
    "audio/mpegurl",
];

fn loop_status(r: Repeat) -> LoopStatus {
    match r {
        Repeat::Off => LoopStatus::None,
        Repeat::All => LoopStatus::Playlist,
        Repeat::One => LoopStatus::Track,
    }
}

fn repeat_from(l: LoopStatus) -> Repeat {
    match l {
        LoopStatus::None => Repeat::Off,
        LoopStatus::Playlist => Repeat::All,
        LoopStatus::Track => Repeat::One,
    }
}

/// Notify only when enabled and the window is known to be unfocused.
pub fn should_notify(enabled: bool, focused: Option<bool>) -> bool {
    enabled && focused == Some(false)
}

/// Notification body: artist and album joined by an em dash, markup escaped.
pub fn notify_body(artist: Option<&str>, album: Option<&str>) -> String {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    [artist, album]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .map(esc)
        .collect::<Vec<_>>()
        .join(" — ")
}

/// `app_icon` of the notification: the program icon, never the cover.
const NOTIFY_APP_ICON: &str = "khz-player";

/// Notification hints. Per the Desktop Notifications spec `image-path` is the notification
/// image (the cover) and `app_icon` the program icon; without a cover the map is empty.
fn notify_hints(
    icon: Option<&Path>,
) -> std::collections::HashMap<&'static str, mpris_server::zbus::zvariant::Value<'static>> {
    let mut hints = std::collections::HashMap::new();
    if let Some(p) = icon {
        hints.insert(
            "image-path",
            mpris_server::zbus::zvariant::Value::from(file_url(p)),
        );
    }
    hints
}

async fn notify(
    conn: &mpris_server::zbus::Connection,
    replaces_id: u32,
    summary: &str,
    body: &str,
    icon: Option<&Path>,
) -> mpris_server::zbus::Result<u32> {
    let hints = notify_hints(icon);
    let reply = conn
        .call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "Notify",
            &(
                "khz-player",
                replaces_id,
                NOTIFY_APP_ICON,
                summary,
                body,
                Vec::<&str>::new(),
                hints,
                -1i32,
            ),
        )
        .await?;
    reply.body().deserialize::<u32>()
}

/// Percent-encoded `file://` URL; every byte outside the unreserved set and `/` is escaped.
fn file_url(path: &Path) -> String {
    let mut url = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/') {
            url.push(b as char);
        } else {
            url.push_str(&format!("%{b:02X}"));
        }
    }
    url
}

/// Inverse of `file_url`: local `file://` URL (empty or `localhost` host) to a path.
pub fn path_from_file_url(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let b = rest.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    Some(PathBuf::from(OsString::from_vec(out)))
}

/// `arg` as a `file://` URL, resolved against `cwd` in full.
pub(crate) fn forward_url(arg: &Path, cwd: &Path) -> String {
    file_url(&crate::paths::resolve(arg, cwd))
}

/// Outcome of handing the command line to an already running instance.
#[derive(Debug, PartialEq, Eq)]
pub enum Forward {
    NotRunning,
    Forwarded,
    Failed(String),
}

/// Which interface of a running instance a launch uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    /// `INSTANCE_NAME` method `Open`.
    Open,
    /// Per-file MPRIS `OpenUri` plus `Raise`, for a 0.3.x instance.
    Legacy,
}

/// `INSTANCE_NAME` is claimed before `BUS_NAME`, so `BUS_NAME` without it is a legacy instance.
fn forward_route(instance_owned: bool, mpris_owned: bool) -> Option<Route> {
    if instance_owned {
        Some(Route::Open)
    } else if mpris_owned {
        Some(Route::Legacy)
    } else {
        None
    }
}

fn service_unknown(e: &mpris_server::zbus::Error) -> bool {
    use mpris_server::zbus::{Error, fdo};
    match e {
        Error::MethodError(name, ..) => {
            name.as_str() == "org.freedesktop.DBus.Error.ServiceUnknown"
        }
        Error::FDO(b) => matches!(**b, fdo::Error::ServiceUnknown(_)),
        _ => false,
    }
}

/// The 0.3.x forward: `OpenUri` per file on `BUS_NAME`, then MPRIS `Raise`.
async fn legacy_forward(
    conn: &mpris_server::zbus::Connection,
    urls: &[String],
) -> mpris_server::zbus::Result<()> {
    let path = "/org/mpris/MediaPlayer2";
    for u in urls {
        conn.call_method(
            Some(BUS_NAME),
            path,
            Some("org.mpris.MediaPlayer2.Player"),
            "OpenUri",
            &(u,),
        )
        .await?;
    }
    conn.call_method(
        Some(BUS_NAME),
        path,
        Some("org.mpris.MediaPlayer2"),
        "Raise",
        &(),
    )
    .await?;
    Ok(())
}

/// If a player owns `INSTANCE_NAME`, hand `args` to it in one `Open` call (it plays the first
/// file and raises its window; also when `args` is empty). A running 0.3.x instance owns only
/// `BUS_NAME`: the launch then falls back at once to per-file `OpenUri` plus `Raise` (appends,
/// plays only when stopped). With a non-zero `wait` the names are polled until one has an
/// owner, and every failure is `Failed`, so a launch that lost the instance lock never opens
/// a second window. With a zero `wait` the names are checked once and no owner is `NotRunning`.
pub fn forward_to_running(args: &[PathBuf], wait: Duration) -> Forward {
    use mpris_server::zbus::{connection::Builder, fdo::DBusProxy};
    let unreachable = |why: &str| {
        if wait.is_zero() {
            Forward::NotRunning
        } else {
            Forward::Failed(why.to_string())
        }
    };
    futures_lite::future::block_on(async {
        let Ok(builder) = Builder::session() else {
            return unreachable("cannot build the session bus connection");
        };
        let Ok(conn) = builder.method_timeout(FORWARD_TIMEOUT).build().await else {
            return unreachable("cannot connect to the session bus");
        };
        let Ok(name) = <&str as TryInto<mpris_server::zbus::names::BusName>>::try_into(BUS_NAME)
        else {
            return unreachable("invalid bus name");
        };
        let Ok(instance_name) =
            <&str as TryInto<mpris_server::zbus::names::BusName>>::try_into(INSTANCE_NAME)
        else {
            return unreachable("invalid bus name");
        };
        let Ok(bus) = DBusProxy::new(&conn).await else {
            return unreachable("cannot reach the bus daemon");
        };
        let deadline = Instant::now() + wait;
        let route = loop {
            // Opposite to the server's claim order (instance, then player): a player seen on
            // `BUS_NAME` has already claimed `INSTANCE_NAME`, so a race cannot misroute.
            let mpris_owned = bus.name_has_owner(name.clone()).await.unwrap_or(false);
            let instance_owned = bus
                .name_has_owner(instance_name.clone())
                .await
                .unwrap_or(false);
            if let Some(r) = forward_route(instance_owned, mpris_owned) {
                break r;
            }
            if Instant::now() >= deadline {
                return if wait.is_zero() {
                    Forward::NotRunning
                } else {
                    Forward::Failed(format!(
                        "no player owns {BUS_NAME} after {} s",
                        OWNER_WAIT.as_secs()
                    ))
                };
            }
            std::thread::sleep(OWNER_POLL);
        };
        let cwd = if args.is_empty() {
            PathBuf::new()
        } else {
            current_folder()
        };
        let urls: Vec<String> = args.iter().map(|a| forward_url(a, &cwd)).collect();
        let r: mpris_server::zbus::Result<()> = match route {
            Route::Open => {
                let called = conn
                    .call_method(
                        Some(INSTANCE_NAME),
                        INSTANCE_PATH,
                        Some(INSTANCE_IFACE),
                        "Open",
                        &(&urls,),
                    )
                    .await;
                match called {
                    Ok(_) => Ok(()),
                    Err(e) if service_unknown(&e) => legacy_forward(&conn, &urls).await,
                    Err(e) => Err(e),
                }
            }
            Route::Legacy => legacy_forward(&conn, &urls).await,
        };
        match r {
            Ok(()) => Forward::Forwarded,
            Err(e) => Forward::Failed(e.to_string()),
        }
    })
}

fn set_position_ok(current: Option<&TrackId>, len: Option<Time>, req: &TrackId, pos: Time) -> bool {
    current == Some(req) && pos >= Time::ZERO && len.is_none_or(|l| pos <= l)
}

/// Speed asked by an MPRIS `Rate` write: `None` for 0, negative, NaN or infinite (C6: no
/// pause, no change); otherwise `r` as `f32`, saturated at `f32::MAX` (never infinite),
/// not clamped or snapped (the app's `speed_for` snaps).
pub fn rate_request(r: f64) -> Option<f32> {
    (r.is_finite() && r > 0.0).then(|| r.min(f64::from(f32::MAX)) as f32)
}

/// The `Rate` published for `speed`: on the 0.05 grid in `f64`.
pub fn rate_of(speed: f32) -> f64 {
    (f64::from(speed) * 20.0).round() / 20.0
}

/// True when a relative MPRIS seek of `offset_us` from `pos` reaches the end of the track.
pub fn seek_past_end(pos: Duration, offset_us: i64, len: Option<Duration>) -> bool {
    let Some(l) = len else { return false };
    offset_us > 0 && pos + Duration::from_micros(offset_us as u64) >= l
}

fn track_id(id: u64) -> TrackId {
    TrackId::try_from(format!("/org/khz_player/track/{id}")).unwrap_or(TrackId::NO_TRACK)
}

fn track_metadata(
    id: u64,
    title: String,
    artist: Option<String>,
    album: Option<String>,
    length: Option<Duration>,
    path: &Path,
) -> Metadata {
    let mut b = Metadata::builder().trackid(track_id(id)).title(title);
    if let Some(a) = artist {
        b = b.artist([a]);
    }
    if let Some(a) = album {
        b = b.album(a);
    }
    if let Some(l) = length {
        b = b.length(time(l));
    }
    b.url(file_url(path)).build()
}

/// Metadata after a `Track` or `Art` update of `prev`, and whether Position goes back to 0;
/// `None` for every other update. A `Track` with the current id is a tag refresh: it keeps
/// the cover and Position.
fn apply_update(prev: &Metadata, u: &MprisUpdate) -> Option<(Metadata, bool)> {
    match u {
        MprisUpdate::Track {
            id,
            title,
            artist,
            album,
            length,
            path,
        } => {
            let mut m = track_metadata(
                *id,
                title.clone(),
                artist.clone(),
                album.clone(),
                *length,
                path,
            );
            let same = prev.trackid().is_some() && prev.trackid() == m.trackid();
            if same {
                m.set_art_url(prev.art_url());
            }
            Some((m, !same))
        }
        MprisUpdate::Art(art) => {
            let mut m = prev.clone();
            m.set_art_url(art.as_deref().map(file_url));
            Some((m, false))
        }
        _ => None,
    }
}

/// Where `publish_metadata` reads and writes: the MPRIS player, or a recorder in tests.
pub(crate) trait MetadataSink {
    fn metadata(&self) -> Metadata;
    fn reset_position(&self);
    async fn set_metadata(&self, m: Metadata) -> mpris_server::zbus::Result<()>;
}

impl MetadataSink for Player {
    fn metadata(&self) -> Metadata {
        Player::metadata(self).clone()
    }

    fn reset_position(&self) {
        self.set_position(Time::ZERO);
    }

    async fn set_metadata(&self, m: Metadata) -> mpris_server::zbus::Result<()> {
        Player::set_metadata(self, m).await
    }
}

/// Publishes a `Track` or `Art` update as `apply_update` decides; does nothing for others.
pub(crate) async fn publish_metadata(
    sink: &impl MetadataSink,
    u: &MprisUpdate,
) -> mpris_server::zbus::Result<()> {
    let Some((m, reset)) = apply_update(&sink.metadata(), u) else {
        return Ok(());
    };
    if reset {
        sink.reset_position();
    }
    sink.set_metadata(m).await
}

/// A boxed step of `attempt_all`.
type Step<'a, E> = Pin<Box<dyn Future<Output = Result<(), E>> + 'a>>;

/// Awaits every step in order, then returns the first error.
async fn attempt_all<E>(steps: Vec<Step<'_, E>>) -> Result<(), E> {
    let mut res = Ok(());
    for step in steps {
        let r = step.await;
        res = res.and(r);
    }
    res
}

pub fn start(repaint: egui::Context) -> Mpris {
    let (up_tx, up_rx) = async_channel::unbounded::<MprisUpdate>();
    let (act_tx, act_rx) = crossbeam_channel::unbounded::<MprisAction>();
    let spawned = std::thread::Builder::new()
        .name("mpris".into())
        .spawn(move || {
            if let Err(e) = futures_lite::future::block_on(serve(up_rx, act_tx, repaint)) {
                tracing::warn!("MPRIS unavailable: {e}");
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("spawn mpris: {e}");
    }
    Mpris {
        updates: up_tx,
        actions: act_rx,
    }
}

/// The builder calls `serve` makes; `PlayerBuilder` has no getters, so tests record them.
trait PlayerSetup: Sized {
    fn identity(self, v: &str) -> Self;
    fn desktop_entry(self, v: &str) -> Self;
    fn can_play(self, v: bool) -> Self;
    fn can_pause(self, v: bool) -> Self;
    fn can_go_next(self, v: bool) -> Self;
    fn can_go_previous(self, v: bool) -> Self;
    fn can_seek(self, v: bool) -> Self;
    fn can_raise(self, v: bool) -> Self;
    fn can_quit(self, v: bool) -> Self;
    fn minimum_rate(self, v: f64) -> Self;
    fn maximum_rate(self, v: f64) -> Self;
    fn supported_uri_schemes(self, v: &[&str]) -> Self;
    fn supported_mime_types(self, v: &[&str]) -> Self;
}

impl PlayerSetup for PlayerBuilder {
    fn identity(self, v: &str) -> Self {
        PlayerBuilder::identity(self, v)
    }

    fn desktop_entry(self, v: &str) -> Self {
        PlayerBuilder::desktop_entry(self, v)
    }

    fn can_play(self, v: bool) -> Self {
        PlayerBuilder::can_play(self, v)
    }

    fn can_pause(self, v: bool) -> Self {
        PlayerBuilder::can_pause(self, v)
    }

    fn can_go_next(self, v: bool) -> Self {
        PlayerBuilder::can_go_next(self, v)
    }

    fn can_go_previous(self, v: bool) -> Self {
        PlayerBuilder::can_go_previous(self, v)
    }

    fn can_seek(self, v: bool) -> Self {
        PlayerBuilder::can_seek(self, v)
    }

    fn can_raise(self, v: bool) -> Self {
        PlayerBuilder::can_raise(self, v)
    }

    fn can_quit(self, v: bool) -> Self {
        PlayerBuilder::can_quit(self, v)
    }

    fn minimum_rate(self, v: f64) -> Self {
        PlayerBuilder::minimum_rate(self, v)
    }

    fn maximum_rate(self, v: f64) -> Self {
        PlayerBuilder::maximum_rate(self, v)
    }

    fn supported_uri_schemes(self, v: &[&str]) -> Self {
        PlayerBuilder::supported_uri_schemes(self, v.iter().copied())
    }

    fn supported_mime_types(self, v: &[&str]) -> Self {
        PlayerBuilder::supported_mime_types(self, v.iter().copied())
    }
}

/// The identity and capabilities the player is published with.
fn player_setup<B: PlayerSetup>(b: B) -> B {
    b.identity("khz-player")
        .desktop_entry("khz-player")
        .can_play(false)
        .can_pause(false)
        .can_go_next(false)
        .can_go_previous(false)
        .can_seek(false)
        .minimum_rate(MIN_RATE)
        .maximum_rate(MAX_RATE)
        .can_raise(true)
        .can_quit(true)
        .supported_uri_schemes(&["file"])
        .supported_mime_types(MIME_TYPES)
}

/// Runs `claim` to completion before `build` is first polled: `INSTANCE_NAME` must be owned
/// before `BUS_NAME` appears, because a launch that sees `BUS_NAME` alone takes the legacy
/// path. A failed claim is logged at once, so that a stalled build cannot hide it.
async fn claim_then_build<C, E: std::fmt::Display, B>(
    claim: impl Future<Output = Result<C, E>>,
    build: impl Future<Output = B>,
) -> (Option<C>, B) {
    let claimed = claim
        .await
        .map_err(|e| tracing::warn!("second-launch forwarding unavailable: {e}"))
        .ok();
    let b = build.await;
    (claimed, b)
}

async fn serve(
    updates: async_channel::Receiver<MprisUpdate>,
    actions: Sender<MprisAction>,
    repaint: egui::Context,
) -> mpris_server::zbus::Result<()> {
    let send = move |a: MprisAction| {
        let _ = actions.send(a);
        repaint.request_repaint();
    };
    let (_instance, player) = claim_then_build(
        instance_connection(send.clone()),
        player_setup(Player::builder("khz-player")).build(),
    )
    .await;
    let player = player?;

    {
        let s = send.clone();
        player.connect_play_pause(move |_| s(MprisAction::PlayPause));
        let s = send.clone();
        player.connect_play(move |_| s(MprisAction::Play));
        let s = send.clone();
        player.connect_pause(move |_| s(MprisAction::Pause));
        let s = send.clone();
        player.connect_stop(move |_| s(MprisAction::Stop));
        let s = send.clone();
        player.connect_next(move |_| s(MprisAction::Next));
        let s = send.clone();
        player.connect_previous(move |_| s(MprisAction::Previous));
        let s = send.clone();
        player.connect_seek(move |_, offset| s(MprisAction::Seek(offset.as_micros())));
        let s = send.clone();
        player.connect_set_position(move |p, id, pos| {
            let ok = {
                let m = p.metadata();
                set_position_ok(m.trackid().as_ref(), m.length(), id, pos)
            };
            if ok {
                s(MprisAction::SetPosition(pos.as_micros()));
            }
        });
        let s = send.clone();
        player.connect_set_volume(move |_, v| s(MprisAction::Volume(v)));
        let s = send.clone();
        player.connect_set_rate(move |_, r| s(MprisAction::SetRate(r)));
        let s = send.clone();
        player.connect_set_shuffle(move |_, v| s(MprisAction::Shuffle(v)));
        let s = send.clone();
        player.connect_set_loop_status(move |_, l| s(MprisAction::Repeat(repeat_from(l))));
        let s = send.clone();
        player.connect_raise(move |_| s(MprisAction::Raise));
        let s = send.clone();
        player.connect_quit(move |_| s(MprisAction::Quit));
        let s = send;
        player.connect_open_uri(move |_, uri| s(MprisAction::OpenUri(uri.to_string())));
    }

    let update_loop = async {
        let mut notify_conn: Option<mpris_server::zbus::Connection> = None;
        let mut notify_id: u32 = 0;
        let mut bus_failing = false;
        let mut notify_failing = false;
        while let Ok(u) = updates.recv().await {
            // Notify and Position make no call on the MPRIS bus: they leave its streak alone.
            let bus_call = !matches!(u, MprisUpdate::Notify { .. } | MprisUpdate::Position(_));
            let r = match u {
                MprisUpdate::Status(s) => {
                    player
                        .set_playback_status(match s {
                            PlayerState::Playing => PlaybackStatus::Playing,
                            PlayerState::Paused => PlaybackStatus::Paused,
                            PlayerState::Stopped => PlaybackStatus::Stopped,
                        })
                        .await
                }
                MprisUpdate::Track { .. } | MprisUpdate::Art(_) => {
                    publish_metadata(&player, &u).await
                }
                MprisUpdate::Notify {
                    summary,
                    body,
                    icon,
                } => {
                    let mut res: Result<(), String> = Ok(());
                    if notify_conn.is_none() {
                        match mpris_server::zbus::connection::Builder::session() {
                            Ok(b) => match b.method_timeout(NOTIFY_TIMEOUT).build().await {
                                Ok(c) => notify_conn = Some(c),
                                Err(e) => res = Err(e.to_string()),
                            },
                            Err(e) => res = Err(e.to_string()),
                        }
                    }
                    if let Some(conn) = &notify_conn {
                        match notify(conn, notify_id, &summary, &body, icon.as_deref()).await {
                            Ok(id) => notify_id = id,
                            Err(e) => {
                                // The bus may have restarted: reconnect next time.
                                notify_conn = None;
                                res = Err(e.to_string());
                            }
                        }
                    }
                    if let Err(e) = res {
                        if starts_failing(&mut notify_failing, false) {
                            tracing::warn!("desktop notification failed: {e}");
                        } else {
                            tracing::debug!("desktop notification failed: {e}");
                        }
                    } else {
                        notify_failing = false;
                    }
                    Ok(())
                }
                MprisUpdate::Position(p) => {
                    player.set_position(time(p));
                    Ok(())
                }
                MprisUpdate::Seeked(p) => {
                    player.set_position(time(p));
                    player.seeked(time(p)).await
                }
                MprisUpdate::Volume(v) => player.set_volume(v).await,
                MprisUpdate::Rate(r) => player.set_rate(r).await,
                MprisUpdate::Shuffle(v) => player.set_shuffle(v).await,
                MprisUpdate::Repeat(r) => player.set_loop_status(loop_status(r)).await,
                MprisUpdate::Caps(c) => {
                    attempt_all(vec![
                        Box::pin(player.set_can_play(c.play)),
                        Box::pin(player.set_can_pause(c.play)),
                        Box::pin(player.set_can_seek(c.seek)),
                        Box::pin(player.set_can_go_next(c.next)),
                        Box::pin(player.set_can_go_previous(c.prev)),
                    ])
                    .await
                }
            };
            if let Err(e) = &r {
                if bus_streak(&mut bus_failing, bus_call.then_some(false)) {
                    tracing::warn!("MPRIS update failed, media controls may be stale: {e}");
                } else {
                    tracing::debug!("MPRIS update failed: {e}");
                }
            } else {
                bus_streak(&mut bus_failing, bus_call.then_some(true));
            }
        }
    };
    futures_lite::future::zip(player.run(), update_loop).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::library::formats::FORMATS;

    fn tid(n: u64) -> TrackId {
        track_id(n)
    }

    #[test]
    fn instance_open_sends_forward_then_raise() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let inst = Instance {
            send: Box::new(move |a| {
                let _ = tx.send(a);
            }),
        };
        let u1 = "file:///m/a.mp3".to_string();
        let u2 = "file:///m/b.mp3".to_string();
        inst.open(vec![u1.clone(), u2.clone()]);
        drop(inst);
        let got: Vec<MprisAction> = rx.iter().collect();
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(
            matches!(&got[0], MprisAction::Forward(v) if *v == [u1, u2]),
            "{got:?}"
        );
        assert!(matches!(got[1], MprisAction::Raise), "{got:?}");
    }

    #[derive(Default)]
    struct SetupLog(Vec<(&'static str, String)>);

    impl SetupLog {
        fn log(mut self, name: &'static str, v: impl std::fmt::Debug) -> Self {
            self.0.push((name, format!("{v:?}")));
            self
        }
    }

    impl PlayerSetup for SetupLog {
        fn identity(self, v: &str) -> Self {
            self.log("identity", v)
        }

        fn desktop_entry(self, v: &str) -> Self {
            self.log("desktop_entry", v)
        }

        fn can_play(self, v: bool) -> Self {
            self.log("can_play", v)
        }

        fn can_pause(self, v: bool) -> Self {
            self.log("can_pause", v)
        }

        fn can_go_next(self, v: bool) -> Self {
            self.log("can_go_next", v)
        }

        fn can_go_previous(self, v: bool) -> Self {
            self.log("can_go_previous", v)
        }

        fn can_seek(self, v: bool) -> Self {
            self.log("can_seek", v)
        }

        fn can_raise(self, v: bool) -> Self {
            self.log("can_raise", v)
        }

        fn can_quit(self, v: bool) -> Self {
            self.log("can_quit", v)
        }

        fn minimum_rate(self, v: f64) -> Self {
            self.log("minimum_rate", v)
        }

        fn maximum_rate(self, v: f64) -> Self {
            self.log("maximum_rate", v)
        }

        fn supported_uri_schemes(self, v: &[&str]) -> Self {
            self.log("supported_uri_schemes", v)
        }

        fn supported_mime_types(self, v: &[&str]) -> Self {
            self.log("supported_mime_types", v)
        }
    }

    #[test]
    fn player_setup_publishes_bounds_and_caps() {
        assert_eq!(MIN_RATE, 0.5);
        assert_eq!(MAX_RATE, 2.0);
        let log = player_setup(SetupLog::default()).0;
        let name = format!("{:?}", "khz-player");
        let want = [
            ("identity", name.clone()),
            ("desktop_entry", name),
            ("can_play", "false".into()),
            ("can_pause", "false".into()),
            ("can_go_next", "false".into()),
            ("can_go_previous", "false".into()),
            ("can_seek", "false".into()),
            ("minimum_rate", "0.5".into()),
            ("maximum_rate", "2.0".into()),
            ("can_raise", "true".into()),
            ("can_quit", "true".into()),
            ("supported_uri_schemes", format!("{:?}", ["file"])),
            ("supported_mime_types", format!("{MIME_TYPES:?}")),
        ];
        assert_eq!(log.len(), want.len(), "{log:?}");
        for (method, value) in want {
            let got: Vec<&str> = log
                .iter()
                .filter(|(m, _)| *m == method)
                .map(|(_, v)| v.as_str())
                .collect();
            assert_eq!(got, [value.as_str()], "{method}");
        }
    }

    #[test]
    fn claim_finishes_before_build_starts() {
        use futures_lite::future::{block_on, yield_now};
        let log = std::cell::RefCell::new(Vec::new());
        block_on(claim_then_build(
            async {
                yield_now().await;
                log.borrow_mut().push("claim");
                Ok::<(), &str>(())
            },
            async { log.borrow_mut().push("build") },
        ));
        assert_eq!(*log.borrow(), ["claim", "build"]);
    }

    #[test]
    fn claim_failure_is_warned_while_build_is_pending() {
        use futures_lite::future::{block_on, pending, poll_once};
        use std::sync::{Arc, Mutex};

        #[derive(Clone, Default)]
        struct Buf(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for Buf {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let buf = Buf::default();
        let writer = buf.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            let both = claim_then_build(async { Err::<(), _>("name taken") }, pending::<()>());
            assert!(block_on(poll_once(both)).is_none());
        });
        let log = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        assert!(
            log.contains("second-launch forwarding unavailable: name taken"),
            "{log:?}"
        );
    }

    #[test]
    fn forward_route_prefers_instance() {
        assert_eq!(forward_route(true, true), Some(Route::Open));
        assert_eq!(forward_route(true, false), Some(Route::Open));
        assert_eq!(forward_route(false, true), Some(Route::Legacy));
        assert_eq!(forward_route(false, false), None);
    }

    #[test]
    fn service_unknown_only() {
        use mpris_server::zbus::{Error, fdo};
        assert!(service_unknown(&Error::FDO(Box::new(
            fdo::Error::ServiceUnknown("x".into())
        ))));
        assert!(!service_unknown(&Error::FDO(Box::new(fdo::Error::Failed(
            "x".into()
        )))));
        assert!(!service_unknown(&Error::Failure("x".into())));
    }

    #[test]
    fn should_notify_only_when_enabled_and_unfocused() {
        assert!(should_notify(true, Some(false)));
        assert!(!should_notify(true, Some(true)));
        assert!(!should_notify(true, None));
        assert!(!should_notify(false, Some(false)));
    }

    #[test]
    fn notify_hints_carry_cover_url() {
        use mpris_server::zbus::zvariant::Value;
        let hints = notify_hints(Some(Path::new("/m/a b/cover.jpg")));
        assert_eq!(hints.len(), 1);
        assert_eq!(
            hints["image-path"],
            Value::from("file:///m/a%20b/cover.jpg".to_string())
        );
        assert!(notify_hints(None).is_empty());
        assert_eq!(NOTIFY_APP_ICON, "khz-player");
    }

    #[test]
    fn notify_body_escapes_and_joins() {
        assert_eq!(notify_body(Some("A&B"), Some("<X>")), "A&amp;B — &lt;X&gt;");
        assert_eq!(notify_body(Some("A"), None), "A");
        assert_eq!(notify_body(None, Some("B")), "B");
        assert_eq!(notify_body(Some(""), None), "");
        assert_eq!(notify_body(None, None), "");
    }

    #[test]
    fn track_refresh_keeps_art_and_position() {
        let track = |id, title: &str| MprisUpdate::Track {
            id,
            title: title.into(),
            artist: None,
            album: None,
            length: None,
            path: PathBuf::from("/m/a.mp3"),
        };
        let cover = Path::new("/c/x.jpg");
        let mut m = Metadata::new();
        let mut fold = |u: MprisUpdate| {
            let (next, reset) = apply_update(&m, &u).expect("metadata update");
            m = next;
            (m.clone(), reset)
        };
        let (first, reset) = fold(track(1, "a"));
        assert!(reset);
        assert_eq!(first.art_url(), None);
        let (_, reset) = fold(MprisUpdate::Art(Some(cover.into())));
        assert!(!reset);
        let (refreshed, reset) = fold(track(1, "b"));
        assert_eq!(refreshed.art_url(), Some(file_url(cover)));
        assert_eq!(refreshed.title(), Some("b"));
        assert!(!reset);
        let (next, reset) = fold(track(2, "c"));
        assert_eq!(next.art_url(), None);
        assert!(reset);
        assert!(apply_update(&next, &MprisUpdate::Status(PlayerState::Playing)).is_none());
    }

    #[test]
    fn caps_setters_all_attempted() {
        let calls = std::cell::Cell::new(0u32);
        let step = |r: Result<(), u32>| -> Step<'_, u32> {
            let calls = &calls;
            Box::pin(async move {
                calls.set(calls.get() + 1);
                r
            })
        };
        let steps = vec![
            step(Ok(())),
            step(Err(2)),
            step(Ok(())),
            step(Err(4)),
            step(Ok(())),
        ];
        assert_eq!(futures_lite::future::block_on(attempt_all(steps)), Err(2));
        assert_eq!(calls.get(), 5);
    }

    #[test]
    fn file_url_percent_encodes() {
        assert_eq!(
            file_url(Path::new("/m/a b/Кино #1%.mp3")),
            "file:///m/a%20b/%D0%9A%D0%B8%D0%BD%D0%BE%20%231%25.mp3"
        );
    }

    #[test]
    fn file_url_encodes_non_utf8_bytes() {
        let p = Path::new(std::ffi::OsStr::from_bytes(b"/m/\xFF.mp3"));
        assert_eq!(file_url(p), "file:///m/%FF.mp3");
    }

    #[test]
    fn file_url_round_trips() {
        for p in ["/m/a b/Кино #1%.mp3", "/a/%25 b.mp3"] {
            assert_eq!(
                path_from_file_url(&file_url(Path::new(p))),
                Some(PathBuf::from(p))
            );
        }
        let raw = Path::new(std::ffi::OsStr::from_bytes(b"/m/\xFF.mp3"));
        assert_eq!(path_from_file_url(&file_url(raw)).as_deref(), Some(raw));
    }

    #[test]
    fn path_from_localhost_url() {
        assert_eq!(
            path_from_file_url("file://localhost/a/b.mp3"),
            Some(PathBuf::from("/a/b.mp3"))
        );
    }

    #[test]
    fn path_from_url_rejects_remote_and_relative() {
        for u in [
            "http://x/a.mp3",
            "file://host/a.mp3",
            "file://a.mp3",
            "file:///a%2",
        ] {
            assert_eq!(path_from_file_url(u), None, "{u}");
        }
    }

    #[test]
    fn repeat_round_trips_through_loop_status() {
        assert_eq!(loop_status(Repeat::Off), LoopStatus::None);
        assert_eq!(loop_status(Repeat::All), LoopStatus::Playlist);
        assert_eq!(loop_status(Repeat::One), LoopStatus::Track);
        for r in [Repeat::Off, Repeat::All, Repeat::One] {
            assert_eq!(repeat_from(loop_status(r)), r);
        }
    }

    #[test]
    fn set_position_checks_id_and_range() {
        let cur = tid(1);
        let len = Some(Time::from_secs(10));
        let ok = |req: &TrackId, cur: Option<&TrackId>, pos: i64| {
            set_position_ok(cur, len, req, Time::from_micros(pos))
        };
        assert!(ok(&cur, Some(&cur), 5_000_000));
        assert!(ok(&cur, Some(&cur), 0));
        assert!(ok(&cur, Some(&cur), 10_000_000));
        assert!(!ok(&tid(2), Some(&cur), 5_000_000));
        assert!(!ok(&cur, Some(&cur), -1));
        assert!(!ok(&cur, Some(&cur), 10_000_001));
        assert!(!ok(&cur, None, 5_000_000));
    }

    #[test]
    fn seek_past_end_cases() {
        let s = Duration::from_secs;
        let len = Some(s(10));
        assert!(seek_past_end(s(8), 2_000_000, len));
        assert!(seek_past_end(s(8), 5_000_000, len));
        assert!(!seek_past_end(s(8), 1_000_000, len));
        assert!(!seek_past_end(s(8), -5_000_000, len));
        assert!(!seek_past_end(s(8), 5_000_000, None));
    }

    #[test]
    fn forward_url_maps_relative_to_cwd() {
        let cwd = Path::new("/home/u");
        assert_eq!(
            forward_url(Path::new("a b.mp3"), cwd),
            "file:///home/u/a%20b.mp3"
        );
        assert_eq!(
            forward_url(Path::new("./x/a.mp3"), cwd),
            "file:///home/u/x/a.mp3"
        );
    }

    #[test]
    fn forward_url_expands_tilde() {
        let home = directories::BaseDirs::new()
            .unwrap()
            .home_dir()
            .to_path_buf();
        assert_eq!(
            path_from_file_url(&forward_url(Path::new("~/a b.mp3"), Path::new("/cwd"))),
            Some(home.join("a b.mp3"))
        );
    }

    #[test]
    fn time_saturates() {
        assert_eq!(time(Duration::MAX), Time::MAX);
        assert_eq!(time(Duration::from_micros(i64::MAX as u64 + 1)), Time::MAX);
    }

    #[test]
    fn starts_failing_edges() {
        let mut f = false;
        assert!(starts_failing(&mut f, false));
        assert!(!starts_failing(&mut f, false));
        assert!(!starts_failing(&mut f, true));
        assert!(!f);
        assert!(starts_failing(&mut f, false));
    }

    #[test]
    fn bus_streak_ignores_updates_without_bus_call() {
        let mut f = false;
        assert!(bus_streak(&mut f, Some(false)));
        assert!(!bus_streak(&mut f, None));
        assert!(f, "no-bus update must not end the streak");
        assert!(!bus_streak(&mut f, Some(false)));
        assert!(!bus_streak(&mut f, Some(true)));
        assert!(bus_streak(&mut f, Some(false)));
    }

    #[test]
    fn desktop_mime_types_match_mpris() {
        let line = include_str!("../khz-player.desktop")
            .lines()
            .find(|l| l.starts_with("MimeType="))
            .unwrap();
        assert_eq!(line, format!("MimeType={};", MIME_TYPES.join(";")));
    }

    #[test]
    fn mime_types_are_those_of_the_formats_and_playlists() {
        let listed: BTreeSet<&str> = MIME_TYPES.iter().copied().collect();
        assert_eq!(listed.len(), MIME_TYPES.len(), "a type is listed twice");
        let expected: BTreeSet<&str> = FORMATS
            .iter()
            .flat_map(|f| f.mime.iter().copied())
            .chain(["audio/x-mpegurl", "audio/mpegurl"])
            .collect();
        assert_eq!(listed, expected);
    }

    /// The types of the shared MIME database, as literals: a type dropped from its row, the list
    /// and the desktop file together passes the comparisons above.
    #[test]
    fn each_extension_has_the_type_of_the_mime_database() {
        for (ext, mime) in [
            ("webm", "video/webm"),
            ("mp4", "video/mp4"),
            ("opus", "audio/x-opus+ogg"),
            ("oga", "audio/x-vorbis+ogg"),
            ("oga", "audio/x-opus+ogg"),
            ("mka", "audio/matroska"),
            ("wav", "audio/vnd.wave"),
            ("mp2", "audio/mp2"),
            ("aifc", "audio/x-aifc"),
        ] {
            let row = FORMATS.iter().find(|f| f.ext == ext).expect(ext);
            assert!(row.mime.contains(&mime), "{ext}: {mime}");
        }
        for f in FORMATS.iter().filter(|f| f.scanned) {
            assert!(!f.mime.is_empty(), "{}", f.ext);
        }
    }

    #[test]
    fn no_mime_type_of_0_9_1_is_gone() {
        for mime in [
            "audio/mpeg",
            "audio/mp2",
            "audio/flac",
            "audio/x-flac",
            "audio/ogg",
            "audio/x-vorbis+ogg",
            "audio/mp4",
            "audio/aac",
            "audio/x-m4a",
            "audio/x-aiff",
            "audio/x-aifc",
            "audio/x-wav",
            "audio/x-mpegurl",
            "audio/mpegurl",
        ] {
            assert!(MIME_TYPES.contains(&mime), "{mime}");
        }
    }

    #[test]
    fn forward_url_keeps_absolute() {
        assert_eq!(
            forward_url(Path::new("/m/a.mp3"), Path::new("/home/u")),
            "file:///m/a.mp3"
        );
    }

    #[test]
    fn track_metadata_without_artist_and_length() {
        let m = track_metadata(7, "t".into(), None, None, None, Path::new("/m/a.mp3"));
        assert_eq!(m.title(), Some("t"));
        assert_eq!(m.artist(), None);
        assert_eq!(m.album(), None);
        assert_eq!(m.length(), None);
        assert_eq!(m.url(), Some("file:///m/a.mp3".to_string()));
        assert_eq!(m.trackid(), Some(track_id(7)));
    }

    #[test]
    fn track_metadata_with_all_fields() {
        let m = track_metadata(
            1,
            "t".into(),
            Some("A".into()),
            Some("B".into()),
            Some(Duration::from_secs(3)),
            Path::new("/m/a.mp3"),
        );
        assert_eq!(m.artist(), Some(vec!["A".to_string()]));
        assert_eq!(m.album(), Some("B"));
        assert_eq!(m.length(), Some(Time::from_micros(3_000_000)));
        let m = track_metadata(
            1,
            "t".into(),
            None,
            None,
            Some(Duration::from_millis(3250)),
            Path::new("/m/a.mp3"),
        );
        assert_eq!(m.length(), Some(Time::from_micros(3_250_000)));
    }

    #[test]
    fn time_is_microseconds() {
        assert_eq!(
            time(Duration::from_millis(1500)),
            Time::from_micros(1_500_000)
        );
        assert_eq!(time(Duration::from_micros(1)), Time::from_micros(1));
        assert_eq!(
            time(Duration::from_secs(3 * 3600)),
            Time::from_micros(10_800_000_000)
        );
    }

    #[test]
    fn set_position_bounds_in_micros() {
        let m = track_metadata(
            4,
            "t".into(),
            None,
            None,
            Some(Duration::from_secs(3)),
            Path::new("/m/a.mp3"),
        );
        let ok = |us| {
            set_position_ok(
                m.trackid().as_ref(),
                m.length(),
                &track_id(4),
                Time::from_micros(us),
            )
        };
        assert!(ok(3_000_000));
        assert!(!ok(3_000_001));
    }

    #[test]
    fn seek_past_end_in_micros() {
        let len = Some(Duration::from_secs(3));
        assert!(seek_past_end(Duration::from_secs(2), 1_000_000, len));
        assert!(!seek_past_end(Duration::from_secs(2), 999_999, len));
    }

    #[test]
    fn rate_request_filters() {
        assert_eq!(rate_request(1.27), Some(1.27f32));
        assert_eq!(rate_request(2.0), Some(2.0));
        assert_eq!(rate_request(1e300), Some(f32::MAX));
        for r in [0.0, -0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(rate_request(r), None, "accepted {r}");
        }
    }

    #[test]
    fn rate_of_is_on_the_grid() {
        for k in 10..=40 {
            assert_eq!(rate_of(k as f32 / 20.0), f64::from(k) / 20.0, "k = {k}");
        }
    }
}
