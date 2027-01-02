// Pins what the bar widget shows on a horizontal and a vertical bar, with and
// without a title, by running the bindings of BarWidget.qml. Run with
// `node --test contrib/omarchy-plugin/tests/`.

"use strict"

const test = require("node:test")
const assert = require("node:assert/strict")

const Model = require("../Model.js")
const strings = require("../i18n/en.json")
const { readQml, objectAround, bindingOf } = require("./qml.js")

const source = readQml("BarWidget.qml")
const note = "\u{F075A}"
const longTitle = "Invented Song With A Very Long Name That Never Ends"
const cutTitle = "Invented Song With A Very Long Name Tha…"

// The widget's size, columns and title button for `player` on a bar of 28.
function widget(vertical, player) {
  const grid = objectAround(source, "Grid", "id: buttons")
  const titleButton = objectAround(source, "WidgetButton", "id: titleButton")
  const scope = {
    barSize: 28,
    vertical,
    player,
    Model,
    strings: { t: (key) => strings[key] || key },
    buttons: { implicitWidth: 300, implicitHeight: 54 }
  }
  scope.root = scope
  for (const name of ["visible", "implicitWidth", "implicitHeight", "title"]) {
    scope[name] = bindingOf(source, name)(scope)
  }
  return {
    size: [scope.implicitWidth, scope.implicitHeight],
    columns: bindingOf(grid, "columns")(scope),
    text: bindingOf(titleButton, "text")(scope),
    tooltip: bindingOf(titleButton, "tooltipText")(scope)
  }
}

const track = { trackTitle: longTitle, trackArtist: "Invented Band" }

test("a horizontal bar shows the title, with the artist in the tooltip", () => {
  assert.deepEqual(widget(false, track), { size: [300, 28], columns: 2, text: cutTitle, tooltip: "Invented Band" })
})

test("a vertical bar is one bar wide, with a note and the title in its tooltip", () => {
  assert.deepEqual(widget(true, track), { size: [28, 54], columns: 1, text: note, tooltip: cutTitle })
})

test("without a title the title button still shows and names the player", () => {
  for (const trackTitle of ["", null, undefined, "   "]) {
    const player = { trackTitle, trackArtist: "" }
    assert.deepEqual(widget(false, player), { size: [300, 28], columns: 2, text: "khz-player", tooltip: "" })
    assert.deepEqual(widget(true, player), { size: [28, 54], columns: 1, text: note, tooltip: "khz-player" })
  }
})

test("without a player the widget takes no space on either bar", () => {
  assert.deepEqual(widget(false, null).size, [0, 28])
  assert.deepEqual(widget(true, null).size, [0, 0])
})

test("the title button opens the panel and anchors it", () => {
  const titleButton = objectAround(source, "WidgetButton", "id: titleButton")
  assert.match(titleButton, /onPressed:\s*function\s*\(\)\s*\{\s*root\.togglePanel\(\)\s*\}/)
  assert.match(source, /target\.anchorItem\s*=\s*titleButton\b/)
})
