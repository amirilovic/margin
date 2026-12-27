//! Linux back end: the system's GStreamer plays audio and video.
//!
//! Margin links no GStreamer library. `gst.rs` opens it with `dlopen` when the first media file
//! opens. A machine without GStreamer, or without the plugin for a file, still starts Margin
//! and shows the card with "Open with default app", plus the package command for the running
//! system (`hint.rs`, from `/etc/os-release`).
//!
//! One `playbin` plays each file. For video its video sink is an `appsink` that asks for BGRA,
//! and [`Player::new_frame`] copies the newest frame into a GPUI image. Audio goes to the
//! default sink (`autoaudiosink`), or to a `fakesink` when `MARGIN_AUDIO_SINK=fake` is set, which
//! tests and capture runs on a machine without a sound card use. `transport.rs` holds the rules
//! for ready, playing, ended and failed, which this file feeds from the bus and the pipeline.
//!
//! Pictures GPUI cannot read (HEIC and the like) have no decoder on Linux:
//! [`image_upright_tiff`] fails and the view shows its message.
//!
//! ## What each desktop installs by default
//!
//! Read from package metadata in containers (`scripts/linux/gstreamer-availability.sh`, run on
//! ubuntu-22.04 and ubuntu-24.04 runners, same result): the desktop's default package set is
//! resolved, its GStreamer packages are installed, and `gst-inspect-1.0` says which decoders
//! exist. It does not boot a desktop, so a package the person removed later is not seen.
//!
//! | System | GStreamer | base | good | bad | ugly | libav | openh264 | MP4 (H.264, AAC) | WebM (VP9, Opus) | MP3 | WAV | OGG |
//! |---|---|---|---|---|---|---|---|---|---|---|---|---|
//! | Ubuntu 24.04 desktop | 1.24.2 | yes | yes | no | no | no | no | no | yes | yes | yes | yes |
//! | Ubuntu 24.04 minimal install | 1.24.2 | yes | yes | no | no | no | no | no | yes | yes | yes | yes |
//! | Kubuntu 24.04 | 1.24.2 | yes | yes | no | no | no | no | no | yes | yes | yes | yes |
//! | Fedora Workstation 41 | 1.24.13 | yes | yes | yes (free) | yes (free) | yes | yes | yes | yes | yes | yes | yes |
//! | Fedora KDE 41 | 1.24.13 | yes | yes | yes (free) | yes (free) | yes | yes | yes | yes | yes | yes | yes |
//!
//! Fedora's packages are `gstreamer1-plugins-base`, `-good`, `-bad-free`, `-ugly-free`,
//! `gstreamer1-plugin-libav` and `gstreamer1-plugin-openh264`. Its libav build has no H.264, so
//! MP4 plays through openh264 (from Fedora's Cisco repository, on by default) with libav
//! decoding the AAC. On Ubuntu and Kubuntu the default set has no libav, so an MP4 shows the
//! card with the apt line of `hint.rs` until `gstreamer1.0-libav` is installed. Hardware
//! decoders and sound output were not tried.

use std::cell::RefCell;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Result, anyhow, bail};
use gpui::{AnyElement, RenderImage};

use super::Status;
use super::gst::{self, BusEvent, Gst, Object, Sample};
use super::hint::{self, Missing};
use super::transport::{Event, Failure, Phase, Transport};

/// A video frame GPUI paints: decoded BGRA pixels.
pub type Frame = Arc<RenderImage>;

/// The element that paints `frame` fitted into its parent with the aspect ratio kept.
pub fn frame_element(frame: Frame) -> AnyElement {
    use gpui::{IntoElement as _, ObjectFit, Styled as _, StyledImage as _, img};
    img(frame)
        .object_fit(ObjectFit::Contain)
        .size_full()
        .into_any_element()
}

