# yt-dlp plugin: one failed import removes all extractors

🟡 One changed name in yt-dlp switches off the whole plugin, and the player blames the address. all plugin classes are in one file that imports yt-dlp internals at the top, and yt-dlp 2026.12.12 reacts to an import error by printing a traceback to stderr and going on without the module. After one upstream rename in `mailru`, the audio link pages and the Bilibili addresses stop working too. The later `ERROR:` line replaces the traceback as the cause, so an "Unsupported URL" failure reads "this address is not supported". The cost is locality: a fault in one extractor is paid by all of them and hidden from the module that could report it. `scripts/ytdlp-plugin-test.py` can show such a break, but `CLAUDE.md` asks for it only when the plugin changes, not when yt-dlp is updated.

- Strength: Worth exploring
- Where: src/ytdlp_plugin.py:13, src/ytdlp_plugin.py:14, src/download.rs:955, src/download.rs:577
- Done when: a test copy of the plugin with a broken `mailru` import still handles an audio link page, and a plugin that did not load is named in the log or in the download's details.
