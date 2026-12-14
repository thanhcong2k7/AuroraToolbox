use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gtk4::cairo;
use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    ApplicationWindow, Box as GtkBox, Button, CheckButton, DrawingArea, DropDown, DropTarget,
    Editable, EventControllerKey, FileFilter, GestureDrag, Grid, Label, Orientation, Paned,
    PropagationPhase, ResponseType, Scale, ScrolledWindow, SpinButton, Stack, StackTransitionType,
    Text, TextView, ToggleButton, WrapMode, pango,
};
#[allow(deprecated)]
use gtk4::{FileChooserAction, FileChooserNative};
use image::DynamicImage;

use crate::bg;
use crate::tools::audio::{open_file_dialog, save_file_dialog};
use crate::tools::image_ops::{
    BatchConvertInput, ExportImageFormat, ImageMeta, ResizeFilter, RotateOp, UpscaleMethod,
    convert_images_to_formats, crop_image, download_onnx_model, download_realesrgan,
    encode_image_bytes, find_realesrgan, inspect_image, is_onnx_model_installed, make_preview_rgba,
    resize_image, transform_image, upscale_image,
};

#[derive(Clone, Copy)]
struct CropRect {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

fn build_cairo_surface(w: u32, h: u32, bgra: &[u8]) -> Option<cairo::ImageSurface> {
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

fn aspect_ratio_value(idx: u32) -> Option<f64> {
    match idx {
        1 => Some(1.0),
        2 => Some(16.0 / 9.0),
        3 => Some(4.0 / 3.0),
        4 => Some(3.0 / 2.0),
        5 => Some(9.0 / 16.0),
        _ => None,
    }
}

pub fn build_image_view(window: &ApplicationWindow) -> GtkBox {
    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .hexpand(true)
        .vexpand(true)
        .build();

    // --- Top Toolbar ---
    let toolbar = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .css_classes(["toolbar-bar"])
        .build();

    let open_btn = Button::builder()
        .icon_name("document-open-symbolic")
        .label("Open…")
        .css_classes(["suggested-action"])
        .tooltip_text("Open image (PNG, JPG, WebP, BMP, GIF, TIFF)")
        .build();
    let paste_btn = Button::builder()
        .icon_name("edit-paste-symbolic")
        .label("Paste")
        .tooltip_text("Paste image from clipboard (Ctrl+V)")
        .build();
    let undo_btn = Button::builder()
        .icon_name("edit-undo-symbolic")
        .tooltip_text("Undo last edit")
        .sensitive(false)
        .build();
    let reset_btn = Button::builder()
        .icon_name("document-revert-symbolic")
        .label("Reset")
        .tooltip_text("Revert to original image")
        .sensitive(false)
        .build();
    let copy_btn = Button::builder()
        .icon_name("edit-copy-symbolic")
        .label("Copy")
        .tooltip_text("Copy current image to clipboard")
        .sensitive(false)
        .build();
    let save_btn = Button::builder()
        .icon_name("document-save-symbolic")
        .label("Save As…")
        .css_classes(["suggested-action"])
        .sensitive(false)
        .build();

    let summary_pill = Label::builder()
        .label("No image loaded")
        .xalign(1.0)
        .hexpand(true)
        .ellipsize(pango::EllipsizeMode::Middle)
        .css_classes(["file-pill", "dim-label"])
        .build();

    toolbar.append(&open_btn);
    toolbar.append(&paste_btn);
    toolbar.append(&undo_btn);
    toolbar.append(&reset_btn);
    toolbar.append(&copy_btn);
    toolbar.append(&save_btn);
    toolbar.append(&summary_pill);

    // --- Left: Interactive Image Canvas ---
    let canvas = DrawingArea::builder()
        .hexpand(true)
        .vexpand(true)
        .css_classes(["canvas-frame"])
        .build();

    let canvas_wrap = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .margin_top(10)
        .margin_bottom(10)
        .margin_start(12)
        .margin_end(6)
        .hexpand(true)
        .vexpand(true)
        .build();
    canvas_wrap.append(&canvas);

    // --- Right: Tool Panel ---
    let right_panel = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .width_request(360)
        .margin_top(10)
        .margin_bottom(10)
        .margin_start(6)
        .margin_end(12)
        .css_classes(["panel-card"])
        .build();

    let tool_tabs = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .css_classes(["linked"])
        .homogeneous(true)
        .build();

    let t_crop = ToggleButton::builder().label("Crop").active(true).build();
    let t_resize = ToggleButton::builder().label("Resize").build();
    let t_upscale = ToggleButton::builder().label("Upscale").build();
    let t_rotate = ToggleButton::builder().label("Rotate").build();
    let t_convert = ToggleButton::builder().label("Convert").build();
    let t_info = ToggleButton::builder().label("Info").build();

    t_resize.set_group(Some(&t_crop));
    t_upscale.set_group(Some(&t_crop));
    t_rotate.set_group(Some(&t_crop));
    t_convert.set_group(Some(&t_crop));
    t_info.set_group(Some(&t_crop));

    tool_tabs.append(&t_crop);
    tool_tabs.append(&t_resize);
    tool_tabs.append(&t_upscale);
    tool_tabs.append(&t_rotate);
    tool_tabs.append(&t_convert);
    tool_tabs.append(&t_info);

    let tool_stack = Stack::builder()
        .transition_type(StackTransitionType::Crossfade)
        .vexpand(true)
        .hexpand(true)
        .build();

    // --- Page 1: Crop ---
    let crop_page = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .build();
    let crop_hint = Label::builder()
        .label("Drag directly on the image canvas or enter coordinates:")
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();
    let aspect_dd =
        DropDown::from_strings(&["Free", "1:1 (Square)", "16:9", "4:3", "3:2", "9:16"]);

    let crop_grid = Grid::builder()
        .column_spacing(8)
        .row_spacing(8)
        .column_homogeneous(true)
        .build();

    let spin_x = SpinButton::with_range(0.0, 16384.0, 1.0);
    let spin_y = SpinButton::with_range(0.0, 16384.0, 1.0);
    let spin_cw = SpinButton::with_range(0.0, 16384.0, 1.0);
    let spin_ch = SpinButton::with_range(0.0, 16384.0, 1.0);

    crop_grid.attach(&Label::builder().label("X").xalign(0.0).build(), 0, 0, 1, 1);
    crop_grid.attach(&Label::builder().label("Y").xalign(0.0).build(), 1, 0, 1, 1);
    crop_grid.attach(&spin_x, 0, 1, 1, 1);
    crop_grid.attach(&spin_y, 1, 1, 1, 1);
    crop_grid.attach(&Label::builder().label("Width").xalign(0.0).build(), 0, 2, 1, 1);
    crop_grid.attach(&Label::builder().label("Height").xalign(0.0).build(), 1, 2, 1, 1);
    crop_grid.attach(&spin_cw, 0, 3, 1, 1);
    crop_grid.attach(&spin_ch, 1, 3, 1, 1);

    let crop_btns = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();
    let apply_crop_btn = Button::builder()
        .label("Apply Crop")
        .css_classes(["suggested-action"])
        .hexpand(true)
        .sensitive(false)
        .build();
    let clear_crop_btn = Button::builder()
        .label("Reset Box")
        .sensitive(false)
        .build();
    crop_btns.append(&apply_crop_btn);
    crop_btns.append(&clear_crop_btn);

    crop_page.append(&crop_hint);
    crop_page.append(&aspect_dd);
    crop_page.append(&crop_grid);
    crop_page.append(&crop_btns);

    // --- Page 2: Resize ---
    let resize_page = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .build();

    let resize_grid = Grid::builder()
        .column_spacing(8)
        .row_spacing(8)
        .column_homogeneous(true)
        .build();
    let spin_rw = SpinButton::with_range(1.0, 16384.0, 1.0);
    let spin_rh = SpinButton::with_range(1.0, 16384.0, 1.0);
    resize_grid.attach(&Label::builder().label("Width (px)").xalign(0.0).build(), 0, 0, 1, 1);
    resize_grid.attach(&Label::builder().label("Height (px)").xalign(0.0).build(), 1, 0, 1, 1);
    resize_grid.attach(&spin_rw, 0, 1, 1, 1);
    resize_grid.attach(&spin_rh, 1, 1, 1, 1);

    let lock_aspect_chk = CheckButton::builder()
        .label("Lock Aspect Ratio")
        .active(true)
        .build();

    let pct_box = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(4)
        .homogeneous(true)
        .build();
    let pct_25 = Button::builder().label("25%").build();
    let pct_50 = Button::builder().label("50%").build();
    let pct_75 = Button::builder().label("75%").build();
    let pct_150 = Button::builder().label("150%").build();
    let pct_200 = Button::builder().label("200%").build();
    pct_box.append(&pct_25);
    pct_box.append(&pct_50);
    pct_box.append(&pct_75);
    pct_box.append(&pct_150);
    pct_box.append(&pct_200);

    let filter_dd = DropDown::from_strings(&[
        "Lanczos3 (Sharp)",
        "Catmull-Rom (Balanced)",
        "Triangle (Fast)",
        "Nearest (Pixel Art)",
    ]);
    let apply_resize_btn = Button::builder()
        .label("Apply Resize")
        .css_classes(["suggested-action"])
        .sensitive(false)
        .build();

    resize_page.append(&resize_grid);
    resize_page.append(&lock_aspect_chk);
    resize_page.append(&pct_box);
    resize_page.append(&Label::builder().label("Resampling Filter").xalign(0.0).css_classes(["dim-label"]).build());
    resize_page.append(&filter_dd);
    resize_page.append(&apply_resize_btn);

    // --- Page 3: Upscale (Options B + A + C) ---
    let upscale_page = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .build();

    let up_scale_dd = DropDown::from_strings(&["2× Upscale", "3× Upscale", "4× Upscale"]);
    up_scale_dd.set_selected(0);

    let up_engine_dd = DropDown::from_strings(&[
        "Smart Detail (Built-in Rust)",
        "Lanczos3 (Built-in Rust)",
        "Catmull-Rom (Built-in Rust)",
        "Nearest / Pixel Art (Built-in Rust)",
        "AI ONNX ESPCN (Downloadable ~240 KB)",
        "AI Real-ESRGAN Photo (Vulkan GPU)",
        "AI Real-ESRGAN Anime (Vulkan GPU)",
    ]);
    up_engine_dd.set_selected(0);

    let model_status_lbl = Label::builder()
        .label("Built-in pure-Rust progressive Lanczos3 + luminance sharpening.")
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();

    let download_model_btn = Button::builder()
        .label("Download & Save Model")
        .icon_name("folder-download-symbolic")
        .visible(false)
        .build();

    let apply_upscale_btn = Button::builder()
        .label("Apply Upscale")
        .css_classes(["suggested-action"])
        .sensitive(false)
        .build();

    upscale_page.append(&Label::builder().label("Scale Factor").xalign(0.0).css_classes(["dim-label"]).build());
    upscale_page.append(&up_scale_dd);
    upscale_page.append(&Label::builder().label("Upscale Engine").xalign(0.0).css_classes(["dim-label"]).build());
    upscale_page.append(&up_engine_dd);
    upscale_page.append(&model_status_lbl);
    upscale_page.append(&download_model_btn);
    upscale_page.append(&apply_upscale_btn);

    // --- Page 4: Rotate & Export ---
    let rotate_page = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .build();

    let rot_row1 = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(6)
        .homogeneous(true)
        .build();
    let rot_ccw_btn = Button::builder().label("↺ 90° CCW").sensitive(false).build();
    let rot_cw_btn = Button::builder().label("↻ 90° CW").sensitive(false).build();
    let rot_180_btn = Button::builder().label("180°").sensitive(false).build();
    rot_row1.append(&rot_ccw_btn);
    rot_row1.append(&rot_cw_btn);
    rot_row1.append(&rot_180_btn);

    let rot_row2 = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(6)
        .homogeneous(true)
        .build();
    let flip_h_btn = Button::builder().label("⇄ Flip Horizontal").sensitive(false).build();
    let flip_v_btn = Button::builder().label("⇅ Flip Vertical").sensitive(false).build();
    rot_row2.append(&flip_h_btn);
    rot_row2.append(&flip_v_btn);

    let exp_fmt_labels: Vec<&str> = ExportImageFormat::ALL.iter().map(|f| f.label()).collect();
    let exp_fmt_dd = DropDown::from_strings(&exp_fmt_labels);
    let jpeg_q_lbl = Label::builder()
        .label("JPEG Quality: 90")
        .xalign(0.0)
        .css_classes(["dim-label"])
        .build();
    let jpeg_q_scale = Scale::with_range(Orientation::Horizontal, 10.0, 100.0, 1.0);
    jpeg_q_scale.set_value(90.0);
    jpeg_q_scale.set_draw_value(false);

    let export_save_btn = Button::builder()
        .label("Save Exported Image…")
        .icon_name("document-save-symbolic")
        .css_classes(["suggested-action"])
        .sensitive(false)
        .build();

    rotate_page.append(&Label::builder().label("Orientation").xalign(0.0).css_classes(["dim-label"]).build());
    rotate_page.append(&rot_row1);
    rotate_page.append(&rot_row2);
    rotate_page.append(&Label::builder().label("Export Format").xalign(0.0).margin_top(6).css_classes(["dim-label"]).build());
    rotate_page.append(&exp_fmt_dd);
    rotate_page.append(&jpeg_q_lbl);
    rotate_page.append(&jpeg_q_scale);
    rotate_page.append(&export_save_btn);

    // --- Page 5: Multi-Extension Batch Converter ---
    let convert_page = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .build();

    let conv_hint = Label::builder()
        .label("Convert one or many images into multiple formats at once (or convert the currently open image):")
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();

    let conv_src_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(6)
        .build();
    let conv_add_files_btn = Button::builder()
        .label("Add Files…")
        .icon_name("list-add-symbolic")
        .build();
    let conv_clear_files_btn = Button::builder()
        .label("Clear")
        .build();
    let conv_src_lbl = Label::builder()
        .label("Source: Current image (if opened)")
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(pango::EllipsizeMode::End)
        .css_classes(["dim-label"])
        .build();
    conv_src_row.append(&conv_add_files_btn);
    conv_src_row.append(&conv_clear_files_btn);
    conv_src_row.append(&conv_src_lbl);

    let conv_presets_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(6)
        .build();
    conv_presets_row.append(
        &Label::builder()
            .label("Target Extensions")
            .xalign(0.0)
            .hexpand(true)
            .css_classes(["dim-label"])
            .build(),
    );
    let conv_web_btn = Button::builder().label("Web Pack").build();
    let conv_all_btn = Button::builder().label("All").build();
    let conv_none_btn = Button::builder().label("None").build();
    conv_presets_row.append(&conv_web_btn);
    conv_presets_row.append(&conv_all_btn);
    conv_presets_row.append(&conv_none_btn);

    let conv_ext_grid = Grid::builder()
        .column_spacing(8)
        .row_spacing(4)
        .column_homogeneous(true)
        .build();
    let mut conv_fmt_checks: Vec<(ExportImageFormat, CheckButton)> = Vec::new();
    for (idx, &fmt) in ExportImageFormat::ALL.iter().enumerate() {
        let chk = CheckButton::builder()
            .label(format!("{} (.{})", fmt.label(), fmt.ext()))
            .active(matches!(fmt, ExportImageFormat::Png | ExportImageFormat::Webp))
            .build();
        conv_ext_grid.attach(&chk, (idx % 3) as i32, (idx / 3) as i32, 1, 1);
        conv_fmt_checks.push((fmt, chk));
    }

    let conv_q_lbl = Label::builder()
        .label("JPEG Quality: 90")
        .xalign(0.0)
        .css_classes(["dim-label"])
        .build();
    let conv_q_scale = Scale::with_range(Orientation::Horizontal, 10.0, 100.0, 1.0);
    conv_q_scale.set_value(90.0);
    conv_q_scale.set_draw_value(false);

    let conv_out_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(6)
        .build();
    let conv_pick_dir_btn = Button::builder()
        .label("Output Folder…")
        .icon_name("folder-open-symbolic")
        .build();
    let conv_reset_dir_btn = Button::builder().label("Reset").build();
    let conv_out_lbl = Label::builder()
        .label("Same as source folder")
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(pango::EllipsizeMode::Middle)
        .css_classes(["dim-label"])
        .build();
    conv_out_row.append(&conv_pick_dir_btn);
    conv_out_row.append(&conv_reset_dir_btn);
    conv_out_row.append(&conv_out_lbl);

    let conv_overwrite_chk = CheckButton::builder()
        .label("Overwrite existing files")
        .active(false)
        .build();

    let conv_run_btn = Button::builder()
        .label("Convert Now")
        .css_classes(["suggested-action"])
        .build();

    let conv_result_lbl = Label::builder()
        .label("Select target extensions above and click Convert Now.")
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();

    convert_page.append(&conv_hint);
    convert_page.append(&conv_src_row);
    convert_page.append(&conv_presets_row);
    convert_page.append(&conv_ext_grid);
    convert_page.append(&conv_q_lbl);
    convert_page.append(&conv_q_scale);
    convert_page.append(&conv_out_row);
    convert_page.append(&conv_overwrite_chk);
    convert_page.append(&conv_run_btn);
    convert_page.append(&conv_result_lbl);

    // --- Page 6: Info / Metadata ---
    let info_page = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(8)
        .build();
    let info_view = TextView::builder()
        .wrap_mode(WrapMode::WordChar)
        .editable(false)
        .monospace(true)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(8)
        .right_margin(8)
        .css_classes(["markdown-raw-editor"])
        .build();
    let info_scroll = ScrolledWindow::builder()
        .vexpand(true)
        .hexpand(true)
        .child(&info_view)
        .css_classes(["frame"])
        .build();
    let copy_info_btn = Button::builder()
        .label("Copy Metadata")
        .icon_name("edit-copy-symbolic")
        .sensitive(false)
        .build();
    info_page.append(&info_scroll);
    info_page.append(&copy_info_btn);

    tool_stack.add_named(&crop_page, Some("crop"));
    tool_stack.add_named(&resize_page, Some("resize"));
    tool_stack.add_named(&upscale_page, Some("upscale"));
    tool_stack.add_named(&rotate_page, Some("rotate"));
    tool_stack.add_named(&convert_page, Some("convert"));
    tool_stack.add_named(&info_page, Some("info"));

    right_panel.append(&tool_tabs);
    right_panel.append(&tool_stack);

    let paned = Paned::builder()
        .orientation(Orientation::Horizontal)
        .start_child(&canvas_wrap)
        .end_child(&right_panel)
        .resize_start_child(true)
        .shrink_start_child(false)
        .resize_end_child(false)
        .shrink_end_child(false)
        .hexpand(true)
        .vexpand(true)
        .build();

    // Bottom status bar
    let status_bar = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .css_classes(["status-bar"])
        .build();
    let status_lbl = Label::builder()
        .label("Drop an image file, click Open…, or paste with Ctrl+V")
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(pango::EllipsizeMode::End)
        .css_classes(["dim-label", "mono-value"])
        .build();
    status_bar.append(&status_lbl);

    root.append(&toolbar);
    root.append(&paned);
    root.append(&status_bar);

    // --- Shared State ---
    let original_image: Rc<RefCell<Option<Arc<DynamicImage>>>> = Rc::new(RefCell::new(None));
    let current_image: Rc<RefCell<Option<Arc<DynamicImage>>>> = Rc::new(RefCell::new(None));
    let current_meta: Rc<RefCell<Option<ImageMeta>>> = Rc::new(RefCell::new(None));
    let original_meta: Rc<RefCell<Option<ImageMeta>>> = Rc::new(RefCell::new(None));
    let undo_stack: Rc<RefCell<Vec<Arc<DynamicImage>>>> = Rc::new(RefCell::new(Vec::new()));
    let preview_surface: Rc<RefCell<Option<cairo::ImageSurface>>> = Rc::new(RefCell::new(None));
    let draw_rect = Rc::new(Cell::new((0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64)));
    let crop_rect: Rc<RefCell<Option<CropRect>>> = Rc::new(RefCell::new(None));
    let show_crop_overlay = Rc::new(Cell::new(true));
    let syncing_spins = Rc::new(Cell::new(false));
    let op_gen = Rc::new(Cell::new(0_u64));

    // Tool tab switches
    {
        let st = tool_stack.clone();
        let show = show_crop_overlay.clone();
        let c = canvas.clone();
        t_crop.connect_toggled(move |b| {
            if b.is_active() {
                st.set_visible_child_name("crop");
                show.set(true);
                c.queue_draw();
            }
        });
    }
    for (btn, name) in [
        (&t_resize, "resize"),
        (&t_upscale, "upscale"),
        (&t_rotate, "rotate"),
        (&t_convert, "convert"),
        (&t_info, "info"),
    ] {
        let st = tool_stack.clone();
        let show = show_crop_overlay.clone();
        let c = canvas.clone();
        btn.connect_toggled(move |b| {
            if b.is_active() {
                st.set_visible_child_name(name);
                show.set(false);
                c.queue_draw();
            }
        });
    }

    // JPEG quality label sync
    {
        let lbl = jpeg_q_lbl;
        jpeg_q_scale.connect_value_changed(move |s| {
            lbl.set_label(&format!("JPEG Quality: {:.0}", s.value()));
        });
    }

    // AI model status updater
    let refresh_upscale_status = {
        let up_engine_dd = up_engine_dd.clone();
        let model_status_lbl = model_status_lbl;
        let download_model_btn = download_model_btn.clone();
        move || match up_engine_dd.selected() {
            0 => {
                model_status_lbl
                    .set_label("Built-in pure-Rust progressive Lanczos3 + luminance sharpening.");
                download_model_btn.set_visible(false);
            }
            1 => {
                model_status_lbl.set_label("Built-in pure-Rust Lanczos3 filter.");
                download_model_btn.set_visible(false);
            }
            2 => {
                model_status_lbl.set_label("Built-in pure-Rust Catmull-Rom bicubic filter.");
                download_model_btn.set_visible(false);
            }
            3 => {
                model_status_lbl
                    .set_label("Built-in Nearest Neighbor (exact pixels for pixel art).");
                download_model_btn.set_visible(false);
            }
            4 => {
                if is_onnx_model_installed() {
                    model_status_lbl
                        .set_label("ONNX ESPCN super-resolution model installed and cached locally.");
                    download_model_btn.set_visible(false);
                } else {
                    model_status_lbl.set_label(
                        "ONNX ESPCN model (~240 KB) not yet downloaded. Click below to download and save for later use.",
                    );
                    download_model_btn.set_label("Download & Save ONNX Model");
                    download_model_btn.set_visible(true);
                }
            }
            5 | 6 => {
                if let Some(p) = find_realesrgan() {
                    model_status_lbl
                        .set_label(&format!("Real-ESRGAN Vulkan GPU ready ({})", p.display()));
                    download_model_btn.set_visible(false);
                } else {
                    model_status_lbl.set_label(
                        "Real-ESRGAN Vulkan GPU binary not found. Click below to download & save locally.",
                    );
                    download_model_btn.set_label("Download & Save Real-ESRGAN");
                    download_model_btn.set_visible(true);
                }
            }
            _ => {}
        }
    };
    refresh_upscale_status();

    {
        let ref_up = refresh_upscale_status.clone();
        up_engine_dd.connect_selected_notify(move |_| ref_up());
    }

    // Download AI model button
    {
        let up_engine_dd = up_engine_dd.clone();
        let dl_btn = download_model_btn.clone();
        let ref_up = refresh_upscale_status.clone();
        let st = status_lbl.clone();

        download_model_btn.connect_clicked(move |_| {
            let is_onnx = up_engine_dd.selected() == 4;
            dl_btn.set_sensitive(false);
            st.set_label(if is_onnx {
                "Downloading ONNX ESPCN model..."
            } else {
                "Downloading Real-ESRGAN Vulkan package (this may take a moment)..."
            });

            let dl_done = dl_btn.clone();
            let ref_done = ref_up.clone();
            let st_done = st.clone();

            bg::run_task(
                move || {
                    if is_onnx {
                        download_onnx_model()
                    } else {
                        download_realesrgan()
                    }
                },
                move |res| {
                    dl_done.set_sensitive(true);
                    ref_done();
                    match res {
                        Ok(p) => st_done.set_label(&format!("Model saved to {}", p.display())),
                        Err(e) => st_done.set_label(&format!("Download failed: {e}")),
                    }
                },
            );
        });
    }

    // Canvas draw
    {
        let preview_surface = preview_surface.clone();
        let draw_rect = draw_rect.clone();
        let crop_rect = crop_rect.clone();
        let current_image = current_image.clone();

        canvas.set_draw_func(move |_, cr, width, height| {
            let w = width as f64;
            let h = height as f64;
            cr.set_source_rgb(0.051, 0.067, 0.090);
            let _ = cr.paint();

            let surf_guard = preview_surface.borrow();
            let Some(surf) = surf_guard.as_ref() else {
                cr.set_source_rgba(0.9, 0.93, 0.95, 0.55);
                cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
                cr.set_font_size(14.0);
                let msg = "Drop an image here, click Open…, or paste with Ctrl+V";
                if let Ok(ext) = cr.text_extents(msg) {
                    cr.move_to((w - ext.width()) * 0.5, h * 0.5);
                    let _ = cr.show_text(msg);
                }
                return;
            };

            let sw = surf.width() as f64;
            let sh = surf.height() as f64;
            if sw <= 0.0 || sh <= 0.0 {
                return;
            }
            let pad = 12.0;
            let avail_w = (w - pad * 2.0).max(1.0);
            let avail_h = (h - pad * 2.0).max(1.0);
            let scale = (avail_w / sw).min(avail_h / sh);
            let dw = sw * scale;
            let dh = sh * scale;
            let dx = (w - dw) * 0.5;
            let dy = (h - dh) * 0.5;
            draw_rect.set((dx, dy, dw, dh));

            cr.save().ok();
            cr.translate(dx, dy);
            cr.scale(scale, scale);
            let _ = cr.set_source_surface(surf, 0.0, 0.0);
            let _ = cr.paint();
            cr.restore().ok();

            if show_crop_overlay.get()
                && let Some(crop) = *crop_rect.borrow()
                && let Some(img) = current_image.borrow().as_ref()
                && crop.w > 0
                && crop.h > 0
            {
                let iw = img.width() as f64;
                let ih = img.height() as f64;
                let cx = dx + (crop.x as f64 / iw) * dw;
                let cy = dy + (crop.y as f64 / ih) * dh;
                let cw = (crop.w as f64 / iw) * dw;
                let ch = (crop.h as f64 / ih) * dh;

                // Darken outside selection
                cr.set_source_rgba(0.0, 0.0, 0.0, 0.52);
                cr.rectangle(dx, dy, dw, cy - dy);
                cr.rectangle(dx, cy + ch, dw, (dy + dh) - (cy + ch));
                cr.rectangle(dx, cy, cx - dx, ch);
                cr.rectangle(cx + cw, cy, (dx + dw) - (cx + cw), ch);
                let _ = cr.fill();

                // Rule of thirds guides
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.28);
                cr.set_line_width(1.0);
                for i in 1..3 {
                    let gx = cx + cw * (i as f64 / 3.0);
                    let gy = cy + ch * (i as f64 / 3.0);
                    cr.move_to(gx, cy);
                    cr.line_to(gx, cy + ch);
                    cr.move_to(cx, gy);
                    cr.line_to(cx + cw, gy);
                }
                let _ = cr.stroke();

                // Cyan crop border
                cr.set_source_rgb(0.22, 0.74, 0.97);
                cr.set_line_width(2.0);
                cr.rectangle(cx, cy, cw, ch);
                let _ = cr.stroke();
            }
        });
    }

    // Helper: set current image, preview surface, spin bounds, and metadata display
    let apply_image_to_ui = {
        let current_image = current_image.clone();
        let current_meta = current_meta.clone();
        let original_meta = original_meta.clone();
        let undo_stack = undo_stack.clone();
        let preview_surface = preview_surface.clone();
        let crop_rect = crop_rect.clone();
        let syncing = syncing_spins.clone();
        let spin_x = spin_x.clone();
        let spin_y = spin_y.clone();
        let spin_cw = spin_cw.clone();
        let spin_ch = spin_ch.clone();
        let spin_rw = spin_rw.clone();
        let spin_rh = spin_rh.clone();
        let summary_pill = summary_pill;
        let info_view = info_view.clone();
        let canvas = canvas.clone();
        let undo_btn = undo_btn.clone();
        let reset_btn = reset_btn.clone();
        let copy_btn = copy_btn.clone();
        let save_btn = save_btn.clone();
        let apply_crop_btn = apply_crop_btn.clone();
        let clear_crop_btn = clear_crop_btn.clone();
        let apply_resize_btn = apply_resize_btn.clone();
        let apply_upscale_btn = apply_upscale_btn.clone();
        let rot_ccw_btn = rot_ccw_btn.clone();
        let rot_cw_btn = rot_cw_btn.clone();
        let rot_180_btn = rot_180_btn.clone();
        let flip_h_btn = flip_h_btn.clone();
        let flip_v_btn = flip_v_btn.clone();
        let export_save_btn = export_save_btn.clone();
        let copy_info_btn = copy_info_btn.clone();

        move |img: Arc<DynamicImage>, meta_override: Option<ImageMeta>| {
            let (pw, ph, bgra) = make_preview_rgba(&img, 1600);
            *preview_surface.borrow_mut() = build_cairo_surface(pw, ph, &bgra);

            let meta = meta_override.unwrap_or_else(|| {
                let mut m = inspect_image(&img, None, None, None);
                if let Some(orig) = original_meta.borrow().as_ref() {
                    m.file_name = orig.file_name.clone();
                    m.format = orig.format.clone();
                    m.exif_entries = orig.exif_entries.clone();
                }
                m
            });

            let w = img.width();
            let h = img.height();

            syncing.set(true);
            spin_x.set_range(0.0, w as f64);
            spin_y.set_range(0.0, h as f64);
            spin_cw.set_range(0.0, w as f64);
            spin_ch.set_range(0.0, h as f64);
            spin_x.set_value(0.0);
            spin_y.set_value(0.0);
            spin_cw.set_value(w as f64);
            spin_ch.set_value(h as f64);
            spin_rw.set_value(w as f64);
            spin_rh.set_value(h as f64);
            syncing.set(false);

            *crop_rect.borrow_mut() = Some(CropRect { x: 0, y: 0, w, h });
            summary_pill.set_label(&meta.summary_pill());
            info_view.buffer().set_text(&meta.to_plain_text());

            *current_image.borrow_mut() = Some(img);
            *current_meta.borrow_mut() = Some(meta);

            undo_btn.set_sensitive(!undo_stack.borrow().is_empty());
            reset_btn.set_sensitive(true);
            copy_btn.set_sensitive(true);
            save_btn.set_sensitive(true);
            apply_crop_btn.set_sensitive(true);
            clear_crop_btn.set_sensitive(true);
            apply_resize_btn.set_sensitive(true);
            apply_upscale_btn.set_sensitive(true);
            rot_ccw_btn.set_sensitive(true);
            rot_cw_btn.set_sensitive(true);
            rot_180_btn.set_sensitive(true);
            flip_h_btn.set_sensitive(true);
            flip_v_btn.set_sensitive(true);
            export_save_btn.set_sensitive(true);
            copy_info_btn.set_sensitive(true);

            canvas.queue_draw();
        }
    };

    // Helper: push current image onto undo stack and run an async transform
    let push_undo_and_replace = {
        let current_image = current_image.clone();
        let undo_stack = undo_stack.clone();
        let apply_ui = apply_image_to_ui.clone();
        move |new_img: DynamicImage| {
            if let Some(prev) = current_image.borrow().clone() {
                let mut stack = undo_stack.borrow_mut();
                stack.push(prev);
                if stack.len() > 10 {
                    stack.remove(0);
                }
            }
            apply_ui(Arc::new(new_img), None);
        }
    };

    // Canvas drag-to-crop
    {
        let drag = GestureDrag::new();
        let start_px = Rc::new(Cell::new((0.0_f64, 0.0_f64)));
        let draw_rect_b = draw_rect.clone();
        let current_image_b = current_image.clone();
        let start_px_b = start_px.clone();

        drag.connect_drag_begin(move |_, x, y| {
            let (dx, dy, dw, dh) = draw_rect_b.get();
            if dw <= 0.0 || dh <= 0.0 {
                return;
            }
            let Some(img) = current_image_b.borrow().clone() else {
                return;
            };
            let px = ((x - dx) / dw).clamp(0.0, 1.0) * (img.width() as f64);
            let py = ((y - dy) / dh).clamp(0.0, 1.0) * (img.height() as f64);
            start_px_b.set((px, py));
        });

        let draw_rect_u = draw_rect;
        let current_image_u = current_image.clone();
        let crop_rect_u = crop_rect.clone();
        let aspect_dd_u = aspect_dd.clone();
        let syncing_u = syncing_spins.clone();
        let sx = spin_x.clone();
        let sy = spin_y.clone();
        let scw = spin_cw.clone();
        let sch = spin_ch.clone();
        let canvas_u = canvas.clone();

        drag.connect_drag_update(move |gesture, ox, oy| {
            let (dx, dy, dw, dh) = draw_rect_u.get();
            if dw <= 0.0 || dh <= 0.0 {
                return;
            }
            let Some(img) = current_image_u.borrow().clone() else {
                return;
            };
            let Some((bx, by)) = gesture.start_point() else {
                return;
            };
            let ex = ((bx + ox - dx) / dw).clamp(0.0, 1.0) * (img.width() as f64);
            let ey = ((by + oy - dy) / dh).clamp(0.0, 1.0) * (img.height() as f64);
            let (sx0, sy0) = start_px.get();

            let mut x0 = sx0.min(ex);
            let mut y0 = sy0.min(ey);
            let mut w = (ex - sx0).abs();
            let mut h = (ey - sy0).abs();

            if let Some(ratio) = aspect_ratio_value(aspect_dd_u.selected())
                && w > 1.0
                && h > 1.0
            {
                h = w / ratio;
                if y0 + h > (img.height() as f64) {
                    h = (img.height() as f64) - y0;
                    w = h * ratio;
                }
                if x0 + w > (img.width() as f64) {
                    w = (img.width() as f64) - x0;
                    h = w / ratio;
                }
                if ex < sx0 {
                    x0 = (sx0 - w).max(0.0);
                }
                if ey < sy0 {
                    y0 = (sy0 - h).max(0.0);
                }
            }

            let rx = x0.round() as u32;
            let ry = y0.round() as u32;
            let rw = (w.round() as u32).max(1).min(img.width().saturating_sub(rx));
            let rh = (h.round() as u32).max(1).min(img.height().saturating_sub(ry));

            *crop_rect_u.borrow_mut() = Some(CropRect {
                x: rx,
                y: ry,
                w: rw,
                h: rh,
            });
            syncing_u.set(true);
            sx.set_value(rx as f64);
            sy.set_value(ry as f64);
            scw.set_value(rw as f64);
            sch.set_value(rh as f64);
            syncing_u.set(false);
            canvas_u.queue_draw();
        });
        canvas.add_controller(drag);
    }

    // Crop spin button manual sync
    {
        let sync_crop_from_spins = {
            let crop_rect = crop_rect.clone();
            let syncing = syncing_spins.clone();
            let sx = spin_x.clone();
            let sy = spin_y.clone();
            let scw = spin_cw.clone();
            let sch = spin_ch.clone();
            let canvas = canvas.clone();
            move || {
                if syncing.get() {
                    return;
                }
                *crop_rect.borrow_mut() = Some(CropRect {
                    x: sx.value() as u32,
                    y: sy.value() as u32,
                    w: scw.value() as u32,
                    h: sch.value() as u32,
                });
                canvas.queue_draw();
            }
        };
        for sp in [&spin_x, &spin_y, &spin_cw, &spin_ch] {
            let f = sync_crop_from_spins.clone();
            sp.connect_value_changed(move |_| f());
        }
    }

    // Reset crop selection
    {
        let current_image = current_image.clone();
        let crop_rect = crop_rect.clone();
        let syncing = syncing_spins.clone();
        let sx = spin_x.clone();
        let sy = spin_y.clone();
        let scw = spin_cw.clone();
        let sch = spin_ch.clone();
        let canvas = canvas.clone();
        clear_crop_btn.connect_clicked(move |_| {
            if let Some(img) = current_image.borrow().as_ref() {
                let w = img.width();
                let h = img.height();
                *crop_rect.borrow_mut() = Some(CropRect { x: 0, y: 0, w, h });
                syncing.set(true);
                sx.set_value(0.0);
                sy.set_value(0.0);
                scw.set_value(w as f64);
                sch.set_value(h as f64);
                syncing.set(false);
                canvas.queue_draw();
            }
        });
    }

    // Apply Crop (background)
    {
        let current_image = current_image.clone();
        let sx = spin_x;
        let sy = spin_y;
        let scw = spin_cw;
        let sch = spin_ch;
        let op_gen = op_gen.clone();
        let st = status_lbl.clone();
        let push = push_undo_and_replace.clone();

        apply_crop_btn.connect_clicked(move |_| {
            let Some(img) = current_image.borrow().clone() else {
                return;
            };
            let x = sx.value() as u32;
            let y = sy.value() as u32;
            let w = scw.value() as u32;
            let h = sch.value() as u32;

            let next_gen = op_gen.get().wrapping_add(1);
            op_gen.set(next_gen);
            st.set_label(&format!("Cropping to {w}×{h}..."));

            let op_g = op_gen.clone();
            let st_c = st.clone();
            let push_c = push.clone();
            bg::run_task(
                move || crop_image(&img, x, y, w, h),
                move |res| {
                    if op_g.get() != next_gen {
                        return;
                    }
                    match res {
                        Ok(cropped) => {
                            let cw = cropped.width();
                            let ch = cropped.height();
                            push_c(cropped);
                            st_c.set_label(&format!("Cropped to {cw}×{ch}"));
                        }
                        Err(e) => st_c.set_label(&e),
                    }
                },
            );
        });
    }

    // Resize aspect lock & percentage buttons
    {
        let current_image = current_image.clone();
        let lock = lock_aspect_chk.clone();
        let syncing = syncing_spins.clone();
        let rh = spin_rh.clone();
        spin_rw.connect_value_changed(move |rw| {
            if syncing.get() || !lock.is_active() {
                return;
            }
            if let Some(img) = current_image.borrow().as_ref()
                && img.width() > 0
            {
                let new_h =
                    ((rw.value() * (img.height() as f64)) / (img.width() as f64)).round().max(1.0);
                syncing.set(true);
                rh.set_value(new_h);
                syncing.set(false);
            }
        });
    }
    {
        let current_image = current_image.clone();
        let lock = lock_aspect_chk;
        let syncing = syncing_spins.clone();
        let rw = spin_rw.clone();
        spin_rh.connect_value_changed(move |rh| {
            if syncing.get() || !lock.is_active() {
                return;
            }
            if let Some(img) = current_image.borrow().as_ref()
                && img.height() > 0
            {
                let new_w =
                    ((rh.value() * (img.width() as f64)) / (img.height() as f64)).round().max(1.0);
                syncing.set(true);
                rw.set_value(new_w);
                syncing.set(false);
            }
        });
    }

    for (btn, factor) in [
        (&pct_25, 0.25_f64),
        (&pct_50, 0.50),
        (&pct_75, 0.75),
        (&pct_150, 1.50),
        (&pct_200, 2.00),
    ] {
        let current_image = current_image.clone();
        let syncing = syncing_spins.clone();
        let rw = spin_rw.clone();
        let rh = spin_rh.clone();
        btn.connect_clicked(move |_| {
            if let Some(img) = current_image.borrow().as_ref() {
                syncing.set(true);
                rw.set_value(((img.width() as f64) * factor).round().max(1.0));
                rh.set_value(((img.height() as f64) * factor).round().max(1.0));
                syncing.set(false);
            }
        });
    }

    // Apply Resize (background)
    {
        let current_image = current_image.clone();
        let rw = spin_rw;
        let rh = spin_rh;
        let filter_dd = filter_dd;
        let op_gen = op_gen.clone();
        let st = status_lbl.clone();
        let push = push_undo_and_replace.clone();

        apply_resize_btn.connect_clicked(move |_| {
            let Some(img) = current_image.borrow().clone() else {
                return;
            };
            let tw = rw.value() as u32;
            let th = rh.value() as u32;
            let filter = match filter_dd.selected() {
                1 => ResizeFilter::CatmullRom,
                2 => ResizeFilter::Triangle,
                3 => ResizeFilter::Nearest,
                _ => ResizeFilter::Lanczos3,
            };
            let next_gen = op_gen.get().wrapping_add(1);
            op_gen.set(next_gen);
            st.set_label(&format!("Resizing to {tw}×{th}..."));

            let op_g = op_gen.clone();
            let st_c = st.clone();
            let push_c = push.clone();
            bg::run_task(
                move || resize_image(&img, tw, th, filter),
                move |res| {
                    if op_g.get() != next_gen {
                        return;
                    }
                    match res {
                        Ok(resized) => {
                            push_c(resized);
                            st_c.set_label(&format!("Resized to {tw}×{th}"));
                        }
                        Err(e) => st_c.set_label(&e),
                    }
                },
            );
        });
    }

    // Apply Upscale (background)
    {
        let current_image = current_image.clone();
        let up_scale_dd = up_scale_dd;
        let up_engine_dd = up_engine_dd;
        let op_gen = op_gen.clone();
        let st = status_lbl.clone();
        let push = push_undo_and_replace.clone();

        apply_upscale_btn.connect_clicked(move |_| {
            let Some(img) = current_image.borrow().clone() else {
                return;
            };
            let scale = match up_scale_dd.selected() {
                1 => 3,
                2 => 4,
                _ => 2,
            };
            let method = match up_engine_dd.selected() {
                1 => UpscaleMethod::Lanczos3,
                2 => UpscaleMethod::CatmullRom,
                3 => UpscaleMethod::Nearest,
                4 => UpscaleMethod::OnnxEspcn,
                5 => UpscaleMethod::RealEsrganPhoto,
                6 => UpscaleMethod::RealEsrganAnime,
                _ => UpscaleMethod::SmartDetail,
            };

            let next_gen = op_gen.get().wrapping_add(1);
            op_gen.set(next_gen);
            st.set_label(&format!("Upscaling {scale}×..."));

            let op_g = op_gen.clone();
            let st_c = st.clone();
            let push_c = push.clone();
            bg::run_task(
                move || upscale_image(&img, scale, method),
                move |res| {
                    if op_g.get() != next_gen {
                        return;
                    }
                    match res {
                        Ok(up) => {
                            let uw = up.width();
                            let uh = up.height();
                            push_c(up);
                            st_c.set_label(&format!("Upscaled {scale}× to {uw}×{uh}"));
                        }
                        Err(e) => st_c.set_label(&e),
                    }
                },
            );
        });
    }

    // Rotate / Flip buttons (background)
    for (btn, op, label) in [
        (&rot_ccw_btn, RotateOp::Ccw90, "Rotated 90° CCW"),
        (&rot_cw_btn, RotateOp::Cw90, "Rotated 90° CW"),
        (&rot_180_btn, RotateOp::Deg180, "Rotated 180°"),
        (&flip_h_btn, RotateOp::FlipH, "Flipped horizontally"),
        (&flip_v_btn, RotateOp::FlipV, "Flipped vertically"),
    ] {
        let current_image = current_image.clone();
        let op_gen = op_gen.clone();
        let st = status_lbl.clone();
        let push = push_undo_and_replace.clone();
        btn.connect_clicked(move |_| {
            let Some(img) = current_image.borrow().clone() else {
                return;
            };
            let next_gen = op_gen.get().wrapping_add(1);
            op_gen.set(next_gen);
            st.set_label("Transforming image...");

            let op_g = op_gen.clone();
            let st_c = st.clone();
            let push_c = push.clone();
            bg::run_task(
                move || Ok(transform_image(&img, op)),
                move |res| {
                    if op_g.get() != next_gen {
                        return;
                    }
                    match res {
                        Ok(out) => {
                            push_c(out);
                            st_c.set_label(label);
                        }
                        Err(e) => st_c.set_label(&e),
                    }
                },
            );
        });
    }

    // Undo & Reset
    {
        let undo_stack = undo_stack.clone();
        let apply_ui = apply_image_to_ui.clone();
        let st = status_lbl.clone();
        undo_btn.connect_clicked(move |_| {
            let prev = undo_stack.borrow_mut().pop();
            if let Some(img) = prev {
                apply_ui(img, None);
                st.set_label("Undid last change");
            }
        });
    }
    {
        let original_image = original_image.clone();
        let original_meta = original_meta.clone();
        let apply_ui = apply_image_to_ui.clone();
        let st = status_lbl.clone();
        reset_btn.connect_clicked(move |_| {
            if let Some(orig) = original_image.borrow().clone() {
                undo_stack.borrow_mut().clear();
                let meta = original_meta.borrow().clone();
                apply_ui(orig, meta);
                st.set_label("Reset to original image");
            }
        });
    }

    // Copy Info & Copy Image
    {
        let st = status_lbl.clone();
        copy_info_btn.connect_clicked(move |_| {
            if let Some(m) = current_meta.borrow().as_ref()
                && let Some(display) = gdk::Display::default()
            {
                display.clipboard().set_text(&m.to_plain_text());
                st.set_label("Copied image metadata to clipboard");
            }
        });
    }
    {
        let current_image = current_image.clone();
        let st = status_lbl.clone();
        copy_btn.connect_clicked(move |_| {
            let Some(img) = current_image.borrow().clone() else {
                return;
            };
            st.set_label("Copying image to clipboard...");
            let st_c = st.clone();
            bg::run_task(
                move || encode_image_bytes(&img, ExportImageFormat::Png, 95),
                move |res| match res {
                    Ok(bytes) => {
                        let gbytes = glib::Bytes::from_owned(bytes);
                        match gdk::Texture::from_bytes(&gbytes) {
                            Ok(tex) => {
                                if let Some(display) = gdk::Display::default() {
                                    display.clipboard().set_texture(&tex);
                                    st_c.set_label("Copied image to clipboard");
                                }
                            }
                            Err(e) => st_c.set_label(&format!("Clipboard error: {e}")),
                        }
                    }
                    Err(e) => st_c.set_label(&e),
                },
            );
        });
    }

    // Save / Export Image (both Save As... in toolbar and Save Exported Image... in Rotate/Export tab)
    let trigger_save = {
        let window = window.clone();
        let current_image = current_image.clone();
        let original_meta = original_meta.clone();
        let exp_fmt_dd = exp_fmt_dd;
        let jpeg_q_scale = jpeg_q_scale;
        let st = status_lbl.clone();

        move || {
            let Some(img) = current_image.borrow().clone() else {
                return;
            };
            let fmt = ExportImageFormat::from_index(exp_fmt_dd.selected());
            let quality = jpeg_q_scale.value().round() as u8;
            let stem = original_meta
                .borrow()
                .as_ref()
                .and_then(|m| {
                    std::path::Path::new(&m.file_name)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .map(|s| s.to_string())
                })
                .unwrap_or_else(|| "image".to_string());
            let suggested = format!("{stem}_edited.{}", fmt.ext());

            let st_c = st.clone();
            save_file_dialog(&window, "Save Image As", &suggested, move |path| {
                st_c.set_label("Encoding and saving image...");
                let st_done = st_c.clone();
                let img_c = img.clone();
                bg::run_task(
                    move || {
                        let bytes = encode_image_bytes(&img_c, fmt, quality)?;
                        std::fs::write(&path, bytes).map_err(|e| format!("Save error: {e}"))?;
                        Ok(path)
                    },
                    move |res| match res {
                        Ok(p) => st_done.set_label(&format!("Saved {}", p.display())),
                        Err(e) => st_done.set_label(&e),
                    },
                );
            });
        }
    };

    {
        let ts = trigger_save.clone();
        save_btn.connect_clicked(move |_| ts());
    }
    {
        let ts = trigger_save;
        export_save_btn.connect_clicked(move |_| ts());
    }

    // Load Image from Path (background)
    let load_image_path = {
        let original_image = original_image.clone();
        let original_meta = original_meta.clone();
        let apply_ui = apply_image_to_ui.clone();
        let op_gen = op_gen.clone();
        let st = status_lbl.clone();

        move |path: PathBuf| {
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("image")
                .to_string();
            let next_gen = op_gen.get().wrapping_add(1);
            op_gen.set(next_gen);
            st.set_label(&format!("Loading {name}..."));

            let orig_img_c = original_image.clone();
            let orig_meta_c = original_meta.clone();
            let apply_c = apply_ui.clone();
            let op_g = op_gen.clone();
            let st_c = st.clone();

            bg::run_task(
                move || {
                    let bytes =
                        std::fs::read(&path).map_err(|e| format!("Failed to read file: {e}"))?;
                    let img = image::load_from_memory(&bytes)
                        .map_err(|e| format!("Failed to decode image: {e}"))?;
                    let meta = inspect_image(&img, Some(&path), Some(&bytes), None);
                    Ok((Arc::new(img), meta))
                },
                move |res| {
                    if op_g.get() != next_gen {
                        return;
                    }
                    match res {
                        Ok((img, meta)) => {
                            let fname = meta.file_name.clone();
                            *orig_img_c.borrow_mut() = Some(img.clone());
                            *orig_meta_c.borrow_mut() = Some(meta.clone());
                            apply_c(img, Some(meta));
                            st_c.set_label(&format!("Loaded {fname}"));
                        }
                        Err(e) => st_c.set_label(&e),
                    }
                },
            );
        }
    };

    // Paste Image from Clipboard (background)
    let paste_clipboard_image = {
        let original_image = original_image.clone();
        let original_meta = original_meta.clone();
        let op_gen = op_gen.clone();
        let apply_ui = apply_image_to_ui;
        let st = status_lbl.clone();

        move || {
            let Some(display) = gdk::Display::default() else {
                st.set_label("Clipboard unavailable");
                return;
            };
            let orig_img_c = original_image.clone();
            let orig_meta_c = original_meta.clone();
            let apply_c = apply_ui.clone();
            let op_g = op_gen.clone();
            let st_c = st.clone();

            display
                .clipboard()
                .read_texture_async(gio::Cancellable::NONE, move |res| match res {
                    Ok(Some(tex)) => {
                        let bytes = tex.save_to_png_bytes().as_ref().to_vec();
                        let next_gen = op_g.get().wrapping_add(1);
                        op_g.set(next_gen);
                        st_c.set_label("Decoding pasted image...");

                        let orig_img2 = orig_img_c.clone();
                        let orig_meta2 = orig_meta_c.clone();
                        let apply2 = apply_c.clone();
                        let op_g2 = op_g.clone();
                        let st2 = st_c.clone();

                        bg::run_task(
                            move || {
                                let img = image::load_from_memory(&bytes)
                                    .map_err(|e| format!("Decode error: {e}"))?;
                                let meta = inspect_image(
                                    &img,
                                    None,
                                    Some(&bytes),
                                    Some("clipboard.png"),
                                );
                                Ok((Arc::new(img), meta))
                            },
                            move |dec_res| {
                                if op_g2.get() != next_gen {
                                    return;
                                }
                                match dec_res {
                                    Ok((img, meta)) => {
                                        *orig_img2.borrow_mut() = Some(img.clone());
                                        *orig_meta2.borrow_mut() = Some(meta.clone());
                                        apply2(img, Some(meta));
                                        st2.set_label("Loaded image from clipboard");
                                    }
                                    Err(e) => st2.set_label(&e),
                                }
                            },
                        );
                    }
                    Ok(None) => st_c.set_label("Clipboard does not contain an image"),
                    Err(e) => st_c.set_label(&format!("Clipboard error: {e}")),
                });
        }
    };

    // Multi-extension Batch Converter handlers
    let batch_files: Rc<RefCell<Vec<PathBuf>>> = Rc::new(RefCell::new(Vec::new()));
    let batch_output_dir: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(None));

