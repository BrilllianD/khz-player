//! Cover decoding off the UI thread and the egui texture that shows it.

use std::path::{Path, PathBuf};

use crossbeam_channel::{Receiver, Sender};
use egui::{ColorImage, TextureHandle, TextureOptions};

use crate::library::art;

/// Maximum side of a decoded cover, in pixels.
pub const COVER_PX: u32 = 256;

type Decoded = (PathBuf, Option<ColorImage>);

/// Widest or tallest source picture `decode` accepts, in pixels.
const MAX_SRC_PX: u32 = 8192;
/// Largest encoded cover file `decode` opens, in bytes. Same as the decode memory cap: an
/// uncompressed picture that fits the memory cap still passes.
const MAX_SRC_FILE_BYTES: u64 = 128 * 1024 * 1024;
/// Most memory `decode` lets the image decoder allocate.
const MAX_SRC_BYTES: u64 = 128 * 1024 * 1024;

/// Reads a JPEG or PNG (format guessed by content), downscaled to at most
/// `max_px` per side with the aspect ratio kept. Never upscales.
pub fn decode(path: &Path, max_px: u32) -> Option<ColorImage> {
    match std::fs::metadata(path) {
        Ok(m) if m.len() > MAX_SRC_FILE_BYTES => {
            tracing::debug!("cover decode {}: file is {} bytes", path.display(), m.len());
            return None;
        }
        Ok(_) => {}
        Err(e) => {
            tracing::debug!("cover decode {}: {e}", path.display());
            return None;
        }
    }
    let res = image::ImageReader::open(path)
        .map_err(image::ImageError::IoError)
        .and_then(|r| r.with_guessed_format().map_err(image::ImageError::IoError))
        .and_then(|mut r| {
            let mut l = image::Limits::default();
            l.max_image_width = Some(MAX_SRC_PX);
            l.max_image_height = Some(MAX_SRC_PX);
            l.max_alloc = Some(MAX_SRC_BYTES);
            r.limits(l);
            r.decode()
        });
    let mut img = match res {
        Ok(i) => i,
        Err(e) => {
            tracing::debug!("cover decode {}: {e}", path.display());
            return None;
        }
    };
    if img.width() > max_px || img.height() > max_px {
        img = img.thumbnail(max_px, max_px);
    }
    let (w, h) = (img.width() as usize, img.height() as usize);
    let rgba = img.into_rgba8();
    Some(ColorImage::from_rgba_unmultiplied([w, h], rgba.as_raw()))
}

/// Sends `(key, None)` on drop unless `send` ran, so a panicking decode
/// still clears the key in flight.
struct ResultGuard {
    tx: Sender<Decoded>,
    key: PathBuf,
    sent: bool,
}

impl ResultGuard {
    fn send(mut self, img: Option<ColorImage>) {
        self.sent = true;
        let _ = self.tx.send((self.key.clone(), img));
    }
}

impl Drop for ResultGuard {
    fn drop(&mut self) {
        if !self.sent {
            let _ = self.tx.send((self.key.clone(), None));
        }
    }
}

/// One egui texture that follows a wanted picture. Decoding runs on a
/// short-lived thread; stale results are dropped by key.
pub struct CoverTexture {
    name: &'static str,
    want: Option<PathBuf>,
    /// Key of the decode thread in flight, if any. One thread at a time.
    pending: Option<PathBuf>,
    /// Key whose result was applied (even a missing image), so it is not decoded again.
    loaded: Option<PathBuf>,
    tex: Option<TextureHandle>,
    tx: Sender<Decoded>,
    rx: Receiver<Decoded>,
}

impl CoverTexture {
    pub fn new(name: &'static str) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        Self {
            name,
            want: None,
            pending: None,
            loaded: None,
            tex: None,
            tx,
            rx,
        }
    }

    /// `image` is an image file. Call every frame while the picture is wanted.
    pub fn sync(&mut self, ctx: &egui::Context, image: Option<&Path>) {
        self.sync_with(ctx, image, false);
    }

    /// `track` is an audio file; the worker looks its cover up first.
    /// Call every frame while the picture is wanted.
    pub fn sync_track(&mut self, ctx: &egui::Context, track: Option<&Path>) {
        self.sync_with(ctx, track, true);
    }

    pub fn texture(&self) -> Option<&TextureHandle> {
        self.tex.as_ref()
    }

    fn sync_with(&mut self, ctx: &egui::Context, key: Option<&Path>, find: bool) {
        if key != self.want.as_deref() {
            self.want = key.map(Path::to_path_buf);
            self.loaded = None;
            self.tex = None;
        }
        for (p, img) in self.rx.try_iter() {
            self.pending = None;
            if self.want.as_deref() == Some(p.as_path()) {
                self.tex = img.map(|i| ctx.load_texture(self.name, i, TextureOptions::LINEAR));
                self.loaded = Some(p);
            }
        }
        if should_spawn(
            self.want.as_deref(),
            self.pending.as_deref(),
            self.loaded.as_deref(),
        ) {
            let Some(p) = self.want.clone() else { return };
            let guard = ResultGuard {
                tx: self.tx.clone(),
                key: p.clone(),
                sent: false,
            };
            let ctx = ctx.clone();
            let key = p.clone();
            let spawned = std::thread::Builder::new()
                .name("cover-decode".into())
                .spawn(move || {
                    let guard = guard;
                    let img = if find {
                        art::find(&p).and_then(|c| decode(&c, COVER_PX))
                    } else {
                        decode(&p, COVER_PX)
                    };
                    guard.send(img);
                    ctx.request_repaint();
                });
            match spawned {
                Ok(_) => self.pending = Some(key),
                Err(e) => {
                    tracing::warn!("cover decode thread: {e}");
                    self.loaded = self.want.clone();
                }
            }
        }
    }
}

