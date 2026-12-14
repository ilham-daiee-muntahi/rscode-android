//! Android `PlatformWindow` backed by `ANativeWindow` + `gpui_wgpu::WgpuRenderer`.

use crate::display::AndroidDisplay;
use crate::host::{self, AndroidInsets, AndroidKeyEvent, AndroidTouchEvent, SurfaceHandle, TouchAction};
use futures::channel::oneshot;
use gpui::{
    AnyWindowHandle, Bounds, Capslock, DevicePixels, DispatchEventResult, Edges, GpuSpecs,
    HeadlessAtlas, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, ModifiersChangedEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformAtlas,
    PlatformDisplay, PlatformInput, PlatformInputHandler, PlatformWindow, Point, PromptButton,
    PromptLevel, RequestFrameOptions, Scene, ScrollDelta, ScrollEvent, ScrollSource, Size,
    TextInputStateChange, TouchPhase, WindowAppearance, WindowBackgroundAppearance, WindowBounds,
    WindowControlArea, WindowInsets, WindowParams, WindowVisibility, point, px, size,
};
use gpui_wgpu::{GpuContext, WgpuRenderer, WgpuSurfaceConfig, wgpu};
use raw_window_handle::{
    AndroidDisplayHandle, AndroidNdkWindowHandle, DisplayHandle, HandleError, HasDisplayHandle,
    HasWindowHandle, WindowHandle,
};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::{Duration, Instant};

const TOUCH_SLOP_DP: f32 = 8.0;
const DOUBLE_TAP_MS: u128 = 300;
const DOUBLE_TAP_SLOP_DP: f32 = 24.0;
const LONG_PRESS_DURATION: Duration = Duration::from_millis(500);
const FLING_DECAY_PER_FRAME: f32 = 0.92;
const FLING_MIN_VELOCITY_DP: f32 = 0.8;

#[derive(Clone, Debug)]
pub(crate) struct AndroidRawWindow {
    surface: SurfaceHandle,
}

impl AndroidRawWindow {
    fn new(surface: SurfaceHandle) -> Self {
        Self { surface }
    }
}

impl HasWindowHandle for AndroidRawWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let handle = AndroidNdkWindowHandle::new(self.surface.as_non_null());
        // SAFETY: `self.surface` retains a valid `ANativeWindow*` reference for `&self`'s lifetime.
        Ok(unsafe { WindowHandle::borrow_raw(handle.into()) })
    }
}

impl HasDisplayHandle for AndroidRawWindow {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        let handle = AndroidDisplayHandle::new();
        // SAFETY: `AndroidDisplayHandle` is an empty unit handle valid for the process lifetime.
        Ok(unsafe { DisplayHandle::borrow_raw(handle.into()) })
    }
}

pub(crate) struct CallbackSlot<T>(RefCell<Option<T>>);

impl<T> Default for CallbackSlot<T> {
    fn default() -> Self {
        Self(RefCell::new(None))
    }
}

impl<T> CallbackSlot<T> {
    pub fn set(&self, callback: T) {
        *self.0.borrow_mut() = Some(callback);
    }

    pub fn clear(&self) {
        *self.0.borrow_mut() = None;
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        let mut slot = self.0.borrow_mut().take()?;
        let result = f(&mut slot);
        let mut current = self.0.borrow_mut();
        if current.is_none() {
            *current = Some(slot);
        }
        Some(result)
    }

    pub fn take(&self) -> Option<T> {
        self.0.borrow_mut().take()
    }
}

struct TouchGestureTracker {
    active_pointer: Option<i32>,
    down_pos: Point<Pixels>,
    last_pos: Point<Pixels>,
    down_time: Instant,
    last_move_time: Instant,
    scrolling: bool,
    long_pressed: bool,
    velocity: Point<f32>,
    fling_velocity: Point<f32>,
    fling_origin: Point<Pixels>,
    last_tap_time: Option<Instant>,
    last_tap_pos: Point<Pixels>,
    tap_count: usize,
}

impl Default for TouchGestureTracker {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            active_pointer: None,
            down_pos: Point::default(),
            last_pos: Point::default(),
            down_time: now,
            last_move_time: now,
            scrolling: false,
            long_pressed: false,
            velocity: Point::default(),
            fling_velocity: Point::default(),
            fling_origin: Point::default(),
            last_tap_time: None,
            last_tap_pos: Point::default(),
            tap_count: 0,
        }
    }
}