/// The frame's pixels as RGBA rows with their size, for captures.
pub fn frame_rgba(frame: &Frame) -> Option<(u32, u32, Vec<u8>)> {
    let size = frame.size(0);
    let bgra = frame.as_bytes(0)?;
    let mut rgba = bgra.to_vec();
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    Some((size.width.0 as u32, size.height.0 as u32, rgba))
}

/// The text of `/etc/os-release`, empty when the system has none.
fn os_release() -> String {
    ["/etc/os-release", "/usr/lib/os-release"]
        .iter()
        .find_map(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default()
}

/// The card's line for a file that failed.
fn failure_message(failure: &Failure) -> String {
    if failure.missing {
        hint::install_hint(Missing::Plugin, &os_release())
    } else {
        format!("GStreamer can't play this file: {}", failure.text)
    }
}

/// Where the sound goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AudioSink {
    /// `autoaudiosink`, through `playbin`'s own choice.
    Default,
    /// `fakesink`, for a machine without a sound card.
    Fake,
}

impl AudioSink {
    fn from_env() -> Self {
        match std::env::var("MARGIN_AUDIO_SINK").as_deref() {
            Ok("fake") => Self::Fake,
            _ => Self::Default,
        }
    }
}

struct Inner {
    transport: Transport,
    muted: bool,
    size: Option<(f32, f32)>,
    /// The frame the pipeline prerolled with, not shown yet.
    pending: Option<Sample>,
    /// The frame last shown. Holding it keeps its buffer alive, so a buffer address identifies it.
    last: Option<Sample>,
    /// A seek happened while paused and its frame is still to come.
    want_preroll: bool,
}

/// The player the media view drives. Use it on one thread.
pub struct Player {
    // Dropped first: samples hold buffers of the pipeline.
    inner: RefCell<Inner>,
    gst: &'static Gst,
    sink: Option<Object>,
    bus: Object,
    pipeline: Object,
}

impl Player {
    pub fn open(path: &Path, video: bool) -> Result<Self> {
        Self::open_with(path, video, AudioSink::from_env())
    }

    fn open_with(path: &Path, video: bool, audio: AudioSink) -> Result<Self> {
        let gst = match gst::load() {
            Ok(gst) => gst,
            Err(error) => {
                log::warn!("GStreamer is not available: {error}");
                bail!(hint::install_hint(Missing::Library, &os_release()));
            }
        };
        let Some(pipeline) = gst.make("playbin") else {
            log::warn!("GStreamer has no playbin: its base plugins are not installed");
            bail!(hint::install_hint(Missing::Library, &os_release()));
        };
        let path = std::path::absolute(path)?;
        let uri = gst.file_uri(&path).map_err(|e| anyhow!("{e}"))?;
        gst.set_str(&pipeline, "uri", &uri);
        // Keep playbin's own flags (software volume, which makes mute work with any sink), but
        // give audio files no video window and video files no subtitles.
        let default = gst
            .get_uint(&pipeline, "flags")
            .filter(|flags| *flags != 0)
            .unwrap_or(gst::PLAY_FLAG_VIDEO | gst::PLAY_FLAG_AUDIO);
        let flags = if video {
            default & !gst::PLAY_FLAG_TEXT
        } else {
            default & !(gst::PLAY_FLAG_VIDEO | gst::PLAY_FLAG_TEXT)
        };
        gst.set_uint(&pipeline, "flags", flags);
        let mut sink = None;
        if video {
            let appsink = gst
                .make("appsink")
                .ok_or_else(|| anyhow!(hint::install_hint(Missing::Library, &os_release())))?;
            gst.set_caps(&appsink, "video/x-raw,format=BGRA");
            gst.set_uint(&appsink, "max-buffers", 1);
            gst.set_bool(&appsink, "drop", true);
            gst.set_bool(&appsink, "sync", true);
            gst.set_object(&pipeline, "video-sink", &appsink);
            sink = Some(appsink);
        }
        if audio == AudioSink::Fake
            && let Some(fake) = gst.make("fakesink")
        {
            gst.set_bool(&fake, "sync", true);
            gst.set_object(&pipeline, "audio-sink", &fake);
        }
        let bus = gst
            .bus(&pipeline)
            .ok_or_else(|| anyhow!("GStreamer gave the player no bus"))?;
        // Paused: the pipeline prerolls, which reads the file and shows the first frame.
        if gst.set_state(&pipeline, gst::STATE_PAUSED) == gst::STATE_CHANGE_FAILURE {
            // The bus has the reason; `status` reads it.
            log::warn!("GStreamer would not start {}", path.display());
        }
        Ok(Self {
            inner: RefCell::new(Inner {
                transport: Transport::new(video),
                muted: false,
                size: None,
                pending: None,
                last: None,
                want_preroll: false,
            }),
            gst,
            sink,
            bus,
            pipeline,
        })
    }

