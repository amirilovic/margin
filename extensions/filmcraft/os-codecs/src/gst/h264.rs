//! H.264 export through a GStreamer encoder element (`x264enc`, then `openh264enc`).
//!
//! `appsrc ! videoconvert ! <element> ! appsink`: I420 pictures in, an Annex B stream out, which
//! becomes length-prefixed MP4 samples with the parameter sets in the `avcC` box
//! ([`crate::mf_video::to_sample`], the same code as the Windows encoder). Neither element is asked
//! for B-frames, so the pictures come out in the order they went in.

use std::time::Duration;

use filmcraft_export::{
    EncodedPacket, EncoderFrame, ExportError, ExportSettings, Format, Result, VideoEncoder,
};
use filmcraft_isobmff::{AvcConfig, SampleEntry};
use filmcraft_time::FrameRate;

use super::{Gst, Pipeline, load};
use crate::gst_caps::{self, H264_ENCODERS};
use crate::gst_frame;
use crate::mf_video::{self, H264Settings};

const SECOND: u64 = 1_000_000_000;
const DRAIN: Duration = Duration::from_secs(10);
/// How long the first picture may take to come out.
const FIRST: Duration = Duration::from_secs(10);

/// The properties `element` takes for `settings`: bit rate, key frame interval, no B-frames.
fn properties(element: &str, s: &H264Settings) -> String {
    match element {
        "x264enc" => format!(
            "bitrate={} key-int-max={} bframes=0 rc-lookahead=0 sliced-threads=true byte-stream=true",
            (s.bitrate_bps / 1000).max(1),
            s.keyframe_interval.max(1)
        ),
        _ => format!(
            "bitrate={} gop-size={}",
            s.bitrate_bps.max(1000),
            s.keyframe_interval.max(1)
        ),
    }
}

/// The caps of the encoder's input: I420 pictures at the export's size and rate.
fn input_caps(s: &H264Settings) -> String {
    format!(
        "video/x-raw,format=(string)I420,width=(int){},height=(int){},framerate=(fraction){}/{},pixel-aspect-ratio=(fraction)1/1,interlace-mode=(string)progressive",
        s.width, s.height, s.fps.0, s.fps.1
    )
}

/// An H.264 encoder over one GStreamer element.
pub struct GstAvcEncoder {
    pipe: Pipeline,
    settings: H264Settings,
    sps: Vec<Vec<u8>>,
    pps: Vec<Vec<u8>>,
    /// Pictures given to the encoder.
    fed: u64,
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
    name: String,
}

impl GstAvcEncoder {
    fn new(
        gst: &'static Gst,
        element: &'static str,
        settings: H264Settings,
    ) -> std::result::Result<Self, String> {
        let pipe = Pipeline::start(
            gst,
            &gst_caps::h264_encoder_pipeline(element, &properties(element, &settings)),
            &input_caps(&settings),
            Some("video/x-h264,stream-format=(string)byte-stream,alignment=(string)au"),
        )?;
        Ok(Self {
            pipe,
            settings,
            sps: Vec::new(),
            pps: Vec::new(),
            fed: 0,
            y: Vec::new(),
            u: Vec::new(),
            v: Vec::new(),
            name: format!("GStreamer {element}"),
        })
    }

    /// Takes the access units that are ready, waiting up to `wait` for the first.
    fn collect(
        &mut self,
        mut wait: Duration,
        packets: &mut Vec<EncodedPacket>,
    ) -> std::result::Result<(), String> {
        while let Some(sample) = self.pipe.pull(wait) {
            wait = Duration::ZERO;
            let Some(bytes) = sample.with_bytes(<[u8]>::to_vec) else {
                continue;
            };
            let unit = mf_video::to_sample(&bytes)?;
            if self.sps.is_empty() && !unit.sps.is_empty() {
                self.sps = unit.sps.clone();
                self.pps = unit.pps.clone();
            }
            if unit.data.is_empty() {
                continue;
            }
            packets.push(EncodedPacket {
                data: unit.data,
                key: unit.key,
                duration: self.settings.fps.1,
                composition_offset: 0,
            });
        }
        Ok(())
    }

