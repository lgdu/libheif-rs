// SPDX-License-Identifier: LGPL-3.0-or-later
package io.github.lgdu.heif;

import android.graphics.Bitmap;

/** Decodes the primary HEIC or AVIF image on the calling thread. */
public final class Heif {
    static {
        System.loadLibrary("heif");
        System.loadLibrary("heif_jni");
    }
    private Heif() {}

    /**
     * Decodes into a premultiplied ARGB_8888 bitmap. Use a worker thread.
     * The convenience API accepts at most 128 MiB of input and 64 megapixels.
     * @throws IllegalArgumentException for empty, unsupported or oversized images
     */
    public static native Bitmap decode(byte[] encoded);
}