pub(crate) struct AndroidWindowInner {
    display: Rc<AndroidDisplay>,
    gpu_context: GpuContext,
    renderer: RefCell<Option<WgpuRenderer>>,
    fallback_atlas: Arc<HeadlessAtlas>,
    raw_window: RefCell<Option<AndroidRawWindow>>,
    logical_size: Cell<Size<Pixels>>,
    scale_factor: Cell<f32>,
    appearance: Cell<WindowAppearance>,
    insets: RefCell<WindowInsets>,
    active: Cell<bool>,
    visibility: Cell<WindowVisibility>,
    frame_pending: Cell<bool>,
    needs_redraw: Cell<bool>,
    force_next_render: Cell<bool>,
    first_frame_presented: Cell<bool>,
    draw_retry_count: Cell<u32>,
    input_handler: RefCell<Option<PlatformInputHandler>>,
    mouse_position: Cell<Point<Pixels>>,
    modifiers: Cell<Modifiers>,
    capslock: Cell<Capslock>,
    touch: RefCell<TouchGestureTracker>,

    on_request_frame: CallbackSlot<Box<dyn FnMut(RequestFrameOptions)>>,
    on_input: CallbackSlot<Box<dyn FnMut(PlatformInput) -> DispatchEventResult>>,
    on_active_status_change: CallbackSlot<Box<dyn FnMut(bool)>>,
    on_visibility_change: CallbackSlot<Box<dyn FnMut(WindowVisibility)>>,
    on_hover_status_change: CallbackSlot<Box<dyn FnMut(bool)>>,
    on_resize: CallbackSlot<Box<dyn FnMut(Size<Pixels>, f32)>>,
    on_moved: CallbackSlot<Box<dyn FnMut()>>,
    on_display_changed: CallbackSlot<Box<dyn FnMut()>>,
    on_should_close: CallbackSlot<Box<dyn FnMut() -> bool>>,
    on_hit_test_window_control: CallbackSlot<Box<dyn FnMut() -> Option<WindowControlArea>>>,
    on_close: CallbackSlot<Box<dyn FnOnce()>>,
    on_appearance_changed: CallbackSlot<Box<dyn FnMut()>>,
    on_insets_changed: CallbackSlot<Box<dyn FnMut(WindowInsets)>>,
    back_handler: CallbackSlot<Box<dyn FnMut()>>,
    back_enabled: Cell<bool>,
}

pub(crate) struct AndroidWindow {
    inner: Rc<AndroidWindowInner>,
    registry: Rc<RefCell<Vec<Weak<AndroidWindowInner>>>>,
}

impl AndroidWindow {
    pub fn new(
        display: Rc<AndroidDisplay>,
        gpu_context: GpuContext,
        appearance: WindowAppearance,
        insets: WindowInsets,
        _handle: AnyWindowHandle,
        _options: WindowParams,
        registry: Rc<RefCell<Vec<Weak<AndroidWindowInner>>>>,
    ) -> Self {
        let bounds = display.bounds();
        let initial = host::initial_display();
        let scale = initial.scale_factor.max(0.5);
        let inner = Rc::new(AndroidWindowInner {
            display,
            gpu_context,
            renderer: RefCell::new(None),
            fallback_atlas: Arc::new(HeadlessAtlas::default()),
            raw_window: RefCell::new(None),
            logical_size: Cell::new(bounds.size),
            scale_factor: Cell::new(scale),
            appearance: Cell::new(appearance),
            insets: RefCell::new(insets),
            active: Cell::new(true),
            visibility: Cell::new(WindowVisibility::Visible),
            frame_pending: Cell::new(false),
            needs_redraw: Cell::new(true),
            force_next_render: Cell::new(false),
            first_frame_presented: Cell::new(false),
            draw_retry_count: Cell::new(0),
            input_handler: RefCell::new(None),
            mouse_position: Cell::new(Point::default()),
            modifiers: Cell::new(Modifiers::default()),
            capslock: Cell::new(Capslock::default()),
            touch: RefCell::new(TouchGestureTracker::default()),
            on_request_frame: CallbackSlot::default(),
            on_input: CallbackSlot::default(),
            on_active_status_change: CallbackSlot::default(),
            on_visibility_change: CallbackSlot::default(),
            on_hover_status_change: CallbackSlot::default(),
            on_resize: CallbackSlot::default(),
            on_moved: CallbackSlot::default(),
            on_display_changed: CallbackSlot::default(),
            on_should_close: CallbackSlot::default(),
            on_hit_test_window_control: CallbackSlot::default(),
            on_close: CallbackSlot::default(),
            on_appearance_changed: CallbackSlot::default(),
            on_insets_changed: CallbackSlot::default(),
            back_handler: CallbackSlot::default(),
            back_enabled: Cell::new(false),
        });
        registry.borrow_mut().push(Rc::downgrade(&inner));
        Self { inner, registry }
    }

    pub(crate) fn attach_surface_silent(
        &self,
        surface: SurfaceHandle,
        width_px: u32,
        height_px: u32,
        scale_factor: f32,
    ) {
        self.inner
            .attach_surface_silent(surface, width_px, height_px, scale_factor);
    }
}

