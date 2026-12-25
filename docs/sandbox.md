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

## Symlinks in sloth's own directories

On every system, sandbox or not, sloth holds its own directories open (the state, its cache,
the files directory with `received/`). It reaches what is in them through those descriptors,
one path component at a time, each opened with `O_NOFOLLOW` (`src/held.rs`). A symlink
anywhere in such a path is refused rather than followed or written through, so nothing put in
sloth's directories can point it elsewhere; sloth itself makes no symlinks. Files picked to send
from the home directory are the user's own choice, and a symlink to one is followed.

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

Then it pledges `stdio rpath wpath cpath fattr flock tty unix audio`, adding `inet dns` when the
transport is reached by TCP. A file outside the home directory cannot be sent.

No promise allows `mlock` or `munlock`. memsec, which pigeonhole_protocols and rustic_audio
keep secrets in, locks memory as it allocates and unlocks it as it frees. A pledged process that
makes either call is killed: sloth was, as it quit (`PLDG munlock`, then SIGABRT, in CI's
ktrace). So sloth defines the two C symbols itself on OpenBSD. Before the pledge they are
libc's. After it, `mlock` fails with EPERM, which memsec takes as memory not locked, and
`munlock` does nothing. Keeping secrets out of swap is then left to OpenBSD, which encrypts
swap by default.

## FreeBSD (and HardenedBSD): Capsicum

In capability mode (`cap_enter`) the kernel reaches no file by path, from the working
directory or the root, and refuses `connect(2)`. Only descriptors held from before reach
anything, each limited with `cap_rights_limit` to what it is for. sloth sets up first:

- **Directories**, held open (`src/held.rs`): the state, cache and received-files
  directories (look up, read, write, create, rename, unlink, sync, lock) and the home
  directory (look up and read, for files to send). sloth reaches its files through them with
  `openat` and its kin, and the kernel keeps every lookup beneath them, `..` included. A file
  outside the home directory cannot be sent.
- **The terminal**: the descriptor sloth draws on, standard input, and the saved standard
  output and error (read, write, poll, ioctl). crossterm asks the terminal's size by
  opening `/dev/tty` on every call, so sloth's ratatui backend asks it of the descriptor it
  draws on (TIOCGWINSZ). crossterm's key reader and the keyboard and picture queries start
  before the lockdown. A resize still makes crossterm try `/dev/tty`; sloth lets that
  error pass, and the next frame takes the new size from its own descriptor.
- **Standard output and error** while the screen is up: `/dev/null` and the log, written
  only.
- **The sound device**: cpal-bsd opens `/dev/dsp` once to play and once to record, and each
  stream uses a duplicate (read, write, ioctl). Where sound channels are not shared
  (`hw.snd.maxautovchans=0`), sloth then holds the device for its whole run.
- **The time zone**: chrono reads `/etc/localtime` itself, per thread. sloth sets `TZ` to the
  rule at its end, which chrono reads without opening anything. Times follow the zone's
  current rule, not its history.
