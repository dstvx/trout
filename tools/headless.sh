#!/usr/bin/env bash
# Weston headless has no input seat. Only run tests that need a surface.
set -euo pipefail
export XDG_RUNTIME_DIR=$(mktemp -d)
export XDG_CONFIG_HOME="$XDG_RUNTIME_DIR/config" XDG_CACHE_HOME="$XDG_RUNTIME_DIR/cache"
export WAYLAND_DISPLAY=trout-ci TROUT_FONT=/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf
if [[ ! -f "$TROUT_FONT" ]]; then export TROUT_FONT=$(fc-match -f '%{file}' monospace); fi
weston --backend=headless-backend.so --socket="$WAYLAND_DISPLAY" --no-config --idle-time=0 >"$XDG_RUNTIME_DIR/log" 2>&1 &
pid=$!
trap 'kill "$pid" 2>/dev/null || true; wait "$pid" || true; rm -rf "$XDG_RUNTIME_DIR"' EXIT
for i in {1..150}; do
    [[ -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]] && break
    sleep .05
done
[[ -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]] || { cat "$XDG_RUNTIME_DIR/log"; exit 1; }
python3 tools/runtime.py
python3 tools/soak.py --seconds 35 >target/short-soak.jsonl
