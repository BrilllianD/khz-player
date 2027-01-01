#!/usr/bin/env python3
"""Offline test of the yt-dlp plugin modules in src/ytdlp/ against the installed yt-dlp.

Run: scripts/ytdlp-plugin-test.py
"""
import functools
import http.server
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent


def copy_plugins(package):
    """Copies the plugin modules of the repo into `package`, as `unpack_plugin` does."""
    package.mkdir(parents=True, exist_ok=True)
    for src in sorted((ROOT / 'src/ytdlp').glob('*.py')):
        shutil.copy(src, package / src.name)


# The yt-dlp program is a zip with the package; a pip install has it on sys.path already.
sys.path.append(shutil.which('yt-dlp') or sys.exit('yt-dlp not found'))
_dir = tempfile.TemporaryDirectory()
_package = pathlib.Path(_dir.name, 'yt_dlp_plugins/extractor')
copy_plugins(_package)
sys.path.append(_dir.name)

import yt_dlp  # noqa: E402

SONG = {
    'file': 'a850', 'url': '//moosic.my.mail.ru/file/a850.mp3?k2=15', 'name': 'Rock &amp; Roll',
    'author': 'Some Band', 'authorUrlTextHtml': 'Some_Band', 'durationInSeconds': '259',
    'albumUrlTextHtml': 'Some_Band-First_Album-2021-1245', 'albumCoverURL': 'https://x/c.jpg',
}
SITE = 'https://my.mail.ru/music'


def script(song):
    return f'<script class="data-song" type="text/plain">\n{json.dumps(song)}\n</script>'


