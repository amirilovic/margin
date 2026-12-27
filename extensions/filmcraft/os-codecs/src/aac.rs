//! AAC through AudioToolbox's `AudioConverter`: [`ToolboxAacDecoder`] for FilmCraft's host AAC decoder hook
//! and [`ToolboxAacEncoder`] for its audio encoder registry.

use std::ffi::c_void;

use filmcraft_codecs::CodecError;
use filmcraft_codecs::audio::HostAacDecoder;
use filmcraft_export::{AudioEncoder, ExportError, ExportSettings, Format};
use filmcraft_isobmff::SampleEntry;

use crate::sys::{self, AudioConverterRef, OSStatus};

/// Samples per AAC access unit.
const FRAME: usize = 1024;
/// Output capacity of one decode call: two access units of an SBR stream.
const DECODE_CAPACITY: usize = 4096;
/// Most access units one encode call asks for.
const ENCODE_PACKETS: usize = 4;

/// An owned `AudioConverterRef`.
struct Converter(AudioConverterRef);

// SAFETY: a converter is used from one thread at a time (every use takes `&mut self` of the owner),
// and AudioToolbox has no thread affinity for converters.
unsafe impl Send for Converter {}

fn check(status: OSStatus, what: &str) -> Result<(), String> {
    if status == 0 {
        Ok(())
    } else {
        Err(format!("{what} failed ({} {status})", fourcc_text(status)))
    }
}

/// An `OSStatus` as the four characters it usually spells, or empty.
fn fourcc_text(status: OSStatus) -> String {
    let b = status.to_be_bytes();
    if b.iter().all(|c| c.is_ascii_graphic() || *c == b' ') {
        format!("'{}'", String::from_utf8_lossy(&b))
    } else {
        String::new()
    }
}

impl Converter {
    fn new(
        source: &sys::StreamDescription,
        destination: &sys::StreamDescription,
    ) -> Result<Self, String> {
        let mut out: AudioConverterRef = std::ptr::null_mut();
        // SAFETY: both descriptions are valid for the call, which copies them, and `out` is a valid
        // location for the new converter.
        let status = unsafe { sys::AudioConverterNew(source, destination, &mut out) };
        check(status, "AudioConverterNew")?;
        if out.is_null() {
            Err("AudioConverterNew returned no converter".into())
        } else {
            Ok(Self(out))
        }
    }

    fn set<T: Copy>(&self, property: u32, value: &T, what: &str) -> Result<(), String> {
        // SAFETY: `value` is valid for `size_of::<T>()` bytes, and the converter lives as long as `self`.
        let status = unsafe {
            sys::AudioConverterSetProperty(
                self.0,
                property,
                std::mem::size_of::<T>() as u32,
                (value as *const T).cast(),
            )
        };
        check(status, what)
    }

    fn set_bytes(&self, property: u32, value: &[u8], what: &str) -> Result<(), String> {
        let size = u32::try_from(value.len()).map_err(|_| format!("{what}: value too long"))?;
        // SAFETY: `value` is valid for `size` bytes, and the converter lives as long as `self`.
        let status = unsafe {
            sys::AudioConverterSetProperty(self.0, property, size, value.as_ptr().cast())
        };
        check(status, what)
    }

    fn get<T: Copy + Default>(&self, property: u32, what: &str) -> Result<T, String> {
        let mut value = T::default();
        let mut size = std::mem::size_of::<T>() as u32;
        // SAFETY: `value` is valid for `size` bytes, and the converter lives as long as `self`.
        let status = unsafe {
            sys::AudioConverterGetProperty(
                self.0,
                property,
                &mut size,
                (&mut value as *mut T).cast(),
            )
        };
        check(status, what)?;
        Ok(value)
    }

    fn get_bytes(&self, property: u32, what: &str) -> Result<Vec<u8>, String> {
        let mut size = 0u32;
        let mut writable = 0u8;
        // SAFETY: both out-pointers are valid, and the converter lives as long as `self`.
        let status = unsafe {
            sys::AudioConverterGetPropertyInfo(self.0, property, &mut size, &mut writable)
        };
        check(status, what)?;
        let mut data = vec![0u8; size as usize];
        // SAFETY: `data` is valid for `size` bytes, and the converter lives as long as `self`.
        let status = unsafe {
            sys::AudioConverterGetProperty(self.0, property, &mut size, data.as_mut_ptr().cast())
        };
        check(status, what)?;
        data.truncate(size as usize);
        Ok(data)
    }

