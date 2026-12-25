// Lifted from hushphone (https://github.com/katzenpost/hushphone, src/backend.rs), AGPL-3.0-only.
//! The client's side: a tokio runtime on its own thread owns the katzenqt1 client, carries out
//! the UI's commands and tells it what changed. Nothing here touches the screen, the clipboard,
//! files outside the state directory or the microphone; the key that seals the state comes from
//! the passphrase, through [`crate::keys`].

use std::collections::{BTreeSet, HashMap};

use std::path::PathBuf;
use std::time::Duration;

use pigeonhole_protocols::protocols::katzenqt1::client::sealed_file::{seal_file, write_in_place_at};
use pigeonhole_protocols::protocols::katzenqt1::client::state_dir::StateDir;
use pigeonhole_protocols::protocols::katzenqt1::client::store::{Options, Store, StoreFiles};
use pigeonhole_protocols::protocols::katzenqt1::client::{ChatView, Client, ClientError, Config, Files, LineView, MemberView};
use pigeonhole_protocols::protocols::katzenqt1::engine::{Chat, ChatId, Line};
use pigeonhole_protocols::protocols::katzenqt1::wire::Tally;
use pigeonhole_protocols::secret::Secret;
use pigeonhole_protocols::transport::Backend;
use pigeonhole_protocols::transport::remote::Remote;
use pigeonhole_protocols::transport::sim::World;
use pigeonhole_protocols::transport::thinclient::ThinClientBackend;
use futures_util::FutureExt;
use tokio::sync::mpsc;
use zeroize::Zeroizing;

use crate::keys;

/// Where Pigeonhole is.
#[derive(Clone)]
pub enum Source {
    /// The client daemon, at `@name`, a socket path or `host:port`.
    Daemon(String),
    /// pigeonhole-sim's socket, for trying things on one machine.
    SimSocket(PathBuf),
    /// An in-memory Pigeonhole shared by the clients of this process.
    Memory(World),
    /// A Reticulum mesh in pure Rust: a replica's Reticulum TCP interface, `host:port`,
    /// and the box size.
    #[cfg(not(target_os = "openbsd"))]
    Mesh(String, usize),
}

impl Source {
    pub fn is_mesh(&self) -> bool {
        match self {
            #[cfg(not(target_os = "openbsd"))]
            Source::Mesh(..) => true,
            _ => false,
        }
    }
}

/// How the state is kept at rest.
#[derive(Clone)]
pub enum Keys {
    /// Sealed with a key kept in `state.key`, wrapped with one derived from this passphrase.
    Passphrase(Zeroizing<String>),
    /// Unsealed: for tests.
    None,
    /// Sealed with this key: for tests.
    Given(Secret),
}

/// The files the state keeps, read and written sealed when the state is.
#[derive(Clone)]
pub struct Attachments {
    /// The state directory, held open: see [`spawn`]; and where it is.
    dir: StateDir,
    path: PathBuf,
    key: Option<Secret>,
}

/// Why a file could not be read: not there, or something else.
#[derive(Debug)]
pub struct ReadError {
    pub not_found: bool,
    pub what: String,
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.what)
    }
}

impl Attachments {
    pub fn new(dir: StateDir, path: PathBuf, key: Option<Secret>) -> Attachments {
        Attachments { dir, path, key }
    }

    /// The key the files are sealed with; none only for tests.
    pub fn key(&self) -> Option<Secret> {
        self.key.clone()
    }

    pub fn read(&self, file: &str) -> Result<Zeroizing<Vec<u8>>, ReadError> {
        StoreFiles::in_dir(self.dir.clone(), self.key.clone()).read(file).map(Zeroizing::new).map_err(|e| {
            let not_found = e.kind() == std::io::ErrorKind::NotFound;
            // A file in a newer format is said to be one, not taken for one sealed with another key.
            let kept = self.dir.read(file).unwrap_or_default();
            let what = keys::check_sealed(&kept, file).err().unwrap_or_else(|| e.to_string());
            ReadError { not_found, what }
        })
    }

    /// Write `bytes` as the file `name` right under the state directory, sealed if the state
    /// is, in place of any file there.
    pub fn write(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        let mut parts = std::path::Path::new(name).components();
        if !matches!((parts.next(), parts.next()), (Some(std::path::Component::Normal(_)), None)) {
            return Err(format!("{name:?} is not a file in the state directory"));
        }
        let sealed;
        let out = match &self.key {
            Some(k) => {
                sealed = seal_file(k, bytes);
                sealed.as_slice()
            }
            None => bytes,
        };
        write_in_place_at(&self.dir, std::path::Path::new(name), out, false).map_err(|e| e.to_string())
    }
}

