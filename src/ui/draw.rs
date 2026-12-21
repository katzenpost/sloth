//! Drawing [`App`] with ratatui: the groups, the messages with their pictures inline, the
//! editor, a status line, and what opens over them.

use std::collections::HashMap;

use chrono::{DateTime, Local, TimeZone};
use pigeonhole_protocols::protocols::katzenqt1::client::LineView;
use pigeonhole_protocols::protocols::katzenqt1::engine::{Status, parse_voucher_code, plain};
use pigeonhole_protocols::protocols::katzenqt1::tally::{Mode, Outcome, PollView, voter_id};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect, Size};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};
use ratatui_image::picker::{Picker, ProtocolType};
use ratatui_image::protocol::Protocol;
use ratatui_image::{Image, Resize};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::app::{App, BINDINGS, ChatState, Focus, Overlay, Picture, PromptKind};
use crate::backend::Link;
use crate::files;
use crate::theme::Theme;

/// The most rows a picture takes in the messages.
pub const PICTURE_ROWS: u16 = 12;
/// The most columns a picture takes in the messages.
pub const PICTURE_COLS: u16 = 64;

/// What draws pictures: the picker the terminal was asked for, and each picture made ready for
/// it at a size.
pub struct Screen {
    pub picker: Picker,
    protos: HashMap<(String, u16, u16), Protocol>,
}

impl Screen {
    pub fn new(picker: Picker) -> Screen {
        Screen { picker, protos: HashMap::new() }
    }

    /// Whether pictures are drawn with the kitty graphics protocol.
    pub fn kitty(&self) -> bool {
        self.picker.protocol_type() == ProtocolType::Kitty
    }

    /// The cells a picture fits in, within `max`, its shape kept.
    fn fit(&self, img: &image::DynamicImage, max: Size) -> Size {
        let f = self.picker.font_size();
        let (fw, fh) = (f.width.max(1) as f64, f.height.max(1) as f64);
        let (cw, ch) = ((img.width() as f64 / fw).ceil().max(1.0), (img.height() as f64 / fh).ceil().max(1.0));
        let scale = (max.width as f64 / cw).min(max.height as f64 / ch).min(1.0);
        Size::new(((cw * scale).floor() as u16).max(1), ((ch * scale).floor() as u16).max(1))
    }

    fn proto(&mut self, file: &str, img: &image::DynamicImage, size: Size) -> Option<&Protocol> {
        let key = (file.to_string(), size.width, size.height);
        if !self.protos.contains_key(&key) {
            let p = self.picker.new_protocol(img.clone(), size, Resize::Fit(None)).ok()?;
            self.protos.insert(key.clone(), p);
        }
        self.protos.get(&key)
    }

    /// Forget pictures drawn at sizes no longer used, so that a resize does not keep them all.
    fn forget_except(&mut self, used: &[(String, u16, u16)]) {
        if self.protos.len() > used.len() + 32 {
            self.protos.retain(|k, _| used.contains(k));
        }
    }
}

pub fn draw(f: &mut Frame, app: &mut App, screen: &mut Screen) {
    let t = app.theme.clone();
    if let Some(base) = t.base() {
        f.render_widget(Block::default().style(base), f.area());
    }
    let [main, status] = Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).areas(f.area());
    let groups_w = if main.width < 70 { 18 } else { 26 };
    let [groups, chat] = Layout::horizontal([Constraint::Length(groups_w), Constraint::Min(20)]).areas(main);
    draw_groups(f, app, &t, groups);
    draw_chat(f, app, &t, screen, chat);
    draw_status(f, app, &t, status);
    if app.overlay.is_some() {
        draw_overlay(f, app, &t, screen);
    }
}

fn border(t: &Theme, focused: bool) -> Block<'static> {
    let b = Block::default().borders(Borders::ALL).border_type(BorderType::Rounded);
    // Titles in `muted` when not focused: `border` may be too faint to read.
    b.border_style(t.fg(if focused { t.border_focused } else { t.border })).title_style(t.fg(if focused { t.border_focused } else { t.muted }))
}