    {
        let lbl = conv_q_lbl;
        conv_q_scale.connect_value_changed(move |s| {
            lbl.set_label(&format!("JPEG Quality: {:.0}", s.value()));
        });
    }

    {
        let window = window.clone();
        let batch_files = batch_files.clone();
        let conv_src_lbl = conv_src_lbl.clone();
        conv_add_files_btn.connect_clicked(move |_| {
            #[allow(deprecated)]
            let dialog = FileChooserNative::builder()
                .title("Select Images to Convert")
                .action(FileChooserAction::Open)
                .select_multiple(true)
                .transient_for(&window)
                .modal(true)
                .build();

            let filter = FileFilter::new();
            filter.set_name(Some("Image Files"));
            for pat in [
                "*.png", "*.jpg", "*.jpeg", "*.webp", "*.bmp", "*.gif", "*.tif", "*.tiff", "*.ico",
                "*.tga", "*.ppm", "*.pgm", "*.pbm",
            ] {
                filter.add_pattern(pat);
            }
            dialog.add_filter(&filter);

            let all_filter = FileFilter::new();
            all_filter.set_name(Some("All Files"));
            all_filter.add_pattern("*");
            dialog.add_filter(&all_filter);

            #[allow(deprecated)]
            let holder: Rc<RefCell<Option<FileChooserNative>>> =
                Rc::new(RefCell::new(Some(dialog.clone())));
            let holder_clone = holder.clone();
            let files_ref = batch_files.clone();
            let src_lbl = conv_src_lbl.clone();

            dialog.connect_response(move |dlg, resp| {
                if resp == ResponseType::Accept {
                    let list = dlg.files();
                    let mut guard = files_ref.borrow_mut();
                    for i in 0..list.n_items() {
                        if let Some(path) = list
                            .item(i)
                            .and_then(|obj| obj.downcast::<gio::File>().ok())
                            .and_then(|f| f.path())
                            && !guard.contains(&path)
                        {
                            guard.push(path);
                        }
                    }
                    let count = guard.len();
                    if count == 0 {
                        src_lbl.set_label("Source: Current image (if opened)");
                    } else {
                        src_lbl.set_label(&format!("Source: {count} file(s) queued"));
                    }
                }
                let _ = holder_clone.borrow_mut().take();
            });

            dialog.show();
        });
    }

