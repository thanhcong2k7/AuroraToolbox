use serde::{Deserialize, Serialize};

use crate::audio::metadata::AudioMetadata;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Marker {
    pub id: u64,
    pub time: f64,
    pub text: String,
    pub color: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProjectExport {
    pub metadata: AudioMetadata,
    pub markers: Vec<Marker>,
}

#[derive(Deserialize)]
struct ImportedProject {
    #[serde(default)]
    metadata: Option<AudioMetadata>,
    #[serde(default)]
    markers: Vec<ImportedMarker>,
}

#[derive(Deserialize)]
struct ImportedMarker {
    #[serde(default)]
    time: f64,
    #[serde(default)]
    text: String,
    #[serde(default)]
    color: String,
}

pub fn format_time(sec: f64) -> String {
    let s_clamped = if sec.is_finite() && sec >= 0.0 {
        sec
    } else {
        0.0
    };
    let total_ms = (s_clamped * 1000.0).floor() as u64;
    let m = total_ms / 60_000;
    let s = (total_ms / 1_000) % 60;
    let ms = total_ms % 1_000;
    format!("{m:02}:{s:02}.{ms:03}")
}

pub fn format_short_time(sec: f64) -> String {
    let s_clamped = if sec.is_finite() && sec >= 0.0 {
        sec
    } else {
        0.0
    };
    let total_sec = s_clamped.floor() as u64;
    let m = total_sec / 60;
    let s = total_sec % 60;
    format!("{m}:{s:02}")
}

pub fn to_srt_time(sec: f64) -> String {
    let s_clamped = if sec.is_finite() && sec >= 0.0 {
        sec
    } else {
        0.0
    };
    let total_ms = (s_clamped * 1000.0).floor() as u64;
    let h = total_ms / 3_600_000;
    let m = (total_ms / 60_000) % 60;
    let s = (total_ms / 1_000) % 60;
    let ms = total_ms % 1_000;
    format!("{h:02}:{m:02}:{s:02},{ms:03}")
}

/// Parses `hh:mm:ss.mmm`, `mm:ss.mmm`, or decimal seconds.
pub fn parse_time_string(input: &str) -> Option<f64> {
    let trimmed = input.trim().replace(',', ".");
    if trimmed.is_empty() {
        return None;
    }
    let parts: Vec<&str> = trimmed.split(':').collect();
    let secs = match parts.len() {
        1 => parts[0].parse::<f64>().ok()?,
        2 => {
            let m = parts[0].parse::<f64>().ok()?;
            let s = parts[1].parse::<f64>().ok()?;
            m * 60.0 + s
        }
        3 => {
            let h = parts[0].parse::<f64>().ok()?;
            let m = parts[1].parse::<f64>().ok()?;
            let s = parts[2].parse::<f64>().ok()?;
            h * 3600.0 + m * 60.0 + s
        }
        _ => return None,
    };

    if secs.is_finite() && secs >= 0.0 {
        Some(secs)
    } else {
        None
    }
}

pub fn export_json(metadata: &AudioMetadata, markers: &[Marker]) -> Result<String, String> {
    let payload = ProjectExport {
        metadata: metadata.clone(),
        markers: markers.to_vec(),
    };
    serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())
}

pub fn export_srt(markers: &[Marker], duration: f64) -> String {
    let mut blocks = Vec::with_capacity(markers.len());
    for (i, m) in markers.iter().enumerate() {
        let next_t = markers
            .get(i + 1)
            .map(|n| n.time)
            .unwrap_or_else(|| {
                if duration > 0.0 {
                    duration.min(m.time + 3.0)
                } else {
                    m.time + 3.0
                }
            })
            .max(m.time + 0.05);
        blocks.push(format!(
            "{}\n{} --> {}\n{}\n",
            i + 1,
            to_srt_time(m.time),
            to_srt_time(next_t),
            m.text
        ));
    }
    blocks.join("\n")
}

