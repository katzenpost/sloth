//! The sandbox sloth runs in once it has set itself up: what it may do from then on.
//!
//! sloth opens what needs broad access first: the terminal (raw, the alternate screen, the
//! picture protocol asked for), its log, the sealed state's key, the themes; and the client has
//! started reaching its transport. Then `enter` locks it down for the rest of the run:
//!
//! - **Linux**: a seccomp filter (seccompiler) that allows only the system calls sloth, its
//!   libraries and ALSA need. It has no `execve`, no new processes (`clone` only with
//!   `CLONE_THREAD`; `clone3`, whose flags a filter cannot read, is refused so that the C library
//!   falls back to `clone`), no `ptrace`, no mounting, no BPF, no kernel keyrings, and no
//!   `TIOCSTI` or `TIOCLINUX` to type into the terminal. Sockets are Unix (kpclientd, PulseAudio,
//!   PipeWire) and, unless `--memory` or `--sim`, IPv4 and IPv6. Anything else fails with ENOSYS.
//! - **OpenBSD**: `unveil` to the state, cache and received-files directories (read, write,
//!   create), the home directory (read, for files to send), the terminal, sndio, time zones and
//!   the resolver's files; then `pledge("stdio rpath wpath cpath flock tty unix audio")`, plus
//!   `inet dns` when the transport is reached by TCP.
//! - **FreeBSD, NetBSD and the rest**: none. Capsicum's capability mode refuses every path
//!   lookup from the working directory or the root, and sloth's state is written by path by
//!   pigeonhole_protocols, crossterm reopens `/dev/tty` for every draw, the client dials
//!   kpclientd again whenever it goes, and audio devices open as they are used: see
//!   docs/sandbox.md. NetBSD has no comparable interface.

use std::path::PathBuf;

/// What the sandbox leaves sloth.
#[derive(Clone, Debug, Default)]
pub struct Policy {
    /// Directories sloth reads, writes and creates files in: the state, its cache, received files.
    pub write: Vec<PathBuf>,
    /// Directories or files it reads: the home directory, for files to send.
    pub read: Vec<PathBuf>,
    /// Unix sockets it connects to by path: kpclientd's, pigeonhole-sim's.
    pub sockets: Vec<PathBuf>,
    /// Whether it reaches its transport by TCP, so needs IPv4, IPv6 and DNS.
    pub inet: bool,
}

/// Whether this build of sloth has a sandbox on this system.
pub const AVAILABLE: bool = cfg!(any(
    all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")),
    target_os = "openbsd"
));

/// Lock the process down to `p`, for every thread it has and will have. It cannot be undone.
pub fn enter(p: &Policy) -> Result<(), String> {
    imp::enter(p)
}

#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
mod imp {
    use std::collections::BTreeMap;

    use seccompiler::{
        BpfProgram, SeccompAction, SeccompCmpArgLen as Len, SeccompCmpOp as Op, SeccompCondition as Cond,
        SeccompFilter, SeccompRule,
    };

    use super::Policy;

