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
    use jni::objects::{GlobalRef, JByteArray, JClass, JObject, JObjectArray, JString, JValue};
    use jni::sys::{JNI_TRUE, jboolean, jfloat, jint, jlong};
    use std::collections::VecDeque;
    use std::ffi::c_void;
    use std::path::PathBuf;
    use std::ptr::NonNull;
    use std::sync::{Arc, Mutex, OnceLock};
    use std::time::Duration;

    #[link(name = "android")]
    unsafe extern "C" {
        fn ANativeWindow_fromSurface(env: *mut c_void, surface: *mut c_void) -> *mut c_void;
    }

    static STARTED: OnceLock<()> = OnceLock::new();
    static APP_PATHS: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();
    static LOG_BUFFER: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
    const MAX_LOG_LINES: usize = 300;

    fn push_log_line(line: String) {
        if let Ok(mut buf) = LOG_BUFFER.lock() {
            if buf.len() >= MAX_LOG_LINES {
                buf.pop_front();
            }
            buf.push_back(line);
        }
    }

    fn recent_logs() -> Vec<String> {
        LOG_BUFFER
            .lock()
            .map(|buf| buf.iter().cloned().collect())
            .unwrap_or_default()
    }

    struct DualLogger(android_logger::AndroidLogger);

    impl log::Log for DualLogger {
        fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
            self.0.enabled(metadata)
        }

        fn log(&self, record: &log::Record<'_>) {
            self.0.log(record);
            if record.level() <= log::Level::Info {
                push_log_line(format!("[{}][{}] {}", record.level(), record.target(), record.args()));
            }
            if record.level() <= log::Level::Error {
                report_error(&format!("[{}] {}", record.target(), record.args()));
            }
        }

        fn flush(&self) {
            self.0.flush();
        }
    }

    struct JniHostCallbacks {
        jvm: Arc<JavaVM>,
        activity: Arc<GlobalRef>,
    }

    impl JniHostCallbacks {
        fn call_void(&self, method: &str) {
            let Ok(mut env) = self.jvm.attach_current_thread() else { return };
            let _ = env.call_method(self.activity.as_obj(), method, "()V", &[]);
        }

        fn call_string_arg(&self, method: &str, value: &str) {
            let Ok(mut env) = self.jvm.attach_current_thread() else { return };
            let Ok(jstr) = env.new_string(value) else { return };
            let obj = JObject::from(jstr);
            let _ = env.call_method(self.activity.as_obj(), method, "(Ljava/lang/String;)V", &[JValue::Object(&obj)]);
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
                .call_method(self.activity.as_obj(), "readClipboardText", "()Ljava/lang/String;", &[])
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
                self.activity.as_obj(),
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

    fn execute_android_http(
        jvm: &JavaVM,
        activity: &GlobalRef,
        url: &str,
        method: &str,
        headers: &[(&str, &str)],
        body: Option<&[u8]>,
        timeout_ms: u64,
    ) -> anyhow::Result<exthost::request::Response> {
        let mut env = jvm
            .attach_current_thread()
            .map_err(|e| anyhow::anyhow!("JNI attach failed: {e}"))?;
        let j_url = env.new_string(url)?;
        let j_method = env.new_string(method)?;
        let header_count = i32::try_from(headers.len().saturating_mul(2)).unwrap_or(0);
        let j_headers = env.new_object_array(header_count, "java/lang/String", JObject::null())?;
        for (idx, (name, value)) in headers.iter().enumerate() {
            let base = i32::try_from(idx.saturating_mul(2)).unwrap_or(0);
            let j_name = env.new_string(name)?;
            let j_val = env.new_string(value)?;
            env.set_object_array_element(&j_headers, base, j_name)?;
            env.set_object_array_element(&j_headers, base + 1, j_val)?;
        }
        let j_body = match body {
            Some(bytes) => JObject::from(env.byte_array_from_slice(bytes)?),
            None => JObject::null(),
        };
        let j_timeout = i32::try_from(timeout_ms.min(i32::MAX as u64)).unwrap_or(60_000);
        let url_obj = JObject::from(j_url);
        let method_obj = JObject::from(j_method);
        let headers_obj = JObject::from(j_headers);

        let result = env.call_method(
            activity.as_obj(),
            "httpRequest",
            "(Ljava/lang/String;Ljava/lang/String;[Ljava/lang/String;[BI)[B",
            &[
                JValue::Object(&url_obj),
                JValue::Object(&method_obj),
                JValue::Object(&headers_obj),
                JValue::Object(&j_body),
                JValue::Int(j_timeout),
            ],
        );
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
            anyhow::bail!("Java exception during HTTP request to {url}");
        }
        let raw_obj = result?.l()?;
        if raw_obj.is_null() {
            anyhow::bail!("Android httpRequest returned null for {url}");
        }
        let byte_arr = JByteArray::from(raw_obj);
        let bytes = env.convert_byte_array(&byte_arr)?;
        if bytes.len() < 4 {
            anyhow::bail!("Android httpRequest returned truncated buffer for {url}");
        }
        let status = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if status == 0 {
            let err = String::from_utf8_lossy(&bytes[4..]);
            anyhow::bail!("HTTP error ({url}): {err}");
        }
        Ok(exthost::request::Response {
            status: u16::try_from(status).unwrap_or(500),
            body: bytes[4..].to_vec(),
        })
    }

    fn execute_android_termux_available(jvm: &JavaVM, activity: &GlobalRef) -> bool {
        let Ok(mut env) = jvm.attach_current_thread() else { return false };
        let res = env.call_method(activity.as_obj(), "isTermuxAvailable", "()Z", &[]);
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
            return false;
        }
        res.ok().and_then(|v| v.z().ok()).unwrap_or(false)
    }

    fn execute_android_termux_launch(
        jvm: &JavaVM,
        activity: &GlobalRef,
        path: &str,
        args: &[String],
        workdir: &str,
    ) -> Result<(), String> {
        let mut env = jvm
            .attach_current_thread()
            .map_err(|e| format!("JNI attach failed: {e}"))?;
        let j_path = env.new_string(path).map_err(|e| e.to_string())?;
        let j_workdir = env.new_string(workdir).map_err(|e| e.to_string())?;
        let arg_count = i32::try_from(args.len()).unwrap_or(0);
        let j_args = env
            .new_object_array(arg_count, "java/lang/String", JObject::null())
            .map_err(|e| e.to_string())?;
        for (idx, arg) in args.iter().enumerate() {
            let j_arg = env.new_string(arg).map_err(|e| e.to_string())?;
            env.set_object_array_element(&j_args, i32::try_from(idx).unwrap_or(0), j_arg)
                .map_err(|e| e.to_string())?;
        }
        let path_obj = JObject::from(j_path);
        let args_obj = JObject::from(j_args);
        let workdir_obj = JObject::from(j_workdir);
        let res = env.call_method(
            activity.as_obj(),
            "launchTermuxCommand",
            "(Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
            &[
                JValue::Object(&path_obj),
                JValue::Object(&args_obj),
                JValue::Object(&workdir_obj),
            ],
        );
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
            return Err("Java exception launching Termux RUN_COMMAND".to_owned());
        }
        let err_obj = res.map_err(|e| e.to_string())?.l().map_err(|e| e.to_string())?;
        if err_obj.is_null() {
            Ok(())
        } else {
            let jstr = JString::from(err_obj);
            let msg = env.get_string(&jstr).map(String::from).unwrap_or_else(|_| "Termux launch failed".to_owned());
            Err(msg)
        }
    }

    fn execute_android_open_debug_overlay(jvm: &JavaVM, activity: &GlobalRef) {
        let Ok(mut env) = jvm.attach_current_thread() else { return };
        let _ = env.call_method(activity.as_obj(), "openDebugOverlay", "()V", &[]);
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
    }

    fn execute_android_file_picker(
        jvm: &JavaVM,
        activity: &GlobalRef,
        request_id: i64,
        mode: i32,
        multiple: bool,
        suggested_name: &str,
    ) -> Result<(), String> {
        let mut env = jvm
            .attach_current_thread()
            .map_err(|e| format!("JNI attach failed: {e}"))?;
        let j_name = env.new_string(suggested_name).map_err(|e| e.to_string())?;
        let name_obj = JObject::from(j_name);
        let res = env.call_method(
            activity.as_obj(),
            "openSystemFilePicker",
            "(JIZLjava/lang/String;)V",
            &[
                JValue::Long(request_id),
                JValue::Int(mode),
                JValue::Bool(u8::from(multiple)),
                JValue::Object(&name_obj),
            ],
        );
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
            return Err("Java exception opening Android system file picker".to_owned());
        }
        res.map(|_| ()).map_err(|e| e.to_string())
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
        tmp_dir: JString<'_>,
        native_lib_dir: JString<'_>,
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
            let jvm = Arc::new(jvm);
            let activity_ref = Arc::new(activity_ref);
            set_host_callbacks(Arc::new(JniHostCallbacks {
                jvm: Arc::clone(&jvm),
                activity: Arc::clone(&activity_ref),
            }));
            let jvm_http = Arc::clone(&jvm);
            let act_http = Arc::clone(&activity_ref);
            exthost::request::set_android_http_handler(Arc::new(
                move |url, method, headers, body, timeout_ms| {
                    execute_android_http(&jvm_http, &act_http, url, method, headers, body, timeout_ms)
                },
            ));
            let jvm_avail = Arc::clone(&jvm);
            let act_avail = Arc::clone(&activity_ref);
            let jvm_launch = Arc::clone(&jvm);
            let act_launch = Arc::clone(&activity_ref);
            rscode_app::set_android_termux_bridge(
                Arc::new(move || execute_android_termux_available(&jvm_avail, &act_avail)),
                Arc::new(move |path, args, workdir| {
                    execute_android_termux_launch(&jvm_launch, &act_launch, path, args, workdir)
                }),
            );
            let jvm_overlay = Arc::clone(&jvm);
            let act_overlay = Arc::clone(&activity_ref);
            rscode_app::set_android_debug_overlay_handler(Arc::new(move || {
                execute_android_open_debug_overlay(&jvm_overlay, &act_overlay);
            }));
            let jvm_picker = Arc::clone(&jvm);
            let act_picker = Arc::clone(&activity_ref);
            rscode_app::set_android_file_picker_handler(Arc::new(
                move |request_id, mode, multiple, suggested_name| {
                    execute_android_file_picker(
                        &jvm_picker,
                        &act_picker,
                        request_id,
                        mode,
                        multiple,
                        suggested_name,
                    )
                },
            ));
        }

        let app_root = PathBuf::from(get_string(&mut env, &app_root));
        let user_data = PathBuf::from(get_string(&mut env, &user_data));
        let home_dir = PathBuf::from(get_string(&mut env, &home_dir));
        let workspace_raw = get_string(&mut env, &workspace_dir);
        let workspace = (!workspace_raw.is_empty()).then(|| PathBuf::from(workspace_raw));
        let tmp_raw = get_string(&mut env, &tmp_dir);
        let native_lib_raw = get_string(&mut env, &native_lib_dir);

        if !tmp_raw.is_empty() {
            let _ = std::fs::create_dir_all(&tmp_raw);
            // SAFETY: Called once in `nativeInit` before spawning any Rust worker threads.
            unsafe {
                std::env::set_var("TMPDIR", &tmp_raw);
                std::env::set_var("PYTHONPYCACHEPREFIX", PathBuf::from(&tmp_raw).join("pycache"));
            }
        }
        if !native_lib_raw.is_empty() {
            // SAFETY: Called once in `nativeInit` before spawning any Rust worker threads.
            unsafe { std::env::set_var("RSCODE_ANDROID_NATIVE_LIB_DIR", &native_lib_raw) };
        }
        if !app_root.as_os_str().is_empty() {
            let usr_root = app_root.join("usr");
            let usr_bin = usr_root.join("bin");
            let mut path_parts = vec![usr_bin.to_string_lossy().into_owned()];
            if !native_lib_raw.is_empty() {
                path_parts.push(native_lib_raw.clone());
            }
            if let Ok(existing) = std::env::var("PATH")
                && !existing.is_empty()
            {
                path_parts.push(existing);
            } else {
                path_parts.push("/system/bin".to_owned());
            }
            // SAFETY: Called once in `nativeInit` before spawning any Rust worker threads.
            // Note: Keep LD_LIBRARY_PATH scoped to child processes in `apply_android_node_env`
            // so Termux's libc++_shared.so never collides with the NDK libc++_shared.so in-process.
            unsafe {
                std::env::set_var("RSCODE_ANDROID_APP_ROOT", &app_root);
                std::env::set_var("PYTHONHOME", &usr_root);
                std::env::set_var("PREFIX", &usr_root);
                std::env::set_var("PATH", path_parts.join(":"));
            }
        }
        if !home_dir.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(&home_dir);
            // SAFETY: Called once in `nativeInit` before spawning any Rust worker threads.
            unsafe { std::env::set_var("HOME", &home_dir) };
        }

        let _ = APP_PATHS.set((app_root.clone(), user_data.clone()));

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
    pub extern "system" fn Java_com_rokartur_rscode_NativeBridge_nativeRunFeatureTests(
        mut env: jni::JNIEnv<'_>,
        _cls: JClass<'_>,
        report_dir: JString<'_>,
    ) {
        let report_dir = PathBuf::from(get_string(&mut env, &report_dir));
        let Some((app_root, user_data)) = APP_PATHS.get().cloned() else {
            report_error("Cannot run tests: RSCode not initialized yet");
            return;
        };
        let logs = recent_logs();
        let _ = std::thread::Builder::new()
            .name("android-tester".to_owned())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                report_status("Running RSCode Android feature self-tests...");
                match rscode_app::run_android_feature_tests(
                    &app_root,
                    &user_data,
                    &report_dir,
                    &logs,
                    |line| report_status(line),
                ) {
                    Ok(summary) => {
                        report_status(&format!(
                            "Tests done: {} pass, {} fail, {} unsupported. Saved: {}",
                            summary.passed,
                            summary.failed,
                            summary.unsupported,
                            summary.markdown_path.display()
                        ));
                    }
                    Err(error) => {
                        report_error(&format!("Feature test runner failed: {error:#}"));
                    }
                }
            });
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_rokartur_rscode_NativeBridge_nativeFileDialogResult(
        mut env: jni::JNIEnv<'_>,
        _cls: JClass<'_>,
        request_id: jlong,
        paths: JObjectArray<'_>,
    ) {
        let mut resolved = Vec::new();
        if !paths.is_null()
            && let Ok(len) = env.get_array_length(&paths)
        {
            for idx in 0..len {
                if let Ok(elem) = env.get_object_array_element(&paths, idx)
                    && !elem.is_null()
                {
                    let jstr = JString::from(elem);
                    let path_str = get_string(&mut env, &jstr);
                    if !path_str.is_empty() {
                        resolved.push(PathBuf::from(path_str));
                    }
                }
            }
        }
        rscode_app::resolve_android_file_dialog(request_id, resolved);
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
