## 2026-12-23T03:05:35Z — Bronnikov Aleksandr

phase: -
decision: Slice 18: Player trait in new src/app/player.rs with borrowing adapters EnginePlayer<'a>(&AudioHandle) and MpvPlayer<'a>{port, cur, speed, tempo}, built per call by App::player(backend) and App::for_each_player; App keeps its audio/video/video_cur fields (Slice 19 hides them)
why: Smallest change that routes every t_* and every volume/speed/sleep-gain call through one interface without moving ownership; VideoCur must outlive the mpv window (WindowClosed keeps it for the reload)
evidence: measured: events.rs WindowClosed sets video=None but keeps video_cur; t_play Stopped+!loaded reloads from video_cur
result: open

