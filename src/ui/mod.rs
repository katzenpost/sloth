//! The terminal: ratatui over crossterm, with the kitty keyboard protocol where the terminal has
//! it (for key releases, so that the talk key can be held), and pictures through ratatui-image.

pub mod app;
#[cfg(test)]
mod demo;
pub mod draw;

use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use crossterm::event::{
    DisableBracketedPaste, EnableBracketedPaste, Event as TermEvent, EventStream, KeyboardEnhancementFlags,
    PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode};
use crossterm::{execute, terminal};
use futures_util::StreamExt;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui_image::picker::Picker;
use tokio::sync::mpsc;

use crate::backend::{self, Keys, Source};
use app::{App, Event};
use draw::Screen;

/// What sloth starts with.
pub struct Setup {
    pub source: Source,
    pub state_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub files_dir: PathBuf,
    pub name: String,
    pub keys: Keys,
    pub wire_version: u64,
    pub theme: crate::theme::Theme,
    /// What sloth may do once it has set itself up: see [`crate::sandbox`].
    pub sandbox: crate::sandbox::Policy,
}

/// Standard output and error as they were while the screen is ours: libraries print (rustic_audio
/// its DSP figures, cpal its errors), and what they print must not land on the screen. While sloth
/// runs, standard output goes to /dev/null and standard error to a log, and the screen is drawn
/// on a copy of the terminal's descriptor.
static SAVED: std::sync::Mutex<Option<(i32, i32)>> = std::sync::Mutex::new(None);

/// Keep printing off the screen; returns the terminal to draw on.
fn quiet(log: &std::path::Path) -> std::io::Result<std::fs::File> {
    use std::os::fd::{FromRawFd, IntoRawFd};
    if let Some(parent) = log.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let null = std::fs::OpenOptions::new().write(true).open("/dev/null")?.into_raw_fd();
    let logf = std::fs::OpenOptions::new().create(true).append(true).open(log)?.into_raw_fd();
    // SAFETY: descriptor calls on descriptors this process owns.
    unsafe {
        let (out, err, draw) = (libc::dup(1), libc::dup(2), libc::dup(1));
        if out < 0 || err < 0 || draw < 0 {
            return Err(std::io::Error::last_os_error());
        }
        libc::dup2(null, 1);
        libc::dup2(logf, 2);
        libc::close(null);
        libc::close(logf);
        *SAVED.lock().unwrap_or_else(|e| e.into_inner()) = Some((out, err));
        Ok(std::fs::File::from_raw_fd(draw))
    }
}

/// Put standard output and error back.
fn loud() {
    let saved = SAVED.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some((out, err)) = saved {
        // SAFETY: the descriptors `quiet` saved.
        unsafe {
            libc::dup2(out, 1);
            libc::dup2(err, 2);
            libc::close(out);
            libc::close(err);
        }
    }
}

/// Put the terminal back as it was.
fn restore(kitty_keys: bool) {
    loud();
    let mut out = std::io::stdout();
    if kitty_keys {
        let _ = execute!(out, PopKeyboardEnhancementFlags);
    }
    let _ = execute!(out, DisableBracketedPaste, LeaveAlternateScreen);
    let _ = disable_raw_mode();
}

/// `text` for the terminal's clipboard, as OSC 52 sets it.
pub fn osc52(text: &str) -> String {
    use base64::Engine;
    format!("\x1b]52;c;{}\x07", base64::engine::general_purpose::STANDARD.encode(text))
}

/// Run until the user quits.
pub fn run(setup: Setup) -> Result<(), String> {
    let policy = setup.sandbox.clone();
    let (tx, mut rx) = mpsc::unbounded_channel::<Event>();
    let tell = tx.clone();
    let cmd = backend::spawn(
        backend::Params {
            source: setup.source,
            state_dir: setup.state_dir,
            name: setup.name.clone(),
            keys: setup.keys,
            wire_version: setup.wire_version,
        },
        move |u| {
            let _ = tell.send(Event::Backend(u));
        },
    );
    let log = setup.cache_dir.join("sloth.log");
    let mut app = App::new(cmd, tx, setup.files_dir, setup.cache_dir, setup.name);
    app.theme = setup.theme;

    enable_raw_mode().map_err(|e| e.to_string())?;
    let mut out = std::io::stdout();
    execute!(out, EnterAlternateScreen, EnableBracketedPaste).map_err(|e| e.to_string())?;
    let kitty_keys = terminal::supports_keyboard_enhancement().unwrap_or(false);
    if kitty_keys {
        let flags = KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES | KeyboardEnhancementFlags::REPORT_EVENT_TYPES;
        let _ = execute!(out, PushKeyboardEnhancementFlags(flags));
    }
    app.talk.releases = kitty_keys;
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        restore(kitty_keys);
        hook(p);
    }));
    // Asked once the terminal is raw: kitty graphics in ghostty, kitty and the like, else half blocks.
    let picker = Picker::from_query_stdio().unwrap_or_else(|_| Picker::halfblocks());
    let mut screen = Screen::new(picker);
    let tty = match quiet(&log) {
        Ok(t) => t,
        Err(e) => {
            restore(kitty_keys);
            return Err(format!("couldn't keep printing off the screen: {e}"));
        }
    };
    // crossterm's reader of keys, which opens the terminal as it starts; and on FreeBSD the voice
    // engine, which makes its cache directory by path.
    let _ = crossterm::event::poll(Duration::ZERO);
    #[cfg(target_os = "freebsd")]
    let _ = app.voice.prepare();
    let mut policy = policy;
    {
        use std::os::fd::AsRawFd;
        policy.terminal.extend([0, tty.as_raw_fd()]);
        if let Some((out, err)) = *SAVED.lock().unwrap_or_else(|e| e.into_inner()) {
            policy.terminal.extend([out, err]);
        }
        policy.output.extend([1, 2]);
    }
    // Everything that needs broad access is open: the terminal, the log, the picture protocol
    // asked for, the state's key. From here on sloth runs in its sandbox.
    if let Err(e) = crate::sandbox::enter(&policy) {
        restore(kitty_keys);
        return Err(format!("couldn't enter the sandbox: {e}"));
    }

    let r = run_loop(&mut app, &mut screen, &mut rx, tty);
    restore(kitty_keys);
    app.stop_playing();
    drop(app);
    // Give the client a moment to close its state cleanly.
    std::thread::sleep(Duration::from_millis(300));
    r
}

