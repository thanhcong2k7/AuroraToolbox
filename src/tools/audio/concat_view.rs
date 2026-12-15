use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gtk4::cairo;
use gtk4::gio;
use gtk4::prelude::*;
use gtk4::{
    Align, ApplicationWindow, Box as GtkBox, Button, CheckButton, ColorButton, DrawingArea,
    DropDown, Entry, FileFilter, GestureClick, Grid, Label, ListBox, ListBoxRow, Orientation,
    Paned, ResponseType, ScrolledWindow, SelectionMode, SpinButton, pango,
};
#[allow(deprecated)]
use gtk4::{FileChooserAction, FileChooserNative};

use crate::audio::buffer::decode_audio_file;
use crate::audio::concat::{
    AudioClip, ConcatTimeline, DeleteClipMarkerPolicy, FadeCurve, InteriorCutPolicy, MarkerAnchor,
    ResolvedMarkerStatus, TrimmedMarkerPolicy, export_audio_via_ffmpeg, render_timeline,
    write_wav_pcm16,
};
use crate::audio::markers::{
    export_csv, export_json, export_lrc, export_srt, format_short_time, format_time,
};
use crate::audio::metadata::AudioMetadata;
use crate::audio::session::AudioSession;
use crate::bg;
use crate::tools::audio::{hex_from_rgba, rgba_from_hex, save_file_dialog};

struct ConcatUi {
    window: ApplicationWindow,
    session: AudioSession,
    timeline: Rc<RefCell<ConcatTimeline>>,
    selected_clip_id: Rc<Cell<Option<u64>>>,
    suppress_sync: Rc<Cell<bool>>,
    timeline_area: DrawingArea,
    summary_lbl: Label,
    tracks_list: ListBox,
    markers_list: ListBox,
    sel_clip_lbl: Label,
    trim_start_spin: SpinButton,
    trim_end_spin: SpinButton,
    fade_in_spin: SpinButton,
    fade_out_spin: SpinButton,
    blend_spin: SpinButton,
    gap_spin: SpinButton,
    gain_spin: SpinButton,
    curve_dd: DropDown,
    apply_clip_btn: Button,
    split_spin: SpinButton,
    split_btn: Button,
    cut_from_spin: SpinButton,
    cut_to_spin: SpinButton,
    cut_blend_spin: SpinButton,
    interior_policy_dd: DropDown,
    cut_btn: Button,
    trimmed_policy_dd: DropDown,
    delete_policy_dd: DropDown,
    marker_title_entry: Entry,
    marker_time_spin: SpinButton,
    marker_attached_chk: CheckButton,
    marker_color_btn: ColorButton,
    status_lbl: Label,
}

fn clear_list_box(list: &ListBox) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
}

fn format_src_offset(sec: f64) -> String {
    format!("{:.2}s", sec.max(0.0))
}

fn make_spin(min: f64, max: f64, step: f64, digits: u32) -> SpinButton {
    let s = SpinButton::with_range(min, max, step);
    s.set_digits(digits);
    s.set_numeric(true);
    s.set_width_chars(7);
    s
}

fn ensure_valid_selection(ui: &ConcatUi) {
    let tl = ui.timeline.borrow();
    if let Some(sel) = ui.selected_clip_id.get()
        && tl.clips.iter().any(|c| c.id == sel)
    {
        return;
    }
    ui.selected_clip_id.set(tl.clips.first().map(|c| c.id));
}

fn sync_editor_from_selection(ui: &ConcatUi) {
    ui.suppress_sync.set(true);
    let tl = ui.timeline.borrow();
    let sel_clip = ui
        .selected_clip_id
        .get()
        .and_then(|id| tl.clips.iter().enumerate().find(|(_, c)| c.id == id));

    if let Some((idx, clip)) = sel_clip {
        let max_dur = clip.source.duration_secs().max(0.05);
        let eff = clip.effective_duration().max(0.05);

        ui.sel_clip_lbl.set_label(&format!(
            "Track #{}: {} (src {})",
            idx + 1,
            clip.name,
            format_time(max_dur)
        ));
        ui.trim_start_spin.set_range(0.0, max_dur);
        ui.trim_end_spin.set_range(0.01, max_dur);
        ui.fade_in_spin.set_range(0.0, eff);
        ui.fade_out_spin.set_range(0.0, eff);
        ui.blend_spin.set_range(0.0, eff);
        ui.gap_spin.set_range(0.0, 120.0);
        ui.split_spin.set_range(0.01, eff);
        ui.cut_from_spin.set_range(0.01, eff);
        ui.cut_to_spin.set_range(0.02, eff);
        ui.cut_blend_spin.set_range(0.0, eff * 0.5);

        ui.trim_start_spin.set_value(clip.trim_start);
        ui.trim_end_spin.set_value(clip.trim_end);
        ui.fade_in_spin.set_value(clip.fade_in);
        ui.fade_out_spin.set_value(clip.fade_out);
        ui.blend_spin.set_value(clip.blend_with_prev);
        ui.blend_spin.set_sensitive(idx > 0);
        ui.gap_spin.set_value(clip.gap_before);
        ui.gain_spin.set_value(clip.gain_db);
        ui.curve_dd.set_selected(clip.fade_curve.index());

        let mid = eff * 0.5;
        ui.split_spin.set_value(mid);
        ui.cut_from_spin.set_value((eff * 0.3).min(eff - 0.05).max(0.05));
        ui.cut_to_spin.set_value((eff * 0.7).max(0.1).min(eff - 0.02));
        ui.cut_blend_spin.set_value((eff * 0.05).min(0.5));

        ui.apply_clip_btn.set_sensitive(true);
        ui.split_btn.set_sensitive(eff > 0.06);
        ui.cut_btn.set_sensitive(eff > 0.12);
    } else {
        ui.sel_clip_lbl.set_label("No track selected");
        ui.apply_clip_btn.set_sensitive(false);
        ui.split_btn.set_sensitive(false);
        ui.cut_btn.set_sensitive(false);
        ui.blend_spin.set_sensitive(false);
    }
    ui.suppress_sync.set(false);
}

fn refresh_summary(ui: &ConcatUi) {
    let tl = ui.timeline.borrow();
    let layout = tl.compute_layout();
    let resolved = tl.resolve_markers();
    let active_cnt = resolved
        .iter()
        .filter(|r| matches!(r.status, ResolvedMarkerStatus::Active | ResolvedMarkerStatus::ClampedToEdge))
        .count();
    let xfade_cnt = resolved
        .iter()
        .filter(|r| r.status == ResolvedMarkerStatus::InCrossfade)
        .count();
    let trimmed_cnt = resolved
        .iter()
        .filter(|r| r.status == ResolvedMarkerStatus::TrimmedOut)
        .count();

    ui.summary_lbl.set_label(&format!(
        "{} track(s) · Total: {} · Markers: {} active, {} in blend, {} trimmed",
        tl.clips.len(),
        format_time(layout.total_duration),
        active_cnt,
        xfade_cnt,
        trimmed_cnt
    ));
}

