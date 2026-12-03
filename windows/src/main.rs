#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    dorso::win::app::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Dorso for Windows only runs on Windows. Run `cargo test` to exercise the posture engine.");
    std::process::exit(1);
}
