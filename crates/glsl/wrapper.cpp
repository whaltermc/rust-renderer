// Small C ABI over glslang: GLSL (desktop, Vulkan relaxed rules) -> SPIR-V.
#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <memory>
#include <string>
#include <vector>

#include "SPIRV/GlslangToSpv.h"
#include "glslang/MachineIndependent/localintermediate.h"
#include "glslang/Public/ResourceLimits.h"
#include "glslang/Public/ShaderLang.h"

using namespace glslang;

namespace {

const int kStageCount = 6;

EShLanguage toStage(int s) {
    switch (s) {
    case 0: return EShLangVertex;
    case 1: return EShLangTessControl;
    case 2: return EShLangTessEvaluation;
    case 3: return EShLangGeometry;
    case 4: return EShLangFragment;
    default: return EShLangCompute;
    }
}

struct Result {
    bool ok = false;
    std::string log;
    std::string info; // explicit layout qualifiers, one per line
    std::vector<uint32_t> spirv[kStageCount];
};

void ensureInit() {
    static bool once = InitializeProcess();
    (void)once;
}

const EShMessages kMessages = static_cast<EShMessages>(EShMsgSpvRules | EShMsgVulkanRules);

void configure(TShader& shader, EShLanguage stage) {
    shader.setEnvInput(EShSourceGlsl, stage, EShClientVulkan, 100);
    shader.setEnvInputVulkanRulesRelaxed();
    shader.setEnvClient(EShClientVulkan, EShTargetVulkan_1_1);
    shader.setEnvTarget(EShTargetSpv, EShTargetSpv_1_3);
    shader.setAutoMapBindings(true);
    shader.setAutoMapLocations(true);
    shader.setGlobalUniformBlockName("rr_Globals");
    shader.setGlobalUniformSet(0);
    shader.setGlobalUniformBinding(0);
    shader.setAtomicCounterBlockName("rr_Atomics");
}

TBuiltInResource limits() {
    TBuiltInResource r = *GetDefaultResources();
    r.maxDrawBuffers = 8;
    r.maxVertexAttribs = 16;
    r.maxVertexOutputComponents = 128;
    r.maxFragmentInputComponents = 128;
    r.maxCombinedTextureImageUnits = 192;
    r.maxTextureImageUnits = 32;
    r.maxVertexTextureImageUnits = 32;
    r.maxGeometryOutputVertices = 256;
    r.maxGeometryTotalOutputComponents = 1024;
    r.maxTessGenLevel = 64;
    r.maxPatchVertices = 32;
    r.maxTransformFeedbackBuffers = 4;
    return r;
}

void append(std::string& dst, const char* text) {
    if (text && *text) {
        dst += text;
        if (dst.back() != '\n') dst += '\n';
    }
}

const char* storageName(TStorageQualifier q) {
    if (q == EvqVaryingIn) return "in";
    if (q == EvqVaryingOut) return "out";
    if (q == EvqUniform) return "uniform";
    if (q == EvqBuffer) return "buffer";
    return nullptr;
}

// Record which variables carry explicit location/binding/index qualifiers (lost after mapIO).
void collectExplicit(Result& res, int stage, TIntermediate* im) {
    if (!im || !im->getTreeRoot()) return;
    TIntermAggregate* root = im->getTreeRoot()->getAsAggregate();
    if (!root) return;
    for (TIntermNode* n : root->getSequence()) {
        TIntermAggregate* agg = n->getAsAggregate();
        if (!agg || agg->getOp() != EOpLinkerObjects) continue;
        for (TIntermNode* o : agg->getSequence()) {
            TIntermSymbol* sym = o->getAsSymbolNode();
            if (!sym) continue;
            const TType& type = sym->getType();
            const TQualifier& q = type.getQualifier();
            const char* storage = storageName(q.storage);
            if (!storage) continue;
            std::string name = sym->getName().c_str();
            if (type.getBasicType() == EbtBlock) name = type.getTypeName().c_str();
            char buf[64];
            if ((q.storage == EvqVaryingIn || q.storage == EvqVaryingOut) && q.hasLocation()) {
                snprintf(buf, sizeof buf, "L %d %s %u ", stage, storage, (unsigned)q.layoutLocation);
                res.info += buf + name + "\n";
            }
            if (q.hasIndex()) {
                snprintf(buf, sizeof buf, "X %d %s %u ", stage, storage, (unsigned)q.layoutIndex);
                res.info += buf + name + "\n";
            }
            if (q.hasBinding()) {
                snprintf(buf, sizeof buf, "B %d %s %u ", stage, storage, (unsigned)q.layoutBinding);
                res.info += buf + name + "\n";
            }
        }
    }
}

} // namespace

