//! Android `Platform` implementation and main event loop.

use crate::dispatcher::AndroidDispatcher;
use crate::display::AndroidDisplay;
use crate::host::{self, AndroidInsets, HostEvent, SurfaceHandle};
use crate::text_system::build_android_text_system;
use crate::window::{AndroidWindow, AndroidWindowInner, CallbackSlot};
use anyhow::Result;
use futures::channel::oneshot;
use gpui::{
    Action, AnyWindowHandle, AppLifecyclePhase, BackgroundExecutor, ClipboardItem, CursorStyle,
    DummyKeyboardMapper, ForegroundExecutor, Keymap, Menu, MenuItem, OperatingSystem,
    PathPromptOptions, Platform, PlatformDisplay, PlatformInfo, PlatformKeyboardLayout,
    PlatformKeyboardMapper, PlatformTarget, PlatformTextSystem, PlatformWindow,
    PriorityQueueReceiver, RunnableVariant, Task, ThermalState, WindowAppearance, WindowParams,
    profiler,
};
use gpui_wgpu::GpuContext;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;

struct AndroidKeyboardLayout;

impl PlatformKeyboardLayout for AndroidKeyboardLayout {
    fn id(&self) -> &str {
        "us"
    }

    fn name(&self) -> &str {
        "US"
    }
}

struct PendingSurface {
    surface: SurfaceHandle,
    width_px: u32,
    height_px: u32,
    scale_factor: f32,
}

/// Android implementation of [`gpui::Platform`].
pub struct AndroidPlatform {
    background_executor: BackgroundExecutor,
    foreground_executor: ForegroundExecutor,
    main_receiver: RefCell<PriorityQueueReceiver<RunnableVariant>>,
    text_system: Arc<dyn PlatformTextSystem>,
    display: Rc<AndroidDisplay>,
    gpu_context: GpuContext,
    windows: Rc<RefCell<Vec<Weak<AndroidWindowInner>>>>,
    pending_surface: RefCell<Option<PendingSurface>>,
    pending_insets: RefCell<Option<AndroidInsets>>,
    deferred_events: RefCell<VecDeque<HostEvent>>,
    appearance: Cell<WindowAppearance>,
    launched: Cell<bool>,
    quit_requested: Cell<bool>,

    on_open_urls: CallbackSlot<Box<dyn FnMut(Vec<String>)>>,
    on_quit: CallbackSlot<Box<dyn FnMut() -> bool>>,
    on_reopen: CallbackSlot<Box<dyn FnMut()>>,
    on_app_lifecycle: CallbackSlot<Box<dyn FnMut(AppLifecyclePhase)>>,
    on_memory_warning: CallbackSlot<Box<dyn FnMut()>>,
    on_displays_changed: CallbackSlot<Box<dyn FnMut()>>,
    on_keyboard_layout_change: CallbackSlot<Box<dyn FnMut()>>,
}

impl Default for AndroidPlatform {
    fn default() -> Self {
        Self::new()
    }
}

impl AndroidPlatform {
    /// Creates a new [`AndroidPlatform`] bound to the current thread as the GPUI main thread.
    pub fn new() -> Self {
        let (main_sender, main_receiver) = PriorityQueueReceiver::new();
        let dispatcher = Arc::new(AndroidDispatcher::new(main_sender));
        let background_executor = BackgroundExecutor::new(dispatcher.clone());
        let foreground_executor = ForegroundExecutor::new(dispatcher);
        let text_system = build_android_text_system();

        let initial = host::initial_display();
        let display = Rc::new(AndroidDisplay::new(
            initial.width_px,
            initial.height_px,
            initial.scale_factor,
            initial.refresh_hz,
        ));
        let appearance = if initial.dark_mode {
            WindowAppearance::Dark
        } else {
            WindowAppearance::Light
        };

        Self {
            background_executor,
            foreground_executor,
            main_receiver: RefCell::new(main_receiver),
            text_system,
            display,
            gpu_context: Rc::new(RefCell::new(None)),
            windows: Rc::new(RefCell::new(Vec::new())),
            pending_surface: RefCell::new(None),
            pending_insets: RefCell::new(None),
            deferred_events: RefCell::new(VecDeque::new()),
            appearance: Cell::new(appearance),
            launched: Cell::new(false),
            quit_requested: Cell::new(false),
            on_open_urls: CallbackSlot::default(),
            on_quit: CallbackSlot::default(),
            on_reopen: CallbackSlot::default(),
            on_app_lifecycle: CallbackSlot::default(),
            on_memory_warning: CallbackSlot::default(),
            on_displays_changed: CallbackSlot::default(),
            on_keyboard_layout_change: CallbackSlot::default(),
        }
    }