fn draw_groups(f: &mut Frame, app: &App, t: &Theme, area: Rect) {
    let block = border(t, app.focus == Focus::Groups && app.overlay.is_none()).title(" Groups ");
    let inner = block.inner(area);
    f.render_widget(block, area);
    let order = app.order();
    if order.is_empty() {
        let p = Paragraph::new(vec![
            Line::from("No groups yet.").style(t.hint()),
            Line::from(""),
            Line::from("Ctrl+N creates one;").style(t.hint()),
            Line::from("Ctrl+O joins one.").style(t.hint()),
        ])
        .wrap(Wrap { trim: true });
        f.render_widget(p, inner);
        return;
    }
    let lines: Vec<Line> = order
        .iter()
        .take(inner.height as usize)
        .map(|id| {
            let c = &app.chats[id];
            let name = c.view.as_ref().map(|v| crate::text::name(&v.name)).unwrap_or_else(|| "?".into());
            let selected = app.selected.as_ref() == Some(id);
            let unread = c.unread();
            let mut spans = vec![Span::raw(if selected { "▸ " } else { "  " })];
            if !c.joined() {
                spans.push(Span::styled("… ", t.fg(t.warning)));
            }
            let width = inner.width.saturating_sub(2 + if unread > 0 { 5 } else { 0 } + if c.joined() { 0 } else { 2 }) as usize;
            let mut style = Style::default();
            if selected {
                style = style.add_modifier(Modifier::BOLD);
            }
            if unread > 0 {
                style = style.fg(t.unread);
            }
            spans.push(Span::styled(clip(&name, width), style));
            if unread > 0 {
                spans.push(Span::styled(format!(" ({})", unread.min(99)), t.fg(t.warning)));
            }
            let mut l = Line::from(spans);
            if selected {
                l = l.style(Style::default().bg(t.selection));
            }
            l
        })
        .collect();
    f.render_widget(Paragraph::new(lines), inner);
}

/// `s` cut to `width` columns, with an ellipsis where it was cut.
fn clip(s: &str, width: usize) -> String {
    if s.width() <= width {
        return s.to_string();
    }
    let mut out = String::new();
    for g in s.graphemes(true) {
        if out.width() + g.width() + 1 > width {
            break;
        }
        out.push_str(g);
    }
    out + "…"
}

/// `s` broken into lines at most `width` columns wide, between words where it can be.
pub fn wrap(s: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for para in s.split('\n') {
        let mut line = String::new();
        let mut w = 0;
        for word in para.split_word_bounds() {
            let ww = word.width();
            if w + ww <= width {
                line.push_str(word);
                w += ww;
                continue;
            }
            if word.trim().is_empty() {
                out.push(std::mem::take(&mut line));
                w = 0;
                continue;
            }
            if w > 0 && ww <= width {
                out.push(std::mem::take(&mut line));
                line.push_str(word);
                w = ww;
                continue;
            }
            for g in word.graphemes(true) {
                let gw = g.width();
                if w + gw > width && w > 0 {
                    out.push(std::mem::take(&mut line));
                    w = 0;
                }
                line.push_str(g);
                w += gw;
            }
        }
        out.push(line);
    }
    out
}

fn time_of(ms: i64, now: DateTime<Local>) -> String {
    let Some(t) = Local.timestamp_millis_opt(ms).single() else { return "     ".into() };
    match (now.date_naive() - t.date_naive()).num_days() {
        0 => t.format("%H:%M").to_string(),
        1..=6 => t.format("%a %H:%M").to_string(),
        _ => t.format("%d %b %H:%M").to_string(),
    }
}

/// A tint picked by the sender's key, so that a member cannot choose their own colour.
fn tint(t: &Theme, key: &[u8]) -> Color {
    t.sender(crate::text::tint(key) as usize)
}

