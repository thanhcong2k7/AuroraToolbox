use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Instant;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, Stream, StreamConfig};

use crate::audio::buffer::AudioBuffer;

struct SharedPlayback {
    buffer: RwLock<Option<Arc<AudioBuffer>>>,
    playhead_bits: AtomicU64,
    is_playing: AtomicBool,
    is_loop: AtomicBool,
    volume_bits: AtomicU32,
    rate_bits: AtomicU32,
}

impl SharedPlayback {
    fn new() -> Self {
        Self {
            buffer: RwLock::new(None),
            playhead_bits: AtomicU64::new(0.0_f64.to_bits()),
            is_playing: AtomicBool::new(false),
            is_loop: AtomicBool::new(false),
            volume_bits: AtomicU32::new(0.9_f32.to_bits()),
            rate_bits: AtomicU32::new(1.0_f32.to_bits()),
        }
    }

    fn playhead(&self) -> f64 {
        f64::from_bits(self.playhead_bits.load(Ordering::Relaxed))
    }

    fn set_playhead(&self, sample_pos: f64) {
        self.playhead_bits
            .store(sample_pos.to_bits(), Ordering::Relaxed);
    }
}

pub struct AudioPlayer {
    shared: Arc<SharedPlayback>,
    stream: Option<Stream>,
    output_sample_rate: u32,
    audio_error: Option<String>,
    fallback_last_tick: Option<Instant>,
}

impl AudioPlayer {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(SharedPlayback::new()),
            stream: None,
            output_sample_rate: 44_100,
            audio_error: None,
            fallback_last_tick: None,
        }
    }

    pub fn set_buffer(&mut self, buf: Option<Arc<AudioBuffer>>) {
        self.pause();
        self.shared.set_playhead(0.0);
        if let Ok(mut guard) = self.shared.buffer.write() {
            *guard = buf;
        }
    }

    pub fn play(&mut self) -> Result<(), String> {
        let len = {
            let guard = self.shared.buffer.read().ok();
            guard.as_ref().and_then(|o| o.as_ref()).map(|b| b.len_samples()).unwrap_or(0)
        };
        if len == 0 {
            return Ok(());
        }

        if self.shared.playhead() >= (len.saturating_sub(1) as f64) {
            self.shared.set_playhead(0.0);
        }

        if self.stream.is_none()
            && let Err(err) = self.init_stream()
        {
            self.audio_error = Some(err.clone());
            self.shared.is_playing.store(true, Ordering::Relaxed);
            self.fallback_last_tick = Some(Instant::now());
            return Err(err);
        }

        if let Some(stream) = &self.stream
            && let Err(err) = stream.play()
        {
            let msg = format!("Audio output error: {err}");
            self.audio_error = Some(msg.clone());
            self.shared.is_playing.store(true, Ordering::Relaxed);
            self.fallback_last_tick = Some(Instant::now());
            return Err(msg);
        }

        self.shared.is_playing.store(true, Ordering::Relaxed);
        self.fallback_last_tick = None;
        Ok(())
    }

    pub fn pause(&mut self) {
        self.shared.is_playing.store(false, Ordering::Relaxed);
        self.fallback_last_tick = None;
        if let Some(stream) = &self.stream {
            let _ = stream.pause();
        }
    }

    pub fn toggle_play(&mut self) -> Result<(), String> {
        if self.is_playing() {
            self.pause();
            Ok(())
        } else {
            self.play()
        }
    }

    pub fn stop(&mut self) {
        self.pause();
        self.shared.set_playhead(0.0);
    }

    pub fn seek_secs(&self, secs: f64) {
        let guard = match self.shared.buffer.read() {
            Ok(g) => g,
            Err(_) => return,
        };
        let Some(buf) = guard.as_ref() else {
            return;
        };
        let target_sample = (secs.max(0.0) * (buf.sample_rate as f64))
            .min(buf.len_samples().saturating_sub(1) as f64);
        self.shared.set_playhead(target_sample);
    }

    pub fn current_secs(&self) -> f64 {
        let guard = match self.shared.buffer.read() {
            Ok(g) => g,
            Err(_) => return 0.0,
        };
        let Some(buf) = guard.as_ref() else {
            return 0.0;
        };
        if buf.sample_rate == 0 {
            0.0
        } else {
            self.shared.playhead() / (buf.sample_rate as f64)
        }
    }

    pub fn current_sample(&self) -> usize {
        self.shared.playhead().max(0.0) as usize
    }

    pub fn is_playing(&self) -> bool {
        self.shared.is_playing.load(Ordering::Relaxed)
    }

    pub fn set_loop(&self, looping: bool) {
        self.shared.is_loop.store(looping, Ordering::Relaxed);
    }

    pub fn set_volume(&self, volume: f32) {
        self.shared
            .volume_bits
            .store(volume.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn set_rate(&self, rate: f32) {
        self.shared
            .rate_bits
            .store(rate.clamp(0.25, 4.0).to_bits(), Ordering::Relaxed);
    }

    /// Advances playhead using wall clock only if hardware audio output failed.
    pub fn tick_fallback(&mut self) {
        if self.stream.is_some() || !self.is_playing() {
            return;
        }
        let now = Instant::now();
        let dt = self
            .fallback_last_tick
            .map(|prev| now.duration_since(prev).as_secs_f64())
            .unwrap_or(0.0);
        self.fallback_last_tick = Some(now);

        let guard = match self.shared.buffer.read() {
            Ok(g) => g,
            Err(_) => return,
        };
        let Some(buf) = guard.as_ref() else {
            return;
        };
        let rate = f32::from_bits(self.shared.rate_bits.load(Ordering::Relaxed)) as f64;
        let len = buf.len_samples() as f64;
        let mut pos = self.shared.playhead() + dt * (buf.sample_rate as f64) * rate;
        if pos >= len {
            if self.shared.is_loop.load(Ordering::Relaxed) && len > 0.0 {
                pos %= len;
            } else {
                pos = len;
                self.shared.is_playing.store(false, Ordering::Relaxed);
                self.fallback_last_tick = None;
            }
        }
        self.shared.set_playhead(pos);
    }

    fn init_stream(&mut self) -> Result<(), String> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| "No default audio output device found".to_string())?;
        let supported = device
            .default_output_config()
            .map_err(|e| format!("Failed to query audio output config: {e}"))?;

        self.output_sample_rate = supported.sample_rate();
        let config = supported.config();
        let sample_format = supported.sample_format();

        let stream = match sample_format {
            SampleFormat::F32 => build_stream::<f32>(&device, &config, self.shared.clone())?,
            SampleFormat::I16 => build_stream::<i16>(&device, &config, self.shared.clone())?,
            SampleFormat::U16 => build_stream::<u16>(&device, &config, self.shared.clone())?,
            SampleFormat::I32 => build_stream::<i32>(&device, &config, self.shared.clone())?,
            SampleFormat::F64 => build_stream::<f64>(&device, &config, self.shared.clone())?,
            other => return Err(format!("Unsupported output sample format: {other:?}")),
        };

        self.stream = Some(stream);
        self.audio_error = None;
        Ok(())
    }
}

