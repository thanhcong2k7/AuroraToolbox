#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

mod audio;
mod bg;
mod tools;
mod ui;

use std::path::PathBuf;

use gtk4::gdk;
use gtk4::prelude::*;
use gtk4::{Application, CssProvider, IconTheme, STYLE_PROVIDER_PRIORITY_APPLICATION, Window};

const APP_ID: &str = "com.auroratoolbox.app";
pub const APP_LOGO_PNG: &[u8] = include_bytes!("../assets/logo.png");

const APP_CSS: &str = r#"
.sidebar-header {
    padding: 12px 14px 4px 14px;
    font-weight: 700;
    letter-spacing: 0.06em;
}

.sidebar-section-header {
    padding: 10px 12px 4px 12px;
    font-size: 0.78em;
    font-weight: 700;
    letter-spacing: 0.06em;
}

.toolbar-bar {
    padding: 8px 12px;
    border-bottom: 1px solid alpha(@borders, 0.7);
    background-color: @headerbar_bg_color;
}

.markdown-raw-editor {
    font-family: "JetBrains Mono", "Fira Code", "Ubuntu Mono", monospace;
    font-size: 13px;
    padding: 12px;
}

.drop-active {
    outline: 2px dashed @accent_bg_color;
    outline-offset: -4px;
    background-color: alpha(@accent_bg_color, 0.08);
}

.status-bar {
    padding: 5px 12px;
    border-top: 1px solid alpha(@borders, 0.7);
    font-size: 0.85em;
}

.audio-deck {
    padding: 8px 12px;
    border-bottom: 1px solid alpha(@borders, 0.75);
    background-color: @headerbar_bg_color;
}

.file-pill {
    font-family: "JetBrains Mono", "Ubuntu Mono", monospace;
    font-size: 0.85em;
    padding: 4px 10px;
    border-radius: 99px;
    border: 1px solid alpha(@borders, 0.8);
    background-color: alpha(@theme_bg_color, 0.75);
}

.time-readout {
    font-family: "JetBrains Mono", "Ubuntu Mono", monospace;
    font-size: 0.95em;
    font-weight: 600;
    padding: 4px 10px;
    border-radius: 6px;
    border: 1px solid alpha(@borders, 0.8);
    background-color: alpha(@theme_bg_color, 0.75);
}

.mono-value {
    font-family: "JetBrains Mono", "Ubuntu Mono", monospace;
}

.canvas-frame {
    border: 1px solid #21262d;
    border-radius: 6px;
    background-color: #080b10;
}

.panel-card {
    padding: 12px;
    border: 1px solid alpha(@borders, 0.75);
    border-radius: 8px;
    background-color: alpha(@theme_base_color, 0.65);
}

.kpi-card {
    padding: 10px 12px;
    border: 1px solid alpha(@borders, 0.75);
    border-radius: 6px;
    background-color: alpha(@theme_bg_color, 0.75);
}

.kpi-value {
    font-family: "JetBrains Mono", "Ubuntu Mono", monospace;
    font-size: 1.45em;
    font-weight: 700;
    color: @accent_color;
}

.kpi-value-good {
    color: #3fb950;
}

.kpi-value-bad {
    color: #f85149;
}

.target-card {
    padding: 8px 12px;
    border: 1px solid alpha(@borders, 0.75);
    border-radius: 6px;
    background-color: alpha(@theme_bg_color, 0.75);
}

.target-good {
    color: #3fb950;
    font-weight: 700;
}

.target-loud {
    color: #d29922;
    font-weight: 700;
}

.target-quiet {
    color: #38bdf8;
    font-weight: 700;
}

.marker-row-active {
    background-color: alpha(@accent_bg_color, 0.14);
}

.otp-code {
    font-family: "JetBrains Mono", "Ubuntu Mono", monospace;
    font-size: 1.55em;
    font-weight: 700;
    letter-spacing: 0.08em;
    color: @accent_color;
}

.qr-canvas-frame {
    border: 1px solid #21262d;
    border-radius: 8px;
    background-color: #141921;
}

.badge-pill {
    font-size: 0.78em;
    padding: 2px 8px;
    border-radius: 99px;
    border: 1px solid alpha(@borders, 0.75);
}

