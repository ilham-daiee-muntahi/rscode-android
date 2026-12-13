//! Host-bridge types and queues connecting the Android JVM/Activity layer to `gpui_android`.

use gpui::AppLifecyclePhase;
use parking_lot::{Condvar, Mutex};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::{Arc, OnceLock};

#[cfg(target_os = "android")]
#[link(name = "android")]
unsafe extern "C" {
    fn ANativeWindow_acquire(window: *mut c_void);
    fn ANativeWindow_release(window: *mut c_void);
}

/// Owned handle to an Android `ANativeWindow*`, retaining a reference via
/// `ANativeWindow_acquire` until dropped.
#[derive(Debug)]
pub struct SurfaceHandle {
    ptr: NonNull<c_void>,
}

// SAFETY: `ANativeWindow` uses internal atomic reference counting (`ANativeWindow_acquire` /
// `ANativeWindow_release`) and is safe to pass to the GPUI main thread before surface creation.
unsafe impl Send for SurfaceHandle {}
// SAFETY: Sharing a read-only `ANativeWindow*` pointer across threads is safe per NDK docs.
unsafe impl Sync for SurfaceHandle {}

impl SurfaceHandle {
    /// Takes ownership of an already-acquired `ANativeWindow*` pointer (e.g., returned by
    /// `ANativeWindow_fromSurface`) and releases it on drop.
    ///
    /// # Safety
    ///
    /// `ptr` must be a valid non-null `ANativeWindow*` pointer with an owned reference.
    pub unsafe fn from_raw_owned(ptr: NonNull<c_void>) -> Self {
        Self { ptr }
    }

    /// Returns the underlying raw `ANativeWindow*` pointer.
    pub fn as_non_null(&self) -> NonNull<c_void> {
        self.ptr
    }
}

impl Clone for SurfaceHandle {
    fn clone(&self) -> Self {
        #[cfg(target_os = "android")]
        // SAFETY: `self.ptr` is an acquired `ANativeWindow*` that remains valid while `&self` exists.
        unsafe {
            ANativeWindow_acquire(self.ptr.as_ptr());
        }
        Self { ptr: self.ptr }
    }
}

impl Drop for SurfaceHandle {
    fn drop(&mut self) {
        #[cfg(target_os = "android")]
        // SAFETY: Paired with `ANativeWindow_acquire` on construction/clone.
        unsafe {
            ANativeWindow_release(self.ptr.as_ptr());
        }
    }
}

/// Touch action constants matching Android `MotionEvent.getActionMasked()`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchAction {
    Down,
    Move,
    Up,
    Cancel,
}

/// Touch/pointer payload forwarded from Android `View.onTouchEvent`.
#[derive(Clone, Copy, Debug)]
pub struct AndroidTouchEvent {
    pub action: TouchAction,
    pub pointer_id: i32,
    pub x_px: f32,
    pub y_px: f32,
    pub tool_type: i32,
    pub button_state: i32,
    pub meta_state: i32,
}

/// Key payload forwarded from Android `KeyEvent`.
#[derive(Clone, Debug)]
pub struct AndroidKeyEvent {
    pub down: bool,
    pub key: String,
    pub key_char: Option<String>,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
    pub is_held: bool,
}

/// Window safe-area and IME insets in physical pixels.
#[derive(Clone, Copy, Debug, Default)]
pub struct AndroidInsets {
    pub top_px: f32,
    pub right_px: f32,
    pub bottom_px: f32,
    pub left_px: f32,
    pub ime_bottom_px: f32,
}

/// Initial display metrics captured before `AndroidPlatform::run`.
#[derive(Clone, Copy, Debug)]
pub struct InitialDisplayState {
    pub width_px: u32,
    pub height_px: u32,
    pub scale_factor: f32,
    pub refresh_hz: f32,
    pub dark_mode: bool,
}

impl Default for InitialDisplayState {
    fn default() -> Self {
        Self {
            width_px: 1080,
            height_px: 2400,
            scale_factor: 2.5,
            refresh_hz: 60.0,
            dark_mode: true,
        }
    }
}

