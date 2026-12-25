//! The directories sloth keeps files in, held open for the rest of the run: its own (the state,
//! its cache, received files), and the home directory, read for files to send.
//!
//! Each function takes a path, as the rest of sloth does, and reaches it one of three ways:
//!
//! - Under one of sloth's own directories, always through that directory's descriptor, one
//!   component at a time, each opened with `O_NOFOLLOW`: a symlink anywhere in the path, the
//!   last component too, is refused rather than followed, so nothing in sloth's directories can
//!   point it elsewhere. sloth makes no symlinks.
//! - Under the home directory, in a sandbox that refuses paths (FreeBSD's capability mode),
//!   relative to its descriptor, the kernel keeping every lookup beneath it. A symlink to a file
//!   the user picks to send is followed there, as it is outside the sandbox.
//! - Anywhere else, outside such a sandbox, `std::fs`; inside one, refused.

use std::ffi::{CStr, CString};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

struct Root {
    /// As given, absolute; and the same resolved, when it differs.
    paths: Vec<PathBuf>,
    dir: OwnedFd,
    /// One of sloth's own directories, where no symlink is followed.
    own: bool,
}

static ROOTS: Mutex<Vec<Root>> = Mutex::new(Vec::new());
static CONFINED: AtomicBool = AtomicBool::new(false);
/// The working directory, as it was when the first directory was held: capability mode refuses
/// to say.
static CWD: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Whether the process is in a sandbox that refuses paths: set once it is in capability mode.
pub fn confined() -> bool {
    CONFINED.load(Ordering::Relaxed)
}

pub(crate) fn confine() {
    CONFINED.store(true, Ordering::Relaxed);
}

/// `p` made absolute, and `.` and `..` taken out as written.
fn absolute(p: &Path) -> PathBuf {
    let p = if p.is_absolute() {
        p.to_path_buf()
    } else {
        CWD.get().cloned().or_else(|| std::env::current_dir().ok()).unwrap_or_default().join(p)
    };
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

/// Hold the directory `dir` open for the rest of the run: one of sloth's own if `own`, made
/// first if it is not there; else one only read, which must be there. Its descriptor is
/// returned, for the sandbox to limit.
pub fn hold(dir: &Path, own: bool) -> io::Result<i32> {
    if let Ok(cwd) = std::env::current_dir() {
        let _ = CWD.set(cwd);
    }
    if own {
        std::fs::create_dir_all(dir)?;
    }
    let f = File::open(dir)?;
    let given = absolute(dir);
    let mut paths = vec![given.clone()];
    if let Ok(real) = std::fs::canonicalize(dir)
        && real != given
    {
        paths.push(real);
    }
    let fd = f.as_raw_fd();
    ROOTS.lock().unwrap_or_else(|e| e.into_inner()).push(Root { paths, dir: f.into(), own });
    Ok(fd)
}

/// How a path is reached.
enum Route {
    /// Under one of sloth's own directories: the directory holding the last component, reached
    /// without following a symlink, and that component (none for the held directory itself).
    Own(OwnedFd, Option<CString>),
    /// Under the home directory, in capability mode: its descriptor and the rest of the path.
    Beneath(i32, CString),
    /// Outside any held directory, outside capability mode.
    Plain,
}

fn check(r: libc::c_int) -> io::Result<libc::c_int> {
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(r) }
}

fn dup(fd: i32) -> io::Result<OwnedFd> {
    // SAFETY: a descriptor of ours, duplicated into a new one that is ours.
    let d = check(unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) })?;
    Ok(unsafe { OwnedFd::from_raw_fd(d) })
}

fn cstr(s: &std::ffi::OsStr) -> io::Result<CString> {
    CString::new(s.as_bytes()).map_err(io::Error::other)
}

