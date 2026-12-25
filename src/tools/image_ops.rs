use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use exif::{In, Reader as ExifReader, Tag};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{ColorType, DynamicImage, ImageFormat, Luma, RgbaImage};
use tract_onnx::prelude::*;

use crate::tools::ytdlp::format_bytes;

#[derive(Clone, Debug)]
pub struct ImageMeta {
    pub file_name: String,
    pub file_size: Option<u64>,
    pub format: String,
    pub width: u32,
    pub height: u32,
    pub megapixels: f64,
    pub aspect_ratio: String,
    pub color_type: String,
    pub has_alpha: bool,
    pub exif_entries: Vec<(String, String)>,
}

impl ImageMeta {
    pub fn summary_pill(&self) -> String {
        let mut parts = vec![
            format!("{} × {}", self.width, self.height),
            format!("{:.2} MP", self.megapixels),
            self.aspect_ratio.clone(),
            self.color_type.clone(),
        ];
        if let Some(sz) = self.file_size {
            parts.push(format_bytes(sz));
        }
        parts.join("  ·  ")
    }

    pub fn to_plain_text(&self) -> String {
        let mut lines = vec![
            format!("File: {}", self.file_name),
            format!("Format: {}", self.format),
            format!("Resolution: {} × {} px", self.width, self.height),
            format!("Megapixels: {:.2} MP", self.megapixels),
            format!("Aspect Ratio: {}", self.aspect_ratio),
            format!("Color Type: {}", self.color_type),
            format!("Alpha Channel: {}", if self.has_alpha { "Yes" } else { "No" }),
        ];
        if let Some(sz) = self.file_size {
            lines.push(format!("File Size: {}", format_bytes(sz)));
        }
        if !self.exif_entries.is_empty() {
            lines.push(String::new());
            lines.push("EXIF Metadata:".to_string());
            for (k, v) in &self.exif_entries {
                lines.push(format!("  {k}: {v}"));
            }
        }
        lines.join("\n")
    }
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a.max(1)
}

pub fn compute_aspect_ratio(w: u32, h: u32) -> String {
    if w == 0 || h == 0 {
        return "0:0".to_string();
    }
    let g = gcd(w, h);
    let rw = w / g;
    let rh = h / g;
    let decimal = (w as f64) / (h as f64);
    if rw <= 64 && rh <= 64 {
        format!("{rw}:{rh} ({decimal:.2}:1)")
    } else {
        format!("{decimal:.2}:1")
    }
}

pub fn parse_exif_bytes(bytes: &[u8]) -> Vec<(String, String)> {
    let Ok(exif_data) = ExifReader::new().read_from_container(&mut Cursor::new(bytes)) else {
        return Vec::new();
    };

    let desired_tags: &[(Tag, &str)] = &[
        (Tag::Make, "Camera Make"),
        (Tag::Model, "Camera Model"),
        (Tag::LensModel, "Lens"),
        (Tag::DateTimeOriginal, "Date Taken"),
        (Tag::DateTime, "Date Modified"),
        (Tag::ExposureTime, "Shutter Speed"),
        (Tag::FNumber, "Aperture"),
        (Tag::PhotographicSensitivity, "ISO"),
        (Tag::FocalLength, "Focal Length"),
        (Tag::FocalLengthIn35mmFilm, "35mm Focal Length"),
        (Tag::Orientation, "Orientation"),
        (Tag::ColorSpace, "Color Space"),
        (Tag::Software, "Software"),
        (Tag::Artist, "Artist"),
        (Tag::Copyright, "Copyright"),
        (Tag::GPSLatitude, "GPS Latitude"),
        (Tag::GPSLongitude, "GPS Longitude"),
    ];

    let mut entries = Vec::new();
    for &(tag, label) in desired_tags {
        if let Some(field) = exif_data.get_field(tag, In::PRIMARY) {
            let val = field.display_value().with_unit(&exif_data).to_string();
            let trimmed = val.trim().trim_matches('"').trim().to_string();
            if !trimmed.is_empty() {
                entries.push((label.to_string(), trimmed));
            }
        }
    }
    entries
}

