# Seek: the first frames are wrong in MP3 and M4A, and Opus lands 6.5 ms early

Found by the loop spike (/mem/projects/khz-player/notes/ab-loop-spike.md), against a straight decode of the same file.
- MP3 and M4A: after Decoder::seek the first frames differ, up to 0.33 of full scale. Decoding 0.05 s earlier and dropping that lead makes them exact.
- Opus: every seek starts 312 frames (the pre-skip) too early, and needs about 0.2 s of lead to settle.
Today the fade after a seek may hide most of it; not checked by ear.
Where: Decoder::seek in src/audio/decoder.rs.
