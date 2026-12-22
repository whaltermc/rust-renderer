// Builds the glslang front end + SPIR-V generator from the `third_party/glslang` submodule.
use std::path::{Path, PathBuf};

fn cpp_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|e| e.expect("dir entry").path())
        .collect();
    entries.sort();
    for p in entries {
        if p.extension().is_some_and(|e| e == "cpp") {
            out.push(p);
        }
    }
}

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let root = manifest.join("../../third_party/glslang");
    assert!(
        root.join("glslang/Public/ShaderLang.h").exists(),
        "glslang submodule is missing: run `git submodule update --init third_party/glslang`"
    );
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("out dir"));

    // glslang normally generates this header with a Python script.
    let inc = out.join("include/glslang");
    std::fs::create_dir_all(&inc).expect("create include dir");
    std::fs::write(
        inc.join("build_info.h"),
        "#ifndef GLSLANG_BUILD_INFO\n#define GLSLANG_BUILD_INFO\n\
         #define GLSLANG_VERSION_MAJOR 15\n#define GLSLANG_VERSION_MINOR 0\n\
         #define GLSLANG_VERSION_PATCH 0\n#define GLSLANG_VERSION_FLAVOR \"\"\n\
         #define GLSLANG_VERSION_GREATER_THAN(major, minor, patch) \\\n\
             (((major) < 15) || ((major) == 15 && (minor) < 0))\n\
         #define GLSLANG_VERSION_GREATER_OR_EQUAL_TO(major, minor, patch) \\\n\
             (((major) < 15) || ((major) == 15 && (minor) <= 0))\n\
         #define GLSLANG_VERSION_LESS_THAN(major, minor, patch) \\\n\
             (((major) > 15) || ((major) == 15 && (minor) > 0))\n\
         #define GLSLANG_VERSION_LESS_OR_EQUAL_TO(major, minor, patch) \\\n\
             (((major) > 15) || ((major) == 15 && (minor) >= 0))\n\
         #endif\n",
    )
    .expect("write build_info.h");

    let mut files = Vec::new();
    for dir in [
        "glslang/MachineIndependent",
        "glslang/MachineIndependent/preprocessor",
        "glslang/GenericCodeGen",
        "glslang/ResourceLimits",
        "glslang/OSDependent/Unix",
    ] {
        cpp_files(&root.join(dir), &mut files);
    }
    files.retain(|f| !f.ends_with("resource_limits_c.cpp"));
    for f in [
        "SPIRV/GlslangToSpv.cpp",
        "SPIRV/InReadableOrder.cpp",
        "SPIRV/Logger.cpp",
        "SPIRV/SpvBuilder.cpp",
        "SPIRV/SpvPostProcess.cpp",
        "SPIRV/disassemble.cpp",
        "SPIRV/doc.cpp",
    ] {
        files.push(root.join(f));
    }
    files.push(manifest.join("wrapper.cpp"));

    let android = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android");
    // Termux is Android too, but ships LLVM's libc++ as a shared library instead of the
    // NDK's static c++_static/c++abi pair.
    let termux = std::env::var("PREFIX").is_ok_and(|p| p.contains("com.termux"));
    let mut build = cc::Build::new();
    build
        .cpp(true)
        .std("c++17")
        .include(&root)
        .include(out.join("include"))
        .define("ENABLE_SPIRV", None)
        .define("ENABLE_OPT", "0")
        .define("GLSLANG_OSINCLUDE_UNIX", None)
        .define("NDEBUG", None)
        .warnings(false)
        .extra_warnings(false)
        .opt_level(2)
        .debug(false)
        .flag_if_supported("-fno-rtti")
        .flag_if_supported("-fno-exceptions")
        .flag_if_supported("-ffunction-sections")
        .flag_if_supported("-fvisibility=hidden");
    if android && !termux {
        build.cpp_link_stdlib("c++_static");
    } else if termux {
        build.cpp_link_stdlib("c++_shared");
    }
    build.files(&files);
    build.compile("rr_glslang");
    if android && !termux {
        println!("cargo:rustc-link-lib=static=c++abi");
    }

    println!("cargo:rerun-if-changed=wrapper.cpp");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", root.join("glslang").display());
}