/// What a received file's bytes say about it, found once it has arrived.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileInfo {
    /// Its type, from its bytes.
    pub kind: String,
    /// Its length, if it is a voice clip.
    pub duration: Option<Duration>,
}

impl std::fmt::Debug for Attachments {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Attachments")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    Connecting,
    /// The daemon answers and is on the mixnet.
    Online,
    /// The daemon answers but is not on the mixnet.
    Offline,
    /// The daemon does not answer.
    Unreachable,
}

#[derive(Debug)]
pub enum Cmd {
    Create(String, u64),
    Join(String, u64),
    Invite(ChatId, String),
    Send(ChatId, String),
    SendFile(ChatId, String, Zeroizing<Vec<u8>>),
    Remove(ChatId, Vec<u8>),
    Leave(ChatId),
    /// Stop the voucher exchange under way: a join not yet a group goes, an add stops.
    Cancel(ChatId),
    Clear(ChatId),
    Rename(ChatId, String),
    /// A tally message: a new poll, a vote, a close, or a sync request or response.
    Tally(ChatId, Tally),
}

#[derive(Debug)]
pub enum Update {
    /// The state's files, once the state is open.
    Files(Attachments),
    /// The state cannot be opened, and the client will not start; why.
    Locked(String),
    Link(Link),
    /// A group, and its lines from `from` on (all of them when `from` is 0).
    Chat {
        view: ChatView,
        from: usize,
        lines: Vec<LineView>,
        dropped: Vec<usize>,
        paths: Vec<(String, PathBuf)>,
        /// What the files that have arrived hold, by file, for those not told of before.
        files: Vec<(String, FileInfo)>,
    },
    Removed(ChatId),
    /// A group made at the user's request; `ticket` is the request's.
    Made(ChatId, u64),
    /// A member's removal failed, so they are shown again; a `Failed` follows with why.
    Unremoved(ChatId, Vec<u8>),
    Failed(String),
    /// The client stopped and cannot go on.
    Stopped(String),
}

pub struct Params {
    pub source: Source,
    pub state_dir: PathBuf,
    pub name: String,
    pub keys: Keys,
    /// The katzenqt1 wire version written and minted: 3 or 4.
    pub wire_version: u64,
}

/// Start the client's thread; `tell` is called on that thread for every update. The state
/// directory is opened here, on the caller's thread, and every file of the state is reached
/// through it from then on: so the client keeps its state in a sandbox that refuses paths,
/// entered once this has returned.
pub fn spawn(p: Params, tell: impl Fn(Update) + Send + Sync + 'static) -> mpsc::UnboundedSender<Cmd> {
    let (tx, rx) = mpsc::unbounded_channel();
    let dir = keys::state_dir(&p.state_dir)
        .map_err(|e| format!("Couldn't open {}: {e}", p.state_dir.display()));
    std::thread::Builder::new()
        .name("sloth-client".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("tokio runtime");
            match dir {
                Ok(dir) => rt.block_on(run(p, dir, rx, tell)),
                Err(why) => {
                    tell(Update::Locked(why));
                    let mut rx = rx;
                    while rx.blocking_recv().is_some() {}
                }
            }
        })
        .expect("client thread");
    tx
}

/// The key the state is sealed with, after sealing it if it was not; `None` only for tests. The
/// UI is given the state's files to read attachments with.
async fn key(p: &Params, dir: &StateDir, tell: &impl Fn(Update)) -> Result<Option<Secret>, String> {
    let key = keys::open_in(&p.keys, &p.state_dir, dir).await?;
    if let Some(k) = &key {
        keys::seal_existing_in(dir, k).map_err(|e| format!("Couldn't seal your chats: {e}."))?;
    }
    tell(Update::Files(Attachments::new(dir.clone(), p.state_dir.clone(), key.clone())));
    Ok(key)
}