    /// Reads the bus and the pipeline's state into the state machine.
    fn poll(&self) {
        let gst = self.gst;
        let mut inner = self.inner.borrow_mut();
        // The state before the bus: an error that fails the state change is on the bus by then.
        let change =
            (*inner.transport.phase() == Phase::Loading).then(|| gst.state_change(&self.pipeline));
        // In the order they were posted: a missing plugin comes before the error it causes.
        while let Some(message) = gst.pop(&self.bus, gst::MESSAGE_PLAYER) {
            match message.event() {
                BusEvent::MissingPlugin => {
                    log::warn!("GStreamer asked for a plugin this machine does not have");
                    inner.transport.apply(Event::MissingPlugin);
                }
                BusEvent::Error(error) => {
                    let failure = match error {
                        Some(error) => {
                            log::warn!(
                                "GStreamer error {}/{}: {}",
                                error.domain,
                                error.code,
                                error.text
                            );
                            Failure {
                                missing: error.is_missing_plugin(),
                                text: error.text,
                            }
                        }
                        None => Failure {
                            missing: false,
                            text: "unknown error".into(),
                        },
                    };
                    inner.transport.apply(Event::Error(failure));
                }
                BusEvent::EndOfStream => {
                    if inner.transport.is_playing() {
                        // The pipeline stays in PLAYING at the end; a later seek would resume it.
                        gst.set_state(&self.pipeline, gst::STATE_PAUSED);
                    }
                    inner.transport.apply(Event::EndOfStream);
                }
                BusEvent::AsyncDone => {
                    // An async-done can be on the bus while the seek just sent is still
                    // running (the runner saw one right after `seek`, with the state change
                    // still ASYNC and no position yet). Only a pipeline that has settled
                    // ends the seek; the next async-done ends it otherwise.
                    if gst.state_change(&self.pipeline) != gst::STATE_CHANGE_ASYNC {
                        inner.transport.apply(Event::SeekDone);
                    }
                }
                BusEvent::Other => {}
            }
        }
        // An async-done that came while the seek still ran was ignored above, and no second one
        // may follow: a settled pipeline ends the seek too.
        if inner.transport.is_seeking()
            && gst.state_change(&self.pipeline) == gst::STATE_CHANGE_SUCCESS
        {
            inner.transport.apply(Event::SeekDone);
        }
        if *inner.transport.phase() != Phase::Loading {
            return;
        }
        match change {
            Some(gst::STATE_CHANGE_SUCCESS | gst::STATE_CHANGE_NO_PREROLL) => {
                let video_streams = match &self.sink {
                    Some(_) => gst.get_int(&self.pipeline, "n-video").unwrap_or(0) as u32,
                    None => 0,
                };
                inner.transport.apply(Event::Prerolled { video_streams });
                if let Phase::Failed(failure) = inner.transport.phase() {
                    log::warn!(
                        "GStreamer error: {} (missing plugin: {})",
                        failure.text,
                        failure.missing
                    );
                }
                if *inner.transport.phase() == Phase::Ready
                    && let Some(sink) = &self.sink
                {
                    inner.pending = gst.pull_sample(sink, true);
                    inner.size = inner
                        .pending
                        .as_ref()
                        .and_then(Sample::size)
                        .map(|(w, h)| (w as f32, h as f32));
                }
                if *inner.transport.phase() == Phase::Ready {
                    log::info!(
                        "GStreamer {}.{}.{} opened a file: duration {:?} s, video {:?}",
                        gst.version.0,
                        gst.version.1,
                        gst.version.2,
                        gst.duration_seconds(&self.pipeline),
                        inner.size,
                    );
                }
            }
            Some(gst::STATE_CHANGE_FAILURE) => {
                // The error message may still be on its way; the next poll reads it first.
                if inner.transport.phase() == &Phase::Loading {
                    inner.transport.apply(Event::Error(Failure {
                        missing: false,
                        text: "the file did not open".into(),
                    }));
                }
            }
            _ => {}
        }
    }