pub fn inspect_image(
    img: &DynamicImage,
    path: Option<&Path>,
    raw_bytes: Option<&[u8]>,
    file_name_override: Option<&str>,
) -> ImageMeta {
    let w = img.width();
    let h = img.height();
    let megapixels = ((w as f64) * (h as f64)) / 1_000_000.0;
    let color = img.color();
    let (color_type, has_alpha) = match color {
        ColorType::L8 => ("Grayscale 8-bit", false),
        ColorType::La8 => ("Grayscale + Alpha 8-bit", true),
        ColorType::Rgb8 => ("RGB 8-bit", false),
        ColorType::Rgba8 => ("RGBA 8-bit", true),
        ColorType::L16 => ("Grayscale 16-bit", false),
        ColorType::La16 => ("Grayscale + Alpha 16-bit", true),
        ColorType::Rgb16 => ("RGB 16-bit", false),
        ColorType::Rgba16 => ("RGBA 16-bit", true),
        ColorType::Rgb32F => ("RGB 32-bit Float", false),
        ColorType::Rgba32F => ("RGBA 32-bit Float", true),
        _ => ("Unknown", false),
    };

    let file_name = file_name_override
        .map(|s| s.to_string())
        .or_else(|| {
            path.and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| "Image".to_string());

    let file_size = path
        .and_then(|p| std::fs::metadata(p).ok().map(|m| m.len()))
        .or_else(|| raw_bytes.map(|b| b.len() as u64));

    let format = raw_bytes
        .and_then(|b| image::guess_format(b).ok())
        .or_else(|| path.and_then(|p| ImageFormat::from_path(p).ok()))
        .map(|f| format!("{f:?}").to_ascii_uppercase())
        .unwrap_or_else(|| "RAW".to_string());

    let exif_entries = raw_bytes.map(parse_exif_bytes).unwrap_or_default();

    ImageMeta {
        file_name,
        file_size,
        format,
        width: w,
        height: h,
        megapixels,
        aspect_ratio: compute_aspect_ratio(w, h),
        color_type: color_type.to_string(),
        has_alpha,
        exif_entries,
    }
}

pub fn crop_image(img: &DynamicImage, x: u32, y: u32, w: u32, h: u32) -> Result<DynamicImage, String> {
    if w == 0 || h == 0 {
        return Err("Crop width and height must be greater than 0".to_string());
    }
    if x.saturating_add(w) > img.width() || y.saturating_add(h) > img.height() {
        return Err(format!(
            "Crop ({x},{y} {w}×{h}) exceeds image bounds ({}×{})",
            img.width(),
            img.height()
        ));
    }
    Ok(img.crop_imm(x, y, w, h))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeFilter {
    Lanczos3,
    CatmullRom,
    Triangle,
    Nearest,
}

impl ResizeFilter {
    pub fn to_filter_type(self) -> FilterType {
        match self {
            Self::Lanczos3 => FilterType::Lanczos3,
            Self::CatmullRom => FilterType::CatmullRom,
            Self::Triangle => FilterType::Triangle,
            Self::Nearest => FilterType::Nearest,
        }
    }
}

pub fn resize_image(
    img: &DynamicImage,
    width: u32,
    height: u32,
    filter: ResizeFilter,
) -> Result<DynamicImage, String> {
    if width == 0 || height == 0 || width > 16384 || height > 16384 {
        return Err("Dimensions must be between 1 and 16384 pixels".to_string());
    }
    Ok(img.resize_exact(width, height, filter.to_filter_type()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RotateOp {
    Cw90,
    Ccw90,
    Deg180,
    FlipH,
    FlipV,
}

pub fn transform_image(img: &DynamicImage, op: RotateOp) -> DynamicImage {
    match op {
        RotateOp::Cw90 => img.rotate90(),
        RotateOp::Ccw90 => img.rotate270(),
        RotateOp::Deg180 => img.rotate180(),
        RotateOp::FlipH => img.fliph(),
        RotateOp::FlipV => img.flipv(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpscaleMethod {
    SmartDetail,
    Lanczos3,
    CatmullRom,
    Nearest,
    OnnxEspcn,
    RealEsrganPhoto,
    RealEsrganAnime,
}

/// Option B: Progressive multi-step Lanczos3 + luminance-only Unsharp Mask.
pub fn upscale_smart_detail(img: &DynamicImage, target_w: u32, target_h: u32) -> DynamicImage {
    let mut current = img.clone();
    while current.width() * 2 < target_w && current.height() * 2 < target_h {
        let nw = current.width() * 2;
        let nh = current.height() * 2;
        current = current.resize_exact(nw, nh, FilterType::Lanczos3);
    }
    if current.width() != target_w || current.height() != target_h {
        current = current.resize_exact(target_w, target_h, FilterType::Lanczos3);
    }

    let mut rgba = current.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut y_plane = image::GrayImage::new(w, h);
    for (dst, src) in y_plane.pixels_mut().zip(rgba.pixels()) {
        let [r, g, b, _] = src.0;
        let y = (0.299 * (r as f32) + 0.587 * (g as f32) + 0.114 * (b as f32)).round();
        dst.0[0] = y.clamp(0.0, 255.0) as u8;
    }

    let blurred = image::imageops::blur(&y_plane, 0.85);
    const AMOUNT: f32 = 0.45;
    for ((px, orig_y), blur_y) in rgba
        .pixels_mut()
        .zip(y_plane.pixels())
        .zip(blurred.pixels())
    {
        let diff = (orig_y.0[0] as f32) - (blur_y.0[0] as f32);
        let delta = diff * AMOUNT;
        px.0[0] = ((px.0[0] as f32) + delta).round().clamp(0.0, 255.0) as u8;
        px.0[1] = ((px.0[1] as f32) + delta).round().clamp(0.0, 255.0) as u8;
        px.0[2] = ((px.0[2] as f32) + delta).round().clamp(0.0, 255.0) as u8;
    }

    DynamicImage::ImageRgba8(rgba)
}

fn data_dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .or_else(|| std::env::var_os("LOCALAPPDATA"))
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share"))
        })
        .unwrap_or_else(|| PathBuf::from("."))
        .join("aurora-toolbox")
}

// =========================================================================
// Option C: Pure-Rust ONNX Super-Resolution (ESPCN, downloadable on prompt)
// =========================================================================

const ONNX_ESPCN_URL: &str = "https://github.com/onnx/models/raw/main/validated/vision/super_resolution/sub_pixel_cnn_2016/model/super-resolution-10.onnx";

pub fn onnx_model_path() -> PathBuf {
    data_dir().join("models").join("super-resolution-10.onnx")
}

pub fn is_onnx_model_installed() -> bool {
    let p = onnx_model_path();
    p.is_file() && std::fs::metadata(&p).is_ok_and(|m| m.len() > 10_000)
}

pub fn download_onnx_model() -> Result<PathBuf, String> {
    let target = onnx_model_path();
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create models folder: {e}"))?;
    }
    let tmp = target.with_extension("onnx.tmp");

    let output = Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            "60",
            "-o",
            tmp.to_string_lossy().as_ref(),
            ONNX_ESPCN_URL,
        ])
        .output()
        .map_err(|e| format!("Failed to run curl: {e}"))?;

    if !output.status.success() {
        let _ = std::fs::remove_file(&tmp);
        return Err("Failed to download ONNX super-resolution model".to_string());
    }

    // Validate ONNX model loads cleanly in tract-onnx
    if let Err(err) = tract_onnx::onnx().model_for_path(&tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Downloaded ONNX model failed validation: {err}"));
    }

    std::fs::rename(&tmp, &target).map_err(|e| format!("Failed to save ONNX model: {e}"))?;
    Ok(target)
}

pub fn upscale_with_onnx(
    img: &DynamicImage,
    scale: u32,
    model_path: &Path,
) -> Result<DynamicImage, String> {
    const TILE_IN: usize = 224;
    const PAD: usize = 16;
    const STEP: usize = TILE_IN - PAD * 2; // 192
    const MODEL_SCALE: usize = 3;

    let plan = tract_onnx::onnx()
        .model_for_path(model_path)
        .map_err(|e| format!("Failed to load ONNX model: {e}"))?
        .with_input_fact(0, f32::fact([1, 1, TILE_IN, TILE_IN]).into())
        .map_err(|e| format!("ONNX input shape error: {e}"))?
        .into_optimized()
        .map_err(|e| format!("ONNX optimization error: {e}"))?
        .into_runnable()
        .map_err(|e| format!("ONNX runnable error: {e}"))?;

    let rgba = img.to_rgba8();
    let w = rgba.width() as usize;
    let h = rgba.height() as usize;
    if w == 0 || h == 0 {
        return Err("Image is empty".to_string());
    }

    let mut y_in = vec![0.0_f32; w * h];
    let mut cb_in = vec![0.0_f32; w * h];
    let mut cr_in = vec![0.0_f32; w * h];
    let mut a_img = image::GrayImage::new(w as u32, h as u32);
    let mut cb_img = image::GrayImage::new(w as u32, h as u32);
    let mut cr_img = image::GrayImage::new(w as u32, h as u32);

    for (idx, px) in rgba.pixels().enumerate() {
        let r = px.0[0] as f32;
        let g = px.0[1] as f32;
        let b = px.0[2] as f32;
        let y = 0.299 * r + 0.587 * g + 0.114 * b;
        let cb = 128.0 - 0.168736 * r - 0.331264 * g + 0.5 * b;
        let cr = 128.0 + 0.5 * r - 0.418688 * g - 0.081312 * b;

        y_in[idx] = (y / 255.0).clamp(0.0, 1.0);
        cb_in[idx] = cb;
        cr_in[idx] = cr;
        let px_x = (idx % w) as u32;
        let px_y = (idx / w) as u32;
        cb_img.put_pixel(px_x, px_y, Luma([cb.round().clamp(0.0, 255.0) as u8]));
        cr_img.put_pixel(px_x, px_y, Luma([cr.round().clamp(0.0, 255.0) as u8]));
        a_img.put_pixel(px_x, px_y, Luma([px.0[3]]));
    }

    let out_w = w * MODEL_SCALE;
    let out_h = h * MODEL_SCALE;
    let mut y_out = vec![0.0_f32; out_w * out_h];

    let mut ty = 0usize;
    while ty < h {
        let mut tx = 0usize;
        while tx < w {
            let mut tile = vec![0.0_f32; TILE_IN * TILE_IN];
            for iy in 0..TILE_IN {
                let sy = (ty as isize + iy as isize - PAD as isize).clamp(0, (h - 1) as isize)
                    as usize;
                for ix in 0..TILE_IN {
                    let sx = (tx as isize + ix as isize - PAD as isize).clamp(0, (w - 1) as isize)
                        as usize;
                    tile[iy * TILE_IN + ix] = y_in[sy * w + sx];
                }
            }

            let tensor = Tensor::from_shape(&[1, 1, TILE_IN, TILE_IN], &tile)
                .map_err(|e| format!("Tensor shape error: {e}"))?;
            let result = plan
                .run(tvec!(tensor.into()))
                .map_err(|e| format!("ONNX inference error: {e}"))?;
            let out_plain = result[0]
                .try_as_plain_ram()
                .map_err(|e| format!("ONNX output error: {e}"))?;
            let out_slice = out_plain
                .as_slice::<f32>()
                .map_err(|e| format!("ONNX slice error: {e}"))?;

            let tile_out_w = TILE_IN * MODEL_SCALE;
            let valid_w = STEP.min(w - tx);
            let valid_h = STEP.min(h - ty);

            for dy in 0..(valid_h * MODEL_SCALE) {
                let oy = ty * MODEL_SCALE + dy;
                let src_y = PAD * MODEL_SCALE + dy;
                for dx in 0..(valid_w * MODEL_SCALE) {
                    let ox = tx * MODEL_SCALE + dx;
                    let src_x = PAD * MODEL_SCALE + dx;
                    y_out[oy * out_w + ox] = out_slice[src_y * tile_out_w + src_x].clamp(0.0, 1.0);
                }
            }

            tx += STEP;
        }
        ty += STEP;
    }

    let cb_up =
        image::imageops::resize(&cb_img, out_w as u32, out_h as u32, FilterType::CatmullRom);
    let cr_up =
        image::imageops::resize(&cr_img, out_w as u32, out_h as u32, FilterType::CatmullRom);
    let a_up = image::imageops::resize(&a_img, out_w as u32, out_h as u32, FilterType::CatmullRom);

    let mut out_rgba = RgbaImage::new(out_w as u32, out_h as u32);
    for py in 0..out_h {
        for px in 0..out_w {
            let y = y_out[py * out_w + px] * 255.0;
            let cb = (cb_up.get_pixel(px as u32, py as u32).0[0] as f32) - 128.0;
            let cr = (cr_up.get_pixel(px as u32, py as u32).0[0] as f32) - 128.0;
            let a = a_up.get_pixel(px as u32, py as u32).0[0];

            let r = (y + 1.402 * cr).round().clamp(0.0, 255.0) as u8;
            let g = (y - 0.344136 * cb - 0.714136 * cr)
                .round()
                .clamp(0.0, 255.0) as u8;
            let b = (y + 1.772 * cb).round().clamp(0.0, 255.0) as u8;
            out_rgba.put_pixel(px as u32, py as u32, image::Rgba([r, g, b, a]));
        }
    }

    let dyn_out = DynamicImage::ImageRgba8(out_rgba);
    let target_w = img.width() * scale;
    let target_h = img.height() * scale;
    if dyn_out.width() == target_w && dyn_out.height() == target_h {
        Ok(dyn_out)
    } else {
        Ok(dyn_out.resize_exact(target_w, target_h, FilterType::Lanczos3))
    }
}

// =========================================================================
// Option A: Real-ESRGAN NCNN Vulkan (auto-detected + downloadable on prompt)
// =========================================================================

const REALESRGAN_URL: &str = "https://github.com/xinntao/Real-ESRGAN/releases/download/v0.2.5.0/realesrgan-ncnn-vulkan-20220424-ubuntu.zip";

pub fn realesrgan_install_dir() -> PathBuf {
    data_dir().join("tools").join("realesrgan-ncnn-vulkan")
}

pub fn find_realesrgan() -> Option<PathBuf> {
    let bin_name = if cfg!(windows) {
        "realesrgan-ncnn-vulkan.exe"
    } else {
        "realesrgan-ncnn-vulkan"
    };
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(bin_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let local = PathBuf::from(home).join(".local").join("bin").join(bin_name);
        if local.is_file() {
            return Some(local);
        }
    }
    let managed = realesrgan_install_dir().join(bin_name);
    if managed.is_file() {
        return Some(managed);
    }
    None
}

pub fn download_realesrgan() -> Result<PathBuf, String> {
    let dir = realesrgan_install_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Failed to create Real-ESRGAN folder: {e}"))?;
    let zip_path = dir.join("realesrgan.zip");

    let dl = Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            "180",
            "-o",
            zip_path.to_string_lossy().as_ref(),
            REALESRGAN_URL,
        ])
        .output()
        .map_err(|e| format!("Failed to run curl: {e}"))?;
    if !dl.status.success() {
        let _ = std::fs::remove_file(&zip_path);
        return Err("Failed to download Real-ESRGAN Vulkan package".to_string());
    }

    let unz = Command::new("unzip")
        .args([
            "-o",
            "-q",
            zip_path.to_string_lossy().as_ref(),
            "-d",
            dir.to_string_lossy().as_ref(),
        ])
        .output()
        .map_err(|e| format!("Failed to run unzip: {e}"))?;
    let _ = std::fs::remove_file(&zip_path);
    if !unz.status.success() {
        return Err("Failed to extract Real-ESRGAN archive".to_string());
    }

    let bin = dir.join("realesrgan-ncnn-vulkan");
    if !bin.is_file() {
        return Err("realesrgan-ncnn-vulkan binary not found after extraction".to_string());
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755));
    }

    Ok(bin)
}

