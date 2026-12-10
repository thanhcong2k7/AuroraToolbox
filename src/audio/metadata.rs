use serde::{Deserialize, Serialize};
use symphonia::core::meta::{StandardTagKey, Tag};

use crate::audio::lufs::LufsResult;
use crate::audio::markers::format_time;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AudioMetadata {
    pub file_name: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub year: String,
    pub genre: String,
    pub bpm: String,
    pub key: String,
    pub tech_info: String,
    pub comment: String,
    pub lufs: Option<LufsResult>,
}

impl AudioMetadata {
    pub fn with_default_title(file_name: &str) -> Self {
        let stem = std::path::Path::new(file_name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(file_name)
            .to_string();
        Self {
            file_name: file_name.to_string(),
            title: stem,
            ..Default::default()
        }
    }

    pub fn merge_symphonia_tags(&mut self, tags: &[Tag]) {
        for tag in tags {
            let val = tag.value.to_string().trim().to_string();
            if val.is_empty() {
                continue;
            }
            if let Some(std_key) = tag.std_key {
                match std_key {
                    StandardTagKey::TrackTitle => self.title = val,
                    StandardTagKey::Artist | StandardTagKey::AlbumArtist
                        if self.artist.is_empty() || std_key == StandardTagKey::Artist =>
                    {
                        self.artist = val;
                    }
                    StandardTagKey::Album => self.album = val,
                    StandardTagKey::Date | StandardTagKey::OriginalDate => {
                        self.year = val.chars().take(4).collect();
                    }
                    StandardTagKey::Genre => self.genre = val,
                    StandardTagKey::Bpm => {
                        if let Ok(num) = val.parse::<f64>() {
                            self.bpm = (num.round() as u32).to_string();
                        } else {
                            self.bpm = val;
                        }
                    }
                    StandardTagKey::Comment | StandardTagKey::Lyrics
                        if self.comment.is_empty() || std_key == StandardTagKey::Comment =>
                    {
                        self.comment = val;
                    }
                    _ => {}
                }
                continue;
            }

            let key_upper = tag.key.to_ascii_uppercase();
            match key_upper.as_str() {
                "TIT2" | "TITLE" if self.title.is_empty() => self.title = val,
                "TPE1" | "ARTIST" if self.artist.is_empty() => self.artist = val,
                "TALB" | "ALBUM" if self.album.is_empty() => self.album = val,
                "TYER" | "TDRC" | "YEAR" | "DATE" if self.year.is_empty() => {
                    self.year = val.chars().take(4).collect();
                }
                "TCON" | "GENRE" if self.genre.is_empty() => self.genre = val,
                "TBPM" | "BPM" if self.bpm.is_empty() => self.bpm = val,
                "TKEY" | "INITIALKEY" | "KEY" if self.key.is_empty() => self.key = val,
                "COMM" | "COMMENT" if self.comment.is_empty() => self.comment = val,
                _ => {}
            }
        }
    }

    /// Lightweight ID3v2.3/v2.4 fallback parser matching `AudioStudio.html`.
    pub fn parse_raw_id3v2_fallback(&mut self, bytes: &[u8]) {
        if bytes.len() <= 10 || &bytes[0..3] != b"ID3" {
            return;
        }
        let version = bytes[3];
        let tag_size = (((bytes[6] & 0x7f) as usize) << 21)
            | (((bytes[7] & 0x7f) as usize) << 14)
            | (((bytes[8] & 0x7f) as usize) << 7)
            | ((bytes[9] & 0x7f) as usize);

        let mut offset = 10usize;
        let limit = (10 + tag_size).min(bytes.len());

        while offset + 10 <= limit {
            let id_bytes = &bytes[offset..offset + 4];
            if id_bytes == [0, 0, 0, 0]
                || !id_bytes
                    .iter()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            {
                break;
            }
            let frame_id = std::str::from_utf8(id_bytes).unwrap_or("");
            let frame_size = if version == 4 {
                (((bytes[offset + 4] & 0x7f) as usize) << 21)
                    | (((bytes[offset + 5] & 0x7f) as usize) << 14)
                    | (((bytes[offset + 6] & 0x7f) as usize) << 7)
                    | ((bytes[offset + 7] & 0x7f) as usize)
            } else {
                u32::from_be_bytes([
                    bytes[offset + 4],
                    bytes[offset + 5],
                    bytes[offset + 6],
                    bytes[offset + 7],
                ]) as usize
            };

            let data_start = offset + 10;
            if frame_size == 0 || data_start + frame_size > bytes.len() {
                break;
            }

            if frame_id.starts_with('T') || frame_id == "COMM" {
                let text = decode_id3_text(
                    &bytes[data_start..data_start + frame_size],
                    frame_id == "COMM",
                );
                if !text.is_empty() {
                    match frame_id {
                        "TIT2" => self.title = text,
                        "TPE1" if self.artist.is_empty() => self.artist = text,
                        "TALB" if self.album.is_empty() => self.album = text,
                        "TYER" | "TDRC" if self.year.is_empty() => {
                            self.year = text.chars().take(4).collect();
                        }
                        "TCON" if self.genre.is_empty() => self.genre = text,
                        "TBPM" if self.bpm.is_empty() => {
                            if let Ok(bpm) = text.parse::<u32>() {
                                self.bpm = bpm.to_string();
                            }
                        }
                        "TKEY" if self.key.is_empty() => self.key = text,
                        "COMM" if self.comment.is_empty() => self.comment = text,
                        _ => {}
                    }
                }
            }

            offset = data_start + frame_size;
        }
    }

    pub fn to_plain_text(&self) -> String {
        format!(
            "Title: {}\nArtist: {}\nAlbum: {}\nYear: {}\nGenre: {}\nBPM: {}\nKey: {}\nTech: {}\nComment: {}",
            self.title,
            self.artist,
            self.album,
            self.year,
            self.genre,
            self.bpm,
            self.key,
            self.tech_info,
            self.comment
        )
    }
}

fn decode_id3_text(bytes: &[u8], is_comm: bool) -> String {
    if bytes.len() < 2 {
        return String::new();
    }
    let enc = bytes[0];
    let mut payload = &bytes[1..];
    if is_comm && payload.len() > 4 {
        payload = &payload[3..];
    }

    let decoded = match enc {
        1 | 2 => decode_utf16(payload, enc == 2),
        3 => String::from_utf8_lossy(payload).into_owned(),
        _ => payload.iter().map(|&b| b as char).collect(),
    };

    decoded.replace('\0', "").trim().to_string()
}

fn decode_utf16(bytes: &[u8], big_endian_default: bool) -> String {
    let (be, slice) = if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        (true, &bytes[2..])
    } else if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        (false, &bytes[2..])
    } else {
        (big_endian_default, bytes)
    };

    let units: Vec<u16> = slice
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| {
            if be {
                u16::from_be_bytes([c[0], c[1]])
            } else {
                u16::from_le_bytes([c[0], c[1]])
            }
        })
        .collect();
    String::from_utf16_lossy(&units)
}