    /// System calls allowed whatever their arguments.
    const ALWAYS: &[libc::c_long] = &[
        // Memory, and the C library's and Rust's own housekeeping.
        libc::SYS_brk,
        libc::SYS_mmap,
        libc::SYS_munmap,
        libc::SYS_mremap,
        libc::SYS_mprotect,
        libc::SYS_madvise,
        libc::SYS_mlock,
        libc::SYS_munlock,
        libc::SYS_futex,
        libc::SYS_set_robust_list,
        libc::SYS_rseq,
        libc::SYS_sched_yield,
        libc::SYS_sched_getaffinity,
        libc::SYS_sched_getparam,
        libc::SYS_sched_getscheduler,
        libc::SYS_sched_setscheduler,
        libc::SYS_getpriority,
        libc::SYS_setpriority,
        libc::SYS_membarrier,
        libc::SYS_getrandom,
        libc::SYS_getpid,
        libc::SYS_gettid,
        libc::SYS_getuid,
        libc::SYS_geteuid,
        libc::SYS_getgid,
        libc::SYS_getegid,
        libc::SYS_getresuid,
        libc::SYS_getresgid,
        libc::SYS_uname,
        libc::SYS_prlimit64,
        libc::SYS_getrusage,
        libc::SYS_exit,
        libc::SYS_exit_group,
        libc::SYS_tgkill,
        libc::SYS_restart_syscall,
        // Signals: crossterm's SIGWINCH, Rust's stack-overflow handler.
        libc::SYS_rt_sigaction,
        libc::SYS_rt_sigprocmask,
        libc::SYS_rt_sigreturn,
        libc::SYS_sigaltstack,
        // Time.
        libc::SYS_clock_gettime,
        libc::SYS_clock_getres,
        libc::SYS_clock_nanosleep,
        libc::SYS_nanosleep,
        libc::SYS_gettimeofday,
        // Descriptors, and waiting on them: tokio, crossterm, mio.
        libc::SYS_read,
        libc::SYS_write,
        libc::SYS_readv,
        libc::SYS_writev,
        libc::SYS_pread64,
        libc::SYS_pwrite64,
        libc::SYS_close,
        libc::SYS_dup,
        libc::SYS_dup3,
        libc::SYS_fcntl,
        libc::SYS_pipe2,
        libc::SYS_eventfd2,
        libc::SYS_epoll_create1,
        libc::SYS_epoll_ctl,
        libc::SYS_epoll_pwait,
        libc::SYS_ppoll,
        libc::SYS_pselect6,
        libc::SYS_lseek,
        // Files: the sealed state, its cache, received files, files to send, ALSA's
        // configuration and plugins.
        libc::SYS_openat,
        libc::SYS_newfstatat,
        libc::SYS_fstat,
        libc::SYS_statx,
        libc::SYS_statfs,
        libc::SYS_fstatfs,
        libc::SYS_faccessat,
        libc::SYS_faccessat2,
        libc::SYS_readlinkat,
        libc::SYS_getdents64,
        libc::SYS_getcwd,
        libc::SYS_mkdirat,
        libc::SYS_unlinkat,
        libc::SYS_renameat,
        libc::SYS_renameat2,
        libc::SYS_fchmod,
        libc::SYS_fchmodat,
        libc::SYS_ftruncate,
        libc::SYS_fallocate,
        libc::SYS_fsync,
        libc::SYS_fdatasync,
        libc::SYS_flock,
        libc::SYS_utimensat,
        libc::SYS_memfd_create,
        // Sockets once made: kpclientd, the replica, PulseAudio and PipeWire.
        libc::SYS_connect,
        libc::SYS_getsockname,
        libc::SYS_getpeername,
        libc::SYS_getsockopt,
        libc::SYS_setsockopt,
        libc::SYS_sendto,
        libc::SYS_recvfrom,
        libc::SYS_sendmsg,
        libc::SYS_recvmsg,
        libc::SYS_sendmmsg,
        libc::SYS_recvmmsg,
        libc::SYS_shutdown,
        // ALSA's dmix and dsnoop share their buffer through System V memory and semaphores.
        libc::SYS_shmget,
        libc::SYS_shmat,
        libc::SYS_shmdt,
        libc::SYS_shmctl,
        libc::SYS_semget,
        libc::SYS_semop,
        libc::SYS_semtimedop,
        libc::SYS_semctl,
    ];

    /// The x86_64 forms that aarch64 has only as their *at or p* successors.
    #[cfg(target_arch = "x86_64")]
    const ALWAYS_X86_64: &[libc::c_long] = &[
        libc::SYS_open,
        libc::SYS_stat,
        libc::SYS_lstat,
        libc::SYS_access,
        libc::SYS_readlink,
        libc::SYS_rename,
        libc::SYS_unlink,
        libc::SYS_mkdir,
        libc::SYS_rmdir,
        libc::SYS_getdents,
        libc::SYS_dup2,
        libc::SYS_pipe,
        libc::SYS_poll,
        libc::SYS_select,
        libc::SYS_epoll_wait,
        libc::SYS_time,
        libc::SYS_arch_prctl,
    ];
    #[cfg(not(target_arch = "x86_64"))]
    const ALWAYS_X86_64: &[libc::c_long] = &[];

    fn cond(arg: u8, op: Op, value: u64) -> Result<Cond, String> {
        Cond::new(arg, Len::Dword, op, value).map_err(|e| e.to_string())
    }

    fn rule(conds: Vec<Cond>) -> Result<SeccompRule, String> {
        SeccompRule::new(conds).map_err(|e| e.to_string())
    }

