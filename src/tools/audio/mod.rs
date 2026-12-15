pub mod concat_view;
pub mod deck;
pub mod lufs_view;
pub mod metadata_view;
pub mod spectrum_view;
pub mod stereo_view;
pub mod waveform_markers;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gtk4::gdk;
use gtk4::prelude::*;
use gtk4::{ApplicationWindow, FileFilter, ResponseType};

#[allow(deprecated)]
use gtk4::{FileChooserAction, FileChooserNative};

/// Parses a `#RRGGBB` hex color string into `gdk::RGBA` (defaults to cyan `#38bdf8`).
pub fn rgba_from_hex(hex: &str) -> gdk::RGBA {
    gdk::RGBA::parse(hex).unwrap_or_else(|_| gdk::RGBA::new(0.22, 0.74, 0.97, 1.0))
}

/// Formats a `gdk::RGBA` as `#rrggbb`.
pub fn hex_from_rgba(rgba: &gdk::RGBA) -> String {
    let r = (rgba.red().clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (rgba.green().clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (rgba.blue().clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// Opens a native GTK 4.6 open-file dialog with optional pattern filters.
#[allow(deprecated)]
pub fn open_file_dialog<F>(
    window: &ApplicationWindow,
    title: &str,
    filter_name: &str,
    patterns: &[&str],
    on_accept: F,
) where
    F: Fn(PathBuf) + 'static,
{
    let dialog = FileChooserNative::builder()
        .title(title)
        .action(FileChooserAction::Open)
        .transient_for(window)
        .modal(true)
        .build();

    let filter = FileFilter::new();
    filter.set_name(Some(filter_name));
    for pat in patterns {
        filter.add_pattern(pat);
    }
    dialog.add_filter(&filter);

    let all_filter = FileFilter::new();
    all_filter.set_name(Some("All Files"));
    all_filter.add_pattern("*");
    dialog.add_filter(&all_filter);

    let holder: Rc<RefCell<Option<FileChooserNative>>> =
        Rc::new(RefCell::new(Some(dialog.clone())));
    let holder_clone = holder.clone();

    dialog.connect_response(move |dlg, resp| {
        if resp == ResponseType::Accept
            && let Some(path) = dlg.file().and_then(|f| f.path())
        {
            on_accept(path);
        }
        let _ = holder_clone.borrow_mut().take();
    });

    dialog.show();
}

/// Opens a native GTK 4.6 save-file dialog with a suggested filename.
#[allow(deprecated)]
pub fn save_file_dialog<F>(
    window: &ApplicationWindow,
    title: &str,
    suggested_name: &str,
    on_accept: F,
) where
    F: Fn(PathBuf) + 'static,
{
    let dialog = FileChooserNative::builder()
        .title(title)
        .action(FileChooserAction::Save)
        .transient_for(window)
        .modal(true)
        .build();
    dialog.set_current_name(suggested_name);

    let holder: Rc<RefCell<Option<FileChooserNative>>> =
        Rc::new(RefCell::new(Some(dialog.clone())));
    let holder_clone = holder.clone();

    dialog.connect_response(move |dlg, resp| {
        if resp == ResponseType::Accept
            && let Some(path) = dlg.file().and_then(|f| f.path())
        {
            on_accept(path);
        }
        let _ = holder_clone.borrow_mut().take();
    });

    dialog.show();
}
