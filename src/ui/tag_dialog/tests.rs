use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, vec2};

use super::*;
use crate::app::Act as LibraryAct;
use crate::config::{Config, test_dir};
use crate::library::Track;
use crate::library::scanner::ScanRequest;
use crate::library::scanner::tests::write_wav;

const SIZE: egui::Vec2 = vec2(900.0, 800.0);
type Texts = Vec<(String, Rect)>;

/// A WAV with `values` as artist, album, album artist, year and genre; "" leaves a tag out.
fn song(path: &Path, values: [&str; 5]) {
    write_wav(path, 4410);
    let text = |v: &str| match v {
        "" => Change::Keep,
        v => Change::Set(v.to_string()),
    };
    let edit = TagEdit {
        artist: text(values[0]),
        album: text(values[1]),
        album_artist: text(values[2]),
        year: values[3].parse().map_or(Change::Keep, Change::Set),
        genre: text(values[4]),
        ..Default::default()
    };
    if !edit.is_empty() {
        tag_write::write(path, &edit).unwrap();
    }
}

/// The window over files of its own, driven as `App` drives it: the job, the keys, the UI.
struct Rig {
    app: App,
    ctx: egui::Context,
    root: PathBuf,
    files: Vec<PathBuf>,
    /// What "Copy report" put on the clipboard.
    copied: Vec<String>,
}

impl Rig {
    /// Three files: artist the same in all, album and album artist different, year the same,
    /// no genre.
    fn new(test: &str) -> Self {
        let root = test_dir(&format!("tag-dialog-{test}"));
        let files: Vec<PathBuf> = ["a.wav", "b.wav", "c.wav"]
            .iter()
            .map(|n| root.join(n))
            .collect();
        for (file, (album, album_artist)) in files.iter().zip([("A", "X"), ("B", ""), ("C", "X")]) {
            song(file, ["Same", album, album_artist, "1999", ""]);
        }
        let cfg = Config {
            library_roots: vec![root.clone()],
            ..Config::default()
        };
        let (mut app, _ports) = App::for_test(cfg, None);
        app.db_path = root.join("library.db");
        let ctx = egui::Context::default();
        app.theme.apply(&ctx);
        Self {
            app,
            ctx,
            root,
            files,
            copied: Vec::new(),
        }
    }

    fn open(&mut self) {
        self.app.library = self.files.iter().map(|f| tags::read(f)).collect();
        let all = (0..self.files.len()).collect();
        self.app.apply_library_act(LibraryAct::EditTags(all));
        self.settle();
    }

