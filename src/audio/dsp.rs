use std::f32::consts::PI;
use std::sync::Arc;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

#[derive(Clone, Debug)]
pub struct SpectrumFrame {
    pub magnitudes: Vec<f32>,
    pub peak_hold: Vec<f32>,
    pub peak_hz: Option<u32>,
}

pub struct SpectrumAnalyzer {
    planner: FftPlanner<f32>,
    fft_size: usize,
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    smoothed: Vec<f32>,
    peak_hold: Vec<f32>,
}

impl SpectrumAnalyzer {
    pub fn new(fft_size: usize) -> Self {
        let mut planner = FftPlanner::new();
        let fft = planner.plan_fft_forward(fft_size);
        let bins = fft_size / 2;
        Self {
            planner,
            fft_size,
            fft,
            window: hann_window(fft_size),
            smoothed: vec![0.0; bins],
            peak_hold: vec![0.0; bins],
        }
    }

    pub fn reset_peak_hold(&mut self) {
        self.peak_hold.fill(0.0);
    }

    pub fn compute_frame(
        &mut self,
        left: &[f32],
        right: &[f32],
        center_sample: usize,
        sample_rate: u32,
        fft_size: usize,
        smoothing: f32,
    ) -> SpectrumFrame {
        if fft_size != self.fft_size {
            self.fft_size = fft_size;
            self.fft = self.planner.plan_fft_forward(fft_size);
            self.window = hann_window(fft_size);
            let bins = fft_size / 2;
            self.smoothed = vec![0.0; bins];
            self.peak_hold = vec![0.0; bins];
        }

        let bins = self.fft_size / 2;
        if left.is_empty() || sample_rate == 0 {
            return SpectrumFrame {
                magnitudes: vec![0.0; bins],
                peak_hold: self.peak_hold.clone(),
                peak_hz: None,
            };
        }

        let half = self.fft_size / 2;
        let start = center_sample.saturating_sub(half);
        let mut buf = vec![Complex::new(0.0_f32, 0.0_f32); self.fft_size];

        for (i, slot) in buf.iter_mut().enumerate() {
            let idx = start + i;
            if idx < left.len() {
                let r_val = right.get(idx).copied().unwrap_or(left[idx]);
                let mono = (left[idx] + r_val) * 0.5;
                slot.re = mono * self.window[i];
            }
        }

        self.fft.process(&mut buf);

        let smooth = smoothing.clamp(0.0, 0.95);
        let norm = (self.fft_size as f32) * 0.5;
        let nyquist = (sample_rate as f32) * 0.5;

        let mut max_val = 0.0_f32;
        let mut max_bin = 0usize;

        for (b, c) in buf.iter().take(bins).enumerate() {
            let mag = c.norm() / norm.max(1.0);
            let db = if mag > 1e-6 {
                20.0 * mag.log10()
            } else {
                -100.0
            };
            let normalized = ((db + 100.0) / 100.0).clamp(0.0, 1.0);
            let s_val = self.smoothed[b] * smooth + normalized * (1.0 - smooth);
            self.smoothed[b] = s_val;
            if s_val > self.peak_hold[b] {
                self.peak_hold[b] = s_val;
            }
            if b > 0 && s_val > max_val {
                max_val = s_val;
                max_bin = b;
            }
        }

        let peak_hz = if max_val > 0.05 {
            Some(((max_bin as f32 / bins as f32) * nyquist).round() as u32)
        } else {
            None
        };

        SpectrumFrame {
            magnitudes: self.smoothed.clone(),
            peak_hold: self.peak_hold.clone(),
            peak_hz,
        }
    }
}

fn hann_window(n: usize) -> Vec<f32> {
    if n <= 1 {
        return vec![1.0; n];
    }
    (0..n)
        .map(|i| 0.5 * (1.0 - (2.0 * PI * (i as f32) / ((n - 1) as f32)).cos()))
        .collect()
}

/// Inferno-like colormap matching `spectrogramColor` in `AudioStudio.html`.
pub fn inferno_rgb(v: f32) -> (u8, u8, u8) {
    let t = v.clamp(0.0, 1.0);
    if t < 0.05 {
        return (8, 11, 16);
    }
    let r = if t < 0.5 {
        t * 2.0 * 180.0
    } else {
        180.0 + (t - 0.5) * 2.0 * 75.0
    };
    let g = if t < 0.4 {
        0.0
    } else {
        (t - 0.4) * 1.66 * 220.0
    };
    let b = if t < 0.5 {
        t * 2.0 * 170.0
    } else {
        170.0 * (1.0 - (t - 0.5) * 2.0)
    };
        (r.clamp(0.0, 255.0) as u8, g.clamp(0.0, 255.0) as u8, b.clamp(0.0, 255.0) as u8)
}

