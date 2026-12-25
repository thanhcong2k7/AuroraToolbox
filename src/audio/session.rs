use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use crate::audio::buffer::{AudioBuffer, decode_audio_file, generate_demo_audio};
use crate::audio::lufs::{LufsResult, analyze_full_track_lufs};
use crate::audio::markers::{Marker, export_json, import_json, import_srt};
use crate::audio::metadata::{AudioMetadata, format_tech_info};
use crate::audio::player::AudioPlayer;
use crate::bg;

#[derive(Clone, Debug)]
pub enum SessionEvent {
    Loading(String),
    TrackLoaded,
    MetadataChanged,
    MarkersChanged,
    LufsUpdated,
    TransportChanged,
    StatusChanged(String),
}

type Listener = Box<dyn Fn(&SessionEvent)>;

pub struct AudioSessionInner {
    pub buffer: Option<Arc<AudioBuffer>>,
    pub player: AudioPlayer,
    pub metadata: AudioMetadata,
    pub markers: Vec<Marker>,
    pub selected_marker_id: Option<u64>,
    pub next_marker_id: u64,
    pub lufs: Option<LufsResult>,
    pub lufs_status: String,
    pub status_message: String,
    pub load_generation: u64,
    listeners: Vec<Listener>,
}

#[derive(Clone)]
pub struct AudioSession {
    inner: Rc<RefCell<AudioSessionInner>>,
}

impl AudioSession {
    pub fn new() -> Self {
        Self {
            inner: Rc::new(RefCell::new(AudioSessionInner {
                buffer: None,
                player: AudioPlayer::new(),
                metadata: AudioMetadata::default(),
                markers: Vec::new(),
                selected_marker_id: None,
                next_marker_id: 1,
                lufs: None,
                lufs_status: "Load an audio file to run ITU-R BS.1770-4 analysis.".to_string(),
                status_message: "Drop an audio file anywhere or click Open Audio / Demo Audio"
                    .to_string(),
                load_generation: 0,
                listeners: Vec::new(),
            })),
        }
    }

