# The bitrate of a fragmented mp4 can count the picture

Left over from 242 (user, 2026-12-27: keep the present behaviour in 0.6.2, do this later).

A fragmented mp4 (`mvex`, `moof` boxes) has no sample tables in `moov`, so `audio::mp4::audio_traks` returns nothing. The row keeps lofty's bitrate, which can count the picture, and the number can differ between the video window on and off. 2 of the 8 `.mp4` files found on br-main are fragmented.

- Needs: the audio sample sizes from every `moof`/`traf`/`trun`, with a bound on the reading.
- Done when: such a file shows the bitrate of its first audio track, the same with the video window on and off.
