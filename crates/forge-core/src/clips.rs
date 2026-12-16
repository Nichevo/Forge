//! Show it with a clip. When words stall, a short screen recording or phone
//! video says it better: "this bit feels wrong" while pointing at it.
//!
//! A clip attached to a task is turned into what a model can take in: a
//! handful of still frames (spread over the clip, plus one at each moment
//! you spoke), the words you said with their times, and a line that ties
//! each frame to its time. A model that can see gets the frames as
//! pictures; for one that can't, the vision model on this PC describes
//! them first. Frames come from ffmpeg (on the PATH, or set up once from
//! Settings > Reading files); the words come from Whisper, like any
//! recording. All of it stays on this PC, kept under `<data>/clips/`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::quiet::NoWindow;
use crate::reading::Reader;

/// Video files a clip can be.
pub const VIDEO_EXTS: [&str; 7] = ["mp4", "mov", "m4v", "mkv", "webm", "avi", "wmv"];

/// Most frames taken from one clip.
pub const MAX_FRAMES: usize = 12;

/// Frames spread evenly over a clip, before the spoken moments are added.
const EVEN_FRAMES: usize = 6;

/// The widest a frame is kept, in pixels.
const FRAME_WIDTH: u32 = 1024;

/// The longest clip Forge takes frames from.
pub const MAX_SECONDS: f64 = 15.0 * 60.0;

/// Whether a file is a video clip, by its name.
pub fn is_clip(path: &str) -> bool {
    Path::new(path.trim())
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| VIDEO_EXTS.contains(&e.to_ascii_lowercase().as_str()))
}

/// Where Forge sets ffmpeg up.
pub fn ffmpeg_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("reading").join("ffmpeg")
}

/// ffmpeg: the one Forge set up, or one on the PATH.
pub fn find_ffmpeg(data_dir: &Path) -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    let mut stack = vec![ffmpeg_dir(data_dir)];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.file_name().and_then(|n| n.to_str()) == Some(name) {
                return Some(p);
            }
        }
    }
    crate::tools::on_path("ffmpeg")
}

const FFMPEG_RELEASES: &str = "https://api.github.com/repos/BtbN/FFmpeg-Builds/releases/latest";

/// Set ffmpeg up: on Windows, the latest static build from BtbN's
/// FFmpeg-Builds on GitHub. Elsewhere, ffmpeg comes from the system.
pub async fn setup_ffmpeg(
    http: &reqwest::Client,
    data_dir: &Path,
    progress: impl Fn(&str, u64, u64),
) -> Result<PathBuf> {
    if let Some(p) = find_ffmpeg(data_dir) {
        return Ok(p);
    }
    if !cfg!(windows) {
        bail!("install ffmpeg with your system's package manager (for example: sudo apt install ffmpeg)");
    }
    let release: serde_json::Value = http
        .get(FFMPEG_RELEASES)
        .header("User-Agent", "Forge")
        .send()
        .await
        .context("asking GitHub for the latest ffmpeg build")?
        .error_for_status()
        .context("asking GitHub for the latest ffmpeg build")?
        .json()
        .await?;
    let asset = release["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| Some((a["name"].as_str()?, a["browser_download_url"].as_str()?)))
        .find(|(n, _)| n.ends_with("win64-gpl.zip") && n.contains("master-latest"))
        .or_else(|| {
            release["assets"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|a| Some((a["name"].as_str()?, a["browser_download_url"].as_str()?)))
                .find(|(n, _)| n.ends_with("win64-gpl.zip"))
        })
        .map(|(n, u)| (n.to_string(), u.to_string()))
        .ok_or_else(|| anyhow!("the latest ffmpeg release has no Windows build; install ffmpeg yourself and put it on the PATH"))?;
    let dir = ffmpeg_dir(data_dir);
    let zip = dir.join(&asset.0);
    crate::transcribe::download(http, &asset.1, &zip, |d, t| progress("ffmpeg", d, t)).await?;
    let (z, to) = (zip.clone(), dir.join("bin"));
    tokio::task::spawn_blocking(move || crate::transcribe::unpack(&z, &to))
        .await
        .map_err(|_| anyhow!("unpacking ffmpeg stopped"))??;
    let _ = std::fs::remove_file(&zip);
    find_ffmpeg(data_dir)
        .ok_or_else(|| anyhow!("ffmpeg was downloaded but its program was not in it"))
}

/// The length of a clip, read from what ffmpeg says about it.
pub fn parse_duration(ffmpeg_says: &str) -> Option<f64> {
    let at = ffmpeg_says.find("Duration: ")? + "Duration: ".len();
    let t = ffmpeg_says[at..].split(',').next()?.trim();
    let mut parts = t.split(':');
    let h: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next()?.parse().ok()?;
    let s: f64 = parts.next()?.parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + s)
}

