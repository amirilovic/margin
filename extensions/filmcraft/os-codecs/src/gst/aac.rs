//! AAC through a GStreamer decoder or encoder element.
//!
//! Both are `appsrc ! element ! converter ! appsink` pipelines (see the module above). Decoding
//! takes raw access units and gives planar `f32`; encoding takes planar `f32` and gives raw access
//! units, which is what an MP4 holds.

use std::time::Duration;

use filmcraft_codecs::CodecError;
use filmcraft_codecs::audio::HostAacDecoder;
use filmcraft_export::{AudioEncoder, ExportError, ExportSettings, Format};
use filmcraft_isobmff::SampleEntry;

use super::{Gst, Pipeline, load};
use crate::gst_aac::{self, EncoderPlan};
use crate::gst_caps::{self, AAC_DECODERS, AAC_ENCODERS};
use crate::mf_audio::{self, FRAME};

const SECOND: u64 = 1_000_000_000;
/// How long a decoder waits for the sound of a unit it has just been given.
const WAIT: Duration = Duration::from_millis(200);
/// How long the encoder waits for each remaining unit when the stream ends.
const DRAIN: Duration = Duration::from_secs(5);

/// An AAC decoder over one GStreamer element. Takes raw access units, gives planar `f32` in WAV
/// channel order.
pub struct GstAacDecoder {
    gst: &'static Gst,
    element: &'static str,
    caps: String,
    channels: usize,
    core_rate: u32,
    /// The rate the sound is wanted at: twice the core rate for HE-AAC with SBR.
    output_rate: u32,
    pipe: Option<Pipeline>,
    /// Units given to the pipeline, and blocks of sound it has given back, since it started.
    units_in: u64,
    blocks_out: u64,
    /// Units the element holds back: how many it had been given when its first sound came, less one.
    lag: usize,
    lag_known: bool,
    name: String,
}

impl GstAacDecoder {
    fn new(
        gst: &'static Gst,
        element: &'static str,
        asc: &[u8],
        input: &mf_audio::DecoderInput,
    ) -> Result<Self, String> {
        gst_aac::decoder_channels(element, input.channels)?;
        if input.output_rate != input.core_rate {
            gst_aac::decoder_sbr(element)?;
        }
        let mut decoder = Self {
            gst,
            element,
            caps: gst_caps::aac_caps(asc, input.channels, input.core_rate),
            channels: input.channels as usize,
            core_rate: input.core_rate,
            output_rate: input.output_rate,
            pipe: None,
            units_in: 0,
            blocks_out: 0,
            lag: 0,
            lag_known: false,
            name: format!("GStreamer {element}"),
        };
        decoder.start()?;
        Ok(decoder)
    }

    fn start(&mut self) -> Result<(), String> {
        self.pipe = Some(Pipeline::start(
            self.gst,
            &gst_caps::aac_decoder_pipeline(self.element),
            &self.caps,
            Some(gst_caps::PCM_OUT_CAPS),
        )?);
        self.units_in = 0;
        self.blocks_out = 0;
        Ok(())
    }

    /// Takes the sound that is ready, waiting up to `wait` for the first block.
    fn take(&mut self, mut wait: Duration, out: &mut [Vec<f32>]) -> Result<(), String> {
        loop {
            let Some(pipe) = self.pipe.as_ref() else {
                return Ok(());
            };
            let Some(sample) = pipe.pull(wait) else {
                return Ok(());
            };
            wait = Duration::ZERO;
            let caps = sample.caps();
            if caps.channels as usize != self.channels {
                return Err(format!(
                    "{} decodes this stream to {} channels, not {}",
                    self.name, caps.channels, self.channels
                ));
            }
            if caps.rate != self.output_rate {
                return Err(format!(
                    "{} decodes this stream at {} Hz, not {} Hz",
                    self.name, caps.rate, self.output_rate
                ));
            }
            let planar = sample
                .with_bytes(|bytes| mf_audio::float_to_planar(bytes, self.channels))
                .ok_or("a block of sound cannot be read")?;
            self.blocks_out += 1;
            if !self.lag_known {
                self.lag = self.units_in.saturating_sub(1) as usize;
                self.lag_known = true;
            }
            for (o, p) in out.iter_mut().zip(planar) {
                o.extend(p);
            }
        }
    }

