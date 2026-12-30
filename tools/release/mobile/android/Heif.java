// SPDX-License-Identifier: LGPL-3.0-or-later
package io.github.lgdu.heif;

import android.graphics.Bitmap;
import android.os.CancellationSignal;
import android.os.OperationCanceledException;
import java.nio.ByteBuffer;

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

    private static native Bitmap decodeCancellable(byte[] encoded, ByteBuffer flag);
    private static native void requestCancel(ByteBuffer flag);

    /**
     * Decode on the calling thread with a fresh, single-use signal. This method
     * owns the signal's cancel listener until it returns. Cancellation is
     * cooperative between grid tiles and while copying pixels. An individual
     * codec call may finish before cancellation is observed.
     * @throws OperationCanceledException if the request is cancelled
     * @throws IllegalArgumentException for empty, unsupported or oversized images
     */
    public static Bitmap decode(byte[] encoded, CancellationSignal signal) {
        if (signal == null) throw new NullPointerException("signal");
        signal.throwIfCanceled();
        ByteBuffer flag = ByteBuffer.allocateDirect(1);
        signal.setOnCancelListener(() -> requestCancel(flag));
        try {
            Bitmap image = decodeCancellable(encoded, flag);
            if (signal.isCanceled()) {
                image.recycle();
                throw new OperationCanceledException();
            }
            return image;
        } finally {
            signal.setOnCancelListener(null);
        }
    }
}
