//! The video and audio previews: an `AVPlayer` with Margin's own controls. Video frames are drawn
//! with GPUI's `surface()` element, so popovers and menus draw over them. While nothing plays the
//! view runs no timer and asks for no frames.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{
    Bounds, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ObjectFit,
    ParentElement, Pixels, StatefulInteractiveElement, Styled, Task, Window, canvas, div,
    prelude::FluentBuilder, px, surface, svg,
};
use objc2_core_foundation::CFRetained;
use objc2_core_video::CVPixelBuffer;

use super::MediaPreview;
use super::av::{Player, Status};
use crate::editors::MediaKind;
use crate::theme::Tokens;

/// How long to wait for the player to open the file.
const LOAD_TIMEOUT: Duration = Duration::from_secs(20);
/// How often to look whether the player opened the file, while it loads.
const LOAD_POLL: Duration = Duration::from_millis(40);
/// How long to keep asking for a frame after a seek or load while paused.
const FRAME_WAIT: Duration = Duration::from_secs(2);
/// How often to look at a player that waits for data, instead of drawing every frame.
const STALL_POLL: Duration = Duration::from_millis(250);

pub struct PlayerPreview {
    pub(super) path: PathBuf,
    pub(super) kind: MediaKind,
    player: Option<Player>,
    pub(super) status: Status,
    frame: Option<CFRetained<CVPixelBuffer>>,
    /// Paused, but a frame for a new position is still to come until then.
    frame_wanted_until: Option<Instant>,
    /// The scrubber position, from 0 to 1, while the person drags it.
    pub(super) scrubbing: Option<f64>,
    /// The scrubber track's bounds in the window, from the last frame.
    track: Bounds<Pixels>,
    _load: Option<Task<()>>,
    /// A slow check while the player waits for data.
    _stall: Option<Task<()>>,
}

impl PlayerPreview {
    pub fn new(path: PathBuf, kind: MediaKind, cx: &mut Context<MediaPreview>) -> Self {
        let mut this = Self {
            path,
            kind,
            player: None,
            status: Status::Loading,
            frame: None,
            frame_wanted_until: None,
            scrubbing: None,
            track: Bounds::default(),
            _load: None,
            _stall: None,
        };
        this.load(cx);
        this
    }