/// One row of the messages, or a picture taking several.
enum Item {
    Text(Line<'static>),
    Picture { file: String, size: Size },
}

impl Item {
    fn height(&self) -> usize {
        match self {
            Item::Text(_) => 1,
            Item::Picture { size, .. } => size.height as usize,
        }
    }
}

/// The names shown for members, with a fingerprint added where two look alike.
fn shown_names(c: &ChatState) -> HashMap<Vec<u8>, String> {
    let Some(v) = &c.view else { return HashMap::new() };
    let mut by_skeleton: HashMap<String, usize> = HashMap::new();
    for m in &v.members {
        *by_skeleton.entry(crate::text::skeleton_of(&crate::text::name(&m.name))).or_default() += 1;
    }
    v.members
        .iter()
        .map(|m| {
            let n = crate::text::name(&m.name);
            let shown = if by_skeleton[&crate::text::skeleton_of(&n)] > 1 {
                format!("{n} ~{}", &crate::text::fingerprint(&m.key)[..6])
            } else {
                n
            };
            (m.key.to_vec(), shown)
        })
        .collect()
}

/// The rows of a group's messages, each with the id of the line it belongs to.
fn items(app: &App, screen: &Screen, c: &ChatState, width: u16, want: &mut Vec<String>) -> Vec<(usize, Item)> {
    let t = &app.theme;
    let now = Local::now();
    let names = shown_names(c);
    let text_w = width.saturating_sub(3) as usize;
    let voters = voter_names(c, &names);
    let mut out = Vec::new();
    for l in c.shown() {
        let id = l.line.id;
        let picked = app.cursor == Some(id) && app.focus == Focus::Messages;
        let gutter = if picked { Span::styled("▌ ", t.fg(t.accent)) } else { Span::raw("  ") };
        // A poll, shown at the line that brought it; its votes and closes are not shown.
        if let Some(poll) = c.polls.at(id).and_then(|p| p.view()) {
            out.push((id, Item::Text(header(t, l, &names, now, gutter.clone()))));
            let mine = c.polls.mine(id);
            let me = c.view.as_ref().map(|v| voter_id(&v.me)).unwrap_or_default();
            for row in poll_rows(t, &poll, &mine, &voters, me, text_w, picked) {
                let mut spans = vec![gutter.clone()];
                spans.extend(row.spans);
                out.push((id, Item::Text(Line::from(spans))));
            }
            continue;
        }
        if let Some(n) = &l.line.notice {
            for (i, row) in wrap(&crate::text::terminal(&plain(n)).0, text_w.saturating_sub(2)).into_iter().enumerate() {
                let lead = if i == 0 { "— " } else { "  " };
                out.push((id, Item::Text(Line::from(vec![gutter.clone(), Span::styled(format!("{lead}{row}"), t.fg(t.muted).italic())]))));
            }
            continue;
        }
        out.push((id, Item::Text(header(t, l, &names, now, gutter.clone()))));
        // A line with a file carries "[file name, size]" for clients that show only text; the
        // attachment row below says it better.
        let fallback = l.line.attachment.is_some() && l.line.text.starts_with("[file ") && l.line.text.ends_with(']');
        if !l.line.text.is_empty() && !fallback {
            let (body, _) = crate::text::terminal(&l.line.text);
            for row in wrap(&body, text_w) {
                out.push((id, Item::Text(Line::from(vec![gutter.clone(), Span::raw(row)]))));
            }
        }
        if let Some(a) = &l.line.attachment {
            let info = app.info.get(&a.file);
            // A push-to-talk clip is named by its hash: say what it is instead.
            let hashed = a.name.strip_suffix(".opus").is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()));
            let name = if hashed { "voice clip".to_string() } else { crate::text::identifier(&a.name, 80) };
            let size = crate::text::file_size(a.size);
            let what = match info {
                None => Span::styled(format!("[file] {name} · {size} · arriving…"), t.fg(t.muted)),
                Some(i) if files::is_sound(&i.kind) => {
                    let length = i.duration.map(crate::voice::show_duration).unwrap_or_else(|| "?:??".into());
                    let playing = app.playing.as_ref().filter(|p| Some(&p.chat) == app.selected.as_ref() && p.line == id);
                    let state = match playing {
                        Some(p) => {
                            let at = p.started.elapsed().min(p.length);
                            format!("■ playing {} / {length}", crate::voice::show_duration(at))
                        }
                        None => format!("▶ {length}"),
                    };
                    Span::styled(format!("[sound] {state} · {name}"), t.fg(t.sound))
                }
                Some(i) if files::is_picture(&i.kind) => {
                    Span::styled(format!("[picture] {name} · {size}"), t.fg(t.picture))
                }
                Some(i) => Span::styled(format!("[file] {name} · {} · {size} · s saves it", i.kind), t.fg(t.file)),
            };
            out.push((id, Item::Text(Line::from(vec![gutter.clone(), what]))));
            if info.is_some_and(|i| files::is_picture(&i.kind)) {
                match app.pictures.get(&a.file) {
                    Some(Picture::Ready(img)) => {
                        let max = Size::new(width.saturating_sub(3).min(PICTURE_COLS), PICTURE_ROWS);
                        out.push((id, Item::Picture { file: a.file.clone(), size: screen.fit(img, max) }));
                    }
                    Some(Picture::Failed(e)) => {
                        out.push((id, Item::Text(Line::from(vec![gutter.clone(), Span::styled(format!("(can't show it: {})", clip(e, 60)), t.fg(t.muted))]))))
                    }
                    Some(Picture::Loading) => out.push((id, Item::Text(Line::from(vec![gutter.clone(), Span::raw("(opening the picture…)").style(t.hint())])))),
                    None => {
                        want.push(a.file.clone());
                        out.push((id, Item::Text(Line::from(vec![gutter.clone(), Span::raw("(opening the picture…)").style(t.hint())]))));
                    }
                }
            }
        }
    }
    out
}

/// Who each voter id is: the members' names, and "me", as our own lines are headed.
fn voter_names(c: &ChatState, names: &HashMap<Vec<u8>, String>) -> HashMap<[u8; 16], String> {
    let mut out: HashMap<[u8; 16], String> = names.iter().map(|(k, n)| (voter_id(k), n.clone())).collect();
    if let Some(v) = &c.view {
        out.insert(voter_id(&v.me), "me".into());
    }
    out
}

