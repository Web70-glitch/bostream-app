//! Les quelques gestes qui passent par Android. Sur PC (essais), ils ne font rien.

use serde::Deserialize;

#[derive(Default, Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    pub home: String,
    pub files: String,
    pub cache: String,
    pub code: u64,
    pub name: String,
    /// Essais seulement : ouvrir directement un écran.
    pub demo: String,
}

#[cfg(target_os = "android")]
mod imp {
    use std::sync::{Mutex, OnceLock};

    use jni::objects::{GlobalRef, JObject, JString, JValue};
    use jni::{JNIEnv, JavaVM};

    use super::Config;

    static VM: OnceLock<JavaVM> = OnceLock::new();
    static ACTIVITY: Mutex<Option<GlobalRef>> = Mutex::new(None);
    static CACHE: OnceLock<String> = OnceLock::new();

    pub fn init(app: &slint::android::AndroidApp) {
        // SAFETY : ces pointeurs viennent d'Android et vivent aussi longtemps que l'activité.
        let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }.expect("machine Java");
        if let Ok(env) = vm.attach_current_thread_permanently() {
            let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
            *ACTIVITY.lock().unwrap() = env.new_global_ref(activity).ok();
        }
        let _ = VM.set(vm);
    }

    fn with<T>(f: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<T>) -> Option<T> {
        let vm = VM.get()?;
        let mut env = vm.attach_current_thread_permanently().ok()?;
        let activity = ACTIVITY.lock().unwrap().clone()?;
        match env.with_local_frame(32, |env| f(env, activity.as_obj())) {
            Ok(v) => Some(v),
            Err(_) => {
                let _ = env.exception_describe();
                let _ = env.exception_clear();
                None
            }
        }
    }

    fn call_text(method: &str, text: &str) {
        with(|env, activity| {
            let text = env.new_string(text)?;
            env.call_method(activity, method, "(Ljava/lang/String;)V", &[JValue::Object(&text)])?;
            Ok(())
        });
    }

    fn call(method: &str) {
        with(|env, activity| {
            env.call_method(activity, method, "()V", &[])?;
            Ok(())
        });
    }

    pub fn config() -> Config {
        let config: Config = with(|env, activity| {
            let out = env.call_method(activity, "config", "()Ljava/lang/String;", &[])?.l()?;
            let out = JString::from(out);
            let text: String = env.get_string(&out)?.into();
            Ok(text)
        })
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
        let _ = CACHE.set(config.cache.clone());
        config
    }

    unsafe extern "C" {
        fn __android_log_write(priority: i32, tag: *const std::ffi::c_char, text: *const std::ffi::c_char) -> i32;
    }

    /// Une ligne dans le journal d'Android (étiquette « bostream »).
    pub fn log(text: &str) {
        let (Ok(tag), Ok(text)) = (std::ffi::CString::new("bostream"), std::ffi::CString::new(text)) else { return };
        unsafe { __android_log_write(5, tag.as_ptr(), text.as_ptr()) };
    }

    pub fn cache_dir() -> String {
        CACHE.get().cloned().unwrap_or_default()
    }
    pub fn haptic() {
        call("haptic");
    }
    /// Garde l'application en vie pendant un téléchargement (notification) ; texte vide : plus rien en cours.
    pub fn keeping(text: &str, percent: i32) {
        call_text("keeping", &if text.is_empty() { String::new() } else { format!("{percent}\n{text}") });
    }
    pub fn ask_notify() {
        call("askNotify");
    }
    pub fn free_space() -> u64 {
        with(|env, activity| env.call_method(activity, "freeSpace", "()J", &[])?.j()).unwrap_or(0).max(0) as u64
    }
    pub fn open_player() {
        call("openPlayer");
    }
    pub fn to_back() {
        call("toBack");
    }
    pub fn share(text: &str) {
        call_text("share", text);
    }
    pub fn open_url(url: &str) {
        call_text("openUrl", url);
    }
    pub fn install(path: &str) {
        call_text("install", path);
    }
}

#[cfg(not(target_os = "android"))]
mod imp {
    pub fn cache_dir() -> String {
        std::env::temp_dir().to_string_lossy().into_owned()
    }
    pub fn log(text: &str) {
        eprintln!("{text}");
    }
    pub fn haptic() {}
    pub fn keeping(_: &str, _: i32) {}
    pub fn ask_notify() {}
    pub fn free_space() -> u64 {
        64_000_000_000
    }
    pub fn open_player() {}
    pub fn to_back() {}
    pub fn share(_: &str) {}
    pub fn open_url(_: &str) {}
    pub fn install(_: &str) {}
}

pub use imp::*;
