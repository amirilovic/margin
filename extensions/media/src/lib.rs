//! The Media preview extension. It lays out the controls under the core's image, video and audio
//! elements and turns a press into commands for the element. It never sees a frame or a sample.
//!
//! The geometry below is the layout the core's own preview had before the controls moved here:
//! 14 point side padding, a 28 point play button, a 38 point time label and a 16 point scrubber.

wit_bindgen::generate!({
    path: "../../crates/margin/wit",
    world: "media-view",
    additional_derives: [Clone, PartialEq],
});

use std::cell::RefCell;

use exports::margin::ext::media as wit;
use wit::{
    Align, Button, Command, Control, Icon, Kind, Label, Layout, Look, Rect, Slider, State, Status,
    Tone, Widget,
};

struct Component;

impl wit::Guest for Component {
    type View = View;
}

const PLAY: u32 = 1;
const SEEK: u32 = 2;
const MUTE: u32 = 3;

const SIDE: f32 = 14.;
/// The controls row of a video, and the footer under it.
const ROW: f32 = 44.;
const FOOTER: f32 = 28.;
/// The width of a time label.
const TIME: f32 = 38.;

pub struct View {
    last: RefCell<State>,
}

impl wit::GuestView for View {
    fn new(state: State) -> Self {
        View {
            last: RefCell::new(state),
        }
    }

    fn layout(&self, state: State) -> Layout {
        let layout = layout(&state);
        *self.last.borrow_mut() = state;
        layout
    }

    fn press(&self, id: u32, value: f64) -> Vec<Command> {
        let state = self.last.borrow();
        if state.status != Status::Ready {
            return Vec::new();
        }
        match id {
            PLAY if state.playing => vec![Command::Pause],
            PLAY => vec![Command::Play],
            SEEK => vec![Command::Seek(value.max(0.))],
            MUTE => vec![Command::ToggleMute],
            _ => Vec::new(),
        }
    }
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}

fn control(id: u32, rect: Rect, widget: Widget, enabled: bool) -> Control {
    Control {
        id,
        rect,
        widget,
        enabled,
    }
}

fn label(id: u32, rect: Rect, text: String, tone: Tone, align: Align) -> Control {
    control(id, rect, Widget::Label(Label { text, tone, align }), true)
}

fn rule(y: f32, width: f32) -> Control {
    control(0, rect(0., y, width, 1.), Widget::Rule, true)
}

