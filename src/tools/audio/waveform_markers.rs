use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::cairo;
use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    ApplicationWindow, Box as GtkBox, Button, ColorButton, DrawingArea, Entry,
    EventControllerMotion, EventControllerScroll, EventControllerScrollFlags, GestureClick,
    GestureDrag, Label, ListBox, ListBoxRow, Orientation, Scale, ScrolledWindow, SelectionMode,
};

use crate::audio::markers::{
    export_csv, export_lrc, export_srt, format_short_time, format_time, parse_time_string,
};
use crate::audio::session::{AudioSession, SessionEvent};
use crate::tools::audio::{hex_from_rgba, open_file_dialog, rgba_from_hex, save_file_dialog};

#[derive(Clone)]
pub struct WaveformMarkersHandle {
    pub widget: GtkBox,
    refresh_playhead_fn: Rc<dyn Fn()>,
}

impl WaveformMarkersHandle {
    pub fn refresh_playhead(&self) {
        (self.refresh_playhead_fn)();
    }
}

struct ZoomState {
    zoom: f64,
    view_start: f64,
}

impl ZoomState {
    fn new() -> Self {
        Self {
            zoom: 1.0,
            view_start: 0.0,
        }
    }

    fn visible_duration(&self, duration: f64) -> f64 {
        if duration <= 0.0 {
            0.0
        } else {
            duration / self.zoom.max(1.0)
        }
    }

    fn set_zoom(&mut self, duration: f64, new_zoom: f64, anchor_ratio: f64) {
        if duration <= 0.0 {
            return;
        }
        let clamped = new_zoom.clamp(1.0, 300.0);
        let old_vis = self.visible_duration(duration);
        let anchor_time = self.view_start + old_vis * anchor_ratio.clamp(0.0, 1.0);
        self.zoom = clamped;
        let new_vis = self.visible_duration(duration);
        self.view_start = (anchor_time - new_vis * anchor_ratio.clamp(0.0, 1.0))
            .clamp(0.0, (duration - new_vis).max(0.0));
    }

    fn ensure_time_in_view(&mut self, duration: f64, t: f64) {
        if duration <= 0.0 {
            return;
        }
        let vis = self.visible_duration(duration);
        if t < self.view_start || t > self.view_start + vis {
            self.view_start = (t - vis * 0.25).clamp(0.0, (duration - vis).max(0.0));
        }
    }

    fn auto_follow(&mut self, duration: f64, cur: f64) {
        if duration <= 0.0 || self.zoom <= 1.0 {
            return;
        }
        let vis = self.visible_duration(duration);
        if cur > self.view_start + vis * 0.92 || cur < self.view_start {
            self.view_start = (cur - vis * 0.15).clamp(0.0, (duration - vis).max(0.0));
        }
    }
}

