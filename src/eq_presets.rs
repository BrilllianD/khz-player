use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::{BANDS, config_dir, copy_aside, in_range, set_aside, write_atomic};

pub const MAX_DB: f32 = 12.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    #[serde(default)]
    pub preamp: f32,
    pub bands: [f32; BANDS],
}

/// Classic Winamp presets as shipped by XMMS/Audacious (already scaled to ±12 dB).
const BUILTIN: &[(&str, [f32; BANDS])] = &[
    (
        "Classical",
        [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, -7.2, -7.2, -7.2, -9.6],
    ),
    ("Club", [0.0, 0.0, 8.0, 5.6, 5.6, 5.6, 3.2, 0.0, 0.0, 0.0]),
    (
        "Dance",
        [9.6, 7.2, 2.4, 0.0, 0.0, -5.6, -7.2, -7.2, 0.0, 0.0],
    ),
    ("Flat", [0.0; BANDS]),
    (
        "Full Bass",
        [9.6, 9.6, 9.6, 5.6, 1.6, -4.0, -8.0, -10.4, -11.2, -11.2],
    ),
    (
        "Full Bass & Treble",
        [7.2, 5.6, 0.0, -7.2, -4.8, 1.6, 8.0, 11.2, 12.0, 12.0],
    ),
    (
        "Full Treble",
        [-9.6, -9.6, -9.6, -4.0, 2.4, 11.2, 12.0, 12.0, 12.0, 12.0],
    ),
    (
        "Laptop Speakers/Headphones",
        [4.8, 11.2, 5.6, -3.2, -2.4, 1.6, 4.8, 9.6, 12.0, 12.0],
    ),
    (
        "Large Hall",
        [10.4, 10.4, 5.6, 5.6, 0.0, -4.8, -4.8, -4.8, 0.0, 0.0],
    ),
    ("Live", [-4.8, 0.0, 4.0, 5.6, 5.6, 5.6, 4.0, 2.4, 2.4, 2.4]),
    ("Party", [7.2, 7.2, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 7.2, 7.2]),
    (
        "Pop",
        [-1.6, 4.8, 7.2, 8.0, 5.6, 0.0, -2.4, -2.4, -1.6, -1.6],
    ),
    (
        "Reggae",
        [0.0, 0.0, 0.0, -5.6, 0.0, 6.4, 6.4, 0.0, 0.0, 0.0],
    ),
    (
        "Rock",
        [8.0, 4.8, -5.6, -8.0, -3.2, 4.0, 8.8, 11.2, 11.2, 11.2],
    ),
    (
        "Ska",
        [-2.4, -4.8, -4.0, 0.0, 4.0, 5.6, 8.8, 9.6, 11.2, 9.6],
    ),
    (
        "Soft",
        [4.8, 1.6, 0.0, -2.4, 0.0, 4.0, 8.0, 9.6, 11.2, 12.0],
    ),
    (
        "Soft Rock",
        [4.0, 4.0, 2.4, 0.0, -4.0, -5.6, -3.2, 0.0, 2.4, 8.8],
    ),
    (
        "Techno",
        [8.0, 5.6, 0.0, -5.6, -4.8, 0.0, 8.0, 9.6, 9.6, 8.8],
    ),
];

