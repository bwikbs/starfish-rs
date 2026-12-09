#!/bin/sh
# E97-M6: render every parity probe page and print its "PARITY ..." console lines
# (prefix stripped). docs/PARITY.md cites these lines as the reason for each verdict.
#
# Usage: tools/parity/run.sh [path/to/starfish]
#   default binary: target/debug/starfish (run `cargo build` first; `cargo test`
#   does not rebuild it).
set -eu
cd "$(dirname "$0")/../.."
bin=${1:-target/debug/starfish}
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
for page in tools/parity/probes/*.html; do
  "$bin" render "$page" -o "$out/probe.png" 2>&1 | sed -n 's/^\[console\] PARITY //p'
done
