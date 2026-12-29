//! AAC through Microsoft's decoder and encoder transforms (`MSAudDecMFT.dll`, `mfAACEnc.dll`).

use filmcraft_codecs::CodecError;
use filmcraft_codecs::audio::HostAacDecoder;
use filmcraft_export::{AudioEncoder, ExportError, ExportSettings, Format};
use filmcraft_isobmff::SampleEntry;
use windows::Win32::Media::MediaFoundation::{
    IMFMediaType, IMFSample, IMFTransform, MF_E_NO_MORE_TYPES,
    MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, MF_MT_AAC_PAYLOAD_TYPE,
    MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_BLOCK_ALIGNMENT,
    MF_MT_AUDIO_CHANNEL_MASK, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_SUBTYPE, MF_MT_USER_DATA, MFAudioFormat_AAC, MFAudioFormat_Float, MFAudioFormat_PCM,
    MFMediaType_Audio, MFT_CATEGORY_AUDIO_DECODER, MFT_CATEGORY_AUDIO_ENCODER,
    MFT_MESSAGE_COMMAND_DRAIN, MFT_MESSAGE_COMMAND_FLUSH, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_END_OF_STREAM, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
};

use super::{Api, Output, api, blob, ensure_com, next_output, offer, sample_bytes, set_major};
use crate::mf_audio::{self, FRAME};

/// Frames of silence the encoder gets before the first input sample. Microsoft's encoder starts
/// with no earlier frame to overlap with, so its first coded frame fades in (about 3 dB low over
/// the first 1024 samples). The silence takes that fade, and the edit list skips it.
const LEAD: u32 = FRAME as u32;

/// Samples the decoder skips at the start of an encoded stream: the edit list's media start. The
/// encoder's own delay is 0 (measured, not documented: noise encoded here and decoded by
/// Microsoft's decoder lines up with the input at lag 0 at every rate, channel count and bit rate
/// the encoder takes), so the priming is the lead silence. `tests/mf_aac.rs` checks it in
/// `the_declared_priming_is_the_delay_of_noise_through_the_decoder` and
/// `the_start_of_the_input_comes_out_at_full_level`. The macOS encoder declares 2112, so a priming
/// above 1024 is normal for the export path.
const PRIMING: u32 = LEAD;

/// An access unit's duration in 100 ns units at `rate`.
fn unit_time(rate: u32) -> i64 {
    (FRAME as i64) * 10_000_000 / i64::from(rate.max(1))
}

/// Sets the attributes every audio type here has: format, rate, channels and bits.
fn audio_type(
    api: &Api,
    subtype: &windows::core::GUID,
    rate: u32,
    channels: u32,
    bits: u32,
) -> Result<IMFMediaType, String> {
    let t = api.media_type()?;
    set_major(&t, false)?;
    // SAFETY: plain COM calls on a live interface.
    unsafe {
        t.SetGUID(&MF_MT_SUBTYPE, subtype)
            .map_err(|e| e.to_string())?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)
            .map_err(|e| e.to_string())?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels)
            .map_err(|e| e.to_string())?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, bits)
            .map_err(|e| e.to_string())?;
    }
    Ok(t)
}

fn start(transform: &IMFTransform) -> Result<(), String> {
    // SAFETY: plain COM calls on a live interface.
    unsafe {
        transform
            .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
            .map_err(|e| format!("cannot start streaming: {e}"))?;
        transform
            .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
            .map_err(|e| format!("cannot start the stream: {e}"))
    }
}

/// Which PCM the decoder writes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pcm {
    Float,
    Int16,
}

/// An AAC decoder over Microsoft's decoder transform. Takes raw access units, returns planar
/// `f32` in WAV channel order.
///
/// Microsoft's decoder is one access unit behind: the first unit gives no samples, and every later
/// unit gives the samples of the unit before it (the same samples as ffmpeg's, to 1e-7). The
/// decoder reports that as [`HostAacDecoder::lag`], and FilmCraft's reader feeds one unit further.
pub struct MfAacDecoder {
    transform: IMFTransform,
    api: &'static Api,
    channels: usize,
    pcm: Pcm,
    core_rate: u32,
    /// Time of the next input unit.
    time: i64,
    /// The last unit `decode_unit` was given, offered again by `flush`.
    last_unit: Option<Vec<u8>>,
}

