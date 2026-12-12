//! Minimal single-window image viewer with a Windows 11 style surface.
//!
//! The photo is decoded at up to 8K, uploaded with a full mip chain and drawn
//! centred with a soft fade. Chrome is one footer bar plus two optional
//! overlays (help and file information), drawn with the system font.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Instant;

use crossbeam_channel::Sender;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
use winit::window::{CursorIcon, Fullscreen, Theme, Window, WindowId};

use crate::cache::LruCache;
use crate::decoder::{self, DecodeLimits, DecodedImage};
use crate::edit::EditRecipe;
use crate::error::Result;
use crate::model::{PhotoMeta, SUPPORTED_EXTENSIONS};
use crate::renderer::{self, Renderer};
use crate::scene::{ImageDraw, Scene, ndc_rect, theme};
use crate::text;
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

/// Events posted by the loader thread.
#[derive(Debug)]
pub enum UserEvent {
    Loaded {
        key: u64,
        result: std::result::Result<(DecodedImage, Vec<DecodedImage>, PhotoMeta), String>,
    },
}

/// One decode job.
struct LoadJob {
    key: u64,
    path: PathBuf,
    limits: DecodeLimits,
}

fn spawn_loader(proxy: EventLoopProxy<UserEvent>) -> (Sender<LoadJob>, Option<JoinHandle<()>>) {
    let (tx, rx) = crossbeam_channel::unbounded::<LoadJob>();
    let handle = std::thread::Builder::new()
        .name("pictorest-loader".to_owned())
        .spawn(move || {
            while let Ok(job) = rx.recv() {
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
    (tx, handle)
}

/// How far the photo may move before part of it leaves the window.
///
/// At least 30% of the smaller side stays visible, so the photo can always be
/// grabbed again.
fn pan_limit(draw: f32, area: f32) -> f32 {
    let keep = draw.min(area) * 0.30;
    ((draw + area) * 0.5 - keep).max(0.0)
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
    load_tx: Sender<LoadJob>,
    _loader: Option<JoinHandle<()>>,
    zoom: f32,
    target_zoom: f32,
    pan: (f32, f32),
    target_pan: (f32, f32),
    rect: [f32; 4],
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
}

impl App {
    /// Build the viewer with a ready list of image files.
    pub fn new(images: Vec<PathBuf>, proxy: EventLoopProxy<UserEvent>) -> Result<Self> {
        let (load_tx, loader) = spawn_loader(proxy);
        let now = Instant::now();
        Ok(Self {
            images,
            index: 0,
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
            load_tx,
            _loader: loader,
            zoom: 1.0,
            target_zoom: 1.0,
            pan: (0.0, 0.0),
            target_pan: (0.0, 0.0),
            rect: [0.0; 4],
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
        if self.load_tx.send(job).is_ok() {
            self.pending.insert(key);
        }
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
        self.index = index.min(self.images.len() - 1);
        self.reset_view();
        self.shown_at = Instant::now();
        self.last_click = None;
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
        let supported = path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(|extension| {
                SUPPORTED_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str())
            })
            .unwrap_or(false);
        if !supported {
            self.set_notice("ese archivo no parece una imagen");
            return;
        }
        match self.images.iter().position(|known| *known == path) {
            Some(position) => self.show(position),
            None => {
                self.images.push(path);
                let last = self.images.len() - 1;
                self.show(last);
            }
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
        moving
    }

    fn fade_active(&self) -> bool {
        self.shown_at.elapsed().as_secs_f32() < FADE
    }

    fn opacity(&self) -> f32 {
        (self.shown_at.elapsed().as_secs_f32() / FADE).clamp(0.0, 1.0)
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
                if let Some(renderer) = self.renderer.as_mut() {
                    if let Some(pixels) = self.cpu.peek(&key) {
                        if let Err(error) = renderer.upload(key, pixels, &mips) {
                            self.failed.insert(key, error.user_message());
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
        if let Key::Named(named) = key {
            match named {
                NamedKey::Escape => {
                    if self.help || self.info {
                        self.help = false;
                        self.info = false;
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
            'h' => self.help = !self.help,
            'i' => self.info = !self.info,
            'f' => {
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
        let old = self.target_zoom.max(0.0001);
        let new = (old * factor).clamp(1.0, 32.0);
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
            if self.index > 0 {
                self.ensure(self.index - 1);
            }
            if self.index + 1 < self.images.len() {
                self.ensure(self.index + 1);
            }
            // Keep the prefetched neighbours on the GPU as well.
            self.keep.push(key);
            if self.index > 0 {
                self.keep.push((self.index - 1) as u64);
            }
            if self.index + 1 < self.images.len() {
                self.keep.push((self.index + 1) as u64);
            }

            let area = self.image_area();
            let source = self
                .metas
                .get(&key)
                .map(|meta| (meta.width as f32, meta.height as f32));
            let mut placed = false;
            if let Some((src_w, src_h)) = source {
                if self.has_gpu(key) {
                    placed = self.place_image(&mut painter, area, src_w, src_h, key);
                }
            }

            if !placed {
                let message = match self.failed.get(&key) {
                    Some(error) => error.as_str(),
                    None => "Cargando",
                };
                let phase = (self.started.elapsed().as_millis() / 280 % 4) as usize;
                let dots = ".".repeat(phase);
                let text_value = format!("{message}{dots}");
                let text_w = painter.text_width(&text_value);
                painter.text(
                    (self.size.0 - text_w) * 0.5,
                    self.size.1 * 0.5 - painter.line_height() * 0.5,
                    theme::TEXT_DIM,
                    &text_value,
                );
            }

            self.draw_footer(&mut painter);
            if self.info {
                self.draw_info(&mut painter);
            }
        }
        if self.help {
            self.draw_help(&mut painter);
        }

        self.scene = scene;
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.trim(&self.keep, renderer::gpu_budget());
            let outcome = renderer.render(&self.scene);
            if let Err(error) = outcome {
                let text = format!("dibujo fallido: {error}");
                self.set_notice(text);
            }
        }
    }

    /// Empty state: a short hint and one round "Abrir" button.
    fn draw_empty(&mut self, painter: &mut Painter) {
        let width = self.size.0;
        let height = self.size.1;
        let title = "Arrastra una foto aqui";
        let title_w = painter.text_width(title);
        let line = painter.line_height();
        let top = height * 0.40;
        painter.text((width - title_w) * 0.5, top, theme::TEXT_DIM, title);
        let button_w = 136.0;
        let button_h = 44.0;
        let x = (width - button_w) * 0.5;
        let y = top + line + 24.0;
        painter.panel(x, y, button_w, button_h);
        let label = "Abrir";
        let label_w = painter.text_width(label);
        painter.text(
            x + (button_w - label_w) * 0.5,
            y + painter.vertical_padding(button_h),
            theme::ACCENT,
            label,
        );
        self.open_button = [x, y, button_w, button_h];
        let hint = "o pulsa O";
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
            .add_filter("Imagenes", SUPPORTED_EXTENSIONS)
            .pick_files()
        else {
            return;
        };
        if files.is_empty() {
            return;
        }
        let start = self.images.len();
        for path in files {
            if !self.images.contains(&path) {
                self.images.push(path);
            }
        }
        if self.images.len() > start {
            self.show(start);
        }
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
        let zoom = if (self.zoom - 1.0).abs() > 0.01 {
            format!("   {:.0}%", self.zoom * 100.0)
        } else {
            String::new()
        };
        let counter = format!("{} / {}{}", self.index + 1, self.images.len(), zoom);
        let width = painter.text_width(&counter);
        painter.text(
            self.size.0 - 18.0 - width,
            top + padding,
            theme::TEXT_DIM,
            &counter,
        );
        if let Some(text) = self.notice_text() {
            let width = painter.text_width(text);
            painter.text(
                (self.size.0 - width) * 0.5,
                top + padding,
                theme::ACCENT,
                text,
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
            ("1", "tamano real"),
            ("+ / -", "zoom"),
            ("Arrastrar", "mover con zoom"),
            ("I", "datos del archivo"),
            ("O", "abrir una foto"),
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
        painter.text(x + 24.0, y + 18.0, theme::TEXT, "Atajos");
        let mut cursor = y + 18.0 + line_height + 14.0;
        for (key, action) in lines {
            painter.text(x + 24.0, cursor, theme::ACCENT, key);
            painter.text(x + 160.0, cursor, theme::TEXT_DIM, action);
            cursor += line_height + 10.0;
        }
    }

    fn handle_mouse_press(&mut self, x: f32, y: f32, button: MouseButton) {
        if button != MouseButton::Left {
            return;
        }
        if self.images.is_empty() {
            let [bx, by, bw, bh] = self.open_button;
            if x >= bx && x <= bx + bw && y >= by && y <= by + bh {
                self.open_dialog();
            }
            return;
        }
        let now = Instant::now();
        let double = self
            .last_click
            .map(|at| at.elapsed().as_millis() < 350)
            .unwrap_or(false);
        self.last_click = Some(now);
        if double {
            if self.target_zoom > 1.01 {
                self.target_zoom = 1.0;
                self.target_pan = (0.0, 0.0);
            } else {
                self.zoom_to((x, y), 100.0);
            }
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
        if let Some((start, origin)) = self.drag {
            let target = (origin.0 + (x - start.0), origin.1 + (y - start.1));
            self.pan = target;
            self.target_pan = target;
        }
    }

    fn handle_wheel(&mut self, delta: MouseScrollDelta) {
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
        window.request_redraw();
        self.window = Some(window);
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
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => self.draw(),
            WindowEvent::CursorMoved { position, .. } => {
                self.handle_mouse_move(position.x as f32, position.y as f32);
                if self.drag.is_some() {
                    if let Some(window) = &self.window {
                        window.request_redraw();
                    }
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if state == ElementState::Pressed {
                    let (x, y) = self.cursor;
                    self.handle_mouse_press(x, y, button);
                } else {
                    self.drag = None;
                    if let Some(window) = &self.window {
                        window.set_cursor(CursorIcon::Default);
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
            WindowEvent::DroppedFile(path) => {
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
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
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
