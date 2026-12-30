// SPDX-License-Identifier: LGPL-3.0-or-later
package io.github.lgdu.heif.example

import android.app.Activity
import android.content.Intent
import android.graphics.Color
import android.net.Uri
import android.os.Bundle
import android.util.Log
import android.widget.Button
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.Toast
import io.github.lgdu.heif.Heif
import java.io.ByteArrayOutputStream
import kotlin.concurrent.thread

class MainActivity : Activity() {
    private external fun sharedAvailable(): Boolean
    private external fun staticAvailable(): Boolean
    private lateinit var photo: ImageView

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        // These two calls exercise the C++ shared and C static Prefab examples.
        // A Kotlin-only app just calls Heif.decode below.
        System.loadLibrary("heif_example")
        System.loadLibrary("heif_static_example")
        check(sharedAvailable() && staticAvailable())
        photo = ImageView(this)
        val button = Button(this).apply {
            text = "Choose a HEIC or AVIF image"
            setOnClickListener {
                startActivityForResult(Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                    type = "image/*"
                    addCategory(Intent.CATEGORY_OPENABLE)
                }, 1)
            }
        }
        setContentView(LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            fitsSystemWindows = true
            addView(button)
            addView(photo, LinearLayout.LayoutParams(-1, 0, 1f))
        })
        if (intent.getBooleanExtra("verify", false) && assets.list("")?.contains("test.heic") == true) {
            thread { checkPackagedImages() }
        }
    }

    @Deprecated("The framework picker keeps this example independent of AndroidX")
    override fun onActivityResult(request: Int, result: Int, value: Intent?) {
        super.onActivityResult(request, result, value)
        if (request == 1 && result == RESULT_OK) value?.data?.let { uri ->
            thread {
                val decoded = runCatching { Heif.decode(readImage(uri)) }
                runOnUiThread {
                    if (!isDestroyed && !isFinishing) {
                        decoded.onSuccess { photo.setImageBitmap(it) }
                            .onFailure { Toast.makeText(this, "Cannot decode image", Toast.LENGTH_LONG).show() }
                    }
                }
            }
        }
    }

    private fun readImage(uri: Uri): ByteArray {
        val out = ByteArrayOutputStream()
        requireNotNull(contentResolver.openInputStream(uri)).use { input ->
            val buf = ByteArray(32768)
            while (true) {
                val n = input.read(buf)
                if (n < 0) break
                require(out.size() + n <= 128 * 1024 * 1024)
                out.write(buf, 0, n)
            }
        }
        return out.toByteArray()
    }

    // Debug fixtures are added by the SDK tests only.
    private fun checkPackagedImages() {
        for ((name, w, h) in listOf(Triple("test.heic", 1280, 854), Triple("test.avif", 64, 64))) {
            val image = Heif.decode(assets.open(name).use { it.readBytes() })
            check(image.width == w && image.height == h)
            val center = if (w == 1280) Color.rgb(143, 135, 90) else Color.rgb(131, 149, 15)
            check(image.getPixel(w / 2, h / 2) == center)
            image.recycle()
        }
        val alpha = Heif.decode(assets.open("alpha.heic").use { it.readBytes() })
        check(alpha.isPremultiplied && alpha.getPixel(0, 0) == Color.TRANSPARENT)
        val partial = alpha.getPixel(400, 98)
        // Bitmap.getPixel unpremultiplies the stored pixel, with one rounding step.
        check(Color.alpha(partial) == 150 && Color.red(partial) in 79..81 &&
            Color.green(partial) in 37..39 && Color.blue(partial) in 25..27)
        alpha.recycle()
        for (bad in listOf(byteArrayOf(), byteArrayOf(1, 2, 3))) {
            check(runCatching { Heif.decode(bad) }.exceptionOrNull() is IllegalArgumentException)
        }
        Log.i("HeifExample", "Kotlin, JNI and both Prefab providers passed")
    }
}
