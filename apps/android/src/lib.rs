#![cfg(target_os = "android")]
#[cfg(not(feature = "mock"))]
#[path = "../../desktop/src/backend.rs"]
mod backend;

/// Runs once per activity, not once per process: Back ends the activity and the next start calls this again.
#[unsafe(no_mangle)]
fn android_main(app: odb_ui::android::AndroidApp) {
    let result = odb_ui::android::init(app).and_then(|dir| {
        #[cfg(not(feature = "mock"))]
        return odb_ui::run(dir, backend::start);
        #[cfg(feature = "mock")]
        return odb_ui::run(dir, |_, on_change| odb_ui::mock::Mock::start(on_change));
    });
    if let Err(e) = result {
        // Shows up in logcat.
        eprintln!("{e}");
    }
}
