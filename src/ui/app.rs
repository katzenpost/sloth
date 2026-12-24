//! What sloth shows and what each key does, apart from the terminal: [`App`] takes the
//! backend's updates and the user's keys, and says what to send to the client. Work that takes a
//! while (reading files, decoding pictures, the microphone and the speaker) runs on threads of
//! its own and comes back as an [`Event`].

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use image::DynamicImage;
use pigeonhole_protocols::protocols::katzenqt1::client::{ChatView, LineView};
use pigeonhole_protocols::protocols::katzenqt1::engine::{ChatId, parse_voucher_code, voucher_code};
use pigeonhole_protocols::protocols::katzenqt1::tally::{Mode, Polls};
use ratatui_textarea::TextArea;
use tokio::sync::mpsc::UnboundedSender;
use zeroize::Zeroizing;

use crate::backend::{Attachments, Cmd, FileInfo, Link, Update};
use crate::files;

/// What comes back to the UI: the client's updates, and the results of work done off its thread.
pub enum Event {
    Backend(Update),
    /// A received picture, decoded and made small enough to show, or why not.
    Picture(String, Result<DynamicImage, String>),
    /// A file read to be sent to a group.
    Picked(ChatId, Result<files::Picked, String>),
    /// A push-to-talk clip, encoded: none if too short to keep.
    Clip(ChatId, Result<Option<crate::voice::Clip>, String>),
    /// A voucher heard through the microphone.
    Heard(Result<Option<[u8; crate::sound::PAYLOAD]>, String>),
    /// A sound file played to its end, or stopped.
    Played(Result<(), String>),
    /// Something to tell the user; `true` for trouble.
    Notice(String, bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Groups,
    Messages,
    Editor,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PromptKind {
    Create,
    Join,
    /// Add a member to the group by their voucher.
    Invite(ChatId),
    /// Send a file to the group.
    Attach(ChatId),
    Rename(ChatId),
    /// Make a poll in the group, in this mode (Tab switches it).
    Poll(ChatId, Mode),
}

pub struct Prompt {
    pub kind: PromptKind,
    pub input: TextArea<'static>,
    /// A line under the input: what to do, or what was found.
    pub hint: String,
}

pub enum Overlay {
    Help,
    Prompt(Box<Prompt>),
    /// Leave this group? y or n.
    ConfirmLeave(ChatId),
    /// A received picture, as large as the screen allows.
    Picture(String),
    /// The poll shown at line `line` of group `chat`, to vote in: `option` is the one picked.
    Poll { chat: ChatId, line: usize, option: usize },
}

#[derive(Default)]
pub struct ChatState {
    pub view: Option<ChatView>,
    pub lines: Vec<LineView>,
    /// The last line id read.
    pub seen: usize,
    /// The group's polls, rebuilt from its lines.
    pub polls: Polls,
    sync: crate::polls::Sync,
}

impl ChatState {
    pub fn unread(&self) -> usize {
        self.shown().filter(|l| l.line.id > self.seen && !l.mine && l.line.notice.is_none()).count()
    }

    /// The lines shown: all but the tally messages, a poll shown at the line that brought it.
    pub fn shown(&self) -> impl Iterator<Item = &LineView> {
        self.lines.iter().filter(|l| self.polls.shows(&l.line))
    }

    pub fn joined(&self) -> bool {
        self.view.as_ref().is_some_and(|v| v.joined)
    }

    fn last_time(&self) -> i64 {
        self.lines.last().map_or(0, |l| l.line.time)
    }
}

/// A picture received, as it stands.
pub enum Picture {
    Loading,
    Ready(DynamicImage),
    Failed(String),
}

/// What is playing.
pub struct Playing {
    pub chat: ChatId,
    pub line: usize,
    pub started: Instant,
    pub length: Duration,
    /// Set to stop a WAV; an Ogg Opus clip plays through rustic_audio, stopped through it.
    pub stop: Option<Arc<AtomicBool>>,
}

/// Push to talk: hold the talk key where the terminal reports key releases (the kitty keyboard
/// protocol), or press it once to start and once more to stop where it does not.
pub struct Talk {
    /// The terminal reports releases.
    pub releases: bool,
    /// Recording for this group since then.
    pub recording: Option<(ChatId, Instant)>,
    /// The last time the talk key was seen, pressed or repeating: without releases, a key held
    /// down repeats, and repeats close together are one press.
    last: Option<Instant>,
}

/// Without key releases, presses of the talk key closer together than this are one held press.
const HELD: Duration = Duration::from_millis(700);

#[derive(Debug, PartialEq, Eq)]
pub enum TalkAction {
    Start,
    Stop,
    Nothing,
}

impl Talk {
    /// What the talk key's event `kind` at `now` does: with releases, press starts and release
    /// sends; without, a press starts and the next press sends, a held key's repeats being one
    /// press.
    pub fn on(&mut self, kind: KeyEventKind, now: Instant) -> TalkAction {
        if kind == KeyEventKind::Release {
            // Seen at all: the terminal reports releases, whatever it said at the start.
            self.releases = true;
            self.last = None;
            return if self.recording.is_some() { TalkAction::Stop } else { TalkAction::Nothing };
        }
        let held = self.last.is_some_and(|l| now.duration_since(l) < HELD);
        self.last = Some(now);
        if kind == KeyEventKind::Repeat || held {
            return TalkAction::Nothing;
        }
        match (&self.recording, self.releases) {
            (None, _) => TalkAction::Start,
            // Without releases, the second press sends.
            (Some(_), false) => TalkAction::Stop,
            // A press while recording with releases: its release was lost; this one counts as held.
            (Some(_), true) => TalkAction::Nothing,
        }
    }
}

pub struct Notice {
    pub text: String,
    pub error: bool,
    pub at: Instant,
}

pub struct App {
    pub cmd: UnboundedSender<Cmd>,
    /// For work done off the UI thread to report back.
    pub events: UnboundedSender<Event>,
    pub chats: BTreeMap<ChatId, ChatState>,
    pub selected: Option<ChatId>,
    pub focus: Focus,
    pub editor: TextArea<'static>,
    /// The line picked in the messages, by id; none: the newest are shown.
    pub cursor: Option<usize>,
    /// How many rows up from the newest the messages are scrolled, when no line is picked.
    pub scroll: usize,
    pub link: Link,
    pub locked: Option<String>,
    pub notice: Option<Notice>,
    pub overlay: Option<Overlay>,
    pub att: Option<Attachments>,
    pub info: HashMap<String, FileInfo>,
    pub pictures: HashMap<String, Picture>,
    pub playing: Option<Playing>,
    pub voice: crate::voice::Voice,
    pub talk: Talk,
    pub listening: Option<Arc<AtomicBool>>,
    pub files_dir: PathBuf,
    /// Our own name, as the setup gave it.
    pub me: String,
    /// The request a group was made by, so that it is opened once made.
    ticket: u64,
    /// Text for the terminal's clipboard (OSC 52), written after the next draw.
    pub clipboard: Option<String>,
    pub quit: bool,
    /// The colours drawn with.
    pub theme: crate::theme::Theme,
}

/// Which key does what, for the help overlay and the README.
pub const BINDINGS: &[(&str, &str)] = &[
    ("Tab / Shift+Tab", "move between groups, messages and the editor"),
    ("↑ ↓  (k j)", "pick a group, or a message"),
    ("Enter", "open the group; send the message; open the picked message's attachment"),
    ("Alt+Enter, Shift+Enter", "a new line in the message"),
    ("PgUp / PgDn", "scroll the messages"),
    ("Esc", "leave the editor for the messages; close what is open"),
    ("Ctrl+N", "create a group"),
    ("Ctrl+O", "join a group: makes a voucher for a member to add you with"),
    ("Ctrl+A", "add a member by their voucher: typed, pasted, heard (Ctrl+L) or a QR picture's path"),
    ("Ctrl+F", "send a file; pictures are scaled down, without their metadata"),
    ("Ctrl+T", "push to talk: hold it (kitty keyboard), or press to start and again to send"),
    ("Ctrl+P", "make a poll: its topic, then | and each option; Tab switches yes/no and yes/maybe/no"),
    ("Space / Enter", "on a sound: play or stop it; on a picture: show it large; on a file: save it"),
    ("s", "on a file: save it into the files directory's received/"),
    ("1-9, c", "on a poll: cycle your vote for that option (unmarked, yes, maybe, no); close it if yours"),
    ("Enter on a poll", "vote: ↑↓ pick an option, y n m set it, Space cycles, u unmarks, c closes"),
    ("p", "on a joining group: play the voucher by sound"),
    ("y", "on a joining group: copy the voucher to the terminal's clipboard"),
    ("x", "on a joining group: stop joining; while adding a member: stop adding"),
    ("r", "rename the group (groups pane)"),
    ("Delete / L", "leave the group (groups pane)"),
    ("F1 / ?", "this help"),
    ("Ctrl+Q / Ctrl+C", "quit"),
];

/// How a vote changes one option.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vote {
    /// To the next availability: unmarked, yes, (maybe,) no, unmarked.
    Cycle,
    /// To this one, or unmarked.
    Set(Option<&'static str>),
}

const POLL_HINT: &str =
    "The question, then | and each option: Lunch? | Monday | Tuesday. Tab switches between yes/no and yes/maybe/no. Enter sends it.";

fn prompt_input(text: &str) -> TextArea<'static> {
    let mut t = TextArea::default();
    t.set_cursor_line_style(ratatui::style::Style::default());
    t.insert_str(text);
    t
}

pub fn new_editor() -> TextArea<'static> {
    let mut t = TextArea::default();
    t.set_cursor_line_style(ratatui::style::Style::default());
    t.set_placeholder_text("Write a message: Enter sends, Alt+Enter starts a new line");
    t
}