// SAFETY: the transform is a free-threaded COM object, and a decoder is used from one thread at a
// time (every use takes `&mut self` of its owner).
unsafe impl Send for MfAacDecoder {}

impl MfAacDecoder {
    /// A decoder for the stream `asc` describes, playing at `output_rate` (twice the core rate for
    /// HE-AAC with SBR, `0` for what the config signals).
    pub fn new(asc: &[u8], output_rate: u32) -> Result<Self, String> {
        let input = mf_audio::decoder_input(asc, output_rate)?;
        ensure_com()?;
        let api = api()?;
        let (transform, name) = api.first_transform(
            MFT_CATEGORY_AUDIO_DECODER,
            Some((MFMediaType_Audio, MFAudioFormat_AAC)),
            None,
            "AAC decoder",
        )?;
        let t = audio_type(api, &MFAudioFormat_AAC, input.core_rate, input.channels, 16)?;
        // SAFETY: plain COM calls on live interfaces.
        unsafe {
            t.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, input.payload_type)
                .map_err(|e| e.to_string())?;
            t.SetUINT32(
                &MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION,
                input.profile_level,
            )
            .map_err(|e| e.to_string())?;
            t.SetBlob(&MF_MT_USER_DATA, &input.user_data)
                .map_err(|e| e.to_string())?;
            transform
                .SetInputType(0, &t, 0)
                .map_err(|e| format!("{name} does not take this stream: {e}"))?;
        }
        let pcm = Self::choose_output(&transform, &name, input.channels, input.output_rate)?;
        start(&transform)?;
        Ok(Self {
            transform,
            api,
            channels: input.channels as usize,
            pcm,
            core_rate: input.core_rate,
            time: 0,
            last_unit: None,
        })
    }

    /// Picks the output type: 32-bit float when the decoder offers it, else 16-bit PCM, at the
    /// wanted rate and channels, else at any rate.
    fn choose_output(
        transform: &IMFTransform,
        name: &str,
        channels: u32,
        rate: u32,
    ) -> Result<Pcm, String> {
        let mut found = Vec::new();
        for i in 0..64 {
            // SAFETY: plain COM calls on live interfaces.
            let t = unsafe {
                match transform.GetOutputAvailableType(0, i) {
                    Ok(t) => t,
                    Err(e) if e.code() == MF_E_NO_MORE_TYPES => break,
                    Err(e) => return Err(format!("{name} has no output types: {e}")),
                }
            };
            // SAFETY: plain COM calls on a live interface.
            let (subtype, ch, hz, bits) = unsafe {
                (
                    t.GetGUID(&MF_MT_SUBTYPE).ok(),
                    t.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).unwrap_or(0),
                    t.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND).unwrap_or(0),
                    t.GetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE).unwrap_or(0),
                )
            };
            let pcm = match (subtype, bits) {
                (Some(s), _) if s == MFAudioFormat_Float => Pcm::Float,
                (Some(s), 16) if s == MFAudioFormat_PCM => Pcm::Int16,
                _ => continue,
            };
            found.push((t, pcm, ch, hz));
        }
        // best first: the wanted rate and channels, float before 16-bit
        let rank = |pcm: Pcm, ch: u32, hz: u32| {
            (
                u8::from(ch != channels),
                u8::from(hz != rate),
                u8::from(pcm != Pcm::Float),
            )
        };
        found.sort_by_key(|(_, pcm, ch, hz)| rank(*pcm, *ch, *hz));
        let (t, pcm, ch, _) = found
            .into_iter()
            .next()
            .ok_or_else(|| format!("{name} offers no PCM output"))?;
        if ch != channels {
            return Err(format!(
                "{name} decodes this stream to {ch} channels, not {channels}"
            ));
        }
        // SAFETY: plain COM call on live interfaces.
        unsafe { transform.SetOutputType(0, &t, 0) }
            .map_err(|e| format!("{name} refused its PCM output type: {e}"))?;
        Ok(pcm)
    }

    /// Takes every output the decoder has ready, as planar floats appended to `out`.
    fn collect(&mut self, out: &mut [Vec<f32>]) -> Result<(), String> {
        for _ in 0..256 {
            match next_output(self.api, &self.transform)? {
                Output::NeedInput => return Ok(()),
                Output::FormatChanged => {
                    let name = "the AAC decoder";
                    self.pcm = Self::choose_output(
                        &self.transform,
                        name,
                        self.channels as u32,
                        self.core_rate,
                    )?;
                }
                Output::Sample(sample) => {
                    let bytes = sample_bytes(&sample)?;
                    let planar = match self.pcm {
                        Pcm::Float => mf_audio::float_to_planar(&bytes, self.channels),
                        Pcm::Int16 => mf_audio::pcm16_to_planar(&bytes, self.channels),
                    };
                    for (o, p) in out.iter_mut().zip(planar) {
                        o.extend(p);
                    }
                }
            }
        }
        Err("the AAC decoder keeps producing output".into())
    }

    /// Decodes one access unit.
    pub fn decode_unit(&mut self, unit: &[u8]) -> Result<Vec<Vec<f32>>, String> {
        ensure_com()?;
        let step = unit_time(self.core_rate);
        let sample = self.api.input_sample(unit, self.time, step)?;
        self.time += step;
        self.last_unit = Some(unit.to_vec());
        let mut out = vec![Vec::new(); self.channels];
        for attempt in 0..2 {
            if offer(&self.transform, &sample)? {
                break;
            }
            // full: take what it has ready, then offer the unit again
            self.collect(&mut out)?;
            if attempt == 1 {
                return Err("the AAC decoder does not accept input".into());
            }
        }
        self.collect(&mut out)?;
        Ok(out)
    }

    fn restart(&mut self) {
        if ensure_com().is_err() {
            return;
        }
        // SAFETY: plain COM calls on a live interface.
        unsafe {
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
        }
        self.time = 0;
        self.last_unit = None;
    }

    /// The samples the decoder holds after the last unit. It gives a unit's samples only when the
    /// next one arrives, so this offers the last unit again, as that next unit. The output for
    /// unit `n` depends only on units up to `n`, so the repeat releases the held samples. The
    /// repeat's own samples are not asked for. With no unit given there is nothing held.
    pub fn flush_unit(&mut self) -> Result<Vec<Vec<f32>>, String> {
        match self.last_unit.clone() {
            Some(unit) => self.decode_unit(&unit),
            None => Ok(vec![Vec::new(); self.channels]),
        }
    }
}