fn voter_name(voters: &HashMap<[u8; 16], String>, v: &[u8; 16]) -> String {
    voters.get(v).cloned().unwrap_or_else(|| format!("? {}", hex::encode(&v[..3])))
}

/// How an availability is marked: ours on each option, and in the counts.
fn mark(t: &Theme, a: Option<&str>) -> (&'static str, Color) {
    match a {
        Some("yes") => ("✓", t.vote_yes),
        Some("maybe") => ("?", t.vote_maybe),
        Some("no") => ("✗", t.vote_no),
        _ => (" ", t.muted),
    }
}

/// An option's counts: yes and no, with maybe between in an availability poll.
fn counts(poll: &PollView, o: &pigeonhole_protocols::protocols::katzenqt1::tally::Count) -> String {
    match poll.mode {
        Mode::Approval => format!("{} yes · {} no", o.yes, o.no),
        Mode::Availability => format!("{} yes · {} maybe · {} no", o.yes, o.maybe, o.no),
    }
}

/// A poll's state, and once closed, its outcome.
fn poll_state(poll: &PollView) -> String {
    if !poll.closed {
        return "open".into();
    }
    match poll.outcome() {
        Outcome::Winner(w) => format!("closed: {} wins", crate::text::identifier(&w, 40)),
        Outcome::Tie(t) => {
            format!("closed: a tie, {}", t.iter().map(|o| crate::text::identifier(o, 20)).collect::<Vec<_>>().join(", "))
        }
        Outcome::NoWinner => "closed: no option has a yes".into(),
    }
}

/// A poll in the messages: its topic, mode and state, each option with our vote and its counts,
/// and who has voted.
fn poll_rows(t: &Theme, poll: &PollView, mine: &[(String, String)], voters: &HashMap<[u8; 16], String>, me: [u8; 16], width: usize, picked: bool) -> Vec<Line<'static>> {
    let accent = t.fg(t.poll);
    let mut out = Vec::new();
    let mut title = vec![Span::styled("▣ poll", accent.add_modifier(Modifier::BOLD)), Span::styled(format!(" · {} · {}", poll.mode.name(), poll_state(poll)), t.fg(t.muted))];
    if let Some(c) = &poll.creator {
        title.push(Span::styled(format!(" · by {}", voter_name(voters, c)), t.fg(t.muted)));
    }
    out.push(Line::from(title));
    for row in wrap(&crate::text::identifier(&poll.topic, crate::polls::TOPIC_MAX * 2), width.saturating_sub(2)) {
        out.push(Line::from(vec![Span::styled("│ ", accent), Span::styled(row, Style::default().add_modifier(Modifier::BOLD))]));
    }
    let names: Vec<String> = poll.options.iter().map(|o| crate::text::identifier(&o.text, 40)).collect();
    let name_w = names.iter().map(|n| n.width()).max().unwrap_or(0).min(width.saturating_sub(30).max(8));
    for (i, (o, name)) in poll.options.iter().zip(&names).enumerate() {
        let (m, colour) = mark(t, mine.iter().find(|(s, _)| *s == o.id).map(|(_, a)| a.as_str()));
        let number = if i < 9 { format!("{} ", i + 1) } else { "  ".into() };
        let name = clip(name, name_w);
        let pad = " ".repeat(name_w.saturating_sub(name.width()));
        out.push(Line::from(vec![
            Span::styled("│ ", accent),
            Span::styled(number, t.fg(t.muted)),
            Span::raw("["),
            Span::styled(m, Style::default().fg(colour).add_modifier(Modifier::BOLD)),
            Span::raw("] "),
            Span::raw(format!("{name}{pad}  ")),
            Span::styled(counts(poll, o), t.fg(t.secondary)),
        ]));
    }
    let who: Vec<String> = poll.ballots.iter().map(|b| voter_name(voters, &b.voter)).collect();
    let mut foot = if who.is_empty() { "no votes yet".to_string() } else { format!("voted: {}", who.join(", ")) };
    if picked && !poll.closed {
        foot.push_str(" · Enter votes, 1-9 cycles an option");
        if poll.may_close(&me) {
            foot.push_str(", c closes");
        }
    }
    for row in wrap(&foot, width.saturating_sub(2)) {
        out.push(Line::from(vec![Span::styled("└ ", accent), Span::styled(row, t.fg(t.muted))]));
    }
    out
}

