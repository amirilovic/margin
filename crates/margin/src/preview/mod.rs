//! The built-in media preview: images, video and audio when no installed editor opens them.
//!
//! The preview has no selection and gives the agent no editor tools; the chat reads the file with
//! the agent's own tools. It records no history. When the file changes on disk the workspace
//! calls [`MediaPreview::reload`].

pub mod agent;
pub mod av;
mod image;
mod player;

use std::path::{Path, PathBuf};

use gpui::{
    App, Context, DispatchPhase, FocusHandle, Focusable, FontWeight, InteractiveElement,
    IntoElement, KeyBinding, MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, actions, div, prelude::FluentBuilder,
    px,
};

pub use av::Status;
pub use image::Zoom;
pub use player::format_time;

use crate::editors::MediaKind;
use crate::extensions::catalog::human_size;
use crate::theme::{self, Tokens};
use image::ImagePreview;
use player::PlayerPreview;

/// The key context of a focused preview.
pub const KEY_CONTEXT: &str = "MediaPreview";

actions!(
    media_preview,
    [TogglePlayback, ZoomIn, ZoomOut, ZoomToFit, ActualSize]
);

/// Keys while a preview has focus. ⌘+ and ⌘− stay the window's zoom.
pub fn key_bindings() -> Vec<KeyBinding> {
    let context = Some(KEY_CONTEXT);
    vec![
        KeyBinding::new("space", TogglePlayback, context),
        KeyBinding::new("=", ZoomIn, context),
        KeyBinding::new("+", ZoomIn, context),
        KeyBinding::new("-", ZoomOut, context),
        KeyBinding::new("0", ZoomToFit, context),
        KeyBinding::new("1", ActualSize, context),
    ]
}

/// Lucide `play`, filled.
pub const PLAY: &str = "icons/play.svg";
/// Lucide `pause`, filled.
pub const PAUSE: &str = "icons/pause.svg";
/// Lucide `volume-2`.
pub const VOLUME: &str = "icons/volume-2.svg";
/// Lucide `volume-x`.
pub const VOLUME_OFF: &str = "icons/volume-x.svg";
/// Lucide `music`.
pub const MUSIC: &str = "icons/music.svg";

/// The preview's icons, served by [`crate::assets::Assets`].
pub const ICONS: [(&str, &str); 5] = [
    (
        PLAY,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="black" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polygon points="6 3 20 12 6 21 6 3"/></svg>"#,
    ),
    (
        PAUSE,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="black" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="14" y="4" width="4" height="16" rx="1"/><rect x="6" y="4" width="4" height="16" rx="1"/></svg>"#,
    ),
    (
        VOLUME,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><path d="M16 9a5 5 0 0 1 0 6"/><path d="M19.364 18.364a9 9 0 0 0 0-12.728"/></svg>"#,
    ),
    (
        VOLUME_OFF,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><line x1="22" x2="16" y1="9" y2="15"/><line x1="16" x2="22" y1="9" y2="15"/></svg>"#,
    ),
    (
        MUSIC,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/></svg>"#,
    ),
];

enum Content {
    Image(ImagePreview),
    Player(PlayerPreview),
}

pub struct MediaPreview {
    path: PathBuf,
    kind: MediaKind,
    content: Content,
    file_size: u64,
    focus_handle: FocusHandle,
}

impl MediaPreview {
    pub fn new(path: PathBuf, kind: MediaKind, cx: &mut Context<Self>) -> Self {
        let content = match kind {
            MediaKind::Image => Content::Image(ImagePreview::new(path.clone(), cx)),
            MediaKind::Video | MediaKind::Audio => {
                Content::Player(PlayerPreview::new(path.clone(), kind, cx))
            }
        };
        Self {
            file_size: file_size(&path),
            path,
            kind,
            content,
            focus_handle: cx.focus_handle(),
        }
    }

    pub fn kind(&self) -> MediaKind {
        self.kind
    }

    fn image_mut(&mut self) -> Option<&mut ImagePreview> {
        match &mut self.content {
            Content::Image(image) => Some(image),
            Content::Player(_) => None,
        }
    }