async fn run(p: Params, dir: StateDir, mut rx: mpsc::UnboundedReceiver<Cmd>, tell: impl Fn(Update) + Send + Sync + 'static) {
    let key = match key(&p, &dir, &tell).await {
        Ok(k) => k,
        Err(why) => {
            tell(Update::Locked(why));
            while rx.recv().await.is_some() {}
            return;
        }
    };
    let att = Attachments::new(dir.clone(), p.state_dir.clone(), key.clone());
    let cfg = || Config {
        state_dir: p.state_dir.clone(),
        name: p.name.clone(),
        epoch_poll: Duration::from_secs(60),
        no_sync: false,
        key: key.clone(),
        wire_version: p.wire_version,
    };
    // The saved groups show at once; reaching the daemon or a replica can take long.
    for (view, lines) in saved(&cfg(), &dir) {
        let Lines { lines, paths, files } = with_files(lines, &p.state_dir, &att, &mut Known::new());
        tell(Update::Chat { view, from: 0, lines, dropped: Vec::new(), paths, files });
    }
    match &p.source {
        Source::Memory(w) => {
            tell(Update::Link(Link::Online));
            serve(cfg(), w.clone(), None, &att, &mut rx, &tell).await;
        }
        Source::SimSocket(s) => {
            tell(Update::Link(Link::Online));
            serve(cfg(), Remote { socket: s.clone() }, None, &att, &mut rx, &tell).await;
        }
        #[cfg(not(target_os = "openbsd"))]
        Source::Mesh(addr, box_size) => {
            use pigeonhole_protocols::transport::reticulum_rs::ReticulumRsBackend;
            tell(Update::Link(Link::Connecting));
            let b = ReticulumRsBackend::connect(addr, *box_size, MESH_WAIT).await;
            mesh(b, cfg(), &att, &mut rx, &tell).await;
        }
        Source::Daemon(addr) => {
            let mut wait = Duration::from_secs(1);
            loop {
                tell(Update::Link(Link::Connecting));
                match ThinClientBackend::dial(addr).await {
                    Ok(b) => {
                        let thin = b.client.clone();
                        // A client that stops, or panics, is opened again on a new connection
                        // rather than leaving the app without its groups.
                        let served = std::panic::AssertUnwindSafe(serve(cfg(), b, Some(thin.clone()), &att, &mut rx, &tell))
                            .catch_unwind()
                            .await;
                        thin.stop().await;
                        match served {
                            Ok(Served::Quit) => return,
                            Ok(Served::Stopped) => {}
                            Err(_) => tell(Update::Stopped("the client failed".into())),
                        }
                        wait = Duration::from_secs(1);
                        tokio::time::sleep(wait).await;
                    }
                    Err(e) => {
                        tell(Update::Link(Link::Unreachable));
                        tell(Update::Failed(format!(
                            "Can't reach kpclientd at {addr}: {e}. Trying again in {} s.",
                            wait.as_secs()
                        )));
                        tokio::time::sleep(wait).await;
                        wait = (wait * 2).min(Duration::from_secs(30));
                    }
                }
            }
        }
    }
}

/// The files told of already, so that each is read once.
type Known = std::collections::HashSet<String>;

/// The lines of a group from the one before `first` on, where their files are, and what the
/// files that have arrived hold, read here rather than on the UI's thread.
async fn lines_from(c: &Client, id: &str, first: usize, att: &Attachments, known: &mut Known) -> Lines {
    let lines = c.lines(id, first.checked_sub(1)).await.unwrap_or_default();
    with_files(lines, &att.path, att, known)
}

/// `lines`, with where their files are under the state directory `dir` and what those that
/// have arrived hold.
fn with_files(lines: Vec<LineView>, dir: &std::path::Path, att: &Attachments, known: &mut Known) -> Lines {
    let mut paths = Vec::new();
    let mut files = Vec::new();
    for a in lines.iter().filter_map(|l| l.line.attachment.as_ref()) {
        let path = dir.join(&a.file);
        if !known.contains(&a.file)
            && att.dir.exists(&a.file).unwrap_or(false)
            && let Ok(bytes) = att.read(&a.file)
        {
            let kind = crate::files::sniff(&bytes);
            let duration = crate::voice::is_voice(&a.filetype, &a.name)
                .then(|| crate::voice::duration(&bytes))
                .flatten()
                .or_else(|| (kind == "WAV audio").then(|| crate::sound::wav_duration(&bytes)).flatten());
            known.insert(a.file.clone());
            files.push((a.file.clone(), FileInfo { kind, duration }));
        }
        paths.push((a.file.clone(), path));
    }
    Lines { lines, paths, files }
}

/// The groups saved, with their lines, read from the state alone; none when it can't be read,
/// which opening the client then says why.
fn saved(cfg: &Config, dir: &StateDir) -> Vec<(ChatView, Vec<LineView>)> {
    let opts = Options { no_sync: cfg.no_sync, key: cfg.key.clone() };
    let Ok(state) = Store::open_dir(dir.clone(), opts).and_then(|mut st| st.load(&cfg.name)) else {
        return Vec::new();
    };
    state.chats.iter().map(|c| (view_of(c), c.log.iter().map(|l| line_of(c, l)).collect())).collect()
}

