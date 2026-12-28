//! H.264 and HEVC decoding through a GStreamer decoder element.
//!
//! One pipeline per decoder, `appsrc ! <element> ! videoconvert ! appsink`, started on the first
//! sample. FilmCraft's presentation time rides through as the buffer timestamp (see
//! [`crate::gst_caps::gst_time`]), so pictures come back with the time of the sample they decode,
//! in presentation order, whatever the element reorders. `flush` and `reset` drop the pipeline and
//! the next sample starts a new one: a pipeline that has seen the end of its stream cannot take
//! more, and a new one starts from a clean state after a seek.

use std::collections::VecDeque;
use std::time::Duration;

use filmcraft_codecs::hw::{NalCodec, NalStreamInfo, StreamInfo};
use filmcraft_codecs::{CodecError, DecodedFrame, Result, VideoDecoder};
use filmcraft_isobmff::{CodecConfig, SampleEntry};

use super::{Gst, Pipeline, Sample, load};
use crate::gst_caps::{self, Input, VideoCodec};
use crate::gst_frame::{self, RAW_CAPS, Raw};

/// How long `decode` waits for a picture when the decoder has held too many samples.
const STALL: Duration = Duration::from_millis(500);
/// How long `flush` waits for each remaining picture.
const DRAIN: Duration = Duration::from_secs(5);
/// Samples held beyond the stream's reorder depth before `decode` waits for a picture: the
/// decoder's own threads hold a few more.
const SLACK: usize = 8;

/// A decoder over one GStreamer element.
pub struct GstVideoDecoder {
    gst: &'static Gst,
    element: &'static str,
    codec: VideoCodec,
    info: NalStreamInfo,
    /// The `avcC` or `hvcC` payload.
    record: Vec<u8>,
    input: Input,
    pipe: Option<Pipeline>,
    /// Presentation times of samples given to the pipeline whose pictures have not come out.
    pending: VecDeque<i64>,
    /// An Annex B pipeline has been given the parameter sets since it started.
    sent_params: bool,
    name: String,
}

impl GstVideoDecoder {
    /// A decoder with `element` for the stream `entry` describes.
    pub fn new(
        gst: &'static Gst,
        element: &'static str,
        entry: &SampleEntry,
        info: NalStreamInfo,
    ) -> std::result::Result<Self, String> {
        let (codec, record) = match (&entry.codec, info.codec) {
            (CodecConfig::Avc(a), NalCodec::H264) => (VideoCodec::H264, a.to_bytes()),
            (CodecConfig::Hevc(c), NalCodec::Hevc) => (VideoCodec::Hevc, c.to_bytes()),
            _ => return Err("not an H.264 or HEVC stream".into()),
        };
        // libde265 decodes 8-bit Main only; given Main 10 it fails or draws garbage
        if element == "libde265dec" && gst_caps::h265_profile(&record) != Some("main") {
            return Err("libde265dec decodes HEVC Main only, not Main 10 or other profiles".into());
        }
        let mut decoder = Self {
            gst,
            element,
            codec,
            info,
            record,
            input: gst_caps::video_input(element),
            pipe: None,
            pending: VecDeque::new(),
            sent_params: false,
            name: format!("GStreamer {element}"),
        };
        // start now, so a pipeline GStreamer cannot build is a decline and not a failed frame
        decoder.start()?;
        Ok(decoder)
    }

    fn start(&mut self) -> std::result::Result<(), String> {
        let caps = gst_caps::video_caps(self.codec, self.input, &self.record);
        let pipe = Pipeline::start(
            self.gst,
            &gst_caps::video_pipeline(self.element),
            &caps,
            Some(RAW_CAPS),
        )?;
        self.pipe = Some(pipe);
        self.pending.clear();
        self.sent_params = false;
        Ok(())
    }

    /// The sample as the element wants it.
    fn input_bytes(&mut self, sample: &[u8]) -> Result<Vec<u8>> {
        match self.input {
            Input::Packetized => Ok(sample.to_vec()),
            Input::ByteStream => {
                let prefix = if self.sent_params {
                    &[][..]
                } else {
                    &self.info.parameter_sets[..]
                };
                let bytes = gst_caps::to_annex_b(sample, self.info.length_size, prefix)
                    .map_err(CodecError::Decode)?;
                self.sent_params = true;
                Ok(bytes)
            }
        }
    }

    /// One picture from a sample the pipeline gave out.
    fn frame(&self, sample: &Sample) -> Result<DecodedFrame> {
        let caps = sample.caps();
        let raw = Raw::from_name(&caps.format).ok_or_else(|| {
            CodecError::Decode(format!("{} gave {} pictures", self.name, caps.format))
        })?;
        let (w, h) = (caps.width as usize, caps.height as usize);
        let layout = match sample.planes() {
            Some(meta) => gst_frame::Layout {
                offsets: meta.offsets,
                strides: meta.strides,
            },
            None => gst_frame::default_layout(raw, w, h),
        };
        let frame = sample
            .with_bytes(|data| {
                gst_frame::to_frame(
                    raw,
                    data,
                    &layout,
                    caps.width,
                    caps.height,
                    self.info.color,
                    self.info.par,
                )
            })
            .ok_or_else(|| CodecError::Decode("a decoded picture cannot be read".into()))?
            .map_err(|e| CodecError::Decode(format!("{}: {e}", self.name)))?;
        let pts = gst_caps::pts_of(sample.pts());
        Ok(DecodedFrame {
            pts,
            frame,
            draft: false,
        })
    }

