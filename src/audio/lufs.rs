use serde::{Deserialize, Serialize};

use crate::audio::buffer::AudioBuffer;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct LufsResult {
    pub integrated: Option<f64>,
    pub true_peak: Option<f64>,
    pub sample_peak: Option<f64>,
    pub short_term_max: Option<f64>,
    pub momentary_max: Option<f64>,
    pub lra: f64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RealtimeLevels {
    pub peak_l_db: f64,
    pub peak_r_db: f64,
    pub momentary_lufs: f64,
    pub short_term_lufs: f64,
}

/// Resamples a mono signal to `target_sr` using linear interpolation.
fn resample_linear(input: &[f32], src_sr: u32, target_sr: u32) -> Vec<f32> {
    if input.is_empty() || src_sr == 0 {
        return Vec::new();
    }
    if src_sr == target_sr {
        return input.to_vec();
    }

    let out_len = ((input.len() as f64) * (target_sr as f64) / (src_sr as f64)).ceil() as usize;
    let ratio = (src_sr as f64) / (target_sr as f64);
    let mut out = Vec::with_capacity(out_len);

    for i in 0..out_len {
        let src_pos = (i as f64) * ratio;
        let idx = src_pos.floor() as usize;
        let frac = (src_pos - (idx as f64)) as f32;
        let s0 = input.get(idx).copied().unwrap_or(0.0);
        let s1 = input.get(idx + 1).copied().unwrap_or(s0);
        out.push(s0 + (s1 - s0) * frac);
    }
    out
}

/// Runs ITU-R BS.1770-4 K-weighted offline loudness analysis on `buffer`.
pub fn analyze_full_track_lufs(buffer: &AudioBuffer) -> LufsResult {
    const TARGET_SR: u32 = 48_000;
    let ch_count = if buffer.channels <= 1 { 1 } else { 2 };

    let mut ch_48k: Vec<Vec<f32>> = Vec::with_capacity(ch_count);
    ch_48k.push(resample_linear(&buffer.left, buffer.sample_rate, TARGET_SR));
    if ch_count == 2 {
        ch_48k.push(resample_linear(&buffer.right, buffer.sample_rate, TARGET_SR));
    }

    let length_48k = ch_48k[0].len();
    if length_48k == 0 {
        return LufsResult::default();
    }

    // BS.1770-4 48kHz exact K-weighting coefficients
    // Stage 1: High-shelf
    let b1 = [1.53512485958697_f64, -2.69169618940638, 1.19839281085285];
    let a1 = [1.0_f64, -1.69065929318241, 0.73248077421585];
    // Stage 2: High-pass (RLB)
    let b2 = [1.0_f64, -2.0, 1.0];
    let a2 = [1.0_f64, -1.99004745483398, 0.99007225036621];

    let mut k_channels: Vec<Vec<f64>> = Vec::with_capacity(ch_count);
    let mut sample_peak = 0.0_f64;
    let mut true_peak = 0.0_f64;

    for raw in &ch_48k {
        let mut out = Vec::with_capacity(raw.len());
        let (mut x1_1, mut x2_1, mut y1_1, mut y2_1) = (0.0, 0.0, 0.0, 0.0);
        let (mut x1_2, mut x2_2, mut y1_2, mut y2_2) = (0.0, 0.0, 0.0, 0.0);

        for (i, &sample) in raw.iter().enumerate() {
            let x = sample as f64;
            let abs_x = x.abs();
            if abs_x > sample_peak {
                sample_peak = abs_x;
            }

            // 4-point Catmull-Rom cubic interpolation for 4x oversampled True Peak
            if i >= 2 && i + 1 < raw.len() {
                let p0 = raw[i - 2] as f64;
                let p1 = raw[i - 1] as f64;
                let p2 = x;
                let p3 = raw[i + 1] as f64;
                for step in 1..4 {
                    let t = (step as f64) * 0.25;
                    let t2 = t * t;
                    let t3 = t2 * t;
                    let interp = 0.5
                        * ((2.0 * p1)
                            + (-p0 + p2) * t
                            + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
                            + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3);
                    let abs_i = interp.abs();
                    if abs_i > true_peak {
                        true_peak = abs_i;
                    }
                }
            }

            let y1 = b1[0] * x + b1[1] * x1_1 + b1[2] * x2_1 - a1[1] * y1_1 - a1[2] * y2_1;
            x2_1 = x1_1;
            x1_1 = x;
            y2_1 = y1_1;
            y1_1 = y1;

            let y2 = b2[0] * y1 + b2[1] * x1_2 + b2[2] * x2_2 - a2[1] * y1_2 - a2[2] * y2_2;
            x2_2 = x1_2;
            x1_2 = y1;
            y2_2 = y1_2;
            y1_2 = y2;

            out.push(y2);
        }
        k_channels.push(out);
    }

    true_peak = true_peak.max(sample_peak);

    // 100ms slices (4800 samples at 48kHz)
    let step_len = 4800_usize;
    let total_slices = length_48k / step_len;
    let mut sub_powers = Vec::with_capacity(total_slices);

    for s in 0..total_slices {
        let start = s * step_len;
        let mut sum_sq = 0.0;
        for ch in &k_channels {
            let c_sum: f64 = ch[start..start + step_len].iter().map(|v| v * v).sum();
            sum_sq += c_sum / (step_len as f64);
        }
        sub_powers.push(sum_sq);
    }

    // 400ms blocks (4 slices)
    let mut block_powers = Vec::new();
    let mut block_lufs = Vec::new();
    let mut momentary_max = f64::NEG_INFINITY;

    if sub_powers.len() >= 4 {
        for i in 0..=(sub_powers.len() - 4) {
            let p = (sub_powers[i] + sub_powers[i + 1] + sub_powers[i + 2] + sub_powers[i + 3])
                / 4.0;
            let l = if p > 0.0 {
                -0.691 + 10.0 * p.log10()
            } else {
                -120.0
            };
            block_powers.push(p);
            block_lufs.push(l);
            if l > momentary_max {
                momentary_max = l;
            }
        }
    }

    // Absolute gate (-70 LUFS)
    let mut abs_sum = 0.0;
    let mut abs_count = 0usize;
    for (&p, &l) in block_powers.iter().zip(block_lufs.iter()) {
        if l > -70.0 {
            abs_sum += p;
            abs_count += 1;
        }
    }
    let gamma_a = if abs_count > 0 {
        -0.691 + 10.0 * (abs_sum / (abs_count as f64)).log10()
    } else {
        -120.0
    };

    // Relative gate (gamma_a - 10 LU)
    let mut rel_sum = 0.0;
    let mut rel_count = 0usize;
    for (&p, &l) in block_powers.iter().zip(block_lufs.iter()) {
        if l > -70.0 && l > gamma_a - 10.0 {
            rel_sum += p;
            rel_count += 1;
        }
    }
    let integrated = if rel_count > 0 {
        Some(-0.691 + 10.0 * (rel_sum / (rel_count as f64)).log10())
    } else {
        None
    };

    // Short-term (3s = 30 slices)
    let mut st_lufs = Vec::new();
    let mut short_term_max = f64::NEG_INFINITY;
    if sub_powers.len() >= 30 {
        for i in 0..=(sub_powers.len() - 30) {
            let s_sum: f64 = sub_powers[i..i + 30].iter().sum();
            let l = if s_sum > 0.0 {
                -0.691 + 10.0 * (s_sum / 30.0).log10()
            } else {
                -120.0
            };
            st_lufs.push(l);
            if l > short_term_max {
                short_term_max = l;
            }
        }
    }

    // Loudness Range (10th to 95th percentile of gated ST blocks)
    let integrated_val = integrated.unwrap_or(-120.0);
    let mut gated_st: Vec<f64> = st_lufs
        .into_iter()
        .filter(|&v| v > -70.0 && v > integrated_val - 20.0)
        .collect();
    gated_st.sort_by(|a, b| a.total_cmp(b));

    let lra = if gated_st.len() >= 2 {
        let p10 = gated_st[(gated_st.len() as f64 * 0.10) as usize];
        let p95 = gated_st[(gated_st.len() as f64 * 0.95) as usize];
        (p95 - p10).max(0.0)
    } else {
        0.0
    };

    let tp_db = if true_peak > 0.0 {
        Some((20.0 * true_peak.log10() * 100.0).round() / 100.0)
    } else {
        None
    };
    let sp_db = if sample_peak > 0.0 {
        Some((20.0 * sample_peak.log10() * 100.0).round() / 100.0)
    } else {
        None
    };

    let round1 = |v: f64| (v * 10.0).round() / 10.0;

    LufsResult {
        integrated: integrated.filter(|v| v.is_finite()).map(round1),
        true_peak: tp_db,
        sample_peak: sp_db,
        short_term_max: if short_term_max.is_finite() {
            Some(round1(short_term_max))
        } else {
            None
        },
        momentary_max: if momentary_max.is_finite() {
            Some(round1(momentary_max))
        } else {
            None
        },
        lra: round1(lra),
    }
}

/// Computes fast real-time loudness and peak meter readings around `playhead_sample`.
pub fn compute_realtime_levels(buffer: &AudioBuffer, playhead_sample: usize) -> RealtimeLevels {
    let total = buffer.left.len();
    if total == 0 || buffer.sample_rate == 0 {
        return RealtimeLevels {
            peak_l_db: -100.0,
            peak_r_db: -100.0,
            momentary_lufs: -100.0,
            short_term_lufs: -100.0,
        };
    }

    let end = playhead_sample.min(total);
    let peak_win = ((buffer.sample_rate as usize) / 20).max(512); // ~50ms
    let peak_start = end.saturating_sub(peak_win);

    let mut peak_l = 0.0_f32;
    let mut peak_r = 0.0_f32;
    for i in peak_start..end {
        peak_l = peak_l.max(buffer.left[i].abs());
        peak_r = peak_r.max(buffer.right[i].abs());
    }

    let peak_l_db = if peak_l > 0.0 {
        20.0 * (peak_l as f64).log10()
    } else {
        -100.0
    };
    let peak_r_db = if peak_r > 0.0 {
        20.0 * (peak_r as f64).log10()
    } else {
        -100.0
    };

    let window_lufs = |secs: f64| -> f64 {
        let win = ((buffer.sample_rate as f64) * secs).round() as usize;
        let start = end.saturating_sub(win);
        let len = end.saturating_sub(start);
        if len == 0 {
            return -100.0;
        }
        let stride = (len / 2048).max(1);
        let mut sum_sq = 0.0_f64;
        let mut count = 0usize;
        let mut i = start;
        while i < end {
            let l = buffer.left[i] as f64;
            let r = buffer.right[i] as f64;
            sum_sq += l * l + r * r;
            count += 1;
            i += stride;
        }
        if count == 0 {
            return -100.0;
        }
        let mean_p = sum_sq / (count as f64);
        if mean_p > 1e-10 {
            -0.691 + 10.0 * mean_p.log10()
        } else {
            -100.0
        }
    };

    RealtimeLevels {
        peak_l_db,
        peak_r_db,
        momentary_lufs: window_lufs(0.4),
        short_term_lufs: window_lufs(3.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::buffer::{AudioBuffer, build_peaks_cache};

    fn sine_buffer(freq: f64, amp: f32, sr: u32, secs: f64) -> AudioBuffer {
        let len = ((sr as f64) * secs) as usize;
        let mut left = Vec::with_capacity(len);
        for i in 0..len {
            let t = (i as f64) / (sr as f64);
            left.push(((2.0 * std::f64::consts::PI * freq * t).sin() as f32) * amp);
        }
        let right = left.clone();
        let peaks = build_peaks_cache(&left, &right, 256);
        AudioBuffer {
            file_name: "test.wav".into(),
            file_size: 0,
            sample_rate: sr,
            channels: 2,
            left,
            right,
            peaks,
        }
    }

    #[test]
    fn analyzes_sine_lufs_and_peaks() {
        // 1kHz stereo sine at 0.1 amplitude (-20 dBFS peak)
        let buf = sine_buffer(1000.0, 0.1, 48_000, 4.0);
        let res = analyze_full_track_lufs(&buf);

        let sp = res.sample_peak.expect("sample peak");
        let tp = res.true_peak.expect("true peak");
        let int = res.integrated.expect("integrated lufs");

        assert!((sp - (-20.0)).abs() < 0.2, "unexpected sample peak {sp}");
        assert!((tp - (-20.0)).abs() < 0.2, "unexpected true peak {tp}");
        assert!(
            (-22.0..=-16.0).contains(&int),
            "unexpected integrated LUFS {int}"
        );
    }

    #[test]
    fn analyzes_silence_without_panicking() {
        let buf = sine_buffer(1000.0, 0.0, 44_100, 2.0);
        let res = analyze_full_track_lufs(&buf);
        assert_eq!(res.integrated, None);
        assert_eq!(res.lra, 0.0);
    }
}
