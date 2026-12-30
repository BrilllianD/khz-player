# WAV and AIFF downloads end with an error at the cover step

With -x, yt-dlp cannot embed a cover into .wav/.aiff, exits 1 and the player reports a failed download. Convert exactly these to FLAC with --recode-video 'wav>flac/aiff>flac/aif>flac'; other codecs and the user's --audio-format stay as they are.
