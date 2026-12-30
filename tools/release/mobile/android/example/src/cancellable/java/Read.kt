// SPDX-License-Identifier: LGPL-3.0-or-later
package io.github.lgdu.heif.example

import android.graphics.Bitmap
import android.os.CancellationSignal
import io.github.lgdu.heif.Heif

internal fun readWithSignal(bytes: ByteArray, signal: CancellationSignal): Bitmap =
    Heif.decode(bytes, signal)
