// Pins what each key of the panel does in the us, ru, de and fr layouts. Key
// values and scan codes are the literal numbers Quickshell reports, so that a
// wrong value in Model.js cannot agree with itself. Run with
// `node --test contrib/omarchy-plugin/tests/`.

"use strict"

const test = require("node:test")
const assert = require("node:assert/strict")
const fs = require("node:fs")
const path = require("node:path")

const Model = require("../Model.js")

const panel = fs.readFileSync(path.join(__dirname, "..", "Panel.qml"), "utf8")

// The source of the QML object whose opening brace is at `openIndex`, counting
// braces outside quoted strings and line comments. A copy of the one in
// panel.test.js: requiring that file would run its tests.
function objectBlock(source, openIndex) {
  let depth = 0
  for (let i = openIndex; i < source.length; i++) {
    const ch = source[i]
    if (ch === '"') {
      for (i++; i < source.length && source[i] !== '"'; i++) {
        if (source[i] === "\\") i++
      }
      continue
    }
    if (ch === "/" && source[i + 1] === "/") {
      const end = source.indexOf("\n", i)
      i = end === -1 ? source.length : end
      continue
    }
    if (ch === "{") depth++
    if (ch === "}") {
      depth--
      if (depth === 0) return source.slice(openIndex, i + 1)
    }
  }
  return null
}

const previous = { action: "previous" }
const play = { action: "play" }
const pauseToggle = { action: "pauseToggle" }
const stop = { action: "stop" }
const next = { action: "next" }
const shuffle = { action: "shuffle" }
const repeat = { action: "repeat" }
const slower = { action: "rate", value: -1 }
const faster = { action: "rate", value: 1 }
const quieter = { action: "volume", value: -0.02 }
const louder = { action: "volume", value: 0.02 }

// [layout, name, key, scan, expected, modifiers of the key itself]
const rows = [
  ["us", "Z", 0x5a, 52, previous],
  ["us", "X", 0x58, 53, play],
  ["us", "C", 0x43, 54, pauseToggle],
  ["us", "V", 0x56, 55, stop],
  ["us", "B", 0x42, 56, next],
  ["us", "S", 0x53, 39, shuffle],
  ["us", "R", 0x52, 27, repeat],
  ["us", "[", 0x5b, 34, slower],
  ["us", "]", 0x5d, 35, faster],
  ["us", "Y", 0x59, 29, null],
  ["us", "W", 0x57, 25, null],
  ["us", "{", 0x7b, 34, null],
  ["us", "-", 0x2d, 20, quieter],
  ["us", "=", 0x3d, 21, louder],

  ["ru", "Я", 0x42f, 52, previous],
  ["ru", "Ч", 0x427, 53, play],
  ["ru", "С", 0x421, 54, pauseToggle],
  ["ru", "М", 0x41c, 55, stop],
  ["ru", "И", 0x418, 56, next],
  ["ru", "Ы", 0x42b, 39, shuffle],
  ["ru", "К", 0x41a, 27, repeat],
  ["ru", "Х", 0x425, 34, slower],
  ["ru", "Ъ", 0x42a, 35, faster],
  ["ru", "Н", 0x41d, 29, null],
  ["ru", "Ц", 0x426, 25, null],
  ["ru", "-", 0x2d, 20, quieter],
  ["ru", "=", 0x3d, 21, louder],

  ["de", "Z", 0x5a, 29, previous],
  ["de", "X", 0x58, 53, play],
  ["de", "C", 0x43, 54, pauseToggle],
  ["de", "V", 0x56, 55, stop],
  ["de", "B", 0x42, 56, next],
  ["de", "S", 0x53, 39, shuffle],
  ["de", "R", 0x52, 27, repeat],
  ["de", "Ü", 0xdc, 34, slower],
  ["de", "+", 0x2b, 35, louder],
  ["de", "AltGr+8 [", 0x5b, 17, slower],
  ["de", "Y", 0x59, 52, null],
  ["de", "W", 0x57, 25, null],
  ["de", "ß", 0xdf, 20, null],
  ["de", "dead acute", 0x1001251, 21, null],

  ["fr", "Z", 0x5a, 25, previous],
  ["fr", "X", 0x58, 53, play],
  ["fr", "C", 0x43, 54, pauseToggle],
  ["fr", "V", 0x56, 55, stop],
  ["fr", "B", 0x42, 56, next],
  ["fr", "S", 0x53, 39, shuffle],
  ["fr", "R", 0x52, 27, repeat],
  ["fr", "=", 0x3d, 21, louder],
  ["fr", "AltGr+5 [", 0x5b, 14, slower],
  ["fr", "W", 0x57, 52, null],
  ["fr", "Y", 0x59, 29, null],
  ["fr", "dead circumflex", 0x1001252, 34, null],
  ["fr", "$", 0x24, 35, null],
  ["fr", ")", 0x29, 20, null]
]

// The keys that are the same in all four layouts.
for (const layout of ["us", "ru", "de", "fr"]) {
  rows.push(
    [layout, "Space", 0x20, 65, { action: "togglePlaying" }],
    [layout, "Backspace", 0x1000003, 22, { action: "rateReset" }],
    [layout, "Escape", 0x1000000, 9, { action: "close" }],
    [layout, "Left", 0x1000012, 113, { action: "seek", value: -5 }],
    [layout, "Right", 0x1000014, 114, { action: "seek", value: 5 }],
    [layout, "Up", 0x1000013, 111, louder],
    [layout, "Down", 0x1000015, 116, quieter],
    [layout, "keypad +", 0x2b, 86, louder, 0x20000000]
  )
}

test("each key of the four layouts does what its row says", () => {
  for (const [layout, name, key, scan, expected, own = 0] of rows) {
    assert.deepEqual(Model.keyAction(key, own, scan), expected, `${layout} ${name}`)
  }
})

test("no key acts with Ctrl, Alt or Meta", () => {
  const shift = 0x02000000
  const ctrl = 0x04000000
  const alt = 0x08000000
  const meta = 0x10000000
  const held = [ctrl, alt, meta, ctrl | alt, ctrl | meta, alt | meta, ctrl | alt | meta]

  let checked = 0
  for (const [layout, name, key, scan, , own = 0] of rows) {
    for (const set of held) {
      for (const modifiers of [own | set, own | set | shift]) {
        assert.equal(Model.keyAction(key, modifiers, scan), null, `${layout} ${name} 0x${modifiers.toString(16)}`)
        checked++
      }
    }
  }
  assert.equal(checked, 87 * 14)
})

test("without a player Escape closes the panel and no other key does anything", () => {
  const markerIndex = panel.indexOf("function apply(a)")
  assert.notEqual(markerIndex, -1, "Panel.qml has no apply function")
  const block = objectBlock(panel, panel.indexOf("{", markerIndex))
  assert.notEqual(block, null, "unclosed apply function")
  const apply = new Function("root", "Model", "a", block.slice(1, -1))

  for (const [layout, name, key, scan, , own = 0] of rows) {
    let closed = 0
    const root = { player: null, close: () => closed++ }
    apply(root, Model, Model.keyAction(key, own, scan))
    assert.equal(closed, name === "Escape" ? 1 : 0, `${layout} ${name}`)
  }
})
