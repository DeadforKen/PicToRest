//! Small platform helpers shared by the workers.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Open a file, retrying with a Windows verbatim path when the normal call
/// fails for very long paths.
pub fn open_file(path: &Path) -> io::Result<File> {
    match File::open(path) {
        Ok(file) => Ok(file),
        Err(first) => {
            #[cfg(windows)]
            {
                if let Some(extended) = verbatim_path(path) {
                    if extended != path {
                        return File::open(extended);
                    }
                }
            }
            Err(first)
        }
    }
}

/// Build a `\\?\` verbatim path for Windows when the path is absolute.
#[cfg(windows)]
pub fn verbatim_path(path: &Path) -> Option<PathBuf> {
    let text = path.to_string_lossy();
    if text.starts_with(r"\\?\") {
        return Some(path.to_path_buf());
    }
    let normalized = text.replace('/', r"\");
    if normalized.len() < 240 || !normalized.starts_with(r"\\") && normalized.get(1..2) != Some(":")
    {
        if normalized.starts_with(r"\\") {
            return Some(PathBuf::from(format!(r"\\?\UNC\{normalized}")));
        }
        return None;
    }
    if normalized.starts_with(r"\\") {
        Some(PathBuf::from(format!(r"\\?\UNC\{normalized}")))
    } else {
        Some(PathBuf::from(format!(r"\\?\{normalized}")))
    }
}

#[cfg(not(windows))]
pub fn verbatim_path(path: &Path) -> Option<PathBuf> {
    let _ = path;
    None
}

/// Seconds since the Unix epoch, saturating at zero for clocks before 1970.
pub fn unix_now() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_secs()).unwrap_or(i64::MAX),
        Err(_) => 0,
    }
}

/// Modification stamp usable for incremental re-indexing.
pub fn modified_unix(meta: &std::fs::Metadata) -> i64 {
    match meta.modified() {
        Ok(t) => match t.duration_since(UNIX_EPOCH) {
            Ok(d) => i64::try_from(d.as_secs()).unwrap_or(i64::MAX),
            Err(_) => 0,
        },
        Err(_) => 0,
    }
}

/// Human readable byte count, e.g. `12.4 MB`.
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Directory for the database and sidecar data.
pub fn app_data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
        let base = PathBuf::from(dir).join("PicToRest");
        return base;
    }
    if let Some(dir) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(dir).join("pictorest");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".local/share/pictorest");
    }
    std::env::temp_dir().join("pictorest")
}

/// Default photo folder when the user passes no argument.
pub fn default_pictures_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("USERPROFILE") {
        let pictures = PathBuf::from(dir).join("Pictures");
        if pictures.is_dir() {
            return Some(pictures);
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let pictures = PathBuf::from(home).join("Pictures");
        if pictures.is_dir() {
            return Some(pictures);
        }
    }
    None
}

/// Truncate a string on a character boundary and add an ellipsis when needed.
pub fn ellipsize(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ellipsize_keeps_short_text() {
        assert_eq!(ellipsize("abc", 5), "abc");
    }

    #[test]
    fn ellipsize_cuts_on_char_boundary() {
        assert_eq!(ellipsize("áéíóú", 4), "áéí…");
    }

    #[test]
    fn bytes_are_formatted() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
    }
}
