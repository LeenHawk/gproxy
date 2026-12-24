//! Mono audio formats of both protocols and their incremental conversion.
use crate::{ConversionError, family::error};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{collections::VecDeque, f32::consts::PI};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Encoding {
    /// Signed 16-bit little-endian samples.
    Pcm16,
    Ulaw,
    Alaw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Format {
    pub encoding: Encoding,
    pub rate: u32,
}

pub(super) const PCM_24K: Format = Format::pcm(24_000);

pub(super) fn oversized(field: &str) -> ConversionError {
    error(field, "exceeds the size limit")
}

impl Format {
    pub const fn pcm(rate: u32) -> Self {
        Self {
            encoding: Encoding::Pcm16,
            rate,
        }
    }

    /// Raw PCM as Gemini labels it. The rate is part of the MIME type.
    pub fn from_mime(mime: &str, default_rate: u32) -> Result<Self, ConversionError> {
        let mut parts = mime.split(';').map(str::trim);
        let kind = parts.next().unwrap_or_default();
        if !kind.eq_ignore_ascii_case("audio/pcm") && !kind.eq_ignore_ascii_case("audio/l16") {
            return Err(error("mimeType", "only raw 16-bit PCM audio is supported"));
        }
        let mut rate = default_rate;
        for (name, value) in parts.filter_map(|part| part.split_once('=')) {
            let value = value.trim().parse::<u32>().ok();
            match name.trim().to_ascii_lowercase().as_str() {
                "rate" => {
                    rate = value
                        .filter(|rate| (8_000..=48_000).contains(rate))
                        .ok_or_else(|| error("mimeType", "unsupported sample rate"))?;
                }
                "channels" if value != Some(1) => {
                    return Err(error("mimeType", "only mono audio is supported"));
                }
                _ => {}
            }
        }
        Ok(Self::pcm(rate))
    }

    pub fn mime(self) -> String {
        format!("audio/pcm;rate={}", self.rate)
    }

    fn width(self) -> usize {
        match self.encoding {
            Encoding::Pcm16 => 2,
            Encoding::Ulaw | Encoding::Alaw => 1,
        }
    }

    /// The number of samples in a Base64 text.
    pub fn samples(self, data: &str) -> u64 {
        let padding = data.bytes().rev().take_while(|b| *b == b'=').count();
        ((data.len() / 4 * 3).saturating_sub(padding) / self.width()) as u64
    }

    pub fn millis(self, samples: u64) -> u64 {
        samples * 1000 / u64::from(self.rate)
    }
}

/// Converts one continuous signal chunk by chunk.
pub(super) struct Transcoder {
    from: Format,
    to: Format,
    /// The first byte of a sample that the chunk boundary split.
    split: Option<u8>,
    resampler: Option<Resampler>,
}

impl Transcoder {
    pub fn new(from: Format, to: Format) -> Result<Self, ConversionError> {
        let resampler = if from.rate == to.rate {
            None
        } else {
            Some(Resampler::new(from.rate, to.rate)?)
        };
        Ok(Self {
            from,
            to,
            split: None,
            resampler,
        })
    }

    pub fn source(&self) -> Format {
        self.from
    }

    pub fn convert(&mut self, data: String) -> Result<String, ConversionError> {
        if self.from == self.to {
            return Ok(data);
        }
        let bytes = STANDARD
            .decode(data)
            .map_err(|_| error("audio", "invalid Base64"))?;
        let samples = self.decode(&bytes);
        let samples = match &mut self.resampler {
            Some(resampler) => resampler.push(&samples),
            None => samples,
        };
        let bytes: Vec<u8> = match self.to.encoding {
            Encoding::Pcm16 => samples.iter().flat_map(|s| s.to_le_bytes()).collect(),
            Encoding::Ulaw => samples.into_iter().map(ulaw).collect(),
            Encoding::Alaw => samples.into_iter().map(alaw).collect(),
        };
        Ok(STANDARD.encode(bytes))
    }

    fn decode(&mut self, bytes: &[u8]) -> Vec<i16> {
        match self.from.encoding {
            Encoding::Ulaw => bytes.iter().map(|b| from_ulaw(*b)).collect(),
            Encoding::Alaw => bytes.iter().map(|b| from_alaw(*b)).collect(),
            Encoding::Pcm16 => {
                let mut rest = bytes;
                let mut samples = Vec::with_capacity(bytes.len() / 2 + 1);
                if let (Some(low), [high, tail @ ..]) = (self.split, bytes) {
                    samples.push(i16::from_le_bytes([low, *high]));
                    self.split = None;
                    rest = tail;
                }
                let (pairs, last) = rest.as_chunks::<2>();
                samples.extend(pairs.iter().map(|pair| i16::from_le_bytes(*pair)));
                if let [low] = last {
                    self.split = Some(*low);
                }
                samples
            }
        }
    }
}

/// Zero crossings of the filter on each side of its centre.
const CROSSINGS: f32 = 16.0;
/// Covers 44.1 kHz and its fractions. Odder ratios need unreasonable tables.
const MAX_PHASES: u32 = 480;

/// A windowed sinc filter with one precomputed kernel per output phase. It
/// delays the signal by less than two milliseconds.
struct Resampler {
    kernels: Vec<Vec<f32>>,
    history: VecDeque<f32>,
    phase: usize,
    step: usize,
}

impl Resampler {
    fn new(from: u32, to: u32) -> Result<Self, ConversionError> {
        let (mut divisor, mut rest) = (from, to);
        while rest != 0 {
            (divisor, rest) = (rest, divisor % rest);
        }
        let (phases, step) = (to / divisor, from / divisor);
        if phases > MAX_PHASES {
            return Err(error("rate", "unsupported sample rate"));
        }
        // Leave a transition band below the lower of both Nyquist limits.
        let cutoff = 0.95 * (to as f32 / from as f32).min(1.0);
        let half = (CROSSINGS / cutoff).ceil() as usize;
        let kernels = (0..phases)
            .map(|phase| kernel(phase as f32 / phases as f32, cutoff, half))
            .collect();
        Ok(Self {
            kernels,
            history: std::iter::repeat_n(0.0, half).collect(),
            phase: 0,
            step: step as usize,
        })
    }

    fn push(&mut self, samples: &[i16]) -> Vec<i16> {
        let phases = self.kernels.len();
        let mut output = Vec::with_capacity(samples.len() * phases / self.step + 1);
        self.history.extend(samples.iter().map(|s| f32::from(*s)));
        let history = self.history.make_contiguous();
        let mut start = 0;
        while let Some(window) = history.get(start..start + self.kernels[0].len()) {
            let kernel = &self.kernels[self.phase];
            let sum: f32 = window.iter().zip(kernel).map(|(s, k)| s * k).sum();
            // The cast saturates.
            output.push(sum.round() as i16);
            self.phase += self.step;
            start += self.phase / phases;
            self.phase %= phases;
        }
        self.history.drain(..start);
        output
    }
}

fn kernel(offset: f32, cutoff: f32, half: usize) -> Vec<f32> {
    let mut taps: Vec<f32> = (0..2 * half)
        .map(|tap| {
            let x = tap as f32 - (half as f32 - 1.0) - offset;
            let angle = PI * x * cutoff;
            let sinc = if angle.abs() < 1e-6 {
                1.0
            } else {
                angle.sin() / angle
            };
            let window = 0.5 + 0.5 * (PI * x / half as f32).cos();
            sinc * window
        })
        .collect();
    let gain: f32 = taps.iter().sum();
    taps.iter_mut().for_each(|tap| *tap /= gain);
    taps
}

fn from_ulaw(byte: u8) -> i16 {
    let byte = !byte;
    let magnitude = ((i16::from(byte & 0x0f) << 3) + 0x84) << ((byte >> 4) & 7);
    let value = magnitude - 0x84;
    if byte & 0x80 == 0 { value } else { -value }
}

fn ulaw(sample: i16) -> u8 {
    let sign = if sample < 0 { 0x80 } else { 0 };
    let magnitude = sample.unsigned_abs().min(32_635) + 0x84;
    let exponent = 8 - magnitude.leading_zeros() as u8;
    let mantissa = (magnitude >> (exponent + 3)) as u8 & 0x0f;
    !(sign | exponent << 4 | mantissa)
}

fn from_alaw(byte: u8) -> i16 {
    let byte = byte ^ 0x55;
    let mantissa = (i16::from(byte & 0x0f) << 4) + 8;
    let value = match (byte >> 4) & 7 {
        0 => mantissa,
        exponent => (mantissa + 0x100) << (exponent - 1),
    };
    if byte & 0x80 == 0 { -value } else { value }
}

fn alaw(sample: i16) -> u8 {
    // Negative values are encoded by their ones' complement.
    let (sign, magnitude) = if sample < 0 {
        (0, !sample as u16)
    } else {
        (0x80, sample as u16)
    };
    let exponent = 8u8.saturating_sub(magnitude.leading_zeros() as u8);
    let shift = exponent.max(1) + 3;
    let mantissa = (magnitude >> shift) as u8 & 0x0f;
    (sign | exponent << 4 | mantissa) ^ 0x55
}