impl App {
    pub fn new(cmd: UnboundedSender<Cmd>, events: UnboundedSender<Event>, files_dir: PathBuf, cache_dir: PathBuf, me: String) -> App {
        App {
            cmd,
            events,
            chats: BTreeMap::new(),
            selected: None,
            focus: Focus::Groups,
            editor: new_editor(),
            cursor: None,
            scroll: 0,
            link: Link::Connecting,
            locked: None,
            notice: None,
            overlay: None,
            att: None,
            info: HashMap::new(),
            pictures: HashMap::new(),
            playing: None,
            voice: crate::voice::Voice::new(cache_dir),
            talk: Talk { releases: false, recording: None, last: None },
            listening: None,
            files_dir,
            me,
            ticket: 0,
            clipboard: None,
            quit: false,
            theme: crate::theme::Theme::built_in(crate::theme::DEFAULT),
        }
    }

    pub fn notice(&mut self, text: impl Into<String>, error: bool) {
        self.notice = Some(Notice { text: text.into(), error, at: Instant::now() });
    }

    fn send(&mut self, c: Cmd) {
        if self.cmd.send(c).is_err() {
            self.notice("The client has stopped.", true);
        }
    }

    /// The groups, newest activity first, then by name.
    pub fn order(&self) -> Vec<ChatId> {
        let mut ids: Vec<&ChatId> = self.chats.keys().collect();
        ids.sort_by(|a, b| {
            let (ca, cb) = (&self.chats[*a], &self.chats[*b]);
            let name = |c: &ChatState| c.view.as_ref().map(|v| v.name.to_lowercase()).unwrap_or_default();
            cb.last_time().cmp(&ca.last_time()).then_with(|| name(ca).cmp(&name(cb)))
        });
        ids.into_iter().cloned().collect()
    }