    fn live_windows(&self) -> Vec<Rc<AndroidWindowInner>> {
        let mut windows = self.windows.borrow_mut();
        windows.retain(|weak| weak.strong_count() > 0);
        windows.iter().filter_map(Weak::upgrade).collect()
    }

    fn pop_deferred_event(&self) -> Option<HostEvent> {
        self.deferred_events.borrow_mut().pop_front()
    }

    fn perform_quit(&self) {
        let should_quit = self.on_quit.with(|cb| cb()).unwrap_or(true);
        if should_quit {
            self.quit_requested.set(true);
            host::notify_main_loop();
            if let Some(callbacks) = host::callbacks() {
                callbacks.quit();
            }
        }
    }

    /// Extracts queued surface, inset, and appearance updates without invoking any GPUI
    /// `App`-borrowing callbacks. Safe while `App` is mutably borrowed (e.g. `open_window`);
    /// all other events are preserved in `self.deferred_events` for the main loop.
    fn drain_pending_surface_events(&self) {
        let mut queued = Vec::new();
        host::drain_events(&mut queued);
        if queued.is_empty() {
            return;
        }
        let mut deferred = self.deferred_events.borrow_mut();
        for event in queued {
            match event {
                HostEvent::SurfaceCreated {
                    surface,
                    width_px,
                    height_px,
                    scale_factor,
                } => {
                    self.display.update(width_px, height_px, scale_factor);
                    *self.pending_surface.borrow_mut() = Some(PendingSurface {
                        surface,
                        width_px,
                        height_px,
                        scale_factor,
                    });
                }
                HostEvent::SurfaceResized {
                    width_px,
                    height_px,
                    scale_factor,
                } => {
                    self.display.update(width_px, height_px, scale_factor);
                    if let Some(pending) = self.pending_surface.borrow_mut().as_mut() {
                        pending.width_px = width_px;
                        pending.height_px = height_px;
                        pending.scale_factor = scale_factor;
                    }
                }
                HostEvent::SurfaceDestroyed(ack) => {
                    *self.pending_surface.borrow_mut() = None;
                    let _ = ack.send(());
                }
                HostEvent::InsetsChanged(insets) => {
                    *self.pending_insets.borrow_mut() = Some(insets);
                }
                HostEvent::AppearanceChanged { dark_mode } => {
                    let appearance = if dark_mode {
                        WindowAppearance::Dark
                    } else {
                        WindowAppearance::Light
                    };
                    self.appearance.set(appearance);
                }
                other => {
                    deferred.push_back(other);
                }
            }
        }
        let has_deferred = !deferred.is_empty();
        drop(deferred);
        if has_deferred {
            host::notify_main_loop();
        }
    }

    fn drain_main_runnables(&self) {
        loop {
            let next = {
                let mut receiver = self.main_receiver.borrow_mut();
                receiver.try_pop().ok().flatten()
            };
            let Some(runnable) = next else {
                break;
            };
            let location = runnable.metadata().location;
            let spawned = runnable.metadata().spawned;
            profiler::update_running_task(spawned, location);
            runnable.run();
            profiler::save_task_timing();
        }
    }