fn refresh_tracks_list(ui: &Rc<ConcatUi>) {
    clear_list_box(&ui.tracks_list);

    let (clips_snapshot, layout, marker_counts): (Vec<AudioClip>, _, Vec<usize>) = {
        let tl = ui.timeline.borrow();
        let layout = tl.compute_layout();
        let counts = tl
            .clips
            .iter()
            .map(|c| {
                tl.markers
                    .iter()
                    .filter(|m| matches!(m.anchor, MarkerAnchor::Attached { clip_id, .. } if clip_id == c.id))
                    .count()
            })
            .collect();
        (tl.clips.clone(), layout, counts)
    };

    if clips_snapshot.is_empty() {
        let empty = Label::builder()
            .label("No tracks in queue. Click Add Track… or Import Studio Track.")
            .css_classes(["dim-label"])
            .margin_top(20)
            .margin_bottom(20)
            .build();
        let row = ListBoxRow::builder()
            .child(&empty)
            .selectable(false)
            .activatable(false)
            .build();
        ui.tracks_list.append(&row);
        return;
    }

    let sel_id = ui.selected_clip_id.get();

    for (idx, clip) in clips_snapshot.iter().enumerate() {
        let clip_id = clip.id;
        let placement = &layout.placements[idx];
        let m_count = marker_counts.get(idx).copied().unwrap_or(0);

        let row_box = GtkBox::builder()
            .orientation(Orientation::Horizontal)
            .spacing(8)
            .margin_top(4)
            .margin_bottom(4)
            .margin_start(8)
            .margin_end(8)
            .css_classes(["panel-card"])
            .build();
        if Some(clip_id) == sel_id {
            row_box.add_css_class("marker-row-active");
        }

        let idx_lbl = Label::builder()
            .label(format!("#{}", idx + 1))
            .width_chars(3)
            .valign(Align::Center)
            .css_classes(["mono-value", "badge-pill"])
            .build();
        row_box.append(&idx_lbl);

        let info_box = GtkBox::builder()
            .orientation(Orientation::Vertical)
            .spacing(2)
            .hexpand(true)
            .valign(Align::Center)
            .build();

        let top_line = GtkBox::builder()
            .orientation(Orientation::Horizontal)
            .spacing(6)
            .build();
        let name_lbl = Label::builder()
            .label(&clip.name)
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .build();
        top_line.append(&name_lbl);

        if m_count > 0 {
            let m_badge = Label::builder()
                .label(format!("{m_count} marker(s)"))
                .css_classes(["badge-pill"])
                .build();
            top_line.append(&m_badge);
        }
        if placement.effective_blend > 0.01 {
            let b_badge = Label::builder()
                .label(format!("Blend {:.2}s", placement.effective_blend))
                .css_classes(["badge-pill", "marker-blend-badge"])
                .build();
            top_line.append(&b_badge);
        } else if clip.gap_before > 0.01 {
            let g_badge = Label::builder()
                .label(format!("+{:.2}s gap", clip.gap_before))
                .css_classes(["badge-pill"])
                .build();
            top_line.append(&g_badge);
        }

        let sub_lbl = Label::builder()
            .label(format!(
                "Mix {} → {} (len {:.2}s) · Trim [{:.2}s..{:.2}s] · Fade {:.2}s/{:.2}s",
                format_short_time(placement.timeline_start),
                format_short_time(placement.timeline_end),
                placement.effective_duration,
                clip.trim_start,
                clip.trim_end,
                clip.fade_in,
                clip.fade_out,
            ))
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .css_classes(["dim-label", "mono-value"])
            .build();

        info_box.append(&top_line);
        info_box.append(&sub_lbl);

        // Clicking row text selects this track
        let click = GestureClick::new();
        {
            let ui_weak = Rc::downgrade(ui);
            click.connect_released(move |_, _, _, _| {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.selected_clip_id.set(Some(clip_id));
                    refresh_all(&ui);
                }
            });
        }
        info_box.add_controller(click);
        row_box.append(&info_box);

        let up_btn = Button::builder()
            .icon_name("go-up-symbolic")
            .tooltip_text("Move track earlier")
            .valign(Align::Center)
            .sensitive(idx > 0)
            .build();
        {
            let ui_weak = Rc::downgrade(ui);
            up_btn.connect_clicked(move |_| {
                if let Some(ui) = ui_weak.upgrade()
                    && ui.timeline.borrow_mut().move_clip_up(clip_id)
                {
                    refresh_all(&ui);
                    ui.status_lbl.set_label("Moved track earlier & recalculated markers");
                }
            });
        }

        let down_btn = Button::builder()
            .icon_name("go-down-symbolic")
            .tooltip_text("Move track later")
            .valign(Align::Center)
            .sensitive(idx + 1 < clips_snapshot.len())
            .build();
        {
            let ui_weak = Rc::downgrade(ui);
            down_btn.connect_clicked(move |_| {
                if let Some(ui) = ui_weak.upgrade()
                    && ui.timeline.borrow_mut().move_clip_down(clip_id)
                {
                    refresh_all(&ui);
                    ui.status_lbl.set_label("Moved track later & recalculated markers");
                }
            });
        }

        let dup_btn = Button::builder()
            .icon_name("edit-copy-symbolic")
            .tooltip_text("Duplicate track (with attached markers)")
            .valign(Align::Center)
            .build();
        {
            let ui_weak = Rc::downgrade(ui);
            dup_btn.connect_clicked(move |_| {
                if let Some(ui) = ui_weak.upgrade()
                    && let Some(new_id) = ui.timeline.borrow_mut().duplicate_clip(clip_id, true)
                {
                    ui.selected_clip_id.set(Some(new_id));
                    refresh_all(&ui);
                    ui.status_lbl
                        .set_label("Duplicated track & cloned attached markers");
                }
            });
        }

        let del_btn = Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Remove track")
            .css_classes(["destructive-action"])
            .valign(Align::Center)
            .build();
        {
            let ui_weak = Rc::downgrade(ui);
            del_btn.connect_clicked(move |_| {
                if let Some(ui) = ui_weak.upgrade()
                    && ui.timeline.borrow_mut().delete_clip(clip_id)
                {
                    refresh_all(&ui);
                    ui.status_lbl.set_label("Removed track & updated timeline markers");
                }
            });
        }

        row_box.append(&up_btn);
        row_box.append(&down_btn);
        row_box.append(&dup_btn);
        row_box.append(&del_btn);

        let row = ListBoxRow::builder()
            .child(&row_box)
            .selectable(false)
            .activatable(false)
            .build();
        ui.tracks_list.append(&row);
    }
}

