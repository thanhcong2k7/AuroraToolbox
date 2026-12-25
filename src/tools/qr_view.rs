use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    Align, ApplicationWindow, Box as GtkBox, Button, CheckButton, DrawingArea, DropDown,
    DropTarget, EventControllerKey, Label, Orientation, Paned, Picture, PropagationPhase,
    ScrolledWindow, Stack, StackTransitionType, Text, TextView, ToggleButton, WrapMode,
};

use crate::bg;
use crate::tools::audio::{open_file_dialog, save_file_dialog};
use crate::tools::qr::{
    EcLevelChoice, QrMatrix, decode_qr_from_bytes, decode_qr_from_path, encode_qr_matrix,
    encode_qr_png, encode_qr_svg,
};
use crate::tools::totp::AuthenticatorStore;

/// Shared Cairo renderer for a `QrMatrix` (also reused by the Authenticator backup QR modal).
pub fn draw_qr_matrix(
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
    matrix: Option<&QrMatrix>,
    quiet_zone: u32,
) {
    let w = width as f64;
    let h = height as f64;
    cr.set_source_rgb(0.08, 0.10, 0.13);
    let _ = cr.paint();

    let Some(m) = matrix else {
        return;
    };
    if m.width == 0 {
        return;
    }

    let qz = quiet_zone as usize;
    let total = m.width + qz * 2;
    let avail = (w.min(h) - 24.0).max(total as f64);
    let cell = (avail / (total as f64)).floor().max(1.0);
    let total_px = cell * (total as f64);
    let ox = ((w - total_px) * 0.5).floor();
    let oy = ((h - total_px) * 0.5).floor();

    // White QR background
    cr.set_source_rgb(1.0, 1.0, 1.0);
    cr.rectangle(ox, oy, total_px, total_px);
    let _ = cr.fill();

    // Dark modules
    cr.set_source_rgb(0.0, 0.0, 0.0);
    for y in 0..m.width {
        for x in 0..m.width {
            if m.modules[y * m.width + x] {
                let px = ox + ((x + qz) as f64) * cell;
                let py = oy + ((y + qz) as f64) * cell;
                cr.rectangle(px, py, cell, cell);
            }
        }
    }
    let _ = cr.fill();
}

pub fn build_qr_view(window: &ApplicationWindow, auth_store: &AuthenticatorStore) -> GtkBox {
    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .hexpand(true)
        .vexpand(true)
        .build();

    // Top mode switcher bar
    let top_bar = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .css_classes(["toolbar-bar"])
        .build();

    let title_lbl = Label::builder()
        .label("QR Studio")
        .xalign(0.0)
        .hexpand(true)
        .css_classes(["heading"])
        .build();

    let mode_box = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .css_classes(["linked"])
        .build();

    let encode_btn = ToggleButton::builder()
        .label("Encode QR")
        .active(true)
        .build();
    let decode_btn = ToggleButton::builder().label("Decode QR").build();
    decode_btn.set_group(Some(&encode_btn));

    mode_box.append(&encode_btn);
    mode_box.append(&decode_btn);

    let spacer = GtkBox::builder().hexpand(true).build();
    top_bar.append(&title_lbl);
    top_bar.append(&mode_box);
    top_bar.append(&spacer);

    let mode_stack = Stack::builder()
        .transition_type(StackTransitionType::Crossfade)
        .hexpand(true)
        .vexpand(true)
        .build();

    let encode_pane = build_encode_pane(window);
    let decode_pane = build_decode_pane(window, auth_store);

    mode_stack.add_named(&encode_pane, Some("encode"));
    mode_stack.add_named(&decode_pane, Some("decode"));

    {
        let stack = mode_stack.clone();
        encode_btn.connect_toggled(move |b| {
            if b.is_active() {
                stack.set_visible_child_name("encode");
            }
        });
    }
    {
        let stack = mode_stack.clone();
        decode_btn.connect_toggled(move |b| {
            if b.is_active() {
                stack.set_visible_child_name("decode");
            }
        });
    }

    root.append(&top_bar);
    root.append(&mode_stack);
    root
}

