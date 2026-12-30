# Bilibili addresses with a language fail to download

https://www.bilibili.com/en/video/<BV id>/ is not known to yt-dlp: the generic extractor takes it and
ends with "The extracted extension ('html') is unusual". The same address without /en/ works.
Pass such addresses on without the language in src/ytdlp_plugin.py.
