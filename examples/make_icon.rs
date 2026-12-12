//! Build `assets/icon.ico` from `assets/icon-source.png`.
//!
//! Run with `cargo run --example make_icon` after changing the source image.

use image::imageops::FilterType;
use image::{ExtendedColorType, ImageEncoder};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let source = image::open("assets/icon-source.png")?;
    let icon = source
        .resize_exact(256, 256, FilterType::Lanczos3)
        .to_rgba8();
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png).write_image(
        icon.as_raw(),
        icon.width(),
        icon.height(),
        ExtendedColorType::Rgba8,
    )?;

    // ICO container with one 256x256 PNG image.
    let mut ico = Vec::new();
    ico.extend_from_slice(&[0, 0, 1, 0, 1, 0]);
    ico.extend_from_slice(&[0, 0, 0, 0]);
    ico.extend_from_slice(&1u16.to_le_bytes());
    ico.extend_from_slice(&32u16.to_le_bytes());
    ico.extend_from_slice(&(png.len() as u32).to_le_bytes());
    ico.extend_from_slice(&22u32.to_le_bytes());
    ico.extend_from_slice(&png);
    std::fs::write("assets/icon.ico", ico)?;
    println!("assets/icon.ico written ({} bytes)", png.len() + 22);
    Ok(())
}
