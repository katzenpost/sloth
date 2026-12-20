//! Drawing [`App`] with ratatui: the groups, the messages with their pictures inline, the
//! editor, a status line, and what opens over them.

use std::collections::HashMap;

use chrono::{DateTime, Local, TimeZone};
use pigeonhole_protocols::protocols::katzenqt1::client::LineView;
use pigeonhole_protocols::protocols::katzenqt1::engine::{Status, parse_voucher_code, plain};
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
    let [main, status] = Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).areas(f.area());
    let groups_w = if main.width < 70 { 18 } else { 26 };
    let [groups, chat] = Layout::horizontal([Constraint::Length(groups_w), Constraint::Min(20)]).areas(main);
    draw_groups(f, app, groups);
    draw_chat(f, app, screen, chat);
    draw_status(f, app, status);
    if app.overlay.is_some() {
        draw_overlay(f, app, screen);
    }
}

fn border(focused: bool) -> Block<'static> {
    let b = Block::default().borders(Borders::ALL).border_type(BorderType::Rounded);
    if focused { b.border_style(Style::default().fg(Color::Cyan)) } else { b.border_style(Style::default().fg(Color::DarkGray)) }
}

fn draw_groups(f: &mut Frame, app: &App, area: Rect) {
    let block = border(app.focus == Focus::Groups && app.overlay.is_none()).title(" Groups ");
    let inner = block.inner(area);
    f.render_widget(block, area);
    let order = app.order();
    if order.is_empty() {
        let p = Paragraph::new(vec![
            Line::from("No groups yet.").dim(),
            Line::from(""),
            Line::from("Ctrl+N creates one;").dim(),
            Line::from("Ctrl+O joins one.").dim(),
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
                spans.push(Span::styled("… ", Style::default().fg(Color::Yellow)));
            }
            let width = inner.width.saturating_sub(2 + if unread > 0 { 5 } else { 0 } + if c.joined() { 0 } else { 2 }) as usize;
            let mut style = Style::default();
            if selected {
                style = style.add_modifier(Modifier::BOLD);
            }
            if unread > 0 {
                style = style.fg(Color::White);
            }
            spans.push(Span::styled(clip(&name, width), style));
            if unread > 0 {
                spans.push(Span::styled(format!(" ({})", unread.min(99)), Style::default().fg(Color::Yellow)));
            }
            let mut l = Line::from(spans);
            if selected {
                l = l.style(Style::default().bg(Color::Rgb(40, 40, 60)));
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
fn tint(key: &[u8]) -> Color {
    const T: [Color; 8] = [
        Color::LightRed,
        Color::LightGreen,
        Color::LightYellow,
        Color::LightBlue,
        Color::LightMagenta,
        Color::LightCyan,
        Color::Rgb(255, 170, 90),
        Color::Rgb(170, 200, 255),
    ];
    T[crate::text::tint(key) as usize % T.len()]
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
    let now = Local::now();
    let names = shown_names(c);
    let text_w = width.saturating_sub(3) as usize;
    let mut out = Vec::new();
    for l in &c.lines {
        let id = l.line.id;
        let picked = app.cursor == Some(id) && app.focus == Focus::Messages;
        let gutter = if picked { Span::styled("▌ ", Style::default().fg(Color::Cyan)) } else { Span::raw("  ") };
        if let Some(n) = &l.line.notice {
            for (i, row) in wrap(&crate::text::terminal(&plain(n)).0, text_w.saturating_sub(2)).into_iter().enumerate() {
                let lead = if i == 0 { "— " } else { "  " };
                out.push((id, Item::Text(Line::from(vec![gutter.clone(), Span::styled(format!("{lead}{row}"), Style::default().fg(Color::DarkGray).italic())]))));
            }
            continue;
        }
        out.push((id, Item::Text(header(l, &names, now, gutter.clone()))));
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
                None => Span::styled(format!("[file] {name} · {size} · arriving…"), Style::default().fg(Color::DarkGray)),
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
                    Span::styled(format!("[sound] {state} · {name}"), Style::default().fg(Color::LightGreen))
                }
                Some(i) if files::is_picture(&i.kind) => {
                    Span::styled(format!("[picture] {name} · {size}"), Style::default().fg(Color::LightBlue))
                }
                Some(i) => Span::styled(format!("[file] {name} · {} · {size} · s saves it", i.kind), Style::default().fg(Color::LightYellow)),
            };
            out.push((id, Item::Text(Line::from(vec![gutter.clone(), what]))));
            if info.is_some_and(|i| files::is_picture(&i.kind)) {
                match app.pictures.get(&a.file) {
                    Some(Picture::Ready(img)) => {
                        let max = Size::new(width.saturating_sub(3).min(PICTURE_COLS), PICTURE_ROWS);
                        out.push((id, Item::Picture { file: a.file.clone(), size: screen.fit(img, max) }));
                    }
                    Some(Picture::Failed(e)) => {
                        out.push((id, Item::Text(Line::from(vec![gutter.clone(), Span::styled(format!("(can't show it: {})", clip(e, 60)), Style::default().fg(Color::DarkGray))]))))
                    }
                    Some(Picture::Loading) => out.push((id, Item::Text(Line::from(vec![gutter.clone(), Span::raw("(opening the picture…)").dim()])))),
                    None => {
                        want.push(a.file.clone());
                        out.push((id, Item::Text(Line::from(vec![gutter.clone(), Span::raw("(opening the picture…)").dim()]))));
                    }
                }
            }
        }
    }
    out
}

fn header(l: &LineView, names: &HashMap<Vec<u8>, String>, now: DateTime<Local>, gutter: Span<'static>) -> Line<'static> {
    let who = if l.mine {
        "me".to_string()
    } else {
        names.get(&l.line.sender.to_vec()).cloned().unwrap_or_else(|| crate::text::name(&l.from))
    };
    let mut spans = vec![
        gutter,
        Span::styled(time_of(l.line.time, now), Style::default().fg(Color::DarkGray)),
        Span::raw(" "),
        Span::styled(who, Style::default().fg(if l.mine { Color::Gray } else { tint(&l.line.sender) }).add_modifier(Modifier::BOLD)),
    ];
    if l.mine {
        let mark = match (l.line.status, l.acked) {
            (Status::Pending, _) => " … sending",
            (Status::Sent, true) => " ✓✓",
            (Status::Sent, false) => " ✓",
        };
        spans.push(Span::styled(mark, Style::default().fg(Color::DarkGray)));
    }
    Line::from(spans)
}

/// A voucher code in groups of eight characters, for reading out.
pub fn group_code(code: &str) -> String {
    code.chars().collect::<Vec<_>>().chunks(8).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join(" ")
}

fn draw_chat(f: &mut Frame, app: &mut App, screen: &mut Screen, area: Rect) {
    let focused_msgs = app.focus == Focus::Messages && app.overlay.is_none();
    let Some(id) = app.selected.clone() else {
        let block = border(focused_msgs);
        let inner = block.inner(area);
        f.render_widget(block, area);
        let p = Paragraph::new(vec![
            Line::from("sloth").bold(),
            Line::from("Group chat over Pigeonhole, through the Katzenpost mixnet or a Reticulum mesh.").dim(),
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
        title.push(Span::styled(format!("· {} ", clip(&who, 60)), Style::default().fg(Color::DarkGray)));
        if view.adding {
            title.push(Span::styled("· adding a member (x stops) ", Style::default().fg(Color::Yellow)));
        }
        if view.unsent > 0 {
            title.push(Span::styled(format!("· {} to write ", view.unsent), Style::default().fg(Color::DarkGray)));
        }
    }
    let block = border(focused_msgs).title(Line::from(title));
    let inner = block.inner(msgs);
    f.render_widget(block, msgs);
    if !joined {
        draw_voucher(f, &view, inner);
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
        let mut b = border(app.focus == Focus::Editor && app.overlay.is_none()).title(title);
        if rec.is_some() {
            b = b.border_style(Style::default().fg(Color::Red));
        }
        app.editor.set_block(b);
        f.render_widget(&app.editor, editor);
    }
}

fn draw_voucher(f: &mut Frame, view: &pigeonhole_protocols::protocols::katzenqt1::client::ChatView, area: Rect) {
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
    lines.push(Line::from(Span::styled(group_code(&view.code), Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD))));
    lines.push(Line::from(vec![Span::raw("check "), Span::styled(check.clone(), Style::default().add_modifier(Modifier::BOLD)), Span::raw(": their screen shows the same once they have it")]));
    lines.push(Line::from(""));
    lines.push(Line::from("p plays it by sound · y copies it · x stops joining").dim());
    lines.push(Line::from(""));
    let text_h = lines.len() as u16 + 1;
    let qr = crate::qr::lines(&view.code);
    let qr_w = qr.first().map_or(0, |r| r.chars().count() as u16);
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), area);
    // The QR code, if it fits whole below the text.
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
        f.render_widget(Paragraph::new("No messages yet.").dim(), area);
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
                        f.render_widget(Paragraph::new("  ┆ (picture: scroll to see it whole)").dim(), Rect { x: area.x, y, width: area.width, height: 1 });
                    }
                }
            }
        }
    }
    screen.forget_except(&used);
}

