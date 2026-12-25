# AuroraToolbox

A native Linux desktop toolbox built in Rust with GTK4 and WebKitGTK 6.0.

## Extensions

### Document
- **Markdown Viewer** - Live preview, Split, and Raw editing modes with drag-and-drop and clipboard paste support.

### Utilities
- **QR Encoder / Decoder** — Live QR generation (PNG/SVG export, clipboard copy) and dual-engine (`rxing` + `rqrr`) multi-stage decoding for real-world photos, screenshots, and `otpauth://` payloads.
- **Authenticator** — RFC 4226 (HOTP) and RFC 6238 (TOTP) 2FA manager with QR import, backup QR export, and persistent local storage.
- **Media Downloader** — `yt-dlp` metadata/thumbnail/description/format extractor and downloader with `ffmpeg` audio/video conversion.
- **Image Studio** — Interactive crop, resize, rotate/flip, EXIF & resolution inspector, format conversion, and multi-engine upscaling (built-in Smart Detail / Lanczos3 / Catmull-Rom / Nearest, downloadable ONNX ESPCN, and Real-ESRGAN Vulkan GPU).

### Audio Studio
- **Waveform & Markers** — Zoomable waveform, minimap, and JSON/SRT/LRC/CSV markers.
- **Audio Metadata** — ID3v2 / Vorbis / MP4 / RIFF tag viewer & editor.
- **Spectrum Analyzer** — Live FFT frequency spectrum and zoomable full-track spectrogram.
- **LUFS & Loudness** — Offline ITU-R BS.1770-4 loudness analysis, real-time meters, and streaming/broadcast targets.
- **Stereo & Scope** — Vectorscope, phase correlation meter, and zero-crossing oscilloscope.

## System Dependencies (Ubuntu / Debian)

```bash
sudo apt install libgtk-4-dev libwebkitgtk-6.0-dev libasound2-dev pkg-config build-essential
```

Optional runtime tools for **Media Downloader** & **Image Studio**:
- `yt-dlp`, `ffmpeg`, `curl`, `unzip`

## Build & Run

```bash
cargo test
cargo build --release
./target/release/aurora-toolbox
```

## GitHub Releases

Pushing a version tag (for example `v0.1.0`) triggers `.github/workflows/release.yml` to run tests, clippy, build the stripped release binary, upload CI artifacts, and create a GitHub Release:

```bash
git tag v0.1.0
git push origin main --tags
```