pub fn format_tech_info(
    sample_rate: u32,
    channels: u16,
    duration_secs: f64,
    file_size: u64,
) -> String {
    let mb = (file_size as f64) / (1024.0 * 1024.0);
    let ch_text = if channels == 1 {
        "Mono".to_string()
    } else {
        format!("{channels}ch Stereo")
    };
    let sr = format!("{:.1} kHz", (sample_rate as f64) / 1000.0);
    format!("{sr} | {ch_text} | {} | {mb:.2} MB", format_time(duration_secs))
}

pub fn format_summary_pill(
    file_name: &str,
    sample_rate: u32,
    channels: u16,
    file_size: u64,
) -> String {
    let mb = (file_size as f64) / (1024.0 * 1024.0);
    let ch_text = if channels == 1 {
        "Mono".to_string()
    } else {
        format!("{channels}ch Stereo")
    };
    let sr = format!("{:.1} kHz", (sample_rate as f64) / 1000.0);
    format!("{file_name} • {sr} • {ch_text} • {mb:.2} MB")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_tech_and_plain_text() {
        let mut meta = AudioMetadata::with_default_title("song_master.wav");
        meta.artist = "Aurora".into();
        meta.bpm = "124".into();
        meta.tech_info = format_tech_info(48_000, 2, 65.5, 10 * 1024 * 1024);
        assert!(meta.tech_info.contains("48.0 kHz"));
        assert!(meta.tech_info.contains("2ch Stereo"));
        assert!(meta.tech_info.contains("01:05.500"));

        let txt = meta.to_plain_text();
        assert!(txt.contains("Title: song_master"));
        assert!(txt.contains("Artist: Aurora"));
        assert!(txt.contains("BPM: 124"));
    }

    #[test]
    fn parses_raw_id3v2_utf8_frame() {
        // ID3v2.3 header with TIT2 UTF-8 frame "Hello"
        let mut data = vec![b'I', b'D', b'3', 3, 0, 0, 0, 0, 0, 20];
        data.extend_from_slice(b"TIT2");
        data.extend_from_slice(&6u32.to_be_bytes());
        data.extend_from_slice(&[0, 0]); // flags
        data.push(3); // UTF-8
        data.extend_from_slice(b"Hello");

        let mut meta = AudioMetadata::with_default_title("fallback.mp3");
        meta.parse_raw_id3v2_fallback(&data);
        assert_eq!(meta.title, "Hello");
    }
}
