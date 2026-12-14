use std::cell::{Cell, RefCell};
use std::fs;
use std::path::Path;
use std::rc::Rc;

use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    Align, ApplicationWindow, Box as GtkBox, Button, DropTarget, EventControllerKey, FileFilter,
    Label, Orientation, Paned, PropagationPhase, ResponseType, ScrolledWindow, TextBuffer,
    TextView, ToggleButton, WrapMode, pango,
};
use crate::tools::markdown;
#[cfg(target_os = "linux")]
use webkit6::prelude::*;
#[cfg(target_os = "linux")]
use webkit6::{NavigationPolicyDecision, NavigationType, PolicyDecisionType, WebView};

#[allow(deprecated)]
use gtk4::{FileChooserAction, FileChooserNative};

use crate::bg;

#[derive(Clone)]
struct PreviewPane {
    #[cfg(target_os = "linux")]
    web_view: WebView,
    #[cfg(not(target_os = "linux"))]
    scroller: ScrolledWindow,
    #[cfg(not(target_os = "linux"))]
    text_view: TextView,
}

impl PreviewPane {
    fn new() -> Self {
        #[cfg(target_os = "linux")]
        {
            let web_view = WebView::new();
            web_view.set_hexpand(true);
            web_view.set_vexpand(true);
            if let Some(settings) = WebViewExt::settings(&web_view) {
                settings.set_enable_javascript(false);
            }

            web_view.connect_decide_policy(|_, decision, decision_type| {
                if decision_type == PolicyDecisionType::NavigationAction
                    && let Some(nav) = decision.downcast_ref::<NavigationPolicyDecision>()
                    && let Some(mut action) = nav.navigation_action()
                {
                    let uri = action.request().and_then(|r| r.uri());
                    if action.navigation_type() == NavigationType::LinkClicked {
                        if let Some(uri) = uri {
                            let uri_str = uri.as_str();
                            if uri_str.starts_with("http://") || uri_str.starts_with("https://") {
                                decision.ignore();
                                let _ = gio::AppInfo::launch_default_for_uri(
                                    uri_str,
                                    gio::AppLaunchContext::NONE,
                                );
                                return true;
                            }
                        }
                        decision.ignore();
                        return true;
                    }
                }
                false
            });

            Self { web_view }
        }

        #[cfg(not(target_os = "linux"))]
        {
            let text_view = TextView::builder()
                .wrap_mode(WrapMode::WordChar)
                .editable(false)
                .cursor_visible(false)
                .top_margin(16)
                .bottom_margin(24)
                .left_margin(20)
                .right_margin(20)
                .build();
            let scroller = ScrolledWindow::builder()
                .hexpand(true)
                .vexpand(true)
                .child(&text_view)
                .build();
            Self {
                scroller,
                text_view,
            }
        }
    }

    fn widget(&self) -> gtk4::Widget {
        #[cfg(target_os = "linux")]
        {
            self.web_view.clone().upcast()
        }
        #[cfg(not(target_os = "linux"))]
        {
            self.scroller.clone().upcast()
        }
    }

    fn set_visible(&self, visible: bool) {
        self.widget().set_visible(visible);
    }

    fn load_welcome(&self) {
        #[cfg(target_os = "linux")]
        {
            self.web_view
                .load_html(&markdown::render_welcome_html(), None);
        }
        #[cfg(not(target_os = "linux"))]
        {
            self.text_view.buffer().set_text(
                "# Markdown Viewer\n\n\
                 • Drag & drop a .md file or text snippet anywhere onto this pane.\n\
                 • Paste raw Markdown with Ctrl+V or the Paste button in the toolbar.\n\
                 • Open a file from disk using the Open… button.\n\
                 • Switch to Split or Raw view to type or edit Markdown live.",
            );
        }
    }

