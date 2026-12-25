//! Two sloths in one process, over the in-memory Pigeonhole (`transport::sim`), driven by their
//! keys as a user would and drawn with ratatui's TestBackend: create a group, join it by voucher,
//! exchange text, a picture, a file and a sound clip, and vote in a poll; and a third who joins
//! late, and gets the poll by asking for it.

use std::path::Path;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
use pigeonhole_protocols::protocols::katzenqt1::tally::PollView;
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

/// These tests run in sloth's sandbox, as sloth does once it is up (see src/sandbox.rs): entered
/// by the first test to want a directory, for the whole process. It leaves them one temporary
/// directory, made before it, that each test makes its own beneath (a sandbox that refuses
/// paths, such as FreeBSD's capability mode, would let no test make one later), this tree's test
/// data, and the live tests' daemon or replica (not on FreeBSD, whose live tests would need the
/// connect helper).
fn root() -> &'static Path {
    static ROOT: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        let root = tempfile::tempdir().unwrap().keep();
        let mut p = sloth::sandbox::Policy {
            write: vec![root.clone()],
            read: vec![env!("CARGO_MANIFEST_DIR").into()],
            ..Default::default()
        };
        match std::env::var("SLOTH_LIVE_DAEMON") {
            Ok(d) if d.starts_with('/') => p.sockets.push(d.into()),
            Ok(d) if !d.starts_with('@') => p.inet = true,
            _ => {}
        }
        p.inet |= std::env::var_os("SLOTH_LIVE_REPLICA").is_some();
        sloth::sandbox::enter(&p).expect("the sandbox");
        root
    })
}

/// A directory of its own for a test, under [`root`].
struct Base(std::path::PathBuf);

