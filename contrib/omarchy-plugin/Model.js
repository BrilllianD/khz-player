// Decisions for the khz-player Omarchy plugin. Plain functions so the QML and
// node both load the same file: no .pragma library, exported at the tail.

var IDENTITY = "khz-player"

// Qt::Key values for the panel's key table.
var Key = {
  Escape: 0x01000000,
  Unknown: 0x01ffffff,
  Space: 0x20,
  Left: 0x01000012,
  Up: 0x01000013,
  Right: 0x01000014,
  Down: 0x01000015,
  Backspace: 0x01000003,
  Plus: 0x2b,
  Minus: 0x2d,
  Equal: 0x3d,
  B: 0x42,
  C: 0x43,
  R: 0x52,
  S: 0x53,
  V: 0x56,
  X: 0x58,
  Z: 0x5a,
  BracketLeft: 0x5b,
  BracketRight: 0x5d
}

// X11 key codes (evdev plus 8) of the letter and bracket keys of the table of a US keyboard,
// for layouts that type no Latin character there.
var ScanKey = {
  52: Key.Z,
  53: Key.X,
  54: Key.C,
  55: Key.V,
  56: Key.B,
  34: Key.BracketLeft,
  35: Key.BracketRight,
  39: Key.S,
  27: Key.R
}

// Qt modifier flags.
var Mod = {
  Shift: 0x02000000,
  Control: 0x04000000,
  Alt: 0x08000000,
  Meta: 0x10000000
}

// playerctld re-publishes another player's name; acting through it would mean
// acting on whichever player it follows.
function isProxyPlayer(player) {
  var dbusName = String(player && player.dbusName || "").toLowerCase()
  var desktopEntry = String(player && player.desktopEntry || "").toLowerCase()
  return dbusName.indexOf("playerctld") !== -1 || desktopEntry === "playerctld"
}

// The one khz-player player, or null. Never falls back to another player.
// Mpris.players.values is not a JS array, so a list is anything with a numeric
// length; Array.isArray must not be used. The argument is tested first: an
// array has a `values` method of its own.
function pickPlayer(players) {
  var list = null
  if (players && typeof players.length === "number") list = players
  else if (players && players.values && typeof players.values.length === "number") list = players.values
  if (!list) return null
  for (var i = 0; i < list.length; i++) {
    var player = list[i]
    if (!player) continue
    if (String(player.identity) === IDENTITY && !isProxyPlayer(player)) return player
  }
  return null
}

// Quickshell's MprisLoopState values.
var LoopState = { None: 0, Track: 1, Playlist: 2 }

// The repeat mode after `state`, in the order of the window: off, all, one, off.
// An unknown state turns repeat off.
function nextLoopState(state) {
  if (state === LoopState.None) return LoopState.Playlist
  if (state === LoopState.Playlist) return LoopState.Track
  return LoopState.None
}

// Whether a held key does this action once only. The rule is that of the
// window, Action::repeats in src/shortcuts.rs: only seek and volume repeat.
function oncePerPress(action) {
  return action !== "seek" && action !== "volume"
}

// {action, value} for a panel key press, or null. Ctrl, Alt and Meta reject so
// khz-player's own Ctrl/Alt bindings never fire from the panel; Shift is
// tolerated because some layouts need it for the bracket keys, except with
// Backspace: in the window that changes the speed mode, which MPRIS cannot carry. Latin layouts act
// by letter, others by place: a key with no value, or one from 0x80 to 0x10ffff,
// counts as the US key with its scan code.
function keyAction(key, modifiers, scanCode) {
  var m = Number(modifiers) || 0
  if (m & (Mod.Control | Mod.Alt | Mod.Meta)) return null
  var k = Number(key)
  if (k === 0 || k === Key.Unknown || (k >= 0x80 && k <= 0x10ffff)) k = ScanKey[scanCode]
  switch (k) {
    case Key.Z: return { action: "previous" }
    case Key.X: return { action: "play" }
    case Key.C: return { action: "pauseToggle" }
    case Key.V: return { action: "stop" }
    case Key.B: return { action: "next" }
    case Key.Space: return { action: "togglePlaying" }
    case Key.Left: return { action: "seek", value: -5 }
    case Key.Right: return { action: "seek", value: 5 }
    case Key.Up:
    case Key.Plus:
    case Key.Equal: return { action: "volume", value: 0.02 }
    case Key.Down:
    case Key.Minus: return { action: "volume", value: -0.02 }
    case Key.BracketRight: return { action: "rate", value: 1 }
    case Key.BracketLeft: return { action: "rate", value: -1 }
    case Key.S: return { action: "shuffle" }
    case Key.R: return { action: "repeat" }
    case Key.Backspace: return m & Mod.Shift ? null : { action: "rateReset" }
    case Key.Escape: return { action: "close" }
    default: return null
  }
}

