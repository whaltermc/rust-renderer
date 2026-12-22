# Vendored native dependencies

## glslang (pinned: 15.0.0)

GLSL → SPIR-V compiler, Khronos. Vendored as a submodule, **Apache-2.0** — see
`glslang/LICENSE.txt`.

It is built by `crates/glsl/build.rs`, which compiles the needed glslang sources
(`MachineIndependent`, `GenericCodeGen`, `ResourceLimits`, `OSDependent/Unix` and the
`SPIRV/` code generator) together with `crates/glsl/wrapper.cpp` into a static library
with the `cc` crate. SPIR-V optimization is disabled (`ENABLE_OPT=0`), so SPIRV-Tools is
not needed and no CMake or NDK toolchain is required — any host C++17 compiler works.

The `rustgl-glsl` crate exposes the result as desktop GLSL (1.10–4.60, core and
compatibility profile, Vulkan relaxed rules) → SPIR-V, which `gl-wgpu` feeds to wgpu
directly on Vulkan or translates with naga on its GLES fallback.

Initialize the submodule with:

```sh
git submodule update --init third_party/glslang
```

## tools/trace_replay/vendor/apitrace

MobileGL's trace replay infrastructure (LGPL-3.0): the apitrace fork provides the
trace format decoder and the replay harness that `tools/trace_replay` builds against.
Credit for the tool and the bundled Minecraft fixtures goes to the MobileGL project
(MobileGL-Dev). It provides the trace format decoder and replay infrastructure the trace
replay tool in `tools/trace_replay` builds against.