// SPDX-License-Identifier: LGPL-3.0-or-later
#include <jni.h>
#include <libheif/heif_cxx.h>

extern "C" JNIEXPORT jboolean JNICALL
Java_io_github_lgdu_heif_example_MainActivity_sharedAvailable(JNIEnv*, jobject) {
    heif::Context context;
    return heif_have_decoder_for_format(heif_compression_HEVC)
        && heif_have_decoder_for_format(heif_compression_AV1);
}
