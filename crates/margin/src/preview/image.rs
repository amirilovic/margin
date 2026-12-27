//! The image preview: the picture fitted to the editor area and never scaled up past 100%, or
//! zoomed by pinch, ⌘-scroll or the `=`, `-`, `0` and `1` keys, and panned by scrolling or
//! dragging. A click toggles between fit and 100% at the clicked point.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result};
use gpui::{
    App, AppContext as _, Bounds, Context, CursorStyle, Hsla, ImageFormat, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement,
    PinchEvent, Pixels, Point, RenderImage, ScrollEvent, Styled, Task, canvas, div, img, point, px,
    size,
};

use super::MediaView;
use crate::theme::Tokens;

/// Space around a fitted image, in points.
pub const PAD: f32 = 24.;
/// The largest zoom, 800%.
pub const MAX_SCALE: f32 = 8.;
/// The smallest zoom, unless the fitted size is smaller.
pub const MIN_SCALE: f32 = 0.1;
/// A press that moves less than this, in points, is a click rather than a drag.
const CLICK_SLOP: f32 = 3.;
/// Checkerboard square size, in points.
const CHECKER: f32 = 8.;

/// The zoom and pan of an image in its stage, in points. One image pixel is one point at 100%.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zoom {
    /// The image's size in pixels.
    pub natural: (f32, f32),
    /// The stage's size.
    pub stage: (f32, f32),
    /// `None` fits the image; otherwise the scale the person chose.
    pub scale: Option<f32>,
    /// The image's top left in the stage, used on an axis where the image is larger than the
    /// stage. Kept within bounds by [`Zoom::clamp`].
    pub origin: (f32, f32),
}

impl Zoom {
    pub fn new(natural: (f32, f32)) -> Self {
        Self {
            natural,
            stage: (0., 0.),
            scale: None,
            origin: (0., 0.),
        }
    }

    /// The scale that fits the image in the stage with [`PAD`] around it, at most 1.
    pub fn fit_scale(&self) -> f32 {
        let (w, h) = self.natural;
        let (sw, sh) = self.stage;
        if w <= 0. || h <= 0. || sw <= 0. || sh <= 0. {
            return 1.;
        }
        let room_w = (sw - 2. * PAD).max(1.);
        let room_h = (sh - 2. * PAD).max(1.);
        (room_w / w).min(room_h / h).min(1.)
    }

    pub fn scale(&self) -> f32 {
        self.scale.unwrap_or_else(|| self.fit_scale())
    }

    pub fn is_fit(&self) -> bool {
        self.scale.is_none()
    }

    fn min_scale(&self) -> f32 {
        self.fit_scale().min(MIN_SCALE)
    }

    /// The image's rectangle in the stage: x, y, width and height. An axis where the image is
    /// smaller than the stage centres it.
    pub fn layout(&self) -> (f32, f32, f32, f32) {
        let s = self.scale();
        let (w, h) = (self.natural.0 * s, self.natural.1 * s);
        let place = |len: f32, room: f32, origin: f32| {
            if len <= room {
                (room - len) / 2.
            } else {
                origin.clamp(room - len, 0.)
            }
        };
        (
            place(w, self.stage.0, self.origin.0),
            place(h, self.stage.1, self.origin.1),
            w,
            h,
        )
    }

    /// Whether the image is larger than the stage on either axis, so it can be panned.
    pub fn can_pan(&self) -> bool {
        let (_, _, w, h) = self.layout();
        w > self.stage.0 + 0.5 || h > self.stage.1 + 0.5
    }

    pub fn clamp(&mut self) {
        let (x, y, _, _) = self.layout();
        self.origin = (x, y);
    }

    pub fn set_stage(&mut self, stage: (f32, f32)) {
        self.stage = stage;
        self.clamp();
    }

    /// Zooms to `scale` keeping the image point under `anchor` (stage coordinates) in place.
    pub fn zoom_to(&mut self, scale: f32, anchor: (f32, f32)) {
        let (x, y, _, _) = self.layout();
        let old = self.scale();
        let new = scale.clamp(self.min_scale(), MAX_SCALE);
        let image_x = (anchor.0 - x) / old;
        let image_y = (anchor.1 - y) / old;
        self.scale = Some(new);
        self.origin = (anchor.0 - image_x * new, anchor.1 - image_y * new);
        self.clamp();
    }

