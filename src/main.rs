//! PicToRest binary: a minimal image viewer.
//!
//! Usage: `pictorest [image or folder ...]`
//! Without arguments the window opens empty and waits for a photo.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use pictorest::app::{App, UserEvent};
use pictorest::scanner;
use winit::event_loop::EventLoop;

/// Every image file given directly, plus the photos inside the given folders.
fn collect_inputs(arguments: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut folders = Vec::new();
    for argument in arguments {
        if argument.is_dir() {
            folders.push(argument);
        } else if argument.is_file() {
            files.push(argument);
        }
    }
    if !folders.is_empty() {
        let cancel = AtomicBool::new(false);
        files.extend(scanner::collect_files(&folders, &cancel));
    }
    files.sort();
    files
}

fn run() -> anyhow::Result<()> {
    let files = collect_inputs(std::env::args_os().skip(1).map(PathBuf::from).collect());
    let event_loop = EventLoop::<UserEvent>::with_user_event()
        .build()
        .map_err(|error| anyhow::anyhow!("cannot create the event loop: {error}"))?;
    let proxy = event_loop.create_proxy();
    let mut app = App::new(files, proxy)?;
    event_loop
        .run_app(&mut app)
        .map_err(|error| anyhow::anyhow!("event loop failed: {error}"))?;
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        // Release builds have no console, so report the failure in a dialog.
        let _ = rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("PicToRest")
            .set_description(format!("{error:#}"))
            .show();
    }
}