class PluginTest(unittest.TestCase):
    def extract(self, url, page):
        """The result of the extractor that yt-dlp picks for `url`, with `page` as its answer."""
        ydl = yt_dlp.YoutubeDL({'quiet': True, 'no_warnings': True})
        self.addCleanup(ydl.close)
        ie = next(ie for ie in ydl._ies.values() if ie.suitable(url))
        ie = ydl.get_info_extractor(ie.ie_key())
        ie._download_webpage = lambda *a, **k: page
        return ie, ie._real_extract(url)

    def test_song(self):
        page = '<script>{"track": %s, "x": 1}</script>' % json.dumps(SONG)
        _, r = self.extract(f'{SITE}/songs/some-band-rock-a850cec3011c4477623708ef78dbfcc0', page)
        self.assertEqual(r['url'], 'https://moosic.my.mail.ru/file/a850.mp3?k2=15')
        self.assertEqual(
            (r['title'], r['artist'], r['track'], r['album'], r['release_year'], r['duration']),
            ('Some Band - Rock & Roll', 'Some Band', 'Rock & Roll', 'First Album', 2021, 259))

    def test_lists(self):
        no_file = {**SONG, 'file': 'b', 'url': ''}
        no_album = {**SONG, 'file': 'c', 'albumUrlTextHtml': ''}
        page = '<meta property="og:title" content="My list">' + ''.join(
            map(script, (SONG, SONG, no_file, no_album))) + '<script class="data-song">{</script><script class="data-song">null</script>'
        for kind in ('playlists/x-1', 'albums/x-1', 'artists/Some%20Band'):
            _, r = self.extract(f'{SITE}/{kind}', page)
            entries = list(r['entries'])
            self.assertEqual([e['id'] for e in entries], ['a850', 'c'], kind)
            self.assertIsNone(entries[1]['album'])
            self.assertEqual(r['title'], 'My list')

    def test_list_without_songs(self):
        with self.assertRaisesRegex(yt_dlp.utils.ExtractorError, 'No songs found'):
            self.extract(f'{SITE}/playlists/x-1', '<html></html>')

    def test_search_uses_https(self):
        ydl = yt_dlp.YoutubeDL({'quiet': True})
        self.addCleanup(ydl.close)
        ie = ydl.get_info_extractor('MailRuMusicSearch')
        track = ie._extract_track({'URL': '//moosic.my.mail.ru/file/a.mp3', 'File': 'a', 'Name': 'N'})
        self.assertEqual(track['url'], 'https://moosic.my.mail.ru/file/a.mp3')

    def test_bilibili_with_a_language(self):
        ie, r = self.extract('https://www.bilibili.com/en/video/BV1xT4y1H75s/?p=2', '')
        self.assertEqual(ie.ie_key(), 'BiliBiliLanguage')
        self.assertEqual(r['url'], 'https://www.bilibili.com/video/BV1xT4y1H75s/?p=2')
        ie = next(ie for ie in ie._downloader._ies.values() if ie.suitable(r['url']))
        self.assertEqual(ie.ie_key(), 'BiliBili')

    def generic(self, page):
        ydl = yt_dlp.YoutubeDL({'quiet': True, 'no_warnings': True})
        self.addCleanup(ydl.close)
        ie = ydl.get_info_extractor('Generic')
        return ie._extract_embeds('https://site.example/a/page', page, info_dict={
            'id': 'page', 'thumbnail': '/c.jpg'})

    def test_audio_links(self):
        got = self.generic(
            '<a href="/f/One_Song.mp3">x</a> <a href="/f/One_Song.mp3">again</a>'
            r'<script>{"url":"https:\/\/cdn.example\/Two%20B.FLAC?k=1\u0026n=2"}</script>'
            '<a href="page.html">y</a> <a href="javascript:x.mp3">z</a>')
        self.assertEqual(
            [(e['url'], e['title'], e['ext']) for e in got],
            [('https://site.example/f/One_Song.mp3', 'One Song', 'mp3'),
             ('https://cdn.example/Two%20B.FLAC?k=1&n=2', 'Two B', 'flac')])
        self.assertEqual({e['thumbnail'] for e in got}, {'https://site.example/c.jpg'})

    def test_audio_link_forms(self):
        got = self.generic(
            '<a href="x.mp3" download="label.mp3" title="t/label.mp3">x</a> <i data-file="y.wma"></i>'
            '<a href="http://[bad/z.mp3">bad</a> <a href="/1/in.mp3#t=30">1</a> <a href="/2/in.mp3?n=x.wav">2</a>'
            '<script>{"name": "label.mp3"}</script>')
        self.assertEqual(
            [e['url'].removeprefix('https://site.example') for e in got],
            ['/a/x.mp3', '/a/y.wma', '/1/in.mp3', '/2/in.mp3?n=x.wav'])
        self.assertEqual([e['ext'] for e in got], ['mp3', 'wma', 'mp3', 'mp3'])
        self.assertEqual(len({e['id'] for e in got}), 4)

    def test_long_run_is_fast(self):
        self.generic('')  # first YoutubeDL loads every extractor; time only the search
        for page in ('a' * 20000 + '<a href="/x.mp3">x</a>',
                     '"' + 'a' * 20000 + '" <a href="/x.mp3">x</a>'):
            t0 = time.monotonic()
            got = self.generic(page)
            self.assertLess(time.monotonic() - t0, 1.0)
            self.assertEqual([e['url'] for e in got], ['https://site.example/x.mp3'])
        got = self.generic('<i data-' + 'a' * 65 + '="/y.mp3"></i>')
        self.assertEqual([e['url'] for e in got], ['https://site.example/y.mp3'])

    def test_a_broken_site_leaves_the_others(self):
        """One module that fails to import must not take the audio-link fallback with it."""
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        site, plugins = pathlib.Path(root.name, 'site'), pathlib.Path(root.name, 'plugins')
        site.mkdir()
        package = plugins / 'yt_dlp_plugins/extractor'
        copy_plugins(package)
        mailru = package / 'khz_mailru.py'
        mailru.write_text('from yt_dlp.extractor.mailru import Gone\n' + mailru.read_text())
        for name in ('one.mp3', 'two.mp3'):
            subprocess.run(
                ['ffmpeg', '-v', 'error', '-f', 'lavfi', '-i', 'sine=d=1', site / name], check=True)
        (site / 'page.html').write_text('<a href="one.mp3">x</a> <a href="two.mp3">x</a>')

        class Quiet(http.server.SimpleHTTPRequestHandler):
            def log_message(self, *_):
                pass

        server = http.server.ThreadingHTTPServer(
            ('127.0.0.1', 0), functools.partial(Quiet, directory=site))
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        threading.Thread(target=server.serve_forever, daemon=True).start()

        env = {k: v for k, v in os.environ.items()
               if k.lower() not in ('http_proxy', 'https_proxy', 'all_proxy')}
        env['PYTHONPATH'] = str(plugins)
        run = subprocess.run(
            [shutil.which('yt-dlp'), '--ignore-config', '--proxy', '', '--simulate',
             '--print', 'title', f'http://127.0.0.1:{server.server_port}/page.html'],
            env=env, capture_output=True, text=True)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(sorted(run.stdout.splitlines()), ['one', 'two'])
        self.assertIn("Error while importing module 'yt_dlp_plugins.extractor.khz_mailru'",
                      run.stderr)

    def test_audio_links_only_as_a_fallback(self):
        got = self.generic('<audio src="/player.mp3"></audio> <a href="/other.mp3">x</a>')
        self.assertEqual([e['formats'][0]['url'] for e in got], ['https://site.example/player.mp3'])
        self.assertEqual(self.generic('<p>nothing</p>'), [])

    def test_own_title_and_date_stay(self):
        """A page and a direct link, from a server on this machine, with the tags of the player."""
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        site, out = pathlib.Path(root.name, 'site'), pathlib.Path(root.name, 'out')
        site.mkdir()
        own = ['-metadata', 'title=Own Title', '-metadata', 'date=2020', '-metadata', 'artist=A']
        # The cover of an MP3 has a title of its own.
        cover = ['-f', 'lavfi', '-i', 'color=s=16x16:d=1', '-map', '0', '-map', '1', '-frames:v', '1',
                 '-c:v', 'png', '-disposition:v', 'attached_pic', '-metadata:s:v', 'title=Front']
        for name, tags in (('own.mp3', own), ('own.wav', own), ('own.ogg', own),
                           ('id3.aiff', ['-write_id3v2', '1', *own]), ('bare.mp3', []), ('cover.mp3', cover)):
            subprocess.run(
                ['ffmpeg', '-v', 'error', '-f', 'lavfi', '-i', 'sine=d=1', *tags, site / name], check=True)
        (site / 'page.html').write_text(
            '<html>' + ''.join(f'<a href="{n}">x</a>' for n in ('own.mp3', 'own.wav', 'own.ogg', 'id3.aiff')))

        class Quiet(http.server.SimpleHTTPRequestHandler):
            def log_message(self, *_):
                pass

        server = http.server.ThreadingHTTPServer(
            ('127.0.0.1', 0), functools.partial(Quiet, directory=site))
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        threading.Thread(target=server.serve_forever, daemon=True).start()

        def tags(page, name):
            folder = out / page
            if not folder.exists():
                opts = {
                    'quiet': True, 'no_warnings': True, 'noprogress': True, 'proxy': '',
                    'format': 'bestaudio/best', 'outtmpl': f'{folder}/%(title)s.%(ext)s',
                    'postprocessors': [
                        {'key': 'FFmpegExtractAudio', 'preferredcodec': 'best'},
                        {'key': 'FFmpegVideoConvertor', 'preferedformat': 'wav>flac/aiff>flac'},
                        {'key': 'FFmpegMetadata'}]}
                with yt_dlp.YoutubeDL(opts) as ydl:
                    ydl.download([f'http://127.0.0.1:{server.server_port}/{page}'])
            shown = json.loads(subprocess.run(
                ['ffprobe', '-v', 'error', '-show_format', '-show_streams', '-of', 'json', folder / name],
                check=True, capture_output=True).stdout)
            audio = next(s for s in shown['streams'] if s['codec_type'] == 'audio')
            found = {**audio.get('tags', {}), **shown['format'].get('tags', {})}
            found = {k.lower(): v for k, v in found.items()}
            return found.get('title'), found.get('date')

        # A page gives the files the same name, so each is alone in its format.
        for page, name in (('page.html', 'own.mp3'), ('page.html', 'own.flac'), ('page.html', 'own.ogg'),
                           ('page.html', 'id3.flac'), ('own.mp3', 'own.mp3'), ('own.wav', 'own.flac')):
            self.assertEqual(tags(page, name), ('Own Title', '2020'), (page, name))
        # A file without a title still gets one from its name.
        for name in ('bare', 'cover'):
            self.assertEqual(tags(f'{name}.mp3', f'{name}.mp3')[0], name)

    def test_generic_stays_last(self):
        ydl = yt_dlp.YoutubeDL({'quiet': True})
        self.addCleanup(ydl.close)
        self.assertEqual(list(ydl._ies)[-1], 'Generic')
        ie = next(ie for ie in ydl._ies.values() if ie.suitable('https://youtu.be/jNQXAC9IVRw'))
        self.assertEqual(ie.ie_key(), 'Youtube')


if __name__ == '__main__':
    unittest.main()