    fn handle_host_event(&self, event: HostEvent) {
        match event {
            HostEvent::SurfaceCreated {
                surface,
                width_px,
                height_px,
                scale_factor,
            } => {
                self.display.update(width_px, height_px, scale_factor);
                *self.pending_surface.borrow_mut() = Some(PendingSurface {
                    surface: surface.clone(),
                    width_px,
                    height_px,
                    scale_factor,
                });
                let windows = self.live_windows();
                if let Some(active) = windows.last() {
                    for older in &windows[..windows.len().saturating_sub(1)] {
                        older.detach_surface();
                    }
                    active.attach_surface(surface, width_px, height_px, scale_factor);
                    active.set_active(true);
                }
            }
            HostEvent::SurfaceResized {
                width_px,
                height_px,
                scale_factor,
            } => {
                self.display.update(width_px, height_px, scale_factor);
                if let Some(pending) = self.pending_surface.borrow_mut().as_mut() {
                    pending.width_px = width_px;
                    pending.height_px = height_px;
                    pending.scale_factor = scale_factor;
                }
                for window in self.live_windows() {
                    window.resize_surface(width_px, height_px, scale_factor);
                }
                self.on_displays_changed.with(|cb| cb());
            }
            HostEvent::SurfaceDestroyed(ack) => {
                *self.pending_surface.borrow_mut() = None;
                for window in self.live_windows() {
                    window.detach_surface();
                }
                let _ = ack.send(());
            }
            HostEvent::VsyncFrame => {
                for window in self.live_windows() {
                    window.handle_vsync();
                }
            }
            HostEvent::Touch(touch) => {
                for window in self.live_windows() {
                    window.handle_touch(touch);
                }
            }
            HostEvent::Scroll {
                x_px,
                y_px,
                dx,
                dy,
                ctrl,
                alt,
                shift,
                meta,
            } => {
                let modifiers = gpui::Modifiers {
                    control: ctrl,
                    alt,
                    shift,
                    platform: meta,
                    function: false,
                };
                for window in self.live_windows() {
                    window.handle_scroll(x_px, y_px, dx, dy, modifiers);
                }
            }
            HostEvent::Key(key) => {
                for window in self.live_windows() {
                    window.handle_key(key.clone());
                }
            }
            HostEvent::ImeCommitText(text) => {
                for window in self.live_windows() {
                    window.handle_ime_commit(&text);
                }
            }
            HostEvent::ImeSetComposing(text) => {
                for window in self.live_windows() {
                    window.handle_ime_composing(&text);
                }
            }
            HostEvent::ImeFinishComposing => {
                for window in self.live_windows() {
                    window.handle_ime_finish_composing();
                }
            }
            HostEvent::ImeDeleteSurrounding {
                before_utf16,
                after_utf16,
            } => {
                for window in self.live_windows() {
                    window.handle_ime_delete_surrounding(before_utf16, after_utf16);
                }
            }
            HostEvent::InsetsChanged(insets) => {
                let windows = self.live_windows();
                if windows.is_empty() {
                    *self.pending_insets.borrow_mut() = Some(insets);
                } else {
                    for window in windows {
                        window.update_insets(insets);
                    }
                }
            }
            HostEvent::AppearanceChanged { dark_mode } => {
                let appearance = if dark_mode {
                    WindowAppearance::Dark
                } else {
                    WindowAppearance::Light
                };
                self.appearance.set(appearance);
                for window in self.live_windows() {
                    window.set_appearance(appearance);
                }
            }
            HostEvent::Lifecycle(phase) => {
                let active = phase == AppLifecyclePhase::Active;
                for window in self.live_windows() {
                    window.set_active(active);
                }
                if self.launched.get() {
                    self.on_app_lifecycle.with(|cb| cb(phase));
                    if phase == AppLifecyclePhase::Foreground {
                        self.on_reopen.with(|cb| cb());
                    }
                }
            }
            HostEvent::MemoryWarning => {
                self.on_memory_warning.with(|cb| cb());
            }
            HostEvent::BackPressed => {
                for window in self.live_windows() {
                    window.handle_back_pressed();
                }
            }
            HostEvent::OpenUrls(urls) => {
                self.on_open_urls.with(|cb| cb(urls));
            }
            HostEvent::Quit => {
                self.perform_quit();
            }
        }
    }
}

impl Platform for AndroidPlatform {
    fn platform_info(&self) -> PlatformInfo {
        PlatformInfo {
            os: OperatingSystem::Android,
            target: PlatformTarget::Native,
        }
    }

    fn background_executor(&self) -> BackgroundExecutor {
        self.background_executor.clone()
    }

    fn foreground_executor(&self) -> ForegroundExecutor {
        self.foreground_executor.clone()
    }

    fn text_system(&self) -> Arc<dyn PlatformTextSystem> {
        self.text_system.clone()
    }

