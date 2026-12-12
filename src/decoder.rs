//! Safe image decoding: format sniffing, EXIF, orientation and limits.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use exif::{In, Tag};
use image::imageops::FilterType;
use image::{DynamicImage, ExtendedColorType, ImageEncoder, RgbaImage};

use crate::error::{AppError, Result};
use crate::model::{FormatKind, PhotoMeta, is_supported_extension};
use crate::util;

/// Longest accepted side, in pixels.
pub const MAX_SIDE: u32 = 32768;
/// Largest accepted pixel count.
pub const MAX_PIXELS: u64 = 120_000_000;
/// Longest side of a stored thumbnail.
pub const THUMB_SIDE: u32 = 320;

/// Decode limits, usually tightened for previews.
#[derive(Debug, Clone, Copy)]
pub struct DecodeLimits {
    pub max_side: u32,
    pub max_pixels: u64,
}

impl Default for DecodeLimits {
    fn default() -> Self {
        Self {
            max_side: MAX_SIDE,
            max_pixels: MAX_PIXELS,
        }
    }
}

impl DecodeLimits {
    /// Same pixel budget, but the result is downscaled to `side`.
    pub fn with_max_side(self, side: u32) -> Self {
        Self {
            max_side: side.min(self.max_side),
            max_pixels: self.max_pixels,
        }
    }
}

/// Raw RGBA8 pixels plus dimensions.
#[derive(Debug, Clone)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl DecodedImage {
    pub fn from_rgba(image: RgbaImage) -> Self {
        Self {
            width: image.width(),
            height: image.height(),
            pixels: image.into_raw(),
        }
    }

    pub fn byte_len(&self) -> usize {
        self.pixels.len()
    }

    pub fn to_rgba_image(&self) -> Option<RgbaImage> {
        RgbaImage::from_raw(self.width, self.height, self.pixels.clone())
    }
}

/// Return the true format from the first bytes, ignoring the extension.
pub fn sniff(head: &[u8]) -> FormatKind {
    if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return FormatKind::Jpeg;
    }
    if head.starts_with(&[0x89, b'P', b'N', b'G']) {
        return FormatKind::Png;
    }
    if head.starts_with(b"GIF8") {
        return FormatKind::Gif;
    }
    if head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        return FormatKind::Webp;
    }
    if head.starts_with(b"BM") {
        return FormatKind::Bmp;
    }
    if head.starts_with(b"II*\0") || head.starts_with(b"MM\0*") {
        return FormatKind::Tiff;
    }
    if head.len() >= 12 && &head[4..8] == b"ftyp" {
        let brand = &head[8..12];
        return match brand {
            b"avif" | b"avis" => FormatKind::Avif,
            b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1" => FormatKind::Heif,
            _ => FormatKind::Unknown,
        };
    }
    FormatKind::Unknown
}

fn is_raw_extension(path: &Path) -> bool {
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) => {
            let ext = ext.to_ascii_lowercase();
            matches!(
                ext.as_str(),
                "cr2" | "cr3" | "nef" | "arw" | "orf" | "rw2" | "raf" | "pef" | "srw" | "dng"
            )
        }
        None => false,
    }
}

/// Format from the file contents, with the extension as a tie-breaker.
pub fn detect_format(path: &Path) -> FormatKind {
    let mut head = [0u8; 64];
    let read = match util::open_file(path) {
        Ok(mut file) => file.read(&mut head).unwrap_or(0),
        Err(_) => 0,
    };
    let sniffed = sniff(&head[..read]);
    if is_raw_extension(path) {
        return FormatKind::Raw;
    }
    if sniffed == FormatKind::Unknown && is_supported_extension(path) {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        return match ext.as_str() {
            "jpg" | "jpeg" | "jpe" | "jfif" => FormatKind::Jpeg,
            "png" | "apng" => FormatKind::Png,
            "gif" => FormatKind::Gif,
            "webp" => FormatKind::Webp,
            "tif" | "tiff" => FormatKind::Tiff,
            "bmp" => FormatKind::Bmp,
            "avif" => FormatKind::Avif,
            "heif" | "heic" => FormatKind::Heif,
            _ => FormatKind::Unknown,
        };
    }
    sniffed
}

/// Reject absurd dimensions before any pixel buffer is allocated.
pub fn validate_dimensions(width: u32, height: u32, limits: DecodeLimits) -> Result<()> {
    if width == 0 || height == 0 {
        return Err(AppError::EmptyImage);
    }
    let pixels = u64::from(width) * u64::from(height);
    if width > limits.max_side || height > limits.max_side || pixels > limits.max_pixels {
        return Err(AppError::ImageTooLarge {
            width,
            height,
            max_side: limits.max_side,
            max_pixels: limits.max_pixels,
        });
    }
    Ok(())
}

