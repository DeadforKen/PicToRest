//! Text atlas and layout.
//!
//! A system font (Segoe UI on Windows) is rasterized into one RGBA atlas.
//! If no usable font file is found, the small built-in bitmap font keeps the
//! viewer working. Every glyph stores its atlas rectangle, its pixel size,
//! its offset from the pen and its advance, so layout is plain arithmetic.

use std::collections::HashMap;

use fontdue::{Font as DueFont, FontSettings};

use crate::scene::UiQuad;

/// Characters packed into the atlas.
const CHARS: &str = r##" !"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\]^_`abcdefghijklmnopqrstuvwxyz{|}~…·—°×¿¡áéíóúüñÁÉÍÓÚÜÑ"##;

/// Font files tried in order.
const SYSTEM_FONTS: &[&str] = &[
    "C:/Windows/Fonts/segoeui.ttf",
    "C:/Windows/Fonts/segoeuib.ttf",
    "C:/Windows/Fonts/arial.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    "/System/Library/Fonts/Supplemental/Arial.ttf",
];

/// Columns used to pack glyph cells.
const COLUMNS: usize = 16;

/// One glyph: atlas rectangle, pixel size, pen offset and advance.
#[derive(Debug, Clone, Copy)]
struct Glyph {
    uv: [f32; 4],
    width: f32,
    height: f32,
    offset_x: f32,
    offset_y: f32,
    advance: f32,
}

/// Rasterized font plus the atlas texture data.
#[derive(Debug, Clone)]
pub struct Font {
    glyphs: HashMap<char, Glyph>,
    space_advance: f32,
    line_height: f32,
    size: f32,
    pixels: Vec<u8>,
    width: u32,
    height: u32,
    white: [f32; 4],
}

impl Font {
    /// Load the first usable system font at `px`, else the bitmap fallback.
    pub fn build(px: f32) -> Self {
        let px = px.clamp(9.0, 64.0);
        for path in SYSTEM_FONTS {
            let Ok(bytes) = std::fs::read(path) else {
                continue;
            };
            if let Some(font) = Self::from_font_bytes(&bytes, px) {
                return font;
            }
        }
        Self::fallback()
    }

    fn from_font_bytes(bytes: &[u8], px: f32) -> Option<Self> {
        let settings = FontSettings {
            scale: px,
            ..FontSettings::default()
        };
        let font = DueFont::from_bytes(bytes, settings).ok()?;
        let metrics = font.horizontal_line_metrics(px)?;
        let ascent = metrics.ascent;
        let mut rasterized = Vec::new();
        for ch in CHARS.chars() {
            let (glyph_metrics, bitmap) = font.rasterize(ch, px);
            rasterized.push((ch, glyph_metrics, bitmap));
        }
        if rasterized.is_empty() {
            return None;
        }
        let cell_w = rasterized
            .iter()
            .map(|(_, metrics, _)| metrics.width)
            .max()
            .unwrap_or(1)
            .max(1)
            + 2;
        let cell_h = rasterized
            .iter()
            .map(|(_, metrics, _)| metrics.height)
            .max()
            .unwrap_or(1)
            .max(1)
            + 2;
        let rows = rasterized.len().div_ceil(COLUMNS);
        let width = (COLUMNS * cell_w) as u32;
        let height = ((rows + 1) * cell_h) as u32;
        let mut pixels = vec![0u8; width as usize * height as usize * 4];
        let mut glyphs = HashMap::new();
        for (index, (ch, metrics, bitmap)) in rasterized.iter().enumerate() {
            let origin_x = (index % COLUMNS) * cell_w + 1;
            let origin_y = (index / COLUMNS) * cell_h + 1;
            for y in 0..metrics.height {
                for x in 0..metrics.width {
                    let coverage = bitmap.get(y * metrics.width + x).copied().unwrap_or(0);
                    if coverage == 0 {
                        continue;
                    }
                    let ax = origin_x + x;
                    let ay = origin_y + y;
                    let offset = ((ay as u32 * width + ax as u32) * 4) as usize;
                    if let Some(pixel) = pixels.get_mut(offset..offset + 4) {
                        pixel.copy_from_slice(&[255, 255, 255, coverage]);
                    }
                }
            }
            let uv = [
                origin_x as f32 / width as f32,
                origin_y as f32 / height as f32,
                (origin_x + metrics.width) as f32 / width as f32,
                (origin_y + metrics.height) as f32 / height as f32,
            ];
            let offset_y = ascent - (metrics.ymin as f32 + metrics.height as f32);
            glyphs.insert(
                *ch,
                Glyph {
                    uv,
                    width: metrics.width as f32,
                    height: metrics.height as f32,
                    offset_x: metrics.xmin as f32,
                    offset_y,
                    advance: metrics.advance_width,
                },
            );
        }
        let white_x = 1u32;
        let white_y = (rows * cell_h) as u32 + 1;
        for y in 0..4u32 {
            for x in 0..4u32 {
                let offset = (((white_y + y) * width + white_x + x) * 4) as usize;
                if let Some(pixel) = pixels.get_mut(offset..offset + 4) {
                    pixel.copy_from_slice(&[255, 255, 255, 255]);
                }
            }
        }
        let white = [
            (white_x as f32 + 2.0) / width as f32,
            (white_y as f32 + 2.0) / height as f32,
            (white_x as f32 + 2.0) / width as f32,
            (white_y as f32 + 2.0) / height as f32,
        ];
        let space_advance = glyphs
            .get(&' ')
            .map(|glyph| glyph.advance)
            .unwrap_or(px * 0.4);
        Some(Self {
            glyphs,
            space_advance,
            line_height: metrics.new_line_size,
            size: px,
            pixels,
            width,
            height,
            white,
        })
    }

