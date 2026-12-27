# Video downloads from YouTube are 360p whatever the height limit

Found in hand-check walkthrough 222 (0.6.2 list, slice 4).

Steps: `keep_video = true`, `max_height = 1080`, download a YouTube video that has 1080p.
Expected: 1080p H.264 picture with sound.
Actual: format 18, 360p. Three of three videos tried (`3DD4pgL5bS4`, `aqz-KE-bpKQ`, `dQw4w9WgXcQ`), yt-dlp 2026.12.12.

Cause (proven with `yt-dlp -s`): `build_args` in `src/download.rs` passes `-f bv*[height<=?H]+ba/b[height<=?H] -S vcodec:h264,acodec:aac`. `bv*` also matches files that already have sound, and the sort puts codecs before resolution. A picture-only format has no audio codec, so format 18 (H.264 with AAC) ranks above 1080p H.264. In the code since 9aaece3 (2026-11-27), so v0.6.1 has it too; not a regression.

Checked with the same `-f`: `-S res,vcodec:h264,acodec:aac` picks 137+140 or 299+258 (1080p H.264 with AAC) on all three. `-S vcodec:h264` also gives 1080p, but the sound is Opus on two of them.

- Done when: the three videos above resolve to 1080p H.264 with AAC, and a test pins the arguments.
