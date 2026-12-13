//! Android JNI entry points and host-callback bridge for RSCode.

#[cfg(target_os = "android")]
mod imp {
    use gpui::AppLifecyclePhase;
    use gpui_android::host::{
        AndroidInsets, AndroidKeyEvent, AndroidTouchEvent, HostCallbacks, HostEvent,
        InitialDisplayState, SurfaceHandle, TouchAction, report_error, report_status,
        send_host_event, set_host_callbacks, set_initial_display,
    };
    use jni::JavaVM;
    use jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
    use jni::sys::{JNI_TRUE, jboolean, jfloat, jint};
    use std::ffi::c_void;
    use std::path::PathBuf;
    use std::ptr::NonNull;
    use std::sync::{Arc, OnceLock};
    use std::time::Duration;

    #[link(name = "android")]
    unsafe extern "C" {
        fn ANativeWindow_fromSurface(env: *mut c_void, surface: *mut c_void) -> *mut c_void;
    }

    static STARTED: OnceLock<()> = OnceLock::new();

    struct DualLogger(android_logger::AndroidLogger);

    impl log::Log for DualLogger {
        fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
            self.0.enabled(metadata)
        }

        fn log(&self, record: &log::Record<'_>) {
            self.0.log(record);
            if record.level() <= log::Level::Error {
                report_error(&format!("[{}] {}", record.target(), record.args()));
            }
        }

