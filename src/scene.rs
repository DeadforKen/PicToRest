//! Frame description handed from the UI layer to the renderer.
//!
//! The UI builds a [`Scene`] of pixel rectangles; the renderer converts it to
//! GPU draws. Nothing in this module touches wgpu.

use crate::edit::EditRecipe;

/// A textured or solid rectangle in NDC coordinates.
#[derive(Debug, Clone, Copy)]
pub struct UiQuad {
    /// Bounds in normalized device coordinates: `[x0, y0, x1, y1]`.
    pub rect: [f32; 4],
    /// Texture coordinates: `[u0, v0, u1, v1]`.
    pub uv: [f32; 4],
    /// Straight alpha RGBA in 0..=1.
    pub color: [f32; 4],
    /// Corner radius in pixels. Zero draws a sharp rectangle.
    pub radius: f32,
}

/// One image layer with its non-destructive recipe.
#[derive(Debug, Clone)]
pub struct ImageDraw {
    /// CPU cache key of the decoded pixels.
    pub key: u64,
    /// Bounds in NDC coordinates: `[x0, y0, x1, y1]`.
    pub rect: [f32; 4],
    /// Region of the source texture to show (crop), normalized 0..=1.
    pub uv_rect: [f32; 4],
    /// Crop applied by the shader, normalized in source space.
    pub crop: [f32; 4],
    pub recipe: EditRecipe,
    /// Global alpha for cross-fades.
    pub opacity: f32,
}

/// Clip space plus draw lists. Later layers are drawn on top.
#[derive(Debug, Clone, Default)]
pub struct Layer {
    /// Pixel clip rectangle `[x, y, w, h]`, if any.
    pub clip: Option<[f32; 4]>,
    pub images: Vec<ImageDraw>,
    pub quads: Vec<UiQuad>,
}

impl Layer {
    pub fn new(clip: Option<[f32; 4]>) -> Self {
        Self {
            clip,
            images: Vec::new(),
            quads: Vec::new(),
        }
    }
}

/// Full frame: clear colour plus stacked layers.
#[derive(Debug, Clone)]
pub struct Scene {
    /// Linear-ish sRGB clear colour.
    pub clear: [f64; 4],
    pub layers: Vec<Layer>,
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            clear: [0.055, 0.059, 0.067, 1.0],
            layers: vec![Layer::new(None)],
        }
    }
}

impl Scene {
    /// Reset for a new frame, keeping a single unclipped layer.
    pub fn begin(&mut self) {
        self.layers.clear();
        self.layers.push(Layer::new(None));
    }

    /// Top layer of the current frame.
    pub fn top(&mut self) -> &mut Layer {
        if self.layers.is_empty() {
            self.layers.push(Layer::new(None));
        }
        let index = self.layers.len() - 1;
        &mut self.layers[index]
    }

    /// Push a new clipped overlay layer.
    pub fn push_layer(&mut self, clip: Option<[f32; 4]>) {
        self.layers.push(Layer::new(clip));
    }
}

/// Convert a pixel rectangle (top-left origin) to NDC `[x0, y0, x1, y1]`.
pub fn ndc_rect(x: f32, y: f32, w: f32, h: f32, screen_w: f32, screen_h: f32) -> [f32; 4] {
    let sx = if screen_w > 0.0 { screen_w } else { 1.0 };
    let sy = if screen_h > 0.0 { screen_h } else { 1.0 };
    let x0 = (x / sx) * 2.0 - 1.0;
    let x1 = ((x + w) / sx) * 2.0 - 1.0;
    let y0 = 1.0 - (y / sy) * 2.0;
    let y1 = 1.0 - ((y + h) / sy) * 2.0;
    [x0, y0, x1, y1]
}

/// Theme colours, kept in one place for a consistent minimalist look.
pub mod theme {
    pub const BG: [f64; 4] = [0.022, 0.023, 0.026, 1.0];
    pub const PANEL: [f32; 4] = [0.031, 0.033, 0.037, 0.98];
    pub const PANEL_SOFT: [f32; 4] = [0.058, 0.061, 0.068, 0.96];
    pub const BORDER: [f32; 4] = [1.0, 1.0, 1.0, 0.10];
    pub const ACCENT: [f32; 4] = [0.105, 0.560, 1.0, 1.0];
    pub const ACCENT_DIM: [f32; 4] = [0.105, 0.560, 1.0, 0.30];
    pub const TEXT: [f32; 4] = [0.980, 0.984, 0.992, 1.0];
    pub const TEXT_DIM: [f32; 4] = [0.667, 0.694, 0.737, 1.0];
    pub const DANGER: [f32; 4] = [0.960, 0.360, 0.360, 1.0];
    pub const SHADOW: [f32; 4] = [0.0, 0.0, 0.0, 0.45];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixel_rect_maps_to_ndc() {
        let rect = ndc_rect(0.0, 0.0, 100.0, 100.0, 100.0, 100.0);
        assert_eq!(rect, [-1.0, 1.0, 1.0, -1.0]);
    }

    #[test]
    fn half_screen_maps_to_right_half() {
        let rect = ndc_rect(50.0, 0.0, 50.0, 100.0, 100.0, 100.0);
        assert_eq!(rect[0], 0.0);
        assert_eq!(rect[2], 1.0);
    }
}
