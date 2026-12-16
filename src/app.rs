//! Minimal single-window image viewer with a Windows 11 style surface.
//!
//! The photo is decoded at up to 8K, uploaded with a full mip chain and drawn
//! centred with a soft fade. Chrome is one footer bar plus two optional
//! overlays (help and file information), drawn with the system font.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
use winit::window::{CursorIcon, Fullscreen, Icon, Theme, Window, WindowId};

use crate::cache::LruCache;
use crate::decoder::{self, DecodeLimits, DecodedImage};
use crate::edit::EditRecipe;
use crate::error::Result;
use crate::model::{FormatKind, PhotoMeta, SUPPORTED_EXTENSIONS, is_supported_extension};
use crate::renderer::{self, Renderer};
use crate::scanner;
use crate::scene::{ImageDraw, Scene, ndc_rect, theme};
use crate::text;
use crate::trash;
use crate::util;

/// Longest side decoded for the screen, before GPU limits.
const DETAIL_SIDE: u32 = 8192;
/// Memory budget for decoded pixels.
const CPU_BUDGET: usize = 768 * 1024 * 1024;
/// Space kept around the photo, in pixels.
const MARGIN: f32 = 26.0;
/// Footer height, in pixels.
const FOOTER: f32 = 38.0;
/// Fade-in duration, in seconds.
const FADE: f32 = 0.22;
/// Corner radius of floating surfaces, in pixels.
const RADIUS: f32 = 10.0;
/// Smallest zoom, as a fraction of the fit size.
const MIN_ZOOM: f32 = 0.1;
/// Largest zoom, as a multiple of the fit size.
const MAX_ZOOM: f32 = 32.0;
/// Seconds each photo stays on screen during a slideshow.
const SLIDE: f32 = 4.0;

/// Events posted by the loader thread.
#[derive(Debug)]
pub enum UserEvent {
    Loaded {
        key: u64,
        result: std::result::Result<(DecodedImage, Vec<DecodedImage>, PhotoMeta), String>,
    },
    /// A queued decode was dropped because the user moved on.
    Discarded { key: u64 },
}

/// One decode job.
struct LoadJob {
    key: u64,
    path: PathBuf,
    limits: DecodeLimits,
}

/// Shared job queue for the decoder threads.
struct LoadQueue {
    jobs: Vec<LoadJob>,
    shutdown: bool,
}

/// Priority loader: the photo on screen always decodes first, neighbours are
/// prefetched in the background and stale jobs are dropped at once.
struct Loader {
    queue: Arc<(Mutex<LoadQueue>, Condvar)>,
    _workers: Vec<JoinHandle<()>>,
}

impl Loader {
    fn spawn(proxy: EventLoopProxy<UserEvent>, wanted: Arc<AtomicI64>) -> Self {
        let proxy = Arc::new(proxy);
        let queue = Arc::new((
            Mutex::new(LoadQueue {
                jobs: Vec::new(),
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let count = std::thread::available_parallelism()
            .map(|value| value.get())
            .unwrap_or(2)
            .clamp(1, 2);
        let mut workers = Vec::new();
        for index in 0..count {
            let queue = Arc::clone(&queue);
            let proxy = Arc::clone(&proxy);
            let wanted = Arc::clone(&wanted);
            let handle = std::thread::Builder::new()
                .name(format!("pictorest-decoder-{index}"))
                .spawn(move || {
                    loop {
                        let job = {
                            let (lock, cvar) = &*queue;
                            let mut state = lock.lock().unwrap_or_else(|error| error.into_inner());
                            loop {
                                let current = wanted.load(Ordering::Relaxed);
                                // Drop work for photos the user already left behind.
                                loop {
                                    let stale = state
                                        .jobs
                                        .iter()
                                        .position(|job| (job.key as i64 - current).abs() > 1);
                                    let Some(position) = stale else {
                                        break;
                                    };
                                    let old = state.jobs.remove(position);
                                    let _ = proxy.send_event(UserEvent::Discarded { key: old.key });
                                }
                                if state.jobs.is_empty() {
                                    if state.shutdown {
                                        break None;
                                    }
                                    state =
                                        cvar.wait(state).unwrap_or_else(|error| error.into_inner());
                                    continue;
                                }
                                // Always pick the job closest to the photo on screen.
                                let best = state
                                    .jobs
                                    .iter()
                                    .enumerate()
                                    .min_by_key(|(_, job)| (job.key as i64 - current).abs())
                                    .map(|(position, _)| position)
                                    .unwrap_or(0);
                                break Some(state.jobs.remove(best));
                            }
                        };
                        let Some(job) = job else {
                            break;
                        };
                        let result = decoder::decode_image(&job.path, job.limits)
                            .map(|(image, meta)| {
                                let mips = decoder::mip_chain(&image);
                                (image, mips, meta)
                            })
                            .map_err(|error| error.user_message());
                        if proxy
                            .send_event(UserEvent::Loaded {
                                key: job.key,
                                result,
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                })
                .ok();
            if let Some(handle) = handle {
                workers.push(handle);
            }
        }
        Self {
            queue,
            _workers: workers,
        }
    }

    fn submit(&self, job: LoadJob) {
        let (lock, cvar) = &*self.queue;
        let mut state = lock.lock().unwrap_or_else(|error| error.into_inner());
        state.jobs.retain(|queued| queued.key != job.key);
        state.jobs.push(job);
        cvar.notify_one();
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.queue;
        let mut state = lock.lock().unwrap_or_else(|error| error.into_inner());
        state.shutdown = true;
        cvar.notify_all();
    }
}

/// User preferences, stored in `%LOCALAPPDATA%\PicToRest\settings.json`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Settings {
    slide_seconds: f32,
    transitions: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            slide_seconds: SLIDE,
            transitions: true,
        }
    }
}

impl Settings {
    fn load() -> Self {
        let path = util::app_data_dir().join("settings.json");
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<Self>(&text).ok())
            .map(Self::sanitized)
            .unwrap_or_default()
    }

    fn save(&self) {
        let dir = util::app_data_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(dir.join("settings.json"), text);
        }
    }

    fn sanitized(mut self) -> Self {
        if !self.slide_seconds.is_finite() {
            self.slide_seconds = SLIDE;
        }
        self.slide_seconds = self.slide_seconds.clamp(1.0, 30.0);
        self
    }
}

/// Actions offered by the right-click menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuAction {
    Open,
    OpenLocation,
    CopyPath,
    Info,
    Crop,
    Slideshow,
    Fullscreen,
    Settings,
    Delete,
    Help,
    Quit,
}

/// One row of the context menu with its screen rectangle.
#[derive(Debug, Clone)]
struct MenuItem {
    label: &'static str,
    shortcut: &'static str,
    action: MenuAction,
    enabled: bool,
    danger: bool,
    separator_before: bool,
    rect: [f32; 4],
}

/// Open right-click menu.
#[derive(Debug, Clone)]
struct ContextMenu {
    rect: [f32; 4],
    items: Vec<MenuItem>,
    hover: Option<usize>,
}

/// How far the photo may move before part of it leaves the window.
///
/// At least 30% of the smaller side stays visible, so the photo can always be
/// grabbed again.
fn pan_limit(draw: f32, area: f32) -> f32 {
    // A photo that already fits stays centered and does not move.
    if draw <= area {
        return 0.0;
    }
    let keep = draw.min(area) * 0.30;
    ((draw + area) * 0.5 - keep).max(0.0)
}

/// Keep every zoom inside the allowed range, even after many steps.
fn clamp_zoom(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(MIN_ZOOM, MAX_ZOOM)
    } else {
        1.0
    }
}

fn inside(rect: [f32; 4], x: f32, y: f32) -> bool {
    rect[2] > 0.0
        && rect[3] > 0.0
        && x >= rect[0]
        && x <= rect[0] + rect[2]
        && y >= rect[1]
        && y <= rect[1] + rect[3]
}

fn fit_size(src_w: f32, src_h: f32, box_w: f32, box_h: f32) -> (f32, f32) {
    if src_w <= 0.0 || src_h <= 0.0 || box_w <= 0.0 || box_h <= 0.0 {
        return (0.0, 0.0);
    }
    let scale = (box_w / src_w).min(box_h / src_h);
    (src_w * scale, src_h * scale)
}

/// The viewer.
pub struct App {
    images: Vec<PathBuf>,
    index: usize,
    scene: Scene,
    size: (f32, f32),
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    font: Option<Arc<text::Font>>,
    font_scale: f32,
    cpu: LruCache<u64, DecodedImage>,
    metas: HashMap<u64, PhotoMeta>,
    pending: HashSet<u64>,
    failed: HashMap<u64, String>,
    keep: Vec<u64>,
    loader: Loader,
    wanted: Arc<AtomicI64>,
    zoom: f32,
    target_zoom: f32,
    pan: (f32, f32),
    target_pan: (f32, f32),
    rect: [f32; 4],
    image_rect: [f32; 4],
    crop_mode: bool,
    crop_start: Option<(f32, f32)>,
    crop_rect: Option<[f32; 4]>,
    drag: Option<((f32, f32), (f32, f32))>,
    notice: Option<(String, Instant)>,
    cursor: (f32, f32),
    started: Instant,
    last_tick: Instant,
    shown_at: Instant,
    help: bool,
    info: bool,
    fullscreen: bool,
    last_click: Option<Instant>,
    open_button: [f32; 4],
    open_hover: bool,
    drop_hover: bool,
    visible: bool,
    playing: bool,
    slide_at: Option<Instant>,
    nav_prev: [f32; 4],
    nav_next: [f32; 4],
    menu: Option<ContextMenu>,
    settings_open: bool,
    settings: Settings,
    settings_panel: [f32; 4],
    settings_minus: [f32; 4],
    settings_plus: [f32; 4],
    settings_toggle: [f32; 4],
    settings_close: [f32; 4],
    prev_key: Option<u64>,
}

