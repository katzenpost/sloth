#!/bin/sh
# interop-hushphone.sh - sloth and the real hushphone (0.3.7, interop/hushphone) in one group over
# pigeonhole-sim, offline: each side joins a group the other made, by voucher, with sloth started
# once or started again before it makes or joins the group. Each side checks the name the other
# shows for it: hushphone must show sloth as ~$IX_SLOTH_NAME (not ~unnamed).
#
#   scripts/interop-hushphone.sh            # build, then run the four cases
#
# Env: PIGEONHOLE_SIM (a pigeonhole-sim binary; else built with go from the pigeonhole_protocols
#      sloth pins), WORK (scratch dir, default a new temp dir), IX_WAIT (seconds a step may take),
#      HUSH_TARGET_DIR (where hushphone's side builds, default interop/hushphone/target).
set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
WORK=${WORK:-$(mktemp -d "${TMPDIR:-/tmp}/sloth-ix.XXXXXX")}
IX_WAIT=${IX_WAIT:-120}
CARGO="nice -n 15 cargo"
mkdir -p "$WORK"

if [ -z "${PIGEONHOLE_SIM:-}" ]; then
	rev=$(sed -n 's/^pigeonhole_protocols = .*rev = "\([0-9a-f]*\)".*/\1/p' "$ROOT/Cargo.toml" | head -1)
	src="$WORK/pigeonhole_protocols"
	[ -d "$src" ] || git clone -q https://github.com/katzenpost/pigeonhole_protocols "$src"
	git -C "$src" checkout -q "$rev"
	(cd "$src/go" && nice -n 15 go build -o "$WORK/pigeonhole-sim" ./cmd/pigeonhole-sim)
	PIGEONHOLE_SIM="$WORK/pigeonhole-sim"
fi

HUSH_TARGET_DIR=${HUSH_TARGET_DIR:-$ROOT/interop/hushphone/target}
# Builds a test and prints its executable; the two run as such, side by side, not under cargo.
built() {
	$CARGO test -j1 --no-run --message-format=json "$@" | grep "\"kind\":\[\"test\"\]" | sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | tail -1
}
echo "building sloth's side and hushphone's" >&2
SLOTH_IX=$(cd "$ROOT" && built --test interop)
HUSH_IX=$(cd "$ROOT/interop/hushphone" && export CARGO_TARGET_DIR="$HUSH_TARGET_DIR" && built --test ix)
[ -x "$SLOTH_IX" ] && [ -x "$HUSH_IX" ] || { echo "a side did not build" >&2; exit 2; }

SOCK="$WORK/pigeonhole.sock"
rm -f "$SOCK"
"$PIGEONHOLE_SIM" -socket "$SOCK" > "$WORK/sim.log" 2>&1 &
SIM=$!
trap 'kill $SIM 2>/dev/null || true' EXIT INT TERM
while [ ! -S "$SOCK" ]; do sleep 0.1; done

fails=0
# sloth's role, and whether sloth is started again before the group is made or joined.
for c in "guest 0" "guest 1" "host 0" "host 1"; do
	set -- $c
	sloth_role=$1 restart=$2
	[ "$sloth_role" = guest ] && hush_role=host || hush_role=guest
	X="$WORK/sloth-$sloth_role-restart$restart"
	rm -rf "$X"; mkdir -p "$X"
	export IX="$X" IX_SIM="$SOCK" IX_GROUP="ix-$sloth_role-$restart" IX_SLOTH_NAME=sloth-ix IX_WAIT IX_RESTART="$restart"
	IX_ROLE=$hush_role nice -n 15 "$HUSH_IX" --ignored --nocapture ix > "$X/hush.log" 2>&1 &
	H=$!
	IX_ROLE=$sloth_role nice -n 15 "$SLOTH_IX" --ignored --nocapture hushphone > "$X/sloth.log" 2>&1 &
	S=$!
	h=0; s=0
	wait $H || h=$?
	wait $S || s=$?
	shown=$(sed -n 's/.*IX SHOWN line from \("[^"]*"\).*/\1/p' "$X/hush.log" | head -1)
	if [ $h -eq 0 ] && [ $s -eq 0 ]; then r=PASS; else r=FAIL; fails=$((fails + 1)); fi
	printf '%s  sloth %-5s restart=%s  hushphone shows sloth as %s  (logs: %s)\n' "$r" "$sloth_role" "$restart" "${shown:-?}" "$X"
done
exit $((fails > 0))
