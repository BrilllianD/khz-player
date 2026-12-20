## 2026-12-20T11:06:44Z — Bronnikov Aleksandr

phase: -
decision: Re-enable calls load_video directly with play/at/initial from pure reopen(); never t_resume+t_play
why: t_play on the Video backend with engine state Playing seeks mpv to 0, restarting the track
evidence: inferred: src/app/transport.rs t_play Playing arm calls v.seek(Duration::ZERO)
result: open

