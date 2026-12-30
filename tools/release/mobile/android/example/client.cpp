// SPDX-License-Identifier: LGPL-3.0-or-later
#include <android/bitmap.h>
#include <cstdint>
#include <jni.h>
#include <libheif/heif_cxx.h>

extern "C" JNIEXPORT jboolean JNICALL
Java_io_github_lgdu_heif_example_MainActivity_sharedAvailable(JNIEnv*, jobject) {
    heif::Context context;
    return heif_have_decoder_for_format(heif_compression_HEVC)
        && heif_have_decoder_for_format(heif_compression_AV1);
}

// Check the Kotlin consumer's full opaque test bitmap before it is scaled.
// Padding is outside the image and is never included in the digest.
extern "C" JNIEXPORT jboolean JNICALL
Java_io_github_lgdu_heif_example_MainActivity_checkGrid(JNIEnv* env, jobject, jobject image) {
    AndroidBitmapInfo info{};
    if (AndroidBitmap_getInfo(env, image, &info) != ANDROID_BITMAP_RESULT_SUCCESS ||
        info.width != 8064 || info.height != 6048 || info.stride < info.width * 4 ||
        info.format != ANDROID_BITMAP_FORMAT_RGBA_8888)
        return false;
    void* pixels = nullptr;
    if (AndroidBitmap_lockPixels(env, image, &pixels) != ANDROID_BITMAP_RESULT_SUCCESS)
        return false;
    uint64_t hash = UINT64_C(14695981039346656037);
    for (uint32_t y = 0; y < info.height; ++y) {
        auto row = static_cast<const uint8_t*>(pixels) + size_t(y) * info.stride;
        for (uint32_t x = 0; x < info.width * 4; ++x)
            hash = (hash ^ row[x]) * UINT64_C(1099511628211);
    }
    return AndroidBitmap_unlockPixels(env, image) == ANDROID_BITMAP_RESULT_SUCCESS
        && hash == UINT64_C(0x100fa22a39ccee22);
}
