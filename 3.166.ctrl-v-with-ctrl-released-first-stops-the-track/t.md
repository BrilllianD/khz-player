# Ctrl+V with Ctrl released first stops the track

Found in the 0.4.0 manual checks (2026-12-08, release build of 67a259b, Hyprland). Press Ctrl+V, release Ctrl while V is still held: the track stops (plain V = Stop) instead of only toggling stop-after. Commit 25089a4 meant to support this order.

Cause (egui-winit 0.36 lib.rs:1042 and egui 0.36.2 input_state/mod.rs:405-410): egui-winit turns the Ctrl+V press into Event::Paste (or nothing) and never sends a Key event, so V never enters InputState::keys_down. egui-winit sends key events with repeat: false and egui marks repeat = !first_press from keys_down. When Ctrl is released and V auto-repeats, the first repeat arrives as a fresh plain V press: shortcuts::collect (src/shortcuts.rs:153-158) sets v_down and take() fires Action::Stop because the press is not marked as a repeat.

Needs a design: the plain-V press after a swallowed Ctrl+V press is indistinguishable from a new V press by the event alone; the modifier history (Ctrl seen down with no V press, then Ctrl up, then V press before any V release) may be enough. Test with synthetic event sequences in shortcuts.rs tests.