- **The voice engine**, made before the lockdown: it makes its cache directory by path.
- **Connecting**: a helper process (`src/connector.rs`), forked at the start while sloth
  has one thread and no secret. sloth defines the C symbol `connect`, so the Rust code in it
  (the thin client, the Rust Reticulum, tokio) calls sloth's in place of libc's. In
  capability mode it sends the socket and the address to the helper over a socket pair
  (SCM_RIGHTS). The helper connects it if the address is the one sloth was started to
  reach (kpclientd's socket path, or the daemon's or replica's address), and answers with
  the error. Reconnecting after kpclientd or the replica goes away works the same way.
  A helper of sloth's own rather than Casper's `cap_net`: a few hundred lines of Rust,
  with no C library to bind, that answers for Unix sockets as well as TCP and connects to
  nothing else.
- **Host names**, resolved once at the start: there is no DNS in capability mode. If the
  name will not resolve then, sloth says so and stops; an address that changes later is not
  followed.
- **The sealed state**: the client opens the state directory once, before the lockdown, and
  pigeonhole_protocols reaches every file of the state through it (`StateDir`: `openat`,
  `renameat`, `unlinkat`, `fstatat`, `mkdirat`, `fsync`, `flock` on its descriptor).

Then `cap_enter`.

### The terminal libraries in capability mode

What capability mode refuses in the terminal libraries, at the versions in `Cargo.lock`, and how
sloth handles each.

**crossterm 0.29.0**

- `terminal::window_size()` (`src/terminal/sys/unix.rs:70`) opens `/dev/tty` on every call,
  then falls back to standard output. `terminal::size()` (`:100`) calls it and then runs `tput`
  (`:274`). Through ratatui's `CrosstermBackend::size()` this happens on every frame. sloth's
  own backend answers the size from the descriptor it draws on.
- The event source's SIGWINCH handler (`src/event/source/unix/mio.rs:131`) calls
  `terminal::size()` on every resize. It fails in capability mode; sloth lets that one error
  pass, and the next frame takes the new size its own way.
- `tty_fd()` (`src/terminal/sys/file_descriptor.rs:124`) opens `/dev/tty` only when standard
  input is not a terminal. It serves raw mode and the event source, which start before the
  lockdown and then use the descriptor they got.
- `supports_keyboard_enhancement()` (`src/terminal/sys/unix.rs:233`) writes its query to
  `/dev/tty`, once, before the lockdown.
- `cursor::position()` (`src/cursor/sys/unix.rs:17`) asks through standard output. ratatui
  asks it only for inline viewports, and sloth's is fullscreen.
- The SIGWINCH pipe is a socket pair made when the event source starts. The rest is reads and
  writes on descriptors already open, `tcgetattr`/`tcsetattr`, and environment variables.

**ratatui 0.30.2** (ratatui-core 0.1.2, ratatui-widgets 0.3.2, ratatui-crossterm 0.1.2,
ratatui-macros 0.7.2)

- Nothing of its own. ratatui-crossterm's backend reaches crossterm's `terminal::size()`,
  `window_size()` (`src/lib.rs:337`, `:342`) and `cursor::position()` (`:302`). The first two
  are what sloth's backend replaces; the cursor is asked only for inline viewports
  (ratatui-core `src/terminal/buffers.rs:148`, `inline.rs:396`).

**ratatui-image 12.0.0** (`crossterm` feature, no defaults)

- `Picker::from_query_stdio()` writes its query to standard output and reads the answer from
  standard input (`src/picker.rs:539`), and inside tmux runs `tmux set -p allow-passthrough on`
  (`:344`). sloth calls it once, before the lockdown.
- Kitty pictures can go through a named POSIX shared-memory object (`shm_open`,
  `src/protocol/kitty.rs:272`, `:304`), which capability mode refuses. That happens only when the
  picker was asked to probe for it (`QueryStdioOptions::kitty_shared_memory_object`), which
  sloth does not ask. Its pictures go inline, base64, on the terminal (`transmit_base64`).
- `QueryStdioOptions::stdio_dev_tty()` (`src/picker/cap_parser.rs:122`) opens `/dev/tty`, but
  only when a caller asks for it; sloth does not.

**ratatui-textarea 0.9.5**

- Nothing: it turns key events into text in memory, with no files, terminal or sockets.

None of the four needs a change to work in capability mode.

## NetBSD: none

NetBSD has no interface for a process to confine itself the way seccomp, pledge or Capsicum do.
sloth on NetBSD has the hardened build and no sandbox.

## Tests

- `tests/sandbox.rs` enters the sandbox, checks that what sloth needs still works, and checks
  that what it refuses is refused. On FreeBSD that is capability mode itself: files beneath
  the held directories and not elsewhere, `..` kept beneath, no program run, and the connect
  helper reaching an allowed Unix socket and TCP port and refusing others.
- `tests/sim.rs`, two and three sloths chatting with pictures, files, sound and polls, runs in
  the sandbox: on Linux in `ci.yml`, and on OpenBSD and FreeBSD through the ports' `make test`.
- `scripts/smoke.sh` runs the real binary with `--memory` in a pseudo-terminal, twice; each run
  must draw the screen and quit cleanly. Every package job runs it.

CI's machines have no sound cards, so no test plays or records sound in the sandbox. ALSA's
system calls are in the Linux list (System V shared memory and semaphores for dmix, `memfd` and
Unix sockets for PipeWire and PulseAudio), but sound in the sandbox has not been tried yet on a
machine that has it.