// shortcut: copies of the client's own private view_of and line_of, until it can read the state alone.
fn view_of(c: &Chat) -> ChatView {
    ChatView {
        id: c.id.clone(),
        name: c.name.clone(),
        joined: c.group.is_some(),
        me: c.group.as_ref().map(|g| g.me()).unwrap_or_default(),
        code: c.joining.as_ref().map(|j| j.code.clone()).unwrap_or_default(),
        minting: c.joining.as_ref().is_some_and(|j| j.code.is_empty()),
        adding: c.inducting.is_some(),
        members: c.group.as_ref().map_or_else(Vec::new, |g| {
            g.readers
                .keys()
                .map(|k| MemberView { key: k.clone(), name: c.names.get(k).cloned().unwrap_or_else(|| "?".into()) })
                .collect()
        }),
        unsent: c.jobs.len(),
    }
}

fn line_of(c: &Chat, l: &Line) -> LineView {
    let mine = l.notice.is_none() && c.group.as_ref().is_some_and(|g| g.me() == l.sender);
    let from = if l.notice.is_some() {
        String::new()
    } else if mine {
        "me".into()
    } else {
        c.names.get(&l.sender).cloned().unwrap_or_else(|| "?".into())
    };
    LineView { line: l.clone(), mine, acked: c.acknowledged(l), from }
}

struct Lines {
    lines: Vec<LineView>,
    paths: Vec<(String, PathBuf)>,
    files: Vec<(String, FileInfo)>,
}

/// Our own lines not yet acknowledged, by group: an acknowledgement changes a line without the
/// client's event naming it, so updates are read from the oldest of these on.
type Unacked = HashMap<ChatId, BTreeSet<usize>>;

/// What serving a client carries along.
struct Serving<'a> {
    att: &'a Attachments,
    known: Known,
    unacked: Unacked,
}

async fn send_chat(c: &Client, id: &str, first: usize, dropped: Vec<usize>, s: &mut Serving<'_>, tell: &impl Fn(Update)) {
    let Ok(view) = c.chat(id).await else { return };
    let waiting = s.unacked.entry(id.to_string()).or_default();
    let first = waiting.first().map_or(first, |&u| u.min(first));
    let Lines { lines, paths, files } = lines_from(c, id, first, s.att, &mut s.known).await;
    waiting.retain(|&u| u < first);
    waiting.extend(lines.iter().filter(|l| l.mine && !l.acked).map(|l| l.line.id));
    tell(Update::Chat { view, from: first, lines, dropped, paths, files });
}

/// How serving a client ended.
enum Served {
    /// The app is closing.
    Quit,
    /// The client stopped; a new one may be opened.
    Stopped,
}

#[cfg(not(target_os = "openbsd"))]
const MESH_WAIT: Duration = Duration::from_secs(90);

/// Serves over a mesh transport that `b` is, or reports why it is not.
#[cfg(not(target_os = "openbsd"))]
async fn mesh<B: Backend>(
    b: Result<B, impl std::fmt::Display>,
    cfg: Config,
    att: &Attachments,
    rx: &mut mpsc::UnboundedReceiver<Cmd>,
    tell: &impl Fn(Update),
) {
    match b {
        Ok(b) => {
            tell(Update::Link(Link::Online));
            serve(cfg, b, None, att, rx, tell).await;
        }
        // Not retried: the Rust Reticulum keeps trying its TCP link by itself.
        Err(e) => {
            tell(Update::Link(Link::Unreachable));
            tell(Update::Failed(format!("Can't reach a replica on the mesh: {e}")));
        }
    }
}

