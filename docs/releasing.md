# Releasing

## Version numbers

sloth does not use semantic versioning. Every release bumps only the last number:
0.0.1, 0.0.2, 0.0.3, … The release's version is plain, `X.Y.Z`: in `Cargo.toml`, the packages,
the files of the release and its title, "sloth X.Y.Z".

Its tag is made with [git-bolt](https://github.com/servil-software-factory/git-bolt) (6.1.0 or
newer) and has a digest in its name: `vX.Y.Z+b3-<digest>`, for example
`v0.0.1+b3-j5r3m7wp5jq8d2vsqm7k23bmbx37yqdkhh48dkr4n7x9atvzvr31`. The digest is a BLAKE3 hash
of the tagged commit's files and its whole history. Git names a commit by a hash too, but
whoever controls the repository can move a tag to another commit, and nothing in Git ties the
name `v0.0.1` to what it tags. Anyone who has the full name from somewhere the repository's
owners cannot change can check that their clone has exactly what was released, with no key.
This repository's objects are SHA-256; the digest is a second, independent hash over them.

## Cutting a release

You need git-bolt and a key Git signs with (`user.signingKey`, and `gpg.format` for SSH keys):
`cargo install git-bolt --locked`, or a release binary from git-bolt's releases page, checked
against its `.sha256`. git-bolt does not build on FreeBSD or HardenedBSD; there, run its Linux
binary under the Linux emulator (`linux64` module).

1. Bump the version:
   - `Cargo.toml`, and `Cargo.lock` with `cargo check`;
   - the README's version badge, its two "version X.Y.Z" lines and the file names in its
     Quick start;
   - a `## X.Y.Z` entry at the top of `CHANGELOG.md` saying what changed;
   - a `sloth (X.Y.Z-1) unstable; urgency=medium` entry at the top of `debian/changelog`
     (`dch -v X.Y.Z-1`, or by hand: its date is `date -R`);
   - `pkgver=X.Y.Z` and `pkgrel=1` in `packaging/arch/PKGBUILD`, with `_digest=` empty and
     `sha256sums=('SKIP')` (the tag and its tarball do not exist yet);
   - `DISTVERSION=	X.Y.Z` in `packaging/freebsd/Makefile`, and its crates and `distinfo`
     (below);
   - `V =	X.Y.Z` in `packaging/openbsd/Makefile` and `DISTNAME=	sloth-X.Y.Z` in
     `packaging/netbsd/Makefile`, then `packaging/update-ports.sh` (below);
   - `BOLT_DIGEST` empty in all three ports' Makefiles.

   The Nix flake takes its version from `Cargo.toml`. The digest cannot be written into the
   tree before the tag: it covers the tree.
2. Open a pull request "Release X.Y.Z" and merge it.
3. Tag the merge, signed, on an up-to-date main, in a full clone (not `--depth`: the digest
   covers the whole history):

   ```sh
   git switch main && git pull --ff-only
   git bolt tag vX.Y.Z --digest-name
   ```

   It prints the tag's full name, `vX.Y.Z+b3-<digest>`. The tag's message has the digests
   too (`Bolt-Tree:`, `Bolt-Commit:`), so the signature covers them. Check it before pushing:

   ```sh
   git bolt verify tag vX.Y.Z+b3-<digest>   # the signature and the digests
   git bolt check vX.Y.Z+b3-<digest>        # "compared: its name, ...: right"
   ```

4. Push the tag: `git push origin vX.Y.Z+b3-<digest>`. Push no plain `vX.Y.Z` tag: the
   release is the digest-named one.
5. The tag runs `.github/workflows/release.yml`. Its first jobs must pass before anything is
   built:
   - **pins**: `git bolt verify pins` checks every action the workflows use against
     `.bolt/pins.lock` (below);
   - **version**: the tag's name must be `vX.Y.Z+b3-<digest>`, `git bolt check` on the tag in
     a full fetch of it must compare the digest in its name and find it right, and
     `Cargo.toml`, `CHANGELOG.md`, `debian/changelog`, the PKGBUILD and the FreeBSD, OpenBSD
     and NetBSD ports must all name X.Y.Z.

   Then it runs the tests and the package builds, and publishes the GitHub release of the tag,
   titled "sloth X.Y.Z", with the changelog entry as its notes and:
   - `sloth-X.Y.Z-linux-x86_64.tar.gz`: the binary, built on `ubuntu-24.04`;
   - `sloth-X.Y.Z.tar.gz`: the source, `git archive` of the tag;
   - `sloth_X.Y.Z-1_amd64.deb`: for Debian 13 (trixie), built in a `debian:trixie` container;
   - `sloth-X.Y.Z-1-x86_64.pkg.tar.zst`: for Arch, built with `makepkg` in `archlinux:latest`;
   - `sloth-X.Y.Z.pkg`: for FreeBSD 15 and HardenedBSD 15 amd64, the port built in a FreeBSD
     15.2 VM;
   - `sloth-X.Y.Z.tgz`: for OpenBSD 8.0 amd64, the port built in a VM (`pkg_add` takes it only
     under the name the ports tree gave it);
   - `sloth-X.Y.Z-netbsd-11.1-amd64.tgz`: for NetBSD 11.1 amd64, the pkgsrc package built in a
     VM;
   - `SHA256SUMS` of them all.

   The release's URL has the full tag name in it:
   `https://github.com/katzenpost/sloth/releases/tag/vX.Y.Z+b3-<digest>`. Check the page.