fn header(t: &Theme, l: &LineView, names: &HashMap<Vec<u8>, String>, now: DateTime<Local>, gutter: Span<'static>) -> Line<'static> {
    let who = if l.mine {
        "me".to_string()
    } else {
        names.get(&l.line.sender.to_vec()).cloned().unwrap_or_else(|| crate::text::name(&l.from))
    };
    let mut spans = vec![
        gutter,
        Span::styled(time_of(l.line.time, now), t.fg(t.timestamp)),
        Span::raw(" "),
        Span::styled(who, Style::default().fg(if l.mine { t.secondary } else { tint(t, &l.line.sender) }).add_modifier(Modifier::BOLD)),
    ];
    if l.mine {
        let mark = match (l.line.status, l.acked) {
            (Status::Pending, _) => " … sending",
            (Status::Sent, true) => " ✓✓",
            (Status::Sent, false) => " ✓",
        };
        spans.push(Span::styled(mark, t.fg(t.mark)));
    }
    Line::from(spans)
}

/// A voucher code in groups of eight characters, for reading out.
pub fn group_code(code: &str) -> String {
    code.chars().collect::<Vec<_>>().chunks(8).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join(" ")
}

fn draw_chat(f: &mut Frame, app: &mut App, t: &Theme, screen: &mut Screen, area: Rect) {
    let focused_msgs = app.focus == Focus::Messages && app.overlay.is_none();
    let Some(id) = app.selected.clone() else {
        let block = border(t, focused_msgs);
        let inner = block.inner(area);
        f.render_widget(block, area);
        let p = Paragraph::new(vec![
            Line::from("sloth").bold(),
            Line::from("Group chat over Pigeonhole, through the Katzenpost mixnet or a Reticulum mesh.").style(t.hint()),
            Line::from(""),
            Line::from("Ctrl+N creates a group, Ctrl+O joins one by voucher, F1 lists every key."),
        ])
        .wrap(Wrap { trim: true });
        f.render_widget(p, inner);
        return;
    };
    let Some(c) = app.chats.get(&id) else { return };
    let joined = c.joined();
    let editor_rows = if joined { (app.editor.lines().len() as u16).clamp(1, 6) + 2 } else { 0 };
    let [msgs, editor] = Layout::vertical([Constraint::Min(3), Constraint::Length(editor_rows)]).areas(area);
    let Some(view) = c.view.clone() else { return };
    let mut title = vec![Span::styled(format!(" {} ", crate::text::name(&view.name)), Style::default().add_modifier(Modifier::BOLD))];
    if joined {
        // The members we read: everyone but ourselves, whom the view may or may not list.
        let names = shown_names(c);
        let mut others: Vec<String> = names.iter().filter(|(k, _)| **k != view.me.to_vec()).map(|(_, n)| n.clone()).collect();
        others.sort();
        let who = if others.is_empty() { "only you".to_string() } else { format!("you, {}", others.join(", ")) };
        title.push(Span::styled(format!("· {} ", clip(&who, 60)), t.fg(t.muted)));
        if view.adding {
            title.push(Span::styled("· adding a member (x stops) ", t.fg(t.warning)));
        }
        if view.unsent > 0 {
            title.push(Span::styled(format!("· {} to write ", view.unsent), t.fg(t.muted)));
        }
    }
    let block = border(t, focused_msgs).title(Line::from(title));
    let inner = block.inner(msgs);
    f.render_widget(block, msgs);
    if !joined {
        draw_voucher(f, t, &view, inner);
    } else {
        draw_messages(f, app, screen, &id, inner);
    }
    if joined {
        let rec = app.talk.recording.as_ref().map(|(_, since)| since.elapsed());
        let title = match rec {
            Some(d) if app.talk.releases => format!(" ● recording {} — let go of Ctrl+T to send, Esc drops it ", crate::voice::show_duration(d)),
            Some(d) => format!(" ● recording {} — Ctrl+T again sends, Esc drops it ", crate::voice::show_duration(d)),
            None => " Message ".to_string(),
        };
        let mut b = border(t, app.focus == Focus::Editor && app.overlay.is_none()).title(title);
        if rec.is_some() {
            b = b.border_style(t.fg(t.recording));
        }
        app.editor.set_block(b);
        app.editor.set_placeholder_style(t.fg(t.muted));
        f.render_widget(&app.editor, editor);
    }
}

fn draw_voucher(f: &mut Frame, t: &Theme, view: &pigeonhole_protocols::protocols::katzenqt1::client::ChatView, area: Rect) {
    let mut lines = vec![Line::from(vec![Span::raw("Joining "), Span::styled(crate::text::name(&view.name), Style::default().add_modifier(Modifier::BOLD))])];
    lines.push(Line::from(""));
    if view.minting || view.code.is_empty() {
        lines.push(Line::from("Making a voucher to join with: a round trip through the network, which can take a minute…"));
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), area);
        return;
    }
    let check = parse_voucher_code(&view.code)
        .and_then(|v| <[u8; 32]>::try_from(v.as_slice()).ok())
        .map(|v| crate::sound::check(&v))
        .unwrap_or_default();
    lines.push(Line::from("Give this voucher to a member of the group; they add you with it (Ctrl+A in sloth). Once they have, the group opens here."));
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(group_code(&view.code), t.fg(t.warning).add_modifier(Modifier::BOLD))));
    lines.push(Line::from(vec![Span::raw("check "), Span::styled(check.clone(), Style::default().add_modifier(Modifier::BOLD)), Span::raw(": their screen shows the same once they have it")]));
    lines.push(Line::from(""));
    lines.push(Line::from("p plays it by sound · y copies it · x stops joining").style(t.hint()));
    lines.push(Line::from(""));
    let text_h = lines.len() as u16 + 1;
    let qr = crate::qr::lines(&view.code);
    let qr_w = qr.first().map_or(0, |r| r.chars().count() as u16);
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), area);
    // The QR code, if it fits whole below the text: black on white whatever the theme, for what
    // reads it.
    // Black on white whatever the theme: what reads it needs the contrast.
    let room = area.height.saturating_sub(text_h + 2);
    if (qr.len() as u16) <= room && qr_w <= area.width {
        let at = Rect { x: area.x, y: area.y + text_h + 2, width: qr_w, height: qr.len() as u16 };
        let qr_lines: Vec<Line> = qr.into_iter().map(|r| Line::from(Span::styled(r, Style::default().fg(Color::White).bg(Color::Black)))).collect();
        f.render_widget(Paragraph::new(qr_lines), at);
    }
}

