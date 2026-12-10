use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    Align, ApplicationWindow, Box as GtkBox, Button, DropDown, DropTarget, Editable,
    EventControllerKey, Label, Orientation, PropagationPhase, Scale, Text, TextView,
    ToggleButton, pango,
};

use crate::audio::markers::format_time;
use crate::audio::metadata::format_summary_pill;
use crate::audio::session::{AudioSession, SessionEvent};
use crate::tools::audio::open_file_dialog;

pub struct AudioDeckHandle {
    pub widget: GtkBox,
    time_label: Label,
    session: AudioSession,
}

impl AudioDeckHandle {
    pub fn refresh_timecode(&self) {
        let cur = self.session.current_secs();
        let dur = self.session.duration_secs();
        self.time_label
            .set_label(&format!("{} / {}", format_time(cur), format_time(dur)));
    }
}

/// Builds the shared File + Transport deck and attaches global audio drag-and-drop
/// and keyboard shortcuts to `audio_host`.
pub fn build_audio_deck(
    window: &ApplicationWindow,
    audio_host: &GtkBox,
    session: &AudioSession,
) -> AudioDeckHandle {
    let deck = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(8)
        .css_classes(["audio-deck"])
        .build();

    // --- Row 1: File summary + Open + Demo ---
    let file_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();

    let file_pill = Label::builder()
        .label("No audio loaded — Drop file or click Open / Demo")
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(pango::EllipsizeMode::Middle)
        .css_classes(["file-pill", "dim-label"])
        .build();

    let open_btn = Button::builder()
        .label("Open Audio…")
        .icon_name("document-open-symbolic")
        .css_classes(["suggested-action"])
        .tooltip_text("Load MP3, WAV, FLAC, OGG, M4A, AAC, AIFF")
        .build();

    let demo_btn = Button::builder()
        .label("Demo Audio")
        .icon_name("audio-x-generic-symbolic")
        .tooltip_text("Generate 12s stereo demo chord progression + 120 BPM kick")
        .build();

    file_row.append(&file_pill);
    file_row.append(&open_btn);
    file_row.append(&demo_btn);

    // --- Row 2: Transport Controls ---
    let transport_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();

    let play_btn = Button::builder()
        .icon_name("media-playback-start-symbolic")
        .label("Play")
        .sensitive(false)
        .css_classes(["suggested-action"])
        .tooltip_text("Play / Pause (Space)")
        .build();

    let stop_btn = Button::builder()
        .icon_name("media-playback-stop-symbolic")
        .sensitive(false)
        .tooltip_text("Stop and return to start")
        .build();

    let loop_btn = ToggleButton::builder()
        .icon_name("media-playlist-repeat-symbolic")
        .label("Loop")
        .sensitive(false)
        .tooltip_text("Toggle loop playback")
        .build();

    let time_label = Label::builder()
        .label("00:00.000 / 00:00.000")
        .css_classes(["time-readout"])
        .width_chars(21)
        .build();

    let speed_lbl = Label::builder()
        .label("Speed")
        .css_classes(["dim-label"])
        .margin_start(4)
        .build();
    let speed_options = ["0.5x", "0.75x", "1.0x", "1.25x", "1.5x", "2.0x"];
    let speed_values = [0.5_f32, 0.75, 1.0, 1.25, 1.5, 2.0];
    let speed_dropdown = DropDown::from_strings(&speed_options);
    speed_dropdown.set_selected(2);
    speed_dropdown.set_tooltip_text(Some("Playback speed"));

    let vol_lbl = Label::builder()
        .label("Vol")
        .css_classes(["dim-label"])
        .margin_start(4)
        .build();
    let vol_scale = Scale::with_range(Orientation::Horizontal, 0.0, 1.0, 0.01);
    vol_scale.set_value(0.9);
    vol_scale.set_width_request(95);
    vol_scale.set_draw_value(false);
    vol_scale.set_tooltip_text(Some("Output volume"));

    let spacer = GtkBox::builder().hexpand(true).build();

    let add_marker_btn = Button::builder()
        .label("+ Marker [M]")
        .sensitive(false)
        .halign(Align::End)
        .tooltip_text("Add marker at current playhead (M)")
        .build();

    transport_row.append(&play_btn);
    transport_row.append(&stop_btn);
    transport_row.append(&loop_btn);
    transport_row.append(&time_label);
    transport_row.append(&speed_lbl);
    transport_row.append(&speed_dropdown);
    transport_row.append(&vol_lbl);
    transport_row.append(&vol_scale);
    transport_row.append(&spacer);
    transport_row.append(&add_marker_btn);

    deck.append(&file_row);
    deck.append(&transport_row);

    // --- Event Wiring ---
    {
        let window = window.clone();
        let session = session.clone();
        open_btn.connect_clicked(move |_| {
            let s = session.clone();
            open_file_dialog(
                &window,
                "Open Audio File",
                "Audio Files",
                &[
                    "*.mp3", "*.wav", "*.flac", "*.ogg", "*.m4a", "*.aac", "*.aiff", "*.aif",
                    "*.opus",
                ],
                move |path| {
                    s.load_file_async(path);
                },
            );
        });
    }

    {
        let session = session.clone();
        demo_btn.connect_clicked(move |_| {
            session.load_demo();
        });
    }

    {
        let session = session.clone();
        play_btn.connect_clicked(move |_| {
            session.toggle_play();
        });
    }

    {
        let session = session.clone();
        stop_btn.connect_clicked(move |_| {
            session.stop();
        });
    }

    {
        let session = session.clone();
        loop_btn.connect_toggled(move |btn| {
            session.set_loop(btn.is_active());
        });
    }

    {
        let session = session.clone();
        speed_dropdown.connect_selected_notify(move |dd| {
            let idx = dd.selected() as usize;
            if let Some(&rate) = speed_values.get(idx) {
                session.set_rate(rate);
            }
        });
    }

    {
        let session = session.clone();
        vol_scale.connect_value_changed(move |scale| {
            session.set_volume(scale.value() as f32);
        });
    }

    {
        let session = session.clone();
        add_marker_btn.connect_clicked(move |_| {
            let cur = session.current_secs();
            let count = session.borrow().markers.len() + 1;
            session.add_marker(cur, format!("Marker {count}"), "#38bdf8".to_string());
        });
    }

    // Drag-and-Drop anywhere on audio_host
    let drop_target = DropTarget::new(glib::Type::INVALID, gdk::DragAction::COPY);
    drop_target.set_propagation_phase(PropagationPhase::Capture);
    drop_target.set_types(&[gdk::FileList::static_type(), gio::File::static_type()]);

    {
        let host_weak = audio_host.downgrade();
        drop_target.connect_enter(move |_, _, _| {
            if let Some(host) = host_weak.upgrade() {
                host.add_css_class("drop-active");
            }
            gdk::DragAction::COPY
        });
    }
    {
        let host_weak = audio_host.downgrade();
        drop_target.connect_leave(move |_| {
            if let Some(host) = host_weak.upgrade() {
                host.remove_css_class("drop-active");
            }
        });
    }
    {
        let host_weak = audio_host.downgrade();
        let session = session.clone();
        drop_target.connect_drop(move |_, value, _, _| {
            if let Some(host) = host_weak.upgrade() {
                host.remove_css_class("drop-active");
            }
            let file = if let Ok(list) = value.get::<gdk::FileList>() {
                list.files().into_iter().next()
            } else {
                value.get::<gio::File>().ok()
            };
            if let Some(path) = file.and_then(|f| f.path()) {
                session.load_file_async(path);
                return true;
            }
            false
        });
    }
    audio_host.add_controller(drop_target);

    // Keyboard shortcuts on audio_host (Space, M, Left, Right)
    let key_ctrl = EventControllerKey::new();
    {
        let window_weak = window.downgrade();
        let session = session.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, state| {
            if let Some(win) = window_weak.upgrade()
                && let Some(focus) = gtk4::prelude::GtkWindowExt::focus(&win)
                && (focus.is::<Editable>() || focus.is::<TextView>() || focus.is::<Text>())
            {
                return glib::Propagation::Proceed;
            }

            let has_track = session.borrow().buffer.is_some();
            if !has_track {
                return glib::Propagation::Proceed;
            }

            match key {
                gdk::Key::space => {
                    session.toggle_play();
                    glib::Propagation::Stop
                }
                gdk::Key::m | gdk::Key::M => {
                    let cur = session.current_secs();
                    let count = session.borrow().markers.len() + 1;
                    session.add_marker(cur, format!("Marker {count}"), "#38bdf8".to_string());
                    glib::Propagation::Stop
                }
                gdk::Key::Left => {
                    let step = if state.contains(gdk::ModifierType::SHIFT_MASK) {
                        1.0
                    } else {
                        5.0
                    };
                    let cur = session.current_secs();
                    session.seek_secs(cur - step);
                    glib::Propagation::Stop
                }
                gdk::Key::Right => {
                    let step = if state.contains(gdk::ModifierType::SHIFT_MASK) {
                        1.0
                    } else {
                        5.0
                    };
                    let cur = session.current_secs();
                    session.seek_secs(cur + step);
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
    }
    audio_host.add_controller(key_ctrl);

    // Session reactivity
    {
        let session_ref = session.clone();
        let file_pill = file_pill.clone();
        let play_btn = play_btn.clone();
        let stop_btn = stop_btn.clone();
        let loop_btn = loop_btn.clone();
        let add_marker_btn = add_marker_btn.clone();
        let time_label = time_label.clone();

        session.subscribe(move |ev| match ev {
            SessionEvent::Loading(name) => {
                file_pill.set_label(&format!("Processing {name}..."));
                play_btn.set_sensitive(false);
                stop_btn.set_sensitive(false);
                loop_btn.set_sensitive(false);
                add_marker_btn.set_sensitive(false);
            }
            SessionEvent::TrackLoaded => {
                let inner = session_ref.borrow();
                if let Some(buf) = &inner.buffer {
                    file_pill.set_label(&format_summary_pill(
                        &buf.file_name,
                        buf.sample_rate,
                        buf.channels,
                        buf.file_size,
                    ));
                    play_btn.set_sensitive(true);
                    stop_btn.set_sensitive(true);
                    loop_btn.set_sensitive(true);
                    add_marker_btn.set_sensitive(true);
                }
                let cur = inner.player.current_secs();
                let dur = inner.buffer.as_ref().map(|b| b.duration_secs()).unwrap_or(0.0);
                time_label.set_label(&format!("{} / {}", format_time(cur), format_time(dur)));
                play_btn.set_icon_name("media-playback-start-symbolic");
                play_btn.set_label("Play");
            }
            SessionEvent::TransportChanged => {
                let inner = session_ref.borrow();
                if inner.player.is_playing() {
                    play_btn.set_icon_name("media-playback-pause-symbolic");
                    play_btn.set_label("Pause");
                } else {
                    play_btn.set_icon_name("media-playback-start-symbolic");
                    play_btn.set_label("Play");
                }
                let cur = inner.player.current_secs();
                let dur = inner.buffer.as_ref().map(|b| b.duration_secs()).unwrap_or(0.0);
                time_label.set_label(&format!("{} / {}", format_time(cur), format_time(dur)));
            }
            SessionEvent::StatusChanged(msg) if session_ref.borrow().buffer.is_none() => {
                file_pill.set_label(msg);
            }
            _ => {}
        });
    }

    AudioDeckHandle {
        widget: deck,
        time_label,
        session: session.clone(),
    }
}
