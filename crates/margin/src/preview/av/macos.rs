//! A thin, safe wrapper around `AVPlayer` for the video and audio previews. Video frames come
//! out of an `AVPlayerItemVideoOutput` as BGRA `CVPixelBuffer`s backed by IOSurfaces, which
//! GPUI's `surface()` element draws. Nothing here runs a timer: the view asks for the time and
//! the next frame only while it draws.

use std::path::Path;

use anyhow::{Context as _, Result, bail};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, MainThreadMarker};
use objc2_av_foundation::{
    AVPlayer, AVPlayerItem, AVPlayerItemStatus, AVPlayerItemVideoOutput, AVPlayerTimeControlStatus,
    AVURLAsset,
};
use objc2_core_foundation::CFRetained;
use objc2_core_media::{CMTime, kCMTimeZero};
use objc2_core_video::CVPixelBuffer;
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};

/// `kCVPixelFormatType_32BGRA`, the four characters `BGRA`.
const PIXEL_FORMAT_BGRA: u32 = u32::from_be_bytes(*b"BGRA");
/// Seek precision, in units per second.
const TIMESCALE: i32 = 600;

use super::Status;

/// A video frame GPUI paints: a BGRA `CVPixelBuffer` backed by an IOSurface.
pub type Frame = CFRetained<CVPixelBuffer>;

/// The element that paints `frame` fitted into its parent with the aspect ratio kept.
pub fn frame_element(frame: Frame) -> gpui::AnyElement {
    use gpui::{IntoElement as _, ObjectFit, Styled as _, surface};
    surface(frame)
        .object_fit(ObjectFit::Contain)
        .size_full()
        .into_any_element()
}

/// The frame's pixels as RGBA rows with their size, for captures.
pub fn frame_rgba(frame: &Frame) -> Option<(u32, u32, Vec<u8>)> {
    let surface = objc2_core_video::CVPixelBufferGetIOSurface(Some(frame))?;
    margin_editor_protocol::surface::read_rgba(&surface).ok()
}

pub struct Player {
    player: Retained<AVPlayer>,
    item: Retained<AVPlayerItem>,
    output: Option<Retained<AVPlayerItemVideoOutput>>,
}

impl Player {
    /// Opens `path`, paused at the start. `video` adds the frame output. Fails off the main
    /// thread, which AVFoundation's player types require here.
    pub fn open(path: &Path, video: bool) -> Result<Self> {
        let mtm = MainThreadMarker::new().context("the player needs the main thread")?;
        let path = path.to_str().context("the path is not UTF-8")?;
        let url = NSURL::fileURLWithPath(&NSString::from_str(path));
        // SAFETY: Plain AVFoundation calls on the main thread with valid objects; `None` options
        // are allowed.
        unsafe {
            let asset = AVURLAsset::URLAssetWithURL_options(&url, None);
            let item = AVPlayerItem::playerItemWithAsset(&asset, mtm);
            let output = if video {
                let format = NSString::from_str("PixelFormatType");
                let iosurface = NSString::from_str("IOSurfaceProperties");
                let bgra = NSNumber::new_u32(PIXEL_FORMAT_BGRA);
                let empty = NSDictionary::<NSString, AnyObject>::new();
                let attributes = NSDictionary::<NSString, AnyObject>::from_slices(
                    &[&*format, &*iosurface],
                    &[bgra.as_ref(), empty.as_ref()],
                );
                let output = AVPlayerItemVideoOutput::initWithPixelBufferAttributes(
                    AVPlayerItemVideoOutput::alloc(),
                    Some(&attributes),
                );
                item.addOutput(&output);
                Some(output)
            } else {
                None
            };
            let player = AVPlayer::playerWithPlayerItem(Some(&item), mtm);
            Ok(Self {
                player,
                item,
                output,
            })
        }
    }

    pub fn status(&self) -> Status {
        // SAFETY: Reading properties of a valid item.
        unsafe {
            match self.item.status() {
                AVPlayerItemStatus::ReadyToPlay => Status::Ready,
                AVPlayerItemStatus::Failed => Status::Failed(
                    self.item
                        .error()
                        .map(|e| e.localizedDescription().to_string())
                        .unwrap_or_else(|| "macOS can't play this file".into()),
                ),
                _ => Status::Loading,
            }
        }
    }

    /// The length in seconds, once known.
    pub fn duration(&self) -> Option<f64> {
        // SAFETY: Reading a property of a valid item; CMTimeGetSeconds takes any time.
        let seconds = unsafe { self.item.duration().seconds() };
        (seconds.is_finite() && seconds >= 0.).then_some(seconds)
    }

    /// The play position in seconds.
    pub fn position(&self) -> f64 {
        // SAFETY: As above.
        let seconds = unsafe { self.item.currentTime().seconds() };
        if seconds.is_finite() { seconds } else { 0. }
    }

    /// Whether the player is playing or waiting to play.
    pub fn is_playing(&self) -> bool {
        // SAFETY: Reading a property of a valid player.
        unsafe { self.player.timeControlStatus() != AVPlayerTimeControlStatus::Paused }
    }

    /// Whether frames are moving now: playing, not waiting for data.
    pub fn is_rolling(&self) -> bool {
        // SAFETY: Reading a property of a valid player.
        unsafe { self.player.timeControlStatus() == AVPlayerTimeControlStatus::Playing }
    }

    pub fn play(&self) {
        // At the end, play starts over.
        if let Some(duration) = self.duration()
            && self.position() >= duration - 0.05
        {
            self.seek(0.);
        }
        // SAFETY: A valid player on the main thread.
        unsafe { self.player.play() }
    }

