# Artist and album of a WebM or MKV are not read

Found by the manual test of 0.9.1, report: ~/.claude/plans/khz-0.9.1/manual/report.md (finding 5). A WebM made by ffmpeg with title, artist and album shows only the title; the library puts it under "Unknown Artist", and the bitrate shows "---". Same in 0.9.0. Done when: artist and album are read, with a test on a file made by ffmpeg.