    /// Opens the file, paused at the start, and waits for the player to read it.
    pub fn load(&mut self, cx: &mut Context<MediaPreview>) {
        let muted = self.player.as_ref().is_some_and(Player::is_muted);
        self.player = None;
        self.frame = None;
        self.status = Status::Loading;
        match Player::open(&self.path, self.kind == MediaKind::Video) {
            Ok(player) => {
                player.set_muted(muted);
                self.player = Some(player);
            }
            Err(err) => {
                log::warn!("cannot play {}: {err:#}", self.path.display());
                self.status = Status::Failed(format!("{err:#}"));
                return;
            }
        }
        let started = Instant::now();
        self._load = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOAD_POLL).await;
                let done = this
                    .update(cx, |this, cx| {
                        let Some(player) = this.player_mut() else {
                            return true;
                        };
                        let status = match player.player.as_ref().map(Player::status) {
                            Some(Status::Loading) if started.elapsed() > LOAD_TIMEOUT => {
                                Status::Failed("Timed out opening the file".into())
                            }
                            Some(status) => status,
                            None => return true,
                        };
                        if status == Status::Loading {
                            return false;
                        }
                        if status == Status::Ready && player.kind == MediaKind::Video {
                            // A paused item gives the video output no frame until it seeks.
                            player.seek(0.);
                        }
                        player.status = status;
                        cx.notify();
                        true
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        }));
    }

    fn want_frame(&mut self) {
        if self.kind == MediaKind::Video {
            self.frame_wanted_until = Some(Instant::now() + FRAME_WAIT);
        }
    }

    pub fn is_playing(&self) -> bool {
        self.player.as_ref().is_some_and(Player::is_playing)
    }

    pub fn duration(&self) -> Option<f64> {
        self.player.as_ref().and_then(Player::duration)
    }

    pub fn position(&self) -> f64 {
        match (self.scrubbing, self.duration()) {
            (Some(fraction), Some(duration)) => fraction * duration,
            _ => self.player.as_ref().map(Player::position).unwrap_or(0.),
        }
    }

    pub fn video_size(&self) -> Option<(f32, f32)> {
        self.player.as_ref().and_then(Player::video_size)
    }

    pub fn has_frame(&self) -> bool {
        self.frame.is_some()
    }

    /// The frame on screen, for captures.
    pub fn frame(&self) -> Option<CFRetained<CVPixelBuffer>> {
        self.frame.clone()
    }

    pub fn toggle(&mut self) {
        if self.status != Status::Ready {
            return;
        }
        let Some(player) = &self.player else { return };
        if player.is_playing() {
            player.pause();
            self.want_frame();
        } else {
            player.play();
        }
    }

    pub fn pause(&mut self) {
        if let Some(player) = &self.player
            && player.is_playing()
        {
            player.pause();
        }
    }

    pub fn stop(&mut self) {
        if let Some(player) = self.player.take() {
            player.stop();
        }
        self.frame = None;
        self.frame_wanted_until = None;
    }

    pub fn toggle_mute(&mut self) {
        if let Some(player) = &self.player {
            player.set_muted(!player.is_muted());
        }
    }

    pub fn seek(&mut self, seconds: f64) {
        if let Some(player) = &self.player {
            player.seek(seconds);
        }
        self.want_frame();
    }

    pub(super) fn scrub_to(&mut self, x: Pixels) {
        let width = self.track.size.width.as_f32();
        if width <= 0. {
            return;
        }
        let fraction = ((x - self.track.origin.x).as_f32() / width).clamp(0., 1.) as f64;
        self.scrubbing = Some(fraction);
        if let Some(duration) = self.duration() {
            self.seek(fraction * duration);
        }
    }

    /// Takes the newest frame and asks for another draw while frames move or one is still to
    /// come. While the player waits for data it looks again every [`STALL_POLL`] instead. Called
    /// while drawing; does nothing while paused with its frame shown.
    pub fn pump(&mut self, window: &mut Window, cx: &mut Context<MediaPreview>) {
        let Some(player) = &self.player else { return };
        let rolling = player.is_rolling();
        let playing = player.is_playing();
        if let Some(frame) = player.new_frame() {
            self.frame = Some(frame);
            if !playing {
                self.frame_wanted_until = None;
            }
        }
        let frame_due = self
            .frame_wanted_until
            .is_some_and(|until| Instant::now() < until);
        if !frame_due {
            self.frame_wanted_until = None;
        }
        if rolling || frame_due {
            window.request_animation_frame();
        } else if playing && self._stall.is_none() {
            self._stall = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(STALL_POLL).await;
                this.update(cx, |this, cx| {
                    if let Some(preview) = this.player_mut() {
                        preview._stall = None;
                        // An item can still fail after it was ready, for example when the file
                        // is cut short while it plays.
                        if let Some(Status::Failed(message)) =
                            preview.player.as_ref().map(Player::status)
                        {
                            preview.pause();
                            preview.status = Status::Failed(message);
                        }
                    }
                    cx.notify();
                })
                .ok();
            }));
        }
    }

    /// The video stage: the frame fitted with its aspect ratio kept.
    pub fn render_video(
        &self,
        t: &Tokens,
        cx: &mut Context<MediaPreview>,
    ) -> impl IntoElement + use<> {
        div()
            .id("video-stage")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .p(px(24.))
            .bg(t.bg_editor)
            .on_click(cx.listener(|this, _, window, cx| {
                window.focus(&this.focus_handle, cx);
                if let Some(player) = this.player_mut() {
                    player.toggle();
                }
                cx.notify();
            }))
            .when_some(self.frame.clone(), |this, frame| {
                this.child(surface(frame).object_fit(ObjectFit::Contain).size_full())
            })
    }

    /// Play or pause, the time, the scrubber, the length and mute, in one row.
    pub fn render_controls(
        &self,
        t: &Tokens,
        cx: &mut Context<MediaPreview>,
    ) -> impl IntoElement + use<> {
        let ready = self.status == Status::Ready;
        let playing = self.is_playing();
        let duration = self.duration();
        let position = self.position();
        let fraction = duration
            .filter(|d| *d > 0.)
            .map(|d| (position / d).clamp(0., 1.) as f32)
            .unwrap_or(0.);
        let muted = self.player.as_ref().is_some_and(Player::is_muted);
        let round = self.kind == MediaKind::Audio;
        let accent = t.accent;
        let play_icon = if playing { super::PAUSE } else { super::PLAY };
        let play = div()
            .id("play")
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .map(|this| {
                if round {
                    this.size(px(36.))
                        .rounded_full()
                        .bg(accent)
                        .text_color(gpui::white())
                } else {
                    this.size(px(28.))
                        .rounded(px(6.))
                        .bg(t.fill)
                        .text_color(t.text)
                }
            })
            .when(!ready, |this| this.opacity(0.5))
            .when(ready, |this| this.cursor_pointer())
            .child(svg().path(play_icon).size(px(14.)).text_color(if round {
                gpui::white()
            } else {
                t.text
            }))
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(player) = this.player_mut() {
                    player.toggle();
                }
                cx.notify();
            }));
        let entity = cx.entity();
        let knob_color = gpui::white();
        let track = div()
            .id("scrubber")
            .flex_1()
            .h(px(16.))
            .relative()
            .when(ready, |this| this.cursor_pointer())
            .child(
                canvas(
                    move |bounds, _, cx| {
                        entity.update(cx, |this, _| {
                            if let Some(player) = this.player_mut() {
                                player.track = bounds;
                            }
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(6.5))
                    .h(px(3.))
                    .rounded(px(2.))
                    .bg(t.fill_strong),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(6.5))
                    .h(px(3.))
                    .w(gpui::relative(fraction))
                    .rounded(px(2.))
                    .bg(accent),
            )
            .child(
                div()
                    .absolute()
                    .top(px(2.))
                    .left(gpui::relative(fraction))
                    .ml(px(-6.))
                    .size(px(12.))
                    .rounded_full()
                    .bg(knob_color)
                    .border_1()
                    .border_color(t.border_strong),
            )
            .when(ready, |this| {
                this.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        if let Some(player) = this.player_mut() {
                            player.scrub_to(event.position.x);
                        }
                        cx.notify();
                    }),
                )
            });
        let time = |text: String, right: bool| {
            div()
                .flex_none()
                .min_w(px(38.))
                .when(right, |this| this.flex().justify_end())
                .font_family(t.mono_font.clone())
                .text_size(px(12.))
                .text_color(t.text_2)
                .child(text)
        };
        let mute = div()
            .id("mute")
            .flex_none()
            .size(px(26.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(t.fill))
            .child(
                svg()
                    .path(if muted {
                        super::VOLUME_OFF
                    } else {
                        super::VOLUME
                    })
                    .size(px(16.))
                    .text_color(t.text_2),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(player) = this.player_mut() {
                    player.toggle_mute();
                }
                cx.notify();
            }));
        div()
            .flex()
            .items_center()
            .gap(px(if round { 10. } else { 12. }))
            .child(play)
            .child(time(format_time(position), true))
            .child(track)
            .child(time(
                duration.map(format_time).unwrap_or_else(|| "–:––".into()),
                false,
            ))
            .child(mute)
    }

    /// Ends a scrub when the button comes up anywhere.
    pub fn end_scrub(&mut self) -> bool {
        self.scrubbing.take().is_some()
    }
}

/// `m:ss`, or `h:mm:ss` from an hour.
pub fn format_time(seconds: f64) -> String {
    let total = if seconds.is_finite() {
        seconds.max(0.).floor() as u64
    } else {
        0
    };
    let (h, m, s) = (total / 3600, (total / 60) % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::format_time;

    #[test]
    fn times() {
        assert_eq!(format_time(0.), "0:00");
        assert_eq!(format_time(7.9), "0:07");
        assert_eq!(format_time(222.), "3:42");
        assert_eq!(format_time(3723.), "1:02:03");
        assert_eq!(format_time(f64::NAN), "0:00");
    }
}
