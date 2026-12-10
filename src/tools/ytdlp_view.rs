use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    Align, ApplicationWindow, Box as GtkBox, Button, CheckButton, DropDown, Entry, Label,
    ListBox, ListBoxRow, Orientation, Paned, Picture, ResponseType, ScrolledWindow,
    SelectionMode, Stack, StackTransitionType, StringList, TextView, ToggleButton, WrapMode,
    pango,
};

#[allow(deprecated)]
use gtk4::{FileChooserAction, FileChooserNative};

use crate::bg;
use crate::tools::audio::save_file_dialog;
use crate::tools::ytdlp::{
    DownloadMode, DownloadRequest, DownloadUpdate, FormatKind, MediaFormat, MediaInfo,
    OutputConversion, build_ytdlp_args, default_downloads_dir, detect_tools_summary,
    fetch_media_info, fetch_thumbnail_png, find_ffmpeg, format_count, spawn_download,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum FormatFilter {
    All,
    VideoAndAudio,
    VideoOnly,
    AudioOnly,
}

pub fn build_ytdlp_view(window: &ApplicationWindow) -> GtkBox {
    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .hexpand(true)
        .vexpand(true)
        .build();

    // --- Top URL Bar ---
    let url_bar = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .css_classes(["toolbar-bar"])
        .build();

    let url_entry = Entry::builder()
        .placeholder_text("Paste YouTube or supported platform URL...")
        .hexpand(true)
        .build();

    let paste_btn = Button::builder()
        .icon_name("edit-paste-symbolic")
        .label("Paste")
        .tooltip_text("Paste URL from clipboard and fetch")
        .build();

    let fetch_btn = Button::builder()
        .icon_name("system-search-symbolic")
        .label("Fetch Info")
        .css_classes(["suggested-action"])
        .tooltip_text("Extract thumbnail, metadata, and available formats")
        .build();

    let platform_badge = Label::builder()
        .label("yt-dlp")
        .css_classes(["badge-pill", "dim-label"])
        .build();

    url_bar.append(&url_entry);
    url_bar.append(&paste_btn);
    url_bar.append(&fetch_btn);
    url_bar.append(&platform_badge);

    // --- Upper Metadata & Thumbnail Panel ---
    let upper_box = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(12)
        .css_classes(["panel-card"])
        .build();

    // Left: Thumbnail preview + selector + save/copy
    let thumb_col = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(8)
        .width_request(300)
        .build();

    let thumb_frame = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .height_request(168)
        .css_classes(["canvas-frame"])
        .build();

    let thumb_hint = Label::builder()
        .label("Thumbnail preview")
        .valign(Align::Center)
        .halign(Align::Center)
        .vexpand(true)
        .css_classes(["dim-label"])
        .build();

    let thumb_picture = Picture::builder()
        .can_shrink(true)
        .hexpand(true)
        .vexpand(true)
        .visible(false)
        .build();

    thumb_frame.append(&thumb_hint);
    thumb_frame.append(&thumb_picture);

    let thumb_dd = DropDown::from_strings(&["No thumbnails loaded"]);
    thumb_dd.set_sensitive(false);

    let thumb_actions = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(6)
        .build();

    let save_thumb_btn = Button::builder()
        .label("Save Thumbnail…")
        .icon_name("document-save-symbolic")
        .hexpand(true)
        .sensitive(false)
        .build();
    let copy_thumb_btn = Button::builder()
        .label("Copy Image")
        .icon_name("edit-copy-symbolic")
        .sensitive(false)
        .build();
    thumb_actions.append(&save_thumb_btn);
    thumb_actions.append(&copy_thumb_btn);

    thumb_col.append(&thumb_frame);
    thumb_col.append(&thumb_dd);
    thumb_col.append(&thumb_actions);

    // Right: Metadata tabs (Overview | Description | Raw JSON)
    let meta_col = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(8)
        .hexpand(true)
        .build();

    let meta_header = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();

    let meta_tabs = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .css_classes(["linked"])
        .build();
    let tab_overview_btn = ToggleButton::builder()
        .label("Overview")
        .active(true)
        .build();
    let tab_desc_btn = ToggleButton::builder().label("Description").build();
    let tab_json_btn = ToggleButton::builder().label("Raw JSON").build();
    tab_desc_btn.set_group(Some(&tab_overview_btn));
    tab_json_btn.set_group(Some(&tab_overview_btn));
    meta_tabs.append(&tab_overview_btn);
    meta_tabs.append(&tab_desc_btn);
    meta_tabs.append(&tab_json_btn);

    let copy_title_btn = Button::builder()
        .label("Copy Title")
        .sensitive(false)
        .build();
    let copy_desc_btn = Button::builder()
        .label("Copy Desc")
        .sensitive(false)
        .build();
    let export_json_btn = Button::builder()
        .label("Export JSON…")
        .sensitive(false)
        .build();

    let meta_spacer = GtkBox::builder().hexpand(true).build();
    meta_header.append(&meta_tabs);
    meta_header.append(&meta_spacer);
    meta_header.append(&copy_title_btn);
    meta_header.append(&copy_desc_btn);
    meta_header.append(&export_json_btn);

    let meta_stack = Stack::builder()
        .transition_type(StackTransitionType::Crossfade)
        .hexpand(true)
        .vexpand(true)
        .build();

    // Overview page
    let overview_box = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(6)
        .build();

    let title_lbl = Label::builder()
        .label("Enter a URL above to extract title, thumbnail, description, metadata, and formats.")
        .xalign(0.0)
        .wrap(true)
        .selectable(true)
        .css_classes(["heading"])
        .build();

    let channel_lbl = Label::builder()
        .label("")
        .xalign(0.0)
        .selectable(true)
        .css_classes(["dim-label"])
        .build();

    let stats_lbl = Label::builder()
        .label("")
        .xalign(0.0)
        .selectable(true)
        .css_classes(["mono-value", "dim-label"])
        .build();

    let tags_lbl = Label::builder()
        .label("")
        .xalign(0.0)
        .wrap(true)
        .selectable(true)
        .css_classes(["dim-label"])
        .build();

    overview_box.append(&title_lbl);
    overview_box.append(&channel_lbl);
    overview_box.append(&stats_lbl);
    overview_box.append(&tags_lbl);

    let overview_scroll = ScrolledWindow::builder()
        .hexpand(true)
        .vexpand(true)
        .child(&overview_box)
        .build();

    // Description page
    let desc_view = TextView::builder()
        .wrap_mode(WrapMode::WordChar)
        .editable(false)
        .top_margin(6)
        .bottom_margin(6)
        .left_margin(8)
        .right_margin(8)
        .build();
    let desc_scroll = ScrolledWindow::builder()
        .hexpand(true)
        .vexpand(true)
        .child(&desc_view)
        .css_classes(["frame"])
        .build();

    // Raw JSON page
    let json_view = TextView::builder()
        .wrap_mode(WrapMode::WordChar)
        .editable(false)
        .monospace(true)
        .top_margin(6)
        .bottom_margin(6)
        .left_margin(8)
        .right_margin(8)
        .css_classes(["markdown-raw-editor"])
        .build();
    let json_scroll = ScrolledWindow::builder()
        .hexpand(true)
        .vexpand(true)
        .child(&json_view)
        .css_classes(["frame"])
        .build();

    meta_stack.add_named(&overview_scroll, Some("overview"));
    meta_stack.add_named(&desc_scroll, Some("description"));
    meta_stack.add_named(&json_scroll, Some("json"));

    meta_col.append(&meta_header);
    meta_col.append(&meta_stack);

    upper_box.append(&thumb_col);
    upper_box.append(&meta_col);

    // --- Lower Downloader & Converter Panel ---
    let lower_box = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(8)
        .vexpand(true)
        .css_classes(["panel-card"])
        .build();

    // Options Row
    let opts_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();

    let mode_lbl = Label::builder()
        .label("Mode:")
        .css_classes(["dim-label"])
        .build();
    let mode_dd = DropDown::from_strings(&[
        "Best Video + Audio",
        "Best Audio Only",
        "Selected Format",
    ]);
    mode_dd.set_selected(0);

    let conv_lbl = Label::builder()
        .label("Convert:")
        .css_classes(["dim-label"])
        .margin_start(4)
        .build();
    let conv_labels = [
        "Original (No Convert)",
        "MP4 (Video)",
        "MKV (Video)",
        "WEBM (Video)",
        "MOV (Video)",
        "MP3 (Audio)",
        "M4A (Audio)",
        "FLAC (Audio)",
        "WAV (Audio)",
        "OPUS (Audio)",
        "OGG (Audio)",
        "AAC (Audio)",
    ];
    let conv_values = [
        OutputConversion::Original,
        OutputConversion::Mp4,
        OutputConversion::Mkv,
        OutputConversion::Webm,
        OutputConversion::Mov,
        OutputConversion::Mp3,
        OutputConversion::M4a,
        OutputConversion::Flac,
        OutputConversion::Wav,
        OutputConversion::Opus,
        OutputConversion::Ogg,
        OutputConversion::Aac,
    ];
    let conv_dd = DropDown::from_strings(&conv_labels);
    conv_dd.set_selected(0);

    let embed_meta_chk = CheckButton::builder()
        .label("Embed Metadata")
        .active(true)
        .build();
    let embed_thumb_chk = CheckButton::builder()
        .label("Embed Thumbnail")
        .active(true)
        .build();

    opts_row.append(&mode_lbl);
    opts_row.append(&mode_dd);
    opts_row.append(&conv_lbl);
    opts_row.append(&conv_dd);
    opts_row.append(&embed_meta_chk);
    opts_row.append(&embed_thumb_chk);

    // Output folder & download actions
    let dl_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();

    let initial_dir = default_downloads_dir();
    let folder_lbl = Label::builder()
        .label(format!("Save to: {}", initial_dir.display()))
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(pango::EllipsizeMode::Middle)
        .css_classes(["mono-value", "dim-label"])
        .build();

    let folder_btn = Button::builder()
        .label("Folder…")
        .icon_name("folder-open-symbolic")
        .build();

    let download_btn = Button::builder()
        .label("Download")
        .icon_name("folder-download-symbolic")
        .css_classes(["suggested-action"])
        .sensitive(false)
        .build();

    let cancel_btn = Button::builder()
        .label("Cancel")
        .css_classes(["destructive-action"])
        .sensitive(false)
        .build();

    dl_row.append(&folder_lbl);
    dl_row.append(&folder_btn);
    dl_row.append(&download_btn);
    dl_row.append(&cancel_btn);

    // Format filter bar + list
    let fmt_bar = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();

    let fmt_filter_box = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .css_classes(["linked"])
        .build();
    let f_all_btn = ToggleButton::builder().label("All").active(true).build();
    let f_va_btn = ToggleButton::builder().label("Video + Audio").build();
    let f_v_btn = ToggleButton::builder().label("Video Only").build();
    let f_a_btn = ToggleButton::builder().label("Audio Only").build();
    f_va_btn.set_group(Some(&f_all_btn));
    f_v_btn.set_group(Some(&f_all_btn));
    f_a_btn.set_group(Some(&f_all_btn));
    fmt_filter_box.append(&f_all_btn);
    fmt_filter_box.append(&f_va_btn);
    fmt_filter_box.append(&f_v_btn);
    fmt_filter_box.append(&f_a_btn);

    let fmt_count_lbl = Label::builder()
        .label("Available formats (0)")
        .xalign(1.0)
        .hexpand(true)
        .css_classes(["dim-label"])
        .build();

    fmt_bar.append(&fmt_filter_box);
    fmt_bar.append(&fmt_count_lbl);

    let formats_list = ListBox::builder()
        .selection_mode(SelectionMode::Single)
        .css_classes(["boxed-list"])
        .build();
    let formats_scroll = ScrolledWindow::builder()
        .vexpand(true)
        .hexpand(true)
        .child(&formats_list)
        .build();

    lower_box.append(&opts_row);
    lower_box.append(&dl_row);
    lower_box.append(&fmt_bar);
    lower_box.append(&formats_scroll);

    // Main vertical paned inside content area
    let body_paned = Paned::builder()
        .orientation(Orientation::Vertical)
        .start_child(&upper_box)
        .end_child(&lower_box)
        .position(265)
        .margin_top(10)
        .margin_bottom(10)
        .margin_start(12)
        .margin_end(12)
        .resize_start_child(false)
        .resize_end_child(true)
        .hexpand(true)
        .vexpand(true)
        .build();

    // Bottom Status Bar
    let status_bar = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .css_classes(["status-bar"])
        .build();
    let status_lbl = Label::builder()
        .label(detect_tools_summary())
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(pango::EllipsizeMode::End)
        .css_classes(["dim-label", "mono-value"])
        .build();
    status_bar.append(&status_lbl);

    root.append(&url_bar);
    root.append(&body_paned);
    root.append(&status_bar);

    // --- Shared UI State ---
    let current_info: Rc<RefCell<Option<MediaInfo>>> = Rc::new(RefCell::new(None));
    let current_thumb_png: Rc<RefCell<Option<Vec<u8>>>> = Rc::new(RefCell::new(None));
    let current_thumb_texture: Rc<RefCell<Option<gdk::Texture>>> = Rc::new(RefCell::new(None));
    let output_dir: Rc<RefCell<PathBuf>> = Rc::new(RefCell::new(initial_dir));
    let active_filter = Rc::new(Cell::new(FormatFilter::All));
    let displayed_formats: Rc<RefCell<Vec<MediaFormat>>> = Rc::new(RefCell::new(Vec::new()));
    let selected_format: Rc<RefCell<Option<(String, FormatKind)>>> = Rc::new(RefCell::new(None));
    let fetch_gen = Rc::new(Cell::new(0_u64));
    let thumb_gen = Rc::new(Cell::new(0_u64));
    let is_downloading = Rc::new(Cell::new(false));
    let cancel_flag: Rc<RefCell<Option<Arc<AtomicBool>>>> = Rc::new(RefCell::new(None));
    let syncing_thumbs = Rc::new(Cell::new(false));

    // Meta tab switching
    {
        let st = meta_stack.clone();
        tab_overview_btn.connect_toggled(move |b| {
            if b.is_active() {
                st.set_visible_child_name("overview");
            }
        });
    }
    {
        let st = meta_stack.clone();
        tab_desc_btn.connect_toggled(move |b| {
            if b.is_active() {
                st.set_visible_child_name("description");
            }
        });
    }
    {
        let st = meta_stack;
        tab_json_btn.connect_toggled(move |b| {
            if b.is_active() {
                st.set_visible_child_name("json");
            }
        });
    }

    // Format list rebuild helper
    let rebuild_formats = {
        let info_ref = current_info.clone();
        let filter_ref = active_filter.clone();
        let list_box = formats_list.clone();
        let disp_ref = displayed_formats.clone();
        let sel_ref = selected_format.clone();
        let count_lbl = fmt_count_lbl.clone();

        move || {
            while let Some(child) = list_box.first_child() {
                list_box.remove(&child);
            }
            disp_ref.borrow_mut().clear();
            *sel_ref.borrow_mut() = None;

            let info_guard = info_ref.borrow();
            let Some(info) = info_guard.as_ref() else {
                count_lbl.set_label("Available formats (0)");
                return;
            };

            let f = filter_ref.get();
            let filtered: Vec<MediaFormat> = info
                .formats
                .iter()
                .filter(|fmt| match f {
                    FormatFilter::All => true,
                    FormatFilter::VideoAndAudio => fmt.kind() == FormatKind::VideoAndAudio,
                    FormatFilter::VideoOnly => fmt.kind() == FormatKind::VideoOnly,
                    FormatFilter::AudioOnly => fmt.kind() == FormatKind::AudioOnly,
                })
                .cloned()
                .collect();

            count_lbl.set_label(&format!("Available formats ({})", filtered.len()));
            for fmt in &filtered {
                let lbl = Label::builder()
                    .label(fmt.display_label())
                    .xalign(0.0)
                    .ellipsize(pango::EllipsizeMode::End)
                    .margin_top(6)
                    .margin_bottom(6)
                    .margin_start(8)
                    .margin_end(8)
                    .css_classes(["mono-value"])
                    .build();
                let row = ListBoxRow::builder().child(&lbl).build();
                list_box.append(&row);
            }
            *disp_ref.borrow_mut() = filtered;
        }
    };

    // Format row selection
    {
        let disp_ref = displayed_formats;
        let sel_ref = selected_format.clone();
        let mode_dd = mode_dd.clone();
        formats_list.connect_row_selected(move |_, row| {
            let Some(row) = row else {
                *sel_ref.borrow_mut() = None;
                return;
            };
            let idx = row.index();
            if idx >= 0
                && let Some(fmt) = disp_ref.borrow().get(idx as usize)
            {
                *sel_ref.borrow_mut() = Some((fmt.format_id.clone(), fmt.kind()));
                if mode_dd.selected() != 2 {
                    mode_dd.set_selected(2);
                }
            }
        });
    }

    // Format filter buttons
    {
        let f_ref = active_filter.clone();
        let reb = rebuild_formats.clone();
        f_all_btn.connect_toggled(move |b| {
            if b.is_active() {
                f_ref.set(FormatFilter::All);
                reb();
            }
        });
    }
    {
        let f_ref = active_filter.clone();
        let reb = rebuild_formats.clone();
        f_va_btn.connect_toggled(move |b| {
            if b.is_active() {
                f_ref.set(FormatFilter::VideoAndAudio);
                reb();
            }
        });
    }
    {
        let f_ref = active_filter.clone();
        let reb = rebuild_formats.clone();
        f_v_btn.connect_toggled(move |b| {
            if b.is_active() {
                f_ref.set(FormatFilter::VideoOnly);
                reb();
            }
        });
    }
    {
        let f_ref = active_filter;
        let reb = rebuild_formats.clone();
        f_a_btn.connect_toggled(move |b| {
            if b.is_active() {
                f_ref.set(FormatFilter::AudioOnly);
                reb();
            }
        });
    }

    // Thumbnail loader helper
    let load_thumbnail_url = {
        let thumb_gen = thumb_gen.clone();
        let thumb_picture = thumb_picture.clone();
        let thumb_hint = thumb_hint.clone();
        let thumb_png_ref = current_thumb_png.clone();
        let thumb_tex_ref = current_thumb_texture.clone();
        let save_thumb = save_thumb_btn.clone();
        let copy_thumb = copy_thumb_btn.clone();
        let status_lbl = status_lbl.clone();

        move |url: String| {
            let next_gen = thumb_gen.get().wrapping_add(1);
            thumb_gen.set(next_gen);
            status_lbl.set_label("Loading thumbnail...");

            let t_gen = thumb_gen.clone();
            let pic = thumb_picture.clone();
            let hint = thumb_hint.clone();
            let png_ref = thumb_png_ref.clone();
            let tex_ref = thumb_tex_ref.clone();
            let save_b = save_thumb.clone();
            let copy_b = copy_thumb.clone();
            let st = status_lbl.clone();

            bg::run_task(
                move || fetch_thumbnail_png(&url),
                move |res| {
                    if t_gen.get() != next_gen {
                        return;
                    }
                    match res {
                        Ok((_raw, png_bytes)) => {
                            let gbytes = glib::Bytes::from_owned(png_bytes.clone());
                            match gdk::Texture::from_bytes(&gbytes) {
                                Ok(tex) => {
                                    pic.set_paintable(Some(&tex));
                                    pic.set_visible(true);
                                    hint.set_visible(false);
                                    *png_ref.borrow_mut() = Some(png_bytes);
                                    *tex_ref.borrow_mut() = Some(tex);
                                    save_b.set_sensitive(true);
                                    copy_b.set_sensitive(true);
                                    st.set_label("Metadata & thumbnail ready");
                                }
                                Err(e) => st.set_label(&format!("Thumbnail display error: {e}")),
                            }
                        }
                        Err(e) => st.set_label(&e),
                    }
                },
            );
        }
    };

    // Thumbnail resolution dropdown change
    {
        let syncing = syncing_thumbs.clone();
        let info_ref = current_info.clone();
        let load_thumb = load_thumbnail_url.clone();
        thumb_dd.connect_selected_notify(move |dd| {
            if syncing.get() {
                return;
            }
            let idx = dd.selected() as usize;
            let url_opt = info_ref
                .borrow()
                .as_ref()
                .and_then(|i| i.thumbnails.get(idx))
                .map(|t| t.url.clone());
            if let Some(url) = url_opt {
                load_thumb(url);
            }
        });
    }

    // Fetch metadata helper
    let trigger_fetch = {
        let url_entry = url_entry.clone();
        let fetch_gen = fetch_gen.clone();
        let status_lbl = status_lbl.clone();
        let current_info = current_info.clone();
        let platform_badge = platform_badge.clone();
        let title_lbl = title_lbl.clone();
        let channel_lbl = channel_lbl.clone();
        let stats_lbl = stats_lbl.clone();
        let tags_lbl = tags_lbl.clone();
        let desc_view = desc_view.clone();
        let json_view = json_view.clone();
        let copy_title = copy_title_btn.clone();
        let copy_desc = copy_desc_btn.clone();
        let export_json = export_json_btn.clone();
        let thumb_dd = thumb_dd.clone();
        let rebuild_formats = rebuild_formats;
        let load_thumb = load_thumbnail_url;
        let thumb_picture = thumb_picture.clone();
        let thumb_hint = thumb_hint.clone();
        let save_thumb = save_thumb_btn.clone();
        let copy_thumb = copy_thumb_btn.clone();

        move || {
            let url = url_entry.text().trim().to_string();
            if url.is_empty() {
                status_lbl.set_label("Please enter a media URL");
                return;
            }
            let next_gen = fetch_gen.get().wrapping_add(1);
            fetch_gen.set(next_gen);
            status_lbl.set_label("Fetching metadata with yt-dlp...");

            // Reset thumbnail display while loading new URL
            thumb_picture.set_paintable(gdk::Paintable::NONE);
            thumb_picture.set_visible(false);
            thumb_hint.set_visible(true);
            save_thumb.set_sensitive(false);
            copy_thumb.set_sensitive(false);

            let f_gen = fetch_gen.clone();
            let st = status_lbl.clone();
            let info_ref = current_info.clone();
            let p_badge = platform_badge.clone();
            let t_lbl = title_lbl.clone();
            let c_lbl = channel_lbl.clone();
            let s_lbl = stats_lbl.clone();
            let tg_lbl = tags_lbl.clone();
            let d_view = desc_view.clone();
            let j_view = json_view.clone();
            let c_title = copy_title.clone();
            let c_desc = copy_desc.clone();
            let e_json = export_json.clone();
            let t_dd = thumb_dd.clone();
            let sync_t = syncing_thumbs.clone();
            let reb_fmt = rebuild_formats.clone();
            let l_thumb = load_thumb.clone();

            bg::run_task(
                move || fetch_media_info(&url),
                move |res| {
                    if f_gen.get() != next_gen {
                        return;
                    }
                    match res {
                        Ok(info) => {
                            p_badge.set_label(&info.extractor);
                            t_lbl.set_label(&info.title);

                            let ch = if !info.channel.is_empty() {
                                info.channel.as_str()
                            } else {
                                info.uploader.as_str()
                            };
                            let mut ch_parts = Vec::new();
                            if !ch.is_empty() {
                                ch_parts.push(format!("Channel: {ch}"));
                            }
                            if !info.upload_date.is_empty() {
                                ch_parts.push(format!("Uploaded: {}", info.upload_date));
                            }
                            if !info.duration_string.is_empty() {
                                ch_parts.push(format!("Duration: {}", info.duration_string));
                            }
                            c_lbl.set_label(&ch_parts.join("  •  "));

                            let mut stat_parts = Vec::new();
                            if let Some(v) = info.view_count {
                                stat_parts.push(format!("{} views", format_count(v)));
                            }
                            if let Some(l) = info.like_count {
                                stat_parts.push(format!("{} likes", format_count(l)));
                            }
                            if let Some(c) = info.comment_count {
                                stat_parts.push(format!("{} comments", format_count(c)));
                            }
                            if !info.categories.is_empty() {
                                stat_parts.push(info.categories.join(", "));
                            }
                            s_lbl.set_label(&stat_parts.join("  ·  "));

                            if info.tags.is_empty() {
                                tg_lbl.set_label("");
                            } else {
                                let preview: Vec<&str> =
                                    info.tags.iter().take(12).map(|s| s.as_str()).collect();
                                tg_lbl.set_label(&format!("Tags: {}", preview.join(", ")));
                            }

                            d_view.buffer().set_text(&info.description);
                            j_view.buffer().set_text(&info.raw_json);
                            c_title.set_sensitive(true);
                            c_desc.set_sensitive(!info.description.is_empty());
                            e_json.set_sensitive(true);

                            // Populate thumbnail resolution dropdown
                            sync_t.set(true);
                            if info.thumbnails.is_empty() {
                                let model = StringList::new(&["Default thumbnail"]);
                                t_dd.set_model(Some(&model));
                                t_dd.set_sensitive(false);
                            } else {
                                let labels: Vec<String> =
                                    info.thumbnails.iter().map(|t| t.display_label()).collect();
                                let refs: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
                                let model = StringList::new(&refs);
                                t_dd.set_model(Some(&model));
                                t_dd.set_selected(0);
                                t_dd.set_sensitive(true);
                            }
                            sync_t.set(false);

                            let thumb_to_load = info.thumbnail_url.clone();
                            let fmt_len = info.formats.len();
                            *info_ref.borrow_mut() = Some(info);
                            reb_fmt();

                            if let Some(t_url) = thumb_to_load {
                                l_thumb(t_url);
                            } else {
                                st.set_label(&format!("Extracted metadata ({fmt_len} formats)"));
                            }
                        }
                        Err(e) => {
                            st.set_label(&format!("Fetch failed: {e}"));
                        }
                    }
                },
            );
        }
    };

    // URL entry & Fetch / Paste buttons
    {
        let tf = trigger_fetch.clone();
        fetch_btn.connect_clicked(move |_| tf());
    }
    {
        let tf = trigger_fetch.clone();
        url_entry.connect_activate(move |_| tf());
    }
    {
        let entry = url_entry.clone();
        let tf = trigger_fetch;
        let st = status_lbl.clone();
        paste_btn.connect_clicked(move |_| {
            let Some(display) = gdk::Display::default() else {
                st.set_label("Clipboard unavailable");
                return;
            };
            let e = entry.clone();
            let tf_c = tf.clone();
            let st_c = st.clone();
            display
                .clipboard()
                .read_text_async(gio::Cancellable::NONE, move |res| match res {
                    Ok(Some(text)) => {
                        let trimmed = text.trim();
                        if !trimmed.is_empty() {
                            e.set_text(trimmed);
                            tf_c();
                        }
                    }
                    Ok(None) => st_c.set_label("Clipboard does not contain text"),
                    Err(err) => st_c.set_label(&format!("Clipboard error: {err}")),
                });
        });
    }

    // Enable Download button when URL is non-empty and not downloading
    {
        let dl_btn = download_btn.clone();
        let is_dl = is_downloading.clone();
        url_entry.connect_changed(move |e| {
            let has_url = !e.text().trim().is_empty();
            dl_btn.set_sensitive(has_url && !is_dl.get());
        });
    }

    // Thumbnail Save & Copy
    {
        let window = window.clone();
        let png_ref = current_thumb_png;
        let info_ref = current_info.clone();
        let st = status_lbl.clone();
        save_thumb_btn.connect_clicked(move |_| {
            let Some(bytes) = png_ref.borrow().clone() else {
                return;
            };
            let suggested = info_ref
                .borrow()
                .as_ref()
                .filter(|i| !i.id.is_empty())
                .map(|i| format!("{}_thumbnail.png", i.id))
                .unwrap_or_else(|| "thumbnail.png".to_string());
            let st_c = st.clone();
            save_file_dialog(&window, "Save Thumbnail PNG", &suggested, move |path| {
                st_c.set_label("Saving thumbnail...");
                let st_done = st_c.clone();
                let data = bytes.clone();
                bg::run_task(
                    move || {
                        std::fs::write(&path, data).map_err(|e| format!("Save error: {e}"))?;
                        Ok(path)
                    },
                    move |res| match res {
                        Ok(p) => st_done.set_label(&format!("Saved thumbnail to {}", p.display())),
                        Err(e) => st_done.set_label(&e),
                    },
                );
            });
        });
    }
    {
        let tex_ref = current_thumb_texture;
        let st = status_lbl.clone();
        copy_thumb_btn.connect_clicked(move |_| {
            if let Some(tex) = tex_ref.borrow().as_ref()
                && let Some(display) = gdk::Display::default()
            {
                display.clipboard().set_texture(tex);
                st.set_label("Copied thumbnail image to clipboard");
            }
        });
    }

    // Copy Title / Description / Export Metadata JSON
    {
        let info_ref = current_info.clone();
        let st = status_lbl.clone();
        copy_title_btn.connect_clicked(move |_| {
            if let Some(info) = info_ref.borrow().as_ref()
                && let Some(display) = gdk::Display::default()
            {
                display.clipboard().set_text(&info.title);
                st.set_label("Copied title to clipboard");
            }
        });
    }
    {
        let info_ref = current_info.clone();
        let st = status_lbl.clone();
        copy_desc_btn.connect_clicked(move |_| {
            if let Some(info) = info_ref.borrow().as_ref()
                && let Some(display) = gdk::Display::default()
            {
                display.clipboard().set_text(&info.description);
                st.set_label("Copied description to clipboard");
            }
        });
    }
    {
        let window = window.clone();
        let info_ref = current_info.clone();
        let st = status_lbl.clone();
        export_json_btn.connect_clicked(move |_| {
            let Some(json) = info_ref.borrow().as_ref().map(|i| i.raw_json.clone()) else {
                return;
            };
            let suggested = info_ref
                .borrow()
                .as_ref()
                .filter(|i| !i.id.is_empty())
                .map(|i| format!("{}_metadata.json", i.id))
                .unwrap_or_else(|| "metadata.json".to_string());
            let st_c = st.clone();
            save_file_dialog(&window, "Export Media Metadata JSON", &suggested, move |path| {
                st_c.set_label("Exporting metadata JSON...");
                let st_done = st_c.clone();
                let data = json.clone();
                bg::run_task(
                    move || {
                        std::fs::write(&path, data).map_err(|e| format!("Save error: {e}"))?;
                        Ok(path)
                    },
                    move |res| match res {
                        Ok(p) => st_done.set_label(&format!("Exported {}", p.display())),
                        Err(e) => st_done.set_label(&e),
                    },
                );
            });
        });
    }

    // Folder chooser (GTK 4.6 FileChooserNative SelectFolder)
    {
        let window = window.clone();
        let dir_ref = output_dir.clone();
        let f_lbl = folder_lbl;
        folder_btn.connect_clicked(move |_| {
            select_folder_dialog(&window, dir_ref.clone(), f_lbl.clone());
        });
    }

    // Download & Cancel
    {
        let url_entry = url_entry;
        let mode_dd = mode_dd;
        let conv_dd = conv_dd;
        let embed_meta = embed_meta_chk;
        let embed_thumb = embed_thumb_chk;
        let dir_ref = output_dir;
        let sel_ref = selected_format;
        let dl_btn = download_btn.clone();
        let c_btn = cancel_btn.clone();
        let is_dl = is_downloading;
        let c_flag_ref = cancel_flag.clone();
        let st = status_lbl.clone();

        download_btn.connect_clicked(move |_| {
            let url = url_entry.text().trim().to_string();
            if url.is_empty() {
                st.set_label("Please enter a media URL");
                return;
            }

            let mode = match mode_dd.selected() {
                1 => DownloadMode::BestAudioOnly,
                2 => {
                    if let Some((format_id, kind)) = sel_ref.borrow().clone() {
                        DownloadMode::SelectedFormat { format_id, kind }
                    } else {
                        st.set_label("Select a format row first, or switch Mode");
                        return;
                    }
                }
                _ => DownloadMode::BestVideoAudio,
            };

            let conversion = conv_values
                .get(conv_dd.selected() as usize)
                .copied()
                .unwrap_or(OutputConversion::Original);

            let req = DownloadRequest {
                url,
                output_dir: dir_ref.borrow().clone(),
                mode,
                conversion,
                embed_metadata: embed_meta.is_active(),
                embed_thumbnail: embed_thumb.is_active(),
            };

            let _ = build_ytdlp_args(&req, find_ffmpeg().as_deref());
            let flag = Arc::new(AtomicBool::new(false));
            *c_flag_ref.borrow_mut() = Some(flag.clone());
            is_dl.set(true);
            dl_btn.set_sensitive(false);
            c_btn.set_sensitive(true);
            st.set_label("Starting download...");

            let dl_done = dl_btn.clone();
            let c_done = c_btn.clone();
            let is_dl_done = is_dl.clone();
            let flag_holder = c_flag_ref.clone();
            let st_upd = st.clone();

            spawn_download(req, flag, move |upd| match upd {
                DownloadUpdate::Status(line) => st_upd.set_label(&line),
                DownloadUpdate::Finished(res) => {
                    is_dl_done.set(false);
                    dl_done.set_sensitive(true);
                    c_done.set_sensitive(false);
                    *flag_holder.borrow_mut() = None;
                    match res {
                        Ok(msg) => st_upd.set_label(&msg),
                        Err(err) => st_upd.set_label(&err),
                    }
                }
            });
        });
    }

    {
        let c_flag_ref = cancel_flag;
        let st = status_lbl;
        cancel_btn.connect_clicked(move |_| {
            if let Some(flag) = c_flag_ref.borrow().as_ref() {
                flag.store(true, Ordering::Relaxed);
                st.set_label("Cancelling download...");
            }
        });
    }

    root
}

#[allow(deprecated)]
fn select_folder_dialog(
    window: &ApplicationWindow,
    dir_ref: Rc<RefCell<PathBuf>>,
    folder_lbl: Label,
) {
    let dialog = FileChooserNative::builder()
        .title("Select Download Folder")
        .action(FileChooserAction::SelectFolder)
        .transient_for(window)
        .modal(true)
        .build();

    let current_file = gio::File::for_path(dir_ref.borrow().as_path());
    let _ = dialog.set_current_folder(Some(&current_file));

    let holder: Rc<RefCell<Option<FileChooserNative>>> =
        Rc::new(RefCell::new(Some(dialog.clone())));
    let holder_clone = holder.clone();

    dialog.connect_response(move |dlg, resp| {
        if resp == ResponseType::Accept
            && let Some(path) = dlg.file().and_then(|f| f.path())
        {
            folder_lbl.set_label(&format!("Save to: {}", path.display()));
            *dir_ref.borrow_mut() = path;
        }
        let _ = holder_clone.borrow_mut().take();
    });

    dialog.show();
}
