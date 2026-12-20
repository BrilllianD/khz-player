## 2026-12-20T11:06:44Z — Bronnikov Aleksandr

phase: -
decision: Re-enable calls load_video directly with play/at/initial from pure reopen(); never t_resume+t_play
why: t_play on the Video backend with engine state Playing seeks mpv to 0, restarting the track
evidence: inferred: src/app/transport.rs t_play Playing arm calls v.seek(Duration::ZERO)
result: open

## 2026-12-20T11:06:44Z — Bronnikov Aleksandr

phase: -
decision: Re-enable with engine Stopped loads the track into mpv stopped at 0
why: leaving it on the engine makes Play continue as audio, the bug of 176; symmetric with off-path Handover::Load
evidence: inferred: App::play calls t_play when now is Some, engine Command::Play
result: open

## 2026-12-20T12:00:26Z — Bronnikov Aleksandr

phase: -
decision: Planted-defect check used a source check on reenable_video (no t_play/t_resume call), not only the plan's cargo build && cargo clippy
why: The plan's stated build/clippy proof compiles the planted defect and stays green, so it cannot distinguish the behavioral regression; Task 2 adds no App-wiring test.
evidence: measured: cargo build && cargo clippy --all-targets -- -D warnings stayed green with the defect; the source check printed FAIL: reenable_video calls t_play/t_resume on it and OK after revert
result: open

## 2026-12-20T12:03:40Z — Bronnikov Aleksandr

phase: -
decision: reopen_rules stays a pure decision-table test; it cannot cover Task 1's t_play trap
why: the task's non-goal excludes App wiring tests (needs mpv and an engine); the trap remains covered by Task 1's source check
evidence: inferred: reopen() takes no App and no load tokens, so a wrong t_resume+t_play call in reenable_video leaves the table green
result: open