/// Open the directory `name` in `dir`, refusing a symlink; made first if `make` and it is not
/// there.
fn step(dir: i32, name: &CStr, make: bool) -> io::Result<OwnedFd> {
    let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    for _ in 0..2 {
        // SAFETY: a descriptor of ours and a NUL-terminated name; the new descriptor is ours.
        match check(unsafe { libc::openat(dir, name.as_ptr(), flags) }) {
            Ok(fd) => return Ok(unsafe { OwnedFd::from_raw_fd(fd) }),
            Err(e) if make && e.kind() == io::ErrorKind::NotFound => {
                // SAFETY: as above.
                if let Err(e) = check(unsafe { libc::mkdirat(dir, name.as_ptr(), 0o700) })
                    && e.kind() != io::ErrorKind::AlreadyExists
                {
                    return Err(e);
                }
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::from(io::ErrorKind::NotFound))
}

/// How `path` is reached; under one of sloth's own directories, its directories made on the way
/// if `make`.
fn route(path: &Path, make: bool) -> io::Result<Route> {
    let p = absolute(path);
    let (fd, own, rest) = {
        let roots = ROOTS.lock().unwrap_or_else(|e| e.into_inner());
        let mut best: Option<(usize, i32, bool, PathBuf)> = None;
        for r in roots.iter() {
            for base in &r.paths {
                if let Ok(rest) = p.strip_prefix(base) {
                    let depth = base.components().count();
                    if best.as_ref().is_none_or(|(d, ..)| depth > *d) {
                        best = Some((depth, r.dir.as_raw_fd(), r.own, rest.to_path_buf()));
                    }
                }
            }
        }
        match best {
            Some((_, fd, own, rest)) => (fd, own, rest),
            None if !confined() => return Ok(Route::Plain),
            None => {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("{} is outside the directories sloth may use", p.display()),
                ));
            }
        }
    };
    if own {
        let names: Vec<&std::ffi::OsStr> = rest.iter().collect();
        let Some((last, dirs)) = names.split_last() else { return Ok(Route::Own(dup(fd)?, None)) };
        let mut cur = dup(fd)?;
        for d in dirs {
            cur = step(cur.as_raw_fd(), &cstr(d)?, make)?;
        }
        return Ok(Route::Own(cur, Some(cstr(last)?)));
    }
    if !confined() {
        return Ok(Route::Plain);
    }
    let rest = if rest.as_os_str().is_empty() { PathBuf::from(".") } else { rest };
    Ok(Route::Beneath(fd, cstr(rest.as_os_str())?))
}

fn openat(dir: i32, name: &CStr, flags: libc::c_int, mode: libc::mode_t) -> io::Result<File> {
    // SAFETY: a descriptor of ours and a NUL-terminated name; the new descriptor is ours.
    let fd = check(unsafe { libc::openat(dir, name.as_ptr(), flags | libc::O_CLOEXEC, mode as libc::c_uint) })?;
    Ok(unsafe { File::from_raw_fd(fd) })
}

/// `path` opened with `flags`: with `O_NOFOLLOW` under sloth's own directories.
fn open_with(path: &Path, flags: libc::c_int, mode: libc::mode_t, make: bool) -> io::Result<Option<File>> {
    match route(path, make)? {
        Route::Own(dir, Some(name)) => openat(dir.as_raw_fd(), &name, flags | libc::O_NOFOLLOW, mode).map(Some),
        Route::Own(dir, None) => openat(dir.as_raw_fd(), c".", flags, mode).map(Some),
        Route::Beneath(dir, rel) => openat(dir, &rel, flags, mode).map(Some),
        Route::Plain => Ok(None),
    }
}

/// Open `path` to read.
pub fn open(path: &Path) -> io::Result<File> {
    match open_with(path, libc::O_RDONLY, 0, false)? {
        Some(f) => Ok(f),
        None => File::open(path),
    }
}

/// The whole of the file at `path`.
pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let mut b = Vec::new();
    open(path)?.read_to_end(&mut b)?;
    Ok(b)
}

/// Create the file `path` to write, mode 0600, failing if anything is there, a symlink too.
pub fn create_new(path: &Path) -> io::Result<File> {
    match open_with(path, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL, 0o600, false)? {
        Some(f) => Ok(f),
        None => {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)
        }
    }
}