    fn reset(&self) {
        // SAFETY: the converter lives as long as `self`.
        let _ = unsafe { sys::AudioConverterReset(self.0) };
    }
}

impl Drop for Converter {
    fn drop(&mut self) {
        // SAFETY: the converter was created by `AudioConverterNew` and is disposed once, here.
        let _ = unsafe { sys::AudioConverterDispose(self.0) };
    }
}

/// What the input callback hands the converter: one buffer, once.
struct Feed {
    data: *mut c_void,
    bytes: u32,
    packets: u32,
    channels: u32,
    description: Option<sys::PacketDescription>,
    given: bool,
    /// The stream ends after this buffer (the converter flushes what it holds).
    last: bool,
}

unsafe extern "C" fn feed_input(
    _converter: AudioConverterRef,
    packets: *mut u32,
    data: *mut sys::BufferList,
    descriptions: *mut *mut sys::PacketDescription,
    user: *mut c_void,
) -> OSStatus {
    // SAFETY: `user` is the `Feed` that `fill` passed to `AudioConverterFillComplexBuffer` and keeps
    // alive for the call; AudioToolbox passes valid `packets` and `data`, and `descriptions` is null
    // or valid.
    unsafe {
        let feed = &mut *user.cast::<Feed>();
        if feed.given || feed.packets == 0 {
            *packets = 0;
            // The stream is over (the converter flushes), or there is more later (it returns what it has).
            return if feed.last { 0 } else { sys::NO_MORE_DATA };
        }
        feed.given = true;
        (*data).number_buffers = 1;
        (*data).buffers[0] = sys::Buffer {
            number_channels: feed.channels,
            data_byte_size: feed.bytes,
            data: feed.data,
        };
        *packets = feed.packets;
        if let (Some(d), false) = (feed.description.as_mut(), descriptions.is_null()) {
            *descriptions = d;
        }
        0
    }
}

/// Runs one `AudioConverterFillComplexBuffer`: the converter pulls `feed` once, and the call
/// returns after at most `max_packets` output packets. Returns the packets produced.
fn fill(
    converter: &Converter,
    feed: &mut Feed,
    out: &mut [u8],
    out_channels: u32,
    max_packets: u32,
    descriptions: Option<&mut [sys::PacketDescription]>,
) -> Result<u32, String> {
    let mut produced = max_packets;
    let mut list = sys::BufferList {
        number_buffers: 1,
        buffers: [sys::Buffer {
            number_channels: out_channels,
            data_byte_size: out.len() as u32,
            data: out.as_mut_ptr().cast(),
        }],
    };
    let descriptions = descriptions.map_or(std::ptr::null_mut(), |d| d.as_mut_ptr());
    // SAFETY: `feed`, `list` and `produced` outlive the call, `out` is valid for the byte size in
    // `list`, and `descriptions` is null or has room for `max_packets` entries. The callback only
    // reads `feed`.
    let status = unsafe {
        sys::AudioConverterFillComplexBuffer(
            converter.0,
            feed_input,
            (feed as *mut Feed).cast(),
            &mut produced,
            &mut list,
            descriptions,
        )
    };
    if status != 0 && status != sys::NO_MORE_DATA {
        return Err(format!(
            "AudioConverterFillComplexBuffer failed ({} {status})",
            fourcc_text(status)
        ));
    }
    Ok(produced)
}

/// The fields of an `AudioSpecificConfig` this crate needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Asc {
    object_type: u32,
    core_rate: u32,
    channels: u32,
    /// The rate the SBR extension signals, when it does.
    extension_rate: Option<u32>,
    /// The config signals parametric stereo (HE-AAC v2).
    parametric_stereo: bool,
}

const RATES: [u32; 13] = [
    96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000,
    7_350,
];

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Bits<'_> {
    fn read(&mut self, n: usize) -> Option<u32> {
        let mut v = 0u32;
        for _ in 0..n {
            let byte = *self.data.get(self.pos / 8)?;
            v = (v << 1) | u32::from((byte >> (7 - self.pos % 8)) & 1);
            self.pos += 1;
        }
        Some(v)
    }

    fn object_type(&mut self) -> Option<u32> {
        match self.read(5)? {
            31 => Some(32 + self.read(6)?),
            t => Some(t),
        }
    }

    fn rate(&mut self) -> Option<u32> {
        match self.read(4)? {
            15 => self.read(24),
            i => RATES.get(i as usize).copied(),
        }
    }
}

