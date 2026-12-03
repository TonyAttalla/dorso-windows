//! Dorso for Windows: blurs your screen when you slouch.
//!
//! The posture logic, settings and pixel code are platform-independent (and
//! unit-tested on any OS); everything that touches Windows lives in `win`.

pub mod art;
pub mod config;
pub mod engine;
pub mod pixels;

#[cfg(windows)]
pub mod win;