pub fn upscale_with_realesrgan(
    img: &DynamicImage,
    scale: u32,
    anime: bool,
) -> Result<DynamicImage, String> {
    let bin = find_realesrgan().ok_or_else(|| {
        "realesrgan-ncnn-vulkan is not installed yet. Click 'Download & Save Model' first."
            .to_string()
    })?;

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_in = std::env::temp_dir().join(format!("aurora_esrgan_in_{nonce}.png"));
    let tmp_out = std::env::temp_dir().join(format!("aurora_esrgan_out_{nonce}.png"));

    img.save_with_format(&tmp_in, ImageFormat::Png)
        .map_err(|e| format!("Failed to write temp PNG: {e}"))?;

    let model_name = if anime {
        "realesrgan-x4plus-anime"
    } else {
        "realesrgan-x4plus"
    };

    let mut cmd = Command::new(&bin);
    cmd.args([
        "-i",
        tmp_in.to_string_lossy().as_ref(),
        "-o",
        tmp_out.to_string_lossy().as_ref(),
        "-n",
        model_name,
        "-s",
        "4",
    ]);
    if let Some(parent) = bin.parent() {
        let models_dir = parent.join("models");
        if models_dir.is_dir() {
            cmd.args(["-m", models_dir.to_string_lossy().as_ref()]);
        }
    }

    let out = cmd
        .output()
        .map_err(|e| format!("Failed to run realesrgan-ncnn-vulkan: {e}"))?;
    let _ = std::fs::remove_file(&tmp_in);

    if !out.status.success() {
        let _ = std::fs::remove_file(&tmp_out);
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "realesrgan-ncnn-vulkan failed".to_string()
        } else {
            err
        });
    }

    let loaded = image::open(&tmp_out).map_err(|e| format!("Failed to read upscaled PNG: {e}"));
    let _ = std::fs::remove_file(&tmp_out);
    let result_img = loaded?;

    let target_w = img.width() * scale;
    let target_h = img.height() * scale;
    if result_img.width() == target_w && result_img.height() == target_h {
        Ok(result_img)
    } else {
        Ok(result_img.resize_exact(target_w, target_h, FilterType::Lanczos3))
    }
}

