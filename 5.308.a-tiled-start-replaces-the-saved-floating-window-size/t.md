# A tiled start replaces the saved floating window size

Found by the hand checks of 0.7.0 (item 1) on 0.9.0, in headless sway. Not checked under Hyprland.

Steps: config with [window] w = 880, h = 800, start the player in a tile of 1920x1200 with the library shown. Expected (docs/design.md, Zoom): a size the window took by itself after a start is held and not saved. Seen: within 1.5 s the config has w = 1500, h = 1200, so a window made floating after a restart opens at the size of the tile. Reproduced in 2 of 2 starts; 2 of 2 floating starts kept 880x800.

Probable cause, not proven: the first frame has the requested size, so remember_window (src/app/persist.rs) takes the window as settled and holds that size; the tile's size comes a moment later, differs by more than 2 points, and is taken as the user's choice.

- First: see whether it happens under Hyprland too.
- Done when: a tiled start leaves the saved size alone, with a test where the tile's size comes after the first frame.
