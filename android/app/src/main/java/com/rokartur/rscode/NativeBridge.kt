package com.rokartur.rscode

import android.view.Surface

internal object NativeBridge {
    init {
        System.loadLibrary("rscode_android")
    }

    @JvmStatic
    external fun nativeInit(
        activity: MainActivity,
        appRoot: String,
        userData: String,
        homeDir: String,
        workspaceDir: String,
        tmpDir: String,
        nativeLibDir: String,
        widthPx: Int,
        heightPx: Int,
        density: Float,
        refreshHz: Float,
        darkMode: Boolean,
    )

    @JvmStatic
    external fun nativeRunFeatureTests(reportDir: String)

    @JvmStatic
    external fun nativeFileDialogResult(requestId: Long, paths: Array<String>)

    @JvmStatic
    external fun nativeSurfaceCreated(surface: Surface, widthPx: Int, heightPx: Int, density: Float)
    @JvmStatic
    external fun nativeSurfaceChanged(widthPx: Int, heightPx: Int, density: Float)
    @JvmStatic
    external fun nativeSurfaceDestroyed()
    @JvmStatic
    external fun nativeVsyncFrame()

    @JvmStatic
    external fun nativeTouchEvent(
        action: Int,
        pointerId: Int,
        xPx: Float,
        yPx: Float,
        toolType: Int,
        buttonState: Int,
        metaState: Int,
    )

    @JvmStatic
    external fun nativeScrollEvent(
        xPx: Float,
        yPx: Float,
        dx: Float,
        dy: Float,
        metaState: Int,
    )

    @JvmStatic
    external fun nativeKeyEvent(
        down: Boolean,
        keyCode: Int,
        unicodeChar: Int,
        metaState: Int,
        repeatCount: Int,
    )

    @JvmStatic
    external fun nativeImeCommitText(text: String)
    @JvmStatic
    external fun nativeImeSetComposingText(text: String)
    @JvmStatic
    external fun nativeImeFinishComposing()
    @JvmStatic
    external fun nativeImeDeleteSurrounding(before: Int, after: Int)

    @JvmStatic
    external fun nativeInsetsChanged(
        topPx: Float,
        rightPx: Float,
        bottomPx: Float,
        leftPx: Float,
        imeBottomPx: Float,
    )

    @JvmStatic
    external fun nativeAppearanceChanged(darkMode: Boolean)
    @JvmStatic
    external fun nativeLifecycleChanged(phase: Int)
    @JvmStatic
    external fun nativeMemoryWarning()
    @JvmStatic
    external fun nativeBackPressed()
}
