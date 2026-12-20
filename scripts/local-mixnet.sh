#!/bin/sh
# local-mixnet.sh - run a minimal Katzenpost + Pigeonhole test mixnet as
# ordinary processes on 127.0.0.1 (no docker/podman). Tested on
# HardenedBSD 15 / FreeBSD 15.2; nothing in it is BSD-only.
#
#   local-mixnet.sh build    # go build the binaries into $NET
#   local-mixnet.sh config   # genconfig + rewrite hostnames/ports for loopback
#   local-mixnet.sh start    # start dirauths, mixes, gateway, servicenode, replicas, kpclientd
#   local-mixnet.sh wait     # block until kpclientd has a usable PKI document
#   local-mixnet.sh status   # pids, RSS, listening ports
#   local-mixnet.sh stop     # SIGTERM everything started by start
#
# Env: REPO (katzenpost checkout), NET (output dir), PORT_OFFSET, BASE_PORT,
#      AUTHS MIXES LAYERS GATEWAYS SERVICES REPLICAS EPOCH.
set -eu

REPO=${REPO:-}
NET=${NET:-$PWD/local-mixnet}
BASE_PORT=${BASE_PORT:-31000}      # kpclientd listens on BASE_PORT+2000
PORT_OFFSET=${PORT_OFFSET:-30000}  # genconfig numbers node ports from 1000; <1024 is privileged off-container
AUTHS=${AUTHS:-3} MIXES=${MIXES:-3} LAYERS=${LAYERS:-3}
GATEWAYS=${GATEWAYS:-1} SERVICES=${SERVICES:-1} REPLICAS=${REPLICAS:-2}
EPOCH=${EPOCH:-2m}
GOENV="GOMAXPROCS=${GOMAXPROCS:-1} GOFLAGS=${GOFLAGS:--p=1}"

build() {
	[ -n "$REPO" ] || { echo "build: set REPO to a katzenpost checkout" >&2; exit 2; }
	mkdir -p "$NET"
	for c in genconfig server dirauth courier replica kpclientd fetch; do
		(cd "$REPO/cmd/$c" && env $GOENV nice -n 15 go build -trimpath -o "$NET/$c" .)
	done
}

config() {
	mkdir -p "$NET"
	"$NET/genconfig" --voting --outDir "$NET" --baseDir "$NET" --port "$BASE_PORT" \
		--addr 127.0.0.1 --wirekem KYBER768-X25519 --nike x25519 --kem "" --pkiScheme ed25519 \
		--nrVoting "$AUTHS" --nodes "$MIXES" --layers "$LAYERS" --gateways "$GATEWAYS" \
		--serviceNodes "$SERVICES" --storageNodes "$REPLICAS" --bridgeReplica 0 \
		--mu 0.005 --lambdaP 0.001 --lambdaL 0.0005 --lambdaM 0.0005 --lambdaR 0.005 \
		--noMixDecoy=true --noGatewayDecoy=true --noDecoy --noMetrics \
		--epochDuration "$EPOCH" --sessionGracePeriod 30s --transport tcp \
		--persistMixKeysOnShutdownDir mixkeys --UserForwardPayloadLength 2000 --logLevel DEBUG \
		> "$NET/genconfig.log" 2>&1
	rm -rf "$NET/${NET#/}" "$NET/home" 2>/dev/null || true   # genconfig mkdirs OutDir/BaseDir
	# 1. container hostnames -> 127.0.0.1; 2. ports <2000 -> +PORT_OFFSET.
	# 3. disable service-node plugins this net does not build (http proxy,
	#    voucher_router, service_directory); courier stays enabled.
	find "$NET" -name '*.toml' -exec perl -0pi -e '
		s{"((?:tcp|quic)://)?(?:[a-z]+[0-9]*|localhost):([0-9]+)"}{"\"".($1//"")."127.0.0.1:".($2<2000?$2+'"$PORT_OFFSET"':$2)."\""}ge;
		s{(Capability = "(?:http|voucher_router|service_directory)"(?:(?!\[\[).)*?Disable = )false}{${1}true}gs;
	' {} +
}

daemons() {  # name|command, in start order
	for d in "$NET"/auth*/; do n=$(basename "$d"); echo "$n|$NET/dirauth -f $d/authority.toml"; done
	for d in "$NET"/replica*/; do n=$(basename "$d"); echo "$n|$NET/replica -f $d/replica.toml"; done
	for d in "$NET"/mix*/ "$NET"/gateway*/ "$NET"/servicenode*/; do
		n=$(basename "$d"); echo "$n|$NET/server -f $d/katzenpost.toml"; done
	echo "kpclientd|$NET/kpclientd -c $NET/client/client.toml"
}

start() {
	daemons | while IFS='|' read -r n cmd; do
		[ -f "$NET/$n.pid" ] && kill -0 "$(cat "$NET/$n.pid")" 2>/dev/null && continue
		# shellcheck disable=SC2086
		nohup nice -n "${NICE:-15}" $cmd > "$NET/$n.out" 2>&1 &
		echo $! > "$NET/$n.pid"
	done
}

stop() {
	for p in "$NET"/*.pid; do [ -f "$p" ] || continue; kill "$(cat "$p")" 2>/dev/null || true; done
	# servers persist a 64 MiB mix key + replay filter on SIGTERM; give them time
	i=0; while [ $i -lt 60 ]; do
		alive=0; for p in "$NET"/*.pid; do [ -f "$p" ] && kill -0 "$(cat "$p")" 2>/dev/null && alive=1; done
		[ $alive = 0 ] && break; sleep 1; i=$((i + 1))
	done
	for p in "$NET"/*.pid; do [ -f "$p" ] || continue; kill -9 "$(cat "$p")" 2>/dev/null || true; rm -f "$p"; done
	rm -f "$NET"/*/mixkeys/.mixkey-*   # temp files left by an interrupted persist
	pkill -f "^$NET/courier" 2>/dev/null || true   # courier plugin child of servicenode
}

status() {
	total=0
	for p in "$NET"/*.pid; do
		[ -f "$p" ] || continue; pid=$(cat "$p")
		rss=$(ps -o rss= -p "$pid" 2>/dev/null || echo 0); total=$((total + ${rss:-0}))
		printf '%-14s pid=%-6s rss=%sK\n' "$(basename "$p" .pid)" "$pid" "${rss:-dead}"
	done
	for pid in $(pgrep -f "^$NET/courier" || true); do
		rss=$(ps -o rss= -p "$pid"); total=$((total + rss)); printf '%-14s pid=%-6s rss=%sK\n' courier "$pid" "$rss"; done
	echo "total rss: $((total / 1024)) MiB"
}

wait_ready() {  # first usable consensus as seen through kpclientd
	deadline=$(( $(date +%s) + ${1:-600} ))
	# fetch does not retry the initial dial, so loop until kpclientd listens
	until left=$(( deadline - $(date +%s) )); [ "$left" -gt 0 ] || return 1
		"$NET/fetch" -f "$NET/client/thinclient.toml" -r 2 --require-ready --ready-timeout "${left}s"; do
		echo "wait: kpclientd not accepting connections yet; retrying" >&2; sleep 3
	done
}

case "${1:-}" in
build) build ;; config) config ;; start) start ;; stop) stop ;; status) status ;;
wait) wait_ready "${2:-600}" ;;
*) echo "usage: $0 build|config|start|wait|status|stop" >&2; exit 2 ;;
esac
