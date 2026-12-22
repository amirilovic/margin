//! The video and audio previews: an `AVPlayer` with Margin's own controls. Video frames are drawn
//! with GPUI's `surface()` element, so popovers and menus draw over them. While nothing plays the
//! view runs no timer and asks for no frames.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{
    Context, InteractiveElement, IntoElement, ObjectFit, ParentElement, StatefulInteractiveElement,
    Styled, Task, Window, div, prelude::FluentBuilder, px, surface,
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
        self.player.as_ref().map(Player::position).unwrap_or(0.)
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

    pub fn is_muted(&self) -> bool {
        self.player.as_ref().is_some_and(|p| p.is_muted())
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