    fn player_mut(&mut self) -> Option<&mut PlayerPreview> {
        match &mut self.content {
            Content::Player(player) => Some(player),
            Content::Image(_) => None,
        }
    }

    fn player(&self) -> Option<&PlayerPreview> {
        match &self.content {
            Content::Player(player) => Some(player),
            Content::Image(_) => None,
        }
    }

    /// The image's zoom, for tests and captures.
    pub fn zoom(&self) -> Option<Zoom> {
        match &self.content {
            Content::Image(image) => Some(image.zoom),
            Content::Player(_) => None,
        }
    }

    /// The image's size in pixels once decoded.
    pub fn pixel_size(&self) -> Option<(u32, u32)> {
        match &self.content {
            Content::Image(image) => image.pixel_size(),
            Content::Player(player) => player
                .video_size()
                .map(|(w, h)| (w.round() as u32, h.round() as u32)),
        }
    }

    /// The player's state, for tests and captures: loading, ready or why it failed.
    pub fn status(&self) -> Status {
        match &self.content {
            Content::Image(image) => match (&image.image, &image.error) {
                (_, Some(error)) => Status::Failed(error.clone()),
                (Some(_), None) => Status::Ready,
                (None, None) => Status::Loading,
            },
            Content::Player(player) => player.status.clone(),
        }
    }

    /// How many frames the decoded image has: more than one for an animated GIF.
    pub fn frame_count(&self) -> usize {
        match &self.content {
            Content::Image(image) => image.image.as_ref().map_or(0, |i| i.frame_count()),
            Content::Player(_) => 0,
        }
    }

    pub fn is_playing(&self) -> bool {
        self.player().is_some_and(PlayerPreview::is_playing)
    }

    pub fn position(&self) -> Option<f64> {
        self.player().map(PlayerPreview::position)
    }

    pub fn duration(&self) -> Option<f64> {
        self.player().and_then(PlayerPreview::duration)
    }

    pub fn has_frame(&self) -> bool {
        self.player().is_some_and(PlayerPreview::has_frame)
    }

    /// The video frame on screen, for captures.
    pub fn frame(
        &self,
    ) -> Option<objc2_core_foundation::CFRetained<objc2_core_video::CVPixelBuffer>> {
        self.player().and_then(PlayerPreview::frame)
    }

    /// Plays or pauses, as space does.
    pub fn toggle_playback(&mut self, cx: &mut Context<Self>) {
        if let Some(player) = self.player_mut() {
            player.toggle();
        }
        cx.notify();
    }

    pub fn seek(&mut self, seconds: f64, cx: &mut Context<Self>) {
        if let Some(player) = self.player_mut() {
            player.seek(seconds);
        }
        cx.notify();
    }

    /// Pauses playback, for example when another tab is activated.
    pub fn pause(&mut self, cx: &mut Context<Self>) {
        if let Some(player) = self.player_mut() {
            player.pause();
        }
        cx.notify();
    }

    /// Stops playback and lets go of the file, when the tab closes.
    pub fn stop(&mut self) {
        if let Some(player) = self.player_mut() {
            player.stop();
        }
    }

    /// The image zoom actions, for tests and captures.
    pub fn zoom_action(&mut self, action: &str, cx: &mut Context<Self>) {
        if let Some(image) = self.image_mut() {
            match action {
                "in" => image.zoom_in(),
                "out" => image.zoom_out(),
                "fit" => image.zoom.fit(),
                "100" => image.actual_size(),
                _ => {}
            }
        }
        cx.notify();
    }

