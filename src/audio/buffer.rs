use std::f64::consts::PI;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::audio::markers::Marker;
use crate::audio::metadata::{AudioMetadata, format_tech_info};

#[derive(Clone, Debug)]
pub struct PeaksCache {
    pub block_size: usize,
    pub min: Vec<f32>,
    pub max: Vec<f32>,
}

#[derive(Clone, Debug)]
pub struct AudioBuffer {
    pub file_name: String,
    pub file_size: u64,
    pub sample_rate: u32,
    pub channels: u16,
    pub left: Vec<f32>,
    pub right: Vec<f32>,
    pub peaks: PeaksCache,
}

impl AudioBuffer {
    pub fn len_samples(&self) -> usize {
        self.left.len()
    }

    pub fn duration_secs(&self) -> f64 {
        if self.sample_rate == 0 {
            0.0
        } else {
            (self.left.len() as f64) / (self.sample_rate as f64)
        }
    }
}

pub fn build_peaks_cache(left: &[f32], right: &[f32], block_size: usize) -> PeaksCache {
    let block_size = block_size.max(1);
    let len = left.len().min(right.len());
    if len == 0 {
        return PeaksCache {
            block_size,
            min: Vec::new(),
            max: Vec::new(),
        };
    }

    let num_buckets = len.div_ceil(block_size);
    let mut min = Vec::with_capacity(num_buckets);
    let mut max = Vec::with_capacity(num_buckets);

    for b in 0..num_buckets {
        let start = b * block_size;
        let end = (start + block_size).min(len);
        let mut lo = 1.0_f32;
        let mut hi = -1.0_f32;
        for i in start..end {
            let v = (left[i] + right[i]) * 0.5;
            if v < lo {
                lo = v;
            }
            if v > hi {
                hi = v;
            }
        }
        min.push(lo);
        max.push(hi);
    }

    PeaksCache {
        block_size,
        min,
        max,
    }
}

pub fn decode_audio_file(path: &Path) -> Result<(AudioBuffer, AudioMetadata), String> {
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("audio")
        .to_string();
    let file_size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);

    let mut header_bytes = vec![0u8; 64 * 1024];
    if let Ok(mut f) = File::open(path) {
        let n = f.read(&mut header_bytes).unwrap_or(0);
        header_bytes.truncate(n);
    } else {
        header_bytes.clear();
    }

    let file = File::open(path).map_err(|e| format!("Failed to open audio file: {e}"))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let mut probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| format!("Unsupported or invalid audio file: {e}"))?;

    let mut metadata = AudioMetadata::with_default_title(&file_name);
    if let Some(probed_meta) = probed.metadata.get()
        && let Some(rev) = probed_meta.current()
    {
        metadata.merge_symphonia_tags(rev.tags());
    }
    if let Some(rev) = probed.format.metadata().current() {
        metadata.merge_symphonia_tags(rev.tags());
    }
    if !header_bytes.is_empty() {
        metadata.parse_raw_id3v2_fallback(&header_bytes);
    }

    let track = probed
        .format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| "No playable audio track found".to_string())?;

    let track_id = track.id;
    let codec_params = track.codec_params.clone();
    let mut sample_rate = codec_params.sample_rate.unwrap_or(44_100);
    let mut channels = codec_params
        .channels
        .map(|c| c.count() as u16)
        .unwrap_or(2)
        .max(1);

    let mut decoder = symphonia::default::get_codecs()
        .make(&codec_params, &DecoderOptions::default())
        .map_err(|e| format!("Failed to initialize audio decoder: {e}"))?;

    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut sample_buf: Option<SampleBuffer<f32>> = None;

    loop {
        let packet = match probed.format.next_packet() {
            Ok(packet) => packet,
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(_) => break,
        };

        if packet.track_id() != track_id {
            continue;
        }

        match decoder.decode(&packet) {
            Ok(decoded) => {
                let spec = *decoded.spec();
                sample_rate = spec.rate;
                let ch_count = spec.channels.count().max(1);
                channels = ch_count as u16;

                let buf = sample_buf.get_or_insert_with(|| {
                    SampleBuffer::<f32>::new(decoded.capacity() as u64, spec)
                });
                if buf.capacity() < decoded.frames() * ch_count {
                    *buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
                }
                buf.copy_interleaved_ref(decoded);
                let samples = buf.samples();

                if ch_count == 1 {
                    left.extend_from_slice(samples);
                    right.extend_from_slice(samples);
                } else {
                    for frame in samples.chunks_exact(ch_count) {
                        left.push(frame[0]);
                        right.push(frame[1]);
                    }
                }
            }
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(_) => break,
        }
    }

    if left.is_empty() {
        return Err("Audio track decoded zero samples".to_string());
    }

    let duration_secs = (left.len() as f64) / (sample_rate as f64);
    metadata.tech_info = format_tech_info(sample_rate, channels, duration_secs, file_size);

    let peaks = build_peaks_cache(&left, &right, 256);
    let buffer = AudioBuffer {
        file_name,
        file_size,
        sample_rate,
        channels,
        left,
        right,
        peaks,
    };

    Ok((buffer, metadata))
}

