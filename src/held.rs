//! The directories sloth keeps files in, held open so that it can still reach them in a sandbox
//! that refuses paths: FreeBSD's capability mode, where only `openat` and its kin, relative to a
//! descriptor held from before, reach any file.
//!
//! Each function takes a path, as the rest of sloth does. Outside capability mode it is
//! `std::fs`. In it, the path must lie under one of the held directories, and is reached
//! relative to that directory's descriptor; the kernel keeps every lookup beneath it.

use std::ffi::CString;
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
}

static ROOTS: Mutex<Vec<Root>> = Mutex::new(Vec::new());
static CONFINED: AtomicBool = AtomicBool::new(false);
/// The working directory, as it was when the first directory was held: capability mode refuses
/// to say.
static CWD: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Whether paths go through the held directories: set once the process is in capability mode.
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

/// Hold the directory `dir` open for the rest of the run, made first if `create` and it is not
/// there. Its descriptor is returned, for the sandbox to limit.
pub fn hold(dir: &Path, create: bool) -> io::Result<i32> {
    if let Ok(cwd) = std::env::current_dir() {
        let _ = CWD.set(cwd);
    }
    if create {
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
    ROOTS.lock().unwrap_or_else(|e| e.into_inner()).push(Root { paths, dir: f.into() });
    Ok(fd)
}

/// The held directory `path` lies under, the deepest if more than one, and the rest of the path
/// below it ("." for the directory itself).
fn under(path: &Path) -> io::Result<(i32, CString)> {
    let p = absolute(path);
    let roots = ROOTS.lock().unwrap_or_else(|e| e.into_inner());
    let mut best: Option<(usize, i32, PathBuf)> = None;
    for r in roots.iter() {
        for base in &r.paths {
            if let Ok(rest) = p.strip_prefix(base) {
                let depth = base.components().count();
                if best.as_ref().is_none_or(|(d, ..)| depth > *d) {
                    best = Some((depth, r.dir.as_raw_fd(), rest.to_path_buf()));
                }
            }
        }
    }
    let (_, fd, rest) = best.ok_or_else(|| {
        io::Error::new(io::ErrorKind::PermissionDenied, format!("{} is outside the directories sloth may use", p.display()))
    })?;
    let rest = if rest.as_os_str().is_empty() { PathBuf::from(".") } else { rest };
    Ok((fd, CString::new(rest.as_os_str().as_bytes()).map_err(io::Error::other)?))
}

fn check(r: libc::c_int) -> io::Result<libc::c_int> {
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(r) }
}

fn openat(path: &Path, flags: libc::c_int, mode: libc::mode_t) -> io::Result<File> {
    let (dir, rel) = under(path)?;
    // SAFETY: a held descriptor and a NUL-terminated path; the new descriptor is ours.
    let fd = check(unsafe { libc::openat(dir, rel.as_ptr(), flags | libc::O_CLOEXEC, mode as libc::c_uint) })?;
    Ok(unsafe { File::from_raw_fd(fd) })
}

/// Open `path` to read.
pub fn open(path: &Path) -> io::Result<File> {
    if !confined() {
        return File::open(path);
    }
    openat(path, libc::O_RDONLY, 0)
}

/// The whole of the file at `path`.
pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    if !confined() {
        return std::fs::read(path);
    }
    use std::io::Read;
    let mut b = Vec::new();
    open(path)?.read_to_end(&mut b)?;
    Ok(b)
}

/// Create the file `path` to write, mode 0600, failing if it is there.
pub fn create_new(path: &Path) -> io::Result<File> {
    if !confined() {
        use std::os::unix::fs::OpenOptionsExt;
        return std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path);
    }
    openat(path, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL, 0o600)
}

/// Make the directory `path` and any of its parents missing.
pub fn create_dir_all(path: &Path) -> io::Result<()> {
    if !confined() {
        return std::fs::create_dir_all(path);
    }
    if is_dir(path) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        create_dir_all(parent)?;
    }
    let (dir, rel) = under(path)?;
    // SAFETY: a held descriptor and a NUL-terminated path.
    match check(unsafe { libc::mkdirat(dir, rel.as_ptr(), 0o700) }) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => Err(e),
        _ => Ok(()),
    }
}

fn stat(path: &Path) -> io::Result<libc::stat> {
    let (dir, rel) = under(path)?;
    let mut st = std::mem::MaybeUninit::<libc::stat>::zeroed();
    // SAFETY: a held descriptor, a NUL-terminated path, and room for the answer.
    check(unsafe { libc::fstatat(dir, rel.as_ptr(), st.as_mut_ptr(), 0) })?;
    Ok(unsafe { st.assume_init() })
}

/// Whether `path` is a directory.
pub fn is_dir(path: &Path) -> bool {
    if !confined() {
        return path.is_dir();
    }
    stat(path).is_ok_and(|s| s.st_mode & libc::S_IFMT == libc::S_IFDIR)
}

/// Whether `path` is a regular file.
pub fn is_file(path: &Path) -> bool {
    if !confined() {
        return path.is_file();
    }
    stat(path).is_ok_and(|s| s.st_mode & libc::S_IFMT == libc::S_IFREG)
}

/// The names in the directory `path`, each with whether it is a directory.
pub fn read_dir(path: &Path) -> io::Result<Vec<(String, bool)>> {
    if !confined() {
        return Ok(std::fs::read_dir(path)?
            .flatten()
            .filter_map(|e| Some((e.file_name().into_string().ok()?, e.path().is_dir())))
            .collect());
    }
    let d = openat(path, libc::O_RDONLY | libc::O_DIRECTORY, 0)?;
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
        let (name, kind) = unsafe { (std::ffi::CStr::from_ptr((*e).d_name.as_ptr()), (*e).d_type) };
        let name = name.to_string_lossy().into_owned();
        if name == "." || name == ".." {
            continue;
        }
        let is_dir = kind == libc::DT_DIR || (kind == libc::DT_UNKNOWN && is_dir(&path.join(&name)));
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
    if !confined() {
        return Ok(File::open(path)?.into());
    }
    Ok(openat(path, libc::O_RDONLY | libc::O_DIRECTORY, 0)?.into())
}
