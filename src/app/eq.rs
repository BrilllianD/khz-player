use super::*;

impl App {
    pub fn push_eq(&self) {
        let e = &self.cfg.eq;
        self.audio.set_eq(&crate::audio::dsp::EqParams {
            enabled: e.enabled,
            preamp_db: e.preamp,
            bands_db: e.bands,
        });
    }

    pub fn apply_preset(&mut self, p: &Preset) {
        self.cfg.eq.bands = p.bands;
        self.cfg.eq.preamp = p.preamp;
        self.cfg.eq.preset = p.name.clone();
        self.push_eq();
        self.mark_cfg();
        self.remember_auto(Some(&p.name));
    }

    /// The zero curve, named "Flat" only when that preset has the zero curve.
    pub fn reset_eq(&mut self) {
        if let Some(flat) = self.find_preset("Flat")
            && flat.preamp == 0.0
            && flat.bands == [0.0; crate::config::BANDS]
        {
            self.apply_preset(&flat);
        } else {
            self.cfg.eq.preamp = 0.0;
            self.cfg.eq.bands = [0.0; crate::config::BANDS];
            self.cfg.eq.preset.clear();
            self.push_eq();
            self.mark_cfg();
            self.remember_auto(None);
        }
    }

    /// With AUTO on, stores (or with `None` drops) the playing track's preset mapping.
    pub(super) fn remember_auto(&self, preset: Option<&str>) {
        if let Some(path) = auto_target(
            self.cfg.eq.auto,
            self.db.is_some(),
            self.now.as_ref().map(|n| n.path.as_path()),
        ) && let Some(db) = &self.db
            && let Err(e) = db::eq_auto_set(db, path, preset)
        {
            tracing::warn!("eq auto: {e}");
        }
    }

    /// A slider tweak: the curve no longer matches a named preset, so the
    /// track's mapping goes (one DB write per tweak sequence, not per frame).
    pub fn set_eq_curve(&mut self, preamp: f32, bands: [f32; crate::config::BANDS]) {
        if self.eq_hold {
            return;
        }
        let had_preset = !self.cfg.eq.preset.is_empty();
        self.cfg.eq.preamp = preamp;
        self.cfg.eq.bands = bands;
        self.cfg.eq.preset.clear();
        self.push_eq();
        self.mark_cfg();
        if had_preset {
            self.remember_auto(None);
        }
    }

    pub fn find_preset(&self, name: &str) -> Option<Preset> {
        self.user_presets
            .iter()
            .chain(&self.builtin_presets)
            .find(|p| p.name == name)
            .cloned()
    }

    pub fn save_user_preset(&mut self, name: String) {
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        let p = Preset {
            name: name.clone(),
            preamp: self.cfg.eq.preamp,
            bands: self.cfg.eq.bands,
        };
        match self.user_presets.iter_mut().find(|u| u.name == name) {
            Some(u) => *u = p,
            None => self.user_presets.push(p),
        }
        self.cfg.eq.preset = name.clone();
        self.mark_cfg();
        self.remember_auto(Some(&name));
        if let Err(e) = eq_presets::save_user(&self.user_presets) {
            self.toast(format!("Cannot save presets: {e}"));
        }
    }

    pub fn delete_user_preset(&mut self, name: &str) {
        self.user_presets.retain(|p| p.name != name);
        if let Err(e) = eq_presets::save_user(&self.user_presets) {
            self.toast(format!("Cannot save presets: {e}"));
        }
        if !self.builtin_presets.iter().any(|p| p.name == name)
            && let Some(db) = &self.db
            && let Err(e) = db::eq_auto_forget_preset(db, name)
        {
            tracing::warn!("eq auto: {e}");
        }
        if self.cfg.eq.preset == name {
            self.cfg.eq.preset.clear();
            self.mark_cfg();
        }
    }