    pub fn enter(p: &Policy) -> Result<(), String> {
        let mut rules: BTreeMap<i64, Vec<SeccompRule>> = BTreeMap::new();
        for &n in ALWAYS.iter().chain(ALWAYS_X86_64) {
            rules.insert(n, Vec::new());
        }
        // Threads, never processes.
        let thread = libc::CLONE_THREAD as u64;
        rules.insert(libc::SYS_clone, vec![rule(vec![Cond::new(0, Len::Qword, Op::MaskedEq(thread), thread).map_err(|e| e.to_string())?])?]);
        // The terminal's and the sound card's ioctls, but not typing into the terminal.
        rules.insert(
            libc::SYS_ioctl,
            vec![rule(vec![cond(1, Op::Ne, libc::TIOCSTI as u64)?, cond(1, Op::Ne, libc::TIOCLINUX as u64)?])?],
        );
        // Naming threads.
        rules.insert(
            libc::SYS_prctl,
            vec![rule(vec![cond(0, Op::Eq, libc::PR_SET_NAME as u64)?])?, rule(vec![cond(0, Op::Eq, libc::PR_GET_NAME as u64)?])?],
        );
        let mut families = vec![libc::AF_UNIX];
        if p.inet {
            families.extend([libc::AF_INET, libc::AF_INET6]);
        }
        let socket: Vec<SeccompRule> = families.iter().map(|&f| rule(vec![cond(0, Op::Eq, f as u64)?])).collect::<Result<_, _>>()?;
        rules.insert(libc::SYS_socket, socket);
        rules.insert(libc::SYS_socketpair, vec![rule(vec![cond(0, Op::Eq, libc::AF_UNIX as u64)?])?]);

        let arch = std::env::consts::ARCH.try_into().map_err(|e: seccompiler::BackendError| e.to_string())?;
        let filter = SeccompFilter::new(rules, SeccompAction::Errno(libc::ENOSYS as u32), SeccompAction::Allow, arch)
            .map_err(|e| e.to_string())?;
        let program: BpfProgram = filter.try_into().map_err(|e: seccompiler::BackendError| e.to_string())?;
        seccompiler::apply_filter_all_threads(&program).map_err(|e| format!("seccomp: {e}"))
    }
}

#[cfg(target_os = "openbsd")]
mod imp {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    use super::Policy;

    fn unveil(path: &Path, perms: &str) -> Result<(), String> {
        let c = CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        let p = CString::new(perms).expect("no NUL");
        // SAFETY: two NUL-terminated strings.
        if unsafe { libc::unveil(c.as_ptr(), p.as_ptr()) } == 0 {
            return Ok(());
        }
        let e = std::io::Error::last_os_error();
        // A path that is not there is left out: there is nothing in it to reach.
        if e.raw_os_error() == Some(libc::ENOENT) {
            return Ok(());
        }
        Err(format!("unveil {}: {e}", path.display()))
    }

    pub fn enter(p: &Policy) -> Result<(), String> {
        for d in &p.write {
            // Made now: unveil reaches into a directory only if it is there.
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
            unveil(d, "rwc")?;
        }
        for r in &p.read {
            unveil(r, "r")?;
        }
        for s in &p.sockets {
            unveil(s, "rw")?;
        }
        // The terminal, which crossterm opens again to learn its size; time zones; sndio: its
        // server's socket, its cookie, and the device it opens when there is no server.
        unveil(Path::new("/dev/tty"), "rw")?;
        unveil(Path::new("/etc/localtime"), "r")?;
        unveil(Path::new("/usr/share/zoneinfo"), "r")?;
        unveil(Path::new("/tmp/sndio"), "rw")?;
        if let Some(home) = dirs::home_dir() {
            unveil(&home.join(".sndio"), "rwc")?;
        }
        unveil(Path::new("/dev/audio0"), "rw")?;
        unveil(Path::new("/dev/audioctl0"), "rw")?;
        let mut promises = String::from("stdio rpath wpath cpath flock tty unix audio");
        if p.inet {
            unveil(Path::new("/etc/resolv.conf"), "r")?;
            unveil(Path::new("/etc/hosts"), "r")?;
            unveil(Path::new("/etc/services"), "r")?;
            promises.push_str(" inet dns");
        }
        // SAFETY: two NULs end the unveiling.
        if unsafe { libc::unveil(std::ptr::null(), std::ptr::null()) } != 0 {
            return Err(format!("unveil: {}", std::io::Error::last_os_error()));
        }
        let c = CString::new(promises).expect("no NUL");
        // SAFETY: a NUL-terminated string, and no promises for an exec, which there is none of.
        if unsafe { libc::pledge(c.as_ptr(), std::ptr::null()) } != 0 {
            return Err(format!("pledge: {}", std::io::Error::last_os_error()));
        }
        Ok(())
    }
}

#[cfg(not(any(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")), target_os = "openbsd")))]
mod imp {
    use super::Policy;

    pub fn enter(_: &Policy) -> Result<(), String> {
        Ok(())
    }
}
