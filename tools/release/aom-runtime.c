// SPDX-License-Identifier: LGPL-3.0-or-later
// Only the Linux shared SDK redirects these calls. Resolve the encoder as
// one unit so enumeration never advertises an incomplete installation.
#define _POSIX_C_SOURCE 200809L
#include <aom/aom_encoder.h>
#include <aom/aomcx.h>
#include <dlfcn.h>
#include <pthread.h>
#include <stdarg.h>

#define FUNCTIONS(X) \
    X(aom_codec_av1_cx) X(aom_codec_version) X(aom_codec_iface_name) \
    X(aom_codec_get_caps) X(aom_codec_enc_config_default) X(aom_codec_enc_init_ver) \
    X(aom_codec_control) X(aom_codec_encode) X(aom_codec_get_cx_data) \
    X(aom_codec_destroy) X(aom_img_wrap)

#define DECLARE(name) __typeof__(name) __wrap_##name;
FUNCTIONS(DECLARE)
#define MEMBER(name) __typeof__(&name) name;
static struct { FUNCTIONS(MEMBER) } api;

static pthread_once_t once = PTHREAD_ONCE_INIT;
static void *library;

static void resolve_encoder(void) {
    void *handle = dlopen(HEIF_AOM_SONAME, RTLD_LOCAL | RTLD_NOW);
    if (!handle) return;
#define LOOKUP(name) if (!(api.name = dlsym(handle, #name))) goto unavailable;
    FUNCTIONS(LOOKUP)
    if ((api.aom_codec_version() >> 16) != HEIF_AOM_MAJOR || !api.aom_codec_av1_cx())
        goto unavailable;
    library = handle;
    return;
unavailable:
    dlclose(handle);
}

static int available(void) {
    return !pthread_once(&once, resolve_encoder) && library;
}

__attribute__((destructor)) static void release_encoder(void) {
    if (library) dlclose(library);
}

aom_codec_iface_t *__wrap_aom_codec_av1_cx(void) {
    return available() ? api.aom_codec_av1_cx() : NULL;
}

int __wrap_aom_codec_version(void) {
    return available() ? api.aom_codec_version() : 0;
}

const char *__wrap_aom_codec_iface_name(aom_codec_iface_t *iface) {
    return available() ? api.aom_codec_iface_name(iface) : NULL;
}

aom_codec_caps_t __wrap_aom_codec_get_caps(aom_codec_iface_t *iface) {
    return available() ? api.aom_codec_get_caps(iface) : 0;
}

aom_codec_err_t __wrap_aom_codec_enc_config_default(aom_codec_iface_t *iface,
                                                    aom_codec_enc_cfg_t *cfg,
                                                    unsigned int usage) {
    return available() ? api.aom_codec_enc_config_default(iface, cfg, usage) : AOM_CODEC_INCAPABLE;
}

aom_codec_err_t __wrap_aom_codec_enc_init_ver(aom_codec_ctx_t *ctx, aom_codec_iface_t *iface,
                                              const aom_codec_enc_cfg_t *cfg,
                                              aom_codec_flags_t flags, int abi) {
    return available() ? api.aom_codec_enc_init_ver(ctx, iface, cfg, flags, abi) : AOM_CODEC_INCAPABLE;
}

aom_image_t *__wrap_aom_img_wrap(aom_image_t *img, aom_img_fmt_t fmt, unsigned int width,
                                 unsigned int height, unsigned int align, unsigned char *pixels) {
    return available() ? api.aom_img_wrap(img, fmt, width, height, align, pixels) : NULL;
}

// The encoder bridge supplies one value per control. Use the type declared
// by the linked headers for each one, including unsigned quantizer levels.
// An unknown control must never be read as an integer or pointer by guess.
aom_codec_err_t __wrap_aom_codec_control(aom_codec_ctx_t *ctx, int id, ...) {
    if (!available()) return AOM_CODEC_INCAPABLE;
    va_list args;
    va_start(args, id);
    aom_codec_err_t result;
#define PASS(key) case key: \
    result = api.aom_codec_control(ctx, key, va_arg(args, aom_codec_control_type_##key)); break
    switch (id) {
        PASS(AOME_SET_CPUUSED);
        PASS(AOME_SET_CQ_LEVEL);
        PASS(AOME_SET_TUNING);
        PASS(AV1E_SET_LOSSLESS);
        PASS(AV1E_SET_ROW_MT);
#ifdef AOM_CTRL_AV1E_SET_AUTO_TILES
        PASS(AV1E_SET_AUTO_TILES);
#endif
        PASS(AV1E_SET_COLOR_RANGE);
        PASS(AV1E_SET_CHROMA_SAMPLE_POSITION);
        PASS(AV1E_SET_COLOR_PRIMARIES);
        PASS(AV1E_SET_MATRIX_COEFFICIENTS);
        PASS(AV1E_SET_TRANSFER_CHARACTERISTICS);
#ifdef AOM_CTRL_AV1E_SET_SKIP_POSTPROC_FILTERING
        PASS(AV1E_SET_SKIP_POSTPROC_FILTERING);
#endif
        PASS(AV1E_SET_ENABLE_INTRABC);
        default: result = AOM_CODEC_INVALID_PARAM; break;
    }
    va_end(args);
    return result;
}

aom_codec_err_t __wrap_aom_codec_encode(aom_codec_ctx_t *ctx, const aom_image_t *img,
                                        aom_codec_pts_t pts, unsigned long duration,
                                        aom_enc_frame_flags_t flags) {
    return available() ? api.aom_codec_encode(ctx, img, pts, duration, flags) : AOM_CODEC_INCAPABLE;
}

const aom_codec_cx_pkt_t *__wrap_aom_codec_get_cx_data(aom_codec_ctx_t *ctx, aom_codec_iter_t *iter) {
    return available() ? api.aom_codec_get_cx_data(ctx, iter) : NULL;
}

aom_codec_err_t __wrap_aom_codec_destroy(aom_codec_ctx_t *ctx) {
    return available() ? api.aom_codec_destroy(ctx) : AOM_CODEC_INCAPABLE;
}