6. Publish the full tag name outside GitHub, where somebody who takes over the repository or
   the GitHub account cannot change it: in the release's announcement (the Katzenpost
   website, its mailing list, a post from the project's accounts), with the release's
   `SHA256SUMS` line for `sloth-X.Y.Z.tar.gz`. Announce the name exactly, all of it: it is
   what users check against. The release notes on GitHub can carry it as well, but they are
   not the place users should trust for it.
7. Pin the release, in a pull request:
   - `BOLT_DIGEST=` the digest (the part after `+b3-`) in `packaging/freebsd/Makefile`,
     `packaging/openbsd/Makefile` and `packaging/netbsd/Makefile`, and `_digest=` in the
     PKGBUILD: their download URLs are the release's;
   - the PKGBUILD's `sha256sums`: the `sloth-X.Y.Z.tar.gz` line of the release's `SHA256SUMS`;
   - the port's `distinfo`: `make makesum` in `packaging/freebsd`, which fetches the
     release's `sloth-X.Y.Z.tar.gz`;
   - the OpenBSD and NetBSD `distinfo`: `packaging/update-ports.sh`, with the cached
     pre-tag `sloth-X.Y.Z.tar.gz` removed from its cache first.

Tag only after step 2: the workflow publishes nothing if a version above does not name the tag's.
If the release workflow fails, fix it on main and tag the fixed commit: its digest, and so the
tag's name, is new. Delete a pushed tag only if nothing was published from it, and never move one.

## Verifying a release

What users run, with git-bolt 6.1.0 or newer, given the full tag name from the announcement:

```sh
git clone https://github.com/katzenpost/sloth && cd sloth
git bolt check vX.Y.Z+b3-<digest>
```

`compared: its name, Bolt-Tree, Bolt-Commit: right` means the clone has the files and the
whole history that the announced name states. Any other answer, or an error, means it does not:
see git-bolt's
[After an alarm](https://github.com/servil-software-factory/git-bolt/blob/main/SECURITY.md#after-an-alarm).
`git bolt check` needs no key and no trust in GitHub, only in where the name came from.

Those who have the maintainer's signing key (in Git's `gpg` keyring, or for SSH in
`gpg.ssh.allowedSignersFile`) can also check who made the tag:

```sh
git bolt verify tag vX.Y.Z+b3-<digest>
```

It checks the tag's signature and that the digests in its message are the commit's.
`git bolt verify checkout` then checks that the files on disk are the commit's, byte for byte.

A binary or package from the release is checked against `SHA256SUMS` (`sha256sum -c
SHA256SUMS --ignore-missing`); `SHA256SUMS` is on the same release page, so compare its line for
`sloth-X.Y.Z.tar.gz` with the one in the announcement, or build from the checked clone.

## Pinned actions

Every action the workflows use is pinned to a commit ID (`uses: owner/name@<sha1> # vN`), and
`.bolt/pins.lock` has a BLAKE3 digest of each one's files, made with `git bolt lock`.
`.github/workflows/pins.yml` runs `git bolt verify pins` on every pull request and push, and the
release's jobs all wait for it. It fetches each action and fails if one is not in the lockfile
(exit 1) or has other files than when it was locked (exit 2: do not let the action run until
you know why). It clones this repository with `git fetch`, not with `actions/checkout`, which is
one of the actions it checks.

When you add an action or move a pin: read what changed in the action, then run `git bolt lock`
and commit `.bolt/pins.lock` with the workflow change. Review both in the pull request: whoever
can change them can change what is checked. The check covers the actions' repositories, not
what GitHub's runner downloads.

