//! Bostream pour Android, en Rust. L'interface est en Slint ; seule la vidéo passe par ExoPlayer (Java).

slint::include_modules!();

pub mod account;
pub mod app;
pub mod editor;
pub mod home;
pub mod hub;
pub mod img;
pub mod model;
pub mod net;
pub mod offline;
pub mod party;
pub mod platform;
pub mod player;
pub mod search;
pub mod title;
pub mod tmdb;
pub mod tv;
pub mod update;

#[cfg(target_os = "android")]
mod android {
    use jni::JNIEnv;
    use jni::objects::{JObject, JString};
    use jni::sys::jstring;

    use crate::{app, img, net, platform, player};

    #[unsafe(no_mangle)]
    fn android_main(android: slint::android::AndroidApp) {
        std::panic::set_hook(Box::new(|info| platform::log(&format!("panique : {info}"))));
        platform::init(&android);
        // Une seule interface par processus : si Android recrée l'activité, on repart proprement.
        if let Err(e) = slint::android::init(android) {
            platform::log(&format!("écran indisponible : {e}"));
            std::process::exit(0);
        }
        let config = platform::config();
        net::init(config.files.clone().into(), &config.home);
        img::init(config.cache.clone().into());
        if let Err(e) = app::run(config) {
            platform::log(&format!("interface arrêtée : {e}"));
        }
    }

    #[unsafe(no_mangle)]
    extern "system" fn Java_app_bostream_MainActivity_nativeBack(_env: JNIEnv, _this: JObject) {
        app::post(|app| app.back());
    }

    #[unsafe(no_mangle)]
    extern "system" fn Java_app_bostream_MainActivity_nativeResume(_env: JNIEnv, _this: JObject) {
        app::post(|app| app.resumed());
    }

    #[unsafe(no_mangle)]
    extern "system" fn Java_app_bostream_PlayerActivity_nativePlayer(mut env: JNIEnv, _this: JObject, event: JString) -> jstring {
        let input: String = env.get_string(&event).map(Into::into).unwrap_or_default();
        let output = player::event(&input);
        env.new_string(output).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
    }
}