    /// Takes the pictures that are ready, waiting up to `wait` for the first.
    fn take(&mut self, mut wait: Duration, out: &mut Vec<DecodedFrame>) -> Result<()> {
        loop {
            let Some(pipe) = self.pipe.as_ref() else {
                return Ok(());
            };
            let Some(sample) = pipe.pull(wait) else {
                return Ok(());
            };
            wait = Duration::ZERO;
            let picture = self.frame(&sample)?;
            if let Some(at) = self.pending.iter().position(|p| *p == picture.pts) {
                self.pending.remove(at);
            }
            out.push(picture);
        }
    }

    fn failure(&self, why: String) -> CodecError {
        let said = self.pipe.as_ref().and_then(Pipeline::error).unwrap_or(why);
        CodecError::Decode(format!("{}: {said}", self.name))
    }
}

impl VideoDecoder for GstVideoDecoder {
    fn decode(&mut self, sample: &[u8], pts: i64) -> Result<Vec<DecodedFrame>> {
        if self.pipe.is_none() {
            self.start()
                .map_err(|e| CodecError::Decode(format!("{}: {e}", self.name)))?;
        }
        let bytes = self.input_bytes(sample)?;
        let pushed = match self.pipe.as_ref() {
            Some(pipe) => {
                let time = gst_caps::gst_time(pts);
                // OpenH264's decoder carries the decode time through as the picture's time
                let dts = (self.input == Input::ByteStream).then_some(time);
                pipe.push(&bytes, time, dts)
            }
            None => Err("no pipeline".into()),
        };
        if let Err(why) = pushed {
            let error = self.failure(why);
            self.pipe = None;
            return Err(error);
        }
        self.pending.push_back(pts);
        let mut out = Vec::new();
        self.take(Duration::ZERO, &mut out)?;
        // a decoder that holds more samples than any reordering needs is dropping them (a sample
        // it could not decode): wait a moment for a picture, then stop expecting the oldest
        while out.is_empty() && self.pending.len() > self.info.reorder + SLACK {
            self.take(STALL, &mut out)?;
            if out.is_empty() {
                if let Some(error) = self.pipe.as_ref().and_then(Pipeline::error) {
                    self.pipe = None;
                    return Err(CodecError::Decode(format!("{}: {error}", self.name)));
                }
                self.pending.pop_front();
            }
        }
        Ok(out)
    }

    fn flush(&mut self) -> Vec<DecodedFrame> {
        let mut out = Vec::new();
        if let Some(pipe) = self.pipe.as_ref() {
            pipe.end_of_stream();
        }
        while self
            .pipe
            .as_ref()
            .is_some_and(|p| !p.is_eos() || self.pending_any())
        {
            let before = out.len();
            if self.take(DRAIN, &mut out).is_err() || out.len() == before {
                break;
            }
        }
        self.pipe = None;
        self.pending.clear();
        out
    }

    fn reset(&mut self) {
        self.pipe = None;
        self.pending.clear();
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn is_random_access(&self, sample: &[u8]) -> Option<bool> {
        self.info.is_random_access(sample)
    }

    fn is_disposable(&self, sample: &[u8]) -> bool {
        self.info.is_disposable(sample)
    }
}

impl GstVideoDecoder {
    fn pending_any(&self) -> bool {
        !self.pending.is_empty()
    }
}

/// The fallback `filmcraft_platform` continues with when VA-API or NVDEC fails mid-stream.
pub fn fallback(entry: &SampleEntry, info: &StreamInfo) -> Result<Box<dyn VideoDecoder>> {
    let StreamInfo::Nal(info) = info else {
        return Err(CodecError::Unsupported(
            "not an H.264 or HEVC stream".into(),
        ));
    };
    open(entry, info.clone())
}

/// The decoder factory registered with FilmCraft. It does not look at the hardware decoding
/// setting: that setting is for VA-API and NVDEC, which sit in front of this one.
pub fn factory(entry: &SampleEntry) -> Option<Result<Box<dyn VideoDecoder>>> {
    let info = NalStreamInfo::from_entry(entry)?;
    Some(info.and_then(|info| open(entry, info)))
}

/// The first decoder element this machine has for the stream that starts a pipeline.
fn open(entry: &SampleEntry, info: NalStreamInfo) -> Result<Box<dyn VideoDecoder>> {
    let gst = load()
        .map_err(|why| CodecError::Unsupported(format!("GStreamer is not installed ({why})")))?;
    let codec = match info.codec {
        NalCodec::H264 => VideoCodec::H264,
        NalCodec::Hevc => VideoCodec::Hevc,
    };
    let mut why = Vec::new();
    for element in codec.decoders() {
        if !gst.has_element(element) {
            continue;
        }
        match GstVideoDecoder::new(gst, element, entry, info.clone()) {
            Ok(decoder) => {
                log::info!("{} decoder: GStreamer {element}", entry.codec.name());
                return Ok(Box::new(decoder));
            }
            Err(e) => why.push(format!("{element}: {e}")),
        }
    }
    let name = match codec {
        VideoCodec::H264 => "H.264",
        VideoCodec::Hevc => "HEVC",
    };
    Err(CodecError::Unsupported(if why.is_empty() {
        format!("no GStreamer decoder for {name} video")
    } else {
        format!(
            "no GStreamer decoder took this {name} video ({})",
            why.join("; ")
        )
    }))
}