    pub fn status(&self) -> Status {
        self.poll();
        match self.inner.borrow().transport.phase() {
            Phase::Loading => Status::Loading,
            Phase::Ready => Status::Ready,
            Phase::Failed(failure) => Status::Failed(failure_message(failure)),
        }
    }

    /// The length in seconds, once known.
    pub fn duration(&self) -> Option<f64> {
        self.gst.duration_seconds(&self.pipeline)
    }

    /// The play position in seconds.
    pub fn position(&self) -> f64 {
        self.poll();
        self.inner
            .borrow()
            .transport
            .shown_position(self.gst.position_seconds(&self.pipeline), self.duration())
    }

    /// Whether the player is playing or waiting to play.
    pub fn is_playing(&self) -> bool {
        self.poll();
        self.inner.borrow().transport.is_playing()
    }

    /// Whether frames are moving now: playing, not waiting for data.
    pub fn is_rolling(&self) -> bool {
        self.is_playing() && self.gst.state_change(&self.pipeline) == gst::STATE_CHANGE_SUCCESS
    }

    pub fn play(&self) {
        self.poll();
        // At the end, play starts over.
        if self.inner.borrow().transport.is_ended() {
            self.seek(0.);
        }
        let mut inner = self.inner.borrow_mut();
        if *inner.transport.phase() == Phase::Ready {
            inner.transport.apply(Event::Play);
            self.gst.set_state(&self.pipeline, gst::STATE_PLAYING);
        }
    }

    pub fn pause(&self) {
        self.inner.borrow_mut().transport.apply(Event::Pause);
        self.gst.set_state(&self.pipeline, gst::STATE_PAUSED);
    }

    pub fn seek(&self, seconds: f64) {
        // Read an async-done of an earlier seek first, so it cannot clear this target.
        self.poll();
        let mut inner = self.inner.borrow_mut();
        if *inner.transport.phase() != Phase::Ready {
            return;
        }
        let seconds = match self.duration() {
            Some(duration) => seconds.min(duration),
            None => seconds,
        };
        if self.gst.seek_seconds(&self.pipeline, seconds) {
            inner.transport.apply(Event::Seeked { to: seconds });
            inner.want_preroll = true;
        }
    }

    pub fn is_muted(&self) -> bool {
        self.inner.borrow().muted
    }

    pub fn set_muted(&self, muted: bool) {
        self.inner.borrow_mut().muted = muted;
        self.gst.set_bool(&self.pipeline, "mute", muted);
    }

    /// The video's natural size in pixels, once known.
    pub fn video_size(&self) -> Option<(f32, f32)> {
        self.inner.borrow().size
    }