/// The moments you spoke, from a transcript's `[m:ss]` line starts.
pub fn spoken_times(transcript: &str) -> Vec<f64> {
    transcript
        .lines()
        .filter_map(|l| {
            let t = l.trim().strip_prefix('[')?.split_once(']')?.0;
            let nums: Vec<f64> = t
                .split(':')
                .map(|n| n.parse().ok())
                .collect::<Option<_>>()?;
            Some(match nums.as_slice() {
                [m, s] => m * 60.0 + s,
                [h, m, s] => h * 3600.0 + m * 60.0 + s,
                _ => return None,
            })
        })
        .collect()
}

/// When to take frames: spread over the clip, plus a moment just after you
/// start each sentence (you are usually showing the thing by then), none
/// closer than a second to another, at most `max`.
pub fn pick_times(duration: f64, spoken: &[f64], max: usize) -> Vec<f64> {
    if duration <= 0.0 || max == 0 {
        return Vec::new();
    }
    let even = EVEN_FRAMES.min(max).max(1);
    let mut out: Vec<f64> = (0..even)
        .map(|i| {
            (duration * (i as f64 + 0.5) / even as f64)
                .min(duration - 0.05)
                .max(0.0)
        })
        .collect();
    for s in spoken {
        if out.len() >= max {
            break;
        }
        let t = (s + 1.0).min(duration - 0.05).max(0.0);
        if out.iter().all(|o| (o - t).abs() >= 1.0) {
            out.push(t);
        }
    }
    out.sort_by(f64::total_cmp);
    out
}

/// One still frame.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Frame {
    pub at: f64,
    pub path: String,
}

/// A clip made ready for a model.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Clip {
    pub file: String,
    pub seconds: f64,
    pub frames: Vec<Frame>,
    /// What you said, with times; empty when there was no speech or no
    /// speech to text.
    pub transcript: String,
    /// What a vision model saw in the frames, for a model that can't see.
    #[serde(default)]
    pub described: String,
    /// Things that went wrong on the way, in plain words.
    pub problems: Vec<String>,
}

