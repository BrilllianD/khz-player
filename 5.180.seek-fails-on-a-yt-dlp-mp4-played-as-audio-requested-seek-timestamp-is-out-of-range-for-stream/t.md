# Seek fails on a yt-dlp mp4 played as audio ("requested seek timestamp is out-of-range for stream")

Found in the 0.4.0 manual walkthrough (2026-12-17, release build of a3ce464). With video playback off, the downloaded mp4 plays as audio, but every seek fails and shows an error:

WARN khz_player::audio::engine: seek: seek failed: seek error: requested seek timestamp is out-of-range for stream

File: a yt-dlp download with Keep video (merge to mp4, metadata and thumbnail embedded). ffprobe streams: 0 h264 video (time_base 1/15360, 2830.9 s), 1 aac audio (1/44100, 2830.95 s), 2 bin_data data track (1/11289600, duration 637 s, likely chapters), 3 png attached cover. The seek goes through src/audio/decoder.rs (reader.seek(SeekMode::Accurate, SeekTo::Time { track_id: Some(track_id) })) on the default audio track.

Diagnose first (designer): reproduce with a small fixture (ffmpeg: aac + h264 + a chapter/data track + attached png, mp4 container) and check whether symphonia's isomp4 seek fails because of the extra tracks (data track shorter than the seek target, or the cover/video track), the edit list, or the time base conversion. Fix in the decoder (e.g. a fallback seek, or ignoring non-audio tracks), with a test on the fixture. Also check the same file with video on (mpv path) is unaffected. Release blocker candidate for 0.4.0: video-as-audio is a 0.4.0 feature. Source file kept at /tmp/khz-media/Downloads/ (wiped on reboot; re-download any long YouTube video with Keep video).
