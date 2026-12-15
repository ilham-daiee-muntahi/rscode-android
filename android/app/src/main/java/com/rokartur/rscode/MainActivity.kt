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
import android.provider.DocumentsContract
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.provider.Settings
import android.system.Os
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
import androidx.activity.result.contract.ActivityResultContracts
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
    private val statusLines = ArrayDeque<String>()
    private var hasNativeError = false
    private val frameScheduled = AtomicBoolean(false)
    private var surfaceReady: Boolean = false
    private var pendingFileDialogId: Long = 0L
    private var pendingFileDialogMode: Int = 0
    private var pendingFileDialogResult: Pair<Long, Array<String>>? = null

    private fun deliverFileDialogResult(requestId: Long, paths: Array<String>) {
        pendingFileDialogResult = requestId to paths
        if (surfaceReady && ::surfaceView.isInitialized) {
            surfaceView.post { flushPendingFileDialogResult() }
        }
    }

    private fun flushPendingFileDialogResult() {
        if (!surfaceReady) return
        val pending = pendingFileDialogResult ?: return
        pendingFileDialogResult = null
        NativeBridge.nativeFileDialogResult(pending.first, pending.second)
        requestFrame()
    }

    internal fun onSurfaceCreatedReady() {
        surfaceReady = true
        frameScheduled.set(false)
        if (::surfaceView.isInitialized) {
            surfaceView.post {
                flushPendingFileDialogResult()
                requestFrame()
            }
        }
    }

    internal fun onSurfaceDestroyedCleared() {
        surfaceReady = false
        frameScheduled.set(false)
    }

    private val filePickerLauncher =
        registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
            val requestId = pendingFileDialogId
            val mode = pendingFileDialogMode
            pendingFileDialogId = 0L
            if (requestId == 0L) return@registerForActivityResult
            if (result.resultCode != RESULT_OK || result.data == null) {
                deliverFileDialogResult(requestId, emptyArray())
                return@registerForActivityResult
            }
            val data = result.data!!
            val uris = mutableListOf<Uri>()
            val clip = data.clipData
            if (clip != null && clip.itemCount > 0) {
                for (i in 0 until clip.itemCount) {
                    clip.getItemAt(i)?.uri?.let { uris.add(it) }
                }
            } else {
                data.data?.let { uris.add(it) }
            }
            val isTree = mode == 1
            val isSave = mode == 2
            val resolved = uris.mapNotNull { resolveSafUriToPath(it, isTree, isSave) }
            if (resolved.isNotEmpty()) {
                onNativeStatus("Picked: ${resolved.joinToString(", ")}", false)
            }
            deliverFileDialogResult(requestId, resolved.toTypedArray())
        }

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
        setupToolSymlinks(appRoot)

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
        if (surfaceReady) {
            frameScheduled.set(false)
            flushPendingFileDialogResult()
            requestFrame()
        }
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

    fun openDebugOverlay() {
        runOnUiThread {
            if (!::overlayPanel.isInitialized) return@runOnUiThread
            hideOverlayPref = false
            overlayPanel.visibility = View.VISIBLE
        }
    }

    fun openSystemFilePicker(
        requestId: Long,
        mode: Int,
        multiple: Boolean,
        suggestedName: String,
    ) {
        runOnUiThread {
            if (pendingFileDialogId != 0L) {
                NativeBridge.nativeFileDialogResult(pendingFileDialogId, emptyArray())
            }
            pendingFileDialogId = requestId
            pendingFileDialogMode = mode
            try {
                val intent = when (mode) {
                    1 -> Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).apply {
                        addFlags(
                            Intent.FLAG_GRANT_READ_URI_PERMISSION or
                                Intent.FLAG_GRANT_WRITE_URI_PERMISSION or
                                Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION,
                        )
                    }
                    2 -> Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
                        addCategory(Intent.CATEGORY_OPENABLE)
                        type = "*/*"
                        putExtra(Intent.EXTRA_TITLE, suggestedName.ifBlank { "untitled.txt" })
                    }
                    else -> Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                        addCategory(Intent.CATEGORY_OPENABLE)
                        type = "*/*"
                        putExtra(Intent.EXTRA_ALLOW_MULTIPLE, multiple)
                    }
                }
                filePickerLauncher.launch(intent)
            } catch (t: Throwable) {
                pendingFileDialogId = 0L
                onNativeStatus("System file picker error: ${t.message}", true)
                NativeBridge.nativeFileDialogResult(requestId, emptyArray())
            }
        }
    }

    private fun resolveSafUriToPath(uri: Uri, isTree: Boolean, isSave: Boolean): String? {
        runCatching {
            contentResolver.takePersistableUriPermission(
                uri,
                Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION,
            )
        }
        if ("file".equals(uri.scheme, ignoreCase = true)) {
            return uri.path
        }

        val authority = uri.authority ?: ""
        if (isTree || DocumentsContract.isTreeUri(uri)) {
            val treeId = runCatching { DocumentsContract.getTreeDocumentId(uri) }.getOrNull()
            if (treeId != null) {
                val resolved = resolveExternalStorageDocId(treeId)
                if (resolved != null) return resolved
            }
            onNativeStatus("Selected folder is not on local storage ($uri)", true)
            return null
        }

        if (DocumentsContract.isDocumentUri(this, uri)) {
            val docId = runCatching { DocumentsContract.getDocumentId(uri) }.getOrNull()
            if (docId != null) {
                if (authority == "com.android.externalstorage.documents") {
                    val resolved = resolveExternalStorageDocId(docId)
                    if (resolved != null) return resolved
                } else if (authority == "com.android.providers.downloads.documents") {
                    if (docId.startsWith("raw:")) {
                        return docId.removePrefix("raw:")
                    }
                    val numId = docId.removePrefix("msf:").toLongOrNull()
                    if (numId != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                        val dlUri = Uri.withAppendedPath(MediaStore.Downloads.EXTERNAL_CONTENT_URI, numId.toString())
                        val dataPath = queryMediaStorePath(dlUri)
                        if (!dataPath.isNullOrBlank() && File(dataPath).exists()) {
                            return dataPath
                        }
                    }
                }
            }
        }

        // Fallback for cloud / third-party content URIs: import into /storage/emulated/0/RSCode/imported.
        val displayName = queryDisplayName(uri)
            ?.replace('/', '_')
            ?.ifBlank { null }
            ?: "imported_${System.currentTimeMillis()}"
        val importRoot = if (hasStoragePermission()) {
            File("/storage/emulated/0/RSCode/imported")
        } else {
            File(filesDir, "imported")
        }
        importRoot.mkdirs()
        val target = File(importRoot, displayName)
        if (!isSave) {
            runCatching {
                contentResolver.openInputStream(uri)?.use { input ->
                    target.outputStream().use { output -> input.copyTo(output) }
                }
            }.onFailure { err ->
                onNativeStatus("Failed importing $displayName: ${err.message}", true)
                return null
            }
        }
        return target.absolutePath
    }

    private fun resolveExternalStorageDocId(docId: String): String? {
        val colon = docId.indexOf(':')
        val volume = if (colon >= 0) docId.substring(0, colon) else docId
        val rel = if (colon >= 0) docId.substring(colon + 1) else ""
        return if (volume.equals("primary", ignoreCase = true) || volume.equals("home", ignoreCase = true)) {
            val base = if (volume.equals("home", ignoreCase = true)) "/storage/emulated/0/Documents" else "/storage/emulated/0"
            if (rel.isEmpty()) base else "$base/$rel"
        } else {
            val candidate = if (rel.isEmpty()) "/storage/$volume" else "/storage/$volume/$rel"
            if (File("/storage/$volume").exists()) candidate else null
        }
    }

    private fun queryDisplayName(uri: Uri): String? {
        return runCatching {
            contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
                if (cursor.moveToFirst()) cursor.getString(0) else null
            }
        }.getOrNull()
    }

    private fun queryMediaStorePath(uri: Uri): String? {
        return runCatching {
            contentResolver.query(uri, arrayOf(MediaStore.MediaColumns.DATA), null, null, null)?.use { cursor ->
                if (cursor.moveToFirst()) cursor.getString(0) else null
            }
        }.getOrNull()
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

    private fun setupToolSymlinks(appRoot: File) {
        val nativeLibDir = applicationInfo.nativeLibraryDir ?: return
        val binDir = File(appRoot, "usr/bin").apply { mkdirs() }
        val tools = mapOf(
            "python3" to "libpython.so",
            "python" to "libpython.so",
            "node" to "libnode.so",
        )
        for ((name, soName) in tools) {
            val target = File(nativeLibDir, soName)
            if (!target.exists()) continue
            val link = File(binDir, name)
            val linkExists = try {
                Os.lstat(link.absolutePath)
                true
            } catch (_: Exception) {
                false
            }
            if (linkExists) {
                val current = runCatching { Os.readlink(link.absolutePath) }.getOrNull()
                if (current == target.absolutePath) continue
                runCatching { link.delete() }
            }
            runCatching {
                Os.symlink(target.absolutePath, link.absolutePath)
            }.onFailure { err ->
                onNativeStatus("Tool symlink $name failed: ${err.message}", true)
            }
        }
    }
}
