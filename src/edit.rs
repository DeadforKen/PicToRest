//! Non-destructive edit recipes.
//!
//! The original file is never modified. The recipe is a plain serializable
//! struct stored in SQLite and, on demand, in a `.json` sidecar next to the
//! photo.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{AppError, Result};

/// Normalized crop rectangle, all values in 0..=1 of the source image.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CropRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Default for CropRect {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        }
    }
}

impl CropRect {
    /// Force the rectangle inside the image with a minimum extent.
    pub fn sanitized(self) -> Self {
        let min = 0.02f32;
        let x = self.x.clamp(0.0, 1.0 - min);
        let y = self.y.clamp(0.0, 1.0 - min);
        let w = self.w.clamp(min, 1.0 - x);
        let h = self.h.clamp(min, 1.0 - y);
        Self { x, y, w, h }
    }

    pub fn is_full(self) -> bool {
        (self.x).abs() < 1e-4
            && (self.y).abs() < 1e-4
            && (self.w - 1.0).abs() < 1e-4
            && (self.h - 1.0).abs() < 1e-4
    }
}

/// Everything needed to reproduce an edit from the untouched source pixels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditRecipe {
    pub version: u32,
    /// Quarter turns clockwise, 0..=3.
    pub rotation: u8,
    pub flip_h: bool,
    pub flip_v: bool,
    pub crop: Option<CropRect>,
    /// EV stops, -3..=3.
    pub exposure: f32,
    /// -1..=1.
    pub brightness: f32,
    /// -1..=1.
    pub contrast: f32,
    /// -1..=1.
    pub saturation: f32,
    /// -1..=1, negative is cooler.
    pub temperature: f32,
    pub invert: bool,
    pub grayscale: bool,
}

impl Default for EditRecipe {
    fn default() -> Self {
        Self {
            version: 2,
            rotation: 0,
            flip_h: false,
            flip_v: false,
            crop: None,
            exposure: 0.0,
            brightness: 0.0,
            contrast: 0.0,
            saturation: 0.0,
            temperature: 0.0,
            invert: false,
            grayscale: false,
        }
    }
}

impl EditRecipe {
    /// Clamp every control to its valid range and drop neutral values.
    pub fn sanitized(mut self) -> Self {
        self.version = 2;
        self.rotation %= 4;
        self.exposure = self.exposure.clamp(-3.0, 3.0);
        self.brightness = self.brightness.clamp(-1.0, 1.0);
        self.contrast = self.contrast.clamp(-1.0, 1.0);
        self.saturation = self.saturation.clamp(-1.0, 1.0);
        self.temperature = self.temperature.clamp(-1.0, 1.0);
        self.crop = self.crop.map(CropRect::sanitized).filter(|c| !c.is_full());
        self
    }

    /// True when the photo is shown exactly as stored.
    pub fn is_identity(&self) -> bool {
        *self == Self::default()
    }

    /// Rotate one quarter turn clockwise.
    pub fn rotate_cw(&mut self) {
        self.rotation = (self.rotation + 1) % 4;
    }

    /// Rotate one quarter turn counter-clockwise.
    pub fn rotate_ccw(&mut self) {
        self.rotation = (self.rotation + 3) % 4;
    }

    pub fn flip_horizontal(&mut self) {
        self.flip_h = !self.flip_h;
    }

    pub fn flip_vertical(&mut self) {
        self.flip_v = !self.flip_v;
    }

    /// Reset every control, keeping the struct allocated.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn to_json(&self) -> Result<String> {
        serde_json::to_string_pretty(self)
            .map_err(|e| AppError::Other(format!("cannot serialize recipe: {e}")))
    }

    pub fn from_json(text: &str) -> Result<Self> {
        let recipe: Self = serde_json::from_str(text)
            .map_err(|e| AppError::Other(format!("cannot parse recipe: {e}")))?;
        Ok(recipe.sanitized())
    }

    /// Sidecar path for a photo (`photo.jpg.json`).
    pub fn sidecar_path(photo: &Path) -> PathBuf {
        let mut name = photo
            .file_name()
            .map(|n| n.to_os_string())
            .unwrap_or_default();
        name.push(".json");
        photo.with_file_name(name)
    }

    /// Write the recipe next to the photo without ever touching the original.
    pub fn save_sidecar(&self, photo: &Path) -> Result<PathBuf> {
        let path = Self::sidecar_path(photo);
        let json = self.to_json()?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, json).map_err(|e| AppError::io(&tmp, e))?;
        fs::rename(&tmp, &path).map_err(|e| AppError::io(&path, e))?;
        Ok(path)
    }

    /// Load a sidecar when present. A missing file is not an error.
    pub fn load_sidecar(photo: &Path) -> Option<Self> {
        let path = Self::sidecar_path(photo);
        let text = fs::read_to_string(&path).ok()?;
        Self::from_json(&text).ok()
    }

    /// Raster crop in source pixel coordinates for the viewer overlay.
    pub fn crop_pixels(&self, width: u32, height: u32) -> (u32, u32, u32, u32) {
        let crop = self.crop.map(CropRect::sanitized).unwrap_or_default();
        let w = width as f32;
        let h = height as f32;
        let x = (crop.x * w).round() as u32;
        let y = (crop.y * h).round() as u32;
        let cw = (crop.w * w).round().max(1.0) as u32;
        let ch = (crop.h * h).round().max(1.0) as u32;
        (
            x.min(width.saturating_sub(1)),
            y.min(height.saturating_sub(1)),
            cw.min(width),
            ch.min(height),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_recipe_is_identity() {
        assert!(EditRecipe::default().is_identity());
        assert!(EditRecipe::default().sanitized().is_identity());
    }

    #[test]
    fn rotation_wraps() {
        let mut recipe = EditRecipe::default();
        for _ in 0..5 {
            recipe.rotate_cw();
        }
        assert_eq!(recipe.rotation, 1);
        recipe.rotate_ccw();
        assert_eq!(recipe.rotation, 0);
    }

    #[test]
    fn values_are_clamped() {
        let recipe = EditRecipe {
            exposure: 99.0,
            rotation: 9,
            contrast: -4.0,
            ..EditRecipe::default()
        };
        let clean = recipe.sanitized();
        assert_eq!(clean.exposure, 3.0);
        assert_eq!(clean.rotation, 1);
        assert_eq!(clean.contrast, -1.0);
    }

    #[test]
    fn crop_is_kept_inside_the_image() {
        let crop = CropRect {
            x: 0.9,
            y: -1.0,
            w: 0.8,
            h: 0.0,
        }
        .sanitized();
        assert!(crop.x <= 0.98);
        assert_eq!(crop.y, 0.0);
        assert!(crop.h >= 0.02);
    }

    #[test]
    fn recipe_round_trips_through_json() {
        let recipe = EditRecipe {
            exposure: 0.7,
            flip_h: true,
            ..EditRecipe::default()
        };
        let text = recipe.to_json();
        assert!(text.is_ok());
        if let Ok(text) = text {
            assert_eq!(EditRecipe::from_json(&text).ok(), Some(recipe));
        }
    }

    #[test]
    fn crop_pixels_are_in_bounds() {
        let recipe = EditRecipe {
            crop: Some(CropRect {
                x: 0.25,
                y: 0.25,
                w: 0.5,
                h: 0.5,
            }),
            ..EditRecipe::default()
        };
        let (x, y, w, h) = recipe.crop_pixels(400, 200);
        assert_eq!((x, y, w, h), (100, 50, 200, 100));
    }
}
