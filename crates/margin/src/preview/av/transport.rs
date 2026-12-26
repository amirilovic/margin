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

#[derive(Clone, Debug, PartialEq)]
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
    /// A seek to `to` seconds was sent.
    Seeked {
        to: f64,
    },
    /// The pipeline finished a flushing seek (`ASYNC_DONE`). With no seek pending, as for the
    /// first preroll, it changes nothing.
    SeekDone,
}

#[derive(Clone, Debug)]
pub struct Transport {
    /// Whether the file is a video: a video with no decodable video stream has failed.
    video: bool,
    phase: Phase,
    playing: bool,
    ended: bool,
    /// Where the last seek went, until the pipeline reports it finished.
    seek_target: Option<f64>,
    saw_missing_plugin: bool,
}

impl Transport {
    pub fn new(video: bool) -> Self {
        Self {
            video,
            phase: Phase::Loading,
            playing: false,
            ended: false,
            seek_target: None,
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

    /// Whether a seek was sent and has not been reported finished.
    #[cfg(any(test, target_os = "linux"))]
    pub fn is_seeking(&self) -> bool {
        self.seek_target.is_some()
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
            Event::Seeked { to } => {
                self.ended = false;
                self.seek_target = Some(to);
            }
            Event::SeekDone => self.seek_target = None,
        }
    }

    /// The position to show. A flushing seek is asynchronous, so until it finishes the pipeline
    /// still reports the old position: the target stands in. At the end the duration wins.
    pub fn shown_position(&self, queried: Option<f64>, duration: Option<f64>) -> f64 {
        if self.ended {
            return duration.unwrap_or(0.);
        }
        self.seek_target.or(queried).unwrap_or(0.)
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
        t.apply(Event::Seeked { to: 0. });
        assert!(!t.is_ended());
    }

    fn ready() -> Transport {
        let mut t = Transport::new(false);
        t.apply(Event::Prerolled { video_streams: 0 });
        t
    }

    #[test]
    fn a_seek_shows_its_target_until_it_finishes() {
        let mut t = ready();
        t.apply(Event::SeekDone); // the first preroll: nothing pending
        assert_eq!(t.shown_position(Some(0.5), Some(4.)), 0.5);
        t.apply(Event::Seeked { to: 2. });
        assert!(t.is_seeking());
        assert_eq!(t.shown_position(Some(0.), Some(4.)), 2.);
        assert_eq!(t.shown_position(None, Some(4.)), 2.);
        t.apply(Event::SeekDone);
        assert!(!t.is_seeking());
        assert_eq!(t.shown_position(Some(2.1), Some(4.)), 2.1);
        assert_eq!(t.shown_position(None, Some(4.)), 0.);
    }

    #[test]
    fn a_finished_seek_with_no_target_changes_nothing() {
        let mut loading = Transport::new(false);
        loading.apply(Event::SeekDone);
        assert_eq!(loading.phase(), &Phase::Loading);
        let mut t = ready();
        t.apply(Event::Play);
        let before = t.clone();
        t.apply(Event::SeekDone);
        assert_eq!(t.phase(), before.phase());
        assert_eq!(t.is_playing(), before.is_playing());
        assert_eq!(t.is_ended(), before.is_ended());
        assert_eq!(t.shown_position(Some(1.), Some(4.)), 1.);
    }

    #[test]
    fn a_second_seek_replaces_the_target() {
        let mut t = ready();
        t.apply(Event::Seeked { to: 2. });
        t.apply(Event::Seeked { to: 3. });
        assert_eq!(t.shown_position(Some(0.), None), 3.);
    }

    #[test]
    fn the_end_wins_over_a_pending_target() {
        let mut t = ready();
        t.apply(Event::Seeked { to: 2. });
        t.apply(Event::EndOfStream);
        assert_eq!(t.shown_position(Some(2.), Some(4.)), 4.);
        assert_eq!(t.shown_position(Some(2.), None), 0.);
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
