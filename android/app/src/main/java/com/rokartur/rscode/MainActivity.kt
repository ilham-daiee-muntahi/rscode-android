package com.rokartur.rscode

import android.Manifest
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.os.Looper
import android.provider.Settings
import android.view.Choreographer
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.InputMethodManager
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import androidx.activity.OnBackPressedCallback
import androidx.appcompat.app.AppCompatActivity
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import java.io.ByteArrayOutputStream
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.zip.GZIPInputStream

class MainActivity : AppCompatActivity() {

    private companion object {
        const val PREFS_NAME = "rscode_prefs"
        const val KEY_HIDE_OVERLAY = "hide_overlay"
        const val KEY_STORAGE_PROMPTED = "storage_prompted"
        const val KEY_TERMUX_PROMPTED = "termux_prompted"
        const val REQ_STORAGE_PERMISSION = 1001
        const val REQ_TERMUX_PERMISSION = 1002
        const val TERMUX_PACKAGE = "com.termux"
        const val TERMUX_RUN_COMMAND_PERMISSION = "com.termux.permission.RUN_COMMAND"
        const val MAX_STATUS_LINES = 40
    }

    private lateinit var rootLayout: FrameLayout
    private lateinit var surfaceView: GpuiSurfaceView
    private lateinit var overlayPanel: LinearLayout
    private lateinit var statusScroll: ScrollView
    private lateinit var statusOverlay: TextView
    private lateinit var overlayToggle: TextView
    private val statusLines = ArrayDeque<String>()
    private var hasNativeError = false
    private val frameScheduled = AtomicBoolean(false)

    private val frameCallback = Choreographer.FrameCallback {
        frameScheduled.set(false)
        NativeBridge.nativeVsyncFrame()
    }

    private fun prefs() = getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    private var hideOverlayPref: Boolean
        get() = prefs().getBoolean(KEY_HIDE_OVERLAY, false)
        set(value) {
            prefs().edit().putBoolean(KEY_HIDE_OVERLAY, value).apply()
        }

    private fun dp(value: Int): Int = (value * resources.displayMetrics.density).toInt()

