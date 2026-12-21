// Pins the panel behaviour that a QML runtime test cannot reach without a
// display: the seek slider writes Position only on release, and the key item
// accepts every key its table handles so the event cannot reach a focused
// Button. Run with `node --test contrib/omarchy-plugin/tests/`.

"use strict"

const test = require("node:test")
const assert = require("node:assert/strict")
const fs = require("node:fs")
const path = require("node:path")

const panel = fs.readFileSync(path.join(__dirname, "..", "Panel.qml"), "utf8")

// The source of the QML object whose opening brace is at `openIndex`, counting
// braces outside quoted strings and line comments.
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

// The object of type `type` that encloses `marker`.
function objectAround(source, type, marker) {
  const markerIndex = source.indexOf(marker)
  assert.notEqual(markerIndex, -1, `Panel.qml has no ${marker}`)
  const typeIndex = source.lastIndexOf(type, markerIndex)
  assert.notEqual(typeIndex, -1, `${marker} is not inside a ${type}`)
  const block = objectBlock(source, source.indexOf("{", typeIndex))
  assert.notEqual(block, null, `unclosed ${type} around ${marker}`)
  return block
}

test("the seek slider writes Position on release, not while dragging", () => {
  const seek = objectAround(panel, "PanelSlider", "id: seekSlider")
  assert.match(
    seek,
    /onReleased:\s*function\s*\(v\)\s*\{[^}]*root\.player\.position\s*=\s*Model\.clampPosition\(v,\s*root\.player\.length\)/
  )
  assert.doesNotMatch(seek, /onMoved:/, "a moved handler would send SetPosition for every drag step")
})

test("the key handler accepts every key the table handles", () => {
  const marker = "Keys.onPressed:"
  const markerIndex = panel.indexOf(marker)
  assert.notEqual(markerIndex, -1, "Panel.qml has no key handler")
  const handler = objectBlock(panel, panel.indexOf("{", markerIndex))
  assert.notEqual(handler, null, "unclosed key handler")
  assert.match(handler, /Model\.keyAction\(event\.key,\s*event\.modifiers\)/)
  assert.equal((handler.match(/event\.accepted\s*=\s*true/g) || []).length, 1)
  assert.match(handler, /if\s*\(a\)\s*\{[^}]*root\.apply\(a\)\s*event\.accepted\s*=\s*true/)
})