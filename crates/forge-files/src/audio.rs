//! Audio and video: decoded to 16 kHz mono samples for Whisper, written as
//! WAV, and the transcript tidied.

use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use regex::Regex;

/// Longest recording transcribed.
pub const MAX_SECONDS: f64 = 4.0 * 3600.0;

pub const RATE: u32 = 16_000;

/// Decode a recording to 16 kHz mono samples, and its length in seconds.
pub fn decode(bytes: Vec<u8>, ext: &str) -> Result<(Vec<f32>, f64)> {
    use symphonia::core::audio::SampleBuffer;
    use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
    use symphonia::core::errors::Error as SymErr;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;

    let mss = MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes)), Default::default());
    let mut hint = Hint::new();
    hint.with_extension(ext);
    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .map_err(|_| anyhow!("this recording's format is not one Forge can open (it reads MP3, M4A, AAC, MP4, MOV, WAV, FLAC and OGG)"))?;
    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| anyhow!("this file has no sound in it"))?;
    let id = track.id;
    let rate = track.codec_params.sample_rate.unwrap_or(44_100);
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|_| anyhow!("this recording's sound is coded in a way Forge can't open (Opus and some video sound are not supported)"))?;
    let mut mono: Vec<f32> = Vec::new();
    let max = (MAX_SECONDS * rate as f64) as usize;
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymErr::IoError(_)) | Err(SymErr::ResetRequired) => break,
            Err(e) => return Err(anyhow!("the recording could not be read: {e}")),
        };
        if packet.track_id() != id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymErr::DecodeError(_)) => continue,
            Err(e) => return Err(anyhow!("the recording could not be read: {e}")),
        };
        let spec = *decoded.spec();
        let ch = spec.channels.count().max(1);
        let mut buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        buf.copy_interleaved_ref(decoded);
        for frame in buf.samples().chunks(ch) {
            mono.push(frame.iter().sum::<f32>() / ch as f32);
        }
        if mono.len() > max {
            bail!(
                "this recording is longer than {} hours; cut it into parts",
                MAX_SECONDS / 3600.0
            );
        }
    }
    let seconds = mono.len() as f64 / rate as f64;
    Ok((resample(&mono, rate, RATE), seconds))
}

/// Change the sample rate, averaging when going down so speech stays clear.
pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() {
        return input.to_vec();
    }
    let ratio = from as f64 / to as f64;
    let n = (input.len() as f64 / ratio).floor() as usize;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let start = i as f64 * ratio;
        if ratio > 1.0 {
            // Average the samples this one stands for (a simple low-pass).
            let (a, b) = (start as usize, ((start + ratio) as usize).min(input.len()));
            let s = &input[a..b.max(a + 1).min(input.len())];
            out.push(s.iter().sum::<f32>() / s.len().max(1) as f32);
        } else {
            let a = start as usize;
            let t = (start - a as f64) as f32;
            let x0 = input[a];
            let x1 = *input.get(a + 1).unwrap_or(&x0);
            out.push(x0 + (x1 - x0) * t);
        }
    }
    out
}

/// A 16-bit mono WAV file.
pub fn write_wav(path: &Path, samples: &[f32], rate: u32) -> Result<()> {
    let data_len = (samples.len() * 2) as u32;
    let mut b = Vec::with_capacity(44 + data_len as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data_len).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&rate.to_le_bytes());
    b.extend_from_slice(&(rate * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        b.extend_from_slice(&v.to_le_bytes());
    }
    std::fs::write(path, b).with_context(|| format!("writing {}", path.display()))
}

/// whisper.cpp's lines, `[00:01:02.000 --> 00:01:05.500]  text`, as
/// `[1:02] text`.
pub fn tidy_transcript(out: &str) -> String {
    let re =
        Regex::new(r"^\[(\d+):(\d+):(\d+)\.\d+\s*-->\s*[\d:.]+\]\s*(.*)$").expect("valid regex");
    let mut lines = Vec::new();
    for l in out.lines() {
        let l = l.trim();
        if let Some(c) = re.captures(l) {
            let (h, m, s): (u32, u32, u32) = (
                c[1].parse().unwrap_or(0),
                c[2].parse().unwrap_or(0),
                c[3].parse().unwrap_or(0),
            );
            let text = c[4].trim();
            if text.is_empty() || text == "[BLANK_AUDIO]" {
                continue;
            }
            let at = if h > 0 {
                format!("{h}:{m:02}:{s:02}")
            } else {
                format!("{m}:{s:02}")
            };
            lines.push(format!("[{at}] {text}"));
        } else if !l.is_empty() && !l.starts_with("whisper_") && !l.starts_with("main:") {
            lines.push(l.to_string());
        }
    }
    lines.join("\n")
}

pub fn clock(seconds: f64) -> String {
    let s = seconds.round() as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}
