//! Signals and measurements shared by the AAC tests.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub fn sine(rate: u32, hz: f64, amp: f32, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|i| amp * (2.0 * std::f64::consts::PI * hz * i as f64 / f64::from(rate)).sin() as f32)
        .collect()
}

pub fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt()
}

pub fn db(ratio: f64) -> f64 {
    20.0 * ratio.log10()
}

/// The amplitude of the `hz` component of `x` (Goertzel).
pub fn tone_amplitude(x: &[f32], rate: u32, hz: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * hz / f64::from(rate);
    let (mut re, mut im) = (0.0, 0.0);
    for (i, v) in x.iter().enumerate() {
        re += f64::from(*v) * (w * i as f64).cos();
        im += f64::from(*v) * (w * i as f64).sin();
    }
    2.0 * (re * re + im * im).sqrt() / x.len().max(1) as f64
}

/// The first sample at or above `threshold` in magnitude.
pub fn onset(x: &[f32], threshold: f32) -> Option<usize> {
    x.iter().position(|v| v.abs() >= threshold)
}

/// Seeded pseudo-random noise in `-amp..amp` (xorshift64*), so a run is repeatable.
pub fn noise(seed: u64, amp: f32, frames: usize) -> Vec<f32> {
    let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..frames)
        .map(|_| {
            s ^= s >> 12;
            s ^= s << 25;
            s ^= s >> 27;
            let r = s.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40;
            amp * ((r as f64 / (1u64 << 24) as f64) * 2.0 - 1.0) as f32
        })
        .collect()
}

/// The result of [`xcorr_peak`].
pub struct Peak {
    /// The lag with the highest correlation: `output[i + lag]` lines up with `input[i]`.
    pub lag: i64,
    pub value: f64,
    /// The highest value more than 8 lags away from `lag`.
    pub runner_up: f64,
}

/// Cross-correlates `input` with `output` over the lags `lo..hi`. Plain loops: 2 s of audio and a
/// search of a few thousand lags is cheap enough.
pub fn xcorr_peak(input: &[f32], output: &[f32], lo: i64, hi: i64) -> Peak {
    let values: Vec<(i64, f64)> = (lo..hi)
        .map(|lag| {
            let mut sum = 0.0f64;
            for (i, x) in input.iter().enumerate() {
                let at = i as i64 + lag;
                if at >= 0 && (at as usize) < output.len() {
                    sum += f64::from(*x) * f64::from(output[at as usize]);
                }
            }
            (lag, sum)
        })
        .collect();
    let (lag, value) = values
        .iter()
        .copied()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap();
    let runner_up = values
        .iter()
        .filter(|(l, _)| (l - lag).abs() > 8)
        .map(|(_, v)| *v)
        .fold(f64::MIN, f64::max);
    Peak {
        lag,
        value,
        runner_up,
    }
}

/// The normalised correlation of two equally long windows, `-1..1`.
pub fn norm_corr(a: &[f32], b: &[f32]) -> f64 {
    let dot: f64 = a
        .iter()
        .zip(b)
        .map(|(x, y)| f64::from(*x) * f64::from(*y))
        .sum();
    let ea: f64 = a.iter().map(|x| f64::from(*x).powi(2)).sum();
    let eb: f64 = b.iter().map(|x| f64::from(*x).powi(2)).sum();
    dot / (ea * eb).sqrt().max(1e-12)
}
