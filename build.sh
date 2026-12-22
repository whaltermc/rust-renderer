#!/usr/bin/env bash
# Requires: rustup targets for Android, cargo-ndk, Android NDK, Gradle (or wrapper).
# On Termux the host target is already aarch64-linux-android and cargo-ndk/NDK are not needed.
set -euo pipefail
cd "$(dirname "$0")"

# The glsl crate compiles the vendored glslang front end.
git submodule update --init third_party/glslang

cargo test -p rustgl-glsl

# The launcher loads the renderer as librust_gl.so; the wgpu renderer
# builds as librust_gl_wgpu.so, so the packaging step renames it.
# The C++ runtime (libc++_shared.so) is bundled next to it: the glslang static
# library links libc++ dynamically, and launcher sandbox namespaces only see
# the plugin's own jniLibs directory.
bundle_cpp_runtime() { # $1 = destination ABI dir
    local dest="$1"
    if [ -n "${ANDROID_NDK_HOME:-}" ] && [ -f "$ANDROID_NDK_HOME/sources/cxx-stl/llvm-libc++/libs/$1/libc++_shared.so" ]; then
        install -D "$ANDROID_NDK_HOME/sources/cxx-stl/llvm-libc++/libs/$1/libc++_shared.so" \
            "$dest/libc++_shared.so"
    elif [ -f "${PREFIX:-/data/data/com.termux/files/usr}/lib/libc++_shared.so" ]; then
        install -D "$PREFIX/lib/libc++_shared.so" "$dest/libc++_shared.so"
    else
        echo "warning: libc++_shared.so not found; the renderer may fail to dlopen" >&2
    fi
}

if command -v cargo-ndk >/dev/null 2>&1 && [ -n "${ANDROID_NDK_HOME:-}${ANDROID_NDK_ROOT:-}" ]; then
    # Build for all Android ABIs
    ABIS=("arm64-v8a" "armeabi-v7a" "x86" "x86_64")
    RUST_TARGETS=("aarch64-linux-android" "armv7-linux-androideabi" "i686-linux-android" "x86_64-linux-android")

    for i in "${!ABIS[@]}"; do
        ABI="${ABIS[$i]}"
        RUST_TARGET="${RUST_TARGETS[$i]}"
        echo "Building for $ABI ($RUST_TARGET)..."
        cargo ndk -t "$ABI" build --release -p rustgl-wgpu

        install -D "target/$RUST_TARGET/release/librust_gl_wgpu.so" \
            "app/src/main/jniLibs/$ABI/librust_gl.so"
        install -D "target/$RUST_TARGET/release/librust_gl_wgpu.so" \
            "aar/src/main/jniLibs/$ABI/librust_gl.so"
        bundle_cpp_runtime "app/src/main/jniLibs/$ABI"
        bundle_cpp_runtime "aar/src/main/jniLibs/$ABI"
    done
else
    # Termux (or any host that is already an Android target): build natively.
    # The gradle build needs the aapt2 override (maven aapt2 is x86_64).
    if [ -f gradle.properties ] && ! grep -q aapt2FromMavenOverride gradle.properties; then
        cat >> gradle.properties <<'OVR'

android.builder.sdkDownload=false
android.aapt2FromMavenOverride=/data/data/com.termux/files/usr/bin/aapt2
OVR
    fi
    echo "cargo-ndk/NDK not found; building natively for the host target only"
    cargo build --release -p rustgl-wgpu
    case "$(rustc -vV | sed -n 's/^host: //p')" in
        aarch64-linux-android)   HOST_ABI="arm64-v8a" ;;
        armv7-linux-androideabi) HOST_ABI="armeabi-v7a" ;;
        i686-linux-android)      HOST_ABI="x86" ;;
        x86_64-linux-android)    HOST_ABI="x86_64" ;;
        *) echo "Unsupported host target; install cargo-ndk and the NDK" >&2; exit 1 ;;
    esac

    install -D "target/release/librust_gl_wgpu.so" \
        "app/src/main/jniLibs/$HOST_ABI/librust_gl.so"
    install -D "target/release/librust_gl_wgpu.so" \
        "aar/src/main/jniLibs/$HOST_ABI/librust_gl.so"
    bundle_cpp_runtime "app/src/main/jniLibs/$HOST_ABI"
    bundle_cpp_runtime "aar/src/main/jniLibs/$HOST_ABI"
fi

# Prefer the pinned wrapper: AGP 8.5.2 targets Gradle 8.x, so a machine with Gradle 9
# installed can otherwise fail in ways that have nothing to do with this project.
if [ -x ./gradlew ]; then
    GRADLE_CMD=./gradlew
else
    GRADLE_CMD="${GRADLE:-gradle}"
fi
"$GRADLE_CMD" :app:packageRustGlApk
echo "APK: app/build/outputs/apk/RustGL.apk"

# Build the renderer library AAR (requires Android SDK / local.properties).
if [ -f local.properties ] || [ -n "${ANDROID_HOME:-}" ] || [ -n "${ANDROID_SDK_ROOT:-}" ]; then
    "$GRADLE_CMD" :aar:assembleRelease :app:packageRustGlAar
    echo "AAR: app/build/outputs/aar/RustGL.aar"
else
    echo "SKIP: AAR build needs Android SDK (ANDROID_HOME / local.properties)"
fi