fn refresh_markers_list(ui: &Rc<ConcatUi>) {
    clear_list_box(&ui.markers_list);
    let resolved = ui.timeline.borrow().resolve_markers();

    if resolved.is_empty() {
        let empty = Label::builder()
            .label("No markers yet. Add an attached track marker or global timeline marker above.")
            .css_classes(["dim-label"])
            .wrap(true)
            .margin_top(20)
            .margin_bottom(20)
            .build();
        let row = ListBoxRow::builder()
            .child(&empty)
            .selectable(false)
            .activatable(false)
            .build();
        ui.markers_list.append(&row);
        return;
    }

    for rm in resolved {
        let marker_id = rm.id;
        let row_box = GtkBox::builder()
            .orientation(Orientation::Horizontal)
            .spacing(8)
            .margin_top(4)
            .margin_bottom(4)
            .margin_start(8)
            .margin_end(8)
            .css_classes(["panel-card"])
            .build();

        let swatch = DrawingArea::builder()
            .width_request(10)
            .height_request(26)
            .valign(Align::Center)
            .build();
        let col_str = rm.color.clone();
        swatch.set_draw_func(move |_, cr, w, h| {
            let rgba = rgba_from_hex(&col_str);
            cr.set_source_rgba(
                f64::from(rgba.red()),
                f64::from(rgba.green()),
                f64::from(rgba.blue()),
                1.0,
            );
            cr.rectangle(0.0, 0.0, f64::from(w), f64::from(h));
            let _ = cr.fill();
        });
        row_box.append(&swatch);

        let time_str = match rm.timeline_time {
            Some(t) => format_time(t),
            None => "--:--.---".to_string(),
        };
        let time_lbl = Label::builder()
            .label(time_str)
            .valign(Align::Center)
            .css_classes(["mono-value", "time-readout"])
            .build();
        row_box.append(&time_lbl);

        let mid_box = GtkBox::builder()
            .orientation(Orientation::Vertical)
            .spacing(2)
            .hexpand(true)
            .valign(Align::Center)
            .build();

        let top_line = GtkBox::builder()
            .orientation(Orientation::Horizontal)
            .spacing(6)
            .build();
        let title_lbl = Label::builder()
            .label(&rm.text)
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .build();
        if rm.status == ResolvedMarkerStatus::TrimmedOut {
            title_lbl.add_css_class("task-done-title");
        }
        top_line.append(&title_lbl);

        match rm.status {
            ResolvedMarkerStatus::InCrossfade => {
                top_line.append(
                    &Label::builder()
                        .label("In Crossfade")
                        .css_classes(["badge-pill", "marker-blend-badge"])
                        .build(),
                );
            }
            ResolvedMarkerStatus::TrimmedOut => {
                top_line.append(
                    &Label::builder()
                        .label("Trimmed Out")
                        .css_classes(["badge-pill", "marker-trimmed-badge"])
                        .build(),
                );
            }
            ResolvedMarkerStatus::ClampedToEdge => {
                top_line.append(
                    &Label::builder()
                        .label("Clamped")
                        .css_classes(["badge-pill", "marker-trimmed-badge"])
                        .build(),
                );
            }
            ResolvedMarkerStatus::Active => {}
        }

        let attach_text = match rm.anchor {
            MarkerAnchor::Attached {
                offset_in_source, ..
            } => {
                let cname = rm.clip_name.as_deref().unwrap_or("Track");
                let idx_s = rm
                    .clip_index
                    .map(|i| format!("#{} ", i + 1))
                    .unwrap_or_default();
                format!("Attached: {idx_s}{cname} @ src {}", format_src_offset(offset_in_source))
            }
            MarkerAnchor::Global { .. } => "Global timeline position (fixed)".to_string(),
        };
        let attach_lbl = Label::builder()
            .label(attach_text)
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .css_classes(["dim-label"])
            .build();

        mid_box.append(&top_line);
        mid_box.append(&attach_lbl);
        row_box.append(&mid_box);

        let is_attached = matches!(rm.anchor, MarkerAnchor::Attached { .. });
        let toggle_btn = Button::builder()
            .label(if is_attached { "Detach" } else { "Attach" })
            .tooltip_text(if is_attached {
                "Pin marker to fixed timeline position"
            } else {
                "Attach marker to track under this timestamp"
            })
            .valign(Align::Center)
            .build();
        {
            let ui_weak = Rc::downgrade(ui);
            toggle_btn.connect_clicked(move |_| {
                if let Some(ui) = ui_weak.upgrade() {
                    let res = ui.timeline.borrow_mut().toggle_marker_attachment(marker_id);
                    match res {
                        Ok(()) => {
                            refresh_all(&ui);
                            ui.status_lbl.set_label(if is_attached {
                                "Detached marker to global timeline"
                            } else {
                                "Attached marker to track"
                            });
                        }
                        Err(e) => ui.status_lbl.set_label(&e),
                    }
                }
            });
        }

        let del_btn = Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Delete marker")
            .css_classes(["destructive-action"])
            .valign(Align::Center)
            .build();
        {
            let ui_weak = Rc::downgrade(ui);
            del_btn.connect_clicked(move |_| {
                if let Some(ui) = ui_weak.upgrade()
                    && ui.timeline.borrow_mut().delete_marker(marker_id)
                {
                    refresh_all(&ui);
                    ui.status_lbl.set_label("Deleted marker");
                }
            });
        }

        row_box.append(&toggle_btn);
        row_box.append(&del_btn);

        let row = ListBoxRow::builder()
            .child(&row_box)
            .selectable(false)
            .activatable(false)
            .build();
        ui.markers_list.append(&row);
    }
}

fn refresh_all(ui: &Rc<ConcatUi>) {
    ensure_valid_selection(ui);
    sync_editor_from_selection(ui);
    refresh_summary(ui);
    refresh_tracks_list(ui);
    refresh_markers_list(ui);
    ui.timeline_area.queue_draw();
}

