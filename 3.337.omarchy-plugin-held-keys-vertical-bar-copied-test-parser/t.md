# Omarchy plugin: held keys, vertical bar, copied test parser

🟡 Held transport keys repeat in the Omarchy panel. `oncePerPress` lists only shuffle, repeat and speed reset, so an autorepeat of Space or C reaches `apply` (`Panel.qml:102`) and flips between play and pause for as long as the key is held, B and Z run through the playlist, and X restarts the track again and again. In the window only seek, volume and cursor moves repeat (`src/shortcuts.rs:342`), and the panel's header says it is driven by the same keys as the player. The test at `tests/model.test.js:152` pins `next` as repeating and does not cover Space, X, C, V or Z. The cost is leverage: every user of the panel gets key behaviour that differs from the window. The speed keys `[` and `]` differ as well: they repeat in the panel and not in the window. The test that pins `next` and `rate` as repeating has to change with the fix.

🟡 The Omarchy widget ignores a vertical bar. Omarchy supports bars on the left and right edge. The widget is always a `Row` of a play button and a title of up to 40 characters, with a height of one bar size. On a vertical bar the widget is two bar sizes wide and the title runs over both edges of its button. The media widget that ships with Omarchy hides its title there. README does not name the limit.

🟡 `objectBlock` is copied between two plugin tests. The 23-line QML block parser is identical in both files, and the code that extracts and runs `apply` is repeated too (keys.test.js:158, panel.test.js:127). A fix in one copy leaves the other test reading the QML wrongly. The copy is deliberate: a comment says that requiring the other file would run its tests. A separate helper file avoids that.

- Where: contrib/omarchy-plugin/Model.js:91; contrib/omarchy-plugin/BarWidget.qml:19, contrib/omarchy-plugin/BarWidget.qml:20, contrib/omarchy-plugin/BarWidget.qml:79; contrib/omarchy-plugin/tests/keys.test.js:20, contrib/omarchy-plugin/tests/panel.test.js:19
- Done when:
  - a held Space, C, X, B or Z in the panel acts once, and a test covers every action of the key table.
  - with `bar.vertical` true the widget stacks or hides the title and stays one bar size wide, covered by a test like the ones in contrib/omarchy-plugin/tests.
  - both tests import one helper file, and the package guard still keeps the tests folder out of the package.
