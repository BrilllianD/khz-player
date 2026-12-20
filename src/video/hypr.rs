//! Focusing the video window through Hyprland's control socket, because Wayland gives
//! clients no stacking control.

use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(super) const VIDEO_CLASS: &str = "khz-player-video";
pub(super) const TIMEOUT: Duration = Duration::from_millis(500);

/// Request for a Lua-configured Hyprland.
pub(super) fn lua_focus(class: &str) -> String {
    format!("dispatch hl.dsp.focus({{ window = \"class:^({class})$\" }})")
}

/// Request for a classic (hyprlang) Hyprland.
pub(super) fn classic_focus(class: &str) -> String {
    format!("dispatch focuswindow class:^({class})$")
}

/// `<runtime>/hypr/<sig>/.socket.sock`; `None` when either value is unset or empty.
pub(super) fn socket_path(sig: Option<&OsStr>, runtime: Option<&OsStr>) -> Option<PathBuf> {
    let sig = sig.filter(|s| !s.is_empty())?;
    let runtime = runtime.filter(|s| !s.is_empty())?;
    Some(
        Path::new(runtime)
            .join("hypr")
            .join(sig)
            .join(".socket.sock"),
    )
}

/// True when the Lua config handled the request (success, or a "window not found" warning).
pub(super) fn lua_understood(reply: &str) -> bool {
    let r = reply.trim();
    r == "ok" || r.starts_with("warning:")
}

/// One request per connection; Hyprland closes after replying. A timeout is an error, no retry.
pub(super) fn request(sock: &Path, req: &str, timeout: Duration) -> io::Result<String> {
    let mut s = UnixStream::connect(sock)?;
    s.set_write_timeout(Some(timeout))?;
    s.set_read_timeout(Some(timeout))?;
    s.write_all(req.as_bytes())?;
    let mut reply = String::new();
    s.read_to_string(&mut reply)?;
    Ok(reply)
}

/// Lua form first; the classic form only when the Lua reply shows the config did not understand it.
pub(super) fn focus(sock: &Path, class: &str, timeout: Duration) -> io::Result<String> {
    let reply = request(sock, &lua_focus(class), timeout)?;
    if lua_understood(&reply) {
        return Ok(reply);
    }
    request(sock, &classic_focus(class), timeout)
}