impl Default for AudioPlayer {
    fn default() -> Self {
        Self::new()
    }
}

fn build_stream<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    shared: Arc<SharedPlayback>,
) -> Result<Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let out_channels = config.channels.max(1) as usize;
    let out_sr = config.sample_rate as f64;

    device
        .build_output_stream(
            *config,
            move |output: &mut [T], _: &cpal::OutputCallbackInfo| {
                let silence = T::from_sample(0.0_f32);
                if !shared.is_playing.load(Ordering::Relaxed) {
                    output.fill(silence);
                    return;
                }

                let Ok(guard) = shared.buffer.try_read() else {
                    output.fill(silence);
                    return;
                };
                let Some(buf) = guard.as_ref() else {
                    output.fill(silence);
                    return;
                };
                let len = buf.len_samples();
                if len == 0 {
                    output.fill(silence);
                    return;
                }

                let vol = f32::from_bits(shared.volume_bits.load(Ordering::Relaxed));
                let rate = f32::from_bits(shared.rate_bits.load(Ordering::Relaxed)) as f64;
                let step = (buf.sample_rate as f64 / out_sr.max(1.0)) * rate;
                let looping = shared.is_loop.load(Ordering::Relaxed);
                let mut pos = shared.playhead();

                for frame in output.chunks_mut(out_channels) {
                    if pos >= (len as f64) {
                        if looping {
                            pos %= len as f64;
                        } else {
                            shared.is_playing.store(false, Ordering::Relaxed);
                            frame.fill(silence);
                            continue;
                        }
                    }

                    let idx0 = pos.floor() as usize;
                    let idx1 = if idx0 + 1 < len {
                        idx0 + 1
                    } else if looping {
                        0
                    } else {
                        idx0
                    };
                    let frac = (pos - (idx0 as f64)) as f32;

                    let l = (buf.left[idx0] + (buf.left[idx1] - buf.left[idx0]) * frac) * vol;
                    let r = (buf.right[idx0] + (buf.right[idx1] - buf.right[idx0]) * frac) * vol;

                    if out_channels == 1 {
                        frame[0] = T::from_sample((l + r) * 0.5);
                    } else {
                        frame[0] = T::from_sample(l);
                        frame[1] = T::from_sample(r);
                        for extra in frame.iter_mut().skip(2) {
                            *extra = silence;
                        }
                    }

                    pos += step;
                }

                shared.set_playhead(pos.min(len as f64));
            },
            |err| {
                eprintln!("CPAL output stream error: {err}");
            },
            None,
        )
        .map_err(|e| format!("Failed to build audio stream: {e}"))
}
