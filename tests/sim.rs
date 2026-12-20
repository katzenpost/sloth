//! Two sloths in one process, over the in-memory Pigeonhole (`transport::sim`), driven by their
//! keys as a user would and drawn with ratatui's TestBackend: create a group, join it by voucher,
//! and exchange text, a picture, a file and a sound clip.

use std::path::Path;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
use pigeonhole_protocols::secret::Secret;
use pigeonhole_protocols::transport::sim::World;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui_image::picker::Picker;
use sloth::backend::{self, Keys, Source};
use sloth::ui::app::{App, Event, Focus, Overlay};
use sloth::ui::draw::{self, Screen};
use tokio::sync::mpsc;

struct Sloth {
    app: App,
    rx: mpsc::UnboundedReceiver<Event>,
    screen: Screen,
    term: Terminal<TestBackend>,
    /// How long a step may take.
    wait: Duration,
}

impl Sloth {
    fn new(source: Source, wait: Duration, dir: &Path, name: &str, key: u8) -> Sloth {
        let (tx, rx) = mpsc::unbounded_channel();
        let tell = tx.clone();
        let cmd = backend::spawn(
            backend::Params {
                source,
                state_dir: dir.join("state"),
                name: name.into(),
                keys: Keys::Given(Secret::new(&[key; 32])),
                wire_version: 4,
            },
            move |u| {
                let _ = tell.send(Event::Backend(u));
            },
        );
        let app = App::new(cmd, tx, dir.join("files"), dir.join("cache"), name.into());
        Sloth { app, rx, screen: Screen::new(Picker::halfblocks()), term: Terminal::new(TestBackend::new(120, 40)).unwrap(), wait }
    }

    fn pump(&mut self) {
        while let Ok(e) = self.rx.try_recv() {
            self.app.event(e);
        }
        self.app.tick();
    }

    fn key(&mut self, code: KeyCode, mods: KeyModifiers) {
        self.app.key(KeyEvent { code, modifiers: mods, kind: KeyEventKind::Press, state: KeyEventState::NONE });
    }

    fn ctrl(&mut self, c: char) {
        self.key(KeyCode::Char(c), KeyModifiers::CONTROL);
    }

    fn typed(&mut self, s: &str) {
        for c in s.chars() {
            self.key(KeyCode::Char(c), KeyModifiers::NONE);
        }
    }

    fn enter(&mut self) {
        self.key(KeyCode::Enter, KeyModifiers::NONE);
    }

