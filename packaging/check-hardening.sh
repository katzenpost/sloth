#!/bin/sh
# Fails unless a sloth build is hardened. Every package job in .github/workflows runs it.
#
#   check-hardening.sh [-n] [-b BUILD_DIR] [BINARY]
#
# BINARY: an ELF executable that must be PIE (ET_DYN with an interpreter), have GNU_RELRO and
# BIND_NOW (full RELRO), a GNU_STACK that is not executable, and C compiled with a stack
# protector (it calls __stack_chk_fail, or __stack_smash_handler on OpenBSD).
#
# -n: the build has no C compiled through the cc crate (OpenBSD's, without highctidh, which
# comes with the Reticulum): the stack protector is not looked for in BINARY.
#
# -b BUILD_DIR: a directory holding cargo's target directory; the hardening CFLAGS from
# .cargo/config.toml must appear in what the cc crate read for highctidh, in its build script's
# output, so a packager's environment did not lose them.
#
# Needs only sh, find, grep and readelf (GNU's or elftoolchain's).
set -eu

fail() {
	echo "check-hardening: FAIL: $*" >&2
	exit 1
}

build=
no_c=
while getopts nb: opt; do
	case $opt in
	b) build=$OPTARG ;;
	n) no_c=1 ;;
	*) fail "usage: check-hardening.sh [-n] [-b BUILD_DIR] [BINARY]" ;;
	esac
done
shift $((OPTIND - 1))

if [ -n "$build" ]; then
	# Found by what it says, not where: cargo has laid out its build directory in more than one
	# way (build/highctidh-HASH/output, and in newer releases a directory per package).
	marker='^cargo:rerun-if-env-changed=HIGHCTIDH_LIB_DIR'
	out=$(find "$build" -type f -name output -exec grep -l "$marker" {} + 2>/dev/null | head -n 1)
	# Any small file saying it, whatever its name (sizes in 512-byte blocks: POSIX find).
	[ -n "$out" ] || out=$(find "$build" -type f -size -513 -exec grep -l "$marker" {} + 2>/dev/null | head -n 1)
	if [ -z "$out" ]; then
		echo "check-hardening: what $build holds of highctidh:" >&2
		find "$build" -path '*highctidh*' 2>/dev/null | head -n 40 >&2
		if command -v cargo >/dev/null; then
			echo "check-hardening: cargo's directories here:" >&2
			cargo metadata --format-version 1 --no-deps 2>/dev/null | grep -o '"[a-z_]*directory":"[^"]*"' >&2 || true
		fi
		fail "no highctidh build script output under $build"
	fi
	for flag in -fstack-protector-strong -D_FORTIFY_SOURCE=2 -fPIE -fstack-clash-protection; do
		grep -Eq "^(HOST_|TARGET_)CFLAGS = Some\(.*$flag" "$out" ||
			fail "$flag did not reach highctidh's C build ($out)"
	done
	echo "check-hardening: highctidh's cc read:"
	grep -E '^[A-Z_]*C(PP)?FLAGS[A-Za-z0-9_-]* = Some' "$out" | sort -u | sed 's/^/  /'
fi

if [ $# -gt 0 ]; then
	bin=$1
	[ -f "$bin" ] || fail "$bin: no such file"
	h=$(readelf -h "$bin")
	l=$(readelf -lW "$bin")
	d=$(readelf -dW "$bin")
	s=$(readelf -sW "$bin")
	echo "$h" | grep -Eq 'Type:[[:space:]]+DYN' || fail "$bin is not ET_DYN, so not PIE"
	echo "$l" | grep -q 'INTERP' || fail "$bin has no interpreter: a shared library, not a PIE"
	echo "$l" | grep -q 'GNU_RELRO' || fail "$bin has no GNU_RELRO segment"
	echo "$d" | grep -Eq 'BIND_NOW|FLAGS_1.*NOW' || fail "$bin is not linked with BIND_NOW"
	stack=$(echo "$l" | grep 'GNU_STACK') || fail "$bin has no GNU_STACK segment"
	case $stack in
	*RWE*) fail "$bin has an executable stack: $stack" ;;
	esac
	if [ -n "$no_c" ]; then
		c="no C built through cc"
	else
		echo "$s" | grep -Eq '__stack_chk_fail|__stack_smash_handler' ||
			fail "$bin's C code has no stack protector"
		c="stack protector"
	fi
	echo "check-hardening: $bin: PIE, GNU_RELRO and BIND_NOW, non-executable GNU_STACK, $c"
	echo "$l" | grep -E 'GNU_RELRO|GNU_STACK' | sed 's/^/  /'
	echo "$d" | grep -E 'FLAGS' | sed 's/^/  /'
fi
