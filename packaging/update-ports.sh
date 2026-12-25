#!/bin/sh
# update-ports.sh [CACHE]: regenerate the OpenBSD port's and the NetBSD package's crate lists,
# git sources and distinfo from Cargo.lock, on any system with curl, openssl and tar.
#
# Downloads what it lacks into CACHE (default ~/.cache/sloth-ports): every crates.io crate, an
# archive of each git source, and sloth-X.Y.Z.tar.gz from the release, or, before the tag
# exists, `git archive HEAD` in its place. Writes:
#
#   packaging/openbsd/crates.inc         MODCARGO_CRATES, as make modcargo-gen-crates would
#   packaging/openbsd/git.inc            the git sources' archives
#   packaging/openbsd/files/git-patches.toml
#   packaging/openbsd/distinfo
#   packaging/netbsd/cargo-depends.mk    CARGO_CRATE_DEPENDS (crates.io only) and the git sources
#   packaging/netbsd/files/git-patches.toml
#   packaging/netbsd/distinfo
#   packaging/{freebsd,openbsd,netbsd}/files/Cargo.lock
#
# git-patches.toml is the [patch.'<git url>'] for every crate from git, pointing at its directory
# in the extracted archive (@WRKDIR@ is replaced at build time): neither OpenBSD's devel/cargo
# nor pkgsrc's cargo.mk fetches git dependencies. The FreeBSD port has its own tools for its
# crate list: see docs/releasing.md.
#
# files/Cargo.lock is Cargo.lock as cargo writes it once those patches are in: the git packages
# are path packages. With it, cargo resolves offline and --locked; with sloth's own Cargo.lock it
# would fetch every git source again, patched or not. RustAudio's cpal, which cpal-bsd wraps and
# has cpal-bsd's name and version, gets the version 0.17.3+upstream there, as the ports' Makefiles
# give it, so that cargo can tell the two path packages apart.
set -eu

top=$(cd "$(dirname "$0")/.." && pwd)
cache=${1:-$HOME/.cache/sloth-ports}
lock=$top/Cargo.lock
v=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$top/Cargo.toml" | head -1)
mkdir -p "$cache/crates" "$cache/git"

fetch() { # url file
	[ -s "$2" ] || { echo "fetch $1" >&2; curl -fsSL -o "$2.part" "$1" && mv "$2.part" "$2"; }
}

# The source tarball, from the release of the tag vX.Y.Z+b3-<digest> once BOLT_DIGEST in the
# ports names it.
digest=$(sed -n "s/^BOLT_DIGEST =[[:space:]]*//p" "$top/packaging/openbsd/Makefile")
src=$cache/sloth-$v.tar.gz
if ! [ -s "$src" ]; then
	if [ -z "$digest" ] || ! curl -fsSL -o "$src.part" "https://github.com/katzenpost/sloth/releases/download/v$v+b3-$digest/sloth-$v.tar.gz"; then
		echo "no release v$v+b3-$digest yet: using git archive HEAD as sloth-$v.tar.gz" >&2
		git -C "$top" archive --format=tar.gz --prefix="sloth-$v/" -o "$src.part" HEAD
	fi
	mv "$src.part" "$src"
fi

