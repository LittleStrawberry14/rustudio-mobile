//! Android `NativeActivity` entry point for RusTudio.

// Android Bionic's Scudo allocator caps each Primary size class at 256 MiB
// (`RegionSizeLog = 28`), which crashes large 300k+ instance places with
// `Can't populate more pages for size class ...` even when gigabytes of RAM
// are free. Use mimalloc for Rust allocations on Android instead.
#[cfg(target_os = "android")]
#[global_allocator]
static GLOBAL_ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[cfg(target_os = "android")]
mod android_entry {
    use std::ffi::{CStr, CString};
    use std::io::{self, Read};
    use std::os::raw::{c_char, c_void};
    use std::path::{Component, Path, PathBuf};
    use std::sync::OnceLock;
    use std::time::Instant;

    use android_activity::AndroidApp;
    use jni_sys::{jboolean, jclass, jint, jobject, jstring, jvalue, JNIEnv, JavaVM, JNI_OK, JNI_TRUE};

    struct JvmHandle {
        vm: *mut JavaVM,
        activity: jobject,
    }
    // SAFETY: JavaVM* and global ref jobject are valid across threads in JNI.
    unsafe impl Send for JvmHandle {}
    unsafe impl Sync for JvmHandle {}

    static JVM: OnceLock<JvmHandle> = OnceLock::new();

    unsafe fn with_jni_env<R>(f: impl FnOnce(*mut JNIEnv, jobject) -> R) -> Option<R> {
        let handle = JVM.get()?;
        let vm = handle.vm;
        let get_env = (**vm).GetEnv?;
        let mut env: *mut c_void = std::ptr::null_mut();
        let mut attached = false;
        let rc = get_env(vm, &mut env, jni_sys::JNI_VERSION_1_6);
        if rc == jni_sys::JNI_EDETACHED {
            let attach = (**vm).AttachCurrentThread?;
            if attach(vm, &mut env, std::ptr::null_mut()) != JNI_OK {
                return None;
            }
            attached = true;
        } else if rc != JNI_OK {
            return None;
        }
        let env = env as *mut JNIEnv;
        let res = f(env, handle.activity);
        if let Some(exc_check) = (**env).ExceptionCheck {
            if exc_check(env) == JNI_TRUE {
                if let Some(exc_clear) = (**env).ExceptionClear {
                    exc_clear(env);
                }
            }
        }
        if attached {
            if let Some(detach) = (**vm).DetachCurrentThread {
                detach(vm);
            }
        }
        Some(res)
    }

    unsafe fn jstring_to_rust(env: *mut JNIEnv, s: jstring) -> Option<String> {
        if s.is_null() {
            return None;
        }
        let get_chars = (**env).GetStringUTFChars?;
        let rel_chars = (**env).ReleaseStringUTFChars?;
        let ptr = get_chars(env, s, std::ptr::null_mut());
        if ptr.is_null() {
            return None;
        }
        let text = CStr::from_ptr(ptr).to_string_lossy().into_owned();
        rel_chars(env, s, ptr);
        Some(text)
    }

    fn call_void_method(name: &str, sig: &str, args: &[jvalue]) {
        let Ok(c_name) = CString::new(name) else { return };
        let Ok(c_sig) = CString::new(sig) else { return };
        unsafe {
            let _ = with_jni_env(|env, activity| {
                let Some(get_cls) = (**env).GetObjectClass else { return };
                let Some(get_mid) = (**env).GetMethodID else { return };
                let Some(call_void) = (**env).CallVoidMethodA else { return };
                let cls = get_cls(env, activity);
                if cls.is_null() {
                    return;
                }
                let mid = get_mid(env, cls, c_name.as_ptr(), c_sig.as_ptr());
                if !mid.is_null() {
                    call_void(env, activity, mid, args.as_ptr());
                }
                if let Some(del) = (**env).DeleteLocalRef {
                    del(env, cls);
                }
            });
        }
    }

    fn host_set_keyboard(show: bool) {
        if show {
            call_void_method("showSoftKeyboard", "()V", &[]);
        } else {
            call_void_method("hideSoftKeyboard", "()V", &[]);
        }
    }

    fn host_set_orientation(mode: u8) {
        let arg = jvalue { i: mode as jint };
        call_void_method("setOrientationMode", "(I)V", &[arg]);
    }

    fn host_open_saf_picker() {
        call_void_method("openDocumentPicker", "()V", &[]);
    }

