use std::cell::Cell;
use std::rc::Rc;

use gtk4::gdk;
use gtk4::prelude::*;
use gtk4::{
    ApplicationWindow, Box as GtkBox, Button, Entry, Grid, Label, Orientation, ScrolledWindow,
    TextView, WrapMode,
};

use crate::audio::session::{AudioSession, SessionEvent};
use crate::tools::audio::save_file_dialog;

pub fn build_metadata_view(window: &ApplicationWindow, session: &AudioSession) -> GtkBox {
    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(12)
        .margin_top(14)
        .margin_bottom(14)
        .margin_start(14)
        .margin_end(14)
        .hexpand(true)
        .vexpand(true)
        .build();

    // Top action bar
    let top_bar = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();

    let info_lbl = Label::builder()
        .label("Automatically reads ID3v2 / Vorbis / MP4 / RIFF tags when audio is loaded. Edit fields and export with markers.")
        .xalign(0.0)
        .hexpand(true)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();

    let export_json_btn = Button::builder()
        .label("Export Metadata + Markers (.json)")
        .icon_name("document-save-symbolic")
        .css_classes(["suggested-action"])
        .build();

    let copy_btn = Button::builder()
        .label("Copy as Text")
        .icon_name("edit-copy-symbolic")
        .build();

    top_bar.append(&info_lbl);
    top_bar.append(&export_json_btn);
    top_bar.append(&copy_btn);

    let status_lbl = Label::builder()
        .label("")
        .xalign(1.0)
        .css_classes(["dim-label"])
        .build();

    // Form grid inside panel card
    let grid = Grid::builder()
        .column_spacing(14)
        .row_spacing(10)
        .column_homogeneous(true)
        .css_classes(["panel-card"])
        .build();

    let make_field = |label_text: &str, placeholder: &str, editable: bool| -> (GtkBox, Entry) {
        let box_ = GtkBox::builder()
            .orientation(Orientation::Vertical)
            .spacing(4)
            .build();
        let lbl = Label::builder()
            .label(label_text)
            .xalign(0.0)
            .css_classes(["dim-label", "caption-heading"])
            .build();
        let entry = Entry::builder()
            .placeholder_text(placeholder)
            .editable(editable)
            .build();
        box_.append(&lbl);
        box_.append(&entry);
        (box_, entry)
    };

    let (title_box, title_entry) = make_field("Title", "Track / recording title...", true);
    let (artist_box, artist_entry) = make_field("Artist", "Artist / performer...", true);
    let (album_box, album_entry) = make_field("Album", "Album / project...", true);
    let (year_box, year_entry) = make_field("Year", "2026", true);
    let (genre_box, genre_entry) = make_field("Genre", "Pop, Podcast, Foley...", true);
    let (bpm_box, bpm_entry) = make_field("BPM / Tempo", "120", true);
    let (key_box, key_entry) = make_field("Key / Scale", "Am, C Major...", true);
    let (tech_box, tech_entry) = make_field("Technical File Info", "Auto-filled on audio load", false);

    grid.attach(&title_box, 0, 0, 1, 1);
    grid.attach(&artist_box, 1, 0, 1, 1);
    grid.attach(&album_box, 0, 1, 1, 1);
    grid.attach(&year_box, 1, 1, 1, 1);
    grid.attach(&genre_box, 0, 2, 1, 1);
    grid.attach(&bpm_box, 1, 2, 1, 1);
    grid.attach(&key_box, 0, 3, 1, 1);
    grid.attach(&tech_box, 1, 3, 1, 1);

    let comment_box = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(4)
        .build();
    let comment_lbl = Label::builder()
        .label("Comment / Mix Notes / Lyrics")
        .xalign(0.0)
        .css_classes(["dim-label", "caption-heading"])
        .build();
    let comment_view = TextView::builder()
        .wrap_mode(WrapMode::WordChar)
        .editable(true)
        .top_margin(6)
        .bottom_margin(6)
        .left_margin(8)
        .right_margin(8)
        .build();
    let comment_scroll = ScrolledWindow::builder()
        .min_content_height(130)
        .vexpand(true)
        .child(&comment_view)
        .css_classes(["frame"])
        .build();
    comment_box.append(&comment_lbl);
    comment_box.append(&comment_scroll);
    grid.attach(&comment_box, 0, 4, 2, 1);

    let scroller = ScrolledWindow::builder()
        .vexpand(true)
        .hexpand(true)
        .child(&grid)
        .build();

    root.append(&top_bar);
    root.append(&scroller);
    root.append(&status_lbl);

    let is_syncing = Rc::new(Cell::new(false));

    // Sync UI -> Session
    let bind_entry = |entry: &Entry, setter: fn(&mut crate::audio::metadata::AudioMetadata, String)| {
        let session = session.clone();
        let syncing = is_syncing.clone();
        entry.connect_changed(move |e| {
            if syncing.get() {
                return;
            }
            let val = e.text().to_string();
            session.update_metadata(|m| setter(m, val));
        });
    };

    bind_entry(&title_entry, |m, v| m.title = v);
    bind_entry(&artist_entry, |m, v| m.artist = v);
    bind_entry(&album_entry, |m, v| m.album = v);
    bind_entry(&year_entry, |m, v| m.year = v);
    bind_entry(&genre_entry, |m, v| m.genre = v);
    bind_entry(&bpm_entry, |m, v| m.bpm = v);
    bind_entry(&key_entry, |m, v| m.key = v);

    {
        let session = session.clone();
        let syncing = is_syncing.clone();
        comment_view.buffer().connect_changed(move |buf| {
            if syncing.get() {
                return;
            }
            let txt = buf
                .text(&buf.start_iter(), &buf.end_iter(), false)
                .to_string();
            session.update_metadata(|m| m.comment = txt);
        });
    }

    // Export JSON
    {
        let window = window.clone();
        let session = session.clone();
        let status_lbl = status_lbl.clone();
        export_json_btn.connect_clicked(move |_| {
            let suggested = {
                let name = &session.borrow().metadata.file_name;
                if name.is_empty() {
                    "audio_markers.json".to_string()
                } else {
                    format!("{name}_markers.json")
                }
            };
            let s = session.clone();
            let st = status_lbl.clone();
            save_file_dialog(
                &window,
                "Export Metadata & Markers (.json)",
                &suggested,
                move |path| {
                    st.set_label("Exporting JSON...");
                    let st_done = st.clone();
                    s.export_project_json_async(path, move |res| match res {
                        Ok(p) => st_done.set_label(&format!("Saved {}", p.display())),
                        Err(e) => st_done.set_label(&e),
                    });
                },
            );
        });
    }

    // Copy as Text
    {
        let session = session.clone();
        let status_lbl = status_lbl.clone();
        copy_btn.connect_clicked(move |_| {
            let txt = session.borrow().metadata.to_plain_text();
            if let Some(display) = gdk::Display::default() {
                display.clipboard().set_text(&txt);
                status_lbl.set_label("Copied metadata to clipboard");
            } else {
                status_lbl.set_label("Clipboard unavailable");
            }
        });
    }

    // Sync Session -> UI
    {
        let session_ref = session.clone();
        let syncing = is_syncing;
        let title_entry = title_entry;
        let artist_entry = artist_entry;
        let album_entry = album_entry;
        let year_entry = year_entry;
        let genre_entry = genre_entry;
        let bpm_entry = bpm_entry;
        let key_entry = key_entry;
        let tech_entry = tech_entry;
        let comment_view = comment_view;

        session.subscribe(move |ev| {
            if matches!(ev, SessionEvent::MetadataChanged | SessionEvent::TrackLoaded) {
                syncing.set(true);
                let inner = session_ref.borrow();
                let m = &inner.metadata;
                title_entry.set_text(&m.title);
                artist_entry.set_text(&m.artist);
                album_entry.set_text(&m.album);
                year_entry.set_text(&m.year);
                genre_entry.set_text(&m.genre);
                bpm_entry.set_text(&m.bpm);
                key_entry.set_text(&m.key);
                tech_entry.set_text(&m.tech_info);
                comment_view.buffer().set_text(&m.comment);
                syncing.set(false);
            }
        });
    }

    root
}