fn parse_asc(asc: &[u8]) -> Result<Asc, String> {
    let bad = || "the AudioSpecificConfig is too short".to_string();
    let mut b = Bits { data: asc, pos: 0 };
    let mut object_type = b.object_type().ok_or_else(bad)?;
    let core_rate = b
        .rate()
        .ok_or_else(|| "the AudioSpecificConfig names no sampling rate".to_string())?;
    let config = b.read(4).ok_or_else(bad)?;
    let mut extension_rate = None;
    let parametric_stereo = object_type == 29;
    if object_type == 5 || object_type == 29 {
        extension_rate = b.rate();
        object_type = b.object_type().ok_or_else(bad)?;
    }
    let channels = match config {
        1..=6 => config,
        // 7.1 (7 and 12) and 6.1 (11): AudioToolbox's channel order for them is not checked
        // against another decoder, so they are refused rather than decoded in a guessed order
        7 | 11 | 12 => {
            return Err(format!(
                "channel configuration {config} (more than 6 channels) is not supported"
            ));
        }
        0 => return Err("a program config element layout is not supported".into()),
        c => return Err(format!("channel configuration {c} is not supported")),
    };
    Ok(Asc {
        object_type,
        core_rate,
        channels,
        extension_rate,
        parametric_stereo,
    })
}

