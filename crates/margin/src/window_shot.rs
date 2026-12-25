//! A picture of Margin's own window as the window server composed it, for `margin screenshot`.
//!
//! GPUI draws with Metal into a layer, and its offscreen renderer (`Window::render_to_image`) is
//! a test build feature, so a release build cannot ask GPUI for the frame. The window server
//! hands an app the image of its own windows without the Screen Recording permission, which is
//! what this reads. The call is `CGWindowListCreateImage`. macOS 15 marks it deprecated and a
//! later system may drop it, so it is looked up by name when it is needed, and a system without
//! it answers [`ShotError::Unavailable`] instead of failing to start.

/// The pixels of a window, tightly packed RGBA rows.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Why a window could not be captured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShotError {
    /// This system has no way to read the window's frame without extra permission.
    Unavailable(String),
    /// The way exists, but this window gave no picture.
    Failed(String),
}

impl std::fmt::Display for ShotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ShotError::Unavailable(text) | ShotError::Failed(text) => f.write_str(text),
        }
    }
}

/// Reads the window's drawn frame. Call it on the GPUI thread.
#[cfg(target_os = "macos")]
pub fn capture_window(window: &gpui::Window) -> Result<Frame, ShotError> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window)
        .map_err(|err| ShotError::Failed(format!("{err:?}")))?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return Err(ShotError::Unavailable(
            "The window is not an AppKit window.".into(),
        ));
    };
    mac::capture(appkit.ns_view)
}

#[cfg(not(target_os = "macos"))]
pub fn capture_window(_window: &gpui::Window) -> Result<Frame, ShotError> {
    Err(ShotError::Unavailable(
        "Reading the window's frame is only built for macOS.".into(),
    ))
}