    pub(super) fn auto_eq_for(&mut self, path: &Path) {
        if !self.cfg.eq.auto {
            return;
        }
        let name = self
            .db
            .as_ref()
            .and_then(|db| db::eq_auto_get(db, path).ok().flatten());
        if let Some(p) = name.and_then(|n| self.find_preset(&n)) {
            self.cfg.eq.bands = p.bands;
            self.cfg.eq.preamp = p.preamp;
            self.cfg.eq.preset = p.name;
            self.push_eq();
            self.mark_cfg();
            self.eq_hold = self.ctx.input(|i| i.pointer.any_down());
        }
    }

    /// Ends the hold once the pointer is up, so a new press moves the sliders again.
    pub(super) fn release_eq_hold(&mut self, pointer_down: bool) {
        self.eq_hold = hold_after(self.eq_hold, pointer_down);
    }
}

fn hold_after(hold: bool, pointer_down: bool) -> bool {
    hold && pointer_down
}

/// The track whose preset mapping to write: only with AUTO on and a database.
fn auto_target(auto: bool, db_open: bool, now: Option<&Path>) -> Option<&Path> {
    if auto && db_open { now } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app() -> (App, crate::app::TestPorts) {
        App::for_test(Config::default(), Some(db::open_memory().unwrap()))
    }

    #[test]
    fn a_deleted_preset_is_no_longer_active() {
        let path = Path::new("/nonexistent/khz/a.mp3");
        let mine_bands = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0];
        for name in ["Mine", "Rock"] {
            let (mut app, _ports) = test_app();
            app.cfg.eq.auto = true;
            app.cfg.eq.preamp = 1.5;
            app.cfg.eq.bands = mine_bands;
            app.save_user_preset(name.to_string());
            let saved = app
                .user_presets
                .iter()
                .find(|p| p.name == name)
                .map(|p| (p.preamp, p.bands));
            assert_eq!(saved, Some((1.5, mine_bands)), "{name}: not saved");
            assert_eq!(app.cfg.eq.preset, name);
            db::eq_auto_set(app.db.as_ref().unwrap(), path, Some(name)).unwrap();

            app.delete_user_preset(name);

            assert!(
                !app.user_presets.iter().any(|p| p.name == name),
                "{name}: still in user_presets"
            );
            assert_eq!(app.cfg.eq.preset, "", "{name}: active name");
            assert_eq!(app.cfg.eq.preamp, 1.5, "{name}: preamp");
            assert_eq!(app.cfg.eq.bands, mine_bands, "{name}: bands");
            let entry = db::eq_auto_get(app.db.as_ref().unwrap(), path).unwrap();
            if name == "Mine" {
                assert_eq!(entry, None, "{name}: AUTO entry still there");
                app.auto_eq_for(path);
                assert_eq!(app.cfg.eq.preset, "", "{name}: auto_eq_for named");
                assert_eq!(app.cfg.eq.preamp, 1.5, "{name}: auto_eq_for preamp");
                assert_eq!(app.cfg.eq.bands, mine_bands, "{name}: auto_eq_for bands");
            } else {
                assert_eq!(entry.as_deref(), Some("Rock"), "{name}: AUTO entry");
                app.auto_eq_for(path);
                let rock = app.find_preset("Rock").unwrap();
                assert_eq!(app.cfg.eq.preset, "Rock");
                assert_eq!(app.cfg.eq.preamp, rock.preamp);
                assert_eq!(app.cfg.eq.bands, rock.bands);
            }
        }

        // A different preset deleted: the active name and curve stay.
        let (mut app, _ports) = test_app();
        app.cfg.eq.preamp = 4.0;
        app.cfg.eq.bands = mine_bands;
        app.save_user_preset("Mine".into());
        app.user_presets.push(Preset {
            name: "Other".into(),
            preamp: -2.0,
            bands: [0.5; crate::config::BANDS],
        });
        app.delete_user_preset("Other");
        assert_eq!(app.cfg.eq.preset, "Mine");
        assert_eq!(app.cfg.eq.preamp, 4.0);
        assert_eq!(app.cfg.eq.bands, mine_bands);
        assert!(app.user_presets.iter().any(|p| p.name == "Mine"));
        assert!(!app.user_presets.iter().any(|p| p.name == "Other"));

        // Saving the same name twice: one preset with the second curve.
        let (mut app, _ports) = test_app();
        let second = [-2.0; crate::config::BANDS];
        app.cfg.eq.preamp = 1.0;
        app.cfg.eq.bands = mine_bands;
        app.save_user_preset("Mine".into());
        app.cfg.eq.preamp = -2.0;
        app.cfg.eq.bands = second;
        app.save_user_preset("Mine".into());
        let saved: Vec<&Preset> = app
            .user_presets
            .iter()
            .filter(|p| p.name == "Mine")
            .collect();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].preamp, -2.0);
        assert_eq!(saved[0].bands, second);
        assert_eq!(app.cfg.eq.preset, "Mine");

        // Sliders moved after choosing: the name is already empty, so Delete is off.
        let (mut app, _ports) = test_app();
        app.cfg.eq.preamp = 1.0;
        app.cfg.eq.bands = mine_bands;
        app.save_user_preset("Mine".into());
        assert_eq!(app.cfg.eq.preset, "Mine");
        app.set_eq_curve(2.0, [2.0; crate::config::BANDS]);
        assert_eq!(app.cfg.eq.preset, "");
        assert!(
            !app.user_presets.iter().any(|p| p.name == app.cfg.eq.preset),
            "Delete is off"
        );

        // AUTO off while deleting a name of its own: the entry is forgotten too.
        let (mut app, _ports) = test_app();
        app.cfg.eq.auto = false;
        app.cfg.eq.bands = mine_bands;
        app.save_user_preset("Mine".into());
        db::eq_auto_set(app.db.as_ref().unwrap(), path, Some("Mine")).unwrap();
        app.delete_user_preset("Mine");
        assert_eq!(
            db::eq_auto_get(app.db.as_ref().unwrap(), path).unwrap(),
            None
        );
    }

    #[test]
    fn reset_says_flat_only_for_the_flat_curve() {
        let path = Path::new("/nonexistent/khz/playing.mp3");
        let zero = [0.0; crate::config::BANDS];
        let playing = || {
            let (mut app, ports) = test_app();
            app.cfg.eq.auto = true;
            app.now = Some(TrackInfo {
                path: path.to_path_buf(),
                sample_rate: Some(48_000),
                channels: Some(2),
                duration: None,
                kbps: None,
                codec: String::new(),
            });
            (app, ports)
        };

        // No user "Flat": the built-in preset is the zero curve, so the name stays.
        let (mut app, _ports) = playing();
        app.reset_eq();
        assert_eq!(app.cfg.eq.preamp, 0.0);
        assert_eq!(app.cfg.eq.bands, zero);
        assert_eq!(app.cfg.eq.preset, "Flat");
        assert_eq!(
            db::eq_auto_get(app.db.as_ref().unwrap(), path)
                .unwrap()
                .as_deref(),
            Some("Flat")
        );

        // A user "Flat" holds another curve: the zero curve has no name.
        let (mut app, _ports) = playing();
        app.user_presets.push(Preset {
            name: "Flat".into(),
            preamp: 2.0,
            bands: [1.0; crate::config::BANDS],
        });
        app.cfg.eq.preamp = 2.0;
        app.cfg.eq.bands = [1.0; crate::config::BANDS];
        app.cfg.eq.preset = "Flat".into();
        db::eq_auto_set(app.db.as_ref().unwrap(), path, Some("Flat")).unwrap();
        app.reset_eq();
        assert_eq!(app.cfg.eq.preamp, 0.0);
        assert_eq!(app.cfg.eq.bands, zero);
        assert_eq!(app.cfg.eq.preset, "");
        assert_eq!(
            db::eq_auto_get(app.db.as_ref().unwrap(), path).unwrap(),
            None
        );
    }

    #[test]
    fn hold_ends_with_the_press() {
        assert!(!hold_after(false, false));
        assert!(!hold_after(false, true));
        assert!(!hold_after(true, false));
        assert!(hold_after(true, true));
    }

    /// Gives `app.ctx` a frame with the primary button down or up, as the app's input does.
    fn pointer_frame(app: &mut App, pressed: bool) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 300.0),
            )),
            events: vec![egui::Event::PointerButton {
                pos: egui::pos2(10.0, 10.0),
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        app.ctx.run_ui(input, |_| {}).drop_without_applying_deltas();
    }

    #[test]
    fn auto_preset_holds_while_a_slider_is_held() {
        let path = Path::new("/nonexistent/khz/held.mp3");
        let (mut app, ports) = test_app();
        app.cfg.eq.auto = true;
        app.now = Some(TrackInfo {
            path: path.to_path_buf(),
            sample_rate: Some(48_000),
            channels: Some(2),
            duration: None,
            kbps: None,
            codec: String::new(),
        });
        db::eq_auto_set(app.db.as_ref().unwrap(), path, Some("Rock")).unwrap();
        let rock = app.find_preset("Rock").expect("the built-in Rock preset");
        let moved_preamp = 2.5;
        let moved_bands = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5];
        let check = |app: &App,
                     ports: &crate::app::TestPorts,
                     preset: &str,
                     preamp: f32,
                     bands: [f32; crate::config::BANDS],
                     at: &str| {
            assert_eq!(app.cfg.eq.preset, preset, "{at}: active preset");
            assert!(
                (app.cfg.eq.preamp - preamp).abs() <= 1e-6,
                "{at}: config preamp {} != {preamp}",
                app.cfg.eq.preamp
            );
            assert_eq!(app.cfg.eq.bands, bands, "{at}: config bands");
            let engine = ports.shared.eq_params();
            assert_eq!(engine.enabled, app.cfg.eq.enabled, "{at}: engine enabled");
            assert!(
                (engine.preamp_db - preamp).abs() <= 1e-6,
                "{at}: engine preamp {} != {preamp}",
                engine.preamp_db
            );
            assert_eq!(engine.bands_db, bands, "{at}: engine bands");
        };

        // Press down, then AUTO loads Rock: the held slider cannot overwrite it.
        pointer_frame(&mut app, true);
        assert!(
            app.ctx.input(|i| i.pointer.any_down()),
            "the context saw no button down"
        );
        app.auto_eq_for(path);
        check(
            &app,
            &ports,
            "Rock",
            rock.preamp,
            rock.bands,
            "after AUTO during the press",
        );
        app.set_eq_curve(moved_preamp, moved_bands);
        check(
            &app,
            &ports,
            "Rock",
            rock.preamp,
            rock.bands,
            "the held slider overwrote Rock",
        );

        // Release ends the hold; the next press moves the curve again.
        pointer_frame(&mut app, false);
        assert!(
            !app.ctx.input(|i| i.pointer.any_down()),
            "the context still sees the button down"
        );
        app.release_eq_hold(app.ctx.input(|i| i.pointer.any_down()));
        check(
            &app,
            &ports,
            "Rock",
            rock.preamp,
            rock.bands,
            "the release moved the curve",
        );
        pointer_frame(&mut app, true);
        app.release_eq_hold(app.ctx.input(|i| i.pointer.any_down()));
        app.set_eq_curve(moved_preamp, moved_bands);
        check(
            &app,
            &ports,
            "",
            moved_preamp,
            moved_bands,
            "the next press did not move the curve",
        );
        pointer_frame(&mut app, false);
    }

    #[test]
    fn auto_target_rules() {
        let p = Path::new("/m/a.mp3");
        assert_eq!(auto_target(false, true, Some(p)), None);
        assert_eq!(auto_target(true, false, Some(p)), None);
        assert_eq!(auto_target(true, true, None), None);
        assert_eq!(auto_target(true, true, Some(p)), Some(p));
    }
}
