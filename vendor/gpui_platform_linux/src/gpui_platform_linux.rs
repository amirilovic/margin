#![cfg(any(target_os = "linux", target_os = "freebsd"))]
mod linux;

pub use linux::zoom::{set_default_zoom, set_window_zoom, window_zoom};
pub use linux::{current_platform, linux_platform};