    fn decode_unit(&mut self, unit: &[u8]) -> Result<Vec<Vec<f32>>, String> {
        if self.pipe.is_none() {
            self.start()?;
        }
        let time = self.units_in * (FRAME as u64) * SECOND / u64::from(self.core_rate.max(1));
        let pushed = self
            .pipe
            .as_ref()
            .map_or(Err("no pipeline".to_string()), |p| p.push(unit, time, None));
        if let Err(why) = pushed {
            let said = self.pipe.as_ref().and_then(Pipeline::error).unwrap_or(why);
            self.pipe = None;
            return Err(said);
        }
        self.units_in += 1;
        let mut out = vec![Vec::new(); self.channels];
        // one block of sound is expected for each unit past the lag
        let expected = self.units_in.saturating_sub(self.lag as u64);
        let wait = if self.blocks_out < expected || !self.lag_known {
            WAIT
        } else {
            Duration::ZERO
        };
        self.take(wait, &mut out)?;
        if let Some(error) = self.pipe.as_ref().and_then(Pipeline::error) {
            self.pipe = None;
            return Err(error);
        }
        Ok(out)
    }
}

impl HostAacDecoder for GstAacDecoder {
    fn decode(&mut self, access_unit: &[u8]) -> filmcraft_codecs::Result<Vec<Vec<f32>>> {
        self.decode_unit(access_unit)
            .map_err(|e| CodecError::Decode(format!("{}: {e}", self.name)))
    }

    fn reset(&mut self) {
        self.pipe = None;
    }

    fn lag(&self) -> usize {
        self.lag
    }
}

/// The factory registered with FilmCraft's AAC decoder hook: the first of libav's, fdk-aac's and
/// faad's elements this machine has that takes the stream.
pub fn decoder_factory(
    asc: &[u8],
    output_rate: u32,
) -> filmcraft_codecs::Result<Box<dyn HostAacDecoder>> {
    let declined = |why: String| {
        CodecError::Unsupported(format!("AAC: GStreamer declined the stream ({why})"))
    };
    let input = mf_audio::decoder_input(asc, output_rate).map_err(declined)?;
    let gst = load().map_err(|why| declined(format!("GStreamer is not installed: {why}")))?;
    let mut why = Vec::new();
    for element in AAC_DECODERS {
        if !gst.has_element(element) {
            continue;
        }
        match GstAacDecoder::new(gst, element, asc, &input) {
            Ok(decoder) => {
                log::info!("AAC decoder: GStreamer {element}");
                return Ok(Box::new(decoder));
            }
            Err(e) => why.push(format!("{element}: {e}")),
        }
    }
    Err(declined(if why.is_empty() {
        "no AAC decoder element".into()
    } else {
        why.join("; ")
    }))
}

/// An AAC-LC encoder over one GStreamer element. Takes planar `f32` in WAV channel order.
pub struct GstAacEncoder {
    plan: EncoderPlan,
    pipe: Pipeline,
    asc: Vec<u8>,
    /// Samples per channel given to `encode`.
    input_frames: u64,
    /// Access units produced so far.
    units: u64,
    name: String,
}

impl GstAacEncoder {
    fn new(gst: &'static Gst, plan: EncoderPlan) -> Result<Self, String> {
        let asc = mf_audio::lc_asc(plan.sample_rate, plan.channels)
            .ok_or("no AudioSpecificConfig for this stream")?;
        let pipe = Pipeline::start(
            gst,
            &gst_caps::aac_encoder_pipeline(plan.element, &plan.properties),
            &gst_caps::pcm_caps(plan.sample_rate, plan.channels),
            Some("audio/mpeg,mpegversion=(int)4,stream-format=(string)raw"),
        )?;
        Ok(Self {
            name: format!("GStreamer {}", plan.element),
            plan,
            pipe,
            asc,
            input_frames: 0,
            units: 0,
        })
    }

    /// Takes the units that are ready, waiting up to `wait` for the first.
    fn take(&mut self, mut wait: Duration, units: &mut Vec<Vec<u8>>) {
        while let Some(sample) = self.pipe.pull(wait) {
            wait = Duration::ZERO;
            if let Some(unit) = sample.with_bytes(<[u8]>::to_vec).filter(|u| !u.is_empty()) {
                if self.units == 0 {
                    self.check_config();
                }
                self.units += 1;
                units.push(unit);
            }
        }
    }

    /// Logs when the element's own `AudioSpecificConfig` is not the AAC-LC one the sample entry gets.
    fn check_config(&self) {
        if let Some((_, text)) = self.pipe.sink_caps_text()
            && let Some(config) = gst_caps::codec_data_from_caps(&text)
            && config != self.asc
        {
            log::warn!(
                "{} writes the AudioSpecificConfig {config:02x?}, not {:02x?}",
                self.name,
                self.asc
            );
        }
    }

