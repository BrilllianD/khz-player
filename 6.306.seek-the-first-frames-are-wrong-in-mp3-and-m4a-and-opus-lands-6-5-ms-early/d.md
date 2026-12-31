## 2026-12-31T02:54:55Z — claude

The user relaxed C6 on 2026-12-31: lead 0.2 s for MP3 and AAC; AAC exact except the noise bands of PNS. The slice stays in 0.9.1.

## 2026-12-31T03:50:39Z — claude

Slice 5 task 2 of 0.9.1.

## 2026-12-31T04:00:07Z — claude

Task 2 done in f9ca72c, pushed: exact frames after a seek in MP3, AAC and Opus in Ogg and MP4. Found on the way: Opus in MP4 lost its first 13.5 ms (pre-skip read with the wrong byte order), fixed too. A target less than one lead past the end now seeks and gives no frames; the engine never asks for one. Next: task 3, WebM and MKV.

## 2026-12-31T04:05:07Z — claude

Task 3 done in 8f8edfd, pushed: WebM and MKV with Opus seek exactly. Not exact, but no longer seconds away: FLAC and PCM in MKV up to 21 frames off, MP3 in MKV up to 1126 frames (26 ms). Next: task 4, the key check, with ffmpeg 6 and seek times.

## 2026-12-31T04:22:14Z — claude

Key check done in a841dbb, pushed: 35 rows green with ffmpeg 9.1 and 6.1.1; medians on one-hour files at most 4.5 ms. Review of 2e309b4..a841dbb is running.

## 2026-12-31T04:26:06Z — claude

Reviews of 2e309b4..a841dbb: 4 yellow, no red. Fix wave: Opus in MP4 with a time scale other than 48000, WebM with clusters over 12 s, the length of WebM for the engine, missing tests.

## 2026-12-31T04:36:47Z — claude

Fix wave in 4de18d9, pushed. The long-cluster fault did not exist: symphonia's wrong times are early, never late; the new start stays because it ends the triple read past the end. Re-review is running.

## 2026-12-31T04:42:05Z — claude

Re-review found a regression of the fix wave: seeks failed in files with an uneven time scale (mkvmerge, sound only). Fixed with a test, pushed. The reviewer checks it on its own files at 20833 ns.

## 2026-12-31T04:44:18Z — claude

Done in f9ca72c, 8f8edfd, a841dbb, 4de18d9, 9d8f4b8. Every seek equals a straight decode in 36 rows, with ffmpeg 9.1; the first 35 also with 6.1.1. Limits: AAC with PNS noise differs in the noise bands; other codecs than Opus in MKV are not exact (FLAC and PCM up to 21 frames, MP3 26 ms); an MKV with video reads about 34 s before the target.

