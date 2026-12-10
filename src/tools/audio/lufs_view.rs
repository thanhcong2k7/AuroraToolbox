use std::cell::Cell;
use std::rc::Rc;

use gtk4::cairo;
use gtk4::prelude::*;
use gtk4::{Box as GtkBox, Button, DrawingArea, Grid, Label, Orientation, Paned};

use crate::audio::lufs::{RealtimeLevels, compute_realtime_levels};
use crate::audio::session::{AudioSession, SessionEvent};

#[derive(Clone)]
pub struct LufsViewHandle {
    pub widget: GtkBox,
    refresh_fn: Rc<dyn Fn()>,
}

impl LufsViewHandle {
    pub fn refresh(&self) {
        (self.refresh_fn)();
    }
}

fn build_meter_row(title: &str, init_text: &str) -> (GtkBox, DrawingArea, Label, Rc<Cell<f64>>) {
    let row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(10)
        .build();

    let lbl = Label::builder()
        .label(title)
        .xalign(0.0)
        .width_chars(17)
        .css_classes(["dim-label"])
        .build();

    let pct = Rc::new(Cell::new(0.0_f64));
    let bar = DrawingArea::builder()
        .height_request(14)
        .hexpand(true)
        .css_classes(["canvas-frame"])
        .build();

    {
        let pct_c = pct.clone();
        bar.set_draw_func(move |_, cr, w, h| {
            let wf = w as f64;
            let hf = h as f64;
            cr.set_source_rgb(0.031, 0.043, 0.063);
            let _ = cr.paint();

            let fill_w = (pct_c.get().clamp(0.0, 1.0)) * wf;
            if fill_w > 0.5 {
                let grad = cairo::LinearGradient::new(0.0, 0.0, wf, 0.0);
                grad.add_color_stop_rgb(0.0, 0.25, 0.73, 0.31);
                grad.add_color_stop_rgb(0.75, 0.82, 0.60, 0.13);
                grad.add_color_stop_rgb(0.95, 0.97, 0.32, 0.29);
                let _ = cr.set_source(&grad);
                cr.rectangle(0.0, 0.0, fill_w, hf);
                let _ = cr.fill();
            }
        });
    }

    let val_lbl = Label::builder()
        .label(init_text)
        .xalign(1.0)
        .width_chars(11)
        .css_classes(["mono-value"])
        .build();

    row.append(&lbl);
    row.append(&bar);
    row.append(&val_lbl);

    (row, bar, val_lbl, pct)
}

fn build_kpi_card(title: &str, subtitle: &str) -> (GtkBox, Label) {
    let card = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(3)
        .css_classes(["kpi-card"])
        .build();
    let t_lbl = Label::builder()
        .label(title)
        .xalign(0.0)
        .css_classes(["dim-label"])
        .build();
    let val_lbl = Label::builder()
        .label("--")
        .xalign(0.0)
        .css_classes(["kpi-value"])
        .build();
    let sub_lbl = Label::builder()
        .label(subtitle)
        .xalign(0.0)
        .css_classes(["dim-label"])
        .build();

    card.append(&t_lbl);
    card.append(&val_lbl);
    card.append(&sub_lbl);
    (card, val_lbl)
}

