//! sloth's sandbox refuses what it should, on the systems it has one (src/sandbox.rs), and still
//! leaves what sloth needs. One test: the sandbox is for the whole process, so this file is a
//! process of its own.

#[test]
fn the_sandbox_refuses_what_sloth_does_not_need() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    sloth::sandbox::enter(&sloth::sandbox::Policy { write: vec![state.clone()], ..Default::default() }).expect("the sandbox");

    // What it leaves: files in its directories, threads, Unix sockets.
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("a"), b"kept").unwrap();
    std::fs::rename(state.join("a"), state.join("b")).unwrap();
    assert_eq!(std::fs::read(state.join("b")).unwrap(), b"kept");
    std::thread::spawn(|| 1 + 1).join().unwrap();
    let (a, _b) = std::os::unix::net::UnixStream::pair().unwrap();
    drop(a);

    if !sloth::sandbox::AVAILABLE {
        eprintln!("no sandbox on this system");
        return;
    }
    // What it refuses. On Linux the filter fails a refused call; OpenBSD's pledge kills the
    // process instead, so there only unveil's refusals, which fail, are tried.
    #[cfg(target_os = "linux")]
    {
        assert!(std::process::Command::new("/bin/sh").arg("-c").arg("true").status().is_err(), "a program ran");
        // The network, when the transport is not reached by it.
        assert!(std::net::TcpListener::bind("127.0.0.1:0").is_err(), "a TCP socket was made");
        // SAFETY: plain system calls.
        assert!(unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_RAW, 0) } < 0, "a netlink socket was made");
        assert!(unsafe { libc::socket(libc::AF_PACKET, libc::SOCK_RAW, 0) } < 0, "a packet socket was made");
        // fork(), as the C library makes it: clone without CLONE_THREAD.
        assert!(unsafe { libc::syscall(libc::SYS_clone, libc::SIGCHLD as libc::c_long, 0, 0, 0, 0) } < 0, "a process was made");
        assert!(unsafe { libc::syscall(libc::SYS_ptrace, libc::PTRACE_TRACEME, 0, 0, 0) } < 0, "ptrace was let through");
    }
    #[cfg(target_os = "openbsd")]
    {
        assert!(std::fs::read("/etc/passwd").is_err(), "a file outside the unveiled paths was read");
        assert!(std::fs::write(dir.path().join("outside"), b"x").is_err(), "a file outside the state was written");
    }
}