fn draw_status(f: &mut Frame, app: &App, area: Rect) {
    let (dot, label) = match app.link {
        Link::Online => (Color::Green, "online"),
        Link::Connecting => (Color::Yellow, "connecting"),
        Link::Offline => (Color::Yellow, "daemon offline"),
        Link::Unreachable => (Color::Red, "unreachable"),
    };
    let mut spans = vec![Span::styled(" ● ", Style::default().fg(dot)), Span::raw(label)];
    if let Some(n) = &app.notice {
        spans.push(Span::raw("  "));
        let text = crate::text::identifier(&n.text, 300);
        spans.push(Span::styled(text, if n.error { Style::default().fg(Color::LightRed) } else { Style::default().fg(Color::Gray) }));
    }
    let help = " F1 help ";
    let [left, right] = Layout::horizontal([Constraint::Min(10), Constraint::Length(help.len() as u16)]).areas(area);
    f.render_widget(Paragraph::new(Line::from(spans)), left);
    f.render_widget(Paragraph::new(help).dim(), right);
}

/// A rectangle `w` by `h` in the middle of `area`, shrunk to fit.
fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let (w, h) = (w.min(area.width), h.min(area.height));
    Rect { x: area.x + (area.width - w) / 2, y: area.y + (area.height - h) / 2, width: w, height: h }
}

