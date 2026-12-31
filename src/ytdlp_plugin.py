"""yt-dlp plugin of khz-player: music sites that yt-dlp does not handle, or handles wrongly.

The player unpacks this file for every download and puts it on PYTHONPATH (see `download.rs`).
Checked 2026-12-30 with yt-dlp 2026.12.12. Test: `scripts/ytdlp-plugin-test.py`.
"""
import hashlib
import json
import re
import urllib.parse

from yt_dlp.extractor.common import InfoExtractor
from yt_dlp.extractor.generic import GenericIE
from yt_dlp.extractor.mailru import MailRuMusicIE as _SongIE
from yt_dlp.extractor.mailru import MailRuMusicSearchIE as _SearchIE
from yt_dlp.postprocessor.ffmpeg import FFmpegPostProcessor
from yt_dlp.utils import ExtractorError, int_or_none, unescapeHTML

# Else yt-dlp would take the imported classes for extractors of this plugin.
__all__ = ['BiliBiliLanguageIE', 'MailRuMusicIE', 'MailRuMusicListIE', 'MailRuMusicSearchIE']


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


class BiliBiliLanguageIE(InfoExtractor):
    """`bilibili.com/en/video/...`: yt-dlp knows the address only without the language."""

    IE_NAME = 'bilibili:language'
    _VALID_URL = r'https?://(?:www\.)?bilibili\.com/[a-z]{2}(?:-[a-zA-Z]+)?/(?P<id>video/.+)'

    def _real_extract(self, url):
        return self.url_result(f'https://www.bilibili.com/{self._match_id(url)}')


class _OwnTagsPP(FFmpegPostProcessor):
    """Keeps the title and the date of a plain audio file.

    For such a file yt-dlp knows only its name and the date on the server, and would write these.
    """

    @classmethod
    def pp_key(cls):
        return 'Metadata'  # the player shows it as the stage

    def run(self, info):
        try:
            found = self.get_metadata_object(info['filepath'])
        except Exception as e:  # no ffprobe, or it cannot read the file: tags as before
            self.write_debug(f'own tags not read: {e}')
            return [], info
        own = set()
        # Ogg has its tags in the stream. A cover is a stream too, with a title of its own.
        sound = [s for s in found.get('streams', []) if s.get('codec_type') == 'audio']
        for part in (*sound, found.get('format', {})):
            own.update(k.lower() for k, v in part.get('tags', {}).items() if v.strip())
        if 'title' in own:
            info['track'] = ''  # is asked before `title`, and an empty value is not written
        if 'date' in own:
            info.pop('upload_date', None)
        return [], info


class _AudioLinksIE(GenericIE, plugin_name='khz'):
    """The fallback for unknown pages: also takes the audio files that the page links to."""

    # A quoted string, with the name of the HTML attribute or variable that holds it.
    _AUDIO_LINK = r'''(?ix)
        (?:([\w-]+)\s*=\s*)?["']
        ([^"'<>\s]+?\.(mp3|flac|ogg|oga|opus|m4a|m4b|aac|wav|aiff?|wma|ape)(?:[?\#][^"'<>\s]*)?)["']'''

    def _real_extract(self, url):
        info = super()._real_extract(url)
        if info.get('direct'):
            # yt-dlp takes this key from the format that it downloads, not from the file's info.
            for file in info.get('formats') or [info]:
                file['__postprocessors'] = [_OwnTagsPP(self._downloader)]
        return info

    def _extract_embeds(self, url, webpage, *, urlh=None, info_dict={}):
        embeds = list(super()._extract_embeds(url, webpage, urlh=urlh, info_dict=info_dict))
        if embeds:
            return embeds
        base = urlh.url if urlh else url
        cover = info_dict.get('thumbnail')
        files = {}
        for holder, link, ext in re.findall(self._AUDIO_LINK, webpage):
            holder = holder.lower()
            # A bare file name is a link only where an address belongs, else it is a label.
            if holder in ('download', 'title', 'alt') or (
                    '/' not in link and not re.match(r'(?:href|src|data-)', holder)):
                continue
            try:
                if '\\' in link:  # a JSON string in a script
                    link = json.loads(f'"{link}"')
                link = urllib.parse.urldefrag(urllib.parse.urljoin(base, unescapeHTML(link))).url
                path = urllib.parse.urlparse(link).path
            except ValueError:
                continue
            if not link.startswith(('http://', 'https://')):
                continue
            name = urllib.parse.unquote(path.rpartition('/')[2])
            name = name.rpartition('.')[0]
            files.setdefault(link, {
                # The file name alone can repeat: /disc1/intro.mp3, /disc2/intro.mp3
                'id': hashlib.md5(link.encode(errors='replace')).hexdigest()[:10],
                'title': name.replace('_', ' ').strip() or 'audio',
                'url': link,
                'ext': ext.lower(),
                'vcodec': 'none',
                # yt-dlp fails on a relative address
                'thumbnail': urllib.parse.urljoin(base, cover) if cover else None,
                'http_headers': {'Referer': base},
                '__postprocessors': [_OwnTagsPP(self._downloader)],
            })
        if files:
            self.report_detected('audio link', len(files))
        return list(files.values())
