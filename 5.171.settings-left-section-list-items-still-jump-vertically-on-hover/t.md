# Settings: left section list items still jump vertically on hover

Found in the 0.4.0 manual walkthrough (2026-12-17, release build of a3ce464), live check of the 79b1306 hover fix (yman 165, 168). Hovering the section list on the left of the Settings modal still moves the items vertically: the hovered item changes height, so the rows below it shift. The horizontal shift is gone.

Expected: every list item has a fixed size that already includes the hover frame/padding, so hover changes only the look, never the layout. Same rule for any other selectable in the modal (Visualization row, see 168). The hover tests should assert the y positions of all rows stay put while one is hovered.