/// Converts rows of 4-byte BGRA pixels, `stride` bytes apart, to tightly packed RGBA.
pub fn bgra_to_rgba(bytes: &[u8], width: usize, height: usize, stride: usize) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(width * height * 4);
    for row in 0..height {
        let Some(line) = bytes.get(row * stride..row * stride + width * 4) else {
            break;
        };
        for pixel in line.as_chunks::<4>().0 {
            rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
    }
    rgba
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::{CString, c_void};
    use std::ptr::NonNull;

    use super::{Frame, ShotError, bgra_to_rgba};

    type CGImageRef = *const c_void;
    type CFDataRef = *const c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGSize {
        width: f64,
        height: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }

    type CreateImage = unsafe extern "C" fn(CGRect, u32, u32, u32) -> CGImageRef; // core-names: allow the C ABI

    // core-names: allow the C ABI
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGImageGetWidth(image: CGImageRef) -> usize;
        fn CGImageGetHeight(image: CGImageRef) -> usize;
        fn CGImageGetBytesPerRow(image: CGImageRef) -> usize;
        fn CGImageGetBitsPerPixel(image: CGImageRef) -> usize;
        fn CGImageGetDataProvider(image: CGImageRef) -> *const c_void;
        fn CGDataProviderCopyData(provider: *const c_void) -> CFDataRef;
    }
    // core-names: end

    // core-names: allow the C ABI
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFDataGetBytePtr(data: CFDataRef) -> *const u8;
        fn CFDataGetLength(data: CFDataRef) -> isize;
        fn CFRelease(object: *const c_void);
    }
    // core-names: end

    /// `kCGWindowListOptionIncludingWindow`.
    const INCLUDING_WINDOW: u32 = 1 << 3;
    /// `kCGWindowImageBoundsIgnoreFraming`: the window without its shadow.
    const IGNORE_FRAMING: u32 = 1;

    /// Owns a Core Foundation object and releases it.
    struct Owned(*const c_void);

    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: the pointer came from a Create or Copy call, which hands over one reference.
            unsafe { CFRelease(self.0) };
        }
    }

    pub fn capture(view: NonNull<c_void>) -> Result<Frame, ShotError> {
        use objc2::msg_send;
        use objc2::runtime::AnyObject;
        // SAFETY: `view` is the live content view of Margin's window, and this runs on the main
        // thread.
        let number: isize = unsafe {
            let view = view.cast::<AnyObject>().as_ptr();
            let ns_window: *mut AnyObject = msg_send![view, window];
            if ns_window.is_null() {
                return Err(ShotError::Failed("The view has no window.".into()));
            }
            msg_send![ns_window, windowNumber]
        };
        let Ok(id) = u32::try_from(number) else {
            return Err(ShotError::Failed("The window is not on screen.".into()));
        };
        let name = CString::new("CGWindowListCreateImage")
            .map_err(|err| ShotError::Failed(err.to_string()))?;
        // SAFETY: a lookup of a symbol by name in the images already loaded.
        let symbol = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
        if symbol.is_null() {
            return Err(ShotError::Unavailable(
                "This macOS has no CGWindowListCreateImage, and Margin has no other way to read its window without the Screen Recording permission.".into(),
            ));
        }
        // SAFETY: the symbol is `CGWindowListCreateImage`, whose signature is `CreateImage`.
        let create: CreateImage =
            unsafe { std::mem::transmute::<*mut c_void, CreateImage>(symbol) };
        // `CGRectNull`: the window's own bounds.
        let null = CGRect {
            origin: CGPoint {
                x: f64::INFINITY,
                y: f64::INFINITY,
            },
            size: CGSize {
                width: 0.0,
                height: 0.0,
            },
        };
        // SAFETY: plain values in, a CGImage we own (or null) out.
        let image = unsafe { create(null, INCLUDING_WINDOW, id, IGNORE_FRAMING) };
        if image.is_null() {
            return Err(ShotError::Failed(
                "The window server gave no picture of the window. It may be hidden or minimized."
                    .into(),
            ));
        }
        let image = Owned(image);
        // SAFETY: `image` is a live CGImage; the data provider and its copy are read while held.
        unsafe {
            let width = CGImageGetWidth(image.0);
            let height = CGImageGetHeight(image.0);
            let stride = CGImageGetBytesPerRow(image.0);
            if CGImageGetBitsPerPixel(image.0) != 32 || width == 0 || height == 0 {
                return Err(ShotError::Failed(
                    "The window's picture is not 32 bits per pixel.".into(),
                ));
            }
            let provider = CGImageGetDataProvider(image.0);
            if provider.is_null() {
                return Err(ShotError::Failed("The picture has no pixel data.".into()));
            }
            let data = Owned(CGDataProviderCopyData(provider));
            if data.0.is_null() {
                std::mem::forget(data);
                return Err(ShotError::Failed("The picture has no pixel data.".into()));
            }
            let len = usize::try_from(CFDataGetLength(data.0)).unwrap_or(0);
            let ptr = CFDataGetBytePtr(data.0);
            if ptr.is_null() || len < stride * (height - 1) + width * 4 {
                return Err(ShotError::Failed(
                    "The picture's pixel data is short.".into(),
                ));
            }
            let bytes = std::slice::from_raw_parts(ptr, len);
            Ok(Frame {
                width: u32::try_from(width).map_err(|e| ShotError::Failed(e.to_string()))?,
                height: u32::try_from(height).map_err(|e| ShotError::Failed(e.to_string()))?,
                rgba: bgra_to_rgba(bytes, width, height, stride),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgra_rows_become_rgba_and_the_padding_goes() {
        // Two pixels per row, a stride of 12 bytes: 4 bytes of padding at the end of each row.
        let bytes = [
            1, 2, 3, 255, 4, 5, 6, 255, 9, 9, 9, 9, //
            7, 8, 9, 255, 10, 11, 12, 255, 9, 9, 9, 9,
        ];
        assert_eq!(
            bgra_to_rgba(&bytes, 2, 2, 12),
            [3, 2, 1, 255, 6, 5, 4, 255, 9, 8, 7, 255, 12, 11, 10, 255]
        );
    }
}
