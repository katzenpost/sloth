#!/bin/sh
# screenshot.sh - redraw docs/screenshot.png, the README's screenshot, or the same screen in
# another theme.
#
# Three sloths (alice, bob, carol) over the in-memory Pigeonhole fill a few groups with text,
# a picture, a voice clip, a file and a poll (tests/screenshot.rs); alice's 120x36 screen is
# written as SVG and turned into a PNG by rsvg-convert (librsvg), in JetBrainsMono Nerd Font
# Mono where it is installed.
#
#   scripts/screenshot.sh                       # docs/screenshot.png, in the default theme
#   scripts/screenshot.sh nord /tmp/nord.png    # in a theme (sloth --list-themes), to a file
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
theme=${1:-}
out=${2:-$root/docs/screenshot.png}
dir=$(mktemp -d)
svg=$dir/screenshot.svg
trap 'rm -rf "$dir"' EXIT
(cd "$root" && SLOTH_SCREENSHOT="$svg" SLOTH_THEME="$theme" cargo test --test screenshot -- --ignored)
rsvg-convert --zoom 2 "$svg" -o "$out"
echo "wrote $out"