pub fn upscale_image(
    img: &DynamicImage,
    scale: u32,
    method: UpscaleMethod,
) -> Result<DynamicImage, String> {
    let target_w = img
        .width()
        .checked_mul(scale)
        .ok_or_else(|| "Upscaled width overflow".to_string())?;
    let target_h = img
        .height()
        .checked_mul(scale)
        .ok_or_else(|| "Upscaled height overflow".to_string())?;
    if target_w > 16384 || target_h > 16384 {
        return Err(format!(
            "Target resolution {target_w}×{target_h} exceeds 16384px limit"
        ));
    }

    match method {
        UpscaleMethod::SmartDetail => Ok(upscale_smart_detail(img, target_w, target_h)),
        UpscaleMethod::Lanczos3 => Ok(img.resize_exact(target_w, target_h, FilterType::Lanczos3)),
        UpscaleMethod::CatmullRom => {
            Ok(img.resize_exact(target_w, target_h, FilterType::CatmullRom))
        }
        UpscaleMethod::Nearest => Ok(img.resize_exact(target_w, target_h, FilterType::Nearest)),
        UpscaleMethod::OnnxEspcn => {
            let model = onnx_model_path();
            if !is_onnx_model_installed() {
                return Err(
                    "ONNX ESPCN model is not downloaded yet. Click 'Download & Save Model' first."
                        .to_string(),
                );
            }
            upscale_with_onnx(img, scale, &model)
        }
        UpscaleMethod::RealEsrganPhoto => upscale_with_realesrgan(img, scale, false),
        UpscaleMethod::RealEsrganAnime => upscale_with_realesrgan(img, scale, true),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportImageFormat {
    Png,
    Jpeg,
    Webp,
    Bmp,
    Tiff,
    Gif,
    Ico,
    Tga,
    Ppm,
}

impl ExportImageFormat {
    pub const ALL: [Self; 9] = [
        Self::Png,
        Self::Jpeg,
        Self::Webp,
        Self::Bmp,
        Self::Tiff,
        Self::Gif,
        Self::Ico,
        Self::Tga,
        Self::Ppm,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::Webp => "WebP",
            Self::Bmp => "BMP",
            Self::Tiff => "TIFF",
            Self::Gif => "GIF",
            Self::Ico => "ICO",
            Self::Tga => "TGA",
            Self::Ppm => "PPM",
        }
    }

    pub fn ext(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Bmp => "bmp",
            Self::Tiff => "tiff",
            Self::Gif => "gif",
            Self::Ico => "ico",
            Self::Tga => "tga",
            Self::Ppm => "ppm",
        }
    }

    pub fn from_index(idx: u32) -> Self {
        Self::ALL.get(idx as usize).copied().unwrap_or(Self::Png)
    }
}

