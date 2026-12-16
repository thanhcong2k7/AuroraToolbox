use std::io::{BufRead, BufReader, Cursor};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use gtk4::glib;
use image::ImageFormat;
use serde::Deserialize;

use crate::bg;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbnailEntry {
    pub id: String,
    pub url: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

impl ThumbnailEntry {
    pub fn display_label(&self) -> String {
        match (self.width, self.height) {
            (Some(w), Some(h)) if !self.id.is_empty() => format!("{w}×{h} ({})", self.id),
            (Some(w), Some(h)) => format!("{w}×{h}"),
            _ if !self.id.is_empty() => self.id.clone(),
            _ => "Thumbnail".to_string(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatKind {
    VideoAndAudio,
    VideoOnly,
    AudioOnly,
}

#[derive(Clone, Debug)]
pub struct MediaFormat {
    pub format_id: String,
    pub ext: String,
    pub resolution: String,
    pub fps: Option<f64>,
    pub vcodec: String,
    pub acodec: String,
    pub abr: Option<f64>,
    pub tbr: Option<f64>,
    pub filesize: Option<u64>,
    pub format_note: String,
}

impl MediaFormat {
    pub fn kind(&self) -> FormatKind {
        let has_v = !self.vcodec.is_empty() && self.vcodec != "none";
        let has_a = !self.acodec.is_empty() && self.acodec != "none";
        match (has_v, has_a) {
            (true, false) => FormatKind::VideoOnly,
            (false, true) => FormatKind::AudioOnly,
            (true, true) => FormatKind::VideoAndAudio,
            (false, false) => {
                if self.resolution == "audio only" {
                    FormatKind::AudioOnly
                } else {
                    FormatKind::VideoAndAudio
                }
            }
        }
    }

    pub fn display_label(&self) -> String {
        let kind_tag = match self.kind() {
            FormatKind::VideoAndAudio => "V+A",
            FormatKind::VideoOnly => "Video",
            FormatKind::AudioOnly => "Audio",
        };
        let mut parts = vec![
            format!("[{}]", self.format_id),
            kind_tag.to_string(),
            self.ext.to_ascii_uppercase(),
        ];

        if self.kind() == FormatKind::AudioOnly {
            if let Some(abr) = self.abr.or(self.tbr) {
                parts.push(format!("{abr:.0} kbps"));
            }
            if !self.acodec.is_empty() && self.acodec != "none" {
                parts.push(self.acodec.clone());
            }
        } else {
            if !self.resolution.is_empty() && self.resolution != "audio only" {
                if let Some(fps) = self.fps.filter(|f| *f > 0.0) {
                    parts.push(format!("{} @ {fps:.0}fps", self.resolution));
                } else {
                    parts.push(self.resolution.clone());
                }
            }
            if !self.vcodec.is_empty() && self.vcodec != "none" {
                parts.push(self.vcodec.clone());
            }
            if !self.acodec.is_empty() && self.acodec != "none" {
                parts.push(format!("+ {}", self.acodec));
            }
            if let Some(tbr) = self.tbr {
                parts.push(format!("{tbr:.0} kbps"));
            }
        }

        if let Some(sz) = self.filesize {
            parts.push(format_bytes(sz));
        }
        if !self.format_note.is_empty() {
            parts.push(format!("({})", self.format_note));
        }

        parts.join("  ·  ")
    }
}

#[derive(Clone, Debug, Default)]
pub struct MediaInfo {
    pub id: String,
    pub extractor: String,
    pub title: String,
    pub uploader: String,
    pub channel: String,
    pub upload_date: String,
    pub duration_string: String,
    pub view_count: Option<u64>,
    pub like_count: Option<u64>,
    pub comment_count: Option<u64>,
    pub description: String,
    pub tags: Vec<String>,
    pub categories: Vec<String>,
    pub thumbnail_url: Option<String>,
    pub thumbnails: Vec<ThumbnailEntry>,
    pub formats: Vec<MediaFormat>,
    pub raw_json: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadMode {
    BestVideoAudio,
    BestAudioOnly,
    SelectedFormat { format_id: String, kind: FormatKind },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputConversion {
    Original,
    Mp4,
    Mkv,
    Webm,
    Mov,
    Mp3,
    M4a,
    Flac,
    Wav,
    Opus,
    Ogg,
    Aac,
}

impl OutputConversion {
    pub fn is_audio(self) -> bool {
        matches!(
            self,
            Self::Mp3 | Self::M4a | Self::Flac | Self::Wav | Self::Opus | Self::Ogg | Self::Aac
        )
    }

    pub fn ext(self) -> Option<&'static str> {
        match self {
            Self::Original => None,
            Self::Mp4 => Some("mp4"),
            Self::Mkv => Some("mkv"),
            Self::Webm => Some("webm"),
            Self::Mov => Some("mov"),
            Self::Mp3 => Some("mp3"),
            Self::M4a => Some("m4a"),
            Self::Flac => Some("flac"),
            Self::Wav => Some("wav"),
            Self::Opus => Some("opus"),
            Self::Ogg => Some("vorbis"),
            Self::Aac => Some("aac"),
        }
    }

    pub fn supports_thumbnail_embed(self) -> bool {
        !matches!(self, Self::Wav | Self::Ogg)
    }
}

#[derive(Clone, Debug)]
pub struct DownloadRequest {
    pub url: String,
    pub output_dir: PathBuf,
    pub mode: DownloadMode,
    pub conversion: OutputConversion,
    pub embed_metadata: bool,
    pub embed_thumbnail: bool,
}

#[derive(Clone, Debug)]
pub enum DownloadUpdate {
    Status(String),
    Finished(Result<String, String>),
}

fn binary_candidates(name: &str, windows: bool) -> Vec<String> {
    if windows {
        vec![
            format!("{name}.exe"),
            format!("{name}.cmd"),
            format!("{name}.bat"),
            name.to_string(),
        ]
    } else {
        vec![name.to_string()]
    }
}

fn find_binary_in_dirs(name: &str, dirs: &[PathBuf], windows: bool) -> Option<PathBuf> {
    let candidates = binary_candidates(name, windows);
    for dir in dirs {
        for cand in &candidates {
            let path = dir.join(cand);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

fn find_binary(name: &str, fallbacks: &[&str]) -> Option<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(path_var) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path_var));
    }
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        dirs.push(PathBuf::from(home).join(".local").join("bin"));
    }
    for fb in fallbacks {
        if let Some(parent) = Path::new(fb).parent() {
            dirs.push(parent.to_path_buf());
        }
    }

    if let Some(found) = find_binary_in_dirs(name, &dirs, cfg!(windows)) {
        return Some(found);
    }

    for fb in fallbacks {
        let p = PathBuf::from(fb);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

pub fn find_yt_dlp() -> Option<PathBuf> {
    if cfg!(windows) {
        find_binary("yt-dlp", &[])
    } else {
        find_binary("yt-dlp", &["/usr/local/bin/yt-dlp", "/usr/bin/yt-dlp"])
    }
}

pub fn find_ffmpeg() -> Option<PathBuf> {
    if cfg!(windows) {
        find_binary("ffmpeg", &[])
    } else {
        find_binary("ffmpeg", &["/usr/local/bin/ffmpeg", "/usr/bin/ffmpeg"])
    }
}

pub fn detect_tools_summary() -> String {
    match (find_yt_dlp().is_some(), find_ffmpeg().is_some()) {
        (true, true) => "Ready (yt-dlp & ffmpeg available)".to_string(),
        (true, false) => "Ready (yt-dlp found; ffmpeg missing — format conversion limited)".to_string(),
        (false, _) if cfg!(windows) => "yt-dlp not found on PATH".to_string(),
        (false, _) => "yt-dlp not found on PATH or ~/.local/bin".to_string(),
    }
}

pub fn default_downloads_dir() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let dl = PathBuf::from(&home).join("Downloads");
        if dl.is_dir() {
            return dl;
        }
        return PathBuf::from(home);
    }
    PathBuf::from(".")
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn format_count(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.1}B", (n as f64) / 1e9)
    } else if n >= 1_000_000 {
        format!("{:.1}M", (n as f64) / 1e6)
    } else if n >= 1_000 {
        format!("{:.1}K", (n as f64) / 1e3)
    } else {
        n.to_string()
    }
}

#[derive(Deserialize)]
struct RawThumb {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
}

#[derive(Deserialize)]
struct RawFormat {
    #[serde(default)]
    format_id: Option<String>,
    #[serde(default)]
    ext: Option<String>,
    #[serde(default)]
    resolution: Option<String>,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
    #[serde(default)]
    fps: Option<f64>,
    #[serde(default)]
    vcodec: Option<String>,
    #[serde(default)]
    acodec: Option<String>,
    #[serde(default)]
    abr: Option<f64>,
    #[serde(default)]
    tbr: Option<f64>,
    #[serde(default)]
    filesize: Option<u64>,
    #[serde(default)]
    filesize_approx: Option<u64>,
    #[serde(default)]
    format_note: Option<String>,
}

#[derive(Deserialize)]
struct RawMediaInfo {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    extractor_key: Option<String>,
    #[serde(default)]
    extractor: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    uploader: Option<String>,
    #[serde(default)]
    channel: Option<String>,
    #[serde(default)]
    upload_date: Option<String>,
    #[serde(default)]
    duration_string: Option<String>,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    view_count: Option<u64>,
    #[serde(default)]
    like_count: Option<u64>,
    #[serde(default)]
    comment_count: Option<u64>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    tags: Option<Vec<String>>,
    #[serde(default)]
    categories: Option<Vec<String>>,
    #[serde(default)]
    thumbnail: Option<String>,
    #[serde(default)]
    thumbnails: Option<Vec<RawThumb>>,
    #[serde(default)]
    formats: Option<Vec<RawFormat>>,
}

fn format_upload_date(raw: &str) -> String {
    if raw.len() == 8 && raw.bytes().all(|b| b.is_ascii_digit()) {
        format!("{}-{}-{}", &raw[0..4], &raw[4..6], &raw[6..8])
    } else {
        raw.to_string()
    }
}

fn format_duration_secs(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub fn parse_ytdlp_json(raw: &str) -> Result<MediaInfo, String> {
    let parsed: RawMediaInfo =
        serde_json::from_str(raw).map_err(|e| format!("Failed to parse metadata JSON: {e}"))?;

    let raw_json = serde_json::from_str::<serde_json::Value>(raw)
        .and_then(|v| serde_json::to_string_pretty(&v))
        .unwrap_or_else(|_| raw.to_string());

    let mut thumbnails: Vec<ThumbnailEntry> = parsed
        .thumbnails
        .unwrap_or_default()
        .into_iter()
        .filter_map(|t| {
            let url = t.url.filter(|u| !u.is_empty())?;
            Some(ThumbnailEntry {
                id: t.id.unwrap_or_default(),
                url,
                width: t.width,
                height: t.height,
            })
        })
        .collect();

    thumbnails.sort_by(|a, b| {
        let area_a = (a.width.unwrap_or(0) as u64) * (a.height.unwrap_or(0) as u64);
        let area_b = (b.width.unwrap_or(0) as u64) * (b.height.unwrap_or(0) as u64);
        area_b.cmp(&area_a)
    });

    // Deduplicate identical URLs while preserving highest-res order
    let mut seen_urls = Vec::new();
    thumbnails.retain(|t| {
        if seen_urls.contains(&t.url) {
            false
        } else {
            seen_urls.push(t.url.clone());
            true
        }
    });

    let all_formats: Vec<MediaFormat> = parsed
        .formats
        .unwrap_or_default()
        .into_iter()
        .filter_map(|f| {
            let format_id = f.format_id.filter(|s| !s.is_empty())?;
            let ext = f.ext.unwrap_or_default();
            let vcodec = f.vcodec.unwrap_or_else(|| "none".to_string());
            let acodec = f.acodec.unwrap_or_else(|| "none".to_string());
            let resolution = f.resolution.unwrap_or_else(|| match (f.width, f.height) {
                (Some(w), Some(h)) => format!("{w}x{h}"),
                _ if vcodec == "none" && acodec != "none" => "audio only".to_string(),
                _ => String::new(),
            });
            Some(MediaFormat {
                format_id,
                ext,
                resolution,
                fps: f.fps,
                vcodec,
                acodec,
                abr: f.abr,
                tbr: f.tbr,
                filesize: f.filesize.or(f.filesize_approx),
                format_note: f.format_note.unwrap_or_default(),
            })
        })
        .collect();

    let non_storyboard: Vec<MediaFormat> = all_formats
        .iter()
        .filter(|f| f.ext != "mhtml" && !f.format_note.eq_ignore_ascii_case("storyboard"))
        .cloned()
        .collect();
    let mut formats = if non_storyboard.is_empty() {
        all_formats
    } else {
        non_storyboard
    };
    formats.reverse(); // Highest quality / newest formats near the top

    let thumbnail_url = parsed
        .thumbnail
        .filter(|u| !u.is_empty())
        .or_else(|| thumbnails.first().map(|t| t.url.clone()));

    let duration_string = parsed
        .duration_string
        .filter(|s| !s.is_empty())
        .or_else(|| parsed.duration.map(format_duration_secs))
        .unwrap_or_default();

    let upload_date = parsed
        .upload_date
        .as_deref()
        .map(format_upload_date)
        .unwrap_or_default();

    Ok(MediaInfo {
        id: parsed.id.unwrap_or_default(),
        extractor: parsed
            .extractor_key
            .or(parsed.extractor)
            .unwrap_or_else(|| "Media".to_string()),
        title: parsed.title.unwrap_or_else(|| "Untitled".to_string()),
        uploader: parsed.uploader.unwrap_or_default(),
        channel: parsed.channel.unwrap_or_default(),
        upload_date,
        duration_string,
        view_count: parsed.view_count,
        like_count: parsed.like_count,
        comment_count: parsed.comment_count,
        description: parsed.description.unwrap_or_default(),
        tags: parsed.tags.unwrap_or_default(),
        categories: parsed.categories.unwrap_or_default(),
        thumbnail_url,
        thumbnails,
        formats,
        raw_json,
    })
}

pub fn fetch_media_info(url: &str) -> Result<MediaInfo, String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("Please enter a media URL".to_string());
    }
    let yt_dlp = find_yt_dlp().ok_or_else(|| "yt-dlp binary not found".to_string())?;

    let output = Command::new(yt_dlp)
        .args(["--dump-single-json", "--no-playlist", "--no-warnings", "--", trimmed])
        .output()
        .map_err(|e| format!("Failed to launch yt-dlp: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let msg = stderr
            .lines()
            .rfind(|l| !l.trim().is_empty())
            .unwrap_or("yt-dlp failed to extract metadata");
        return Err(msg.to_string());
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_ytdlp_json(&stdout)
}

pub fn fetch_thumbnail_png(url: &str) -> Result<(Vec<u8>, Vec<u8>), String> {
    let output = Command::new("curl")
        .args(["-fsSL", "--max-time", "20", "--", url])
        .output()
        .map_err(|e| format!("Failed to run curl for thumbnail: {e}"))?;

    if !output.status.success() {
        return Err("Failed to download thumbnail image".to_string());
    }
    let raw_bytes = output.stdout;
    let img = image::load_from_memory(&raw_bytes)
        .map_err(|e| format!("Failed to decode thumbnail image: {e}"))?;
    let mut png_bytes = Vec::new();
    img.write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
        .map_err(|e| format!("Failed to convert thumbnail to PNG: {e}"))?;
    Ok((raw_bytes, png_bytes))
}

pub fn build_ytdlp_args(req: &DownloadRequest, ffmpeg_path: Option<&Path>) -> Vec<String> {
    let mut args = vec![
        "--newline".to_string(),
        "--no-playlist".to_string(),
        "--no-warnings".to_string(),
        "-P".to_string(),
        req.output_dir.to_string_lossy().into_owned(),
        "-o".to_string(),
        "%(title)s [%(id)s].%(ext)s".to_string(),
    ];

    if let Some(ff) = ffmpeg_path
        && let Some(dir) = ff.parent()
    {
        args.push("--ffmpeg-location".to_string());
        args.push(dir.to_string_lossy().into_owned());
    }

    match &req.mode {
        DownloadMode::BestVideoAudio => {
            args.push("-f".to_string());
            args.push("bv*+ba/b".to_string());
        }
        DownloadMode::BestAudioOnly => {
            args.push("-f".to_string());
            args.push("ba/b".to_string());
        }
        DownloadMode::SelectedFormat { format_id, kind } => {
            args.push("-f".to_string());
            if *kind == FormatKind::VideoOnly && !req.conversion.is_audio() {
                args.push(format!("{format_id}+ba/{format_id}"));
            } else {
                args.push(format_id.clone());
            }
        }
    }

    if let Some(ext) = req.conversion.ext() {
        if req.conversion.is_audio() {
            args.push("-x".to_string());
            args.push("--audio-format".to_string());
            args.push(ext.to_string());
            args.push("--audio-quality".to_string());
            args.push("0".to_string());
        } else {
            args.push("--merge-output-format".to_string());
            args.push(ext.to_string());
            args.push("--recode-video".to_string());
            args.push(ext.to_string());
        }
    } else if matches!(req.mode, DownloadMode::BestAudioOnly) {
        args.push("-x".to_string());
    }

    if req.embed_metadata {
        args.push("--embed-metadata".to_string());
    }
    if req.embed_thumbnail && req.conversion.supports_thumbnail_embed() {
        args.push("--embed-thumbnail".to_string());
    }

    args.push("--".to_string());
    args.push(req.url.trim().to_string());
    args
}

pub fn parse_progress_line(line: &str) -> Option<String> {
    let t = line.trim();
    if t.is_empty() {
        return None;
    }
    if t.starts_with("[download]")
        || t.starts_with("[ExtractAudio]")
        || t.starts_with("[Merger]")
        || t.starts_with("[VideoConvertor]")
        || t.starts_with("[EmbedThumbnail]")
        || t.starts_with("[Metadata]")
        || t.starts_with("ERROR:")
    {
        Some(t.to_string())
    } else {
        None
    }
}

pub fn spawn_download<F>(req: DownloadRequest, cancel: Arc<AtomicBool>, mut on_update: F)
where
    F: FnMut(DownloadUpdate) + 'static,
{
    let (tx, rx) = mpsc::channel::<DownloadUpdate>();

    thread::spawn(move || {
        let tx_err = tx.clone();
        let res = bg::run_isolated(move || {
            let yt_dlp = find_yt_dlp().ok_or_else(|| "yt-dlp binary not found".to_string())?;
            let ffmpeg = find_ffmpeg();
            let args = build_ytdlp_args(&req, ffmpeg.as_deref());

            let mut child = Command::new(yt_dlp)
                .args(&args)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("Failed to start yt-dlp: {e}"))?;

            let stdout = child.stdout.take();
            let stderr = child.stderr.take();

            let tx_out = tx.clone();
            let out_handle = thread::spawn(move || {
                if let Some(out) = stdout {
                    let reader = BufReader::new(out);
                    for line in reader.lines().map_while(Result::ok) {
                        if let Some(msg) = parse_progress_line(&line) {
                            let _ = tx_out.send(DownloadUpdate::Status(msg));
                        }
                    }
                }
            });

            let err_handle = thread::spawn(move || {
                let mut err_lines = Vec::new();
                if let Some(err) = stderr {
                    let reader = BufReader::new(err);
                    for line in reader.lines().map_while(Result::ok) {
                        err_lines.push(line);
                    }
                }
                err_lines
            });

            let status = loop {
                if cancel.load(Ordering::Relaxed) {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_handle.join();
                    let _ = err_handle.join();
                    return Err("Download cancelled".to_string());
                }
                match child.try_wait() {
                    Ok(Some(st)) => break st,
                    Ok(None) => thread::sleep(Duration::from_millis(80)),
                    Err(e) => return Err(format!("Failed waiting on yt-dlp: {e}")),
                }
            };

            let _ = out_handle.join();
            let stderr_lines = err_handle.join().unwrap_or_default();

            if status.success() {
                Ok(format!(
                    "Download complete! Saved to {}",
                    req.output_dir.display()
                ))
            } else {
                let err_msg = stderr_lines
                    .into_iter()
                    .rfind(|l| !l.trim().is_empty())
                    .unwrap_or_else(|| format!("yt-dlp exited with status {status}"));
                Err(err_msg)
            }
        });

        let final_update = match res {
            Ok(msg) => DownloadUpdate::Finished(Ok(msg)),
            Err(e) => DownloadUpdate::Finished(Err(e)),
        };
        let _ = tx_err.send(final_update);
    });

    glib::timeout_add_local(Duration::from_millis(50), move || {
        let mut finished = false;
        while let Ok(upd) = rx.try_recv() {
            if matches!(upd, DownloadUpdate::Finished(_)) {
                finished = true;
            }
            on_update(upd);
        }
        if finished {
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ytdlp_json_metadata_formats_and_thumbnails() {
        let fixture = r#"{
            "id": "dQw4w9WgXcQ",
            "webpage_url": "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "extractor_key": "Youtube",
            "title": "Sample Video",
            "uploader": "Sample Uploader",
            "channel": "Sample Channel",
            "upload_date": "20240115",
            "duration": 213,
            "view_count": 1250000,
            "like_count": 42000,
            "comment_count": 1200,
            "description": "Line 1\nLine 2",
            "tags": ["music", "demo"],
            "categories": ["Music"],
            "thumbnails": [
                {"id": "small", "url": "https://img/small.jpg", "width": 168, "height": 94},
                {"id": "maxres", "url": "https://img/max.jpg", "width": 1280, "height": 720}
            ],
            "formats": [
                {"format_id": "sb0", "ext": "mhtml", "format_note": "storyboard"},
                {"format_id": "251", "ext": "webm", "vcodec": "none", "acodec": "opus", "abr": 132.5, "filesize": 3500000},
                {"format_id": "137", "ext": "mp4", "width": 1920, "height": 1080, "fps": 30, "vcodec": "avc1", "acodec": "none", "tbr": 4200.0},
                {"format_id": "18", "ext": "mp4", "width": 640, "height": 360, "vcodec": "avc1", "acodec": "mp4a"}
            ]
        }"#;

        let info = parse_ytdlp_json(fixture).expect("parse json");
        assert_eq!(info.id, "dQw4w9WgXcQ");
        assert_eq!(info.extractor, "Youtube");
        assert_eq!(info.upload_date, "2024-01-15");
        assert_eq!(info.duration_string, "3:33");
        assert_eq!(info.thumbnails.len(), 2);
        assert_eq!(info.thumbnails[0].id, "maxres");
        assert_eq!(info.thumbnail_url.as_deref(), Some("https://img/max.jpg"));

        // Storyboard filtered out, reversed order
        assert_eq!(info.formats.len(), 3);
        assert_eq!(info.formats[0].format_id, "18");
        assert_eq!(info.formats[0].kind(), FormatKind::VideoAndAudio);
        assert_eq!(info.formats[1].format_id, "137");
        assert_eq!(info.formats[1].kind(), FormatKind::VideoOnly);
        assert_eq!(info.formats[2].format_id, "251");
        assert_eq!(info.formats[2].kind(), FormatKind::AudioOnly);
    }

    #[test]
    fn builds_ytdlp_args_for_video_and_audio_conversions() {
        let ff = PathBuf::from("/usr/bin/ffmpeg");

        let mp4_req = DownloadRequest {
            url: "https://youtu.be/abc".into(),
            output_dir: PathBuf::from("/tmp/dl"),
            mode: DownloadMode::SelectedFormat {
                format_id: "137".into(),
                kind: FormatKind::VideoOnly,
            },
            conversion: OutputConversion::Mp4,
            embed_metadata: true,
            embed_thumbnail: true,
        };
        let args = build_ytdlp_args(&mp4_req, Some(&ff));
        assert!(args.windows(2).any(|w| w == ["-f", "137+ba/137"]));
        assert!(args.windows(2).any(|w| w == ["--recode-video", "mp4"]));
        assert!(args.contains(&"--embed-metadata".to_string()));
        assert!(args.contains(&"--embed-thumbnail".to_string()));

        let wav_req = DownloadRequest {
            url: "https://youtu.be/abc".into(),
            output_dir: PathBuf::from("/tmp/dl"),
            mode: DownloadMode::BestAudioOnly,
            conversion: OutputConversion::Wav,
            embed_metadata: true,
            embed_thumbnail: true,
        };
        let wav_args = build_ytdlp_args(&wav_req, Some(&ff));
        assert!(wav_args.windows(2).any(|w| w == ["--audio-format", "wav"]));
        assert!(!wav_args.contains(&"--embed-thumbnail".to_string()));
    }

    #[test]
    fn parses_progress_lines() {
        assert_eq!(
            parse_progress_line("[download]  45.2% of 12.34MiB at  2.10MiB/s ETA 00:03"),
            Some("[download]  45.2% of 12.34MiB at  2.10MiB/s ETA 00:03".to_string())
        );
        assert_eq!(
            parse_progress_line("[ExtractAudio] Destination: track.mp3"),
            Some("[ExtractAudio] Destination: track.mp3".to_string())
        );
        assert_eq!(parse_progress_line("   random debug output  "), None);
    }

    #[test]
    fn finds_windows_exe_and_cmd_and_unix_binaries() {
        let tmp = std::env::temp_dir().join(format!("aurora_bin_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let ytdlp_exe = tmp.join("yt-dlp.exe");
        let ffmpeg_cmd = tmp.join("ffmpeg.cmd");
        let unix_bin = tmp.join("yt-dlp");
        std::fs::write(&ytdlp_exe, b"stub").unwrap();
        std::fs::write(&ffmpeg_cmd, b"stub").unwrap();
        std::fs::write(&unix_bin, b"stub").unwrap();

        assert_eq!(
            find_binary_in_dirs("yt-dlp", std::slice::from_ref(&tmp), true),
            Some(ytdlp_exe)
        );
        assert_eq!(
            find_binary_in_dirs("ffmpeg", std::slice::from_ref(&tmp), true),
            Some(ffmpeg_cmd)
        );
        assert_eq!(
            find_binary_in_dirs("yt-dlp", std::slice::from_ref(&tmp), false),
            Some(unix_bin)
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
