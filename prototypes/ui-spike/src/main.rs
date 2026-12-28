#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let dir = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("own-debank-ui-spike");
    ui_spike_core::run(dir).unwrap();
}
