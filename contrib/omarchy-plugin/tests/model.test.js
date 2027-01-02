// Pins the Omarchy plugin to khz-player alone: the player pick, the panel key
// map, the text helpers and the plain-text sinks in the QML. Run with
// `node --test contrib/omarchy-plugin/tests/`.

"use strict"

const test = require("node:test")
const assert = require("node:assert/strict")
const fs = require("node:fs")
const path = require("node:path")

const Model = require("../Model.js")

const pluginDir = path.join(__dirname, "..")
const qml = {
  "BarWidget.qml": fs.readFileSync(path.join(pluginDir, "BarWidget.qml"), "utf8"),
  "Panel.qml": fs.readFileSync(path.join(pluginDir, "Panel.qml"), "utf8")
}

const firefoxPlaying = { identity: "Mozilla Firefox", isPlaying: true }
const khzPaused = { identity: "khz-player", isPlaying: false }

// Stands for Quickshell's V4Sequence: indexes and length, but not a JS array.
function qmlList(items) {
  const list = Object.create(Array.prototype)
  items.forEach((item, i) => { list[i] = item })
  list.length = items.length
  return list
}

// --- pickPlayer -----------------------------------------------------------

test("pickPlayer gives null for an empty or missing player list", () => {
  assert.equal(Model.pickPlayer([]), null)
  assert.equal(Model.pickPlayer(null), null)
  assert.equal(Model.pickPlayer(undefined), null)
})

test("pickPlayer never falls back to another player", () => {
  assert.equal(Model.pickPlayer([firefoxPlaying]), null)
})

test("pickPlayer takes the khz-player from an array and from Mpris.players", () => {
  assert.equal(Model.pickPlayer([firefoxPlaying, khzPaused]), khzPaused)
  assert.equal(Model.pickPlayer({ values: [firefoxPlaying, khzPaused] }), khzPaused)
})

test("pickPlayer reads a QML list that is not a JS array", () => {
  assert.equal(Array.isArray(qmlList([khzPaused])), false)
  assert.equal(Model.pickPlayer({ values: qmlList([firefoxPlaying, khzPaused]) }), khzPaused)
  assert.equal(Model.pickPlayer(qmlList([firefoxPlaying, khzPaused])), khzPaused)
})

test("pickPlayer ignores the playerctld proxy", () => {
  const proxy = { identity: "khz-player", dbusName: "org.mpris.MediaPlayer2.playerctld" }
  assert.equal(Model.pickPlayer([proxy]), null)
  assert.equal(Model.pickPlayer([proxy, khzPaused]), khzPaused)
})

test("pickPlayer matches the identity exactly", () => {
  assert.equal(Model.pickPlayer([{ identity: "KHZ-Player" }]), null)
})

test("khz-player is found at any place in a live list", () => {
  const proxy = {
    identity: "khz-player",
    desktopEntry: "khz-player",
    dbusName: "org.mpris.MediaPlayer2.playerctld",
    isPlaying: true
  }
  const orders = {
    "proxy first": [proxy, firefoxPlaying, khzPaused],
    "khz-player first": [khzPaused, proxy, firefoxPlaying],
    "empty slot first": [null, khzPaused]
  }
  for (const [name, items] of Object.entries(orders)) {
    assert.equal(Model.pickPlayer({ values: qmlList(items) }), khzPaused, name)
  }
})

test("without khz-player nothing is picked from a live list", () => {
  const proxy = { identity: "khz-player", dbusName: "org.mpris.MediaPlayer2.playerctld" }
  for (const items of [[], [firefoxPlaying], [proxy], [proxy, firefoxPlaying]]) {
    const names = JSON.stringify(items.map((p) => p.dbusName || p.identity))
    assert.equal(Model.pickPlayer({ values: qmlList(items) }), null, names)
  }
  assert.equal(Model.pickPlayer({}), null)
})

