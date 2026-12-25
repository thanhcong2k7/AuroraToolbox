use std::f64::consts::FRAC_PI_2;
use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;

use crate::audio::buffer::{AudioBuffer, build_peaks_cache};
use crate::audio::markers::Marker;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FadeCurve {
    #[default]
    EqualPower,
    Linear,
    SmoothStep,
    Exponential,
}

impl FadeCurve {
    pub const ALL: [Self; 4] = [
        Self::EqualPower,
        Self::Linear,
        Self::SmoothStep,
        Self::Exponential,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::EqualPower => "Equal Power",
            Self::Linear => "Linear",
            Self::SmoothStep => "S-Curve",
            Self::Exponential => "Exponential",
        }
    }

    pub fn from_index(idx: u32) -> Self {
        Self::ALL.get(idx as usize).copied().unwrap_or(Self::EqualPower)
    }

    pub fn index(self) -> u32 {
        Self::ALL.iter().position(|c| *c == self).unwrap_or(0) as u32
    }

    /// Gain ramp `0.0 -> 1.0` as `progress` goes from `0.0` to `1.0`.
    pub fn fade_in_gain(self, progress: f64) -> f32 {
        let p = progress.clamp(0.0, 1.0);
        let g = match self {
            Self::EqualPower => (p * FRAC_PI_2).sin(),
            Self::Linear => p,
            Self::SmoothStep => p * p * (3.0 - 2.0 * p),
            Self::Exponential => p * p,
        };
        g as f32
    }

    /// Gain ramp `1.0 -> 0.0` as `progress` goes from `0.0` to `1.0`.
    pub fn fade_out_gain(self, progress: f64) -> f32 {
        let p = progress.clamp(0.0, 1.0);
        let g = match self {
            Self::EqualPower => (p * FRAC_PI_2).cos(),
            Self::Linear => 1.0 - p,
            Self::SmoothStep => {
                let r = 1.0 - p;
                r * r * (3.0 - 2.0 * r)
            }
            Self::Exponential => {
                let r = 1.0 - p;
                r * r
            }
        };
        g as f32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TrimmedMarkerPolicy {
    #[default]
    HideClipped,
    ClampToEdge,
    DeleteClipped,
}

impl TrimmedMarkerPolicy {
    pub const ALL: [Self; 3] = [Self::HideClipped, Self::ClampToEdge, Self::DeleteClipped];

    pub fn label(self) -> &'static str {
        match self {
            Self::HideClipped => "Hide Clipped (Non-destructive)",
            Self::ClampToEdge => "Clamp to Trim Edge",
            Self::DeleteClipped => "Delete Clipped",
        }
    }

    pub fn from_index(idx: u32) -> Self {
        Self::ALL
            .get(idx as usize)
            .copied()
            .unwrap_or(Self::HideClipped)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum InteriorCutPolicy {
    #[default]
    Remove,
    SnapToCutPoint,
}

impl InteriorCutPolicy {
    pub const ALL: [Self; 2] = [Self::Remove, Self::SnapToCutPoint];

    pub fn label(self) -> &'static str {
        match self {
            Self::Remove => "Remove Cut Markers",
            Self::SnapToCutPoint => "Snap to Splice Point",
        }
    }

    pub fn from_index(idx: u32) -> Self {
        Self::ALL.get(idx as usize).copied().unwrap_or(Self::Remove)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DeleteClipMarkerPolicy {
    #[default]
    DeleteAttached,
    DetachToGlobal,
}

impl DeleteClipMarkerPolicy {
    pub const ALL: [Self; 2] = [Self::DeleteAttached, Self::DetachToGlobal];

    pub fn label(self) -> &'static str {
        match self {
            Self::DeleteAttached => "Delete Attached Markers",
            Self::DetachToGlobal => "Detach to Global Timeline",
        }
    }

    pub fn from_index(idx: u32) -> Self {
        Self::ALL
            .get(idx as usize)
            .copied()
            .unwrap_or(Self::DeleteAttached)
    }
}

#[derive(Clone, Debug)]
pub struct AudioClip {
    pub id: u64,
    pub name: String,
    pub source: Arc<AudioBuffer>,
    pub trim_start: f64,
    pub trim_end: f64,
    pub fade_in: f64,
    pub fade_out: f64,
    pub fade_curve: FadeCurve,
    pub blend_with_prev: f64,
    pub gap_before: f64,
    pub gain_db: f64,
}

impl AudioClip {
    pub fn effective_duration(&self) -> f64 {
        (self.trim_end - self.trim_start).max(0.0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClipPlacement {
    pub clip_id: u64,
    pub index: usize,
    pub timeline_start: f64,
    pub timeline_end: f64,
    pub effective_blend: f64,
    pub effective_duration: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TimelineLayout {
    pub placements: Vec<ClipPlacement>,
    pub total_duration: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MarkerAnchor {
    Attached { clip_id: u64, offset_in_source: f64 },
    Global { timeline_time: f64 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct TimelineMarker {
    pub id: u64,
    pub text: String,
    pub color: String,
    pub anchor: MarkerAnchor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolvedMarkerStatus {
    Active,
    InCrossfade,
    TrimmedOut,
    ClampedToEdge,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedMarker {
    pub id: u64,
    pub text: String,
    pub color: String,
    pub anchor: MarkerAnchor,
    pub clip_index: Option<usize>,
    pub clip_name: Option<String>,
    pub timeline_time: Option<f64>,
    pub status: ResolvedMarkerStatus,
}

#[derive(Clone, Debug)]
pub struct ConcatTimeline {
    pub clips: Vec<AudioClip>,
    pub markers: Vec<TimelineMarker>,
    pub next_clip_id: u64,
    pub next_marker_id: u64,
    pub trimmed_policy: TrimmedMarkerPolicy,
    pub delete_policy: DeleteClipMarkerPolicy,
}

impl Default for ConcatTimeline {
    fn default() -> Self {
        Self {
            clips: Vec::new(),
            markers: Vec::new(),
            next_clip_id: 1,
            next_marker_id: 1,
            trimmed_policy: TrimmedMarkerPolicy::HideClipped,
            delete_policy: DeleteClipMarkerPolicy::DeleteAttached,
        }
    }
}

impl ConcatTimeline {
    pub fn compute_layout(&self) -> TimelineLayout {
        compute_timeline_layout(&self.clips)
    }

    pub fn insert_clip_at(&mut self, index: usize, name: String, source: Arc<AudioBuffer>) -> u64 {
        let id = self.next_clip_id;
        self.next_clip_id += 1;
        let dur = source.duration_secs().max(0.01);
        let pos = index.min(self.clips.len());
        self.clips.insert(
            pos,
            AudioClip {
                id,
                name,
                source,
                trim_start: 0.0,
                trim_end: dur,
                fade_in: 0.0,
                fade_out: 0.0,
                fade_curve: FadeCurve::EqualPower,
                blend_with_prev: 0.0,
                gap_before: 0.0,
                gain_db: 0.0,
            },
        );
        if let Some(first) = self.clips.first_mut() {
            first.blend_with_prev = 0.0;
        }
        id
    }

    pub fn insert_clip_with_markers(
        &mut self,
        index: usize,
        name: String,
        source: Arc<AudioBuffer>,
        markers: &[Marker],
    ) -> u64 {
        let max_dur = source.duration_secs().max(0.0);
        let clip_id = self.insert_clip_at(index, name, source);
        for m in markers {
            let id = self.next_marker_id;
            self.next_marker_id += 1;
            self.markers.push(TimelineMarker {
                id,
                text: m.text.clone(),
                color: m.color.clone(),
                anchor: MarkerAnchor::Attached {
                    clip_id,
                    offset_in_source: m.time.clamp(0.0, max_dur),
                },
            });
        }
        clip_id
    }

    pub fn move_clip_up(&mut self, clip_id: u64) -> bool {
        let Some(idx) = self.clips.iter().position(|c| c.id == clip_id) else {
            return false;
        };
        if idx == 0 {
            return false;
        }
        self.clips.swap(idx - 1, idx);
        if let Some(first) = self.clips.first_mut() {
            first.blend_with_prev = 0.0;
        }
        true
    }

    pub fn move_clip_down(&mut self, clip_id: u64) -> bool {
        let Some(idx) = self.clips.iter().position(|c| c.id == clip_id) else {
            return false;
        };
        if idx + 1 >= self.clips.len() {
            return false;
        }
        self.clips.swap(idx, idx + 1);
        if let Some(first) = self.clips.first_mut() {
            first.blend_with_prev = 0.0;
        }
        true
    }

    pub fn duplicate_clip(&mut self, clip_id: u64, clone_markers: bool) -> Option<u64> {
        let idx = self.clips.iter().position(|c| c.id == clip_id)?;
        let mut copy = self.clips[idx].clone();
        let new_id = self.next_clip_id;
        self.next_clip_id += 1;
        copy.id = new_id;
        copy.name = format!("{} (Copy)", copy.name);
        copy.blend_with_prev = 0.0;
        self.clips.insert(idx + 1, copy);

        if clone_markers {
            let to_clone: Vec<TimelineMarker> = self
                .markers
                .iter()
                .filter(|m| matches!(m.anchor, MarkerAnchor::Attached { clip_id: cid, .. } if cid == clip_id))
                .cloned()
                .collect();
            for mut m in to_clone {
                m.id = self.next_marker_id;
                self.next_marker_id += 1;
                if let MarkerAnchor::Attached {
                    offset_in_source, ..
                } = m.anchor
                {
                    m.anchor = MarkerAnchor::Attached {
                        clip_id: new_id,
                        offset_in_source,
                    };
                }
                self.markers.push(m);
            }
        }
        Some(new_id)
    }

    pub fn delete_clip(&mut self, clip_id: u64) -> bool {
        let Some(idx) = self.clips.iter().position(|c| c.id == clip_id) else {
            return false;
        };
        let resolved_before = self.resolve_markers();
        self.clips.remove(idx);
        if let Some(first) = self.clips.first_mut() {
            first.blend_with_prev = 0.0;
        }
        let new_total = self.compute_layout().total_duration;

        match self.delete_policy {
            DeleteClipMarkerPolicy::DeleteAttached => {
                self.markers.retain(|m| {
                    !matches!(m.anchor, MarkerAnchor::Attached { clip_id: cid, .. } if cid == clip_id)
                });
            }
            DeleteClipMarkerPolicy::DetachToGlobal => {
                for m in &mut self.markers {
                    if matches!(m.anchor, MarkerAnchor::Attached { clip_id: cid, .. } if cid == clip_id)
                    {
                        let last_time = resolved_before
                            .iter()
                            .find(|r| r.id == m.id)
                            .and_then(|r| r.timeline_time)
                            .unwrap_or(0.0)
                            .clamp(0.0, new_total);
                        m.anchor = MarkerAnchor::Global {
                            timeline_time: last_time,
                        };
                    }
                }
            }
        }

        true
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_clip_params(
        &mut self,
        clip_id: u64,
        trim_start: f64,
        trim_end: f64,
        fade_in: f64,
        fade_out: f64,
        fade_curve: FadeCurve,
        blend_with_prev: f64,
        gap_before: f64,
        gain_db: f64,
    ) -> Result<(), String> {
        let idx = self
            .clips
            .iter()
            .position(|c| c.id == clip_id)
            .ok_or_else(|| format!("Clip #{clip_id} not found"))?;

        let max_dur = self.clips[idx].source.duration_secs();
        let ts = trim_start.clamp(0.0, max_dur);
        let te = trim_end.clamp(0.0, max_dur);
        if te <= ts + 0.01 {
            return Err("Trim end must be at least 0.01s after trim start".to_string());
        }

        let eff = te - ts;
        let clip = &mut self.clips[idx];
        clip.trim_start = ts;
        clip.trim_end = te;
        clip.fade_in = fade_in.max(0.0).min(eff);
        clip.fade_out = fade_out.max(0.0).min(eff);
        clip.fade_curve = fade_curve;
        clip.gap_before = gap_before.max(0.0);
        clip.blend_with_prev = if idx == 0 || clip.gap_before > 0.0 {
            0.0
        } else {
            blend_with_prev.max(0.0).min(eff)
        };
        clip.gain_db = gain_db.clamp(-48.0, 24.0);

        if self.trimmed_policy == TrimmedMarkerPolicy::DeleteClipped {
            self.markers.retain(|m| match m.anchor {
                MarkerAnchor::Attached {
                    clip_id: cid,
                    offset_in_source,
                } if cid == clip_id => offset_in_source >= ts - 1e-6 && offset_in_source <= te + 1e-6,
                _ => true,
            });
        }

        Ok(())
    }

    pub fn split_clip(&mut self, clip_id: u64, offset_in_clip: f64) -> Result<(u64, u64), String> {
        let idx = self
            .clips
            .iter()
            .position(|c| c.id == clip_id)
            .ok_or_else(|| format!("Clip #{clip_id} not found"))?;

        let orig = self.clips[idx].clone();
        let eff = orig.effective_duration();
        if offset_in_clip <= 0.02 || offset_in_clip >= eff - 0.02 {
            return Err("Split position must be inside the trimmed clip".to_string());
        }

        let split_src = orig.trim_start + offset_in_clip;
        let right_id = self.next_clip_id;
        self.next_clip_id += 1;

        let left_clip = AudioClip {
            id: orig.id,
            name: format!("{} [1]", orig.name),
            source: orig.source.clone(),
            trim_start: orig.trim_start,
            trim_end: split_src,
            fade_in: orig.fade_in.min(offset_in_clip),
            fade_out: 0.0,
            fade_curve: orig.fade_curve,
            blend_with_prev: orig.blend_with_prev,
            gap_before: orig.gap_before,
            gain_db: orig.gain_db,
        };
        let right_dur = orig.trim_end - split_src;
        let right_clip = AudioClip {
            id: right_id,
            name: format!("{} [2]", orig.name),
            source: orig.source,
            trim_start: split_src,
            trim_end: orig.trim_end,
            fade_in: 0.0,
            fade_out: orig.fade_out.min(right_dur),
            fade_curve: orig.fade_curve,
            blend_with_prev: 0.0,
            gap_before: 0.0,
            gain_db: orig.gain_db,
        };

        self.clips[idx] = left_clip;
        self.clips.insert(idx + 1, right_clip);

        for m in &mut self.markers {
            if let MarkerAnchor::Attached {
                clip_id: cid,
                offset_in_source,
            } = &mut m.anchor
                && *cid == clip_id
                && *offset_in_source >= split_src - 1e-6
            {
                *cid = right_id;
            }
        }

        Ok((orig.id, right_id))
    }

    pub fn cut_middle_range(
        &mut self,
        clip_id: u64,
        cut_start_in_clip: f64,
        cut_end_in_clip: f64,
        splice_blend: f64,
        interior_policy: InteriorCutPolicy,
    ) -> Result<(u64, u64), String> {
        let idx = self
            .clips
            .iter()
            .position(|c| c.id == clip_id)
            .ok_or_else(|| format!("Clip #{clip_id} not found"))?;

        let orig = self.clips[idx].clone();
        let eff = orig.effective_duration();
        if cut_start_in_clip <= 0.02 {
            return Err("Cut start must be > 0.02s (use Trim Start for leading cuts)".to_string());
        }
        if cut_end_in_clip >= eff - 0.02 {
            return Err("Cut end must leave > 0.02s after cut (use Trim End for trailing cuts)".to_string());
        }
        if cut_end_in_clip <= cut_start_in_clip + 0.02 {
            return Err("Cut range must be larger than 0.02s".to_string());
        }

        let cut_start_src = orig.trim_start + cut_start_in_clip;
        let cut_end_src = orig.trim_start + cut_end_in_clip;
        let left_len = cut_start_src - orig.trim_start;
        let right_len = orig.trim_end - cut_end_src;
        let clamped_blend = splice_blend.max(0.0).min(left_len).min(right_len);

        let right_id = self.next_clip_id;
        self.next_clip_id += 1;

        let left_clip = AudioClip {
            id: orig.id,
            name: format!("{} (A)", orig.name),
            source: orig.source.clone(),
            trim_start: orig.trim_start,
            trim_end: cut_start_src,
            fade_in: orig.fade_in.min(left_len),
            fade_out: 0.0,
            fade_curve: orig.fade_curve,
            blend_with_prev: orig.blend_with_prev,
            gap_before: orig.gap_before,
            gain_db: orig.gain_db,
        };
        let right_clip = AudioClip {
            id: right_id,
            name: format!("{} (B)", orig.name),
            source: orig.source,
            trim_start: cut_end_src,
            trim_end: orig.trim_end,
            fade_in: 0.0,
            fade_out: orig.fade_out.min(right_len),
            fade_curve: orig.fade_curve,
            blend_with_prev: clamped_blend,
            gap_before: 0.0,
            gain_db: orig.gain_db,
        };

        self.clips[idx] = left_clip;
        self.clips.insert(idx + 1, right_clip);

        let mut updated_markers = Vec::with_capacity(self.markers.len());
        for mut m in self.markers.drain(..) {
            match &mut m.anchor {
                MarkerAnchor::Attached {
                    clip_id: cid,
                    offset_in_source,
                } if *cid == clip_id => {
                    if *offset_in_source <= cut_start_src + 1e-6 {
                        updated_markers.push(m);
                    } else if *offset_in_source >= cut_end_src - 1e-6 {
                        *cid = right_id;
                        updated_markers.push(m);
                    } else {
                        match interior_policy {
                            InteriorCutPolicy::Remove => {}
                            InteriorCutPolicy::SnapToCutPoint => {
                                *offset_in_source = cut_start_src;
                                updated_markers.push(m);
                            }
                        }
                    }
                }
                _ => updated_markers.push(m),
            }
        }
        self.markers = updated_markers;

        Ok((orig.id, right_id))
    }

    pub fn add_attached_marker(
        &mut self,
        clip_id: u64,
        offset_in_clip: f64,
        text: String,
        color: String,
    ) -> Result<u64, String> {
        let clip = self
            .clips
            .iter()
            .find(|c| c.id == clip_id)
            .ok_or_else(|| format!("Clip #{clip_id} not found"))?;
        let clean_text = if text.trim().is_empty() {
            "Marker".to_string()
        } else {
            text.trim().to_string()
        };
        let eff = clip.effective_duration();
        let src_offset = clip.trim_start + offset_in_clip.clamp(0.0, eff);
        let id = self.next_marker_id;
        self.next_marker_id += 1;
        self.markers.push(TimelineMarker {
            id,
            text: clean_text,
            color,
            anchor: MarkerAnchor::Attached {
                clip_id,
                offset_in_source: src_offset,
            },
        });
        Ok(id)
    }

    pub fn add_global_marker(&mut self, timeline_time: f64, text: String, color: String) -> u64 {
        let clean_text = if text.trim().is_empty() {
            "Marker".to_string()
        } else {
            text.trim().to_string()
        };
        let id = self.next_marker_id;
        self.next_marker_id += 1;
        self.markers.push(TimelineMarker {
            id,
            text: clean_text,
            color,
            anchor: MarkerAnchor::Global {
                timeline_time: timeline_time.max(0.0),
            },
        });
        id
    }

    pub fn toggle_marker_attachment(&mut self, marker_id: u64) -> Result<(), String> {
        let layout = self.compute_layout();
        let resolved = self.resolve_markers();
        let resolved_time = resolved
            .iter()
            .find(|r| r.id == marker_id)
            .and_then(|r| r.timeline_time);

        let m = self
            .markers
            .iter_mut()
            .find(|m| m.id == marker_id)
            .ok_or_else(|| format!("Marker #{marker_id} not found"))?;

        match m.anchor {
            MarkerAnchor::Attached { .. } => {
                let t = resolved_time.unwrap_or(0.0);
                m.anchor = MarkerAnchor::Global { timeline_time: t };
                Ok(())
            }
            MarkerAnchor::Global { timeline_time } => {
                let placement = layout
                    .placements
                    .iter()
                    .find(|p| timeline_time >= p.timeline_start - 1e-6 && timeline_time <= p.timeline_end + 1e-6)
                    .or_else(|| {
                        layout.placements.iter().min_by(|a, b| {
                            let da = (timeline_time - a.timeline_start)
                                .abs()
                                .min((timeline_time - a.timeline_end).abs());
                            let db = (timeline_time - b.timeline_start)
                                .abs()
                                .min((timeline_time - b.timeline_end).abs());
                            da.total_cmp(&db)
                        })
                    })
                    .ok_or_else(|| "No tracks available to attach marker".to_string())?;
                let clip = &self.clips[placement.index];
                let local = (timeline_time - placement.timeline_start)
                    .clamp(0.0, placement.effective_duration);
                m.anchor = MarkerAnchor::Attached {
                    clip_id: clip.id,
                    offset_in_source: clip.trim_start + local,
                };
                Ok(())
            }
        }
    }

    pub fn delete_marker(&mut self, marker_id: u64) -> bool {
        let before = self.markers.len();
        self.markers.retain(|m| m.id != marker_id);
        self.markers.len() != before
    }

    pub fn resolve_markers(&self) -> Vec<ResolvedMarker> {
        let layout = self.compute_layout();
        let mut out = Vec::with_capacity(self.markers.len());

        for m in &self.markers {
            match m.anchor {
                MarkerAnchor::Global { timeline_time } => {
                    let clamped = timeline_time.clamp(0.0, layout.total_duration.max(0.0));
                    out.push(ResolvedMarker {
                        id: m.id,
                        text: m.text.clone(),
                        color: m.color.clone(),
                        anchor: m.anchor.clone(),
                        clip_index: None,
                        clip_name: None,
                        timeline_time: Some(clamped),
                        status: ResolvedMarkerStatus::Active,
                    });
                }
                MarkerAnchor::Attached {
                    clip_id,
                    offset_in_source,
                } => {
                    let Some(placement) = layout.placements.iter().find(|p| p.clip_id == clip_id)
                    else {
                        out.push(ResolvedMarker {
                            id: m.id,
                            text: m.text.clone(),
                            color: m.color.clone(),
                            anchor: m.anchor.clone(),
                            clip_index: None,
                            clip_name: None,
                            timeline_time: None,
                            status: ResolvedMarkerStatus::TrimmedOut,
                        });
                        continue;
                    };

                    let clip = &self.clips[placement.index];
                    let in_bounds = offset_in_source >= clip.trim_start - 1e-6
                        && offset_in_source <= clip.trim_end + 1e-6;

                    if !in_bounds {
                        match self.trimmed_policy {
                            TrimmedMarkerPolicy::HideClipped
                            | TrimmedMarkerPolicy::DeleteClipped => {
                                out.push(ResolvedMarker {
                                    id: m.id,
                                    text: m.text.clone(),
                                    color: m.color.clone(),
                                    anchor: m.anchor.clone(),
                                    clip_index: Some(placement.index),
                                    clip_name: Some(clip.name.clone()),
                                    timeline_time: None,
                                    status: ResolvedMarkerStatus::TrimmedOut,
                                });
                            }
                            TrimmedMarkerPolicy::ClampToEdge => {
                                let clamped_src =
                                    offset_in_source.clamp(clip.trim_start, clip.trim_end);
                                let t = placement.timeline_start
                                    + (clamped_src - clip.trim_start)
                                        .clamp(0.0, placement.effective_duration);
                                out.push(ResolvedMarker {
                                    id: m.id,
                                    text: m.text.clone(),
                                    color: m.color.clone(),
                                    anchor: m.anchor.clone(),
                                    clip_index: Some(placement.index),
                                    clip_name: Some(clip.name.clone()),
                                    timeline_time: Some(t),
                                    status: ResolvedMarkerStatus::ClampedToEdge,
                                });
                            }
                        }
                    } else {
                        let local = (offset_in_source - clip.trim_start)
                            .clamp(0.0, placement.effective_duration);
                        let t = placement.timeline_start + local;

                        let in_prev_blend = placement.effective_blend > 1e-6
                            && t <= placement.timeline_start + placement.effective_blend + 1e-6;
                        let in_next_blend = layout
                            .placements
                            .get(placement.index + 1)
                            .is_some_and(|next_p| {
                                next_p.effective_blend > 1e-6
                                    && t >= next_p.timeline_start - 1e-6
                            });

                        let status = if in_prev_blend || in_next_blend {
                            ResolvedMarkerStatus::InCrossfade
                        } else {
                            ResolvedMarkerStatus::Active
                        };

                        out.push(ResolvedMarker {
                            id: m.id,
                            text: m.text.clone(),
                            color: m.color.clone(),
                            anchor: m.anchor.clone(),
                            clip_index: Some(placement.index),
                            clip_name: Some(clip.name.clone()),
                            timeline_time: Some(t),
                            status,
                        });
                    }
                }
            }
        }

        out.sort_by(|a, b| match (a.timeline_time, b.timeline_time) {
            (Some(ta), Some(tb)) => ta.total_cmp(&tb).then_with(|| a.id.cmp(&b.id)),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a.id.cmp(&b.id),
        });

        out
    }

    pub fn exportable_markers(&self) -> Vec<Marker> {
        self.resolve_markers()
            .into_iter()
            .filter_map(|r| {
                r.timeline_time.map(|time| Marker {
                    id: r.id,
                    time,
                    text: r.text,
                    color: r.color,
                })
            })
            .collect()
    }
}

pub fn compute_timeline_layout(clips: &[AudioClip]) -> TimelineLayout {
    let mut placements: Vec<ClipPlacement> = Vec::with_capacity(clips.len());
    let mut total_duration = 0.0_f64;

    for (idx, clip) in clips.iter().enumerate() {
        let eff_dur = clip.effective_duration();
        let (timeline_start, effective_blend) = if idx == 0 {
            (clip.gap_before.max(0.0), 0.0)
        } else {
            let prev = &placements[idx - 1];
            if clip.gap_before > 0.0 {
                (prev.timeline_end + clip.gap_before.max(0.0), 0.0)
            } else {
                let max_blend = eff_dur.min(prev.effective_duration);
                let blend = clip.blend_with_prev.clamp(0.0, max_blend);
                (prev.timeline_end - blend, blend)
            }
        };
        let timeline_end = timeline_start + eff_dur;
        total_duration = total_duration.max(timeline_end);
        placements.push(ClipPlacement {
            clip_id: clip.id,
            index: idx,
            timeline_start,
            timeline_end,
            effective_blend,
            effective_duration: eff_dur,
        });
    }

    TimelineLayout {
        placements,
        total_duration,
    }
}

#[inline]
fn sample_at_resampling(samples: &[f32], out_rel_idx: usize, src_sr: u32, dst_sr: u32) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    if src_sr == dst_sr || src_sr == 0 || dst_sr == 0 {
        return samples.get(out_rel_idx).copied().unwrap_or(0.0);
    }
    let ratio = (src_sr as f64) / (dst_sr as f64);
    let last_idx = samples.len() - 1;
    let src_pos = (out_rel_idx as f64) * ratio;
    let idx0 = (src_pos.floor() as usize).min(last_idx);
    let idx1 = (idx0 + 1).min(last_idx);
    let frac = (src_pos - (idx0 as f64)).clamp(0.0, 1.0) as f32;
    let s0 = samples[idx0];
    let s1 = samples[idx1];
    s0 + (s1 - s0) * frac
}

struct ClipMixPlan {
    clip_idx: usize,
    src_sr: u32,
    start_src_sample: usize,
    end_src_sample: usize,
    start_out_idx: usize,
    end_out_idx: usize,
    eff_dur: f64,
    fade_in_dur: f64,
    fade_out_dur: f64,
    clip_gain: f32,
    fade_curve: FadeCurve,
}

fn build_mix_plans(
    clips: &[AudioClip],
    layout: &TimelineLayout,
    sr: u32,
    total_samples: usize,
) -> Vec<ClipMixPlan> {
    let mut plans = Vec::with_capacity(clips.len());

    for (idx, clip) in clips.iter().enumerate() {
        let placement = &layout.placements[idx];
        let eff_dur = placement.effective_duration;
        if eff_dur <= 0.0 {
            continue;
        }

        let src = &clip.source;
        let src_sr = src.sample_rate.max(1);
        let max_src = src.left.len().min(src.right.len());
        let start_src_sample = ((clip.trim_start * (src_sr as f64)).round() as usize).min(max_src);
        let end_src_sample = ((clip.trim_end * (src_sr as f64)).round() as usize).min(max_src);
        if end_src_sample <= start_src_sample {
            continue;
        }

        let raw_len = end_src_sample - start_src_sample;
        let clip_len_samples = if src_sr == sr {
            raw_len
        } else {
            (((raw_len as f64) * (sr as f64)) / (src_sr as f64))
                .round()
                .max(1.0) as usize
        };
        if clip_len_samples == 0 {
            continue;
        }

        let start_out_idx = (placement.timeline_start * (sr as f64)).round() as usize;
        if start_out_idx >= total_samples {
            continue;
        }
        let end_out_idx = start_out_idx.saturating_add(clip_len_samples).min(total_samples);
        if end_out_idx <= start_out_idx {
            continue;
        }

        let next_blend = layout
            .placements
            .get(idx + 1)
            .map(|p| p.effective_blend)
            .unwrap_or(0.0);
        let mut fade_in_dur = clip.fade_in.max(placement.effective_blend);
        let mut fade_out_dur = clip.fade_out.max(next_blend);
        if fade_in_dur + fade_out_dur > eff_dur && (fade_in_dur + fade_out_dur) > 0.0 {
            let scale = eff_dur / (fade_in_dur + fade_out_dur);
            fade_in_dur *= scale;
            fade_out_dur *= scale;
        }

        plans.push(ClipMixPlan {
            clip_idx: idx,
            src_sr,
            start_src_sample,
            end_src_sample,
            start_out_idx,
            end_out_idx,
            eff_dur,
            fade_in_dur,
            fade_out_dur,
            clip_gain: 10.0_f32.powf((clip.gain_db as f32) / 20.0),
            fade_curve: clip.fade_curve,
        });
    }

    plans
}

fn mix_range_into(
    clips: &[AudioClip],
    plans: &[ClipMixPlan],
    range_start: usize,
    range_end: usize,
    sr: u32,
    dst_l: &mut [f32],
    dst_r: &mut [f32],
) {
    let chunk_len = range_end.saturating_sub(range_start);
    dst_l[..chunk_len].fill(0.0);
    dst_r[..chunk_len].fill(0.0);

    for plan in plans {
        if plan.end_out_idx <= range_start || plan.start_out_idx >= range_end {
            continue;
        }
        let src = &clips[plan.clip_idx].source;
        let raw_l = &src.left[plan.start_src_sample..plan.end_src_sample];
        let raw_r = &src.right[plan.start_src_sample..plan.end_src_sample];

        let ov_start = range_start.max(plan.start_out_idx);
        let ov_end = range_end.min(plan.end_out_idx);

        for out_idx in ov_start..ov_end {
            let s = out_idx - plan.start_out_idx;
            let dst_idx = out_idx - range_start;
            let t_clip = (s as f64) / (sr as f64);
            let mut env = plan.clip_gain;

            if plan.fade_in_dur > 1e-6 && t_clip < plan.fade_in_dur {
                env *= plan.fade_curve.fade_in_gain(t_clip / plan.fade_in_dur);
            }
            let rem = plan.eff_dur - t_clip;
            if plan.fade_out_dur > 1e-6 && rem < plan.fade_out_dur {
                let progress = 1.0 - (rem / plan.fade_out_dur);
                env *= plan.fade_curve.fade_out_gain(progress);
            }

            let sl = sample_at_resampling(raw_l, s, plan.src_sr, sr);
            let sr_val = sample_at_resampling(raw_r, s, plan.src_sr, sr);
            dst_l[dst_idx] += sl * env;
            dst_r[dst_idx] += sr_val * env;
        }
    }

    for s in dst_l[..chunk_len]
        .iter_mut()
        .chain(dst_r[..chunk_len].iter_mut())
    {
        *s = s.clamp(-1.0, 1.0);
    }
}

pub fn render_timeline(
    clips: &[AudioClip],
    target_sample_rate: Option<u32>,
    output_name: &str,
) -> Result<AudioBuffer, String> {
    if clips.is_empty() {
        return Err("Add at least one audio track before rendering".to_string());
    }

    let sr = target_sample_rate
        .filter(|&r| r > 0)
        .unwrap_or_else(|| clips[0].source.sample_rate.max(8_000));
    let layout = compute_timeline_layout(clips);
    let total_samples = ((layout.total_duration * (sr as f64)).ceil() as usize).max(1);
    let plans = build_mix_plans(clips, &layout, sr, total_samples);

    let mut out_left = vec![0.0_f32; total_samples];
    let mut out_right = vec![0.0_f32; total_samples];
    mix_range_into(clips, &plans, 0, total_samples, sr, &mut out_left, &mut out_right);

    let peaks = build_peaks_cache(&out_left, &out_right, 256);
    Ok(AudioBuffer {
        file_name: output_name.to_string(),
        file_size: (total_samples as u64) * 4 + 44,
        sample_rate: sr,
        channels: 2,
        left: out_left,
        right: out_right,
        peaks,
    })
}

fn write_wav_pcm16_header(
    w: &mut impl Write,
    sample_rate: u32,
    total_samples: usize,
) -> Result<(), String> {
    let num_channels: u16 = 2;
    let bits_per_sample: u16 = 16;
    let sr = sample_rate.max(8_000);
    let byte_rate = sr * u32::from(num_channels) * u32::from(bits_per_sample / 8);
    let block_align = num_channels * (bits_per_sample / 8);
    let data_bytes = (total_samples as u64) * u64::from(block_align);
    let data_size_u32 = u32::try_from(data_bytes)
        .map_err(|_| "Exported audio exceeds 4 GiB RIFF WAV limit".to_string())?;
    let riff_size = data_size_u32
        .checked_add(36)
        .ok_or_else(|| "Exported audio exceeds 4 GiB RIFF WAV limit".to_string())?;

    w.write_all(b"RIFF").map_err(|e| e.to_string())?;
    w.write_all(&riff_size.to_le_bytes())
        .map_err(|e| e.to_string())?;
    w.write_all(b"WAVE").map_err(|e| e.to_string())?;
    w.write_all(b"fmt ").map_err(|e| e.to_string())?;
    w.write_all(&16u32.to_le_bytes())
        .map_err(|e| e.to_string())?;
    w.write_all(&1u16.to_le_bytes())
        .map_err(|e| e.to_string())?; // PCM
    w.write_all(&num_channels.to_le_bytes())
        .map_err(|e| e.to_string())?;
    w.write_all(&sr.to_le_bytes()).map_err(|e| e.to_string())?;
    w.write_all(&byte_rate.to_le_bytes())
        .map_err(|e| e.to_string())?;
    w.write_all(&block_align.to_le_bytes())
        .map_err(|e| e.to_string())?;
    w.write_all(&bits_per_sample.to_le_bytes())
        .map_err(|e| e.to_string())?;
    w.write_all(b"data").map_err(|e| e.to_string())?;
    w.write_all(&data_size_u32.to_le_bytes())
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn encode_pcm16_chunk(left: &[f32], right: &[f32], pcm_bytes: &mut Vec<u8>) {
    let n = left.len().min(right.len());
    pcm_bytes.clear();
    pcm_bytes.reserve(n * 4);
    for i in 0..n {
        let l = (left[i].clamp(-1.0, 1.0) * 32767.0).round() as i16;
        let r = (right[i].clamp(-1.0, 1.0) * 32767.0).round() as i16;
        pcm_bytes.extend_from_slice(&l.to_le_bytes());
        pcm_bytes.extend_from_slice(&r.to_le_bytes());
    }
}

const STREAM_CHUNK_SAMPLES: usize = 65_536;

pub fn stream_render_to_wav_pcm16(
    clips: &[AudioClip],
    target_sample_rate: Option<u32>,
    path: &Path,
) -> Result<f64, String> {
    if clips.is_empty() {
        return Err("Add at least one audio track before exporting".to_string());
    }

    let sr = target_sample_rate
        .filter(|&r| r > 0)
        .unwrap_or_else(|| clips[0].source.sample_rate.max(8_000));
    let layout = compute_timeline_layout(clips);
    let total_samples = ((layout.total_duration * (sr as f64)).ceil() as usize).max(1);
    let plans = build_mix_plans(clips, &layout, sr, total_samples);

    let file = File::create(path).map_err(|e| format!("Failed to create WAV file: {e}"))?;
    let mut w = BufWriter::new(file);
    write_wav_pcm16_header(&mut w, sr, total_samples)?;

    let mut chunk_l = vec![0.0_f32; STREAM_CHUNK_SAMPLES];
    let mut chunk_r = vec![0.0_f32; STREAM_CHUNK_SAMPLES];
    let mut pcm_bytes = Vec::with_capacity(STREAM_CHUNK_SAMPLES * 4);

    let mut offset = 0usize;
    while offset < total_samples {
        let end = (offset + STREAM_CHUNK_SAMPLES).min(total_samples);
        let len = end - offset;
        mix_range_into(
            clips,
            &plans,
            offset,
            end,
            sr,
            &mut chunk_l[..len],
            &mut chunk_r[..len],
        );
        encode_pcm16_chunk(&chunk_l[..len], &chunk_r[..len], &mut pcm_bytes);
        w.write_all(&pcm_bytes).map_err(|e| format!("WAV write failed: {e}"))?;
        offset = end;
    }

    w.flush().map_err(|e| format!("WAV flush failed: {e}"))?;
    Ok((total_samples as f64) / (sr as f64))
}

pub fn stream_render_via_ffmpeg(
    clips: &[AudioClip],
    target_sample_rate: Option<u32>,
    path: &Path,
) -> Result<f64, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "wav" {
        return stream_render_to_wav_pcm16(clips, target_sample_rate, path);
    }
    if clips.is_empty() {
        return Err("Add at least one audio track before exporting".to_string());
    }

    let sr = target_sample_rate
        .filter(|&r| r > 0)
        .unwrap_or_else(|| clips[0].source.sample_rate.max(8_000));
    let layout = compute_timeline_layout(clips);
    let total_samples = ((layout.total_duration * (sr as f64)).ceil() as usize).max(1);
    let plans = build_mix_plans(clips, &layout, sr, total_samples);

    let mut child = Command::new("ffmpeg")
        .args([
            "-y",
            "-nostats",
            "-loglevel",
            "error",
            "-f",
            "s16le",
            "-ar",
            &sr.to_string(),
            "-ac",
            "2",
            "-i",
            "pipe:0",
        ])
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            format!(
                "Failed to invoke ffmpeg ({e}). Install ffmpeg or export as .wav using pure Rust."
            )
        })?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "Failed to open ffmpeg stdin pipe".to_string())?;
    let stderr = child.stderr.take();
    let stderr_handle = thread::spawn(move || {
        let mut msg = String::new();
        if let Some(mut err_pipe) = stderr {
            let _ = err_pipe.read_to_string(&mut msg);
        }
        msg
    });

    let mut chunk_l = vec![0.0_f32; STREAM_CHUNK_SAMPLES];
    let mut chunk_r = vec![0.0_f32; STREAM_CHUNK_SAMPLES];
    let mut pcm_bytes = Vec::with_capacity(STREAM_CHUNK_SAMPLES * 4);

    let mut write_err: Option<String> = None;
    let mut offset = 0usize;
    while offset < total_samples {
        let end = (offset + STREAM_CHUNK_SAMPLES).min(total_samples);
        let len = end - offset;
        mix_range_into(
            clips,
            &plans,
            offset,
            end,
            sr,
            &mut chunk_l[..len],
            &mut chunk_r[..len],
        );
        encode_pcm16_chunk(&chunk_l[..len], &chunk_r[..len], &mut pcm_bytes);
        if let Err(err) = stdin.write_all(&pcm_bytes) {
            write_err = Some(format!("ffmpeg pipe write failed: {err}"));
            break;
        }
        offset = end;
    }

    drop(stdin);
    let status = child
        .wait()
        .map_err(|e| format!("Failed waiting for ffmpeg: {e}"))?;
    let err_output = stderr_handle.join().unwrap_or_default();

    if !status.success() {
        let tail = err_output
            .lines()
            .last()
            .or(write_err.as_deref())
            .unwrap_or("ffmpeg error");
        return Err(format!("ffmpeg export failed: {tail}"));
    }
    if let Some(err) = write_err {
        return Err(err);
    }

    Ok((total_samples as f64) / (sr as f64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::buffer::decode_audio_file;
    use std::f32::consts::PI;

    fn sine_buffer(name: &str, sample_rate: u32, secs: f64, freq_hz: f32) -> Arc<AudioBuffer> {
        let n = (secs * (sample_rate as f64)).round() as usize;
        let mut left = Vec::with_capacity(n);
        let mut right = Vec::with_capacity(n);
        for i in 0..n {
            let v = (2.0 * PI * freq_hz * (i as f32) / (sample_rate as f32)).sin() * 0.5;
            left.push(v);
            right.push(v);
        }
        let peaks = build_peaks_cache(&left, &right, 256);
        Arc::new(AudioBuffer {
            file_name: name.to_string(),
            file_size: (n as u64) * 4,
            sample_rate,
            channels: 2,
            left,
            right,
            peaks,
        })
    }

    fn approx(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "expected {b}, got {a}");
    }

    #[test]
    fn insert_before_and_after_shifts_attached_markers_correctly() {
        let mut tl = ConcatTimeline::default();
        let b_id = tl.insert_clip_at(0, "Track B".into(), sine_buffer("b.wav", 48_000, 10.0, 440.0));
        let m_id = tl
            .add_attached_marker(b_id, 3.5, "Chorus".into(), "#38bdf8".into())
            .unwrap();

        // Insert Track A (6s) before Track B
        let a_id = tl.insert_clip_at(0, "Track A".into(), sine_buffer("a.wav", 48_000, 6.0, 220.0));
        let resolved = tl.resolve_markers();
        assert_eq!(resolved.len(), 1);
        approx(resolved[0].timeline_time.unwrap(), 9.5);
        assert_eq!(resolved[0].clip_index, Some(1));
        assert_eq!(resolved[0].status, ResolvedMarkerStatus::Active);

        // Insert Track C (4s) AFTER Track B without overlap -> B's marker stays at 9.5
        tl.insert_clip_at(2, "Track C".into(), sine_buffer("c.wav", 48_000, 4.0, 880.0));
        let resolved2 = tl.resolve_markers();
        approx(resolved2[0].timeline_time.unwrap(), 9.5);
        approx(tl.compute_layout().total_duration, 20.0);

        // Adjust blend on B (with A) to 2.0s -> B starts at 4.0s, marker shifts to 7.5s
        tl.update_clip_params(b_id, 0.0, 10.0, 0.0, 0.0, FadeCurve::EqualPower, 2.0, 0.0, 0.0)
            .unwrap();
        let resolved3 = tl.resolve_markers();
        approx(resolved3[0].timeline_time.unwrap(), 7.5);
        assert_eq!(resolved3[0].id, m_id);
        assert_ne!(a_id, b_id);
    }

    #[test]
    fn crossfade_zone_flags_marker_and_reordering_follows_clip_id() {
        let mut tl = ConcatTimeline::default();
        let id1 = tl.insert_clip_at(0, "One".into(), sine_buffer("1.wav", 48_000, 5.0, 200.0));
        let id2 = tl.insert_clip_at(1, "Two".into(), sine_buffer("2.wav", 48_000, 5.0, 400.0));
        tl.update_clip_params(id2, 0.0, 5.0, 0.0, 0.0, FadeCurve::EqualPower, 2.0, 0.0, 0.0)
            .unwrap();

        let m_tail_1 = tl
            .add_attached_marker(id1, 4.0, "Tail Blend".into(), "#f59e0b".into())
            .unwrap();
        let m_head_2 = tl
            .add_attached_marker(id2, 0.5, "Head Blend".into(), "#3fb950".into())
            .unwrap();

        let r1 = tl.resolve_markers();
        assert_eq!(
            r1.iter().find(|r| r.id == m_tail_1).unwrap().status,
            ResolvedMarkerStatus::InCrossfade
        );
        assert_eq!(
            r1.iter().find(|r| r.id == m_head_2).unwrap().status,
            ResolvedMarkerStatus::InCrossfade
        );

        // Move clip 2 to index 0 -> clip 2 has blend reset to 0.0, m_head_2 is at 0.5 (Active), m_tail_1 moves to 5.0 + 4.0 = 9.0
        assert!(tl.move_clip_up(id2));
        let r2 = tl.resolve_markers();
        approx(r2.iter().find(|r| r.id == m_head_2).unwrap().timeline_time.unwrap(), 0.5);
        assert_eq!(
            r2.iter().find(|r| r.id == m_head_2).unwrap().status,
            ResolvedMarkerStatus::Active
        );
        approx(r2.iter().find(|r| r.id == m_tail_1).unwrap().timeline_time.unwrap(), 9.0);
    }

    #[test]
    fn trim_policies_hide_clamp_and_delete_markers() {
        let mut tl = ConcatTimeline::default();
        let cid = tl.insert_clip_at(0, "Clip".into(), sine_buffer("c.wav", 48_000, 10.0, 300.0));
        let m_early = tl
            .add_attached_marker(cid, 1.0, "Intro".into(), "#fff".into())
            .unwrap();
        let m_mid = tl
            .add_attached_marker(cid, 5.0, "Mid".into(), "#fff".into())
            .unwrap();
        let m_late = tl
            .add_attached_marker(cid, 9.0, "Outro".into(), "#fff".into())
            .unwrap();

        // Trim to [2.0, 8.0] with HideClipped (non-destructive)
        tl.update_clip_params(cid, 2.0, 8.0, 0.0, 0.0, FadeCurve::EqualPower, 0.0, 0.0, 0.0)
            .unwrap();
        let res = tl.resolve_markers();
        assert_eq!(
            res.iter().find(|r| r.id == m_early).unwrap().status,
            ResolvedMarkerStatus::TrimmedOut
        );
        assert_eq!(
            res.iter().find(|r| r.id == m_mid).unwrap().timeline_time,
            Some(3.0)
        );
        assert_eq!(
            res.iter().find(|r| r.id == m_late).unwrap().status,
            ResolvedMarkerStatus::TrimmedOut
        );

        // ClampToEdge shows m_early at 0.0 and m_late at 6.0
        tl.trimmed_policy = TrimmedMarkerPolicy::ClampToEdge;
        let res_clamped = tl.resolve_markers();
        approx(
            res_clamped
                .iter()
                .find(|r| r.id == m_early)
                .unwrap()
                .timeline_time
                .unwrap(),
            0.0,
        );
        approx(
            res_clamped
                .iter()
                .find(|r| r.id == m_late)
                .unwrap()
                .timeline_time
                .unwrap(),
            6.0,
        );

        // Untrim back to [0.0, 10.0] -> hidden markers automatically return!
        tl.trimmed_policy = TrimmedMarkerPolicy::HideClipped;
        tl.update_clip_params(cid, 0.0, 10.0, 0.0, 0.0, FadeCurve::EqualPower, 0.0, 0.0, 0.0)
            .unwrap();
        let res_untrimmed = tl.resolve_markers();
        assert_eq!(res_untrimmed.len(), 3);
        approx(
            res_untrimmed
                .iter()
                .find(|r| r.id == m_early)
                .unwrap()
                .timeline_time
                .unwrap(),
            1.0,
        );

        // DeleteClipped permanently removes trimmed-away markers
        tl.trimmed_policy = TrimmedMarkerPolicy::DeleteClipped;
        tl.update_clip_params(cid, 2.0, 8.0, 0.0, 0.0, FadeCurve::EqualPower, 0.0, 0.0, 0.0)
            .unwrap();
        assert_eq!(tl.markers.len(), 1);
        assert_eq!(tl.markers[0].id, m_mid);
    }

    #[test]
    fn split_and_cut_middle_and_delete_policies_work() {
        let mut tl = ConcatTimeline::default();
        let cid = tl.insert_clip_at(0, "Song".into(), sine_buffer("song.wav", 48_000, 12.0, 440.0));
        let m1 = tl
            .add_attached_marker(cid, 2.0, "Verse".into(), "#fff".into())
            .unwrap();
        let m_in = tl
            .add_attached_marker(cid, 5.0, "Removed?".into(), "#fff".into())
            .unwrap();
        let m2 = tl
            .add_attached_marker(cid, 9.0, "Bridge".into(), "#fff".into())
            .unwrap();

        // Cut middle [4.0, 8.0] with 1.0s splice blend, keeping interior marker snapped to cut point
        let (left_id, right_id) = tl
            .cut_middle_range(cid, 4.0, 8.0, 1.0, InteriorCutPolicy::SnapToCutPoint)
            .unwrap();
        assert_eq!(tl.clips.len(), 2);
        // Left: [0..4], Right: [8..12] overlapping by 1.0s => Right starts at 3.0s, total = 7.0s
        let layout = tl.compute_layout();
        approx(layout.total_duration, 7.0);

        let res = tl.resolve_markers();
        approx(res.iter().find(|r| r.id == m1).unwrap().timeline_time.unwrap(), 2.0);
        // Snapped to cut point 4.0 -> inside crossfade zone [3.0..4.0]
        approx(res.iter().find(|r| r.id == m_in).unwrap().timeline_time.unwrap(), 4.0);
        assert_eq!(
            res.iter().find(|r| r.id == m_in).unwrap().status,
            ResolvedMarkerStatus::InCrossfade
        );
        // m2 was at src 9.0 (1.0s into right clip starting at src 8.0) -> 3.0 + 1.0 = 4.0s
        approx(res.iter().find(|r| r.id == m2).unwrap().timeline_time.unwrap(), 4.0);

        // Delete left clip with DetachToGlobal -> m1 and m_in become Global markers; right clip moves to 0.0
        tl.delete_policy = DeleteClipMarkerPolicy::DetachToGlobal;
        assert!(tl.delete_clip(left_id));
        let res_after_del = tl.resolve_markers();
        assert!(matches!(
            res_after_del.iter().find(|r| r.id == m1).unwrap().anchor,
            MarkerAnchor::Global { .. }
        ));
        // m2 attached to right_id now starts at 0.0 + (9.0 - 8.0) = 1.0s
        approx(
            res_after_del
                .iter()
                .find(|r| r.id == m2)
                .unwrap()
                .timeline_time
                .unwrap(),
            1.0,
        );
        assert_ne!(left_id, right_id);
    }

    #[test]
    fn duplicate_and_toggle_attachment_preserve_timestamps() {
        let mut tl = ConcatTimeline::default();
        let cid = tl.insert_clip_at(0, "Beat".into(), sine_buffer("beat.wav", 44_100, 4.0, 220.0));
        let m1 = tl
            .add_attached_marker(cid, 1.5, "Drop".into(), "#fff".into())
            .unwrap();
        let copy_id = tl.duplicate_clip(cid, true).unwrap();
        assert_ne!(cid, copy_id);
        let res = tl.resolve_markers();
        assert_eq!(res.len(), 2);
        approx(res[0].timeline_time.unwrap(), 1.5);
        approx(res[1].timeline_time.unwrap(), 5.5);

        // Detach m1 -> Global, insert new clip before index 0 -> m1 stays at 1.5 while copy shifts
        tl.toggle_marker_attachment(m1).unwrap();
        tl.insert_clip_at(0, "Intro".into(), sine_buffer("intro.wav", 44_100, 2.0, 110.0));
        let res2 = tl.resolve_markers();
        approx(res2.iter().find(|r| r.id == m1).unwrap().timeline_time.unwrap(), 1.5);
        // Copy is now clip index 2 -> starts at 2.0 + 4.0 = 6.0 -> marker at 7.5
        approx(res2[1].timeline_time.unwrap(), 7.5);
    }

    #[test]
    fn renders_mixed_sample_rates_fades_crossfades_and_wav_roundtrip() {
        let mut tl = ConcatTimeline::default();
        let c1 = tl.insert_clip_at(0, "A".into(), sine_buffer("a.wav", 44_100, 2.0, 440.0));
        let c2 = tl.insert_clip_at(1, "B".into(), sine_buffer("b.wav", 48_000, 2.0, 880.0));
        tl.update_clip_params(c1, 0.0, 2.0, 0.25, 0.0, FadeCurve::EqualPower, 0.0, 0.0, 0.0)
            .unwrap();
        tl.update_clip_params(c2, 0.0, 2.0, 0.0, 0.25, FadeCurve::EqualPower, 0.5, 0.0, 0.0)
            .unwrap();

        let rendered = render_timeline(&tl.clips, Some(48_000), "mix.wav").unwrap();
        assert_eq!(rendered.sample_rate, 48_000);
        // Total duration = 2.0 + 2.0 - 0.5 = 3.5s
        assert!((rendered.duration_secs() - 3.5).abs() < 0.01);
        assert!(rendered.left[0].abs() < 1e-4, "fade-in should start near 0");
        assert!(
            rendered.left[rendered.left.len() - 1].abs() < 0.02,
            "fade-out should end near 0"
        );

        let tmp_wav = std::env::temp_dir().join(format!("aurora_concat_test_{}.wav", std::process::id()));
        stream_render_to_wav_pcm16(&tl.clips, Some(48_000), &tmp_wav).unwrap();
        let (decoded, _meta) = decode_audio_file(&tmp_wav).unwrap();
        let _ = std::fs::remove_file(&tmp_wav);

        assert_eq!(decoded.sample_rate, 48_000);
        assert!((decoded.duration_secs() - 3.5).abs() < 0.02);
    }

    #[test]
    fn streaming_wav_matches_in_memory_render_bit_for_bit() {
        let mut tl = ConcatTimeline::default();
        let c1 = tl.insert_clip_at(0, "A".into(), sine_buffer("a.wav", 44_100, 2.5, 330.0));
        let c2 = tl.insert_clip_at(1, "B".into(), sine_buffer("b.wav", 48_000, 2.0, 660.0));
        tl.update_clip_params(c1, 0.2, 2.4, 0.3, 0.2, FadeCurve::EqualPower, 0.0, 0.0, -1.5)
            .unwrap();
        tl.update_clip_params(c2, 0.0, 1.8, 0.1, 0.3, FadeCurve::SmoothStep, 0.6, 0.0, 0.0)
            .unwrap();

        let rendered = render_timeline(&tl.clips, Some(48_000), "mem.wav").unwrap();
        let mut expected_wav = Vec::new();
        write_wav_pcm16_header(&mut expected_wav, rendered.sample_rate, rendered.left.len()).unwrap();
        let mut pcm = Vec::new();
        encode_pcm16_chunk(&rendered.left, &rendered.right, &mut pcm);
        expected_wav.extend_from_slice(&pcm);

        let tmp_wav = std::env::temp_dir().join(format!("aurora_stream_cmp_{}.wav", std::process::id()));
        stream_render_to_wav_pcm16(&tl.clips, Some(48_000), &tmp_wav).unwrap();
        let actual_wav = std::fs::read(&tmp_wav).unwrap();
        let _ = std::fs::remove_file(&tmp_wav);

        assert_eq!(actual_wav, expected_wav);
    }
}
