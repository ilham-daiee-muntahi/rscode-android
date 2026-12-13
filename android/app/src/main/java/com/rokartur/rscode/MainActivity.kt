package com.rokartur.rscode

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.res.Configuration
import android.graphics.Color
import android.graphics.Typeface
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Looper
import android.view.Choreographer
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.InputMethodManager
import android.widget.FrameLayout
import android.widget.TextView
import androidx.activity.OnBackPressedCallback
import androidx.appcompat.app.AppCompatActivity
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

class MainActivity : AppCompatActivity() {

    private lateinit var rootLayout: FrameLayout
    private lateinit var surfaceView: GpuiSurfaceView
    private lateinit var statusOverlay: TextView
    private val statusLines = ArrayDeque<String>()
    private var hasNativeError = false
    private val frameScheduled = AtomicBoolean(false)

    private val frameCallback = Choreographer.FrameCallback {
        frameScheduled.set(false)
        NativeBridge.nativeVsyncFrame()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val appRoot = File(filesDir, "resources/app")
        extractAssetsIfNeeded(appRoot)

        val homeDir = File(filesDir, "home").apply { mkdirs() }
        val userData = File(homeDir, ".rscode").apply { mkdirs() }
        val workspaceDir = File(filesDir, "workspace").apply { mkdirs() }
        val readme = File(workspaceDir, "README.md")
        if (!readme.exists() && workspaceDir.list()?.isEmpty() == true) {
            readme.writeText("# RSCode on Android\n\nWelcome to RSCode running natively on Android with GPUI + Vulkan/GLES.\n")
        }

        val metrics = resources.displayMetrics
        val refreshHz = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            display?.refreshRate ?: 60f
        } else {
            @Suppress("DEPRECATION")
            windowManager.defaultDisplay.refreshRate
        }
        val darkMode = (resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) ==
            Configuration.UI_MODE_NIGHT_YES

