# Tooltips with keys for EQ, PL and LIB, and a hint to F1

From the interface review:

- Problem: the transport buttons name their keys in a tooltip, but EQ, PL and LIB explain neither
  themselves nor Alt+G, Alt+E, Alt+L. The list of keys is behind F1, named only in the tooltip of the
  version number.
- Evidence: `main_panel.rs:337-355` (no hover text), `main_panel.rs:103`.
- Proposal: tooltips such as "Library (Alt+L)", and "Keys: F1" in the hint of the empty playlist.
- Size: small. Could break: the texts must come from the binding table, or they will go out of date.

Origin: entry 13 of slice-15-ux-review.md (attached to 226), picked by the user on 2026-12-28. Shots named here are in /tmp and may be gone.
