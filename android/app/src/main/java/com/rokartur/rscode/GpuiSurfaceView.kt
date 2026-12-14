package com.rokartur.rscode

import android.content.Context
import android.text.InputType
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection

internal class GpuiSurfaceView(context: Context) : SurfaceView(context), SurfaceHolder.Callback {

    init {
        isFocusable = true
        isFocusableInTouchMode = true
        holder.addCallback(this)
    }

    override fun surfaceCreated(holder: SurfaceHolder) {
        val metrics = resources.displayMetrics
        val frame = holder.surfaceFrame
        val w = frame.width().takeIf { it > 0 } ?: width.takeIf { it > 0 } ?: metrics.widthPixels
        val h = frame.height().takeIf { it > 0 } ?: height.takeIf { it > 0 } ?: metrics.heightPixels
        NativeBridge.nativeSurfaceCreated(
            holder.surface,
            w.coerceAtLeast(1),
            h.coerceAtLeast(1),
            metrics.density,
        )
        (context as? MainActivity)?.onSurfaceCreatedReady()
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        val density = resources.displayMetrics.density
        NativeBridge.nativeSurfaceChanged(
            width.coerceAtLeast(1),
            height.coerceAtLeast(1),
            density,
        )
    }

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        (context as? MainActivity)?.onSurfaceDestroyedCleared()
        NativeBridge.nativeSurfaceDestroyed()
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        val action = event.actionMasked
        val index = event.actionIndex
        if (action == MotionEvent.ACTION_MOVE) {
            for (i in 0 until event.pointerCount) {
                NativeBridge.nativeTouchEvent(
                    action,
                    event.getPointerId(i),
                    event.getX(i),
                    event.getY(i),
                    event.getToolType(i),
                    event.buttonState,
                    event.metaState,
                )
            }
        } else {
            if (action == MotionEvent.ACTION_DOWN) {
                requestFocus()
            }
            NativeBridge.nativeTouchEvent(
                action,
                event.getPointerId(index),
                event.getX(index),
                event.getY(index),
                event.getToolType(index),
                event.buttonState,
                event.metaState,
            )
        }
        return true
    }

    override fun onGenericMotionEvent(event: MotionEvent): Boolean {
        if (event.actionMasked == MotionEvent.ACTION_SCROLL) {
            val dx = event.getAxisValue(MotionEvent.AXIS_HSCROLL)
            val dy = event.getAxisValue(MotionEvent.AXIS_VSCROLL)
            NativeBridge.nativeScrollEvent(event.x, event.y, dx, dy, event.metaState)
            return true
        }
        return super.onGenericMotionEvent(event)
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean {
        if (keyCode == KeyEvent.KEYCODE_BACK) {
            return super.onKeyDown(keyCode, event)
        }
        NativeBridge.nativeKeyEvent(
            true,
            keyCode,
            event.unicodeChar,
            event.metaState,
            event.repeatCount,
        )
        return true
    }

    override fun onKeyUp(keyCode: Int, event: KeyEvent): Boolean {
        if (keyCode == KeyEvent.KEYCODE_BACK) {
            return super.onKeyUp(keyCode, event)
        }
        NativeBridge.nativeKeyEvent(
            false,
            keyCode,
            event.unicodeChar,
            event.metaState,
            0,
        )
        return true
    }

    override fun onCheckIsTextEditor(): Boolean = true

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection {
        outAttrs.inputType = InputType.TYPE_CLASS_TEXT or
            InputType.TYPE_TEXT_FLAG_MULTI_LINE or
            InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN or
            EditorInfo.IME_FLAG_NO_EXTRACT_UI or
            EditorInfo.IME_ACTION_NONE
        return GpuiInputConnection(this)
    }

    private class GpuiInputConnection(targetView: SurfaceView) : BaseInputConnection(targetView, false) {
        override fun commitText(text: CharSequence?, newCursorPosition: Int): Boolean {
            if (!text.isNullOrEmpty()) {
                NativeBridge.nativeImeCommitText(text.toString())
            }
            return true
        }

        override fun setComposingText(text: CharSequence?, newCursorPosition: Int): Boolean {
            NativeBridge.nativeImeSetComposingText(text?.toString() ?: "")
            return true
        }

        override fun finishComposingText(): Boolean {
            NativeBridge.nativeImeFinishComposing()
            return true
        }

        override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
            NativeBridge.nativeImeDeleteSurrounding(beforeLength, afterLength)
            return true
        }

        override fun sendKeyEvent(event: KeyEvent): Boolean {
            val down = event.action == KeyEvent.ACTION_DOWN
            if (event.action == KeyEvent.ACTION_DOWN || event.action == KeyEvent.ACTION_UP) {
                NativeBridge.nativeKeyEvent(
                    down,
                    event.keyCode,
                    event.unicodeChar,
                    event.metaState,
                    event.repeatCount,
                )
            }
            return true
        }
    }
}