pub fn export_lrc(markers: &[Marker]) -> String {
    markers
        .iter()
        .map(|m| {
            let mm = (m.time / 60.0).floor() as u64;
            let ss = m.time % 60.0;
            format!("[{mm:02}:{ss:05.2}] {}", m.text)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn export_csv(markers: &[Marker]) -> String {
    let mut rows = Vec::with_capacity(markers.len() + 1);
    rows.push("Name,Start,Duration,Time Format,Color".to_string());
    for m in markers {
        let escaped = m.text.replace('"', "\"\"");
        rows.push(format!(
            "\"{}\",{:.3},0.000,decimal,{}",
            escaped, m.time, m.color
        ));
    }
    rows.join("\n")
}

pub type ImportedMarkerEntry = (f64, String, String);
pub type ImportedMarkersResult = (Option<AudioMetadata>, Vec<ImportedMarkerEntry>);

pub fn import_json(text: &str) -> Result<ImportedMarkersResult, String> {
    if let Ok(list) = serde_json::from_str::<Vec<ImportedMarker>>(text) {
        let markers = list
            .into_iter()
            .map(|m| {
                let text = if m.text.trim().is_empty() {
                    "Marker".to_string()
                } else {
                    m.text
                };
                let color = if m.color.is_empty() {
                    "#38bdf8".to_string()
                } else {
                    m.color
                };
                (m.time.max(0.0), text, color)
            })
            .collect();
        return Ok((None, markers));
    }

    let proj: ImportedProject =
        serde_json::from_str(text).map_err(|e| format!("Invalid JSON marker file: {e}"))?;
    let markers = proj
        .markers
        .into_iter()
        .map(|m| {
            let text = if m.text.trim().is_empty() {
                "Marker".to_string()
            } else {
                m.text
            };
            let color = if m.color.is_empty() {
                "#38bdf8".to_string()
            } else {
                m.color
            };
            (m.time.max(0.0), text, color)
        })
        .collect();

    Ok((proj.metadata, markers))
}

pub fn import_srt(text: &str) -> Result<Vec<ImportedMarkerEntry>, String> {
    let mut out = Vec::new();
    let normalized = text.replace("\r\n", "\n");
    for block in normalized.trim().split("\n\n") {
        let lines: Vec<&str> = block.lines().collect();
        if let Some((idx, time_line)) = lines.iter().enumerate().find(|(_, l)| l.contains("-->"))
            && let Some(start_part) = time_line.split("-->").next()
            && let Some(sec) = parse_time_string(start_part)
        {
            let body = lines[idx + 1..].join(" ").trim().to_string();
            out.push((
                sec,
                if body.is_empty() {
                    "Marker".to_string()
                } else {
                    body
                },
                "#38bdf8".to_string(),
            ));
        }
    }

    if out.is_empty() && !text.trim().is_empty() {
        return Err("No valid SRT timestamps found".to_string());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_and_parses_timestamps() {
        assert_eq!(format_time(65.432), "01:05.432");
        assert_eq!(format_short_time(65.9), "1:05");
        assert_eq!(to_srt_time(3661.25), "01:01:01,250");
        assert_eq!(parse_time_string("01:05.432"), Some(65.432));
        assert_eq!(parse_time_string("01:01:01,250"), Some(3661.25));
        assert_eq!(parse_time_string("12.5"), Some(12.5));
        assert_eq!(parse_time_string("invalid"), None);
    }

    #[test]
    fn exports_and_imports_json_and_srt() {
        let meta = AudioMetadata::with_default_title("track.wav");
        let markers = vec![
            Marker {
                id: 1,
                time: 1.5,
                text: "Intro, part 1".into(),
                color: "#38bdf8".into(),
            },
            Marker {
                id: 2,
                time: 4.25,
                text: "Chorus".into(),
                color: "#a371f7".into(),
            },
        ];

        let json = export_json(&meta, &markers).unwrap();
        let (parsed_meta, parsed_markers) = import_json(&json).unwrap();
        assert_eq!(parsed_meta.unwrap().title, "track");
        assert_eq!(parsed_markers.len(), 2);
        assert_eq!(parsed_markers[0].0, 1.5);
        assert_eq!(parsed_markers[1].1, "Chorus");

        let srt = export_srt(&markers, 10.0);
        let srt_markers = import_srt(&srt).unwrap();
        assert_eq!(srt_markers.len(), 2);
        assert!((srt_markers[0].0 - 1.5).abs() < 0.002);
        assert_eq!(srt_markers[1].1, "Chorus");

        let lrc = export_lrc(&markers);
        assert!(lrc.contains("[00:01.50] Intro, part 1"));

        let csv = export_csv(&markers);
        assert!(csv.contains("\"Intro, part 1\",1.500,0.000,decimal,#38bdf8"));
    }
}
