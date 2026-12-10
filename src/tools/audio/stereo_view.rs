use std::cell::Cell;
use std::f64::consts::PI;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{Box as GtkBox, DrawingArea, Label, Orientation, Paned};

use crate::audio::dsp::compute_stereo_metrics;
use crate::audio::session::AudioSession;

#[derive(Clone)]
pub struct StereoViewHandle {
    pub widget: GtkBox,
    refresh_fn: Rc<dyn Fn()>,
}

impl StereoViewHandle {
    pub fn refresh(&self) {
        (self.refresh_fn)();
    }
}

pub fn build_stereo_view(session: &AudioSession) -> StereoViewHandle {
    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .hexpand(true)
        .vexpand(true)
        .build();

    let corr_val = Rc::new(Cell::new(1.0_f64));

    // --- Left: Vectorscope & Phase Correlation ---
    let vec_panel = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(8)
        .width_request(300)
        .css_classes(["panel-card"])
        .build();

    let vec_hdr = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .build();
    let vec_title = Label::builder()
        .label("Vectorscope (L/R Field)")
        .xalign(0.0)
        .hexpand(true)
        .css_classes(["dim-label", "caption-heading"])
        .build();
    let corr_lbl = Label::builder()
        .label("Corr: +1.00")
        .css_classes(["mono-value"])
        .build();
    vec_hdr.append(&vec_title);
    vec_hdr.append(&corr_lbl);

    let vec_area = DrawingArea::builder()
        .hexpand(true)
        .vexpand(true)
        .css_classes(["canvas-frame"])
        .build();

    let phase_legend = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .build();
    let l_out = Label::builder()
        .label("-1 (Out)")
        .xalign(0.0)
        .hexpand(true)
        .css_classes(["dim-label"])
        .build();
    let l_wide = Label::builder()
        .label("0 (Wide)")
        .xalign(0.5)
        .hexpand(true)
        .css_classes(["dim-label"])
        .build();
    let l_in = Label::builder()
        .label("+1 (Mono)")
        .xalign(1.0)
        .hexpand(true)
        .css_classes(["dim-label"])
        .build();
    phase_legend.append(&l_out);
    phase_legend.append(&l_wide);
    phase_legend.append(&l_in);

    let phase_bar = DrawingArea::builder()
        .height_request(12)
        .hexpand(true)
        .css_classes(["canvas-frame"])
        .build();

    vec_panel.append(&vec_hdr);
    vec_panel.append(&vec_area);
    vec_panel.append(&phase_legend);
    vec_panel.append(&phase_bar);

    // --- Right: Oscilloscope ---
    let scope_panel = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(8)
        .hexpand(true)
        .css_classes(["panel-card"])
        .build();

    let scope_hdr = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .build();
    let scope_title = Label::builder()
        .label("Oscilloscope (Live Waveform)")
        .xalign(0.0)
        .hexpand(true)
        .css_classes(["dim-label", "caption-heading"])
        .build();
    let scope_sub = Label::builder()
        .label("Cyan: L  |  Purple: R")
        .css_classes(["dim-label"])
        .build();
    scope_hdr.append(&scope_title);
    scope_hdr.append(&scope_sub);

    let scope_area = DrawingArea::builder()
        .hexpand(true)
        .vexpand(true)
        .css_classes(["canvas-frame"])
        .build();

    scope_panel.append(&scope_hdr);
    scope_panel.append(&scope_area);

    let paned = Paned::builder()
        .orientation(Orientation::Horizontal)
        .start_child(&vec_panel)
        .end_child(&scope_panel)
        .position(320)
        .resize_start_child(false)
        .resize_end_child(true)
        .hexpand(true)
        .vexpand(true)
        .build();
    root.append(&paned);

    // Vectorscope draw
    {
        let session = session.clone();
        vec_area.set_draw_func(move |_, cr, width, height| {
            let w = width as f64;
            let h = height as f64;
            cr.set_source_rgb(0.031, 0.043, 0.063);
            let _ = cr.paint();

            let cx = w * 0.5;
            let cy = h * 0.5;
            let rad = cx.min(cy) * 0.88;

            cr.set_source_rgba(1.0, 1.0, 1.0, 0.08);
            cr.set_line_width(1.0);
            cr.arc(cx, cy, rad, 0.0, 2.0 * PI);
            let _ = cr.stroke();
            cr.move_to(cx - rad, cy);
            cr.line_to(cx + rad, cy);
            cr.move_to(cx, cy - rad);
            cr.line_to(cx, cy + rad);
            let _ = cr.stroke();

            let inner = session.borrow();
            let Some(buf) = &inner.buffer else {
                return;
            };
            let pos = inner.player.current_sample();
            let start = pos.saturating_sub(1024);
            let end = (start + 2048).min(buf.len_samples());

            cr.set_source_rgba(0.22, 0.74, 0.97, 0.55);
            let mut i = start;
            while i < end {
                let l = buf.left[i] as f64;
                let r = buf.right[i] as f64;
                let x = (l - r) * 0.707 * rad;
                let y = (l + r) * 0.707 * rad;
                cr.rectangle(cx + x, cy - y, 1.5, 1.5);
                i += 2;
            }
            let _ = cr.fill();
        });
    }

    // Phase bar draw
    {
        let corr_c = corr_val.clone();
        phase_bar.set_draw_func(move |_, cr, w, h| {
            let wf = w as f64;
            let hf = h as f64;
            cr.set_source_rgb(0.031, 0.043, 0.063);
            let _ = cr.paint();

            let pos = ((corr_c.get() + 1.0) * 0.5).clamp(0.0, 1.0) * wf;
            cr.set_source_rgb(0.22, 0.74, 0.97);
            cr.rectangle((pos - 3.0).clamp(0.0, (wf - 6.0).max(0.0)), 0.0, 6.0, hf);
            let _ = cr.fill();
        });
    }

    // Oscilloscope draw
    {
        let session = session.clone();
        scope_area.set_draw_func(move |_, cr, width, height| {
            let w = width as f64;
            let h = height as f64;
            cr.set_source_rgb(0.031, 0.043, 0.063);
            let _ = cr.paint();

            cr.set_source_rgba(1.0, 1.0, 1.0, 0.07);
            cr.set_line_width(1.0);
            cr.move_to(0.0, h * 0.5);
            cr.line_to(w, h * 0.5);
            let _ = cr.stroke();

            let inner = session.borrow();
            let Some(buf) = &inner.buffer else {
                return;
            };
            let pos = inner.player.current_sample();
            let start = pos.saturating_sub(1024);
            let window_len = 2048.min(buf.len_samples().saturating_sub(start));
            if window_len < 4 {
                return;
            }

            let (_, trig) = compute_stereo_metrics(&buf.left, &buf.right, start, window_len);
            let draw_len = 512.min(buf.len_samples().saturating_sub(trig));
            if draw_len < 2 {
                return;
            }

            let draw_chan = |samples: &[f32], r: f64, g: f64, b: f64, a: f64| {
                cr.set_source_rgba(r, g, b, a);
                cr.set_line_width(1.5);
                cr.new_path();
                for i in 0..draw_len {
                    let x = (i as f64 / ((draw_len - 1) as f64)) * w;
                    let y = h * 0.5 - (samples[trig + i] as f64) * (h * 0.44);
                    if i == 0 {
                        cr.move_to(x, y);
                    } else {
                        cr.line_to(x, y);
                    }
                }
                let _ = cr.stroke();
            };

            draw_chan(&buf.left, 0.22, 0.74, 0.97, 1.0);
            draw_chan(&buf.right, 0.64, 0.44, 0.97, 0.78);
        });
    }

    let refresh_fn: Rc<dyn Fn()> = {
        let session = session.clone();
        let corr_lbl = corr_lbl;
        let vec_area = vec_area;
        let phase_bar = phase_bar;
        let scope_area = scope_area;

        Rc::new(move || {
            let corr = {
                let inner = session.borrow();
                let Some(buf) = &inner.buffer else {
                    return;
                };
                let pos = inner.player.current_sample();
                let start = pos.saturating_sub(1024);
                let len = 2048.min(buf.len_samples().saturating_sub(start));
                compute_stereo_metrics(&buf.left, &buf.right, start, len).0
            };

            corr_val.set(corr);
            let sign = if corr >= 0.0 { "+" } else { "" };
            corr_lbl.set_label(&format!("Corr: {sign}{corr:.2}"));
            corr_lbl.remove_css_class("kpi-value-good");
            corr_lbl.remove_css_class("kpi-value-bad");
            corr_lbl.remove_css_class("target-loud");
            if corr < 0.0 {
                corr_lbl.add_css_class("kpi-value-bad");
            } else if corr < 0.25 {
                corr_lbl.add_css_class("target-loud");
            } else {
                corr_lbl.add_css_class("kpi-value-good");
            }

            vec_area.queue_draw();
            phase_bar.queue_draw();
            scope_area.queue_draw();
        })
    };

    StereoViewHandle {
        widget: root,
        refresh_fn,
    }
}