impl Base {
    fn new() -> Base {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let p = root().join(N.fetch_add(1, std::sync::atomic::Ordering::Relaxed).to_string());
        sloth::held::create_dir_all(&p).unwrap();
        Base(p)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Sloth {
    fn new(source: Source, wait: Duration, dir: &Path, name: &str, key: u8) -> Sloth {
        root();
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
        if Instant::now() >= deadline {
            let (wait, sa, sb) = (a.wait, a.screen(), b.screen());
            panic!("waited {wait:?} for {what}\n--- a:\n{sa}\n--- b:\n{sb}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Pump all of them until `ok`, for as long as a step may take.
fn until_all(all: &mut [&mut Sloth], what: &str, mut ok: impl FnMut(&mut [&mut Sloth]) -> bool) {
    let started = Instant::now();
    let deadline = started + all[0].wait;
    loop {
        for s in all.iter_mut() {
            s.pump();
        }
        if ok(all) {
            eprintln!("{what}: {:.1} s", started.elapsed().as_secs_f64());
            return;
        }
        assert!(Instant::now() < deadline, "waited {:?} for {what}", all[0].wait);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The poll the open group shows, and the line it is shown at.
fn poll(s: &Sloth) -> Option<(usize, PollView)> {
    let c = s.app.current()?;
    c.lines.iter().find_map(|l| Some((l.line.id, c.polls.at(l.line.id)?.view()?)))
}

/// Each option's yes, maybe and no.
fn counts(s: &Sloth) -> Vec<(usize, usize, usize)> {
    poll(s).map(|(_, p)| p.options.iter().map(|o| (o.yes, o.maybe, o.no)).collect()).unwrap_or_default()
}

/// Pick the poll in the messages, with the arrow keys.
fn pick_poll(s: &mut Sloth) {
    let (line, _) = poll(s).expect("a poll");
    while s.app.focus != Focus::Messages {
        s.key(KeyCode::Tab, KeyModifiers::NONE);
    }
    s.key(KeyCode::End, KeyModifiers::NONE);
    for _ in 0..1000 {
        if s.app.cursor == Some(line) {
            return;
        }
        s.key(KeyCode::Up, KeyModifiers::NONE);
    }
    panic!("the poll could not be picked");
}

/// `a` creates the group `name`.
fn create(a: &mut Sloth, b: &mut Sloth, name: &str) {
    a.ctrl('n');
    a.typed(name);
    a.enter();
    until(a, b, "the group", |a, _| a.app.current().is_some_and(|c| c.joined()));
}

/// `joiner` makes a voucher, and `member` adds them by it, pasted; returns the voucher.
fn join(member: &mut Sloth, joiner: &mut Sloth, name: &str) -> String {
    joiner.ctrl('o');
    joiner.typed(name);
    joiner.enter();
    until(member, joiner, "the voucher", |_, j| j.app.current().and_then(|c| c.view.as_ref()).is_some_and(|v| !v.code.is_empty()));
    let code = joiner.app.current().unwrap().view.as_ref().unwrap().code.clone();
    member.ctrl('a');
    assert!(matches!(member.app.overlay, Some(Overlay::Prompt(_))));
    member.app.paste(&sloth::ui::draw::group_code(&code));
    member.enter();
    assert!(member.app.overlay.is_none(), "the voucher was taken");
    code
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
    let base = Base::new();
    let mut alice = Sloth::new(source(), wait, &base.path().join("alice"), "alice", 1);
    let mut bob = Sloth::new(source(), wait, &base.path().join("bob"), "bob", 2);

    // Alice creates the group.
    create(&mut alice, &mut bob, "friends");
    assert_eq!(alice.app.focus, Focus::Editor);
    assert!(alice.screen().contains("friends"));

    // Bob joins: his voucher shows, with its check and its QR code; alice adds him with it, pasted.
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
    sloth::held::create_dir_all(&files).unwrap();
    let img = image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([(x * 4) as u8, (y * 5) as u8, 128]));
    let mut png = std::io::Cursor::new(Vec::new());
    img.write_to(&mut png, image::ImageFormat::Png).unwrap();
    put(&files.join("photo.png"), png.get_ref());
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
    put(&files.join("notes.pdf"), b"%PDF-1.7\nsome notes");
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
    until(&mut alice, &mut bob, "alice to save the file", |_, _| sloth::held::is_file(&saved));
    assert_eq!(sloth::held::read(&saved).unwrap(), b"%PDF-1.7\nsome notes");

    // A sound clip: alice sends a voice clip as push to talk would (Ogg Opus); bob sees its length.
    let tone = sloth::held::read(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/tone.opus"))).unwrap();
    put(&files.join("tone.opus"), &tone);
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

    polls(&mut alice, &mut bob);

    // Acknowledged: alice's first line gets its second tick once bob has read it and sent
    // something since (his votes); the acknowledgement rides only in a message he sends.
    until(&mut alice, &mut bob, "bob's acknowledgement", |a, _| {
        a.app.current().is_some_and(|c| c.lines.iter().any(|l| l.mine && l.acked && l.line.text == "hello bob"))
    });
}

/// A poll: alice makes one, both vote, bob changes his vote, bob may not close it and alice
/// does; both count the same all along.
fn polls(alice: &mut Sloth, bob: &mut Sloth) {
    // Alice makes a yes/maybe/no poll.
    alice.ctrl('p');
    alice.typed("Lunch? | Monday | Tuesday | Wednesday");
    alice.key(KeyCode::Tab, KeyModifiers::NONE);
    alice.enter();
    assert!(alice.app.overlay.is_none(), "the poll was taken");
    until(alice, bob, "bob to get the poll", |_, b| poll(b).is_some());
    let (_, p) = poll(bob).unwrap();
    assert_eq!((p.topic.as_str(), p.mode.name(), p.closed), ("Lunch?", "availability", false));
    assert_eq!(p.options.iter().map(|o| o.text.as_str()).collect::<Vec<_>>(), ["Monday", "Tuesday", "Wednesday"]);
    let shown = bob.screen();
    assert!(shown.contains("▣ poll · availability · open · by alice") && shown.contains("Lunch?"), "{shown}");
    assert!(shown.contains("Wednesday") && shown.contains("no votes yet"), "{shown}");
    assert!(!shown.contains("[a poll]"), "the poll, not its fallback text: {shown}");

    // Bob: Monday yes, with 1 on the picked poll; Tuesday maybe, in the poll's own view.
    pick_poll(bob);
    bob.typed("1");
    until(alice, bob, "bob's vote to be counted", |_, b| counts(b)[0] == (1, 0, 0));
    bob.enter();
    assert!(matches!(bob.app.overlay, Some(Overlay::Poll { .. })));
    bob.key(KeyCode::Down, KeyModifiers::NONE);
    bob.typed("m");
    until(alice, bob, "alice to read bob's votes", |a, _| counts(a) == [(1, 0, 0), (0, 1, 0), (0, 0, 1)]);

    // Alice: Wednesday yes, Monday no.
    pick_poll(alice);
    alice.enter();
    alice.key(KeyCode::Down, KeyModifiers::NONE);
    alice.key(KeyCode::Down, KeyModifiers::NONE);
    alice.typed("y");
    until(alice, bob, "alice's first vote", |a, _| counts(a)[2] == (1, 0, 1));
    alice.typed("1"); // in the poll's view, 1 cycles Monday: unmarked to yes
    until(alice, bob, "alice's second vote", |a, _| counts(a)[0] == (2, 0, 0));
    alice.typed("n");
    let want = [(1, 0, 1), (0, 1, 1), (1, 0, 1)];
    until(alice, bob, "both to count both votes", |a, b| counts(a) == want && counts(b) == want);

    // Bob changes his mind: Monday no, Wednesday yes.
    bob.key(KeyCode::Up, KeyModifiers::NONE);
    bob.typed("n");
    until(alice, bob, "bob's Monday no", |_, b| counts(b)[0] == (0, 0, 2));
    bob.typed("3");
    let want = [(0, 0, 2), (0, 1, 1), (2, 0, 0)];
    until(alice, bob, "both to count bob's new vote", |a, b| counts(a) == want && counts(b) == want);
    let shown = alice.screen();
    assert!(shown.contains("Monday") && shown.contains("0 yes · 0 maybe · 2 no"), "{shown}");
    assert!(shown.contains("2 yes · 0 maybe · 0 no"), "{shown}");
    assert!(shown.contains("yes: me, bob") || shown.contains("yes: bob, me"), "who chose what: {shown}");

    // Bob may not close it.
    bob.typed("c");
    assert!(bob.app.notice.as_ref().is_some_and(|n| n.error && n.text.contains("Only the member who made")));
    // Alice closes it: Wednesday wins, and no more votes are taken.
    alice.typed("c");
    until(alice, bob, "both to see it closed", |a, b| poll(a).is_some_and(|(_, p)| p.closed) && poll(b).is_some_and(|(_, p)| p.closed));
    bob.typed("y");
    assert!(bob.app.notice.as_ref().is_some_and(|n| n.text.contains("closed")));
    alice.key(KeyCode::Esc, KeyModifiers::NONE);
    bob.key(KeyCode::Esc, KeyModifiers::NONE);
    for s in [&mut *alice, &mut *bob] {
        assert_eq!(counts(s), want);
        let shown = s.screen();
        assert!(shown.contains("closed: Wednesday wins"), "{shown}");
        assert!(shown.contains("voted: "), "{shown}");
    }
}

/// A member who joins after a poll was made does not have it; the first vote they read makes
/// them ask for it, and the members holding it answer.
#[test]
fn a_late_member_asks_for_a_poll() {
    let w = World::default();
    let wait = Duration::from_secs(120);
    let base = Base::new();
    let mut alice = Sloth::new(Source::Memory(w.clone()), wait, &base.path().join("alice"), "alice", 1);
    let mut bob = Sloth::new(Source::Memory(w.clone()), wait, &base.path().join("bob"), "bob", 2);
    let mut carol = Sloth::new(Source::Memory(w.clone()), wait, &base.path().join("carol"), "carol", 3);

    create(&mut alice, &mut bob, "friends");
    join(&mut alice, &mut bob, "friends");
    until(&mut alice, &mut bob, "bob to be added", |_, b| b.app.current().is_some_and(|c| c.joined()));
    alice.ctrl('p');
    alice.typed("Where? | Park | Pub");
    alice.enter();
    until(&mut alice, &mut bob, "bob to get the poll", |_, b| poll(b).is_some());
    pick_poll(&mut bob);
    bob.typed("2");
    until(&mut alice, &mut bob, "alice to count bob's vote", |a, _| counts(a) == [(0, 0, 1), (1, 0, 0)]);

    join(&mut alice, &mut carol, "friends");
    until_all(&mut [&mut alice, &mut bob, &mut carol], "carol to be added", |s| {
        s[2].app.current().is_some_and(|c| c.joined()) && s[0].app.current().and_then(|c| c.view.as_ref()).is_some_and(|v| !v.adding)
    });
    assert!(poll(&carol).is_none(), "carol joined after the poll was made");

    // Bob votes again; carol reads a vote in a poll she lacks, asks for it, and gets it.
    bob.typed("1");
    let want = [(1, 0, 0), (1, 0, 0)];
    until_all(&mut [&mut alice, &mut bob, &mut carol], "carol to get the poll", |s| s.iter().all(|s| counts(s) == want));
    let (_, p) = poll(&carol).unwrap();
    assert_eq!(p.topic, "Where?");
    let shown = carol.screen();
    assert!(shown.contains("▣ poll · approval · open") && shown.contains("Park") && shown.contains("1 yes · 0 no"), "{shown}");
    // Carol votes in it, and the others count her.
    pick_poll(&mut carol);
    carol.typed("1");
    let want = [(2, 0, 0), (1, 0, 1)];
    until_all(&mut [&mut alice, &mut bob, &mut carol], "all to count carol", |s| s.iter().all(|s| counts(s) == want));
}


/// Bob gives his name on his first start and sloth is started again before he joins: alice must
/// see the name he gave, on his line and among the members, not the engine's "unnamed".
#[test]
fn a_name_given_on_the_first_start_is_sent_after_a_restart() {
    named_join(true);
}

#[test]
fn a_name_given_on_the_first_start_is_sent() {
    named_join(false);
}

fn named_join(restart: bool) {
    let w = World::default();
    let wait = Duration::from_secs(120);
    let base = Base::new();
    let state = base.path().join("bob").join("state");
    let key = Secret::new(&[2; 32]);
    // As main does: the name given (asked for, or --name) on the first start, none after.
    let settle = |given: Option<&str>| {
        sloth::name::settle(&state, Some(&key), given, &mut || -> String { panic!("asked again for the name given") }).unwrap()
    };
    let mut alice = Sloth::new(Source::Memory(w.clone()), wait, &base.path().join("alice"), "alice", 1);
    let mut bob = Sloth::new(Source::Memory(w.clone()), wait, &base.path().join("bob"), &settle(Some("bob")), 2);
    if restart {
        until(&mut alice, &mut bob, "bob's state open", |_, b| b.app.att.is_some());
        drop(bob);
        closed(&state, &key);
        bob = Sloth::new(Source::Memory(w.clone()), wait, &base.path().join("bob"), &settle(None), 2);
    }
    create(&mut alice, &mut bob, "friends");
    join(&mut alice, &mut bob, "friends");
    until(&mut alice, &mut bob, "bob to be added", |_, b| b.app.current().is_some_and(|c| c.joined()));
    bob.typed("hi alice");
    bob.enter();
    until(&mut alice, &mut bob, "alice to read bob", |a, _| has_text(a, "hi alice"));
    let c = alice.app.current().unwrap();
    let from = c.lines.iter().find(|l| l.line.text == "hi alice").map(|l| l.from.clone());
    let v = c.view.as_ref().unwrap();
    let members: Vec<String> = v.members.iter().filter(|m| m.key != v.me).map(|m| m.name.clone()).collect();
    assert_eq!((from.as_deref(), members), (Some("bob"), vec!["bob".to_string()]), "alice's name for bob");
}

/// Waits for the client that had the state in `dir` open to have closed it, as a sloth that
/// quit has.
fn closed(dir: &Path, key: &Secret) {
    use pigeonhole_protocols::protocols::katzenqt1::client::store::{Options, Store};
    let started = Instant::now();
    let held = sloth::keys::state_dir(dir).unwrap();
    while Store::open_dir(held.clone(), Options { no_sync: false, key: Some(key.clone()) }).is_err() {
        assert!(started.elapsed() < Duration::from_secs(30), "the state was not closed");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Write a new file, as the user's own would be: through the held directories in a sandbox.
fn put(path: &Path, bytes: &[u8]) {
    use std::io::Write;
    sloth::held::create_new(path).unwrap().write_all(bytes).unwrap();
}