    fn frame(&mut self, events: Vec<Event>) -> Texts {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SIZE)),
            events,
            ..Default::default()
        };
        let app = &mut self.app;
        let out = self.ctx.run_ui(input, |ui| {
            app.handle_tag_events();
            app.frame_keys(ui.ctx());
            show(app, ui.ctx());
        });
        for command in &out.platform_output.commands {
            if let egui::OutputCommand::CopyText(t) = command {
                self.copied.push(t.clone());
            }
        }
        let texts = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Text(t) => Some((
                    t.galley.text().to_owned(),
                    t.galley.rect.translate(t.pos.to_vec2()),
                )),
                _ => None,
            })
            .collect();
        out.drop_without_applying_deltas();
        texts
    }

    fn settle(&mut self) -> Texts {
        for _ in 0..3 {
            self.frame(Vec::new());
        }
        self.frame(Vec::new())
    }

    fn texts(&mut self) -> Vec<String> {
        self.settle().into_iter().map(|(t, _)| t).collect()
    }

    fn shows(&mut self, text: &str) -> bool {
        self.texts().iter().any(|t| t == text)
    }

    fn click_at(&mut self, pos: Pos2) {
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.frame(vec![Event::PointerMoved(pos)]);
        self.frame(vec![button(true)]);
        self.frame(vec![button(false)]);
        self.settle();
    }

    #[track_caller]
    fn at(&mut self, name: &str) -> Pos2 {
        let found = self.settle();
        let rect = found.iter().find(|(t, _)| t == name);
        rect.unwrap_or_else(|| panic!("no {name:?}: {found:?}"))
            .1
            .center()
    }

    #[track_caller]
    fn click(&mut self, name: &str) {
        let at = self.at(name);
        self.click_at(at);
    }

    fn key(&mut self, key: Key) {
        self.key_with(key, Modifiers::NONE);
    }

    fn key_with(&mut self, key: Key, modifiers: Modifiers) {
        let event = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        self.frame(vec![event(true)]);
        self.frame(vec![event(false)]);
    }

    /// Replaces the text of field `i` by typing.
    #[track_caller]
    fn type_into(&mut self, i: usize, text: &str) {
        self.settle();
        let field = self.ctx.read_response(Id::new(("tag-field", i)));
        self.click_at(field.expect("the field").rect.center());
        self.key_with(Key::A, Modifiers::COMMAND);
        if text.is_empty() {
            self.key(Key::Delete);
        } else {
            self.frame(vec![Event::Text(text.into())]);
        }
        self.settle();
    }

    #[track_caller]
    fn dialog(&mut self) -> &mut TagDialog {
        self.app
            .ui
            .modals
            .tags
            .as_mut()
            .expect("the window is open")
    }

    #[track_caller]
    fn frames_until(&mut self, done: impl Fn(&TagDialog) -> bool) {
        let start = Instant::now();
        while !done(self.dialog()) {
            assert!(start.elapsed() < Duration::from_secs(10), "the job hangs");
            self.frame(Vec::new());
            std::thread::sleep(Duration::from_millis(1));
        }
        self.settle();
    }

    fn read(&mut self) {
        self.frames_until(|d| d.read.is_none());
    }

    fn report(&mut self) {
        self.frames_until(|d| matches!(d.stage, Stage::Report(_)));
    }

    /// A read job that the test feeds, in place of the real one.
    fn fake_read(&mut self) -> crossbeam_channel::Sender<ReadEvent> {
        let (tx, job) = job::fake();
        let dialog = self.dialog();
        dialog.read = Some(job);
        dialog.read_done = 0;
        dialog.refused = 0;
        dialog.fields = Default::default();
        tx
    }

    fn states_of(&self, which: &[usize]) -> Vec<(Vec<u8>, i64, i64, u64)> {
        self.states_at(which.iter().map(|&i| &self.files[i]))
    }

    fn states(&self) -> Vec<(Vec<u8>, i64, i64, u64)> {
        self.states_at(self.files.iter())
    }

    /// The bytes, the time of the last change and the inode of each file.
    fn states_at<'a>(
        &self,
        files: impl Iterator<Item = &'a PathBuf>,
    ) -> Vec<(Vec<u8>, i64, i64, u64)> {
        use std::os::unix::fs::MetadataExt;
        let state = |path: &PathBuf| {
            let m = std::fs::metadata(path).unwrap();
            let bytes = std::fs::read(path).unwrap();
            (bytes, m.mtime(), m.mtime_nsec(), m.ino())
        };
        files.map(state).collect()
    }
}

fn texts_of(d: &TagDialog) -> [&str; 5] {
    std::array::from_fn(|i| d.fields[i].text.as_str())
}

fn values(v: [&str; 5]) -> Option<[String; 5]> {
    Some(v.map(String::from))
}