impl App {
    /// Build the viewer with a ready list of image files.
    pub fn new(images: Vec<PathBuf>, proxy: EventLoopProxy<UserEvent>) -> Result<Self> {
        // A single file from the command line or Explorer: load its folder, so
        // the arrow keys can move between the photos that sit next to it.
        let mut images = images;
        let mut index = 0usize;
        if images.len() == 1 {
            if let Some(single) = images.first().cloned() {
                let mut group = scanner::siblings(&single);
                if !group.contains(&single) {
                    group.push(single.clone());
                }
                index = group.iter().position(|path| *path == single).unwrap_or(0);
                images = group;
            }
        }
        let wanted = Arc::new(AtomicI64::new(index as i64));
        let loader = Loader::spawn(proxy, Arc::clone(&wanted));
        let settings = Settings::load();
        let now = Instant::now();
        Ok(Self {
            images,
            index,
            scene: Scene::default(),
            size: (1280.0, 800.0),
            window: None,
            renderer: None,
            font: None,
            font_scale: 1.0,
            cpu: LruCache::new(CPU_BUDGET),
            metas: HashMap::new(),
            pending: HashSet::new(),
            failed: HashMap::new(),
            keep: Vec::new(),
            loader,
            wanted,
            zoom: 1.0,
            target_zoom: 1.0,
            pan: (0.0, 0.0),
            target_pan: (0.0, 0.0),
            rect: [0.0; 4],
            image_rect: [0.0; 4],
            crop_mode: false,
            crop_start: None,
            crop_rect: None,
            drag: None,
            notice: None,
            cursor: (0.0, 0.0),
            started: now,
            last_tick: now,
            shown_at: now,
            help: false,
            info: false,
            fullscreen: false,
            last_click: None,
            open_button: [0.0; 4],
            open_hover: false,
            drop_hover: false,
            visible: false,
            playing: false,
            slide_at: None,
            nav_prev: [0.0; 4],
            nav_next: [0.0; 4],
            menu: None,
            settings_open: false,
            settings,
            settings_panel: [0.0; 4],
            settings_minus: [0.0; 4],
            settings_plus: [0.0; 4],
            settings_toggle: [0.0; 4],
            settings_close: [0.0; 4],
            prev_key: None,
        })
    }

    fn current_key(&self) -> u64 {
        self.index as u64
    }

