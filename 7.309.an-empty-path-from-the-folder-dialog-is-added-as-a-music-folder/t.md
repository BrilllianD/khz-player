# An empty path from the folder dialog is added as a music folder

Found by the hand checks of 0.7.2 (item 9) on 0.9.0, in a headless box where the file dialog was zenity, not the desktop portal.

Steps: Settings, Library, Add folder; type a path that does not exist in the dialog and press OK. Seen: the config gets library_roots = [""], Settings shows a Remove button with no name beside it, and the scan reports 'IO error for operation on : No such file or directory'. The dialog returned an empty path and add_library_roots (src/app/events.rs) took it.

Not checked with the portal dialog.

- Done when: an empty path from the dialog is ignored, with a test.
