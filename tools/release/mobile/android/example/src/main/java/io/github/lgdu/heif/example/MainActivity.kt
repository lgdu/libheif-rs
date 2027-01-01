// SPDX-License-Identifier: LGPL-3.0-or-later
package io.github.lgdu.heif.example

import android.app.Activity
import android.content.Intent
import android.content.res.AssetManager
import android.graphics.Bitmap
import android.graphics.Color
import android.net.Uri
import android.os.Bundle
import android.os.CancellationSignal
import android.os.OperationCanceledException
import android.util.Log
import android.widget.Button
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.Toast
import io.github.lgdu.heif.Heif
import java.io.ByteArrayOutputStream
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.FutureTask
import java.util.concurrent.TimeUnit

class MainActivity : Activity() {
    private external fun sharedAvailable(): Boolean
    private external fun staticAvailable(): Boolean
    private external fun checkGrid(image: Bitmap): Boolean
    private var selected: Uri? = null
    private var restoredGrid = false
    private var displayedGrid = false
    private lateinit var photo: ImageView
    // Only the UI thread changes the current request. Serialize worker jobs so
    // a late codec call never overlaps a second large decoded bitmap.
    private val worker = Executors.newSingleThreadExecutor()
    private var foreground = false
    private var pending: ((CancellationSignal) -> ByteArray)? = null
    private var current: CancellationSignal? = null
    private var debugGate: CountDownLatch? = null
    private var verifyPreview = false
    private var fixture: FixtureCheck? = null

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
            if (state?.getBoolean("grid") == true) {
                marker("New process restored grid request")
                restoredGrid = true
                verifyPreview = true
                select { assets.open("large.heic").use { it.readBytes() } }
            } else {
                if (state?.getBoolean("recreatingFixture") == true) {
                    check(lastNonConfigurationInstance is FixtureCheck)
                }
                startFixtureCheck()
            }
        } else {
            state?.getString("selected")?.let { openDocument(Uri.parse(it)) }
        }
    }

    override fun onSaveInstanceState(out: Bundle) {
        // Retain the source, never a bitmap or the contents of a user's document.
        selected?.let { out.putString("selected", it.toString()) }
        if (displayedGrid || verifyPreview) out.putBoolean("grid", true)
        if (fixture?.requested == true) out.putBoolean("recreatingFixture", true)
        super.onSaveInstanceState(out)
        if (displayedGrid) marker("Saved grid source")
    }

    private fun openDocument(uri: Uri) {
        selected = uri
        displayedGrid = false
        verifyPreview = false
        select { signal -> readImage(uri, signal) }
    }

    @Deprecated("The framework picker keeps this example independent of AndroidX")
    override fun onActivityResult(request: Int, result: Int, value: Intent?) {
        super.onActivityResult(request, result, value)
        if (request == 1 && result == RESULT_OK) value?.data?.let(::openDocument)
    }

    override fun onStart() {
        super.onStart()
        foreground = true
        startPending()
    }

    override fun onStop() {
        foreground = false
        current?.cancel()
        current = null
        debugGate?.let {
            debugGate = null
            it.countDown()
            marker("Background cancelled request")
        }
        super.onStop()
    }

    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        if (level >= android.content.ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN && !foreground &&
            ::photo.isInitialized && photo.drawable != null) {
            photo.setImageDrawable(null)
            selected?.let { openDocument(it) }
            if (displayedGrid) marker("Background preview released")
        }
    }

    override fun onRetainNonConfigurationInstance(): Any? = fixture

    override fun onDestroy() {
        fixture = null
        current?.cancel()
        pending = null
        worker.shutdown()
        super.onDestroy()
    }

    private fun select(reader: (CancellationSignal) -> ByteArray) {
        current?.cancel()
        current = null
        pending = reader
        startPending()
    }

    private fun startPending() {
        val reader = pending ?: return
        if (!foreground || current != null) return
        val validateGrid = verifyPreview
        val signal = CancellationSignal()
        current = signal
        worker.execute {
            var bitmap: Bitmap? = null
            try {
                val encoded = reader(signal)
                signal.throwIfCanceled()
                val image = readWithSignal(encoded, signal)
                if (validateGrid) check(checkGrid(image))
                // Keep large originals out of the UI's GPU texture cache.
                val side = maxOf(image.width, image.height)
                bitmap = if (side <= 2048) image else {
                    try {
                        fun scaled(n: Int) = maxOf(1, (n.toLong() * 2048 / side).toInt())
                        Bitmap.createScaledBitmap(image, scaled(image.width), scaled(image.height), true)
                    } finally {
                        image.recycle()
                    }
                }
            } catch (_: OperationCanceledException) {
                // onStart restarts the retained input, unless a new selection replaced it.
            } catch (error: Exception) {
                if (!signal.isCanceled) Log.w("HeifExample", "Decode failed", error)
            }
            val result = bitmap
            runOnUiThread {
                if (current !== signal || !foreground || signal.isCanceled || isDestroyed || isFinishing) {
                    result?.recycle()
                } else {
                    pending = null
                    current = null
                    if (result != null) {
                        photo.setImageBitmap(result)
                        if (verifyPreview) {
                            verifyPreview = false
                            check(result.width == 2048 && result.height == 1536)
                            displayedGrid = true
                            if (restoredGrid) marker("Restored grid displayed 8064x6048 100fa22a39ccee22")
                            else marker("Resumed grid displayed")
                        }
                    } else {
                        Toast.makeText(this, "Cannot decode image", Toast.LENGTH_LONG).show()
                    }
                }
            }
        }
    }

    private fun readImage(uri: Uri, signal: CancellationSignal): ByteArray {
        val out = ByteArrayOutputStream()
        requireNotNull(contentResolver.openInputStream(uri)).use { input ->
            val buf = ByteArray(32768)
            while (true) {
                signal.throwIfCanceled()
                val n = input.read(buf)
                if (n < 0) break
                require(out.size() + n <= 128 * 1024 * 1024)
                out.write(buf, 0, n)
            }
        }
        return out.toByteArray()
    }

    // Debug fixtures are added by the SDK tests only.
    private fun marker(text: String) {
        val id = intent.getStringExtra("run")?.takeIf { it.matches(Regex("[0-9a-f]{32}")) } ?: "local"
        Log.i("HeifExample", "$id $text")
    }

    // Configuration changes can recreate the Activity while a fixture is
    // decoding. Only the current owner can publish results or start the grid.
    private fun startFixtureCheck() {
        val previous = lastNonConfigurationInstance as? FixtureCheck
        val test = previous ?: FixtureCheck(applicationContext.assets)
        fixture = test
        worker.execute {
            test.task.run()
            test.task.get()
            runOnUiThread {
                if (fixture !== test || isDestroyed || isFinishing) return@runOnUiThread
                if (intent.getBooleanExtra("verifyRecreation", false)) {
                    if (!test.requested) {
                        test.requested = true
                        marker("Recreating activity after fixture checks")
                        recreate()
                        return@runOnUiThread
                    }
                    check(previous === test)
                    marker("Reused completed fixture checks")
                }
                fixture = null
                marker("Kotlin, JNI and both Prefab providers passed")
                if (assets.list("")?.contains("large.heic") == true) startGridCheck()
            }
        }
    }

    private fun startGridCheck() {
        // Pause only the first read so the test can deterministically put
        // the actual Activity in the background before publishing an image.
        val gate = CountDownLatch(1)
        var first = true
        verifyPreview = true
        debugGate = gate
        select { signal ->
            if (first) {
                first = false
                marker("Grid ready for background")
                check(gate.await(90, TimeUnit.SECONDS) && signal.isCanceled)
            }
            assets.open("large.heic").use { it.readBytes() }
        }
    }
}

