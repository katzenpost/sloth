//! sloth's side of the interop with hushphone, over pigeonhole-sim: a sloth driven by its keys
//! in one group with the real hushphone app, whose side is interop/hushphone/tests/ix.rs.
//! scripts/interop-hushphone.sh builds and runs the two. They meet through files in $IX:
//!   host:  make the group; wait for $IX/guest.voucher; add that member.
//!   guest: join; write the voucher to $IX/guest.voucher; wait to be added.
//! sloth takes its name, $IX_SLOTH_NAME, as on a first start; with IX_RESTART=1 it is then
//! started again, as a sloth quit and started later, before the group is made or joined.
//! Then each sends a line and reads the other's; hushphone checks the name it shows for sloth.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
use pigeonhole_protocols::protocols::katzenqt1::client::store::{Options, Store};
use pigeonhole_protocols::secret::Secret;
use sloth::backend::{self, Keys, Source};
use sloth::ui::app::{App, Event, Overlay};
use tokio::sync::mpsc;

struct Sloth {
    app: App,
    rx: mpsc::UnboundedReceiver<Event>,
    wait: Duration,
}

impl Sloth {
    fn new(sim: &str, dir: &Path, name: &str, key: &Secret, wait: Duration) -> Sloth {
        let (tx, rx) = mpsc::unbounded_channel();
        let tell = tx.clone();
        let cmd = backend::spawn(
            backend::Params {
                source: Source::SimSocket(sim.into()),
                state_dir: dir.join("state"),
                name: name.into(),
                keys: Keys::Given(key.clone()),
                wire_version: 4,
            },
            move |u| {
                let _ = tell.send(Event::Backend(u));
            },
        );
        let app = App::new(cmd, tx, dir.join("files"), dir.join("cache"), name.into());
        Sloth { app, rx, wait }
    }

    fn until(&mut self, what: &str, mut ok: impl FnMut(&mut Sloth) -> bool) {
        let started = Instant::now();
        loop {
            while let Ok(e) = self.rx.try_recv() {
                self.app.event(e);
            }
            self.app.tick();
            if ok(self) {
                eprintln!("IX OK {what} after {:.1} s", started.elapsed().as_secs_f64());
                return;
            }
            assert!(started.elapsed() < self.wait, "waited {:?} for {what}", self.wait);
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn key(&mut self, code: KeyCode, mods: KeyModifiers) {
        self.app.key(KeyEvent { code, modifiers: mods, kind: KeyEventKind::Press, state: KeyEventState::NONE });
    }

    fn typed(&mut self, s: &str) {
        for c in s.chars() {
            self.key(KeyCode::Char(c), KeyModifiers::NONE);
        }
    }

    fn enter(&mut self) {
        self.key(KeyCode::Enter, KeyModifiers::NONE);
    }

    fn ctrl(&mut self, c: char) {
        self.key(KeyCode::Char(c), KeyModifiers::CONTROL);
    }
}

fn env(k: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| panic!("{k} is not set; scripts/interop-hushphone.sh sets it"))
}

#[test]
#[ignore = "run by scripts/interop-hushphone.sh, beside hushphone and pigeonhole-sim"]
fn hushphone() {
    let dir = PathBuf::from(env("IX"));
    let role = env("IX_ROLE");
    let sim = env("IX_SIM");
    let group = env("IX_GROUP");
    let name = env("IX_SLOTH_NAME");
    let restart = std::env::var("IX_RESTART").is_ok_and(|r| r == "1");
    let wait = Duration::from_secs(std::env::var("IX_WAIT").ok().and_then(|w| w.parse().ok()).unwrap_or(120));
    let me = dir.join("sloth");
    let state = me.join("state");
    let key = Secret::new(&[7; 32]);
    // As main does: the name given on the first start, none on a later one.
    let settle = |given: Option<&str>| {
        sloth::name::settle(&state, Some(&key), given, &mut || -> String { panic!("asked again for the name given") }).unwrap()
    };
    eprintln!("IX START sloth {role} of {group}, restart {restart}");

    let mut s = Sloth::new(&sim, &me, &settle(Some(&name)), &key, wait);
    s.until("the state open", |s| s.app.att.is_some());
    if restart {
        drop(s);
        let started = Instant::now();
        while Store::open(&state, Options { no_sync: false, key: Some(key.clone()) }).is_err() {
            assert!(started.elapsed() < wait, "the state was not closed");
            std::thread::sleep(Duration::from_millis(20));
        }
        s = Sloth::new(&sim, &me, &settle(None), &key, wait);
        s.until("the state open again", |s| s.app.att.is_some());
    }

    if role == "host" {
        s.ctrl('n');
        s.typed(&group);
        s.enter();
        s.until("the group made", |s| s.app.current().is_some_and(|c| c.joined()));
        let v = dir.join("guest.voucher");
        s.until("hushphone's voucher", |_| v.exists());
        s.ctrl('a');
        assert!(matches!(s.app.overlay, Some(Overlay::Prompt(_))));
        s.app.paste(std::fs::read_to_string(&v).unwrap().trim());
        s.enter();
        assert!(s.app.overlay.is_none(), "the voucher was taken");
        s.until("hushphone added", |s| s.app.current().and_then(|c| c.view.as_ref()).is_some_and(|v| !v.adding && v.members.iter().any(|m| m.key != v.me)));
    } else {
        s.ctrl('o');
        s.typed(&group);
        s.enter();
        s.until("a voucher", |s| s.app.current().and_then(|c| c.view.as_ref()).is_some_and(|v| !v.code.is_empty()));
        let code = s.app.current().unwrap().view.as_ref().unwrap().code.clone();
        std::fs::write(dir.join("guest.voucher.tmp"), sloth::ui::draw::group_code(&code)).unwrap();
        std::fs::rename(dir.join("guest.voucher.tmp"), dir.join("guest.voucher")).unwrap();
        s.until("added by hushphone", |s| s.app.current().is_some_and(|c| c.joined()));
    }
    s.typed("hello from sloth");
    s.enter();
    s.until("hushphone's line", |s| s.app.current().is_some_and(|c| c.lines.iter().any(|l| !l.mine && l.line.text == "hello from hushphone")));
    let from = s.app.current().unwrap().lines.iter().find(|l| l.line.text == "hello from hushphone").unwrap().from.clone();
    eprintln!("IX SHOWN sloth shows hushphone as {from:?}");
    std::fs::write(dir.join("sloth.done"), b"").unwrap();
    // Stay until hushphone has read this side's line too.
    let done = dir.join("hush.done");
    s.until("hushphone done", |_| done.exists());
    assert_eq!(from, "hush");
}