fn draw_messages(f: &mut Frame, app: &mut App, screen: &mut Screen, id: &str, area: Rect) {
    let mut want = Vec::new();
    let all = match app.chats.get(id) {
        Some(c) => items(app, screen, c, area.width, &mut want),
        None => return,
    };
    for file in want {
        app.want_picture(&file);
    }
    if all.is_empty() {
        f.render_widget(Paragraph::new("No messages yet.").style(app.theme.hint()), area);
        return;
    }
    let h = area.height as usize;
    let total: usize = all.iter().map(|(_, i)| i.height()).sum();
    app.scroll = app.scroll.min(total.saturating_sub(h));
    let mut start = total.saturating_sub(h + app.scroll);
    if let Some(cur) = app.cursor {
        let mut row = 0;
        let (mut a, mut b) = (None, 0);
        for (lid, it) in &all {
            if *lid == cur {
                a.get_or_insert(row);
                b = row + it.height();
            }
            row += it.height();
        }
        if let Some(a) = a {
            start = total.saturating_sub(h).min(a);
            if b > start + h {
                start = b - h;
            }
        }
    }
    let mut row = 0;
    let mut used = Vec::new();
    for (_, it) in all {
        let ih = it.height();
        let (top, bottom) = (row, row + ih);
        row = bottom;
        if bottom <= start || top >= start + h {
            continue;
        }
        let y = area.y + top.saturating_sub(start) as u16;
        match it {
            Item::Text(line) => f.render_widget(Paragraph::new(line), Rect { x: area.x, y, width: area.width, height: 1 }),
            Item::Picture { file, size } => {
                let whole = top >= start && bottom <= start + h;
                let img = match app.pictures.get(&file) {
                    Some(Picture::Ready(img)) => img,
                    _ => continue,
                };
                if whole {
                    let rect = Rect { x: area.x + 2, y, width: size.width, height: size.height };
                    used.push((file.clone(), size.width, size.height));
                    if let Some(p) = screen.proto(&file, img, size) {
                        f.render_widget(Image::new(p), rect);
                    }
                } else {
                    // Partly out of view: a placeholder where its visible rows are.
                    let vis_top = top.max(start);
                    let vis_bottom = bottom.min(start + h);
                    for r in vis_top..vis_bottom {
                        let y = area.y + (r - start) as u16;
                        f.render_widget(Paragraph::new("  ┆ (picture: scroll to see it whole)").style(app.theme.hint()), Rect { x: area.x, y, width: area.width, height: 1 });
                    }
                }
            }
        }
    }
    screen.forget_except(&used);
}

fn draw_status(f: &mut Frame, app: &App, t: &Theme, area: Rect) {
    let (dot, label) = match app.link {
        Link::Online => (t.online, "online"),
        Link::Connecting => (t.connecting, "connecting"),
        Link::Offline => (t.offline, "daemon offline"),
        Link::Unreachable => (t.unreachable, "unreachable"),
    };
    let mut spans = vec![Span::styled(" ● ", t.fg(dot)), Span::raw(label)];
    if let Some(n) = &app.notice {
        spans.push(Span::raw("  "));
        let text = crate::text::identifier(&n.text, 300);
        spans.push(Span::styled(text, t.fg(if n.error { t.error } else { t.secondary })));
    }
    let help = " F1 help ";
    let [left, right] = Layout::horizontal([Constraint::Min(10), Constraint::Length(help.len() as u16)]).areas(area);
    f.render_widget(Paragraph::new(Line::from(spans)), left);
    f.render_widget(Paragraph::new(help).style(t.hint()), right);
}

