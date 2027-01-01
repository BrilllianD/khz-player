"""Bilibili with a language in the address, for the khz-player yt-dlp plugin."""
from yt_dlp.extractor.common import InfoExtractor

__all__ = ['BiliBiliLanguageIE']


class BiliBiliLanguageIE(InfoExtractor):
    """`bilibili.com/en/video/...`: yt-dlp knows the address only without the language."""

    IE_NAME = 'bilibili:language'
    _VALID_URL = r'https?://(?:www\.)?bilibili\.com/[a-z]{2}(?:-[a-zA-Z]+)?/(?P<id>video/.+)'

    def _real_extract(self, url):
        return self.url_result(f'https://www.bilibili.com/{self._match_id(url)}')
