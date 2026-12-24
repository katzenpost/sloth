//! sloth's sandbox refuses what it should, on the systems it has one (src/sandbox.rs), and still
//! leaves what sloth needs. One test: the sandbox is for the whole process, so this file is a
//! process of its own.

use sloth::held;

#[test]
fn the_sandbox_refuses_what_sloth_does_not_need() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    #[allow(unused_mut)]
    let mut policy = sloth::sandbox::Policy { write: vec![state.clone()], ..Default::default() };

    // FreeBSD: a kpclientd-like Unix socket and a replica-like TCP port sloth may reach through
    // the connect helper, and a port it may not.
    #[cfg(target_os = "freebsd")]
    let (sock, tcp, other, _listeners) = {
        let sock = dir.path().join("kpclientd.sock");
        let u = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let t = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let o = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (tcp, other) = (t.local_addr().unwrap(), o.local_addr().unwrap());
        let allowed = sloth::connector::Allowed { unix: vec![sock.clone()], tcp: vec![tcp] };
        policy.helper = Some(sloth::connector::spawn(allowed).expect("the connect helper"));
        (sock, tcp, other, (u, t, o))
    };

    // Symlinks in sloth's own directory, to a file and a directory outside it, and to nothing.
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(dir.path().join("secret"), b"not sloth's").unwrap();
    std::os::unix::fs::symlink(dir.path().join("secret"), state.join("link")).unwrap();
    std::os::unix::fs::symlink(dir.path(), state.join("linkdir")).unwrap();
    std::os::unix::fs::symlink(dir.path().join("planted"), state.join("dangling")).unwrap();

    sloth::sandbox::enter(&policy).expect("the sandbox");

    // No symlink in sloth's own directories is followed, nor written through.
    assert!(held::read(&state.join("link")).is_err(), "a symlink was followed");
    assert!(!held::is_file(&state.join("link")), "a symlink was taken for a file");
    assert!(held::read(&state.join("linkdir/secret")).is_err(), "a symlinked directory was followed");
    assert!(held::create_new(&state.join("dangling")).is_err(), "a file was made through a symlink");
    assert!(!dir.path().join("planted").exists() || cfg!(target_os = "freebsd"), "a file was made through a symlink");
    assert!(held::create_dir_all(&state.join("linkdir/sub")).is_err(), "a directory was made through a symlink");

    // What it leaves: files in its directories, threads, Unix socket pairs.
    held::create_dir_all(&state.join("sub")).unwrap();
    {
        use std::io::Write;
        held::create_new(&state.join("sub/a")).unwrap().write_all(b"kept").unwrap();
    }
    assert_eq!(held::read(&state.join("sub/a")).unwrap(), b"kept");
    assert!(held::create_new(&state.join("sub/a")).is_err(), "a file was written over");
    let mut names = held::read_dir(&state).unwrap();
    names.sort();
    let want = [("dangling", false), ("link", false), ("linkdir", false), ("sub", true)];
    assert_eq!(names, want.map(|(n, d)| (n.to_string(), d)).to_vec(), "symlinks are not directories");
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
    #[cfg(target_os = "freebsd")]
    {
        // In capability mode: no path but beneath a held directory, no program.
        let mut mode = 0;
        // SAFETY: into a local.
        assert_eq!(unsafe { libc::cap_getmode(&mut mode) }, 0);
        assert_eq!(mode, 1, "not in capability mode");
        assert!(std::fs::read("/etc/passwd").is_err(), "a file was read by path");
        assert!(held::read(std::path::Path::new("/etc/passwd")).is_err(), "a file outside the held directories was read");
        assert!(held::read(&state.join("../../etc/passwd")).is_err(), "a held directory was left by ..");
        assert!(std::process::Command::new("/bin/sh").arg("-c").arg("true").status().is_err(), "a program ran");
        // The connect helper reaches kpclientd and the replica, and nothing else.
        std::os::unix::net::UnixStream::connect(&sock).expect("kpclientd's socket, through the helper");
        std::net::TcpStream::connect(tcp).expect("the replica's port, through the helper");
        let refused = std::net::TcpStream::connect(other).expect_err("a port sloth was not started to reach");
        assert_eq!(refused.kind(), std::io::ErrorKind::PermissionDenied, "{refused}");
        let refused = std::os::unix::net::UnixStream::connect(dir.path().join("other.sock"));
        assert!(refused.is_err(), "a socket sloth was not started to reach");
    }
}
