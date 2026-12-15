pub mod audio;
pub mod authenticator_view;
pub mod calendar;
pub mod calendar_view;
pub mod image_ops;
pub mod image_view;
pub mod markdown;
pub mod markdown_viewer;
pub mod qr;
pub mod qr_view;
pub mod tasks;
pub mod tasks_view;
pub mod totp;
pub mod ytdlp;
pub mod ytdlp_view;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtensionCategory {
    Document,
    Utilities,
    AudioStudio,
}

impl ExtensionCategory {
    pub fn label(self) -> &'static str {
        match self {
            Self::Document => "DOCUMENT",
            Self::Utilities => "UTILITIES",
            Self::AudioStudio => "AUDIO STUDIO",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ExtensionInfo {
    pub id: &'static str,
    pub title: &'static str,
    pub icon_name: &'static str,
    pub category: ExtensionCategory,
}

pub fn default_extensions() -> Vec<ExtensionInfo> {
    vec![
        ExtensionInfo {
            id: "markdown-viewer",
            title: "Markdown Viewer",
            icon_name: "text-x-generic-symbolic",
            category: ExtensionCategory::Document,
        },
        ExtensionInfo {
            id: "qr-studio",
            title: "QR Encoder / Decoder",
            icon_name: "view-grid-symbolic",
            category: ExtensionCategory::Utilities,
        },
        ExtensionInfo {
            id: "authenticator",
            title: "Authenticator",
            icon_name: "dialog-password-symbolic",
            category: ExtensionCategory::Utilities,
        },
        ExtensionInfo {
            id: "media-downloader",
            title: "Media Downloader",
            icon_name: "folder-download-symbolic",
            category: ExtensionCategory::Utilities,
        },
        ExtensionInfo {
            id: "image-studio",
            title: "Image Studio",
            icon_name: "image-x-generic-symbolic",
            category: ExtensionCategory::Utilities,
        },
        ExtensionInfo {
            id: "calendar-planner",
            title: "Calendar Planner",
            icon_name: "x-office-calendar-symbolic",
            category: ExtensionCategory::Utilities,
        },
        ExtensionInfo {
            id: "task-manager",
            title: "Task Manager",
            icon_name: "view-list-symbolic",
            category: ExtensionCategory::Utilities,
        },
        ExtensionInfo {
            id: "audio-waveform",
            title: "Waveform & Markers",
            icon_name: "audio-x-generic-symbolic",
            category: ExtensionCategory::AudioStudio,
        },
        ExtensionInfo {
            id: "audio-metadata",
            title: "Audio Metadata",
            icon_name: "document-properties-symbolic",
            category: ExtensionCategory::AudioStudio,
        },
        ExtensionInfo {
            id: "audio-spectrum",
            title: "Spectrum Analyzer",
            icon_name: "utilities-system-monitor-symbolic",
            category: ExtensionCategory::AudioStudio,
        },
        ExtensionInfo {
            id: "audio-lufs",
            title: "LUFS & Loudness",
            icon_name: "audio-volume-high-symbolic",
            category: ExtensionCategory::AudioStudio,
        },
        ExtensionInfo {
            id: "audio-stereo",
            title: "Stereo & Scope",
            icon_name: "media-optical-symbolic",
            category: ExtensionCategory::AudioStudio,
        },
        ExtensionInfo {
            id: "audio-concat",
            title: "Concat & Cutter",
            icon_name: "edit-cut-symbolic",
            category: ExtensionCategory::AudioStudio,
        },
    ]
}