pub fn encode_image_bytes(
    img: &DynamicImage,
    fmt: ExportImageFormat,
    jpeg_quality: u8,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    match fmt {
        ExportImageFormat::Png => {
            img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
                .map_err(|e| format!("PNG encode failed: {e}"))?;
        }
        ExportImageFormat::Jpeg => {
            let rgb = img.to_rgb8();
            let mut encoder = JpegEncoder::new_with_quality(&mut out, jpeg_quality.clamp(10, 100));
            encoder
                .encode_image(&rgb)
                .map_err(|e| format!("JPEG encode failed: {e}"))?;
        }
        ExportImageFormat::Webp => {
            img.write_to(&mut Cursor::new(&mut out), ImageFormat::WebP)
                .map_err(|e| format!("WebP encode failed: {e}"))?;
        }
        ExportImageFormat::Bmp => {
            img.write_to(&mut Cursor::new(&mut out), ImageFormat::Bmp)
                .map_err(|e| format!("BMP encode failed: {e}"))?;
        }
        ExportImageFormat::Tiff => {
            img.write_to(&mut Cursor::new(&mut out), ImageFormat::Tiff)
                .map_err(|e| format!("TIFF encode failed: {e}"))?;
        }
        ExportImageFormat::Gif => {
            img.write_to(&mut Cursor::new(&mut out), ImageFormat::Gif)
                .map_err(|e| format!("GIF encode failed: {e}"))?;
        }
        ExportImageFormat::Ico => {
            let resized;
            let icon_img = if img.width() > 256 || img.height() > 256 {
                resized = img.resize(256, 256, FilterType::Lanczos3);
                &resized
            } else {
                img
            };
            icon_img
                .write_to(&mut Cursor::new(&mut out), ImageFormat::Ico)
                .map_err(|e| format!("ICO encode failed: {e}"))?;
        }
        ExportImageFormat::Tga => {
            img.write_to(&mut Cursor::new(&mut out), ImageFormat::Tga)
                .map_err(|e| format!("TGA encode failed: {e}"))?;
        }
        ExportImageFormat::Ppm => {
            let rgb = DynamicImage::ImageRgb8(img.to_rgb8());
            rgb.write_to(&mut Cursor::new(&mut out), ImageFormat::Pnm)
                .map_err(|e| format!("PPM encode failed: {e}"))?;
        }
    }
    Ok(out)
}