    pub fn current(&self) -> Option<&ChatState> {
        self.chats.get(self.selected.as_ref()?)
    }

    fn current_joined(&self) -> Option<ChatId> {
        self.current().filter(|c| c.joined()).and(self.selected.clone())
    }

    fn select(&mut self, id: ChatId) {
        self.selected = Some(id.clone());
        self.cursor = None;
        self.scroll = 0;
        self.mark_seen();
    }

    fn mark_seen(&mut self) {
        if let Some(c) = self.selected.as_ref().and_then(|id| self.chats.get_mut(id)) {
            c.seen = c.lines.last().map_or(0, |l| l.line.id);
        }
    }

    /// Take an update from the backend.
    pub fn apply(&mut self, u: Update) {
        match u {
            Update::Files(a) => self.att = Some(a),
            Update::Locked(why) => {
                self.link = Link::Unreachable;
                self.notice(why.clone(), true);
                self.locked = Some(why);
            }
            Update::Link(l) => {
                if l == Link::Online && self.notice.as_ref().is_some_and(|n| n.text.starts_with("Can't reach kpclientd")) {
                    self.notice = None;
                }
                self.link = l;
            }
            Update::Chat { view, from, lines, dropped, paths: _, files } => {
                let id = view.id.clone();
                self.info.extend(files);
                let c = self.chats.entry(id.clone()).or_default();
                let now_joined = !c.joined() && view.joined && c.view.is_some();
                c.view = Some(view);
                // The voucher was taken: the group opens, ready to write in.
                if now_joined && self.selected.as_ref() == Some(&id) && self.focus == Focus::Messages {
                    self.focus = Focus::Editor;
                    self.notice("You are in: the group is open.", false);
                }
                let c = self.chats.entry(id.clone()).or_default();
                if from != usize::MAX {
                    c.lines.retain(|l| l.line.id < from && !dropped.contains(&l.line.id));
                    c.lines.extend(lines);
                } else {
                    c.lines.retain(|l| !dropped.contains(&l.line.id));
                }
                let me = c.view.as_ref().map(|v| v.me.clone()).unwrap_or_default();
                c.polls = Polls::from_lines(&c.lines, &me);
                // Ask for the polls voted in that we lack, and answer those who ask for ours.
                if c.joined() {
                    for t in c.sync.due(&c.polls, &c.lines) {
                        self.send(Cmd::Tally(id.clone(), t));
                    }
                }
                if self.selected.is_none() {
                    self.selected = Some(id.clone());
                }
                if self.selected.as_ref() == Some(&id) {
                    self.mark_seen();
                }
                if self.cursor.is_some_and(|cur| self.current().is_some_and(|c| !c.lines.iter().any(|l| l.line.id == cur))) {
                    self.cursor = None;
                }
            }
            Update::Removed(id) => {
                self.chats.remove(&id);
                if self.selected.as_ref() == Some(&id) {
                    self.selected = self.order().into_iter().next();
                    self.cursor = None;
                    if self.focus == Focus::Editor {
                        self.focus = Focus::Groups;
                    }
                }
            }
            Update::Made(id, ticket) => {
                if ticket == self.ticket {
                    self.select(id.clone());
                    self.focus = if self.chats.get(&id).is_some_and(|c| c.joined()) { Focus::Editor } else { Focus::Messages };
                }
            }
            Update::Unremoved(..) => {}
            Update::Failed(e) => self.notice(e, true),
            Update::Stopped(e) => {
                self.link = Link::Unreachable;
                self.notice(format!("The client stopped: {e}. Opening it again."), true);
            }
        }
    }

    /// Take the result of work done off the UI thread.
    pub fn event(&mut self, e: Event) {
        match e {
            Event::Backend(u) => self.apply(u),
            Event::Picture(file, r) => {
                self.pictures.insert(file, r.map_or_else(Picture::Failed, Picture::Ready));
            }
            Event::Picked(chat, r) => match r {
                Ok(p) => {
                    let n = p.bytes.len();
                    self.notice(format!("Sending {} ({}).", crate::text::identifier(&p.name, 60), crate::text::file_size(n)), false);
                    self.send(Cmd::SendFile(chat, p.name, p.bytes));
                }
                Err(e) => self.notice(e, true),
            },
            Event::Clip(chat, r) => match r {
                Ok(Some(clip)) => {
                    let secs = clip.audio.duration_seconds();
                    self.notice(format!("Sending a {secs:.1} s voice clip."), false);
                    self.send(Cmd::SendFile(chat, clip.name, Zeroizing::new(clip.audio.bytes().to_vec())));
                }
                Ok(None) => self.notice("Too short to send: hold the talk key a little longer.", false),
                Err(e) => self.notice(format!("Couldn't record: {e}"), true),
            },
            Event::Heard(r) => {
                self.listening = None;
                match r {
                    Ok(Some(v)) => {
                        let check = crate::sound::check(&v);
                        if let Some(Overlay::Prompt(p)) = &mut self.overlay
                            && matches!(p.kind, PromptKind::Invite(_))
                        {
                            p.input = prompt_input(&voucher_code(&v));
                            p.hint = format!("Heard a voucher, check {check}. If their screen shows the same, press Enter to add them.");
                        }
                    }
                    Ok(None) => {}
                    Err(e) => self.prompt_hint(format!("Couldn't hear a voucher: {e}")),
                }
            }
            Event::Played(r) => {
                if self.playing.as_ref().is_some_and(|p| p.stop.is_some()) {
                    self.playing = None;
                }
                if let Err(e) = r {
                    self.notice(format!("Couldn't play it: {e}"), true);
                }
            }
            Event::Notice(t, error) => self.notice(t, error),
        }
    }