/// Runs `focus` on a short-lived thread so a hung socket never blocks the caller.
pub(super) fn spawn_focus(sock: PathBuf) {
    let spawned = std::thread::Builder::new()
        .name("hypr-raise".into())
        .spawn(move || match focus(&sock, VIDEO_CLASS, TIMEOUT) {
            Ok(reply) => tracing::debug!("hyprland focus: {}", reply.trim()),
            Err(e) => tracing::warn!("hyprland focus: {e}"),
        });
    if let Err(e) = spawned {
        tracing::warn!("hyprland focus thread: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Instant;

    /// Fake Hyprland socket: for each scripted reply accepts one connection, records what it
    /// read, writes the reply and closes.
    fn fake_server(name: &str, replies: &[&str]) -> (PathBuf, Receiver<String>) {
        let path =
            std::env::temp_dir().join(format!("khz-hypr-{}-{name}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let (tx, rx) = channel();
        let replies: Vec<String> = replies.iter().map(|r| r.to_string()).collect();
        std::thread::spawn(move || {
            for reply in replies {
                let Ok((mut conn, _)) = listener.accept() else {
                    return;
                };
                let mut buf = [0u8; 4096];
                let n = conn.read(&mut buf).unwrap_or(0);
                let _ = tx.send(String::from_utf8_lossy(&buf[..n]).into_owned());
                let _ = conn.write_all(reply.as_bytes());
            }
        });
        (path, rx)
    }

    const T: Duration = Duration::from_secs(2);

    #[test]
    fn requests_match_both_config_forms() {
        assert_eq!(
            lua_focus(VIDEO_CLASS),
            r#"dispatch hl.dsp.focus({ window = "class:^(khz-player-video)$" })"#
        );
        assert_eq!(
            classic_focus(VIDEO_CLASS),
            "dispatch focuswindow class:^(khz-player-video)$"
        );
    }

    #[test]
    fn socket_path_joins_runtime_and_signature() {
        let p = socket_path(Some(OsStr::new("abc")), Some(OsStr::new("/run/user/1000")));
        assert_eq!(
            p,
            Some(PathBuf::from("/run/user/1000/hypr/abc/.socket.sock"))
        );
    }

    #[test]
    fn request_reads_reply() {
        let (path, rx) = fake_server("reply", &["ok"]);
        assert_eq!(request(&path, "version", T).unwrap(), "ok");
        assert_eq!(rx.recv().unwrap(), "version");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn lua_reply_ok_sends_one_request() {
        let (path, rx) = fake_server("luaok", &["ok"]);
        assert_eq!(focus(&path, VIDEO_CLASS, T).unwrap(), "ok");
        assert_eq!(rx.recv().unwrap(), lua_focus(VIDEO_CLASS));
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn lua_warning_sends_one_request() {
        let warn = "warning: =[C]:-1: hl.focus: window not found";
        let (path, rx) = fake_server("luawarn", &[warn]);
        assert_eq!(focus(&path, VIDEO_CLASS, T).unwrap(), warn);
        assert_eq!(rx.recv().unwrap(), lua_focus(VIDEO_CLASS));
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn lua_error_falls_back_to_classic() {
        let err = r#"error: [string "..."]:1: attempt to call a nil value"#;
        let (path, rx) = fake_server("luaerr", &[err, "ok"]);
        assert_eq!(focus(&path, VIDEO_CLASS, T).unwrap(), "ok");
        assert_eq!(rx.recv().unwrap(), lua_focus(VIDEO_CLASS));
        assert_eq!(rx.recv().unwrap(), classic_focus(VIDEO_CLASS));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn key_check_no_env_no_socket() {
        let set = Some(OsStr::new("x"));
        let empty = Some(OsStr::new(""));
        assert_eq!(socket_path(None, set), None);
        assert_eq!(socket_path(empty, set), None);
        assert_eq!(socket_path(set, None), None);
        assert_eq!(socket_path(set, empty), None);
    }

    /// Socket that accepts and never replies; counts accepted connections.
    fn silent_server(name: &str) -> (PathBuf, Arc<AtomicUsize>) {
        let path =
            std::env::temp_dir().join(format!("khz-hypr-{}-{name}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let seen = count.clone();
        std::thread::spawn(move || {
            let mut held = Vec::new();
            while let Ok((conn, _)) = listener.accept() {
                seen.fetch_add(1, Ordering::SeqCst);
                held.push(conn);
            }
        });
        (path, count)
    }

    #[test]
    fn key_check_silent_socket_returns_within_timeout() {
        let (path, count) = silent_server("silent");
        let start = Instant::now();
        let res = focus(&path, VIDEO_CLASS, Duration::from_millis(200));
        assert!(res.is_err());
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "took {:?}",
            start.elapsed()
        );
        // A timeout is an error, no classic retry: only the Lua request connected.
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(count.load(Ordering::SeqCst), 1);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn spawn_focus_never_blocks_caller() {
        let (path, _count) = silent_server("spawn");
        let start = Instant::now();
        spawn_focus(path.clone());
        assert!(
            start.elapsed() < Duration::from_millis(50),
            "took {:?}",
            start.elapsed()
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn no_listener_request_fails_fast() {
        let path = std::env::temp_dir().join(format!("khz-hypr-{}-none.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let start = Instant::now();
        assert!(request(&path, "version", T).is_err());
        assert!(
            start.elapsed() < Duration::from_millis(100),
            "took {:?}",
            start.elapsed()
        );
    }
}
