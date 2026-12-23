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

## 2026-12-23T03:05:36Z — Bronnikov Aleksandr

phase: -
decision: Slice 18: Player::play returns Play::Reload{path,gain} for mpv Stopped+unloaded; the reload routing and the parked-request guard stay in App::t_play. Engine Winamp rules stay inside the engine thread; the engine adapter is checked on its command channel only
why: Reload needs routing, probes and the deferred request, which are app concerns; moving engine rules would change behaviour
evidence: measured: transport.rs t_play Stopped arm calls t_load guarded by self.deferred; engine.rs Command::Play arm
result: open

## 2026-12-23T03:05:36Z — Bronnikov Aleksandr

phase: -
decision: Slice 18 sized as one adapter task W 5 plus key check W 1 (ΣW 6), no 18a/18b split
why: Rubric: 7-8 files base 2, +2 new interface, +1 fake test infrastructure; outline estimate 7 over-counted
evidence: inferred: file list in slice-18.md Task 1
result: open

## 2026-12-23T03:29:53Z — Bronnikov Aleksandr

phase: -
decision: The key test allows one engine command on the mpv run after a Started reply: PrefetchNext(None), asserted exactly; the plan said the engine hears nothing from row 2 on
why: A started track calls refresh_prefetch, which drops the engine successor on the video backend; this is unchanged behaviour since e390e7c, so the test pins it and still allows nothing else
evidence: measured: without it the row 't_play while Playing' on mpv failed with [PrefetchNext(None)]
result: open

## 2026-12-23T03:42:08Z — Bronnikov Aleksandr

phase: -
decision: Slice 19: ui reads the engine-published speed through a plain App::speed() getter in src/app/playback.rs; the speed-wait check (speed_wait_since, speed_repaint, SPEED_PUBLISH_WAIT) stays in src/ui/main_panel.rs
why: Smallest interface; the wait is a paint concern that already takes ctx and app.ui, and its pure part speed_repaint is already unit-tested there; moving it would add an App method returning repaint delays for no extra protection
evidence: inferred: src/ui/main_panel.rs:150-161 is the only outside reader of App.audio; benches/perf.rs and src/main.rs touch neither field
result: open

