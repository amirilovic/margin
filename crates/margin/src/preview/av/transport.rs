//! The player's state as a pure state machine. The GStreamer back end turns what the bus and the
//! pipeline report into [`Event`]s, so the rules (when a file is ready, what ends playback, what
//! a missing plugin means) run in tests without GStreamer or a display.

/// Why a file cannot play.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// A plugin (demuxer or decoder) is missing, as opposed to a broken file.
    pub missing: bool,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Loading,
    Ready,
    Failed(Failure),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The pipeline prerolled. `video_streams` is how many video streams it decodes.
    Prerolled {
        video_streams: u32,
    },
    Error(Failure),
    /// An element asked for a plugin the machine lacks.
    MissingPlugin,
    EndOfStream,
    Play,
    Pause,
    /// A seek was sent.
    Seeked,
}

#[derive(Clone, Debug)]
pub struct Transport {
    /// Whether the file is a video: a video with no decodable video stream has failed.
    video: bool,
    phase: Phase,
    playing: bool,
    ended: bool,
    saw_missing_plugin: bool,
}

impl Transport {
    pub fn new(video: bool) -> Self {
        Self {
            video,
            phase: Phase::Loading,
            playing: false,
            ended: false,
            saw_missing_plugin: false,
        }
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    /// Whether the player plays, or waits for data to play.
    pub fn is_playing(&self) -> bool {
        self.playing && self.phase == Phase::Ready
    }

    /// Whether playback reached the end and has not moved since.
    pub fn is_ended(&self) -> bool {
        self.ended
    }

    pub fn apply(&mut self, event: Event) {
        match event {
            Event::Prerolled { video_streams } => {
                if self.phase != Phase::Loading {
                    return;
                }
                self.phase = if self.video && video_streams == 0 {
                    Phase::Failed(Failure {
                        missing: self.saw_missing_plugin,
                        text: "no video stream of the file can be decoded".into(),
                    })
                } else {
                    Phase::Ready
                };
            }
            Event::Error(failure) => {
                // The first failure stays: later ones follow from it.
                if !matches!(self.phase, Phase::Failed(_)) {
                    let missing = failure.missing || self.saw_missing_plugin;
                    self.phase = Phase::Failed(Failure { missing, ..failure });
                }
                self.playing = false;
            }
            Event::MissingPlugin => self.saw_missing_plugin = true,
            Event::EndOfStream => {
                self.playing = false;
                self.ended = true;
            }
            Event::Play => {
                if self.phase == Phase::Ready {
                    self.playing = true;
                }
            }
            Event::Pause => self.playing = false,
            Event::Seeked => self.ended = false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failure(missing: bool) -> Failure {
        Failure {
            missing,
            text: "boom".into(),
        }
    }

    #[test]
    fn a_file_is_ready_after_preroll() {
        let mut t = Transport::new(false);
        assert_eq!(t.phase(), &Phase::Loading);
        t.apply(Event::Prerolled { video_streams: 0 });
        assert_eq!(t.phase(), &Phase::Ready);
    }

    #[test]
    fn play_pause_and_the_end() {
        let mut t = Transport::new(false);
        t.apply(Event::Play);
        assert!(!t.is_playing(), "nothing plays before the file is ready");
        t.apply(Event::Prerolled { video_streams: 0 });
        t.apply(Event::Play);
        assert!(t.is_playing());
        t.apply(Event::Pause);
        assert!(!t.is_playing());
        t.apply(Event::Play);
        t.apply(Event::EndOfStream);
        assert!(!t.is_playing());
        assert!(t.is_ended());
        t.apply(Event::Seeked);
        assert!(!t.is_ended());
    }

    #[test]
    fn a_video_without_a_decodable_video_stream_fails() {
        let mut t = Transport::new(true);
        t.apply(Event::MissingPlugin);
        t.apply(Event::Prerolled { video_streams: 0 });
        assert!(
            matches!(t.phase(), Phase::Failed(f) if f.missing),
            "{:?}",
            t.phase()
        );
        // An audio file does not need one.
        let mut a = Transport::new(false);
        a.apply(Event::Prerolled { video_streams: 0 });
        assert_eq!(a.phase(), &Phase::Ready);
    }

    #[test]
    fn a_video_with_a_video_stream_is_ready() {
        let mut t = Transport::new(true);
        t.apply(Event::Prerolled { video_streams: 1 });
        assert_eq!(t.phase(), &Phase::Ready);
    }

    #[test]
    fn an_error_fails_the_file_and_stops_playback() {
        let mut t = Transport::new(true);
        t.apply(Event::Prerolled { video_streams: 1 });
        t.apply(Event::Play);
        t.apply(Event::Error(failure(false)));
        assert_eq!(t.phase(), &Phase::Failed(failure(false)));
        assert!(!t.is_playing());
        // The first failure stays, and a late preroll does not undo it.
        t.apply(Event::Error(failure(true)));
        t.apply(Event::Prerolled { video_streams: 1 });
        assert_eq!(t.phase(), &Phase::Failed(failure(false)));
    }

    #[test]
    fn a_missing_plugin_message_marks_the_error_as_missing() {
        let mut t = Transport::new(false);
        t.apply(Event::MissingPlugin);
        t.apply(Event::Error(failure(false)));
        assert_eq!(t.phase(), &Phase::Failed(failure(true)));
    }
}