#[test]
fn the_files_are_fixed_when_the_window_opens() {
    let mut rig = Rig::new("fixed");
    rig.open();
    let files = rig.files.clone();
    assert_eq!(rig.dialog().paths(), files);

    let other = Track::from_path(rig.root.join("other.wav"));
    rig.app.library.reverse();
    rig.app.library.insert(0, other);
    rig.app.library_gen += 1;
    rig.settle();
    assert_eq!(rig.dialog().paths(), files);

    // A path listed twice counts once; no track at all opens nothing.
    rig.app.ui.modals.tags = None;
    rig.app.apply_library_act(LibraryAct::EditTags(vec![1, 1]));
    assert_eq!(rig.dialog().paths().len(), 1);
    rig.app.ui.modals.tags = None;
    rig.app.apply_library_act(LibraryAct::EditTags(vec![99]));
    assert!(rig.app.ui.modals.tags.is_none());
}

#[test]
fn only_ticked_fields_are_in_the_edit() {
    let fields = |ticked: Option<usize>, text: &str| -> [FieldEdit; 5] {
        std::array::from_fn(|i| FieldEdit {
            change: ticked == Some(i),
            text: if ticked == Some(i) { text } else { "12" }.to_string(),
            now: Now::Several,
        })
    };
    assert_eq!(edit_of(&fields(None, "")), Ok(TagEdit::default()));
    let one = |i: usize, string: Change<String>, year: Change<u32>| {
        let mut edit = TagEdit::default();
        match i {
            0 => edit.artist = string,
            1 => edit.album = string,
            2 => edit.album_artist = string,
            3 => edit.year = year,
            _ => edit.genre = string,
        }
        edit
    };
    for i in 0..5 {
        let set = one(i, Change::Set("2001".into()), Change::Set(2001));
        assert_eq!(edit_of(&fields(Some(i), " 2001 ")), Ok(set), "{i}");
        let cleared = one(i, Change::Clear, Change::Clear);
        for empty in ["", "   "] {
            assert_eq!(edit_of(&fields(Some(i), empty)), Ok(cleared.clone()), "{i}");
        }
    }
    for bad in ["20x3", "0", "10000"] {
        assert_eq!(
            edit_of(&fields(Some(YEAR), bad)),
            Err("Year must be a number from 1 to 9999"),
            "{bad}"
        );
    }
}

#[test]
fn continue_needs_a_tick_and_a_year_that_is_a_number() {
    let mut rig = Rig::new("continue");
    rig.open();
    rig.read();
    let stays = |rig: &mut Rig| {
        rig.click("Continue");
        assert!(matches!(rig.dialog().stage, Stage::Fields));
    };
    stays(&mut rig);
    rig.click("Change year");
    for bad in ["20x3", "0", "10000"] {
        rig.type_into(YEAR, bad);
        assert!(rig.shows("Year must be a number from 1 to 9999"), "{bad}");
        stays(&mut rig);
    }
    rig.type_into(YEAR, "2001");
    rig.click("Continue");
    assert!(rig.shows("Year: 2001"));
}

#[test]
fn the_present_values_are_shown() {
    let mut rig = Rig::new("values");
    rig.files.push(rig.root.join("gone.wav"));
    rig.files.push(rig.root.join("clip.webm"));
    std::fs::write(&rig.files[4], b"not a song").unwrap();
    rig.open();
    rig.read();
    assert_eq!(texts_of(rig.dialog()), ["Same", "", "", "1999", ""]);
    assert!(rig.shows("5 files"));
    assert!(rig.shows("2 files cannot be changed; the report will name them"));
    let shown = rig.texts();
    let several = shown.iter().filter(|t| *t == "(several values)").count();
    assert_eq!(several, 2, "album and album artist: {shown:?}");
    assert!(!shown.iter().any(|t| t == "(will be removed)"), "{shown:?}");

    rig.click("Change album");
    rig.click("Change genre");
    let shown = rig.texts();
    let removed = shown.iter().filter(|t| *t == "(will be removed)").count();
    assert_eq!(removed, 2, "{shown:?}");
}