impl Drop for AndroidWindow {
    fn drop(&mut self) {
        self.inner.on_request_frame.clear();
        self.inner.on_input.clear();
        self.inner.on_active_status_change.clear();
        self.inner.on_visibility_change.clear();
        self.inner.on_hover_status_change.clear();
        self.inner.on_resize.clear();
        self.inner.on_moved.clear();
        self.inner.on_display_changed.clear();
        self.inner.on_should_close.clear();
        self.inner.on_hit_test_window_control.clear();
        self.inner.on_appearance_changed.clear();
        self.inner.on_insets_changed.clear();
        self.inner.back_handler.clear();
        // Detach silently: `Window::remove_window` drops `AndroidWindow` while `App` is
        // mutably borrowed, so firing `on_visibility_change` here would re-enter `App`.
        self.inner.detach_surface_silent();
        let self_ptr = Rc::as_ptr(&self.inner);
        self.registry
            .borrow_mut()
            .retain(|entry| entry.strong_count() > 0 && !std::ptr::eq(entry.as_ptr(), self_ptr));
        if let Some(on_close) = self.inner.on_close.take() {
            on_close();
        }
    }
}

impl HasWindowHandle for AndroidWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // Android surfaces may come and go across lifecycle events; GPUI accesses
        // window handles only when checking identity or native views.
        Err(HandleError::Unavailable)
    }
}

impl HasDisplayHandle for AndroidWindow {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        let handle = AndroidDisplayHandle::new();
        // SAFETY: `AndroidDisplayHandle` is an empty unit handle valid for the process lifetime.
        Ok(unsafe { DisplayHandle::borrow_raw(handle.into()) })
    }
}

impl AndroidWindowInner {
    pub(crate) fn request_host_frame(&self) {
        self.needs_redraw.set(true);
        if !self.frame_pending.replace(true)
            && let Some(callbacks) = host::callbacks()
        {
            callbacks.request_frame();
        }
    }

    pub fn attach_surface(
        &self,
        surface: SurfaceHandle,
        width_px: u32,
        height_px: u32,
        scale_factor: f32,
    ) {
        self.attach_surface_inner(surface, width_px, height_px, scale_factor, true);
    }

    /// Attaches the Android surface and initializes `WgpuRenderer` without invoking GPUI
    /// `App`-borrowing callbacks (safe while `App` is mutably borrowed in `open_window`).
    pub fn attach_surface_silent(
        &self,
        surface: SurfaceHandle,
        width_px: u32,
        height_px: u32,
        scale_factor: f32,
    ) {
        self.attach_surface_inner(surface, width_px, height_px, scale_factor, false);
    }

    fn attach_surface_inner(
        &self,
        surface: SurfaceHandle,
        width_px: u32,
        height_px: u32,
        scale_factor: f32,
        notify: bool,
    ) {
        let scale = scale_factor.max(0.5);
        let width_px = width_px.max(1);
        let height_px = height_px.max(1);
        self.scale_factor.set(scale);
        let new_size = size(px(width_px as f32 / scale), px(height_px as f32 / scale));
        self.logical_size.set(new_size);
        self.display.update(width_px, height_px, scale);

        let raw = AndroidRawWindow::new(surface);
        let config = WgpuSurfaceConfig {
            size: size(DevicePixels(width_px as i32), DevicePixels(height_px as i32)),
            transparent: false,
            preferred_present_mode: Some(wgpu::PresentMode::Mailbox),
        };

        let mut renderer_guard = self.renderer.borrow_mut();
        if let Some(renderer) = renderer_guard.as_mut() {
            let instance = self
                .gpu_context
                .borrow()
                .as_ref()
                .map(|ctx| ctx.instance.clone());
            if let Some(instance) = instance {
                if let Err(error) = renderer.replace_surface(&raw, config, &instance) {
                    log::error!("replace_surface failed on Android: {error:#}");
                }
            }
        } else {
            match WgpuRenderer::new(self.gpu_context.clone(), &raw, config, None) {
                Ok(renderer) => {
                    let msg = format!(
                        "WgpuRenderer ready: {:?} ({width_px}x{height_px} @ {scale}x)",
                        renderer.gpu_specs()
                    );
                    log::info!("{msg}");
                    host::report_status(&msg);
                    *renderer_guard = Some(renderer);
                }
                Err(error) => {
                    log::error!("WgpuRenderer::new failed on Android: {error:#}");
                }
            }
        }
        drop(renderer_guard);
        *self.raw_window.borrow_mut() = Some(raw);
        self.draw_retry_count.set(0);
        self.force_next_render.set(true);
        self.frame_pending.set(false);
        self.visibility.set(WindowVisibility::Visible);
        if notify {
            self.on_visibility_change
                .with(|cb| cb(WindowVisibility::Visible));
            self.on_resize.with(|cb| cb(new_size, scale));
        }
        self.request_host_frame();
    }

