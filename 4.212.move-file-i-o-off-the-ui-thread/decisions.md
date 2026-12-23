## 2026-12-23T00:28:59Z — Bronnikov Aleksandr

phase: -
decision: Cache miss defers t_load/t_resume/reenable_video until the off-thread has_video probe answers (one pending slot, token begun at deferral, cleared by a newer load or t_stop); refresh_prefetch on a miss announces no successor and re-runs when the probe lands
why: C6 forbids has_video on the UI thread; routing a miss to the engine or by extension would send video files to the engine, the slice's Must-not-break
evidence: inferred: transport.rs route/t_load and playback.rs refresh_prefetch at 6c421ef
result: open

## 2026-12-23T00:28:59Z — Bronnikov Aleksandr

phase: -
decision: Slice 13 key check proves video routing through refresh_prefetch and plays_as_video, not through t_load to mpv
why: VideoPlayer::new opens a real mpv window (force-window=yes, video feature default); the fake player arrives in Slice 18
evidence: measured: src/video/player.rs:45-70, Cargo.toml default features
result: open

## 2026-12-23T00:42:06Z — Bronnikov Aleksandr

phase: -
decision: Video probes are limited to one in flight per purpose (current request, prefetch); a newer path waits for the running probe
why: Blocking probes cannot be cancelled, and one thread per miss could pile up on a slow mount. Cost: a probe that never returns holds its slot, so later uncached loads wait until video is disabled (which dispatches them at once) or the app restarts
evidence: inferred: tags::has_video is blocking file I/O with no timeout
result: open

## 2026-12-23T00:53:11Z — Bronnikov Aleksandr

phase: -
decision: 212b: library upsert and reload run on a library-upsert job with its own connection (db::default_path); the reload is applied only when no scan runs and library_gen is unchanged since the spawn, else a reload-only job follows (scan running: dropped, the scan end reloads)
why: a scan that ends while the job runs may have loaded the library before or after the job's commit; applying either snapshot blindly can install stale data
evidence: inferred: src/app/events.rs:396 replaces library at scan end; scanner and job both write through separate connections
result: open

## 2026-12-23T00:53:11Z — Bronnikov Aleksandr

phase: -
decision: 212c: remove-missing check runs on a remove-dead job per request, kept in a Vec with an AddTarget that delete_playlist retargets; the result is a set of dead paths applied by path via Playlist::remove_paths; Playlist::remove_dead is deleted
why: indices go stale when the list is edited while the job runs; AddTarget plus retarget already handles deleted lists for add and download jobs
evidence: measured: src/app/playlists.rs:265-274 retargets add_job, add_queue and dl.queue
result: open

## 2026-12-23T01:20:20Z — Bronnikov Aleksandr

phase: -
decision: A lost reload-only upsert is not retried; only a lost upsert that carried tracks sets reload_owed (168e023)
why: a job that panics on load would otherwise respawn and toast without end
evidence: inferred: flush_download_pending starts a new job each frame while reload_owed is set
result: open

## 2026-12-23T01:22:51Z — Bronnikov Aleksandr

phase: -
decision: The owed library reload is cleared when an upsert's reload is applied, not when the pending upsert starts
why: A batch whose rows all fail to upsert reloads nothing, so clearing at start would drop the owed reload
evidence: measured: with the clear at start, test failed_pending_upsert_keeps_the_owed_reload fails with 0 reload jobs instead of 1
result: open

