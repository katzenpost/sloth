//! A made-up screen, the same every time: a few groups and a conversation with each kind of line,
//! for the snapshot test and the themes' tests.

use chrono::{Local, TimeZone};
use pigeonhole_protocols::protocols::katzenqt1::client::{ChatView, LineView, MemberView};
use pigeonhole_protocols::protocols::katzenqt1::engine::{Attachment, Line, Notice, NoticeKind, Status};
use pigeonhole_protocols::protocols::katzenqt1::tally::{self, Mode, Polls};
use tokio::sync::mpsc;

use super::app::{App, ChatState, Focus, Overlay};
use crate::backend::{FileInfo, Link};

const ME: [u8; 32] = [1; 32];
const ALICE: [u8; 32] = [2; 32];
const BOB: [u8; 32] = [3; 32];

/// When the demo's lines were said: a fixed day, so that their times show the same anywhere.
fn at(hour: u32, minute: u32) -> i64 {
    Local.with_ymd_and_hms(2026, 1, 5, hour, minute, 0).single().map_or(0, |t| t.timestamp_millis())
}

fn line(id: usize, from: &[u8], name: &str, minute: u32, text: &str) -> LineView {
    LineView {
        line: Line { id, sender: from.to_vec(), text: text.into(), time: at(9, minute), ..Default::default() },
        mine: from == ME,
        acked: false,
        from: name.into(),
    }
}

fn view(id: &str, name: &str, joined: bool) -> ChatView {
    ChatView {
        id: id.into(),
        name: name.into(),
        joined,
        me: ME.to_vec(),
        code: String::new(),
        minting: !joined,
        adding: false,
        members: vec![
            MemberView { key: ME.to_vec(), name: "me".into() },
            MemberView { key: ALICE.to_vec(), name: "alice".into() },
            MemberView { key: BOB.to_vec(), name: "bob".into() },
        ],
        unsent: 0,
    }
}

fn attachment(id: usize, from: &[u8], name: &str, minute: u32, file: &str, size: usize) -> LineView {
    let mut l = line(id, from, name, minute, "");
    l.line.attachment = Some(Attachment { name: file.into(), filetype: String::new(), size, file: file.into() });
    l
}