    fn fallback() -> Self {
        use font8x8::{BASIC_FONTS, UnicodeFonts};
        const ATLAS: u32 = 128;
        const CELL: u32 = 8;
        let mut pixels = vec![0u8; (ATLAS * ATLAS * 4) as usize];
        let mut glyphs = HashMap::new();
        for (index, ch) in CHARS.chars().enumerate() {
            let Some(glyph) = BASIC_FONTS.get(ch) else {
                continue;
            };
            let origin_x = (index as u32 % 16) * CELL;
            let origin_y = (index as u32 / 16) * CELL;
            if origin_y + CELL >= ATLAS - CELL {
                break;
            }
            for (row, bits) in glyph.iter().enumerate() {
                for col in 0..8u32 {
                    if bits & (1 << col) == 0 {
                        continue;
                    }
                    let offset = (((origin_y + row as u32) * ATLAS + origin_x + col) * 4) as usize;
                    if let Some(pixel) = pixels.get_mut(offset..offset + 4) {
                        pixel.copy_from_slice(&[255, 255, 255, 255]);
                    }
                }
            }
            glyphs.insert(
                ch,
                Glyph {
                    uv: [
                        origin_x as f32 / ATLAS as f32,
                        origin_y as f32 / ATLAS as f32,
                        (origin_x + CELL) as f32 / ATLAS as f32,
                        (origin_y + CELL) as f32 / ATLAS as f32,
                    ],
                    width: CELL as f32,
                    height: CELL as f32,
                    offset_x: 0.0,
                    offset_y: 0.0,
                    advance: CELL as f32 * 0.9,
                },
            );
        }
        let white_x = 120u32;
        let white_y = 120u32;
        for y in 0..CELL {
            for x in 0..CELL {
                let offset = (((white_y + y) * ATLAS + white_x + x) * 4) as usize;
                if let Some(pixel) = pixels.get_mut(offset..offset + 4) {
                    pixel.copy_from_slice(&[255, 255, 255, 255]);
                }
            }
        }
        Self {
            glyphs,
            space_advance: 4.0,
            line_height: 10.0,
            size: 8.0,
            pixels,
            width: ATLAS,
            height: ATLAS,
            white: [
                (white_x as f32 + 4.0) / ATLAS as f32,
                (white_y as f32 + 4.0) / ATLAS as f32,
                (white_x as f32 + 4.0) / ATLAS as f32,
                (white_y as f32 + 4.0) / ATLAS as f32,
            ],
        }
    }