pub fn build_waveform_markers_view(
    window: &ApplicationWindow,
    session: &AudioSession,
) -> WaveformMarkersHandle {
    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(8)
        .margin_top(8)
        .margin_bottom(10)
        .margin_start(12)
        .margin_end(12)
        .hexpand(true)
        .vexpand(true)
        .build();

    let zoom_state = Rc::new(RefCell::new(ZoomState::new()));
    let is_syncing_zoom = Rc::new(Cell::new(false));

    // --- Zoom Bar ---
    let zoom_bar = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(6)
        .build();

    let zoom_out_btn = Button::builder()
        .icon_name("zoom-out-symbolic")
        .sensitive(false)
        .tooltip_text("Zoom out")
        .build();
    let zoom_scale = Scale::with_range(Orientation::Horizontal, 1.0, 200.0, 0.5);
    zoom_scale.set_value(1.0);
    zoom_scale.set_width_request(140);
    zoom_scale.set_draw_value(false);
    zoom_scale.set_sensitive(false);

    let zoom_in_btn = Button::builder()
        .icon_name("zoom-in-symbolic")
        .sensitive(false)
        .tooltip_text("Zoom in")
        .build();
    let zoom_fit_btn = Button::builder()
        .label("Fit")
        .sensitive(false)
        .tooltip_text("Reset zoom to fit full track")
        .build();
    let zoom_label = Label::builder()
        .label("1.0x")
        .css_classes(["mono-value", "dim-label"])
        .width_chars(6)
        .build();

    let hint_label = Label::builder()
        .label("Click: seek • Double-click / [M]: add marker • Scroll: zoom • Shift+Drag: pan")
        .xalign(1.0)
        .hexpand(true)
        .css_classes(["dim-label"])
        .build();

    zoom_bar.append(&zoom_out_btn);
    zoom_bar.append(&zoom_scale);
    zoom_bar.append(&zoom_in_btn);
    zoom_bar.append(&zoom_fit_btn);
    zoom_bar.append(&zoom_label);
    zoom_bar.append(&hint_label);

    // --- Minimap & Waveform Canvases ---
    let minimap_area = DrawingArea::builder()
        .height_request(30)
        .hexpand(true)
        .css_classes(["canvas-frame"])
        .tooltip_text("Click or drag to pan viewport")
        .build();

    let waveform_area = DrawingArea::builder()
        .height_request(180)
        .hexpand(true)
        .css_classes(["canvas-frame"])
        .build();

    // --- Markers Toolbar ---
    let markers_toolbar = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(6)
        .margin_top(4)
        .build();

    let quick_text_entry = Entry::builder()
        .placeholder_text("Marker label at current playhead...")
        .width_chars(24)
        .hexpand(true)
        .build();

    let quick_color_btn = ColorButton::builder()
        .rgba(&rgba_from_hex("#38bdf8"))
        .tooltip_text("Marker color")
        .build();

    let add_marker_btn = Button::builder()
        .label("+ Add Marker")
        .sensitive(false)
        .css_classes(["suggested-action"])
        .build();

    let search_entry = Entry::builder()
        .placeholder_text("Filter markers...")
        .width_chars(16)
        .build();

    let import_btn = Button::builder()
        .label("Import")
        .tooltip_text("Import markers from .json or .srt")
        .build();
    let exp_json_btn = Button::builder().label("JSON").build();
    let exp_srt_btn = Button::builder().label("SRT").build();
    let exp_lrc_btn = Button::builder().label("LRC").build();
    let exp_csv_btn = Button::builder().label("CSV").build();
    let clear_btn = Button::builder()
        .icon_name("user-trash-symbolic")
        .tooltip_text("Clear all markers")
        .css_classes(["destructive-action"])
        .build();

    markers_toolbar.append(&quick_text_entry);
    markers_toolbar.append(&quick_color_btn);
    markers_toolbar.append(&add_marker_btn);
    markers_toolbar.append(&search_entry);
    markers_toolbar.append(&import_btn);
    markers_toolbar.append(&exp_json_btn);
    markers_toolbar.append(&exp_srt_btn);
    markers_toolbar.append(&exp_lrc_btn);
    markers_toolbar.append(&exp_csv_btn);
    markers_toolbar.append(&clear_btn);

    let markers_status_lbl = Label::builder()
        .label("Markers (0)")
        .xalign(0.0)
        .css_classes(["dim-label", "caption-heading"])
        .build();

    // --- Markers List ---
    let markers_list = ListBox::builder()
        .selection_mode(SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();

    let markers_scroll = ScrolledWindow::builder()
        .vexpand(true)
        .hexpand(true)
        .child(&markers_list)
        .build();

    root.append(&zoom_bar);
    root.append(&minimap_area);
    root.append(&waveform_area);
    root.append(&markers_toolbar);
    root.append(&markers_status_lbl);
    root.append(&markers_scroll);

    // Helper: update zoom UI widgets
    let sync_zoom_ui = {
        let zoom_state = zoom_state.clone();
        let zoom_scale = zoom_scale.clone();
        let zoom_label = zoom_label.clone();
        let is_syncing = is_syncing_zoom.clone();
        move || {
            let z = zoom_state.borrow().zoom;
            is_syncing.set(true);
            zoom_scale.set_value(z.min(200.0));
            is_syncing.set(false);
            zoom_label.set_label(&format!("{z:.1}x"));
        }
    };

    let redraw_canvases = {
        let minimap = minimap_area.clone();
        let waveform = waveform_area.clone();
        move || {
            minimap.queue_draw();
            waveform.queue_draw();
        }
    };

    // --- Minimap Draw ---
    {
        let session = session.clone();
        let zoom_state = zoom_state.clone();
        minimap_area.set_draw_func(move |_, cr, width, height| {
            let w = width as f64;
            let h = height as f64;
            cr.set_source_rgb(0.047, 0.063, 0.09);
            let _ = cr.paint();

            let inner = session.borrow();
            let Some(buf) = &inner.buffer else {
                return;
            };
            let dur = buf.duration_secs();
            if dur <= 0.0 || buf.peaks.min.is_empty() {
                return;
            }

            let num_buckets = buf.peaks.min.len();
            let mid_y = h * 0.5;
            cr.set_source_rgb(0.20, 0.255, 0.333);
            for x in 0..width {
                let idx = (((x as f64) / w) * (num_buckets as f64)) as usize;
                let idx = idx.min(num_buckets - 1);
                let y1 = mid_y - (buf.peaks.max[idx] as f64) * mid_y * 0.9;
                let y2 = mid_y - (buf.peaks.min[idx] as f64) * mid_y * 0.9;
                cr.rectangle(x as f64, y1, 1.0, (y2 - y1).max(1.0));
            }
            let _ = cr.fill();

            for m in &inner.markers {
                let mx = (m.time / dur) * w;
                let c = rgba_from_hex(&m.color);
                cr.set_source_rgb(c.red() as f64, c.green() as f64, c.blue() as f64);
                cr.rectangle(mx - 1.0, 0.0, 2.0, h);
                let _ = cr.fill();
            }

            let zs = zoom_state.borrow();
            let vx = (zs.view_start / dur) * w;
            let vw = ((zs.visible_duration(dur) / dur) * w).max(4.0);
            cr.set_source_rgba(0.22, 0.74, 0.97, 0.18);
            cr.rectangle(vx, 0.0, vw, h);
            let _ = cr.fill();
            cr.set_source_rgb(0.22, 0.74, 0.97);
            cr.set_line_width(1.0);
            cr.rectangle(vx + 0.5, 0.5, (vw - 1.0).max(1.0), (h - 1.0).max(1.0));
            let _ = cr.stroke();

            let px = (inner.player.current_secs() / dur) * w;
            cr.set_source_rgb(0.97, 0.32, 0.29);
            cr.rectangle(px, 0.0, 1.5, h);
            let _ = cr.fill();
        });
    }

    // --- Main Waveform Draw ---
    {
        let session = session.clone();
        let zoom_state = zoom_state.clone();
        waveform_area.set_draw_func(move |_, cr, width, height| {
            let w = width as f64;
            let h = height as f64;
            cr.set_source_rgb(0.035, 0.051, 0.075);
            let _ = cr.paint();

            let inner = session.borrow();
            let Some(buf) = &inner.buffer else {
                cr.set_source_rgba(0.9, 0.93, 0.95, 0.55);
                cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
                cr.set_font_size(14.0);
                let msg = "Drop an audio file here (MP3, WAV, FLAC, OGG, M4A) or click Open Audio / Demo Audio";
                if let Ok(ext) = cr.text_extents(msg) {
                    cr.move_to((w - ext.width()) * 0.5, h * 0.5);
                    let _ = cr.show_text(msg);
                }
                return;
            };

            let dur = buf.duration_secs();
            if dur <= 0.0 {
                return;
            }

            let zs = zoom_state.borrow();
            let vis_dur = zs.visible_duration(dur);
            let view_start = zs.view_start;
            let view_end = view_start + vis_dur;

            let ruler_h = 22.0;
            let wave_top = ruler_h;
            let wave_h = (h - ruler_h).max(20.0);
            let mid_y = wave_top + wave_h * 0.5;

            // Ruler background
            cr.set_source_rgb(0.067, 0.086, 0.122);
            cr.rectangle(0.0, 0.0, w, ruler_h);
            let _ = cr.fill();

            cr.set_source_rgb(0.13, 0.15, 0.18);
            cr.set_line_width(1.0);
            cr.move_to(0.0, ruler_h);
            cr.line_to(w, ruler_h);
            let _ = cr.stroke();

            // Time ticks
            let target_ticks = (w / 95.0).floor().max(4.0);
            let raw_step = vis_dur / target_ticks;
            let nice_steps = [
                0.01, 0.02, 0.05, 0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0,
                300.0,
            ];
            let step = nice_steps
                .iter()
                .copied()
                .find(|&s| s >= raw_step)
                .unwrap_or(600.0);
            let first_tick = (view_start / step).ceil() * step;

            cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
            cr.set_font_size(10.0);
            let mut t = first_tick;
            while t <= view_end + 1e-9 {
                let x = ((t - view_start) / vis_dur) * w;
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.06);
                cr.move_to(x, ruler_h);
                cr.line_to(x, h);
                let _ = cr.stroke();

                cr.set_source_rgb(0.55, 0.58, 0.62);
                let lbl = if step < 1.0 {
                    format!("{t:.2}s")
                } else {
                    format_short_time(t)
                };
                cr.move_to(x + 4.0, 14.0);
                let _ = cr.show_text(&lbl);
                t += step;
            }

            // Center line
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.08);
            cr.move_to(0.0, mid_y);
            cr.line_to(w, mid_y);
            let _ = cr.stroke();

            // Waveform rendering
            let sr = buf.sample_rate as f64;
            let start_sample = (view_start * sr).floor().max(0.0) as usize;
            let end_sample = ((view_end * sr).ceil() as usize).min(buf.len_samples());
            let samples_per_px = ((end_sample.saturating_sub(start_sample)) as f64) / w.max(1.0);

            cr.set_source_rgb(0.22, 0.74, 0.97);
            if samples_per_px > 256.0 && !buf.peaks.min.is_empty() {
                let block_size = buf.peaks.block_size;
                let num_buckets = buf.peaks.min.len();
                for x in 0..width {
                    let s0 = (start_sample as f64) + (x as f64) * samples_per_px;
                    let s1 = s0 + samples_per_px;
                    let b0 = ((s0 / block_size as f64).floor() as usize).min(num_buckets - 1);
                    let b1 = ((s1 / block_size as f64).floor() as usize).min(num_buckets - 1);
                    let mut lo = 1.0_f32;
                    let mut hi = -1.0_f32;
                    for b in b0..=b1 {
                        lo = lo.min(buf.peaks.min[b]);
                        hi = hi.max(buf.peaks.max[b]);
                    }
                    let y1 = mid_y - (hi as f64) * (wave_h * 0.46);
                    let y2 = mid_y - (lo as f64) * (wave_h * 0.46);
                    cr.rectangle(x as f64, y1, 1.0, (y2 - y1).max(1.0));
                }
                let _ = cr.fill();
            } else if samples_per_px >= 1.0 {
                let stride = ((samples_per_px / 60.0).floor() as usize).max(1);
                for x in 0..width {
                    let s0 = (start_sample as f64 + (x as f64) * samples_per_px).floor() as usize;
                    let s1 = ((s0 as f64 + samples_per_px).ceil() as usize).min(end_sample);
                    let mut lo = 1.0_f32;
                    let mut hi = -1.0_f32;
                    let mut i = s0;
                    while i < s1 {
                        let v = (buf.left[i] + buf.right[i]) * 0.5;
                        lo = lo.min(v);
                        hi = hi.max(v);
                        i += stride;
                    }
                    if lo <= hi {
                        let y1 = mid_y - (hi as f64) * (wave_h * 0.46);
                        let y2 = mid_y - (lo as f64) * (wave_h * 0.46);
                        cr.rectangle(x as f64, y1, 1.0, (y2 - y1).max(1.0));
                    }
                }
                let _ = cr.fill();
            } else if end_sample > start_sample {
                cr.set_line_width(1.5);
                let span = (end_sample - start_sample) as f64;
                for i in start_sample..end_sample {
                    let x = ((i - start_sample) as f64 / span) * w;
                    let v = (buf.left[i] + buf.right[i]) * 0.5;
                    let y = mid_y - (v as f64) * (wave_h * 0.46);
                    if i == start_sample {
                        cr.move_to(x, y);
                    } else {
                        cr.line_to(x, y);
                    }
                }
                let _ = cr.stroke();
            }

            // Markers
            cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
            cr.set_font_size(11.0);
            for m in &inner.markers {
                if m.time < view_start || m.time > view_end {
                    continue;
                }
                let mx = ((m.time - view_start) / vis_dur) * w;
                let c = rgba_from_hex(&m.color);
                cr.set_source_rgb(c.red() as f64, c.green() as f64, c.blue() as f64);
                cr.set_line_width(if Some(m.id) == inner.selected_marker_id {
                    2.0
                } else {
                    1.0
                });
                cr.move_to(mx, ruler_h);
                cr.line_to(mx, h);
                let _ = cr.stroke();

                let label: String = if m.text.chars().count() > 26 {
                    let mut s: String = m.text.chars().take(25).collect();
                    s.push('…');
                    s
                } else {
                    m.text.clone()
                };
                let tw = cr
                    .text_extents(&label)
                    .map(|e| e.width() + 10.0)
                    .unwrap_or(60.0);
                cr.rectangle(mx, ruler_h + 2.0, tw, 18.0);
                let _ = cr.fill();

                cr.set_source_rgb(0.02, 0.06, 0.10);
                cr.move_to(mx + 5.0, ruler_h + 15.0);
                let _ = cr.show_text(&label);
            }

            // Playhead
            let cur = inner.player.current_secs();
            if cur >= view_start && cur <= view_end {
                let px = ((cur - view_start) / vis_dur) * w;
                cr.set_source_rgb(0.97, 0.32, 0.29);
                cr.set_line_width(2.0);
                cr.move_to(px, 0.0);
                cr.line_to(px, h);
                let _ = cr.stroke();

                cr.move_to(px - 6.0, 0.0);
                cr.line_to(px + 6.0, 0.0);
                cr.line_to(px, 8.0);
                cr.close_path();
                let _ = cr.fill();
            }
        });
    }

    // --- Minimap Interactions ---
    {
        let minimap_click = GestureClick::new();
        let session_c = session.clone();
        let zoom_c = zoom_state.clone();
        let mini_c = minimap_area.clone();
        let redraw_c = redraw_canvases.clone();
        minimap_click.connect_pressed(move |_, _, x, _| {
            let dur = session_c.duration_secs();
            let w = mini_c.width() as f64;
            if dur <= 0.0 || w <= 0.0 {
                return;
            }
            let ratio = (x / w).clamp(0.0, 1.0);
            let mut zs = zoom_c.borrow_mut();
            let vis = zs.visible_duration(dur);
            zs.view_start = (ratio * dur - vis * 0.5).clamp(0.0, (dur - vis).max(0.0));
            drop(zs);
            redraw_c();
        });
        minimap_area.add_controller(minimap_click);

        let minimap_drag = GestureDrag::new();
        let drag_start_x = Rc::new(Cell::new(0.0_f64));
        {
            let d_x = drag_start_x.clone();
            minimap_drag.connect_drag_begin(move |_, x, _| d_x.set(x));
        }
        {
            let session_d = session.clone();
            let zoom_d = zoom_state.clone();
            let mini_d = minimap_area.clone();
            let redraw_d = redraw_canvases.clone();
            minimap_drag.connect_drag_update(move |_, ox, _| {
                let dur = session_d.duration_secs();
                let w = mini_d.width() as f64;
                if dur <= 0.0 || w <= 0.0 {
                    return;
                }
                let ratio = ((drag_start_x.get() + ox) / w).clamp(0.0, 1.0);
                let mut zs = zoom_d.borrow_mut();
                let vis = zs.visible_duration(dur);
                zs.view_start = (ratio * dur - vis * 0.5).clamp(0.0, (dur - vis).max(0.0));
                drop(zs);
                redraw_d();
            });
        }
        minimap_area.add_controller(minimap_drag);
    }

    // --- Waveform Interactions (Motion, Scroll, Click/DblClick, Drag Pan) ---
    let last_cursor_x = Rc::new(Cell::new(0.0_f64));
    {
        let motion = EventControllerMotion::new();
        let cx = last_cursor_x.clone();
        motion.connect_motion(move |_, x, _| cx.set(x));
        waveform_area.add_controller(motion);
    }

    {
        let scroll = EventControllerScroll::new(EventControllerScrollFlags::BOTH_AXES);
        let session_s = session.clone();
        let zoom_s = zoom_state.clone();
        let wave_s = waveform_area.clone();
        let sync_s = sync_zoom_ui.clone();
        let redraw_s = redraw_canvases.clone();

        scroll.connect_scroll(move |ctrl, dx, dy| {
            let dur = session_s.duration_secs();
            let w = wave_s.width() as f64;
            if dur <= 0.0 || w <= 0.0 {
                return glib::Propagation::Proceed;
            }
            let shift = ctrl
                .current_event_state()
                .contains(gdk::ModifierType::SHIFT_MASK);
            if shift || dx.abs() > dy.abs() {
                let delta_px = if dx.abs() > dy.abs() { dx } else { dy } * 40.0;
                let mut zs = zoom_s.borrow_mut();
                let vis = zs.visible_duration(dur);
                let dt = (delta_px / w) * vis;
                zs.view_start = (zs.view_start + dt).clamp(0.0, (dur - vis).max(0.0));
            } else {
                let ratio = (last_cursor_x.get() / w).clamp(0.0, 1.0);
                let factor = if dy < 0.0 { 1.25 } else { 0.8 };
                let mut zs = zoom_s.borrow_mut();
                let new_z = zs.zoom * factor;
                zs.set_zoom(dur, new_z, ratio);
            }
            sync_s();
            redraw_s();
            glib::Propagation::Stop
        });
        waveform_area.add_controller(scroll);
    }

    {
        let click = GestureClick::new();
        click.set_button(0);
        let session_c = session.clone();
        let zoom_c = zoom_state.clone();
        let wave_c = waveform_area.clone();
        let color_c = quick_color_btn.clone();

        click.connect_pressed(move |gesture, n_press, x, _| {
            let dur = session_c.duration_secs();
            let w = wave_c.width() as f64;
            if dur <= 0.0 || w <= 0.0 {
                return;
            }
            let shift = gesture
                .current_event_state()
                .contains(gdk::ModifierType::SHIFT_MASK);
            let btn = gesture.current_button();
            if btn != 1 || shift {
                return;
            }

            let ratio = (x / w).clamp(0.0, 1.0);
            let t = {
                let zs = zoom_c.borrow();
                zs.view_start + ratio * zs.visible_duration(dur)
            };

            if n_press == 2 {
                let count = session_c.borrow().markers.len() + 1;
                let color = hex_from_rgba(&color_c.rgba());
                session_c.add_marker(t, format!("Marker {count}"), color);
            } else if n_press == 1 {
                session_c.seek_secs(t);
            }
        });
        waveform_area.add_controller(click);
    }

    {
        let drag = GestureDrag::new();
        drag.set_button(0);
        let is_panning = Rc::new(Cell::new(false));
        let pan_start_view = Rc::new(Cell::new(0.0_f64));

        {
            let panning = is_panning.clone();
            let psv = pan_start_view.clone();
            let zoom_b = zoom_state.clone();
            drag.connect_drag_begin(move |gesture, _, _| {
                let shift = gesture
                    .current_event_state()
                    .contains(gdk::ModifierType::SHIFT_MASK);
                let btn = gesture.current_button();
                if btn == 2 || (btn == 1 && shift) {
                    panning.set(true);
                    psv.set(zoom_b.borrow().view_start);
                } else {
                    panning.set(false);
                }
            });
        }
        {
            let panning = is_panning.clone();
            let psv = pan_start_view.clone();
            let session_u = session.clone();
            let zoom_u = zoom_state.clone();
            let wave_u = waveform_area.clone();
            let redraw_u = redraw_canvases.clone();
            drag.connect_drag_update(move |_, ox, _| {
                if !panning.get() {
                    return;
                }
                let dur = session_u.duration_secs();
                let w = wave_u.width() as f64;
                if dur <= 0.0 || w <= 0.0 {
                    return;
                }
                let mut zs = zoom_u.borrow_mut();
                let vis = zs.visible_duration(dur);
                let dt = (ox / w) * vis;
                zs.view_start = (psv.get() - dt).clamp(0.0, (dur - vis).max(0.0));
                drop(zs);
                redraw_u();
            });
        }
        {
            let panning = is_panning;
            drag.connect_drag_end(move |_, _, _| panning.set(false));
        }
        waveform_area.add_controller(drag);
    }

    // --- Zoom Controls ---
    {
        let session_z = session.clone();
        let zoom_z = zoom_state.clone();
        let sync_z = sync_zoom_ui.clone();
        let redraw_z = redraw_canvases.clone();
        let is_syncing = is_syncing_zoom;
        zoom_scale.connect_value_changed(move |scale| {
            if is_syncing.get() {
                return;
            }
            let dur = session_z.duration_secs();
            let mut zs = zoom_z.borrow_mut();
            zs.set_zoom(dur, scale.value(), 0.5);
            drop(zs);
            sync_z();
            redraw_z();
        });
    }
    {
        let session_z = session.clone();
        let zoom_z = zoom_state.clone();
        let sync_z = sync_zoom_ui.clone();
        let redraw_z = redraw_canvases.clone();
        zoom_in_btn.connect_clicked(move |_| {
            let dur = session_z.duration_secs();
            let mut zs = zoom_z.borrow_mut();
            let next = zs.zoom * 1.5;
            zs.set_zoom(dur, next, 0.5);
            drop(zs);
            sync_z();
            redraw_z();
        });
    }
    {
        let session_z = session.clone();
        let zoom_z = zoom_state.clone();
        let sync_z = sync_zoom_ui.clone();
        let redraw_z = redraw_canvases.clone();
        zoom_out_btn.connect_clicked(move |_| {
            let dur = session_z.duration_secs();
            let mut zs = zoom_z.borrow_mut();
            let next = zs.zoom / 1.5;
            zs.set_zoom(dur, next, 0.5);
            drop(zs);
            sync_z();
            redraw_z();
        });
    }
    {
        let session_z = session.clone();
        let zoom_z = zoom_state.clone();
        let sync_z = sync_zoom_ui.clone();
        let redraw_z = redraw_canvases.clone();
        zoom_fit_btn.connect_clicked(move |_| {
            let dur = session_z.duration_secs();
            zoom_z.borrow_mut().set_zoom(dur, 1.0, 0.5);
            sync_z();
            redraw_z();
        });
    }

    // --- Markers List Rebuild ---
    let rebuild_markers_list = {
        let session = session.clone();
        let markers_list = markers_list.clone();
        let search_entry = search_entry.clone();
        let markers_status_lbl = markers_status_lbl.clone();

        move || {
            while let Some(child) = markers_list.first_child() {
                markers_list.remove(&child);
            }

            let inner = session.borrow();
            let total_count = inner.markers.len();
            let query = search_entry.text().trim().to_ascii_lowercase();
            let selected_id = inner.selected_marker_id;

            let filtered: Vec<_> = inner
                .markers
                .iter()
                .filter(|m| {
                    query.is_empty()
                        || m.text.to_ascii_lowercase().contains(&query)
                        || format_time(m.time).contains(&query)
                })
                .cloned()
                .collect();
            drop(inner);

            markers_status_lbl.set_label(&format!("Markers ({total_count})"));

            if filtered.is_empty() {
                let empty_lbl = Label::builder()
                    .label(if total_count == 0 {
                        "No markers yet. Press [M] or double-click the waveform to add one."
                    } else {
                        "No markers match the filter."
                    })
                    .margin_top(18)
                    .margin_bottom(18)
                    .css_classes(["dim-label"])
                    .build();
                markers_list.append(&empty_lbl);
                return;
            }

            for (idx, m) in filtered.iter().enumerate() {
                let row_box = GtkBox::builder()
                    .orientation(Orientation::Horizontal)
                    .spacing(8)
                    .margin_top(6)
                    .margin_bottom(6)
                    .margin_start(8)
                    .margin_end(8)
                    .build();

                let idx_lbl = Label::builder()
                    .label(format!("{}", idx + 1))
                    .width_chars(3)
                    .css_classes(["mono-value", "dim-label"])
                    .build();

                let time_entry = Entry::builder()
                    .text(format_time(m.time))
                    .width_chars(10)
                    .css_classes(["mono-value"])
                    .tooltip_text("Edit timestamp (mm:ss.mmm) and press Enter")
                    .build();

                let color_btn = ColorButton::builder()
                    .rgba(&rgba_from_hex(&m.color))
                    .tooltip_text("Marker color")
                    .build();

                let text_entry = Entry::builder()
                    .text(&m.text)
                    .hexpand(true)
                    .build();

                let jump_btn = Button::builder()
                    .icon_name("media-playback-start-symbolic")
                    .tooltip_text("Jump playhead to this marker")
                    .build();
                let sync_btn = Button::builder()
                    .icon_name("document-revert-symbolic")
                    .tooltip_text("Set marker time to current playhead")
                    .build();
                let del_btn = Button::builder()
                    .icon_name("window-close-symbolic")
                    .css_classes(["destructive-action"])
                    .tooltip_text("Delete marker")
                    .build();

                row_box.append(&idx_lbl);
                row_box.append(&time_entry);
                row_box.append(&color_btn);
                row_box.append(&text_entry);
                row_box.append(&jump_btn);
                row_box.append(&sync_btn);
                row_box.append(&del_btn);

                let row = ListBoxRow::builder().child(&row_box).build();
                if Some(m.id) == selected_id {
                    row.add_css_class("marker-row-active");
                }
                markers_list.append(&row);

                let id = m.id;
                {
                    let s = session.clone();
                    jump_btn.connect_clicked(move |_| s.select_and_jump_marker(id));
                }
                {
                    let s = session.clone();
                    sync_btn.connect_clicked(move |_| s.sync_marker_to_playhead(id));
                }
                {
                    let s = session.clone();
                    del_btn.connect_clicked(move |_| s.delete_marker(id));
                }
                {
                    let s = session.clone();
                    time_entry.connect_activate(move |e| {
                        if let Some(secs) = parse_time_string(&e.text()) {
                            s.update_marker_time(id, secs);
                        }
                    });
                }
                {
                    let s = session.clone();
                    color_btn.connect_color_set(move |btn| {
                        s.update_marker_color(id, hex_from_rgba(&btn.rgba()));
                    });
                }
                {
                    let s = session.clone();
                    text_entry.connect_activate(move |e| {
                        s.update_marker_text(id, e.text().to_string());
                    });
                }
            }
        }
    };

    // Initial empty list state
    rebuild_markers_list();

    // --- Markers Toolbar Actions ---
    {
        let session = session.clone();
        let quick_text = quick_text_entry.clone();
        let quick_color = quick_color_btn.clone();
        add_marker_btn.connect_clicked(move |_| {
            let cur = session.current_secs();
            let txt = quick_text.text().to_string();
            let col = hex_from_rgba(&quick_color.rgba());
            session.add_marker(cur, txt, col);
            quick_text.set_text("");
        });
    }
    {
        let rebuild = rebuild_markers_list.clone();
        search_entry.connect_changed(move |_| rebuild());
    }
    {
        let session = session.clone();
        clear_btn.connect_clicked(move |_| session.clear_markers());
    }
    {
        let window = window.clone();
        let session = session.clone();
        let status_lbl = markers_status_lbl.clone();
        import_btn.connect_clicked(move |_| {
            let s = session.clone();
            let st = status_lbl.clone();
            open_file_dialog(
                &window,
                "Import Markers (JSON or SRT)",
                "Marker Files (*.json, *.srt)",
                &["*.json", "*.srt"],
                move |path| {
                    st.set_label("Importing markers...");
                    let st_done = st.clone();
                    s.import_markers_from_file_async(path, move |res| match res {
                        Ok(n) => st_done.set_label(&format!("Imported {n} markers")),
                        Err(e) => st_done.set_label(&format!("Import error: {e}")),
                    });
                },
            );
        });
    }

    // Export buttons
    {
        let window = window.clone();
        let session = session.clone();
        let status_lbl = markers_status_lbl.clone();
        exp_json_btn.connect_clicked(move |_| {
            let name = session.borrow().metadata.file_name.clone();
            let base = if name.is_empty() { "audio" } else { &name };
            let s = session.clone();
            let st = status_lbl.clone();
            save_file_dialog(
                &window,
                "Export Markers JSON",
                &format!("{base}_markers.json"),
                move |path| {
                    st.set_label("Exporting JSON...");
                    let st_done = st.clone();
                    s.export_project_json_async(path, move |res| match res {
                        Ok(p) => st_done.set_label(&format!("Exported {}", p.display())),
                        Err(e) => st_done.set_label(&format!("Export error: {e}")),
                    });
                },
            );
        });
    }
    {
        let window = window.clone();
        let session = session.clone();
        let status_lbl = markers_status_lbl.clone();
        exp_srt_btn.connect_clicked(move |_| {
            let name = session.borrow().metadata.file_name.clone();
            let base = if name.is_empty() { "audio" } else { &name };
            let s = session.clone();
            let st = status_lbl.clone();
            save_file_dialog(
                &window,
                "Export Markers SRT",
                &format!("{base}.srt"),
                move |path| {
                    st.set_label("Exporting SRT...");
                    let dur = s.duration_secs();
                    let markers = s.borrow().markers.clone();
                    let st_done = st.clone();
                    crate::bg::run_task(
                        move || {
                            let txt = export_srt(&markers, dur);
                            std::fs::write(&path, txt).map_err(|e| format!("Save error: {e}"))?;
                            Ok(path)
                        },
                        move |res| match res {
                            Ok(p) => st_done.set_label(&format!("Exported {}", p.display())),
                            Err(e) => st_done.set_label(&e),
                        },
                    );
                },
            );
        });
    }
    {
        let window = window.clone();
        let session = session.clone();
        let status_lbl = markers_status_lbl.clone();
        exp_lrc_btn.connect_clicked(move |_| {
            let name = session.borrow().metadata.file_name.clone();
            let base = if name.is_empty() { "audio" } else { &name };
            let s = session.clone();
            let st = status_lbl.clone();
            save_file_dialog(
                &window,
                "Export Markers LRC",
                &format!("{base}.lrc"),
                move |path| {
                    st.set_label("Exporting LRC...");
                    let markers = s.borrow().markers.clone();
                    let st_done = st.clone();
                    crate::bg::run_task(
                        move || {
                            let txt = export_lrc(&markers);
                            std::fs::write(&path, txt).map_err(|e| format!("Save error: {e}"))?;
                            Ok(path)
                        },
                        move |res| match res {
                            Ok(p) => st_done.set_label(&format!("Exported {}", p.display())),
                            Err(e) => st_done.set_label(&e),
                        },
                    );
                },
            );
        });
    }
    {
        let window = window.clone();
        let session = session.clone();
        let status_lbl = markers_status_lbl.clone();
        exp_csv_btn.connect_clicked(move |_| {
            let name = session.borrow().metadata.file_name.clone();
            let base = if name.is_empty() { "audio" } else { &name };
            let s = session.clone();
            let st = status_lbl.clone();
            save_file_dialog(
                &window,
                "Export Markers CSV",
                &format!("{base}_markers.csv"),
                move |path| {
                    st.set_label("Exporting CSV...");
                    let markers = s.borrow().markers.clone();
                    let st_done = st.clone();
                    crate::bg::run_task(
                        move || {
                            let txt = export_csv(&markers);
                            std::fs::write(&path, txt).map_err(|e| format!("Save error: {e}"))?;
                            Ok(path)
                        },
                        move |res| match res {
                            Ok(p) => st_done.set_label(&format!("Exported {}", p.display())),
                            Err(e) => st_done.set_label(&e),
                        },
                    );
                },
            );
        });
    }

    // --- Session Subscriptions ---
    {
        let session_ref = session.clone();
        let zoom_state = zoom_state.clone();
        let sync_zoom_ui = sync_zoom_ui.clone();
        let redraw_canvases = redraw_canvases.clone();
        let rebuild_markers = rebuild_markers_list;
        let zoom_out_btn = zoom_out_btn;
        let zoom_in_btn = zoom_in_btn;
        let zoom_fit_btn = zoom_fit_btn;
        let zoom_scale = zoom_scale;
        let add_marker_btn = add_marker_btn;

        session.subscribe(move |ev| match ev {
            SessionEvent::TrackLoaded => {
                *zoom_state.borrow_mut() = ZoomState::new();
                sync_zoom_ui();
                let ready = session_ref.borrow().buffer.is_some();
                zoom_out_btn.set_sensitive(ready);
                zoom_in_btn.set_sensitive(ready);
                zoom_fit_btn.set_sensitive(ready);
                zoom_scale.set_sensitive(ready);
                add_marker_btn.set_sensitive(ready);
                redraw_canvases();
            }
            SessionEvent::MarkersChanged => {
                rebuild_markers();
                redraw_canvases();
            }
            SessionEvent::TransportChanged => {
                let dur = session_ref.duration_secs();
                let cur = session_ref.current_secs();
                zoom_state.borrow_mut().ensure_time_in_view(dur, cur);
                redraw_canvases();
            }
            _ => {}
        });
    }

    let refresh_playhead_fn: Rc<dyn Fn()> = {
        let session = session.clone();
        let redraw_canvases = redraw_canvases;
        Rc::new(move || {
            let dur = session.duration_secs();
            let cur = session.current_secs();
            zoom_state.borrow_mut().auto_follow(dur, cur);
            redraw_canvases();
        })
    };

    WaveformMarkersHandle {
        widget: root,
        refresh_playhead_fn,
    }
}
