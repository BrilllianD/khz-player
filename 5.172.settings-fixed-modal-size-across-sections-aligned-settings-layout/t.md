# Settings: fixed modal size across sections, aligned settings layout

Found in the 0.4.0 manual walkthrough (2026-12-17, release build of a3ce464). The user's request:
1. The Settings modal changes size when switching between sections (left list). It must keep one fixed size for all sections (sized for the largest section, or a fixed size with a scroll area for overflow), so nothing jumps on a section switch.
2. The settings inside a section look chaotic: labels and controls do not line up. Lay each section out as a grid (label column, control column, aligned left edges, same row height and spacing), consistent across all four sections.
Do together with yman 171 (hover jump in the section list); both are about a still, orderly Settings layout. Tests: modal rect identical for every section; control left edges equal within a section.
