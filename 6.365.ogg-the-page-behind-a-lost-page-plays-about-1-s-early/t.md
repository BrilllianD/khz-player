# Ogg: the page behind a lost page plays about 1 s early

Found by the review of slice 9 (0.9.2), from reading symphonia-format-ogg 0.6.1, `src/logical.rs`, `read_page_init`.

When a page of an Ogg file is damaged, the reader gives the next page the end time of the page before the loss. So that page (about 1 s) plays right after the sound before the damage, then comes the silence, and from the page after it everything stands at its place. When the second-last page is lost, no later page shows the jump and the end stays short. 0.9.1 shifted everything behind the damage.

Fix: find the hole by page sequence and granule before giving out the page behind it; needs an own look at the page headers, or a fix in symphonia.

Done when: a damaged Ogg Vorbis, Opus and Ogg FLAC file equals the intact one in all frames outside the hole, also with a lost second-last page.