pub fn build_lufs_view(session: &AudioSession) -> LufsViewHandle {
    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .hexpand(true)
        .vexpand(true)
        .build();

    // --- Left Panel: ITU-R BS.1770-4 Full-Track KPIs ---
    let left_panel = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .width_request(330)
        .css_classes(["panel-card"])
        .build();

    let left_hdr = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();
    let left_title = Label::builder()
        .label("Full-Track Analysis (ITU-R BS.1770-4)")
        .xalign(0.0)
        .hexpand(true)
        .css_classes(["dim-label", "caption-heading"])
        .build();
    let reanalyze_btn = Button::builder()
        .label("Re-analyze")
        .sensitive(false)
        .css_classes(["suggested-action"])
        .build();
    left_hdr.append(&left_title);
    left_hdr.append(&reanalyze_btn);

    let kpi_grid = Grid::builder()
        .column_spacing(8)
        .row_spacing(8)
        .column_homogeneous(true)
        .build();

    let (c_int, val_int) = build_kpi_card("Integrated (LUFS)", "Overall loudness");
    let (c_tp, val_tp) = build_kpi_card("True Peak (dBTP)", "4x oversampled peak");
    let (c_st, val_st) = build_kpi_card("Short-Term Max", "3s window");
    let (c_mom, val_mom) = build_kpi_card("Momentary Max", "400ms window");
    let (c_lra, val_lra) = build_kpi_card("Loudness Range (LRA)", "Dynamic range (LU)");
    let (c_sp, val_sp) = build_kpi_card("Sample Peak (dBFS)", "Digital sample peak");

    kpi_grid.attach(&c_int, 0, 0, 1, 1);
    kpi_grid.attach(&c_tp, 1, 0, 1, 1);
    kpi_grid.attach(&c_st, 0, 1, 1, 1);
    kpi_grid.attach(&c_mom, 1, 1, 1, 1);
    kpi_grid.attach(&c_lra, 0, 2, 1, 1);
    kpi_grid.attach(&c_sp, 1, 2, 1, 1);

    let lufs_status = Label::builder()
        .label("Load an audio file to run ITU-R BS.1770-4 analysis.")
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();

    left_panel.append(&left_hdr);
    left_panel.append(&kpi_grid);
    left_panel.append(&lufs_status);

    // --- Right Panel: Real-time Meters & Streaming Targets ---
    let right_panel = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(16)
        .hexpand(true)
        .css_classes(["panel-card"])
        .build();

    let rt_hdr = Label::builder()
        .label("Real-Time Loudness & Peak Meters")
        .xalign(0.0)
        .css_classes(["dim-label", "caption-heading"])
        .build();

    let (row_mom, bar_mom, lbl_mom, pct_mom) = build_meter_row("Momentary (400ms)", "-∞ LUFS");
    let (row_st, bar_st, lbl_st, pct_st) = build_meter_row("Short-Term (3s)", "-∞ LUFS");
    let (row_l, bar_l, lbl_l, pct_l) = build_meter_row("Channel L (dBFS)", "-∞ dB");
    let (row_r, bar_r, lbl_r, pct_r) = build_meter_row("Channel R (dBFS)", "-∞ dB");

    let meters_box = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .build();
    meters_box.append(&rt_hdr);
    meters_box.append(&row_mom);
    meters_box.append(&row_st);
    meters_box.append(&row_l);
    meters_box.append(&row_r);

    let tgt_hdr = Label::builder()
        .label("Streaming & Broadcast Targets")
        .xalign(0.0)
        .css_classes(["dim-label", "caption-heading"])
        .build();

    let targets_grid = Grid::builder()
        .column_spacing(10)
        .row_spacing(10)
        .column_homogeneous(true)
        .build();

    let targets = [
        ("Spotify / YouTube", -14.0_f64),
        ("Apple Music", -16.0_f64),
        ("TikTok / Reels", -14.0_f64),
        ("Broadcast (EBU R128)", -23.0_f64),
    ];

    let mut target_labels: Vec<(f64, Label)> = Vec::new();
    for (idx, (name, target)) in targets.iter().enumerate() {
        let card = GtkBox::builder()
            .orientation(Orientation::Horizontal)
            .spacing(8)
            .css_classes(["target-card"])
            .build();
        let name_lbl = Label::builder()
            .label(*name)
            .xalign(0.0)
            .hexpand(true)
            .build();
        let val_lbl = Label::builder()
            .label(format!("{target:.0} LUFS"))
            .css_classes(["mono-value", "dim-label"])
            .build();
        card.append(&name_lbl);
        card.append(&val_lbl);

        let col = (idx % 2) as i32;
        let row = (idx / 2) as i32;
        targets_grid.attach(&card, col, row, 1, 1);
        target_labels.push((*target, val_lbl));
    }

    let targets_box = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(8)
        .vexpand(true)
        .valign(gtk4::Align::End)
        .build();
    targets_box.append(&tgt_hdr);
    targets_box.append(&targets_grid);

    right_panel.append(&meters_box);
    right_panel.append(&targets_box);

    let paned = Paned::builder()
        .orientation(Orientation::Horizontal)
        .start_child(&left_panel)
        .end_child(&right_panel)
        .position(350)
        .resize_start_child(false)
        .resize_end_child(true)
        .hexpand(true)
        .vexpand(true)
        .build();

    root.append(&paned);

    {
        let session = session.clone();
        reanalyze_btn.connect_clicked(move |_| session.reanalyze_lufs_async());
    }

    // Subscribe to LUFS updates
    {
        let session_ref = session.clone();
        let val_int = val_int;
        let val_tp = val_tp;
        let val_st = val_st;
        let val_mom = val_mom;
        let val_lra = val_lra;
        let val_sp = val_sp;
        let lufs_status = lufs_status;
        let reanalyze_btn = reanalyze_btn;

        session.subscribe(move |ev| match ev {
            SessionEvent::TrackLoaded => {
                reanalyze_btn.set_sensitive(session_ref.borrow().buffer.is_some());
            }
            SessionEvent::LufsUpdated => {
                let inner = session_ref.borrow();
                lufs_status.set_label(&inner.lufs_status);

                if let Some(res) = &inner.lufs {
                    val_int.set_label(
                        &res.integrated
                            .map(|v| format!("{v:.1}"))
                            .unwrap_or_else(|| "-∞".to_string()),
                    );
                    val_tp.set_label(
                        &res.true_peak
                            .map(|v| format!("{v:.2}"))
                            .unwrap_or_else(|| "-∞".to_string()),
                    );
                    val_tp.remove_css_class("kpi-value-good");
                    val_tp.remove_css_class("kpi-value-bad");
                    if let Some(tp) = res.true_peak {
                        if tp > -1.0 {
                            val_tp.add_css_class("kpi-value-bad");
                        } else {
                            val_tp.add_css_class("kpi-value-good");
                        }
                    }

                    val_sp.set_label(
                        &res.sample_peak
                            .map(|v| format!("{v:.2}"))
                            .unwrap_or_else(|| "-∞".to_string()),
                    );
                    val_st.set_label(
                        &res.short_term_max
                            .map(|v| format!("{v:.1}"))
                            .unwrap_or_else(|| "-∞".to_string()),
                    );
                    val_mom.set_label(
                        &res.momentary_max
                            .map(|v| format!("{v:.1}"))
                            .unwrap_or_else(|| "-∞".to_string()),
                    );
                    val_lra.set_label(&format!("{:.1} LU", res.lra));

                    for (target, lbl) in &target_labels {
                        lbl.remove_css_class("target-good");
                        lbl.remove_css_class("target-loud");
                        lbl.remove_css_class("target-quiet");
                        lbl.remove_css_class("dim-label");

                        if let Some(int_v) = res.integrated {
                            let diff = int_v - target;
                            let sign = if diff > 0.0 { "+" } else { "" };
                            lbl.set_label(&format!("{target:.0} ({sign}{diff:.1})"));
                            if diff.abs() <= 1.5 {
                                lbl.add_css_class("target-good");
                            } else if diff > 1.5 {
                                lbl.add_css_class("target-loud");
                            } else {
                                lbl.add_css_class("target-quiet");
                            }
                        } else {
                            lbl.set_label(&format!("{target:.0} LUFS"));
                            lbl.add_css_class("dim-label");
                        }
                    }
                } else {
                    for lbl in [&val_int, &val_tp, &val_st, &val_mom, &val_lra, &val_sp] {
                        lbl.set_label("--");
                    }
                    val_tp.remove_css_class("kpi-value-good");
                    val_tp.remove_css_class("kpi-value-bad");
                    for (target, lbl) in &target_labels {
                        lbl.remove_css_class("target-good");
                        lbl.remove_css_class("target-loud");
                        lbl.remove_css_class("target-quiet");
                        lbl.add_css_class("dim-label");
                        lbl.set_label(&format!("{target:.0} LUFS"));
                    }
                }
            }
            _ => {}
        });
    }

    let refresh_fn: Rc<dyn Fn()> = {
        let session = session.clone();
        Rc::new(move || {
            let levels: RealtimeLevels = {
                let inner = session.borrow();
                let Some(buf) = &inner.buffer else {
                    return;
                };
                compute_realtime_levels(buf, inner.player.current_sample())
            };

            let fmt_lufs = |v: f64| {
                if v > -70.0 {
                    format!("{v:.1} LUFS")
                } else {
                    "-∞ LUFS".to_string()
                }
            };
            let fmt_db = |v: f64| {
                if v > -90.0 {
                    format!("{v:.1} dB")
                } else {
                    "-∞ dB".to_string()
                }
            };

            lbl_mom.set_label(&fmt_lufs(levels.momentary_lufs));
            lbl_st.set_label(&fmt_lufs(levels.short_term_lufs));
            lbl_l.set_label(&fmt_db(levels.peak_l_db));
            lbl_r.set_label(&fmt_db(levels.peak_r_db));

            pct_mom.set(((levels.momentary_lufs + 50.0) / 50.0).clamp(0.0, 1.0));
            pct_st.set(((levels.short_term_lufs + 50.0) / 50.0).clamp(0.0, 1.0));
            pct_l.set(((levels.peak_l_db + 60.0) / 60.0).clamp(0.0, 1.0));
            pct_r.set(((levels.peak_r_db + 60.0) / 60.0).clamp(0.0, 1.0));

            bar_mom.queue_draw();
            bar_st.queue_draw();
            bar_l.queue_draw();
            bar_r.queue_draw();
        })
    };

    LufsViewHandle {
        widget: root,
        refresh_fn,
    }
}