/// `m:ss`, or `h:mm:ss` from an hour.
pub fn clock(seconds: f64) -> String {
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

/// A file size as the catalog shows it: "412 KB" or "1.4 MB".
pub fn size(bytes: u64) -> String {
    if bytes >= 1_000_000 {
        format!("{:.1} MB", bytes as f64 / 1_000_000.0)
    } else {
        format!("{} KB", bytes.div_ceil(1000))
    }
}

/// "1920 × 1080 px · 412 KB · PNG". A video gives no "px".
fn facts(state: &State) -> String {
    let mut parts = Vec::new();
    if state.natural_width > 0 && state.natural_height > 0 {
        let unit = if state.kind == Kind::Image { " px" } else { "" };
        parts.push(format!(
            "{} × {}{unit}",
            state.natural_width, state.natural_height
        ));
    }
    parts.push(size(state.file_size));
    parts.push(state.format.clone());
    parts.join(" · ")
}

/// "Fit · 54%" while the image fits the stage, "250%" after a zoom.
pub fn zoom_label(state: &State) -> String {
    let percent = (state.zoom * 100.).round() as u32;
    if state.fits {
        format!("Fit · {percent}%")
    } else {
        format!("{percent}%")
    }
}

pub fn layout(state: &State) -> Layout {
    let width = state.width.max(0.);
    let enabled = state.status == Status::Ready;
    let (controls, bar_height) = match state.kind {
        Kind::Image => (image_bar(state, width), FOOTER),
        Kind::Video => (video_bar(state, width, enabled), ROW + FOOTER),
        Kind::Audio => (audio_bar(state, width, enabled), 36.),
    };
    Layout {
        controls,
        bar_height,
        // A playing position moves a few times a second, which is as often as the time label
        // and the scrubber change by a visible amount.
        max_hz: 4,
    }
}

/// The play button, the elapsed time, the scrubber, the length and mute, in one row of height
/// `h` starting at `y`. `side` is the padding before the first and after the last control.
fn transport(state: &State, width: f32, y: f32, h: f32, side: f32, enabled: bool) -> Vec<Control> {
    let round = state.kind == Kind::Audio;
    let play = if round { 36. } else { 28. };
    let gap = if round { 10. } else { 12. };
    let duration = state.duration.unwrap_or(0.);
    let mute_x = width - side - 26.;
    let length_x = mute_x - gap - TIME;
    let time_x = side + play + gap;
    let track_x = time_x + TIME + gap;
    let track_w = (length_x - gap - track_x).max(40.);
    vec![
        control(
            PLAY,
            rect(side, y + (h - play) / 2., play, play),
            Widget::Button(Button {
                icon: if state.playing {
                    Icon::Pause
                } else {
                    Icon::Play
                },
                look: if round { Look::Accent } else { Look::Fill },
            }),
            enabled,
        ),
        label(
            0,
            rect(time_x, y, TIME, h),
            clock(state.position),
            Tone::Mono,
            Align::End,
        ),
        control(
            SEEK,
            rect(track_x, y + (h - 16.) / 2., track_w, 16.),
            Widget::Slider(Slider {
                value: state.position,
                max: duration,
            }),
            enabled && duration > 0.,
        ),
        label(
            0,
            rect(length_x, y, TIME, h),
            state.duration.map_or_else(|| "–:––".to_string(), clock),
            Tone::Mono,
            Align::Start,
        ),
        control(
            MUTE,
            rect(mute_x, y + (h - 26.) / 2., 26., 26.),
            Widget::Button(Button {
                icon: if state.muted {
                    Icon::VolumeOff
                } else {
                    Icon::Volume
                },
                look: Look::Quiet,
            }),
            enabled,
        ),
    ]
}

fn video_bar(state: &State, width: f32, enabled: bool) -> Vec<Control> {
    let mut controls = vec![rule(0., width)];
    controls.extend(transport(state, width, 0., ROW, SIDE, enabled));
    controls.push(rule(ROW, width));
    controls.push(label(
        0,
        rect(SIDE, ROW + 1., (width / 2.).max(0.), FOOTER - 1.),
        facts(state),
        Tone::Secondary,
        Align::Start,
    ));
    let verb = if state.playing { "Pause" } else { "Play" };
    let verb_w = 40.;
    controls.push(label(
        0,
        rect(width - SIDE - verb_w, ROW + 1., verb_w, FOOTER - 1.),
        verb.to_string(),
        Tone::Secondary,
        Align::End,
    ));
    controls.push(label(
        0,
        rect(width - SIDE - verb_w - 8. - 48., ROW + 1., 48., FOOTER - 1.),
        "Space".to_string(),
        Tone::Key,
        Align::End,
    ));
    controls
}

fn image_bar(state: &State, width: f32) -> Vec<Control> {
    let chip_w = 96.;
    let hint = if state.fits {
        "Pinch or ⌘-scroll to zoom, drag to pan, click for 100%"
    } else {
        "Pinch or ⌘-scroll to zoom, drag to pan, click to fit"
    };
    let hint_right = width - SIDE - chip_w - 10.;
    let hint_w = 360f32.min((hint_right - SIDE).max(0.));
    vec![
        rule(0., width),
        label(
            0,
            rect(SIDE, 1., (width / 2.).max(0.), FOOTER - 1.),
            facts(state),
            Tone::Secondary,
            Align::Start,
        ),
        label(
            0,
            rect(hint_right - hint_w, 1., hint_w, FOOTER - 1.),
            hint.to_string(),
            Tone::Secondary,
            Align::End,
        ),
        label(
            0,
            rect(width - SIDE - chip_w, 4., chip_w, 20.),
            zoom_label(state),
            Tone::Chip,
            Align::End,
        ),
    ]
}

fn audio_bar(state: &State, width: f32, enabled: bool) -> Vec<Control> {
    transport(state, width, 0., 36., 0., enabled)
}

export!(Component);

#[cfg(test)]
mod tests {
    use super::*;

    fn state(kind: Kind) -> State {
        State {
            kind,
            status: Status::Ready,
            playing: false,
            muted: false,
            position: 0.,
            duration: Some(222.),
            zoom: 0.54,
            fits: true,
            natural_width: 1920,
            natural_height: 1080,
            width: 800.,
            file_size: 412_000,
            format: "MP4".into(),
        }
    }

    fn texts(layout: &Layout) -> Vec<String> {
        layout
            .controls
            .iter()
            .filter_map(|c| match &c.widget {
                Widget::Label(l) => Some(l.text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn times_and_sizes() {
        assert_eq!(clock(0.), "0:00");
        assert_eq!(clock(7.9), "0:07");
        assert_eq!(clock(222.), "3:42");
        assert_eq!(clock(3723.), "1:02:03");
        assert_eq!(clock(f64::NAN), "0:00");
        assert_eq!(size(412_000), "412 KB");
        assert_eq!(size(1_460_000), "1.5 MB");
    }

    #[test]
    fn a_video_has_a_row_and_a_footer_inside_its_bar() {
        let layout = layout(&state(Kind::Video));
        assert_eq!(layout.bar_height, 72.);
        for c in &layout.controls {
            assert!(
                c.rect.x >= 0. && c.rect.x + c.rect.w <= 800.5,
                "{:?}",
                c.rect
            );
            assert!(c.rect.y + c.rect.h <= 72.5, "{:?}", c.rect);
        }
        let texts = texts(&layout);
        assert!(texts.contains(&"0:00".to_string()));
        assert!(texts.contains(&"3:42".to_string()));
        assert!(texts.contains(&"1920 × 1080 · 412 KB · MP4".to_string()));
        assert!(texts.contains(&"Play".to_string()));
    }

    #[test]
    fn an_image_shows_its_zoom_and_its_hint() {
        let mut s = state(Kind::Image);
        s.format = "PNG".into();
        let fit = layout(&s);
        let t = texts(&fit);
        assert!(t.contains(&"1920 × 1080 px · 412 KB · PNG".to_string()));
        assert!(t.contains(&"Fit · 54%".to_string()));
        assert!(t.iter().any(|x| x.ends_with("click for 100%")));
        s.fits = false;
        s.zoom = 2.5;
        let t = texts(&layout(&s));
        assert!(t.contains(&"250%".to_string()));
        assert!(t.iter().any(|x| x.ends_with("click to fit")));
    }

    #[test]
    fn a_press_follows_the_state_the_guest_last_heard() {
        let view = View::new_for_test(state(Kind::Video));
        assert!(matches!(view.press(PLAY, 0.)[..], [Command::Play]));
        let mut playing = state(Kind::Video);
        playing.playing = true;
        wit::GuestView::layout(&view, playing);
        assert!(matches!(view.press(PLAY, 0.)[..], [Command::Pause]));
        assert!(matches!(view.press(SEEK, 12.5)[..], [Command::Seek(s)] if s == 12.5));
        assert!(matches!(view.press(MUTE, 0.)[..], [Command::ToggleMute]));
        assert!(view.press(99, 0.).is_empty());
    }

    #[test]
    fn nothing_happens_before_the_file_is_ready() {
        let mut s = state(Kind::Video);
        s.status = Status::Loading;
        let view = View::new_for_test(s.clone());
        assert!(view.press(PLAY, 0.).is_empty());
        assert!(
            layout(&s)
                .controls
                .iter()
                .any(|c| c.id == PLAY && !c.enabled)
        );
    }

    #[test]
    fn a_narrow_bar_keeps_the_scrubber_a_usable_width() {
        let mut s = state(Kind::Audio);
        s.width = 120.;
        let layout = layout(&s);
        let seek = layout.controls.iter().find(|c| c.id == SEEK);
        assert!(seek.is_some_and(|c| c.rect.w >= 40.));
    }

    impl View {
        fn new_for_test(state: State) -> Self {
            <View as wit::GuestView>::new(state)
        }
        fn press(&self, id: u32, value: f64) -> Vec<Command> {
            wit::GuestView::press(self, id, value)
        }
    }
}
