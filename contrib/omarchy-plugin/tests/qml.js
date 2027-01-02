// Reads the plugin's QML and runs the parts of it that the tests cut out. Not a
// test file: `node --test` takes only `*.test.js` from this folder.

"use strict"

const assert = require("node:assert/strict")
const fs = require("node:fs")
const path = require("node:path")

const Model = require("../Model.js")

// The text of the plugin's QML file `name`.
function readQml(name) {
  return fs.readFileSync(path.join(__dirname, "..", name), "utf8")
}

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

// The braces that follow `marker`.
function blockAfter(source, marker) {
  const markerIndex = source.indexOf(marker)
  assert.notEqual(markerIndex, -1, `the QML has no ${marker}`)
  const block = objectBlock(source, source.indexOf("{", markerIndex))
  assert.notEqual(block, null, `unclosed block after ${marker}`)
  return block
}

// The object of type `type` that encloses `marker`.
function objectAround(source, type, marker) {
  const markerIndex = source.indexOf(marker)
  assert.notEqual(markerIndex, -1, `the QML has no ${marker}`)
  const typeIndex = source.lastIndexOf(type, markerIndex)
  assert.notEqual(typeIndex, -1, `${marker} is not inside a ${type}`)
  const block = objectBlock(source, source.indexOf("{", typeIndex))
  assert.notEqual(block, null, `unclosed ${type} around ${marker}`)
  // A marker behind the last object of that type is not inside it.
  assert.ok(block.includes(marker), `${marker} is not inside a ${type}`)
  return block
}

// The first one-line binding of `name` in `source`, also behind `readonly
// property <type>`, as a function of a scope that holds the names it reads.
function bindingOf(source, name) {
  const found = new RegExp(`^\\s*(?:readonly property \\w+ )?${name}:[ \\t]*(.+)$`, "m").exec(source)
  assert.ok(found, `the QML has no binding ${name}`)
  const rest = source.slice(found.index + found[0].length)
  assert.doesNotMatch(rest, /^\s*[?:&|+*.<>=-]/, `the binding ${name} goes on in the next line`)
  return new Function("scope", `with (scope) { return (${found[1]}) }`)
}

// Panel.qml's key handler, run on a press of `event`: what reached apply and
// whether the event was accepted.
function keyPress(event) {
  const block = blockAfter(readQml("Panel.qml"), "Keys.onPressed:")
  const handle = new Function("root", "Model", "event", block.slice(1, -1))

  const applied = []
  handle({ apply: (a) => applied.push(a) }, Model, event)
  return { applied, accepted: event.accepted === true }
}

// Panel.qml's apply, run on `root` in place of the panel.
function panelApply() {
  const block = blockAfter(readQml("Panel.qml"), "function apply(a)")
  const apply = new Function("root", "Model", "a", block.slice(1, -1))
  return (root, a) => apply(root, Model, a)
}

module.exports = { readQml, objectBlock, blockAfter, objectAround, bindingOf, panelApply, keyPress }