#[derive(Clone, Debug)]
pub enum BatchConvertInput {
    FilePath(PathBuf),
    InMemory {
        stem: String,
        image: std::sync::Arc<DynamicImage>,
    },
}

#[derive(Clone, Debug, Default)]
pub struct BatchConvertReport {
    pub total_inputs: usize,
    pub written_files: Vec<PathBuf>,
    pub errors: Vec<String>,
}

fn resolve_output_path(
    target_dir: &Path,
    stem: &str,
    ext: &str,
    source_path: Option<&Path>,
    overwrite: bool,
) -> PathBuf {
    let primary = target_dir.join(format!("{stem}.{ext}"));
    if overwrite {
        return primary;
    }
    let collides_source = source_path.is_some_and(|src| src == primary);
    if !collides_source && !primary.exists() {
        return primary;
    }

    let converted = target_dir.join(format!("{stem}_converted.{ext}"));
    if !converted.exists() && source_path.is_none_or(|src| src != converted) {
        return converted;
    }

    let mut idx = 1u32;
    loop {
        let candidate = target_dir.join(format!("{stem}_converted_{idx}.{ext}"));
        if !candidate.exists() && source_path.is_none_or(|src| src != candidate) {
            return candidate;
        }
        idx = idx.saturating_add(1);
    }
}

