#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#[cfg(not(feature = "mock"))]
mod backend;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(windows)]
    if !odb_ui::windows::claim_instance() {
        return Ok(());
    }
    let local = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set")?;
    let dir = std::path::Path::new(&local).join("own-debank");
    #[cfg(not(feature = "mock"))]
    odb_ui::run(dir, backend::start)?;
    #[cfg(feature = "mock")]
    odb_ui::run(dir, |_, on_change| odb_ui::mock::Mock::start(on_change))?;
    Ok(())
}
