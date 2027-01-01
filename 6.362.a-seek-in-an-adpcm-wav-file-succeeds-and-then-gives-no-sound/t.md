# A seek in an ADPCM WAV file succeeds and then gives no sound

Found while planning slice 9 of 0.9.2; 0.9.1 has it too. Not part of 0.9.2.

- Steps: make a WAV with ffmpeg (-c:a adpcm_ms or adpcm_ima_wav, a few seconds of noise), play it, seek.
- Actual: Decoder::seek returns a position, then no frames follow.
- Expected: sound from the place of the seek, or an error, so that the player says that the file cannot be seeked.
- Where: src/audio/decoder.rs, seek and next_frames. Seen by the designer on a build of 0.9.1, not checked again.
- Done when: a test seeks in both kinds of ADPCM WAV and gets the frames of a straight decode, or the seek fails with a message.
