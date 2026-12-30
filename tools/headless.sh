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
if [[ ${1:-} == --coverage ]]; then
    export TROUT_LIGATURE_FONT=/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf
    if [[ ! -f "$TROUT_LIGATURE_FONT" ]]; then
        export TROUT_LIGATURE_FONT=$(fc-match -f '%{file}' 'DejaVu Serif')
    fi
    # Limit this run to cases whose font and display requirements we provide.
    cargo "+${3:?nightly toolchain}" test --frozen --target "${4:?target}" --all-features \
        --bin trout --test renderer -- --ignored --test-threads=1 \
        text:: wayland::shm:: shape::live_ligature scaled::contextual_arabic \
        composite_uploads_source_pixels_then_detaches shrinking_child_refreshes_parent_before_commit
    python3 tools/runtime.py --binary "$2"
    "${2:?instrumented trout}" --frame-channel -- python3 -I tests/frames.py
    # Collect the standalone executable's profile on both surface paths.
    # Keep timing and memory qualification on the uninstrumented product.
    for renderer in composite shm; do
        python3 tools/soak.py --binary "$2" --renderer "$renderer" --seconds 2
    done
    # An invalid configured font must fail before the PTY child can run.
    fonts="$XDG_CONFIG_HOME/trout/fonts"
    marker="$XDG_RUNTIME_DIR/spawned"
    mkdir -p "$fonts"
    cp "$TROUT_FONT" "$fonts/Regular.ttf"
    printf invalid >"$fonts/Bold.ttf"
    unset TROUT_FONT TROUT_BOLD_FONT
    if "$2" -- touch "$marker" 2>"$XDG_RUNTIME_DIR/error"; then exit 1; fi
    grep -q 'invalid bold font' "$XDG_RUNTIME_DIR/error"
    test ! -e "$marker"
    cp "$TROUT_LIGATURE_FONT" "$fonts/Bold.ttf"
    "$2" -- touch "$marker"
    test -e "$marker"
    exit 0
fi
python3 tools/runtime.py
python3 tools/soak.py --seconds 35 >target/short-soak.jsonl
