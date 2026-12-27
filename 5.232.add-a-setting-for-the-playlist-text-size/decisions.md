## 2026-12-27T14:59:13Z — Bronnikov Aleksandr

phase: -
decision: A text size change keeps the cursor row in view, else the current track's row, else the top row
why: Keeping only the top row pushes a cursor in the lower half out of sight when the text grows
evidence: inferred: egui keeps the scroll offset in points, so a new row height shows other rows
result: open

## 2026-12-27T14:59:13Z — Bronnikov Aleksandr

phase: -
decision: The number column padding scales with the font (12.0 becomes the font size)
why: The padding also holds the dot after the number; a fixed 12.0 cuts the first digit at size 24
evidence: inferred: 1000. at 24 pt needs about 72 points and would get 66
result: open

## 2026-12-27T14:59:13Z — Bronnikov Aleksandr

phase: -
decision: The playlist text slider applies live, not on release
why: Unlike the interface scale nothing moves under the pointer, and the result shows while dragging
evidence: inferred: only playlist rows read the value
result: open

## 2026-12-27T14:59:13Z — Bronnikov Aleksandr

phase: -
decision: The edge scroll zone is one row, at most half the list; its speed stays 6 points a step
why: Two 34 point zones overlap in a very low list; at size 12 nothing changes
evidence: inferred: the list is never lower than 40 points
result: open

## 2026-12-27T18:30:23Z — Bronnikov Aleksandr

phase: -
decision: Tabs, footer and the empty-list hint scale by size/12 through a style local to the playlist panel; menus, tooltips and the Rename dialog keep their normal size
why: The user wants the whole playlist scaled. Menus and dialogs float over the window and share their look with all others; egui builds them from the global style. Replaces the earlier plan where only rows scaled
evidence: inferred: egui 0.36.2 Area::content_ui creates its Ui from the context, not from the parent Ui
result: open

## 2026-12-27T18:30:23Z — Bronnikov Aleksandr

phase: -
decision: The footer stays one row at every size; at size 24 in a 560 point window the totals are shortened and the tooltip has the full text
why: footer_fit already drops the downloads label and the selection, then shortens the totals; a second row would take height from the list
evidence: inferred: glyph widths of the bundled fonts give about 380 of 550 points to the five buttons
result: open

## 2026-12-27T18:30:23Z — Bronnikov Aleksandr

phase: -
decision: Minimum playlist height is 200 up to size 17, then room for five rows, 270 at size 24; a window saved lower grows through resize_window and the saved height is kept
why: A few rows must stay visible at size 24; 270 is below the default 330, so default windows do not change
evidence: inferred: 10 + 45*size/12 + 5 row heights, from the panel layout code
result: open

## 2026-12-27T18:30:23Z — Bronnikov Aleksandr

phase: -
decision: Reset button beside the Playlist text slider, enabled when the size is not 12; no key
why: User's choice, same as the Interface scale row
evidence: inferred: decision by the user on 2026-12-27, in the task discussion
result: open

## 2026-12-27T18:39:33Z — Bronnikov Aleksandr

phase: -
decision: Playlist menus, tooltips and prompts scale with the text size; File info, Downloads and confirmations stay normal. Replaces the decision that menus and Rename keep their normal size
why: User's answer. Every prompt except Save EQ preset belongs to the playlist; the other dialogs are shared with other panels or keys
evidence: inferred: user comment of 2026-12-27; callers of open_prompt read in the code
result: open

## 2026-12-27T18:39:33Z — Bronnikov Aleksandr

phase: -
decision: A menu higher than the window scrolls inside it, only above size 12
why: At size 24 a menu of six entries is about 250 points high and can be higher than a low window; egui cuts a popup larger than the window
evidence: inferred: egui 0.36.2 popup and scroll area code, not run
result: open

## 2026-12-27T18:39:33Z — Bronnikov Aleksandr

phase: -
decision: The footer takes a second row above size 12 when the totals, a selection of every track and the downloads label do not fit beside the buttons; the current selection does not matter. Replaces the one-row decision
why: Deciding from the current selection would move the footer under the second click of a double click. A list can therefore show two rows a little earlier than strictly needed
evidence: inferred: show() reserves the footer height before the list is laid out
result: open

## 2026-12-27T18:39:33Z — Bronnikov Aleksandr

phase: -
decision: Minimum playlist height is 200 up to size 15, then room for five rows and a two-row footer, 312 at size 24. Replaces 270
why: It depends on the size only, so switching between one and two footer rows never resizes the window; 312 is below the default 330
evidence: inferred: 10 + 66*size/12 + 5 row heights, from the panel layout code
result: open

## 2026-12-27T18:39:33Z — Bronnikov Aleksandr

phase: -
decision: Work is split into slices 7 and 7b
why: Together they weigh 13, above the limit of 8 for a slice; 7 can ship alone with small menus and shortened totals
evidence: inferred: weights in slice-7.md and slice-7b.md
result: open