async fn serve<B: Backend>(
    cfg: Config,
    backend: B,
    thin: Option<std::sync::Arc<katzenpost_thin_client::ThinClient>>,
    att: &Attachments,
    rx: &mut mpsc::UnboundedReceiver<Cmd>,
    tell: &impl Fn(Update),
) -> Served {
    let c = match Client::open_dir(att.dir.clone(), cfg, backend).await {
        Ok(c) => c,
        Err(e @ ClientError::Locked) => {
            tell(Update::Locked(sentence(&e)));
            return Served::Quit;
        }
        Err(e) => {
            tell(Update::Stopped(e.to_string()));
            return Served::Stopped;
        }
    };
    let mut served = Served::Quit;
    let mut events = c.subscribe();
    let mut s = Serving { att, known: Known::new(), unacked: Unacked::new() };
    for ch in c.chats().await.unwrap_or_default() {
        send_chat(&c, &ch.id, 0, Vec::new(), &mut s, tell).await;
    }
    let mut link = None;
    let mut tick = tokio::time::interval(Duration::from_secs(2));
    loop {
        tokio::select! {
            cmd = rx.recv() => {
                let Some(cmd) = cmd else { break };
                if let Err(e) = carry_out(&c, cmd, &mut s, tell).await {
                    tell(Update::Failed(sentence(&e)));
                }
            }
            Some(e) = events.recv() => {
                if let Some(err) = e.error {
                    tell(Update::Stopped(err));
                    served = Served::Stopped;
                    break;
                }
                if e.removed {
                    tell(Update::Removed(e.chat));
                    continue;
                }
                // Gather the burst: one update per group, from its oldest changed line.
                let mut changed: std::collections::BTreeMap<ChatId, (BTreeSet<usize>, Vec<usize>, bool)> = Default::default();
                let mut note = |e: pigeonhole_protocols::protocols::katzenqt1::client::Event| {
                    let ent = changed.entry(e.chat).or_default();
                    ent.0.extend(e.lines);
                    ent.1.extend(e.dropped);
                    ent.2 |= e.removed;
                };
                note(e);
                while let Ok(e) = events.try_recv() {
                    note(e);
                }
                for (id, (lines, dropped, removed)) in changed {
                    if removed {
                        tell(Update::Removed(id));
                    } else {
                        let first = lines.first().copied().unwrap_or(usize::MAX);
                        send_chat(&c, &id, first, dropped, &mut s, tell).await;
                    }
                }
            }
            _ = tick.tick() => {
                let now = match &thin {
                    Some(t) if t.is_connected() => Link::Online,
                    Some(_) => Link::Offline,
                    None => Link::Online,
                };
                if link != Some(now) {
                    link = Some(now);
                    tell(Update::Link(now));
                }
            }
        }
    }
    c.close().await;
    served
}

async fn carry_out(c: &Client, cmd: Cmd, s: &mut Serving<'_>, tell: &impl Fn(Update)) -> Result<(), ClientError> {
    match cmd {
        Cmd::Create(name, ticket) => {
            let id = c.create(&name).await?;
            send_chat(c, &id, 0, Vec::new(), s, tell).await;
            tell(Update::Made(id, ticket));
        }
        Cmd::Join(name, ticket) => {
            let id = c.join(&name).await?;
            send_chat(c, &id, 0, Vec::new(), s, tell).await;
            tell(Update::Made(id, ticket));
        }
        Cmd::Invite(id, code) => c.invite(&id, code.trim()).await?,
        Cmd::Send(id, text) => c.send(&id, &text).await?,
        Cmd::SendFile(id, name, mut bytes) => {
            // The client takes a plain vector and seals it; the wiped buffer stays behind.
            c.send_file(&id, &name, std::mem::take(&mut *bytes)).await?
        }
        Cmd::Remove(id, key) => {
            if let Err(e) = c.remove(&id, key.clone()).await {
                tell(Update::Unremoved(id, key));
                return Err(e);
            }
        }
        Cmd::Leave(id) => c.leave(&id).await?,
        Cmd::Cancel(id) => c.cancel(&id).await?,
        Cmd::Clear(id) => {
            c.clear(&id).await?;
            send_chat(c, &id, 0, Vec::new(), s, tell).await;
        }
        Cmd::Rename(id, to) => {
            c.rename(&id, &to).await?;
            send_chat(c, &id, usize::MAX, Vec::new(), s, tell).await;
        }
        Cmd::Tally(id, t) => c.send_tally(&id, t).await?,
    }
    Ok(())
}

/// A client error as the user reads it.
pub fn sentence(e: &ClientError) -> String {
    use ClientError::*;
    match e {
        Closed => "The client has stopped.".into(),
        NameTaken => "You already have a group with that name.".into(),
        EmptyName => "A group needs a name.".into(),
        NoSuchChat => "That group is gone.".into(),
        NotJoined => "You haven't joined that group yet.".into(),
        AlreadyAdding => "A member is already being added. Wait for that to finish.".into(),
        NotAVoucher => "That isn't a voucher code. Ask the newcomer to copy it again.".into(),
        NoSuchMember => "That member is no longer in the group.".into(),
        RemoveSelf => "You can't remove yourself. Leave the group instead.".into(),
        FileTooLarge => "That file is too large to send: 16 MiB at most.".into(),
        EmptyMessage => "There's nothing to send.".into(),
        Locked => "Your chats are sealed with another key, or were changed, and can't be opened.".into(),
        Unsealed => "Your chats aren't sealed yet.".into(),
        Store(s) => format!("Couldn't save: {s}"),
    }
}
