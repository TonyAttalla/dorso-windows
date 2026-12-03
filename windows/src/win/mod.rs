//! Windows-specific layers: camera, overlay, tray, calibration screens and
//! system integration. Everything here runs on Windows 10 2004+ / Windows 11.

pub mod app;
mod calibration;
mod camera;
mod overlay;
mod system;
mod tray;
mod window;

use windows::core::{HSTRING, PCWSTR};

/// Null-terminated UTF-16 for Win32 calls. Keep the returned Vec alive while
/// the pointer is in use.
pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(crate) fn pcwstr(v: &[u16]) -> PCWSTR {
    PCWSTR(v.as_ptr())
}

/// Copies `s` into a fixed-size UTF-16 buffer, truncating and null-terminating.
pub(crate) fn copy_to_buf(buf: &mut [u16], s: &str) {
    let mut n = 0;
    for (i, c) in s.encode_utf16().take(buf.len().saturating_sub(1)).enumerate() {
        buf[i] = c;
        n = i + 1;
    }
    buf[n] = 0;
}

#[allow(dead_code)]
pub(crate) fn hs(s: &str) -> HSTRING {
    HSTRING::from(s)
}

/// Appends a line to `%APPDATA%\Dorso\dorso.log` (kept small) for troubleshooting.
pub(crate) fn log(msg: &str) {
    use std::io::Write;
    let path = crate::config::Config::default_path().with_file_name("dorso.log");
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > 512 * 1024 {
            let _ = std::fs::rename(&path, path.with_extension("log.old"));
        }
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(f, "[{secs}] {msg}");
    }
}