    {
        let batch_files = batch_files.clone();
        let conv_src_lbl = conv_src_lbl;
        conv_clear_files_btn.connect_clicked(move |_| {
            batch_files.borrow_mut().clear();
            conv_src_lbl.set_label("Source: Current image (if opened)");
        });
    }

    {
        let checks = conv_fmt_checks.clone();
        conv_web_btn.connect_clicked(move |_| {
            for (fmt, chk) in &checks {
                chk.set_active(matches!(
                    fmt,
                    ExportImageFormat::Png | ExportImageFormat::Jpeg | ExportImageFormat::Webp
                ));
            }
        });
    }
    {
        let checks = conv_fmt_checks.clone();
        conv_all_btn.connect_clicked(move |_| {
            for (_, chk) in &checks {
                chk.set_active(true);
            }
        });
    }
    {
        let checks = conv_fmt_checks.clone();
        conv_none_btn.connect_clicked(move |_| {
            for (_, chk) in &checks {
                chk.set_active(false);
            }
        });
    }

    {
        let window = window.clone();
        let batch_output_dir = batch_output_dir.clone();
        let conv_out_lbl = conv_out_lbl.clone();
        conv_pick_dir_btn.connect_clicked(move |_| {
            #[allow(deprecated)]
            let dialog = FileChooserNative::builder()
                .title("Select Output Folder")
                .action(FileChooserAction::SelectFolder)
                .transient_for(&window)
                .modal(true)
                .build();

            #[allow(deprecated)]
            let holder: Rc<RefCell<Option<FileChooserNative>>> =
                Rc::new(RefCell::new(Some(dialog.clone())));
            let holder_clone = holder.clone();
            let dir_ref = batch_output_dir.clone();
            let out_lbl = conv_out_lbl.clone();

            dialog.connect_response(move |dlg, resp| {
                if resp == ResponseType::Accept
                    && let Some(path) = dlg.file().and_then(|f| f.path())
                {
                    out_lbl.set_label(&path.display().to_string());
                    *dir_ref.borrow_mut() = Some(path);
                }
                let _ = holder_clone.borrow_mut().take();
            });

            dialog.show();
        });
    }