/// Events delivered from the Android JVM/Activity thread to the GPUI main thread.
pub enum HostEvent {
    SurfaceCreated {
        surface: SurfaceHandle,
        width_px: u32,
        height_px: u32,
        scale_factor: f32,
    },
    SurfaceResized {
        width_px: u32,
        height_px: u32,
        scale_factor: f32,
    },
    SurfaceDestroyed(std::sync::mpsc::Sender<()>),
    VsyncFrame,
    Touch(AndroidTouchEvent),
    Scroll {
        x_px: f32,
        y_px: f32,
        dx: f32,
        dy: f32,
        ctrl: bool,
        alt: bool,
        shift: bool,
        meta: bool,
    },
    Key(AndroidKeyEvent),
    ImeCommitText(String),
    ImeSetComposing(String),
    ImeFinishComposing,
    ImeDeleteSurrounding {
        before_utf16: i32,
        after_utf16: i32,
    },
    InsetsChanged(AndroidInsets),
    AppearanceChanged {
        dark_mode: bool,
    },
    Lifecycle(AppLifecyclePhase),
    MemoryWarning,
    BackPressed,
    OpenUrls(Vec<String>),
    Quit,
}

/// Callbacks implemented by the JNI host layer (`NativeBridge`) so `gpui_android`
/// can control Android UI features without depending on `jni` directly.
pub trait HostCallbacks: Send + Sync + 'static {
    fn show_soft_keyboard(&self);
    fn hide_soft_keyboard(&self);
    fn read_clipboard(&self) -> Option<String>;
    fn write_clipboard(&self, text: &str);
    fn open_url(&self, url: &str);
    fn request_frame(&self);
    fn quit(&self);
    fn report_status(&self, status: &str, is_error: bool);
    fn report_first_frame(&self);
}

struct SharedHost {
    events: Mutex<VecDeque<HostEvent>>,
    wake: Condvar,
    initial_display: Mutex<InitialDisplayState>,
}

static SHARED_HOST: OnceLock<SharedHost> = OnceLock::new();
static CALLBACKS: OnceLock<Arc<dyn HostCallbacks>> = OnceLock::new();

fn shared() -> &'static SharedHost {
    SHARED_HOST.get_or_init(|| SharedHost {
        events: Mutex::new(VecDeque::new()),
        wake: Condvar::new(),
        initial_display: Mutex::new(InitialDisplayState::default()),
    })
}

/// Registers the Android host callback implementation (called once during `nativeInit`).
pub fn set_host_callbacks(callbacks: Arc<dyn HostCallbacks>) {
    let _ = CALLBACKS.set(callbacks);
}

pub(crate) fn callbacks() -> Option<&'static Arc<dyn HostCallbacks>> {
    CALLBACKS.get()
}

/// Reports a non-fatal startup/diagnostic status message to the Android host UI.
pub fn report_status(message: &str) {
    if let Some(callbacks) = callbacks() {
        callbacks.report_status(message, false);
    }
}

/// Reports an error or panic message to the Android host UI.
pub fn report_error(message: &str) {
    if let Some(callbacks) = callbacks() {
        callbacks.report_status(message, true);
    }
}

/// Notifies the Android host UI that the first GPU frame was presented successfully.
pub fn report_first_frame() {
    if let Some(callbacks) = callbacks() {
        callbacks.report_first_frame();
    }
}

/// Sets the initial screen metrics before the GPUI main thread starts.
pub fn set_initial_display(state: InitialDisplayState) {
    *shared().initial_display.lock() = state;
}

pub(crate) fn initial_display() -> InitialDisplayState {
    *shared().initial_display.lock()
}

/// Enqueues a host event and wakes the GPUI main loop.
pub fn send_host_event(event: HostEvent) {
    let host = shared();
    host.events.lock().push_back(event);
    host.wake.notify_all();
}

/// Wakes the GPUI main loop (used when a runnable is dispatched to the main thread).
pub(crate) fn notify_main_loop() {
    shared().wake.notify_all();
}

/// Drains all currently queued host events without blocking.
pub(crate) fn drain_events(out: &mut Vec<HostEvent>) {
    let mut events = shared().events.lock();
    out.extend(events.drain(..));
}

/// Blocks until either a host event arrives or `wake` is notified (e.g. by a main-thread runnable).
pub(crate) fn wait_for_event_or_wakeup(has_pending_main_work: impl Fn() -> bool) {
    let host = shared();
    let mut events = host.events.lock();
    while events.is_empty() && !has_pending_main_work() {
        host.wake.wait(&mut events);
    }
}
