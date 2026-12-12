//! Parallel folder scanner.
//!
//! The coordinator thread walks folders, decodes thumbnails in a rayon pool
//! and streams batches to the UI thread, which owns the database. No SQLite
//! handle ever crosses a thread, so there is nothing to lock or deadlock.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use crossbeam_channel::Sender;
use rayon::prelude::*;
use walkdir::WalkDir;

use crate::decoder;
use crate::model::{IndexedPhoto, is_ignored_path, is_supported_extension};
use crate::util;

/// Files processed per rayon batch.
const BATCH: usize = 32;

/// Messages sent from the scan thread to the UI.
#[derive(Debug)]
pub enum ScanMessage {
    Started { total: usize },
    Batch(Vec<IndexedPhoto>),
    Skipped(usize),
    Error { path: PathBuf, message: String },
    Finished(ScanSummary),
}

/// Totals of one scan pass.
#[derive(Debug, Clone, Default)]
pub struct ScanSummary {
    pub indexed: usize,
    pub skipped: usize,
    pub failed: usize,
    pub elapsed_ms: u128,
}

/// Known file fingerprints: path -> (id, size, modified).
pub type Fingerprints = HashMap<PathBuf, (i64, i64, i64)>;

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

/// Decode one file into a database row, or skip it when unchanged.
fn index_one(
    path: &Path,
    known: &Fingerprints,
) -> std::result::Result<Option<IndexedPhoto>, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() {
        return Ok(None);
    }
    let size = i64::try_from(meta.len()).unwrap_or(i64::MAX);
    if size == 0 {
        return Ok(None);
    }
    let modified = util::modified_unix(&meta);
    if let Some((_, known_size, known_modified)) = known.get(path) {
        if *known_size == size && *known_modified == modified {
            return Ok(None);
        }
    }
    let (thumb, photo_meta) = decoder::decode_thumbnail(path)
        .map_err(|e| format!("{}: {}", path.display(), e.user_message()))?;
    let thumb_png = decoder::encode_png(&thumb)
        .map_err(|e| format!("{}: {}", path.display(), e.user_message()))?;
    let perceptual_hash = decoder::perceptual_hash(&thumb);
    let content_hash = decoder::content_hash(path)
        .map_err(|e| format!("{}: {}", path.display(), e.user_message()))?;
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let folder = path
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(Some(IndexedPhoto {
        path: path.to_path_buf(),
        file_name,
        folder,
        size_bytes: size,
        modified_unix: modified,
        meta: photo_meta,
        thumb_png,
        perceptual_hash,
        content_hash,
    }))
}

/// Run a scan on the calling thread. Call this inside a worker thread.
pub fn run_scan(
    roots: &[PathBuf],
    known: Fingerprints,
    sender: &Sender<ScanMessage>,
    cancel: &Arc<AtomicBool>,
) {
    let started = Instant::now();
    let files = collect_files(roots, cancel);
    if sender
        .send(ScanMessage::Started { total: files.len() })
        .is_err()
    {
        return;
    }
    let mut summary = ScanSummary::default();

    for chunk in files.chunks(BATCH) {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let results: Vec<std::result::Result<Option<IndexedPhoto>, String>> = chunk
            .par_iter()
            .map(|path| index_one(path, &known))
            .collect();
        let mut batch = Vec::new();
        for (path, result) in chunk.iter().zip(results) {
            match result {
                Ok(Some(photo)) => batch.push(photo),
                Ok(None) => summary.skipped += 1,
                Err(message) => {
                    summary.failed += 1;
                    if sender
                        .send(ScanMessage::Error {
                            path: path.clone(),
                            message,
                        })
                        .is_err()
                    {
                        return;
                    }
                }
            }
        }
        if !batch.is_empty() {
            summary.indexed += batch.len();
            if sender.send(ScanMessage::Batch(batch)).is_err() {
                return;
            }
        }
        if summary.skipped > 0 {
            let skipped = summary.skipped;
            let _ = sender.send(ScanMessage::Skipped(skipped));
        }
    }

    summary.elapsed_ms = started.elapsed().as_millis();
    let _ = sender.send(ScanMessage::Finished(summary));
}

/// Spawn the coordinator thread. Returns immediately.
pub fn spawn_scan(
    roots: Vec<PathBuf>,
    known: Fingerprints,
    sender: Sender<ScanMessage>,
    cancel: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("pictorest-scanner".to_owned())
        .spawn(move || run_scan(&roots, known, &sender, &cancel))
        .unwrap_or_else(|_| std::thread::spawn(|| {}))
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
    fn broken_root_does_not_panic() {
        let cancel = AtomicBool::new(false);
        let files = collect_files(&[PathBuf::from("C:/ruta/que/no/existe")], &cancel);
        assert!(files.is_empty());
    }

    #[test]
    fn corrupt_image_is_reported_not_fatal() {
        let path =
            std::env::temp_dir().join(format!("pictorest-scan-{}-corrupt.png", std::process::id()));
        let _ = std::fs::write(&path, b"<html>not an image</html>");
        let result = index_one(&path, &Fingerprints::new());
        assert!(result.is_err() || matches!(result, Ok(None)));
        let _ = std::fs::remove_file(&path);
    }
}
