//! Turning speech in audio and video into text, on this PC, with
//! [whisper.cpp](https://github.com/ggml-org/whisper.cpp).
//!
//! Forge decodes the recording itself (MP3, M4A, AAC, MP4, MOV, WAV, FLAC,
//! OGG), so there is no ffmpeg to install, and hands whisper.cpp a 16 kHz
//! WAV. On Windows, Settings > Reading files sets whisper.cpp and a model
//! up with one click; the GPU build is used when there is an NVIDIA card.

use crate::quiet::NoWindow;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use futures_util::StreamExt;
use regex::Regex;

use crate::reading::{Reader, Reading};

/// Whisper models Forge offers, and their size in MB.
pub const WHISPER_MODELS: &[(&str, u64)] = &[
    ("large-v3-turbo", 1624),
    ("medium", 1533),
    ("small", 488),
    ("base", 148),
];
/// Longest recording transcribed.
const MAX_SECONDS: f64 = 4.0 * 3600.0;
const RATE: u32 = 16_000;
const RELEASES: &str = "https://api.github.com/repos/ggml-org/whisper.cpp/releases/latest";

pub fn whisper_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("reading").join("whisper")
}

pub fn model_path(data_dir: &Path, model: &str) -> PathBuf {
    whisper_dir(data_dir)
        .join("models")
        .join(format!("ggml-{model}.bin"))
}

pub fn model_url(model: &str) -> String {
    format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-{model}.bin")
}

/// whisper.cpp's program: the one you named, the one Forge set up, or one
/// on the PATH.
pub fn find_program(configured: Option<&str>, data_dir: &Path) -> Option<PathBuf> {
    if let Some(p) = configured {
        let p = PathBuf::from(p);
        return p.is_file().then_some(p);
    }
    let names: &[&str] = if cfg!(windows) {
        &["whisper-cli.exe", "main.exe"]
    } else {
        &["whisper-cli", "main"]
    };
    let mut stack = vec![whisper_dir(data_dir).join("bin")];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| names.contains(&n))
            {
                return Some(p);
            }
        }
    }
    crate::tools::on_path("whisper-cli").or_else(|| crate::tools::on_path("whisper-cpp"))
}

/// Download `url` to `dest`, calling `progress(done, total)` as it goes.
pub async fn download(
    http: &reqwest::Client,
    url: &str,
    dest: &Path,
    progress: impl Fn(u64, u64),
) -> Result<()> {
    if let Some(d) = dest.parent() {
        std::fs::create_dir_all(d)?;
    }
    let resp = http
        .get(url)
        .header("User-Agent", "Forge")
        .send()
        .await
        .with_context(|| format!("fetching {url}"))?;
    if !resp.status().is_success() {
        bail!("{url} answered {}", resp.status());
    }
    let total = resp.content_length().unwrap_or(0);
    let part = dest.with_extension("part");
    let mut f = tokio::fs::File::create(&part)
        .await
        .with_context(|| format!("writing {}", part.display()))?;
    let mut done = 0u64;
    let mut body = resp.bytes_stream();
    let mut last = 0u64;
    while let Some(chunk) = body.next().await {
        let chunk = chunk.with_context(|| format!("fetching {url}"))?;
        tokio::io::AsyncWriteExt::write_all(&mut f, &chunk).await?;
        done += chunk.len() as u64;
        if done - last > 1024 * 1024 || done == total {
            progress(done, total);
            last = done;
        }
    }
    tokio::io::AsyncWriteExt::flush(&mut f).await?;
    drop(f);
    if total > 0 && done != total {
        let _ = std::fs::remove_file(&part);
        bail!("the download of {url} stopped part way; try again");
    }
    std::fs::rename(&part, dest)?;
    progress(done, total.max(done));
    Ok(())
}