// Quickshell's MprisPlaybackState values.
var PlaybackState = { Stopped: 0, Playing: 1, Paused: 2 }

// "play", "pause", "restart" or null (send nothing) for the actions "play" (X)
// and "pauseToggle" (C), so that both act as in the khz-player window. X while
// playing must not call play(): Quickshell drops it when the player is already
// playing, so the track is restarted by setting its position. A track that
// cannot seek is left playing.
function transportCall(action, player) {
  var state = player.playbackState
  if (action === "play") {
    if (state !== PlaybackState.Playing) return "play"
    return player.canSeek ? "restart" : null
  }
  if (state === PlaybackState.Playing) return "pause"
  return state === PlaybackState.Paused ? "play" : null
}

function two(value) {
  return value < 10 ? "0" + value : String(value)
}

// "m:ss", or "h:mm:ss" from one hour. Anything not a finite non-negative
// number reads as zero.
function formatTime(seconds) {
  var total = Number(seconds)
  if (!isFinite(total) || total < 0) total = 0
  total = Math.floor(total)
  var hours = Math.floor(total / 3600)
  var minutes = Math.floor((total % 3600) / 60)
  var rest = total % 60
  if (hours > 0) return hours + ":" + two(minutes) + ":" + two(rest)
  return minutes + ":" + two(rest)
}

// The bar title, cut to maxChars code points. Plain text in, plain text out:
// markup is never interpreted or escaped here.
function barLabel(title, maxChars) {
  if (title === null || title === undefined) return ""
  var points = Array.from(String(title).trim())
  var limit = Number(maxChars)
  if (!isFinite(limit) || limit <= 0 || points.length <= limit) return points.join("")
  return points.slice(0, limit - 1).join("") + "…"
}

// Only local art is displayed; a remote URL is never fetched.
function artSource(url) {
  if (url === null || url === undefined) return ""
  var text = String(url)
  return text.indexOf("file://") === 0 ? text : ""
}

// New volume after one step, clamped to 0..1 and rounded to 0.01, or null when
// the current volume is not a finite number.
function volumeStep(volume, delta) {
  var current = Number(volume)
  if (!isFinite(current)) return null
  var next = current + (Number(delta) || 0)
  next = Math.max(0, Math.min(1, next))
  return Math.round(next * 100) / 100
}

// New playback rate after `steps` of 0.05, clamped to the player's advertised
// range and snapped to 0.05, or null when the player has no adjustable rate or
// the value would not change.
function rateStep(rate, steps, minRate, maxRate) {
  var lo = Math.max(0.5, minRate)
  var hi = Math.min(2.0, maxRate)
  if (!(hi > lo)) return null
  var current = Number(rate)
  if (!isFinite(current)) current = 1.0
  var x = Math.round((current + (Number(steps) || 0) * 0.05) * 20) / 20
  x = Math.max(lo, Math.min(hi, x))
  if (Math.abs(x - current) < 1e-9) return null
  return x
}

// A seek target inside the track. A non-finite length has no usable upper
// bound, so only the lower bound applies and the result stays finite.
function clampPosition(seconds, length) {
  var value = Number(seconds)
  if (!isFinite(value)) return 0
  var max = Number(length)
  if (!isFinite(max)) return Math.max(0, value)
  return Math.max(0, Math.min(max, value))
}

if (typeof module !== "undefined") module.exports = {
  IDENTITY: IDENTITY,
  Key: Key,
  ScanKey: ScanKey,
  Mod: Mod,
  isProxyPlayer: isProxyPlayer,
  pickPlayer: pickPlayer,
  keyAction: keyAction,
  LoopState: LoopState,
  nextLoopState: nextLoopState,
  oncePerPress: oncePerPress,
  PlaybackState: PlaybackState,
  transportCall: transportCall,
  formatTime: formatTime,
  barLabel: barLabel,
  artSource: artSource,
  volumeStep: volumeStep,
  rateStep: rateStep,
  clampPosition: clampPosition
}