extern "C" {

// Compile a single shader for glCompileShader status reporting.
int rr_glsl_check(int stage, const char* source, char* log, int log_cap) {
    ensureInit();
    EShLanguage lang = toStage(stage);
    TShader shader(lang);
    shader.setStrings(&source, 1);
    configure(shader, lang);
    TBuiltInResource res = limits();
    bool ok = shader.parse(&res, 460, false, kMessages);
    std::string out;
    append(out, shader.getInfoLog());
    if (log && log_cap > 0) {
        size_t n = std::min<size_t>(out.size(), static_cast<size_t>(log_cap - 1));
        memcpy(log, out.data(), n);
        log[n] = 0;
    }
    return ok ? 1 : 0;
}

void* rr_glsl_link(const int* stages, const char* const* sources, int count) {
    ensureInit();
    auto* result = new Result();
    TBuiltInResource res = limits();
    // Each stage is linked on its own. The renderer matches interfaces between stages itself:
    // glslang's cross-stage check (made only for Vulkan) rejects inputs that no earlier stage
    // writes, which desktop GL accepts.
    for (int i = 0; i < count; ++i) {
        int s = stages[i];
        if (s < 0 || s >= kStageCount) continue;
        EShLanguage lang = toStage(s);
        TShader shader(lang);
        // TProgram must be destroyed before the shader it references.
        TProgram program;
        shader.setStrings(&sources[i], 1);
        configure(shader, lang);
        if (!shader.parse(&res, 460, false, kMessages)) {
            append(result->log, shader.getInfoLog());
            return result;
        }
        append(result->log, shader.getInfoLog());
        program.addShader(&shader);
        if (!program.link(kMessages)) {
            append(result->log, program.getInfoLog());
            return result;
        }
        TIntermediate* im = program.getIntermediate(lang);
        if (!im) continue;
        collectExplicit(*result, s, im);
        if (!program.mapIO()) {
            append(result->log, program.getInfoLog());
            return result;
        }
        SpvOptions options;
        options.disableOptimizer = true;
        options.validate = false;
        spv::SpvBuildLogger logger;
        std::vector<unsigned int> words;
        GlslangToSpv(*im, words, &logger, &options);
        append(result->log, logger.getAllMessages().c_str());
        result->spirv[s].assign(words.begin(), words.end());
    }
    result->ok = true;
    return result;
}

int rr_glsl_ok(const void* r) { return static_cast<const Result*>(r)->ok ? 1 : 0; }
const char* rr_glsl_log(const void* r) { return static_cast<const Result*>(r)->log.c_str(); }
const char* rr_glsl_info(const void* r) { return static_cast<const Result*>(r)->info.c_str(); }
const uint32_t* rr_glsl_spirv(const void* r, int stage, size_t* words) {
    const Result* res = static_cast<const Result*>(r);
    if (stage < 0 || stage >= kStageCount) {
        *words = 0;
        return nullptr;
    }
    *words = res->spirv[stage].size();
    return res->spirv[stage].data();
}
void rr_glsl_free(void* r) { delete static_cast<Result*>(r); }

} // extern "C"