/// Open a file and guess the decoder from the magic bytes.
fn open_reader(path: &Path) -> Result<image::ImageReader<BufReader<File>>> {
    let file = util::open_file(path).map_err(|e| AppError::io(path, e))?;
    image::ImageReader::new(BufReader::new(file))
        .with_guessed_format()
        .map_err(|e| AppError::io(path, e))
}

/// Read EXIF without failing the decode when the block is absent or broken.
#[derive(Debug, Default)]
struct ExifSummary {
    orientation: u16,
    camera: Option<String>,
    lens: Option<String>,
    iso: Option<u32>,
    aperture: Option<f32>,
    shutter: Option<String>,
    focal_length: Option<f32>,
    taken_at: Option<String>,
}

fn read_exif(path: &Path) -> ExifSummary {
    let Ok(file) = util::open_file(path) else {
        return ExifSummary::default();
    };
    let mut reader = BufReader::new(file);
    let Ok(exif) = exif::Reader::new().read_from_container(&mut reader) else {
        return ExifSummary::default();
    };
    let field_text = |tag: Tag| -> Option<String> {
        let field = exif.get_field(tag, In::PRIMARY)?;
        let text = field.display_value().with_unit(&exif).to_string();
        let text = text.trim().trim_matches('\0').trim().to_owned();
        if text.is_empty() { None } else { Some(text) }
    };
    let field_uint = |tag: Tag| -> Option<u32> {
        let field = exif.get_field(tag, In::PRIMARY)?;
        field.value.get_uint(0)
    };
    let field_rational = |tag: Tag| -> Option<f32> {
        let field = exif.get_field(tag, In::PRIMARY)?;
        match &field.value {
            exif::Value::Rational(items) => items.first().and_then(|r| {
                if r.denom == 0 {
                    None
                } else {
                    Some(r.num as f32 / r.denom as f32)
                }
            }),
            exif::Value::SRational(items) => items.first().and_then(|r| {
                if r.denom == 0 {
                    None
                } else {
                    Some(r.num as f32 / r.denom as f32)
                }
            }),
            _ => None,
        }
    };

    let camera = match (field_text(Tag::Make), field_text(Tag::Model)) {
        (Some(make), Some(model)) => {
            if model
                .to_ascii_lowercase()
                .contains(&make.to_ascii_lowercase())
            {
                Some(model)
            } else {
                Some(format!("{make} {model}"))
            }
        }
        (None, Some(model)) => Some(model),
        (make, None) => make,
    };
    let shutter = exif
        .get_field(Tag::ExposureTime, In::PRIMARY)
        .map(|field| field.display_value().with_unit(&exif).to_string())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    ExifSummary {
        orientation: field_uint(Tag::Orientation)
            .and_then(|v| u16::try_from(v).ok())
            .filter(|v| (1..=8).contains(v))
            .unwrap_or(1),
        camera,
        lens: field_text(Tag::LensModel),
        iso: field_uint(Tag::PhotographicSensitivity).or_else(|| field_uint(Tag::ISOSpeed)),
        aperture: field_rational(Tag::FNumber),
        shutter,
        focal_length: field_rational(Tag::FocalLength),
        taken_at: field_text(Tag::DateTimeOriginal),
    }
}

/// Apply EXIF orientation 1..=8 so the pixels match what the camera showed.
pub fn apply_orientation(image: RgbaImage, orientation: u16) -> RgbaImage {
    match orientation {
        2 => image::imageops::flip_horizontal(&image),
        3 => image::imageops::rotate180(&image),
        4 => image::imageops::flip_vertical(&image),
        5 => image::imageops::flip_horizontal(&image::imageops::rotate90(&image)),
        6 => image::imageops::rotate90(&image),
        7 => image::imageops::flip_horizontal(&image::imageops::rotate270(&image)),
        8 => image::imageops::rotate270(&image),
        _ => image,
    }
}

