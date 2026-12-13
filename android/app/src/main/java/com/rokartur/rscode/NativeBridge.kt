package com.rokartur.rscode

import android.view.Surface

internal object NativeBridge {
    init {
        System.loadLibrary("rscode_android")
    }

    external fun nativeInit(
        activity: MainActivity,
        appRoot: String,
        userData: String,
        homeDir: String,
        workspaceDir: String,
        widthPx: Int,
        heightPx: Int,
        density: Float,
        refreshHz: Float,
        darkMode: Boolean,
    )

    external fun nativeSurfaceCreated(surface: Surface, widthPx: Int, heightPx: Int, density: Float)
    external fun nativeSurfaceChanged(widthPx: Int, heightPx: Int, density: Float)
    external fun nativeSurfaceDestroyed()
    external fun nativeVsyncFrame()

    external fun nativeTouchEvent(
        action: Int,
        pointerId: Int,
        xPx: Float,
        yPx: Float,
        toolType: Int,
        buttonState: Int,
        metaState: Int,
    )

    external fun nativeScrollEvent(
        xPx: Float,
        yPx: Float,
        dx: Float,
        dy: Float,
        metaState: Int,
    )

    external fun nativeKeyEvent(
        down: Boolean,
        keyCode: Int,
        unicodeChar: Int,
        metaState: Int,
        repeatCount: Int,
    )

    external fun nativeImeCommitText(text: String)
    external fun nativeImeSetComposingText(text: String)
    external fun nativeImeFinishComposing()
    external fun nativeImeDeleteSurrounding(before: Int, after: Int)

    external fun nativeInsetsChanged(
        topPx: Float,
        rightPx: Float,
        bottomPx: Float,
        leftPx: Float,
        imeBottomPx: Float,
    )

    external fun nativeAppearanceChanged(darkMode: Boolean)
    external fun nativeLifecycleChanged(phase: Int)
    external fun nativeMemoryWarning()
    external fun nativeBackPressed()
}