fn draw_timeline_canvas(ui: &ConcatUi, cr: &cairo::Context, width: i32, height: i32) {
    let w = f64::from(width);
    let h = f64::from(height);

    // Background
    cr.set_source_rgb(0.04, 0.055, 0.08);
    cr.rectangle(0.0, 0.0, w, h);
    let _ = cr.fill();

    let tl = ui.timeline.borrow();
    if tl.clips.is_empty() {
        cr.set_source_rgba(0.65, 0.72, 0.80, 0.8);
        cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
        cr.set_font_size(13.0);
        cr.move_to(18.0, h * 0.5 + 4.0);
        let _ = cr.show_text("Add or import audio tracks to arrange clips, fades, crossfades, and attached markers.");
        return;
    }

    let layout = tl.compute_layout();
    let total = layout.total_duration.max(0.1);
    let pad_x = 12.0;
    let track_top = 26.0;
    let track_h = (h - track_top - 16.0).max(40.0);
    let usable_w = (w - pad_x * 2.0).max(20.0);
    let px_per_sec = usable_w / total;
    let sel_id = ui.selected_clip_id.get();

    // Clip fills + waveforms + fade envelopes
    for (idx, clip) in tl.clips.iter().enumerate() {
        let p = &layout.placements[idx];
        let x0 = pad_x + p.timeline_start * px_per_sec;
        let x1 = pad_x + p.timeline_end * px_per_sec;
        let cw = (x1 - x0).max(2.0);

        let is_selected = Some(clip.id) == sel_id;
        if idx % 2 == 0 {
            cr.set_source_rgba(0.12, 0.25, 0.36, if is_selected { 0.55 } else { 0.35 });
        } else {
            cr.set_source_rgba(0.15, 0.32, 0.28, if is_selected { 0.55 } else { 0.35 });
        }
        cr.rectangle(x0, track_top, cw, track_h);
        let _ = cr.fill();

        // Waveform preview from PeaksCache
        let peaks = &clip.source.peaks;
        let src_sr = clip.source.sample_rate.max(1) as f64;
        if !peaks.max.is_empty() && cw >= 4.0 {
            let cy = track_top + track_h * 0.5;
            let amp = track_h * 0.42;
            let steps = cw.ceil() as usize;
            cr.set_source_rgba(0.35, 0.80, 0.98, 0.72);
            cr.set_line_width(1.0);
            for px in 0..steps {
                let frac = (px as f64) / (steps as f64);
                let src_t = clip.trim_start + frac * p.effective_duration;
                let sample_idx = (src_t * src_sr) as usize;
                let bucket = (sample_idx / peaks.block_size).min(peaks.max.len() - 1);
                let hi = f64::from(peaks.max[bucket]).clamp(-1.0, 1.0);
                let lo = f64::from(peaks.min[bucket]).clamp(-1.0, 1.0);
                let px_x = x0 + (px as f64);
                cr.move_to(px_x, cy - hi * amp);
                cr.line_to(px_x, cy - lo * amp);
            }
            let _ = cr.stroke();
        }

        // Crossfade overlap highlight at start of clip
        if p.effective_blend > 1e-4 {
            let bw = p.effective_blend * px_per_sec;
            cr.set_source_rgba(0.95, 0.65, 0.15, 0.22);
            cr.rectangle(x0, track_top, bw, track_h);
            let _ = cr.fill();
        }

        // Fade-in & fade-out curve guide
        let next_blend = layout
            .placements
            .get(idx + 1)
            .map(|np| np.effective_blend)
            .unwrap_or(0.0);
        let fi = clip.fade_in.max(p.effective_blend).min(p.effective_duration);
        let fo = clip.fade_out.max(next_blend).min(p.effective_duration);
        cr.set_source_rgba(0.98, 0.82, 0.35, 0.85);
        cr.set_line_width(1.5);
        if fi > 1e-4 {
            let fi_w = fi * px_per_sec;
            cr.move_to(x0, track_top + track_h);
            cr.line_to(x0 + fi_w, track_top + 2.0);
            let _ = cr.stroke();
        }
        if fo > 1e-4 {
            let fo_w = fo * px_per_sec;
            cr.move_to(x1 - fo_w, track_top + 2.0);
            cr.line_to(x1, track_top + track_h);
            let _ = cr.stroke();
        }

        // Clip border
        if is_selected {
            cr.set_source_rgb(0.22, 0.74, 0.97);
            cr.set_line_width(2.0);
        } else {
            cr.set_source_rgba(0.55, 0.65, 0.75, 0.45);
            cr.set_line_width(1.0);
        }
        cr.rectangle(x0, track_top, cw, track_h);
        let _ = cr.stroke();

        // Clip title
        if cw > 38.0 {
            cr.save().ok();
            cr.rectangle(x0 + 4.0, track_top + 2.0, (cw - 8.0).max(0.0), 18.0);
            cr.clip();
            cr.set_source_rgba(0.95, 0.97, 1.0, 0.92);
            cr.set_font_size(11.0);
            cr.move_to(x0 + 6.0, track_top + 14.0);
            let _ = cr.show_text(&format!("#{} {}", idx + 1, clip.name));
            cr.restore().ok();
        }
    }

    // Markers
    for rm in tl.resolve_markers() {
        let Some(t) = rm.timeline_time else {
            continue;
        };
        let mx = pad_x + t * px_per_sec;
        let rgba = rgba_from_hex(&rm.color);
        cr.set_source_rgba(
            f64::from(rgba.red()),
            f64::from(rgba.green()),
            f64::from(rgba.blue()),
            if rm.status == ResolvedMarkerStatus::InCrossfade {
                1.0
            } else {
                0.92
            },
        );
        cr.set_line_width(if rm.status == ResolvedMarkerStatus::InCrossfade {
            2.2
        } else {
            1.5
        });
        cr.move_to(mx, 6.0);
        cr.line_to(mx, h - 6.0);
        let _ = cr.stroke();

        // Flag label at top
        cr.set_font_size(10.0);
        cr.move_to((mx + 3.0).min(w - 60.0), 15.0);
        let _ = cr.show_text(&rm.text);
    }
}

fn open_multi_audio_dialog(
    window: &ApplicationWindow,
    title: &str,
    on_paths: impl Fn(Vec<PathBuf>) + 'static,
) {
    #[allow(deprecated)]
    let dialog = FileChooserNative::builder()
        .title(title)
        .action(FileChooserAction::Open)
        .select_multiple(true)
        .transient_for(window)
        .modal(true)
        .build();

    let filter = FileFilter::new();
    filter.set_name(Some("Audio Files"));
    for pat in ["*.wav", "*.mp3", "*.flac", "*.ogg", "*.m4a", "*.aac", "*.aiff", "*.caf"] {
        filter.add_pattern(pat);
    }
    dialog.add_filter(&filter);

    let all_filter = FileFilter::new();
    all_filter.set_name(Some("All Files"));
    all_filter.add_pattern("*");
    dialog.add_filter(&all_filter);

    #[allow(deprecated)]
    let holder: Rc<RefCell<Option<FileChooserNative>>> = Rc::new(RefCell::new(Some(dialog.clone())));
    let holder_c = holder.clone();
    dialog.connect_response(move |dlg, resp| {
        if resp == ResponseType::Accept {
            let model = dlg.files();
            let mut paths = Vec::new();
            for i in 0..model.n_items() {
                if let Some(p) = model
                    .item(i)
                    .and_then(|o| o.downcast::<gio::File>().ok())
                    .and_then(|f| f.path())
                {
                    paths.push(p);
                }
            }
            if !paths.is_empty() {
                on_paths(paths);
            }
        }
        let _ = holder_c.borrow_mut().take();
    });
    dialog.show();
}

