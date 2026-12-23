## 2026-12-23T03:05:35Z — Bronnikov Aleksandr

phase: -
decision: Slice 18: Player trait in new src/app/player.rs with borrowing adapters EnginePlayer<'a>(&AudioHandle) and MpvPlayer<'a>{port, cur, speed, tempo}, built per call by App::player(backend) and App::for_each_player; App keeps its audio/video/video_cur fields (Slice 19 hides them)
why: Smallest change that routes every t_* and every volume/speed/sleep-gain call through one interface without moving ownership; VideoCur must outlive the mpv window (WindowClosed keeps it for the reload)
evidence: measured: events.rs WindowClosed sets video=None but keeps video_cur; t_play Stopped+!loaded reloads from video_cur
result: open

## 2026-12-23T03:05:35Z — Bronnikov Aleksandr

phase: -
decision: Slice 18: low-level seam trait video::MpvPort (VideoPlayer, stub, cfg(test) FakeMpv call log); App.video becomes Option<Box<dyn MpvPort>> opened through an App.open_video opener, which for_test points at the fake shared through TestPorts.video
why: The mpv adapter's Winamp rules can only be tested below the adapter; mirrors the engine's command channel
evidence: inferred: AudioHandle::for_test already gives the engine side a channel seam; no mpv fake exists
result: open