    pub fn pause(&self) {
        // SAFETY: As above.
        unsafe { self.player.pause() }
    }

    /// Seeks exactly to `seconds`, so a dragged scrubber lands where it was let go.
    pub fn seek(&self, seconds: f64) {
        // SAFETY: Valid times and a valid player.
        unsafe {
            let time = CMTime::with_seconds(seconds.max(0.), TIMESCALE);
            self.player
                .seekToTime_toleranceBefore_toleranceAfter(time, kCMTimeZero, kCMTimeZero);
        }
    }

    pub fn is_muted(&self) -> bool {
        // SAFETY: Reading a property of a valid player.
        unsafe { self.player.isMuted() }
    }

    pub fn set_muted(&self, muted: bool) {
        // SAFETY: As above.
        unsafe { self.player.setMuted(muted) }
    }

    /// The video's display size in pixels, once known; `None` for audio.
    pub fn video_size(&self) -> Option<(f32, f32)> {
        self.output.as_ref()?;
        // SAFETY: Reading a property of a valid item.
        let size = unsafe { self.item.presentationSize() };
        (size.width > 0. && size.height > 0.).then_some((size.width as f32, size.height as f32))
    }

    /// The frame for the current play position, when the output has a new one.
    pub fn new_frame(&self) -> Option<Frame> {
        let output = self.output.as_ref()?;
        // SAFETY: Valid output and item; a null display-time pointer is allowed.
        unsafe {
            let time = self.item.currentTime();
            if !output.hasNewPixelBufferForItemTime(time) {
                return None;
            }
            let buffer =
                output.copyPixelBufferForItemTime_itemTimeForDisplay(time, std::ptr::null_mut())?;
            // The binding hands back an Objective-C reference; GPUI takes a Core Foundation one.
            // Both own the same +1 retain, and CVBuffer is toll-free with its object.
            let raw = std::ptr::NonNull::new(Retained::into_raw(buffer))?;
            Some(CFRetained::from_raw(raw))
        }
    }

    /// Stops playback and lets go of the file.
    pub fn stop(&self) {
        // SAFETY: A valid player on the main thread; `None` removes the item.
        unsafe {
            self.player.pause();
            self.player.replaceCurrentItemWithPlayerItem(None);
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Decodes an image through macOS ImageIO, turned upright by its orientation tag, and encodes
/// it as an uncompressed TIFF GPUI can draw. For HEIC, which GPUI can't read, and JPEG, whose
/// orientation GPUI ignores, so a portrait photo would show on its side.
pub fn image_upright_tiff(path: &Path) -> Result<Vec<u8>> {
    use objc2_core_foundation::CFURL;
    use objc2_image_io::CGImageSource;

    let url = CFURL::from_file_path(path).context("bad path")?;
    // SAFETY: ImageIO call with a valid URL and no options.
    let source =
        unsafe { CGImageSource::with_url(&url, None) }.context("ImageIO can't read the file")?;
    upright_tiff_of(&source)
}

/// The same conversion for bytes in memory: an editor's unsaved picture, not the file on disk.
pub fn image_upright_tiff_from_bytes(bytes: &[u8]) -> Result<Vec<u8>> {
    use objc2_core_foundation::CFData;
    use objc2_image_io::CGImageSource;

    let data = CFData::from_bytes(bytes);
    // SAFETY: ImageIO call with a valid CFData and no options; the source retains the data.
    let source = unsafe { CGImageSource::with_data(&data, None) }
        .context("ImageIO can't read the picture")?;
    upright_tiff_of(&source)
}

fn upright_tiff_of(source: &objc2_image_io::CGImageSource) -> Result<Vec<u8>> {
    use objc2_core_foundation::{CFBoolean, CFDictionary, CFMutableData, CFString};
    use objc2_image_io::{
        CGImageDestination, kCGImageSourceCreateThumbnailFromImageAlways,
        kCGImageSourceCreateThumbnailWithTransform,
    };

    // SAFETY: ImageIO calls with valid CF objects; the options dictionary maps CFString keys to
    // CFBoolean values as ImageIO expects, and `data` outlives the destination and the copy.
    unsafe {
        let yes = objc2_core_foundation::kCFBooleanTrue.context("no kCFBooleanTrue")?;
        // Without a maximum size the "thumbnail" is the whole image.
        let options = CFDictionary::<CFString, CFBoolean>::from_slices(
            &[
                kCGImageSourceCreateThumbnailWithTransform,
                kCGImageSourceCreateThumbnailFromImageAlways,
            ],
            &[yes, yes],
        );
        let image = source
            .thumbnail_at_index(source.primary_image_index(), Some(options.as_opaque()))
            .context("ImageIO can't decode the image")?;
        let data = CFMutableData::new(None, 0).context("out of memory")?;
        // core-names: allow the media view's image formats
        let tiff = CFString::from_static_str("public.tiff");
        // core-names: end
        let destination = CGImageDestination::with_data(&data, &tiff, 1, None)
            .context("ImageIO can't write TIFF")?;
        destination.add_image(&image, None);
        if !destination.finalize() {
            bail!("ImageIO could not convert the image");
        }
        let len = data.length();
        let ptr = data.byte_ptr();
        if ptr.is_null() || len <= 0 {
            bail!("ImageIO wrote no data");
        }
        Ok(std::slice::from_raw_parts(ptr, len as usize).to_vec())
    }
}