The release and pins workflows install git-bolt with `scripts/install-git-bolt.sh`: its 6.1.0
Linux binary, checked against the sha256 written in the script. To move to a newer git-bolt,
change the tag and the sha256 there (from that release's `.sha256` file).

## What the release has, and what it does not

- The Linux binary links the system's ALSA (`libasound2`) and glibc, so it runs on Ubuntu 24.04
  or newer, not on older or musl systems.
- The Debian package is for Debian 13. Its build uses rustup's stable Rust, not Debian's (1.85,
  older than the 1.89 sloth needs), so it is not a package Debian itself could build.
- The Arch package is x86_64 only: Arch has no official arm64 image. The PKGBUILD itself also
  says `aarch64`, for building on Arch Linux ARM.
- Nix needs no release asset: `nix run 'github:katzenpost/sloth/vX.Y.Z+b3-<digest>'` builds the tag.
- The FreeBSD package is built on FreeBSD 15.2 amd64 against that quarter's packages; it
  runs on FreeBSD and HardenedBSD 15.
- The OpenBSD and NetBSD packages are built from `packaging/openbsd` and `packaging/netbsd` in
  OpenBSD 8.0 and NetBSD 11.1 amd64 VMs, and each is for that release only: the OpenBSD one
  names the exact library versions it was linked to. Neither is signed, so OpenBSD needs
  `pkg_add -D unsigned`; check them against `SHA256SUMS`. The NetBSD one needs `alsa-lib`
  installed first (`pkgin install alsa-lib`). sloth has Reticulum on NetBSD, and not on
  OpenBSD, where `Cargo.toml` leaves it out.
- The builds are not checked to be reproducible byte for byte.
- Every git dependency is pinned to a commit, in `Cargo.toml` and `Cargo.lock`, and `cpal-bsd`
  is a path dependency in this tree, so a tag always builds the same sources. Keep it so: give a
  new git dependency a `rev`, never a `branch`. Two of them are fetched at build time from hosts
  outside GitHub's katzenpost organisation: RustAudio's cpal (on GitHub) and the Rust Reticulum
  from `git.emcomm.cc`; if that host is down, a build without a cargo cache fails.

## CI

- `.github/workflows/ci.yml` runs `cargo build --locked` and `cargo test --locked` on
  `ubuntu-24.04` for every pull request and every push to main. The tests that need a live
  mixnet or hushphone are `#[ignore]`d and do not run there.
- `.github/workflows/packages.yml` builds the `.deb`, the Arch package, the FreeBSD,
  OpenBSD and NetBSD ports and the Nix flake on the same events, installs each and runs
  `sloth --help` and `sloth --list-themes` from it. The packages are not tested beyond that;
  the tests run in `ci.yml`.
- Every one of those builds, and the release's Linux binary, then runs
  `packaging/check-hardening.sh` on the binary it installed (see below).
- `.github/workflows/pins.yml` checks the pinned actions against `.bolt/pins.lock` on the
  same events (above).

## Hardening

Every build of sloth, the release binary and each package, is hardened the same way:

- **Rust**: `build.rs` links the binary with `-z relro -z now -z noexecstack` on Linux and the
  BSDs: full RELRO with BIND_NOW, and a non-executable stack. PIE is rustc's default there.
- **C** (highctidh, through the `cc` crate): `.cargo/config.toml` sets `HOST_CFLAGS` and
  `TARGET_CFLAGS` to `-fstack-protector-strong -D_FORTIFY_SOURCE=2 -fPIE
  -fstack-clash-protection`. OpenBSD's libc ignores `_FORTIFY_SOURCE`.

Neither is in `RUSTFLAGS`, `CFLAGS` or `build.rustflags`, on purpose. Debian's `rules`, makepkg
and the FreeBSD, OpenBSD and NetBSD frameworks set `RUSTFLAGS`, which replaces any
`build.rustflags`, and `CFLAGS`, which would hide an `[env] CFLAGS`. A build script's link
arguments survive any `RUSTFLAGS`, and cc adds `HOST_CFLAGS` to `CFLAGS` rather than replacing
it. No packager sets `HOST_CFLAGS`.

`packaging/check-hardening.sh -b BUILD_DIR BINARY` checks this rather than assuming it. It fails
unless:
- the binary is ET_DYN with an interpreter (PIE), with GNU_RELRO and BIND_NOW;
- its GNU_STACK is not executable;
- it calls the stack protector;
- highctidh's build script output under BUILD_DIR shows cc read every one of those CFLAGS.

OpenBSD's sloth has no C built through cc: highctidh comes with the Reticulum, which OpenBSD's
leaves out. So its job passes `-n`, and only the binary's PIE, RELRO, BIND_NOW and stack are
checked there.

Every CI package job runs it, and the Nix build runs its `-b` half in `postBuild`. If you
change how a package builds, keep that check passing.

This repository's git objects are SHA-256, which `actions/checkout` cannot fetch, so the
workflows check out with a plain `git fetch` of `$GITHUB_REF` instead. For the same reason CI
builds the flake as `path:.`: Nix's git fetcher does not read SHA-256 repositories.

## The FreeBSD port

`packaging/freebsd` is a port kept here, not in the ports tree. It builds the release's source
tarball with `USES=cargo`. Whenever `Cargo.lock` changes, and at least at each release, refresh
its crates in a FreeBSD ports tree:

```sh
cd packaging/freebsd
make makesum                  # fetches the source tarball (once the tag exists) and the crates
make cargo-crates | sed -n '/^CARGO_CRATES=/,$p' | grep -v git.emcomm.cc > Makefile.crates.new
```

Put the comment line back at the top of `Makefile.crates.new`, move it over `Makefile.crates`,
and run `make makesum` again. Before a tag, build the source tarball with
`git archive --format=tar.gz --prefix=sloth-X.Y.Z/ -o $(make -V DISTDIR)/sloth-X.Y.Z.tar.gz HEAD`
so that `make makesum` has something to fetch.

`USES=cargo` cannot fetch from `git.emcomm.cc`, so the Rust Reticulum's crates are left out of
`Makefile.crates`. The Makefile fetches that repository's archive at `RETICULUM_COMMIT` and
patches the crates in, the same way `USES=cargo` does for git sources on GitHub. When
`Cargo.lock` moves the Reticulum to another rev, set `RETICULUM_COMMIT` to it, and when it gains
or loses a crate, update `RETICULUM_CRATES`.

Three more things in the Makefile keep the port building the same sloth as `cargo build`,
offline:

- It removes `interop/` after extracting: `interop/hushphone/Cargo.toml` has its own
  `[patch.crates-io] cpal`, which `USES=cargo` would otherwise apply to sloth too, replacing
  `cpal-bsd` (and its OSS host) with RustAudio's cpal.
- It gives the extracted RustAudio cpal the version `0.17.3+upstream`. `cpal-bsd` is cpal
  0.17.3 wrapping RustAudio's cpal 0.17.3 from git; once `USES=cargo` turns that git source
  into a path, cargo cannot tell the two apart.
- It builds with `files/Cargo.lock`, which `packaging/update-ports.sh` writes (run it too when
  `Cargo.lock` changes): sloth's `Cargo.lock` with every git package made a path package, as
  the patches make them. With sloth's own, cargo fetches every git source from the network,
  patched or not, and so does a full `cargo update`; `CARGO_UPDATE_ARGS=--workspace` keeps
  `USES=cargo`'s from updating anything.

## The OpenBSD and NetBSD ports

`packaging/openbsd` is an OpenBSD port (`MODULES=devel/cargo`) and `packaging/netbsd` a pkgsrc
package (`lang/rust/cargo.mk`), both kept here and building the release's source tarball.
Neither framework fetches git dependencies, so `packaging/update-ports.sh` writes, from
`Cargo.lock`:

- `openbsd/crates.inc` (what `make modcargo-gen-crates` prints) and `netbsd/cargo-depends.mk`
  (what `make print-cargo-depends` prints, less its git crates), the crates.io crates;
- `openbsd/git.inc` and the end of `netbsd/cargo-depends.mk`: an archive of each git source;
- `files/git-patches.toml` in each: a `[patch]` for every git crate, pointing at its directory
  in the extracted archive, which the Makefiles append to `Cargo.toml`;
- `files/Cargo.lock` in each, and in `packaging/freebsd`: see above;
- both `distinfo` files.

Run it whenever `Cargo.lock` changes, and at each release:

```sh
packaging/update-ports.sh            # caches what it fetches in ~/.cache/sloth-ports
```

It needs only `curl`, `openssl` and `tar`, so it runs on any system, not only on OpenBSD or
NetBSD. Before the tag exists it uses `git archive HEAD` as the source tarball; after the
release, remove `sloth-X.Y.Z.tar.gz` from the cache and run it again to pin the real one. The
Makefiles give RustAudio's cpal the version `0.17.3+upstream`, as the FreeBSD port does; if
`Cargo.lock` moves cpal to another rev, set `CPAL_COMMIT` in both.

To build and install them:

```sh
# OpenBSD, with the ports tree in /usr/ports
cp -R packaging/openbsd /usr/ports/mystuff/net/sloth
cd /usr/ports/mystuff/net/sloth && make install

# NetBSD, with pkgsrc in /usr/pkgsrc
cp -R packaging/netbsd /usr/pkgsrc/chat/sloth
echo "ACCEPTABLE_LICENSES+= gnu-agpl-v3" >> /etc/mk.conf   # pkgsrc does not accept the AGPL by default
cd /usr/pkgsrc/chat/sloth && make install
```