    private fun hasStoragePermission(): Boolean {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            Environment.isExternalStorageManager()
        } else {
            ContextCompat.checkSelfPermission(
                this,
                Manifest.permission.WRITE_EXTERNAL_STORAGE,
            ) == PackageManager.PERMISSION_GRANTED
        }
    }

    private fun requestStoragePermission() {
        if (hasStoragePermission()) {
            onNativeStatus("All Files Access already granted (/storage/emulated/0)", false)
            return
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val intent = Intent(
                Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
                Uri.parse("package:$packageName"),
            )
            try {
                startActivity(intent)
            } catch (_: Exception) {
                try {
                    startActivity(Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION))
                } catch (e: Exception) {
                    onNativeStatus("Could not open All Files Access settings: ${e.message}", true)
                }
            }
        } else {
            ActivityCompat.requestPermissions(
                this,
                arrayOf(
                    Manifest.permission.READ_EXTERNAL_STORAGE,
                    Manifest.permission.WRITE_EXTERNAL_STORAGE,
                ),
                REQ_STORAGE_PERMISSION,
            )
        }
    }

    private fun isTermuxInstalled(): Boolean {
        return try {
            packageManager.getPackageInfo(TERMUX_PACKAGE, 0)
            true
        } catch (_: Exception) {
            false
        }
    }

    private fun hasTermuxPermission(): Boolean {
        return ContextCompat.checkSelfPermission(
            this,
            TERMUX_RUN_COMMAND_PERMISSION,
        ) == PackageManager.PERMISSION_GRANTED
    }

    fun isTermuxAvailable(): Boolean {
        return isTermuxInstalled() && hasTermuxPermission()
    }

    private fun requestTermuxPermission() {
        if (!isTermuxInstalled()) {
            onNativeStatus("Termux (com.termux) is not installed.", true)
            return
        }
        if (hasTermuxPermission()) {
            onNativeStatus("Termux RUN_COMMAND permission granted. Open a new terminal for Termux bash.", false)
            return
        }
        ActivityCompat.requestPermissions(
            this,
            arrayOf(TERMUX_RUN_COMMAND_PERMISSION),
            REQ_TERMUX_PERMISSION,
        )
    }

    /**
     * Launches a background command inside Termux using the official `com.termux.RUN_COMMAND` API.
     * Returns `null` on success or an error message if Termux/permission is unavailable.
     */
    fun launchTermuxCommand(path: String, args: Array<String>, workdir: String): String? {
        if (!isTermuxInstalled()) {
            return "Termux (com.termux) is not installed"
        }
        if (!hasTermuxPermission()) {
            return "Missing com.termux.permission.RUN_COMMAND (tap DBG -> Termux to grant)"
        }
        return try {
            val intent = Intent().apply {
                setClassName(TERMUX_PACKAGE, "com.termux.app.RunCommandService")
                action = "com.termux.RUN_COMMAND"
                putExtra("com.termux.RUN_COMMAND_PATH", path)
                putExtra("com.termux.RUN_COMMAND_ARGUMENTS", args)
                if (workdir.isNotEmpty()) {
                    putExtra("com.termux.RUN_COMMAND_WORKDIR", workdir)
                }
                putExtra("com.termux.RUN_COMMAND_BACKGROUND", true)
                putExtra("com.termux.RUN_COMMAND_SESSION_ACTION", "0")
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                startForegroundService(intent)
            } else {
                startService(intent)
            }
            null
        } catch (t: Throwable) {
            "${t.javaClass.simpleName}: ${t.message ?: "failed to start Termux RunCommandService"}"
        }
    }

    private fun makeOverlayButton(label: String, bgColor: Int, onClick: () -> Unit): TextView {
        return TextView(this).apply {
            text = label
            textSize = 11f
            typeface = Typeface.MONOSPACE
            setTextColor(Color.WHITE)
            setPadding(dp(10), dp(5), dp(10), dp(5))
            background = GradientDrawable().apply {
                setColor(bgColor)
                cornerRadius = dp(4).toFloat()
            }
            setOnClickListener { onClick() }
        }
    }

    private fun runFeatureTests() {
        overlayPanel.visibility = View.VISIBLE
        val reportDir = if (hasStoragePermission()) {
            File("/storage/emulated/0/Download").apply { mkdirs() }
        } else {
            onNativeStatus(
                "Note: All Files Access not granted; saving test report to app filesDir. Tap Storage to save in /storage/emulated/0/Download.",
                false,
            )
            filesDir
        }
        NativeBridge.nativeRunFeatureTests(reportDir.absolutePath)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val appRoot = File(filesDir, "resources/app")
        extractAssetsIfNeeded(appRoot)

        val homeDir = File(filesDir, "home").apply { mkdirs() }
        val userData = File(homeDir, ".rscode").apply { mkdirs() }
        val tmpDir = File(filesDir, "tmp").apply { mkdirs() }

        val storageReady = hasStoragePermission()
        val workspaceDir = if (storageReady) {
            File("/storage/emulated/0/RSCode").apply { mkdirs() }
        } else {
            File(filesDir, "workspace").apply { mkdirs() }
        }
        val readme = File(workspaceDir, "README.md")
        if (!readme.exists() && workspaceDir.list()?.isEmpty() == true) {
            runCatching {
                readme.writeText(
                    "# RSCode on Android\n\nWelcome to RSCode running natively on Android with GPUI + Vulkan/GLES.\n",
                )
            }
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

        overlayPanel = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(Color.argb(0xDF, 0x16, 0x16, 0x1A))
            setPadding(dp(10), dp(8), dp(10), dp(8))
            visibility = if (hideOverlayPref) View.GONE else View.VISIBLE
        }

        val buttonBar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        fun addBarButton(btn: TextView, rightMarginDp: Int = 6) {
            buttonBar.addView(
                btn,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                ).apply {
                    rightMargin = dp(rightMarginDp)
                },
            )
        }
        addBarButton(makeOverlayButton("Run Tests", Color.rgb(0x1F, 0x6F, 0xEB)) { runFeatureTests() })
        addBarButton(makeOverlayButton("Storage", Color.rgb(0x2E, 0x7D, 0x32)) { requestStoragePermission() })
        addBarButton(makeOverlayButton("Termux", Color.rgb(0x00, 0x79, 0x6B)) { requestTermuxPermission() })
        addBarButton(makeOverlayButton("Copy", Color.rgb(0x45, 0x45, 0x52)) {
            writeClipboardText(statusOverlay.text.toString())
            onNativeStatus("Copied diagnostic log to clipboard", false)
        })
        addBarButton(makeOverlayButton("Hide", Color.rgb(0x6E, 0x32, 0x32)) {
            hideOverlayPref = true
            overlayPanel.visibility = View.GONE
        }, rightMarginDp = 0)

        overlayPanel.addView(
            buttonBar,
            LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply {
                bottomMargin = dp(6)
            },
        )

        statusOverlay = TextView(this).apply {
            setTextColor(Color.rgb(0xE0, 0xE0, 0xE0))
            typeface = Typeface.MONOSPACE
            textSize = 11f
            text = "RSCode starting..."
        }
        statusScroll = ScrollView(this).apply {
            addView(
                statusOverlay,
                ViewGroup.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                ),
            )
        }
        overlayPanel.addView(
            statusScroll,
            LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                dp(190),
            ),
        )

        rootLayout.addView(
            overlayPanel,
            FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.WRAP_CONTENT,
                Gravity.TOP,
            ),
        )

        overlayToggle = TextView(this).apply {
            text = "DBG"
            textSize = 10f
            typeface = Typeface.MONOSPACE
            setTextColor(Color.WHITE)
            alpha = 0.45f
            gravity = Gravity.CENTER
            setPadding(dp(8), dp(5), dp(8), dp(5))
            background = GradientDrawable().apply {
                setColor(Color.argb(0xCC, 0x26, 0x26, 0x30))
                cornerRadius = dp(12).toFloat()
            }
            setOnClickListener {
                if (overlayPanel.visibility == View.VISIBLE) {
                    hideOverlayPref = true
                    overlayPanel.visibility = View.GONE
                } else {
                    hideOverlayPref = false
                    overlayPanel.visibility = View.VISIBLE
                }
            }
        }
        rootLayout.addView(
            overlayToggle,
            FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.WRAP_CONTENT,
                FrameLayout.LayoutParams.WRAP_CONTENT,
                Gravity.BOTTOM or Gravity.END,
            ).apply {
                rightMargin = dp(10)
                bottomMargin = dp(10)
            },
        )

        NativeBridge.nativeInit(
            this,
            appRoot.absolutePath,
            userData.absolutePath,
            homeDir.absolutePath,
            workspaceDir.absolutePath,
            tmpDir.absolutePath,
            applicationInfo.nativeLibraryDir,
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

        if (!storageReady && !prefs().getBoolean(KEY_STORAGE_PROMPTED, false)) {
            prefs().edit().putBoolean(KEY_STORAGE_PROMPTED, true).apply()
            requestStoragePermission()
        } else if (isTermuxInstalled() && !hasTermuxPermission() && !prefs().getBoolean(KEY_TERMUX_PROMPTED, false)) {
            prefs().edit().putBoolean(KEY_TERMUX_PROMPTED, true).apply()
            requestTermuxPermission()
        }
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
                if (!hideOverlayPref) {
                    overlayPanel.visibility = View.VISIBLE
                }
            }
            if (statusLines.size >= MAX_STATUS_LINES) {
                statusLines.removeFirst()
            }
            statusLines.addLast(if (isError) "ERR: $message" else message)
            statusOverlay.text = statusLines.joinToString("\n")
            statusScroll.post { statusScroll.fullScroll(View.FOCUS_DOWN) }
        }
    }

    fun onFirstFrameDrawn() {
        runOnUiThread {
            if (!::overlayPanel.isInitialized) return@runOnUiThread
            if (!hasNativeError) {
                overlayPanel.visibility = View.GONE
            }
        }
    }

    /**
     * Executes an HTTP(S) request on behalf of `exthost::request` (Open VSX gallery, VSIX downloads, etc.).
     * Returns `[4-byte big-endian HTTP status][response body]`, or `[0,0,0,0][UTF-8 error message]` on failure.
     */
    fun httpRequest(
        url: String,
        method: String,
        headers: Array<String>,
        body: ByteArray?,
        timeoutMs: Int,
    ): ByteArray {
        try {
            var currentUrl = URL(url)
            var currentMethod = method
            var currentBody = body
            var redirects = 0
            while (true) {
                val conn = (currentUrl.openConnection() as HttpURLConnection).apply {
                    requestMethod = currentMethod
                    instanceFollowRedirects = false
                    connectTimeout = timeoutMs.coerceIn(1_000, 120_000)
                    readTimeout = timeoutMs.coerceIn(1_000, 120_000)
                    useCaches = false
                    doInput = true
                }
                var hasAcceptEncoding = false
                var hasUserAgent = false
                var i = 0
                while (i + 1 < headers.size) {
                    val name = headers[i]
                    val value = headers[i + 1]
                    if (name.equals("Accept-Encoding", ignoreCase = true)) hasAcceptEncoding = true
                    if (name.equals("User-Agent", ignoreCase = true)) hasUserAgent = true
                    conn.addRequestProperty(name, value)
                    i += 2
                }
                if (!hasAcceptEncoding) {
                    conn.setRequestProperty("Accept-Encoding", "gzip")
                }
                if (!hasUserAgent) {
                    conn.setRequestProperty("User-Agent", "RSCode/1.150.0 (Android)")
                }
                if (currentBody != null) {
                    conn.doOutput = true
                    conn.setFixedLengthStreamingMode(currentBody.size)
                    conn.outputStream.use { it.write(currentBody) }
                }

                val status = conn.responseCode
                if (status in listOf(301, 302, 303, 307, 308) && redirects < 10) {
                    val location = conn.getHeaderField("Location")
                    conn.disconnect()
                    if (location.isNullOrBlank()) {
                        return packHttpResult(status, ByteArray(0))
                    }
                    val nextUrl = URL(currentUrl, location)
                    if (currentUrl.protocol.equals("https", ignoreCase = true) &&
                        nextUrl.protocol.equals("http", ignoreCase = true)
                    ) {
                        return packHttpError("Refused HTTPS to HTTP redirect to $nextUrl")
                    }
                    if (status == 303 || ((status == 301 || status == 302) && currentMethod == "POST")) {
                        currentMethod = "GET"
                        currentBody = null
                    }
                    currentUrl = nextUrl
                    redirects += 1
                    continue
                }

                val rawStream = if (status in 200..399) conn.inputStream else conn.errorStream
                val responseBytes = if (rawStream == null) {
                    ByteArray(0)
                } else {
                    val encoding = conn.contentEncoding ?: ""
                    val stream = if (encoding.contains("gzip", ignoreCase = true)) {
                        GZIPInputStream(rawStream)
                    } else {
                        rawStream
                    }
                    stream.use { it.readBytes() }
                }
                conn.disconnect()
                return packHttpResult(status, responseBytes)
            }
        } catch (t: Throwable) {
            return packHttpError("${t.javaClass.simpleName}: ${t.message ?: "unknown error"}")
        }
    }

    private fun packHttpResult(status: Int, body: ByteArray): ByteArray {
        val out = ByteArrayOutputStream(4 + body.size)
        out.write((status ushr 24) and 0xFF)
        out.write((status ushr 16) and 0xFF)
        out.write((status ushr 8) and 0xFF)
        out.write(status and 0xFF)
        out.write(body)
        return out.toByteArray()
    }

    private fun packHttpError(message: String): ByteArray {
        return packHttpResult(0, message.toByteArray(Charsets.UTF_8))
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