/// The demo app, with `overlay` open over it.
pub fn app(overlay: Option<Overlay>) -> App {
    let (cmd, _) = mpsc::unbounded_channel();
    let (events, _) = mpsc::unbounded_channel();
    let dir = std::env::temp_dir().join("sloth-demo");
    let mut app = App::new(cmd, events, dir.join("files"), dir.join("cache"), "me".into());
    app.theme = crate::theme::Theme::built_in("classic");
    app.link = Link::Online;

    let mut lines = vec![
        line(1, &ALICE, "alice", 0, ""),
        line(2, &ALICE, "alice", 2, "Morning! Is everyone still on for the walk on Saturday?"),
        line(3, &BOB, "bob", 4, "Yes, if it doesn't rain. I'll bring the map."),
        line(4, &ME, "me", 5, "Count me in. Where do we meet?"),
        line(5, &ALICE, "alice", 7, ""),
        attachment(6, &BOB, "bob", 9, "trail.jpg", 184_320),
        attachment(7, &ALICE, "alice", 11, "directions.pdf", 52_410),
        attachment(8, &BOB, "bob", 12, "birdsong.opus", 21_000),
        line(9, &ME, "me", 14, "Thanks, see you there."),
    ];
    lines[0].line.notice = Some(Notice {
        kind: NoticeKind::NewGroup,
        args: vec!["walks".into()],
    });
    lines[3].acked = true;
    lines[8].line.status = Status::Pending;
    let options: Vec<String> = ["Station", "Bridge", "Café"].iter().map(|s| s.to_string()).collect();
    lines[4].line.tally = Some(tally::create(&[7; 16], "Where do we meet?", Mode::Availability, &options, &ALICE));
    app.info.insert("trail.jpg".into(), FileInfo { kind: "JPG image".into(), duration: None });
    app.pictures.insert("trail.jpg".into(), super::app::Picture::Failed("not in the demo".into()));
    app.info.insert("directions.pdf".into(), FileInfo { kind: "PDF document".into(), duration: None });
    app.info.insert("birdsong.opus".into(), FileInfo { kind: "Ogg audio".into(), duration: Some(std::time::Duration::from_secs(12)) });

    let mut walks = ChatState::default();
    walks.view = Some(view("a", "walks", true));
    walks.seen = 9;
    // Our votes: yes, maybe and no, sent as lines of ours that are not shown.
    for (i, a) in ["yes", "maybe", "no"].into_iter().enumerate() {
        let polls = Polls::from_lines(&lines, &ME);
        if let Some(t) = polls.vote(5, i, Some(a)) {
            let mut l = line(10 + i, &ME, "me", 8, "");
            l.line.tally = Some(t);
            lines.push(l);
        }
    }
    walks.polls = Polls::from_lines(&lines, &ME);
    walks.lines = lines;
    app.chats.insert("a".into(), walks);
    let mut book = ChatState::default();
    book.view = Some(view("b", "book club", true));
    book.lines = vec![line(1, &BOB, "bob", 20, "Chapter four by Thursday?"), line(2, &ALICE, "alice", 21, "Fine by me.")];
    app.chats.insert("b".into(), book);
    let mut joining = ChatState::default();
    joining.view = Some(view("c", "neighbours", false));
    app.chats.insert("c".into(), joining);

    app.selected = Some("a".into());
    app.focus = Focus::Messages;
    app.cursor = Some(5);
    app.notice("Sent to walks.", false);
    app.overlay = overlay;
    app
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use ratatui_image::picker::Picker;

    use super::*;
    use crate::ui::draw::{Screen, draw};

    /// Each row's text, then its runs of one style.
    fn show(buf: &Buffer) -> String {
        let mut out = String::new();
        for y in 0..buf.area.height {
            let text: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect();
            out.push_str(&format!("{y:2} |{text}|\n"));
            let mut run: Option<(u16, String)> = None;
            for x in 0..=buf.area.width {
                let s = (x < buf.area.width).then(|| {
                    let c = &buf[(x, y)];
                    format!("fg={:?} bg={:?} mod={:?}", c.fg, c.bg, c.modifier)
                });
                if run.as_ref().map(|(_, r)| Some(r) != s.as_ref()).unwrap_or(true) {
                    if let Some((from, r)) = run.take() {
                        out.push_str(&format!("     {from}..{x} {r}\n"));
                    }
                    run = s.map(|s| (x, s));
                }
            }
        }
        out
    }

    fn screens(app: &mut dyn FnMut() -> App) -> String {
        let mut out = String::new();
        for (what, overlay) in [
            ("messages", None),
            ("help", Some(Overlay::Help)),
            ("poll", Some(Overlay::Poll { chat: "a".into(), line: 5, option: 1 })),
        ] {
            let mut a = app();
            a.overlay = overlay;
            let mut screen = Screen::new(Picker::halfblocks());
            let mut term = Terminal::new(TestBackend::new(100, 34)).unwrap();
            term.draw(|f| draw(f, &mut a, &mut screen)).unwrap();
            out.push_str(&format!("== {what}\n{}", show(term.backend().buffer())));
        }
        // A group being joined, and the groups pane focused.
        let mut a = app();
        a.selected = Some("c".into());
        a.focus = Focus::Groups;
        let mut screen = Screen::new(Picker::halfblocks());
        let mut term = Terminal::new(TestBackend::new(100, 20)).unwrap();
        term.draw(|f| draw(f, &mut a, &mut screen)).unwrap();
        out.push_str(&format!("== joining\n{}", show(term.backend().buffer())));
        out
    }

    /// The classic theme draws as sloth did before it had themes. SLOTH_SNAPSHOT=write writes the
    /// snapshot anew.
    #[test]
    fn classic_looks_as_it_did() {
        let got = screens(&mut || app(None));
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/classic.snap");
        if std::env::var("SLOTH_SNAPSHOT").as_deref() == Ok("write") {
            std::fs::write(path, &got).unwrap();
        }
        let want = std::fs::read_to_string(path).unwrap();
        if got != want {
            let first = got.lines().zip(want.lines()).position(|(a, b)| a != b).unwrap_or(0);
            panic!("the classic theme draws differently, from line {}:\n got: {}\nwant: {}", first + 1, got.lines().nth(first).unwrap_or(""), want.lines().nth(first).unwrap_or(""));
        }
    }

    /// A theme with a background paints every cell, what opens over the rest too, and its
    /// popups in their own colour.
    #[test]
    fn themes_paint_the_whole_screen() {
        for (name, _) in crate::theme::BUILT_IN.iter().filter(|(n, _)| *n != "classic") {
            let theme = crate::theme::Theme::built_in(name);
            for overlay in [None, Some(Overlay::Help), Some(Overlay::Poll { chat: "a".into(), line: 5, option: 1 })] {
                let popup = overlay.is_some();
                let mut a = app(overlay);
                a.theme = theme.clone();
                let mut screen = Screen::new(Picker::halfblocks());
                let mut term = Terminal::new(TestBackend::new(100, 34)).unwrap();
                term.draw(|f| draw(f, &mut a, &mut screen)).unwrap();
                let buf = term.backend().buffer();
                let bgs: Vec<_> = buf.content().iter().map(|c| c.bg).collect();
                assert!(bgs.iter().all(|c| *c != ratatui::style::Color::Reset), "{name}: a cell left unpainted");
                assert_eq!(popup, bgs.contains(&theme.surface), "{name}: popups and the surface");
            }
            let mut a = app(None);
            a.theme = theme.clone();
            a.theme.transparent_background = true;
            let mut screen = Screen::new(Picker::halfblocks());
            let mut term = Terminal::new(TestBackend::new(100, 34)).unwrap();
            term.draw(|f| draw(f, &mut a, &mut screen)).unwrap();
            assert!(!term.backend().buffer().content().iter().any(|c| c.bg == theme.background), "{name}: transparent, yet painted");
        }
    }
}
