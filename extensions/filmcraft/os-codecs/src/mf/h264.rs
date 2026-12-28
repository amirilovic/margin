//! H.264 export through Microsoft's synchronous H.264 encoder transform (`mfh264enc.dll`).
//!
//! The encoder is asked for what the export settings say ([`crate::h264_settings`]) and takes NV12
//! pictures. It writes Annex B, which becomes length-prefixed MP4 samples, with the parameter sets
//! in the `avcC` box. Hardware encoders are asynchronous transforms and are not used here.

use filmcraft_export::{
    EncodedPacket, EncoderFrame, ExportError, ExportSettings, Format, Result, VideoEncoder,
};
use filmcraft_isobmff::{AvcConfig, SampleEntry};
use filmcraft_time::FrameRate;
use windows::Win32::Media::MediaFoundation::{
    IMFTransform, MF_LOW_LATENCY, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAX_KEYFRAME_SPACING, MF_MT_MPEG_SEQUENCE_HEADER,
    MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MFMediaType_Video,
    MFSampleExtension_DecodeTimestamp, MFT_CATEGORY_VIDEO_ENCODER, MFT_MESSAGE_COMMAND_DRAIN,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_END_OF_STREAM,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFVideoFormat_H264, MFVideoFormat_NV12,
    MFVideoInterlace_Progressive,
};

use super::{Api, Output, api, blob, ensure_com, next_output, offer, sample_bytes, set_major};
use crate::mf_video::{self, H264Settings};

fn pack(high: u32, low: u32) -> u64 {
    (u64::from(high) << 32) | u64::from(low)
}

/// An H.264 encoder over Microsoft's encoder transform.
pub struct MfAvcEncoder {
    transform: IMFTransform,
    api: &'static Api,
    settings: H264Settings,
    sps: Vec<Vec<u8>>,
    pps: Vec<Vec<u8>>,
    /// Pictures given to the encoder.
    fed: u64,
    /// The largest `pts - dts` seen, in frames: the delay B-frames cause, which is the edit list's
    /// media start.
    delay_frames: i64,
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
}

// SAFETY: the transform is a free-threaded COM object, and an encoder is used from one thread at a
// time (every use takes `&mut self` of its owner).
unsafe impl Send for MfAvcEncoder {}

