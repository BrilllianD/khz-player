## 2026-12-28T20:26:45Z — Bronnikov Aleksandr

phase: -
decision: Undo of a deleted playlist saves the lists at once instead of waiting for the debounced save
why: The row was deleted at once, so a crash in the debounce second would lose the list; a late database id would also reset its scroll position
evidence: inferred: delete_playlist deletes the row immediately, list_id in playlist_panel.rs changes when an id arrives
result: open

## 2026-12-28T20:26:45Z — Bronnikov Aleksandr

phase: -
decision: The stand-in Default gives way at undo only while it is empty, still named Default and no running add or download is aimed at it
why: Otherwise tracks meant for Default would land in the restored list
evidence: inferred: add_job, add_queue and dl.queue hold list numbers
result: open

## 2026-12-28T20:26:45Z — Bronnikov Aleksandr

phase: -
decision: The question before a delete opens with no button focused; Enter does nothing until Tab
why: Unchanged behaviour and Enter can then never delete by itself
evidence: inferred: test modal_stays_open_until_answered in confirm_dialog.rs
result: open