.cal-cat-general {
    background-color: alpha(#8b949e, 0.18);
    color: #c9d1d9;
}

.cal-cat-work {
    background-color: alpha(#38bdf8, 0.18);
    color: #38bdf8;
}

.cal-cat-personal {
    background-color: alpha(#3fb950, 0.18);
    color: #3fb950;
}

.cal-cat-meeting {
    background-color: alpha(#a371f7, 0.18);
    color: #c297ff;
}

.cal-cat-deadline {
    background-color: alpha(#f85149, 0.2);
    color: #ff7b72;
}

.cal-event-done {
    text-decoration: line-through;
    opacity: 0.58;
}

.cal-daemon-on {
    background-color: alpha(#3fb950, 0.18);
    color: #3fb950;
    border-color: alpha(#3fb950, 0.45);
    font-weight: 600;
}

.cal-daemon-off {
    background-color: alpha(#d29922, 0.15);
    color: #d29922;
    border-color: alpha(#d29922, 0.4);
}

.task-prio-low {
    background-color: alpha(#8b949e, 0.18);
    color: #9ea7b3;
}

.task-prio-normal {
    background-color: alpha(#38bdf8, 0.16);
    color: #38bdf8;
}

.task-prio-high {
    background-color: alpha(#d29922, 0.2);
    color: #e3b341;
}

.task-prio-urgent {
    background-color: alpha(#f85149, 0.22);
    color: #ff7b72;
    font-weight: 700;
}

.task-status-queued {
    background-color: alpha(#8b949e, 0.14);
    color: #c9d1d9;
}

.task-status-progress {
    background-color: alpha(#3fb950, 0.18);
    color: #3fb950;
    font-weight: 600;
}

.task-status-blocked {
    background-color: alpha(#f85149, 0.16);
    color: #ffa198;
}

.task-status-done {
    background-color: alpha(#3fb950, 0.1);
    color: #7ee787;
}

.task-done-title {
    text-decoration: line-through;
    opacity: 0.58;
}

.marker-blend-badge {
    background-color: alpha(#d29922, 0.2);
    color: #e3b341;
    border-color: alpha(#d29922, 0.45);
}

.marker-trimmed-badge {
    background-color: alpha(#f85149, 0.18);
    color: #ffa198;
    border-color: alpha(#f85149, 0.4);
}
"#;

fn register_app_icon(display: &gdk::Display) {
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .or_else(|| std::env::var_os("LOCALAPPDATA"))
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share"))
        });

    if let Some(base) = data_home {
        let icons_root = base.join("icons");
        let icon_file = icons_root
            .join("hicolor")
            .join("256x256")
            .join("apps")
            .join("com.auroratoolbox.app.png");
        if !icon_file.exists()
            && let Some(parent) = icon_file.parent()
            && std::fs::create_dir_all(parent).is_ok()
        {
            let _ = std::fs::write(&icon_file, APP_LOGO_PNG);
        }
        IconTheme::for_display(display).add_search_path(&icons_root);
    }

    Window::set_default_icon_name(APP_ID);
}

fn load_app_css() {
    let provider = CssProvider::new();
    provider.load_from_data(APP_CSS);

    if let Some(display) = gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        register_app_icon(&display);
    }
}

fn main() -> gtk4::glib::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--reminder-daemon") {
        if let Err(err) = tools::calendar::run_reminder_daemon() {
            eprintln!("AuroraToolbox reminder daemon error: {err}");
            return gtk4::glib::ExitCode::FAILURE;
        }
        return gtk4::glib::ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "--check-reminders") {
        match tools::calendar::check_and_notify_default() {
            Ok(due) => {
                println!("Checked reminders: {} due", due.len());
                return gtk4::glib::ExitCode::SUCCESS;
            }
            Err(err) => {
                eprintln!("AuroraToolbox reminder check error: {err}");
                return gtk4::glib::ExitCode::FAILURE;
            }
        }
    }

    let app = Application::builder().application_id(APP_ID).build();

    app.connect_startup(|_| load_app_css());
    app.connect_activate(|app| {
        let window = ui::window::build_window(app);
        window.present();
    });

    app.run()
}