    {
        let batch_output_dir = batch_output_dir.clone();
        let conv_out_lbl = conv_out_lbl;
        conv_reset_dir_btn.connect_clicked(move |_| {
            *batch_output_dir.borrow_mut() = None;
            conv_out_lbl.set_label("Same as source folder");
        });
    }

    {
        let batch_files = batch_files;
        let batch_output_dir = batch_output_dir;
        let checks = conv_fmt_checks;
        let current_image = current_image;
        let original_meta = original_meta;
        let conv_q_scale = conv_q_scale;
        let conv_overwrite_chk = conv_overwrite_chk;
        let conv_run_btn = conv_run_btn.clone();
        let conv_result_lbl = conv_result_lbl;
        let st = status_lbl.clone();

        conv_run_btn.connect_clicked(move |btn| {
            let formats: Vec<ExportImageFormat> = checks
                .iter()
                .filter(|(_, chk)| chk.is_active())
                .map(|(fmt, _)| *fmt)
                .collect();
            if formats.is_empty() {
                conv_result_lbl.set_label("Select at least one target extension.");
                st.set_label("Select at least one target extension");
                return;
            }

            let queued_paths = batch_files.borrow().clone();
            let inputs: Vec<BatchConvertInput> = if !queued_paths.is_empty() {
                queued_paths
                    .into_iter()
                    .map(BatchConvertInput::FilePath)
                    .collect()
            } else if let Some(img) = current_image.borrow().clone() {
                let stem = original_meta
                    .borrow()
                    .as_ref()
                    .and_then(|m| {
                        std::path::Path::new(&m.file_name)
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .map(|s| s.to_string())
                    })
                    .unwrap_or_else(|| "image".to_string());
                vec![BatchConvertInput::InMemory { stem, image: img }]
            } else {
                conv_result_lbl
                    .set_label("Add image files above or open an image in Image Studio first.");
                st.set_label("No source image selected for conversion");
                return;
            };

            let out_dir = batch_output_dir.borrow().clone();
            let quality = conv_q_scale.value().round() as u8;
            let overwrite = conv_overwrite_chk.is_active();
            let total_targets = inputs.len() * formats.len();

            btn.set_sensitive(false);
            conv_result_lbl.set_label(&format!("Converting {total_targets} output file(s)..."));
            st.set_label(&format!("Converting {total_targets} image output(s)..."));

            let btn_done = btn.clone();
            let res_lbl = conv_result_lbl.clone();
            let st_done = st.clone();
            bg::run_task(
                move || {
                    convert_images_to_formats(
                        &inputs,
                        &formats,
                        out_dir.as_deref(),
                        quality,
                        overwrite,
                    )
                },
                move |res| {
                    btn_done.set_sensitive(true);
                    match res {
                        Ok(report) => {
                            let written = report.written_files.len();
                            let err_count = report.errors.len();
                            let msg = if err_count == 0 {
                                if let Some(first) = report.written_files.first() {
                                    format!(
                                        "Done: wrote {written} file(s) from {} source(s). First: {}",
                                        report.total_inputs,
                                        first.display()
                                    )
                                } else {
                                    format!("Done: wrote {written} file(s).")
                                }
                            } else {
                                format!(
                                    "Wrote {written} file(s) with {err_count} error(s): {}",
                                    report.errors.first().cloned().unwrap_or_default()
                                )
                            };
                            res_lbl.set_label(&msg);
                            st_done.set_label(&msg);
                        }
                        Err(err) => {
                            res_lbl.set_label(&err);
                            st_done.set_label(&err);
                        }
                    }
                },
            );
        });
    }