fn draw_overlay(f: &mut Frame, app: &mut App, screen: &mut Screen) {
    let area = f.area();
    match &mut app.overlay {
        Some(Overlay::Help) => {
            let mut lines: Vec<Line> = BINDINGS
                .iter()
                .map(|(k, what)| Line::from(vec![Span::styled(format!("{k:<24}"), Style::default().fg(Color::Cyan)), Span::raw(*what)]))
                .collect();
            lines.push(Line::from(""));
            lines.push(Line::from(format!(
                "Pictures: {}. Hold to talk: {}.",
                if screen.kitty() { "kitty graphics" } else { "half blocks (no kitty graphics here)" },
                if app.talk.releases { "yes, key releases are reported" } else { "press Ctrl+T to start and again to send (no key releases seen yet)" }
            )).dim());
            let r = centered(area, 110, lines.len() as u16 + 4);
            f.render_widget(Clear, r);
            f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }).block(border(true).title(" Keys — Esc closes ")), r);
        }
        Some(Overlay::ConfirmLeave(id)) => {
            let name = app.chats.get(id.as_str()).and_then(|c| c.view.as_ref()).map(|v| crate::text::name(&v.name)).unwrap_or_default();
            let r = centered(area, 60, 5);
            f.render_widget(Clear, r);
            let p = Paragraph::new(vec![Line::from(format!("Leave {name}? Its messages go with it.")), Line::from(""), Line::from("y leaves · any other key stays").dim()])
                .block(border(true).title(" Leave "));
            f.render_widget(p, r);
        }
        Some(Overlay::Prompt(p)) => {
            let title = match &p.kind {
                PromptKind::Create => " Create a group ",
                PromptKind::Join => " Join a group ",
                PromptKind::Invite(_) => " Add a member ",
                PromptKind::Attach(_) => " Send a file ",
                PromptKind::Rename(_) => " Rename the group ",
            };
            let w = 80.min(area.width);
            let hint_rows = wrap(&p.hint, w.saturating_sub(4) as usize).len() as u16;
            let r = centered(area, w, 3 + hint_rows + 3);
            f.render_widget(Clear, r);
            let block = border(true).title(title);
            let inner = block.inner(r);
            f.render_widget(block, r);
            let [input, gap, hint] = Layout::vertical([Constraint::Length(3), Constraint::Length(0), Constraint::Min(1)]).areas(inner);
            let _ = gap;
            p.input.set_block(Block::default().borders(Borders::ALL).border_type(BorderType::Plain).border_style(Style::default().fg(Color::DarkGray)));
            f.render_widget(&p.input, input);
            f.render_widget(Paragraph::new(p.hint.clone()).wrap(Wrap { trim: true }).dim(), hint);
        }
        Some(Overlay::Picture(file)) => {
            let file = file.clone();
            let r = Rect { x: area.x + 1, y: area.y + 1, width: area.width.saturating_sub(2), height: area.height.saturating_sub(2) };
            f.render_widget(Clear, r);
            let block = border(true).title(" Picture — Esc closes ");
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
        None => {}
    }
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
