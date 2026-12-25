# sloth

A private group chat for the terminal.

[![License: AGPL-3.0-only](https://img.shields.io/badge/license-AGPL--3.0--only-blue)](LICENSE)
![Version 0.0.1](https://img.shields.io/badge/version-0.0.1-orange)
![Platforms: FreeBSD, Linux, NetBSD, OpenBSD](https://img.shields.io/badge/platforms-FreeBSD%20%7C%20Linux%20%7C%20NetBSD%20%7C%20OpenBSD-lightgrey)
![Rust 1.89+](https://img.shields.io/badge/rust-1.89%2B-informational)

![sloth: groups on the left, a conversation with a picture, a voice clip, a file and a poll](docs/screenshot.png)

## What it is

sloth is a group chat you run in a terminal. Messages travel over the
[Katzenpost](https://katzenpost.network) **mixnet**, a network that mixes everyone's traffic so
no one can see who talks to whom, or over a Reticulum mesh. Groups live in **Pigeonhole**,
encrypted storage on the mixnet, and you join one with a **voucher**, a short code a member
accepts.

## Quick start

Install a release from [Releases](https://github.com/katzenpost/sloth/releases):

```bash
sudo apt install ./sloth_0.0.1-1_amd64.deb                    # Debian 13 (trixie)
sudo pacman -U sloth-0.0.1-1-x86_64.pkg.tar.zst               # Arch
tar xzf sloth-0.0.1-linux-x86_64.tar.gz                       # other Linux (glibc, ALSA)
nix run github:katzenpost/sloth                               # Nix, or: nix profile install github:katzenpost/sloth
sudo pkg install alsa-lib && sudo pkg add sloth-0.0.1.pkg     # FreeBSD or HardenedBSD 15, amd64
doas pkg_add -D unsigned ./sloth-0.0.1.tgz                     # OpenBSD 8.0, amd64
pkgin install alsa-lib && pkg_add ./sloth-0.0.1-netbsd-11.1-amd64.tgz  # NetBSD 11.1, amd64, as root
```

The OpenBSD and NetBSD packages are not signed; check them against `SHA256SUMS`. Each
release's tag has a digest of its files and history in its name, `vX.Y.Z+b3-<digest>`, which
the announcement of the release gives in full: `git bolt check` on it, in a clone, checks that
you have the sources released (see [docs/releasing.md](docs/releasing.md#verifying-a-release)).

You can also build the packages yourself: `makepkg -si` in `packaging/arch/` on Arch, or
`make install` in `packaging/freebsd/` on FreeBSD. Nix users get a development shell with
`nix develop`. The OpenBSD port and NetBSD pkgsrc package, `packaging/openbsd/` and
`packaging/netbsd/`, build the same way: copy one into your ports tree or pkgsrc and
`make install` there (on NetBSD, add `ACCEPTABLE_LICENSES+= gnu-agpl-v3` to `/etc/mk.conf`
first; see [docs/releasing.md](docs/releasing.md)).

Or build it (Rust 1.89 or later; on Linux also the ALSA headers, e.g. `libasound2-dev`):

```bash
git clone https://github.com/katzenpost/sloth
cd sloth
cargo build --release
```

Run the Katzenpost client daemon, `kpclientd`, on the public namenlos mixnet. It is built from
[katzenpost](https://github.com/katzenpost/katzenpost) (`cmd/kpclientd`); its config is
`data/networks/namenlos/.generated/configs/client.toml` in
[katzenpost/kno](https://github.com/katzenpost/kno).

```bash
kpclientd -c client.toml &
target/release/sloth --daemon ADDRESS   # the [Listen] address in client.toml
```

On first start sloth asks for your name, the one other members see, and a passphrase that
locks your chats on disk. Then press `Ctrl+N` to make a group.

## Usage

### Connect

```bash
sloth                                   # mixnet, kpclientd at its default address @katzenpost
sloth --daemon /path/to/kpclientd.sock  # or a socket path, @name (Linux) or host:port
sloth --transport reticulum --replica 162.220.11.225:4242   # Reticulum mesh, namenlos's replica
sloth --memory                          # try it out: an in-memory network inside sloth
```

`sloth --help` lists every flag.

### Join a group

1. You press `Ctrl+O` and type the group's name. sloth shows your voucher as text and as a QR
   code; `y` copies it, `p` plays it as sound.
2. A member presses `Ctrl+A` and gives sloth your voucher: pasted, typed, heard (`Ctrl+L`), or
   the path of a picture of the QR code.
3. You are in. The group opens for you.

### Send things

- **Text**: type and press `Enter`.
- **Files and pictures**: `Ctrl+F`. Pictures are scaled down and their metadata is removed.
- **Voice clips**: hold `Ctrl+T` to talk, or press it once to start and again to send.
- **Polls**: `Ctrl+P`, then `Lunch? | Monday | Tuesday`. `Tab` switches between yes/no and
  yes/maybe/no. Members vote with `1`-`9`; the maker closes it with `c`.

### Keys

| Key | Does |
| --- | --- |
| `Tab` / `Shift+Tab` | move between groups, messages and the editor |
| `↑` `↓` (`k` `j`) | pick a group or a message |
| `Enter` | open the group; send; open the picked message's attachment |
| `Alt+Enter`, `Shift+Enter` | new line |
| `PgUp` / `PgDn` | scroll |
| `Esc` | leave the editor; close what is open |
| `Ctrl+N` / `Ctrl+O` / `Ctrl+A` | create a group / join one / add a member |
| `Ctrl+F` / `Ctrl+T` / `Ctrl+P` | send a file / talk / make a poll |
| `Space`, `Enter` | on a sound: play or stop; on a picture: show it large; on a file: save it |
| `s` | on a file: save it |
| `1`-`9`, `c` | on a poll: cycle your vote for an option; close it (if yours) |
| `r` / `Delete`, `L` | rename / leave the group (groups pane) |
| `F1`, `?` | help |
| `Ctrl+Q`, `Ctrl+C` | quit |

### Terminals

Pictures are drawn with the kitty graphics protocol, and holding `Ctrl+T` needs the kitty
keyboard protocol. [Ghostty](https://ghostty.org), kitty and WezTerm have both. Other terminals
get pictures in half blocks and press-to-start, press-to-send talking. `F1` shows what sloth
found.

### Themes

sloth draws in Tokyo Night unless told otherwise. Built in: `tokyo-night`, `classic` (sloth's
first look, in the terminal's own colours), `catppuccin-mocha`, `everforest-dark`,
`gruvbox-dark`, `kanagawa` and `nord`, their palettes copied from those projects.

```bash
sloth --list-themes
sloth --theme nord
```

Or in `~/.config/sloth/config.toml`:

```toml
theme = "gruvbox-dark"
transparent_background = true   # keep the terminal's own background
```

A theme is a TOML file: a `[palette]` of `#rrggbb` colours copied from anywhere, and `[roles]`
saying which colour each part of the screen takes (the files in `themes/` name every role). Your
own go in `~/.config/sloth/themes/NAME.toml`; one named like a built-in replaces it. Colours are
24-bit where `COLORTERM` is `truecolor` or `24bit`, the nearest of 256 otherwise, and none with
`NO_COLOR` set.

### Where things are kept

| What | Where | Flag |
| --- | --- | --- |
| Chats, sealed | `$XDG_DATA_HOME/sloth/state` (usually `~/.local/share/sloth/state`) | `--data DIR` |
| Their key, locked by your passphrase | `state.key` beside it | |
| Files you save | `~/sloth/received/` | `--files DIR` |
| Theme choice, your themes | `~/.config/sloth/config.toml`, `~/.config/sloth/themes/` | `--theme NAME` |

## How it works

Each group is a set of Pigeonhole streams, one per member, that the others read. sloth writes
and reads them through `kpclientd`, which sends every request across the mixnet, or through a
Pigeonhole replica on a Reticulum mesh. The group protocol is katzenqt1, from
[pigeonhole_protocols](https://github.com/katzenpost/pigeonhole_protocols); the same groups work
in [hushphone](https://github.com/katzenpost/hushphone) and katzenqt. See
[katzenpost.network](https://katzenpost.network) for the design.

## Security notes

- **On the mixnet**, the network hides who writes to and reads from which group.
- **On Reticulum**, traffic does not cross a mixnet: someone watching your link sees when you
  send and fetch.
- **On disk**, chats are always sealed. The key is wrapped by your passphrase (Argon2id,
  XChaCha20-Poly1305). Lose the passphrase and the chats are gone.
- **No read receipts of their own.** That you have read a message rides only in the next
  message you send, so staying quiet reveals nothing, even whether you are online.
- **Anyone you add** reads everything said in the group. Names are chosen by each member, not
  verified.
- **In a sandbox**, once it is up:
  - on Linux, a seccomp filter: no running programs, no new processes, only the sockets it
    needs;
  - on OpenBSD, `pledge` and `unveil`: only its own directories, and your home directory to
    read files to send from.
  - on FreeBSD and HardenedBSD, Capsicum: no file but in its own directories and your home
    directory, no connection but to its transport.
  - NetBSD has none. The Debian package also has an AppArmor profile. See
    [docs/sandbox.md](docs/sandbox.md).
- **Hardened builds**: PIE, full RELRO, a non-executable stack, and its C code built with stack
  protection and `_FORTIFY_SOURCE`.
- sloth is version 0.0.1. Do not rely on it where your safety depends on it.

## Building from source

```bash
cargo build --release
cargo test               # unit tests, plus sloths chatting over an in-memory network
```

Against a live mixnet, through a `kpclientd` (about ten minutes on namenlos):

```bash
SLOTH_LIVE_DAEMON=127.0.0.1:33000 cargo test --test sim live -- --ignored --nocapture
```

Offline, `scripts/local-mixnet.sh` runs a whole Katzenpost mixnet on 127.0.0.1 (needs a
katzenpost checkout, Go 1.26+, and about 1.2 GiB of memory):

```bash
export REPO=~/src/katzenpost NET=~/local-mixnet
scripts/local-mixnet.sh build
scripts/local-mixnet.sh config
scripts/local-mixnet.sh start && scripts/local-mixnet.sh wait
SLOTH_LIVE_DAEMON=127.0.0.1:33000 cargo test --test sim live -- --ignored --nocapture
scripts/local-mixnet.sh stop
```

Also:

- `scripts/interop-hushphone.sh`: sloth and hushphone join each other's groups, offline.
- `scripts/screenshot.sh [THEME [OUT.png]]`: redraws `docs/screenshot.png`, or draws the same
  screen in another theme (needs `rsvg-convert`).

## Status

Early: version 0.0.1. See [CHANGELOG.md](CHANGELOG.md) for what each release has.

- **FreeBSD**: built and tested; sound through OSS.
- **Linux**: built and tested in CI (Ubuntu 24.04), and packaged for Debian 13, Arch and Nix;
  not used in practice yet.
- **OpenBSD**: builds from its port in CI, without Reticulum; otherwise untested.
- **NetBSD**: builds from its pkgsrc package in CI; otherwise untested.

## License and links

AGPL-3.0-only. See [LICENSE](LICENSE).

- [Katzenpost](https://katzenpost.network): the mixnet
- [pigeonhole_protocols](https://github.com/katzenpost/pigeonhole_protocols): the group protocol
- [hushphone](https://github.com/katzenpost/hushphone): the same groups on a phone
