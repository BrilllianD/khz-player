//! khz-player library crate: everything except the entry point; only what `main.rs` and the benches use is public.

mod app;
mod audio;
mod config;
mod dialog;
mod download;
mod eq_presets;
mod fonts;
mod job;
mod library;
mod library_watch;
mod loudness;
mod m3u;
mod mpris;
mod paths;
mod playlist;
mod proxy;
mod shortcuts;
mod signals;
mod theme;
mod theme_watch;
mod ui;
mod video;

pub use app::{App, initial_viewport};
pub use audio::{
    decoder::Decoder,
    dsp::{EqParams, Equalizer},
    resample::Resampler,
    spectrum::Spectrum,
};
pub use config::{Config, migrate_legacy_dirs, project_dirs};
pub use download::{sweep_stale_jobs, temp_root};
pub use library::Track;
pub use mpris::{Forward, OWNER_WAIT, forward_to_running};
pub use signals::Signals;
pub use theme::Theme;

/// Library tree items the benches drive.
pub mod library_panel {
    pub use crate::ui::key_menu::KeyMenu;
    pub use crate::ui::library_panel::{Cache, Spec, refresh, tree};
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    /// The paths of the fenced block under `## Module layout`, relative to `src/`, in order.
    fn listed_files(doc: &str) -> Vec<&str> {
        let (_, section) = doc
            .split_once("\n## Module layout\n")
            .expect("docs/design.md has no heading `## Module layout`");
        let (_, fence) = section
            .split_once("```")
            .expect("the module layout has no opening fence");
        let (block, _) = fence
            .split_once("\n```")
            .expect("the module layout has no closing fence");
        let mut lines = block.lines().skip(1);
        assert_eq!(
            lines.next(),
            Some("src/"),
            "the module layout block does not start with `src/`"
        );
        lines.filter_map(|l| l.split_whitespace().next()).collect()
    }

    /// The files that `text`, the source of `parent`, declares as modules under `#[cfg(test)]`.
    fn test_modules(parent: &str, text: &str) -> Vec<String> {
        let (folder, name) = parent.rsplit_once('/').unwrap_or(("", parent));
        let dir = match name {
            "mod.rs" | "lib.rs" | "main.rs" => folder.to_owned(),
            _ => parent.trim_end_matches(".rs").to_owned(),
        };
        let lines: Vec<&str> = text.lines().collect();
        lines
            .windows(2)
            .filter(|pair| pair[0] == "#[cfg(test)]")
            .filter_map(|pair| {
                let (visibility, module) = pair[1].strip_suffix(';')?.rsplit_once("mod ")?;
                (visibility.is_empty() || visibility.ends_with(' ')).then(|| {
                    let path = format!("{dir}/{module}.rs");
                    path.trim_start_matches('/').to_owned()
                })
            })
            .collect()
    }

    #[test]
    fn design_lists_every_source_file() {
        // A complete list stays green when more files count as test-only than should.
        let source = "#[cfg_attr(unix, allow(dead_code))]\nmod close;\n\
                      #[cfg(feature = \"video\")]\nmod player;\n\
                      #[cfg(test)]\npub(crate) mod fake;";
        assert_eq!(test_modules("video/mod.rs", source), ["video/fake.rs"]);

        let listed = listed_files(include_str!("../docs/design.md"));
        assert!(!listed.is_empty(), "the module layout lists no file");

        let src = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src"));
        let mut files = BTreeSet::new();
        let mut test_only = BTreeSet::new();
        for entry in walkdir::WalkDir::new(src)
            .into_iter()
            .filter_entry(|e| !(e.file_type().is_dir() && e.file_name() == "__pycache__"))
        {
            let entry = entry.unwrap();
            if !entry.file_type().is_file() {
                continue;
            }
            let parts: Vec<_> = entry
                .path()
                .strip_prefix(src)
                .unwrap()
                .components()
                .map(|c| c.as_os_str().to_str().unwrap())
                .collect();
            let path = parts.join("/");
            if parts[..parts.len() - 1].contains(&"tests") {
                test_only.insert(path.clone());
            }
            if path.ends_with(".rs") {
                let text = std::fs::read_to_string(entry.path()).unwrap();
                test_only.extend(test_modules(&path, &text));
            }
            files.insert(path);
        }
        assert!(files.len() > 10, "found only {} files in src/", files.len());

        let mut faults = Vec::new();
        let mut seen = BTreeSet::new();
        for &path in &listed {
            if !seen.insert(path) {
                faults.push(format!("listed twice: {path}"));
            } else if !files.contains(path) {
                faults.push(format!("a line without a file: {path}"));
            }
        }
        for path in files.difference(&test_only) {
            if !seen.contains(path.as_str()) {
                faults.push(format!("a file without a line: {path}"));
            }
        }
        assert!(
            faults.is_empty(),
            "edit `## Module layout` in docs/design.md:\n{}",
            faults.join("\n")
        );
    }
}
