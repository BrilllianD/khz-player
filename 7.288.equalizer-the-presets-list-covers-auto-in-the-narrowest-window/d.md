## 2026-12-28T20:18:55Z — claude

Old bug, the row is unchanged since 0.7.1. A test at src/ui/eq_panel.rs:403 already checks that the list does not cover AUTO, so first find out why it passes: its widths or its fonts may differ from a real window.