/// Clear `r` for what opens over the rest, in the theme's colours for it.
fn clear(f: &mut Frame, t: &Theme, r: Rect) {
    f.render_widget(Clear, r);
    if let Some(s) = t.popup() {
        f.render_widget(Block::default().style(s), r);
    }
}

/// A rectangle `w` by `h` in the middle of `area`, shrunk to fit.
fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let (w, h) = (w.min(area.width), h.min(area.height));
    Rect { x: area.x + (area.width - w) / 2, y: area.y + (area.height - h) / 2, width: w, height: h }
}

fn draw_overlay(f: &mut Frame, app: &mut App, t: &Theme, screen: &mut Screen) {
    let area = f.area();
    match &mut app.overlay {
        Some(Overlay::Help) => {
            let mut lines: Vec<Line> = BINDINGS
                .iter()
                .map(|(k, what)| Line::from(vec![Span::styled(format!("{k:<24}"), t.fg(t.accent)), Span::raw(*what)]))
                .collect();
            lines.push(Line::from(""));
            lines.push(Line::from(format!(
                "Pictures: {}. Hold to talk: {}.",
                if screen.kitty() { "kitty graphics" } else { "half blocks (no kitty graphics here)" },
                if app.talk.releases { "yes, key releases are reported" } else { "press Ctrl+T to start and again to send (no key releases seen yet)" }
            )).style(t.hint()));
            let r = centered(area, 110, lines.len() as u16 + 4);
            clear(f, t, r);
            f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }).block(border(t, true).title(" Keys — Esc closes ")), r);
        }
        Some(Overlay::ConfirmLeave(id)) => {
            let name = app.chats.get(id.as_str()).and_then(|c| c.view.as_ref()).map(|v| crate::text::name(&v.name)).unwrap_or_default();
            let r = centered(area, 60, 5);
            clear(f, t, r);
            let p = Paragraph::new(vec![Line::from(format!("Leave {name}? Its messages go with it.")), Line::from(""), Line::from("y leaves · any other key stays").style(t.hint())])
                .block(border(t, true).title(" Leave "));
            f.render_widget(p, r);
        }
        Some(Overlay::Prompt(p)) => {
            let title = match &p.kind {
                PromptKind::Create => " Create a group ",
                PromptKind::Join => " Join a group ",
                PromptKind::Invite(_) => " Add a member ",
                PromptKind::Attach(_) => " Send a file ",
                PromptKind::Rename(_) => " Rename the group ",
                PromptKind::Poll(_, Mode::Approval) => " Make a poll: yes/no (Tab switches) ",
                PromptKind::Poll(_, Mode::Availability) => " Make a poll: yes/maybe/no (Tab switches) ",
            };
            let w = 80.min(area.width);
            let hint_rows = wrap(&p.hint, w.saturating_sub(4) as usize).len() as u16;
            let r = centered(area, w, 3 + hint_rows + 3);
            clear(f, t, r);
            let block = border(t, true).title(title);
            let inner = block.inner(r);
            f.render_widget(block, r);
            let [input, gap, hint] = Layout::vertical([Constraint::Length(3), Constraint::Length(0), Constraint::Min(1)]).areas(inner);
            let _ = gap;
            p.input.set_block(Block::default().borders(Borders::ALL).border_type(BorderType::Plain).border_style(t.fg(t.border)));
            f.render_widget(&p.input, input);
            f.render_widget(Paragraph::new(p.hint.clone()).wrap(Wrap { trim: true }).style(t.hint()), hint);
        }
        Some(Overlay::Picture(file)) => {
            let file = file.clone();
            let r = Rect { x: area.x + 1, y: area.y + 1, width: area.width.saturating_sub(2), height: area.height.saturating_sub(2) };
            clear(f, t, r);
            let block = border(t, true).title(" Picture — Esc closes ");
            let inner = block.inner(r);
            f.render_widget(block, r);
            match app.pictures.get(&file) {
                Some(Picture::Ready(img)) => {
                    let size = screen.fit(img, Size::new(inner.width, inner.height));
                    if let Some(p) = screen.proto(&file, img, size) {
                        let at = centered(inner, size.width, size.height);
                        f.render_widget(Image::new(p), at);
                    }
                }
                Some(Picture::Failed(e)) => f.render_widget(Paragraph::new(format!("Can't show it: {e}")), inner),
                _ => {
                    app.want_picture(&file);
                    f.render_widget(Paragraph::new("Opening the picture…"), inner);
                }
            }
        }
        Some(Overlay::Poll { chat, line, option }) => {
            let (line, option) = (*line, *option);
            let Some(c) = app.chats.get(chat.as_str()) else { return };
            let Some(poll) = c.polls.at(line).and_then(|p| p.view()) else { return };
            let voters = voter_names(c, &shown_names(c));
            let mine = c.polls.mine(line);
            let w = 90.min(area.width);
            let lines = poll_detail(t, &poll, &mine, &voters, option, w.saturating_sub(4) as usize);
            let r = centered(area, w, lines.len() as u16 + 2);
            clear(f, t, r);
            f.render_widget(Paragraph::new(lines).block(border(t, true).title(" Poll — Esc closes ")), r);
        }
        None => {}
    }
}

