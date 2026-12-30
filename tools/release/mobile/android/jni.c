// SPDX-License-Identifier: LGPL-3.0-or-later
#include <android/bitmap.h>
#include <jni.h>
#include <libheif/heif.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

static jobject bitmap(JNIEnv *env, int width, int height) {
    jclass type = (*env)->FindClass(env, "android/graphics/Bitmap");
    if (!type) return NULL;
    jclass config = (*env)->FindClass(env, "android/graphics/Bitmap$Config");
    if (!config) return NULL;
    jfieldID field = (*env)->GetStaticFieldID(env, config, "ARGB_8888",
                                              "Landroid/graphics/Bitmap$Config;");
    if (!field) return NULL;
    jobject rgba = (*env)->GetStaticObjectField(env, config, field);
    if (!rgba) return NULL;
    jmethodID create = (*env)->GetStaticMethodID(env, type, "createBitmap",
        "(IILandroid/graphics/Bitmap$Config;)Landroid/graphics/Bitmap;");
    if (!create) return NULL;
    return (*env)->CallStaticObjectMethod(env, type, create, width, height, rgba);
}

static int fits(int width, int height) {
    return width > 0 && height > 0 && (uint64_t)width * height <= 64000000;
}

JNIEXPORT jobject JNICALL Java_io_github_lgdu_heif_Heif_decode(
    JNIEnv *env, jclass type, jbyteArray encoded) {
    (void)type;
    jobject result = NULL;
    heif_context *ctx = NULL;
    heif_image_handle *handle = NULL;
    heif_image *image = NULL;
    uint8_t *input = NULL;
    int initialized = 0;
    const char *error = "Invalid, unsupported or oversized HEIF image";
    jsize size = encoded ? (*env)->GetArrayLength(env, encoded) : 0;
    if (size <= 0 || size > 128*1024*1024) goto done;
    input = malloc((size_t)size);
    if (!input) { error = "Failed to allocate input buffer"; goto done; }
    // Snapshot the bytes once. No Java array stays pinned during decoding.
    (*env)->GetByteArrayRegion(env, encoded, 0, size, (jbyte *)input);
    if ((*env)->ExceptionCheck(env)) goto done;
    if (heif_init(NULL).code) goto done;
    initialized = 1;
    ctx = heif_context_alloc();
    if (!ctx || heif_context_read_from_memory_without_copy(ctx, input, (size_t)size, NULL).code ||
        heif_context_get_primary_image_handle(ctx, &handle).code) goto done;
    if (!fits(heif_image_handle_get_width(handle), heif_image_handle_get_height(handle))) goto done;
    if (heif_decode_image(handle, &image, heif_colorspace_RGB, heif_chroma_interleaved_RGBA, NULL).code)
        goto done;
    int w = heif_image_get_primary_width(image), h = heif_image_get_primary_height(image), stride = 0;
    const uint8_t *plane = heif_image_get_plane_readonly(image, heif_channel_interleaved, &stride);
    if (!fits(w, h) || !plane || stride < w*4) goto done;
    jobject output = bitmap(env, w, h);
    if (!output || (*env)->ExceptionCheck(env)) goto done;
    AndroidBitmapInfo info = {0};
    void *pixels = NULL;
    if (AndroidBitmap_getInfo(env, output, &info) != ANDROID_BITMAP_RESULT_SUCCESS ||
        info.format != ANDROID_BITMAP_FORMAT_RGBA_8888 || info.width != (uint32_t)w ||
        info.height != (uint32_t)h || info.stride < (uint32_t)w * 4 ||
        AndroidBitmap_lockPixels(env, output, &pixels) != ANDROID_BITMAP_RESULT_SUCCESS) goto done;
    int multiply = heif_image_handle_has_alpha_channel(handle) && !heif_image_is_premultiplied_alpha(image);
    for (int y = 0; y < h; ++y) {
        const uint8_t *src = plane + (size_t)y * stride;
        uint8_t *dst = (uint8_t *)pixels + (size_t)y * info.stride;
        if (!multiply) {
            memcpy(dst, src, (size_t)w * 4);
        } else {
            for (int x = 0; x < w; ++x, src += 4, dst += 4) {
                for (int c = 0; c < 3; ++c) dst[c] = (uint8_t)((src[c] * src[3] + 127) / 255);
                dst[3] = src[3];
            }
        }
    }
    if (AndroidBitmap_unlockPixels(env, output) == ANDROID_BITMAP_RESULT_SUCCESS) result = output;
done:
    if (image) heif_image_release(image);
    if (handle) heif_image_handle_release(handle);
    if (ctx) heif_context_free(ctx);
    if (initialized) heif_deinit();
    free(input);
    if (!result && !(*env)->ExceptionCheck(env)) {
        jclass bad = (*env)->FindClass(env, "java/lang/IllegalArgumentException");
        if (bad) (*env)->ThrowNew(env, bad, error);
    }
    return result;
}