    pub fn resize_surface(&self, width_px: u32, height_px: u32, scale_factor: f32) {
        let scale = scale_factor.max(0.5);
        let width_px = width_px.max(1);
        let height_px = height_px.max(1);
        self.scale_factor.set(scale);
        let new_size = size(px(width_px as f32 / scale), px(height_px as f32 / scale));
        self.logical_size.set(new_size);
        self.display.update(width_px, height_px, scale);

        if let Some(renderer) = self.renderer.borrow_mut().as_mut() {
            renderer.update_drawable_size(size(
                DevicePixels(width_px as i32),
                DevicePixels(height_px as i32),
            ));
        }
        self.on_resize.with(|cb| cb(new_size, scale));
        self.request_host_frame();
    }

    pub fn detach_surface(&self) {
        self.detach_surface_silent();
        self.on_visibility_change
            .with(|cb| cb(WindowVisibility::Hidden));
    }

    /// Unconfigures and releases the Android surface without invoking GPUI `App`-borrowing
    /// callbacks (safe while `App` is mutably borrowed in `open_window` or `Drop`).
    pub fn detach_surface_silent(&self) {
        if let Some(renderer) = self.renderer.borrow_mut().as_mut() {
            renderer.unconfigure_surface();
        }
        *self.raw_window.borrow_mut() = None;
        self.frame_pending.set(false);
        self.visibility.set(WindowVisibility::Hidden);
    }

    pub fn set_appearance(&self, appearance: WindowAppearance) {
        if self.appearance.get() != appearance {
            self.appearance.set(appearance);
            self.on_appearance_changed.with(|cb| cb());
            self.request_host_frame();
        }
    }

    pub fn set_active(&self, active: bool) {
        if self.active.get() != active {
            self.active.set(active);
            self.on_active_status_change.with(|cb| cb(active));
        }
    }

    pub fn update_insets(&self, raw: AndroidInsets) {
        let scale = self.scale_factor.get().max(0.5);
        let insets = WindowInsets {
            safe_area: Edges {
                top: px(raw.top_px / scale),
                right: px(raw.right_px / scale),
                bottom: px(raw.bottom_px / scale),
                left: px(raw.left_px / scale),
            },
            ime: Edges {
                top: px(0.0),
                right: px(0.0),
                bottom: px(raw.ime_bottom_px / scale),
                left: px(0.0),
            },
            corner_radii: Default::default(),
        };
        *self.insets.borrow_mut() = insets;
        self.on_insets_changed.with(|cb| {
            let current = self.insets.borrow().clone();
            cb(current);
        });
        self.request_host_frame();
    }

    pub fn handle_vsync(&self) {
        self.frame_pending.set(false);
        self.tick_touch_gestures();
        if self.needs_redraw.replace(false) {
            let force_render = self.force_next_render.replace(false);
            self.on_request_frame.with(|cb| {
                cb(RequestFrameOptions {
                    require_presentation: true,
                    force_render,
                    signal_at: None,
                    signal_source: gpui::FrameRequestSource::NativeCallback,
                })
            });
        }
    }