    fn drag_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        match &mut self.content {
            Content::Image(image) => {
                if image.mouse_move(event) {
                    cx.notify();
                }
            }
            Content::Player(player) => {
                if player.scrubbing.is_some() {
                    if event.pressed_button == Some(MouseButton::Left) {
                        player.scrub_to(event.position.x);
                    } else {
                        player.end_scrub();
                    }
                    cx.notify();
                }
            }
        }
    }

    fn drag_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        if event.button != MouseButton::Left {
            return;
        }
        match &mut self.content {
            Content::Image(image) => image.mouse_up(event),
            Content::Player(player) => {
                player.end_scrub();
            }
        }
        cx.notify();
    }

    /// The chat moved the file: follow it, so a later reload reads the new path.
    pub fn set_path(&mut self, path: PathBuf) {
        match &mut self.content {
            Content::Image(image) => image.path = path.clone(),
            Content::Player(player) => player.path = path.clone(),
        }
        self.path = path;
    }

    /// The file changed on disk: show it again. A video or audio file opens paused at the start.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.file_size = file_size(&self.path);
        match &mut self.content {
            Content::Image(image) => image.load(cx),
            Content::Player(player) => player.load(cx),
        }
        log::info!("reloaded the preview of {}", self.path.display());
        cx.notify();
    }

    fn format_label(&self) -> String {
        self.path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_uppercase())
            .unwrap_or_default()
    }

    fn render_footer(&self, t: &Tokens) -> impl IntoElement + use<> {
        let mut facts: Vec<String> = Vec::new();
        match (&self.content, self.pixel_size()) {
            (Content::Image(_), Some((w, h))) => facts.push(format!("{w} × {h} px")),
            (_, Some((w, h))) => facts.push(format!("{w} × {h}")),
            _ => {}
        }
        facts.push(human_size(self.file_size));
        facts.push(self.format_label());
        let mut left = div().flex().items_center().gap(px(8.));
        for (i, fact) in facts.into_iter().enumerate() {
            if i > 0 {
                left = left.child(div().text_color(t.text_3).child("·"));
            }
            left = left.child(fact);
        }
        let right = match &self.content {
            Content::Image(image) => {
                let hint = if image.zoom.is_fit() {
                    "Pinch or ⌘-scroll to zoom, drag to pan, click for 100%"
                } else {
                    "Pinch or ⌘-scroll to zoom, drag to pan, click to fit"
                };
                div().flex().items_center().gap(px(10.)).child(hint).child(
                    div()
                        .h(px(20.))
                        .px(px(7.))
                        .flex()
                        .items_center()
                        .rounded(px(4.))
                        .bg(t.fill)
                        .text_color(t.text)
                        .text_size(px(11.5))
                        .child(image.zoom_label()),
                )
            }
            Content::Player(player) => div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(kbd("Space", t))
                .child(if player.is_playing() { "Pause" } else { "Play" }),
        };
        div()
            .h(px(28.))
            .flex_none()
            .flex()
            .items_center()
            .px(px(14.))
            .border_t_1()
            .border_color(t.border)
            .bg(t.bg_editor)
            .text_size(px(12.))
            .text_color(t.text_2)
            .child(left)
            .child(div().ml_auto().child(right))
    }

    fn render_audio(
        &self,
        player: &PlayerPreview,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let name = file_name(&self.path);
        let mut meta = Vec::new();
        if let Some(duration) = player.duration() {
            meta.push(format_time(duration));
        }
        meta.push(human_size(self.file_size));
        meta.push(self.format_label());
        let card = div()
            .w(px(440.))
            .p(px(18.))
            .pb(px(14.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .bg(t.bg_elevated)
            .border_1()
            .border_color(t.border_strong)
            .rounded(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .size(px(40.))
                            .flex_none()
                            .rounded(px(8.))
                            .bg(gpui::rgb(0xd4467d))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                gpui::svg()
                                    .path(MUSIC)
                                    .size(px(20.))
                                    .text_color(gpui::white()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .line_height(px(20.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text)
                                    .truncate()
                                    .child(name),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(t.text_2)
                                    .child(meta.join(" · ")),
                            ),
                    ),
            )
            .child(player.render_controls(t, cx));
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(t.bg_editor)
            .flex()
            .items_center()
            .justify_center()
            .child(card)
    }
}

impl Focusable for MediaPreview {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for MediaPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::tokens(cx).clone();
        if let Content::Player(player) = &mut self.content {
            player.pump(window, cx);
        }
        let failed = self.kind != MediaKind::Image && matches!(self.status(), Status::Failed(_));
        let root = div()
            .id("media-preview")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg_editor)
            .font_family(t.ui_font.clone())
            .on_action(cx.listener(|this, _: &TogglePlayback, _, cx| this.toggle_playback(cx)))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.zoom_action("in", cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.zoom_action("out", cx)))
            .on_action(cx.listener(|this, _: &ZoomToFit, _, cx| this.zoom_action("fit", cx)))
            .on_action(cx.listener(|this, _: &ActualSize, _, cx| this.zoom_action("100", cx)));
        // While the scrubber or the image is dragged, follow the pointer anywhere in the window,
        // not only over the element it started on.
        let dragging = match &self.content {
            Content::Image(image) => image.press.is_some(),
            Content::Player(player) => player.scrubbing.is_some(),
        };
        let root = root.when(dragging, |root| {
            let entity = cx.entity();
            root.child(
                gpui::canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        let moves = entity.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                            if phase == DispatchPhase::Bubble {
                                moves.update(cx, |this, cx| this.drag_move(event, cx));
                            }
                        });
                        let ups = entity.clone();
                        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                            if phase == DispatchPhase::Bubble {
                                ups.update(cx, |this, cx| this.drag_up(event, cx));
                            }
                        });
                    },
                )
                .absolute()
                .size_0(),
            )
        });
        if failed {
            return root.child(no_editor_card(&self.path, true, &t));
        }
        match &self.content {
            Content::Image(image) => {
                if let Some(error) = &image.error {
                    return root.child(message("Margin can't show this image", error.clone(), &t));
                }
                let stage = image.render_stage(&t, cx);
                root.child(stage).child(self.render_footer(&t))
            }
            Content::Player(player) if player.kind == MediaKind::Video => {
                let stage = player.render_video(&t, cx);
                let controls = player.render_controls(&t, cx);
                root.child(stage)
                    .child(
                        div()
                            .h(px(44.))
                            .flex_none()
                            .px(px(14.))
                            .flex()
                            .flex_col()
                            .justify_center()
                            .border_t_1()
                            .border_color(t.border)
                            .child(controls),
                    )
                    .child(self.render_footer(&t))
            }
            Content::Player(player) => {
                let card = self.render_audio(player, &t, cx);
                root.child(card)
            }
        }
    }
}

