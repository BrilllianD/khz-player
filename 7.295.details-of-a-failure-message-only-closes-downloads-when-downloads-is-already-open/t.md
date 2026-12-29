# "Details" of a failure message only closes Downloads when Downloads is already open

While Downloads is open, the message of a new failed download is dimmed behind it. A click on its Details closes Downloads and the list does not move to that download.

Steps: queue more failing downloads than fit, open Downloads, scroll, press Retry on a row, click Details in the new message.
Seen 2 of 2 in 0.7.3 and 1 of 1 in 0.7.2. Whether a second click then opens Downloads at the row was not verified.
Origin: finding M1 of the manual test of 0.7.3 (/home/bronnikov/.claude/plans/khz-0.7.3/manual-test-report.md).