    fn tick_touch_gestures(&self) {
        let (emit_long_press, fling_step) = {
            let mut touch = self.touch.borrow_mut();
            let mut emit_long_press = None;
            if touch.active_pointer.is_some()
                && !touch.scrolling
                && !touch.long_pressed
                && touch.down_time.elapsed() >= LONG_PRESS_DURATION
            {
                touch.long_pressed = true;
                emit_long_press = Some(touch.down_pos);
            }

            let fling_step = if touch.active_pointer.is_none()
                && (touch.fling_velocity.x.abs() >= FLING_MIN_VELOCITY_DP
                    || touch.fling_velocity.y.abs() >= FLING_MIN_VELOCITY_DP)
            {
                let step = touch.fling_velocity;
                touch.fling_velocity.x *= FLING_DECAY_PER_FRAME;
                touch.fling_velocity.y *= FLING_DECAY_PER_FRAME;
                let ended = touch.fling_velocity.x.abs() < FLING_MIN_VELOCITY_DP
                    && touch.fling_velocity.y.abs() < FLING_MIN_VELOCITY_DP;
                if ended {
                    touch.fling_velocity = Point::default();
                }
                Some((touch.fling_origin, step, ended))
            } else {
                None
            };
            (emit_long_press, fling_step)
        };

        if let Some(pos) = emit_long_press {
            let modifiers = self.modifiers.get();
            self.dispatch_input(PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Right,
                position: pos,
                modifiers,
                click_count: 1,
                first_mouse: false,
            }));
            self.dispatch_input(PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Right,
                position: pos,
                modifiers,
                click_count: 1,
            }));
        }

        if let Some((origin, step, ended)) = fling_step {
            let modifiers = self.modifiers.get();
            self.dispatch_input(PlatformInput::Scroll(ScrollEvent {
                position: origin,
                delta: ScrollDelta::Pixels(point(px(step.x), px(step.y))),
                modifiers,
                touch_phase: if ended {
                    TouchPhase::Ended
                } else {
                    TouchPhase::Moved
                },
                source: ScrollSource::Touch,
            }));
            if !ended {
                self.request_host_frame();
            }
        }
    }

    pub fn handle_touch(&self, event: AndroidTouchEvent) {
        let scale = self.scale_factor.get().max(0.5);
        let pos = point(px(event.x_px / scale), px(event.y_px / scale));
        self.mouse_position.set(pos);

        // Android AMOTION_EVENT_TOOL_TYPE_MOUSE == 3: dispatch direct mouse events.
        if event.tool_type == 3 {
            self.handle_mouse_touch(event, pos);
            return;
        }

        let modifiers = self.modifiers.get();
        let now = Instant::now();
        enum Pending {
            None,
            ScrollStart { pos: Point<Pixels>, delta: Point<Pixels> },
            ScrollMove { pos: Point<Pixels>, delta: Point<Pixels> },
            ScrollEnd { pos: Point<Pixels> },
            Tap { pos: Point<Pixels>, count: usize },
        }

        let pending = {
            let mut touch = self.touch.borrow_mut();
            match event.action {
                TouchAction::Down => {
                    touch.active_pointer = Some(event.pointer_id);
                    touch.down_pos = pos;
                    touch.last_pos = pos;
                    touch.down_time = now;
                    touch.last_move_time = now;
                    touch.scrolling = false;
                    touch.long_pressed = false;
                    touch.velocity = Point::default();
                    touch.fling_velocity = Point::default();
                    Pending::None
                }
                TouchAction::Move => {
                    if touch.active_pointer != Some(event.pointer_id) {
                        Pending::None
                    } else if !touch.scrolling {
                        let dx = f32::from(pos.x - touch.down_pos.x);
                        let dy = f32::from(pos.y - touch.down_pos.y);
                        if dx * dx + dy * dy >= TOUCH_SLOP_DP * TOUCH_SLOP_DP {
                            touch.scrolling = true;
                            touch.fling_origin = touch.down_pos;
                            let delta = point(pos.x - touch.last_pos.x, pos.y - touch.last_pos.y);
                            touch.last_pos = pos;
                            touch.last_move_time = now;
                            Pending::ScrollStart {
                                pos: touch.down_pos,
                                delta,
                            }
                        } else {
                            Pending::None
                        }
                    } else {
                        let delta = point(pos.x - touch.last_pos.x, pos.y - touch.last_pos.y);
                        let dt_ms = now
                            .duration_since(touch.last_move_time)
                            .as_secs_f32()
                            .max(0.004);
                        let frame_scale = 0.016 / dt_ms;
                        touch.velocity = point(
                            touch.velocity.x * 0.4 + f32::from(delta.x) * frame_scale * 0.6,
                            touch.velocity.y * 0.4 + f32::from(delta.y) * frame_scale * 0.6,
                        );
                        touch.last_pos = pos;
                        touch.last_move_time = now;
                        Pending::ScrollMove {
                            pos: touch.fling_origin,
                            delta,
                        }
                    }
                }
                TouchAction::Up => {
                    if touch.active_pointer != Some(event.pointer_id) {
                        Pending::None
                    } else {
                        touch.active_pointer = None;
                        if touch.scrolling {
                            touch.scrolling = false;
                            if touch.velocity.x.abs() > 2.0 || touch.velocity.y.abs() > 2.0 {
                                touch.fling_velocity = touch.velocity;
                                Pending::None
                            } else {
                                Pending::ScrollEnd {
                                    pos: touch.fling_origin,
                                }
                            }
                        } else if touch.long_pressed {
                            Pending::None
                        } else {
                            let is_double = touch.last_tap_time.is_some_and(|t| {
                                now.duration_since(t).as_millis() <= DOUBLE_TAP_MS
                                    && f32::from(pos.x - touch.last_tap_pos.x).abs() <= DOUBLE_TAP_SLOP_DP
                                    && f32::from(pos.y - touch.last_tap_pos.y).abs() <= DOUBLE_TAP_SLOP_DP
                            });
                            touch.tap_count = if is_double {
                                touch.tap_count + 1
                            } else {
                                1
                            };
                            touch.last_tap_time = Some(now);
                            touch.last_tap_pos = pos;
                            Pending::Tap {
                                pos,
                                count: touch.tap_count,
                            }
                        }
                    }
                }
                TouchAction::Cancel => {
                    if touch.active_pointer == Some(event.pointer_id) {
                        touch.active_pointer = None;
                        let was_scrolling = touch.scrolling;
                        touch.scrolling = false;
                        if was_scrolling {
                            Pending::ScrollEnd {
                                pos: touch.fling_origin,
                            }
                        } else {
                            Pending::None
                        }
                    } else {
                        Pending::None
                    }
                }
            }
        };

        match pending {
            Pending::None => {}
            Pending::ScrollStart { pos, delta } => {
                self.dispatch_input(PlatformInput::Scroll(ScrollEvent {
                    position: pos,
                    delta: ScrollDelta::Pixels(delta),
                    modifiers,
                    touch_phase: TouchPhase::Started,
                    source: ScrollSource::Touch,
                }));
            }
            Pending::ScrollMove { pos, delta } => {
                self.dispatch_input(PlatformInput::Scroll(ScrollEvent {
                    position: pos,
                    delta: ScrollDelta::Pixels(delta),
                    modifiers,
                    touch_phase: TouchPhase::Moved,
                    source: ScrollSource::Touch,
                }));
            }
            Pending::ScrollEnd { pos } => {
                self.dispatch_input(PlatformInput::Scroll(ScrollEvent {
                    position: pos,
                    delta: ScrollDelta::Pixels(Point::default()),
                    modifiers,
                    touch_phase: TouchPhase::Ended,
                    source: ScrollSource::Touch,
                }));
            }
            Pending::Tap { pos, count } => {
                self.dispatch_input(PlatformInput::MouseMove(MouseMoveEvent {
                    position: pos,
                    pressed_button: None,
                    modifiers,
                }));
                self.dispatch_input(PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: pos,
                    modifiers,
                    click_count: count,
                    first_mouse: false,
                }));
                self.dispatch_input(PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position: pos,
                    modifiers,
                    click_count: count,
                }));
                self.sync_soft_keyboard_after_tap();
            }
        }
        self.request_host_frame();
    }

    fn handle_mouse_touch(&self, event: AndroidTouchEvent, pos: Point<Pixels>) {
        let modifiers = self.modifiers.get();
        let button = if event.button_state & 2 != 0 {
            MouseButton::Right
        } else if event.button_state & 4 != 0 {
            MouseButton::Middle
        } else {
            MouseButton::Left
        };
        match event.action {
            TouchAction::Down => {
                self.dispatch_input(PlatformInput::MouseDown(MouseDownEvent {
                    button,
                    position: pos,
                    modifiers,
                    click_count: 1,
                    first_mouse: false,
                }));
            }
            TouchAction::Move => {
                let pressed = (event.button_state != 0).then_some(button);
                self.dispatch_input(PlatformInput::MouseMove(MouseMoveEvent {
                    position: pos,
                    pressed_button: pressed,
                    modifiers,
                }));
            }
            TouchAction::Up | TouchAction::Cancel => {
                self.dispatch_input(PlatformInput::MouseUp(MouseUpEvent {
                    button,
                    position: pos,
                    modifiers,
                    click_count: 1,
                }));
            }
        }
        self.request_host_frame();
    }

    fn sync_soft_keyboard_after_tap(&self) {
        let wants_keyboard = self
            .input_handler
            .borrow_mut()
            .as_mut()
            .is_some_and(|handler| handler.query_accepts_focused_text_input());
        if let Some(callbacks) = host::callbacks() {
            if wants_keyboard {
                callbacks.show_soft_keyboard();
            } else {
                callbacks.hide_soft_keyboard();
            }
        }
    }

    pub fn handle_scroll(&self, x_px: f32, y_px: f32, dx: f32, dy: f32, modifiers: Modifiers) {
        let scale = self.scale_factor.get().max(0.5);
        let pos = point(px(x_px / scale), px(y_px / scale));
        self.mouse_position.set(pos);
        self.dispatch_input(PlatformInput::Scroll(ScrollEvent {
            position: pos,
            delta: ScrollDelta::Lines(point(dx, dy)),
            modifiers,
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        }));
        self.request_host_frame();
    }

    pub fn handle_key(&self, key: AndroidKeyEvent) {
        let modifiers = Modifiers {
            control: key.ctrl,
            alt: key.alt,
            shift: key.shift,
            platform: key.meta,
            function: false,
        };
        if modifiers != self.modifiers.get() {
            self.modifiers.set(modifiers);
            self.dispatch_input(PlatformInput::ModifiersChanged(ModifiersChangedEvent {
                modifiers,
                capslock: self.capslock.get(),
            }));
        }
        let keystroke = Keystroke {
            modifiers,
            key: key.key,
            key_char: key.key_char,
        };
        if key.down {
            let result = self.dispatch_input(PlatformInput::KeyDown(KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: key.is_held,
                prefer_character_input: false,
            }));
            if result.propagate
                && !keystroke.modifiers.control
                && !keystroke.modifiers.platform
                && let Some(text) = keystroke.key_char.as_deref()
                && !text.is_empty()
                && let Some(handler) = self.input_handler.borrow_mut().as_mut()
            {
                handler.replace_text_in_range(None, text);
            }
        } else {
            self.dispatch_input(PlatformInput::KeyUp(KeyUpEvent { keystroke }));
        }
        self.request_host_frame();
    }

    pub fn handle_ime_commit(&self, text: &str) {
        let mut guard = self.input_handler.borrow_mut();
        if let Some(handler) = guard.as_mut() {
            handler.replace_text_in_range(None, text);
        } else {
            drop(guard);
            for ch in text.chars() {
                let s = ch.to_string();
                let keystroke = Keystroke {
                    modifiers: Modifiers::default(),
                    key: s.clone(),
                    key_char: Some(s),
                };
                self.dispatch_input(PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: keystroke.clone(),
                    is_held: false,
                    prefer_character_input: true,
                }));
                self.dispatch_input(PlatformInput::KeyUp(KeyUpEvent { keystroke }));
            }
        }
        self.request_host_frame();
    }

    pub fn handle_ime_composing(&self, text: &str) {
        if let Some(handler) = self.input_handler.borrow_mut().as_mut() {
            handler.replace_and_mark_text_in_range(None, text, None);
        }
        self.request_host_frame();
    }

    pub fn handle_ime_finish_composing(&self) {
        if let Some(handler) = self.input_handler.borrow_mut().as_mut() {
            handler.unmark_text();
        }
        self.request_host_frame();
    }

    pub fn handle_ime_delete_surrounding(&self, before_utf16: i32, after_utf16: i32) {
        let before = usize::try_from(before_utf16.max(0)).unwrap_or(0);
        let after = usize::try_from(after_utf16.max(0)).unwrap_or(0);
        if before == 0 && after == 0 {
            return;
        }
        let mut guard = self.input_handler.borrow_mut();
        if let Some(handler) = guard.as_mut()
            && let Some(selection) = handler.selected_text_range(false)
        {
            let start = selection.range.start.saturating_sub(before);
            let end = selection.range.end.saturating_add(after);
            handler.replace_text_in_range(Some(start..end), "");
            drop(guard);
            self.request_host_frame();
            return;
        }
        drop(guard);
        for _ in 0..before {
            let keystroke = Keystroke {
                modifiers: Modifiers::default(),
                key: "backspace".to_owned(),
                key_char: None,
            };
            self.dispatch_input(PlatformInput::KeyDown(KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            }));
            self.dispatch_input(PlatformInput::KeyUp(KeyUpEvent { keystroke }));
        }
        self.request_host_frame();
    }

    pub fn handle_back_pressed(&self) {
        if self.back_enabled.get() {
            self.back_handler.with(|cb| cb());
            self.request_host_frame();
        }
    }

    fn dispatch_input(&self, input: PlatformInput) -> DispatchEventResult {
        self.on_input
            .with(|cb| cb(input))
            .unwrap_or(DispatchEventResult {
                propagate: true,
                default_prevented: false,
            })
    }
}

