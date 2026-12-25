use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::cairo;
use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    Box as GtkBox, Button, DrawingArea, DropDown, EventControllerMotion, EventControllerScroll,
    EventControllerScrollFlags, GestureClick, GestureDrag, Label, Orientation, Paned, Scale,
};

use crate::audio::dsp::{SpectrumAnalyzer, SpectrumFrame, compute_full_track_spectrogram};
use crate::audio::markers::format_short_time;
use crate::audio::session::{AudioSession, SessionEvent};
use crate::bg;

#[derive(Clone)]
pub struct SpectrumViewHandle {
    pub widget: GtkBox,
    refresh_fn: Rc<dyn Fn(bool)>,
}

impl SpectrumViewHandle {
    pub fn refresh(&self, is_playing: bool) {
        (self.refresh_fn)(is_playing);
    }
}

fn build_spectrogram_surface(w: u32, h: u32, bgra: &[u8]) -> Option<cairo::ImageSurface> {
    if w == 0 || h == 0 {
        return None;
    }
    let mut surf = cairo::ImageSurface::create(cairo::Format::ARgb32, w as i32, h as i32).ok()?;
    let stride = surf.stride() as usize;
    let row_bytes = (w as usize) * 4;
    if let Ok(mut data) = surf.data() {
        for y in 0..(h as usize) {
            let src_start = y * row_bytes;
            let dst_start = y * stride;
            if src_start + row_bytes <= bgra.len() && dst_start + row_bytes <= data.len() {
                data[dst_start..dst_start + row_bytes]
                    .copy_from_slice(&bgra[src_start..src_start + row_bytes]);
            }
        }
    }
    Some(surf)
}