    fn run(&self, on_finish_launching: Box<dyn 'static + FnOnce()>) {
        host::report_status("Waiting for Android surface...");
        let mut host_events = Vec::new();
        while self.pending_surface.borrow().is_none() && !self.quit_requested.get() {
            host::drain_events(&mut host_events);
            for event in host_events.drain(..) {
                match event {
                    HostEvent::SurfaceCreated { .. }
                    | HostEvent::SurfaceResized { .. }
                    | HostEvent::SurfaceDestroyed(_)
                    | HostEvent::InsetsChanged(_)
                    | HostEvent::AppearanceChanged { .. }
                    | HostEvent::Quit => {
                        self.handle_host_event(event);
                    }
                    other => {
                        self.deferred_events.borrow_mut().push_back(other);
                    }
                }
                if self.quit_requested.get() {
                    break;
                }
            }
            if self.pending_surface.borrow().is_some() || self.quit_requested.get() {
                break;
            }
            host::wait_for_event_or_wakeup(|| !self.main_receiver.borrow().is_empty());
            self.drain_main_runnables();
        }

        if !self.quit_requested.get() {
            host::report_status("Surface ready, launching workbench...");
            on_finish_launching();
            self.launched.set(true);
            while let Some(event) = self.pop_deferred_event() {
                self.handle_host_event(event);
                if self.quit_requested.get() {
                    break;
                }
            }
            if !self.quit_requested.get() {
                host::report_status("Workbench launched, requesting first frame...");
                for window in self.live_windows() {
                    window.request_host_frame();
                }
            }
        }

        while !self.quit_requested.get() {
            while let Some(event) = self.pop_deferred_event() {
                self.handle_host_event(event);
                if self.quit_requested.get() {
                    break;
                }
            }
            if self.quit_requested.get() {
                break;
            }
            host::drain_events(&mut host_events);
            for event in host_events.drain(..) {
                self.handle_host_event(event);
                if self.quit_requested.get() {
                    break;
                }
            }
            self.drain_main_runnables();
            if self.quit_requested.get() {
                break;
            }
            host::wait_for_event_or_wakeup(|| {
                !self.main_receiver.borrow().is_empty()
                    || !self.deferred_events.borrow().is_empty()
            });
        }
    }

    fn quit(&self) {
        // Defer shutdown to the main loop: GPUI calls `Platform::quit` while `App` is
        // mutably borrowed, so invoking `on_quit` synchronously would fail `try_borrow_mut`.
        self.deferred_events.borrow_mut().push_back(HostEvent::Quit);
        host::notify_main_loop();
    }

    fn restart(&self, _binary_path: Option<PathBuf>, _arguments: Vec<OsString>) {}

    fn activate(&self, _ignoring_other_apps: bool) {}

    fn hide(&self) {}

    fn hide_other_apps(&self) {}

    fn unhide_other_apps(&self) {}

    fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>> {
        vec![self.display.clone()]
    }

    fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        Some(self.display.clone())
    }

    fn on_displays_changed(&self, callback: Box<dyn FnMut()>) {
        self.on_displays_changed.set(callback);
    }

    fn active_window(&self) -> Option<AnyWindowHandle> {
        None
    }

    fn open_window(
        &self,
        handle: AnyWindowHandle,
        options: WindowParams,
    ) -> Result<Box<dyn PlatformWindow>> {
        // Release the surface from any previous live AndroidWindow before creating the new
        // window's WgpuRenderer so Vulkan never sees two surfaces bound to one ANativeWindow.
        // Must stay silent because `App` is already mutably borrowed during `open_window`.
        for existing in self.live_windows() {
            existing.detach_surface_silent();
        }

        // Extract any queued surface/inset/appearance updates before creating the new window
        // (without invoking GPUI `App` callbacks) so `gpui::Window::new()` binds to the live
        // `WgpuAtlas` instead of `HeadlessAtlas`.
        self.drain_pending_surface_events();

        let scale = self
            .pending_surface
            .borrow()
            .as_ref()
            .map_or_else(|| host::initial_display().scale_factor, |p| p.scale_factor)
            .max(0.5);
        let insets = self
            .pending_insets
            .borrow_mut()
            .take()
            .map(|raw| gpui::WindowInsets {
                safe_area: gpui::Edges {
                    top: gpui::px(raw.top_px / scale),
                    right: gpui::px(raw.right_px / scale),
                    bottom: gpui::px(raw.bottom_px / scale),
                    left: gpui::px(raw.left_px / scale),
                },
                ime: gpui::Edges {
                    top: gpui::px(0.0),
                    right: gpui::px(0.0),
                    bottom: gpui::px(raw.ime_bottom_px / scale),
                    left: gpui::px(0.0),
                },
                corner_radii: Default::default(),
            })
            .unwrap_or_default();

        let window = AndroidWindow::new(
            self.display.clone(),
            self.gpu_context.clone(),
            self.appearance.get(),
            insets,
            handle,
            options,
            self.windows.clone(),
        );

        let active_surface = self
            .pending_surface
            .borrow()
            .as_ref()
            .map(|p| (p.surface.clone(), p.width_px, p.height_px, p.scale_factor));
        log::info!(
            "AndroidPlatform::open_window (has_surface={})",
            active_surface.is_some()
        );
        if let Some((surface, width_px, height_px, scale_factor)) = active_surface {
            window.attach_surface_silent(surface, width_px, height_px, scale_factor);
        }

        Ok(Box::new(window))
    }

    fn window_appearance(&self) -> WindowAppearance {
        self.appearance.get()
    }

    fn open_url(&self, url: &str) {
        if let Some(callbacks) = host::callbacks() {
            callbacks.open_url(url);
        }
    }

    fn on_open_urls(&self, callback: Box<dyn FnMut(Vec<String>)>) {
        self.on_open_urls.set(callback);
    }

    fn register_url_scheme(&self, _url: &str) -> Task<Result<()>> {
        Task::ready(Ok(()))
    }

    fn prompt_for_paths(
        &self,
        _options: PathPromptOptions,
    ) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>> {
        let (tx, rx) = oneshot::channel();
        let _ = tx.send(Ok(None));
        rx
    }

    fn prompt_for_new_path(
        &self,
        _directory: &Path,
        _suggested_name: Option<&str>,
    ) -> oneshot::Receiver<Result<Option<PathBuf>>> {
        let (tx, rx) = oneshot::channel();
        let _ = tx.send(Ok(None));
        rx
    }

    fn can_select_mixed_files_and_dirs(&self) -> bool {
        false
    }

    fn reveal_path(&self, _path: &Path) {}

    fn open_with_system(&self, _path: &Path) {}

    fn on_quit(&self, callback: Box<dyn FnMut() -> bool>) {
        self.on_quit.set(callback);
    }

    fn on_reopen(&self, callback: Box<dyn FnMut()>) {
        self.on_reopen.set(callback);
    }

    fn on_system_sleep(&self, _callback: Box<dyn FnMut()>) {}

    fn on_system_wake(&self, _callback: Box<dyn FnMut()>) {}

    fn on_app_lifecycle(&self, callback: Box<dyn FnMut(AppLifecyclePhase)>) {
        self.on_app_lifecycle.set(callback);
    }

    fn on_memory_warning(&self, callback: Box<dyn FnMut()>) {
        self.on_memory_warning.set(callback);
    }

    fn set_menus(&self, _menus: Vec<Menu>, _keymap: &Keymap) {}

    fn set_dock_menu(&self, _menu: Vec<MenuItem>, _keymap: &Keymap) {}

    fn on_app_menu_action(&self, _callback: Box<dyn FnMut(&dyn Action)>) {}

    fn on_will_open_app_menu(&self, _callback: Box<dyn FnMut()>) {}

    fn on_validate_app_menu_command(&self, _callback: Box<dyn FnMut(&dyn Action) -> bool>) {}

    fn thermal_state(&self) -> ThermalState {
        ThermalState::Nominal
    }

    fn on_thermal_state_change(&self, _callback: Box<dyn FnMut()>) {}

    fn prevent_idle_sleep(&self, _reason: &str) -> Task<Result<gpui::ActivityGuard>> {
        Task::ready(Ok(gpui::ActivityGuard::noop()))
    }

    fn app_path(&self) -> Result<PathBuf> {
        std::env::current_exe().map_err(Into::into)
    }

    fn path_for_auxiliary_executable(&self, _name: &str) -> Result<PathBuf> {
        anyhow::bail!("auxiliary executables are not supported on Android")
    }

    fn set_cursor_style(&self, _style: CursorStyle) {}

    fn hide_cursor_until_mouse_moves(&self) {}

    fn is_cursor_visible(&self) -> bool {
        false
    }

    fn should_auto_hide_scrollbars(&self) -> bool {
        true
    }

    fn read_from_clipboard(&self) -> Option<ClipboardItem> {
        host::callbacks()
            .and_then(|cb| cb.read_clipboard())
            .map(ClipboardItem::new_string)
    }

    fn write_to_clipboard(&self, item: ClipboardItem) {
        if let Some(text) = item.text()
            && let Some(callbacks) = host::callbacks()
        {
            callbacks.write_clipboard(&text);
        }
    }

    fn write_credentials(&self, _url: &str, _username: &str, _password: &[u8]) -> Task<Result<()>> {
        Task::ready(Err(anyhow::anyhow!(
            "OS credential store not implemented on Android"
        )))
    }

    fn read_credentials(&self, _url: &str) -> Task<Result<Option<(String, Vec<u8>)>>> {
        Task::ready(Ok(None))
    }

    fn delete_credentials(&self, _url: &str) -> Task<Result<()>> {
        Task::ready(Ok(()))
    }

    fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout> {
        Box::new(AndroidKeyboardLayout)
    }

    fn keyboard_mapper(&self) -> Rc<dyn PlatformKeyboardMapper> {
        Rc::new(DummyKeyboardMapper)
    }

    fn on_keyboard_layout_change(&self, callback: Box<dyn FnMut()>) {
        self.on_keyboard_layout_change.set(callback);
    }
}