        rootLayout = FrameLayout(this).apply {
            setBackgroundColor(Color.rgb(0x1E, 0x1E, 0x1E))
            layoutParams = ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT,
            )
        }
        surfaceView = GpuiSurfaceView(this)
        rootLayout.addView(
            surfaceView,
            FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT,
            ),
        )
        statusOverlay = TextView(this).apply {
            setBackgroundColor(Color.argb(0xCC, 0x18, 0x18, 0x18))
            setTextColor(Color.rgb(0xE0, 0xE0, 0xE0))
            typeface = Typeface.MONOSPACE
            textSize = 11f
            setPadding(24, 24, 24, 24)
            text = "RSCode starting..."
            setOnClickListener {
                writeClipboardText(text.toString())
                if (!hasNativeError) {
                    visibility = View.GONE
                }
            }
        }
        rootLayout.addView(
            statusOverlay,
            FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.WRAP_CONTENT,
                Gravity.TOP,
            ),
        )

        NativeBridge.nativeInit(
            this,
            appRoot.absolutePath,
            userData.absolutePath,
            homeDir.absolutePath,
            workspaceDir.absolutePath,
            metrics.widthPixels,
            metrics.heightPixels,
            metrics.density,
            refreshHz,
            darkMode,
        )

        setContentView(rootLayout)

        ViewCompat.setOnApplyWindowInsetsListener(rootLayout) { view, windowInsets ->
            val sysBars = windowInsets.getInsets(
                WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout(),
            )
            val ime = windowInsets.getInsets(WindowInsetsCompat.Type.ime())
            val bottomPadding = maxOf(sysBars.bottom, ime.bottom)
            view.setPadding(sysBars.left, sysBars.top, sysBars.right, bottomPadding)
            NativeBridge.nativeInsetsChanged(
                sysBars.top.toFloat(),
                sysBars.right.toFloat(),
                sysBars.bottom.toFloat(),
                sysBars.left.toFloat(),
                ime.bottom.toFloat(),
            )
            windowInsets
        }

        onBackPressedDispatcher.addCallback(
            this,
            object : OnBackPressedCallback(true) {
                override fun handleOnBackPressed() {
                    NativeBridge.nativeBackPressed()
                }
            },
        )
    }

    override fun onStart() {
        super.onStart()
        NativeBridge.nativeLifecycleChanged(0)
    }

    override fun onResume() {
        super.onResume()
        NativeBridge.nativeLifecycleChanged(1)
    }

    override fun onPause() {
        NativeBridge.nativeLifecycleChanged(2)
        super.onPause()
    }

    override fun onStop() {
        NativeBridge.nativeLifecycleChanged(3)
        super.onStop()
    }

    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        if (level >= TRIM_MEMORY_RUNNING_LOW) {
            NativeBridge.nativeMemoryWarning()
        }
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        val darkMode = (newConfig.uiMode and Configuration.UI_MODE_NIGHT_MASK) ==
            Configuration.UI_MODE_NIGHT_YES
        NativeBridge.nativeAppearanceChanged(darkMode)
    }

    fun showSoftKeyboard() {
        runOnUiThread {
            surfaceView.requestFocus()
            val imm = getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager
            imm?.showSoftInput(surfaceView, InputMethodManager.SHOW_IMPLICIT)
        }
    }

    fun hideSoftKeyboard() {
        runOnUiThread {
            val imm = getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager
            imm?.hideSoftInputFromWindow(surfaceView.windowToken, 0)
        }
    }

    fun readClipboardText(): String? {
        if (Looper.myLooper() == Looper.getMainLooper()) {
            return readClipboardOnMain()
        }
        var result: String? = null
        val latch = CountDownLatch(1)
        runOnUiThread {
            try {
                result = readClipboardOnMain()
            } finally {
                latch.countDown()
            }
        }
        latch.await(500, TimeUnit.MILLISECONDS)
        return result
    }

    private fun readClipboardOnMain(): String? {
        val clipboard = getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return null
        val clip = clipboard.primaryClip ?: return null
        if (clip.itemCount == 0) return null
        return clip.getItemAt(0).coerceToText(this)?.toString()
    }

    fun writeClipboardText(text: String) {
        runOnUiThread {
            val clipboard = getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
            clipboard?.setPrimaryClip(ClipData.newPlainText("RSCode", text))
        }
    }

    fun openUrl(url: String) {
        runOnUiThread {
            try {
                startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
            } catch (_: Exception) {
            }
        }
    }

    fun requestFrame() {
        if (frameScheduled.compareAndSet(false, true)) {
            runOnUiThread {
                Choreographer.getInstance().postFrameCallback(frameCallback)
            }
        }
    }

    fun finishApp() {
        runOnUiThread {
            finish()
        }
    }

    fun onNativeStatus(message: String, isError: Boolean) {
        runOnUiThread {
            if (!::statusOverlay.isInitialized) return@runOnUiThread
            if (isError) {
                hasNativeError = true
                statusOverlay.setTextColor(Color.rgb(0xFF, 0x7B, 0x72))
                statusOverlay.visibility = View.VISIBLE
            }
            if (statusLines.size >= 16) {
                statusLines.removeFirst()
            }
            statusLines.addLast(if (isError) "ERR: $message" else message)
            statusOverlay.text = statusLines.joinToString("\n")
        }
    }

    fun onFirstFrameDrawn() {
        runOnUiThread {
            if (!::statusOverlay.isInitialized) return@runOnUiThread
            if (!hasNativeError) {
                statusOverlay.visibility = View.GONE
            }
        }
    }

    private fun extractAssetsIfNeeded(targetRoot: File) {
        val versionFile = File(targetRoot, "rscode-asset-version.txt")
        val packagedVersion = runCatching {
            assets.open("app/rscode-asset-version.txt").bufferedReader().use { it.readText().trim() }
        }.getOrNull()

        val installedVersion = runCatching { versionFile.readText().trim() }.getOrNull()
        val upToDate = if (packagedVersion != null) {
            installedVersion == packagedVersion && File(targetRoot, "product.json").isFile
        } else {
            File(targetRoot, "product.json").isFile
        }
        if (upToDate) {
            return
        }

        if (targetRoot.exists()) {
            targetRoot.deleteRecursively()
        }
        copyAssetTree("app", targetRoot)
    }

    private fun copyAssetTree(assetPath: String, dest: File) {
        val children = assets.list(assetPath)
        if (children.isNullOrEmpty()) {
            try {
                assets.open(assetPath).use { input ->
                    dest.parentFile?.mkdirs()
                    dest.outputStream().use { output ->
                        input.copyTo(output)
                    }
                }
            } catch (_: java.io.FileNotFoundException) {
                dest.mkdirs()
            }
            return
        }
        dest.mkdirs()
        for (child in children) {
            copyAssetTree("$assetPath/$child", File(dest, child))
        }
    }
}