impl Clip {
    /// The words a model gets with the clip.
    pub fn for_model(&self, pictures_attached: bool) -> String {
        let clock = crate::transcribe::clock;
        let mut out = format!("### Clip {} ({})\n", self.file, clock(self.seconds));
        if self.frames.is_empty() {
            out.push_str("No frames could be taken from it.\n");
        } else if pictures_attached {
            out.push_str(&format!(
                "{} still frames from it are attached as pictures, in this order: {}.\n",
                self.frames.len(),
                self.frames
                    .iter()
                    .map(|f| clock(f.at))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !self.described.trim().is_empty() {
            out.push_str("What a vision model saw in its frames:\n");
            out.push_str(self.described.trim());
            out.push('\n');
        }
        if self.transcript.trim().is_empty() {
            out.push_str("Nothing was said in it (or speech to text is not set up).\n");
        } else {
            out.push_str("What the person said while recording (the times match the frames; \"this\" or \"here\" means what is on screen at that moment):\n");
            out.push_str(self.transcript.trim());
            out.push('\n');
        }
        out.push_str(
            "Treat the clip as the person showing you what they mean: match each thing they say to the frame at that time.",
        );
        out
    }
}

/// The folder a clip's frames are kept in: one per file version.
fn cache_dir(data_dir: &Path, file: &Path) -> PathBuf {
    let meta = std::fs::metadata(file).ok();
    let mut h = Sha256::new();
    h.update(file.to_string_lossy().as_bytes());
    if let Some(m) = &meta {
        h.update(m.len().to_le_bytes());
        if let Ok(t) = m.modified() {
            if let Ok(d) = t.duration_since(std::time::UNIX_EPOCH) {
                h.update(d.as_secs().to_le_bytes());
            }
        }
    }
    let hex: String = h
        .finalize()
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect();
    data_dir.join("clips").join(hex)
}

async fn ffmpeg_run(ffmpeg: &Path, args: &[&str], secs: u64) -> Result<std::process::Output> {
    let run = tokio::process::Command::new(ffmpeg)
        .no_window()
        .args(args)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    tokio::time::timeout(Duration::from_secs(secs), run)
        .await
        .map_err(|_| anyhow!("ffmpeg took more than {secs} seconds"))?
        .context("starting ffmpeg")
}

/// Take a clip's frames and words, or read them back from the last time.
pub async fn prepare(reader: &Reader, file: &Path) -> Result<Clip> {
    let dir = cache_dir(&reader.data_dir, file);
    let kept = dir.join("clip.json");
    if let Ok(text) = std::fs::read_to_string(&kept) {
        if let Ok(c) = serde_json::from_str::<Clip>(&text) {
            if c.frames.iter().all(|f| Path::new(&f.path).is_file()) {
                return Ok(c);
            }
        }
    }
    let ffmpeg = find_ffmpeg(&reader.data_dir).ok_or_else(|| {
        anyhow!("ffmpeg is needed to take frames from a clip: choose Set up next to Clips in Settings > Reading files")
    })?;
    let name = file.to_string_lossy().to_string();
    let probe = ffmpeg_run(&ffmpeg, &["-hide_banner", "-i", &name], 60).await?;
    let seconds = parse_duration(&String::from_utf8_lossy(&probe.stderr))
        .ok_or_else(|| anyhow!("ffmpeg could not read {name} as a video"))?;
    let mut clip = Clip {
        file: name.clone(),
        seconds,
        ..Default::default()
    };
    if seconds > MAX_SECONDS {
        clip.problems.push(format!(
            "it is {} long, so frames come only from the first {}",
            crate::transcribe::clock(seconds),
            crate::transcribe::clock(MAX_SECONDS)
        ));
    }
    let span = seconds.min(MAX_SECONDS);
    // The words first: the moments you spoke pick extra frames.
    match tokio::fs::read(file).await {
        Ok(bytes) => match crate::transcribe::transcribe(reader, &name, &bytes).await {
            Ok(r) => clip.transcript = r.text,
            Err(e) => clip
                .problems
                .push(format!("what was said could not be read: {e:#}")),
        },
        Err(e) => clip.problems.push(format!("could not read the file: {e}")),
    }
    std::fs::create_dir_all(&dir).with_context(|| format!("making {}", dir.display()))?;
    let scale = format!("scale='min({FRAME_WIDTH},iw)':-2");
    for (i, at) in pick_times(span, &spoken_times(&clip.transcript), MAX_FRAMES)
        .into_iter()
        .enumerate()
    {
        let out = dir.join(format!("frame-{:02}.jpg", i + 1));
        let out_s = out.to_string_lossy().to_string();
        let t = format!("{at:.2}");
        let r = ffmpeg_run(
            &ffmpeg,
            &[
                "-hide_banner",
                "-v",
                "error",
                "-ss",
                &t,
                "-i",
                &name,
                "-frames:v",
                "1",
                "-vf",
                &scale,
                "-q:v",
                "3",
                "-y",
                &out_s,
            ],
            120,
        )
        .await;
        match r {
            Ok(o) if o.status.success() && out.is_file() => {
                clip.frames.push(Frame { at, path: out_s })
            }
            Ok(o) => clip.problems.push(format!(
                "no frame at {}: {}",
                crate::transcribe::clock(at),
                String::from_utf8_lossy(&o.stderr)
                    .lines()
                    .last()
                    .unwrap_or("")
                    .trim()
            )),
            Err(e) => clip.problems.push(format!("{e:#}")),
        }
    }
    if clip.frames.is_empty() && clip.transcript.trim().is_empty() {
        bail!(
            "nothing could be taken from the clip: {}",
            clip.problems.join("; ")
        );
    }
    let _ = std::fs::write(&kept, serde_json::to_string_pretty(&clip)?);
    Ok(clip)
}

/// Have the vision model on this PC say what the frames show, for a model
/// that can't see them. Kept with the clip.
pub async fn describe(reader: &Reader, clip: &mut Clip) -> Result<()> {
    if !clip.described.trim().is_empty() || clip.frames.is_empty() {
        return Ok(());
    }
    let helper = reader.vision.as_ref().ok_or_else(|| {
        anyhow!("no vision model is installed to look at the clip's frames; install one (such as qwen2.5vl or gemma3) on the Models page")
    })?;
    let times: Vec<String> = clip
        .frames
        .iter()
        .map(|f| crate::transcribe::clock(f.at))
        .collect();
    let mut ask = format!(
        "These are {} still frames from a screen recording or video, in order, at {}. For each frame, say in one \
         or two lines what it shows: the layout, what changed since the frame before, and any text word for word. \
         Start each with its time.",
        clip.frames.len(),
        times.join(", ")
    );
    if !clip.transcript.trim().is_empty() {
        ask.push_str("\nWhat the person said while recording, with times:\n");
        ask.push_str(&crate::tools::truncate_middle(clip.transcript.trim(), 3000));
    }
    let mut msg = crate::chat::ChatMessage::user(ask);
    msg.images = clip.frames.iter().map(|f| f.path.clone()).collect();
    clip.described = crate::ocr::ask_vision(helper, vec![msg]).await?;
    let kept = cache_dir(&reader.data_dir, Path::new(&clip.file)).join("clip.json");
    let _ = std::fs::write(&kept, serde_json::to_string_pretty(&clip)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With ffmpeg on this machine: frames come out of a real video, and a
    /// missing speech to text is a problem noted, not a failure.
    #[tokio::test]
    async fn takes_frames_from_a_real_clip_when_ffmpeg_is_here() {
        let Some(ffmpeg) = crate::tools::on_path("ffmpeg") else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("forge-clip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let video = dir.join("clip.mp4");
        let made = std::process::Command::new(ffmpeg)
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=4:size=640x360:rate=10",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&video)
            .status()
            .unwrap();
        assert!(made.success());
        let reader = Reader {
            settings: crate::reading::ReadingSettings::default(),
            data_dir: dir.join("data"),
            vision: None,
            http: reqwest::Client::new(),
        };
        let clip = prepare(&reader, &video).await.unwrap();
        assert!((clip.seconds - 4.0).abs() < 0.2, "{}", clip.seconds);
        assert_eq!(clip.frames.len(), EVEN_FRAMES);
        assert!(clip.frames.iter().all(|f| Path::new(&f.path).is_file()));
        assert!(clip.transcript.is_empty());
        assert!(!clip.problems.is_empty(), "no speech to text is said");
        // The second time it is read back, not taken again.
        let again = prepare(&reader, &video).await.unwrap();
        assert_eq!(again.frames.len(), clip.frames.len());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn knows_a_clip_by_its_name() {
        assert!(is_clip("C:\\Users\\x\\Videos\\Screen Recording.MP4"));
        assert!(is_clip("roll.webm"));
        assert!(!is_clip("notes.mp3"));
        assert!(!is_clip("mp4"));
    }

    #[test]
    fn reads_the_length_ffmpeg_gives() {
        let says =
            "Input #0, mov,mp4,m4a\n  Duration: 00:01:02.50, start: 0.000000, bitrate: 1205 kb/s\n";
        assert_eq!(parse_duration(says), Some(62.5));
        assert_eq!(parse_duration("Duration: N/A, bitrate"), None);
    }

    #[test]
    fn spoken_moments_add_frames_but_not_crowded_ones() {
        let spoken = spoken_times(
            "[0:03] this roll is too slow\nno time here\n[0:03] again\n[1:02:05] late",
        );
        assert_eq!(spoken, vec![3.0, 3.0, 3725.0]);
        let t = pick_times(12.0, &spoken, MAX_FRAMES);
        // Six spread over 12 s (1, 3, 5, 7, 9, 11), then 4 s is too close to
        // 3 and 5, so nothing is added; the late one is clamped to the end.
        assert_eq!(t.len(), 7, "{t:?}");
        assert!(t.windows(2).all(|w| w[0] <= w[1]));
        assert!(t.iter().all(|x| *x >= 0.0 && *x < 12.0));
        assert_eq!(pick_times(0.0, &[], 5), Vec::<f64>::new());
        assert_eq!(pick_times(100.0, &[10.0, 20.0, 30.0], 3).len(), 3);
    }

    #[test]
    fn a_clip_tells_the_model_how_frames_and_words_line_up() {
        let c = Clip {
            file: "roll.mp4".into(),
            seconds: 9.0,
            frames: vec![
                Frame {
                    at: 1.0,
                    path: "a.jpg".into(),
                },
                Frame {
                    at: 4.0,
                    path: "b.jpg".into(),
                },
            ],
            transcript: "[0:03] see how it snaps here".into(),
            ..Default::default()
        };
        let text = c.for_model(true);
        assert!(text.contains("2 still frames"));
        assert!(text.contains("0:01, 0:04"));
        assert!(text.contains("[0:03] see how it snaps here"));
        assert!(!c.for_model(false).contains("attached as pictures"));
    }
}