    fn host_open_url(url: &str) {
        let Ok(c_url) = CString::new(url) else { return };
        let Ok(c_name) = CString::new("openUrl") else { return };
        let Ok(c_sig) = CString::new("(Ljava/lang/String;)V") else { return };
        unsafe {
            let _ = with_jni_env(|env, activity| {
                let Some(get_cls) = (**env).GetObjectClass else { return };
                let Some(get_mid) = (**env).GetMethodID else { return };
                let Some(new_str) = (**env).NewStringUTF else { return };
                let Some(call_void) = (**env).CallVoidMethodA else { return };
                let cls = get_cls(env, activity);
                if cls.is_null() { return; }
                let mid = get_mid(env, cls, c_name.as_ptr(), c_sig.as_ptr());
                let jstr = new_str(env, c_url.as_ptr() as *const c_char);
                if !mid.is_null() && !jstr.is_null() {
                    let arg = jvalue { l: jstr };
                    call_void(env, activity, mid, &arg);
                }
                if let Some(del) = (**env).DeleteLocalRef {
                    if !jstr.is_null() { del(env, jstr); }
                    del(env, cls);
                }
            });
        }
    }

    fn host_clipboard_set(text: &str) {
        let Ok(c_text) = CString::new(text) else { return };
        let Ok(c_name) = CString::new("setClipboardText") else { return };
        let Ok(c_sig) = CString::new("(Ljava/lang/String;)V") else { return };
        unsafe {
            let _ = with_jni_env(|env, activity| {
                let Some(get_cls) = (**env).GetObjectClass else { return };
                let Some(get_mid) = (**env).GetMethodID else { return };
                let Some(new_str) = (**env).NewStringUTF else { return };
                let Some(call_void) = (**env).CallVoidMethodA else { return };
                let cls = get_cls(env, activity);
                if cls.is_null() { return; }
                let mid = get_mid(env, cls, c_name.as_ptr(), c_sig.as_ptr());
                let jstr = new_str(env, c_text.as_ptr() as *const c_char);
                if !mid.is_null() && !jstr.is_null() {
                    let arg = jvalue { l: jstr };
                    call_void(env, activity, mid, &arg);
                }
                if let Some(del) = (**env).DeleteLocalRef {
                    if !jstr.is_null() { del(env, jstr); }
                    del(env, cls);
                }
            });
        }
    }

    fn host_clipboard_get() -> Option<String> {
        let c_name = CString::new("getClipboardText").ok()?;
        let c_sig = CString::new("()Ljava/lang/String;").ok()?;
        unsafe {
            with_jni_env(|env, activity| {
                let get_cls = (**env).GetObjectClass?;
                let get_mid = (**env).GetMethodID?;
                let call_obj = (**env).CallObjectMethodA?;
                let cls = get_cls(env, activity);
                if cls.is_null() { return None; }
                let mid = get_mid(env, cls, c_name.as_ptr(), c_sig.as_ptr());
                let res = if !mid.is_null() {
                    let obj = call_obj(env, activity, mid, std::ptr::null());
                    let s = jstring_to_rust(env, obj as jstring);
                    if let Some(del) = (**env).DeleteLocalRef {
                        if !obj.is_null() { del(env, obj); }
                    }
                    s
                } else {
                    None
                };
                if let Some(del) = (**env).DeleteLocalRef {
                    del(env, cls);
                }
                res
            })
            .flatten()
        }
    }

    fn host_haptic(kind: u8) {
        let arg = jvalue { i: kind as jint };
        call_void_method("performHaptic", "(I)V", &[arg]);
    }

    fn host_share_text(title: &str, text: &str) {
        let Ok(c_title) = CString::new(title) else { return };
        let Ok(c_text) = CString::new(text) else { return };
        let Ok(c_name) = CString::new("shareText") else { return };
        let Ok(c_sig) = CString::new("(Ljava/lang/String;Ljava/lang/String;)V") else { return };
        unsafe {
            let _ = with_jni_env(|env, activity| {
                let Some(get_cls) = (**env).GetObjectClass else { return };
                let Some(get_mid) = (**env).GetMethodID else { return };
                let Some(new_str) = (**env).NewStringUTF else { return };
                let Some(call_void) = (**env).CallVoidMethodA else { return };
                let cls = get_cls(env, activity);
                if cls.is_null() { return; }
                let mid = get_mid(env, cls, c_name.as_ptr(), c_sig.as_ptr());
                let jtitle = new_str(env, c_title.as_ptr() as *const c_char);
                let jtext = new_str(env, c_text.as_ptr() as *const c_char);
                if !mid.is_null() && !jtitle.is_null() && !jtext.is_null() {
                    let args = [jvalue { l: jtitle }, jvalue { l: jtext }];
                    call_void(env, activity, mid, args.as_ptr());
                }
                if let Some(del) = (**env).DeleteLocalRef {
                    if !jtitle.is_null() { del(env, jtitle); }
                    if !jtext.is_null() { del(env, jtext); }
                    del(env, cls);
                }
            });
        }
    }

