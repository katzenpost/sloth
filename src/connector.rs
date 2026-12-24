//! Connecting from inside FreeBSD's capability mode, which refuses `connect(2)`: a helper
//! process, forked before sloth has any thread or secret, connects sockets for it.
//!
//! sloth's transports connect through libraries (the thin client, the Rust Reticulum, tokio),
//! and those connect again whenever kpclientd or the replica goes away. So `connect` itself is
//! answered here: sloth defines the C symbol, which the Rust code linked into it calls in place
//! of libc's. Outside capability mode it is the system call. In it, the socket and the address
//! go over a Unix socket pair to the helper (SCM_RIGHTS), which connects the socket, if the
//! address is one sloth was started to reach, and answers with the error, if any. A socket made
//! non-blocking stays so: the helper's `connect` returns EINPROGRESS and sloth waits as it would
//! have.
//!
//! Why a helper of our own rather than Casper's `cap_net`: it is these few hundred lines of Rust
//! with nothing to bind to, it answers for Unix sockets (kpclientd's) as well as TCP, and it
//! connects to nothing but the addresses sloth was started to reach, compared byte for byte.

use std::ffi::c_int;
use std::net::SocketAddr;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI32, Ordering};

/// What the helper may connect to.
#[derive(Clone, Debug, Default)]
pub struct Allowed {
    pub unix: Vec<PathBuf>,
    pub tcp: Vec<SocketAddr>,
}

/// The parent's end of the socket pair, once the helper runs.
static HELPER: AtomicI32 = AtomicI32::new(-1);
/// One request at a time on it.
static ONE: Mutex<()> = Mutex::new(());

/// connect(2), sys/syscall.h.
const SYS_CONNECT: c_int = 98;

/// The most a request carries: a sockaddr.
const MAX_ADDR: usize = 256;

fn errno() -> c_int {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO)
}

/// Fork the helper. Call while sloth has one thread and nothing secret in memory: the helper is
/// a copy of the process as it is now. Returns the descriptor sloth keeps to it.
pub fn spawn(allowed: Allowed) -> std::io::Result<c_int> {
    let mut sv = [0 as c_int; 2];
    // SAFETY: a socket pair into an array of two.
    if unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0, sv.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: fork with one thread; the child only runs `serve` and exits.
    match unsafe { libc::fork() } {
        -1 => Err(std::io::Error::last_os_error()),
        0 => {
            // SAFETY: the child's own descriptors.
            unsafe {
                libc::dup2(sv[1], 3);
                libc::closefrom(4);
                let null = libc::open(c"/dev/null".as_ptr(), libc::O_RDWR);
                for fd in 0..3 {
                    libc::dup2(null, fd);
                }
                if null > 3 {
                    libc::close(null);
                }
            }
            serve(3, &allowed);
            // SAFETY: leaving without running the parent's destructors or atexit handlers.
            unsafe { libc::_exit(0) }
        }
        _ => {
            // SAFETY: the child's end, which the parent does not use.
            unsafe { libc::close(sv[1]) };
            HELPER.store(sv[0], Ordering::Relaxed);
            Ok(sv[0])
        }
    }
}

/// Whether `addr` is one the helper may connect to.
fn allowed(allowed: &Allowed, addr: &[u8]) -> bool {
    if addr.len() < 2 {
        return false;
    }
    match c_int::from(addr[1]) {
        libc::AF_UNIX => {
            let path = &addr[2..];
            let path = &path[..path.iter().position(|&b| b == 0).unwrap_or(path.len())];
            allowed.unix.iter().any(|p| p.as_os_str().as_bytes() == path)
        }
        libc::AF_INET if addr.len() >= std::mem::size_of::<libc::sockaddr_in>() => {
            // SAFETY: as long as a sockaddr_in, read unaligned.
            let a: libc::sockaddr_in = unsafe { std::ptr::read_unaligned(addr.as_ptr().cast()) };
            let ip = std::net::Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr));
            allowed.tcp.contains(&SocketAddr::from((ip, u16::from_be(a.sin_port))))
        }
        libc::AF_INET6 if addr.len() >= std::mem::size_of::<libc::sockaddr_in6>() => {
            // SAFETY: as long as a sockaddr_in6, read unaligned.
            let a: libc::sockaddr_in6 = unsafe { std::ptr::read_unaligned(addr.as_ptr().cast()) };
            let ip = std::net::Ipv6Addr::from(a.sin6_addr.s6_addr);
            allowed.tcp.iter().any(|t| t.ip() == ip && t.port() == u16::from_be(a.sin6_port))
        }
        _ => false,
    }
}