/// The card for a file no editor opens. `media` adds "Open with default app", for media files
/// macOS can't play in Margin.
pub fn no_editor_card(path: &Path, media: bool, t: &Tokens) -> impl IntoElement + use<> {
    let extension = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_else(|| "this type of".into());
    let detail = if media {
        "macOS can't play this file in Margin."
    } else {
        "Margin has no editor installed for this file type yet."
    };
    let path = path.to_path_buf();
    let fill = t.fill;
    let fill_strong = t.fill_strong;
    div()
        .size_full()
        .bg(t.bg_editor)
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(15.))
                .line_height(px(20.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text)
                .child(format!("No editor for {extension} files yet")),
        )
        .child(div().text_size(px(13.)).text_color(t.text_2).child(detail))
        .when(media, |this| {
            this.child(
                div()
                    .id("open-with-default-app")
                    .mt(px(10.))
                    .h(px(26.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .rounded(px(6.))
                    .bg(fill)
                    .hover(move |s| s.bg(fill_strong))
                    .cursor_pointer()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.text)
                    .child("Open with default app")
                    .on_click(move |_, _, cx| cx.open_with_system(&path)),
            )
        })
}

fn message(title: &'static str, detail: String, t: &Tokens) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(15.))
                .line_height(px(20.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text)
                .child(title),
        )
        .child(div().text_size(px(13.)).text_color(t.text_2).child(detail))
}

fn kbd(label: &'static str, t: &Tokens) -> impl IntoElement {
    div()
        .px(px(4.))
        .py(px(1.))
        .rounded(px(4.))
        .border_1()
        .border_color(t.border_strong)
        .font_family(t.mono_font.clone())
        .text_size(px(11.))
        .text_color(t.text_3)
        .child(label)
}

fn file_size(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn file_name(path: &Path) -> SharedString {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
        .into()
}
