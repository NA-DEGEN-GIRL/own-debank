use jni::{JavaVM, jni_sig, jni_str, objects::{JObject, JValue}, refs::Global};
pub use slint::android::AndroidApp;
use slint::android::android_activity::{MainEvent, PollEvent};
use std::{cell::RefCell, path::PathBuf};

thread_local! {
    static APP: RefCell<Option<AndroidApp>> = const { RefCell::new(None) };
}

/// Sets up Slint for this activity and returns the data directory.
pub fn init(app: AndroidApp) -> Result<PathBuf, slint::PlatformError> {
    let dir = app.internal_data_path().ok_or_else(|| slint::PlatformError::Other("no data directory".into()))?;
    APP.set(Some(app.clone()));
    slint::android::init_with_event_listener(app, |event| match event {
        PollEvent::Main(MainEvent::Resume { .. }) => crate::set_active(true),
        PollEvent::Main(MainEvent::Pause) => crate::set_active(false),
        PollEvent::Main(MainEvent::InitWindow { .. }) => crate::surface_created(),
        _ => {}
    })
    .map_err(|e| slint::PlatformError::Other(e.to_string()))?;
    Ok(dir)
}

/// Shows an https page in the browser. Without a browser nothing happens.
pub fn open_url(url: &str) {
    let Some(app) = APP.with_borrow(Clone::clone) else { return };
    // Safety: android-activity documents this pointer as the process's JavaVM.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let _ = vm.attach_current_thread(|env| -> Result<(), jni::errors::Error> {
        let raw = app.activity_as_ptr().cast();
        // Safety: android-activity keeps this global reference to the activity alive as long as `app`.
        let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
        let result = (|| {
            let text = env.new_string(url)?;
            let uri = env
                .call_static_method(
                    jni_str!("android/net/Uri"),
                    jni_str!("parse"),
                    jni_sig!("(Ljava/lang/String;)Landroid/net/Uri;"),
                    &[JValue::Object(&text)],
                )?
                .l()?;
            let action = env.new_string("android.intent.action.VIEW")?;
            let intent = env.new_object(
                jni_str!("android/content/Intent"),
                jni_sig!("(Ljava/lang/String;Landroid/net/Uri;)V"),
                &[JValue::Object(&action), JValue::Object(&uri)],
            )?;
            env.call_method(
                activity.as_ref(),
                jni_str!("startActivity"),
                jni_sig!("(Landroid/content/Intent;)V"),
                &[JValue::Object(&intent)],
            )?;
            Ok(())
        })();
        // A pending exception (no browser installed) would crash the next JNI call.
        env.exception_clear();
        result
    });
}
