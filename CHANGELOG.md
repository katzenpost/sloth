# Changelog

Versions only ever bump their last number: 0.0.1, 0.0.2, 0.0.3, … See
[docs/releasing.md](docs/releasing.md).

## 0.0.1

The first release: a private group chat for the terminal, in the same katzenqt1 groups as
hushphone and katzenqt.

- **Transports**: the Katzenpost mixnet through `kpclientd` (`--daemon`: `@name`, a socket path
  or `host:port`), or a Reticulum mesh through a Pigeonhole replica (`--transport reticulum
  --replica HOST:PORT`; not on OpenBSD). `--memory` runs an in-memory network inside sloth to try
  it out.
- **Groups**: create (`Ctrl+N`), join (`Ctrl+O`), add a member (`Ctrl+A`), rename and leave. A
  joiner's voucher is shown as text and as a QR code, can be copied to the terminal's clipboard
  or played as sound; a member takes it pasted, typed, heard through the microphone (`Ctrl+L`),
  or from a picture of the QR code.
- **Messages**: text; files and pictures (`Ctrl+F`), pictures scaled down and stripped of their
  metadata; voice clips (`Ctrl+T`, Ogg Opus), hold to talk where the terminal has the kitty
  keyboard protocol, press to start and again to send elsewhere; polls (`Ctrl+P`), yes/no or
  yes/maybe/no, closed by their maker.
- **Read receipts** ride only in the next message you send, never on their own.
- **Pictures inline** with the kitty graphics protocol, in half blocks elsewhere.
- **Themes**: `tokyo-night` (default), `classic`, `catppuccin-mocha`, `everforest-dark`,
  `gruvbox-dark`, `kanagawa` and `nord`, plus your own TOML themes in `~/.config/sloth/themes/`;
  24-bit, 256 colours, or none with `NO_COLOR`.
- **Sealed state**: chats on disk are always encrypted, their key wrapped by your passphrase
  (Argon2id, XChaCha20-Poly1305); `--passphrase-file` reads it from a file.
- **Wire versions**: writes and mints katzenqt1 wire version 4 by default, 3 or 5 with
  `--wire-version`.
- **Platforms**: built and tested on FreeBSD (sound through OSS); built in CI on Linux, OpenBSD
  (without Reticulum) and NetBSD, otherwise untested. Rust 1.89 or later.
- **Sandbox**: once it is up, sloth confines itself.
  - Linux: a seccomp filter (no programs, no processes, only the sockets it needs).
  - OpenBSD: `pledge` and `unveil` (its own directories; the home directory read-only, so
    files to send must be under it).
  - FreeBSD and HardenedBSD: Capsicum (held directories, the home directory read-only, a
    helper that connects only to the transport).
  - NetBSD: none. See `docs/sandbox.md`.
  - The Debian package also ships an AppArmor profile.
- **Hardened builds**: every binary and package is PIE, with full RELRO (BIND_NOW), a
  non-executable stack, and its C (highctidh) built with `-fstack-protector-strong`,
  `-D_FORTIFY_SOURCE=2` and `-fstack-clash-protection`, checked in CI.
- **Packages**: a Linux x86_64 binary, a Debian 13 `.deb`, an Arch package and FreeBSD 15,
  OpenBSD 8.0 and NetBSD 11.1 amd64 packages with each release; a Nix flake; the FreeBSD and
  OpenBSD ports and the NetBSD pkgsrc package to build yourself.
- **Verifiable releases**: each release is tagged with git-bolt, `vX.Y.Z+b3-<digest>`, a
  BLAKE3 digest of its files and whole history in the tag's name; `git bolt check` on the
  announced name checks a clone against it. The release workflow checks it too, and checks the
  pinned GitHub Actions against `.bolt/pins.lock`.

Not safe to rely on where your safety depends on it.
