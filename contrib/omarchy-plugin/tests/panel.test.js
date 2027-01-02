// Pins the panel behaviour that a QML runtime test cannot reach without a
// display: the seek slider writes Position only on release, and the key item
// accepts every key its table handles so the event cannot reach a focused
// Button. Run with `node --test contrib/omarchy-plugin/tests/`.

"use strict"

const test = require("node:test")
const assert = require("node:assert/strict")

const Model = require("../Model.js")
const { readQml, objectBlock, blockAfter, objectAround, panelApply, keyPress } = require("./qml.js")

const panel = readQml("Panel.qml")

test("the seek slider writes Position on release, not while dragging", () => {
  const seek = objectAround(panel, "PanelSlider", "id: seekSlider")
  assert.match(
    seek,
    /onReleased:\s*function\s*\(v\)\s*\{[^}]*root\.player\.position\s*=\s*Model\.clampPosition\(v,\s*root\.player\.length\)/
  )
  assert.doesNotMatch(seek, /onMoved:/, "a moved handler would send SetPosition for every drag step")
})

test("the key handler accepts every key the table handles", () => {
  const handler = blockAfter(panel, "Keys.onPressed:")
  assert.match(handler, /Model\.keyAction\(event\.key,\s*event\.modifiers,\s*event\.nativeScanCode\)/)
  assert.equal((handler.match(/event\.accepted\s*=\s*true/g) || []).length, 1)
  assert.match(handler, /if\s*\(a\)\s*\{[^}]*root\.apply\(a\)\s*event\.accepted\s*=\s*true/)
})

test("objectBlock skips braces in strings and comments", () => {
  const block = '{ a: "}\\"}" // }\n b: { } }'
  assert.equal(objectBlock(`X ${block} }`, 2), block)
  assert.equal(objectBlock("X { {} ", 2), null)
})

test("the key handler passes the scan code of the event", () => {
  const press = (modifiers) => keyPress({ key: 0x42f, modifiers, nativeScanCode: 52, isAutoRepeat: false })

  assert.deepEqual(press(0), { applied: [{ action: "previous" }], accepted: true })
  assert.deepEqual(press(Model.Mod.Control), { applied: [], accepted: false })
})

test("a held key repeats the volume but not shuffle, repeat or speed reset", () => {
  const held = (key) => keyPress({ key, modifiers: 0, nativeScanCode: 0, isAutoRepeat: true })

  for (const name of ["S", "R", "Backspace"]) {
    assert.deepEqual(held(Model.Key[name]), { applied: [], accepted: true }, name)
  }
  for (const name of ["Up", "Plus"]) {
    const key = Model.Key[name]
    assert.deepEqual(held(key), { applied: [{ action: "volume", value: 0.02 }], accepted: true }, name)
  }
})

// A fake player that sends what Quickshell's MprisPlayer sends: play() and
// pause() are dropped when the cached state already matches, a position write
// is dropped without canSeek, and the cached state does not change until the
// player answers.
function fakePlayer(playbackState, canSeek) {
  const { Playing, Paused } = Model.PlaybackState
  const calls = []
  return {
    calls,
    playbackState,
    canSeek,
    get isPlaying() { return this.playbackState === Playing },
    play() { if (this.playbackState !== Playing) calls.push("Play") },
    pause() { if (this.playbackState !== Paused) calls.push("Pause") },
    stop() { calls.push("Stop") },
    set position(value) { if (this.canSeek) calls.push(`SetPosition ${value}`) }
  }
}

test("X and C send what the window would do in each state", () => {
  const apply = panelApply()
  const { Stopped, Playing, Paused } = Model.PlaybackState
  const sent = (key, state, canSeek = true) => {
    const player = fakePlayer(state, canSeek)
    apply({ player }, Model.keyAction(key, 0))
    return player.calls
  }

  assert.deepEqual(sent(Model.Key.X, Playing), ["SetPosition 0"])
  assert.deepEqual(sent(Model.Key.X, Playing, false), [])
  assert.deepEqual(sent(Model.Key.X, Paused), ["Play"])
  assert.deepEqual(sent(Model.Key.X, Stopped), ["Play"])

  assert.deepEqual(sent(Model.Key.C, Playing), ["Pause"])
  assert.deepEqual(sent(Model.Key.C, Paused), ["Play"])
  assert.deepEqual(sent(Model.Key.C, Stopped), [])
})

// A player as a plain object, so every value written to it stays readable.
function modePlayer(values) {
  return Object.assign(
    { shuffle: false, shuffleSupported: true, loopState: Model.LoopState.None, loopSupported: true, rate: 1.5 },
    values
  )
}

test("shuffle, repeat and speed reset write the player's properties", () => {
  const apply = panelApply()
  const player = modePlayer()
  const send = (action) => apply({ player }, { action })

  send("shuffle")
  assert.equal(player.shuffle, true)
  send("shuffle")
  assert.equal(player.shuffle, false)
  send("repeat")
  assert.equal(player.loopState, Model.LoopState.Playlist)
  send("rateReset")
  assert.equal(player.rate, 1)
})

test("shuffle and repeat write nothing when the player does not support them", () => {
  const apply = panelApply()
  const player = modePlayer({ shuffleSupported: false, loopSupported: false })
  const before = { ...player }
  apply({ player }, { action: "shuffle" })
  apply({ player }, { action: "repeat" })
  assert.deepEqual(player, before)
})

test("shuffle, repeat and speed reset do nothing without a player", () => {
  const apply = panelApply()
  for (const action of ["shuffle", "repeat", "rateReset"]) {
    assert.doesNotThrow(() => apply({ player: null }, { action }), action)
  }
})

test("repeat steps from the state the player shows", () => {
  const apply = panelApply()
  const { None, Track, Playlist } = Model.LoopState
  const player = modePlayer()
  const repeat = () => apply({ player }, { action: "repeat" })

  repeat()
  repeat()
  assert.equal(player.loopState, Track)
  player.loopState = Playlist // changed in the player's window
  repeat()
  assert.equal(player.loopState, Track)
  repeat()
  assert.equal(player.loopState, None)
})

test("the shuffle and repeat buttons show the player's state and call apply", () => {
  const shuffle = objectAround(panel, "Button", 'root.apply({ action: "shuffle" })')
  assert.match(shuffle, /selected:.*root\.player\.shuffle\b/)
  assert.match(shuffle, /iconText:.*root\.player\.shuffle\b/)
  assert.match(shuffle, /enabled:.*root\.player\.shuffleSupported/)

  const repeat = objectAround(panel, "Button", 'root.apply({ action: "repeat" })')
  assert.match(repeat, /selected:.*root\.player\.loopState/)
  assert.match(repeat, /iconText:[^:]*root\.player\.loopState/)
  assert.match(repeat, /enabled:.*root\.player\.loopSupported/)

  const strings = require("../i18n/en.json")
  for (const key of ["shuffle", "repeatOff", "repeatAll", "repeatOne"]) {
    assert.ok(strings[`tooltip.${key}`], key)
    assert.ok(panel.includes(`strings.t("tooltip.${key}")`), key)
  }
})