/// Set up speech to text: whisper.cpp (on Windows) and a model.
/// `progress(what, done, total)` reports each download.
pub async fn setup(
    http: &reqwest::Client,
    data_dir: &Path,
    model: &str,
    configured: Option<&str>,
    progress: impl Fn(&str, u64, u64),
) -> Result<()> {
    if !WHISPER_MODELS.iter().any(|(n, _)| *n == model) {
        bail!("'{model}' is not a Whisper model Forge knows");
    }
    if find_program(configured, data_dir).is_none() {
        if !cfg!(windows) {
            bail!("install whisper.cpp (its whisper-cli program) and put it on the PATH, or give its path in Settings > Reading files");
        }
        install_whisper(http, data_dir, &progress).await?;
    }
    let dest = model_path(data_dir, model);
    if !dest.is_file() {
        download(http, &model_url(model), &dest, |d, t| {
            progress(&format!("Whisper model {model}"), d, t)
        })
        .await?;
    }
    Ok(())
}

/// Fetch whisper.cpp's Windows build from its latest release: the CUDA one
/// when there is an NVIDIA card and it starts, else the plain one.
async fn install_whisper(
    http: &reqwest::Client,
    data_dir: &Path,
    progress: &impl Fn(&str, u64, u64),
) -> Result<()> {
    let release: serde_json::Value = http
        .get(RELEASES)
        .header("User-Agent", "Forge")
        .send()
        .await
        .context("asking GitHub for the latest whisper.cpp")?
        .error_for_status()
        .context("asking GitHub for the latest whisper.cpp")?
        .json()
        .await?;
    let assets: Vec<(String, String)> = release["assets"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    Some((
                        x["name"].as_str()?.to_string(),
                        x["browser_download_url"].as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let pick = |want: &dyn Fn(&str) -> bool| {
        let mut v: Vec<&(String, String)> = assets.iter().filter(|(n, _)| want(n)).collect();
        v.sort_by(|a, b| b.0.cmp(&a.0));
        v.first().map(|x| (*x).clone())
    };
    let cpu = pick(&|n: &str| n == "whisper-bin-x64.zip")
        .ok_or_else(|| anyhow!("the latest whisper.cpp release has no Windows build; set it up yourself and give its path"))?;
    let gpu = nvml_wrapper::Nvml::init()
        .is_ok()
        .then(|| pick(&|n: &str| n.starts_with("whisper-cublas-12") && n.ends_with("-bin-x64.zip")))
        .flatten();
    let bin = whisper_dir(data_dir).join("bin");
    for (name, url) in gpu.into_iter().chain(std::iter::once(cpu)) {
        let _ = std::fs::remove_dir_all(&bin);
        let zip = whisper_dir(data_dir).join(&name);
        download(http, &url, &zip, |d, t| progress("whisper.cpp", d, t)).await?;
        let (z, b) = (zip.clone(), bin.clone());
        tokio::task::spawn_blocking(move || unpack(&z, &b))
            .await
            .map_err(|_| anyhow!("unpacking whisper.cpp stopped"))??;
        let _ = std::fs::remove_file(&zip);
        if let Some(p) = find_program(None, data_dir) {
            if starts(&p).await {
                return Ok(());
            }
        }
    }
    bail!("whisper.cpp was downloaded but does not start on this PC")
}

fn unpack(zip: &Path, to: &Path) -> Result<()> {
    let f = std::fs::File::open(zip)?;
    let mut z = zip::ZipArchive::new(f).context("the whisper.cpp download is damaged")?;
    std::fs::create_dir_all(to)?;
    for i in 0..z.len() {
        let mut e = z.by_index(i)?;
        // enclosed_name refuses paths that climb out of the folder.
        let Some(rel) = e.enclosed_name() else {
            continue;
        };
        let out = to.join(rel);
        if e.is_dir() {
            std::fs::create_dir_all(&out)?;
            continue;
        }
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p)?;
        }
        let mut f = std::fs::File::create(&out)?;
        std::io::copy(&mut e, &mut f)?;
    }
    Ok(())
}

async fn starts(program: &Path) -> bool {
    let run = tokio::process::Command::new(program)
        .no_window()
        .arg("--help")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    matches!(
        tokio::time::timeout(Duration::from_secs(20), run).await,
        Ok(Ok(s)) if s.success()
    )
}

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

fn clock(seconds: f64) -> String {
    let s = seconds.round() as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Transcribe a recording.
pub async fn transcribe(reader: &Reader, name: &str, bytes: &[u8]) -> Result<Reading> {
    let s = &reader.settings;
    if !s.speech {
        bail!("transcribing recordings is off in Settings > Reading files");
    }
    let program = find_program(s.whisper_program.as_deref(), &reader.data_dir).ok_or_else(|| {
        anyhow!("speech to text is not set up yet: choose Set up in Settings > Reading files (it downloads whisper.cpp and a model once)")
    })?;
    let model = model_path(&reader.data_dir, &s.whisper_model);
    if !model.is_file() {
        bail!(
            "the Whisper model {} is not downloaded yet: choose Set up in Settings > Reading files",
            s.whisper_model
        );
    }
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let b = bytes.to_vec();
    let (samples, seconds) = tokio::task::spawn_blocking(move || decode(b, &ext))
        .await
        .map_err(|_| anyhow!("decoding the recording stopped unexpectedly"))??;
    if samples.is_empty() {
        bail!("this recording has no sound");
    }
    let dir = reader.scratch_dir();
    std::fs::create_dir_all(&dir)?;
    let wav = dir.join(format!(
        "speech-{}.wav",
        std::process::id() ^ samples.len() as u32
    ));
    write_wav(&wav, &samples, RATE)?;
    let threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(1, 8))
        .unwrap_or(4);
    let mut cmd = tokio::process::Command::new(&program);
    cmd.no_window()
        .arg("-m")
        .arg(&model)
        .arg("-f")
        .arg(&wav)
        .args(["-l", "auto", "-np", "-t", &threads.to_string()])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    if let Some(dir) = program.parent() {
        // Its DLLs sit next to it.
        cmd.current_dir(dir);
    }
    let limit = Duration::from_secs_f64((seconds * 2.0).max(600.0) + 300.0);
    let out = tokio::time::timeout(limit, cmd.output()).await;
    let _ = std::fs::remove_file(&wav);
    let out = out
        .map_err(|_| {
            anyhow!(
                "whisper.cpp took longer than {} minutes",
                limit.as_secs() / 60
            )
        })?
        .context("starting whisper.cpp")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let last: Vec<&str> = err.lines().rev().take(3).collect();
        bail!(
            "whisper.cpp failed: {}",
            last.into_iter().rev().collect::<Vec<_>>().join(" ").trim()
        );
    }
    let text = tidy_transcript(&String::from_utf8_lossy(&out.stdout));
    Ok(Reading {
        kind: format!("recording, {}", clock(seconds)),
        how: format!(
            "{} of sound, transcribed by Whisper {} on this PC.",
            clock(seconds),
            s.whisper_model
        ),
        method: "whisper".into(),
        pages: None,
        text,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcript_lines_get_short_times() {
        let out = "[00:00:00.000 --> 00:00:04.200]   Taxi from the airport.\n[00:01:02.500 --> 00:01:05.000]  Thirty four dollars.\n[01:00:00.000 --> 01:00:01.000]   [BLANK_AUDIO]\n";
        assert_eq!(
            tidy_transcript(out),
            "[0:00] Taxi from the airport.\n[1:02] Thirty four dollars."
        );
    }

    #[test]
    fn wav_round_trips_through_the_decoder() {
        let dir = std::env::temp_dir().join(format!("forge-wav-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.wav");
        // One second of a 440 Hz tone at 44.1 kHz.
        let tone: Vec<f32> = (0..44_100)
            .map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / 44_100.0).sin() * 0.5)
            .collect();
        write_wav(&p, &tone, 44_100).unwrap();
        let (samples, seconds) = decode(std::fs::read(&p).unwrap(), "wav").unwrap();
        assert!((seconds - 1.0).abs() < 0.01, "{seconds}");
        assert!(
            (samples.len() as i64 - 16_000).abs() < 10,
            "{}",
            samples.len()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn resample_keeps_the_length_right() {
        let x = vec![0.5f32; 48_000];
        let y = resample(&x, 48_000, 16_000);
        assert_eq!(y.len(), 16_000);
        assert!(y.iter().all(|v| (*v - 0.5).abs() < 1e-6));
        assert_eq!(resample(&[1.0, 2.0], 8_000, 16_000).len(), 4);
    }

    #[test]
    fn clocks_read_naturally() {
        assert_eq!(clock(42.0), "0:42");
        assert_eq!(clock(3725.0), "1:02:05");
    }
}
