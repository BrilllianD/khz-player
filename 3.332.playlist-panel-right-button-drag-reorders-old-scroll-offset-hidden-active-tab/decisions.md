## 2027-01-01T18:33:20Z — Bronnikov Aleksandr

phase: -
decision: List state on screen is keyed by an in-memory key of the Playlist, not by the database id
why: The id changes at the first save and the scroll offset is lost; moving every stored entry is larger
evidence: inferred: read list_id and its users in playlist_panel.rs
result: open

