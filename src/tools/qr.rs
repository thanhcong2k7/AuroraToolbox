use std::fmt::Write as _;
use std::io::Cursor;
use std::path::Path;

use image::imageops::FilterType;
use image::{DynamicImage, GrayImage, ImageFormat, Luma};
use qrcode::{Color, EcLevel, QrCode};
use rxing::common::{GlobalHistogramBinarizer, HybridBinarizer};
use rxing::multi::MultipleBarcodeReader;
use rxing::multi::qrcode::QRCodeMultiReader;
use rxing::qrcode::QRCodeReader;
use rxing::{BinaryBitmap, DecodeHintValue, DecodeHints, Luma8Source, Reader};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EcLevelChoice {
    Low,
    Medium,
    Quartile,
    High,
}

impl EcLevelChoice {
    pub fn to_ec_level(self) -> EcLevel {
        match self {
            Self::Low => EcLevel::L,
            Self::Medium => EcLevel::M,
            Self::Quartile => EcLevel::Q,
            Self::High => EcLevel::H,
        }
    }
}

#[derive(Clone, Debug)]
pub struct QrMatrix {
    pub width: usize,
    pub modules: Vec<bool>,
}

pub fn encode_qr_matrix(data: &str, ec: EcLevelChoice) -> Result<QrMatrix, String> {
    if data.is_empty() {
        return Err("Input text is empty".to_string());
    }
    let code = QrCode::with_error_correction_level(data.as_bytes(), ec.to_ec_level())
        .map_err(|e| format!("QR encode failed: {e}"))?;
    let width = code.width();
    let modules = code
        .into_colors()
        .into_iter()
        .map(|c| c == Color::Dark)
        .collect();
    Ok(QrMatrix { width, modules })
}

pub fn encode_qr_png(
    data: &str,
    ec: EcLevelChoice,
    scale: u32,
    quiet_zone: u32,
) -> Result<Vec<u8>, String> {
    let matrix = encode_qr_matrix(data, ec)?;
    let scale = scale.max(1);
    let total_modules = (matrix.width as u32) + quiet_zone * 2;
    let img_size = total_modules * scale;

    let mut img = GrayImage::from_pixel(img_size, img_size, Luma([255u8]));
    for y in 0..matrix.width {
        for x in 0..matrix.width {
            if matrix.modules[y * matrix.width + x] {
                let px0 = ((x as u32) + quiet_zone) * scale;
                let py0 = ((y as u32) + quiet_zone) * scale;
                for dy in 0..scale {
                    for dx in 0..scale {
                        img.put_pixel(px0 + dx, py0 + dy, Luma([0u8]));
                    }
                }
            }
        }
    }

    let mut png_bytes = Vec::new();
    DynamicImage::ImageLuma8(img)
        .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
        .map_err(|e| format!("PNG encoding failed: {e}"))?;
    Ok(png_bytes)
}

pub fn encode_qr_svg(data: &str, ec: EcLevelChoice, quiet_zone: u32) -> Result<String, String> {
    let matrix = encode_qr_matrix(data, ec)?;
    let total = matrix.width + (quiet_zone as usize) * 2;
    let mut svg = String::new();
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {total} {total}" shape-rendering="crispEdges">"#
    );
    let _ = writeln!(
        svg,
        r##"  <rect width="{total}" height="{total}" fill="#ffffff"/>"##
    );
    let _ = write!(svg, r##"  <path fill="#000000" d=""##);

    for y in 0..matrix.width {
        for x in 0..matrix.width {
            if matrix.modules[y * matrix.width + x] {
                let sx = x + quiet_zone as usize;
                let sy = y + quiet_zone as usize;
                let _ = write!(svg, "M{sx},{sy}h1v1h-1z");
            }
        }
    }
    svg.push_str("\"/>\n</svg>\n");
    Ok(svg)
}

fn to_luma_on_white(img: &DynamicImage) -> GrayImage {
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut gray = GrayImage::new(w, h);
    for (dst, src) in gray.pixels_mut().zip(rgba.pixels()) {
        let [r, g, b, a] = src.0;
        let alpha = a as u32;
        let inv_alpha = 255 - alpha;
        let r_w = ((r as u32) * alpha + 255 * inv_alpha) / 255;
        let g_w = ((g as u32) * alpha + 255 * inv_alpha) / 255;
        let b_w = ((b as u32) * alpha + 255 * inv_alpha) / 255;
        let lum = (299 * r_w + 587 * g_w + 114 * b_w) / 1000;
        dst.0[0] = lum.min(255) as u8;
    }
    gray
}

