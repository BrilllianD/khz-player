## 2026-12-26T02:16:52Z — Bronnikov Aleksandr

Also take the leftover from the 221 review (minor, by reading, no test): at 4 hung probes, with a stale prefetch_wait and two answers in one handle_probe_events call, one video can play once as audio. Smallest fix: before the answers loop in handle_probe_events add self.video_probe.extend(answers.iter().cloned()).

