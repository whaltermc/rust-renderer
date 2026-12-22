#!/usr/bin/env bash
set -euo pipefail
cd /data/data/com.termux/files/home/rust-renderer

BASE="$(pwd)/fixture-run"
rm -rf "$BASE"
mkdir -p "$BASE"

export EGL_PLATFORM=surfaceless
export LIBGL_ALWAYS_SOFTWARE=1
export MESA_GL_VERSION_OVERRIDE=3.3
export MESA_GLSL_VERSION_OVERRIDE=330
export RUST_RENDERER_TRACE_LIBRARY="$PWD/target/release/librust_gl.so"
export MOBILEGL_VALIDATE_SPIRV=1
export MOBILEGL_TRACE_SURFACE=window

REPLAY="./build/trace-replay/rust_renderer_trace_replay"
RENDERER="target/release/librust_gl.so"

run_fixture() {
    local name="$1"
    local target="$2"
    local tgz="tools/trace_replay/fixtures/$name.tgz"
    local golden
    golden=$(ls "tools/trace_replay/fixtures/$name".*.png | grep -E '\.[0-9]+\.png$' | head -1)
    local work="$BASE/$name"
    mkdir -p "$work/traces/$name"
    tar -xzf "$tgz" -C "$work/traces/$name"
    local trace="$work/traces/$name/trace.trace"
    python3 -c 'import struct, sys; d = open(sys.argv[1], "rb").read(26); w, h = struct.unpack(">II", d[16:24]); print(f"w={w}"); print(f"h={h}")' "$golden" > "$work/wh.txt"
    local w h
    w=$(grep '^w=' "$work/wh.txt" | cut -d= -f2)
    h=$(grep '^h=' "$work/wh.txt" | cut -d= -f2)
    echo "=== Running $name ==="
    echo "  golden=$golden target=$target w=$w h=$h"
    local out="$work/out"
    mkdir -p "$out"
    "$REPLAY" --trace "$trace" --golden "$golden" --target-call "$target" \
        --width "$w" --height "$h" --renderer-library "$RENDERER" --output "$out" 2>&1 | tail -5
    echo "=== Done $name ==="
    echo ""
}

run_fixture "minecraft-1.21.4-fabric-iris-complementary-reimagined-in-world" 151297