/// Sharpen-free high quality downscale to the limits, preserving aspect ratio.
fn fit_within(image: RgbaImage, limits: DecodeLimits) -> RgbaImage {
    let (w, h) = (image.width(), image.height());
    let side_limit = limits.max_side.max(1);
    let pixel_limit = limits.max_pixels.max(1);
    let side_scale = f64::from(side_limit) / f64::from(w.max(h));
    let pixel_scale = (pixel_limit as f64 / (u64::from(w) * u64::from(h)).max(1) as f64).sqrt();
    let scale = side_scale.min(pixel_scale).min(1.0);
    if scale >= 0.999 {
        return image;
    }
    let nw = ((f64::from(w) * scale).round() as u32).max(1);
    let nh = ((f64::from(h) * scale).round() as u32).max(1);
    let filter = if u64::from(w) * u64::from(h) > 40_000_000 {
        FilterType::Triangle
    } else {
        FilterType::CatmullRom
    };
    image::imageops::resize(&image, nw, nh, filter)
}

fn decode_with_reader(
    path: &Path,
    reader: image::ImageReader<BufReader<File>>,
    limits: DecodeLimits,
) -> Result<RgbaImage> {
    let (width, height) = reader
        .into_dimensions()
        .map_err(|e| AppError::Decode(format!("{}: {e}", path.display())))?;
    validate_dimensions(width, height, limits)?;
    let reader = open_reader(path)?;
    let decoded: DynamicImage = reader
        .decode()
        .map_err(|e| AppError::Decode(format!("{}: {e}", path.display())))?;
    if decoded.width() == 0 || decoded.height() == 0 {
        return Err(AppError::EmptyImage);
    }
    Ok(decoded.into_rgba8())
}

fn decode_raw(path: &Path, limits: DecodeLimits) -> Result<(DecodedImage, PhotoMeta)> {
    let meta = std::fs::metadata(path).map_err(|e| AppError::io(path, e))?;
    if meta.len() == 0 {
        return Err(AppError::EmptyImage);
    }
    if meta.len() > 512 * 1024 * 1024 {
        return Err(AppError::Decode(
            "RAW file is larger than 512 MB".to_owned(),
        ));
    }
    let raw = rawloader::decode_file(path)
        .map_err(|e| AppError::Decode(format!("{}: RAW: {e}", path.display())))?;
    let width = u32::try_from(raw.width)
        .map_err(|_| AppError::Decode("RAW width does not fit in u32".to_owned()))?;
    let height = u32::try_from(raw.height)
        .map_err(|_| AppError::Decode("RAW height does not fit in u32".to_owned()))?;
    validate_dimensions(width, height, limits)?;
    let channels = raw.cpp.max(1);
    // Normalize both storage formats to 16-bit samples.
    let samples: Vec<u16> = match &raw.data {
        rawloader::RawImageData::Integer(values) => values.clone(),
        rawloader::RawImageData::Float(values) => values
            .iter()
            .map(|v| (v.clamp(0.0, 1.0) * 65535.0).round() as u16)
            .collect(),
    };
    let expected = width as usize * height as usize * channels;
    if samples.len() != expected {
        return Err(AppError::Decode(format!(
            "RAW payload is {} samples, expected {expected}",
            samples.len()
        )));
    }
    let max = samples.iter().copied().max().unwrap_or(1).max(1);
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    let scale = 255.0f32 / f32::from(max);
    for chunk in samples.chunks_exact(channels) {
        let r = (f32::from(chunk[0]) * scale).round() as u8;
        let g = if channels > 1 {
            (f32::from(chunk[1]) * scale).round() as u8
        } else {
            r
        };
        let b = if channels > 2 {
            (f32::from(chunk[2]) * scale).round() as u8
        } else {
            g
        };
        pixels.extend_from_slice(&[r, g, b, 255]);
    }
    let exif = read_exif(path);
    let image = DecodedImage {
        width,
        height,
        pixels,
    };
    let meta = PhotoMeta {
        width,
        height,
        orientation: 1,
        camera: exif.camera,
        lens: exif.lens,
        iso: exif.iso,
        aperture: exif.aperture,
        shutter: exif.shutter,
        focal_length: exif.focal_length,
        taken_at: exif.taken_at,
        format: FormatKind::Raw,
    };
    Ok((image, meta))
}

