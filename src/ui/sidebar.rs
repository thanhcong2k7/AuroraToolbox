use gtk4::prelude::*;
use gtk4::{Box as GtkBox, Image, Label, ListBox, ListBoxRow, Orientation, ScrolledWindow, SelectionMode};

use crate::tools::ExtensionInfo;

/// Builds the left sidebar container and its categorized `ListBox`.
pub fn build_sidebar(extensions: &[ExtensionInfo]) -> (GtkBox, ListBox) {
    let container = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(4)
        .width_request(230)
        .build();

    let header = Label::builder()
        .label("EXTENSIONS")
        .xalign(0.0)
        .css_classes(["dim-label", "caption-heading", "sidebar-header"])
        .build();
    container.append(&header);

    let list_box = ListBox::builder()
        .selection_mode(SelectionMode::Single)
        .css_classes(["navigation-sidebar"])
        .build();

    for ext in extensions {
        let row_box = GtkBox::builder()
            .orientation(Orientation::Horizontal)
            .spacing(10)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .build();

        let icon = Image::from_icon_name(ext.icon_name);
        let label = Label::builder()
            .label(ext.title)
            .xalign(0.0)
            .hexpand(true)
            .build();

        row_box.append(&icon);
        row_box.append(&label);

        let row = ListBoxRow::builder().child(&row_box).build();
        list_box.append(&row);
    }

    let extensions_vec = extensions.to_vec();
    list_box.set_header_func(move |row, before| {
        let idx = row.index();
        if idx < 0 {
            row.set_header(gtk4::Widget::NONE);
            return;
        }
        let Some(curr) = extensions_vec.get(idx as usize) else {
            row.set_header(gtk4::Widget::NONE);
            return;
        };

        let show_header = match before {
            None => true,
            Some(prev_row) => {
                let prev_idx = prev_row.index();
                prev_idx < 0
                    || extensions_vec
                        .get(prev_idx as usize)
                        .is_none_or(|prev| prev.category != curr.category)
            }
        };

        if show_header {
            let lbl = Label::builder()
                .label(curr.category.label())
                .xalign(0.0)
                .css_classes(["dim-label", "caption-heading", "sidebar-section-header"])
                .build();
            row.set_header(Some(&lbl));
        } else {
            row.set_header(gtk4::Widget::NONE);
        }
    });

    if let Some(first_row) = list_box.row_at_index(0) {
        list_box.select_row(Some(&first_row));
    }

    let scroller = ScrolledWindow::builder()
        .vexpand(true)
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .child(&list_box)
        .build();

    container.append(&scroller);

    (container, list_box)
}
