//! The host of the trial: a GPUI window with a label and, below it, the frames a child process
//! draws. Frames reach the window as a dma-buf or a memfd, see ../../README.md.
//!
//!   surface-host [--mode auto|dmabuf|memfd] [--size WxH] [--bench N] [--resize-test N]
//!                [--child PATH]
//!
//! Environment: `SURFACE_SIM_NO_DMABUF=1` makes the host and the renderer act as if the adapter
//! lacked the dma-buf extension. `SURFACE_SIM_CHILD_IMPORT_FAIL=1` makes the child's import fail.
//! `WGPU_BACKEND=gl` runs the renderer on OpenGL.

#[cfg(target_os = "linux")]
mod alloc;
#[cfg(target_os = "linux")]
mod app;

fn main() {
    #[cfg(target_os = "linux")]
    app::main();
    #[cfg(not(target_os = "linux"))]
    {
        eprintln!("surface-host runs on Linux only");
        std::process::exit(2);
    }
}