pub fn builtin() -> Vec<Preset> {
    BUILTIN
        .iter()
        .map(|(name, bands)| Preset {
            name: (*name).to_string(),
            preamp: 0.0,
            bands: bands.map(|b| b.clamp(-MAX_DB, MAX_DB)),
        })
        .collect()
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PresetFile {
    #[serde(default)]
    preset: Vec<Preset>,
}

pub fn user_presets_path() -> PathBuf {
    config_dir().join("eq_presets.toml")
}

pub fn parse_user(text: &str) -> anyhow::Result<(Vec<Preset>, Vec<String>)> {
    if text.trim().is_empty() {
        anyhow::bail!("file is empty");
    }
    let table: toml::Table = toml::from_str(text)?;
    let mut kept = Vec::new();
    let mut bad = Vec::new();
    let Some(value) = table.get("preset") else {
        return Ok((kept, bad));
    };
    let toml::Value::Array(entries) = value else {
        anyhow::bail!("preset is not an array");
    };
    for (i, entry) in entries.iter().enumerate() {
        match entry.clone().try_into::<Preset>() {
            Ok(mut p) => {
                p.name = p.name.trim().to_string();
                if p.name.is_empty() {
                    bad.push(format!("preset #{}", i + 1));
                    continue;
                }
                if kept.iter().any(|k: &Preset| k.name == p.name) {
                    bad.push(format!("{} (preset #{})", p.name, i + 1));
                    continue;
                }
                p.preamp = in_range(p.preamp, -MAX_DB, MAX_DB, 0.0);
                p.bands = p.bands.map(|b| in_range(b, -MAX_DB, MAX_DB, 0.0));
                kept.push(p);
            }
            Err(_) => {
                let name = entry
                    .get("name")
                    .and_then(toml::Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map_or_else(|| format!("preset #{}", i + 1), str::to_string);
                bad.push(name);
            }
        }
    }
    Ok((kept, bad))
}

pub fn render_user(presets: &[Preset]) -> anyhow::Result<String> {
    Ok(toml::to_string_pretty(&PresetFile {
        preset: presets.to_vec(),
    })?)
}

/// Loads user presets; an unparsable or unreadable file is moved aside and reported.
pub fn load_user() -> (Vec<Preset>, Option<String>) {
    load_user_from(&user_presets_path())
}

pub fn load_user_from(path: &Path) -> (Vec<Preset>, Option<String>) {
    match std::fs::read_to_string(path) {
        Ok(s) => match parse_user(&s) {
            Ok((p, bad)) if bad.is_empty() => (p, None),
            Ok((p, bad)) => {
                let desc = format!("invalid preset(s) {}, other presets kept", bad.join(", "));
                let msg = match copy_aside(path, s.as_bytes(), &desc) {
                    Ok(mut msg) => {
                        if let Err(e) = save_user_to(path, &p) {
                            msg = format!("{msg}; writing the kept presets failed: {e}");
                        }
                        msg
                    }
                    Err(msg) => msg,
                };
                (p, Some(msg))
            }
            Err(e) => (Vec::new(), Some(set_aside(path, &e))),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Vec::new(), None),
        Err(e) => (Vec::new(), Some(set_aside(path, &e))),
    }
}

pub fn save_user(presets: &[Preset]) -> anyhow::Result<()> {
    save_user_to(&user_presets_path(), presets)
}

pub fn save_user_to(path: &Path, presets: &[Preset]) -> anyhow::Result<()> {
    write_atomic(path, &render_user(presets)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreadable_or_missing_presets() {
        let dir = crate::config::test_dir("presets-unreadable");
        let path = dir.join("eq_presets.toml");
        assert_eq!(load_user_from(&path), (vec![], None));
        std::fs::write(&path, b"# \xff\n").unwrap();
        let (p, err) = load_user_from(&path);
        assert!(p.is_empty());
        assert!(err.is_some());
        assert!(dir.join("eq_presets.toml.broken").exists());
    }

    #[test]
    fn builtin_in_range() {
        let b = builtin();
        assert!(b.len() >= 17);
        for p in &b {
            assert!(p.bands.iter().all(|v| v.abs() <= MAX_DB), "{}", p.name);
        }
        let rock = b.iter().find(|p| p.name == "Rock").unwrap();
        assert_eq!(rock.bands[0], 8.0);
    }

    #[test]
    fn non_finite_preset_values_load_as_zero() {
        let t = "[[preset]]\nname = \"x\"\npreamp = nan\nbands = [inf,1,0,0,0,0,0,0,0,-inf]\n";
        let (presets, bad) = parse_user(t).unwrap();
        assert!(bad.is_empty());
        let p = &presets[0];
        assert_eq!(p.preamp, 0.0);
        assert_eq!(p.bands[0], 0.0);
        assert_eq!(p.bands[1], 1.0);
        assert_eq!(p.bands[9], 0.0);
        assert!(p.bands.iter().all(|b| b.is_finite()));
    }

    #[test]
    fn user_roundtrip_and_clamp() {
        let p = Preset {
            name: "Mine".into(),
            preamp: -3.0,
            bands: [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0],
        };
        let text = render_user(std::slice::from_ref(&p)).unwrap();
        let (kept, bad) = parse_user(&text).unwrap();
        assert!(bad.is_empty());
        assert_eq!(kept, vec![p]);
        let (clamped, bad) =
            parse_user("[[preset]]\nname = \"x\"\nbands = [30,0,0,0,0,0,0,0,0,-30]\n").unwrap();
        assert!(bad.is_empty());
        assert_eq!(clamped[0].bands[0], 12.0);
        assert_eq!(clamped[0].bands[9], -12.0);
    }

    #[test]
    fn one_bad_preset_keeps_the_rest() {
        let dir = crate::config::test_dir("presets-partial");
        let path = dir.join("eq_presets.toml");
        let text = "[[preset]]\nname = \"A\"\nbands = [0,0,0,0,0,0,0,0,0,0]\n\n\
                    [[preset]]\nname = \"Bad\"\nbands = [0,0,0,0,0,0,0,0,0]\n\n\
                    [[preset]]\nname = 1\nbands = [0,0,0,0,0,0,0,0,0,0]\n\n\
                    [[preset]]\nname = \"C\"\nbands = [0,0,0,0,0,0,0,0,0,0]\n";
        std::fs::write(&path, text).unwrap();
        let (presets, err) = load_user_from(&path);
        assert_eq!(
            presets.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["A", "C"]
        );
        let err = err.expect("error");
        assert!(err.contains("Bad"), "{err}");
        assert!(err.contains("preset #3"), "{err}");
        assert_eq!(
            std::fs::read_to_string(dir.join("eq_presets.toml.broken")).unwrap(),
            text
        );
        let (reloaded, err) = load_user_from(&path);
        assert_eq!(reloaded, presets);
        assert_eq!(err, None);
        let mut names = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>();
        names.sort();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(names, ["eq_presets.toml", "eq_presets.toml.broken"]);
    }

    #[test]
    fn names_are_unique_and_not_blank() {
        let text = "[[preset]]\nname = \"\"\npreamp = 1\nbands = [0,0,0,0,0,0,0,0,0,0]\n\n\
                    [[preset]]\nname = \"  \"\npreamp = 2\nbands = [0,0,0,0,0,0,0,0,0,0]\n\n\
                    [[preset]]\nname = \"Rock\"\npreamp = 3\nbands = [0,0,0,0,0,0,0,0,0,0]\n\n\
                    [[preset]]\nname = \" Rock \"\npreamp = 4\nbands = [0,0,0,0,0,0,0,0,0,0]\n\n\
                    [[preset]]\nname = \"rock\"\npreamp = 5\nbands = [0,0,0,0,0,0,0,0,0,0]\n";
        let (expected, bad) = parse_user(text).unwrap();
        assert_eq!(
            expected.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["Rock", "rock"]
        );
        assert_eq!(expected[0].preamp, 3.0);
        assert_eq!(expected[1].preamp, 5.0);
        assert_eq!(bad, ["preset #1", "preset #2", "Rock (preset #4)"]);

        let (kept, bad) = parse_user("[[preset]]\nname = \"  \"\nbands = [0,0,0]\n").unwrap();
        assert!(kept.is_empty());
        assert_eq!(bad, ["preset #1"]);

        let dir = crate::config::test_dir("presets-unique");
        let path = dir.join("eq_presets.toml");
        std::fs::write(&path, text).unwrap();
        let (presets, err) = load_user_from(&path);
        assert_eq!(presets, expected);
        let err = err.expect("error");
        for want in ["preset #1", "preset #2", "Rock (preset #4)"] {
            assert!(err.contains(want), "{err}");
        }
        assert_eq!(
            std::fs::read_to_string(dir.join("eq_presets.toml.broken")).unwrap(),
            text
        );
        let (reloaded, err) = load_user_from(&path);
        assert_eq!(reloaded, presets);
        assert_eq!(err, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn all_bad_presets_reload_from_written_file() {
        let dir = crate::config::test_dir("presets-all-bad");
        let path = dir.join("eq_presets.toml");
        let text = "[[preset]]\nname = 1\nbands = [0,0,0,0,0,0,0,0,0,0]\n";
        std::fs::write(&path, text).unwrap();
        let (presets, err) = load_user_from(&path);
        assert!(presets.is_empty());
        let err = err.expect("error");
        assert!(err.contains("preset #1"), "{err}");
        assert_eq!(
            std::fs::read_to_string(dir.join("eq_presets.toml.broken")).unwrap(),
            text
        );
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(!written.trim().is_empty());
        let (reloaded, err) = load_user_from(&path);
        assert_eq!(reloaded, vec![]);
        assert_eq!(err, None);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), written);
        let mut names = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>();
        names.sort();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(names, ["eq_presets.toml", "eq_presets.toml.broken"]);
    }

    #[test]
    fn failed_write_back_keeps_original_presets() {
        let dir = crate::config::test_dir("presets-write-fails");
        let path = dir.join("eq_presets.toml");
        let text = "[[preset]]\nname = \"A\"\nbands = [0,0,0,0,0,0,0,0,0,0]\n\n\
                    [[preset]]\nname = \"Bad\"\nbands = [0,0,0,0,0,0,0,0,0]\n";
        std::fs::write(&path, text).unwrap();
        crate::config::fail_next_write_atomic();
        let (presets, err) = load_user_from(&path);
        assert_eq!(
            presets.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["A"]
        );
        let err = err.expect("error");
        assert!(err.contains("writing the kept presets failed"), "{err}");
        let active = std::fs::read_to_string(&path).unwrap();
        let broken = std::fs::read_to_string(dir.join("eq_presets.toml.broken")).unwrap();
        let mut names = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>();
        names.sort();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(active, text);
        assert_eq!(broken, text);
        assert_eq!(names, ["eq_presets.toml", "eq_presets.toml.broken"]);
    }

    #[test]
    fn bad_file_renamed_and_save_is_atomic() {
        let dir = crate::config::test_dir("presets-bad");
        let path = dir.join("eq_presets.toml");
        std::fs::write(&path, "[[preset]]\nname = 1\n").unwrap();
        let (presets, err) = load_user_from(&path);
        assert!(presets.is_empty());
        let err = err.expect("error");
        assert!(err.contains("preset #1"), "{err}");
        assert!(dir.join("eq_presets.toml.broken").exists());

        let p = Preset {
            name: "Mine".into(),
            preamp: 0.0,
            bands: [1.0; BANDS],
        };
        save_user_to(&path, std::slice::from_ref(&p)).unwrap();
        let mut names = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>();
        names.sort();
        assert_eq!(names, ["eq_presets.toml", "eq_presets.toml.broken"]);
        assert_eq!(load_user_from(&path), (vec![p], None));
    }

    #[test]
    fn empty_presets_file_is_set_aside() {
        let dir = crate::config::test_dir("presets-empty");
        let path = dir.join("eq_presets.toml");
        std::fs::write(&path, "").unwrap();
        let (presets, err) = load_user_from(&path);
        assert!(presets.is_empty());
        assert!(err.is_some());
        assert!(dir.join("eq_presets.toml.broken").exists());

        std::fs::write(&path, "\n  \n").unwrap();
        let (presets, err) = load_user_from(&path);
        assert!(presets.is_empty());
        assert!(err.is_some());
        assert!(dir.join("eq_presets.toml.broken.1").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