/// Make the directory `path` and any of its parents missing.
pub fn create_dir_all(path: &Path) -> io::Result<()> {
    match route(path, true)? {
        Route::Own(_, None) => Ok(()),
        Route::Own(dir, Some(name)) => step(dir.as_raw_fd(), &name, true).map(|_| ()),
        Route::Beneath(..) => Err(io::Error::from(io::ErrorKind::PermissionDenied)),
        Route::Plain => std::fs::create_dir_all(path),
    }
}

/// What `path` is: under sloth's own directories, a symlink is one, not what it points at.
fn kind(path: &Path) -> Option<libc::mode_t> {
    let stat = |dir: i32, name: &CStr, flags: libc::c_int| {
        let mut st = std::mem::MaybeUninit::<libc::stat>::zeroed();
        // SAFETY: a descriptor of ours, a NUL-terminated name, and room for the answer.
        check(unsafe { libc::fstatat(dir, name.as_ptr(), st.as_mut_ptr(), flags) }).ok()?;
        Some(unsafe { st.assume_init() }.st_mode & libc::S_IFMT)
    };
    match route(path, false).ok()? {
        Route::Own(dir, Some(name)) => stat(dir.as_raw_fd(), &name, libc::AT_SYMLINK_NOFOLLOW),
        Route::Own(dir, None) => stat(dir.as_raw_fd(), c".", 0),
        Route::Beneath(dir, rel) => stat(dir, &rel, 0),
        Route::Plain => {
            let m = std::fs::metadata(path).ok()?;
            Some(if m.is_dir() { libc::S_IFDIR } else if m.is_file() { libc::S_IFREG } else { 0 })
        }
    }
}

/// Whether `path` is a directory.
pub fn is_dir(path: &Path) -> bool {
    kind(path) == Some(libc::S_IFDIR)
}

/// Whether `path` is a regular file.
pub fn is_file(path: &Path) -> bool {
    kind(path) == Some(libc::S_IFREG)
}

/// The names in the directory `path`, each with whether it is a directory (a symlink to one,
/// under sloth's own directories, is not).
pub fn read_dir(path: &Path) -> io::Result<Vec<(String, bool)>> {
    let Some(d) = open_with(path, libc::O_RDONLY | libc::O_DIRECTORY, 0, false)? else {
        return Ok(std::fs::read_dir(path)?
            .flatten()
            .filter_map(|e| Some((e.file_name().into_string().ok()?, e.path().is_dir())))
            .collect());
    };
    let fd: OwnedFd = d.into();
    // SAFETY: fdopendir takes the descriptor over; closedir closes it.
    let dirp = unsafe { libc::fdopendir(fd.as_raw_fd()) };
    if dirp.is_null() {
        return Err(io::Error::last_os_error());
    }
    std::mem::forget(fd);
    let mut out = Vec::new();
    loop {
        // SAFETY: an open DIR, read on this thread only.
        let e = unsafe { libc::readdir(dirp) };
        if e.is_null() {
            break;
        }
        // SAFETY: readdir's entry, valid until the next readdir.
        let (name, t) = unsafe { (CStr::from_ptr((*e).d_name.as_ptr()), (*e).d_type) };
        let name = name.to_string_lossy().into_owned();
        if name == "." || name == ".." {
            continue;
        }
        let is_dir = t == libc::DT_DIR || (t == libc::DT_UNKNOWN && is_dir(&path.join(&name)));
        out.push((name, is_dir));
    }
    // SAFETY: the DIR opened above.
    unsafe { libc::closedir(dirp) };
    Ok(out)
}

/// The directory `path`, made if it is not there, open: for a library that takes a directory
/// already open and reaches its files through it (pigeonhole_protocols' state).
pub fn open_dir(path: &Path) -> io::Result<OwnedFd> {
    create_dir_all(path)?;
    match open_with(path, libc::O_RDONLY | libc::O_DIRECTORY, 0, true)? {
        Some(f) => Ok(f.into()),
        None => Ok(File::open(path)?.into()),
    }
}
