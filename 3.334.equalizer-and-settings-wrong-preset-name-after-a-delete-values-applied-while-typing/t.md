# Equalizer and settings: wrong preset name after a delete, values applied while typing

🟡 Deleting a user preset that has a built-in name leaves the wrong name on the curve. Save a custom curve as "Rock" (a built-in name), then press Delete. `delete_user_preset` skips clearing `cfg.eq.preset` because a built-in "Rock" exists, so the panel still shows and highlights "Rock" while the sliders and the sound keep the deleted curve. The wrong name is also saved to the config; choosing "Rock" again gives a different sound.

🟡 Typed speed and ReplayGain values apply on every keystroke. The Speed, Preamp and Untagged sliders lack `update_while_editing(false)`, which the scale (:748) and text size (:780) sliders have. Typing "0.75" as the speed first applies "0", limited to 0.5x, and typing "10" as the preamp first applies 1 dB. The user hears playback jump through values that were never meant, and Escape does not bring the old value back.

- Where: src/app/eq.rs:87, src/ui/eq_panel.rs:75; src/ui/settings.rs:440, src/ui/settings.rs:584
- Done when:
  - a test saves a user preset under a built-in name with other bands, deletes it, and finds either an empty preset name or the built-in bands in `cfg.eq`. A second test deletes an active preset with a name of its own and checks the list, the AUTO entry and the active name; `delete_user_preset` has no test today.
  - tests like `typed_scale_applies_on_enter` exist for Speed and Preamp and see no change before Enter.