/// The helper: answer requests on `fd` until sloth closes its end.
fn serve(fd: c_int, ok: &Allowed) {
    loop {
        let mut addr = [0u8; MAX_ADDR];
        let mut cmsg = [0u8; 64];
        let mut iov = libc::iovec { iov_base: addr.as_mut_ptr().cast(), iov_len: addr.len() };
        // SAFETY: a msghdr over the buffers above.
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = cmsg.as_mut_ptr().cast();
        msg.msg_controllen = cmsg.len() as _;
        // SAFETY: receiving into the msghdr's buffers.
        let n = unsafe { libc::recvmsg(fd, &mut msg, libc::MSG_CMSG_CLOEXEC) };
        if n <= 0 {
            return;
        }
        let mut sock = -1;
        // SAFETY: walking the control messages the kernel wrote.
        unsafe {
            let c = libc::CMSG_FIRSTHDR(&msg);
            if !c.is_null() && (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                sock = std::ptr::read_unaligned(libc::CMSG_DATA(c).cast::<c_int>());
            }
        }
        let answer: c_int = if sock < 0 {
            libc::EBADF
        } else if !allowed(ok, &addr[..n as usize]) {
            libc::EACCES
        } else {
            // SAFETY: connecting the socket sent, to the address sent with it.
            match unsafe { libc::syscall(SYS_CONNECT, sock, addr.as_ptr(), n as libc::socklen_t) } {
                0 => 0,
                _ => errno(),
            }
        };
        if sock >= 0 {
            // SAFETY: the helper's copy of the socket sent; sloth keeps its own.
            unsafe { libc::close(sock) };
        }
        // SAFETY: four bytes from a local.
        unsafe { libc::send(fd, (&answer as *const c_int).cast(), std::mem::size_of::<c_int>(), 0) };
    }
}

/// Ask the helper to connect `sock` to `addr`: the error it answers with, 0 for none.
fn ask(helper: c_int, sock: c_int, addr: &[u8]) -> c_int {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut cmsg = [0u8; 64];
    let mut iov = libc::iovec { iov_base: addr.as_ptr() as *mut _, iov_len: addr.len() };
    // SAFETY: a msghdr over `addr` and one SCM_RIGHTS control message holding `sock`.
    unsafe {
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = cmsg.as_mut_ptr().cast();
        msg.msg_controllen = libc::CMSG_SPACE(std::mem::size_of::<c_int>() as u32) as _;
        let c = libc::CMSG_FIRSTHDR(&msg);
        (*c).cmsg_level = libc::SOL_SOCKET;
        (*c).cmsg_type = libc::SCM_RIGHTS;
        (*c).cmsg_len = libc::CMSG_LEN(std::mem::size_of::<c_int>() as u32) as _;
        std::ptr::write_unaligned(libc::CMSG_DATA(c).cast::<c_int>(), sock);
        if libc::sendmsg(helper, &msg, 0) < 0 {
            return errno();
        }
        let mut answer: c_int = 0;
        if libc::recv(helper, (&mut answer as *mut c_int).cast(), std::mem::size_of::<c_int>(), 0)
            != std::mem::size_of::<c_int>() as isize
        {
            return libc::EIO;
        }
        answer
    }
}

/// `connect(2)` for all of sloth: see the module's documentation.
///
/// # Safety
///
/// As `connect(2)`: `addr` points at `len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect(sock: c_int, addr: *const libc::sockaddr, len: libc::socklen_t) -> c_int {
    let helper = HELPER.load(Ordering::Relaxed);
    if helper >= 0 && crate::held::confined() {
        if addr.is_null() || len as usize > MAX_ADDR {
            // SAFETY: errno is this thread's.
            unsafe { *libc::__error() = libc::EINVAL };
            return -1;
        }
        // SAFETY: the caller's `len` bytes at `addr`.
        let bytes = unsafe { std::slice::from_raw_parts(addr.cast::<u8>(), len as usize) };
        return match ask(helper, sock, bytes) {
            0 => 0,
            e => {
                // SAFETY: errno is this thread's.
                unsafe { *libc::__error() = e };
                -1
            }
        };
    }
    // SAFETY: the system call, with the caller's arguments.
    unsafe { libc::syscall(SYS_CONNECT, sock, addr, len) }
}
