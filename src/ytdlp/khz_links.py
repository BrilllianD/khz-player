"""Audio links on unknown pages: the fallback extractor of the khz-player yt-dlp plugin.

The player unpacks this file for every download and puts it on PYTHONPATH (see `download.rs`).
Checked 2026-12-30 with yt-dlp 2026.12.12. Test: `scripts/ytdlp-plugin-test.py`.
"""
import hashlib
import json
import re
import urllib.parse

from yt_dlp.extractor.generic import GenericIE
from yt_dlp.postprocessor.ffmpeg import FFmpegPostProcessor
from yt_dlp.utils import unescapeHTML

# The override registers itself; no new extractor of this module is listed for yt-dlp.
__all__ = []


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
        (?:([\w-]{1,60})\s*=\s*)?["']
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