fn decode_and_insert_paths(ui: &Rc<ConcatUi>, paths: Vec<PathBuf>, insert_at: usize) {
    let count = paths.len();
    ui.status_lbl
        .set_label(&format!("Decoding {count} audio file(s)..."));
    let ui_weak = Rc::downgrade(ui);
    bg::run_task(
        move || {
            let mut decoded: Vec<(String, Arc<crate::audio::buffer::AudioBuffer>)> =
                Vec::with_capacity(paths.len());
            for p in paths {
                let (buf, _meta) = decode_audio_file(&p)?;
                decoded.push((buf.file_name.clone(), Arc::new(buf)));
            }
            Ok(decoded)
        },
        move |res| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            match res {
                Ok(items) => {
                    let mut pos = insert_at.min(ui.timeline.borrow().clips.len());
                    let mut first_new = None;
                    let added = items.len();
                    {
                        let mut tl = ui.timeline.borrow_mut();
                        for (name, buf) in items {
                            let id = tl.insert_clip_at(pos, name, buf);
                            if first_new.is_none() {
                                first_new = Some(id);
                            }
                            pos += 1;
                        }
                    }
                    if let Some(id) = first_new {
                        ui.selected_clip_id.set(Some(id));
                    }
                    refresh_all(&ui);
                    ui.status_lbl.set_label(&format!(
                        "Inserted {added} track(s) & updated attached markers"
                    ));
                }
                Err(err) => ui.status_lbl.set_label(&err),
            }
        },
    );
}