/// An MPEG-4 `ES_Descriptor` around `asc`: the form `AudioConverter` takes as the decoder's magic cookie.
fn es_descriptor(asc: &[u8]) -> Vec<u8> {
    // Lengths are written in four bytes each, seven bits per byte with the continuation bit set on
    // the first three, which every parser accepts.
    let len4 = |n: usize| {
        [
            0x80 | ((n >> 21) & 0x7f) as u8,
            0x80 | ((n >> 14) & 0x7f) as u8,
            0x80 | ((n >> 7) & 0x7f) as u8,
            (n & 0x7f) as u8,
        ]
    };
    let mut specific = vec![0x05];
    specific.extend(len4(asc.len()));
    specific.extend_from_slice(asc);
    let mut config = vec![0x04];
    config.extend(len4(13 + specific.len()));
    // MPEG-4 audio, audio stream, no buffer size, bit rates unknown.
    config.extend_from_slice(&[0x40, 0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    config.extend(specific);
    let mut es = vec![0x03];
    es.extend(len4(3 + config.len() + 3));
    es.extend_from_slice(&[0, 0, 0]);
    es.extend(config);
    es.extend_from_slice(&[0x06, 0x01, 0x02]);
    es
}

/// The `AudioSpecificConfig` inside an `ES_Descriptor` (the encoder's magic cookie).
fn asc_from_es_descriptor(es: &[u8]) -> Option<Vec<u8>> {
    fn length(d: &[u8], pos: &mut usize) -> Option<usize> {
        let mut n = 0usize;
        for _ in 0..4 {
            let b = *d.get(*pos)?;
            *pos += 1;
            n = (n << 7) | usize::from(b & 0x7F);
            if b & 0x80 == 0 {
                return Some(n);
            }
        }
        None
    }
    let mut pos = 0;
    if *es.get(pos)? != 0x03 {
        return None;
    }
    pos += 1;
    length(es, &mut pos)?;
    pos += 2;
    let flags = *es.get(pos)?;
    pos += 1;
    if flags & 0x80 != 0 {
        pos += 2;
    }
    if flags & 0x40 != 0 {
        pos += usize::from(*es.get(pos)?) + 1;
    }
    if flags & 0x20 != 0 {
        pos += 2;
    }
    if *es.get(pos)? != 0x04 {
        return None;
    }
    pos += 1;
    length(es, &mut pos)?;
    pos += 13;
    if *es.get(pos)? != 0x05 {
        return None;
    }
    pos += 1;
    let n = length(es, &mut pos)?;
    es.get(pos..pos + n).map(<[u8]>::to_vec)
}

/// An AAC decoder over AudioToolbox. Takes raw access units; returns planar `f32` in WAV channel order.
pub struct ToolboxAacDecoder {
    converter: Converter,
    channels: usize,
    /// Output channel → stream channel, for the layouts whose stream order differs from WAV order.
    order: Option<&'static [usize]>,
    out: Vec<u8>,
}

impl ToolboxAacDecoder {
    /// A decoder for the stream `asc` describes, playing at `output_rate` (twice the core rate for
    /// HE-AAC with SBR, `0` for what the config signals).
    pub fn new(asc: &[u8], output_rate: u32) -> Result<Self, String> {
        let c = parse_asc(asc)?;
        if c.parametric_stereo {
            return Err("parametric stereo is not supported".into());
        }
        let rate = if output_rate == c.core_rate * 2 {
            output_rate
        } else {
            c.extension_rate
                .filter(|_| output_rate == 0 || output_rate == c.core_rate * 2)
                .unwrap_or(c.core_rate)
        };
        let source = sys::StreamDescription {
            sample_rate: f64::from(c.core_rate),
            format_id: sys::FORMAT_MPEG4_AAC,
            format_flags: c.object_type,
            frames_per_packet: FRAME as u32,
            channels_per_frame: c.channels,
            ..Default::default()
        };
        let destination = float_description(rate, c.channels);
        let converter = Converter::new(&source, &destination)?;
        converter.set_bytes(
            sys::PROP_DECOMPRESSION_COOKIE,
            &es_descriptor(asc),
            "the AAC magic cookie",
        )?;
        Ok(Self {
            converter,
            channels: c.channels as usize,
            order: wav_order(c.channels),
            out: vec![0; DECODE_CAPACITY * c.channels as usize * 4],
        })
    }

    /// Decodes one access unit.
    pub fn decode_unit(&mut self, unit: &[u8]) -> Result<Vec<Vec<f32>>, String> {
        let mut feed = Feed {
            data: unit.as_ptr().cast_mut().cast(),
            bytes: u32::try_from(unit.len())
                .map_err(|_| "an access unit over 4 GiB".to_string())?,
            packets: 1,
            channels: 0,
            description: Some(sys::PacketDescription {
                start_offset: 0,
                variable_frames_in_packet: 0,
                data_byte_size: unit.len() as u32,
            }),
            given: false,
            last: false,
        };
        let produced = fill(
            &self.converter,
            &mut feed,
            &mut self.out,
            self.channels as u32,
            DECODE_CAPACITY as u32,
            None,
        )? as usize;
        let samples = produced * self.channels;
        let mut planar = vec![Vec::with_capacity(produced); self.channels];
        for frame in self.out[..samples * 4].chunks_exact(4 * self.channels) {
            for (c, s) in frame.as_chunks::<4>().0.iter().enumerate() {
                planar[c].push(f32::from_ne_bytes(*s));
            }
        }
        if let Some(order) = self.order {
            let mut stream = planar;
            planar = order
                .iter()
                .map(|&c| std::mem::take(&mut stream[c]))
                .collect();
        }
        Ok(planar)
    }
}

/// AudioToolbox returns the channels in the stream's order (ISO/IEC 14496-3 Table 1.19: C, L R,
/// surrounds, LFE). The rest of FilmCraft mixes in WAV order (L R C LFE Ls Rs), so these are the
/// stream channels to take for each output channel. Mono and stereo keep the stream order.
fn wav_order(channels: u32) -> Option<&'static [usize]> {
    Some(match channels {
        3 => &[1, 2, 0],
        4 => &[1, 2, 0, 3],
        5 => &[1, 2, 0, 3, 4],
        6 => &[1, 2, 0, 5, 3, 4],
        _ => return None,
    })
}

fn float_description(rate: u32, channels: u32) -> sys::StreamDescription {
    sys::StreamDescription {
        sample_rate: f64::from(rate),
        format_id: sys::FORMAT_LINEAR_PCM,
        format_flags: sys::PCM_FLOAT_PACKED,
        bytes_per_packet: 4 * channels,
        frames_per_packet: 1,
        bytes_per_frame: 4 * channels,
        channels_per_frame: channels,
        bits_per_channel: 32,
        reserved: 0,
    }
}

impl HostAacDecoder for ToolboxAacDecoder {
    fn decode(&mut self, access_unit: &[u8]) -> filmcraft_codecs::Result<Vec<Vec<f32>>> {
        self.decode_unit(access_unit)
            .map_err(|e| CodecError::Decode(format!("AudioToolbox AAC: {e}")))
    }

    fn reset(&mut self) {
        self.converter.reset();
    }
}

/// The factory [`register`](crate::register) gives FilmCraft's AAC decoder hook.
pub fn decoder_factory(
    asc: &[u8],
    output_rate: u32,
) -> filmcraft_codecs::Result<Box<dyn HostAacDecoder>> {
    ToolboxAacDecoder::new(asc, output_rate)
        .map(|d| Box::new(d) as Box<dyn HostAacDecoder>)
        .map_err(|e| {
            CodecError::Unsupported(format!("AAC: AudioToolbox declined the stream ({e})"))
        })
}

/// An AAC-LC encoder over AudioToolbox. Takes planar `f32` in WAV channel order.
pub struct ToolboxAacEncoder {
    converter: Converter,
    rate: u32,
    channels: usize,
    asc: Vec<u8>,
    priming: u32,
    max_packet: usize,
    /// Interleaved samples not yet encoded (less than one frame of 1024 between calls).
    pending: Vec<f32>,
    /// Samples per channel given to `encode`.
    input_frames: u64,
    /// Access units produced so far.
    units: u64,
}

impl ToolboxAacEncoder {
    /// An encoder at `rate` Hz and `channels` channels (1, 2 or 6 in WAV order) near `bitrate`
    /// bits per second. The system takes the nearest bitrate it offers; it refuses what it cannot encode.
    pub fn new(rate: u32, channels: u32, bitrate: u32) -> Result<Self, String> {
        if !matches!(channels, 1 | 2 | 6) {
            return Err(format!("{channels} channels"));
        }
        let source = float_description(rate, channels);
        let destination = sys::StreamDescription {
            sample_rate: f64::from(rate),
            format_id: sys::FORMAT_MPEG4_AAC,
            format_flags: 2,
            frames_per_packet: FRAME as u32,
            channels_per_frame: channels,
            ..Default::default()
        };
        let converter = Converter::new(&source, &destination)?;
        // Best effort: the highest quality the encoder offers.
        let _ = converter.set(sys::PROP_CODEC_QUALITY, &0x7Fu32, "the codec quality");
        let rates =
            converter.get_bytes(sys::PROP_APPLICABLE_BIT_RATES, "the applicable bit rates")?;
        let bitrate = nearest_bitrate(&rates, bitrate).ok_or_else(|| "no bit rate".to_string())?;
        converter.set(sys::PROP_ENCODE_BIT_RATE, &bitrate, "the bit rate")?;
        let cookie = converter.get_bytes(sys::PROP_COMPRESSION_COOKIE, "the magic cookie")?;
        let asc = asc_from_es_descriptor(&cookie)
            .ok_or_else(|| "the magic cookie holds no AudioSpecificConfig".to_string())?;
        let prime: sys::PrimeInfo = converter.get(sys::PROP_PRIME_INFO, "the prime info")?;
        let max_packet: u32 =
            converter.get(sys::PROP_MAX_OUTPUT_PACKET_SIZE, "the maximum packet size")?;
        Ok(Self {
            converter,
            rate,
            channels: channels as usize,
            asc,
            priming: prime.leading_frames,
            max_packet: max_packet.max(1) as usize,
            pending: Vec::new(),
            input_frames: 0,
            units: 0,
        })
    }

    /// Encodes `frames` interleaved sample frames (`None`: none left, the stream ends) and returns
    /// the access units that came out.
    fn run(&mut self, block: Option<Vec<f32>>) -> Result<Vec<Vec<u8>>, String> {
        let mut block = block.unwrap_or_default();
        let frames = block.len() / self.channels;
        let mut feed = Feed {
            data: block.as_mut_ptr().cast(),
            bytes: (block.len() * 4) as u32,
            packets: frames as u32,
            channels: self.channels as u32,
            description: None,
            given: false,
            last: frames < FRAME,
        };
        let mut out = vec![0u8; self.max_packet * ENCODE_PACKETS];
        let mut descriptions = [sys::PacketDescription::default(); ENCODE_PACKETS];
        let produced = fill(
            &self.converter,
            &mut feed,
            &mut out,
            1,
            ENCODE_PACKETS as u32,
            Some(&mut descriptions),
        )? as usize;
        let mut units = Vec::with_capacity(produced);
        for d in descriptions.iter().take(produced) {
            let bad = || "a packet outside the output buffer".to_string();
            let start = usize::try_from(d.start_offset).map_err(|_| bad())?;
            let end = start
                .checked_add(d.data_byte_size as usize)
                .ok_or_else(bad)?;
            let unit = out.get(start..end).ok_or_else(bad)?;
            units.push(unit.to_vec());
        }
        self.units += units.len() as u64;
        Ok(units)
    }

    fn encode_planar(&mut self, planar: &[Vec<f32>]) -> Result<Vec<Vec<u8>>, String> {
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
        self.input_frames += n as u64;
        self.pending.reserve(n * self.channels);
        // WAV order in, stream order (C, L R, Ls Rs, LFE) out: AudioToolbox takes the channels as given.
        const SURROUND: [usize; 6] = [2, 0, 1, 4, 5, 3];
        let order: Vec<usize> = (0..self.channels)
            .map(|c| if self.channels == 6 { SURROUND[c] } else { c })
            .collect();
        let mut columns: Vec<_> = order.iter().map(|&from| planar[from].iter()).collect();
        for _ in 0..n {
            self.pending.extend(
                columns
                    .iter_mut()
                    .filter_map(|column| column.next().copied()),
            );
        }
        let mut units = Vec::new();
        while self.pending.len() >= FRAME * self.channels {
            let rest = self.pending.split_off(FRAME * self.channels);
            let block = std::mem::replace(&mut self.pending, rest);
            units.extend(self.run(Some(block))?);
        }
        Ok(units)
    }

    fn finish(&mut self) -> Result<Vec<Vec<u8>>, String> {
        let mut units = Vec::new();
        if !self.pending.is_empty() {
            let block = std::mem::take(&mut self.pending);
            units.extend(self.run(Some(block))?);
        }
        // The stream is over: the converter flushes what it holds, a few units at most.
        for _ in 0..8 {
            let more = self.run(None)?;
            if more.is_empty() {
                break;
            }
            units.extend(more);
        }
        Ok(units)
    }

    /// The `AudioSpecificConfig` the encoder wrote.
    pub fn audio_specific_config(&self) -> &[u8] {
        &self.asc
    }

    /// Samples the decoder skips at the start (the edit list's media start).
    pub fn priming_samples(&self) -> u32 {
        self.priming
    }
}

/// The offered bitrate nearest to `wanted`, from the `AudioValueRange` array of
/// `kAudioConverterApplicableEncodeBitRates`.
fn nearest_bitrate(raw: &[u8], wanted: u32) -> Option<u32> {
    let wanted = f64::from(wanted);
    raw.as_chunks::<16>()
        .0
        .iter()
        .filter_map(|r| {
            let lo = f64::from_ne_bytes(r[..8].try_into().ok()?);
            let hi = f64::from_ne_bytes(r[8..].try_into().ok()?);
            Some(wanted.clamp(lo, hi))
        })
        .min_by(|a, b| (a - wanted).abs().total_cmp(&(b - wanted).abs()))
        .map(|b| b.round() as u32)
}

impl AudioEncoder for ToolboxAacEncoder {
    fn sample_entry(&self) -> SampleEntry {
        SampleEntry::aac(self.asc.clone(), self.channels as u32, self.rate)
    }

    fn encode(&mut self, planar: &[Vec<f32>]) -> filmcraft_export::Result<Vec<Vec<u8>>> {
        self.encode_planar(planar)
            .map_err(|e| ExportError::Encode(format!("AudioToolbox AAC: {e}")))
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
            .map_err(|e| ExportError::Encode(format!("AudioToolbox AAC: {e}")))?;
        let mut timed: Vec<(Vec<u8>, u32)> = units.into_iter().map(|u| (u, FRAME as u32)).collect();
        // The last unit ends where the input does, not at a multiple of 1024 samples.
        let total = self.units * FRAME as u64;
        let wanted = u64::from(self.priming) + self.input_frames;
        if let (Some(last), true) = (
            timed.last_mut(),
            total > wanted && total - wanted < FRAME as u64,
        ) {
            last.1 = FRAME as u32 - (total - wanted) as u32;
        }
        Ok(timed)
    }

    fn priming(&self) -> u32 {
        self.priming
    }

    fn frame_size(&self) -> u32 {
        FRAME as u32
    }
}

/// The factory [`register`](crate::register) adds to FilmCraft's audio encoders. An AAC export the
/// system declines is an error that says so.
pub fn encoder_factory(
    _format: Format,
    sample_rate: u32,
    channels: u32,
    settings: &ExportSettings,
) -> Option<filmcraft_export::Result<Box<dyn AudioEncoder>>> {
    let kbps = settings.audio.bitrate_kbps.clamp(32, 512);
    Some(
        ToolboxAacEncoder::new(sample_rate, channels, kbps * 1000)
            .map(|e| Box::new(e) as Box<dyn AudioEncoder>)
            .map_err(|why| {
                ExportError::Encode(format!("AAC export: the system AAC encoder declined {channels} channels at {sample_rate} Hz and {kbps} kbps ({why}); change the audio settings"))
            }),
    )
}