/// Decode a photo at full quality, apply EXIF orientation and fit the limits.
pub fn decode_image(path: &Path, limits: DecodeLimits) -> Result<(DecodedImage, PhotoMeta)> {
    let format = detect_format(path);
    if format == FormatKind::Raw {
        return decode_raw(path, limits);
    }
    if format == FormatKind::Heif {
        return Err(AppError::UnsupportedFormat(
            "HEIF/HEIC needs a platform codec that this build does not include".to_owned(),
        ));
    }
    if format == FormatKind::Avif {
        return Err(AppError::UnsupportedFormat(
            "AVIF decoding is not enabled in this build".to_owned(),
        ));
    }
    let exif = read_exif(path);
    let reader = open_reader(path)?;
    if reader.format().is_none() {
        return Err(AppError::UnsupportedFormat(format!(
            "{}: no decoder matched the file contents",
            path.display()
        )));
    }
    let rgba = decode_with_reader(path, reader, limits)?;
    let oriented = apply_orientation(rgba, exif.orientation);
    let fitted = fit_within(oriented, limits);
    let mut meta = PhotoMeta {
        width: fitted.width(),
        height: fitted.height(),
        orientation: exif.orientation,
        camera: exif.camera,
        lens: exif.lens,
        iso: exif.iso,
        aperture: exif.aperture,
        shutter: exif.shutter,
        focal_length: exif.focal_length,
        taken_at: exif.taken_at,
        format,
    };
    if meta.width == 0 || meta.height == 0 {
        return Err(AppError::EmptyImage);
    }
    if meta.taken_at.is_none() {
        meta.taken_at = None;
    }
    Ok((DecodedImage::from_rgba(fitted), meta))
}

/// Decode and shrink to a thumbnail used by the grid and filmstrip.
pub fn decode_thumbnail(path: &Path) -> Result<(DecodedImage, PhotoMeta)> {
    let (image, meta) = decode_image(path, DecodeLimits::default().with_max_side(2048))?;
    let Some(rgba) = image.to_rgba_image() else {
        return Err(AppError::Decode(
            "cannot rebuild thumbnail pixels".to_owned(),
        ));
    };
    let thumb = image::imageops::thumbnail(&rgba, THUMB_SIDE, THUMB_SIDE);
    Ok((DecodedImage::from_rgba(thumb), meta))
}

/// Encode RGBA pixels as PNG for the database thumbnail column.
pub fn encode_png(image: &DecodedImage) -> Result<Vec<u8>> {
    if image.pixels.len() != image.width as usize * image.height as usize * 4 {
        return Err(AppError::Decode(
            "pixel buffer does not match dimensions".to_owned(),
        ));
    }
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(
            &image.pixels,
            image.width,
            image.height,
            ExtendedColorType::Rgba8,
        )
        .map_err(|e| AppError::Decode(format!("PNG encode failed: {e}")))?;
    Ok(out)
}

/// Box-filtered half size copy.
fn halve(image: &DecodedImage) -> DecodedImage {
    let width = (image.width / 2).max(1);
    let height = (image.height / 2).max(1);
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    for y in 0..height {
        for x in 0..width {
            let mut sums = [0u32; 4];
            let mut count = 0u32;
            for dy in 0..2u32 {
                for dx in 0..2u32 {
                    let sx = (x * 2 + dx).min(image.width.saturating_sub(1));
                    let sy = (y * 2 + dy).min(image.height.saturating_sub(1));
                    let offset = ((sy * image.width + sx) * 4) as usize;
                    if let Some(sample) = image.pixels.get(offset..offset + 4) {
                        for (sum, value) in sums.iter_mut().zip(sample) {
                            *sum += u32::from(*value);
                        }
                        count += 1;
                    }
                }
            }
            let count = count.max(1);
            let offset = ((y * width + x) * 4) as usize;
            for (channel, sum) in sums.iter().enumerate() {
                if let Some(slot) = pixels.get_mut(offset + channel) {
                    *slot = (sum / count).min(255) as u8;
                }
            }
        }
    }
    DecodedImage {
        width,
        height,
        pixels,
    }
}

/// Mip levels below the base image, smallest last.
///
/// Built on the loader thread, so the UI thread never walks millions of
/// pixels before drawing a frame.
pub fn mip_chain(image: &DecodedImage) -> Vec<DecodedImage> {
    let mut levels = Vec::new();
    let mut current = halve(image);
    while current.width > 1 || current.height > 1 {
        let next = halve(&current);
        levels.push(current);
        current = next;
    }
    levels.push(current);
    levels
}

/// Decode a PNG thumbnail loaded from SQLite.
pub fn decode_png(bytes: &[u8]) -> Result<DecodedImage> {
    if bytes.is_empty() {
        return Err(AppError::EmptyImage);
    }
    let image =
        image::load_from_memory(bytes).map_err(|e| AppError::Decode(format!("thumbnail: {e}")))?;
    if image.width() == 0 || image.height() == 0 {
        return Err(AppError::EmptyImage);
    }
    Ok(DecodedImage::from_rgba(image.into_rgba8()))
}

