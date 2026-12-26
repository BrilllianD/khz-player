# Toasts: neutral frame for notices, move to the top right corner

Found in the 0.6.1 hand-check walkthrough (yman 222, item A6), build 82c53bc.

Steps: LIST > Export M3U..., enter a writable path.
Expected: a success message that does not look like an error.
Actual: "Saved <path>" is shown in the same warning-coloured (red) frame as a failure.

Cause (read in the code, not fixed): `toasts()` in `src/ui/mod.rs:188` draws every entry with `app.theme.warn`. `App::toast` (failure) and `App::notice` (`src/app/mod.rs`) push into the same list and the severity is lost.

User request: move the messages from the bottom left to the top right corner of the window (the anchor is `Align2::LEFT_BOTTOM` in the same function).

- Done when: notices have a neutral frame, failures keep the warning colour, and both appear in the top right corner.
