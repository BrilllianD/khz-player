# Unknown or unsupported audio: "0 kHz", HE-AAC and multichannel limits

Open task 323 is about the wording of the error for files that cannot play.

🟡 `TrackInfo` uses 0 for an unknown rate, and the player then shows "0 kHz". For a video the app fills the decoder's record by hand, with rate 0 and two channels when the library has no such values. It never has them for WebM and MKV files, as `src/library/tags.rs:211` reads only their length and title. The info line wraps the 0 in `Some`, so such a video reads "0 kHz" and "stereo", while the line has "--" for an unknown rate. This costs leverage: every reader must know that 0 means unknown. It is old finding AB26, still there, now with its visible effect. The field `codec` of the same record is read only by a test.

🟡 HE-AAC with explicit SBR and files with more than two AAC or Opus channels do not play, and the README does not say so. The symphonia AAC decoder refuses `sbr_present` and more than two channels, and the libopus adapter refuses more than two channels. The README names AAC and Opus as supported without a limit, and docs/design.md:137 promises a downmix of more than two channels, which for these two codecs can never run. Open task 323 is about the wording of the error, not about this limit.

- Where: src/app/transport.rs:582, src/app/transport.rs:583, src/ui/main_panel.rs:225; src/audio/decoder.rs:738, README.md:14-15
- Done when:
  - an unknown rate and channel count are `None` in the record, a video without them shows "-- kHz", and a test covers it.
  - the README names the limit next to the unsupported formats, or a 5.1 and an HE-AAC fixture play.
