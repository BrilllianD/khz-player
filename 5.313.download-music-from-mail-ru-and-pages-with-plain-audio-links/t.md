# Download music from Mail.ru and pages with plain audio links

The user asked for a mechanism for my.mail.ru and similar sites. yt-dlp asks Mail.ru for files over http (404; https works) and has no playlist support. Ship a yt-dlp plugin with the player, unpacked into the job directory and passed by PYTHONPATH: Mail.ru songs, search, playlists, albums and artists; for unsupported pages, the audio links found in the page.
