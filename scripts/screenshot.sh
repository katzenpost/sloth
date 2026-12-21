#!/bin/sh
# screenshot.sh - redraw docs/screenshot.png, the README's screenshot.
#
# Three sloths (alice, bob, carol) over the in-memory Pigeonhole fill a few groups with text,
# a picture, a voice clip, a file and a poll (tests/screenshot.rs); alice's 120x36 screen is
# written as SVG and turned into a PNG by rsvg-convert (librsvg), in JetBrainsMono Nerd Font
# Mono where it is installed.
#
#   scripts/screenshot.sh            # from the repository's root
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
dir=$(mktemp -d)
svg=$dir/screenshot.svg
trap 'rm -rf "$dir"' EXIT
(cd "$root" && SLOTH_SCREENSHOT="$svg" cargo test --test screenshot -- --ignored)
rsvg-convert --zoom 2 "$svg" -o "$root/docs/screenshot.png"
echo "wrote $root/docs/screenshot.png"
