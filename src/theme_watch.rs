//! Watches the Omarchy theme directory and reports changes (debounced).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use crossbeam_channel::{Receiver, RecvTimeoutError};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};

use crate::theme::Theme;

const DEBOUNCE: Duration = Duration::from_millis(250);

pub struct ThemeWatcher {
    _watcher: Arc<Mutex<RecommendedWatcher>>,
    pub changed: Receiver<()>,
}

/// Starts watching the Omarchy theme dir, even when it does not exist yet; returns `None` only
/// when there is no home directory or notify fails.
pub fn start(repaint: egui::Context) -> Option<ThemeWatcher> {
    start_at(Theme::omarchy_dir()?, repaint)
}

/// Like [`start`] for an explicit directory. The nearest existing ancestor is watched too and
/// both watches are re-armed after every burst, so a directory that appears later or is
/// deleted and re-created is picked up.
pub fn start_at(dir: PathBuf, repaint: egui::Context) -> Option<ThemeWatcher> {
    let (raw_tx, raw_rx) = crossbeam_channel::unbounded::<()>();
    let filter_dir = dir.clone();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res
            && !ev.kind.is_access()
            && (ev.paths.is_empty()
                || ev
                    .paths
                    .iter()
                    .any(|p| p.starts_with(&filter_dir) || filter_dir.starts_with(p)))
        {
            let _ = raw_tx.send(());
        }
    })
    .map_err(|e| tracing::warn!("theme watcher: {e}"))
    .ok()?;
    let mut anchor = None;
    arm(&mut watcher, &dir, &mut anchor);
    let watcher = Arc::new(Mutex::new(watcher));
    let weak: Weak<Mutex<RecommendedWatcher>> = Arc::downgrade(&watcher);
    let (tx, rx) = crossbeam_channel::bounded::<()>(1);
    std::thread::Builder::new()
        .name("theme-watch".into())
        .spawn(move || {
            let mut anchor = anchor;
            while raw_rx.recv().is_ok() {
                // Collapse a burst of events into one reload.
                loop {
                    match raw_rx.recv_timeout(DEBOUNCE) {
                        Ok(()) => continue,
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
                let Some(w) = weak.upgrade() else { return };
                if let Ok(mut w) = w.lock() {
                    arm(&mut w, &dir, &mut anchor);
                }
                drop(w);
                let _ = tx.try_send(());
                repaint.request_repaint();
            }
        })
        .ok()?;
    Some(ThemeWatcher {
        _watcher: watcher,
        changed: rx,
    })
}

/// Watches the nearest existing ancestor of `dir` (non-recursive, to see `dir` appear) and,
/// when it exists, `dir` itself (recursive: the theme dir may be swapped as a whole or
/// rewritten in place). `dir` is re-watched so a re-created directory gets a fresh watch.
fn arm(w: &mut RecommendedWatcher, dir: &Path, anchor: &mut Option<PathBuf>) {
    let nearest = dir
        .parent()
        .and_then(|p| p.ancestors().find(|a| a.is_dir()));
    if nearest != anchor.as_deref() {
        if let Some(old) = anchor.take() {
            let _ = w.unwatch(&old);
        }
        if let Some(new) = nearest {
            match w.watch(new, RecursiveMode::NonRecursive) {
                Ok(()) => *anchor = Some(new.to_path_buf()),
                Err(e) => tracing::warn!("watch {}: {e}", new.display()),
            }
        }
    }
    if dir.is_dir() {
        let _ = w.unwatch(dir);
        if let Err(e) = w.watch(dir, RecursiveMode::Recursive) {
            tracing::warn!("watch {}: {e}", dir.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Drains until a quiet window longer than `DEBOUNCE` passes, so no late debounced event
    /// from earlier fs work can satisfy a later `recv_timeout`.
    fn settle(rx: &Receiver<()>) {
        while rx.recv_timeout(DEBOUNCE * 3).is_ok() {}
    }

    #[test]
    fn fires_after_create_and_recreate() {
        let root = std::env::temp_dir().join(format!("khz-theme-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("state/current");
        let w = start_at(dir.clone(), egui::Context::default()).expect("watcher starts");
        let wait = Duration::from_secs(5);

        std::fs::create_dir_all(&dir).unwrap();
        settle(&w.changed);
        std::fs::write(dir.join("colors.toml"), "a").unwrap();
        assert!(
            w.changed.recv_timeout(wait).is_ok(),
            "no event after create"
        );

        std::fs::remove_dir_all(&dir).unwrap();
        settle(&w.changed);
        std::fs::create_dir(&dir).unwrap();
        settle(&w.changed);
        std::fs::write(dir.join("colors.toml"), "b").unwrap();
        assert!(
            w.changed.recv_timeout(wait).is_ok(),
            "no event after re-create"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ignores_files_outside_the_theme_dir() {
        let root = std::env::temp_dir().join(format!("khz-theme-rel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("state/current");
        std::fs::create_dir_all(&dir).unwrap();
        let w = start_at(dir.clone(), egui::Context::default()).expect("watcher starts");
        settle(&w.changed);

        // Sibling of the theme dir: seen by the anchor watch, must be filtered out.
        std::fs::write(root.join("state/other.json"), "x").unwrap();
        assert!(
            w.changed.recv_timeout(Duration::from_secs(2)).is_err(),
            "unrelated reload"
        );

        // Control: a write inside the theme dir still fires.
        std::fs::write(dir.join("colors.toml"), "a").unwrap();
        assert!(
            w.changed.recv_timeout(Duration::from_secs(5)).is_ok(),
            "no event inside"
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