pub fn build_spectrum_view(session: &AudioSession) -> SpectrumViewHandle {
    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .hexpand(true)
        .vexpand(true)
        .build();

    // Controls bar
    let ctrl_bar = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(12)
        .build();

    let fft_lbl = Label::builder()
        .label("FFT Size:")
        .css_classes(["dim-label"])
        .build();
    let fft_options = ["1024", "2048", "4096", "8192"];
    let fft_values = [1024usize, 2048, 4096, 8192];
    let fft_dropdown = DropDown::from_strings(&fft_options);
    fft_dropdown.set_selected(1);

    let smooth_lbl = Label::builder()
        .label("Smoothing:")
        .css_classes(["dim-label"])
        .build();
    let smooth_scale = Scale::with_range(Orientation::Horizontal, 0.0, 0.95, 0.05);
    smooth_scale.set_value(0.75);
    smooth_scale.set_width_request(110);
    smooth_scale.set_draw_value(false);

    let spacer = GtkBox::builder().hexpand(true).build();

    let reset_peak_btn = Button::builder()
        .label("Reset Peak Hold")
        .icon_name("view-refresh-symbolic")
        .build();

    ctrl_bar.append(&fft_lbl);
    ctrl_bar.append(&fft_dropdown);
    ctrl_bar.append(&smooth_lbl);
    ctrl_bar.append(&smooth_scale);
    ctrl_bar.append(&spacer);
    ctrl_bar.append(&reset_peak_btn);

    // Row 1: Spectrum panel
    let spec_panel = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(8)
        .css_classes(["panel-card"])
        .build();
    let spec_hdr = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .build();
    let spec_title = Label::builder()
        .label("FFT Frequency Spectrum (20 Hz – 20 kHz)")
        .xalign(0.0)
        .hexpand(true)
        .css_classes(["dim-label", "caption-heading"])
        .build();
    let peak_readout = Label::builder()
        .label("Peak: -- Hz")
        .css_classes(["mono-value"])
        .build();
    spec_hdr.append(&spec_title);
    spec_hdr.append(&peak_readout);

    let spectrum_area = DrawingArea::builder()
        .hexpand(true)
        .vexpand(true)
        .css_classes(["canvas-frame"])
        .build();
    spec_panel.append(&spec_hdr);
    spec_panel.append(&spectrum_area);

    // Row 2: Full-Track Zoomable Spectrogram panel
    let gram_panel = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(8)
        .css_classes(["panel-card"])
        .build();
    let gram_hdr = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();
    let gram_title = Label::builder()
        .label("Full-Track Spectrogram (20 Hz – 20 kHz)")
        .xalign(0.0)
        .css_classes(["dim-label", "caption-heading"])
        .build();
    let gram_status_lbl = Label::builder()
        .label("Load an audio file")
        .xalign(1.0)
        .hexpand(true)
        .css_classes(["dim-label"])
        .build();

    let zoom_out_btn = Button::builder()
        .icon_name("zoom-out-symbolic")
        .sensitive(false)
        .tooltip_text("Zoom out")
        .build();
    let zoom_in_btn = Button::builder()
        .icon_name("zoom-in-symbolic")
        .sensitive(false)
        .tooltip_text("Zoom in")
        .build();
    let zoom_fit_btn = Button::builder()
        .label("Fit")
        .sensitive(false)
        .tooltip_text("Reset spectrogram zoom")
        .build();
    let zoom_lbl = Label::builder()
        .label("1.0x")
        .width_chars(5)
        .css_classes(["mono-value", "dim-label"])
        .build();

    gram_hdr.append(&gram_title);
    gram_hdr.append(&gram_status_lbl);
    gram_hdr.append(&zoom_out_btn);
    gram_hdr.append(&zoom_in_btn);
    gram_hdr.append(&zoom_fit_btn);
    gram_hdr.append(&zoom_lbl);

    let spectrogram_area = DrawingArea::builder()
        .hexpand(true)
        .vexpand(true)
        .css_classes(["canvas-frame"])
        .build();
    gram_panel.append(&gram_hdr);
    gram_panel.append(&spectrogram_area);

    // Stack both panels vertically as rows
    let split = Paned::builder()
        .orientation(Orientation::Vertical)
        .start_child(&spec_panel)
        .end_child(&gram_panel)
        .position(220)
        .hexpand(true)
        .vexpand(true)
        .resize_start_child(true)
        .resize_end_child(true)
        .build();

    root.append(&ctrl_bar);
    root.append(&split);

    let analyzer = Rc::new(RefCell::new(SpectrumAnalyzer::new(2048)));
    let fft_size = Rc::new(Cell::new(2048usize));
    let smoothing = Rc::new(Cell::new(0.75_f32));
    let last_frame: Rc<RefCell<Option<SpectrumFrame>>> = Rc::new(RefCell::new(None));

    let spec_surface: Rc<RefCell<Option<cairo::ImageSurface>>> = Rc::new(RefCell::new(None));
    let spec_gen = Rc::new(Cell::new(0_u64));
    let spec_zoom = Rc::new(Cell::new(1.0_f64));
    let spec_view_start = Rc::new(Cell::new(0.0_f64));

    let set_spec_zoom = {
        let session = session.clone();
        let spec_zoom = spec_zoom.clone();
        let spec_view_start = spec_view_start.clone();
        let zoom_lbl = zoom_lbl.clone();
        let spectrogram_area = spectrogram_area.clone();

        move |new_zoom: f64, anchor_ratio: f64| {
            let dur = session.duration_secs();
            if dur <= 0.0 {
                return;
            }
            let clamped = new_zoom.clamp(1.0, 50.0);
            let old_vis = dur / spec_zoom.get().max(1.0);
            let anchor_time = spec_view_start.get() + old_vis * anchor_ratio.clamp(0.0, 1.0);
            spec_zoom.set(clamped);
            let new_vis = dur / clamped;
            let new_start = (anchor_time - new_vis * anchor_ratio.clamp(0.0, 1.0))
                .clamp(0.0, (dur - new_vis).max(0.0));
            spec_view_start.set(new_start);
            zoom_lbl.set_label(&format!("{clamped:.1}x"));
            spectrogram_area.queue_draw();
        }
    };

    // Background full-track spectrogram builder
    let rebuild_spectrogram = {
        let session = session.clone();
        let fft_size = fft_size.clone();
        let spec_surface = spec_surface.clone();
        let spec_gen = spec_gen.clone();
        let gram_status_lbl = gram_status_lbl;
        let spectrogram_area = spectrogram_area.clone();

        move || {
            let buf_opt = session.borrow().buffer.clone();
            let Some(buf) = buf_opt else {
                *spec_surface.borrow_mut() = None;
                gram_status_lbl.set_label("Load an audio file");
                spectrogram_area.queue_draw();
                return;
            };

            let next_gen = spec_gen.get().wrapping_add(1);
            spec_gen.set(next_gen);
            gram_status_lbl.set_label("Computing full-track spectrogram...");

            let sz = fft_size.get();
            let s_gen = spec_gen.clone();
            let s_surf = spec_surface.clone();
            let st_lbl = gram_status_lbl.clone();
            let area = spectrogram_area.clone();

            bg::run_task(
                move || {
                    Ok(compute_full_track_spectrogram(
                        &buf.left,
                        &buf.right,
                        buf.sample_rate,
                        sz,
                        4096,
                        256,
                    ))
                },
                move |res| {
                    if s_gen.get() != next_gen {
                        return;
                    }
                    match res {
                        Ok(img) => {
                            *s_surf.borrow_mut() =
                                build_spectrogram_surface(img.width, img.height, &img.bgra);
                            st_lbl.set_label("Scroll: zoom • Shift+Drag: pan • Click: seek");
                            area.queue_draw();
                        }
                        Err(err) => {
                            st_lbl.set_label(&format!("Spectrogram error: {err}"));
                        }
                    }
                },
            );
        }
    };

    // Controls events
    {
        let fft_size = fft_size.clone();
        let analyzer = analyzer.clone();
        let rebuild = rebuild_spectrogram.clone();
        fft_dropdown.connect_selected_notify(move |dd| {
            if let Some(&sz) = fft_values.get(dd.selected() as usize) {
                fft_size.set(sz);
                analyzer.borrow_mut().reset_peak_hold();
                rebuild();
            }
        });
    }
    {
        let smoothing = smoothing.clone();
        smooth_scale.connect_value_changed(move |s| {
            smoothing.set(s.value() as f32);
        });
    }
    {
        let analyzer = analyzer.clone();
        let spectrum_area = spectrum_area.clone();
        reset_peak_btn.connect_clicked(move |_| {
            analyzer.borrow_mut().reset_peak_hold();
            spectrum_area.queue_draw();
        });
    }

    // Zoom button actions
    {
        let set_z = set_spec_zoom.clone();
        let z_ref = spec_zoom.clone();
        zoom_in_btn.connect_clicked(move |_| set_z(z_ref.get() * 1.5, 0.5));
    }
    {
        let set_z = set_spec_zoom.clone();
        let z_ref = spec_zoom.clone();
        zoom_out_btn.connect_clicked(move |_| set_z(z_ref.get() / 1.5, 0.5));
    }
    {
        let set_z = set_spec_zoom.clone();
        zoom_fit_btn.connect_clicked(move |_| set_z(1.0, 0.5));
    }

    // Spectrogram interactions (Motion, Scroll zoom/pan, Drag pan, Click seek)
    let last_cursor_x = Rc::new(Cell::new(0.0_f64));
    {
        let motion = EventControllerMotion::new();
        let cx = last_cursor_x.clone();
        motion.connect_motion(move |_, x, _| cx.set(x));
        spectrogram_area.add_controller(motion);
    }

    {
        let scroll = EventControllerScroll::new(EventControllerScrollFlags::BOTH_AXES);
        let session_s = session.clone();
        let area_s = spectrogram_area.clone();
        let zoom_s = spec_zoom.clone();
        let view_s = spec_view_start.clone();
        let set_z = set_spec_zoom;

        scroll.connect_scroll(move |ctrl, dx, dy| {
            let dur = session_s.duration_secs();
            let w = area_s.width() as f64;
            if dur <= 0.0 || w <= 0.0 {
                return glib::Propagation::Proceed;
            }
            let shift = ctrl
                .current_event_state()
                .contains(gdk::ModifierType::SHIFT_MASK);
            if shift || dx.abs() > dy.abs() {
                let delta_px = if dx.abs() > dy.abs() { dx } else { dy } * 40.0;
                let vis = dur / zoom_s.get().max(1.0);
                let dt = (delta_px / w) * vis;
                view_s.set((view_s.get() + dt).clamp(0.0, (dur - vis).max(0.0)));
                area_s.queue_draw();
            } else {
                let ratio = (last_cursor_x.get() / w).clamp(0.0, 1.0);
                let factor = if dy < 0.0 { 1.25 } else { 0.8 };
                set_z(zoom_s.get() * factor, ratio);
            }
            glib::Propagation::Stop
        });
        spectrogram_area.add_controller(scroll);
    }

    {
        let click = GestureClick::new();
        click.set_button(0);
        let session_c = session.clone();
        let area_c = spectrogram_area.clone();
        let zoom_c = spec_zoom.clone();
        let view_c = spec_view_start.clone();

        click.connect_pressed(move |gesture, n_press, x, _| {
            if n_press != 1 || gesture.current_button() != 1 {
                return;
            }
            if gesture
                .current_event_state()
                .contains(gdk::ModifierType::SHIFT_MASK)
            {
                return;
            }
            let dur = session_c.duration_secs();
            let w = area_c.width() as f64;
            if dur <= 0.0 || w <= 0.0 {
                return;
            }
            let ratio = (x / w).clamp(0.0, 1.0);
            let vis = dur / zoom_c.get().max(1.0);
            let t = view_c.get() + ratio * vis;
            session_c.seek_secs(t);
            area_c.queue_draw();
        });
        spectrogram_area.add_controller(click);
    }

    {
        let drag = GestureDrag::new();
        drag.set_button(0);
        let is_panning = Rc::new(Cell::new(false));
        let pan_start_view = Rc::new(Cell::new(0.0_f64));

        {
            let panning = is_panning.clone();
            let psv = pan_start_view.clone();
            let view_b = spec_view_start.clone();
            drag.connect_drag_begin(move |gesture, _, _| {
                let shift = gesture
                    .current_event_state()
                    .contains(gdk::ModifierType::SHIFT_MASK);
                let btn = gesture.current_button();
                if btn == 2 || (btn == 1 && shift) {
                    panning.set(true);
                    psv.set(view_b.get());
                } else {
                    panning.set(false);
                }
            });
        }
        {
            let panning = is_panning.clone();
            let psv = pan_start_view;
            let session_u = session.clone();
            let area_u = spectrogram_area.clone();
            let zoom_u = spec_zoom.clone();
            let view_u = spec_view_start.clone();
            drag.connect_drag_update(move |_, ox, _| {
                if !panning.get() {
                    return;
                }
                let dur = session_u.duration_secs();
                let w = area_u.width() as f64;
                if dur <= 0.0 || w <= 0.0 {
                    return;
                }
                let vis = dur / zoom_u.get().max(1.0);
                let dt = (ox / w) * vis;
                view_u.set((psv.get() - dt).clamp(0.0, (dur - vis).max(0.0)));
                area_u.queue_draw();
            });
        }
        {
            let panning = is_panning;
            drag.connect_drag_end(move |_, _, _| panning.set(false));
        }
        spectrogram_area.add_controller(drag);
    }

    // Spectrum draw
    {
        let session = session.clone();
        let last_frame = last_frame.clone();
        spectrum_area.set_draw_func(move |_, cr, width, height| {
            let w = width as f64;
            let h = height as f64;
            cr.set_source_rgb(0.031, 0.043, 0.063);
            let _ = cr.paint();

            let plot_h = (h - 18.0).max(10.0);

            // Logarithmic frequency grid
            let freqs: [f64; 10] = [
                30.0, 60.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
            ];
            cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
            cr.set_font_size(10.0);
            let log_range = (20000.0_f64 / 20.0).log10();

            for &f in &freqs {
                let x = ((f / 20.0).log10() / log_range) * w;
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.06);
                cr.set_line_width(1.0);
                cr.move_to(x, 0.0);
                cr.line_to(x, h - 16.0);
                let _ = cr.stroke();

                cr.set_source_rgb(0.43, 0.46, 0.51);
                let lbl = if f >= 1000.0 {
                    format!("{}k", (f / 1000.0) as u32)
                } else {
                    format!("{}", f as u32)
                };
                cr.move_to(x + 2.0, h - 4.0);
                let _ = cr.show_text(&lbl);
            }

            let frame_opt = last_frame.borrow();
            let Some(frame) = frame_opt.as_ref() else {
                return;
            };
            let sr = session
                .borrow()
                .buffer
                .as_ref()
                .map(|b| b.sample_rate)
                .unwrap_or(44_100) as f64;
            let nyquist = sr * 0.5;
            let bins = frame.magnitudes.len();
            if bins == 0 || nyquist <= 0.0 {
                return;
            }

            // Filled spectrum curve
            cr.new_path();
            cr.move_to(0.0, plot_h);
            for x in 0..width {
                let freq = 20.0 * (20000.0_f64 / 20.0).powf((x as f64) / w.max(1.0));
                let bin = (((freq / nyquist) * (bins as f64)).round() as usize).min(bins - 1);
                let val = frame.magnitudes[bin] as f64;
                let y = plot_h - val * plot_h;
                cr.line_to(x as f64, y);
            }
            cr.line_to(w, plot_h);
            cr.close_path();

            let grad = cairo::LinearGradient::new(0.0, 0.0, 0.0, plot_h);
            grad.add_color_stop_rgba(0.0, 0.22, 0.74, 0.97, 0.72);
            grad.add_color_stop_rgba(1.0, 0.22, 0.74, 0.97, 0.08);
            let _ = cr.set_source(&grad);
            let _ = cr.fill_preserve();

            cr.set_source_rgb(0.22, 0.74, 0.97);
            cr.set_line_width(1.5);
            let _ = cr.stroke();

            // Peak hold trace
            cr.new_path();
            for x in 0..width {
                let freq = 20.0 * (20000.0_f64 / 20.0).powf((x as f64) / w.max(1.0));
                let bin = (((freq / nyquist) * (bins as f64)).round() as usize).min(bins - 1);
                let val = frame.peak_hold[bin] as f64;
                let y = plot_h - val * plot_h;
                if x == 0 {
                    cr.move_to(x as f64, y);
                } else {
                    cr.line_to(x as f64, y);
                }
            }
            cr.set_source_rgba(0.97, 0.32, 0.29, 0.78);
            cr.set_line_width(1.0);
            let _ = cr.stroke();
        });
    }

    // Full-Track Zoomable Spectrogram draw
    {
        let session = session.clone();
        let spec_surface = spec_surface.clone();
        let spec_zoom = spec_zoom.clone();
        let spec_view_start = spec_view_start.clone();

        spectrogram_area.set_draw_func(move |_, cr, width, height| {
            let w = width as f64;
            let h = height as f64;
            cr.set_source_rgb(0.031, 0.043, 0.063);
            let _ = cr.paint();

            let dur = session.duration_secs();
            let surf_guard = spec_surface.borrow();
            let Some(surface) = surf_guard.as_ref() else {
                return;
            };
            if dur <= 0.0 || surface.width() <= 0 || surface.height() <= 0 {
                return;
            }

            let ruler_h = 18.0;
            let plot_h = (h - ruler_h).max(10.0);
            let vis_dur = dur / spec_zoom.get().max(1.0);
            let view_start = spec_view_start.get().clamp(0.0, (dur - vis_dur).max(0.0));
            let view_end = view_start + vis_dur;

            // Blit zoomed slice of precomputed full-track spectrogram surface
            let sw = surface.width() as f64;
            let sh = surface.height() as f64;
            let col_start = (view_start / dur) * sw;
            let col_span = ((vis_dur / dur) * sw).max(0.5);
            let scale_x = w / col_span;
            let scale_y = plot_h / sh;

            let _ = cr.save();
            cr.rectangle(0.0, ruler_h, w, plot_h);
            cr.clip();
            cr.translate(-col_start * scale_x, ruler_h);
            cr.scale(scale_x, scale_y);
            let _ = cr.set_source_surface(surface, 0.0, 0.0);
            let _ = cr.paint();
            let _ = cr.restore();

            // Time ruler
            cr.set_source_rgb(0.067, 0.086, 0.122);
            cr.rectangle(0.0, 0.0, w, ruler_h);
            let _ = cr.fill();
            cr.set_source_rgb(0.13, 0.15, 0.18);
            cr.set_line_width(1.0);
            cr.move_to(0.0, ruler_h);
            cr.line_to(w, ruler_h);
            let _ = cr.stroke();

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
                cr.move_to(x + 4.0, 12.0);
                let _ = cr.show_text(&lbl);
                t += step;
            }

            // Subtle frequency guide lines on left
            let log_range = (20_000.0_f64 / 20.0).log10();
            for (freq, lbl) in [(100.0_f64, "100Hz"), (1000.0, "1k"), (10000.0, "10k")] {
                let norm_y = (freq / 20.0).log10() / log_range;
                let y = ruler_h + (1.0 - norm_y) * plot_h;
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.12);
                cr.move_to(0.0, y);
                cr.line_to(w, y);
                let _ = cr.stroke();

                cr.set_source_rgba(0.9, 0.93, 0.96, 0.72);
                cr.move_to(4.0, y - 3.0);
                let _ = cr.show_text(lbl);
            }

            // Playhead
            let cur = session.borrow().player.current_secs();
            if cur >= view_start && cur <= view_end {
                let px = ((cur - view_start) / vis_dur) * w;
                cr.set_source_rgb(0.97, 0.32, 0.29);
                cr.set_line_width(2.0);
                cr.move_to(px, 0.0);
                cr.line_to(px, h);
                let _ = cr.stroke();
            }
        });
    }

    // Track load / transport events
    {
        let session_ref = session.clone();
        let analyzer = analyzer.clone();
        let last_frame = last_frame.clone();
        let peak_readout = peak_readout.clone();
        let spectrum_area = spectrum_area.clone();
        let spectrogram_area = spectrogram_area.clone();
        let spec_zoom = spec_zoom.clone();
        let spec_view_start = spec_view_start.clone();
        let zoom_lbl = zoom_lbl;
        let zoom_out_btn = zoom_out_btn;
        let zoom_in_btn = zoom_in_btn;
        let zoom_fit_btn = zoom_fit_btn;
        let rebuild = rebuild_spectrogram;

        session.subscribe(move |ev| match ev {
            SessionEvent::TrackLoaded => {
                analyzer.borrow_mut().reset_peak_hold();
                *last_frame.borrow_mut() = None;
                peak_readout.set_label("Peak: -- Hz");
                spec_zoom.set(1.0);
                spec_view_start.set(0.0);
                zoom_lbl.set_label("1.0x");
                let ready = session_ref.borrow().buffer.is_some();
                zoom_out_btn.set_sensitive(ready);
                zoom_in_btn.set_sensitive(ready);
                zoom_fit_btn.set_sensitive(ready);
                spectrum_area.queue_draw();
                rebuild();
            }
            SessionEvent::TransportChanged => {
                let dur = session_ref.duration_secs();
                let cur = session_ref.current_secs();
                if dur > 0.0 {
                    let vis = dur / spec_zoom.get().max(1.0);
                    let vs = spec_view_start.get();
                    if cur < vs || cur > vs + vis {
                        spec_view_start.set((cur - vis * 0.25).clamp(0.0, (dur - vis).max(0.0)));
                    }
                }
                spectrogram_area.queue_draw();
            }
            _ => {}
        });
    }

    let refresh_fn: Rc<dyn Fn(bool)> = {
        let session = session.clone();
        let peak_readout = peak_readout;
        let spectrum_area = spectrum_area;
        let spectrogram_area = spectrogram_area;

        Rc::new(move |is_playing: bool| {
            let (frame_opt, dur, cur) = {
                let inner = session.borrow();
                let Some(buf) = &inner.buffer else {
                    return;
                };
                let center = inner.player.current_sample();
                let frame = analyzer.borrow_mut().compute_frame(
                    &buf.left,
                    &buf.right,
                    center,
                    buf.sample_rate,
                    fft_size.get(),
                    smoothing.get(),
                );
                (Some(frame), buf.duration_secs(), inner.player.current_secs())
            };

            let Some(frame) = frame_opt else {
                return;
            };

            if let Some(hz) = frame.peak_hz {
                peak_readout.set_label(&format!("Peak: {hz} Hz"));
            } else {
                peak_readout.set_label("Peak: -- Hz");
            }

            *last_frame.borrow_mut() = Some(frame);
            spectrum_area.queue_draw();

            if is_playing {
                if dur > 0.0 && spec_zoom.get() > 1.0 {
                    let vis = dur / spec_zoom.get();
                    let vs = spec_view_start.get();
                    if cur > vs + vis * 0.92 || cur < vs {
                        spec_view_start.set((cur - vis * 0.15).clamp(0.0, (dur - vis).max(0.0)));
                    }
                }
                spectrogram_area.queue_draw();
            }
        })
    };

    SpectrumViewHandle {
        widget: root,
        refresh_fn,
    }
}
