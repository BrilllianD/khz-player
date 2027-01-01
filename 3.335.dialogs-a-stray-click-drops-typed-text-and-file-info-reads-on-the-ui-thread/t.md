# Dialogs: a stray click drops typed text, and File info reads on the UI thread

🟡 A click beside the prompt throws the typed text away. the prompt treats a backdrop click as Cancel, so a stray click drops a typed path, URL or name without a question. The tag window (`tag_dialog.rs:472`) and the fields of File info (`info_dialog.rs:304`) ignore that click for exactly this reason. The cost is leverage: all prompt kinds inherit the weaker rule.

🟡 File info reads the file on the UI thread. opening File info runs `tag_write::supported` and `tags::source_url`, and "Edit" runs `tags::read`, all inside the paint. On a sleeping disk or a network folder that does not answer, the window freezes until the read returns; the tag window does the same reads in the `tag-read` job. This is an old finding that the code still shows; the cost is leverage, as every opening of the dialog pays for it. The first two reads happen once per opening, not on each repaint.

- Where: src/ui/prompt_dialog.rs:70; src/ui/info_dialog.rs:167, src/ui/info_dialog.rs:168, src/ui/info_dialog.rs:327
- Done when:
  - with text typed in the prompt, a click beside it leaves the prompt open with its text, and Escape still closes it.
  - File info opens and repaints while a read of its file is blocked.
