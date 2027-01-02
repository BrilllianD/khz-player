# A FLAC cut without encoding: seeks land at the wrong place

Found while fixing slice 9 of 0.9.2, read from code, not measured. Older than 0.9.2.

`ffmpeg -ss 3 -i a.flac -c copy b.flac` keeps the frame numbers of the source, so the first packet of b.flac stands at about 3 s. `Timing::new` (`src/audio/decoder.rs`) takes 0 as the origin of native FLAC. So `seek(4 s)` plays what a straight play gives at about 1 s, and the clock is off by 3 s until the track ends. A seek below 3 s plays from the start.

Take care: symphonia refuses a seek above the frame count in STREAMINFO, which counts from 0.

Done when: in such a file the frames after a seek equal those of a straight decode from the returned position.
