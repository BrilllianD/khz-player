# Clearer messages for files that cannot play, and for a seek without a length

Found by the manual test of 0.9.1, report: ~/.claude/plans/khz-0.9.1/manual/report.md (findings 7 and 9). An empty or broken file says "unsupported format: unsupported feature: core (probe): no suitable format reader found"; plain words would do. In a WebM without a length in its header a click on the bar and an MPRIS seek do nothing and say nothing, while the arrow keys seek right. Done when: both cases tell the user what is wrong, or the length is found by reading the file.