    /// Multiplies the scale by `factor` around `anchor`.
    pub fn zoom_by(&mut self, factor: f32, anchor: (f32, f32)) {
        if factor.is_finite() && factor > 0. {
            self.zoom_to(self.scale() * factor, anchor);
        }
    }

    pub fn fit(&mut self) {
        self.scale = None;
        self.clamp();
    }

    /// Moves the image by `delta`, within bounds.
    pub fn pan(&mut self, delta: (f32, f32)) {
        let (x, y, _, _) = self.layout();
        self.origin = (x + delta.0, y + delta.1);
        self.clamp();
    }

    /// A click: from fit to 100% at the clicked point, or back to fit.
    pub fn toggle_at(&mut self, anchor: (f32, f32)) {
        if self.is_fit() {
            self.zoom_to(1., anchor);
        } else {
            self.fit();
        }
    }

    pub fn center(&self) -> (f32, f32) {
        (self.stage.0 / 2., self.stage.1 / 2.)
    }
}

/// Where the image's bytes are and what GPUI should decode them as.
fn source_format(path: &Path) -> Option<(ImageFormat, bool)> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        // core-names: allow the media view's image formats
        "png" => (ImageFormat::Png, false),
        // core-names: end
        // JPEG goes through ImageIO so its orientation tag is applied.
        // core-names: allow the media view's image formats
        "jpg" | "jpeg" => (ImageFormat::Tiff, true),
        "gif" => (ImageFormat::Gif, false),
        "webp" => (ImageFormat::Webp, false),
        "bmp" => (ImageFormat::Bmp, false),
        "tif" | "tiff" => (ImageFormat::Tiff, false),
        "ico" => (ImageFormat::Ico, false),
        "svg" => (ImageFormat::Svg, false),
        // core-names: end
        // GPUI can't read HEIC; ImageIO decodes it once.
        // core-names: allow the media view's image formats
        "heic" | "heif" => (ImageFormat::Tiff, true),
        // core-names: end
        _ => return None,
    })
}

/// Reads and decodes the image, off the main thread.
fn decode(
    path: &Path,
    held: Option<Arc<Vec<u8>>>,
    svg: gpui::SvgRenderer,
) -> Result<Arc<RenderImage>> {
    let (format, convert) = source_format(path).context("not an image type Margin shows")?;
    let (format, bytes) = match held {
        // Bytes the tab holds are the file's type as it is, with no orientation to apply.
        Some(held) if !convert => (format, held.as_ref().clone()),
        // Unsaved bytes of a type that needs the system's conversion go through it from memory,
        // so an editor's change shows and the picture is upright.
        Some(held) => held_converted(format, &held)?,
        None if convert => (format, super::av::image_upright_tiff(path)?),
        None => (
            format,
            std::fs::read(path).with_context(|| format!("reading {}", path.display()))?,
        ),
    };
    gpui::Image::from_bytes(format, bytes)
        .to_image_data(svg)
        .context("the image can't be decoded")
}

/// Held bytes of a type that needs conversion, as the format and bytes GPUI draws. On Linux
/// there is no conversion, and the held JPEG goes to GPUI's own decoder; HEIC stays an error.
#[cfg(not(target_os = "linux"))]
fn held_converted(format: ImageFormat, held: &[u8]) -> Result<(ImageFormat, Vec<u8>)> {
    Ok((format, super::av::image_upright_tiff_from_bytes(held)?))
}

#[cfg(target_os = "linux")]
fn held_converted(format: ImageFormat, held: &[u8]) -> Result<(ImageFormat, Vec<u8>)> {
    // core-names: allow the media view's image formats
    if held.starts_with(&[0xff, 0xd8, 0xff]) {
        return Ok((ImageFormat::Jpeg, held.to_vec()));
    }
    // core-names: end
    let _ = format;
    Ok((format, super::av::image_upright_tiff_from_bytes(held)?))
}

