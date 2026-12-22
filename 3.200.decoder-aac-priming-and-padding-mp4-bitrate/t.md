# Decoder: AAC priming and padding, mp4 bitrate

symphonia's mp4 and AAC path trims no encoder delay or padding, so the ~1024 priming frames
and the end padding of every M4A play and break gapless between AAC tracks; the test accepts
45600..=50400 frames for a 1 s file (RY19). The bitrate of an mp4 with video divides the whole
file size by the audio duration and shows the video bitrate (RY20). MP3 and FLAC are never
decoded in tests (RY23).

- Where: `src/audio/decoder.rs:298,355-362,450,1120-1128`
- Done when: a 1 s 48 kHz AAC `.m4a` decodes to 48000 frames (±1); `kbps` of
  `fixtures::mp4_extra_tracks` is within 20 % of the AAC stream; LAME MP3 and FLAC fixtures pin
  length and seek.