pub fn build_concat_view(window: &ApplicationWindow, session: &AudioSession) -> GtkBox {
    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(8)
        .margin_top(8)
        .margin_bottom(8)
        .margin_start(12)
        .margin_end(12)
        .hexpand(true)
        .vexpand(true)
        .build();

    // --- Toolbar ---
    let toolbar = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(6)
        .css_classes(["toolbar-bar"])
        .build();

    let add_track_btn = Button::builder()
        .label("Add Track…")
        .icon_name("list-add-symbolic")
        .tooltip_text("Append one or more audio tracks to the end")
        .build();
    let insert_before_btn = Button::builder()
        .label("Insert Before…")
        .tooltip_text("Insert track before the currently selected track (shifts attached markers)")
        .build();
    let insert_after_btn = Button::builder()
        .label("Insert After…")
        .tooltip_text("Insert track right after the currently selected track")
        .build();
    let import_studio_btn = Button::builder()
        .label("Import Studio Track")
        .icon_name("audio-x-generic-symbolic")
        .tooltip_text("Import the currently loaded Audio Studio track & its markers")
        .build();

    let spacer = GtkBox::builder().hexpand(true).build();

    let export_wav_btn = Button::builder()
        .label("Export WAV…")
        .icon_name("document-save-symbolic")
        .build();
    let export_ffmpeg_btn = Button::builder()
        .label("Export FFmpeg…")
        .tooltip_text("Export to .mp3, .flac, .ogg, .m4a, etc. via FFmpeg")
        .build();
    let render_studio_btn = Button::builder()
        .label("Render to Studio")
        .css_classes(["suggested-action"])
        .tooltip_text("Render mixdown + recalculated markers into Audio Studio")
        .build();

    toolbar.append(&add_track_btn);
    toolbar.append(&insert_before_btn);
    toolbar.append(&insert_after_btn);
    toolbar.append(&import_studio_btn);
    toolbar.append(&spacer);
    toolbar.append(&export_wav_btn);
    toolbar.append(&export_ffmpeg_btn);
    toolbar.append(&render_studio_btn);

    // --- Visual Timeline Canvas ---
    let timeline_area = DrawingArea::builder()
        .height_request(136)
        .hexpand(true)
        .css_classes(["canvas-frame"])
        .tooltip_text("Click on a clip to select it and set the offset cursor")
        .build();

    let summary_lbl = Label::builder()
        .label("0 track(s) · Total: 00:00.000 · Markers: 0 active")
        .xalign(0.0)
        .css_classes(["dim-label", "mono-value"])
        .build();

    // --- Left Pane: Track Queue & Selected Track Editor ---
    let left_pane = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(8)
        .hexpand(true)
        .vexpand(true)
        .margin_end(6)
        .build();

    let tracks_list = ListBox::builder()
        .selection_mode(SelectionMode::None)
        .build();
    let tracks_scroll = ScrolledWindow::builder()
        .vexpand(true)
        .min_content_height(150)
        .child(&tracks_list)
        .build();

    let editor_card = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(8)
        .css_classes(["panel-card"])
        .build();

    let sel_clip_lbl = Label::builder()
        .label("No track selected")
        .xalign(0.0)
        .css_classes(["heading"])
        .ellipsize(pango::EllipsizeMode::End)
        .build();

    let params_grid = Grid::builder()
        .column_spacing(8)
        .row_spacing(6)
        .build();

    let trim_start_spin = make_spin(0.0, 36000.0, 0.1, 2);
    let trim_end_spin = make_spin(0.01, 36000.0, 0.1, 2);
    let fade_in_spin = make_spin(0.0, 600.0, 0.05, 2);
    let fade_out_spin = make_spin(0.0, 600.0, 0.05, 2);
    let blend_spin = make_spin(0.0, 60.0, 0.05, 2);
    let gap_spin = make_spin(0.0, 120.0, 0.1, 2);
    let gain_spin = make_spin(-48.0, 24.0, 0.5, 1);
    let curve_labels: Vec<&str> = FadeCurve::ALL.iter().map(|c| c.label()).collect();
    let curve_dd = DropDown::from_strings(&curve_labels);

    params_grid.attach(&Label::builder().label("Trim Start (s):").xalign(0.0).build(), 0, 0, 1, 1);
    params_grid.attach(&trim_start_spin, 1, 0, 1, 1);
    params_grid.attach(&Label::builder().label("Trim End (s):").xalign(0.0).build(), 2, 0, 1, 1);
    params_grid.attach(&trim_end_spin, 3, 0, 1, 1);

    params_grid.attach(&Label::builder().label("Fade In (s):").xalign(0.0).build(), 0, 1, 1, 1);
    params_grid.attach(&fade_in_spin, 1, 1, 1, 1);
    params_grid.attach(&Label::builder().label("Fade Out (s):").xalign(0.0).build(), 2, 1, 1, 1);
    params_grid.attach(&fade_out_spin, 3, 1, 1, 1);

    params_grid.attach(&Label::builder().label("Blend w/ Prev:").xalign(0.0).build(), 0, 2, 1, 1);
    params_grid.attach(&blend_spin, 1, 2, 1, 1);
    params_grid.attach(&Label::builder().label("Gap Before:").xalign(0.0).build(), 2, 2, 1, 1);
    params_grid.attach(&gap_spin, 3, 2, 1, 1);

    params_grid.attach(&Label::builder().label("Gain (dB):").xalign(0.0).build(), 0, 3, 1, 1);
    params_grid.attach(&gain_spin, 1, 3, 1, 1);
    params_grid.attach(&Label::builder().label("Curve:").xalign(0.0).build(), 2, 3, 1, 1);
    params_grid.attach(&curve_dd, 3, 3, 1, 1);

    let apply_clip_btn = Button::builder()
        .label("Apply Clip Changes")
        .css_classes(["suggested-action"])
        .sensitive(false)
        .build();

    // Split & Cut Middle row
    let cut_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(6)
        .build();
    let split_spin = make_spin(0.01, 36000.0, 0.1, 2);
    let split_btn = Button::builder().label("Split at (s)").sensitive(false).build();
    let cut_from_spin = make_spin(0.01, 36000.0, 0.1, 2);
    let cut_to_spin = make_spin(0.02, 36000.0, 0.1, 2);
    let cut_blend_spin = make_spin(0.0, 30.0, 0.05, 2);
    let interior_labels: Vec<&str> = InteriorCutPolicy::ALL.iter().map(|p| p.label()).collect();
    let interior_policy_dd = DropDown::from_strings(&interior_labels);
    let cut_btn = Button::builder()
        .label("Cut Middle")
        .css_classes(["destructive-action"])
        .sensitive(false)
        .build();

    cut_row.append(&split_spin);
    cut_row.append(&split_btn);
    cut_row.append(&Label::new(Some("Cut:")));
    cut_row.append(&cut_from_spin);
    cut_row.append(&Label::new(Some("→")));
    cut_row.append(&cut_to_spin);
    cut_row.append(&Label::new(Some("Splice Blend:")));
    cut_row.append(&cut_blend_spin);
    cut_row.append(&cut_btn);

    let policy_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(6)
        .build();
    let trimmed_labels: Vec<&str> = TrimmedMarkerPolicy::ALL.iter().map(|p| p.label()).collect();
    let trimmed_policy_dd = DropDown::from_strings(&trimmed_labels);
    let delete_labels: Vec<&str> = DeleteClipMarkerPolicy::ALL.iter().map(|p| p.label()).collect();
    let delete_policy_dd = DropDown::from_strings(&delete_labels);

    policy_row.append(&Label::builder().label("Trimmed:").css_classes(["dim-label"]).build());
    policy_row.append(&trimmed_policy_dd);
    policy_row.append(&Label::builder().label("Inside Cut:").css_classes(["dim-label"]).build());
    policy_row.append(&interior_policy_dd);
    policy_row.append(&Label::builder().label("On Delete:").css_classes(["dim-label"]).build());
    policy_row.append(&delete_policy_dd);

    editor_card.append(&sel_clip_lbl);
    editor_card.append(&params_grid);
    editor_card.append(&apply_clip_btn);
    editor_card.append(&cut_row);
    editor_card.append(&policy_row);

    left_pane.append(&tracks_scroll);
    left_pane.append(&editor_card);

    // --- Right Pane: Track-Attached & Global Markers ---
    let right_pane = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(8)
        .width_request(420)
        .margin_start(6)
        .css_classes(["panel-card"])
        .build();

    let markers_header = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(6)
        .build();
    markers_header.append(
        &Label::builder()
            .label("Markers (Auto-Shifted With Attached Track)")
            .xalign(0.0)
            .hexpand(true)
            .css_classes(["heading"])
            .build(),
    );

    let add_marker_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(6)
        .build();
    let marker_title_entry = Entry::builder()
        .placeholder_text("Marker title...")
        .hexpand(true)
        .build();
    let marker_time_spin = make_spin(0.0, 36000.0, 0.1, 2);
    let marker_attached_chk = CheckButton::builder()
        .label("Attach")
        .active(true)
        .tooltip_text("When checked, time is relative to the selected track's trimmed start")
        .valign(Align::Center)
        .build();
    let marker_color_btn = ColorButton::builder()
        .rgba(&rgba_from_hex("#38bdf8"))
        .build();
    let add_marker_btn = Button::builder()
        .label("+ Add")
        .css_classes(["suggested-action"])
        .build();

    add_marker_row.append(&marker_title_entry);
    add_marker_row.append(&marker_time_spin);
    add_marker_row.append(&marker_attached_chk);
    add_marker_row.append(&marker_color_btn);
    add_marker_row.append(&add_marker_btn);

    let markers_list = ListBox::builder()
        .selection_mode(SelectionMode::None)
        .build();
    let markers_scroll = ScrolledWindow::builder()
        .vexpand(true)
        .hexpand(true)
        .child(&markers_list)
        .build();

    let export_markers_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(6)
        .halign(Align::End)
        .build();
    export_markers_row.append(
        &Label::builder()
            .label("Export Markers:")
            .css_classes(["dim-label"])
            .build(),
    );
    let exp_json_btn = Button::builder().label("JSON").build();
    let exp_srt_btn = Button::builder().label("SRT").build();
    let exp_lrc_btn = Button::builder().label("LRC").build();
    let exp_csv_btn = Button::builder().label("CSV").build();
    export_markers_row.append(&exp_json_btn);
    export_markers_row.append(&exp_srt_btn);
    export_markers_row.append(&exp_lrc_btn);
    export_markers_row.append(&exp_csv_btn);

    right_pane.append(&markers_header);
    right_pane.append(&add_marker_row);
    right_pane.append(&markers_scroll);
    right_pane.append(&export_markers_row);

    let paned = Paned::builder()
        .orientation(Orientation::Horizontal)
        .start_child(&left_pane)
        .end_child(&right_pane)
        .position(560)
        .resize_start_child(true)
        .shrink_start_child(false)
        .resize_end_child(false)
        .shrink_end_child(false)
        .hexpand(true)
        .vexpand(true)
        .build();

    let status_bar = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .css_classes(["status-bar"])
        .build();
    let status_lbl = Label::builder()
        .label("Ready")
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(pango::EllipsizeMode::End)
        .build();
    status_bar.append(&status_lbl);

    root.append(&toolbar);
    root.append(&timeline_area);
    root.append(&summary_lbl);
    root.append(&paned);
    root.append(&status_bar);

    let ui = Rc::new(ConcatUi {
        window: window.clone(),
        session: session.clone(),
        timeline: Rc::new(RefCell::new(ConcatTimeline::default())),
        selected_clip_id: Rc::new(Cell::new(None)),
        suppress_sync: Rc::new(Cell::new(false)),
        timeline_area,
        summary_lbl,
        tracks_list,
        markers_list,
        sel_clip_lbl,
        trim_start_spin,
        trim_end_spin,
        fade_in_spin,
        fade_out_spin,
        blend_spin,
        gap_spin,
        gain_spin,
        curve_dd,
        apply_clip_btn,
        split_spin,
        split_btn,
        cut_from_spin,
        cut_to_spin,
        cut_blend_spin,
        interior_policy_dd,
        cut_btn,
        trimmed_policy_dd,
        delete_policy_dd,
        marker_title_entry,
        marker_time_spin,
        marker_attached_chk,
        marker_color_btn,
        status_lbl,
    });

    // Canvas drawing
    {
        let ui_weak = Rc::downgrade(&ui);
        ui.timeline_area.set_draw_func(move |_, cr, w, h| {
            if let Some(ui) = ui_weak.upgrade() {
                draw_timeline_canvas(&ui, cr, w, h);
            }
        });
    }

    // Canvas click -> select clip & fill offset spins
    {
        let ui_weak = Rc::downgrade(&ui);
        let click = GestureClick::new();
        click.connect_released(move |_, _, x, _| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let w = f64::from(ui.timeline_area.width());
            let pad_x = 12.0;
            let usable_w = (w - pad_x * 2.0).max(20.0);
            let tl = ui.timeline.borrow();
            let layout = tl.compute_layout();
            if layout.total_duration <= 0.0 {
                return;
            }
            let click_t = (((x - pad_x) / usable_w) * layout.total_duration)
                .clamp(0.0, layout.total_duration);
            if let Some(p) = layout
                .placements
                .iter()
                .rfind(|p| click_t >= p.timeline_start && click_t <= p.timeline_end)
                .or_else(|| layout.placements.first())
            {
                let cid = p.clip_id;
                let local_offset = (click_t - p.timeline_start).clamp(0.0, p.effective_duration);
                let global_t = click_t;
                drop(tl);
                ui.selected_clip_id.set(Some(cid));
                refresh_all(&ui);
                ui.split_spin.set_value(local_offset);
                if ui.marker_attached_chk.is_active() {
                    ui.marker_time_spin.set_value(local_offset);
                } else {
                    ui.marker_time_spin.set_value(global_t);
                }
            }
        });
        ui.timeline_area.add_controller(click);
    }

    // Toolbar track insertion
    {
        let ui_weak = Rc::downgrade(&ui);
        add_track_btn.connect_clicked(move |_| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let ui_c = ui.clone();
            open_multi_audio_dialog(&ui.window, "Add Audio Tracks", move |paths| {
                let end_idx = ui_c.timeline.borrow().clips.len();
                decode_and_insert_paths(&ui_c, paths, end_idx);
            });
        });
    }
    {
        let ui_weak = Rc::downgrade(&ui);
        insert_before_btn.connect_clicked(move |_| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let insert_idx = {
                let tl = ui.timeline.borrow();
                ui.selected_clip_id
                    .get()
                    .and_then(|id| tl.clips.iter().position(|c| c.id == id))
                    .unwrap_or(0)
            };
            let ui_c = ui.clone();
            open_multi_audio_dialog(&ui.window, "Insert Audio Before Selected Track", move |paths| {
                decode_and_insert_paths(&ui_c, paths, insert_idx);
            });
        });
    }
    {
        let ui_weak = Rc::downgrade(&ui);
        insert_after_btn.connect_clicked(move |_| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let insert_idx = {
                let tl = ui.timeline.borrow();
                ui.selected_clip_id
                    .get()
                    .and_then(|id| tl.clips.iter().position(|c| c.id == id))
                    .map(|i| i + 1)
                    .unwrap_or(tl.clips.len())
            };
            let ui_c = ui.clone();
            open_multi_audio_dialog(&ui.window, "Insert Audio After Selected Track", move |paths| {
                decode_and_insert_paths(&ui_c, paths, insert_idx);
            });
        });
    }
    {
        let ui_weak = Rc::downgrade(&ui);
        import_studio_btn.connect_clicked(move |_| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let (buf_opt, markers) = {
                let inner = ui.session.borrow();
                (inner.buffer.clone(), inner.markers.clone())
            };
            let Some(buf) = buf_opt else {
                ui.status_lbl
                    .set_label("No track currently loaded in Audio Studio");
                return;
            };
            let name = buf.file_name.clone();
            let id = {
                let mut tl = ui.timeline.borrow_mut();
                let pos = tl.clips.len();
                tl.insert_clip_with_markers(pos, name.clone(), buf, &markers)
            };
            ui.selected_clip_id.set(Some(id));
            refresh_all(&ui);
            ui.status_lbl.set_label(&format!(
                "Imported '{name}' with {} attached marker(s)",
                markers.len()
            ));
        });
    }

    // Apply clip edits
    {
        let ui_weak = Rc::downgrade(&ui);
        ui.apply_clip_btn.connect_clicked(move |_| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            if ui.suppress_sync.get() {
                return;
            }
            let Some(cid) = ui.selected_clip_id.get() else {
                return;
            };
            let res = ui.timeline.borrow_mut().update_clip_params(
                cid,
                ui.trim_start_spin.value(),
                ui.trim_end_spin.value(),
                ui.fade_in_spin.value(),
                ui.fade_out_spin.value(),
                FadeCurve::from_index(ui.curve_dd.selected()),
                ui.blend_spin.value(),
                ui.gap_spin.value(),
                ui.gain_spin.value(),
            );
            match res {
                Ok(()) => {
                    refresh_all(&ui);
                    ui.status_lbl
                        .set_label("Applied trim/fade/blend & recalculated markers");
                }
                Err(e) => ui.status_lbl.set_label(&e),
            }
        });
    }

    // Split & Cut Middle
    {
        let ui_weak = Rc::downgrade(&ui);
        ui.split_btn.connect_clicked(move |_| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let Some(cid) = ui.selected_clip_id.get() else {
                return;
            };
            let res = ui
                .timeline
                .borrow_mut()
                .split_clip(cid, ui.split_spin.value());
            match res {
                Ok((left_id, _right_id)) => {
                    ui.selected_clip_id.set(Some(left_id));
                    refresh_all(&ui);
                    ui.status_lbl
                        .set_label("Split track & migrated downstream markers");
                }
                Err(e) => ui.status_lbl.set_label(&e),
            }
        });
    }
    {
        let ui_weak = Rc::downgrade(&ui);
        ui.cut_btn.connect_clicked(move |_| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let Some(cid) = ui.selected_clip_id.get() else {
                return;
            };
            let policy = InteriorCutPolicy::from_index(ui.interior_policy_dd.selected());
            let res = ui.timeline.borrow_mut().cut_middle_range(
                cid,
                ui.cut_from_spin.value(),
                ui.cut_to_spin.value(),
                ui.cut_blend_spin.value(),
                policy,
            );
            match res {
                Ok((left_id, _right_id)) => {
                    ui.selected_clip_id.set(Some(left_id));
                    refresh_all(&ui);
                    ui.status_lbl
                        .set_label("Cut middle section & updated attached markers");
                }
                Err(e) => ui.status_lbl.set_label(&e),
            }
        });
    }

    // Policy dropdowns
    {
        let ui_weak = Rc::downgrade(&ui);
        ui.trimmed_policy_dd.connect_selected_notify(move |dd| {
            if let Some(ui) = ui_weak.upgrade() {
                ui.timeline.borrow_mut().trimmed_policy =
                    TrimmedMarkerPolicy::from_index(dd.selected());
                refresh_all(&ui);
            }
        });
    }
    {
        let ui_weak = Rc::downgrade(&ui);
        ui.delete_policy_dd.connect_selected_notify(move |dd| {
            if let Some(ui) = ui_weak.upgrade() {
                ui.timeline.borrow_mut().delete_policy =
                    DeleteClipMarkerPolicy::from_index(dd.selected());
            }
        });
    }

    // Add Marker
    {
        let ui_weak = Rc::downgrade(&ui);
        let add_fn = move || {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let title = ui.marker_title_entry.text().to_string();
            let color = hex_from_rgba(&ui.marker_color_btn.rgba());
            let t = ui.marker_time_spin.value();

            if ui.marker_attached_chk.is_active() {
                let Some(cid) = ui.selected_clip_id.get() else {
                    ui.status_lbl
                        .set_label("Select a track first (or uncheck Attach for a global marker)");
                    return;
                };
                if let Err(err) = ui
                    .timeline
                    .borrow_mut()
                    .add_attached_marker(cid, t, title, color)
                {
                    ui.status_lbl.set_label(&err);
                    return;
                }
            } else {
                ui.timeline.borrow_mut().add_global_marker(t, title, color);
            }
            ui.marker_title_entry.set_text("");
            refresh_all(&ui);
            ui.status_lbl.set_label("Added marker to timeline");
        };
        let f1 = add_fn.clone();
        add_marker_btn.connect_clicked(move |_| f1());
        ui.marker_title_entry.connect_activate(move |_| add_fn());
    }

    // Export Markers (JSON / SRT / LRC / CSV)
    for (btn, ext, label) in [
        (&exp_json_btn, "json", "concat_markers.json"),
        (&exp_srt_btn, "srt", "concat_markers.srt"),
        (&exp_lrc_btn, "lrc", "concat_markers.lrc"),
        (&exp_csv_btn, "csv", "concat_markers.csv"),
    ] {
        let ui_weak = Rc::downgrade(&ui);
        let ext_s = ext.to_string();
        btn.connect_clicked(move |_| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let (markers, dur) = {
                let tl = ui.timeline.borrow();
                (tl.exportable_markers(), tl.compute_layout().total_duration)
            };
            let ui_done = ui_weak.clone();
            let ext_c = ext_s.clone();
            save_file_dialog(&ui.window, "Export Resolved Markers", label, move |path| {
                let ext_inner = ext_c.clone();
                let markers_c = markers.clone();
                let ui_cb = ui_done.clone();
                if let Some(ui) = ui_done.upgrade() {
                    ui.status_lbl.set_label("Exporting resolved markers...");
                }
                bg::run_task(
                    move || {
                        let content = match ext_inner.as_str() {
                            "json" => export_json(
                                &AudioMetadata::with_default_title("Aurora Concat Mix"),
                                &markers_c,
                            )?,
                            "srt" => export_srt(&markers_c, dur),
                            "lrc" => export_lrc(&markers_c),
                            _ => export_csv(&markers_c),
                        };
                        std::fs::write(&path, content).map_err(|e| format!("Save failed: {e}"))?;
                        Ok(path)
                    },
                    move |res| {
                        if let Some(ui) = ui_cb.upgrade() {
                            match res {
                                Ok(p) => ui.status_lbl.set_label(&format!("Saved {}", p.display())),
                                Err(e) => ui.status_lbl.set_label(&e),
                            }
                        }
                    },
                );
            });
        });
    }

    // Export WAV & Export FFmpeg & Render to Studio
    {
        let ui_weak = Rc::downgrade(&ui);
        export_wav_btn.connect_clicked(move |_| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let clips = ui.timeline.borrow().clips.clone();
            if clips.is_empty() {
                ui.status_lbl.set_label("Add at least one track before exporting");
                return;
            }
            let ui_done = ui_weak.clone();
            save_file_dialog(&ui.window, "Export Concatenated WAV", "aurora_mix.wav", move |path| {
                let clips_c = clips.clone();
                let ui_cb = ui_done.clone();
                if let Some(ui) = ui_done.upgrade() {
                    ui.status_lbl.set_label("Rendering and writing WAV...");
                }
                bg::run_task(
                    move || {
                        let buf = render_timeline(&clips_c, None, "aurora_mix.wav")?;
                        write_wav_pcm16(&path, &buf)?;
                        Ok(path)
                    },
                    move |res| {
                        if let Some(ui) = ui_cb.upgrade() {
                            match res {
                                Ok(p) => ui.status_lbl.set_label(&format!("Exported {}", p.display())),
                                Err(e) => ui.status_lbl.set_label(&e),
                            }
                        }
                    },
                );
            });
        });
    }
    {
        let ui_weak = Rc::downgrade(&ui);
        export_ffmpeg_btn.connect_clicked(move |_| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let clips = ui.timeline.borrow().clips.clone();
            if clips.is_empty() {
                ui.status_lbl.set_label("Add at least one track before exporting");
                return;
            }
            let ui_done = ui_weak.clone();
            save_file_dialog(
                &ui.window,
                "Export via FFmpeg (.mp3 / .flac / .ogg / .m4a / .wav)",
                "aurora_mix.mp3",
                move |path| {
                    let clips_c = clips.clone();
                    let ui_cb = ui_done.clone();
                    if let Some(ui) = ui_done.upgrade() {
                        ui.status_lbl.set_label("Rendering and converting via FFmpeg...");
                    }
                    bg::run_task(
                        move || {
                            let name = path
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("aurora_mix")
                                .to_string();
                            let buf = render_timeline(&clips_c, None, &name)?;
                            export_audio_via_ffmpeg(&path, &buf)?;
                            Ok(path)
                        },
                        move |res| {
                            if let Some(ui) = ui_cb.upgrade() {
                                match res {
                                    Ok(p) => ui.status_lbl.set_label(&format!("Exported {}", p.display())),
                                    Err(e) => ui.status_lbl.set_label(&e),
                                }
                            }
                        },
                    );
                },
            );
        });
    }
    {
        let ui_weak = Rc::downgrade(&ui);
        render_studio_btn.connect_clicked(move |btn| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let (clips, markers) = {
                let tl = ui.timeline.borrow();
                (tl.clips.clone(), tl.exportable_markers())
            };
            if clips.is_empty() {
                ui.status_lbl.set_label("Add at least one track before rendering");
                return;
            }
            btn.set_sensitive(false);
            ui.status_lbl
                .set_label("Rendering timeline mixdown into Audio Studio...");
            let btn_done = btn.clone();
            let ui_cb = ui_weak.clone();
            bg::run_task(
                move || {
                    let buf = render_timeline(&clips, None, "Aurora Concat Mix.wav")?;
                    Ok((buf, markers))
                },
                move |res| {
                    btn_done.set_sensitive(true);
                    let Some(ui) = ui_cb.upgrade() else {
                        return;
                    };
                    match res {
                        Ok((buf, markers)) => {
                            let dur = buf.duration_secs();
                            let m_cnt = markers.len();
                            ui.session.load_rendered_buffer(buf, markers);
                            ui.status_lbl.set_label(&format!(
                                "Rendered {} mixdown with {m_cnt} marker(s) into Audio Studio",
                                format_time(dur)
                            ));
                        }
                        Err(e) => ui.status_lbl.set_label(&e),
                    }
                },
            );
        });
    }

    refresh_all(&ui);

    let ui_keep = RefCell::new(Some(ui));
    window.connect_destroy(move |_| {
        ui_keep.borrow_mut().take();
    });

    root
}