    fn init_jni_bridge(app: &AndroidApp) {
        let vm = app.vm_as_ptr() as *mut JavaVM;
        let activity = app.activity_as_ptr() as jobject;
        if !vm.is_null() && !activity.is_null() {
            let _ = JVM.set(JvmHandle { vm, activity });
            rustudio::android_bridge::register_host_callbacks(rustudio::android_bridge::HostCallbacks {
                set_keyboard: host_set_keyboard,
                set_orientation: host_set_orientation,
                clipboard_get: host_clipboard_get,
                clipboard_set: host_clipboard_set,
                open_saf_picker: host_open_saf_picker,
                open_url: host_open_url,
                haptic: host_haptic,
                share_text: host_share_text,
            });
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn Java_com_rustudio_app_RustudioActivity_nativeOnImeText(
        env: *mut JNIEnv,
        _cls: jclass,
        text: jstring,
    ) {
        if let Some(s) = jstring_to_rust(env, text) {
            rustudio::android_bridge::push_ime_text(s);
        }
    }

    #[no_mangle]
    pub extern "C" fn Java_com_rustudio_app_RustudioActivity_nativeOnImeKey(
        _env: *mut JNIEnv,
        _cls: jclass,
        key_code: jint,
    ) {
        rustudio::android_bridge::push_ime_keycode(key_code);
    }

    #[no_mangle]
    pub extern "C" fn Java_com_rustudio_app_RustudioActivity_nativeOnImeHeight(
        _env: *mut JNIEnv,
        _cls: jclass,
        height_px: jint,
    ) {
        rustudio::android_bridge::set_ime_height_px(height_px);
    }

    #[no_mangle]
    pub extern "C" fn Java_com_rustudio_app_RustudioActivity_nativeOnSafeInsets(
        _env: *mut JNIEnv,
        _cls: jclass,
        left: jint,
        top: jint,
        right: jint,
        bottom: jint,
    ) {
        rustudio::android_bridge::set_safe_insets_px(left, top, right, bottom);
    }

    #[no_mangle]
    pub extern "C" fn Java_com_rustudio_app_RustudioActivity_nativeOnBackPressed(
        _env: *mut JNIEnv,
        _cls: jclass,
    ) -> jboolean {
        rustudio::android_bridge::notify_back_pressed();
        JNI_TRUE
    }

    #[no_mangle]
    pub extern "C" fn Java_com_rustudio_app_RustudioActivity_nativeOnLifecyclePaused(
        _env: *mut JNIEnv,
        _cls: jclass,
        paused: jboolean,
    ) {
        rustudio::android_bridge::set_app_paused(paused != 0);
    }

    #[no_mangle]
    pub extern "C" fn Java_com_rustudio_app_RustudioActivity_nativeOnTrimMemory(
        _env: *mut JNIEnv,
        _cls: jclass,
        level: jint,
    ) {
        rustudio::android_bridge::notify_trim_memory(level);
    }

    #[no_mangle]
    pub unsafe extern "C" fn Java_com_rustudio_app_RustudioActivity_nativeOnSafResult(
        env: *mut JNIEnv,
        _cls: jclass,
        _req_code: jint,
        path: jstring,
    ) {
        let p = jstring_to_rust(env, path)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        rustudio::android_bridge::notify_saf_result(p);
    }

    fn extract_asset(app: &AndroidApp, asset_name: &str, dest: &Path) {
        let Ok(c_name) = CString::new(asset_name) else {
            return;
        };
        let Some(mut asset) = app.asset_manager().open(&c_name) else {
            log::warn!("APK asset not found: {asset_name}");
            return;
        };
        let expected_len = asset.length() as u64;
        if let Ok(meta) = std::fs::metadata(dest) {
            if meta.len() == expected_len && expected_len > 0 {
                return;
            }
        }
        if let Some(parent) = dest.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut buf = Vec::with_capacity(expected_len as usize);
        match asset.read_to_end(&mut buf) {
            Ok(_) => {
                if let Err(e) = std::fs::write(dest, &buf) {
                    log::error!("Failed to write extracted asset {}: {e}", dest.display());
                } else {
                    log::info!(
                        "Extracted APK asset {asset_name} ({} bytes) -> {}",
                        buf.len(),
                        dest.display()
                    );
                }
            }
            Err(e) => log::error!("Failed to read APK asset {asset_name}: {e}"),
        }
    }

    fn read_exact_or_eof<R: Read>(r: &mut R, buf: &mut [u8]) -> io::Result<bool> {
        let mut off = 0;
        while off < buf.len() {
            let n = r.read(&mut buf[off..])?;
            if n == 0 {
                return if off == 0 {
                    Ok(false)
                } else {
                    Err(io::Error::new(io::ErrorKind::UnexpectedEof, "truncated tar stream"))
                };
            }
            off += n;
        }
        Ok(true)
    }

    fn parse_octal(field: &[u8]) -> u64 {
        let s = field
            .iter()
            .take_while(|&&b| b != 0)
            .copied()
            .collect::<Vec<u8>>();
        let s = std::str::from_utf8(&s).unwrap_or("").trim();
        u64::from_str_radix(s, 8).unwrap_or(0)
    }

    fn parse_tar_str(field: &[u8]) -> String {
        let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
        String::from_utf8_lossy(&field[..end]).into_owned()
    }

    fn parse_pax_path(data: &[u8]) -> Option<String> {
        let mut rest = data;
        while !rest.is_empty() {
            let sp = rest.iter().position(|&b| b == b' ')?;
            let len: usize = std::str::from_utf8(&rest[..sp]).ok()?.parse().ok()?;
            if len == 0 || len > rest.len() {
                break;
            }
            let record = &rest[sp + 1..len];
            if let Some(val) = record.strip_prefix(b"path=") {
                let val = val.strip_suffix(b"\n").unwrap_or(val);
                return Some(String::from_utf8_lossy(val).into_owned());
            }
            rest = &rest[len..];
        }
        None
    }

    fn safe_join(base: &Path, rel: &str) -> Option<PathBuf> {
        let mut out = base.to_path_buf();
        for comp in Path::new(rel).components() {
            match comp {
                Component::Normal(p) => out.push(p),
                Component::CurDir => {}
                Component::RootDir | Component::Prefix(_) | Component::ParentDir => return None,
            }
        }
        Some(out)
    }

    fn extract_tar_zst_stream<R: Read>(reader: R, dest_root: &Path) -> io::Result<usize> {
        let mut dec = zstd::stream::read::Decoder::new(reader)?;
        let mut hdr = [0u8; 512];
        let mut pending_long_name: Option<String> = None;
        let mut files_written = 0usize;
        let mut copy_buf = vec![0u8; 64 * 1024];

        while read_exact_or_eof(&mut dec, &mut hdr)? {
            if hdr.iter().all(|&b| b == 0) {
                break;
            }
            let size = parse_octal(&hdr[124..136]);
            let typeflag = hdr[156];
            let pad = (512 - (size % 512)) % 512;

            if typeflag == b'L' || typeflag == b'x' {
                let mut meta = vec![0u8; size as usize];
                dec.read_exact(&mut meta)?;
                if pad > 0 {
                    let mut skip = [0u8; 512];
                    dec.read_exact(&mut skip[..pad as usize])?;
                }
                if typeflag == b'L' {
                    pending_long_name = Some(parse_tar_str(&meta));
                } else if let Some(p) = parse_pax_path(&meta) {
                    pending_long_name = Some(p);
                }
                continue;
            }

            let rel_path = if let Some(long) = pending_long_name.take() {
                long
            } else {
                let name = parse_tar_str(&hdr[0..100]);
                let prefix = parse_tar_str(&hdr[345..500]);
                if prefix.is_empty() {
                    name
                } else {
                    format!("{prefix}/{name}")
                }
            };

            let target = safe_join(dest_root, &rel_path);
            match typeflag {
                b'5' => {
                    if let Some(dir) = target {
                        let _ = std::fs::create_dir_all(&dir);
                    }
                    // directories have size 0, skip any trailing bytes just in case
                    let mut rem = size;
                    while rem > 0 {
                        let n = (rem as usize).min(copy_buf.len());
                        dec.read_exact(&mut copy_buf[..n])?;
                        rem -= n as u64;
                    }
                }
                b'0' | 0 => {
                    if let Some(file_path) = target {
                        if let Some(parent) = file_path.parent() {
                            std::fs::create_dir_all(parent)?;
                        }
                        let mut f = std::fs::File::create(&file_path)?;
                        let mut rem = size;
                        while rem > 0 {
                            let n = (rem as usize).min(copy_buf.len());
                            dec.read_exact(&mut copy_buf[..n])?;
                            io::Write::write_all(&mut f, &copy_buf[..n])?;
                            rem -= n as u64;
                        }
                        files_written += 1;
                    } else {
                        let mut rem = size;
                        while rem > 0 {
                            let n = (rem as usize).min(copy_buf.len());
                            dec.read_exact(&mut copy_buf[..n])?;
                            rem -= n as u64;
                        }
                    }
                }
                _ => {
                    let mut rem = size;
                    while rem > 0 {
                        let n = (rem as usize).min(copy_buf.len());
                        dec.read_exact(&mut copy_buf[..n])?;
                        rem -= n as u64;
                    }
                }
            }

            if pad > 0 {
                let mut skip = [0u8; 512];
                dec.read_exact(&mut skip[..pad as usize])?;
            }
        }
        Ok(files_written)
    }

    fn extract_studio_bundle(app: &AndroidApp, data_rustudio_dir: &Path) {
        let Ok(c_name) = CString::new("studio-bundle.tar.zst") else {
            return;
        };
        let Some(asset) = app.asset_manager().open(&c_name) else {
            log::info!("No studio-bundle.tar.zst in APK assets; falling back to CDN download");
            return;
        };
        let bundle_len = asset.length() as u64;
        let stamp_path = data_rustudio_dir.join(".studio-bundle-extracted");
        let stamp_val = format!("len={bundle_len}");
        if std::fs::read_to_string(&stamp_path)
            .ok()
            .is_some_and(|s| s.trim() == stamp_val)
            && data_rustudio_dir
                .join("studio/.rustudio-studio-version")
                .is_file()
        {
            log::info!("Bundled Roblox Studio content already extracted ({stamp_val})");
            return;
        }

        let t0 = Instant::now();
        log::info!(
            "Extracting bundled Roblox Studio content ({:.1} MiB compressed) -> {}",
            bundle_len as f64 / (1024.0 * 1024.0),
            data_rustudio_dir.display()
        );
        let _ = std::fs::create_dir_all(data_rustudio_dir);
        match extract_tar_zst_stream(asset, data_rustudio_dir) {
            Ok(count) => {
                let _ = std::fs::write(&stamp_path, &stamp_val);
                log::info!(
                    "Extracted {count} Roblox Studio content files in {:.2}s",
                    t0.elapsed().as_secs_f64()
                );
            }
            Err(e) => {
                log::error!("Failed to extract studio-bundle.tar.zst: {e}");
            }
        }
    }

    fn init_dirs(app: &AndroidApp) -> (PathBuf, Option<PathBuf>) {
        let internal = app
            .internal_data_path()
            .unwrap_or_else(|| PathBuf::from("/data/local/tmp/rustudio"));
        let external = app.external_data_path();

        let config = internal.join("config");
        let cache = internal.join("cache");
        let state = internal.join("state");
        let tmp = cache.join("tmp");
        let data = internal.join(".local/share");
        let places = external.as_ref().unwrap_or(&internal).join("Places");
        for dir in [&internal, &config, &cache, &state, &tmp, &data, &places] {
            let _ = std::fs::create_dir_all(dir);
        }

        // Populate standard Unix/XDG variables so third-party crates (`dirs`,
        // `rustudio-account`, `std::env::temp_dir`) land inside the app sandbox.
        std::env::set_var("HOME", &internal);
        std::env::set_var("XDG_CONFIG_HOME", &config);
        std::env::set_var("XDG_CACHE_HOME", &cache);
        std::env::set_var("XDG_STATE_HOME", &state);
        std::env::set_var("XDG_DATA_HOME", &data);
        std::env::set_var("TMPDIR", &tmp);

        rustudio_core::paths::set_android_dirs(internal.clone(), external.clone());
        (internal, external)
    }

    #[no_mangle]
    pub fn android_main(app: AndroidApp) {
        if std::env::var_os("RUST_BACKTRACE").is_none() {
            std::env::set_var("RUST_BACKTRACE", "1");
        }
        android_logger::init_once(
            android_logger::Config::default()
                .with_max_level(log::LevelFilter::Info)
                .with_tag("RusTudio"),
        );
        log::info!("android_main starting");

        init_jni_bridge(&app);
        let (internal, _external) = init_dirs(&app);
        extract_asset(&app, "api-dump.json", &internal.join("resources/api-dump.json"));
        extract_studio_bundle(&app, &internal.join(".local/share/rustudio"));

        match rustudio::run_android(app) {
            Ok(()) => log::info!("RusTudio Android exited cleanly"),
            Err(e) => log::error!("RusTudio Android failed: {e}"),
        }
    }
}
