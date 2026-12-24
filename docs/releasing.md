# Releasing

## Version numbers

sloth does not use semantic versioning. Every release bumps only the last number:
0.0.1, 0.0.2, 0.0.3, … The tag is the version with a `v`: `v0.0.1`.

## Cutting a release

1. Bump the version in `Cargo.toml` (and `Cargo.lock`, with `cargo check`), in the README's
   version badge and its two "version X.Y.Z" lines, and add a `## X.Y.Z` entry at the top of
   `CHANGELOG.md` saying what changed.
2. Open a pull request "Release X.Y.Z" and merge it.
3. On main: `git tag -a vX.Y.Z -m vX.Y.Z && git push origin vX.Y.Z`
4. The tag runs `.github/workflows/release.yml`: it checks that `Cargo.toml` names the tag's
   version and `CHANGELOG.md` has an entry for it, builds and tests, builds the Linux x86_64 release binary, and publishes a GitHub
   release with `sloth-X.Y.Z-linux-x86_64.tar.gz`, the source tarball
   `sloth-X.Y.Z.tar.gz` (`git archive` of the tag) and `SHA256SUMS`, with the changelog entry
   as its notes. Check the release page.

Tag only after step 2: the workflow publishes nothing if `Cargo.toml` or `CHANGELOG.md` does
not name the tag's version.

## What the release has, and what it does not

- The Linux binary is built on `ubuntu-24.04` with `cargo build --release --locked`; it links
  the system's ALSA (`libasound2`) and glibc, so it runs on that Ubuntu or newer, not on older or
  musl systems.
- There are no FreeBSD or OpenBSD binaries: GitHub has no runners for them. Build those from
  the source tarball, `cargo build --release --locked`.
- The build is not checked to be reproducible byte for byte.
- Every git dependency is pinned to a commit, in `Cargo.toml` and `Cargo.lock`, and `cpal-bsd`
  is a path dependency in this tree, so a tag always builds the same sources. Keep it so: give a
  new git dependency a `rev`, never a `branch`. Two of them are fetched at build time from hosts
  outside GitHub's katzenpost organisation: RustAudio's cpal (on GitHub) and the Rust Reticulum
  from `git.emcomm.cc`; if that host is down, a build without a cargo cache fails.

## CI

`.github/workflows/ci.yml` runs `cargo build --locked` and `cargo test --locked` on
`ubuntu-24.04` for every pull request and every push to main. The tests that need a live mixnet
or hushphone are `#[ignore]`d and do not run there.

This repository's git objects are SHA-256, which `actions/checkout` cannot fetch, so both
workflows check out with a plain `git fetch` of `$GITHUB_REF` instead.
