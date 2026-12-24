# sloth's sandbox

Once sloth has set itself up, it locks itself down for the rest of the run, so that a bug in it
or in a library it uses (a picture decoder, the audio stack, the transport) can do less. The
code is `src/sandbox.rs`; `src/ui/mod.rs` calls it.

## What is open before the lockdown

sloth opens what needs broad access first, then enters the sandbox:

- the terminal: raw mode, the alternate screen, the kitty keyboard and picture protocols asked
  about;
- its log (`cache/sloth.log`), and standard output pointed at `/dev/null`;
- the passphrase file and the sealed state's key, unwrapped;
- the themes and `config.toml`;
- the client's thread, which has started reaching kpclientd or the replica.

Some things open later by their nature, and the sandbox leaves room for them rather than
breaking them:

- the state, written after every change;
- files received and files sent;
- the speaker and microphone, opened when a voucher or clip is played or heard;
- kpclientd or the replica again, after either goes away.

## Linux: seccomp

A seccomp filter, built with [seccompiler](https://github.com/rust-vmm/seccompiler) and applied
to every thread. seccompiler is Firecracker's filter compiler: pure Rust, with only `libc` as a
dependency, so the packages need no libseccomp. It reads x86_64's and aarch64's system call
tables, the architectures sloth is packaged for.

The filter allows a list of system calls (`ALWAYS` in `src/sandbox.rs`) and these with
conditions:

- `clone` only with `CLONE_THREAD`: threads, never processes;
- `ioctl`, but not `TIOCSTI` or `TIOCLINUX`, which type into the terminal;
- `prctl` only to name a thread;
- `socket` only for Unix sockets (kpclientd's, PulseAudio's, PipeWire's), plus IPv4 and IPv6
  when the transport is reached by TCP: not with `--memory`, `--sim` or a socket path;
- `socketpair` only for Unix sockets.

Anything else fails with `ENOSYS`: `execve`, `fork`, `ptrace`, `mount`, `bpf`, kernel keyrings,
raw and netlink sockets, and the rest. ENOSYS rather than EPERM so that `clone3`, whose flags a
filter cannot read, is refused in a way the C library answers by falling back to `clone`. The
filter does not look at paths: seccomp cannot. The AppArmor profile in the Debian package (see
`debian/sloth.apparmor`) can.

## OpenBSD: pledge and unveil

`unveil` leaves sloth:

- the state, cache and received-files directories: read, write, create;
- the home directory: read only, for files to send;
- kpclientd's socket, given a path;
- `/dev/tty`, `/etc/localtime` and `/usr/share/zoneinfo`;
- sndio's `/tmp/sndio`, `~/.sndio` and `/dev/audio0`;
- for TCP transports, `/etc/resolv.conf`, `/etc/hosts` and `/etc/services`.

Then it pledges `stdio rpath wpath cpath flock tty unix audio`, adding `inet dns` when the
transport is reached by TCP. A file outside the home directory cannot be sent.

## FreeBSD (and HardenedBSD): none yet

Capsicum was the plan: `cap_enter`, with `cap_rights_limit` on the descriptors kept. It cannot
be entered without breaking sloth. In capability mode every path lookup from the working
directory or the root fails with `ECAPMODE`. Traced on HardenedBSD 15 (`ktrace -t pn`, which
logs what capability mode would refuse) through a `--memory` session that creates a group, after
the point where sloth would lock down:

- `unlink`, `rename` and `openat(AT_FDCWD, …)` of `state/state.sealed.tmp` and
  `state/state.sealed`: pigeonhole_protocols writes the sealed state by path
  (`sealed_file::write_in_place`), and the state is written after every change;
- `openat(AT_FDCWD, "/dev/tty")`, 49 times in that session: crossterm reopens the terminal to
  learn its size for every draw;
- `openat(AT_FDCWD, "/etc/localtime")`: the time zone, read as messages are timed.

With `cap_enter` there, sloth stops at once: `sloth: Not permitted in capability mode (os error
94)`. The rest is as certain from the code, though the trace did not reach it:

- a new `connect(2)` to kpclientd or to the replica after either goes away;
- the speaker and microphone (cpal-bsd opens `/dev/dsp` as they are used);
- received files and files to send.

Capsicum would need these done through descriptors kept from before: the state written with
`openat`/`renameat` in a directory descriptor (a change to pigeonhole_protocols), the terminal's
size read from the descriptor sloth draws on, the time zone loaded first, and a helper outside
capability mode for connecting and for audio. That is work for a later release. Until then
sloth on FreeBSD has the hardened build and no sandbox.

## NetBSD: none

NetBSD has no interface for a process to confine itself the way seccomp, pledge or Capsicum do.
sloth on NetBSD has the hardened build and no sandbox.

## Tests

- `tests/sandbox.rs` enters the sandbox, checks that what sloth needs still works, and checks
  that what it refuses is refused.
- `tests/sim.rs`, two and three sloths chatting with pictures, files, sound and polls, runs in
  the sandbox: on Linux in `ci.yml`, and on OpenBSD through the port's `make test`.
- `scripts/smoke.sh` runs the real binary with `--memory` in a pseudo-terminal, twice; each run
  must draw the screen and quit cleanly. Every package job runs it.

CI's machines have no sound cards, so no test plays or records sound in the sandbox. ALSA's
system calls are in the Linux list (System V shared memory and semaphores for dmix, `memfd` and
Unix sockets for PipeWire and PulseAudio), but sound in the sandbox has not been tried yet on a
machine that has it.