/// Whether to start a decode: a picture is wanted, none is in flight, and it is not loaded yet.
fn should_spawn(want: Option<&Path>, pending: Option<&Path>, loaded: Option<&Path>) -> bool {
    want.is_some() && pending.is_none() && loaded != want
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Temp dir removed on drop.
    struct Tmp(PathBuf);

    impl std::ops::Deref for Tmp {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn tmp(name: &str) -> Tmp {
        Tmp(crate::config::test_dir(&format!("cover-{name}")))
    }

    fn png(dir: &Path, name: &str, w: u32, h: u32) -> PathBuf {
        let p = dir.join(name);
        image::RgbaImage::new(w, h).save(&p).unwrap();
        p
    }

    #[test]
    fn decode_downscales_keeping_aspect() {
        let d = tmp("big");
        let img = decode(&png(&d, "big.png", 300, 200), 64).unwrap();
        assert_eq!(img.size[0], 64);
        assert!((40..=44).contains(&img.size[1]), "{:?}", img.size);
    }

    #[test]
    fn decode_keeps_small_images() {
        let d = tmp("small");
        let img = decode(&png(&d, "s.png", 10, 8), 64).unwrap();
        assert_eq!(img.size, [10, 8]);
    }

    #[test]
    fn decode_rejects_non_images() {
        let d = tmp("bad");
        let f = d.join("x.jpg");
        std::fs::write(&f, b"not an image").unwrap();
        assert!(decode(&f, 64).is_none());
        assert!(decode(&d.join("missing.png"), 64).is_none());
    }

    #[test]
    fn texture_follows_wanted_path() {
        let d = tmp("tex");
        let p = png(&d, "c.png", 10, 8);
        let ctx = egui::Context::default();
        let mut c = CoverTexture::new("t");
        for _ in 0..200 {
            ctx.run_ui(Default::default(), |ui| c.sync(ui.ctx(), Some(&p)))
                .drop_without_applying_deltas();
            if c.texture().is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(c.texture().unwrap().size(), [10, 8]);
        ctx.run_ui(Default::default(), |ui| c.sync(ui.ctx(), None))
            .drop_without_applying_deltas();
        assert!(c.texture().is_none());
    }

    #[test]
    fn should_spawn_one_in_flight() {
        let (a, c) = (Path::new("a"), Path::new("c"));
        assert!(!should_spawn(Some(c), Some(a), None));
        assert!(should_spawn(Some(c), None, None));
        assert!(!should_spawn(Some(c), None, Some(c)));
        assert!(!should_spawn(None, None, None));
    }

    #[test]
    fn last_wanted_cover_wins() {
        let d = tmp("last");
        let (a, b, c) = (
            png(&d, "a.png", 10, 8),
            png(&d, "b.png", 12, 8),
            png(&d, "c.png", 14, 8),
        );
        let ctx = egui::Context::default();
        let mut t = CoverTexture::new("t");
        for p in [&a, &b, &c] {
            ctx.run_ui(Default::default(), |ui| t.sync(ui.ctx(), Some(p)))
                .drop_without_applying_deltas();
        }
        for _ in 0..200 {
            ctx.run_ui(Default::default(), |ui| t.sync(ui.ctx(), Some(&c)))
                .drop_without_applying_deltas();
            if t.texture().is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(t.texture().unwrap().size(), [14, 8]);
    }

    #[test]
    fn decode_refuses_oversized_source() {
        let d = tmp("wide");
        let p = png(&d, "wide.png", MAX_SRC_PX + 1, 1);
        assert!(decode(&p, 64).is_none());
    }

    #[test]
    fn decode_refuses_oversized_file() {
        let d = tmp("huge");
        // A valid PNG padded with sparse zeros past the cap: only the size check refuses it.
        let p = png(&d, "huge.png", 10, 8);
        assert!(decode(&p, 64).is_some());
        let f = std::fs::OpenOptions::new().write(true).open(&p).unwrap();
        f.set_len(MAX_SRC_FILE_BYTES + 1).unwrap();
        assert!(decode(&p, 64).is_none());
    }

    #[test]
    fn dropped_guard_still_reports_its_key() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let g = ResultGuard {
            tx: tx.clone(),
            key: "a".into(),
            sent: false,
        };
        drop(g);
        assert_eq!(rx.try_recv().unwrap(), (PathBuf::from("a"), None));
        let g = ResultGuard {
            tx,
            key: "b".into(),
            sent: false,
        };
        g.send(None);
        assert_eq!(rx.try_recv().unwrap(), (PathBuf::from("b"), None));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn same_cover_reloads_after_none() {
        let d = tmp("again");
        let p = png(&d, "a.png", 10, 8);
        let ctx = egui::Context::default();
        let mut c = CoverTexture::new("t");
        let wait = |c: &mut CoverTexture, want: Option<&Path>| {
            for _ in 0..200 {
                ctx.run_ui(Default::default(), |ui| c.sync(ui.ctx(), want))
                    .drop_without_applying_deltas();
                if want.is_none() || c.texture().is_some() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        wait(&mut c, Some(&p));
        assert!(c.texture().is_some());
        wait(&mut c, None);
        assert!(c.texture().is_none());
        wait(&mut c, Some(&p));
        assert_eq!(c.texture().unwrap().size(), [10, 8]);
    }
}