fn pad_white_border(gray: &GrayImage, pad: u32) -> GrayImage {
    if pad == 0 {
        return gray.clone();
    }
    let (w, h) = gray.dimensions();
    let mut padded = GrayImage::from_pixel(w + pad * 2, h + pad * 2, Luma([255u8]));
    image::imageops::overlay(&mut padded, gray, pad as i64, pad as i64);
    padded
}

fn resize_max_dim(gray: &GrayImage, max_dim: u32) -> GrayImage {
    let (w, h) = gray.dimensions();
    let cur_max = w.max(h);
    if cur_max <= max_dim || cur_max == 0 {
        return gray.clone();
    }
    let scale = (max_dim as f64) / (cur_max as f64);
    let nw = ((w as f64) * scale).round().max(1.0) as u32;
    let nh = ((h as f64) * scale).round().max(1.0) as u32;
    image::imageops::resize(gray, nw, nh, FilterType::Triangle)
}

fn contrast_stretch(gray: &GrayImage) -> GrayImage {
    let total = gray.as_raw().len();
    if total == 0 {
        return gray.clone();
    }
    let mut hist = [0usize; 256];
    for &p in gray.as_raw() {
        hist[p as usize] += 1;
    }
    let lo_target = (total as f64 * 0.02) as usize;
    let hi_target = (total as f64 * 0.98) as usize;

    let mut acc = 0usize;
    let mut lo = 0u8;
    let mut hi = 255u8;
    let mut found_lo = false;
    for (idx, &count) in hist.iter().enumerate() {
        acc += count;
        if !found_lo && acc >= lo_target {
            lo = idx as u8;
            found_lo = true;
        }
        if acc >= hi_target {
            hi = idx as u8;
            break;
        }
    }

    if hi <= lo {
        return gray.clone();
    }
    let range = (hi - lo) as f32;
    let mut out = GrayImage::new(gray.width(), gray.height());
    for (dst, &src) in out.as_mut().iter_mut().zip(gray.as_raw().iter()) {
        let clamped = src.clamp(lo, hi) - lo;
        *dst = (((clamped as f32) / range) * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    out
}

fn adaptive_threshold_mean(gray: &GrayImage, radius: usize, bias: i32) -> GrayImage {
    let w = gray.width() as usize;
    let h = gray.height() as usize;
    if w == 0 || h == 0 {
        return gray.clone();
    }
    let stride = w + 1;
    let mut integral = vec![0u64; stride * (h + 1)];
    let raw = gray.as_raw();
    for y in 0..h {
        let mut row_sum = 0u64;
        for x in 0..w {
            row_sum += raw[y * w + x] as u64;
            integral[(y + 1) * stride + (x + 1)] = integral[y * stride + (x + 1)] + row_sum;
        }
    }

    let mut out = GrayImage::new(gray.width(), gray.height());
    let out_raw = out.as_mut();
    for y in 0..h {
        let y0 = y.saturating_sub(radius);
        let y1 = (y + radius + 1).min(h);
        for x in 0..w {
            let x0 = x.saturating_sub(radius);
            let x1 = (x + radius + 1).min(w);
            let sum = integral[y1 * stride + x1] + integral[y0 * stride + x0]
                - integral[y0 * stride + x1]
                - integral[y1 * stride + x0];
            let count = ((y1 - y0) * (x1 - x0)) as i64;
            let mean = (sum as i64) / count.max(1);
            let pix = raw[y * w + x] as i64;
            out_raw[y * w + x] = if pix < mean - (bias as i64) { 0 } else { 255 };
        }
    }
    out
}

fn invert_gray(gray: &GrayImage) -> GrayImage {
    let mut out = gray.clone();
    for p in out.as_mut() {
        *p = 255 - *p;
    }
    out
}

fn decode_luma_rqrr(gray: GrayImage) -> Vec<String> {
    let mut prepared = rqrr::PreparedImage::prepare(gray);
    let grids = prepared.detect_grids();
    let mut results = Vec::new();
    for grid in grids {
        if let Ok((_, content)) = grid.decode()
            && !content.is_empty()
            && !results.contains(&content)
        {
            results.push(content);
        }
    }
    results
}

fn decode_with_rxing(gray: &GrayImage, use_global: bool) -> Vec<String> {
    let Ok(src) = Luma8Source::new_with_slice(gray.as_raw(), gray.width(), gray.height()) else {
        return Vec::new();
    };
    let hints = DecodeHints::default()
        .with(DecodeHintValue::TryHarder(true))
        .with(DecodeHintValue::AlsoInverted(true));

    let mut multi_reader = QRCodeMultiReader::new();
    let mut single_reader = QRCodeReader::new();

    let mut results = Vec::new();
    if use_global {
        let mut bitmap = BinaryBitmap::new(GlobalHistogramBinarizer::new(src));
        if let Ok(found) = multi_reader.decode_multiple_with_hints(&mut bitmap, &hints) {
            for r in found {
                let txt = r.getText().to_string();
                if !txt.is_empty() && !results.contains(&txt) {
                    results.push(txt);
                }
            }
        }
        if results.is_empty()
            && let Ok(r) = single_reader.decode_with_hints(&mut bitmap, &hints)
        {
            let txt = r.getText().to_string();
            if !txt.is_empty() {
                results.push(txt);
            }
        }
    } else {
        let mut bitmap = BinaryBitmap::new(HybridBinarizer::new(src));
        if let Ok(found) = multi_reader.decode_multiple_with_hints(&mut bitmap, &hints) {
            for r in found {
                let txt = r.getText().to_string();
                if !txt.is_empty() && !results.contains(&txt) {
                    results.push(txt);
                }
            }
        }
        if results.is_empty()
            && let Ok(r) = single_reader.decode_with_hints(&mut bitmap, &hints)
        {
            let txt = r.getText().to_string();
            if !txt.is_empty() {
                results.push(txt);
            }
        }
    }
    results
}

fn try_decode_both(gray: &GrayImage) -> Vec<String> {
    let r1 = decode_with_rxing(gray, false);
    if !r1.is_empty() {
        return r1;
    }
    let r2 = decode_luma_rqrr(gray.clone());
    if !r2.is_empty() {
        return r2;
    }
    decode_with_rxing(gray, true)
}

pub fn decode_qr_from_image(img: &DynamicImage) -> Result<Vec<String>, String> {
    let luma = to_luma_on_white(img);
    let pad = (luma.width().min(luma.height()) / 20).clamp(16, 48);
    let base = pad_white_border(&luma, pad);

    // Stage 1: Full-resolution padded
    let s1 = try_decode_both(&base);
    if !s1.is_empty() {
        return Ok(s1);
    }

    // Stage 2: Multi-scale downscale for high-resolution camera photos
    let max_dim = base.width().max(base.height());
    let mut work = None;
    if max_dim > 1200 {
        let d1200 = resize_max_dim(&base, 1200);
        let r = try_decode_both(&d1200);
        if !r.is_empty() {
            return Ok(r);
        }
        work = Some(d1200);
    }
    if max_dim > 800 {
        let d800 = resize_max_dim(&base, 800);
        let r = try_decode_both(&d800);
        if !r.is_empty() {
            return Ok(r);
        }
    }

    // Stage 3: Contrast stretch + mild Gaussian blur for washed-out / screen moire photos
    let work_img = work.unwrap_or(base);
    let stretched = contrast_stretch(&work_img);
    let r_stretch = try_decode_both(&stretched);
    if !r_stretch.is_empty() {
        return Ok(r_stretch);
    }

    let blurred = image::imageops::blur(&stretched, 1.0);
    let r_blur = try_decode_both(&blurred);
    if !r_blur.is_empty() {
        return Ok(r_blur);
    }

    // Stage 4: Local adaptive thresholding + inverted rqrr fallback
    let radius = ((work_img.width().min(work_img.height()) as usize) / 24).clamp(7, 35);
    let binary = adaptive_threshold_mean(&work_img, radius, 7);
    let r_adapt = try_decode_both(&binary);
    if !r_adapt.is_empty() {
        return Ok(r_adapt);
    }

    let r_inv_work = decode_luma_rqrr(invert_gray(&work_img));
    if !r_inv_work.is_empty() {
        return Ok(r_inv_work);
    }
    let r_inv_bin = decode_luma_rqrr(invert_gray(&binary));
    if !r_inv_bin.is_empty() {
        return Ok(r_inv_bin);
    }

    Err("No QR code found in image".to_string())
}

pub fn decode_qr_from_path(path: &Path) -> Result<Vec<String>, String> {
    let img = image::open(path).map_err(|e| format!("Failed to open image: {e}"))?;
    decode_qr_from_image(&img)
}

pub fn decode_qr_from_bytes(bytes: &[u8]) -> Result<Vec<String>, String> {
    let img =
        image::load_from_memory(bytes).map_err(|e| format!("Failed to decode image bytes: {e}"))?;
    decode_qr_from_image(&img)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_png_across_ec_levels() {
        let payloads = [
            "https://auroratoolbox.example/docs?a=1&b=2",
            "otpauth://totp/GitHub:alice@example.com?secret=JBSWY3DPEHPK3PXP&issuer=GitHub",
        ];
        let levels = [
            EcLevelChoice::Low,
            EcLevelChoice::Medium,
            EcLevelChoice::Quartile,
            EcLevelChoice::High,
        ];

        for payload in payloads {
            for ec in levels {
                let png = encode_qr_png(payload, ec, 8, 4).expect("png encode");
                let decoded = decode_qr_from_bytes(&png).expect("qr decode");
                assert_eq!(decoded, vec![payload.to_string()]);
            }
        }
    }

    #[test]
    fn generates_valid_svg() {
        let svg = encode_qr_svg("AuroraToolbox", EcLevelChoice::Medium, 4).expect("svg");
        assert!(svg.starts_with("<svg "));
        assert!(svg.contains("viewBox=\"0 0 "));
        assert!(svg.contains("<path fill=\"#000000\""));
        assert!(svg.trim_end().ends_with("</svg>"));
    }

    #[test]
    fn decodes_inverted_light_on_dark_qr() {
        let payload = "Inverted QR payload";
        let png = encode_qr_png(payload, EcLevelChoice::Medium, 8, 4).unwrap();
        let mut img = image::load_from_memory(&png).unwrap().to_luma8();
        for p in img.pixels_mut() {
            p.0[0] = 255 - p.0[0];
        }
        let decoded = decode_qr_from_image(&DynamicImage::ImageLuma8(img)).unwrap();
        assert_eq!(decoded, vec![payload.to_string()]);
    }

    #[test]
    fn decodes_transparent_background_qr() {
        let payload = "https://auroratoolbox.example/transparent";
        let matrix = encode_qr_matrix(payload, EcLevelChoice::Medium).unwrap();
        let scale = 8u32;
        let qz = 2u32;
        let size = (matrix.width as u32 + qz * 2) * scale;
        let mut rgba = image::RgbaImage::from_pixel(size, size, image::Rgba([0, 0, 0, 0]));
        for y in 0..matrix.width {
            for x in 0..matrix.width {
                if matrix.modules[y * matrix.width + x] {
                    let px0 = ((x as u32) + qz) * scale;
                    let py0 = ((y as u32) + qz) * scale;
                    for dy in 0..scale {
                        for dx in 0..scale {
                            rgba.put_pixel(px0 + dx, py0 + dy, image::Rgba([0, 0, 0, 255]));
                        }
                    }
                }
            }
        }
        let decoded = decode_qr_from_image(&DynamicImage::ImageRgba8(rgba)).unwrap();
        assert_eq!(decoded, vec![payload.to_string()]);
    }

    #[test]
    fn decodes_tightly_cropped_qr_with_zero_quiet_zone() {
        let payload = "Tightly cropped screenshot QR";
        let png = encode_qr_png(payload, EcLevelChoice::Medium, 8, 0).unwrap();
        let decoded = decode_qr_from_bytes(&png).unwrap();
        assert_eq!(decoded, vec![payload.to_string()]);
    }

    #[test]
    fn decodes_low_contrast_uneven_lighting_photo_simulation() {
        let payload = "otpauth://totp/Aurora:test?secret=JBSWY3DPEHPK3PXP&issuer=Aurora";
        let png = encode_qr_png(payload, EcLevelChoice::Medium, 10, 4).unwrap();
        let mut gray = image::load_from_memory(&png).unwrap().to_luma8();
        let (w, h) = gray.dimensions();

        // Simulate diagonal shadow gradient + low contrast + slight lens blur
        for y in 0..h {
            for x in 0..w {
                let p = gray.get_pixel(x, y).0[0] as f32;
                let grad = 0.45 + 0.50 * (((x + y) as f32) / ((w + h) as f32));
                let compressed = (60.0 + p * 0.45) * grad;
                gray.put_pixel(x, y, Luma([compressed.clamp(0.0, 255.0) as u8]));
            }
        }
        let blurred = image::imageops::blur(&gray, 0.9);
        let decoded = decode_qr_from_image(&DynamicImage::ImageLuma8(blurred)).unwrap();
        assert_eq!(decoded, vec![payload.to_string()]);
    }
}