fn build_encode_pane(window: &ApplicationWindow) -> GtkBox {
    let container = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .hexpand(true)
        .vexpand(true)
        .build();

    // Left: Input & Settings
    let left_panel = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .width_request(360)
        .css_classes(["panel-card"])
        .build();

    let input_lbl = Label::builder()
        .label("Text, URL, Wi-Fi, or otpauth:// Payload")
        .xalign(0.0)
        .css_classes(["dim-label", "caption-heading"])
        .build();

    let text_view = TextView::builder()
        .wrap_mode(WrapMode::WordChar)
        .editable(true)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(10)
        .right_margin(10)
        .css_classes(["markdown-raw-editor"])
        .build();
    let buffer = text_view.buffer();

    let text_scroll = ScrolledWindow::builder()
        .vexpand(true)
        .hexpand(true)
        .min_content_height(180)
        .child(&text_view)
        .css_classes(["frame"])
        .build();

    // Options row
    let opts_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(10)
        .build();

    let ec_lbl = Label::builder()
        .label("EC:")
        .css_classes(["dim-label"])
        .build();
    let ec_dropdown =
        DropDown::from_strings(&["Low (7%)", "Medium (15%)", "Quartile (25%)", "High (30%)"]);
    ec_dropdown.set_selected(1);

    let scale_lbl = Label::builder()
        .label("PNG Scale:")
        .css_classes(["dim-label"])
        .build();
    let scale_dropdown = DropDown::from_strings(&["6 px", "10 px", "16 px"]);
    scale_dropdown.set_selected(1);

    let qz_check = CheckButton::builder()
        .label("Quiet Zone")
        .active(true)
        .build();

    opts_row.append(&ec_lbl);
    opts_row.append(&ec_dropdown);
    opts_row.append(&scale_lbl);
    opts_row.append(&scale_dropdown);
    opts_row.append(&qz_check);

    // Export actions row
    let actions_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();

    let save_png_btn = Button::builder()
        .label("Save PNG…")
        .icon_name("document-save-symbolic")
        .css_classes(["suggested-action"])
        .sensitive(false)
        .build();
    let save_svg_btn = Button::builder()
        .label("Save SVG…")
        .sensitive(false)
        .build();
    let copy_png_btn = Button::builder()
        .label("Copy PNG")
        .icon_name("edit-copy-symbolic")
        .sensitive(false)
        .build();
    let clear_btn = Button::builder()
        .label("Clear")
        .icon_name("edit-clear-symbolic")
        .build();

    actions_row.append(&save_png_btn);
    actions_row.append(&save_svg_btn);
    actions_row.append(&copy_png_btn);
    actions_row.append(&clear_btn);

    left_panel.append(&input_lbl);
    left_panel.append(&text_scroll);
    left_panel.append(&opts_row);
    left_panel.append(&actions_row);

    // Right: Preview Canvas
    let right_panel = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(8)
        .hexpand(true)
        .css_classes(["panel-card"])
        .build();

    let preview_hdr = Label::builder()
        .label("QR Preview")
        .xalign(0.0)
        .css_classes(["dim-label", "caption-heading"])
        .build();

    let qr_area = DrawingArea::builder()
        .hexpand(true)
        .vexpand(true)
        .css_classes(["qr-canvas-frame"])
        .build();

    let encode_status = Label::builder()
        .label("Type or paste text on the left to generate a QR code")
        .xalign(0.0)
        .css_classes(["dim-label", "mono-value"])
        .build();

    right_panel.append(&preview_hdr);
    right_panel.append(&qr_area);
    right_panel.append(&encode_status);

    let paned = Paned::builder()
        .orientation(Orientation::Horizontal)
        .start_child(&left_panel)
        .end_child(&right_panel)
        .position(440)
        .resize_start_child(true)
        .resize_end_child(true)
        .hexpand(true)
        .vexpand(true)
        .build();
    container.append(&paned);

    let current_matrix: Rc<RefCell<Option<QrMatrix>>> = Rc::new(RefCell::new(None));
    let encode_gen = Rc::new(Cell::new(0_u64));

    let selected_ec = move |dd: &DropDown| -> EcLevelChoice {
        match dd.selected() {
            0 => EcLevelChoice::Low,
            2 => EcLevelChoice::Quartile,
            3 => EcLevelChoice::High,
            _ => EcLevelChoice::Medium,
        }
    };
    let selected_scale = move |dd: &DropDown| -> u32 {
        match dd.selected() {
            0 => 6,
            2 => 16,
            _ => 10,
        }
    };

    {
        let matrix_ref = current_matrix.clone();
        let qz_c = qz_check.clone();
        qr_area.set_draw_func(move |_, cr, w, h| {
            let qz = if qz_c.is_active() { 4 } else { 0 };
            draw_qr_matrix(cr, w, h, matrix_ref.borrow().as_ref(), qz);
        });
    }

    let regenerate = {
        let buffer = buffer.clone();
        let ec_dd = ec_dropdown.clone();
        let matrix_ref = current_matrix.clone();
        let encode_gen = encode_gen.clone();
        let qr_area = qr_area.clone();
        let status = encode_status.clone();
        let save_png = save_png_btn.clone();
        let save_svg = save_svg_btn.clone();
        let copy_png = copy_png_btn.clone();

        move || {
            let text = buffer
                .text(&buffer.start_iter(), &buffer.end_iter(), false)
                .to_string();
            let next_gen = encode_gen.get().wrapping_add(1);
            encode_gen.set(next_gen);

            if text.is_empty() {
                *matrix_ref.borrow_mut() = None;
                save_png.set_sensitive(false);
                save_svg.set_sensitive(false);
                copy_png.set_sensitive(false);
                status.set_label("Type or paste text on the left to generate a QR code");
                qr_area.queue_draw();
                return;
            }

            let ec = selected_ec(&ec_dd);
            let byte_len = text.len();
            status.set_label("Encoding QR...");

            let matrix_ref_c = matrix_ref.clone();
            let encode_gen_c = encode_gen.clone();
            let qr_area_c = qr_area.clone();
            let status_c = status.clone();
            let save_png_c = save_png.clone();
            let save_svg_c = save_svg.clone();
            let copy_png_c = copy_png.clone();

            bg::run_task(
                move || encode_qr_matrix(&text, ec),
                move |res| {
                    if encode_gen_c.get() != next_gen {
                        return;
                    }
                    match res {
                        Ok(m) => {
                            let msg = format!("{} × {} modules · {} bytes", m.width, m.width, byte_len);
                            *matrix_ref_c.borrow_mut() = Some(m);
                            save_png_c.set_sensitive(true);
                            save_svg_c.set_sensitive(true);
                            copy_png_c.set_sensitive(true);
                            status_c.set_label(&msg);
                        }
                        Err(err) => {
                            *matrix_ref_c.borrow_mut() = None;
                            save_png_c.set_sensitive(false);
                            save_svg_c.set_sensitive(false);
                            copy_png_c.set_sensitive(false);
                            status_c.set_label(&err);
                        }
                    }
                    qr_area_c.queue_draw();
                },
            );
        }
    };

    {
        let regen = regenerate.clone();
        buffer.connect_changed(move |_| regen());
    }
    {
        let regen = regenerate.clone();
        ec_dropdown.connect_selected_notify(move |_| regen());
    }
    {
        let qr_area = qr_area.clone();
        qz_check.connect_toggled(move |_| qr_area.queue_draw());
    }
    {
        let buffer = buffer.clone();
        clear_btn.connect_clicked(move |_| buffer.set_text(""));
    }

    // Save PNG
    {
        let window = window.clone();
        let buffer = buffer.clone();
        let ec_dd = ec_dropdown.clone();
        let scale_dd = scale_dropdown;
        let qz_c = qz_check.clone();
        let status = encode_status.clone();

        save_png_btn.connect_clicked(move |_| {
            let text = buffer
                .text(&buffer.start_iter(), &buffer.end_iter(), false)
                .to_string();
            let ec = selected_ec(&ec_dd);
            let scale = selected_scale(&scale_dd);
            let qz = if qz_c.is_active() { 4 } else { 0 };
            let st = status.clone();

            save_file_dialog(&window, "Save QR Code PNG", "qrcode.png", move |path| {
                st.set_label("Saving PNG...");
                let st_done = st.clone();
                let txt = text.clone();
                bg::run_task(
                    move || {
                        let bytes = encode_qr_png(&txt, ec, scale, qz)?;
                        std::fs::write(&path, bytes).map_err(|e| format!("Save error: {e}"))?;
                        Ok(path)
                    },
                    move |res| match res {
                        Ok(p) => st_done.set_label(&format!("Saved PNG to {}", p.display())),
                        Err(e) => st_done.set_label(&e),
                    },
                );
            });
        });
    }

    // Save SVG
    {
        let window = window.clone();
        let buffer = buffer.clone();
        let ec_dd = ec_dropdown.clone();
        let qz_c = qz_check.clone();
        let status = encode_status.clone();

        save_svg_btn.connect_clicked(move |_| {
            let text = buffer
                .text(&buffer.start_iter(), &buffer.end_iter(), false)
                .to_string();
            let ec = selected_ec(&ec_dd);
            let qz = if qz_c.is_active() { 4 } else { 0 };
            let st = status.clone();

            save_file_dialog(&window, "Save QR Code SVG", "qrcode.svg", move |path| {
                st.set_label("Saving SVG...");
                let st_done = st.clone();
                let txt = text.clone();
                bg::run_task(
                    move || {
                        let svg = encode_qr_svg(&txt, ec, qz)?;
                        std::fs::write(&path, svg).map_err(|e| format!("Save error: {e}"))?;
                        Ok(path)
                    },
                    move |res| match res {
                        Ok(p) => st_done.set_label(&format!("Saved SVG to {}", p.display())),
                        Err(e) => st_done.set_label(&e),
                    },
                );
            });
        });
    }

    // Copy PNG to clipboard
    {
        let buffer = buffer;
        let ec_dd = ec_dropdown;
        let qz_c = qz_check;
        let status = encode_status;

        copy_png_btn.connect_clicked(move |_| {
            let text = buffer
                .text(&buffer.start_iter(), &buffer.end_iter(), false)
                .to_string();
            let ec = selected_ec(&ec_dd);
            let qz = if qz_c.is_active() { 4 } else { 0 };

            status.set_label("Generating PNG for clipboard...");
            let st_done = status.clone();
            bg::run_task(
                move || encode_qr_png(&text, ec, 10, qz),
                move |res| match res {
                    Ok(bytes) => {
                        let gbytes = glib::Bytes::from_owned(bytes);
                        match gdk::Texture::from_bytes(&gbytes) {
                            Ok(texture) => {
                                if let Some(display) = gdk::Display::default() {
                                    display.clipboard().set_texture(&texture);
                                    st_done.set_label("Copied QR PNG image to clipboard");
                                } else {
                                    st_done.set_label("Clipboard unavailable");
                                }
                            }
                            Err(e) => st_done.set_label(&format!("Texture error: {e}")),
                        }
                    }
                    Err(e) => st_done.set_label(&e),
                },
            );
        });
    }

    container
}

