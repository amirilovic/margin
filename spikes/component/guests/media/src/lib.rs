//! The media guest. It lays out the controls for an image, a video or an audio file, and turns
//! a press into commands for the core's media element. It never sees a frame.

wit_bindgen::generate!({ path: "../../wit", world: "media-view" });

use exports::margin::ext::media as wit;
use wit::{Command, Control, Icon, Kind, Layout, Rect, Slider, State, Widget};

struct Component;
pub struct View {
    playing: std::cell::Cell<bool>,
}

const PLAY: u32 = 1;
const STOP: u32 = 2;
const REWIND: u32 = 3;
const SEEK: u32 = 4;
const TIME: u32 = 5;
const MUTE: u32 = 6;
const ZOOM_OUT: u32 = 10;
const ZOOM_IN: u32 = 11;
const ZOOM_FIT: u32 = 12;
const ZOOM_ACTUAL: u32 = 13;
const ZOOM_LABEL: u32 = 14;

impl wit::Guest for Component {
    type View = View;
}

fn clock(seconds: f64) -> String {
    let s = seconds.max(0.) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn button(id: u32, x: f32, icon: Icon) -> Control {
    Control {
        id,
        rect: Rect {
            x,
            y: 0.,
            w: 32.,
            h: 32.,
        },
        widget: Widget::Button(icon),
    }
}

fn controls(state: &State) -> Vec<Control> {
    let width = state.stage_width;
    match state.kind {
        Kind::Image => {
            let label = match state.zoom {
                Some(z) => format!("{:.0}%", z * 100.),
                None => "Fit".to_string(),
            };
            vec![
                button(ZOOM_OUT, 0., Icon::ZoomOut),
                button(ZOOM_IN, 36., Icon::ZoomIn),
                button(ZOOM_FIT, 72., Icon::ZoomFit),
                button(ZOOM_ACTUAL, 108., Icon::ZoomActual),
                Control {
                    id: ZOOM_LABEL,
                    rect: Rect {
                        x: 148.,
                        y: 0.,
                        w: 80.,
                        h: 32.,
                    },
                    widget: Widget::Label(label),
                },
            ]
        }
        Kind::Video | Kind::Audio => {
            let duration = state.duration.unwrap_or(0.);
            let bar_w = (width - 36. * 3. - 100. - 40.).max(40.);
            vec![
                button(
                    PLAY,
                    0.,
                    if state.playing { Icon::Pause } else { Icon::Play },
                ),
                button(STOP, 36., Icon::Stop),
                button(REWIND, 72., Icon::Rewind),
                Control {
                    id: SEEK,
                    rect: Rect {
                        x: 112.,
                        y: 0.,
                        w: bar_w,
                        h: 32.,
                    },
                    widget: Widget::Slider(Slider {
                        value: state.position,
                        max: duration,
                    }),
                },
                Control {
                    id: TIME,
                    rect: Rect {
                        x: 112. + bar_w + 8.,
                        y: 0.,
                        w: 100.,
                        h: 32.,
                    },
                    widget: Widget::Label(format!("{} / {}", clock(state.position), clock(duration))),
                },
                button(
                    MUTE,
                    112. + bar_w + 112.,
                    if state.muted { Icon::VolumeOff } else { Icon::Volume },
                ),
            ]
        }
    }
}

impl wit::GuestView for View {
    fn new(state: State) -> Self {
        View {
            playing: std::cell::Cell::new(state.playing),
        }
    }

    fn layout(&self, state: State) -> Layout {
        self.playing.set(state.playing);
        Layout {
            controls: controls(&state),
            max_hz: 4,
        }
    }

    fn press(&self, id: u32, value: f64) -> Vec<Command> {
        match id {
            PLAY => vec![if self.playing.get() {
                Command::Pause
            } else {
                Command::Play
            }],
            STOP => vec![Command::Stop],
            REWIND => vec![Command::Seek(0.)],
            SEEK => vec![Command::Seek(value)],
            MUTE => vec![Command::ToggleMute],
            ZOOM_OUT => vec![Command::ZoomOut],
            ZOOM_IN => vec![Command::ZoomIn],
            ZOOM_FIT => vec![Command::ZoomFit],
            ZOOM_ACTUAL => vec![Command::ZoomActual],
            _ => Vec::new(),
        }
    }
}

export!(Component);