    /// The screen, as text.
    fn screen(&mut self) -> String {
        let (app, screen) = (&mut self.app, &mut self.screen);
        self.term.draw(|f| draw::draw(f, app, screen)).unwrap();
        let buf = self.term.backend().buffer().clone();
        (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Pump both until `ok`, for as long as a step may take.
fn until(a: &mut Sloth, b: &mut Sloth, what: &str, mut ok: impl FnMut(&mut Sloth, &mut Sloth) -> bool) {
    let started = Instant::now();
    let deadline = started + a.wait;
    loop {
        a.pump();
        b.pump();
        if ok(a, b) {
            eprintln!("{what}: {:.1} s", started.elapsed().as_secs_f64());
            return;
        }
        assert!(Instant::now() < deadline, "waited {:?} for {what}", a.wait);
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn has_text(s: &Sloth, text: &str) -> bool {
    s.app.current().is_some_and(|c| c.lines.iter().any(|l| l.line.text == text))
}

fn arrived(s: &Sloth, name: &str) -> Option<String> {
    let c = s.app.current()?;
    let a = c.lines.iter().filter_map(|l| l.line.attachment.as_ref()).find(|a| a.name.starts_with(name))?;
    s.app.info.get(&a.file).map(|i| i.kind.clone())
}

#[test]
fn two_sloths_chat_by_voucher_with_pictures_files_and_sound() {
    let w = World::default();
    chat(|| Source::Memory(w.clone()), Duration::from_secs(120));
}

/// The same, live: through the kpclientd at SLOTH_LIVE_DAEMON (a socket path, @name or
/// host:port), on the mixnet it is connected to, such as namenlos. Each write takes a mixnet
/// round trip, so a step may take minutes.
#[test]
#[ignore = "needs a kpclientd on a live mixnet: SLOTH_LIVE_DAEMON=/path/to/socket"]
fn live_two_sloths_chat_by_voucher_with_pictures_files_and_sound() {
    let daemon = std::env::var("SLOTH_LIVE_DAEMON").expect("SLOTH_LIVE_DAEMON");
    chat(|| Source::Daemon(daemon.clone()), Duration::from_secs(900));
}

/// The same over a Reticulum mesh: through the replica whose Reticulum TCP interface is at
/// SLOTH_LIVE_REPLICA (host:port, such as namenlos's bridge, 162.220.11.225:4242).
#[cfg(not(target_os = "openbsd"))]
#[test]
#[ignore = "needs a replica on a Reticulum mesh: SLOTH_LIVE_REPLICA=host:port"]
fn mesh_two_sloths_chat_by_voucher_with_pictures_files_and_sound() {
    let replica = std::env::var("SLOTH_LIVE_REPLICA").expect("SLOTH_LIVE_REPLICA");
    chat(|| Source::Mesh(replica.clone(), sloth::mesh::BOX_SIZE), Duration::from_secs(900));
}

fn chat(source: impl Fn() -> Source, wait: Duration) {
    let base = tempfile::tempdir().unwrap();
    let mut alice = Sloth::new(source(), wait, &base.path().join("alice"), "alice", 1);
    let mut bob = Sloth::new(source(), wait, &base.path().join("bob"), "bob", 2);

    // Alice creates the group.
    alice.ctrl('n');
    alice.typed("friends");
    alice.enter();
    until(&mut alice, &mut bob, "alice's group", |a, _| a.app.current().is_some_and(|c| c.joined()));
    assert_eq!(alice.app.focus, Focus::Editor);
    assert!(alice.screen().contains("friends"));

    // Bob joins: his voucher shows, with its check and its QR code.
    bob.ctrl('o');
    bob.typed("friends");
    bob.enter();
    until(&mut alice, &mut bob, "bob's voucher", |_, b| b.app.current().and_then(|c| c.view.as_ref()).is_some_and(|v| !v.code.is_empty()));
    let code = bob.app.current().unwrap().view.as_ref().unwrap().code.clone();
    let shown = bob.screen();
    assert!(shown.contains("Give this voucher to a member"), "{shown}");
    assert!(shown.contains(&code[..8]), "the code shows, grouped: {shown}");
    assert!(shown.contains("check "), "{shown}");
    assert!(shown.contains('▀') || shown.contains('▄'), "the QR code shows: {shown}");

    // Alice adds bob with his voucher, pasted.
    alice.ctrl('a');
    assert!(matches!(alice.app.overlay, Some(Overlay::Prompt(_))));
    alice.app.paste(&sloth::ui::draw::group_code(&code));
    alice.enter();
    assert!(alice.app.overlay.is_none(), "the voucher was taken");
    until(&mut alice, &mut bob, "bob to be added", |_, b| b.app.current().is_some_and(|c| c.joined()));

    // Text, both ways.
    alice.typed("hello bob");
    alice.enter();
    until(&mut alice, &mut bob, "bob to read alice", |_, b| has_text(b, "hello bob"));
    assert_eq!(bob.app.focus, Focus::Editor, "the joined group opens in the editor");
    bob.typed("hi alice");
    bob.key(KeyCode::Enter, KeyModifiers::ALT);
    bob.typed("second line");
    bob.enter();
    until(&mut alice, &mut bob, "alice to read bob", |a, _| has_text(a, "hi alice\nsecond line"));
    let shown = alice.screen();
    assert!(shown.contains("hello bob") && shown.contains("hi alice") && shown.contains("second line"), "{shown}");

    // A picture: alice sends a PNG; bob sees it inline.
    let files = base.path().join("to-send");
    std::fs::create_dir_all(&files).unwrap();
    let img = image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([(x * 4) as u8, (y * 5) as u8, 128]));
    img.save(files.join("photo.png")).unwrap();
    alice.ctrl('f');
    // The prompt starts at ~/; the path in its place.
    if let Some(Overlay::Prompt(p)) = &mut alice.app.overlay {
        p.input = ratatui_textarea::TextArea::from([format!("{}/photo.png", files.display())]);
    }
    alice.enter();
    until(&mut alice, &mut bob, "bob to get the picture", |_, b| arrived(b, "photo").is_some());
    assert_eq!(arrived(&bob, "photo").as_deref(), Some("PNG image"));
    until(&mut alice, &mut bob, "bob to open the picture", |_, b| {
        let s = b.screen();
        s.contains("[picture] photo.png")
            && b.app.pictures.values().any(|p| matches!(p, sloth::ui::app::Picture::Ready(_)))
    });
    let shown = bob.screen();
    assert!(shown.contains("[picture] photo.png"), "{shown}");
    assert!(shown.contains('▀') || shown.contains('▄'), "drawn in half blocks: {shown}");

    // A file: bob sends a PDF; alice saves it.
    std::fs::write(files.join("notes.pdf"), b"%PDF-1.7\nsome notes").unwrap();
    bob.ctrl('f');
    if let Some(Overlay::Prompt(p)) = &mut bob.app.overlay {
        p.input = ratatui_textarea::TextArea::from([format!("{}/notes.pdf", files.display())]);
    }
    bob.enter();
    until(&mut alice, &mut bob, "alice to get the file", |a, _| arrived(a, "notes").is_some());
    assert_eq!(arrived(&alice, "notes").as_deref(), Some("PDF document"));
    assert!(alice.screen().contains("[file] notes.pdf"));
    alice.key(KeyCode::Esc, KeyModifiers::NONE); // editor -> messages
    alice.key(KeyCode::Up, KeyModifiers::NONE); // the newest line: the file
    alice.typed("s");
    let saved = alice.app.files_dir.join("received").join("notes.pdf");
    until(&mut alice, &mut bob, "alice to save the file", |_, _| saved.exists());
    assert_eq!(std::fs::read(&saved).unwrap(), b"%PDF-1.7\nsome notes");

    // A sound clip: alice sends a voice clip as push to talk would (Ogg Opus); bob sees its length.
    let tone = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/tone.opus")).unwrap();
    std::fs::write(files.join("tone.opus"), &tone).unwrap();
    alice.key(KeyCode::Esc, KeyModifiers::NONE);
    alice.ctrl('f');
    if let Some(Overlay::Prompt(p)) = &mut alice.app.overlay {
        p.input = ratatui_textarea::TextArea::from([format!("{}/tone.opus", files.display())]);
    }
    alice.enter();
    until(&mut alice, &mut bob, "bob to get the clip", |_, b| arrived(b, "tone").is_some());
    assert_eq!(arrived(&bob, "tone").as_deref(), Some("Ogg audio"));
    let shown = bob.screen();
    assert!(shown.contains("[sound] ▶ 0:0") && shown.contains("tone.opus"), "the clip shows with its length: {shown}");

    // Acknowledged: alice's first line gets its second tick once bob has read it.
    until(&mut alice, &mut bob, "bob's acknowledgement", |a, _| {
        a.app.current().is_some_and(|c| c.lines.iter().any(|l| l.mine && l.acked && l.line.text == "hello bob"))
    });
}
