## 2026-12-20T10:39:39Z — Bronnikov Aleksandr

phase: -
decision: 0.5.0: whole-tree cargo fmt is its own first commit and slice; CI adds rustfmt component and cargo fmt --check
why: cargo fmt --check reports diffs in nearly all 55 .rs files; any other order conflicts with every slice
evidence: measured: cargo fmt --check on 929ab2b
result: open

## 2026-12-20T11:12:23Z — Bronnikov Aleksandr

phase: -
decision: Playlist::click takes a pure ClickMods { ctrl, shift } struct defined in src/playlist.rs, not egui::Modifiers
why: src/playlist.rs has no egui dependency and is unit-tested without egui; a two-field struct avoids swapping two bool arguments
evidence: measured: src/playlist.rs imports only std, rand, serde, crate::library::Track
result: open

## 2026-12-20T11:12:33Z — Bronnikov Aleksandr

phase: -
decision: Slice 9: open_prompt(PromptKind::Download, ..) also resets ui.prompt_keep_video from cfg.download.keep_video
why: both Download prompt sites (App::dispatch DownloadUrl, playlist_panel add menu) do it right before opening; folding it in removes the last duplicate line and no Download prompt may open without it
evidence: measured: grep prompt_keep_video shows the only two writers are src/app/mod.rs dispatch and src/ui/playlist_panel.rs add menu, both before Prompt{Download}
result: open

## 2026-12-20T11:12:33Z — Bronnikov Aleksandr

phase: -
decision: Slice 9: (repeat, shuffle) accessor is App::play_order(&self) -> (Repeat, bool) in src/app/playback.rs; Default playlist is free fn playlists::default_playlist() -> Playlist (name Default, dirty true)
why: accessor keeps call sites destructuring as today; free fn (not Playlist method) keeps the 'dirty so it gets saved' policy in the app layer, db test uses plain Playlist::new
evidence: inferred: 5 tuple sites in playback.rs/events.rs, 2 Default sites in app/mod.rs App::new and playlists.rs delete_playlist
result: open

## 2026-12-20T11:12:58Z — Bronnikov Aleksandr

phase: -
decision: MPRIS routing adds 7 Action variants after MoveSelected: Resume, Pause, SeekOrNext(i64 us), SeekTo(Duration), SetVolume(f32), SetShuffle(bool), SetRepeat(Repeat); pure fn mpris_to_action in src/app/events.rs maps every MprisAction except Raise, Quit, OpenUri, Forward
why: MPRIS Play/Pause/Seek semantics differ from existing key actions (X restarts, C toggles, SeekRel never skips); reusing them would regress media keys. Seek keeps microseconds so seek_past_end sees the exact offset.
evidence: inferred: src/app/events.rs handle_mpris arms vs src/app/mod.rs dispatch arms
result: open

## 2026-12-20T12:13:29Z — Bronnikov Aleksandr

phase: -
decision: Step 2's two planted defects were checked with a temporary source-text script, not a committed test
why: The plan offers no App test harness, so the dispatch arm bodies (Resume guard, SeekOrNext length expression) have no unit coverage; a throwaway script asserting those exact lines was the only cheap check that can go red. Committing it would add a source-text test neither task asks for.
evidence: measured: /tmp/khz-step2-check.sh printed FAIL on both plants and PASS after each revert; output is in slice-10-task-1 report
result: open

## 2026-12-20T12:20:35Z — Bronnikov Aleksandr

phase: -
decision: Task 1 Step 2 planted defect verified with a temporary unit test, not a committed one
why: Task 1's only committed test is click_plain (no Shift); the plan gives Task 2 the click_table key check, and the brief limits Task 1 to one test
evidence: measured: cargo test tmp_shift_keeps_anchor red {3,4} vs {2,3} on the planted defect, green after revert, temp test removed before 69a4e7e
result: open