# name version source, for every package from crates.io or git.
pkgs=$(awk '
	/^\[\[package\]\]/ { if (n != "" && s != "") print n, v, s; n = v = s = "" }
	/^name = /    { n = $3; gsub("\"", "", n) }
	/^version = / { v = $3; gsub("\"", "", v) }
	/^source = /  { s = $3; gsub("\"", "", s) }
	END           { if (n != "" && s != "") print n, v, s }' "$lock")

crates=$(echo "$pkgs" | awk '$3 ~ /^registry\+/ { print $1, $2 }')
gits=$(echo "$pkgs" | awk '$3 ~ /^git\+/ { print $3 }' | sort -u)

echo "$crates" | while read -r n ver; do
	fetch "https://static.crates.io/crates/$n/$n-$ver.crate" "$cache/crates/$n-$ver.crate"
done

# Each git source: its URL (no query), rev, host tag, remote path, file name, extracted dir.
gitinfo=$(echo "$gits" | while read -r s; do
	url=${s#git+}; url=${url%%\?*}; url=${url%%#*}; rev=${s##*#}
	proj=${url##*/}; proj=${proj%.git}
	case $url in
	https://github.com/*)
		path=${url#https://github.com/}
		echo "$url $rev gh $path/archive/$rev.tar.gz $proj-$rev.tar.gz $proj-$rev" ;;
	https://git.emcomm.cc/*)
		# Forgejo: the archive's top directory is the project's name, without the rev.
		path=${url#https://git.emcomm.cc/}
		echo "$url $rev ec $path/archive/$rev.tar.gz $proj-$rev.tar.gz $proj" ;;
	*)	echo "update-ports.sh: no way to fetch $url" >&2; exit 1 ;;
	esac
done)

echo "$gitinfo" | while read -r url rev host path file dir; do
	case $host in gh) site=https://github.com/ ;; ec) site=https://git.emcomm.cc/ ;; esac
	fetch "$site$path" "$cache/git/$file"
	rm -rf "$cache/git/x-$file" && mkdir "$cache/git/x-$file"
	tar -xzf "$cache/git/$file" -C "$cache/git/x-$file"
done

# The [patch] entries: each git crate's directory, found by its Cargo.toml's [package] name.
patches() {
	echo "$gitinfo" | while read -r url rev host path file dir; do
		echo
		echo "[patch.'$url']"
		echo "$pkgs" | awk -v s="git+$url" 'index($3, s) == 1 { print $1 }' | sort -u | while read -r n; do
			m=$(find "$cache/git/x-$file" -name Cargo.toml -exec awk -v n="$n" '
				/^\[/ { p = ($0 ~ /^\[package\]/) }
				p && $1 == "name" { x = $0; sub(/^[^=]*= *"/, "", x); sub(/".*/, "", x); if (x == n) { print FILENAME; exit } }
				' {} + | head -1)
			[ -n "$m" ] || { echo "update-ports.sh: $n is not in $file" >&2; exit 1; }
			d=${m#"$cache/git/x-$file/"}; d=${d%Cargo.toml}; d=${d%/}
			# $d starts with the archive's own top directory.
			echo "$n = { path = '@WRKDIR@/$d' }"
		done
	done
}

# The ports' Cargo.lock.
ports_lock() {
	awk '
	BEGIN { RS = ""; ORS = "\n\n" }
	FNR == NR {
		if ($0 !~ /^\[\[package\]\]/) next
		n = v = s = ""
		m = split($0, l, "\n")
		for (i = 1; i <= m; i++) {
			if (l[i] ~ /^name = /)    { n = l[i]; sub(/^name = "/, "", n); sub(/"$/, "", n) }
			if (l[i] ~ /^version = /) { v = l[i]; sub(/^version = "/, "", v); sub(/"$/, "", v) }
			if (l[i] ~ /^source = /)  { s = l[i] }
		}
		if (s == "") path[n " " v] = 1
		next
	}
	{
		out = ""; n = v = ""; isgit = 0
		m = split($0, l, "\n")
		for (i = 1; i <= m; i++) {
			if (l[i] ~ /^name = /)    { n = l[i]; sub(/^name = "/, "", n); sub(/"$/, "", n) }
			if (l[i] ~ /^version = /) { v = l[i]; sub(/^version = "/, "", v); sub(/"$/, "", v) }
			if (l[i] ~ /^source = "git\+/) { isgit = 1; continue }
			out = out (out == "" ? "" : "\n") l[i]
		}
		if (isgit && path[n " " v]) sub("\nversion = \"" v "\"", "\nversion = \"" v "+upstream\"", out)
		# References "name ver (git+url)" become "name ver", or "name ver+upstream".
		while (match(out, / \(git\+[^)]*\)"/)) {
			pre = substr(out, 1, RSTART - 1); post = substr(out, RSTART + RLENGTH)
			q = pre; sub(/.*"/, "", q)
			if (path[q]) pre = pre "+upstream"
			out = pre "\"" post
		}
		print out
	}' "$lock" "$lock" | awk 'NF { for (; b > 0; b--) print ""; print; next } { b++ }'
}
for p in freebsd openbsd netbsd; do
	mkdir -p "$top/packaging/$p/files"
	ports_lock >"$top/packaging/$p/files/Cargo.lock"
done

b64() { openssl dgst -sha256 -binary "$1" | openssl base64; }
size() { wc -c <"$1" | tr -d ' '; }

# OpenBSD: distfiles are sloth-X.Y.Z.tar.gz, the git archives, and cargo/NAME-VER.tar.gz.
o=$top/packaging/openbsd
mkdir -p "$o/files"
{
	echo "# Generated by packaging/update-ports.sh from Cargo.lock."
	echo "$crates" | while read -r n ver; do printf 'MODCARGO_CRATES +=\t%s\t%s\n' "$n" "$ver"; done
} >"$o/crates.inc"
{
	echo "# Generated by packaging/update-ports.sh: the git sources in Cargo.lock."
	echo "SITES.gh =	https://github.com/"
	echo "SITES.ec =	https://git.emcomm.cc/"
	echo "$gitinfo" | while read -r url rev host path file dir; do
		printf 'DISTFILES.%s +=\t%s{%s}\n' "$host" "$file" "$path"
	done
} >"$o/git.inc"
{ echo "# Generated by packaging/update-ports.sh."; patches; } >"$o/files/git-patches.toml"
{
	list=$( { echo "sloth-$v.tar.gz $src"
		echo "$gitinfo" | while read -r url rev host path file dir; do echo "$file $cache/git/$file"; done
		echo "$crates" | while read -r n ver; do echo "cargo/$n-$ver.tar.gz $cache/crates/$n-$ver.crate"; done
	} | LC_ALL=C sort)
	echo "$list" | while read -r name f; do echo "SHA256 ($name) = $(b64 "$f")"; done
	echo "$list" | while read -r name f; do echo "SIZE ($name) = $(size "$f")"; done
} >"$o/distinfo"

# NetBSD: distfiles are sloth-X.Y.Z.tar.gz, the git archives, and NAME-VER.crate.
n=$top/packaging/netbsd
mkdir -p "$n/files"
{
	echo "# \$NetBSD\$"
	echo "# Generated by packaging/update-ports.sh from Cargo.lock: crates.io crates, then the git"
	echo "# sources, which pkgsrc's cargo.mk does not fetch."
	echo
	echo "$crates" | while read -r c ver; do printf 'CARGO_CRATE_DEPENDS+=\t%s-%s\n' "$c" "$ver"; done
	echo
	echo "$gitinfo" | while read -r url rev host path file dir; do
		case $host in gh) site=https://github.com/ ;; ec) site=https://git.emcomm.cc/ ;; esac
		printf 'DISTFILES+=\t\t%s\n' "$file"
		printf 'SITES.%s=\t-%s%s\n' "$file" "$site" "$path"
	done
} >"$n/cargo-depends.mk"
{ echo "# Generated by packaging/update-ports.sh."; patches; } >"$n/files/git-patches.toml"
{
	echo "\$NetBSD\$"
	echo
	{ echo "sloth-$v.tar.gz $src"
		echo "$gitinfo" | while read -r url rev host path file dir; do echo "$file $cache/git/$file"; done
		echo "$crates" | while read -r c ver; do echo "$c-$ver.crate $cache/crates/$c-$ver.crate"; done
	} | LC_ALL=C sort | while read -r name f; do
		echo "BLAKE2s ($name) = $(openssl dgst -blake2s256 -r "$f" | cut -d' ' -f1)"
		echo "SHA512 ($name) = $(openssl dgst -sha512 -r "$f" | cut -d' ' -f1)"
		echo "Size ($name) = $(size "$f") bytes"
	done
} >"$n/distinfo"

echo "updated packaging/openbsd and packaging/netbsd for sloth $v ($(echo "$crates" | wc -l | tr -d ' ') crates)" >&2
