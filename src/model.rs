//! Core data types shared by the database, workers and the UI.

use std::path::Path;

/// File extensions PicToRest can try to open. The magic bytes still win at
/// decode time; this list only drives folder walks.
pub const SUPPORTED_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "jpe", "jfif", "png", "apng", "webp", "gif", "tif", "tiff", "bmp", "ico", "tga",
    "qoi", "pnm", "pbm", "pgm", "ppm", "hdr", "avif", "heif", "heic", "dng", "cr2", "cr3", "nef",
    "arw", "orf", "rw2", "raf", "pef", "srw",
];

/// Files and folders that are never indexed.
const IGNORED_NAMES: &[&str] = &[
    "thumbs.db",
    ".ds_store",
    "desktop.ini",
    "$recycle.bin",
    "system volume information",
];

const IGNORED_SUFFIXES: &[&str] = &[
    ".tmp",
    ".part",
    ".crdownload",
    ".lock",
    ".db-wal",
    ".db-shm",
];

/// True when the file name looks like a real photo file.
pub fn is_supported_extension(path: &Path) -> bool {
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) => {
            let lower = ext.to_ascii_lowercase();
            SUPPORTED_EXTENSIONS.contains(&lower.as_str())
        }
        None => false,
    }
}

/// True for temporary files, thumbnails and other noise.
pub fn is_ignored_path(path: &Path) -> bool {
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        let lower = name.to_ascii_lowercase();
        if IGNORED_NAMES.contains(&lower.as_str()) {
            return true;
        }
        if IGNORED_SUFFIXES
            .iter()
            .any(|suffix| lower.ends_with(suffix))
        {
            return true;
        }
        if lower.starts_with("~$") {
            return true;
        }
    }
    path.components().any(|component| {
        component
            .as_os_str()
            .to_str()
            .map(|part| part.starts_with('.'))
            .unwrap_or(false)
    })
}

/// Format family detected from magic bytes or a verified extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FormatKind {
    Jpeg,
    Png,
    Gif,
    Webp,
    Tiff,
    Bmp,
    Ico,
    Tga,
    Qoi,
    Pnm,
    Hdr,
    Avif,
    Heif,
    Raw,
    #[default]
    Unknown,
}

impl FormatKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Jpeg => "JPEG",
            Self::Png => "PNG",
            Self::Gif => "GIF",
            Self::Webp => "WebP",
            Self::Tiff => "TIFF",
            Self::Bmp => "BMP",
            Self::Ico => "ICO",
            Self::Tga => "TGA",
            Self::Qoi => "QOI",
            Self::Pnm => "PNM",
            Self::Hdr => "HDR",
            Self::Avif => "AVIF",
            Self::Heif => "HEIF",
            Self::Raw => "RAW",
            Self::Unknown => "?",
        }
    }
}

/// Metadata extracted with EXIF, with sane defaults when absent.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PhotoMeta {
    pub width: u32,
    pub height: u32,
    pub orientation: u16,
    pub camera: Option<String>,
    pub lens: Option<String>,
    pub iso: Option<u32>,
    pub aperture: Option<f32>,
    pub shutter: Option<String>,
    pub focal_length: Option<f32>,
    pub taken_at: Option<String>,
    pub format: FormatKind,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_photo_extensions_case_insensitively() {
        assert!(is_supported_extension(Path::new("a.JPG")));
        assert!(is_supported_extension(Path::new("a.cr2")));
        assert!(!is_supported_extension(Path::new("a.txt")));
        assert!(!is_supported_extension(Path::new("no_ext")));
    }

    #[test]
    fn ignores_thumbnails_and_temp_files() {
        assert!(is_ignored_path(Path::new("C:/x/Thumbs.db")));
        assert!(is_ignored_path(Path::new("C:/x/photo.tmp")));
        assert!(is_ignored_path(Path::new("C:/x/.hidden/photo.jpg")));
        assert!(!is_ignored_path(Path::new("C:/x/photo.jpg")));
    }
}
