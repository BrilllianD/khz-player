//! Proxy of the desktop settings for child programs. A player started from a launcher often has no
//! proxy variables, and yt-dlp reads only those, not the GNOME settings.

/// Longest `gsettings` is given before a download goes on without it.
#[cfg(not(test))]
const LIMIT: std::time::Duration = std::time::Duration::from_secs(2);

/// Variables that decide the proxy already, in either case.
#[cfg(not(test))]
const PROXY_VARS: [&str; 6] = [
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
];

/// Proxy variables to add to a child's environment: none when this process has its own, else those
/// of the GNOME settings. Runs `gsettings`; never call on the UI thread.
#[cfg(not(test))]
pub fn child_env() -> Vec<(&'static str, String)> {
    let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    if PROXY_VARS.into_iter().any(set) {
        return Vec::new();
    }
    let mut cmd = std::process::Command::new("gsettings");
    cmd.args(["list-recursively", "org.gnome.system.proxy"]);
    let out = match crate::fonts::run_with_timeout(cmd, LIMIT) {
        Ok(out) => out,
        Err(e) => {
            tracing::debug!("no desktop proxy settings: gsettings: {e}");
            return Vec::new();
        }
    };
    let mut env = parse(&String::from_utf8_lossy(&out));
    if set("no_proxy") || set("NO_PROXY") {
        env.retain(|(name, _)| *name != "no_proxy");
    }
    if let Some((_, url)) = env.first() {
        tracing::info!("yt-dlp gets the proxy of the desktop settings: {url}");
    }
    env
}

/// Tests do not depend on the settings of the machine.
#[cfg(test)]
pub fn child_env() -> Vec<(&'static str, String)> {
    Vec::new()
}

/// Reads the output of `gsettings list-recursively org.gnome.system.proxy`. Only the mode `manual`
/// with an HTTP or HTTPS proxy counts: a PAC address, a SOCKS proxy and a login are not taken.
fn parse(out: &str) -> Vec<(&'static str, String)> {
    let value = |schema: &str, key: &str| {
        out.lines().find_map(|line| {
            let (s, rest) = line.trim().split_once(' ')?;
            let (k, v) = rest.split_once(' ')?;
            (s == schema && k == key).then(|| v.trim())
        })
    };
    const ROOT: &str = "org.gnome.system.proxy";
    if value(ROOT, "mode").map(unquoted) != Some("manual") {
        return Vec::new();
    }
    let mut env = Vec::new();
    for (name, kind) in [("https_proxy", "https"), ("http_proxy", "http")] {
        let schema = format!("{ROOT}.{kind}");
        let host = value(&schema, "host").map(unquoted).unwrap_or_default();
        let port = value(&schema, "port").and_then(|p| p.parse::<u16>().ok());
        let (false, Some(port @ 1..)) = (host.is_empty(), port) else {
            continue;
        };
        let url = if host.contains(':') {
            format!("http://[{host}]:{port}")
        } else {
            format!("http://{host}:{port}")
        };
        env.push((name, url));
    }
    if env.is_empty() {
        return env;
    }
    // `['a', 'b']`, or `@as []` when empty. `no_proxy` knows domain suffixes and no `*`; an address
    // range is passed as it is, and a program that cannot read it uses the proxy there.
    let hosts = value(ROOT, "ignore-hosts")
        .and_then(|v| v.split_once('['))
        .and_then(|(_, v)| v.split_once(']'))
        .map_or("", |(v, _)| v);
    let hosts: Vec<&str> = hosts
        .split(',')
        .map(|h| unquoted(h.trim()))
        .map(|h| {
            h.strip_prefix('*')
                .filter(|h| h.starts_with('.'))
                .unwrap_or(h)
        })
        .filter(|h| !h.is_empty())
        .collect();
    if !hosts.is_empty() {
        env.push(("no_proxy", hosts.join(",")));
    }
    env
}

/// A printed GVariant string without its quotes.
fn unquoted(s: &str) -> &str {
    s.trim_matches(['\'', '"']).trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(mode: &str, http: (&str, u32), https: (&str, u32), ignore: &str) -> String {
        format!(
            "org.gnome.system.proxy autoconfig-url ''\n\
             org.gnome.system.proxy ignore-hosts {ignore}\n\
             org.gnome.system.proxy mode '{mode}'\n\
             org.gnome.system.proxy.ftp host 'ftp.example'\n\
             org.gnome.system.proxy.ftp port 21\n\
             org.gnome.system.proxy.http host '{}'\n\
             org.gnome.system.proxy.http port {}\n\
             org.gnome.system.proxy.https host '{}'\n\
             org.gnome.system.proxy.https port {}\n\
             org.gnome.system.proxy.socks host '127.0.0.1'\n\
             org.gnome.system.proxy.socks port 1080\n",
            http.0, http.1, https.0, https.1
        )
    }

    fn pairs(v: &[(&'static str, &str)]) -> Vec<(&'static str, String)> {
        v.iter().map(|(k, v)| (*k, v.to_string())).collect()
    }

    #[test]
    fn manual_proxy_becomes_variables() {
        let out = settings(
            "manual",
            ("127.0.0.1", 2080),
            ("10.0.0.2", 2081),
            "['localhost', '127.0.0.0/8', '::1']",
        );
        assert_eq!(
            parse(&out),
            pairs(&[
                ("https_proxy", "http://10.0.0.2:2081"),
                ("http_proxy", "http://127.0.0.1:2080"),
                ("no_proxy", "localhost,127.0.0.0/8,::1"),
            ])
        );
    }

    #[test]
    fn other_modes_give_nothing() {
        for mode in ["none", "auto", ""] {
            let out = settings(mode, ("h", 1), ("h", 1), "['localhost']");
            assert_eq!(parse(&out), [], "{mode:?}");
        }
        assert_eq!(parse(""), []);
        assert_eq!(parse("No such schema"), []);
    }

    #[test]
    fn unset_host_or_port_is_skipped() {
        let out = settings("manual", ("", 8080), ("h", 0), "['localhost']");
        assert_eq!(parse(&out), []);
        let out = settings("manual", ("h", 8080), ("", 0), "@as []");
        assert_eq!(parse(&out), pairs(&[("http_proxy", "http://h:8080")]));
        let out = settings("manual", ("h", 70000), ("h", 443), "@as []");
        assert_eq!(parse(&out), pairs(&[("https_proxy", "http://h:443")]));
    }

    #[test]
    fn ignored_wildcard_domain_becomes_a_suffix() {
        let out = settings("manual", ("h", 1), ("", 0), "['*.example.org', '*', 'a.b']");
        assert_eq!(
            parse(&out),
            pairs(&[
                ("http_proxy", "http://h:1"),
                ("no_proxy", ".example.org,*,a.b"),
            ])
        );
    }

    #[test]
    fn ipv6_host_gets_brackets() {
        let out = settings("manual", ("::1", 8080), ("", 0), "@as []");
        assert_eq!(parse(&out), pairs(&[("http_proxy", "http://[::1]:8080")]));
    }
}
