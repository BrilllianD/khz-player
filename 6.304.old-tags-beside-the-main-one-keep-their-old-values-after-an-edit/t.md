# Old tags beside the main one keep their old values after an edit

Found in the manual test of 0.9.0 (~/.claude/plans/khz-0.9.0/manual-test-report.md, M1). An edit writes only the main tag of the format. An ID3v1 or APE tag in an MP3 and the RIFF INFO list of a WAV keep the old title, album and so on, and readers that fall back to them (mutagen, ffprobe) show changed or emptied values. By design in 0.9.0 (outline-constraints.md, C4), said in README.

To decide by the user: leave it, update the old tags too, or offer to remove them.
Where: src/library/tag_write.rs. The safety check compares all bytes outside the main tag, so it would have to know the old tags.
Done when: after an edit no tag of the file shows an old value of an edited field, and the rest of the file is proven unchanged as today.
