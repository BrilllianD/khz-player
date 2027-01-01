"""Mail.ru Music extractors of the khz-player yt-dlp plugin."""
import json
import re
import urllib.parse

from yt_dlp.extractor.mailru import MailRuMusicIE as _SongIE
from yt_dlp.extractor.mailru import MailRuMusicSearchIE as _SearchIE
from yt_dlp.utils import ExtractorError, int_or_none, unescapeHTML

# Else yt-dlp would take the imported classes for extractors of this plugin.
__all__ = ['MailRuMusicIE', 'MailRuMusicListIE', 'MailRuMusicSearchIE']


def _https(url):
    """Mail.ru answers 404 to http:// for files that it serves over https://."""
    return re.sub(r'^(?:https?:)?//', 'https://', url)


def _mailru_track(data):
    """The info dict for the track data in a Mail.ru page; None for a track without a file."""
    data = {k: unescapeHTML(v) if isinstance(v, str) else v for k, v in data.items()}
    if not data.get('url') or not data.get('file'):
        return None
    artist, track = data.get('author'), data.get('name')
    # "<artist>-<album>-<year>-<id>", with "_" for a space
    m = re.fullmatch(r'(.+)-(\d{4})-\d+', urllib.parse.unquote(data.get('albumUrlTextHtml') or ''))
    album = m and m.group(1).removeprefix(f'{data.get("authorUrlTextHtml") or ""}-').replace('_', ' ')
    return {
        'id': data['file'],
        'title': ' - '.join(filter(None, (artist, track))) or data['file'],
        'url': _https(data['url']),
        'ext': 'mp3',
        'vcodec': 'none',
        'track': track,
        'artist': artist,
        'album': album,
        'release_year': int_or_none(m and m.group(2)),
        'duration': int_or_none(data.get('durationInSeconds')),
        'thumbnail': data.get('albumCoverURL') or None,
    }


class MailRuMusicIE(_SongIE):
    """A song. The built-in extractor searches for it by title and often misses it."""

    def _real_extract(self, url):
        audio_id = self._match_id(url)
        webpage = self._download_webpage(url, audio_id)
        track = _mailru_track(self._search_json(r'"track"\s*:', webpage, 'track data', audio_id))
        if not track:
            raise ExtractorError('Mail.ru has no file for this song', expected=True)
        return track


class MailRuMusicSearchIE(_SearchIE):
    @staticmethod
    def _extract_track(t, fatal=True):
        track = _SearchIE._extract_track(t, fatal)
        if track:
            track['url'] = _https(track['url'])
        return track


class MailRuMusicListIE(_SongIE):
    IE_NAME = 'mailru:music:list'
    IE_DESC = 'Mail.ru Music playlists, albums and artists'
    _VALID_URL = r'https?://my\.mail\.ru/+music/+(?:playlists|albums|artists)/+(?P<id>[^/?#&]+)'
    _TESTS = []

    def _real_extract(self, url):
        list_id = urllib.parse.unquote(self._match_id(url))
        webpage = self._download_webpage(url, list_id)
        tracks = {}
        for data in re.findall(r'(?s)<script[^>]+class="data-song"[^>]*>(.+?)</script>', webpage):
            try:
                track = _mailru_track(json.loads(data))
            except (ValueError, AttributeError):
                self.report_warning('Skipping a song with unreadable data')
                continue
            if track:
                tracks.setdefault(track['id'], track)
        if not tracks:
            raise ExtractorError('No songs found on this Mail.ru page', expected=True)
        return self.playlist_result(
            tracks.values(), list_id, self._og_search_title(webpage, default=None))
