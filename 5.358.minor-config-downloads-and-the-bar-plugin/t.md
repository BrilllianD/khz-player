# Minor: config, downloads and the bar plugin

Minor findings (🔵) of the audit, grouped by area. They were reported from reading the code and were not verified by a second reader, so check each one before changing anything, and drop the ones that no longer hold. Each numbered item has its own place and its own check. The task is done when each item is fixed or dropped with a reason.

1. With no track the mouse cannot open the panel. The title button is invisible when its text is empty. The player publishes no title before its first track, so with an empty playlist only the play button shows, while README says that a click on the title opens the panel.
   - Where: contrib/omarchy-plugin/BarWidget.qml:95
   - Done when: the title button shows a fallback such as "khz-player" when the track title is empty.

2. A line break in a page title can inject a protocol line. The title is printed as it is, and each line that starts with `KHZ|` is parsed. A page title that holds a line break followed by `KHZ|F|/some/path` adds a false file to the result. No removal of line breaks was seen in the yt-dlp code path. The effect is limited to a wrong row in the playlist.
   - Where: src/download.rs:704, src/download.rs:334
   - Done when: the title is printed in an escaped form (for example `%(title)j`), and a parser test with a line break in the title gives one title event.

3. A download folder whose name holds `$NAME` is redirected. yt-dlp expands environment variables in `-P home:<dir>`. For a folder such as `/music/$HOME mix` the app creates the real folder, but the files go to the expanded path.
   - Where: src/download.rs:711
   - Done when: a folder name with the text of a set variable is escaped or refused with a message.

4. The audio link pattern is quadratic on long word runs. The optional `([\w-]+)\s*=` prefix is tried from each start position. A page with one unbroken run of 100 000 or more word characters makes the search very slow. This was reasoned from the pattern and not measured.
   - Where: src/ytdlp_plugin.py:139
   - Done when: the prefix has a length limit, and the plugin test covers a page with a long run.

5. A config value of `[window]` is dropped silently and has no upper limit. Negative or non-finite window sizes are removed without a notice, and a very large size is accepted.
   - Where: src/config.rs:544
   - Done when: a size above a sane limit is clamped, and a test covers it.

6. Temporary config files of a crash are never removed. A crash between the write and the rename leaves `.config.toml.<pid>.<n>.tmp` in the config folder. No later start removes it.
   - Where: src/config.rs:837
   - Done when: a start with the lock held removes old files of this pattern, covered by a test.

7. A save replaces a symlinked config.toml with a regular file. The save renames over the path. Users who keep `config.toml` as a link into a dotfiles folder lose the link at the first save, and later changes no longer reach their repository. Neither README nor the man page says so.
   - Where: src/config.rs:921
   - Done when: the save writes to the target of the link, or the documents name the behaviour.

8. Previous, play and next have no tooltip. The three main buttons show only a glyph, while shuffle and repeat next to them have a `tooltipText`.
   - Where: contrib/omarchy-plugin/Panel.qml:199, contrib/omarchy-plugin/Panel.qml:209, contrib/omarchy-plugin/Panel.qml:220
   - Done when: all five buttons have a `tooltipText` from i18n/en.json.

9. Credentials typed in the GNOME proxy host field reach the log. A host such as `user:pass@proxy` holds a colon, so it is put in brackets as an IPv6 address. The URL is broken, and it is logged at info level with the password. The proxy is never in argv, which is right.
   - Where: src/proxy.rs:41, src/proxy.rs:74
   - Done when: a test with such a host gives a valid URL or none, and the log line holds no user information.