    fn encode_frame(
        &mut self,
        f: &EncoderFrame,
    ) -> std::result::Result<Vec<EncodedPacket>, String> {
        let s = &self.settings;
        if f.width != s.width || f.height != s.height {
            return Err(format!(
                "a {}x{} picture for a {}x{} encoder",
                f.width, f.height, s.width, s.height
            ));
        }
        let (w, h) = (s.width as usize, s.height as usize);
        filmcraft_export::rgba_to_yuv420_8(f.rgba, w, h, &mut self.y, &mut self.u, &mut self.v);
        let picture = gst_frame::pack_i420(&self.y, &self.u, &self.v, w, h)?;
        let time = u128::from(self.fed) * u128::from(self.settings.fps.1) * u128::from(SECOND)
            / u128::from(self.settings.fps.0.max(1));
        self.pipe
            .push(&picture, u64::try_from(time).unwrap_or(u64::MAX), None)
            .map_err(|why| self.pipe.error().unwrap_or(why))?;
        self.fed += 1;
        let mut packets = Vec::new();
        // The export opens the file after the first call, and the `avcC` box needs the parameter
        // sets that only the first access unit carries. The encoders are set up to hold no pictures
        // back (no look-ahead, no B-frames, no frame threads), so the first one comes at once.
        let wait = if self.sps.is_empty() {
            FIRST
        } else {
            Duration::ZERO
        };
        self.collect(wait, &mut packets)?;
        if self.sps.is_empty() && self.fed == 1 && self.pipe.error().is_none() {
            return Err(format!(
                "the encoder gave no picture within {} s, so the file has no parameter sets",
                FIRST.as_secs()
            ));
        }
        if let Some(error) = self.pipe.error() {
            return Err(error);
        }
        Ok(packets)
    }
}

impl VideoEncoder for GstAvcEncoder {
    fn sample_entry(&self) -> SampleEntry {
        let s = &self.settings;
        // `h264_settings` declined sizes above u16::MAX
        let (w, h) = (
            u16::try_from(s.width).unwrap_or(u16::MAX),
            u16::try_from(s.height).unwrap_or(u16::MAX),
        );
        SampleEntry::avc(AvcConfig::new(self.sps.clone(), self.pps.clone(), 4), w, h)
    }

    fn timescale(&self) -> u32 {
        self.settings.fps.0
    }

    fn encode(&mut self, frame: &EncoderFrame) -> Result<Vec<EncodedPacket>> {
        if frame.hdr.is_some() {
            return Err(ExportError::Unsupported(
                "the GStreamer H.264 encoders do not take HDR pictures".into(),
            ));
        }
        self.encode_frame(frame)
            .map_err(|e| ExportError::Encode(format!("{}: {e}", self.name)))
    }

    fn flush(&mut self) -> Result<Vec<EncodedPacket>> {
        let mut drain = || -> std::result::Result<Vec<EncodedPacket>, String> {
            self.pipe.end_of_stream();
            let mut packets = Vec::new();
            loop {
                let count = packets.len();
                self.collect(DRAIN, &mut packets)?;
                if packets.len() == count {
                    break;
                }
            }
            if let Some(error) = self.pipe.error() {
                return Err(error);
            }
            Ok(packets)
        };
        drain().map_err(|e| ExportError::Encode(format!("{}: {e}", self.name)))
    }
}

/// The factory registered with FilmCraft's video encoders. It takes an H.264 export the settings of
/// which `h264_settings` accepts and declines otherwise, saying why, so the report names the reason.
/// It is registered before NVENC's factory, so NVENC is asked first where it exists.
pub fn encoder_factory(
    format: Format,
    w: u32,
    h: u32,
    rate: FrameRate,
    settings: &ExportSettings,
) -> Option<Result<Box<dyn VideoEncoder>>> {
    if format != Format::H264 {
        return None;
    }
    let decline = |why: &str| {
        log::info!("GStreamer H.264 encoding declined: {why}");
        filmcraft_export::note_hw_encode_declined_by("GStreamer", why);
        None
    };
    let config = match mf_video::h264_settings(format, w, h, rate, settings) {
        Ok(c) => c,
        Err(why) => return decline(&why),
    };
    let gst = match load() {
        Ok(gst) => gst,
        Err(why) => return decline(&format!("GStreamer is not installed: {why}")),
    };
    let mut why = Vec::new();
    for element in H264_ENCODERS {
        if !gst.has_element(element) {
            continue;
        }
        match GstAvcEncoder::new(gst, element, config.clone()) {
            Ok(encoder) => {
                log::info!("H.264 encoder: GStreamer {element}");
                return Some(Ok(Box::new(encoder)));
            }
            Err(e) => why.push(format!("{element}: {e}")),
        }
    }
    decline(&if why.is_empty() {
        "there is no H.264 encoder".to_string()
    } else {
        why.join("; ")
    })
}