    pub fn subscribe<F: Fn(&SessionEvent) + 'static>(&self, f: F) {
        self.inner.borrow_mut().listeners.push(Box::new(f));
    }

    fn emit(&self, event: SessionEvent) {
        // Emit via idle_add_local or direct snapshot? Direct borrow-safe dispatch:
        // Clone event and iterate by index so callbacks can safely borrow `self.inner`.
        let count = self.inner.borrow().listeners.len();
        for i in 0..count {
            let ptr: *const dyn Fn(&SessionEvent) = {
                let inner = self.inner.borrow();
                &*inner.listeners[i] as *const dyn Fn(&SessionEvent)
            };
            // SAFETY: listeners vector is append-only during app lifetime and we drop `inner` borrow before calling.
            unsafe { (&*ptr)(&event) };
        }
    }

    pub fn borrow(&self) -> std::cell::Ref<'_, AudioSessionInner> {
        self.inner.borrow()
    }

    pub fn load_demo(&self) {
        let generation = {
            let mut inner = self.inner.borrow_mut();
            inner.load_generation += 1;
            inner.player.stop();
            inner.status_message = "Generating Demo Audio...".to_string();
            inner.load_generation
        };
        self.emit(SessionEvent::Loading("Demo Audio".to_string()));

        let session = self.clone();
        bg::run_task(
            || Ok(generate_demo_audio()),
            move |res| {
                let current_gen = session.inner.borrow().load_generation;
                if current_gen != generation {
                    return;
                }
                match res {
                    Ok((buf, meta, demo_markers)) => {
                        let buf = Arc::new(buf);
                        {
                            let mut inner = session.inner.borrow_mut();
                            inner.player.set_buffer(Some(buf.clone()));
                            inner.buffer = Some(buf.clone());
                            inner.metadata = meta;
                            if inner.markers.is_empty() {
                                inner.markers = demo_markers;
                                inner.next_marker_id = 5;
                            }
                            inner.lufs = None;
                            inner.lufs_status = "Analyzing ITU-R BS.1770-4 (48 kHz)...".to_string();
                            inner.status_message = format!("Loaded {}", buf.file_name);
                        }
                        session.emit(SessionEvent::TrackLoaded);
                        session.emit(SessionEvent::MetadataChanged);
                        session.emit(SessionEvent::MarkersChanged);
                        session.emit(SessionEvent::LufsUpdated);
                        session.reanalyze_lufs_async();
                    }
                    Err(err) => {
                        session.inner.borrow_mut().status_message = err.clone();
                        session.emit(SessionEvent::StatusChanged(err));
                    }
                }
            },
        );
    }

    pub fn load_file_async(&self, path: PathBuf) {
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("audio")
            .to_string();

        let generation = {
            let mut inner = self.inner.borrow_mut();
            inner.load_generation += 1;
            inner.player.stop();
            inner.status_message = format!("Decoding {file_name}...");
            inner.load_generation
        };
        self.emit(SessionEvent::Loading(file_name));

        let session = self.clone();
        bg::run_task(
            move || decode_audio_file(&path),
            move |res| {
                let current_gen = session.inner.borrow().load_generation;
                if current_gen != generation {
                    return;
                }
                match res {
                    Ok((buf, meta)) => {
                        let buf = Arc::new(buf);
                        {
                            let mut inner = session.inner.borrow_mut();
                            inner.player.set_buffer(Some(buf.clone()));
                            inner.buffer = Some(buf.clone());
                            inner.metadata = meta;
                            inner.lufs = None;
                            inner.lufs_status = "Analyzing ITU-R BS.1770-4 (48 kHz)...".to_string();
                            inner.status_message = format!("Loaded {}", buf.file_name);
                        }
                        session.emit(SessionEvent::TrackLoaded);
                        session.emit(SessionEvent::MetadataChanged);
                        session.emit(SessionEvent::LufsUpdated);
                        session.reanalyze_lufs_async();
                    }
                    Err(err) => {
                        session.inner.borrow_mut().status_message = err.clone();
                        session.emit(SessionEvent::StatusChanged(err));
                    }
                }
            },
        );
    }

    /// Loads an already-rendered `AudioBuffer` and resolved markers straight into Audio Studio.
    pub fn load_rendered_buffer(&self, buf: AudioBuffer, mut markers: Vec<Marker>) {
        let mut meta = AudioMetadata::with_default_title(&buf.file_name);
        meta.tech_info = format_tech_info(
            buf.sample_rate,
            buf.channels,
            buf.duration_secs(),
            buf.file_size,
        );
        markers.sort_by(|a, b| a.time.total_cmp(&b.time));
        let next_marker_id = markers.iter().map(|m| m.id).max().unwrap_or(0) + 1;

        let buf = Arc::new(buf);
        {
            let mut inner = self.inner.borrow_mut();
            inner.load_generation += 1;
            inner.player.stop();
            inner.player.set_buffer(Some(buf.clone()));
            inner.buffer = Some(buf.clone());
            inner.metadata = meta;
            inner.markers = markers;
            inner.selected_marker_id = None;
            inner.next_marker_id = next_marker_id;
            inner.lufs = None;
            inner.lufs_status = "Analyzing ITU-R BS.1770-4 (48 kHz)...".to_string();
            inner.status_message = format!("Loaded {}", buf.file_name);
        }

        self.emit(SessionEvent::TrackLoaded);
        self.emit(SessionEvent::MetadataChanged);
        self.emit(SessionEvent::MarkersChanged);
        self.emit(SessionEvent::LufsUpdated);
        self.reanalyze_lufs_async();
    }

    pub fn reanalyze_lufs_async(&self) {
        let (buf, generation) = {
            let mut inner = self.inner.borrow_mut();
            let Some(buf) = inner.buffer.clone() else {
                return;
            };
            inner.lufs_status = "Analyzing ITU-R BS.1770-4 (48 kHz)...".to_string();
            (buf, inner.load_generation)
        };
        self.emit(SessionEvent::LufsUpdated);

        let session = self.clone();
        bg::run_task(
            move || Ok(analyze_full_track_lufs(&buf)),
            move |res| {
                let mut inner = session.inner.borrow_mut();
                if inner.load_generation != generation {
                    return;
                }
                match res {
                    Ok(result) => {
                        inner.lufs = Some(result.clone());
                        inner.metadata.lufs = Some(result);
                        inner.lufs_status =
                            "Analysis complete (48 kHz BS.1770-4 K-weighted).".to_string();
                    }
                    Err(err) => {
                        inner.lufs_status = format!("LUFS analysis failed: {err}");
                    }
                }
                drop(inner);
                session.emit(SessionEvent::LufsUpdated);
            },
        );
    }

    pub fn toggle_play(&self) {
        let err = {
            let mut inner = self.inner.borrow_mut();
            inner.player.toggle_play().err()
        };
        if let Some(msg) = err {
            self.inner.borrow_mut().status_message = msg.clone();
            self.emit(SessionEvent::StatusChanged(msg));
        }
        self.emit(SessionEvent::TransportChanged);
    }

    pub fn stop(&self) {
        self.inner.borrow_mut().player.stop();
        self.emit(SessionEvent::TransportChanged);
    }

    pub fn seek_secs(&self, secs: f64) {
        self.inner.borrow().player.seek_secs(secs);
        self.emit(SessionEvent::TransportChanged);
    }

    pub fn set_loop(&self, looping: bool) {
        self.inner.borrow().player.set_loop(looping);
        self.emit(SessionEvent::TransportChanged);
    }

    pub fn set_volume(&self, vol: f32) {
        self.inner.borrow().player.set_volume(vol);
    }

    pub fn set_rate(&self, rate: f32) {
        self.inner.borrow().player.set_rate(rate);
    }

    pub fn tick(&self) -> bool {
        let mut inner = self.inner.borrow_mut();
        let was_playing = inner.player.is_playing();
        inner.player.tick_fallback();
        let now_playing = inner.player.is_playing();
        drop(inner);
        if was_playing != now_playing {
            self.emit(SessionEvent::TransportChanged);
        }
        now_playing
    }

    pub fn current_secs(&self) -> f64 {
        self.inner.borrow().player.current_secs()
    }

    pub fn duration_secs(&self) -> f64 {
        self.inner
            .borrow()
            .buffer
            .as_ref()
            .map(|b| b.duration_secs())
            .unwrap_or(0.0)
    }

    pub fn add_marker(&self, time: f64, text: String, color: String) -> u64 {
        let id = {
            let mut inner = self.inner.borrow_mut();
            let id = inner.next_marker_id;
            inner.next_marker_id += 1;
            let clean_text = if text.trim().is_empty() {
                format!("Marker {}", inner.markers.len() + 1)
            } else {
                text.trim().to_string()
            };
            inner.markers.push(Marker {
                id,
                time: time.max(0.0),
                text: clean_text,
                color,
            });
            inner.markers.sort_by(|a, b| a.time.total_cmp(&b.time));
            inner.selected_marker_id = Some(id);
            id
        };
        self.emit(SessionEvent::MarkersChanged);
        id
    }

    pub fn select_and_jump_marker(&self, id: u64) {
        let target_time = {
            let mut inner = self.inner.borrow_mut();
            inner.selected_marker_id = Some(id);
            inner.markers.iter().find(|m| m.id == id).map(|m| m.time)
        };
        if let Some(t) = target_time {
            self.seek_secs(t);
        }
        self.emit(SessionEvent::MarkersChanged);
    }

    pub fn sync_marker_to_playhead(&self, id: u64) {
        {
            let mut inner = self.inner.borrow_mut();
            let now = inner.player.current_secs();
            if let Some(m) = inner.markers.iter_mut().find(|m| m.id == id) {
                m.time = now;
            }
            inner.markers.sort_by(|a, b| a.time.total_cmp(&b.time));
        }
        self.emit(SessionEvent::MarkersChanged);
    }

    pub fn update_marker_time(&self, id: u64, time: f64) {
        let dur = self.duration_secs();
        let clamped = if dur > 0.0 {
            time.clamp(0.0, dur)
        } else {
            time.max(0.0)
        };
        {
            let mut inner = self.inner.borrow_mut();
            if let Some(m) = inner.markers.iter_mut().find(|m| m.id == id) {
                m.time = clamped;
            }
            inner.markers.sort_by(|a, b| a.time.total_cmp(&b.time));
        }
        self.emit(SessionEvent::MarkersChanged);
    }

    pub fn update_marker_text(&self, id: u64, text: String) {
        if let Some(m) = self
            .inner
            .borrow_mut()
            .markers
            .iter_mut()
            .find(|m| m.id == id)
        {
            m.text = text;
        }
        self.emit(SessionEvent::MarkersChanged);
    }

    pub fn update_marker_color(&self, id: u64, color: String) {
        if let Some(m) = self
            .inner
            .borrow_mut()
            .markers
            .iter_mut()
            .find(|m| m.id == id)
        {
            m.color = color;
        }
        self.emit(SessionEvent::MarkersChanged);
    }

    pub fn delete_marker(&self, id: u64) {
        {
            let mut inner = self.inner.borrow_mut();
            inner.markers.retain(|m| m.id != id);
            if inner.selected_marker_id == Some(id) {
                inner.selected_marker_id = None;
            }
        }
        self.emit(SessionEvent::MarkersChanged);
    }

    pub fn clear_markers(&self) {
        {
            let mut inner = self.inner.borrow_mut();
            inner.markers.clear();
            inner.selected_marker_id = None;
        }
        self.emit(SessionEvent::MarkersChanged);
    }

    pub fn update_metadata<F: FnOnce(&mut AudioMetadata)>(&self, f: F) {
        f(&mut self.inner.borrow_mut().metadata);
    }

    pub fn export_project_json_async<F>(&self, path: PathBuf, on_done: F)
    where
        F: FnOnce(Result<PathBuf, String>) + 'static,
    {
        let (metadata, markers) = {
            let inner = self.inner.borrow();
            (inner.metadata.clone(), inner.markers.clone())
        };
        bg::run_task(
            move || {
                let json = export_json(&metadata, &markers)?;
                std::fs::write(&path, json).map_err(|e| format!("Save error: {e}"))?;
                Ok(path)
            },
            on_done,
        );
    }

    pub fn import_markers_from_file_async<F>(&self, path: PathBuf, on_done: F)
    where
        F: FnOnce(Result<usize, String>) + 'static,
    {
        let session = self.clone();
        bg::run_task(
            move || {
                let content = std::fs::read_to_string(&path)
                    .map_err(|e| format!("Failed to read file: {e}"))?;
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();

                if ext == "json" {
                    import_json(&content)
                } else if ext == "srt" {
                    Ok((None, import_srt(&content)?))
                } else {
                    Err("Unsupported marker file extension (expected .json or .srt)".to_string())
                }
            },
            move |res| match res {
                Ok((imported_meta, entries)) => {
                    let count = entries.len();
                    {
                        let mut inner = session.inner.borrow_mut();
                        for (time, text, color) in entries {
                            let id = inner.next_marker_id;
                            inner.next_marker_id += 1;
                            inner.markers.push(Marker {
                                id,
                                time,
                                text,
                                color,
                            });
                        }
                        inner.markers.sort_by(|a, b| a.time.total_cmp(&b.time));
                        if let Some(m) = imported_meta {
                            if !m.title.is_empty() {
                                inner.metadata.title = m.title;
                            }
                            if !m.artist.is_empty() {
                                inner.metadata.artist = m.artist;
                            }
                            if !m.album.is_empty() {
                                inner.metadata.album = m.album;
                            }
                            if !m.year.is_empty() {
                                inner.metadata.year = m.year;
                            }
                            if !m.genre.is_empty() {
                                inner.metadata.genre = m.genre;
                            }
                            if !m.bpm.is_empty() {
                                inner.metadata.bpm = m.bpm;
                            }
                            if !m.key.is_empty() {
                                inner.metadata.key = m.key;
                            }
                            if !m.comment.is_empty() {
                                inner.metadata.comment = m.comment;
                            }
                        }
                        inner.status_message = format!("Imported {count} markers");
                    }

                    session.emit(SessionEvent::MarkersChanged);
                    session.emit(SessionEvent::MetadataChanged);
                    on_done(Ok(count));
                }
                Err(err) => on_done(Err(err)),
            },
        );
    }
}

impl Default for AudioSession {
    fn default() -> Self {
        Self::new()
    }
}
