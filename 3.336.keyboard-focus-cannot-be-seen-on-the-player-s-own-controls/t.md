# Keyboard focus cannot be seen on the player's own controls

🟡 Keyboard focus cannot be seen on the player's own controls. Tab reaches the transport buttons, the EQ/PL/LIB/SHUF/REP toggles and the bars, but they are painted only from hover, press and on/off state. After Tab the user cannot see which control Enter or Space will act on, and the global keys are off at that moment. `focused_buttons_are_readable_as_painted` does not notice: it skips every focused control without the focus colour.

- Where: src/ui/widgets.rs:520, src/ui/widgets.rs:589, src/ui/widgets.rs:647
- Done when: a test tabs to Play and to SHUF and finds that their painted colours differ from the unfocused ones.