        fn flush(&self) {
            self.0.flush();
        }
    }

    struct JniHostCallbacks {
        jvm: JavaVM,
        activity: GlobalRef,
    }

    impl JniHostCallbacks {
        fn call_void(&self, method: &str) {
            let Ok(mut env) = self.jvm.attach_current_thread() else { return };
            let _ = env.call_method(&self.activity, method, "()V", &[]);
        }

        fn call_string_arg(&self, method: &str, value: &str) {
            let Ok(mut env) = self.jvm.attach_current_thread() else { return };
            let Ok(jstr) = env.new_string(value) else { return };
            let obj = JObject::from(jstr);
            let _ = env.call_method(&self.activity, method, "(Ljava/lang/String;)V", &[JValue::Object(&obj)]);
        }
    }

    impl HostCallbacks for JniHostCallbacks {
        fn show_soft_keyboard(&self) {
            self.call_void("showSoftKeyboard");
        }

        fn hide_soft_keyboard(&self) {
            self.call_void("hideSoftKeyboard");
        }

        fn read_clipboard(&self) -> Option<String> {
            let mut env = self.jvm.attach_current_thread().ok()?;
            let result = env
                .call_method(&self.activity, "readClipboardText", "()Ljava/lang/String;", &[])
                .ok()?
                .l()
                .ok()?;
            if result.is_null() {
                return None;
            }
            let jstr = JString::from(result);
            env.get_string(&jstr).ok().map(String::from)
        }

        fn write_clipboard(&self, text: &str) {
            self.call_string_arg("writeClipboardText", text);
        }

        fn open_url(&self, url: &str) {
            self.call_string_arg("openUrl", url);
        }

        fn request_frame(&self) {
            self.call_void("requestFrame");
        }

        fn quit(&self) {
            self.call_void("finishApp");
        }

        fn report_status(&self, status: &str, is_error: bool) {
            let Ok(mut env) = self.jvm.attach_current_thread() else { return };
            let Ok(jstr) = env.new_string(status) else { return };
            let obj = JObject::from(jstr);
            let _ = env.call_method(
                &self.activity,
                "onNativeStatus",
                "(Ljava/lang/String;Z)V",
                &[JValue::Object(&obj), JValue::Bool(u8::from(is_error))],
            );
        }

        fn report_first_frame(&self) {
            self.call_void("onFirstFrameDrawn");
        }
    }

    fn get_string(env: &mut jni::JNIEnv<'_>, s: &JString<'_>) -> String {
        env.get_string(s).map(String::from).unwrap_or_default()
    }

    #[unsafe(no_mangle)]
    #[allow(clippy::too_many_arguments, reason = "JNI signature passes startup paths and screen metrics")]
    pub extern "system" fn Java_com_rokartur_rscode_NativeBridge_nativeInit(
        mut env: jni::JNIEnv<'_>,
        _cls: JClass<'_>,
        activity: JObject<'_>,
        app_root: JString<'_>,
        user_data: JString<'_>,
        home_dir: JString<'_>,
        workspace_dir: JString<'_>,
        width_px: jint,
        height_px: jint,
        density: jfloat,
        refresh_hz: jfloat,
        dark_mode: jboolean,
    ) {
        if STARTED.set(()).is_err() {
            return;
        }

        let android_log = android_logger::AndroidLogger::new(
            android_logger::Config::default()
                .with_max_level(log::LevelFilter::Info)
                .with_tag("RSCode"),
        );
        if log::set_boxed_logger(Box::new(DualLogger(android_log))).is_ok() {
            log::set_max_level(log::LevelFilter::Info);
        }

        std::panic::set_hook(Box::new(|info| {
            let msg = format!("PANIC: {info}");
            log::error!("{msg}");
            report_error(&msg);
        }));

        set_initial_display(InitialDisplayState {
            width_px: width_px.max(1) as u32,
            height_px: height_px.max(1) as u32,
            scale_factor: density.max(0.5),
            refresh_hz: if refresh_hz > 1.0 { refresh_hz } else { 60.0 },
            dark_mode: dark_mode == JNI_TRUE,
        });

        if let (Ok(jvm), Ok(activity_ref)) = (env.get_java_vm(), env.new_global_ref(&activity)) {
            set_host_callbacks(Arc::new(JniHostCallbacks {
                jvm,
                activity: activity_ref,
            }));
        }

        let app_root = PathBuf::from(get_string(&mut env, &app_root));
        let user_data = PathBuf::from(get_string(&mut env, &user_data));
        let home_dir = PathBuf::from(get_string(&mut env, &home_dir));
        let workspace_raw = get_string(&mut env, &workspace_dir);
        let workspace = (!workspace_raw.is_empty()).then(|| PathBuf::from(workspace_raw));

        std::thread::Builder::new()
            .name("gpui-main".to_owned())
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                report_status("Starting RSCode runtime...");
                if let Err(error) = rscode_app::run_android(app_root, user_data, home_dir, workspace) {
                    let msg = format!("run_android failed: {error:#}");
                    log::error!("{msg}");
                    report_error(&msg);
                }
            })
            .expect("spawn gpui-main thread");
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_rokartur_rscode_NativeBridge_nativeSurfaceCreated(
        env: jni::JNIEnv<'_>,
        _cls: JClass<'_>,
        surface: JObject<'_>,
        width_px: jint,
        height_px: jint,
        density: jfloat,
    ) {
        // SAFETY: `env.get_raw()` and `surface.as_raw()` are valid JNI pointers for a live Surface.
        let window_ptr = unsafe {
            ANativeWindow_fromSurface(env.get_raw().cast(), surface.as_raw().cast())
        };
        let Some(ptr) = NonNull::new(window_ptr) else {
            log::error!("ANativeWindow_fromSurface returned null");
            return;
        };
        // SAFETY: `ANativeWindow_fromSurface` returns a newly acquired `ANativeWindow*`.
        let handle = unsafe { SurfaceHandle::from_raw_owned(ptr) };
        send_host_event(HostEvent::SurfaceCreated {
            surface: handle,
            width_px: width_px.max(1) as u32,
            height_px: height_px.max(1) as u32,
            scale_factor: density.max(0.5),
        });
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_rokartur_rscode_NativeBridge_nativeSurfaceChanged(
        _env: jni::JNIEnv<'_>,
        _cls: JClass<'_>,
        width_px: jint,
        height_px: jint,
        density: jfloat,
    ) {
        send_host_event(HostEvent::SurfaceResized {
            width_px: width_px.max(1) as u32,
            height_px: height_px.max(1) as u32,
            scale_factor: density.max(0.5),
        });
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_rokartur_rscode_NativeBridge_nativeSurfaceDestroyed(
        _env: jni::JNIEnv<'_>,
        _cls: JClass<'_>,
    ) {
        let (tx, rx) = std::sync::mpsc::channel();
        send_host_event(HostEvent::SurfaceDestroyed(tx));
        let _ = rx.recv_timeout(Duration::from_secs(2));
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_rokartur_rscode_NativeBridge_nativeVsyncFrame(
        _env: jni::JNIEnv<'_>,
        _cls: JClass<'_>,
    ) {
        send_host_event(HostEvent::VsyncFrame);
    }

    #[unsafe(no_mangle)]
    #[allow(clippy::too_many_arguments, reason = "JNI signature mirrors MotionEvent fields")]
    pub extern "system" fn Java_com_rokartur_rscode_NativeBridge_nativeTouchEvent(
        _env: jni::JNIEnv<'_>,
        _cls: JClass<'_>,
        action: jint,
        pointer_id: jint,
        x_px: jfloat,
        y_px: jfloat,
        tool_type: jint,
        button_state: jint,
        meta_state: jint,
    ) {
        let action = match action {
            0 | 5 => TouchAction::Down,
            2 => TouchAction::Move,
            1 | 6 => TouchAction::Up,
            _ => TouchAction::Cancel,
        };
        send_host_event(HostEvent::Touch(AndroidTouchEvent {
            action,
            pointer_id,
            x_px,
            y_px,
            tool_type,
            button_state,
            meta_state,
        }));
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_rokartur_rscode_NativeBridge_nativeScrollEvent(
        _env: jni::JNIEnv<'_>,
        _cls: JClass<'_>,
        x_px: jfloat,
        y_px: jfloat,
        dx: jfloat,
        dy: jfloat,
        meta_state: jint,
    ) {
        let (ctrl, alt, shift, meta) = decode_modifiers(meta_state);
        send_host_event(HostEvent::Scroll {
            x_px,
            y_px,
            dx,
            dy,
            ctrl,
            alt,
            shift,
            meta,
        });
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_rokartur_rscode_NativeBridge_nativeKeyEvent(
        _env: jni::JNIEnv<'_>,
        _cls: JClass<'_>,
        down: jboolean,
        key_code: jint,
        unicode_char: jint,
        meta_state: jint,
        repeat_count: jint,
    ) {
        let (ctrl, alt, shift, meta) = decode_modifiers(meta_state);
        let Some((key, key_char)) = map_android_keycode(key_code, unicode_char, ctrl || alt || meta) else {
            return;
        };
        send_host_event(HostEvent::Key(AndroidKeyEvent {
            down: down == JNI_TRUE,
            key,
            key_char,
            ctrl,
            alt,
            shift,
            meta,
            is_held: repeat_count > 0,
        }));
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_rokartur_rscode_NativeBridge_nativeImeCommitText(
        mut env: jni::JNIEnv<'_>,
        _cls: JClass<'_>,
        text: JString<'_>,
    ) {
        let text = get_string(&mut env, &text);
        send_host_event(HostEvent::ImeCommitText(text));
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_rokartur_rscode_NativeBridge_nativeImeSetComposingText(
        mut env: jni::JNIEnv<'_>,
        _cls: JClass<'_>,
        text: JString<'_>,
    ) {
        let text = get_string(&mut env, &text);
        send_host_event(HostEvent::ImeSetComposing(text));
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_rokartur_rscode_NativeBridge_nativeImeFinishComposing(
        _env: jni::JNIEnv<'_>,
        _cls: JClass<'_>,
    ) {
        send_host_event(HostEvent::ImeFinishComposing);
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_rokartur_rscode_NativeBridge_nativeImeDeleteSurrounding(
        _env: jni::JNIEnv<'_>,
        _cls: JClass<'_>,
        before: jint,
        after: jint,
    ) {
        send_host_event(HostEvent::ImeDeleteSurrounding {
            before_utf16: before,
            after_utf16: after,
        });
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_rokartur_rscode_NativeBridge_nativeInsetsChanged(
        _env: jni::JNIEnv<'_>,
        _cls: JClass<'_>,
        top_px: jfloat,
        right_px: jfloat,
        bottom_px: jfloat,
        left_px: jfloat,
        ime_bottom_px: jfloat,
    ) {
        send_host_event(HostEvent::InsetsChanged(AndroidInsets {
            top_px,
            right_px,
            bottom_px,
            left_px,
            ime_bottom_px,
        }));
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_rokartur_rscode_NativeBridge_nativeAppearanceChanged(
        _env: jni::JNIEnv<'_>,
        _cls: JClass<'_>,
        dark_mode: jboolean,
    ) {
        send_host_event(HostEvent::AppearanceChanged {
            dark_mode: dark_mode == JNI_TRUE,
        });
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_rokartur_rscode_NativeBridge_nativeLifecycleChanged(
        _env: jni::JNIEnv<'_>,
        _cls: JClass<'_>,
        phase: jint,
    ) {
        let phase = match phase {
            0 => AppLifecyclePhase::Foreground,
            1 => AppLifecyclePhase::Active,
            2 => AppLifecyclePhase::Inactive,
            3 => AppLifecyclePhase::Background,
            _ => AppLifecyclePhase::Disconnected,
        };
        send_host_event(HostEvent::Lifecycle(phase));
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_rokartur_rscode_NativeBridge_nativeMemoryWarning(
        _env: jni::JNIEnv<'_>,
        _cls: JClass<'_>,
    ) {
        send_host_event(HostEvent::MemoryWarning);
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_rokartur_rscode_NativeBridge_nativeBackPressed(
        _env: jni::JNIEnv<'_>,
        _cls: JClass<'_>,
    ) {
        send_host_event(HostEvent::BackPressed);
    }

    fn decode_modifiers(meta_state: jint) -> (bool, bool, bool, bool) {
        const META_SHIFT_ON: i32 = 1;
        const META_ALT_ON: i32 = 2;
        const META_CTRL_ON: i32 = 0x1000;
        const META_META_ON: i32 = 0x10000;
        (
            meta_state & META_CTRL_ON != 0,
            meta_state & META_ALT_ON != 0,
            meta_state & META_SHIFT_ON != 0,
            meta_state & META_META_ON != 0,
        )
    }

    fn map_android_keycode(
        key_code: jint,
        unicode_char: jint,
        has_command_mod: bool,
    ) -> Option<(String, Option<String>)> {
        let named = match key_code {
            19 => Some("up"),
            20 => Some("down"),
            21 => Some("left"),
            22 => Some("right"),
            61 => Some("tab"),
            62 => Some("space"),
            66 | 160 => Some("enter"),
            67 => Some("backspace"),
            111 => Some("escape"),
            112 => Some("delete"),
            122 => Some("home"),
            123 => Some("end"),
            92 => Some("pageup"),
            93 => Some("pagedown"),
            124 => Some("insert"),
            131 => Some("f1"),
            132 => Some("f2"),
            133 => Some("f3"),
            134 => Some("f4"),
            135 => Some("f5"),
            136 => Some("f6"),
            137 => Some("f7"),
            138 => Some("f8"),
            139 => Some("f9"),
            140 => Some("f10"),
            141 => Some("f11"),
            142 => Some("f12"),
            _ => None,
        };
        if let Some(name) = named {
            let ch = match key_code {
                62 if !has_command_mod => Some(" ".to_owned()),
                _ => None,
            };
            return Some((name.to_owned(), ch));
        }
        if (29..=54).contains(&key_code) {
            let letter = ((b'a' + (key_code - 29) as u8) as char).to_string();
            let key_char = (!has_command_mod)
                .then(|| {
                    u32::try_from(unicode_char)
                        .ok()
                        .and_then(char::from_u32)
                        .filter(|c| !c.is_control())
                        .map(|c| c.to_string())
                })
                .flatten();
            return Some((letter, key_char));
        }
        if (7..=16).contains(&key_code) {
            let digit = ((b'0' + (key_code - 7) as u8) as char).to_string();
            let key_char = (!has_command_mod)
                .then(|| {
                    u32::try_from(unicode_char)
                        .ok()
                        .and_then(char::from_u32)
                        .filter(|c| !c.is_control())
                        .map(|c| c.to_string())
                })
                .flatten();
            return Some((digit, key_char));
        }
        if let Some(ch) = u32::try_from(unicode_char)
            .ok()
            .and_then(char::from_u32)
            .filter(|c| !c.is_control())
        {
            let s = ch.to_string();
            return Some((s.clone(), (!has_command_mod).then_some(s)));
        }
        None
    }
}