    /// The frame for the current play position, when the sink has a new one.
    pub fn new_frame(&self) -> Option<Frame> {
        let sink = self.sink.as_ref()?;
        let mut inner = self.inner.borrow_mut();
        if *inner.transport.phase() != Phase::Ready {
            return None;
        }
        let playing = inner.transport.is_playing();
        let sample = if let Some(sample) = inner.pending.take() {
            sample
        } else if playing {
            self.gst.pull_sample(sink, false)?
        } else if inner.want_preroll {
            // Paused after a seek: the new preroll frame, once it differs from the one shown.
            let sample = self.gst.pull_sample(sink, true)?;
            if inner
                .last
                .as_ref()
                .is_some_and(|last| last.buffer_id() == sample.buffer_id())
            {
                return None;
            }
            sample
        } else {
            return None;
        };
        if !playing {
            inner.want_preroll = false;
        }
        let picture = sample.picture()?;
        inner.size = Some((picture.width as f32, picture.height as f32));
        inner.last = Some(sample);
        let image = image::RgbaImage::from_raw(picture.width, picture.height, picture.bgra)?;
        Some(Arc::new(RenderImage::new(vec![image::Frame::new(image)])))
    }

    /// Stops playback and lets go of the file.
    pub fn stop(&self) {
        let mut inner = self.inner.borrow_mut();
        inner.transport.apply(Event::Pause);
        inner.pending = None;
        inner.last = None;
        self.gst.set_state(&self.pipeline, gst::STATE_NULL);
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}

/// HEIC and other pictures GPUI cannot read need a decoder Linux does not have.
pub fn image_upright_tiff(_path: &Path) -> Result<Vec<u8>> {
    Err(anyhow!("Margin cannot decode this picture format on Linux"))
}

/// Held bytes of a picture that needs a conversion Linux cannot do. JPEG never reaches this
/// function: `held_converted` in `preview/image.rs` passes JPEG bytes to GPUI as they are.
pub fn image_upright_tiff_from_bytes(_bytes: &[u8]) -> Result<Vec<u8>> {
    Err(anyhow!("Margin cannot decode this picture format on Linux"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// Waits until `done` is true, at most `seconds`.
    fn wait(seconds: u64, mut done: impl FnMut() -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(seconds);
        while Instant::now() < end {
            if done() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        done()
    }

    /// Whether GStreamer loads here. A machine without it skips these tests.
    fn gstreamer() -> Option<&'static Gst> {
        match gst::load() {
            Ok(gst) => Some(gst),
            Err(error) => {
                eprintln!("skipped: {error}");
                None
            }
        }
    }

    /// A 16-bit mono WAV of a 440 Hz tone, `seconds` long.
    fn write_wav(path: &Path, seconds: u32) {
        let rate = 8000u32;
        let samples = rate * seconds;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + samples * 2).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&rate.to_le_bytes());
        bytes.extend_from_slice(&(rate * 2).to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&(samples * 2).to_le_bytes());
        for n in 0..samples {
            let t = n as f32 / rate as f32;
            let v = ((t * 440. * std::f32::consts::TAU).sin() * 8000.) as i16;
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        std::fs::write(path, bytes).expect("write wav");
    }

    #[test]
    fn a_wav_opens_plays_seeks_and_mutes() {
        if gstreamer().is_none() {
            return;
        }
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("tone.wav");
        write_wav(&path, 4);
        let player = Player::open_with(&path, false, AudioSink::Fake).expect("open");
        assert!(
            wait(10, || player.status() == Status::Ready),
            "{:?}",
            player.status()
        );
        let duration = player.duration().expect("duration");
        assert!((duration - 4.).abs() < 0.1, "duration {duration}");
        assert_eq!(player.video_size(), None);
        assert!(!player.is_playing());

        player.play();
        assert!(player.is_playing());
        assert!(
            wait(5, || player.position() > 0.1),
            "position {}",
            player.position()
        );
        player.pause();
        assert!(!player.is_playing());

        player.seek(2.);
        assert!(
            wait(5, || (player.position() - 2.).abs() < 0.2),
            "position {}",
            player.position()
        );
        // A flushing seek is asynchronous: the next call already shows the target.
        player.seek(2.);
        let shown = player.position();
        assert!(
            (shown - 2.).abs() < 0.01,
            "position {shown} right after a seek"
        );
        player.play();
        assert!(
            wait(5, || player.position() > 2.3),
            "position {}",
            player.position()
        );
        player.pause();

        assert!(!player.is_muted());
        player.set_muted(true);
        assert!(player.is_muted());
        player.set_muted(false);
        assert!(!player.is_muted());
    }

    #[test]
    fn playing_to_the_end_stops_and_play_starts_over() {
        if gstreamer().is_none() {
            return;
        }
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("short.wav");
        write_wav(&path, 1);
        let player = Player::open_with(&path, false, AudioSink::Fake).expect("open");
        assert!(wait(10, || player.status() == Status::Ready));
        player.play();
        assert!(wait(10, || !player.is_playing()), "never reached the end");
        assert!(player.position() > 0.9, "position {}", player.position());
        player.play();
        assert!(player.is_playing());
        assert!(player.position() < 0.9, "position {}", player.position());
    }

    #[test]
    fn a_file_of_no_known_type_fails_without_a_package_hint() {
        if gstreamer().is_none() {
            return;
        }
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("noise.mp3");
        std::fs::write(&path, vec![0x5a; 4096]).expect("write");
        let player = Player::open_with(&path, false, AudioSink::Fake).expect("open");
        let mut status = Status::Loading;
        assert!(
            wait(10, || {
                status = player.status();
                matches!(status, Status::Failed(_))
            }),
            "{status:?}"
        );
        let Status::Failed(message) = status else {
            return;
        };
        assert!(
            message.starts_with("GStreamer can't play this file"),
            "{message}"
        );
        assert!(!message.contains("sudo"), "{message}");
    }

    /// Writes a 1 second Theora video of test frames, which the base plugins decode.
    fn write_video(gst: &'static Gst, path: &Path) -> bool {
        let description = format!(
            "videotestsrc num-buffers=25 ! video/x-raw,width=64,height=48,framerate=25/1 ! theoraenc ! oggmux ! filesink location={}",
            path.display()
        );
        let Ok(pipeline) = gst.parse_launch(&description) else {
            eprintln!("skipped: no theora encoder");
            return false;
        };
        let Some(bus) = gst.bus(&pipeline) else {
            return false;
        };
        gst.set_state(&pipeline, gst::STATE_PLAYING);
        let done = gst
            .pop_timed(&bus, 20, gst::MESSAGE_EOS | gst::MESSAGE_ERROR)
            .is_some();
        gst.set_state(&pipeline, gst::STATE_NULL);
        done && path.metadata().is_ok_and(|m| m.len() > 0)
    }

    #[test]
    fn a_video_reports_its_size_and_shows_frames() {
        let Some(gst) = gstreamer() else { return };
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("clip.ogv");
        if !write_video(gst, &path) {
            return;
        }
        let player = Player::open_with(&path, true, AudioSink::Fake).expect("open");
        assert!(
            wait(10, || player.status() == Status::Ready),
            "{:?}",
            player.status()
        );
        assert_eq!(player.video_size(), Some((64., 48.)));
        let duration = player.duration().expect("duration");
        assert!((duration - 1.).abs() < 0.2, "duration {duration}");

        // The first frame is the preroll one.
        let frame = player.new_frame().expect("first frame");
        let (w, h, rgba) = frame_rgba(&frame).expect("pixels");
        assert_eq!((w, h), (64, 48));
        assert_eq!(rgba.len(), 64 * 48 * 4);
        assert!(player.new_frame().is_none(), "no second frame while paused");

        // A seek while paused brings the frame at the new position.
        player.seek(0.5);
        let mut frame = None;
        assert!(wait(5, || {
            frame = player.new_frame();
            frame.is_some()
        }));
        assert!(player.position() > 0.3, "position {}", player.position());

        // Playing delivers frames.
        player.play();
        assert!(wait(5, || player.new_frame().is_some()));
    }

    #[test]
    fn a_missing_file_fails() {
        if gstreamer().is_none() {
            return;
        }
        let player = Player::open_with(Path::new("/nonexistent/none.mp4"), true, AudioSink::Fake)
            .expect("open");
        assert!(wait(10, || matches!(player.status(), Status::Failed(_))));
    }
}
