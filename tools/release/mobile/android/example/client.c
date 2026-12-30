// SPDX-License-Identifier: LGPL-3.0-or-later
#include <jni.h>
#include <libheif/heif.h>

JNIEXPORT jboolean JNICALL
Java_io_github_lgdu_heif_example_MainActivity_staticAvailable(JNIEnv *env, jobject obj) {
    (void)env; (void)obj;
    return heif_have_decoder_for_format(heif_compression_HEVC)
        && heif_have_decoder_for_format(heif_compression_AV1);
}
