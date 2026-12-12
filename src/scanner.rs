//! Folder scanning.
//!
//! The viewer only needs two lists: every photo under the given folders, and
//! the photos that sit next to an opened file.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use walkdir::WalkDir;

use crate::model::{is_ignored_path, is_supported_extension};

/// Walk roots, skipping hidden folders, temp files and broken links.
pub fn collect_files(roots: &[PathBuf], cancel: &AtomicBool) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for root in roots {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let walker = WalkDir::new(root)
            .follow_links(false)
            .max_depth(64)
            .into_iter()
            .filter_entry(|entry| {
                let path = entry.path();
                if entry.file_type().is_dir() {
                    return !is_ignored_path(path);
                }
                true
            });
        for entry in walker.filter_map(std::result::Result::ok) {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            if !is_supported_extension(path) || is_ignored_path(path) {
                continue;
            }
            if entry.metadata().map(|m| m.len() == 0).unwrap_or(true) {
                continue;
            }
            files.push(path.to_path_buf());
        }
    }
    files
}

/// Photos next to `path` in the same folder, in name order.
///
/// This lets a single opened file browse its folder with the arrow keys. The
/// list is not recursive, so a huge folder tree is never walked.
pub fn siblings(path: &Path) -> Vec<PathBuf> {
    let Some(folder) = path.parent() else {
        return vec![path.to_path_buf()];
    };
    let Ok(entries) = std::fs::read_dir(folder) else {
        return vec![path.to_path_buf()];
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.path())
        .filter(|candidate| {
            candidate.is_file() && is_supported_extension(candidate) && !is_ignored_path(candidate)
        })
        .collect();
    files.sort();
    if files.is_empty() {
        vec![path.to_path_buf()]
    } else {
        files
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_and_temp_files_are_skipped() {
        let dir = std::env::temp_dir().join(format!("pictorest-scan-{}-walk", std::process::id()));
        let hidden = dir.join(".hidden");
        let _ = std::fs::create_dir_all(&hidden);
        let _ = std::fs::write(dir.join("foto.jpg"), [0xFF, 0xD8, 0xFF]);
        let _ = std::fs::write(dir.join("Thumbs.db"), [0, 0]);
        let _ = std::fs::write(dir.join("nota.txt"), b"hola");
        let _ = std::fs::write(hidden.join("oculta.jpg"), [0xFF, 0xD8, 0xFF]);
        let cancel = AtomicBool::new(false);
        let roots = std::slice::from_ref(&dir);
        let files = collect_files(roots, &cancel);
        assert_eq!(files.len(), 1);
        assert!(files[0].ends_with("foto.jpg"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn siblings_lists_the_folder_without_recursing() {
        let dir =
            std::env::temp_dir().join(format!("pictorest-scan-{}-siblings", std::process::id()));
        let inner = dir.join("otra");
        let _ = std::fs::create_dir_all(&inner);
        let _ = std::fs::write(dir.join("b.jpg"), [0xFF, 0xD8, 0xFF]);
        let _ = std::fs::write(dir.join("a.png"), [0x89, b'P', b'N', b'G']);
        let _ = std::fs::write(dir.join("nota.txt"), b"hola");
        let _ = std::fs::write(inner.join("c.jpg"), [0xFF, 0xD8, 0xFF]);
        let files = siblings(&dir.join("b.jpg"));
        assert_eq!(files.len(), 2);
        assert!(files[0].ends_with("a.png"));
        assert!(files[1].ends_with("b.jpg"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn broken_root_does_not_panic() {
        let cancel = AtomicBool::new(false);
        let files = collect_files(&[PathBuf::from("C:/ruta/que/no/existe")], &cancel);
        assert!(files.is_empty());
    }
}
