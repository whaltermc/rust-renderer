# RustGL — a desktop-OpenGL renderer plugin for Pojav-based Android launchers

RustGL is a renderer plugin for **Minecraft: Java Edition launchers on Android that
are based on PojavLauncher** — ZalithLauncher 2, FoldCraftLauncher, FCL, and other
forks that implement the FCL/ZL renderer-plugin interface.

It implements **desktop OpenGL 4.0** (core profile plus the compatibility features
Minecraft and shader packs need) and **EGL 1.5** directly on
[wgpu](https://wgpu.rs) — the same library runs on Vulkan drivers and falls back
to GLES where Vulkan is unavailable. Shaders are compiled with
[glslang](https://github.com/KhronosGroup/glslang) to SPIR-V, so desktop GLSL
(1.10–4.60, including shader-pack GLSL) is used as-is instead of being rewritten
to GLSL ES.

## Project Status

| Component | Status |
|-----------|--------|
| `gl-wgpu` (`librust_gl_wgpu.so` → packaged as `librust_gl.so`) | ✅ OpenGL 4.0 core + compatibility surface on wgpu |
| `glsl` (`rustgl-glsl`) | ✅ Desktop GLSL 1.10–4.60 → SPIR-V (vendored glslang) |
| Trace replay vs MobileGL golden images | ✅ 4 fixtures, SSIM 0.996–0.999998 |
| Plugin APK (Pojav-family renderer plugin) | ✅ Builds, V2 + legacy manifest entries |
| Minecraft on device (Mali-G77) | ✅ 26.4.1 boots and renders, Iris + BSL shader pack works |

The previous renderer — a desktop-GL-to-GLES translation layer (`gl-compat`) over
dlopen'd GLES/Vulkan/ANGLE backends (`backend`) with GLSL ES and format translation
crates — has been removed. The wgpu renderer replaces it; the old code remains in
the git history of the original repository.

## Architecture

```
┌─────────────────────────────────────────────────────────────┐
│         Minecraft (LWJGL) on a Pojav-based launcher          │
├─────────────────────────────────────────────────────────────┤
│  librust_gl.so (gl-wgpu)                                    │
│    desktop OpenGL 4.0 entry points + EGL 1.5                │
│    fixed function, immediate mode, display lists,           │
│    client arrays, FBOs, VAOs, buffers, textures, queries    │
├─────────────────────────────────────────────────────────────┤
│  glsl (rustgl-glsl)                                         │
│    desktop GLSL → SPIR-V (glslang, Vulkan relaxed rules)    │
│    SPIR-V link/rewrite: uniform blocks, samplers, locations │
├─────────────────────────────────────────────────────────────┤
│  wgpu                                                       │
│    naga translates SPIR-V for Vulkan and GLES backends      │
├─────────────────────────────────────────────────────────────┤
│  Vulkan driver (Adreno/Mali/…) or system GLES driver        │
└─────────────────────────────────────────────────────────────┘
```

**Key crates:**
- `gl-wgpu` — the renderer: GL + EGL entry points, context/share-group management,
  state tracking, fixed-function emulation, command recording and presentation.
  Builds as `librust_gl_wgpu.so`; packaging renames it to `librust_gl.so`, the name
  launchers load.
- `glsl` — GLSL front end and SPIR-V linker built on the vendored glslang submodule
  (`third_party/glslang`, Apache-2.0). Compiled with `cc`; no CMake or SPIRV-Tools
  needed.

**OpenGL/EGL surface** (~2,000 exported entry points):
- Core 4.0: buffers (incl. `glBufferStorage`/mapping), textures (mipmaps, proxy
  images, compressed formats), FBOs/renderbuffers, VAOs, shaders/programs/uniforms/UBO,
  draw/instanced/indexed draws, queries and sync objects, DSA-style aliases,
  ARB/EXT name aliases.
- Compatibility: `glBegin`/`glEnd` immediate mode, fixed-function lighting, fog,
  texture environment/combines, texture coordinate generation, matrix stacks,
  display lists, client arrays, alpha test.
- EGL 1.5: display/config/context/surface management, window (ANativeWindow),
  pbuffer and platform surfaces, `eglGetProcAddress` — this is also what SDL-based
  launcher builds bind through (`SDL_EGL_LIBRARY`).
- Not supported (rejected at link time): geometry, tessellation and compute shaders.

## Plugin Interface

Pojav-family launchers discover renderer plugins by scanning installed packages for
the plugin meta-data and reading the renderer configuration from them. This repo's
`:app` module ships both architectures:

- **V2** (`fclPlugin_V2` meta-data → `@string/config` JSON, written at build time by
  the [RendererPlugin-v2 DSL](https://github.com/ZalithLauncher/RendererPlugin-v2)):
  display name, renderer id (`POJAV_RENDERER`), GL + EGL library paths, and the
  env-var controls the launcher shows in its renderer settings.
- **Legacy** (`fclPlugin` meta-data + `renderer`/`pojavEnv`/`boatEnv` entries): the
  older FCL/ZL discovery path, filled via the DSL's `legacyManifest` builder.

The launcher then dlopens `librust_gl.so` from the plugin's `nativeLibraryDir` and
routes the game's GL/EGL through it — including SDL-window builds, which bind
through `SDL_EGL_LIBRARY` pointing at the same library.

## Quick Start

```bash
# Prerequisites (desktop with NDK)
git submodule update --init third_party/glslang
rustup target add aarch64-linux-android
cargo install cargo-ndk
export ANDROID_NDK_HOME=/path/to/ndk

# Build (all four Android ABIs, then the APK)
./build.sh

# Output: app/build/outputs/apk/RustGL.apk
```

On Termux the host is already `aarch64-linux-android`, so `./build.sh` builds
natively for the host ABI without cargo-ndk or the NDK, and the renderer can be
built directly:

```bash
cargo build --release -p rustgl-wgpu   # target/release/librust_gl_wgpu.so
```

The APK build needs an Android SDK. On Termux, assemble a minimal one with
Google's sdkmanager (pure Java, runs on-device) and point AGP at Termux's native
aapt2:

```bash
mkdir -p ~/android-sdk && cd ~/trace-dl   # any scratch dir
curl -LO https://dl.google.com/android/repository/commandlinetools-linux-11076708_latest.zip
unzip -q commandlinetools-linux-11076708_latest.zip -d ct
mv ct/cmdline-tools ~/android-sdk/cmdline-tools/latest 2>/dev/null || \
  (mkdir -p ~/android-sdk/cmdline-tools && mv ct/cmdline-tools ~/android-sdk/cmdline-tools/latest)
yes | ~/android-sdk/cmdline-tools/latest/bin/sdkmanager --sdk_root=$HOME/android-sdk \
    "platforms;android-34" "build-tools;34.0.0"

cd ~/rust-renderer/android 2>/dev/null || true   # gradle project lives at the repo root
cat >> gradle.properties <<'EOF'
android.builder.sdkDownload=false
android.aapt2FromMavenOverride=/data/data/com.termux/files/usr/bin/aapt2
EOF
echo "sdk.dir=$HOME/android-sdk" > local.properties
./gradlew :app:packageRustGlApk
```

Or download from GitHub Actions artifacts (`.github/workflows/build.yml`).

## Install

1. Install `RustGL.apk` on the device (uninstall any previous renderer plugin with
   the same package id first)
2. Fully restart the launcher — it scans installed plugins at startup
3. Open the launcher's renderer list and pick **RustGL**
4. Renderer options are configured in the launcher's renderer settings; see below

Logs: `adb logcat -s RustGL` (plus the launcher's own tags).

## Environment Variables

| Variable | Default | Description |
|----------|---------|-------------|
| `RUSTGL_BACKEND` | auto | `vulkan` \| `gles` restricts the wgpu backend |
| `RENDERER_DEBUG` | `0` | `1` enables debug logging |
| `JAVA_TOOL_OPTIONS` | — | launcher-side; `-Dorg.lwjgl.util.NoChecks=true` needed for MC 1.16 |

## Testing

```bash
# GLSL front end + SPIR-V linker (pure CPU, needs the glslang submodule)
cargo test -p rustgl-glsl

# End-to-end rendering through the exported EGL/GL entry points on a pbuffer.
# Needs a Vulkan or GLES adapter; a software one works (llvmpipe/lavapipe or
# SwiftShader, e.g. VK_ICD_FILENAMES=/path/vk_swiftshader_icd.json):
cargo test -p rustgl-wgpu
```

## Trace Replay

`tools/trace_replay` (MobileGL's replay infrastructure, with their apitrace fork
and Minecraft trace fixtures vendored) replays real captured traces through the
renderer and scores the result against golden images.

```bash
cmake -S tools/trace_replay -B build/trace-replay -DCMAKE_BUILD_TYPE=Release
cmake --build build/trace-replay --target rust_renderer_trace_replay -j

./build/trace-replay/rust_renderer_trace_replay \
    --trace <captured.trace> --golden <golden.png> --target-call <n> \
    --width 854 --height 480 \
    --renderer-library target/release/librust_gl.so \
    --ssim-threshold 0.99 --output <results-dir>
```

Multithreaded replay (apitrace's default) is required for traces that render on
more than one thread; WGL/EGL current-context state is per-thread.

## Verified

On a Termux/Android device (software Vulkan, `llvmpipe (LLVM 21.1.8)`):
- 30/30 workspace tests pass — 15 in `rustgl-glsl` (unit, SPIR-V link, naga
  acceptance) and 15 in `rustgl-wgpu` (unit + 8 end-to-end renders through the
  exported EGL/GL entry points).
- Release build: `target/release/librust_gl_wgpu.so` (9.1 MB, LTO, stripped) with
  1,983 exported `gl*`/`egl*` symbols.
- **Trace replay vs MobileGL golden images** (pbuffer, llvmpipe Vulkan):

  | Fixture | SSIM | |
  |---|---|---|
  | Minecraft 1.17 main menu (117k calls) | 0.999961 | pass |
  | Minecraft 1.21.1 NeoForge earlydisplay handoff (17k calls, two threads) | 0.996116 | pass |
  | Minecraft 1.21.4 Fabric + Iris/BSL shader pack (1.3M calls) | 0.999384 | pass |
  | Minecraft 26.3 improved transparency (2.7M calls) | 0.999998 | pass (389 mismatch pixels) |

  Multithreaded replay is required for traces that render on more than one thread;
  the replay runner no longer flattens them.

Not yet verified: the AAR packaging since the renderer swap.

## Remaining Work

- Geometry/tessellation and compute shaders (rejected at link time for now)
- Performance work: the fixed-function path re-records state changes as display-list
  style closures; hot loops may want caching

## Credits

- **glslang** — GLSL → SPIR-V compilation (vendored, Apache-2.0)
- **wgpu / naga** — GPU abstraction and shader translation
- **MobileGL (MobileGL-Dev)** — the trace replay tool and Minecraft trace
  fixtures in `tools/trace_replay` are MobileGL's integration-testing
  infrastructure (LGPL-3.0, with their apitrace fork vendored)
- **apitrace** — upstream trace format the replay tool builds on
- **Mesa/llvmpipe, Mesa/lavapipe** — Software rasterisers for CI testing
- **libloading** — Dynamic library loading
- **log / android log** — Logging

## License

MIT License — see [LICENSE](LICENSE) for details.

> **Honesty policy:** Do not claim Minecraft compatibility until a concrete version has been tested and logged.