/// Generates the 12s 44.1kHz stereo chord progression + 120 BPM kick demo track
/// from `AudioStudio.html`.
pub fn generate_demo_audio() -> (AudioBuffer, AudioMetadata, Vec<Marker>) {
    let sr: u32 = 44_100;
    let dur: usize = 12;
    let len = (sr as usize) * dur;
    let mut left = Vec::with_capacity(len);
    let mut right = Vec::with_capacity(len);

    let chords: [[f64; 3]; 4] = [
        [261.63, 329.63, 392.00], // C
        [220.00, 261.63, 329.63], // Am
        [174.61, 220.00, 261.63], // F
        [196.00, 246.94, 293.66], // G
    ];

    for i in 0..len {
        let t = (i as f64) / (sr as f64);
        let chord_idx = ((t / 3.0).floor() as usize) % chords.len();
        let chord = chords[chord_idx];
        let beat = t % 0.5;
        let kick_env = (-beat * 18.0).exp();
        let kick = (2.0 * PI * (55.0 + 90.0 * (-beat * 35.0).exp()) * beat).sin() * kick_env * 0.42;

        let mut pad_l = 0.0;
        let mut pad_r = 0.0;
        for (idx, &f) in chord.iter().enumerate() {
            let mod_v = (2.0 * PI * 0.5 * t + (idx as f64)).sin();
            pad_l += (2.0 * PI * f * t + mod_v * 0.2).sin() * 0.14;
            pad_r += (2.0 * PI * (f * 1.003) * t - mod_v * 0.2).sin() * 0.14;
        }
        let env = (PI * ((t % 3.0) / 3.0).min(1.0)).sin() * 0.8 + 0.2;
        left.push((kick + pad_l * env).clamp(-0.98, 0.98) as f32);
        right.push((kick + pad_r * env).clamp(-0.98, 0.98) as f32);
    }

    let file_name = "Demo_Stereo_Chord_120BPM.wav".to_string();
    let file_size = (44 + len * 4) as u64;
    let peaks = build_peaks_cache(&left, &right, 256);

    let buffer = AudioBuffer {
        file_name: file_name.clone(),
        file_size,
        sample_rate: sr,
        channels: 2,
        left,
        right,
        peaks,
    };

    let mut metadata = AudioMetadata::with_default_title(&file_name);
    metadata.title = "Demo Stereo Pad & Kick".to_string();
    metadata.artist = "AuroraToolbox Synth".to_string();
    metadata.bpm = "120".to_string();
    metadata.key = "C Major".to_string();
    metadata.tech_info = format_tech_info(sr, 2, 12.0, file_size);

    let markers = vec![
        Marker {
            id: 1,
            time: 0.0,
            text: "Intro - C Major (C)".to_string(),
            color: "#38bdf8".to_string(),
        },
        Marker {
            id: 2,
            time: 3.0,
            text: "Transition - A Minor (Am)".to_string(),
            color: "#a371f7".to_string(),
        },
        Marker {
            id: 3,
            time: 6.0,
            text: "Climax - F Major (F)".to_string(),
            color: "#3fb950".to_string(),
        },
        Marker {
            id: 4,
            time: 9.0,
            text: "Outro - G Major (G)".to_string(),
            color: "#d29922".to_string(),
        },
    ];

    (buffer, metadata, markers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_demo_audio_with_expected_specs() {
        let (buf, meta, markers) = generate_demo_audio();
        assert_eq!(buf.sample_rate, 44_100);
        assert_eq!(buf.channels, 2);
        assert_eq!(buf.len_samples(), 44_100 * 12);
        assert!((buf.duration_secs() - 12.0).abs() < 1e-6);
        assert!(!buf.peaks.min.is_empty());
        assert_eq!(meta.bpm, "120");
        assert_eq!(markers.len(), 4);
    }
}