    fn load_rendered(&self, rendered: &str, base_uri: Option<&str>) {
        #[cfg(target_os = "linux")]
        {
            self.web_view.load_html(rendered, base_uri);
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = base_uri;
            self.text_view.buffer().set_text(rendered);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Preview,
    Split,
    Raw,
}

#[derive(Clone)]
struct ViewerCtx {
    buffer: TextBuffer,
    preview: PreviewPane,
    base_uri: Rc<RefCell<Option<String>>>,
    source_label: Label,
    stats_label: Label,
    status_label: Label,
    load_gen: Rc<Cell<u64>>,
    render_gen: Rc<Cell<u64>>,
    last_status: Rc<RefCell<String>>,
}

impl ViewerCtx {
    fn render_current(&self) {
        let text = self
            .buffer
            .text(&self.buffer.start_iter(), &self.buffer.end_iter(), false);
        let text_owned = text.to_string();
        let next_gen = self.render_gen.get().wrapping_add(1);
        self.render_gen.set(next_gen);

        if text_owned.is_empty() {
            self.stats_label.set_label("0 lines · 0 words");
            self.preview.load_welcome();
            self.status_label.set_label(&self.last_status.borrow());
            return;
        }

        self.status_label.set_label("Rendering Markdown...");
        let ctx = self.clone();
        bg::run_task(
            move || {
                #[cfg(target_os = "linux")]
                let rendered = markdown::render_markdown_to_html(&text_owned);
                #[cfg(not(target_os = "linux"))]
                let rendered = markdown::render_markdown_to_plain_preview(&text_owned);
                let stats = markdown::document_stats(&text_owned);
                Ok((rendered, stats))
            },
            move |res| {
                if ctx.render_gen.get() != next_gen {
                    return;
                }
                match res {
                    Ok((rendered, (lines, words))) => {
                        ctx.stats_label
                            .set_label(&format!("{lines} lines · {words} words"));
                        let base = ctx.base_uri.borrow();
                        ctx.preview.load_rendered(&rendered, base.as_deref());
                        ctx.status_label.set_label(&ctx.last_status.borrow());
                    }
                    Err(err) => {
                        ctx.status_label
                            .set_label(&format!("Render error: {err}"));
                    }
                }
            },
        );
    }

    fn load_text(&self, title: &str, text: &str, base_uri: Option<String>, status: &str) {
        *self.base_uri.borrow_mut() = base_uri;
        *self.last_status.borrow_mut() = status.to_string();
        self.source_label.set_label(title);
        self.status_label.set_label(status);
        let was_empty = self.buffer.char_count() == 0;
        self.buffer.set_text(text);
        if was_empty && text.is_empty() {
            self.render_current();
        }
    }

    fn load_file(&self, file: &gio::File) -> bool {
        let Some(path) = file.path() else {
            self.status_label
                .set_label("Error: dropped or selected item is not a local file");
            return false;
        };

        self.load_path(&path)
    }

    fn load_path(&self, path: &Path) -> bool {
        let path_buf = path.to_path_buf();
        let name = path_buf
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Markdown File")
            .to_string();

        let next_gen = self.load_gen.get().wrapping_add(1);
        self.load_gen.set(next_gen);
        self.status_label.set_label(&format!("Reading {name}..."));

        let ctx = self.clone();
        bg::run_task(
            move || {
                let contents =
                    fs::read_to_string(&path_buf).map_err(|e| format!("Error reading file: {e}"))?;
                Ok((path_buf, name, contents))
            },
            move |res| {
                if ctx.load_gen.get() != next_gen {
                    return;
                }
                match res {
                    Ok((path_buf, name, contents)) => {
                        let base = markdown::base_uri_for_path(&path_buf);
                        let status = format!("Loaded {name}");
                        ctx.load_text(&name, &contents, base, &status);
                    }
                    Err(err) => {
                        ctx.status_label.set_label(&err);
                    }
                }
            },
        );
        true
    }

    fn paste_from_clipboard(&self) {
        let Some(display) = gdk::Display::default() else {
            self.status_label
                .set_label("Clipboard unavailable: no active display");
            return;
        };

        let ctx = self.clone();
        display
            .clipboard()
            .read_text_async(gio::Cancellable::NONE, move |res| match res {
                Ok(Some(text)) => {
                    ctx.load_text(
                        "Pasted Markdown",
                        text.as_str(),
                        None,
                        "Pasted raw Markdown from clipboard",
                    );
                }
                Ok(None) => {
                    ctx.status_label
                        .set_label("Clipboard does not contain plain text");
                }
                Err(err) => {
                    ctx.status_label
                        .set_label(&format!("Clipboard paste failed: {err}"));
                }
            });
    }

    fn clear(&self) {
        self.load_text("Welcome", "", None, "Cleared");
    }
}

/// Builds the Markdown Viewer tool widget with toolbar, split/raw/preview panes,
/// drag-and-drop, and clipboard pasting support.
pub fn build_markdown_viewer(window: &ApplicationWindow) -> GtkBox {
    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .hexpand(true)
        .vexpand(true)
        .build();

    // --- Toolbar ---
    let toolbar = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .css_classes(["toolbar-bar"])
        .build();

    let source_label = Label::builder()
        .label("Welcome")
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(pango::EllipsizeMode::Middle)
        .css_classes(["heading"])
        .build();

    let mode_group_box = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .css_classes(["linked"])
        .build();

    let preview_btn = ToggleButton::builder()
        .label("Preview")
        .active(true)
        .tooltip_text("Rendered Markdown preview")
        .build();
    let split_btn = ToggleButton::builder()
        .label("Split")
        .tooltip_text("Side-by-side raw editor and live preview")
        .build();
    let raw_btn = ToggleButton::builder()
        .label("Raw")
        .tooltip_text("Raw Markdown editor")
        .build();

    split_btn.set_group(Some(&preview_btn));
    raw_btn.set_group(Some(&preview_btn));

    mode_group_box.append(&preview_btn);
    mode_group_box.append(&split_btn);
    mode_group_box.append(&raw_btn);

    let open_btn = Button::builder()
        .icon_name("document-open-symbolic")
        .tooltip_text("Open Markdown file")
        .build();
    let paste_btn = Button::builder()
        .icon_name("edit-paste-symbolic")
        .tooltip_text("Paste raw Markdown from clipboard (Ctrl+V)")
        .build();
    let clear_btn = Button::builder()
        .icon_name("edit-clear-symbolic")
        .tooltip_text("Clear document")
        .build();

    toolbar.append(&source_label);
    toolbar.append(&mode_group_box);
    toolbar.append(&open_btn);
    toolbar.append(&paste_btn);
    toolbar.append(&clear_btn);

    // --- Main Paned (Raw editor + WebView preview) ---
    let text_view = TextView::builder()
        .wrap_mode(WrapMode::WordChar)
        .editable(true)
        .monospace(true)
        .css_classes(["markdown-raw-editor"])
        .build();
    let buffer = text_view.buffer();

    let raw_scroller = ScrolledWindow::builder()
        .hexpand(true)
        .vexpand(true)
        .visible(false)
        .child(&text_view)
        .build();

    let preview = PreviewPane::new();
    let preview_widget = preview.widget();

    let content_paned = Paned::builder()
        .orientation(Orientation::Horizontal)
        .start_child(&raw_scroller)
        .end_child(&preview_widget)
        .hexpand(true)
        .vexpand(true)
        .resize_start_child(true)
        .shrink_start_child(false)
        .resize_end_child(true)
        .shrink_end_child(false)
        .build();

    // --- Bottom status bar ---
    let status_bar = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(12)
        .css_classes(["status-bar"])
        .build();

    let stats_label = Label::builder()
        .label("0 lines · 0 words")
        .xalign(0.0)
        .css_classes(["dim-label"])
        .build();

    let status_label = Label::builder()
        .label("Drop a .md file or paste raw Markdown")
        .xalign(1.0)
        .hexpand(true)
        .halign(Align::End)
        .ellipsize(pango::EllipsizeMode::End)
        .css_classes(["dim-label"])
        .build();

    status_bar.append(&stats_label);
    status_bar.append(&status_label);

    root.append(&toolbar);
    root.append(&content_paned);
    root.append(&status_bar);

    let ctx = ViewerCtx {
        buffer: buffer.clone(),
        preview: preview.clone(),
        base_uri: Rc::new(RefCell::new(None)),
        source_label,
        stats_label,
        status_label,
        load_gen: Rc::new(Cell::new(0)),
        render_gen: Rc::new(Cell::new(0)),
        last_status: Rc::new(RefCell::new(
            "Drop a .md file or paste raw Markdown".to_string(),
        )),
    };

    // Initial welcome state
    ctx.render_current();

    // Live render whenever buffer changes
    {
        let ctx = ctx.clone();
        buffer.connect_changed(move |_| {
            ctx.render_current();
        });
    }

    // View mode switching
    let apply_mode = {
        let raw_scroller = raw_scroller.clone();
        let preview = preview;
        let content_paned = content_paned.clone();
        move |mode: ViewMode| match mode {
            ViewMode::Preview => {
                raw_scroller.set_visible(false);
                preview.set_visible(true);
            }
            ViewMode::Split => {
                raw_scroller.set_visible(true);
                preview.set_visible(true);
                let width = content_paned.width();
                if width > 0 {
                    content_paned.set_position(width / 2);
                } else {
                    content_paned.set_position(440);
                }
            }
            ViewMode::Raw => {
                raw_scroller.set_visible(true);
                preview.set_visible(false);
            }
        }
    };

    {
        let apply = apply_mode.clone();
        preview_btn.connect_toggled(move |btn| {
            if btn.is_active() {
                apply(ViewMode::Preview);
            }
        });
    }
    {
        let apply = apply_mode.clone();
        split_btn.connect_toggled(move |btn| {
            if btn.is_active() {
                apply(ViewMode::Split);
            }
        });
    }
    {
        let apply = apply_mode;
        raw_btn.connect_toggled(move |btn| {
            if btn.is_active() {
                apply(ViewMode::Raw);
            }
        });
    }

    // Open button -> FileChooserNative (GTK 4.6 compatible)
    {
        let window = window.clone();
        let ctx = ctx.clone();
        open_btn.connect_clicked(move |_| {
            open_markdown_dialog(&window, ctx.clone());
        });
    }

    // Paste button
    {
        let ctx = ctx.clone();
        paste_btn.connect_clicked(move |_| {
            ctx.paste_from_clipboard();
        });
    }

    // Clear button
    {
        let ctx = ctx.clone();
        clear_btn.connect_clicked(move |_| {
            ctx.clear();
        });
    }

    // Drag-and-drop (Capture phase so WebView does not swallow dropped files/text)
    let drop_target = DropTarget::new(glib::Type::INVALID, gdk::DragAction::COPY);
    drop_target.set_propagation_phase(PropagationPhase::Capture);
    drop_target.set_types(&[
        gdk::FileList::static_type(),
        gio::File::static_type(),
        String::static_type(),
    ]);

    {
        let root_weak = root.downgrade();
        drop_target.connect_enter(move |_, _, _| {
            if let Some(root) = root_weak.upgrade() {
                root.add_css_class("drop-active");
            }
            gdk::DragAction::COPY
        });
    }

    {
        let root_weak = root.downgrade();
        drop_target.connect_leave(move |_| {
            if let Some(root) = root_weak.upgrade() {
                root.remove_css_class("drop-active");
            }
        });
    }

    {
        let root_weak = root.downgrade();
        let ctx = ctx.clone();
        drop_target.connect_drop(move |_, value, _, _| {
            if let Some(root) = root_weak.upgrade() {
                root.remove_css_class("drop-active");
            }

            if let Ok(file_list) = value.get::<gdk::FileList>() {
                if let Some(file) = file_list.files().into_iter().next() {
                    return ctx.load_file(&file);
                }
                return false;
            }

            if let Ok(file) = value.get::<gio::File>() {
                return ctx.load_file(&file);
            }

            if let Ok(text) = value.get::<String>() {
                ctx.load_text("Dropped Text", &text, None, "Loaded dropped Markdown text");
                return true;
            }

            false
        });
    }

    root.add_controller(drop_target);

    // Ctrl+V paste shortcut when focus is outside the raw TextView
    let key_controller = EventControllerKey::new();
    {
        let text_view = text_view.clone();
        let ctx = ctx;
        key_controller.connect_key_pressed(move |_, key, _, state| {
            let is_ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
            let is_v = key == gdk::Key::v || key == gdk::Key::V;
            if is_ctrl && is_v && !text_view.has_focus() {
                ctx.paste_from_clipboard();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    root.add_controller(key_controller);

    root
}

#[allow(deprecated)]
fn open_markdown_dialog(window: &ApplicationWindow, ctx: ViewerCtx) {
    let dialog = FileChooserNative::builder()
        .title("Open Markdown File")
        .action(FileChooserAction::Open)
        .transient_for(window)
        .modal(true)
        .build();

    let md_filter = FileFilter::new();
    md_filter.set_name(Some("Markdown & Text Files"));
    md_filter.add_pattern("*.md");
    md_filter.add_pattern("*.markdown");
    md_filter.add_pattern("*.txt");
    dialog.add_filter(&md_filter);

    let all_filter = FileFilter::new();
    all_filter.set_name(Some("All Files"));
    all_filter.add_pattern("*");
    dialog.add_filter(&all_filter);

    // Keep dialog alive until response callback fires.
    let dialog_holder: Rc<RefCell<Option<FileChooserNative>>> =
        Rc::new(RefCell::new(Some(dialog.clone())));
    let holder_clone = dialog_holder.clone();

    dialog.connect_response(move |dlg, response| {
        if response == ResponseType::Accept
            && let Some(file) = dlg.file()
        {
            ctx.load_file(&file);
        }
        let _ = holder_clone.borrow_mut().take();
    });

    dialog.show();
}
