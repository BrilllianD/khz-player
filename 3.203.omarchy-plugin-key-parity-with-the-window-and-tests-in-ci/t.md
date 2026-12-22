# Omarchy plugin: key parity with the window and tests in CI

Panel.qml promises the player's own keys, but X maps to MPRIS `Play` (the app turns it into
`Resume`, a no-op while playing, where the window restarts) and C plays from stopped, where the
window's `PauseToggle` does nothing (AY5). The plugin's node tests are not run in CI (RY13).

- Where: `contrib/omarchy-plugin/Panel.qml:8,46-47`, `.github/workflows/ci.yml:29`
- Done when: a plugin test pins X and C against the window's semantics (or README and Panel.qml
  state the difference), and CI runs `node --test contrib/omarchy-plugin/tests/`.