pub fn convert_images_to_formats(
    inputs: &[BatchConvertInput],
    formats: &[ExportImageFormat],
    output_dir: Option<&Path>,
    jpeg_quality: u8,
    overwrite: bool,
) -> Result<BatchConvertReport, String> {
    if inputs.is_empty() {
        return Err("Select at least one source image or open an image first".to_string());
    }
    if formats.is_empty() {
        return Err("Select at least one target image extension".to_string());
    }

    if let Some(dir) = output_dir {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("Failed to create output directory '{}': {e}", dir.display()))?;
    }

    let mut report = BatchConvertReport {
        total_inputs: inputs.len(),
        ..Default::default()
    };

    for input in inputs {
        let (stem, img, source_path, default_dir): (
            String,
            std::sync::Arc<DynamicImage>,
            Option<&Path>,
            PathBuf,
        ) = match input {
            BatchConvertInput::FilePath(path) => {
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("image")
                    .to_string();
                let bytes = match std::fs::read(path) {
                    Ok(b) => b,
                    Err(err) => {
                        report
                            .errors
                            .push(format!("{}: read failed ({err})", path.display()));
                        continue;
                    }
                };
                let decoded = match image::load_from_memory(&bytes) {
                    Ok(d) => d,
                    Err(err) => {
                        report
                            .errors
                            .push(format!("{}: decode failed ({err})", path.display()));
                        continue;
                    }
                };
                let dir = path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("."));
                (stem, std::sync::Arc::new(decoded), Some(path.as_path()), dir)
            }
            BatchConvertInput::InMemory { stem, image } => {
                let clean_stem = if stem.trim().is_empty() {
                    "image".to_string()
                } else {
                    stem.trim().to_string()
                };
                (clean_stem, image.clone(), None, PathBuf::from("converted"))
            }
        };

        let target_dir = match output_dir {
            Some(dir) => dir.to_path_buf(),
            None => {
                if source_path.is_none() {
                    std::fs::create_dir_all(&default_dir).map_err(|e| {
                        format!(
                            "Failed to create output directory '{}': {e}",
                            default_dir.display()
                        )
                    })?;
                }
                default_dir
            }
        };

        for &fmt in formats {
            match encode_image_bytes(&img, fmt, jpeg_quality) {
                Ok(bytes) => {
                    let out_path =
                        resolve_output_path(&target_dir, &stem, fmt.ext(), source_path, overwrite);
                    if let Err(err) = std::fs::write(&out_path, bytes) {
                        report.errors.push(format!(
                            "{} -> {}: write failed ({err})",
                            stem,
                            out_path.display()
                        ));
                    } else {
                        report.written_files.push(out_path);
                    }
                }
                Err(err) => {
                    report
                        .errors
                        .push(format!("{stem} -> {}: {err}", fmt.label()));
                }
            }
        }
    }

    Ok(report)
}