impl MfAvcEncoder {
    /// An encoder for `settings`, or why Windows has none that takes them.
    pub fn new(settings: H264Settings) -> std::result::Result<Self, String> {
        ensure_com()?;
        let api = api()?;
        let (transform, name) = api.first_transform(
            MFT_CATEGORY_VIDEO_ENCODER,
            None,
            Some((MFMediaType_Video, MFVideoFormat_H264)),
            "H.264 encoder",
        )?;
        // SAFETY: plain COM calls on live interfaces. The low-latency attribute is a hint: the
        // encoder then writes no B-frames, and a transform without it is still used.
        unsafe {
            if let Ok(attributes) = transform.GetAttributes() {
                let _ = attributes.SetUINT32(&MF_LOW_LATENCY, 1);
            }
        }
        let s = &settings;
        // the output type first: it tells the encoder what to write, then the input follows
        let out = api.media_type()?;
        set_major(&out, true)?;
        // SAFETY: plain COM calls on live interfaces.
        unsafe {
            out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
                .map_err(|e| e.to_string())?;
            out.SetUINT64(&MF_MT_FRAME_SIZE, pack(s.width, s.height))
                .map_err(|e| e.to_string())?;
            out.SetUINT64(&MF_MT_FRAME_RATE, pack(s.fps.0, s.fps.1))
                .map_err(|e| e.to_string())?;
            out.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))
                .map_err(|e| e.to_string())?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, s.bitrate_bps)
                .map_err(|e| e.to_string())?;
            out.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
                .map_err(|e| e.to_string())?;
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, s.profile)
                .map_err(|e| e.to_string())?;
            out.SetUINT32(&MF_MT_MAX_KEYFRAME_SPACING, s.keyframe_interval)
                .map_err(|e| e.to_string())?;
            transform.SetOutputType(0, &out, 0).map_err(|e| {
                format!(
                    "{name} refused {}x{} H.264 at {} kbps: {e}",
                    s.width,
                    s.height,
                    s.bitrate_bps / 1000
                )
            })?;
        }
        let input = api.media_type()?;
        set_major(&input, true)?;
        // SAFETY: plain COM calls on live interfaces.
        unsafe {
            input
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)
                .map_err(|e| e.to_string())?;
            input
                .SetUINT64(&MF_MT_FRAME_SIZE, pack(s.width, s.height))
                .map_err(|e| e.to_string())?;
            input
                .SetUINT64(&MF_MT_FRAME_RATE, pack(s.fps.0, s.fps.1))
                .map_err(|e| e.to_string())?;
            input
                .SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))
                .map_err(|e| e.to_string())?;
            input
                .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
                .map_err(|e| e.to_string())?;
            transform
                .SetInputType(0, &input, 0)
                .map_err(|e| format!("{name} refused NV12 input: {e}"))?;
            transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                .map_err(|e| format!("cannot start streaming: {e}"))?;
            transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                .map_err(|e| format!("cannot start the stream: {e}"))?;
        }
        // SAFETY: plain COM call on a live interface.
        let current = unsafe { transform.GetOutputCurrentType(0) }.ok();
        let (sps, pps) = current
            .as_ref()
            .and_then(|t| blob(t, &MF_MT_MPEG_SEQUENCE_HEADER))
            .map(|header| mf_video::parameter_sets(&header))
            .unwrap_or_default();
        Ok(Self {
            transform,
            api,
            settings,
            sps,
            pps,
            fed: 0,
            delay_frames: 0,
            y: Vec::new(),
            u: Vec::new(),
            v: Vec::new(),
        })
    }

    /// Takes every access unit the encoder has ready, as MP4 packets.
    fn collect(&mut self, packets: &mut Vec<EncodedPacket>) -> std::result::Result<(), String> {
        for _ in 0..4096 {
            match next_output(self.api, &self.transform)? {
                Output::NeedInput => return Ok(()),
                Output::FormatChanged => {}
                Output::Sample(sample) => {
                    let bytes = sample_bytes(&sample)?;
                    let unit = mf_video::to_sample(&bytes)?;
                    if self.sps.is_empty() && !unit.sps.is_empty() {
                        self.sps = unit.sps.clone();
                        self.pps = unit.pps.clone();
                    }
                    if unit.data.is_empty() {
                        continue;
                    }
                    // pts is the sample time; dts is the decode time when the encoder reorders
                    // pictures, else the same
                    // SAFETY: plain COM calls on a live interface.
                    let (pts, dts) = unsafe {
                        let pts = sample.GetSampleTime().unwrap_or(0);
                        let dts = sample
                            .GetUINT64(&MFSampleExtension_DecodeTimestamp)
                            .map_or(pts, |d| d as i64);
                        (pts, dts)
                    };
                    let frame = mf_video::frame_duration(self.settings.fps).max(1);
                    let offset = (pts - dts) / frame;
                    self.delay_frames = self.delay_frames.max(offset);
                    packets.push(EncodedPacket {
                        data: unit.data,
                        key: unit.key,
                        duration: self.settings.fps.1,
                        composition_offset: i32::try_from(offset * i64::from(self.settings.fps.1))
                            .unwrap_or(0),
                    });
                }
            }
        }
        Err("the H.264 encoder keeps producing output".into())
    }

    fn encode_frame(
        &mut self,
        f: &EncoderFrame,
    ) -> std::result::Result<Vec<EncodedPacket>, String> {
        ensure_com()?;
        let s = &self.settings;
        if f.width != s.width || f.height != s.height {
            return Err(format!(
                "a {}x{} picture for a {}x{} encoder",
                f.width, f.height, s.width, s.height
            ));
        }
        let (w, h) = (s.width as usize, s.height as usize);
        filmcraft_export::rgba_to_yuv420_8(f.rgba, w, h, &mut self.y, &mut self.u, &mut self.v);
        let nv12 = mf_video::pack_nv12(&self.y, &self.u, &self.v, w, h)?;
        let time = mf_video::sample_time(self.fed, self.settings.fps);
        let sample =
            self.api
                .input_sample(&nv12, time, mf_video::frame_duration(self.settings.fps))?;
        self.fed += 1;
        let mut packets = Vec::new();
        for attempt in 0..2 {
            if offer(&self.transform, &sample)? {
                break;
            }
            self.collect(&mut packets)?;
            if attempt == 1 {
                return Err("the H.264 encoder does not accept input".into());
            }
        }
        self.collect(&mut packets)?;
        Ok(packets)
    }
}

impl Drop for MfAvcEncoder {
    fn drop(&mut self) {
        let _ = ensure_com();
    }
}

impl VideoEncoder for MfAvcEncoder {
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
                "the Media Foundation H.264 encoder does not take HDR pictures".into(),
            ));
        }
        self.encode_frame(frame)
            .map_err(|e| ExportError::Encode(format!("Media Foundation H.264: {e}")))
    }

    fn flush(&mut self) -> Result<Vec<EncodedPacket>> {
        let mut drain = || -> std::result::Result<Vec<EncodedPacket>, String> {
            ensure_com()?;
            // SAFETY: plain COM calls on a live interface.
            unsafe {
                self.transform
                    .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)
                    .map_err(|e| format!("cannot end the stream: {e}"))?;
                self.transform
                    .ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)
                    .map_err(|e| format!("cannot drain the encoder: {e}"))?;
            }
            let mut packets = Vec::new();
            self.collect(&mut packets)?;
            Ok(packets)
        };
        drain().map_err(|e| ExportError::Encode(format!("Media Foundation H.264: {e}")))
    }

    fn media_start(&self) -> Option<i64> {
        // with B-frames the first decode time is `delay` frames before the first presentation time
        (self.delay_frames > 0).then(|| self.delay_frames * i64::from(self.settings.fps.1))
    }
}

/// The factory [`register`](crate::register) adds to FilmCraft's video encoders. It takes an H.264
/// export when Export > Hardware encoding is Auto (which is the default without FilmCraft's own
/// encoder) and the settings are ones Microsoft's encoder takes; otherwise it declines and says
/// why, so the report names the reason. It is registered before NVENC's factory, so NVENC is
/// asked first where it exists.
pub fn h264_encoder_factory(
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
        log::info!("Media Foundation H.264 encoding declined: {why}");
        filmcraft_export::note_hw_encode_declined_by("Media Foundation", why);
        None
    };
    let config = match mf_video::h264_settings(format, w, h, rate, settings) {
        Ok(c) => c,
        Err(why) => return decline(&why),
    };
    match MfAvcEncoder::new(config) {
        Ok(encoder) => Some(Ok(Box::new(encoder))),
        Err(why) => decline(&why),
    }
}