/// The image's own size in pixels. GPUI rasterises an SVG at twice its size, so it stays sharp
/// on a Retina screen.
fn image_size(path: &Path, image: &RenderImage) -> (u32, u32) {
    let size = image.size(0);
    let is_svg = path
        .extension()
        // core-names: allow the media view's image formats
        .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    // core-names: end
    let density = if is_svg {
        gpui::SMOOTH_SVG_SCALE_FACTOR
    } else {
        1.
    };
    (
        (size.width.0 as f32 / density).round() as u32,
        (size.height.0 as f32 / density).round() as u32,
    )
}

/// Whether any pixel of the first frame is not opaque. BGRA, so alpha is every fourth byte.
fn has_alpha(bgra: &[u8]) -> bool {
    bgra.as_chunks::<4>().0.iter().any(|px| px[3] != 255)
}

/// A press in the stage, to tell a click from a drag.
#[derive(Clone, Copy)]
pub(super) struct Press {
    start: Point<Pixels>,
    last: Point<Pixels>,
    dragged: bool,
}

pub struct ImagePreview {
    pub(super) path: PathBuf,
    pub(super) image: Option<Arc<RenderImage>>,
    pub(super) error: Option<String>,
    transparent: bool,
    pub(super) zoom: Zoom,
    /// The stage's bounds in the window, from the last frame.
    stage: Bounds<Pixels>,
    pub(super) press: Option<Press>,
    /// Bytes to show instead of the file's: an editor's unsaved document. A reload from disk
    /// drops them.
    pub(super) held: Option<Arc<Vec<u8>>>,
    _load: Option<Task<()>>,
}

impl ImagePreview {
    pub fn new(path: PathBuf, cx: &mut Context<MediaView>) -> Self {
        let mut this = Self {
            path,
            image: None,
            error: None,
            transparent: false,
            zoom: Zoom::new((0., 0.)),
            stage: Bounds::default(),
            press: None,
            held: None,
            _load: None,
        };
        this.load(cx);
        this
    }