/// Converts `img` into premultiplied BGRA bytes suitable for `cairo::Format::ARgb32`.
pub fn make_preview_rgba(img: &DynamicImage, max_dim: u32) -> (u32, u32, Vec<u8>) {
    let cur_max = img.width().max(img.height());
    let resized;
    let src = if cur_max > max_dim && max_dim > 0 {
        let scale = (max_dim as f64) / (cur_max as f64);
        let nw = ((img.width() as f64) * scale).round().max(1.0) as u32;
        let nh = ((img.height() as f64) * scale).round().max(1.0) as u32;
        resized = img.resize_exact(nw, nh, FilterType::Triangle);
        &resized
    } else {
        img
    };

    let rgba = src.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut bgra = Vec::with_capacity((w as usize) * (h as usize) * 4);
    for px in rgba.pixels() {
        let [r, g, b, a] = px.0;
        let af = a as u16;
        let pr = ((r as u16 * af) / 255) as u8;
        let pg = ((g as u16 * af) / 255) as u8;
        let pb = ((b as u16 * af) / 255) as u8;
        bgra.push(pb);
        bgra.push(pg);
        bgra.push(pr);
        bgra.push(a);
    }
    (w, h, bgra)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn sample_rgba(w: u32, h: u32) -> DynamicImage {
        let mut img = RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                img.put_pixel(
                    x,
                    y,
                    Rgba([
                        ((x * 13) % 256) as u8,
                        ((y * 17) % 256) as u8,
                        (((x + y) * 7) % 256) as u8,
                        255,
                    ]),
                );
            }
        }
        DynamicImage::ImageRgba8(img)
    }

    #[test]
    fn crops_and_rejects_out_of_bounds() {
        let img = sample_rgba(100, 80);
        let cropped = crop_image(&img, 10, 20, 40, 30).unwrap();
        assert_eq!((cropped.width(), cropped.height()), (40, 30));

        assert!(crop_image(&img, 70, 20, 40, 30).is_err());
        assert!(crop_image(&img, 0, 0, 0, 10).is_err());
    }

    #[test]
    fn resizes_larger_and_smaller_and_upscales_smart_detail() {
        let img = sample_rgba(40, 30);
        let larger = resize_image(&img, 120, 90, ResizeFilter::Lanczos3).unwrap();
        assert_eq!((larger.width(), larger.height()), (120, 90));

        let smaller = resize_image(&img, 20, 15, ResizeFilter::CatmullRom).unwrap();
        assert_eq!((smaller.width(), smaller.height()), (20, 15));

        let up2 = upscale_image(&img, 2, UpscaleMethod::SmartDetail).unwrap();
        assert_eq!((up2.width(), up2.height()), (80, 60));

        let up3 = upscale_image(&img, 3, UpscaleMethod::SmartDetail).unwrap();
        assert_eq!((up3.width(), up3.height()), (120, 90));
    }

    #[test]
    fn rotates_and_flips_pixels_correctly() {
        let mut img = RgbaImage::new(3, 2);
        img.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        img.put_pixel(2, 1, Rgba([0, 0, 255, 255]));
        let dyn_img = DynamicImage::ImageRgba8(img);

        let cw = transform_image(&dyn_img, RotateOp::Cw90);
        assert_eq!((cw.width(), cw.height()), (2, 3));

        let ccw = transform_image(&dyn_img, RotateOp::Ccw90);
        assert_eq!((ccw.width(), ccw.height()), (2, 3));

        let fh = transform_image(&dyn_img, RotateOp::FlipH).to_rgba8();
        assert_eq!(fh.get_pixel(2, 0).0, [255, 0, 0, 255]);
    }

    #[test]
    fn inspects_resolution_aspect_and_encodes_formats() {
        let img = sample_rgba(1920, 1080);
        let png = encode_image_bytes(&img, ExportImageFormat::Png, 90).unwrap();
        let meta = inspect_image(&img, None, Some(&png), Some("frame.png"));

        assert_eq!(meta.width, 1920);
        assert_eq!(meta.height, 1080);
        assert_eq!(meta.aspect_ratio, "16:9 (1.78:1)");
        assert_eq!(meta.format, "PNG");
        assert!(meta.has_alpha);

        for fmt in ExportImageFormat::ALL {
            let bytes = encode_image_bytes(&img, fmt, 85).unwrap();
            assert!(!bytes.is_empty(), "failed encoding {:?}", fmt);
        }
    }

    #[test]
    fn ico_downscales_large_images_and_batch_converts_multiple_extensions() {
        let big = sample_rgba(512, 256);
        let ico_bytes = encode_image_bytes(&big, ExportImageFormat::Ico, 90).unwrap();
        let decoded_ico = image::load_from_memory(&ico_bytes).unwrap();
        assert!(decoded_ico.width() <= 256 && decoded_ico.height() <= 256);

        let tmp = std::env::temp_dir().join(format!("aurora_img_batch_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let src_path = tmp.join("sample.png");
        let png_bytes = encode_image_bytes(&sample_rgba(64, 48), ExportImageFormat::Png, 90).unwrap();
        std::fs::write(&src_path, png_bytes).unwrap();

        let out_dir = tmp.join("out");
        let report = convert_images_to_formats(
            &[BatchConvertInput::FilePath(src_path.clone())],
            &[
                ExportImageFormat::Png,
                ExportImageFormat::Webp,
                ExportImageFormat::Gif,
                ExportImageFormat::Ico,
                ExportImageFormat::Tga,
                ExportImageFormat::Ppm,
            ],
            Some(&out_dir),
            88,
            false,
        )
        .unwrap();

        assert_eq!(report.total_inputs, 1);
        assert!(report.errors.is_empty(), "errors: {:?}", report.errors);
        assert_eq!(report.written_files.len(), 6);
        for written in &report.written_files {
            assert!(written.exists(), "missing {}", written.display());
        }

        // Running again into same dir with overwrite=false avoids overwriting existing files
        let report2 = convert_images_to_formats(
            &[BatchConvertInput::FilePath(src_path)],
            &[ExportImageFormat::Webp],
            Some(&out_dir),
            88,
            false,
        )
        .unwrap();
        assert_eq!(report2.written_files.len(), 1);
        assert!(report2.written_files[0]
            .file_name()
            .unwrap()
            .to_string_lossy()
            .contains("_converted"));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