impl Drop for MfAacDecoder {
    fn drop(&mut self) {
        // the transform is released on whichever thread drops the decoder: it needs COM
        let _ = ensure_com();
    }
}

impl HostAacDecoder for MfAacDecoder {
    fn decode(&mut self, access_unit: &[u8]) -> filmcraft_codecs::Result<Vec<Vec<f32>>> {
        self.decode_unit(access_unit)
            .map_err(|e| CodecError::Decode(format!("Media Foundation AAC: {e}")))
    }

    fn reset(&mut self) {
        self.restart();
    }

    fn lag(&self) -> usize {
        1
    }

    fn flush(&mut self) -> filmcraft_codecs::Result<Vec<Vec<f32>>> {
        self.flush_unit()
            .map_err(|e| CodecError::Decode(format!("Media Foundation AAC: {e}")))
    }
}

/// The factory [`register`](crate::register) gives FilmCraft's AAC decoder hook.
pub fn aac_decoder_factory(
    asc: &[u8],
    output_rate: u32,
) -> filmcraft_codecs::Result<Box<dyn HostAacDecoder>> {
    MfAacDecoder::new(asc, output_rate)
        .map(|d| Box::new(d) as Box<dyn HostAacDecoder>)
        .map_err(|e| {
            CodecError::Unsupported(format!("AAC: Media Foundation declined the stream ({e})"))
        })
}

/// An AAC-LC encoder over Microsoft's encoder transform. Takes planar `f32` in WAV channel order.
pub struct MfAacEncoder {
    transform: IMFTransform,
    api: &'static Api,
    rate: u32,
    channels: usize,
    asc: Vec<u8>,
    /// Samples per channel given to `encode`.
    input_frames: u64,
    /// Access units produced so far.
    units: u64,
    /// Whether the lead silence went in.
    led: bool,
}

// SAFETY: as for the decoder: free-threaded transform, one thread at a time.
unsafe impl Send for MfAacEncoder {}