    /// Reads the file again, keeping the zoom when the size did not change.
    pub fn load(&mut self, cx: &mut Context<MediaView>) {
        let path = self.path.clone();
        let held = self.held.clone();
        let svg = cx.svg_renderer();
        let decoded = cx.background_spawn(async move { decode(&path, held, svg) });
        self._load = Some(cx.spawn(async move |this, cx| {
            let result = decoded.await;
            this.update(cx, |this, cx| {
                if let Some(image) = this.image_mut() {
                    image.loaded(result, cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn loaded(&mut self, result: Result<Arc<RenderImage>>, cx: &mut App) {
        match result {
            Ok(image) => {
                let (w, h) = image_size(&self.path, &image);
                let natural = (w as f32, h as f32);
                if natural != self.zoom.natural {
                    let stage = self.zoom.stage;
                    self.zoom = Zoom::new(natural);
                    self.zoom.set_stage(stage);
                }
                self.transparent = image.as_bytes(0).is_some_and(has_alpha);
                if let Some(old) = self.image.replace(image) {
                    cx.drop_image(old, None);
                }
                self.error = None;
            }
            Err(err) => {
                log::warn!("cannot show {}: {err:#}", self.path.display());
                self.error = Some(format!("{err:#}"));
            }
        }
    }

    pub fn pixel_size(&self) -> Option<(u32, u32)> {
        Some(image_size(&self.path, self.image.as_ref()?))
    }

    fn anchor(&self, position: Point<Pixels>) -> (f32, f32) {
        (
            (position.x - self.stage.origin.x).as_f32(),
            (position.y - self.stage.origin.y).as_f32(),
        )
    }

    pub fn zoom_in(&mut self) {
        self.zoom.zoom_by(1.25, self.zoom.center());
    }

    pub fn zoom_out(&mut self) {
        self.zoom.zoom_by(0.8, self.zoom.center());
    }

    pub fn actual_size(&mut self) {
        self.zoom.zoom_to(1., self.zoom.center());
    }

    fn scroll(&mut self, event: &ScrollEvent) {
        let delta = event.delta.pixel_delta(px(20.));
        if event.modifiers.platform || event.modifiers.control {
            // Scrolling up zooms in; 100 points of scroll is about a factor of 2.7.
            let factor = (delta.y.as_f32() / 100.).exp();
            self.zoom.zoom_by(factor, self.anchor(event.position));
        } else {
            self.zoom.pan((delta.x.as_f32(), delta.y.as_f32()));
        }
    }

    fn pinch(&mut self, event: &PinchEvent) {
        self.zoom
            .zoom_by(1. + event.delta, self.anchor(event.position));
    }

    fn mouse_down(&mut self, event: &MouseDownEvent) {
        self.press = Some(Press {
            start: event.position,
            last: event.position,
            dragged: false,
        });
    }

    pub(super) fn mouse_move(&mut self, event: &MouseMoveEvent) -> bool {
        let Some(press) = self.press.as_mut() else {
            return false;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.press = None;
            return false;
        }
        let moved = event.position - press.start;
        if !press.dragged && (moved.x.abs().as_f32().max(moved.y.abs().as_f32())) >= CLICK_SLOP {
            press.dragged = true;
        }
        let step = event.position - press.last;
        press.last = event.position;
        if press.dragged {
            self.zoom.pan((step.x.as_f32(), step.y.as_f32()));
        }
        press.dragged
    }

    pub(super) fn mouse_up(&mut self, event: &MouseUpEvent) {
        if let Some(press) = self.press.take()
            && !press.dragged
        {
            self.zoom.toggle_at(self.anchor(event.position));
        }
    }

    /// The stage: the image at its zoom on `bg-editor`, with a checkerboard under transparent
    /// pixels.
    pub fn render_stage(
        &self,
        t: &Tokens,
        cx: &mut Context<MediaView>,
    ) -> impl IntoElement + use<> {
        let entity = cx.entity();
        let (x, y, w, h) = self.zoom.layout();
        let dragging = self.press.is_some_and(|p| p.dragged);
        let cursor = if dragging {
            CursorStyle::ClosedHand
        } else if self.zoom.can_pan() {
            CursorStyle::OpenHand
        } else {
            CursorStyle::PointingHand
        };
        let picture = self.image.clone().map(|image| {
            let checker = self
                .transparent
                .then(|| checkerboard(t.bg_editor, t.fill_strong));
            div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(w))
                .h(px(h))
                .children(checker)
                .child(img(image).absolute().top_0().left_0().size_full())
        });
        div()
            .id("image-stage")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .bg(t.bg_editor)
            .cursor(cursor)
            .child(
                canvas(
                    move |bounds, _, cx| {
                        entity.update(cx, |this, cx| {
                            if let Some(image) = this.image_mut()
                                && image.stage != bounds
                            {
                                image.stage = bounds;
                                image.zoom.set_stage((
                                    bounds.size.width.as_f32(),
                                    bounds.size.height.as_f32(),
                                ));
                                cx.notify();
                            }
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .children(picture)
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                if let Some(image) = this.image_mut() {
                    image.scroll(event);
                    cx.notify();
                }
            }))
            .on_pinch(cx.listener(|this, event: &PinchEvent, _, cx| {
                if let Some(image) = this.image_mut() {
                    image.pinch(event);
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    if let Some(image) = this.image_mut() {
                        image.mouse_down(event);
                    }
                    // Draw, so the window-level drag tracking is in place.
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, _, cx| {
                    if let Some(image) = this.image_mut() {
                        image.mouse_up(event);
                        cx.notify();
                    }
                }),
            )
    }
}

/// Squares of `dark` on `light`, painted only where the image is on screen.
fn checkerboard(light: Hsla, dark: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            window.paint_quad(gpui::fill(bounds, light));
            let visible = bounds.intersect(&window.content_mask().bounds);
            if visible.size.width <= px(0.) || visible.size.height <= px(0.) {
                return;
            }
            let first_col =
                ((visible.origin.x - bounds.origin.x).as_f32() / CHECKER).floor() as i64;
            let first_row =
                ((visible.origin.y - bounds.origin.y).as_f32() / CHECKER).floor() as i64;
            let cols = (visible.size.width.as_f32() / CHECKER).ceil() as i64 + 1;
            let rows = (visible.size.height.as_f32() / CHECKER).ceil() as i64 + 1;
            for row in first_row..first_row + rows {
                for col in first_col..first_col + cols {
                    if (row + col) % 2 == 0 {
                        continue;
                    }
                    let origin = point(
                        bounds.origin.x + px(col as f32 * CHECKER),
                        bounds.origin.y + px(row as f32 * CHECKER),
                    );
                    let square =
                        Bounds::new(origin, size(px(CHECKER), px(CHECKER))).intersect(&bounds);
                    if square.size.width > px(0.) && square.size.height > px(0.) {
                        window.paint_quad(gpui::fill(square, dark));
                    }
                }
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zoom(natural: (f32, f32), stage: (f32, f32)) -> Zoom {
        let mut z = Zoom::new(natural);
        z.set_stage(stage);
        z
    }

    /// Unsaved JPEG bytes decode to their own size, not to what the file on disk holds.
    #[cfg(target_os = "macos")]
    #[test]
    #[allow(clippy::unwrap_used)]
    fn held_jpeg_bytes_decode_to_the_held_size() {
        // core-names: allow the media view's image formats
        let held = include_bytes!("../../fixtures/preview/held-24x12.jpg");
        // core-names: end
        let (format, tiff) = held_converted(ImageFormat::Tiff, held).unwrap();
        assert!(matches!(format, ImageFormat::Tiff));
        let decoded = ::image::load_from_memory(&tiff).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (24, 12));
    }

    #[test]
    fn fits_without_scaling_up() {
        let small = zoom((200., 100.), (1000., 800.));
        assert_eq!(small.scale(), 1.);
        assert_eq!(small.layout(), (400., 350., 200., 100.));
        assert!(!small.can_pan());

        let big = zoom((4000., 3000.), (1048., 848.));
        assert_eq!(big.scale(), 0.25);
        let (x, y, w, h) = big.layout();
        assert_eq!((w, h), (1000., 750.));
        assert_eq!((x, y), (24., 49.));
    }

    #[test]
    fn click_toggles_fit_and_100_percent_at_the_point() {
        let mut z = zoom((4000., 3000.), (1048., 848.));
        // The image point under the click stays under it.
        let anchor = (524., 424.);
        let (x, y, _, _) = z.layout();
        let before = ((anchor.0 - x) / z.scale(), (anchor.1 - y) / z.scale());
        z.toggle_at(anchor);
        assert_eq!(z.scale(), 1.);
        assert!(z.can_pan());
        let (x, y, _, _) = z.layout();
        let after = (anchor.0 - x, anchor.1 - y);
        assert!((after.0 - before.0).abs() < 0.01 && (after.1 - before.1).abs() < 0.01);
        z.toggle_at(anchor);
        assert!(z.is_fit());
        assert_eq!(z.scale(), 0.25);
    }

    #[test]
    fn pan_stays_within_the_image() {
        let mut z = zoom((4000., 3000.), (1000., 800.));
        z.zoom_to(1., (0., 0.));
        assert_eq!(z.layout().0, 0.);
        z.pan((500., 500.));
        assert_eq!((z.layout().0, z.layout().1), (0., 0.));
        z.pan((-10_000., -10_000.));
        assert_eq!((z.layout().0, z.layout().1), (-3000., -2200.));
        z.pan((100., 0.));
        assert_eq!(z.layout().0, -2900.);
    }

    #[test]
    fn zoom_is_bounded() {
        let mut z = zoom((400., 300.), (1000., 800.));
        z.zoom_by(1000., (500., 400.));
        assert_eq!(z.scale(), MAX_SCALE);
        z.zoom_by(0.0001, (500., 400.));
        assert_eq!(z.scale(), MIN_SCALE);
        let mut huge = zoom((40_000., 30_000.), (1048., 848.));
        huge.zoom_by(0.0001, (0., 0.));
        assert_eq!(huge.scale(), huge.fit_scale());
    }

    #[test]
    fn a_new_stage_keeps_the_image_in_bounds() {
        let mut z = zoom((4000., 3000.), (1000., 800.));
        z.zoom_to(1., (1000., 800.));
        z.pan((-10_000., -10_000.));
        z.set_stage((2000., 1600.));
        assert_eq!((z.layout().0, z.layout().1), (-2000., -1400.));
    }

    #[test]
    fn transparency_is_detected() {
        assert!(!has_alpha(&[1, 2, 3, 255, 4, 5, 6, 255]));
        assert!(has_alpha(&[1, 2, 3, 255, 4, 5, 6, 254]));
    }
}