    // Open & Paste buttons
    {
        let window = window.clone();
        let lp = load_image_path.clone();
        open_btn.connect_clicked(move |_| {
            let lp_c = lp.clone();
            open_file_dialog(
                &window,
                "Open Image",
                "Image Files",
                &[
                    "*.png", "*.jpg", "*.jpeg", "*.webp", "*.bmp", "*.gif", "*.tif", "*.tiff",
                    "*.ico", "*.tga", "*.ppm", "*.pgm", "*.pbm",
                ],
                lp_c,
            );
        });
    }
    {
        let paste = paste_clipboard_image.clone();
        paste_btn.connect_clicked(move |_| paste());
    }

    // Drag-and-Drop onto Image Studio
    let drop_target = DropTarget::new(glib::Type::INVALID, gdk::DragAction::COPY);
    drop_target.set_propagation_phase(PropagationPhase::Capture);
    drop_target.set_types(&[gdk::FileList::static_type(), gio::File::static_type()]);
    {
        let r_weak = root.downgrade();
        drop_target.connect_enter(move |_, _, _| {
            if let Some(r) = r_weak.upgrade() {
                r.add_css_class("drop-active");
            }
            gdk::DragAction::COPY
        });
    }
    {
        let r_weak = root.downgrade();
        drop_target.connect_leave(move |_| {
            if let Some(r) = r_weak.upgrade() {
                r.remove_css_class("drop-active");
            }
        });
    }
    {
        let r_weak = root.downgrade();
        let lp = load_image_path;
        drop_target.connect_drop(move |_, value, _, _| {
            if let Some(r) = r_weak.upgrade() {
                r.remove_css_class("drop-active");
            }
            let file = if let Ok(list) = value.get::<gdk::FileList>() {
                list.files().into_iter().next()
            } else {
                value.get::<gio::File>().ok()
            };
            if let Some(path) = file.and_then(|f| f.path()) {
                lp(path);
                return true;
            }
            false
        });
    }
    root.add_controller(drop_target);

    // Ctrl+V shortcut
    let key_ctrl = EventControllerKey::new();
    {
        let win_weak = window.downgrade();
        let paste = paste_clipboard_image;
        key_ctrl.connect_key_pressed(move |_, key, _, state| {
            if let Some(win) = win_weak.upgrade()
                && let Some(focus) = gtk4::prelude::GtkWindowExt::focus(&win)
                && (focus.is::<Editable>() || focus.is::<TextView>() || focus.is::<Text>())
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
    root.add_controller(key_ctrl);

    root
}