#[derive(Clone, Debug)]
pub struct SpectrogramImage {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// Computes a full-track logarithmic-frequency (20 Hz – 20 kHz) spectrogram in
/// premultiplied BGRA byte order (`cairo::Format::ARgb32`).
pub fn compute_full_track_spectrogram(
    left: &[f32],
    right: &[f32],
    sample_rate: u32,
    fft_size: usize,
    max_cols: usize,
    height: usize,
) -> SpectrogramImage {
    if left.is_empty() || sample_rate == 0 || fft_size < 16 || height == 0 {
        return SpectrogramImage {
            width: 0,
            height: 0,
            bgra: Vec::new(),
        };
    }

    let duration_secs = (left.len() as f64) / (sample_rate as f64);
    let cols = ((duration_secs * 25.0).round() as usize).clamp(320, max_cols.max(320));
    let bins = fft_size / 2;
    let nyquist = (sample_rate as f64) * 0.5;
    let norm = (fft_size as f32) * 0.5;
    let window = hann_window(fft_size);

    let mut planner = FftPlanner::new();
    let fft = planner.plan_fft_forward(fft_size);

    let mut row_bins = Vec::with_capacity(height);
    for y in 0..height {
        let norm_y = 1.0 - (y as f64) / ((height.saturating_sub(1)).max(1) as f64);
        let freq = 20.0 * (20_000.0_f64 / 20.0).powf(norm_y);
        let bin = (((freq / nyquist) * (bins as f64)).round() as usize).min(bins - 1);
        row_bins.push(bin);
    }

    let mut bgra = vec![0u8; cols * height * 4];
    let mut buf = vec![Complex::new(0.0_f32, 0.0_f32); fft_size];
    let half = fft_size / 2;

    for x in 0..cols {
        let center = (x * left.len()) / cols;
        let start = center.saturating_sub(half);
        for (i, slot) in buf.iter_mut().enumerate() {
            let idx = start + i;
            if idx < left.len() {
                let r_val = right.get(idx).copied().unwrap_or(left[idx]);
                let mono = (left[idx] + r_val) * 0.5;
                slot.re = mono * window[i];
                slot.im = 0.0;
            } else {
                slot.re = 0.0;
                slot.im = 0.0;
            }
        }

        fft.process(&mut buf);

        for (y, &bin) in row_bins.iter().enumerate() {
            let mag = buf[bin].norm() / norm.max(1.0);
            let db = if mag > 1e-6 {
                20.0 * mag.log10()
            } else {
                -100.0
            };
            let normalized = ((db + 100.0) / 100.0).clamp(0.0, 1.0);
            let (r, g, b) = inferno_rgb(normalized);
            let off = (y * cols + x) * 4;
            bgra[off] = b;
            bgra[off + 1] = g;
            bgra[off + 2] = r;
            bgra[off + 3] = 255;
        }
    }

    SpectrogramImage {
        width: cols as u32,
        height: height as u32,
        bgra,
    }
}

/// Returns `(phase_correlation_clamped, zero_crossing_trigger_offset)` over `start..start+window_len`.
pub fn compute_stereo_metrics(
    left: &[f32],
    right: &[f32],
    start: usize,
    window_len: usize,
) -> (f64, usize) {
    let end = (start + window_len).min(left.len()).min(right.len());
    if end <= start + 1 {
        return (1.0, start);
    }

    let mut num = 0.0_f64;
    let mut den_l = 0.0_f64;
    let mut den_r = 0.0_f64;

    for i in start..end {
        let l = left[i] as f64;
        let r = right[i] as f64;
        num += l * r;
        den_l += l * l;
        den_r += r * r;
    }

    let corr = if den_l > 1e-9 && den_r > 1e-9 {
        (num / (den_l * den_r).sqrt()).clamp(-1.0, 1.0)
    } else {
        1.0
    };

    let half_end = start + (end - start) / 2;
    let mut trigger = start;
    for i in (start + 1)..half_end {
        if left[i - 1] < 0.0 && left[i] >= 0.0 {
            trigger = i;
            break;
        }
    }

    (corr, trigger)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_1khz_sine_peak() {
        let sr = 44_100;
        let n = 4096;
        let mut left = Vec::with_capacity(n);
        for i in 0..n {
            let t = (i as f32) / (sr as f32);
            left.push((2.0 * PI * 1000.0 * t).sin() * 0.8);
        }
        let mut analyzer = SpectrumAnalyzer::new(2048);
        let frame = analyzer.compute_frame(&left, &left, 2048, sr, 2048, 0.0);
        let peak = frame.peak_hz.expect("peak hz");
        assert!((peak as i32 - 1000).abs() <= 30, "got peak {peak}");
    }

    #[test]
    fn computes_phase_correlation_and_zero_crossing() {
        let left = vec![-0.5, -0.1, 0.2, 0.6, 0.1, -0.3];
        let same = left.clone();
        let inverted: Vec<f32> = left.iter().map(|v| -v).collect();

        let (corr_mono, trig) = compute_stereo_metrics(&left, &same, 0, left.len());
        assert!((corr_mono - 1.0).abs() < 1e-6);
        assert_eq!(trig, 2);

        let (corr_inv, _) = compute_stereo_metrics(&left, &inverted, 0, left.len());
        assert!((corr_inv - (-1.0)).abs() < 1e-6);
    }

    #[test]
    fn computes_full_track_spectrogram() {
        let sr: u32 = 44_100;
        let n = (sr as usize) * 2;
        let mut left = Vec::with_capacity(n);
        for i in 0..n {
            let t = (i as f32) / (sr as f32);
            left.push((2.0 * PI * 1000.0 * t).sin() * 0.8);
        }
        let img = compute_full_track_spectrogram(&left, &left, sr, 2048, 256, 128);
        assert!(img.width > 0);
        assert_eq!(img.height, 128);
        assert_eq!(img.bgra.len(), (img.width * img.height * 4) as usize);

        // Log row for 1 kHz vs 10 kHz
        let norm_1k = (1000.0_f64 / 20.0).log10() / (20_000.0_f64 / 20.0).log10();
        let row_1k = ((1.0 - norm_1k) * 127.0).round() as usize;
        let norm_10k = (10_000.0_f64 / 20.0).log10() / (20_000.0_f64 / 20.0).log10();
        let row_10k = ((1.0 - norm_10k) * 127.0).round() as usize;

        let col = (img.width as usize) / 2;
        let lum = |row: usize| -> u32 {
            let off = (row * (img.width as usize) + col) * 4;
            (img.bgra[off] as u32) + (img.bgra[off + 1] as u32) + (img.bgra[off + 2] as u32)
        };
        assert!(lum(row_1k) > lum(row_10k));
    }
}