impl MfAacEncoder {
    /// An encoder at `rate` Hz and `channels` channels (1, 2 or 6 in WAV order) near `bitrate` bits
    /// a second. Microsoft's encoder takes 44.1 or 48 kHz and four bit rates, so the nearest one
    /// is used, and what it cannot encode is refused.
    pub fn new(rate: u32, channels: u32, bitrate: u32) -> Result<Self, String> {
        let settings = mf_audio::encoder_settings(rate, channels, bitrate)?;
        ensure_com()?;
        let api = api()?;
        let (transform, name) = api.first_transform(
            MFT_CATEGORY_AUDIO_ENCODER,
            None,
            Some((MFMediaType_Audio, MFAudioFormat_AAC)),
            "AAC encoder",
        )?;
        // the output type first: it tells the encoder what to write, then the input follows
        let out = audio_type(api, &MFAudioFormat_AAC, rate, channels, 16)?;
        // SAFETY: plain COM calls on live interfaces.
        unsafe {
            out.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, settings.bytes_per_second)
                .map_err(|e| e.to_string())?;
            out.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 1)
                .map_err(|e| e.to_string())?;
            out.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)
                .map_err(|e| e.to_string())?;
            let level = if channels > 2 { 0x2A } else { 0x29 };
            out.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, level)
                .map_err(|e| e.to_string())?;
            transform
                .SetOutputType(0, &out, 0)
                .map_err(|e| format!("{name} refused {channels} channels at {rate} Hz: {e}"))?;
        }
        let input = audio_type(api, &MFAudioFormat_PCM, rate, channels, 16)?;
        // SAFETY: plain COM calls on live interfaces.
        unsafe {
            input
                .SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 2 * channels)
                .map_err(|e| e.to_string())?;
            input
                .SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 2 * channels * rate)
                .map_err(|e| e.to_string())?;
            if let Some(mask) = mf_audio::channel_mask(channels) {
                input
                    .SetUINT32(&MF_MT_AUDIO_CHANNEL_MASK, mask)
                    .map_err(|e| e.to_string())?;
            }
            transform
                .SetInputType(0, &input, 0)
                .map_err(|e| format!("{name} refused 16-bit PCM input: {e}"))?;
        }
        // The AudioSpecificConfig follows the 12 bytes of HEAACWAVEINFO in the output type's user
        // data. A transform that does not write it gets the config of an AAC-LC stream.
        // SAFETY: plain COM call on a live interface.
        let current = unsafe { transform.GetOutputCurrentType(0) }.ok();
        let asc = current
            .as_ref()
            .and_then(|t| blob(t, &MF_MT_USER_DATA))
            .filter(|b| b.len() > 12)
            .map(|b| b[12..].to_vec())
            .or_else(|| mf_audio::lc_asc(rate, channels))
            .ok_or_else(|| "no AudioSpecificConfig for this stream".to_string())?;
        start(&transform)?;
        Ok(Self {
            transform,
            api,
            rate,
            channels: channels as usize,
            asc,
            input_frames: 0,
            units: 0,
            led: false,
        })
    }

    /// Takes every access unit the encoder has ready.
    fn collect(&mut self, units: &mut Vec<Vec<u8>>) -> Result<(), String> {
        for _ in 0..4096 {
            match next_output(self.api, &self.transform)? {
                Output::NeedInput => return Ok(()),
                Output::FormatChanged => {}
                Output::Sample(sample) => {
                    let unit = sample_bytes(&sample)?;
                    if !unit.is_empty() {
                        self.units += 1;
                        units.push(unit);
                    }
                }
            }
        }
        Err("the AAC encoder keeps producing output".into())
    }

    fn encode_planar(&mut self, planar: &[Vec<f32>]) -> Result<Vec<Vec<u8>>, String> {
        ensure_com()?;
        if planar.len() != self.channels {
            return Err(format!(
                "{} channels given to a {}-channel encoder",
                planar.len(),
                self.channels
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
        self.lead(&mut units)?;
        // WAV order in, WAV order out: the channels go in as given
        let bytes = mf_audio::planar_to_pcm16(planar);
        let time = (i64::from(LEAD) + self.input_frames as i64) * 10_000_000 / i64::from(self.rate);
        let duration = (n as i64) * 10_000_000 / i64::from(self.rate);
        let sample = self.api.input_sample(&bytes, time, duration)?;
        self.input_frames += n as u64;
        self.offer_collect(&sample, &mut units)?;
        Ok(units)
    }

    /// Gives the encoder the lead silence, once, before the first input sample.
    fn lead(&mut self, units: &mut Vec<Vec<u8>>) -> Result<(), String> {
        if self.led {
            return Ok(());
        }
        self.led = true;
        let silence = vec![vec![0.0f32; LEAD as usize]; self.channels];
        let bytes = mf_audio::planar_to_pcm16(&silence);
        let duration = unit_time(self.rate);
        let sample = self.api.input_sample(&bytes, 0, duration)?;
        self.offer_collect(&sample, units)
    }

    /// Offers `sample`, taking the encoder's output first when it is full, then what it has ready.
    fn offer_collect(
        &mut self,
        sample: &IMFSample,
        units: &mut Vec<Vec<u8>>,
    ) -> Result<(), String> {
        for attempt in 0..2 {
            if offer(&self.transform, sample)? {
                break;
            }
            self.collect(units)?;
            if attempt == 1 {
                return Err("the AAC encoder does not accept input".into());
            }
        }
        self.collect(units)
    }

    fn finish(&mut self) -> Result<Vec<Vec<u8>>, String> {
        ensure_com()?;
        let mut units = Vec::new();
        let before = self.units;
        self.lead(&mut units)?;
        // The encoder holds back its last samples, and drains only whole frames: one frame
        // of silence pushes the last real samples out. The units past the input's end are dropped.
        let silence = vec![vec![0.0f32; FRAME]; self.channels];
        units.extend(self.encode_planar(&silence)?);
        self.input_frames -= FRAME as u64;
        // SAFETY: plain COM calls on a live interface.
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)
                .map_err(|e| format!("cannot end the stream: {e}"))?;
            self.transform
                .ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)
                .map_err(|e| format!("cannot drain the encoder: {e}"))?;
        }
        self.collect(&mut units)?;
        let wanted = (u64::from(PRIMING) + self.input_frames).div_ceil(FRAME as u64);
        let keep = wanted.saturating_sub(before) as usize;
        units.truncate(keep);
        self.units = before + units.len() as u64;
        Ok(units)
    }

    /// The `AudioSpecificConfig` the encoder wrote.
    pub fn audio_specific_config(&self) -> &[u8] {
        &self.asc
    }

    /// Samples the decoder skips at the start.
    pub fn priming_samples(&self) -> u32 {
        PRIMING
    }
}