    fn set_notice(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now()));
    }

    fn notice_text(&self) -> Option<&str> {
        match &self.notice {
            Some((text, at)) if at.elapsed().as_secs() < 6 => Some(text.as_str()),
            _ => None,
        }
    }

    fn has_gpu(&self, key: u64) -> bool {
        self.renderer
            .as_ref()
            .map(|renderer| renderer.has_image(key))
            .unwrap_or(false)
    }

    fn ensure(&mut self, index: usize) {
        let key = index as u64;
        if self.has_gpu(key) || self.pending.contains(&key) || self.failed.contains_key(&key) {
            return;
        }
        // The pixels may still sit in the CPU cache: upload again, no decode.
        if self.cpu.peek(&key).is_some() {
            if let Some(renderer) = self.renderer.as_mut() {
                if let Some(pixels) = self.cpu.peek(&key) {
                    if let Err(error) = renderer.upload(key, pixels, &[]) {
                        self.failed.insert(key, error.user_message());
                    }
                }
            }
            return;
        }
        let Some(path) = self.images.get(index) else {
            return;
        };
        let side = self
            .renderer
            .as_ref()
            .map(Renderer::max_texture_side)
            .unwrap_or(DETAIL_SIDE);
        let limits = DecodeLimits::default().with_max_side(DETAIL_SIDE.min(side));
        let job = LoadJob {
            key,
            path: path.clone(),
            limits,
        };
        self.loader.submit(job);
        self.pending.insert(key);
    }

    fn reset_view(&mut self) {
        self.zoom = 1.0;
        self.target_zoom = 1.0;
        self.pan = (0.0, 0.0);
        self.target_pan = (0.0, 0.0);
    }

    fn show(&mut self, index: usize) {
        if self.images.is_empty() {
            return;
        }
        let previous = self.index;
        let previous_key = self.current_key();
        let had_previous = self.has_gpu(previous_key) && self.metas.contains_key(&previous_key);
        self.index = index.min(self.images.len() - 1);
        // Cross-fade from the old photo to the new one.
        self.prev_key = if self.index != previous
            && had_previous
            && self.settings.transitions
            && !self.failed.contains_key(&(self.index as u64))
        {
            Some(previous_key)
        } else {
            None
        };
        self.wanted.store(self.index as i64, Ordering::Relaxed);
        if self.playing {
            self.slide_at =
                Some(Instant::now() + Duration::from_secs_f32(self.settings.slide_seconds));
        }
        // Try again on a photo that failed before, in case the file changed.
        self.failed.remove(&(self.index as u64));
        self.reset_view();
        self.cancel_crop();
        self.shown_at = Instant::now();
        self.last_click = None;
        self.update_title();
    }

    /// Window title: the current file name, or the plain app name.
    fn update_title(&self) {
        let Some(window) = &self.window else {
            return;
        };
        let title = self
            .images
            .get(self.index)
            .map(|path| {
                let name = path
                    .file_name()
                    .map(|value| value.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                format!("{name} - PicToRest")
            })
            .unwrap_or_else(|| "PicToRest".to_owned());
        window.set_title(&title);
    }

    fn step(&mut self, delta: isize) {
        if self.images.is_empty() {
            return;
        }
        let len = self.images.len() as isize;
        let next = (self.index as isize + delta).rem_euclid(len) as usize;
        self.show(next);
    }

    fn open_dropped(&mut self, path: PathBuf) {
        if path.is_dir() {
            let cancel = AtomicBool::new(false);
            let mut files = scanner::collect_files(std::slice::from_ref(&path), &cancel);
            files.sort();
            if files.is_empty() {
                self.set_notice("Esa carpeta no tiene fotos");
                return;
            }
            let start = self.images.len();
            for file in files {
                if !self.images.contains(&file) {
                    self.images.push(file);
                }
            }
            self.show(start);
            return;
        }
        // A known extension or real image bytes both count.
        let supported =
            is_supported_extension(&path) || decoder::detect_format(&path) != FormatKind::Unknown;
        if !supported {
            self.set_notice("Ese archivo no parece una imagen");
            return;
        }
        self.add_opened(vec![path]);
    }

    /// Add opened files. One file also brings the photos of its folder, so the
    /// arrows work right away; several files are added as they are.
    fn add_opened(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        if paths.len() > 1 {
            let start = self.images.len();
            for path in paths {
                if !self.images.contains(&path) {
                    self.images.push(path);
                }
            }
            if self.images.len() > start {
                self.show(start);
            }
            return;
        }
        let Some(path) = paths.into_iter().next() else {
            return;
        };
        if let Some(position) = self.images.iter().position(|known| *known == path) {
            self.show(position);
            return;
        }
        let mut group = scanner::siblings(&path);
        if !group.contains(&path) {
            group.push(path.clone());
        }
        for file in group {
            if !self.images.contains(&file) {
                self.images.push(file);
            }
        }
        if let Some(position) = self.images.iter().position(|known| *known == path) {
            self.show(position);
        }
    }

    fn animate(&mut self) -> bool {
        let mut moving = false;
        let zoom = self.target_zoom - self.zoom;
        if zoom.abs() > 0.0015 {
            self.zoom += zoom * 0.30;
            moving = true;
        } else {
            self.zoom = self.target_zoom;
        }
        let dx = self.target_pan.0 - self.pan.0;
        let dy = self.target_pan.1 - self.pan.1;
        if dx.abs() > 0.4 || dy.abs() > 0.4 {
            self.pan.0 += dx * 0.35;
            self.pan.1 += dy * 0.35;
            moving = true;
        } else {
            self.pan = self.target_pan;
        }
        if self.prev_key.is_some()
            && !self.fade_active()
            && (self.has_gpu(self.current_key()) || self.failed.contains_key(&self.current_key()))
        {
            self.prev_key = None;
        }
        moving
    }

    fn fade_active(&self) -> bool {
        self.settings.transitions && self.shown_at.elapsed().as_secs_f32() < FADE
    }

    /// Eased fade-in progress from 0 to 1.
    fn fade_progress(&self) -> f32 {
        if !self.settings.transitions {
            return 1.0;
        }
        let t = (self.shown_at.elapsed().as_secs_f32() / FADE).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    fn opacity(&self) -> f32 {
        self.fade_progress()
    }

    fn handle_loaded(
        &mut self,
        key: u64,
        result: std::result::Result<(DecodedImage, Vec<DecodedImage>, PhotoMeta), String>,
    ) {
        self.pending.remove(&key);
        match result {
            Ok((image, mips, meta)) => {
                self.metas.insert(key, meta);
                let weight = image.byte_len();
                let _ = self.cpu.insert(key, image, weight);
                let current_key = self.current_key();
                let current = key == current_key;
                let nearby = (key as i64 - current_key as i64).abs() <= 1;
                if let Some(renderer) = self.renderer.as_mut() {
                    // A big photo can use the whole budget. Do not push a
                    // neighbour over it: it would be evicted and uploaded
                    // again on every frame.
                    let needed = weight.saturating_add(weight / 3);
                    let room =
                        renderer.used_bytes().saturating_add(needed) <= renderer::gpu_budget();
                    if current || (nearby && room) {
                        if let Some(pixels) = self.cpu.peek(&key) {
                            if let Err(error) = renderer.upload(key, pixels, &mips) {
                                self.failed.insert(key, error.user_message());
                            }
                        }
                    }
                }
                if key == self.current_key() {
                    self.shown_at = Instant::now();
                }
            }
            Err(message) => {
                self.failed.insert(key, message);
            }
        }
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    fn handle_key(&mut self, event_loop: &ActiveEventLoop, key: &Key) {
        if self.settings_open {
            if let Key::Named(NamedKey::Escape) = key {
                self.settings_open = false;
            }
            return;
        }
        if self.menu.is_some() {
            match key {
                Key::Named(NamedKey::Escape) => {
                    self.menu = None;
                    self.set_cursor_icon(CursorIcon::Default);
                }
                Key::Named(NamedKey::Enter) => {
                    let action = self.menu.as_ref().and_then(|menu| {
                        menu.hover
                            .and_then(|index| menu.items.get(index))
                            .filter(|item| item.enabled)
                            .or_else(|| menu.items.iter().find(|item| item.enabled))
                            .map(|item| item.action)
                    });
                    if let Some(action) = action {
                        self.menu = None;
                        self.run_action(event_loop, action);
                    }
                }
                Key::Named(NamedKey::ArrowDown) => self.move_menu_hover(1),
                Key::Named(NamedKey::ArrowUp) => self.move_menu_hover(-1),
                _ => {}
            }
            return;
        }
        if let Key::Named(named) = key {
            match named {
                NamedKey::Escape => {
                    if self.crop_mode {
                        self.cancel_crop();
                    } else if self.help || self.info {
                        self.help = false;
                        self.info = false;
                    } else if self.playing {
                        self.toggle_playback();
                    } else if self.fullscreen {
                        self.toggle_fullscreen();
                    } else {
                        event_loop.exit();
                    }
                }
                NamedKey::ArrowLeft
                | NamedKey::ArrowUp
                | NamedKey::PageUp
                | NamedKey::Backspace => self.step(-1),
                NamedKey::ArrowRight
                | NamedKey::ArrowDown
                | NamedKey::PageDown
                | NamedKey::Space => self.step(1),
                NamedKey::Enter if self.crop_mode => self.export_crop(),
                NamedKey::Enter if self.images.is_empty() => self.open_dialog(),
                NamedKey::Delete if !self.images.is_empty() => self.delete_current(),
                NamedKey::Home => self.show(0),
                NamedKey::End => {
                    let last = self.images.len().saturating_sub(1);
                    self.show(last);
                }
                NamedKey::F1 => self.help = !self.help,
                NamedKey::F11 => self.toggle_fullscreen(),
                _ => {}
            }
            return;
        }
        let Key::Character(chars) = key else {
            return;
        };
        let first = chars.chars().next().unwrap_or('\0').to_ascii_lowercase();
        match first {
            'q' => event_loop.exit(),
            'o' => self.open_dialog(),
            ' ' if self.images.is_empty() => self.open_dialog(),
            'c' if !self.images.is_empty() => self.toggle_crop(),
            '2' => {
                let center = (self.size.0 * 0.5, self.size.1 * 0.5);
                self.zoom_to(center, 200.0);
            }
            'h' => self.help = !self.help,
            'i' => self.info = !self.info,
            'p' if !self.images.is_empty() => self.toggle_playback(),
            'f' if !self.crop_mode => {
                self.target_zoom = 1.0;
                self.target_pan = (0.0, 0.0);
            }
            '+' | '=' => {
                let anchor = self.cursor;
                self.zoom_at(anchor, 1.25);
            }
            '-' => {
                let anchor = self.cursor;
                self.zoom_at(anchor, 0.8);
            }
            '1' => {
                let center = (self.size.0 * 0.5, self.size.1 * 0.5);
                self.zoom_to(center, 100.0);
            }
            _ => {}
        }
    }

    /// Rebuild the glyph atlas when Windows changes the display scale.
    fn rebuild_text(&mut self, scale: f32) {
        let scale = scale.clamp(1.0, 2.5);
        if (scale - self.font_scale).abs() < 0.01 {
            return;
        }
        let font = Arc::new(text::Font::build(15.0 * scale));
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.set_font(&font);
        }
        self.font = Some(font);
        self.font_scale = scale;
    }

    fn set_cursor_icon(&self, icon: CursorIcon) {
        if let Some(window) = &self.window {
            window.set_cursor(icon);
        }
    }

    /// Leave crop mode and forget the selection.
    fn cancel_crop(&mut self) {
        if !self.crop_mode && self.crop_rect.is_none() && self.crop_start.is_none() {
            return;
        }
        self.crop_mode = false;
        self.crop_rect = None;
        self.crop_start = None;
        self.set_cursor_icon(CursorIcon::Default);
    }

    fn toggle_crop(&mut self) {
        self.crop_mode = !self.crop_mode;
        self.crop_rect = None;
        self.crop_start = None;
        self.set_cursor_icon(if self.crop_mode {
            CursorIcon::Crosshair
        } else {
            CursorIcon::Default
        });
        if self.crop_mode {
            self.set_notice("Arrastra para recortar   Enter guarda una copia   Esc cancela");
        }
    }

    /// Save the selected region as a new file. The original is untouched.
    fn export_crop(&mut self) {
        let Some(rect) = self.crop_rect else {
            self.set_notice("Arrastra sobre la foto para elegir el recorte");
            return;
        };
        let key = self.current_key();
        let Some(path) = self.images.get(self.index).cloned() else {
            return;
        };
        let view = self.image_rect;
        if view[2] <= 1.0 || view[3] <= 1.0 {
            return;
        }
        let Some(source) = self.cpu.peek(&key) else {
            self.set_notice("La foto aún se está cargando");
            return;
        };
        let (src_w, src_h) = (source.width as f32, source.height as f32);
        let fx = |value: f32| ((value - view[0]) / view[2]).clamp(0.0, 1.0);
        let fy = |value: f32| ((value - view[1]) / view[3]).clamp(0.0, 1.0);
        let left = (fx(rect[0]) * src_w).round() as u32;
        let top = (fy(rect[1]) * src_h).round() as u32;
        let right = (fx(rect[0] + rect[2]) * src_w).round() as u32;
        let bottom = (fy(rect[1] + rect[3]) * src_h).round() as u32;
        let crop_w = right.saturating_sub(left);
        let crop_h = bottom.saturating_sub(top);
        if crop_w < 4 || crop_h < 4 {
            self.set_notice("El recorte es demasiado pequeño; arrastra más");
            return;
        }
        let stem = path
            .file_stem()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_else(|| "foto".to_owned());
        let Some(target) = rfd::FileDialog::new()
            .set_title("Guardar recorte")
            .set_file_name(format!("{stem}-recorte.png"))
            .add_filter("PNG", &["png"])
            .add_filter("JPEG", &["jpg", "jpeg"])
            .save_file()
        else {
            return;
        };
        // Copy only the selected rows, never the whole photo.
        let buffer = match decoder::crop_region(source, left, top, crop_w, crop_h) {
            Some(buffer) => buffer,
            None => {
                self.set_notice("No se pudo preparar el recorte");
                return;
            }
        };
        // A name without extension must still save as a real PNG.
        let target = match target.extension() {
            Some(_) => target,
            None => target.with_extension("png"),
        };
        let extension = target
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("png")
            .to_ascii_lowercase();
        let dynamic = if extension == "jpg" || extension == "jpeg" {
            image::DynamicImage::ImageRgb8(image::DynamicImage::ImageRgba8(buffer).to_rgb8())
        } else {
            image::DynamicImage::ImageRgba8(buffer)
        };
        match dynamic.save(&target) {
            Ok(()) => {
                self.crop_mode = false;
                self.crop_rect = None;
                self.set_cursor_icon(CursorIcon::Default);
                self.set_notice(format!("Recorte guardado en {}", target.display()));
            }
            Err(error) => self.set_notice(format!("No se pudo guardar el recorte: {error}")),
        }
    }

    /// Ask first, then move the current photo to the Recycle Bin.
    fn delete_current(&mut self) {
        let Some(path) = self.images.get(self.index).cloned() else {
            return;
        };
        let name = path
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let answer = rfd::MessageDialog::new()
            .set_title("Mover a la papelera")
            .set_description(format!("¿Mover \"{name}\" a la papelera?"))
            .set_buttons(rfd::MessageButtons::YesNo)
            .set_level(rfd::MessageLevel::Warning)
            .show();
        if answer != rfd::MessageDialogResult::Yes {
            return;
        }
        match trash::delete(&path) {
            Ok(()) => {
                self.images.remove(self.index);
                self.reset_caches();
                if self.images.is_empty() {
                    self.index = 0;
                    self.cancel_crop();
                    self.wanted.store(0, Ordering::Relaxed);
                    self.update_title();
                } else {
                    let next = self.index.min(self.images.len() - 1);
                    self.show(next);
                }
                self.set_notice(format!("{name} está en la papelera"));
            }
            Err(error) => self.set_notice(error.user_message()),
        }
    }

    /// Index keys shifted, so drop every decoded and uploaded photo.
    fn reset_caches(&mut self) {
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.clear_images();
        }
        let _ = self.cpu.clear();
        self.metas.clear();
        self.pending.clear();
        self.failed.clear();
        self.keep.clear();
        self.prev_key = None;
    }

    /// Play or pause the slideshow. Needs more than one photo.
    fn toggle_playback(&mut self) {
        if self.images.len() < 2 {
            self.set_notice("Abre una carpeta con varias fotos para la presentación");
            return;
        }
        self.playing = !self.playing;
        self.slide_at = if self.playing {
            Some(Instant::now() + Duration::from_secs_f32(self.settings.slide_seconds))
        } else {
            None
        };
        if self.playing {
            self.set_notice("Presentación activada   P para pausar");
        } else {
            self.set_notice("Presentación en pausa");
        }
    }

    fn toggle_fullscreen(&mut self) {
        let Some(window) = self.window.as_ref() else {
            return;
        };
        self.fullscreen = !self.fullscreen;
        if self.fullscreen {
            window.set_fullscreen(Some(Fullscreen::Borderless(None)));
        } else {
            window.set_fullscreen(None);
        }
    }

    fn zoom_at(&mut self, anchor: (f32, f32), factor: f32) {
        // Zooming would move the photo under the crop selection.
        if self.crop_mode {
            return;
        }
        let old = self.target_zoom.max(0.0001);
        let new = clamp_zoom(old * factor);
        if (new - old).abs() < 1e-4 {
            return;
        }
        let area = self.image_area();
        let center = (area[0] + area[2] * 0.5, area[1] + area[3] * 0.5);
        let rel = (
            anchor.0 - center.0 - self.target_pan.0,
            anchor.1 - center.1 - self.target_pan.1,
        );
        let ratio = new / old;
        self.target_pan.0 -= rel.0 * (ratio - 1.0);
        self.target_pan.1 -= rel.1 * (ratio - 1.0);
        self.target_zoom = new;
        if new <= 1.0001 {
            self.target_pan = (0.0, 0.0);
        }
    }

    fn zoom_to(&mut self, anchor: (f32, f32), percent: f32) {
        let area = self.image_area();
        let Some((src_w, src_h)) = self
            .metas
            .get(&self.current_key())
            .map(|meta| (meta.width as f32, meta.height as f32))
        else {
            return;
        };
        let (fit_w, _) = fit_size(src_w, src_h, area[2], area[3]);
        if src_w <= 0.0 || fit_w <= 0.0 {
            return;
        }
        let scale = fit_w / src_w;
        let wanted = (percent / 100.0) / scale;
        let factor = wanted / self.target_zoom.max(0.0001);
        self.zoom_at(anchor, factor);
    }

    fn image_area(&self) -> [f32; 4] {
        let (width, height) = self.size;
        [
            MARGIN,
            MARGIN,
            (width - MARGIN * 2.0).max(1.0),
            (height - MARGIN * 2.0 - FOOTER).max(1.0),
        ]
    }

    fn draw(&mut self) {
        let Some(renderer) = self.renderer.as_ref() else {
            return;
        };
        let Some(font) = self.font.clone() else {
            return;
        };
        let (width, height) = renderer.surface_size();
        self.size = (width as f32, height as f32);
        let mut scene = std::mem::take(&mut self.scene);
        scene.begin();
        scene.clear = theme::BG;
        self.keep.clear();

        let mut painter = Painter::new(&mut scene, self.size.0, self.size.1, &font);
        if self.images.is_empty() {
            self.draw_empty(&mut painter);
        } else {
            let key = self.current_key();
            self.ensure(self.index);
            // Two photos must fit in the GPU budget, or the neighbour would be
            // evicted and uploaded again on every frame.
            let current_bytes = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.image_bytes(key))
                .unwrap_or(0);
            let prefetch = current_bytes.saturating_mul(2) <= renderer::gpu_budget();
            self.keep.push(key);
            if prefetch {
                if self.index > 0 {
                    self.ensure(self.index - 1);
                    self.keep.push((self.index - 1) as u64);
                }
                if self.index + 1 < self.images.len() {
                    self.ensure(self.index + 1);
                    self.keep.push((self.index + 1) as u64);
                }
            }

            let area = self.image_area();
            let source = self
                .metas
                .get(&key)
                .map(|meta| (meta.width as f32, meta.height as f32));
            let ready = source.is_some() && self.has_gpu(key);
            // Draw the previous photo below while the new one fades in.
            if let Some(previous) = self.prev_key {
                let previous_ready = self
                    .metas
                    .get(&previous)
                    .map(|meta| (meta.width as f32, meta.height as f32))
                    .filter(|_| self.has_gpu(previous));
                if let Some((prev_w, prev_h)) = previous_ready {
                    let opacity = if ready {
                        1.0 - self.fade_progress()
                    } else {
                        1.0
                    };
                    if opacity > 0.0 {
                        self.keep.push(previous);
                        self.place_under(&mut painter, area, prev_w, prev_h, previous, opacity);
                    }
                }
            }
            let mut placed = false;
            if let Some((src_w, src_h)) = source {
                if self.has_gpu(key) {
                    placed = self.place_image(&mut painter, area, src_w, src_h, key);
                }
            }

            if !placed {
                let line = painter.line_height();
                self.draw_status_text(&mut painter, key);
                if self.failed.contains_key(&key) {
                    let hint = "Pulsa una flecha para cambiar de foto";
                    let hint_w = painter.text_width(hint);
                    painter.text(
                        (self.size.0 - hint_w) * 0.5,
                        self.size.1 * 0.5 + line * 0.8,
                        theme::TEXT_DIM,
                        hint,
                    );
                }
            }

            if self.crop_mode {
                self.draw_crop(&mut painter);
            } else if !self.help {
                self.draw_nav(&mut painter);
            }
            self.draw_footer(&mut painter);
            if self.info {
                self.draw_info(&mut painter);
            }
        }
        self.draw_toast(&mut painter);
        if self.drop_hover {
            self.draw_drop_hint(&mut painter);
        }
        if self.help {
            self.draw_help(&mut painter);
        }
        if self.settings_open {
            self.draw_settings(&mut painter);
        }
        self.draw_menu(&mut painter);

        self.scene = scene;
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.trim(&self.keep, renderer::gpu_budget());
            let outcome = renderer.render(&self.scene);
            if let Err(error) = outcome {
                let text = format!("Fallo de dibujo: {error}");
                self.set_notice(text);
            }
        }
    }

    /// Centred loading text or decode error, with the file name.
    fn draw_status_text(&mut self, painter: &mut Painter, key: u64) {
        let name = self
            .images
            .get(self.index)
            .and_then(|path| {
                path.file_name()
                    .map(|value| value.to_string_lossy().into_owned())
            })
            .unwrap_or_default();
        let text = match self.failed.get(&key) {
            Some(error) => format!("No se pudo abrir {name}: {error}"),
            None => {
                let phase = (self.started.elapsed().as_millis() / 280 % 4) as usize;
                let dots = ".".repeat(phase);
                format!("Abriendo {name}{dots}")
            }
        };
        let width = painter.text_width(&text);
        painter.text(
            (self.size.0 - width) * 0.5,
            self.size.1 * 0.5 - painter.line_height() * 0.5,
            theme::TEXT_DIM,
            &text,
        );
    }

    /// Dim the photo outside the selection and mark its border.
    fn draw_crop(&mut self, painter: &mut Painter) {
        let image = self.image_rect;
        if image[2] <= 1.0 || image[3] <= 1.0 {
            return;
        }
        let Some(rect) = self.crop_rect else {
            let hint = "Arrastra para recortar";
            let width = painter.text_width(hint);
            painter.text(
                (self.size.0 - width) * 0.5,
                self.size.1 - FOOTER - painter.line_height() - 22.0,
                theme::TEXT_DIM,
                hint,
            );
            return;
        };
        let [x, y, w, h] = rect;
        let shade = [0.0, 0.0, 0.0, 0.55];
        painter.quad(image[0], image[1], image[2], (y - image[1]).max(0.0), shade);
        painter.quad(
            image[0],
            y + h,
            image[2],
            (image[1] + image[3] - y - h).max(0.0),
            shade,
        );
        painter.quad(image[0], y, (x - image[0]).max(0.0), h, shade);
        painter.quad(x + w, y, (image[0] + image[2] - x - w).max(0.0), h, shade);
        let edge = 2.0;
        painter.quad(x, y, w, edge, theme::ACCENT);
        painter.quad(x, y + h - edge, w, edge, theme::ACCENT);
        painter.quad(x, y, edge, h, theme::ACCENT);
        painter.quad(x + w - edge, y, edge, h, theme::ACCENT);
        let hint = "Enter guarda una copia   Esc cancela";
        let width = painter.text_width(hint);
        painter.text(
            (self.size.0 - width) * 0.5,
            self.size.1 - FOOTER - painter.line_height() - 22.0,
            theme::TEXT,
            hint,
        );
    }

    /// Round previous and next buttons, shown when more than one photo is open.
    fn draw_nav(&mut self, painter: &mut Painter) {
        self.nav_prev = [0.0; 4];
        self.nav_next = [0.0; 4];
        if self.images.len() < 2 {
            return;
        }
        let area = self.image_area();
        let size = 40.0;
        let y = area[1] + area[3] * 0.5 - size * 0.5;
        let left = [area[0] + 8.0, y, size, size];
        let right = [area[0] + area[2] - size - 8.0, y, size, size];
        for (rect, glyph, previous) in [(left, "<", true), (right, ">", false)] {
            let hover = inside(rect, self.cursor.0, self.cursor.1);
            let fill = if hover {
                theme::PANEL_SOFT
            } else {
                [0.031, 0.033, 0.037, 0.68]
            };
            painter.rounded(rect[0], rect[1], rect[2], rect[3], size * 0.5, fill);
            let glyph_w = painter.text_width(glyph);
            painter.text(
                rect[0] + (size - glyph_w) * 0.5,
                rect[1] + painter.vertical_padding(size),
                if hover { theme::TEXT } else { theme::TEXT_DIM },
                glyph,
            );
            if previous {
                self.nav_prev = rect;
            } else {
                self.nav_next = rect;
            }
        }
    }

    /// Short message near the bottom, visible with or without photos.
    fn draw_toast(&mut self, painter: &mut Painter) {
        let Some(text) = self.notice_text().map(|value| value.to_owned()) else {
            return;
        };
        let line = painter.line_height();
        let width = painter.text_width(&text) + 36.0;
        let height = line + 20.0;
        let x = (self.size.0 - width) * 0.5;
        let bottom = if self.images.is_empty() {
            24.0
        } else {
            FOOTER + 18.0
        };
        let y = self.size.1 - height - bottom;
        painter.panel(x, y, width, height);
        painter.text(x + 18.0, y + 10.0, theme::TEXT, &text);
    }

    /// Accent border and label while a file is dragged over the window.
    fn draw_drop_hint(&mut self, painter: &mut Painter) {
        let width = self.size.0;
        let height = self.size.1;
        let edge = 3.0;
        painter.quad(0.0, 0.0, width, edge, theme::ACCENT);
        painter.quad(0.0, height - edge, width, edge, theme::ACCENT);
        painter.quad(0.0, 0.0, edge, height, theme::ACCENT);
        painter.quad(width - edge, 0.0, edge, height, theme::ACCENT);
        let label = "Suelta para abrir";
        let label_w = painter.text_width(label);
        let box_w = label_w + 40.0;
        let box_h = painter.line_height() + 22.0;
        let x = (width - box_w) * 0.5;
        let y = (height - box_h) * 0.5;
        painter.panel(x, y, box_w, box_h);
        painter.text(
            x + 20.0,
            y + painter.vertical_padding(box_h),
            theme::TEXT,
            label,
        );
    }

    /// Empty state: a short hint and one round "Abrir" button.
    fn draw_empty(&mut self, painter: &mut Painter) {
        let width = self.size.0;
        let height = self.size.1;
        let line = painter.line_height();
        let brand = "PicToRest";
        let brand_w = painter.text_width(brand);
        let top = height * 0.40;
        painter.text(
            (width - brand_w) * 0.5,
            top - line * 1.9,
            theme::TEXT,
            brand,
        );
        let title = "Arrastra una foto aquí";
        let title_w = painter.text_width(title);
        painter.text((width - title_w) * 0.5, top, theme::TEXT_DIM, title);
        let button_w = 136.0;
        let button_h = 44.0;
        let x = (width - button_w) * 0.5;
        let y = top + line + 24.0;
        if self.open_hover {
            painter.rounded(
                x - 1.0,
                y - 1.0,
                button_w + 2.0,
                button_h + 2.0,
                RADIUS + 1.0,
                theme::ACCENT,
            );
            painter.rounded(x, y, button_w, button_h, RADIUS, theme::PANEL_SOFT);
        } else {
            painter.panel(x, y, button_w, button_h);
        }
        let label = "Abrir";
        let label_w = painter.text_width(label);
        painter.text(
            x + (button_w - label_w) * 0.5,
            y + painter.vertical_padding(button_h),
            theme::ACCENT,
            label,
        );
        self.open_button = [x, y, button_w, button_h];
        let hint = "o pulsa O   también puedes soltar una carpeta";
        let hint_w = painter.text_width(hint);
        painter.text(
            (width - hint_w) * 0.5,
            y + button_h + 18.0,
            theme::TEXT_DIM,
            hint,
        );
    }

    /// Native file picker. Several files are added to the list.
    fn open_dialog(&mut self) {
        let Some(files) = rfd::FileDialog::new()
            .set_title("Abrir foto")
            .add_filter("Imágenes", SUPPORTED_EXTENSIONS)
            .pick_files()
        else {
            return;
        };
        self.add_opened(files);
    }

    /// Draw a photo centred to fit the area with a fixed opacity.
    fn place_under(
        &self,
        painter: &mut Painter,
        area: [f32; 4],
        src_w: f32,
        src_h: f32,
        key: u64,
        opacity: f32,
    ) {
        let (fit_w, fit_h) = fit_size(src_w, src_h, area[2], area[3]);
        if fit_w <= 1.0 || fit_h <= 1.0 {
            return;
        }
        let x = area[0] + (area[2] - fit_w) * 0.5;
        let y = area[1] + (area[3] - fit_h) * 0.5;
        painter.image(ImageDraw {
            key,
            rect: ndc_rect(x, y, fit_w, fit_h, self.size.0, self.size.1),
            uv_rect: [0.0, 0.0, 1.0, 1.0],
            crop: [0.0, 0.0, 1.0, 1.0],
            recipe: EditRecipe::default(),
            opacity: opacity.clamp(0.0, 1.0),
        });
    }

    fn place_image(
        &mut self,
        painter: &mut Painter,
        area: [f32; 4],
        src_w: f32,
        src_h: f32,
        key: u64,
    ) -> bool {
        let (fit_w, fit_h) = fit_size(src_w, src_h, area[2], area[3]);
        let zoom = self.zoom;
        let draw_w = fit_w * zoom;
        let draw_h = fit_h * zoom;
        if draw_w <= 1.0 || draw_h <= 1.0 {
            return false;
        }
        // Soft limit: a third of the photo always stays inside the window.
        let max_pan_x = pan_limit(draw_w, area[2]);
        let max_pan_y = pan_limit(draw_h, area[3]);
        self.pan.0 = self.pan.0.clamp(-max_pan_x, max_pan_x);
        self.pan.1 = self.pan.1.clamp(-max_pan_y, max_pan_y);
        // Clamp the target against the target zoom, not the current frame,
        // so the picture does not drift while the zoom animates.
        let target_w = fit_w * self.target_zoom;
        let target_h = fit_h * self.target_zoom;
        let max_target_x = pan_limit(target_w, area[2]);
        let max_target_y = pan_limit(target_h, area[3]);
        self.target_pan.0 = self.target_pan.0.clamp(-max_target_x, max_target_x);
        self.target_pan.1 = self.target_pan.1.clamp(-max_target_y, max_target_y);
        let cx = area[0] + area[2] * 0.5 + self.pan.0;
        let cy = area[1] + area[3] * 0.5 + self.pan.1;
        let rect = [
            cx - draw_w * 0.5,
            cy - draw_h * 0.5,
            cx + draw_w * 0.5,
            cy + draw_h * 0.5,
        ];
        self.rect = rect;
        self.image_rect = [rect[0], rect[1], draw_w, draw_h];
        painter.quad(
            rect[0] + 5.0,
            rect[1] + 16.0,
            draw_w,
            draw_h,
            [0.0, 0.0, 0.0, 0.28],
        );
        painter.quad(
            rect[0] + 1.0,
            rect[1] + 6.0,
            draw_w,
            draw_h,
            [0.0, 0.0, 0.0, 0.34],
        );
        painter.image(ImageDraw {
            key,
            rect: ndc_rect(rect[0], rect[1], draw_w, draw_h, self.size.0, self.size.1),
            uv_rect: [0.0, 0.0, 1.0, 1.0],
            crop: [0.0, 0.0, 1.0, 1.0],
            recipe: EditRecipe::default(),
            opacity: self.opacity(),
        });
        true
    }

    fn draw_footer(&mut self, painter: &mut Painter) {
        let height = self.size.1;
        let top = height - FOOTER;
        painter.quad(0.0, top, self.size.0, FOOTER, theme::PANEL);
        painter.quad(0.0, top, self.size.0, 1.0, theme::BORDER);
        let padding = painter.vertical_padding(FOOTER);
        let name = self
            .images
            .get(self.index)
            .map(|path| {
                path.file_name()
                    .map(|value| value.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string())
            })
            .unwrap_or_default();
        let label = util::ellipsize(&name, 64);
        painter.text(18.0, top + padding, theme::TEXT, &label);
        // Show zoom against real pixels, not against the fit size.
        let zoom = if (self.zoom - 1.0).abs() > 0.01 {
            let percent = self
                .metas
                .get(&self.current_key())
                .map(|meta| {
                    let area = self.image_area();
                    let (fit_w, _) =
                        fit_size(meta.width as f32, meta.height as f32, area[2], area[3]);
                    if meta.width > 0 {
                        (fit_w / meta.width as f32) * self.zoom * 100.0
                    } else {
                        self.zoom * 100.0
                    }
                })
                .unwrap_or(self.zoom * 100.0);
            format!("   {:.0}%", percent)
        } else {
            String::new()
        };
        // Only show a position when there is another photo to move to.
        let counter = if self.images.len() > 1 {
            let play = if self.playing { "> " } else { "" };
            format!("{play}{} / {}{}", self.index + 1, self.images.len(), zoom)
        } else {
            zoom.trim_start().to_owned()
        };
        if !counter.is_empty() {
            let width = painter.text_width(&counter);
            painter.text(
                self.size.0 - 18.0 - width,
                top + padding,
                theme::TEXT_DIM,
                &counter,
            );
        }
    }

    fn draw_info(&mut self, painter: &mut Painter) {
        let key = self.current_key();
        let Some(meta) = self.metas.get(&key) else {
            return;
        };
        let mut lines: Vec<String> = Vec::new();
        lines.push(format!(
            "{} x {}   {}",
            meta.width,
            meta.height,
            meta.format.label()
        ));
        let mut camera: Vec<String> = Vec::new();
        if let Some(model) = &meta.camera {
            camera.push(model.clone());
        }
        if let Some(focal) = meta.focal_length {
            camera.push(format!("{focal:.0} mm"));
        }
        if let Some(aperture) = meta.aperture {
            camera.push(format!("f/{aperture:.1}"));
        }
        if let Some(shutter) = &meta.shutter {
            camera.push(shutter.clone());
        }
        if let Some(iso) = meta.iso {
            camera.push(format!("ISO {iso}"));
        }
        if !camera.is_empty() {
            lines.push(camera.join("   "));
        }
        if let Some(date) = &meta.taken_at {
            lines.push(date.clone());
        }
        if let Some(lens) = &meta.lens {
            lines.push(util::ellipsize(lens, 54));
        }
        if let Some(path) = self.images.get(self.index) {
            let folder = path
                .parent()
                .map(|parent| parent.display().to_string())
                .unwrap_or_default();
            if let Ok(meta) = std::fs::metadata(path) {
                lines.push(format!(
                    "{}   {}",
                    util::format_bytes(meta.len()),
                    util::ellipsize(&folder, 52)
                ));
            }
        }
        let line_height = painter.line_height();
        let widest = lines
            .iter()
            .map(|line| painter.text_width(line))
            .fold(0.0, f32::max);
        let width = widest + 36.0;
        let height = lines.len() as f32 * line_height + 26.0;
        let x = 26.0;
        let y = self.size.1 - FOOTER - height - 22.0;
        painter.panel(x, y, width.max(300.0), height);
        let mut cursor = y + 13.0;
        for (index, line) in lines.iter().enumerate() {
            let color = if index == 0 {
                theme::TEXT
            } else {
                theme::TEXT_DIM
            };
            painter.text(x + 18.0, cursor, color, line);
            cursor += line_height;
        }
    }

    fn draw_help(&mut self, painter: &mut Painter) {
        let lines = [
            ("Flechas", "foto anterior / siguiente"),
            ("F", "ajustar a la ventana"),
            ("1 / 2", "tamaño real / 200 %"),
            ("Rueda del ratón", "acercar / alejar"),
            ("+ / -", "acercar / alejar"),
            ("Arrastrar", "mover la foto"),
            ("Doble clic", "tamaño real / ajustar"),
            ("I", "datos del archivo"),
            ("O", "abrir una foto"),
            ("C", "recortar y guardar copia"),
            ("P", "presentación"),
            ("Supr", "mover a la papelera"),
            ("Clic derecho", "menú: ubicación, configuración"),
            ("F11", "pantalla completa"),
            ("Esc", "cerrar"),
        ];
        let line_height = painter.line_height();
        let panel_w = 500.0_f32.min(self.size.0 - 80.0);
        let panel_h = line_height + 46.0 + lines.len() as f32 * (line_height + 10.0);
        let x = (self.size.0 - panel_w) * 0.5;
        let y = (self.size.1 - panel_h) * 0.5;
        painter.quad(0.0, 0.0, self.size.0, self.size.1, [0.0, 0.0, 0.0, 0.45]);
        painter.panel(x, y, panel_w, panel_h);
        painter.text(x + 24.0, y + 18.0, theme::TEXT, "PicToRest   Atajos");
        let key_column = x
            + 24.0
            + lines
                .iter()
                .map(|(key, _)| painter.text_width(key))
                .fold(0.0, f32::max)
            + 32.0;
        let mut cursor = y + 18.0 + line_height + 14.0;
        for (key, action) in lines {
            painter.text(x + 24.0, cursor, theme::ACCENT, key);
            painter.text(key_column, cursor, theme::TEXT_DIM, action);
            cursor += line_height + 10.0;
        }
    }

    /// Open the right-click menu at the cursor.
    fn open_menu(&mut self, x: f32, y: f32) {
        let font = self.font.clone();
        let line_height = font.as_ref().map(|font| font.line_height()).unwrap_or(20.0);
        let text_width = |value: &str| {
            font.as_ref()
                .map(|font| font.text_width(value))
                .unwrap_or(0.0)
        };
        let has_image = !self.images.is_empty();
        let entries: [(&'static str, &'static str, MenuAction, bool, bool, bool); 11] = [
            ("Abrir foto…", "O", MenuAction::Open, true, false, false),
            (
                "Abrir ubicación del archivo",
                "",
                MenuAction::OpenLocation,
                has_image,
                false,
                false,
            ),
            (
                "Copiar ruta del archivo",
                "",
                MenuAction::CopyPath,
                has_image,
                false,
                false,
            ),
            (
                "Datos del archivo",
                "I",
                MenuAction::Info,
                has_image,
                false,
                true,
            ),
            (
                if self.crop_mode {
                    "Cancelar recorte"
                } else {
                    "Recortar y guardar copia"
                },
                "C",
                MenuAction::Crop,
                has_image,
                false,
                false,
            ),
            (
                "Presentación",
                "P",
                MenuAction::Slideshow,
                self.images.len() > 1,
                false,
                false,
            ),
            (
                "Pantalla completa",
                "F11",
                MenuAction::Fullscreen,
                true,
                false,
                true,
            ),
            (
                "Configuración",
                "",
                MenuAction::Settings,
                true,
                false,
                false,
            ),
            ("Ayuda", "F1", MenuAction::Help, true, false, false),
            (
                "Mover a la papelera",
                "Supr",
                MenuAction::Delete,
                has_image,
                true,
                true,
            ),
            ("Salir", "Q", MenuAction::Quit, true, false, true),
        ];
        let padding_x = 12.0;
        let padding_y = 6.0;
        let item_height = line_height + 12.0;
        let separator = 9.0;
        let mut width = 236.0f32;
        for (label, shortcut, _, _, _, _) in entries {
            let mut needed = padding_x * 2.0 + text_width(label);
            if !shortcut.is_empty() {
                needed += text_width(shortcut) + 36.0;
            }
            width = width.max(needed);
        }
        let mut height = padding_y * 2.0;
        for (_, _, _, _, _, separator_before) in entries {
            height += item_height;
            if separator_before {
                height += separator;
            }
        }
        let left = x.min(self.size.0 - width - 8.0).max(8.0);
        let top = y.min(self.size.1 - height - 8.0).max(8.0);
        let mut items = Vec::with_capacity(entries.len());
        let mut cursor = top + padding_y;
        for (label, shortcut, action, enabled, danger, separator_before) in entries {
            if separator_before {
                cursor += separator;
            }
            items.push(MenuItem {
                label,
                shortcut,
                action,
                enabled,
                danger,
                separator_before,
                rect: [left + 4.0, cursor, width - 8.0, item_height],
            });
            cursor += item_height;
        }
        self.menu = Some(ContextMenu {
            rect: [left, top, width, height],
            items,
            hover: None,
        });
    }

    /// Run one context menu action.
    fn run_action(&mut self, event_loop: &ActiveEventLoop, action: MenuAction) {
        match action {
            MenuAction::Open => self.open_dialog(),
            MenuAction::OpenLocation => self.open_location(),
            MenuAction::CopyPath => self.copy_path(),
            MenuAction::Info => self.info = !self.info,
            MenuAction::Crop => {
                if self.crop_mode {
                    self.cancel_crop();
                } else {
                    self.toggle_crop();
                }
            }
            MenuAction::Slideshow => self.toggle_playback(),
            MenuAction::Fullscreen => self.toggle_fullscreen(),
            MenuAction::Settings => {
                self.help = false;
                self.settings_open = true;
            }
            MenuAction::Delete => self.delete_current(),
            MenuAction::Help => {
                self.info = false;
                self.help = !self.help;
            }
            MenuAction::Quit => event_loop.exit(),
        }
    }

    /// Show the current photo in File Explorer with the file selected.
    fn open_location(&mut self) {
        let Some(path) = self.images.get(self.index).cloned() else {
            return;
        };
        if let Err(error) = util::reveal_in_folder(&path) {
            self.set_notice(format!("No se pudo abrir la ubicación: {error}"));
        }
    }

    /// Copy the full path of the current photo to the clipboard.
    fn copy_path(&mut self) {
        let Some(path) = self.images.get(self.index).cloned() else {
            return;
        };
        match util::copy_text(&path.display().to_string()) {
            Ok(()) => self.set_notice("Ruta copiada al portapapeles"),
            Err(error) => self.set_notice(format!("No se pudo copiar la ruta: {error}")),
        }
    }

    /// Right-click menu, drawn like the other overlays.
    fn draw_menu(&mut self, painter: &mut Painter) {
        let Some(menu) = self.menu.as_ref() else {
            return;
        };
        let [x, y, w, h] = menu.rect;
        painter.rounded(x + 3.0, y + 12.0, w, h, RADIUS, theme::SHADOW);
        painter.panel(x, y, w, h);
        for (index, item) in menu.items.iter().enumerate() {
            if item.separator_before {
                painter.quad(x + 8.0, item.rect[1] - 4.5, w - 16.0, 1.0, theme::BORDER);
            }
            let hovered = menu.hover == Some(index) && item.enabled;
            if hovered {
                painter.rounded(
                    item.rect[0],
                    item.rect[1],
                    item.rect[2],
                    item.rect[3],
                    6.0,
                    theme::PANEL_SOFT,
                );
            }
            let disabled = [
                theme::TEXT_DIM[0],
                theme::TEXT_DIM[1],
                theme::TEXT_DIM[2],
                0.40,
            ];
            let color = if !item.enabled {
                disabled
            } else if item.danger {
                theme::DANGER
            } else if hovered {
                theme::TEXT
            } else {
                [0.87, 0.89, 0.92, 1.0]
            };
            let text_y = item.rect[1] + painter.vertical_padding(item.rect[3]);
            painter.text(item.rect[0] + 12.0, text_y, color, item.label);
            if !item.shortcut.is_empty() {
                let shortcut_w = painter.text_width(item.shortcut);
                painter.text(
                    x + w - 14.0 - shortcut_w,
                    text_y,
                    if item.enabled {
                        theme::TEXT_DIM
                    } else {
                        disabled
                    },
                    item.shortcut,
                );
            }
        }
    }

    /// Settings overlay: slideshow timing and photo transitions.
    fn draw_settings(&mut self, painter: &mut Painter) {
        let width = 460.0_f32.min(self.size.0 - 60.0);
        let line = painter.line_height();
        let row = line + 22.0;
        let height = 18.0 + line + 16.0 + row * 2.0 + 18.0 + 32.0 + 16.0;
        let x = ((self.size.0 - width) * 0.5).max(20.0);
        let y = ((self.size.1 - height) * 0.5).max(20.0);
        self.settings_panel = [x, y, width, height];
        painter.quad(0.0, 0.0, self.size.0, self.size.1, [0.0, 0.0, 0.0, 0.45]);
        painter.panel(x, y, width, height);
        painter.text(x + 24.0, y + 18.0, theme::TEXT, "Configuración");
        let mut cursor = y + 18.0 + line + 16.0;
        let button_h = 28.0;
        // Row 1: slideshow interval.
        painter.text(
            x + 24.0,
            cursor + painter.vertical_padding(button_h),
            theme::TEXT_DIM,
            "Presentación automática",
        );
        let minus = [x + width - 176.0, cursor, 30.0, button_h];
        let value = [minus[0] + 34.0, cursor, 68.0, button_h];
        let plus = [value[0] + 72.0, cursor, 30.0, button_h];
        for (rect, glyph) in [(minus, "-"), (plus, "+")] {
            let hovered = inside(rect, self.cursor.0, self.cursor.1);
            if hovered {
                painter.rounded(
                    rect[0] - 1.0,
                    rect[1] - 1.0,
                    rect[2] + 2.0,
                    rect[3] + 2.0,
                    7.0,
                    theme::ACCENT,
                );
            }
            painter.rounded(
                rect[0],
                rect[1],
                rect[2],
                rect[3],
                6.0,
                if hovered {
                    theme::PANEL_SOFT
                } else {
                    theme::PANEL
                },
            );
            let glyph_w = painter.text_width(glyph);
            painter.text(
                rect[0] + (rect[2] - glyph_w) * 0.5,
                rect[1] + painter.vertical_padding(rect[3]),
                theme::TEXT,
                glyph,
            );
        }
        self.settings_minus = minus;
        self.settings_plus = plus;
        let seconds = format!("{:.0} s", self.settings.slide_seconds);
        let seconds_w = painter.text_width(&seconds);
        painter.text(
            value[0] + (value[2] - seconds_w) * 0.5,
            value[1] + painter.vertical_padding(value[3]),
            theme::TEXT,
            &seconds,
        );
        // Row 2: smooth transitions.
        cursor += row;
        painter.text(
            x + 24.0,
            cursor + painter.vertical_padding(button_h),
            theme::TEXT_DIM,
            "Transición suave entre fotos",
        );
        let toggle = [x + width - 176.0, cursor, 142.0, button_h];
        let on = self.settings.transitions;
        let hovered = inside(toggle, self.cursor.0, self.cursor.1);
        if hovered {
            painter.rounded(
                toggle[0] - 1.0,
                toggle[1] - 1.0,
                toggle[2] + 2.0,
                toggle[3] + 2.0,
                7.0,
                theme::ACCENT,
            );
        }
        painter.rounded(
            toggle[0],
            toggle[1],
            toggle[2],
            toggle[3],
            6.0,
            if on { theme::ACCENT_DIM } else { theme::PANEL },
        );
        let label = if on { "Activada" } else { "Desactivada" };
        let label_w = painter.text_width(label);
        painter.text(
            toggle[0] + (toggle[2] - label_w) * 0.5,
            toggle[1] + painter.vertical_padding(toggle[3]),
            if on { theme::TEXT } else { theme::TEXT_DIM },
            label,
        );
        self.settings_toggle = toggle;
        // Close button.
        let close = [x + width - 130.0, y + height - 16.0 - 32.0, 106.0, 32.0];
        let hovered = inside(close, self.cursor.0, self.cursor.1);
        if hovered {
            painter.rounded(
                close[0] - 1.0,
                close[1] - 1.0,
                close[2] + 2.0,
                close[3] + 2.0,
                RADIUS + 1.0,
                theme::ACCENT,
            );
        }
        painter.rounded(
            close[0],
            close[1],
            close[2],
            close[3],
            RADIUS,
            if hovered {
                theme::PANEL_SOFT
            } else {
                theme::PANEL
            },
        );
        let close_label = "Cerrar";
        let close_w = painter.text_width(close_label);
        painter.text(
            close[0] + (close[2] - close_w) * 0.5,
            close[1] + painter.vertical_padding(close[3]),
            theme::ACCENT,
            close_label,
        );
        self.settings_close = close;
    }

    /// Move the keyboard highlight through the enabled menu items.
    fn move_menu_hover(&mut self, delta: isize) {
        let Some(menu) = self.menu.as_mut() else {
            return;
        };
        let enabled: Vec<usize> = menu
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| item.enabled)
            .map(|(index, _)| index)
            .collect();
        if enabled.is_empty() {
            return;
        }
        let current = menu
            .hover
            .and_then(|index| enabled.iter().position(|candidate| *candidate == index));
        let next = match current {
            Some(position) => {
                (position as isize + delta).rem_euclid(enabled.len() as isize) as usize
            }
            None if delta >= 0 => 0,
            None => enabled.len() - 1,
        };
        menu.hover = Some(enabled[next]);
        self.set_cursor_icon(CursorIcon::Pointer);
    }

    fn handle_mouse_press(
        &mut self,
        event_loop: &ActiveEventLoop,
        x: f32,
        y: f32,
        button: MouseButton,
    ) {
        if button == MouseButton::Right {
            self.help = false;
            self.settings_open = false;
            self.drag = None;
            self.open_menu(x, y);
            return;
        }
        if button != MouseButton::Left {
            return;
        }
        if let Some(menu) = self.menu.take() {
            if let Some(item) = menu
                .items
                .iter()
                .find(|item| item.enabled && inside(item.rect, x, y))
            {
                self.run_action(event_loop, item.action);
            }
            return;
        }
        if self.settings_open {
            if inside(self.settings_minus, x, y) {
                self.settings.slide_seconds = (self.settings.slide_seconds - 1.0).clamp(1.0, 30.0);
                self.settings.save();
                if self.playing {
                    self.slide_at =
                        Some(Instant::now() + Duration::from_secs_f32(self.settings.slide_seconds));
                }
            } else if inside(self.settings_plus, x, y) {
                self.settings.slide_seconds = (self.settings.slide_seconds + 1.0).clamp(1.0, 30.0);
                self.settings.save();
                if self.playing {
                    self.slide_at =
                        Some(Instant::now() + Duration::from_secs_f32(self.settings.slide_seconds));
                }
            } else if inside(self.settings_toggle, x, y) {
                self.settings.transitions = !self.settings.transitions;
                self.settings.save();
            } else if inside(self.settings_close, x, y) || !inside(self.settings_panel, x, y) {
                self.settings_open = false;
            }
            return;
        }
        if self.images.is_empty() {
            let [bx, by, bw, bh] = self.open_button;
            if x >= bx && x <= bx + bw && y >= by && y <= by + bh {
                self.open_dialog();
            }
            return;
        }
        self.open_hover = false;
        if self.images.len() > 1 && !self.crop_mode && !self.help {
            if inside(self.nav_prev, x, y) {
                self.step(-1);
                return;
            }
            if inside(self.nav_next, x, y) {
                self.step(1);
                return;
            }
        }
        if self.crop_mode {
            self.crop_start = Some((x, y));
            self.crop_rect = None;
            return;
        }
        let now = Instant::now();
        let double = self
            .last_click
            .map(|at| at.elapsed().as_millis() < 350)
            .unwrap_or(false);
        self.last_click = Some(now);
        if double {
            if (self.target_zoom - 1.0).abs() > 0.01 {
                self.target_zoom = 1.0;
                self.target_pan = (0.0, 0.0);
            } else {
                self.zoom_to((x, y), 100.0);
            }
            return;
        }
        // Help covers the photo, so a click there only closes nothing.
        if self.help {
            return;
        }
        // Drag the photo only from the photo area, never from the footer.
        if !inside(self.image_area(), x, y) {
            return;
        }
        // The photo can always be dragged, with or without zoom.
        self.drag = Some(((x, y), self.pan));
        if let Some(window) = &self.window {
            window.set_cursor(CursorIcon::Grabbing);
        }
    }

    fn handle_mouse_move(&mut self, x: f32, y: f32) {
        self.cursor = (x, y);
        if self.menu.is_some() {
            let hover = self.menu.as_ref().and_then(|menu| {
                menu.items
                    .iter()
                    .position(|item| item.enabled && inside(item.rect, x, y))
            });
            if let Some(menu) = self.menu.as_mut() {
                menu.hover = hover;
            }
            self.set_cursor_icon(if hover.is_some() {
                CursorIcon::Pointer
            } else {
                CursorIcon::Default
            });
            return;
        }
        if self.settings_open {
            let over = inside(self.settings_minus, x, y)
                || inside(self.settings_plus, x, y)
                || inside(self.settings_toggle, x, y)
                || inside(self.settings_close, x, y);
            self.set_cursor_icon(if over {
                CursorIcon::Pointer
            } else {
                CursorIcon::Default
            });
            return;
        }
        if self.crop_mode {
            if let Some(start) = self.crop_start {
                let image = self.image_rect;
                let clamp_x = |value: f32| value.clamp(image[0], image[0] + image[2]);
                let clamp_y = |value: f32| value.clamp(image[1], image[1] + image[3]);
                let (sx, sy) = (clamp_x(start.0), clamp_y(start.1));
                let (cx, cy) = (clamp_x(x), clamp_y(y));
                let width = (cx - sx).abs();
                let height = (cy - sy).abs();
                self.crop_rect = if width > 4.0 && height > 4.0 {
                    Some([sx.min(cx), sy.min(cy), width, height])
                } else {
                    None
                };
            }
            return;
        }
        if self.images.is_empty() {
            let [bx, by, bw, bh] = self.open_button;
            let hover = x >= bx && x <= bx + bw && y >= by && y <= by + bh;
            if hover != self.open_hover {
                self.open_hover = hover;
                if let Some(window) = &self.window {
                    window.set_cursor(if hover {
                        CursorIcon::Pointer
                    } else {
                        CursorIcon::Default
                    });
                }
            }
            return;
        }
        if self.drag.is_some() {
            if let Some((start, origin)) = self.drag {
                let target = (origin.0 + (x - start.0), origin.1 + (y - start.1));
                self.pan = target;
                self.target_pan = target;
            }
            return;
        }
        // Only the navigation buttons use a hand cursor.
        let over_nav =
            self.images.len() > 1 && (inside(self.nav_prev, x, y) || inside(self.nav_next, x, y));
        self.set_cursor_icon(if over_nav {
            CursorIcon::Pointer
        } else {
            CursorIcon::Default
        });
    }

    fn handle_wheel(&mut self, delta: MouseScrollDelta) {
        if self.menu.is_some()
            || self.settings_open
            || self.help
            || self.images.is_empty()
            || self.crop_mode
        {
            return;
        }
        // The footer and the side buttons do not zoom the photo.
        if !inside(self.image_area(), self.cursor.0, self.cursor.1) {
            return;
        }
        let amount = match delta {
            MouseScrollDelta::LineDelta(_, y) => y * 40.0,
            MouseScrollDelta::PixelDelta(pos) => pos.y as f32,
        };
        let anchor = self.cursor;
        if amount > 0.0 {
            self.zoom_at(anchor, 1.12);
        } else if amount < 0.0 {
            self.zoom_at(anchor, 1.0 / 1.12);
        }
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title("PicToRest")
            .with_theme(Some(Theme::Dark))
            // Shown after the first frame, so the window never flashes white.
            .with_visible(false)
            .with_inner_size(LogicalSize::new(1280.0, 820.0))
            .with_min_inner_size(LogicalSize::new(480.0, 320.0));
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(error) => {
                eprintln!("cannot create the window: {error}");
                event_loop.exit();
                return;
            }
        };
        // Same icon as the executable, also when run from cargo.
        if let Ok(source) = image::load_from_memory(include_bytes!("../assets/icon-source.png")) {
            let rgba = source.into_rgba8();
            if let Ok(icon) = Icon::from_rgba(rgba.as_raw().clone(), rgba.width(), rgba.height()) {
                window.set_window_icon(Some(icon));
            }
        }
        // One text atlas at the monitor scale, so glyphs stay crisp.
        let scale = window.scale_factor() as f32;
        let scale = scale.clamp(1.0, 2.5);
        let font = Arc::new(text::Font::build(15.0 * scale));
        match Renderer::new(
            Arc::clone(&window),
            event_loop.owned_display_handle(),
            &font,
        ) {
            Ok(renderer) => self.renderer = Some(renderer),
            Err(error) => {
                eprintln!("cannot start the renderer: {error}");
                event_loop.exit();
                return;
            }
        }
        self.font = Some(font);
        self.font_scale = scale;
        self.window = Some(Arc::clone(&window));
        self.update_title();
        // Paint one dark frame before the window appears.
        self.draw();
        window.set_visible(true);
        self.visible = true;
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.resize(size.width, size.height);
                }
                // A selection in screen pixels is not valid after a resize.
                self.crop_start = None;
                self.crop_rect = None;
                self.drag = None;
                self.menu = None;
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::Focused(false) => {
                // Do not keep a drag or selection that the user cannot finish.
                self.drag = None;
                self.crop_start = None;
                self.menu = None;
            }
            WindowEvent::CursorLeft { .. } => {
                self.open_hover = false;
                self.drop_hover = false;
            }
            WindowEvent::RedrawRequested => self.draw(),
            WindowEvent::CursorMoved { position, .. } => {
                self.handle_mouse_move(position.x as f32, position.y as f32);
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if state == ElementState::Pressed {
                    let (x, y) = self.cursor;
                    self.handle_mouse_press(event_loop, x, y, button);
                } else {
                    self.drag = None;
                    self.crop_start = None;
                    if let Some(window) = &self.window {
                        window.set_cursor(if self.crop_mode {
                            CursorIcon::Crosshair
                        } else {
                            CursorIcon::Default
                        });
                    }
                }
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                self.handle_wheel(delta);
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Pressed {
                    self.handle_key(event_loop, &event.logical_key);
                    if let Some(window) = &self.window {
                        window.request_redraw();
                    }
                }
            }
            WindowEvent::HoveredFile(_) => {
                self.drop_hover = true;
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::HoveredFileCancelled => {
                self.drop_hover = false;
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::DroppedFile(path) => {
                self.drop_hover = false;
                self.open_dropped(path);
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.rebuild_text(scale_factor as f32);
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Loaded { key, result } => self.handle_loaded(key, result),
            UserEvent::Discarded { key } => {
                self.pending.remove(&key);
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // Slideshow: advance on time and wake the loop for the next photo.
        if self.playing && self.images.len() > 1 {
            let due = self.slide_at.map(|at| at <= Instant::now()).unwrap_or(true);
            if due {
                self.step(1);
                self.slide_at =
                    Some(Instant::now() + Duration::from_secs_f32(self.settings.slide_seconds));
            }
            if let Some(at) = self.slide_at {
                event_loop.set_control_flow(ControlFlow::WaitUntil(at));
            }
        } else {
            if self.playing {
                self.playing = false;
                self.slide_at = None;
            }
            event_loop.set_control_flow(ControlFlow::Wait);
        }
        // Safety net: the window is created hidden and shown after the first
        // frame. Show it anyway if that frame did not arrive.
        if !self.visible {
            if let Some(window) = &self.window {
                if self.started.elapsed().as_millis() > 300 && window.is_visible() != Some(true) {
                    window.set_visible(true);
                    self.visible = true;
                }
            }
        }
        let mut redraw = self.animate();
        if self.fade_active() {
            redraw = true;
        }
        // While loading, redraw the spinner at 10 frames per second at most.
        if !self.pending.is_empty() && self.last_tick.elapsed().as_millis() >= 100 {
            self.last_tick = Instant::now();
            redraw = true;
        }
        if redraw {
            if let Some(window) = &self.window {
                window.request_redraw();
            }
        }
    }
}

/// Minimal scene painter in pixel coordinates.
struct Painter<'a> {
    scene: &'a mut Scene,
    w: f32,
    h: f32,
    font: &'a text::Font,
}

impl<'a> Painter<'a> {
    fn new(scene: &'a mut Scene, w: f32, h: f32, font: &'a text::Font) -> Self {
        Self { scene, w, h, font }
    }

    fn quad(&mut self, x: f32, y: f32, w: f32, h: f32, color: [f32; 4]) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let rect = ndc_rect(x, y, w, h, self.w, self.h);
        self.scene.top().quads.push(crate::scene::UiQuad {
            rect,
            uv: self.font.white_uv(),
            color,
            radius: 0.0,
        });
    }

    fn rounded(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: [f32; 4]) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let rect = ndc_rect(x, y, w, h, self.w, self.h);
        self.scene.top().quads.push(crate::scene::UiQuad {
            rect,
            uv: self.font.white_uv(),
            color,
            radius,
        });
    }

    /// Floating surface with a rounded 1 px outline.
    fn panel(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.rounded(
            x - 1.0,
            y - 1.0,
            w + 2.0,
            h + 2.0,
            RADIUS + 1.0,
            theme::BORDER,
        );
        self.rounded(x, y, w, h, RADIUS, theme::PANEL);
    }

    fn text(&mut self, x: f32, y: f32, color: [f32; 4], value: &str) {
        if value.is_empty() {
            return;
        }
        let w = self.w;
        let h = self.h;
        let font = self.font;
        let layer = self.scene.top();
        text::push_text(font, &mut layer.quads, x, y, color, value, w, h);
    }

    fn text_width(&self, value: &str) -> f32 {
        self.font.text_width(value)
    }

    fn line_height(&self) -> f32 {
        self.font.line_height()
    }

    fn vertical_padding(&self, box_height: f32) -> f32 {
        ((box_height - self.font.line_height()) * 0.5).max(2.0)
    }

    fn image(&mut self, draw: ImageDraw) {
        self.scene.top().images.push(draw);
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_ZOOM, MIN_ZOOM, clamp_zoom, pan_limit};

    #[test]
    fn a_small_photo_cannot_be_dragged() {
        assert_eq!(pan_limit(400.0, 800.0), 0.0);
        assert_eq!(pan_limit(800.0, 800.0), 0.0);
    }

    #[test]
    fn a_zoomed_photo_keeps_a_part_visible() {
        let limit = pan_limit(1600.0, 800.0);
        assert!(limit > 0.0);
        assert!(limit < 1600.0);
    }

    #[test]
    fn zoom_stays_inside_the_allowed_range() {
        assert_eq!(clamp_zoom(0.0001), MIN_ZOOM);
        assert_eq!(clamp_zoom(0.5), 0.5);
        assert_eq!(clamp_zoom(1000.0), MAX_ZOOM);
        assert_eq!(clamp_zoom(f32::NAN), 1.0);
    }
}