    fn encode_planar(&mut self, planar: &[Vec<f32>]) -> Result<Vec<Vec<u8>>, String> {
        if planar.len() != self.plan.channels as usize {
            return Err(format!(
                "{} channels given to a {}-channel encoder",
                planar.len(),
                self.plan.channels
            ));
        }
        let n = planar.first().map_or(0, Vec::len);
        if planar.iter().any(|c| c.len() != n) {
            return Err("channels of different lengths".into());
        }
        let mut units = Vec::new();
        if n == 0 {
            return Ok(units);
        }
        let time = self.input_frames * SECOND / u64::from(self.plan.sample_rate);
        self.pipe
            .push(&gst_aac::interleave_f32(planar), time, None)
            .map_err(|why| self.pipe.error().unwrap_or(why))?;
        self.input_frames += n as u64;
        self.take(Duration::ZERO, &mut units);
        if let Some(error) = self.pipe.error() {
            return Err(error);
        }
        Ok(units)
    }

    fn finish(&mut self) -> Result<Vec<Vec<u8>>, String> {
        let before = self.units;
        // an element that drops the input left over after its last whole frame (VisualOn's does)
        // gets silence to fill it; the units past the input are cut off below
        let pad = vec![vec![0.0f32; 2 * FRAME]; self.plan.channels as usize];
        let time = self.input_frames * SECOND / u64::from(self.plan.sample_rate);
        self.pipe
            .push(&gst_aac::interleave_f32(&pad), time, None)
            .map_err(|why| self.pipe.error().unwrap_or(why))?;
        self.pipe.end_of_stream();
        let mut units = Vec::new();
        loop {
            let count = units.len();
            self.take(DRAIN, &mut units);
            if units.len() == count {
                break;
            }
        }
        if let Some(error) = self.pipe.error() {
            return Err(error);
        }
        // the element pads the last unit with silence: keep the units that hold the input
        let wanted = (u64::from(self.plan.priming) + self.input_frames).div_ceil(FRAME as u64);
        let keep = wanted.saturating_sub(before) as usize;
        self.units = before + units.len().min(keep) as u64;
        units.truncate(keep);
        Ok(units)
    }
}

impl AudioEncoder for GstAacEncoder {
    fn sample_entry(&self) -> SampleEntry {
        SampleEntry::aac(self.asc.clone(), self.plan.channels, self.plan.sample_rate)
    }

    fn encode(&mut self, planar: &[Vec<f32>]) -> filmcraft_export::Result<Vec<Vec<u8>>> {
        self.encode_planar(planar)
            .map_err(|e| ExportError::Encode(format!("{}: {e}", self.name)))
    }

    fn flush(&mut self) -> filmcraft_export::Result<Vec<Vec<u8>>> {
        Ok(self
            .flush_timed()?
            .into_iter()
            .map(|(unit, _)| unit)
            .collect())
    }

    fn flush_timed(&mut self) -> filmcraft_export::Result<Vec<(Vec<u8>, u32)>> {
        let units = self
            .finish()
            .map_err(|e| ExportError::Encode(format!("{}: {e}", self.name)))?;
        let durations = mf_audio::unit_durations(
            units.len(),
            self.plan.priming,
            self.input_frames,
            self.units,
        );
        Ok(units.into_iter().zip(durations).collect())
    }

    fn priming(&self) -> u32 {
        self.plan.priming
    }

    fn frame_size(&self) -> u32 {
        FRAME as u32
    }
}

/// The factory registered with FilmCraft's audio encoders. An AAC export no element takes is an
/// error that says so.
pub fn encoder_factory(
    _format: Format,
    sample_rate: u32,
    channels: u32,
    settings: &ExportSettings,
) -> Option<filmcraft_export::Result<Box<dyn AudioEncoder>>> {
    let kbps = settings.audio.bitrate_kbps.clamp(32, 512);
    let declined = |why: &str| {
        ExportError::Encode(mf_audio::declined_sentence(
            channels,
            sample_rate,
            kbps,
            why,
        ))
    };
    let gst = match load() {
        Ok(gst) => gst,
        Err(why) => return Some(Err(declined(&format!("GStreamer is not installed: {why}")))),
    };
    let mut why = Vec::new();
    for element in AAC_ENCODERS {
        if !gst.has_element(element) {
            continue;
        }
        let plan = match gst_aac::encoder_plan(element, sample_rate, channels, kbps * 1000) {
            Ok(plan) => plan,
            Err(e) => {
                why.push(format!("{element}: {e}"));
                continue;
            }
        };
        match GstAacEncoder::new(gst, plan) {
            Ok(encoder) => {
                log::info!("AAC encoder: GStreamer {element}");
                return Some(Ok(Box::new(encoder)));
            }
            Err(e) => why.push(format!("{element}: {e}")),
        }
    }
    Some(Err(declined(&if why.is_empty() {
        "there is no AAC encoder".to_string()
    } else {
        why.join("; ")
    })))
}