// This object never retains the Activity, a bitmap or user-provided data.
// FutureTask.run executes the work at most once, even across two executors.
private class FixtureCheck(assets: AssetManager) {
    val task = FutureTask<Unit> { checkPackagedImages(assets) }
    var requested = false // main thread only
}

private fun checkPackagedImages(assets: AssetManager) {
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
    val cancelled = CancellationSignal().apply { cancel() }
    val small = assets.open("test.avif").use { it.readBytes() }
    check(runCatching { readWithSignal(small, cancelled) }.exceptionOrNull() is OperationCanceledException)
    val retry = readWithSignal(small, CancellationSignal())
    check(retry.width == 64 && retry.height == 64)
    retry.recycle()
    if (assets.list("")?.contains("large.heic") != true) return
    // Debug-only public fixture. Hashes of all pixels are checked by
    // the C and C++ consumers and again before scaling. Sample colors too.
    val data = assets.open("large.heic").use { it.readBytes() }
    val full = readWithSignal(data, CancellationSignal())
    check(full.width == 8064 && full.height == 6048)
    check(full.getPixel(0, 0) == Color.rgb(255, 208, 11))
    check(full.getPixel(4032, 3024) == Color.rgb(128, 0, 0))
    check(full.getPixel(8063, 6047) == Color.rgb(255, 122, 27))
    full.recycle()
}