/// A poll to vote in: each option with our vote, its counts and who chose what, the one picked
/// marked, and the keys.
fn poll_detail(t: &Theme, poll: &PollView, mine: &[(String, String)], voters: &HashMap<[u8; 16], String>, picked: usize, width: usize) -> Vec<Line<'static>> {
    let mut out: Vec<Line> = wrap(&crate::text::identifier(&poll.topic, crate::polls::TOPIC_MAX * 2), width)
        .into_iter()
        .map(|r| Line::from(Span::styled(r, Style::default().add_modifier(Modifier::BOLD))))
        .collect();
    let by = poll.creator.map(|c| format!(" · made by {}", voter_name(voters, &c))).unwrap_or_default();
    out.push(Line::from(format!("{} · {}{by}", poll.mode.name(), poll_state(poll))).style(t.hint()));
    out.push(Line::from(""));
    for (i, o) in poll.options.iter().enumerate() {
        let (m, colour) = mark(t, mine.iter().find(|(s, _)| *s == o.id).map(|(_, a)| a.as_str()));
        let here = i == picked;
        let mut style = Style::default();
        if here {
            style = style.add_modifier(Modifier::BOLD).bg(t.selection);
        }
        out.push(
            Line::from(vec![
                Span::styled(if here { "▸ " } else { "  " }, t.fg(t.accent)),
                Span::raw("["),
                Span::styled(m, Style::default().fg(colour).add_modifier(Modifier::BOLD)),
                Span::raw("] "),
                Span::raw(clip(&crate::text::identifier(&o.text, crate::polls::OPTION_MAX * 2), width.saturating_sub(8))),
            ])
            .style(style),
        );
        // Who chose what; a voter who left the option out counts as no.
        let mut by_choice: Vec<(&str, Vec<String>)> = poll.mode.domain().iter().map(|a| (*a, Vec::new())).collect();
        for b in &poll.ballots {
            let a = b.choice.iter().find(|(s, _)| *s == o.id).map_or("no", |(_, a)| a.as_str());
            if let Some((_, who)) = by_choice.iter_mut().find(|(d, _)| *d == a) {
                who.push(voter_name(voters, &b.voter));
            }
        }
        let who: Vec<String> = by_choice.into_iter().filter(|(_, w)| !w.is_empty()).map(|(a, w)| format!("{a}: {}", w.join(", "))).collect();
        let detail = if who.is_empty() { counts(poll, o) } else { format!("{} — {}", counts(poll, o), who.join("; ")) };
        for row in wrap(&detail, width.saturating_sub(6)) {
            out.push(Line::from(Span::styled(format!("      {row}"), t.fg(t.secondary))));
        }
    }
    out.push(Line::from(""));
    let keys = if poll.closed {
        "Closed: no more votes. Esc closes.".to_string()
    } else {
        let set = match poll.mode {
            Mode::Approval => "y yes · n no",
            Mode::Availability => "y yes · m maybe · n no",
        };
        format!("↑↓ pick · {set} · Space cycles · u unmarks · c closes it (its maker) · Esc")
    };
    for row in wrap(&keys, width) {
        out.push(Line::from(row).style(t.hint()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapping_keeps_words_and_breaks_long_ones() {
        assert_eq!(wrap("hello there world", 11), vec!["hello there", "world"]);
        assert_eq!(wrap("a\nb", 10), vec!["a", "b"]);
        assert_eq!(wrap(&"x".repeat(25), 10), vec!["x".repeat(10), "x".repeat(10), "x".repeat(5)]);
        assert!(wrap("日本語のテキストです", 6).iter().all(|l| l.width() <= 6));
        assert_eq!(wrap("", 5), vec![""]);
    }

    #[test]
    fn codes_are_grouped_for_reading() {
        assert_eq!(group_code("8so/D+D9qkFMnlXrzZVJ"), "8so/D+D9 qkFMnlXr zZVJ");
    }

    #[test]
    fn clipping_marks_the_cut() {
        assert_eq!(clip("friends", 10), "friends");
        assert_eq!(clip("a very long group name", 8), "a very …");
    }
}
