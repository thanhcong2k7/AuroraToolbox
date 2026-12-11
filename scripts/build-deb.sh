#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

CARGO_VERSION="$(awk -F'"' '/^version *= *"/ { print $2; exit }' Cargo.toml)"
RAW_VERSION="${1:-${CARGO_VERSION}}"
DEB_VERSION="${RAW_VERSION#v}"
OUTPUT_DIR="${2:-dist}"

if [[ -z "${DEB_VERSION}" || ! "${DEB_VERSION}" =~ ^[0-9] ]]; then
  echo "Error: Debian package version '${DEB_VERSION}' must start with a digit." >&2
  exit 1
fi

BINARY_PATH="target/release/aurora-toolbox"
if [[ ! -f "${BINARY_PATH}" ]]; then
  echo "Error: Release binary not found at '${BINARY_PATH}'." >&2
  echo "Build it first with: cargo build --locked --release && strip ${BINARY_PATH}" >&2
  exit 1
fi

ARCH="$(dpkg --print-architecture)"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "${TMP_DIR}"' EXIT

PKG_DIR="${TMP_DIR}/aurora-toolbox_${DEB_VERSION}_${ARCH}"

install -Dm755 "${BINARY_PATH}" "${PKG_DIR}/usr/bin/aurora-toolbox"
install -Dm644 "assets/com.auroratoolbox.app.desktop" \
  "${PKG_DIR}/usr/share/applications/com.auroratoolbox.app.desktop"
install -Dm644 "assets/logo.png" \
  "${PKG_DIR}/usr/share/icons/hicolor/512x512/apps/com.auroratoolbox.app.png"
install -Dm644 "assets/logo.png" \
  "${PKG_DIR}/usr/share/pixmaps/com.auroratoolbox.app.png"
install -Dm644 "README.md" \
  "${PKG_DIR}/usr/share/doc/aurora-toolbox/README.md"

install -d -m755 "${PKG_DIR}/usr/lib/systemd/user"
cat > "${PKG_DIR}/usr/lib/systemd/user/aurora-toolbox-reminders.service" <<'EOF'
[Unit]
Description=AuroraToolbox Calendar Reminder Daemon
After=graphical-session.target
PartOf=graphical-session.target

[Service]
Type=simple
ExecStart=/usr/bin/aurora-toolbox --reminder-daemon
Restart=on-failure
RestartSec=10

[Install]
WantedBy=default.target
EOF
chmod 644 "${PKG_DIR}/usr/lib/systemd/user/aurora-toolbox-reminders.service"

INSTALLED_SIZE="$(du -sk "${PKG_DIR}/usr" | awk '{print $1}')"

install -d -m755 "${PKG_DIR}/DEBIAN"
cat > "${PKG_DIR}/DEBIAN/control" <<EOF
Package: aurora-toolbox
Version: ${DEB_VERSION}
Section: utils
Priority: optional
Architecture: ${ARCH}
Installed-Size: ${INSTALLED_SIZE}
Depends: libgtk-4-1, libwebkitgtk-6.0-4, libasound2t64 | libasound2
Suggests: ffmpeg, yt-dlp
Maintainer: AuroraToolbox Maintainers <noreply@github.com>
Homepage: https://github.com/thanhcong2k7/AuroraToolbox
Description: Native Linux desktop toolbox for creators and developers
 AuroraToolbox is a native GTK4 desktop application bundling a Markdown
 Viewer, Audio Studio (Waveform & Markers, Metadata, Spectrum & Spectrogram,
 LUFS Loudness, Stereo & Scope), QR Encoder/Decoder, TOTP/HOTP Authenticator,
 Media Downloader (yt-dlp + FFmpeg), and Image Studio (Crop, Resize, Rotate,
 EXIF Inspector, and AI/Classical Upscaler).
EOF
chmod 644 "${PKG_DIR}/DEBIAN/control"

for script in postinst postrm; do
  cat > "${PKG_DIR}/DEBIAN/${script}" <<'EOF'
#!/bin/sh
set -e
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database -q /usr/share/applications || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor || true
fi
EOF
  if [ "${script}" = "postinst" ]; then
    cat >> "${PKG_DIR}/DEBIAN/${script}" <<'EOF'
if command -v systemctl >/dev/null 2>&1; then
  systemctl --global enable aurora-toolbox-reminders.service >/dev/null 2>&1 || true
fi
EOF
  fi
  chmod 755 "${PKG_DIR}/DEBIAN/${script}"
done

cat > "${PKG_DIR}/DEBIAN/prerm" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = "remove" ] && command -v systemctl >/dev/null 2>&1; then
  systemctl --global disable aurora-toolbox-reminders.service >/dev/null 2>&1 || true
fi
EOF
chmod 755 "${PKG_DIR}/DEBIAN/prerm"

mkdir -p "${OUTPUT_DIR}"
DEB_FILENAME="aurora-toolbox_${DEB_VERSION}_${ARCH}.deb"
DEB_PATH="${OUTPUT_DIR}/${DEB_FILENAME}"

dpkg-deb --root-owner-group --build "${PKG_DIR}" "${DEB_PATH}"
(cd "${OUTPUT_DIR}" && sha256sum "${DEB_FILENAME}" > "${DEB_FILENAME}.sha256")

echo "Created package: ${DEB_PATH}"
echo "Created checksum: ${DEB_PATH}.sha256"
