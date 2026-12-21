//! The README's screenshot: three sloths over the in-memory Pigeonhole, driven by their keys,
//! fill a few groups with text, a picture, a voice clip, a file and a poll; alice's screen is
//! drawn with ratatui's TestBackend and written as SVG to $SLOTH_SCREENSHOT, in the default theme or
//! $SLOTH_THEME.
//! `scripts/screenshot.sh` runs it and turns the SVG into docs/screenshot.png.

use std::fmt::Write as _;
use std::path::Path;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
use pigeonhole_protocols::secret::Secret;
use pigeonhole_protocols::transport::sim::World;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use ratatui_image::picker::Picker;
use sloth::backend::{self, Keys, Source};
use sloth::ui::app::{App, Event, Focus, Overlay, Picture};
use sloth::ui::draw::{self, Screen};
use tokio::sync::mpsc;

const W: u16 = 120;
const H: u16 = 36;

struct Sloth {
    app: App,
    rx: mpsc::UnboundedReceiver<Event>,
    screen: Screen,
    term: Terminal<TestBackend>,
}

impl Sloth {
    fn new(w: &World, dir: &Path, name: &str, key: u8) -> Sloth {
        let (tx, rx) = mpsc::unbounded_channel();
        let tell = tx.clone();
        let cmd = backend::spawn(
            backend::Params {
                source: Source::Memory(w.clone()),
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
        Sloth { app, rx, screen: Screen::new(Picker::halfblocks()), term: Terminal::new(TestBackend::new(W, H)).unwrap() }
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

    fn say(&mut self, s: &str) {
        self.typed(s);
        self.key(KeyCode::Enter, KeyModifiers::NONE);
    }

    fn send_file(&mut self, path: &Path) {
        self.ctrl('f');
        if let Some(Overlay::Prompt(p)) = &mut self.app.overlay {
            p.input = ratatui_textarea::TextArea::from([path.display().to_string()]);
        }
        self.key(KeyCode::Enter, KeyModifiers::NONE);
    }

    fn focus(&mut self, f: Focus) {
        while self.app.focus != f {
            self.key(KeyCode::Tab, KeyModifiers::NONE);
        }
    }

    fn draw(&mut self) -> Buffer {
        let (app, screen) = (&mut self.app, &mut self.screen);
        self.term.draw(|f| draw::draw(f, app, screen)).unwrap();
        self.term.backend().buffer().clone()
    }

    /// The open group, if it is `name` and joined.
    fn in_group(&self, name: &str) -> bool {
        self.app.current().is_some_and(|c| c.joined() && c.view.as_ref().is_some_and(|v| v.name == name))
    }

    fn has(&self, text: &str) -> bool {
        self.app.chats.values().any(|c| c.lines.iter().any(|l| l.line.text == text))
    }

    fn has_file(&self, name: &str) -> bool {
        self.app.chats.values().any(|c| c.lines.iter().any(|l| l.line.attachment.as_ref().is_some_and(|a| a.name.starts_with(name))))
    }

    /// Picks the open group's poll in the messages, with the arrow keys.
    fn pick_poll(&mut self) {
        let c = self.app.current().expect("a group");
        let line = c.lines.iter().find(|l| c.polls.at(l.line.id).is_some()).expect("a poll").line.id;
        self.focus(Focus::Messages);
        self.key(KeyCode::End, KeyModifiers::NONE);
        while self.app.cursor != Some(line) {
            self.key(KeyCode::Up, KeyModifiers::NONE);
        }
    }

    /// The open group's poll's yes, maybe and no for each option.
    fn counts(&self) -> Vec<(usize, usize, usize)> {
        let Some(c) = self.app.current() else { return Vec::new() };
        let poll = c.lines.iter().find_map(|l| c.polls.at(l.line.id)?.view());
        poll.map(|p| p.options.iter().map(|o| (o.yes, o.maybe, o.no)).collect()).unwrap_or_default()
    }
}

/// Pump them all until `ok`.
fn until(all: &mut [&mut Sloth], what: &str, mut ok: impl FnMut(&mut [&mut Sloth]) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        for s in all.iter_mut() {
            s.pump();
        }
        if ok(all) {
            return;
        }
        assert!(Instant::now() < deadline, "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn create(s: &mut Sloth, group: &str) {
    s.ctrl('n');
    s.say(group);
    until(&mut [s], group, |s| s[0].in_group(group));
}

/// `all[joiner]` makes a voucher for `group`, and `all[member]` adds them by it.
fn join(all: &mut [&mut Sloth], member: usize, joiner: usize, group: &str) {
    all[joiner].ctrl('o');
    all[joiner].say(group);
    until(all, "a voucher", |s| s[joiner].app.current().and_then(|c| c.view.as_ref()).is_some_and(|v| !v.code.is_empty()));
    let code = all[joiner].app.current().unwrap().view.as_ref().unwrap().code.clone();
    all[member].ctrl('a');
    all[member].app.paste(&draw::group_code(&code));
    all[member].key(KeyCode::Enter, KeyModifiers::NONE);
    until(all, "a member to be added", |s| {
        s[joiner].in_group(group) && s[member].app.current().and_then(|c| c.view.as_ref()).is_some_and(|v| !v.adding)
    });
}

/// A lake at sunset, to send as a picture.
fn lake(path: &Path) {
    let img = image::RgbImage::from_fn(300, 150, |x, y| {
        let (fx, fy) = (x as f32 / 300.0, y as f32 / 150.0);
        let (sx, sy) = (x as f32 - 212.0, y as f32 - 60.0);
        if fy > 0.62 {
            image::Rgb([30, (70.0 + 80.0 * (1.0 - fy)) as u8, (120.0 + 60.0 * fx) as u8])
        } else if sx * sx + sy * sy < 315.0 {
            image::Rgb([255, 214, 120])
        } else if fy > 0.5 - 0.15 * (fx * 6.0).sin().abs() {
            image::Rgb([40, 80, 55])
        } else {
            image::Rgb([(250.0 - 80.0 * fy) as u8, (150.0 + 60.0 * fy) as u8, (110.0 + 120.0 * fy) as u8])
        }
    });
    img.save(path).unwrap();
}

#[test]
#[ignore = "draws the README's screenshot: scripts/screenshot.sh"]
fn screenshot() {
    let out = std::env::var("SLOTH_SCREENSHOT").expect("SLOTH_SCREENSHOT=/path/to/screenshot.svg");
    let w = World::default();
    let base = tempfile::tempdir().unwrap();
    let files = base.path().join("to-send");
    std::fs::create_dir_all(&files).unwrap();
    let mut alice = Sloth::new(&w, &base.path().join("alice"), "alice", 1);
    let theme = std::env::var("SLOTH_THEME").ok().filter(|t| !t.is_empty()).unwrap_or_else(|| sloth::theme::DEFAULT.into());
    alice.app.theme = sloth::theme::load(&theme, sloth::theme::config_dir().as_deref()).unwrap();
    let mut bob = Sloth::new(&w, &base.path().join("bob"), "bob", 2);
    let mut carol = Sloth::new(&w, &base.path().join("carol"), "carol", 3);

    // Groups besides the one shown: in climbing, bob writes later, so it shows unread.
    create(&mut alice, "book club");
    create(&mut alice, "family");
    create(&mut alice, "climbing");
    join(&mut [&mut alice, &mut bob], 0, 1, "climbing");
    let bob_climbing = bob.app.selected.clone().unwrap();
    alice.say("gym on thursday?");
    until(&mut [&mut alice, &mut bob], "climbing", |s| s[1].has("gym on thursday?"));

    create(&mut alice, "friends");
    let friends = alice.app.selected.clone().unwrap();
    join(&mut [&mut alice, &mut bob, &mut carol], 0, 1, "friends");
    join(&mut [&mut alice, &mut bob, &mut carol], 0, 2, "friends");
    let mut all = [&mut alice, &mut bob, &mut carol];

    all[0].say("welcome, both of you");
    until(&mut all, "alice's welcome", |s| s[1].has("welcome, both of you") && s[2].has("welcome, both of you"));
    all[1].say("hi! here's the lake from sunday");
    until(&mut all, "bob's line", |s| s[0].has("hi! here's the lake from sunday"));
    lake(&files.join("lake.png"));
    all[1].send_file(&files.join("lake.png"));
    until(&mut all, "the picture", |s| {
        s[0].draw();
        s[0].app.pictures.values().any(|p| matches!(p, Picture::Ready(_)))
    });
    all[0].say("gorgeous! where is that?");
    until(&mut all, "alice's question", |s| s[1].has("gorgeous! where is that?"));
    all[1].say("the lake past the ridge, about an hour's walk");
    until(&mut all, "bob's answer", |s| s[0].has("the lake past the ridge, about an hour's walk"));

    let tone = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/tone.opus")).unwrap();
    std::fs::write(files.join("voice.opus"), &tone).unwrap();
    all[2].send_file(&files.join("voice.opus"));
    let mut pdf = b"%PDF-1.7\n".to_vec();
    pdf.resize(240 * 1024, b' ');
    std::fs::write(files.join("trail-map.pdf"), pdf).unwrap();
    all[2].send_file(&files.join("trail-map.pdf"));
    all[2].say("lovely. the trail map, for next time");
    until(&mut all, "carol's clip, file and line", |s| {
        s[0].has_file("voice") && s[0].has_file("trail-map") && s[0].has("lovely. the trail map, for next time")
    });

    // A yes/maybe/no poll; bob and carol vote.
    all[0].ctrl('p');
    all[0].typed("Picnic? | Saturday | Sunday");
    all[0].key(KeyCode::Tab, KeyModifiers::NONE);
    all[0].key(KeyCode::Enter, KeyModifiers::NONE);
    until(&mut all, "the poll", |s| s[1].counts().len() == 2 && s[2].counts().len() == 2);
    // Each press cycles one option's vote from what has been counted, so wait for each.
    for (who, option, want) in [(1, "1", [(1, 0, 0), (0, 0, 1)]), (2, "1", [(2, 0, 0), (0, 0, 2)]), (2, "2", [(2, 0, 0), (1, 0, 1)]), (2, "2", [(2, 0, 0), (0, 1, 1)])] {
        all[who].pick_poll();
        all[who].typed(option);
        until(&mut all, "a vote", |s| s.iter().all(|s| s.counts() == want));
    }
    for s in all.iter_mut() {
        s.focus(Focus::Editor);
    }
    all[1].say("saturday works for me");
    until(&mut all, "bob's answer", |s| s[0].has("saturday works for me"));

    // Bob, in climbing.
    all[1].app.selected = Some(bob_climbing);
    all[1].say("thursday, 7pm");
    until(&mut all, "bob in climbing", |s| s[0].has("thursday, 7pm"));
    all[0].app.selected = Some(friends.clone());
    all[0].typed("see you saturday");
    for _ in 0..25 {
        for s in all.iter_mut() {
            s.pump();
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    // The in-memory Pigeonhole delivers in moments: spread the lines over an evening instead,
    // friends' from 18:02 to 18:47, and climbing's last after them.
    let evening = chrono::Local::now().date_naive().and_hms_opt(18, 2, 0).unwrap();
    let evening = evening.and_local_timezone(chrono::Local).unwrap();
    let at = |minutes: i64| (evening + chrono::Duration::minutes(minutes)).timestamp_millis();
    for (id, c) in alice.app.chats.iter_mut() {
        let n = c.lines.len().max(2) as i64;
        for (i, l) in c.lines.iter_mut().enumerate() {
            let i = i as i64;
            l.line.time = if *id == friends { at(45 * i / (n - 1)) } else { at(48 - 120 * (n - 1 - i)) };
        }
    }

    let buf = alice.draw();
    std::fs::write(&out, svg(&buf, &colour(alice.app.theme.background, false))).unwrap();
    let text: String = (0..H).map(|y| (0..W).map(|x| buf[(x, y)].symbol()).collect::<String>() + "\n").collect();
    eprintln!("{text}");
}

/// A terminal's sixteen colours, in Tokyo Night's palette.
fn colour(c: Color, fg: bool) -> String {
    let s = match c {
        Color::Rgb(r, g, b) => return format!("#{r:02x}{g:02x}{b:02x}"),
        Color::Reset if fg => "#c0caf5",
        Color::Reset | Color::Black => "#1a1b26",
        Color::Red => "#f7768e",
        Color::Green => "#9ece6a",
        Color::Yellow => "#e0af68",
        Color::Blue => "#7aa2f7",
        Color::Magenta => "#bb9af7",
        Color::Cyan => "#7dcfff",
        Color::Gray => "#a9b1d6",
        Color::DarkGray => "#565f89",
        Color::LightRed => "#ff899d",
        Color::LightGreen => "#9fe044",
        Color::LightYellow => "#faba4a",
        Color::LightBlue => "#8db0ff",
        Color::LightMagenta => "#c7a9ff",
        Color::LightCyan => "#a4daff",
        Color::White => "#c0caf5",
        Color::Indexed(i) => panic!("indexed colour {i}"),
    };
    s.into()
}

/// The screen as SVG on `page`, a cell at a time; half and full blocks as rectangles, so pictures have no seams.
fn svg(buf: &Buffer, page: &str) -> String {
    let (cw, ch) = (9.0f32, 19.0f32);
    let (pw, ph) = (W as f32 * cw + 24.0, H as f32 * ch + 24.0);
    let mut s = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='{pw}' height='{ph}' viewBox='0 0 {pw} {ph}'>\n\
         <rect width='100%' height='100%' rx='8' fill='{page}'/>\n\
         <g transform='translate(12 12)' font-family='JetBrainsMono Nerd Font Mono, DejaVu Sans Mono, monospace' font-size='15'>\n"
    );
    let rect = |s: &mut String, x: f32, y: f32, h: f32, fill: &str| {
        let _ = writeln!(s, "<rect x='{x}' y='{y}' width='{}' height='{}' fill='{fill}'/>", cw + 0.5, h + 0.5);
    };
    for y in 0..H {
        for x in 0..W {
            let c = &buf[(x, y)];
            let (mut fg, mut bg) = (c.fg, c.bg);
            if c.modifier.contains(Modifier::REVERSED) {
                (fg, bg) = (if bg == Color::Reset { Color::Black } else { bg }, if fg == Color::Reset { Color::Gray } else { fg });
            }
            let (px, py) = (x as f32 * cw, y as f32 * ch);
            if bg != Color::Reset {
                rect(&mut s, px, py, ch, &colour(bg, false));
            }
            match c.symbol() {
                "▀" => rect(&mut s, px, py, ch / 2.0, &colour(fg, true)),
                "▄" => rect(&mut s, px, py + ch / 2.0, ch / 2.0, &colour(fg, true)),
                "█" => rect(&mut s, px, py, ch, &colour(fg, true)),
                " " | "" => {}
                sym @ ("─" | "│" | "╭" | "╮" | "╰" | "╯" | "└") => {
                    // Box lines as strokes, from the cell's centre to the edges they reach.
                    let (cx, cy, r, b) = (px + cw / 2.0, py + ch / 2.0, px + cw, py + ch);
                    let d = match sym {
                        "─" => format!("M{px} {cy}H{r}"),
                        "│" => format!("M{cx} {py}V{b}"),
                        "╭" => format!("M{r} {cy}H{cx}V{b}"),
                        "╮" => format!("M{px} {cy}H{cx}V{b}"),
                        "╰" | "└" => format!("M{cx} {py}V{cy}H{r}"),
                        _ => format!("M{cx} {py}V{cy}H{px}"),
                    };
                    let _ = writeln!(s, "<path d='{d}' stroke='{}' stroke-width='1.2' fill='none'/>", colour(fg, true));
                }
                sym => {
                    let t = sym.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
                    let bold = if c.modifier.contains(Modifier::BOLD) { " font-weight='bold'" } else { "" };
                    let _ = writeln!(s, "<text x='{px}' y='{}' fill='{}'{bold}>{t}</text>", py + 14.5, colour(fg, true));
                }
            }
        }
    }
    s + "</g>\n</svg>\n"
}
