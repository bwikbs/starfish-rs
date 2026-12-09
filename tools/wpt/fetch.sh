#!/bin/sh
# Fetch WPT at the pinned commit into target/wpt (E97-M2), for
# `starfish wpt run` (its default --wpt-dir). With WPT_DIR set, that checkout
# is used instead and nothing is fetched.
set -eu
COMMIT=1c48107720ef32bd1192d19d92ed5f80c9b625d0 # C++ starfish third_party/wpt

if [ -n "${WPT_DIR:-}" ]; then
    echo "WPT_DIR=$WPT_DIR: nothing to fetch"
    exit 0
fi
dir="$(cd "$(dirname "$0")/../.." && pwd)/target/wpt"
mkdir -p "$dir"
cd "$dir"
if [ "$(git rev-parse HEAD 2>/dev/null || true)" = "$COMMIT" ]; then
    echo "$dir is at $COMMIT"
    exit 0
fi
git init -q
git fetch -q --depth 1 https://github.com/web-platform-tests/wpt "$COMMIT"
git checkout -q --detach FETCH_HEAD
echo "$dir is at $COMMIT"
