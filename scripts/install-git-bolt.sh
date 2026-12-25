#!/bin/sh
# install-git-bolt.sh [DIR]: install git-bolt 6.1.0's x86_64 Linux release binary as DIR/git-bolt
# (default ~/.local/bin), after checking it against the sha256 below, which is the one git-bolt's
# release publishes in its .sha256 file and its install.sh. On GitHub's runners DIR also goes on
# the PATH of the job's later steps. Used by the release and pins workflows (docs/releasing.md).
set -eu

tag='v6.1.0+b3-3enznhvxfgcv3zge9jq2406sm8p9wrs0bkar4pyzad6hxxywatzh'
asset=git-bolt-x86_64-unknown-linux-gnu
sha256=9d23db9fa44307c7872ca63eb99cf4873fecf4bddf5119a3a8c44a4c64f8e6c3

[ "$(uname -s) $(uname -m)" = "Linux x86_64" ] || { echo "install-git-bolt.sh: x86_64 Linux only; elsewhere: cargo install git-bolt@6.1.0 --locked" >&2; exit 1; }
dir=${1:-$HOME/.local/bin}
mkdir -p "$dir"
tmp=$(mktemp "$dir/.git-bolt.XXXXXX")
trap 'rm -f "$tmp"' EXIT
curl --proto '=https' --tlsv1.2 -fsSL --retry 3 -o "$tmp" \
	"https://github.com/servil-software-factory/git-bolt/releases/download/$tag/$asset"
echo "$sha256  $tmp" | sha256sum -c -
chmod 755 "$tmp"
mv "$tmp" "$dir/git-bolt"
[ -z "${GITHUB_PATH:-}" ] || echo "$dir" >> "$GITHUB_PATH"
