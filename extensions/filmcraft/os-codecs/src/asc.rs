//! The pure parts of AAC handling shared by every operating system's codec: the
//! `AudioSpecificConfig` of ISO/IEC 14496-3 and the MPEG-4 `ES_Descriptor` around it. Nothing here
//! calls the system, so it is tested on every OS.

/// The fields of an `AudioSpecificConfig` this crate needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Asc {
    pub object_type: u32,
    pub core_rate: u32,
    pub channels: u32,
    /// The rate the SBR extension signals, when it does.
    pub extension_rate: Option<u32>,
    /// The config signals parametric stereo (HE-AAC v2).
    pub parametric_stereo: bool,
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

pub(crate) fn parse_asc(asc: &[u8]) -> Result<Asc, String> {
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
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn es_descriptor(asc: &[u8]) -> Vec<u8> {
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
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn asc_from_es_descriptor(es: &[u8]) -> Option<Vec<u8>> {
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

/// AudioToolbox returns the channels in the stream's order (ISO/IEC 14496-3 Table 1.19: C, L R,
/// surrounds, LFE). The rest of FilmCraft mixes in WAV order (L R C LFE Ls Rs), so these are the
/// stream channels to take for each output channel. Mono and stereo keep the stream order.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn wav_order(channels: u32) -> Option<&'static [usize]> {
    Some(match channels {
        3 => &[1, 2, 0],
        4 => &[1, 2, 0, 3],
        5 => &[1, 2, 0, 3, 4],
        6 => &[1, 2, 0, 5, 3, 4],
        _ => return None,
    })
}