    /// Design pixel size of the rasterized glyphs.
    pub fn size(&self) -> f32 {
        self.size
    }

    /// Height of one line, in pixels.
    pub fn line_height(&self) -> f32 {
        self.line_height
    }

    /// Atlas pixels and size.
    pub fn atlas(&self) -> (&[u8], u32, u32) {
        (&self.pixels, self.width, self.height)
    }

    /// UV of the opaque white pixel used by solid quads.
    pub fn white_uv(&self) -> [f32; 4] {
        self.white
    }

    /// Width of one line, in pixels.
    pub fn text_width(&self, text: &str) -> f32 {
        let mut width = 0.0;
        for ch in text.chars() {
            match self.glyphs.get(&ch) {
                Some(glyph) => width += glyph.advance,
                None => {
                    width += self
                        .glyph_for(ch)
                        .map(|g| g.advance)
                        .unwrap_or(self.space_advance)
                }
            }
        }
        width
    }

    fn glyph_for(&self, ch: char) -> Option<&Glyph> {
        self.glyphs.get(&ch).or_else(|| self.glyphs.get(&'?'))
    }
}

/// Append text quads. Returns the advance width used.
#[allow(clippy::too_many_arguments)]
pub fn push_text(
    font: &Font,
    quads: &mut Vec<UiQuad>,
    x: f32,
    y: f32,
    color: [f32; 4],
    text: &str,
    screen_w: f32,
    screen_h: f32,
) -> f32 {
    let start_x = x;
    let mut cursor = x;
    let mut line = y;
    for ch in text.chars() {
        if ch == '\n' {
            cursor = start_x;
            line += font.line_height;
            continue;
        }
        let Some(glyph) = font.glyph_for(ch) else {
            cursor += font.space_advance;
            continue;
        };
        if glyph.width > 0.0 && glyph.height > 0.0 {
            let rect = crate::scene::ndc_rect(
                cursor + glyph.offset_x,
                line + glyph.offset_y,
                glyph.width,
                glyph.height,
                screen_w,
                screen_h,
            );
            quads.push(UiQuad {
                rect,
                uv: glyph.uv,
                color,
                radius: 0.0,
            });
        }
        cursor += glyph.advance;
    }
    cursor - start_x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atlas_is_built_and_not_empty() {
        let font = Font::build(16.0);
        let (pixels, width, height) = font.atlas();
        assert!(width >= 32 && height >= 32);
        assert_eq!(pixels.len(), (width * height * 4) as usize);
        assert!(pixels.chunks_exact(4).any(|pixel| pixel[3] > 0));
    }

    #[test]
    fn glyphs_cover_readable_text() {
        let font = Font::build(16.0);
        assert!(font.glyphs.len() > 40);
        assert!(font.text_width("hola") > 0.0);
        assert!(font.text_width("hola mundo") > font.text_width("hola"));
    }

    #[test]
    fn push_text_creates_quads() {
        let font = Font::build(16.0);
        let mut quads = Vec::new();
        let width = push_text(&font, &mut quads, 10.0, 10.0, [1.0; 4], "abc", 800.0, 600.0);
        assert!(width > 0.0);
        assert!(quads.len() >= 3);
        assert!(quads.iter().all(|quad| quad.radius == 0.0));
    }

    #[test]
    fn empty_text_draws_nothing() {
        let font = Font::build(16.0);
        let mut quads = Vec::new();
        let width = push_text(&font, &mut quads, 0.0, 0.0, [1.0; 4], "", 100.0, 100.0);
        assert_eq!(width, 0.0);
        assert!(quads.is_empty());
    }

    #[test]
    fn a_different_scale_rebuilds_a_larger_atlas() {
        let small = Font::build(15.0);
        let large = Font::build(30.0);
        if small.size() > 9.0 {
            assert!(large.line_height() > small.line_height());
            assert!(large.size() > small.size());
        }
        assert!(large.atlas().1 >= small.atlas().1);
    }

    #[test]
    fn white_pixel_is_inside_the_atlas() {
        let font = Font::build(16.0);
        let uv = font.white_uv();
        assert!(uv.iter().all(|value| (0.0..=1.0).contains(value)));
    }
}