/// Difference hash (9x8) used to find near-duplicate photos.
pub fn perceptual_hash(image: &DecodedImage) -> u64 {
    let Some(rgba) = image.to_rgba_image() else {
        return 0;
    };
    let small = image::imageops::resize(&rgba, 9, 8, FilterType::Triangle);
    let mut luma = [0u8; 72];
    for (index, pixel) in small.pixels().enumerate() {
        let [r, g, b, _] = pixel.0;
        let value = (0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b))
            .round()
            .clamp(0.0, 255.0) as u8;
        if let Some(slot) = luma.get_mut(index) {
            *slot = value;
        }
    }
    let mut hash = 0u64;
    let mut bit = 0u32;
    for row in 0..8usize {
        for col in 0..8usize {
            let left = luma[row * 9 + col];
            let right = luma[row * 9 + col + 1];
            if left > right {
                hash |= 1u64 << bit;
            }
            bit += 1;
        }
    }
    hash
}

/// Streamed BLAKE3 hash of the file contents, for exact duplicate detection.
pub fn content_hash(path: &Path) -> Result<String> {
    let mut file = util::open_file(path).map_err(|e| AppError::io(path, e))?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|e| AppError::io(path, e))?;
        if read == 0 {
            break;
        }
        if let Some(chunk) = buffer.get(..read) {
            hasher.update(chunk);
        }
    }
    Ok(hasher.finalize().to_hex().to_string())
}

/// Count bits that differ between two perceptual hashes.
pub fn hamming(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        let image = DecodedImage {
            width,
            height,
            pixels: vec![128; (width * height * 4) as usize],
        };
        encode_png(&image).unwrap_or_default()
    }

    #[test]
    fn sniffs_known_magic() {
        assert_eq!(sniff(&[0xFF, 0xD8, 0xFF, 0xE0]), FormatKind::Jpeg);
        assert_eq!(sniff(&[0x89, b'P', b'N', b'G', 0x0D]), FormatKind::Png);
        assert_eq!(sniff(b"GIF89a"), FormatKind::Gif);
        assert_eq!(sniff(b"BM123456"), FormatKind::Bmp);
        assert_eq!(sniff(b"<html>"), FormatKind::Unknown);
    }

    #[test]
    fn heif_brand_is_detected() {
        let mut head = vec![0u8; 16];
        head[4..8].copy_from_slice(b"ftyp");
        head[8..12].copy_from_slice(b"heic");
        assert_eq!(sniff(&head), FormatKind::Heif);
    }

    #[test]
    fn zero_dimensions_are_rejected() {
        assert!(matches!(
            validate_dimensions(0, 100, DecodeLimits::default()),
            Err(AppError::EmptyImage)
        ));
    }

    #[test]
    fn absurd_dimensions_are_rejected() {
        assert!(matches!(
            validate_dimensions(40_000, 40_000, DecodeLimits::default()),
            Err(AppError::ImageTooLarge { .. })
        ));
        assert!(validate_dimensions(1920, 1080, DecodeLimits::default()).is_ok());
    }

    #[test]
    fn png_round_trip() {
        let bytes = png_bytes(4, 3);
        assert!(!bytes.is_empty());
        let decoded = decode_png(&bytes);
        assert!(decoded.is_ok());
        if let Ok(decoded) = decoded {
            assert_eq!((decoded.width, decoded.height), (4, 3));
        }
    }

    #[test]
    fn hashes_are_stable_and_compare() {
        let flat = DecodedImage {
            width: 18,
            height: 16,
            pixels: vec![90; 18 * 16 * 4],
        };
        let hash = perceptual_hash(&flat);
        assert_eq!(hash, perceptual_hash(&flat));
        assert_eq!(hamming(hash, hash), 0);
        assert!(hamming(hash, 0) <= 64);
    }

    #[test]
    fn mip_chain_halves_until_one_pixel() {
        let image = DecodedImage {
            width: 4,
            height: 4,
            pixels: vec![200; 4 * 4 * 4],
        };
        let levels = mip_chain(&image);
        let sizes: Vec<(u32, u32)> = levels
            .iter()
            .map(|level| (level.width, level.height))
            .collect();
        assert_eq!(sizes, vec![(2, 2), (1, 1)]);
        assert!(
            levels
                .iter()
                .all(|level| level.pixels.iter().all(|value| *value == 200))
        );
    }

    #[test]
    fn empty_buffer_is_an_error() {
        assert!(decode_png(&[]).is_err());
    }
}