#[test]
fn a_late_value_leaves_typed_text_and_the_confirmed_edit() {
    let mut rig = Rig::new("late");
    rig.open();
    let tx = rig.fake_read();
    let file = |v| tx.send(ReadEvent::File(values(v))).unwrap();
    rig.click("Change artist");
    rig.click("Change album");
    rig.type_into(0, "Typed");
    assert!(rig.shows("(reading…)"));
    file(["Read", "Read", "Read", "1", "Read"]);
    rig.click("Continue");
    assert!(rig.shows("Artist: Typed"));
    assert!(rig.shows("Album: removed from the files"));
    assert!(rig.shows("Reading: 1 of 3 files"));

    file(["Read", "Read", "Read", "1", "Read"]);
    file(["Read", "Read", "Read", "1", "Read"]);
    tx.send(ReadEvent::Done).unwrap();
    rig.read();
    // Typed text stays, a ticked empty field stays empty, the others show the value.
    assert_eq!(texts_of(rig.dialog()), ["Typed", "", "Read", "1", "Read"]);
    let confirmed = TagEdit {
        artist: Change::Set("Typed".into()),
        album: Change::Clear,
        ..Default::default()
    };
    assert!(matches!(&rig.dialog().stage, Stage::Confirm(e) if *e == confirmed));
    assert!(rig.shows("Artist: Typed"));
    assert!(rig.shows("Album: removed from the files"));
}

#[test]
fn a_lost_read_says_so() {
    let mut rig = Rig::new("lost");
    rig.open();
    let tx = rig.fake_read();
    tx.send(ReadEvent::File(values(["Read"; 5]))).unwrap();
    drop(tx);
    rig.read();
    assert!(rig.shows("(not read)"));
    assert_eq!(texts_of(rig.dialog()), [""; 5]);
}

#[test]
fn the_confirmation_names_each_field_and_the_number_of_files() {
    let edit = TagEdit {
        album: Change::Clear,
        genre: Change::Set("Jazz".into()),
        year: Change::Set(2001),
        ..Default::default()
    };
    assert_eq!(
        lines(&edit),
        ["Album: removed from the files", "Year: 2001", "Genre: Jazz"]
    );

    let mut rig = Rig::new("confirm");
    rig.open();
    rig.read();
    rig.click("Change genre");
    rig.type_into(4, "Jazz");
    // Ticked and taken off again: not written, whatever the text.
    rig.click("Change artist");
    rig.type_into(0, "Not this");
    rig.click("Change artist");
    rig.click("Continue");
    let shown = rig.texts();
    assert_eq!(
        shown,
        ["Change 3 files?", "Genre: Jazz", "Back", "Write tags"]
    );
}

/// Tabs until the button `name` has the focus.
#[track_caller]
fn tab_to(rig: &mut Rig, name: &str) {
    let at = rig.at(name);
    for _ in 0..20 {
        rig.key(Key::Tab);
        let focused = rig.ctx.memory(|m| m.focused());
        let response = focused.and_then(|id| rig.ctx.read_response(id));
        if response.is_some_and(|r| r.rect.contains(at)) {
            return;
        }
    }
    panic!("Tab does not reach {name}");
}

#[test]
fn declining_writes_nothing() {
    let mut rig = Rig::new("declining");
    let before = rig.states();
    rig.open();
    rig.read();
    rig.click("Change genre");
    rig.type_into(4, "Jazz");
    let confirms = |rig: &mut Rig| matches!(rig.dialog().stage, Stage::Confirm(_));

    // Enter twice on Continue, also in one frame, and held.
    let enter = |repeat| Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed: true,
        repeat,
        modifiers: Modifiers::NONE,
    };
    for _ in 0..2 {
        tab_to(&mut rig, "Continue");
        rig.key(Key::Enter);
        rig.key(Key::Enter);
        assert!(confirms(&mut rig));
        rig.click("Back");
        tab_to(&mut rig, "Continue");
        rig.frame(vec![enter(false)]);
        rig.frame(vec![enter(true)]);
        rig.frame(vec![enter(true)]);
        assert!(confirms(&mut rig));
        rig.key(Key::Escape);
        assert!(matches!(rig.dialog().stage, Stage::Fields));
    }

    // A double click on Continue.
    let at = rig.at("Continue");
    rig.click_at(at);
    let button = |pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    rig.frame(vec![button(true)]);
    rig.frame(vec![button(false)]);
    assert!(confirms(&mut rig));

    // A click beside the window does nothing.
    rig.click_at(Pos2::new(5.0, 5.0));
    assert!(confirms(&mut rig));
    rig.click("Back");
    rig.click_at(Pos2::new(5.0, 5.0));
    assert!(matches!(rig.dialog().stage, Stage::Fields));
    rig.click("Continue");

    rig.key(Key::Escape);
    rig.key(Key::Escape);
    assert!(rig.app.ui.modals.tags.is_none());
    assert_eq!(rig.app.tag_runs_asked(), 0);
    assert!(rig.states() == before);
}

