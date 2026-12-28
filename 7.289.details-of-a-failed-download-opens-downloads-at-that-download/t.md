# Details of a failed download opens Downloads at that download

With several failed downloads every message reads alike, and its Details opens Downloads at the top, oldest first. In a low window the newest failure is out of view.

Proposal: Details scrolls Downloads to the row the message is about.

Where: toasts in src/ui/mod.rs, src/ui/jobs_dialog.rs, download_failed in src/app/mod.rs.
Origin: finding F4 of the review of slice 4 of 0.7.2. Not picked by the user yet.
