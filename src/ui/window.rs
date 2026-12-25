use std::time::Duration;

use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    Application, ApplicationWindow, Box as GtkBox, HeaderBar, Image, Label, Orientation, Paned,
    Stack, StackTransitionType, ToggleButton,
};

use crate::audio::session::AudioSession;
use crate::tools::audio::{
    concat_view, deck, lufs_view, metadata_view, spectrum_view, stereo_view, waveform_markers,
};
use crate::tools::totp::AuthenticatorStore;
use crate::tools::{
    ExtensionCategory, authenticator_view, calendar_view, default_extensions, image_view,
    markdown_viewer, qr_view, tasks_view, ytdlp_view,
};
use crate::ui::sidebar;

/// Builds and configures the main `AuroraToolbox` application window.
pub fn build_window(app: &Application) -> ApplicationWindow {
    let window = ApplicationWindow::builder()
        .application(app)
        .title("AuroraToolbox")
        .icon_name("com.auroratoolbox.app")
        .default_width(1200)
        .default_height(780)
        .build();

    let extensions = default_extensions();

    let header_bar = HeaderBar::new();

    let sidebar_toggle = ToggleButton::builder()
        .icon_name("sidebar-show-symbolic")
        .active(true)
        .tooltip_text("Toggle Sidebar")
        .build();
    header_bar.pack_start(&sidebar_toggle);

    let header_title_wrap = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .valign(gtk4::Align::Center)
        .build();

    if let Ok(tex) = gdk::Texture::from_bytes(&glib::Bytes::from_static(crate::APP_LOGO_PNG)) {
        let logo = Image::from_paintable(Some(&tex));
        logo.set_pixel_size(24);
        header_title_wrap.append(&logo);
    }

    let title_box = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .valign(gtk4::Align::Center)
        .build();
    let title_label = Label::builder()
        .label("AuroraToolbox")
        .css_classes(["title"])
        .build();
    let initial_subtitle = extensions.first().map(|t| t.title).unwrap_or("");
    let subtitle_label = Label::builder()
        .label(initial_subtitle)
        .css_classes(["subtitle"])
        .build();
    title_box.append(&title_label);
    title_box.append(&subtitle_label);
    header_title_wrap.append(&title_box);
    header_bar.set_title_widget(Some(&header_title_wrap));

    window.set_titlebar(Some(&header_bar));

    let (sidebar_box, list_box) = sidebar::build_sidebar(&extensions);

    let main_stack = Stack::builder()
        .transition_type(StackTransitionType::Crossfade)
        .hexpand(true)
        .vexpand(true)
        .build();

    // Document Extension: Markdown Viewer
    let md_viewer = markdown_viewer::build_markdown_viewer(&window);
    main_stack.add_named(&md_viewer, Some("markdown-viewer"));

    // Utilities Extensions: QR Studio + Authenticator + Media Downloader + Image Studio + Calendar Planner + Task Manager
    let auth_store = AuthenticatorStore::load_default();
    let qr_ext = qr_view::build_qr_view(&window, &auth_store);
    let auth_ext = authenticator_view::build_authenticator_view(&window, &auth_store);
    let ytdlp_ext = ytdlp_view::build_ytdlp_view(&window);
    let image_ext = image_view::build_image_view(&window);
    let calendar_ext = calendar_view::build_calendar_view(&window);
    let tasks_ext = tasks_view::build_tasks_view(&window);
    main_stack.add_named(&qr_ext, Some("qr-studio"));
    main_stack.add_named(&auth_ext.widget, Some("authenticator"));
    main_stack.add_named(&ytdlp_ext, Some("media-downloader"));
    main_stack.add_named(&image_ext, Some("image-studio"));
    main_stack.add_named(&calendar_ext, Some("calendar-planner"));
    main_stack.add_named(&tasks_ext, Some("task-manager"));

    // Audio Studio Host (shared AudioDeck + 5 sub-extensions)
    let audio_session = AudioSession::new();
    let audio_host = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .hexpand(true)
        .vexpand(true)
        .build();

    let audio_deck = deck::build_audio_deck(&window, &audio_host, &audio_session);
    let audio_stack = Stack::builder()
        .transition_type(StackTransitionType::Crossfade)
        .hexpand(true)
        .vexpand(true)
        .build();

    let waveform_ext = waveform_markers::build_waveform_markers_view(&window, &audio_session);
    let metadata_ext = metadata_view::build_metadata_view(&window, &audio_session);
    let spectrum_ext = spectrum_view::build_spectrum_view(&audio_session);
    let lufs_ext = lufs_view::build_lufs_view(&audio_session);
    let stereo_ext = stereo_view::build_stereo_view(&audio_session);
    let concat_ext = concat_view::build_concat_view(&window, &audio_session);

    audio_stack.add_named(&waveform_ext.widget, Some("audio-waveform"));
    audio_stack.add_named(&metadata_ext, Some("audio-metadata"));
    audio_stack.add_named(&spectrum_ext.widget, Some("audio-spectrum"));
    audio_stack.add_named(&lufs_ext.widget, Some("audio-lufs"));
    audio_stack.add_named(&stereo_ext.widget, Some("audio-stereo"));
    audio_stack.add_named(&concat_ext, Some("audio-concat"));

    audio_host.append(&audio_deck.widget);
    audio_host.append(&audio_stack);
    main_stack.add_named(&audio_host, Some("audio-host"));

    let paned = Paned::builder()
        .orientation(Orientation::Horizontal)
        .start_child(&sidebar_box)
        .end_child(&main_stack)
        .position(230)
        .resize_start_child(false)
        .shrink_start_child(false)
        .resize_end_child(true)
        .shrink_end_child(false)
        .build();

    window.set_child(Some(&paned));

    // Sidebar navigation
    {
        let main_stack_weak = main_stack.downgrade();
        let audio_stack_weak = audio_stack.downgrade();
        let subtitle_weak = subtitle_label.downgrade();
        let exts = extensions;

        list_box.connect_row_selected(move |_, row| {
            let Some(row) = row else {
                return;
            };
            let idx = row.index();
            if idx < 0 {
                return;
            }
            let Some(ext) = exts.get(idx as usize) else {
                return;
            };
            if let Some(subtitle) = subtitle_weak.upgrade() {
                subtitle.set_label(ext.title);
            }
            match ext.category {
                ExtensionCategory::Document | ExtensionCategory::Utilities => {
                    if let Some(ms) = main_stack_weak.upgrade() {
                        ms.set_visible_child_name(ext.id);
                    }
                }
                ExtensionCategory::AudioStudio => {
                    if let Some(ms) = main_stack_weak.upgrade() {
                        ms.set_visible_child_name("audio-host");
                    }
                    if let Some(as_) = audio_stack_weak.upgrade() {
                        as_.set_visible_child_name(ext.id);
                    }
                }
            }
        });
    }

    let sidebar_weak = sidebar_box.downgrade();
    sidebar_toggle.connect_toggled(move |btn| {
        if let Some(sidebar) = sidebar_weak.upgrade() {
            sidebar.set_visible(btn.is_active());
        }
    });

    // 30fps UI refresh loop for Audio Studio real-time views
    {
        let main_stack_weak = main_stack.downgrade();
        let audio_stack_weak = audio_stack.downgrade();
        let session = audio_session;
        let deck_handle = audio_deck;
        let wf = waveform_ext;
        let sp = spectrum_ext;
        let lf = lufs_ext;
        let st = stereo_ext;
        let auth = auth_ext;

        glib::timeout_add_local(Duration::from_millis(33), move || {
            let is_playing = session.tick();

            let Some(ms) = main_stack_weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let visible_name = ms.visible_child_name();
            if visible_name.as_deref() == Some("authenticator") {
                auth.refresh();
                return glib::ControlFlow::Continue;
            }
            if visible_name.as_deref() != Some("audio-host") {
                return glib::ControlFlow::Continue;
            }

            if is_playing {
                deck_handle.refresh_timecode();
            }

            let active_audio = audio_stack_weak
                .upgrade()
                .and_then(|s| s.visible_child_name())
                .map(|g| g.to_string());

            match active_audio.as_deref() {
                Some("audio-waveform") if is_playing => wf.refresh_playhead(),
                Some("audio-spectrum") => sp.refresh(is_playing),
                Some("audio-lufs") if is_playing => lf.refresh(),
                Some("audio-stereo") => st.refresh(),
                _ => {}
            }

            glib::ControlFlow::Continue
        });
    }

    window
}