fn run_loop(app: &mut App, screen: &mut Screen, rx: &mut mpsc::UnboundedReceiver<Event>, tty: std::fs::File) -> Result<(), String> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    let mut term = Terminal::new(Tty::new(tty)).map_err(|e| e.to_string())?;
    rt.block_on(async {
        let mut keys = EventStream::new();
        // Errors from the keys in a row. In capability mode crossterm cannot learn the new size
        // when the terminal is resized, and says so as an error; the screen asks its own way.
        let mut errors = 0;
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        loop {
            term.draw(|f| draw::draw(f, app, screen)).map_err(|e| e.to_string())?;
            if let Some(text) = app.clipboard.take() {
                let out = term.backend_mut();
                let _ = out.write_all(osc52(&text).as_bytes());
                let _ = out.flush();
            }
            if app.quit {
                return Ok(());
            }
            tokio::select! {
                e = keys.next() => match e {
                    Some(Ok(e)) => {
                        errors = 0;
                        match e {
                            TermEvent::Key(k) => app.key(k),
                            TermEvent::Paste(s) => app.paste(&s),
                            _ => {}
                        }
                    }
                    Some(Err(e)) => {
                        errors += 1;
                        if !crate::held::confined() || errors > 20 {
                            return Err(e.to_string());
                        }
                    }
                    None => return Ok(()),
                },
                Some(e) = rx.recv() => {
                    app.event(e);
                    while let Ok(e) = rx.try_recv() {
                        app.event(e);
                    }
                }
                _ = tick.tick() => app.tick(),
            }
        }
    })
}

/// ratatui's crossterm backend, drawing on `tty`, but asking the terminal's size of `tty` itself:
/// crossterm opens /dev/tty to ask, which Capsicum's capability mode refuses, and falls back to
/// standard output, which is /dev/null while the screen is up.
struct Tty {
    inner: CrosstermBackend<std::io::BufWriter<std::fs::File>>,
    fd: i32,
}

impl Tty {
    fn new(tty: std::fs::File) -> Tty {
        use std::os::fd::AsRawFd;
        let fd = tty.as_raw_fd();
        Tty { inner: CrosstermBackend::new(std::io::BufWriter::new(tty)), fd }
    }

    fn winsize(&self) -> std::io::Result<libc::winsize> {
        let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
        // SAFETY: TIOCGWINSZ into a winsize, on the descriptor drawn on.
        if unsafe { libc::ioctl(self.fd, libc::TIOCGWINSZ, &mut ws) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(ws)
    }
}

impl Write for Tty {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.inner.write(b)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl ratatui::backend::Backend for Tty {
    type Error = std::io::Error;

    fn draw<'a, I>(&mut self, content: I) -> std::io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a ratatui::buffer::Cell)>,
    {
        self.inner.draw(content)
    }

    fn append_lines(&mut self, n: u16) -> std::io::Result<()> {
        self.inner.append_lines(n)
    }

    fn hide_cursor(&mut self) -> std::io::Result<()> {
        self.inner.hide_cursor()
    }

    fn show_cursor(&mut self) -> std::io::Result<()> {
        self.inner.show_cursor()
    }

    fn get_cursor_position(&mut self) -> std::io::Result<ratatui::layout::Position> {
        self.inner.get_cursor_position()
    }

    fn set_cursor_position<P: Into<ratatui::layout::Position>>(&mut self, position: P) -> std::io::Result<()> {
        self.inner.set_cursor_position(position)
    }

    fn clear(&mut self) -> std::io::Result<()> {
        self.inner.clear()
    }

    fn clear_region(&mut self, clear_type: ratatui::backend::ClearType) -> std::io::Result<()> {
        self.inner.clear_region(clear_type)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        ratatui::backend::Backend::flush(&mut self.inner)
    }

    fn size(&self) -> std::io::Result<ratatui::layout::Size> {
        let ws = self.winsize()?;
        Ok(ratatui::layout::Size::new(ws.ws_col, ws.ws_row))
    }

    fn window_size(&mut self) -> std::io::Result<ratatui::backend::WindowSize> {
        let ws = self.winsize()?;
        Ok(ratatui::backend::WindowSize {
            columns_rows: ratatui::layout::Size::new(ws.ws_col, ws.ws_row),
            pixels: ratatui::layout::Size::new(ws.ws_xpixel, ws.ws_ypixel),
        })
    }
}