#[test]
fn the_report_names_every_failure() {
    let mut rig = Rig::new("report");
    rig.files.push(rig.root.join("gone.wav"));
    let mode = std::fs::Permissions::from_mode(0o444);
    std::fs::set_permissions(&rig.files[1], mode).unwrap();
    let before = rig.states_of(&[1]);
    rig.open();
    rig.read();
    assert!(rig.shows("1 file cannot be changed; the report will name it"));
    rig.click("Change genre");
    rig.type_into(4, "Jazz");
    rig.click("Continue");
    assert!(rig.shows("Change 4 files?"));
    rig.click("Write tags");
    rig.report();

    let Stage::Report(report) = &rig.dialog().stage else {
        unreachable!()
    };
    let report = report.clone();
    assert_eq!(
        (report.written, report.failed.len(), report.not_tried),
        (2, 2, 0)
    );
    assert_eq!(report.failed[0].0, rig.files[1]);
    assert_eq!(report.failed[1].0, rig.files[3]);
    let shown = rig.texts();
    let mut copied = vec!["Written: 2. Failed: 2. Not tried: 0.".to_string()];
    assert!(shown.contains(&copied[0]), "{shown:?}");
    for (path, why) in &report.failed {
        assert!(!why.is_empty());
        let name = path.file_name().unwrap().to_string_lossy();
        assert!(shown.contains(&format!("{name}: {why}")), "{shown:?}");
        copied.push(format!("{}: {why}", path.display()));
    }
    rig.click("Copy report");
    assert_eq!(rig.copied, [copied.join("\n")]);
    for i in [0, 2] {
        assert_eq!(tags::read(&rig.files[i]).genre.as_deref(), Some("Jazz"));
        assert_eq!(tags::read(&rig.files[i]).artist.as_deref(), Some("Same"));
    }
    assert!(rig.states_of(&[1]) == before);
    rig.key(Key::Escape);
    assert!(rig.app.ui.modals.tags.is_none());
}

#[test]
fn a_run_that_waits_can_be_stopped() {
    let mut rig = Rig::new("waits");
    let before = rig.states();
    rig.open();
    rig.read();
    rig.click("Change genre");
    rig.click("Continue");
    // Its events are never taken, so the run waits for it.
    rig.app
        .request_scan(ScanRequest::Full { force: false }, true);
    rig.click("Write tags");
    assert!(rig.shows("Writing tags"));
    assert!(rig.shows("0 of 3 files"));
    assert!(rig.shows("Waiting for the library…"));
    // Neither Escape nor a click beside leaves it.
    rig.key(Key::Escape);
    rig.click_at(Pos2::new(5.0, 5.0));
    assert!(matches!(rig.dialog().stage, Stage::Running { .. }));

    rig.click("Stop");
    rig.report();
    assert!(rig.shows("Written: 0. Failed: 0. Not tried: 3."));
    assert!(rig.states() == before);
    rig.click("Close");
    assert!(rig.app.ui.modals.tags.is_none());
}
