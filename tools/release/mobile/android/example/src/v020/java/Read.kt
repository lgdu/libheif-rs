// SPDX-License-Identifier: LGPL-3.0-or-later
package io.github.lgdu.heif.example

import android.graphics.Bitmap
import android.os.CancellationSignal
import io.github.lgdu.heif.Heif

// The published v0.2.0 AAR only has decode(byte[]). Prevent an obsolete
// result from reaching the UI even though a running decode must finish.
internal fun readWithSignal(bytes: ByteArray, signal: CancellationSignal): Bitmap {
    signal.throwIfCanceled()
    val image = Heif.decode(bytes)
    if (signal.isCanceled) {
        image.recycle()
        signal.throwIfCanceled()
    }
    return image
}