test("the widget shows and the panel drives only the picked player", () => {
  assert.match(qml["BarWidget.qml"], /^\s*visible: player !== null$/m)
  assert.deepEqual(qml["Panel.qml"].match(/\bproperty var player\b.*$/gm),
    ["property var player: hostWidget ? hostWidget.player : null"])
})

// --- keyAction ------------------------------------------------------------

test("keyAction maps every row of the key table", () => {
  const table = [
    [Model.Key.Z, { action: "previous" }],
    [Model.Key.X, { action: "play" }],
    [Model.Key.C, { action: "pauseToggle" }],
    [Model.Key.V, { action: "stop" }],
    [Model.Key.B, { action: "next" }],
    [Model.Key.Space, { action: "togglePlaying" }],
    [Model.Key.Left, { action: "seek", value: -5 }],
    [Model.Key.Right, { action: "seek", value: 5 }],
    [Model.Key.Up, { action: "volume", value: 0.02 }],
    [Model.Key.Down, { action: "volume", value: -0.02 }],
    [Model.Key.BracketRight, { action: "rate", value: 1 }],
    [Model.Key.BracketLeft, { action: "rate", value: -1 }],
    [Model.Key.Escape, { action: "close" }],
    [Model.Key.S, { action: "shuffle" }],
    [Model.Key.R, { action: "repeat" }],
    [Model.Key.Backspace, { action: "rateReset" }],
    [Model.Key.Plus, { action: "volume", value: 0.02 }],
    [Model.Key.Equal, { action: "volume", value: 0.02 }],
    [Model.Key.Minus, { action: "volume", value: -0.02 }]
  ]
  for (const [key, expected] of table) {
    assert.deepEqual(Model.keyAction(key, 0), expected, `key 0x${key.toString(16)}`)
  }
})

test("keyAction takes the new keys in ru, de and on the keypad", () => {
  const table = [
    ["ru S", 0x42b, 0, 39, { action: "shuffle" }],
    ["ru R", 0x41a, 0, 27, { action: "repeat" }],
    ["de +", 0x2b, 0, 35, { action: "volume", value: 0.02 }],
    ["keypad +", 0x2b, 0x20000000, 86, { action: "volume", value: 0.02 }]
  ]
  for (const [name, key, modifiers, scan, expected] of table) {
    assert.deepEqual(Model.keyAction(key, modifiers, scan), expected, name)
  }
})

test("keyAction gives null for Shift+Backspace", () => {
  assert.equal(Model.keyAction(Model.Key.Backspace, Model.Mod.Shift, 22), null)
})

test("nextLoopState steps off, all, one, off", () => {
  const { None, Track, Playlist } = Model.LoopState
  assert.deepEqual([None, Track, Playlist], [0, 1, 2])
  assert.equal(Model.nextLoopState(None), Playlist)
  assert.equal(Model.nextLoopState(Playlist), Track)
  assert.equal(Model.nextLoopState(Track), None)
  assert.equal(Model.nextLoopState(undefined), None)
})

test("only seek and volume repeat while a key is held", () => {
  const once = [
    "previous", "play", "pauseToggle", "stop", "next", "togglePlaying",
    "rate", "shuffle", "repeat", "rateReset", "close"
  ]
  for (const action of once) assert.equal(Model.oncePerPress(action), true, action)
  for (const action of ["seek", "volume"]) assert.equal(Model.oncePerPress(action), false, action)
})

test("keyAction tolerates Shift", () => {
  assert.deepEqual(Model.keyAction(Model.Key.Z, 0x02000000), { action: "previous" })
})

test("keyAction rejects Ctrl, Alt and Meta", () => {
  assert.equal(Model.keyAction(Model.Key.V, Model.Mod.Control), null)
  assert.equal(Model.keyAction(Model.Key.V, Model.Mod.Alt), null)
  assert.equal(Model.keyAction(Model.Key.Space, Model.Mod.Meta), null)
})

