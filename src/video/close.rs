//! Closing mpv cores off the caller's thread. A core that is stuck in an open cannot be freed
//! until the open returns, so it is closed on a thread of its own and counted meanwhile.

use std::mem::ManuallyDrop;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// Longest the caller waits for a close.
pub const CLOSE_WAIT: Duration = Duration::from_millis(500);

/// Runs closes and counts those that have not returned; clones share the count.
#[derive(Clone)]
pub struct Closer {
    pending: Arc<AtomicUsize>,
    pub(crate) wait: Duration,
}

impl Default for Closer {
    fn default() -> Self {
        Closer {
            pending: Arc::default(),
            wait: CLOSE_WAIT,
        }
    }
}

/// Takes one close off the count when dropped, so a panicking close is taken off too.
struct Pending(Arc<AtomicUsize>);

impl Drop for Pending {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Closer {
    /// The closes that have not returned within their wait. Only the UI thread calls this and
    /// `close`, so it never sees a close that is still within its wait.
    #[cfg_attr(not(test), expect(dead_code))]
    pub fn stuck(&self) -> usize {
        self.pending.load(Ordering::Acquire)
    }

    /// Runs `f` on the thread `mpv-close` and waits at most `wait` for it. If the thread cannot
    /// be started, `f` is leaked and stays counted, as dropping it here could block the caller.
    pub fn close(&self, f: impl FnOnce() + Send + 'static) {
        self.pending.fetch_add(1, Ordering::AcqRel);
        let work = ManuallyDrop::new((f, Pending(self.pending.clone())));
        let (done_tx, done_rx) = crossbeam_channel::bounded::<()>(1);
        let spawned = std::thread::Builder::new()
            .name("mpv-close".into())
            .spawn(move || {
                let (f, pending) = ManuallyDrop::into_inner(work);
                f();
                drop(pending);
                let _ = done_tx.send(());
            });
        match spawned {
            Ok(_) => {
                let _ = done_rx.recv_timeout(self.wait);
            }
            Err(e) => tracing::error!("cannot start the thread that closes mpv: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn wait_for_stuck(closer: &Closer, want: usize) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while closer.stuck() != want {
            assert!(
                Instant::now() < deadline,
                "stuck {}, want {want}",
                closer.stuck()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn only_a_close_that_does_not_return_counts() {
        // A wait that a loaded machine does not outlast, so only the order within `close` can
        // leave a quick close counted. Many rounds, as that race is narrow.
        let patient = Closer {
            wait: Duration::from_secs(5),
            ..Closer::default()
        };
        for i in 0..20000 {
            patient.close(|| {});
            assert_eq!(patient.stuck(), 0, "quick close {i}");
        }

        let hasty = Closer {
            wait: Duration::ZERO,
            ..Closer::default()
        };
        for i in 0..200 {
            hasty.close(|| {});
            let stuck = hasty.stuck();
            assert!(stuck <= 200, "close {i} without a wait: stuck {stuck}");
        }
        wait_for_stuck(&hasty, 0);

        let closer = Closer {
            wait: Duration::from_millis(50),
            ..Closer::default()
        };
        let (first_tx, first) = crossbeam_channel::bounded::<()>(0);
        let (second_tx, second) = crossbeam_channel::bounded::<()>(0);
        let started = Instant::now();
        closer.close(move || {
            let _ = first.recv();
        });
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(closer.stuck(), 1);
        let started = Instant::now();
        closer.close(move || {
            let _ = second.recv();
        });
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(closer.stuck(), 2);
        drop(second_tx);
        wait_for_stuck(&closer, 1);
        drop(first_tx);
        wait_for_stuck(&closer, 0);

        closer.close(|| panic!("a close that panics, on purpose"));
        wait_for_stuck(&closer, 0);
    }
}