fn build_decode_pane(window: &ApplicationWindow, auth_store: &AuthenticatorStore) -> GtkBox {
    let container = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .hexpand(true)
        .vexpand(true)
        .build();

    // Top actions bar
    let bar = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();

    let open_img_btn = Button::builder()
        .label("Open Image…")
        .icon_name("document-open-symbolic")
        .css_classes(["suggested-action"])
        .build();
    let paste_img_btn = Button::builder()
        .label("Paste Image (Ctrl+V)")
        .icon_name("edit-paste-symbolic")
        .build();
    let clear_btn = Button::builder()
        .label("Clear")
        .icon_name("edit-clear-symbolic")
        .build();
    let decode_status = Label::builder()
        .label("Drop a QR image file (PNG, JPG, WebP, BMP) or paste an image")
        .xalign(1.0)
        .hexpand(true)
        .css_classes(["dim-label"])
        .build();

    bar.append(&open_img_btn);
    bar.append(&paste_img_btn);
    bar.append(&clear_btn);
    bar.append(&decode_status);

    // Left: Image preview
    let left_panel = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(8)
        .width_request(340)
        .css_classes(["panel-card"])
        .build();

    let img_lbl = Label::builder()
        .label("Image Preview")
        .xalign(0.0)
        .css_classes(["dim-label", "caption-heading"])
        .build();

    let picture = Picture::builder()
        .can_shrink(true)
        .hexpand(true)
        .vexpand(true)
        .visible(false)
        .build();

    let empty_hint = Label::builder()
        .label("Drop QR image here\nor paste from clipboard")
        .justify(gtk4::Justification::Center)
        .valign(Align::Center)
        .halign(Align::Center)
        .vexpand(true)
        .css_classes(["dim-label"])
        .build();

    let pic_frame = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .hexpand(true)
        .vexpand(true)
        .css_classes(["canvas-frame"])
        .build();
    pic_frame.append(&empty_hint);
    pic_frame.append(&picture);

    left_panel.append(&img_lbl);
    left_panel.append(&pic_frame);

    // Right: Decoded output
    let right_panel = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(8)
        .hexpand(true)
        .css_classes(["panel-card"])
        .build();

    let res_lbl = Label::builder()
        .label("Decoded Payload")
        .xalign(0.0)
        .css_classes(["dim-label", "caption-heading"])
        .build();

    let output_view = TextView::builder()
        .wrap_mode(WrapMode::WordChar)
        .editable(false)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(10)
        .right_margin(10)
        .css_classes(["markdown-raw-editor"])
        .build();
    let output_buf = output_view.buffer();

    let output_scroll = ScrolledWindow::builder()
        .vexpand(true)
        .hexpand(true)
        .child(&output_view)
        .css_classes(["frame"])
        .build();

    let res_actions = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();

    let copy_res_btn = Button::builder()
        .label("Copy Result")
        .icon_name("edit-copy-symbolic")
        .sensitive(false)
        .build();
    let open_url_btn = Button::builder()
        .label("Open URL")
        .icon_name("web-browser-symbolic")
        .sensitive(false)
        .build();
    let add_auth_btn = Button::builder()
        .label("Add to Authenticator")
        .icon_name("dialog-password-symbolic")
        .css_classes(["suggested-action"])
        .sensitive(false)
        .build();

    res_actions.append(&copy_res_btn);
    res_actions.append(&open_url_btn);
    res_actions.append(&add_auth_btn);

    right_panel.append(&res_lbl);
    right_panel.append(&output_scroll);
    right_panel.append(&res_actions);

    let paned = Paned::builder()
        .orientation(Orientation::Horizontal)
        .start_child(&left_panel)
        .end_child(&right_panel)
        .position(400)
        .resize_start_child(true)
        .resize_end_child(true)
        .hexpand(true)
        .vexpand(true)
        .build();

    container.append(&bar);
    container.append(&paned);

    let first_payload: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let decode_gen = Rc::new(Cell::new(0_u64));

    let apply_decode_result = {
        let output_buf = output_buf.clone();
        let copy_res_btn = copy_res_btn.clone();
        let open_url_btn = open_url_btn.clone();
        let add_auth_btn = add_auth_btn.clone();
        let decode_status = decode_status.clone();
        let first_payload = first_payload.clone();

        move |res: Result<Vec<String>, String>, source: &str| match res {
            Ok(items) => {
                let joined = items.join("\n---\n");
                output_buf.set_text(&joined);
                let first = items.first().cloned();
                let is_url = first
                    .as_deref()
                    .is_some_and(|s| s.starts_with("http://") || s.starts_with("https://"));
                let is_otp = first
                    .as_deref()
                    .is_some_and(|s| s.starts_with("otpauth://"));
                *first_payload.borrow_mut() = first;
                copy_res_btn.set_sensitive(true);
                open_url_btn.set_sensitive(is_url);
                add_auth_btn.set_sensitive(is_otp);
                decode_status.set_label(&format!("Decoded {} QR code(s) from {source}", items.len()));
            }
            Err(err) => {
                output_buf.set_text("");
                *first_payload.borrow_mut() = None;
                copy_res_btn.set_sensitive(false);
                open_url_btn.set_sensitive(false);
                add_auth_btn.set_sensitive(false);
                decode_status.set_label(&err);
            }
        }
    };

    let load_image_path = {
        let picture = picture.clone();
        let empty_hint = empty_hint.clone();
        let apply = apply_decode_result.clone();
        let status = decode_status.clone();
        let decode_gen = decode_gen.clone();
        move |path: &Path| {
            let file = gio::File::for_path(path);
            picture.set_file(Some(&file));
            picture.set_visible(true);
            empty_hint.set_visible(false);
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("image")
                .to_string();
            let next_gen = decode_gen.get().wrapping_add(1);
            decode_gen.set(next_gen);
            status.set_label(&format!("Decoding QR from {name}..."));

            let path_buf = path.to_path_buf();
            let apply_c = apply.clone();
            let decode_gen_c = decode_gen.clone();
            bg::run_task(
                move || decode_qr_from_path(&path_buf),
                move |res| {
                    if decode_gen_c.get() == next_gen {
                        apply_c(res, &name);
                    }
                },
            );
        }
    };

    let paste_clipboard_image = {
        let picture = picture.clone();
        let empty_hint = empty_hint.clone();
        let apply = apply_decode_result.clone();
        let status = decode_status.clone();
        let decode_gen = decode_gen.clone();

        move || {
            let Some(display) = gdk::Display::default() else {
                status.set_label("Clipboard unavailable");
                return;
            };
            let picture = picture.clone();
            let empty_hint = empty_hint.clone();
            let apply = apply.clone();
            let status = status.clone();
            let decode_gen = decode_gen.clone();

            display
                .clipboard()
                .read_texture_async(gio::Cancellable::NONE, move |res| match res {
                    Ok(Some(tex)) => {
                        picture.set_paintable(Some(&tex));
                        picture.set_visible(true);
                        empty_hint.set_visible(false);
                        let bytes = tex.save_to_png_bytes().as_ref().to_vec();
                        let next_gen = decode_gen.get().wrapping_add(1);
                        decode_gen.set(next_gen);
                        status.set_label("Decoding QR from clipboard...");

                        let apply_c = apply.clone();
                        let decode_gen_c = decode_gen.clone();
                        bg::run_task(
                            move || decode_qr_from_bytes(&bytes),
                            move |dec_res| {
                                if decode_gen_c.get() == next_gen {
                                    apply_c(dec_res, "clipboard");
                                }
                            },
                        );
                    }
                    Ok(None) => status.set_label("Clipboard does not contain an image"),
                    Err(err) => status.set_label(&format!("Clipboard paste failed: {err}")),
                });
        }
    };

    {
        let window = window.clone();
        let load_path = load_image_path.clone();
        open_img_btn.connect_clicked(move |_| {
            let lp = load_path.clone();
            open_file_dialog(
                &window,
                "Open QR Image",
                "Image Files",
                &["*.png", "*.jpg", "*.jpeg", "*.webp", "*.bmp", "*.gif"],
                move |path| lp(&path),
            );
        });
    }

    {
        let paste = paste_clipboard_image.clone();
        paste_img_btn.connect_clicked(move |_| paste());
    }

    {
        let picture = picture.clone();
        let empty_hint = empty_hint.clone();
        let output_buf = output_buf.clone();
        let copy_res_btn = copy_res_btn.clone();
        let open_url_btn = open_url_btn.clone();
        let add_auth_btn = add_auth_btn.clone();
        let decode_status = decode_status.clone();
        let first_payload = first_payload.clone();

        clear_btn.connect_clicked(move |_| {
            decode_gen.set(decode_gen.get().wrapping_add(1));
            picture.set_paintable(gdk::Paintable::NONE);
            picture.set_visible(false);
            empty_hint.set_visible(true);
            output_buf.set_text("");
            *first_payload.borrow_mut() = None;
            copy_res_btn.set_sensitive(false);
            open_url_btn.set_sensitive(false);
            add_auth_btn.set_sensitive(false);
            decode_status.set_label("Cleared");
        });
    }

    {
        let output_buf = output_buf;
        let decode_status = decode_status.clone();
        copy_res_btn.connect_clicked(move |_| {
            let txt = output_buf
                .text(&output_buf.start_iter(), &output_buf.end_iter(), false)
                .to_string();
            if let Some(display) = gdk::Display::default() {
                display.clipboard().set_text(&txt);
                decode_status.set_label("Copied decoded payload to clipboard");
            }
        });
    }

    {
        let first_payload = first_payload.clone();
        let decode_status = decode_status.clone();
        open_url_btn.connect_clicked(move |_| {
            if let Some(uri) = first_payload.borrow().as_deref() {
                match gio::AppInfo::launch_default_for_uri(uri, gio::AppLaunchContext::NONE) {
                    Ok(()) => decode_status.set_label("Opened URL in default browser"),
                    Err(e) => decode_status.set_label(&format!("Failed to open URL: {e}")),
                }
            }
        });
    }

    {
        let auth_store = auth_store.clone();
        let decode_status = decode_status.clone();
        add_auth_btn.connect_clicked(move |_| {
            if let Some(uri) = first_payload.borrow().as_deref() {
                match auth_store.add_from_uri(uri) {
                    Ok(acc) => {
                        let name = if acc.issuer.is_empty() {
                            acc.account_name
                        } else {
                            format!("{} ({})", acc.issuer, acc.account_name)
                        };
                        decode_status.set_label(&format!("Added {name} to Authenticator"));
                    }
                    Err(e) => decode_status.set_label(&format!("Authenticator import failed: {e}")),
                }
            }
        });
    }

    // Drag-and-drop image files onto decode pane
    let drop_target = DropTarget::new(glib::Type::INVALID, gdk::DragAction::COPY);
    drop_target.set_propagation_phase(PropagationPhase::Capture);
    drop_target.set_types(&[gdk::FileList::static_type(), gio::File::static_type()]);

    {
        let c_weak = container.downgrade();
        drop_target.connect_enter(move |_, _, _| {
            if let Some(c) = c_weak.upgrade() {
                c.add_css_class("drop-active");
            }
            gdk::DragAction::COPY
        });
    }
    {
        let c_weak = container.downgrade();
        drop_target.connect_leave(move |_| {
            if let Some(c) = c_weak.upgrade() {
                c.remove_css_class("drop-active");
            }
        });
    }
    {
        let c_weak = container.downgrade();
        let load_path = load_image_path;
        drop_target.connect_drop(move |_, value, _, _| {
            if let Some(c) = c_weak.upgrade() {
                c.remove_css_class("drop-active");
            }
            let file = if let Ok(list) = value.get::<gdk::FileList>() {
                list.files().into_iter().next()
            } else {
                value.get::<gio::File>().ok()
            };
            if let Some(path) = file.and_then(|f| f.path()) {
                load_path(&path);
                return true;
            }
            false
        });
    }
    container.add_controller(drop_target);

    // Ctrl+V paste image shortcut
    let key_ctrl = EventControllerKey::new();
    {
        let window_weak = window.downgrade();
        let paste = paste_clipboard_image;
        key_ctrl.connect_key_pressed(move |_, key, _, state| {
            if let Some(win) = window_weak.upgrade()
                && let Some(focus) = gtk4::prelude::GtkWindowExt::focus(&win)
                && (focus.is::<gtk4::Editable>() || focus.is::<TextView>() || focus.is::<Text>())
            {
                return glib::Propagation::Proceed;
            }
            let is_ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
            let is_v = key == gdk::Key::v || key == gdk::Key::V;
            if is_ctrl && is_v {
                paste();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    container.add_controller(key_ctrl);

    container
}