    fn prompt_hint(&mut self, hint: String) {
        match &mut self.overlay {
            Some(Overlay::Prompt(p)) => p.hint = hint,
            _ => self.notice(hint, true),
        }
    }

    /// Every half second or so: the end of a clip playing, a recording too long.
    pub fn tick(&mut self) {
        if let Some(p) = &self.playing
            && p.stop.is_none()
            && self.voice.progress().is_none()
        {
            self.playing = None;
        }
        if self.talk.recording.as_ref().is_some_and(|(_, since)| since.elapsed() >= crate::voice::MAX_CLIP) {
            self.talk_stop();
        }
        if self.notice.as_ref().is_some_and(|n| !n.error && n.at.elapsed() > Duration::from_secs(8)) {
            self.notice = None;
        }
    }

    pub fn paste(&mut self, s: &str) {
        match &mut self.overlay {
            Some(Overlay::Prompt(p)) => {
                p.input.insert_str(s.replace(['\n', '\r'], " "));
            }
            Some(_) => {}
            None if self.focus == Focus::Editor => {
                self.editor.insert_str(s.replace("\r\n", "\n").replace('\r', "\n"));
            }
            None => {}
        }
    }

    pub fn key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        // Push to talk sees presses, repeats and releases; everything else only presses and repeats.
        if ctrl && matches!(k.code, KeyCode::Char('t') | KeyCode::Char('T')) {
            self.talk_key(k.kind);
            return;
        }
        if k.kind == KeyEventKind::Release {
            return;
        }
        if ctrl && matches!(k.code, KeyCode::Char('c') | KeyCode::Char('q')) {
            self.quit = true;
            return;
        }
        if k.code == KeyCode::F(1) {
            self.overlay = match self.overlay {
                Some(Overlay::Help) => None,
                _ => Some(Overlay::Help),
            };
            return;
        }
        if k.code == KeyCode::Esc && self.talk.recording.is_some() {
            self.talk.recording = None;
            self.voice.cancel();
            self.notice("Recording dropped.", false);
            return;
        }
        if self.overlay.is_some() {
            self.overlay_key(k);
            return;
        }
        if ctrl {
            match k.code {
                KeyCode::Char('n') => return self.open_prompt(PromptKind::Create),
                KeyCode::Char('o') => return self.open_prompt(PromptKind::Join),
                KeyCode::Char('a') => {
                    return match self.current_joined() {
                        Some(id) => self.open_prompt(PromptKind::Invite(id)),
                        None => self.notice("Open a group you have joined to add a member to it.", true),
                    };
                }
                KeyCode::Char('f') => {
                    return match self.current_joined() {
                        Some(id) => self.open_prompt(PromptKind::Attach(id)),
                        None => self.notice("Open a group you have joined to send a file to it.", true),
                    };
                }
                KeyCode::Char('p') => {
                    return match self.current_joined() {
                        Some(id) => self.open_prompt(PromptKind::Poll(id, Mode::Approval)),
                        None => self.notice("Open a group you have joined to make a poll in it.", true),
                    };
                }
                _ => {}
            }
        }
        match k.code {
            KeyCode::Tab => return self.cycle(true),
            KeyCode::BackTab => return self.cycle(false),
            KeyCode::PageUp => {
                self.cursor = None;
                self.scroll = self.scroll.saturating_add(10);
                return;
            }
            KeyCode::PageDown => {
                self.cursor = None;
                self.scroll = self.scroll.saturating_sub(10);
                return;
            }
            _ => {}
        }
        match self.focus {
            Focus::Groups => self.groups_key(k),
            Focus::Messages => self.messages_key(k),
            Focus::Editor => self.editor_key(k),
        }
    }

    fn cycle(&mut self, forward: bool) {
        let joined = self.current().is_some_and(|c| c.joined());
        let all: &[Focus] = if joined { &[Focus::Groups, Focus::Messages, Focus::Editor] } else { &[Focus::Groups, Focus::Messages] };
        let at = all.iter().position(|f| *f == self.focus).unwrap_or(0);
        let n = all.len();
        self.focus = all[if forward { (at + 1) % n } else { (at + n - 1) % n }];
        if self.focus != Focus::Messages {
            self.cursor = None;
        }
    }

    fn groups_key(&mut self, k: KeyEvent) {
        let order = self.order();
        let at = self.selected.as_ref().and_then(|s| order.iter().position(|o| o == s));
        let pick = |i: usize| order.get(i).cloned();
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => {
                if let Some(id) = at.and_then(|a| a.checked_sub(1)).and_then(pick).or_else(|| pick(0)) {
                    self.select(id);
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if let Some(id) = at.map_or(Some(0), |a| Some(a + 1)).and_then(pick) {
                    self.select(id);
                }
            }
            KeyCode::Home => {
                if let Some(id) = pick(0) {
                    self.select(id);
                }
            }
            KeyCode::End => {
                if let Some(id) = order.last().cloned() {
                    self.select(id);
                }
            }
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => {
                if let Some(c) = self.current() {
                    self.focus = if c.joined() { Focus::Editor } else { Focus::Messages };
                }
            }
            KeyCode::Char('r') => {
                if let Some(id) = self.selected.clone() {
                    let name = self.current().and_then(|c| c.view.as_ref()).map(|v| v.name.clone()).unwrap_or_default();
                    self.open_prompt(PromptKind::Rename(id));
                    if let Some(Overlay::Prompt(p)) = &mut self.overlay {
                        p.input = prompt_input(&name);
                    }
                }
            }
            KeyCode::Delete | KeyCode::Char('L') => {
                if let Some(id) = self.selected.clone() {
                    self.overlay = Some(Overlay::ConfirmLeave(id));
                }
            }
            KeyCode::Char('?') => self.overlay = Some(Overlay::Help),
            KeyCode::Char('q') => self.quit = true,
            _ => {}
        }
    }

    fn messages_key(&mut self, k: KeyEvent) {
        let Some(c) = self.current() else {
            if k.code == KeyCode::Esc {
                self.focus = Focus::Groups;
            }
            return;
        };
        if !c.joined() {
            return self.joining_key(k);
        }
        let ids: Vec<usize> = c.shown().map(|l| l.line.id).collect();
        let at = self.cursor.and_then(|cur| ids.iter().position(|&i| i == cur));
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.cursor = match at {
                    None => ids.last().copied(),
                    Some(a) => ids.get(a.saturating_sub(1)).copied(),
                };
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.cursor = match at {
                    Some(a) if a + 1 < ids.len() => Some(ids[a + 1]),
                    _ => None,
                };
            }
            KeyCode::Home => self.cursor = ids.first().copied(),
            KeyCode::End => self.cursor = None,
            KeyCode::Esc => {
                self.cursor = None;
                self.focus = Focus::Editor;
            }
            KeyCode::Enter | KeyCode::Char(' ') | KeyCode::Char('o') => match self.picked_poll() {
                Some((chat, line)) => self.overlay = Some(Overlay::Poll { chat, line, option: 0 }),
                None => self.act(),
            },
            KeyCode::Char(d @ '1'..='9') if self.picked_poll().is_some() => {
                if let Some((chat, line)) = self.picked_poll() {
                    self.vote(&chat, line, d as usize - '1' as usize, Vote::Cycle);
                }
            }
            KeyCode::Char('c') if self.picked_poll().is_some() => {
                if let Some((chat, line)) = self.picked_poll() {
                    self.close_poll(&chat, line);
                }
            }
            KeyCode::Char('s') => self.save(),
            KeyCode::Char('x') => self.cancel_adding(),
            KeyCode::Char('?') => self.overlay = Some(Overlay::Help),
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Left | KeyCode::Char('h') => self.focus = Focus::Groups,
            _ => {}
        }
    }

    /// Keys on a group we are still joining: its voucher to hand over.
    fn joining_key(&mut self, k: KeyEvent) {
        let Some(id) = self.selected.clone() else { return };
        let code = self.current().and_then(|c| c.view.as_ref()).map(|v| v.code.clone()).unwrap_or_default();
        match k.code {
            KeyCode::Char('p') => match parse_voucher_code(&code) {
                Some(v) => {
                    let v: [u8; crate::sound::PAYLOAD] = match v.try_into() {
                        Ok(v) => v,
                        Err(_) => return self.notice("This voucher is not one sound can carry.", true),
                    };
                    self.notice(format!("Playing the voucher, check {}…", crate::sound::check(&v)), false);
                    let tx = self.events.clone();
                    std::thread::spawn(move || {
                        let r = crate::sound::send(&v);
                        let _ = tx.send(match r {
                            Ok(()) => Event::Notice(format!("Played the voucher, check {}.", crate::sound::check(&v)), false),
                            Err(e) => Event::Notice(format!("Couldn't play the voucher: {e}"), true),
                        });
                    });
                }
                None => self.notice("The voucher is still being made.", false),
            },
            KeyCode::Char('y') if !code.is_empty() => {
                self.clipboard = Some(code);
                self.notice("Copied the voucher to the terminal's clipboard.", false);
            }
            KeyCode::Char('x') => {
                self.send(Cmd::Cancel(id));
            }
            KeyCode::Esc | KeyCode::Left | KeyCode::Char('h') => self.focus = Focus::Groups,
            KeyCode::Char('?') => self.overlay = Some(Overlay::Help),
            KeyCode::Char('q') => self.quit = true,
            _ => {}
        }
    }

    fn cancel_adding(&mut self) {
        if let Some(id) = self.selected.clone()
            && self.current().and_then(|c| c.view.as_ref()).is_some_and(|v| v.adding)
        {
            self.send(Cmd::Cancel(id));
            self.notice("Stopped adding the member.", false);
        }
    }

    fn editor_key(&mut self, k: KeyEvent) {
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        match k.code {
            KeyCode::Esc => self.focus = Focus::Messages,
            KeyCode::Enter if alt || shift => self.editor.insert_newline(),
            KeyCode::Enter => self.send_text(),
            _ => {
                self.editor.input(k);
            }
        }
    }

    fn send_text(&mut self) {
        let Some(id) = self.current_joined() else { return };
        let text = self.editor.lines().join("\n");
        if text.trim().is_empty() {
            return;
        }
        self.send(Cmd::Send(id, text));
        self.editor = new_editor();
        self.cursor = None;
        self.scroll = 0;
    }

    /// The picked line, if a poll is shown at it: its group and line id.
    fn picked_poll(&self) -> Option<(ChatId, usize)> {
        let cur = self.cursor?;
        self.current()?.polls.at(cur)?;
        Some((self.selected.clone()?, cur))
    }

    /// Change our vote for option `option` of the poll at line `line` of group `chat`.
    pub fn vote(&mut self, chat: &ChatId, line: usize, option: usize, how: Vote) {
        let r = {
            let Some(polls) = self.chats.get(chat).map(|c| &c.polls) else { return };
            let Some(view) = polls.at(line).and_then(|p| p.view()) else { return };
            if option >= view.options.len() {
                return;
            }
            if view.closed {
                Err(("That poll is closed.", false))
            } else {
                match how {
                    Vote::Cycle => polls.cycle(line, option),
                    Vote::Set(a) => polls.vote(line, option, a),
                }
                .ok_or(("This poll has no such choice.", true))
            }
        };
        match r {
            Ok(t) => self.send(Cmd::Tally(chat.clone(), t)),
            Err((why, error)) => self.notice(why, error),
        }
    }

    /// Close the poll at line `line` of group `chat`, if it is ours and open.
    pub fn close_poll(&mut self, chat: &ChatId, line: usize) {
        let r = {
            let Some(polls) = self.chats.get(chat).map(|c| &c.polls) else { return };
            match polls.close(line) {
                Some(t) => Ok(t),
                None if polls.at(line).and_then(|p| p.view()).is_some_and(|v| v.closed) => Err(("That poll is closed already.", false)),
                None => Err(("Only the member who made a poll closes it.", true)),
            }
        };
        match r {
            Ok(t) => {
                self.send(Cmd::Tally(chat.clone(), t));
                self.notice("Closing the poll.", false);
            }
            Err((why, error)) => self.notice(why, error),
        }
    }

    /// The picked line, if it carries a file: its line id, attachment and what it holds.
    fn picked_attachment(&self) -> Option<(ChatId, usize, pigeonhole_protocols::protocols::katzenqt1::engine::Attachment)> {
        let id = self.selected.clone()?;
        let cur = self.cursor?;
        let l = self.current()?.lines.iter().find(|l| l.line.id == cur)?;
        Some((id, cur, l.line.attachment.clone()?))
    }

    /// Enter on a message: a sound plays or stops, a picture opens large, a file is saved.
    fn act(&mut self) {
        let Some((chat, line, a)) = self.picked_attachment() else { return };
        let Some(info) = self.info.get(&a.file).cloned() else {
            return self.notice("That file has not arrived yet.", false);
        };
        if files::is_picture(&info.kind) {
            self.overlay = Some(Overlay::Picture(a.file));
        } else if files::is_sound(&info.kind) {
            self.toggle_play(chat, line, &a.file, &info);
        } else {
            self.save();
        }
    }

    fn toggle_play(&mut self, chat: ChatId, line: usize, file: &str, info: &FileInfo) {
        let again = self.playing.as_ref().is_some_and(|p| p.chat == chat && p.line == line);
        self.stop_playing();
        if again {
            return;
        }
        let Some(att) = &self.att else { return };
        let bytes = match att.read(file) {
            Ok(b) => b,
            Err(e) => return self.notice(format!("Couldn't read it: {e}"), true),
        };
        let length = info.duration.unwrap_or_default();
        if info.kind == "WAV audio" {
            let stop = Arc::new(AtomicBool::new(false));
            let (tx, s) = (self.events.clone(), stop.clone());
            std::thread::spawn(move || {
                let r = crate::sound::play_wav(&bytes, &s);
                let _ = tx.send(Event::Played(r));
            });
            self.playing = Some(Playing { chat, line, started: Instant::now(), length, stop: Some(stop) });
        } else {
            match self.voice.play(&chat, line, bytes) {
                Ok(()) => self.playing = Some(Playing { chat, line, started: Instant::now(), length, stop: None }),
                Err(e) => self.notice(format!("Couldn't play it: {e}"), true),
            }
        }
    }

    pub fn stop_playing(&mut self) {
        if let Some(p) = self.playing.take() {
            match p.stop {
                Some(s) => s.store(true, Ordering::Relaxed),
                None => self.voice.stop_playing(),
            }
        }
    }

    /// Save the picked line's file into the files directory's `received/`.
    fn save(&mut self) {
        let Some((_, _, a)) = self.picked_attachment() else { return };
        if !self.info.contains_key(&a.file) {
            return self.notice("That file has not arrived yet.", false);
        }
        let Some(att) = self.att.clone() else { return };
        let (dir, tx) = (self.files_dir.clone(), self.events.clone());
        std::thread::spawn(move || {
            let r = att.read(&a.file).map_err(|e| e.to_string()).and_then(|b| files::save(&dir, &a.name, &b));
            let _ = tx.send(match r {
                Ok(p) => Event::Notice(format!("Saved to {}", p.display()), false),
                Err(e) => Event::Notice(format!("Couldn't save it: {e}"), true),
            });
        });
    }

    fn talk_key(&mut self, kind: KeyEventKind) {
        match self.talk.on(kind, Instant::now()) {
            TalkAction::Start => self.talk_start(),
            TalkAction::Stop => self.talk_stop(),
            TalkAction::Nothing => {}
        }
    }

    fn talk_start(&mut self) {
        let Some(id) = self.current_joined() else {
            return self.notice("Open a group you have joined to talk in it.", true);
        };
        self.stop_playing();
        match self.voice.start() {
            Ok(()) => self.talk.recording = Some((id, Instant::now())),
            Err(e) => self.notice(format!("Couldn't open the microphone: {e}"), true),
        }
    }

    fn talk_stop(&mut self) {
        let Some((id, _)) = self.talk.recording.take() else { return };
        let tx = self.events.clone();
        self.voice.stop(move |r| {
            let _ = tx.send(Event::Clip(id, r));
        });
    }

    fn open_prompt(&mut self, kind: PromptKind) {
        let hint = match &kind {
            PromptKind::Create => "A name for the new group. Enter creates it.".to_string(),
            PromptKind::Join => {
                "A name for the group you join. Enter makes a voucher: a member of the group adds you with it.".to_string()
            }
            PromptKind::Invite(_) => {
                "Their voucher: paste or type it, Ctrl+L to hear it by sound, or the path of a picture of its QR code. Enter adds them."
                    .to_string()
            }
            PromptKind::Attach(_) => "The file to send (Tab completes). Pictures are scaled down, without their metadata.".to_string(),
            PromptKind::Rename(_) => "The group's new name, for you alone. Enter renames it.".to_string(),
            PromptKind::Poll(..) => POLL_HINT.to_string(),
        };
        let start = if let PromptKind::Attach(_) = kind { "~/" } else { "" };
        self.overlay = Some(Overlay::Prompt(Box::new(Prompt { kind, input: prompt_input(start), hint })));
    }

    fn overlay_key(&mut self, k: KeyEvent) {
        let Some(o) = self.overlay.take() else { return };
        self.overlay = match o {
            Overlay::Help | Overlay::Picture(_) => match k.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') | KeyCode::Char('?') | KeyCode::Char(' ') => None,
                _ => Some(o),
            },
            Overlay::ConfirmLeave(id) => {
                if matches!(k.code, KeyCode::Char('y') | KeyCode::Char('Y')) {
                    self.send(Cmd::Leave(id));
                }
                None
            }
            Overlay::Prompt(p) => self.prompt_key(p, k),
            Overlay::Poll { chat, line, option } => self.poll_key(chat, line, option, k),
        };
    }

    /// Keys on a poll open to vote in.
    fn poll_key(&mut self, chat: ChatId, line: usize, mut option: usize, k: KeyEvent) -> Option<Overlay> {
        let n = self.chats.get(&chat).and_then(|c| c.polls.at(line)).and_then(|p| p.view()).map(|v| v.options.len())?;
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') => return None,
            KeyCode::Up | KeyCode::Char('k') => option = option.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => option = (option + 1).min(n.saturating_sub(1)),
            KeyCode::Char(' ') | KeyCode::Enter => self.vote(&chat, line, option, Vote::Cycle),
            KeyCode::Char('y') => self.vote(&chat, line, option, Vote::Set(Some("yes"))),
            KeyCode::Char('n') => self.vote(&chat, line, option, Vote::Set(Some("no"))),
            KeyCode::Char('m') => self.vote(&chat, line, option, Vote::Set(Some("maybe"))),
            KeyCode::Char('u') | KeyCode::Backspace | KeyCode::Delete => self.vote(&chat, line, option, Vote::Set(None)),
            KeyCode::Char('c') => self.close_poll(&chat, line),
            KeyCode::Char(d @ '1'..='9') => {
                let i = d as usize - '1' as usize;
                if i < n {
                    option = i;
                    self.vote(&chat, line, option, Vote::Cycle);
                }
            }
            _ => {}
        }
        Some(Overlay::Poll { chat, line, option })
    }

    fn prompt_key(&mut self, mut p: Box<Prompt>, k: KeyEvent) -> Option<Overlay> {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Esc => {
                if let Some(stop) = self.listening.take() {
                    stop.store(true, Ordering::Relaxed);
                }
                return None;
            }
            KeyCode::Enter => return self.submit(p),
            KeyCode::Tab | KeyCode::BackTab if matches!(p.kind, PromptKind::Poll(..)) => {
                if let PromptKind::Poll(_, mode) = &mut p.kind {
                    *mode = if *mode == Mode::Approval { Mode::Availability } else { Mode::Approval };
                }
            }
            KeyCode::Tab if matches!(p.kind, PromptKind::Attach(_)) => {
                let typed = p.input.lines().join("");
                let (done, names) = files::complete(&typed);
                p.input = prompt_input(&done);
                if names.len() > 1 {
                    p.hint = names.iter().take(12).cloned().collect::<Vec<_>>().join("  ");
                }
            }
            KeyCode::Char('l') if ctrl && matches!(p.kind, PromptKind::Invite(_)) => {
                if self.listening.is_none() {
                    let stop = Arc::new(AtomicBool::new(false));
                    self.listening = Some(stop.clone());
                    let tx = self.events.clone();
                    std::thread::spawn(move || {
                        let _ = tx.send(Event::Heard(crate::sound::listen(&stop)));
                    });
                    p.hint = format!("Listening for {} s: have them play their voucher by sound…", crate::sound::LISTEN.as_secs());
                }
            }
            _ => {
                p.input.input(k);
            }
        }
        Some(Overlay::Prompt(p))
    }

    fn submit(&mut self, mut p: Box<Prompt>) -> Option<Overlay> {
        let text = p.input.lines().join("");
        let text = text.trim();
        match &p.kind {
            PromptKind::Create | PromptKind::Join => {
                if text.is_empty() {
                    return Some(Overlay::Prompt(p));
                }
                self.ticket += 1;
                let name = crate::text::identifier(text, crate::text::NAME_MAX);
                self.send(if p.kind == PromptKind::Create { Cmd::Create(name, self.ticket) } else { Cmd::Join(name, self.ticket) });
                None
            }
            PromptKind::Rename(id) => {
                if !text.is_empty() {
                    self.send(Cmd::Rename(id.clone(), crate::text::identifier(text, crate::text::NAME_MAX)));
                }
                None
            }
            PromptKind::Poll(id, mode) => {
                let me = self.chats.get(id).and_then(|c| c.view.as_ref()).map(|v| v.me.clone()).unwrap_or_default();
                match crate::polls::parse(text) {
                    Ok((topic, options)) => {
                        self.send(Cmd::Tally(id.clone(), crate::polls::create(&topic, *mode, &options, &me)));
                        None
                    }
                    Err(e) => {
                        p.hint = format!("{e} {POLL_HINT}");
                        Some(Overlay::Prompt(p))
                    }
                }
            }
            PromptKind::Attach(id) => {
                if text.is_empty() {
                    return Some(Overlay::Prompt(p));
                }
                let (id, path, tx) = (id.clone(), text.to_string(), self.events.clone());
                std::thread::spawn(move || {
                    let r = files::pick(&path).map(|f| crate::shrink::shrink(&f).unwrap_or(f));
                    let _ = tx.send(Event::Picked(id, r));
                });
                None
            }
            PromptKind::Invite(id) => {
                let code: String = text.split_whitespace().collect();
                if let Some(v) = parse_voucher_code(&code) {
                    if let Some(stop) = self.listening.take() {
                        stop.store(true, Ordering::Relaxed);
                    }
                    let check = <[u8; 32]>::try_from(v.as_slice()).map(|v| crate::sound::check(&v)).ok();
                    self.notice(
                        match check {
                            Some(c) => format!("Adding the member with voucher check {c}…"),
                            None => "Adding the member…".into(),
                        },
                        false,
                    );
                    self.send(Cmd::Invite(id.clone(), code));
                    return None;
                }
                // Not a voucher: perhaps the path of a picture of its QR code.
                let path = files::expand(text);
                if crate::held::is_file(&path) {
                    match crate::held::read(&path).ok().and_then(|b| crate::qr::decode_picture(&b)) {
                        Some(found) if parse_voucher_code(found.trim()).is_some() => {
                            let check = parse_voucher_code(found.trim())
                                .and_then(|v| <[u8; 32]>::try_from(v.as_slice()).ok())
                                .map(|v| crate::sound::check(&v))
                                .unwrap_or_default();
                            p.input = prompt_input(found.trim());
                            p.hint = format!("Read a voucher from the picture, check {check}. Enter adds them.");
                        }
                        Some(_) => p.hint = "The picture's QR code is not a voucher.".into(),
                        None => p.hint = "No QR code found in that picture.".into(),
                    }
                } else {
                    p.hint = "That isn't a voucher code. Ask the newcomer to copy it again.".into();
                }
                Some(Overlay::Prompt(p))
            }
        }
    }

    /// The pictures the messages show and not yet asked for: decode them, off this thread.
    pub fn want_picture(&mut self, file: &str) {
        if self.pictures.contains_key(file) {
            return;
        }
        let Some(att) = self.att.clone() else { return };
        self.pictures.insert(file.to_string(), Picture::Loading);
        let (file, tx) = (file.to_string(), self.events.clone());
        std::thread::spawn(move || {
            let r = att.read(&file).map_err(|e| e.to_string()).and_then(|b| crate::shrink::for_display(&b));
            let _ = tx.send(Event::Picture(file, r));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn talk(releases: bool) -> Talk {
        Talk { releases, recording: None, last: None }
    }

    fn recording(t: &mut Talk, a: TalkAction) {
        match a {
            TalkAction::Start => t.recording = Some(("g".into(), Instant::now())),
            TalkAction::Stop => t.recording = None,
            TalkAction::Nothing => {}
        }
    }

    #[test]
    fn held_with_releases_records_until_let_go() {
        let (mut t, t0) = (talk(true), Instant::now());
        let a = t.on(KeyEventKind::Press, t0);
        assert_eq!(a, TalkAction::Start);
        recording(&mut t, a);
        for i in 1..20 {
            assert_eq!(t.on(KeyEventKind::Repeat, t0 + Duration::from_millis(30 * i)), TalkAction::Nothing);
        }
        assert_eq!(t.on(KeyEventKind::Release, t0 + Duration::from_secs(2)), TalkAction::Stop);
    }

    #[test]
    fn without_releases_a_press_starts_and_the_next_sends() {
        let (mut t, t0) = (talk(false), Instant::now());
        let a = t.on(KeyEventKind::Press, t0);
        assert_eq!(a, TalkAction::Start);
        recording(&mut t, a);
        // Held down: a legacy terminal repeats the press, which is still the first press.
        for i in 1..20 {
            assert_eq!(t.on(KeyEventKind::Press, t0 + Duration::from_millis(500 + 30 * i)), TalkAction::Nothing);
        }
        let later = t0 + Duration::from_secs(3);
        assert_eq!(t.on(KeyEventKind::Press, later), TalkAction::Stop);
    }

    #[test]
    fn a_release_seen_turns_holding_on() {
        let (mut t, t0) = (talk(false), Instant::now());
        let a = t.on(KeyEventKind::Press, t0);
        recording(&mut t, a);
        assert_eq!(t.on(KeyEventKind::Release, t0 + Duration::from_millis(900)), TalkAction::Stop);
        assert!(t.releases);
    }
}
