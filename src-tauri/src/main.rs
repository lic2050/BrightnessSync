#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if std::env::args().any(|a| a.eq_ignore_ascii_case("--probe")) {
        let code = brightness_sync_lib::run_probe();
        std::process::exit(code);
    }

    brightness_sync_lib::run();
}