impl PlatformWindow for AndroidWindow {
    fn bounds(&self) -> Bounds<Pixels> {
        Bounds::new(Point::default(), self.inner.logical_size.get())
    }

    fn is_maximized(&self) -> bool {
        true
    }

    fn window_bounds(&self) -> WindowBounds {
        WindowBounds::Fullscreen(self.bounds())
    }

    fn content_size(&self) -> Size<Pixels> {
        self.inner.logical_size.get()
    }

    fn resize(&mut self, size: Size<Pixels>) {
        self.inner.logical_size.set(size);
    }

    fn scale_factor(&self) -> f32 {
        self.inner.scale_factor.get()
    }

    fn appearance(&self) -> WindowAppearance {
        self.inner.appearance.get()
    }

    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        Some(self.inner.display.clone())
    }

    fn mouse_position(&self) -> Point<Pixels> {
        self.inner.mouse_position.get()
    }

    fn modifiers(&self) -> Modifiers {
        self.inner.modifiers.get()
    }

    fn capslock(&self) -> Capslock {
        self.inner.capslock.get()
    }

    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        *self.inner.input_handler.borrow_mut() = Some(input_handler);
    }

    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.inner.input_handler.borrow_mut().take()
    }

    fn prompt(
        &self,
        _level: PromptLevel,
        _msg: &str,
        _detail: Option<&str>,
        _answers: &[PromptButton],
    ) -> Option<oneshot::Receiver<usize>> {
        None
    }

    fn activate(&self) {
        // Update active state without synchronously firing `on_active_status_change`, since
        // GPUI calls `PlatformWindow::activate` while `App` is already mutably borrowed.
        self.inner.active.set(true);
    }

    fn is_active(&self) -> bool {
        self.inner.active.get()
    }

    fn visibility(&self) -> WindowVisibility {
        self.inner.visibility.get()
    }

    fn is_hovered(&self) -> bool {
        false
    }

    fn background_appearance(&self) -> WindowBackgroundAppearance {
        WindowBackgroundAppearance::Opaque
    }

    fn set_title(&mut self, _title: &str) {}

    fn set_background_appearance(&self, _background_appearance: WindowBackgroundAppearance) {}

    fn minimize(&self) {}

    fn zoom(&self) {}

    fn toggle_fullscreen(&self) {}

    fn is_fullscreen(&self) -> bool {
        true
    }

    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        self.inner.on_request_frame.set(callback);
        if self.inner.renderer.borrow().is_some() {
            self.inner.request_host_frame();
        }
    }

    fn on_input(&self, callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        self.inner.on_input.set(callback);
    }

    fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.inner.on_active_status_change.set(callback);
    }

    fn on_visibility_change(&self, callback: Box<dyn FnMut(WindowVisibility)>) {
        self.inner.on_visibility_change.set(callback);
    }

    fn on_hover_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.inner.on_hover_status_change.set(callback);
    }

    fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        self.inner.on_resize.set(callback);
    }

    fn on_moved(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_moved.set(callback);
    }

    fn on_display_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_display_changed.set(callback);
    }

    fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>) {
        self.inner.on_should_close.set(callback);
    }

    fn on_hit_test_window_control(&self, callback: Box<dyn FnMut() -> Option<WindowControlArea>>) {
        self.inner.on_hit_test_window_control.set(callback);
    }

    fn on_close(&self, callback: Box<dyn FnOnce()>) {
        self.inner.on_close.set(callback);
    }

    fn on_appearance_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_appearance_changed.set(callback);
    }

    fn draw(&self, scene: &Scene) {
        // Skip presenting while the Android SurfaceView is detached (background / SAF picker).
        if self.inner.raw_window.borrow().is_none() {
            return;
        }
        let outcome = {
            let mut guard = self.inner.renderer.borrow_mut();
            guard
                .as_mut()
                .map(|renderer| (renderer.draw(scene), renderer.needs_redraw()))
        };
        let Some((presented, renderer_needs_redraw)) = outcome else {
            return;
        };
        if presented {
            self.inner.draw_retry_count.set(0);
            if !self.inner.first_frame_presented.replace(true) {
                log::info!(
                    "First Android frame presented (quads={}, mono={}, poly={})",
                    scene.quads.len(),
                    scene.monochrome_sprites.len(),
                    scene.polychrome_sprites.len()
                );
                host::report_first_frame();
            }
            if renderer_needs_redraw {
                self.inner.force_next_render.set(true);
                self.inner.request_host_frame();
            }
        } else {
            let retries = self.inner.draw_retry_count.get().saturating_add(1);
            self.inner.draw_retry_count.set(retries);
            if renderer_needs_redraw {
                self.inner.force_next_render.set(true);
            }
            if retries <= 12 {
                self.inner.request_host_frame();
            } else {
                log::error!(
                    "WgpuRenderer::draw returned false {} times (quads={}, mono={}, poly={})",
                    retries,
                    scene.quads.len(),
                    scene.monochrome_sprites.len(),
                    scene.polychrome_sprites.len()
                );
            }
        }
    }

    fn schedule_frame(&self) {
        self.inner.request_host_frame();
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        if let Some(renderer) = self.inner.renderer.borrow().as_ref() {
            return renderer.sprite_atlas().clone();
        }
        log::warn!("AndroidWindow::sprite_atlas() falling back to HeadlessAtlas — renderer not initialized yet");
        self.inner.fallback_atlas.clone()
    }

    fn is_subpixel_rendering_supported(&self) -> bool {
        false
    }

    fn gpu_specs(&self) -> Option<GpuSpecs> {
        self.inner
            .renderer
            .borrow()
            .as_ref()
            .and_then(|renderer| renderer.gpu_specs())
    }

    fn update_ime_position(&self, _bounds: Bounds<Pixels>) {}

    fn insets(&self) -> WindowInsets {
        self.inner.insets.borrow().clone()
    }

    fn on_insets_changed(&self, callback: Box<dyn FnMut(WindowInsets)>) {
        self.inner.on_insets_changed.set(callback);
    }

    fn set_back_handler(&self, callback: Box<dyn FnMut()>) {
        self.inner.back_handler.set(callback);
    }

    fn set_back_enabled(&self, enabled: bool) {
        self.inner.back_enabled.set(enabled);
    }

    fn show_soft_keyboard(&self) {
        if let Some(callbacks) = host::callbacks() {
            callbacks.show_soft_keyboard();
        }
    }

    fn hide_soft_keyboard(&self) {
        if let Some(callbacks) = host::callbacks() {
            callbacks.hide_soft_keyboard();
        }
    }

    fn text_input_state_changed(&self, change: TextInputStateChange) {
        if change == TextInputStateChange::FocusLost
            && let Some(callbacks) = host::callbacks()
        {
            callbacks.hide_soft_keyboard();
        }
    }
}
