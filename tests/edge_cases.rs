//! End-to-end checks of the dangerous inputs: empty, corrupt and lying files,
//! absurd sizes and EXIF orientation.

use std::path::{Path, PathBuf};

use pictorest::decoder::{self, DecodeLimits, DecodedImage};
use pictorest::model::FormatKind;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pictorest-it-{}-{name}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

#[test]
fn empty_file_is_an_error_not_a_panic() {
    let dir = temp_dir("empty");
    let path = dir.join("vacia.jpg");
    let _ = std::fs::write(&path, []);
    assert!(decoder::decode_image(&path, DecodeLimits::default()).is_err());
    assert!(decoder::decode_thumbnail(&path).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn text_file_with_photo_extension_fails_cleanly() {
    let dir = temp_dir("lying");
    let path = dir.join("mentira.jpg");
    let _ = std::fs::write(&path, b"<html>esto no es una foto</html>");
    assert_eq!(decoder::detect_format(&path), FormatKind::Jpeg);
    assert!(decoder::decode_image(&path, DecodeLimits::default()).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn truncated_png_header_fails_cleanly() {
    let dir = temp_dir("truncated");
    let path = dir.join("rota.png");
    let _ = std::fs::write(
        &path,
        [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0xFF, 0xFF],
    );
    assert_eq!(decoder::detect_format(&path), FormatKind::Png);
    assert!(decoder::decode_image(&path, DecodeLimits::default()).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn exif_orientation_six_swaps_the_sides() {
    let mut image = image::RgbaImage::new(4, 2);
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        *pixel = image::Rgba([(x * 60) as u8, (y * 120) as u8, 10, 255]);
    }
    let rotated = decoder::apply_orientation(image, 6);
    assert_eq!((rotated.width(), rotated.height()), (2, 4));
}

#[test]
fn absurd_sizes_are_rejected_before_allocation() {
    assert!(decoder::validate_dimensions(40_000, 40_000, DecodeLimits::default()).is_err());
    assert!(decoder::validate_dimensions(0, 10, DecodeLimits::default()).is_err());
    assert!(decoder::validate_dimensions(4000, 3000, DecodeLimits::default()).is_ok());
}

#[test]
fn missing_files_and_bad_paths_are_ignored() {
    let absent = Path::new("C:/ruta/que/no/existe/foto.jpg");
    assert!(decoder::content_hash(absent).is_err());
    assert_eq!(decoder::detect_format(absent), FormatKind::Jpeg);
    let png = DecodedImage {
        width: 2,
        height: 2,
        pixels: vec![0; 16],
    };
    let encoded = decoder::encode_png(&png).unwrap_or_default();
    assert!(!encoded.is_empty());
    assert!(decoder::decode_png(&encoded).is_ok());
}