impl Drop for MfAacEncoder {
    fn drop(&mut self) {
        let _ = ensure_com();
    }
}

impl AudioEncoder for MfAacEncoder {
    fn sample_entry(&self) -> SampleEntry {
        SampleEntry::aac(self.asc.clone(), self.channels as u32, self.rate)
    }

    fn encode(&mut self, planar: &[Vec<f32>]) -> filmcraft_export::Result<Vec<Vec<u8>>> {
        self.encode_planar(planar)
            .map_err(|e| ExportError::Encode(format!("Media Foundation AAC: {e}")))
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
            .map_err(|e| ExportError::Encode(format!("Media Foundation AAC: {e}")))?;
        let durations =
            mf_audio::unit_durations(units.len(), PRIMING, self.input_frames, self.units);
        Ok(units.into_iter().zip(durations).collect())
    }

    fn priming(&self) -> u32 {
        PRIMING
    }

    fn frame_size(&self) -> u32 {
        FRAME as u32
    }
}

/// The factory [`register`](crate::register) adds to FilmCraft's audio encoders. An AAC export the
/// system declines is an error that says so.
pub fn aac_encoder_factory(
    _format: Format,
    sample_rate: u32,
    channels: u32,
    settings: &ExportSettings,
) -> Option<filmcraft_export::Result<Box<dyn AudioEncoder>>> {
    let kbps = settings.audio.bitrate_kbps.clamp(32, 512);
    Some(
        MfAacEncoder::new(sample_rate, channels, kbps * 1000)
            .map(|e| Box::new(e) as Box<dyn AudioEncoder>)
            .map_err(|why| {
                ExportError::Encode(mf_audio::declined_sentence(
                    channels,
                    sample_rate,
                    kbps,
                    &why,
                ))
            }),
    )
}