test("keyAction acts by place for the seven ru keys", () => {
  const table = [
    [0x42f, 52, { action: "previous" }],
    [0x427, 53, { action: "play" }],
    [0x421, 54, { action: "pauseToggle" }],
    [0x41c, 55, { action: "stop" }],
    [0x418, 56, { action: "next" }],
    [0x425, 34, { action: "rate", value: -1 }],
    [0x42a, 35, { action: "rate", value: 1 }]
  ]
  for (const [key, scan, expected] of table) {
    assert.deepEqual(Model.keyAction(key, 0, scan), expected, `ru key 0x${key.toString(16)} at ${scan}`)
  }
})

test("keyAction keeps the letters of de and fr layouts", () => {
  const table = [
    ["de Y", 0x59, 52, null],
    ["de Z", 0x5a, 29, { action: "previous" }],
    ["de Ü", 0xdc, 34, { action: "rate", value: -1 }],
    ["fr W", 0x57, 52, null],
    ["fr Z", 0x5a, 25, { action: "previous" }],
    ["fr $", 0x24, 35, null]
  ]
  for (const [name, key, scan, expected] of table) {
    assert.deepEqual(Model.keyAction(key, 0, scan), expected, name)
  }
})

test("keyAction acts by place for a key without a value", () => {
  assert.deepEqual(Model.keyAction(0, 0, 52), { action: "previous" })
  assert.deepEqual(Model.keyAction(Model.Key.Unknown, 0, 53), { action: "play" })
})

test("keyAction needs a known scan code for a non-Latin key", () => {
  for (const scan of [0, undefined, 29]) {
    assert.equal(Model.keyAction(0x42f, 0, scan), null, `scan ${scan}`)
  }
})

test("keyAction ignores a dead key at a known place", () => {
  assert.equal(Model.keyAction(0x01001252, 0, 34), null)
})

test("keyAction tolerates Shift on a non-Latin layout", () => {
  assert.deepEqual(Model.keyAction(0x42f, 0x02000000, 52), { action: "previous" })
})

test("keyAction rejects Ctrl, Alt and Meta on a non-Latin layout", () => {
  for (const mod of [Model.Mod.Control, Model.Mod.Alt, Model.Mod.Meta]) {
    assert.equal(Model.keyAction(0x41c, mod, 55), null, `modifier 0x${mod.toString(16)}`)
  }
})

test("keyAction keeps no state between layouts", () => {
  assert.deepEqual(Model.keyAction(0x42f, 0, 52), { action: "previous" })
  assert.equal(Model.keyAction(0x59, 0, 52), null)
  assert.deepEqual(Model.keyAction(0x42f, 0, 52), { action: "previous" })
})

test("keyAction ignores keys outside the table", () => {
  assert.equal(Model.keyAction(0x41, 0), null) // A
})

test("Key holds the Qt values the QML event carries", () => {
  assert.equal(Model.Key.Left, 0x01000012)
  assert.equal(Model.Key.Escape, 0x01000000)
})

// --- helpers --------------------------------------------------------------

test("formatTime reads track time", () => {
  assert.equal(Model.formatTime(59.9), "0:59")
  assert.equal(Model.formatTime(61), "1:01")
  assert.equal(Model.formatTime(3725), "1:02:05")
  assert.equal(Model.formatTime(NaN), "0:00")
  assert.equal(Model.formatTime(-3), "0:00")
  assert.equal(Model.formatTime(Infinity), "0:00")
})

test("volumeStep clamps to 0..1 and rounds to 0.01", () => {
  assert.equal(Model.volumeStep(0.99, 0.02), 1)
  assert.equal(Model.volumeStep(0.01, -0.02), 0)
  assert.equal(Model.volumeStep(0.5, 0.02), 0.52)
})

