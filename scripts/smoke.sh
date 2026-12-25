#!/bin/sh
# Runs sloth --memory, in its sandbox, in a pseudo-terminal: twice, the first start making the
# sealed state and the second opening it again. Each must draw the screen and quit with 0 on
# Ctrl+Q. CI runs it on every system sloth is packaged for.
#
#   scripts/smoke.sh SLOTH [SCRATCH_DIR]
#
# Needs only sh and script(1).
set -eu

sloth=$1
dir=${2:-$(mktemp -d)}
mkdir -p "$dir"
printf 'smoke test passphrase\n' >"$dir/pass"
cat >"$dir/run.sh" <<EOF
echo started >"$dir/started"
stty rows 40 columns 120
TERM=xterm-256color "$sloth" --memory --name smoke --data "$dir/data" --files "$dir/files" \\
	--passphrase-file "$dir/pass" 2>"$dir/stderr"
echo \$? >"$dir/rc"
EOF

fail() {
	echo "smoke: FAIL: $*" >&2
	for f in "$dir/screen" "$dir/stderr" "$dir/data/cache/sloth.log"; do
		[ -f "$f" ] && { echo "--- $f" >&2; tail -c 4000 "$f" | tr -d '\033' >&2; echo >&2; }
	done
	ls -la "$dir" >&2
	# A sandbox that kills (OpenBSD's pledge) says so in the kernel's messages, and leaves a core.
	{ dmesg; cat /var/log/messages; } 2>/dev/null | grep -i -e pledge -e unveil | tail -n 8 >&2 || true
	if [ "$(uname)" = OpenBSD ] && [ -z "${SMOKE_TRACED-}" ]; then
		# Once more, traced: the last system calls before a sandbox killed it.
		SMOKE_TRACED=1 sed -i "s|^TERM=|ktrace -i -f $dir/ktrace.out env TERM=|" "$dir/run.sh"
		SMOKE_TRACED=1 tmux_run
		kdump -f "$dir/ktrace.out" 2>/dev/null | grep -v -e ' GIO ' -e '  "' |
			grep -B 40 -e SIGABRT -e pledge | head -n 120 >&2 || true
		# The core of the first start, and where it stopped.
		core=$(find / -xdev -name 'sloth*.core' -newer "$dir/pass" 2>/dev/null | head -n 1)
		if [ -n "$core" ] && command -v lldb >/dev/null; then
			lldb -b -c "$core" -o 'bt all' "$sloth" 2>&1 | head -n 120 >&2 || true
		else
			echo "core: ${core:-none}; lldb: $(command -v lldb || echo none)" >&2
		fi
	fi
	ls -la ./*.core "$dir"/*.core 2>/dev/null >&2 || true
	exit 1
}

# OpenBSD: in a detached tmux session (tmux is in its base system). OpenBSD's script(1) ends
# the session within a second of sloth starting, its shell and all, so it cannot be used there.
tmux_run() {
	t="tmux -L sloth-smoke"
	$t kill-server 2>/dev/null || true
	$t new-session -d -s smoke -x 120 -y 40 "sh $dir/run.sh; sleep 5"
	i=0
	until { $t capture-pane -p -t smoke >"$dir/pane" 2>/dev/null && mv "$dir/pane" "$dir/screen"
		grep -q 'No groups yet' "$dir/screen" 2>/dev/null; } ||
		[ $i -ge 50 ]; do
		sleep 1
		i=$((i + 1))
	done
	cp "$dir/screen" "$dir/drawn" 2>/dev/null || : >"$dir/drawn"
	while [ ! -f "$dir/rc" ] && [ $i -lt 58 ]; do
		$t send-keys -t smoke C-q 2>/dev/null || true
		sleep 3
		i=$((i + 3))
	done
	mv "$dir/drawn" "$dir/screen"
	$t kill-server 2>/dev/null || true
}

for start in first second; do
	rm -f "$dir/rc" "$dir/screen" "$dir/started"
	if [ "$(uname)" = OpenBSD ]; then
		tmux_run
		[ -f "$dir/rc" ] || fail "$start start: sloth did not exit within 60 s"
		rc=$(cat "$dir/rc")
		[ "$rc" = 0 ] || fail "$start start: sloth exited $rc"
		grep -q 'No groups yet' "$dir/screen" || fail "$start start: sloth did not draw its screen"
		echo "smoke: $start start: drew the screen and quit with 0"
		continue
	fi
	# Ctrl+Q once the screen is up, and again until sloth has gone: sent sooner, before the
	# terminal is raw, the terminal takes it for XON.
	(
		i=0
		until grep -q 'No groups yet' "$dir/screen" 2>/dev/null || [ $i -ge 50 ]; do
			sleep 1
			i=$((i + 1))
		done
		sleep 1
		while [ ! -f "$dir/rc" ] && [ $i -lt 58 ]; do
			printf '\021'
			sleep 3
			i=$((i + 3))
		done
	) | case $(uname) in
	# Each flushing what it records, which the loop above reads.
	Linux) script -q -f -c "sh $dir/run.sh" "$dir/screen" ;;
	FreeBSD) script -q -F "$dir/screen" sh "$dir/run.sh" ;;
	NetBSD) script -f -c "sh $dir/run.sh" "$dir/screen" ;;
	*) script -c "sh $dir/run.sh" "$dir/screen" ;;
	esac >/dev/null 2>&1 &
	pid=$!
	(sleep 60 && kill $pid 2>/dev/null) &
	watchdog=$!
	wait $pid || true
	kill $watchdog 2>/dev/null || true
	[ -f "$dir/rc" ] || fail "$start start: sloth did not exit within 60 s"
	rc=$(cat "$dir/rc")
	[ "$rc" = 0 ] || fail "$start start: sloth exited $rc"
	grep -q 'No groups yet' "$dir/screen" || fail "$start start: sloth did not draw its screen"
	echo "smoke: $start start: drew the screen and quit with 0"
done
[ -f "$dir/data/state.key" ] && [ -f "$dir/data/state/state.sealed" ] || fail "no sealed state in $dir/data"
echo "smoke: ok"
