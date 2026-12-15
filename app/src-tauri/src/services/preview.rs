//! Images for the UI and the AI helper, as `data:` URLs (no file-system access needed in the web view).

use base64::{engine::general_purpose::STANDARD, Engine as _};
use image::codecs::jpeg::JpegEncoder;
use image::RgbImage;

/// Shrink so the longer side is at most `max_side` (never enlarges).
pub fn fit(img: &RgbImage, max_side: u32) -> RgbImage {
    let (w, h) = img.dimensions();
    let long = w.max(h);
    if long <= max_side || long == 0 {
        return img.clone();
    }
    let s = max_side as f32 / long as f32;
    let nw = ((w as f32 * s).round() as u32).max(1);
    let nh = ((h as f32 * s).round() as u32).max(1);
    image::imageops::thumbnail(img, nw, nh)
}

/// Scale to a given width (enlarging small stamp crops so they are readable).
pub fn to_width(img: &RgbImage, width: u32) -> RgbImage {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 || w == width {
        return img.clone();
    }
    let nh = ((h as f32 * width as f32 / w as f32).round() as u32).max(1);
    image::imageops::resize(img, width, nh, image::imageops::FilterType::CatmullRom)
}

pub fn jpeg_bytes(img: &RgbImage, quality: u8) -> Result<Vec<u8>, String> {
    let mut buf: Vec<u8> = Vec::new();
    {
        let mut enc = JpegEncoder::new_with_quality(&mut buf, quality);
        enc.encode_image(img).map_err(|e| e.to_string())?;
    }
    Ok(buf)
}

pub fn base64_jpeg(img: &RgbImage, quality: u8) -> Result<String, String> {
    Ok(STANDARD.encode(jpeg_bytes(img, quality)?))
}

pub fn data_url(img: &RgbImage, quality: u8) -> Result<String, String> {
    Ok(format!("data:image/jpeg;base64,{}", base64_jpeg(img, quality)?))
}