test("rateStep stays on the 0.05 grid inside the advertised range", () => {
  assert.equal(Model.rateStep(1, 1, 0.5, 2), 1.05)
  assert.equal(Model.rateStep(2, 1, 0.5, 2), null)
  assert.equal(Model.rateStep(1, 1, 1, 1), null) // no Rate published yet
  assert.equal(Model.rateStep(1.27, 0, 0.5, 2), 1.25)

  let rate = 1
  for (let i = 0; i < 20; i++) {
    const next = Model.rateStep(rate, 1, 0.5, 2)
    assert.notEqual(next, null, `step ${i + 1} from ${rate}`)
    assert.equal(Math.round(next * 20) / 20, next, `step ${i + 1} left the 0.05 grid`)
    rate = next
  }
  assert.equal(rate, 2)
})

test("clampPosition keeps a seek inside the track", () => {
  assert.equal(Model.clampPosition(-1, 100), 0)
  assert.equal(Model.clampPosition(150, 100), 100)
})

test("clampPosition stays finite without a usable length", () => {
  assert.equal(Model.clampPosition(50, NaN), 50)
  assert.equal(Model.clampPosition(50, Infinity), 50)
  assert.equal(Model.clampPosition(-1, NaN), 0)
})

test("artSource keeps local files and drops everything else", () => {
  assert.equal(Model.artSource("file:///a.jpg"), "file:///a.jpg")
  assert.equal(Model.artSource("https://x/a.jpg"), "")
  assert.equal(Model.artSource(""), "")
  assert.equal(Model.artSource(null), "")
})

// --- plain text and a single player pick ----------------------------------

test("barLabel keeps markup as text and cuts by code point", () => {
  assert.equal(Model.barLabel("<b>x</b>", 40), "<b>x</b>")

  const long = Model.barLabel("a".repeat(50), 40)
  assert.equal(Array.from(long).length, 40)
  assert.equal(long, "a".repeat(39) + "…")

  const emoji = Model.barLabel("😀".repeat(45), 40)
  assert.equal(Array.from(emoji).length, 40)
  assert.equal(emoji, "😀".repeat(39) + "…")
})

test("transportCall does for X and C what the window does in each state", () => {
  const { Stopped, Playing, Paused } = Model.PlaybackState
  assert.deepEqual([Stopped, Playing, Paused], [0, 1, 2])
  const call = (action, playbackState, canSeek = true) =>
    Model.transportCall(action, { playbackState, canSeek })

  assert.equal(call("play", Stopped), "play")
  assert.equal(call("play", Playing), "restart")
  assert.equal(call("play", Playing, false), null)
  assert.equal(call("play", Paused), "play")

  assert.equal(call("pauseToggle", Stopped), null)
  assert.equal(call("pauseToggle", Playing), "pause")
  assert.equal(call("pauseToggle", Paused), "play")
})

test("every QML Text sink is plain text", () => {
  for (const [name, source] of Object.entries(qml)) {
    const sinks = source.match(/\bText\s*\{/g) || []
    const plain = source.match(/textFormat:\s*Text\.PlainText/g) || []
    assert.equal(plain.length, sinks.length, `${name}: ${sinks.length} Text blocks, ${plain.length} PlainText`)
    assert.doesNotMatch(source, /textFormat:\s*Text\.(AutoText|RichText|StyledText)/, name)
  }
})

test("the plugin reads the MPRIS player list in one place", () => {
  const joined = qml["BarWidget.qml"] + "\n" + qml["Panel.qml"]
  assert.equal((joined.match(/Mpris\./g) || []).length, 1)
  assert.equal((joined.match(/Model\.pickPlayer\(Mpris\.players\)/g) || []).length, 1)
  for (const [name, source] of Object.entries(qml)) {
    assert.equal(source.includes(".values["), false, `${name} indexes the player list`)
    assert.equal(source.includes("mediaService"), false, `${name} uses the media service`)
    assert.equal(source.includes("firstPartyServiceFor"), false, `${name} uses the media service`)
  }
})