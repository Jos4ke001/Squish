use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontFamily, FontId, Pos2, Rect, RichText, Stroke,
    StrokeKind, UiBuilder, Vec2, pos2, vec2,
};

use crate::cli;
use crate::compress::{self, CompressOptions, ProgressSink};
use crate::encoder::{VideoEncoder, select_encoder};
use crate::probe;

const TWO_COLUMN_MIN_WIDTH: f32 = 720.0;
const COLUMN_GAP: f32 = 14.0;
const LEFT_COLUMN_FRACTION: f32 = 0.54;
const BRACKET_ARM: f32 = 10.0;
const RIGHT_COLUMN_SCROLL_THRESHOLD: f32 = 540.0;
const GRAIN_SIZE: usize = 256;
const GRAIN_TILE: f32 = GRAIN_SIZE as f32;
const STATUS_BAR_HEIGHT: f32 = 28.0;
const MAX_CONTAINER_WIDTH: f32 = 1080.0;
const MAX_CONTAINER_HEIGHT: f32 = 660.0;

const DEFAULT_BACKGROUND_OPACITY: u8 = 30;

fn background_alpha(opacity_percent: u8) -> u8 {
    ((u16::from(opacity_percent.min(100)) * 255 + 50) / 100) as u8
}

fn background_image_tint(opacity_percent: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(255, 255, 255, background_alpha(opacity_percent))
}

fn grain_over_background_tint() -> Color32 {
    Color32::from_rgba_unmultiplied(255, 255, 255, 160)
}

// VVise industrial palette: weathered dirty gray, recessed charcoal panels,
// sharp gunmetal borders, and blood-crimson accents.
const BG: Color32 = Color32::from_rgb(0x20, 0x20, 0x24); // #202024
const PANEL: Color32 = Color32::from_rgb(0x16, 0x16, 0x19); // #161619
const PANEL_SHADOW: Color32 = Color32::from_rgb(0x0C, 0x0C, 0x0F);
const FIELD_BG: Color32 = Color32::from_rgb(0x10, 0x10, 0x13);
const CARD_ALT: Color32 = Color32::from_rgb(0x1C, 0x1C, 0x21);
const BORDER: Color32 = Color32::from_rgb(0x38, 0x38, 0x40); // #383840
const BORDER_SOFT: Color32 = Color32::from_rgb(0x2A, 0x2A, 0x31);
const TRACK: Color32 = Color32::from_rgb(0x1A, 0x1A, 0x1F);
const ACCENT: Color32 = Color32::from_rgb(0xDC, 0x26, 0x26); // #DC2626
const ACCENT_DARK: Color32 = Color32::from_rgb(0x99, 0x1B, 0x1B); // #991B1B
const ACCENT_HOVER: Color32 = Color32::from_rgb(0xEF, 0x44, 0x44);
const ACCENT_HOT: Color32 = Color32::from_rgb(0xF8, 0x71, 0x71);
const TEXT: Color32 = Color32::from_rgb(0xED, 0xEA, 0xE6);
const MUTED: Color32 = Color32::from_rgb(0x8E, 0x8B, 0x90);
const FAINT: Color32 = Color32::from_rgb(0x5E, 0x5B, 0x62);
const ERROR: Color32 = Color32::from_rgb(0xF8, 0x71, 0x71);
const ERROR_BORDER: Color32 = Color32::from_rgb(0x7F, 0x1D, 0x24);
const ERROR_FILL: Color32 = Color32::from_rgb(0x24, 0x13, 0x17);
const ACTIVE_FILL: Color32 = Color32::from_rgb(0x2A, 0x15, 0x19);
const LOADED_FILL: Color32 = Color32::from_rgb(0x19, 0x14, 0x17);

#[derive(Debug, Clone)]
struct SourceMedia {
    bytes: u64,
    info: Option<probe::VideoInfo>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InputMode {
    TargetSize,
    Quality,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LayoutMode {
    SingleColumn,
    TwoColumn,
}

fn layout_mode(available_width: f32) -> LayoutMode {
    if available_width >= TWO_COLUMN_MIN_WIDTH {
        LayoutMode::TwoColumn
    } else {
        LayoutMode::SingleColumn
    }
}

fn container_rect(full: Rect) -> Rect {
    let available = full.shrink2(vec2(12.0, 10.0));
    let width = available.width().clamp(0.0, MAX_CONTAINER_WIDTH);
    let height = available.height().clamp(0.0, MAX_CONTAINER_HEIGHT);
    Rect::from_center_size(full.center(), vec2(width, height))
}

fn column_widths(total_width: f32) -> (f32, f32) {
    let usable = (total_width - COLUMN_GAP).max(0.0);
    let left = (usable * LEFT_COLUMN_FRACTION).floor();
    let right = (usable - left).max(0.0);
    (left, right)
}

fn aspect_fill_uv(image_size: Vec2, rect_size: Vec2) -> Rect {
    let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    if image_size.x <= 0.0 || image_size.y <= 0.0 || rect_size.x <= 0.0 || rect_size.y <= 0.0 {
        return full;
    }
    let image_aspect = image_size.x / image_size.y;
    let rect_aspect = rect_size.x / rect_size.y;
    if image_aspect > rect_aspect {
        let visible = rect_aspect / image_aspect;
        let margin = (1.0 - visible) * 0.5;
        Rect::from_min_max(pos2(margin, 0.0), pos2(1.0 - margin, 1.0))
    } else {
        let visible = image_aspect / rect_aspect;
        let margin = (1.0 - visible) * 0.5;
        Rect::from_min_max(pos2(0.0, margin), pos2(1.0, 1.0 - margin))
    }
}

fn decode_background_image(bytes: &[u8], max_side: u32) -> Result<egui::ColorImage, String> {
    let mut decoded = image::load_from_memory(bytes).map_err(|error| error.to_string())?;
    if decoded.width() > max_side || decoded.height() > max_side {
        decoded = decoded.resize(
            max_side.max(1),
            max_side.max(1),
            image::imageops::FilterType::Triangle,
        );
    }
    let rgba = decoded.to_rgba8();
    let (width, height) = rgba.dimensions();
    if width == 0 || height == 0 {
        return Err("Image contains no pixels.".to_string());
    }
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        [width as usize, height as usize],
        rgba.as_raw(),
    ))
}

fn format_bytes(bytes: u64) -> String {
    let value = bytes as f64;
    if value >= 1_000_000_000.0 {
        format!("{:.2} GB", value / 1_000_000_000.0)
    } else if value >= 1_000_000.0 {
        format!("{:.1} MB", value / 1_000_000.0)
    } else if value >= 1_000.0 {
        format!("{:.1} KB", value / 1_000.0)
    } else {
        format!("{bytes} B")
    }
}

fn format_duration(seconds: f64) -> String {
    if !seconds.is_finite() || seconds <= 0.0 {
        return "--:--".to_string();
    }
    let total = seconds.floor() as u64;
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let secs = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{secs:02}")
    } else {
        format!("{minutes:02}:{secs:02}")
    }
}

/// Output dimensions matching ffmpeg's even-dimension scale filter.
fn scaled_dimensions(width: u32, height: u32, percent: u8) -> (u32, u32) {
    let scale = |dimension: u32| -> u32 {
        let scaled = if percent >= 100 {
            u64::from(dimension) / 2 * 2
        } else {
            (u64::from(dimension) * u64::from(percent) / 100) / 2 * 2
        };
        scaled.max(2) as u32
    };
    (scale(width), scale(height))
}

fn elide(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut shortened: String = text.chars().take(max_chars.saturating_sub(3)).collect();
        shortened.push_str("...");
        shortened
    }
}

#[derive(Debug, Clone)]
struct JobResult {
    output: PathBuf,
    output_bytes: u64,
    input_bytes: u64,
    method: String,
    attempts: u32,
}

enum JobState {
    Idle,
    Working,
    Done(JobResult),
    Failed(String),
}

enum WorkerMessage {
    Progress { fraction: f32, label: String },
    Finished(Result<JobResult, String>),
}

struct VviseApp {
    grain: egui::TextureHandle,
    background_image: Option<egui::TextureHandle>,
    background_opacity: u8,
    input_path: Option<PathBuf>,
    source: Option<SourceMedia>,
    output_file_name: String,
    output_folder: Option<PathBuf>,
    mode: InputMode,
    size_mb: f64,
    crf: u8,
    resolution_percent: u8,
    use_gpu: bool,
    gpu_detected: bool,
    gpu_encoder: Option<VideoEncoder>,
    job: JobState,
    rx: Option<Receiver<WorkerMessage>>,
    displayed_progress: f32,
    target_progress: f32,
    status_label: String,
}

/// Deterministic 256x256 tileable dirty industrial grain: heavy per-pixel
/// noise over #202024, coarse grime mottling, horizontal scanlines, scratches
/// and scattered dust/rust specks. Generated once on startup.
fn generate_film_grain() -> egui::ColorImage {
    let mut state: u32 = 0x5EED_1A7E;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state
    };

    let mut coarse = [0i16; 16 * 16];
    for cell in &mut coarse {
        *cell = (next() % 11) as i16 - 5;
    }

    let total = GRAIN_SIZE * GRAIN_SIZE;
    let mut pixels = Vec::with_capacity(total);
    for y in 0..GRAIN_SIZE {
        let scanline = match y % 4 {
            0 => -8,
            2 => 1,
            _ => 0,
        };
        for x in 0..GRAIN_SIZE {
            let sample = next();
            let fine = ((sample & 0xFF) as i16 - 128) * 14 / 128;
            let tint = ((sample >> 8) & 0x07) as i16 - 3;
            let grime = coarse[(y / 16) * 16 + (x / 16)];
            let value = |base: i16, delta: i16| -> u8 {
                (base + fine + grime + scanline + delta).clamp(0, 255) as u8
            };
            pixels.push(Color32::from_rgb(
                value(33, 0),
                value(32, tint / 2),
                value(37, tint),
            ));
        }
    }

    // Faint vertical grime streaks and scratches.
    for _ in 0..22 {
        let x = (next() as usize) % GRAIN_SIZE;
        let y0 = (next() as usize) % GRAIN_SIZE;
        let len = 6 + (next() as usize) % 42;
        let bright = (next() & 1) == 0;
        let shade = if bright { 16 } else { -12 };
        for step in 0..len {
            let y = (y0 + step) % GRAIN_SIZE;
            let index = y * GRAIN_SIZE + x;
            let pixel = pixels[index];
            pixels[index] = Color32::from_rgb(
                (i16::from(pixel.r()) + shade).clamp(0, 255) as u8,
                (i16::from(pixel.g()) + shade).clamp(0, 255) as u8,
                (i16::from(pixel.b()) + shade).clamp(0, 255) as u8,
            );
        }
    }

    // Dust, metal flecks, and dirty rust specks.
    for _ in 0..220 {
        let index = (next() as usize) % total;
        let kind = next() % 5;
        pixels[index] = match kind {
            0 => Color32::from_rgb(118, 112, 104),
            1 => Color32::from_rgb(74, 46, 36),
            2 => Color32::from_rgb(10, 10, 12),
            3 => Color32::from_rgb(94, 34, 32),
            _ => Color32::from_rgb(52, 52, 58),
        };
    }

    egui::ColorImage::new([GRAIN_SIZE, GRAIN_SIZE], pixels)
}

/// Start the desktop GUI. Used when vvise.exe is launched with no arguments.
pub fn run() -> ExitCode {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("VVise")
            .with_inner_size([1000.0, 680.0])
            .with_min_inner_size([460.0, 520.0]),
        ..Default::default()
    };

    match eframe::run_native(
        "VVise",
        options,
        Box::new(|cc| Ok(Box::new(VviseApp::new(cc)))),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("VVise")
                .set_description(format!("Could not start the VVise window:\n{error}"))
                .show();
            ExitCode::FAILURE
        }
    }
}

impl VviseApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        configure_style(&cc.egui_ctx);
        let grain = cc.egui_ctx.load_texture(
            "vvise_film_grain",
            generate_film_grain(),
            egui::TextureOptions::NEAREST_REPEAT,
        );
        Self {
            grain,
            background_image: None,
            background_opacity: DEFAULT_BACKGROUND_OPACITY,
            input_path: None,
            source: None,
            output_file_name: String::new(),
            output_folder: None,
            mode: InputMode::TargetSize,
            size_mb: 20.0,
            crf: cli::DEFAULT_CRF,
            resolution_percent: 100,
            use_gpu: false,
            gpu_detected: false,
            gpu_encoder: None,
            job: JobState::Idle,
            rx: None,
            displayed_progress: 0.0,
            target_progress: 0.0,
            status_label: String::new(),
        }
    }

    fn is_working(&self) -> bool {
        matches!(self.job, JobState::Working)
    }

    fn has_status_card(&self) -> bool {
        matches!(
            self.job,
            JobState::Working | JobState::Done(_) | JobState::Failed(_)
        )
    }

    fn reset_result(&mut self) {
        if !self.is_working() {
            self.job = JobState::Idle;
            self.target_progress = 0.0;
            self.displayed_progress = 0.0;
            self.status_label.clear();
        }
    }

    fn poll_worker(&mut self, ctx: &egui::Context) {
        let mut messages = Vec::new();
        if let Some(rx) = &self.rx {
            while let Ok(message) = rx.try_recv() {
                messages.push(message);
            }
        }

        for message in messages {
            match message {
                WorkerMessage::Progress { fraction, label } => {
                    self.target_progress = fraction.clamp(0.0, 1.0);
                    if !label.is_empty() {
                        self.status_label = label;
                    }
                }
                WorkerMessage::Finished(result) => {
                    self.rx = None;
                    match result {
                        Ok(result) => {
                            self.target_progress = 1.0;
                            self.displayed_progress = 1.0;
                            self.status_label = "Compression complete".to_string();
                            self.job = JobState::Done(result);
                        }
                        Err(message) => {
                            self.target_progress = 0.0;
                            self.displayed_progress = 0.0;
                            self.status_label.clear();
                            self.job = JobState::Failed(message);
                        }
                    }
                    ctx.request_repaint();
                }
            }
        }
    }

    fn set_input(&mut self, path: PathBuf) {
        if self.is_working() {
            return;
        }
        if !path.is_file() {
            self.job = JobState::Failed(format!(
                "File not found or not a regular file:\n{}",
                path.display()
            ));
            self.target_progress = 0.0;
            self.displayed_progress = 0.0;
            return;
        }
        let bytes = fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
        let info = probe::probe_video(&path).ok();
        self.source = Some(SourceMedia { bytes, info });
        self.output_file_name = default_output_filename(&path);
        self.output_folder = Some(default_output_folder(&path));
        self.input_path = Some(path);
        self.job = JobState::Idle;
        self.target_progress = 0.0;
        self.displayed_progress = 0.0;
        self.status_label.clear();
    }

    fn browse_for_video(&mut self) {
        if let Some(path) = pick_video_file() {
            self.set_input(path);
        }
    }

    fn browse_for_folder(&mut self) {
        if self.is_working() {
            return;
        }
        let mut dialog = rfd::FileDialog::new().set_title("Choose save folder");
        if let Some(folder) = &self.output_folder {
            dialog = dialog.set_directory(folder);
        }
        if let Some(folder) = dialog.pick_folder() {
            self.output_folder = Some(folder);
            self.reset_result();
        }
    }

    fn pick_background_image(&mut self, ctx: &egui::Context) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Choose background image")
            .add_filter("Image files", &["png", "jpg", "jpeg", "webp"])
            .pick_file()
        else {
            return;
        };
        let outcome = fs::read(&path)
            .map_err(|error| format!("{}: {error}", path.display()))
            .and_then(|bytes| {
                let max_side = ctx.input(|input| input.max_texture_side).clamp(256, 4096) as u32;
                decode_background_image(&bytes, max_side)
            });
        match outcome {
            Ok(image) => {
                self.background_image = Some(ctx.load_texture(
                    "vvise_background_image",
                    image,
                    egui::TextureOptions::LINEAR,
                ));
            }
            Err(message) => {
                rfd::MessageDialog::new()
                    .set_level(rfd::MessageLevel::Error)
                    .set_title("VVise")
                    .set_description(format!("Could not load background image:\n{message}"))
                    .show();
            }
        }
    }

    fn output_path(&self) -> Result<PathBuf, String> {
        let file_name = validate_output_filename(&self.output_file_name)?;
        let folder = self
            .output_folder
            .clone()
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        Ok(folder.join(file_name))
    }

    fn start_compression(&mut self, ctx: &egui::Context) {
        let Some(input) = self.input_path.clone() else {
            return;
        };
        let output = match self.output_path() {
            Ok(path) => path,
            Err(message) => {
                self.job = JobState::Failed(message);
                self.target_progress = 0.0;
                self.displayed_progress = 0.0;
                self.status_label.clear();
                return;
            }
        };
        let crf = match self.mode {
            InputMode::Quality => self.crf,
            InputMode::TargetSize => cli::DEFAULT_CRF,
        };
        let max_size = match self.mode {
            InputMode::TargetSize => {
                let size_mb = if self.size_mb.is_finite() {
                    self.size_mb.clamp(1.0, 100_000.0)
                } else {
                    20.0
                };
                Some((size_mb * 1_000_000.0).round() as u64)
            }
            InputMode::Quality => None,
        };
        let scale_percent = self.resolution_percent;
        let gpu = self.use_gpu;

        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.job = JobState::Working;
        self.target_progress = 0.0;
        self.displayed_progress = 0.0;
        self.status_label = "Preparing...".to_string();

        let ctx_bg = ctx.clone();
        let progress = ChannelProgress::new(tx.clone(), ctx.clone());
        thread::spawn(move || {
            let outcome = run_job(
                &input,
                &output,
                crf,
                max_size,
                scale_percent,
                gpu,
                &progress,
            );
            let _ = tx.send(WorkerMessage::Finished(outcome));
            ctx_bg.request_repaint();
        });
    }
}
impl VviseApp {
    fn draw_header(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut pick_background = false;
        let mut reset_background = false;
        let has_background = self.background_image.is_some();
        let mut opacity = self.background_opacity;
        let available_width = ui.available_width();
        let wide = available_width >= 800.0;
        let show_version = available_width >= 640.0;
        let opacity_slider_width = if available_width >= 900.0 {
            120.0
        } else if available_width >= 720.0 {
            110.0
        } else if available_width >= 540.0 {
            100.0
        } else {
            46.0
        };
        ui.horizontal(|ui| {
            let (mark_rect, _) = ui.allocate_exact_size(vec2(6.0, 36.0), egui::Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(mark_rect, CornerRadius::ZERO, ACCENT);
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(mark_rect.left(), mark_rect.bottom() - 11.0),
                    mark_rect.max,
                ),
                CornerRadius::ZERO,
                ACCENT_DARK,
            );
            ui.add_space(5.0);
            ui.label(mono("VVise", 26.0, TEXT).strong());
            if wide {
                ui.add_space(3.0);
                ui.label(mono("H.264 Video Compression", 11.0, MUTED));
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if show_version {
                    ui.label(mono(format!("v{}", env!("CARGO_PKG_VERSION")), 10.0, MUTED));
                }
                if has_background && header_button(ui, "Reset", 56.0).clicked() {
                    reset_background = true;
                }
                if header_button(ui, "Background Image...", 140.0).clicked() {
                    pick_background = true;
                }
                if has_background {
                    compact_opacity_slider(ui, &mut opacity, opacity_slider_width);
                }
            });
        });
        ui.add_space(6.0);
        let (rule_rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), 1.0), egui::Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(rule_rect, CornerRadius::ZERO, BORDER);
        painter.rect_filled(
            Rect::from_min_size(rule_rect.min, vec2(84.0, 1.0)),
            CornerRadius::ZERO,
            ACCENT,
        );
        ui.add_space(10.0);

        if has_background {
            self.background_opacity = opacity;
        }
        if reset_background {
            self.background_image = None;
            self.background_opacity = DEFAULT_BACKGROUND_OPACITY;
        }
        if pick_background {
            self.pick_background_image(ctx);
        }
    }

    fn draw_drop_zone(&mut self, ui: &mut egui::Ui, height: f32) {
        let working = self.is_working();
        let hovering = ui.ctx().input(|input| !input.raw.hovered_files.is_empty());
        let sense = if working {
            egui::Sense::hover()
        } else {
            egui::Sense::click()
        };
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), sense);
        let response = if working {
            response
        } else {
            response.on_hover_cursor(egui::CursorIcon::PointingHand)
        };
        let active = (response.hovered() || hovering) && !working;
        let loaded = self.input_path.is_some();
        let glow = active || loaded;

        let (fill, border, bracket) = if active {
            (ACTIVE_FILL, ACCENT_HOVER, ACCENT_HOT)
        } else if loaded {
            (LOADED_FILL, ACCENT, ACCENT)
        } else {
            (PANEL, BORDER, ACCENT_DARK)
        };
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::ZERO, fill);
        painter.line_segment(
            [
                rect.left_top() + vec2(1.0, 1.0),
                rect.right_top() + vec2(-1.0, 1.0),
            ],
            Stroke::new(1.0, PANEL_SHADOW),
        );
        painter.rect_stroke(
            rect,
            CornerRadius::ZERO,
            Stroke::new(1.0, border),
            StrokeKind::Inside,
        );
        draw_corner_brackets(painter, rect, bracket, 12.0, 2.0);

        let tag_color = if active {
            ACCENT_HOT
        } else if loaded {
            ACCENT_HOVER
        } else {
            MUTED
        };
        let marker = Rect::from_min_size(rect.min + vec2(14.0, 14.0), vec2(6.0, 6.0));
        painter.rect_filled(marker, CornerRadius::ZERO, bracket);
        painter.text(
            rect.min + vec2(26.0, 11.0),
            Align2::LEFT_TOP,
            "INPUT",
            FontId::monospace(10.5),
            tag_color,
        );

        // Multi-ring crimson crosshair.
        let compact = rect.height() < 248.0;
        let radius = (rect.height() * 0.19).clamp(30.0, 122.0);
        let center = pos2(rect.center().x, rect.top() + rect.height() * 0.41);
        let hot = if active {
            ACCENT_HOT
        } else if loaded {
            ACCENT_HOVER
        } else {
            ACCENT
        };
        let bright = if active {
            ACCENT_HOT
        } else if loaded {
            ACCENT
        } else {
            ACCENT_DARK
        };
        let dim = if glow {
            Color32::from_rgba_unmultiplied(239, 68, 68, 155)
        } else {
            Color32::from_rgba_unmultiplied(153, 27, 27, 175)
        };
        if glow {
            painter.circle_filled(
                center,
                radius * 1.55,
                Color32::from_rgba_unmultiplied(220, 38, 38, 14),
            );
            painter.circle_filled(
                center,
                radius * 1.12,
                Color32::from_rgba_unmultiplied(220, 38, 38, 18),
            );
        }
        for start in [12.0f32, 102.0, 192.0, 282.0] {
            draw_arc(
                painter,
                center,
                radius,
                start,
                start + 66.0,
                Stroke::new(1.6, bright),
            );
            draw_arc(
                painter,
                center,
                radius + 7.0,
                start + 8.0,
                start + 58.0,
                Stroke::new(1.0, dim),
            );
        }
        painter.circle_stroke(center, radius * 0.67, Stroke::new(1.0, dim));
        painter.circle_filled(
            center,
            radius * 0.31,
            Color32::from_rgba_unmultiplied(220, 38, 38, if glow { 26 } else { 12 }),
        );
        painter.circle_stroke(center, radius * 0.31, Stroke::new(1.4, bright));
        let arm = Stroke::new(1.0, dim);
        let reach = radius * 0.94;
        let inner_gap = radius * 0.38;
        for (dx, dy) in [(1.0f32, 0.0f32), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
            let dir = vec2(dx, dy);
            painter.line_segment([center + dir * inner_gap, center + dir * reach], arm);
        }
        let tick_outer = radius + if compact { 12.0 } else { 16.0 };
        for (dx, dy) in [(1.0f32, 0.0f32), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
            let dir = vec2(dx, dy);
            painter.line_segment(
                [center + dir * (radius + 3.0), center + dir * tick_outer],
                Stroke::new(2.0, hot),
            );
        }
        for (dx, dy) in [
            (0.707f32, 0.707f32),
            (-0.707, 0.707),
            (0.707, -0.707),
            (-0.707, -0.707),
        ] {
            let dir = vec2(dx, dy);
            painter.line_segment(
                [
                    center + dir * (radius * 0.78),
                    center + dir * (radius * 0.93),
                ],
                Stroke::new(1.2, dim),
            );
        }
        painter.circle_filled(center, 2.3, hot);
        painter.circle_stroke(center, 4.8, Stroke::new(1.0, dim));

        // Source information callouts on angled leader lines.
        let source = self.source.as_ref();
        let info = source.and_then(|media| media.info);
        let (res_value, dur_value, size_value) = if loaded {
            (
                info.map(|video| format!("{}x{}", video.width, video.height))
                    .unwrap_or_else(|| "--".to_string()),
                info.map(|video| format_duration(video.duration))
                    .unwrap_or_else(|| "--:--".to_string()),
                source
                    .map(|media| format_bytes(media.bytes))
                    .unwrap_or_else(|| "--".to_string()),
            )
        } else {
            ("--".to_string(), "--:--".to_string(), "--".to_string())
        };
        let value_color = if loaded { TEXT } else { FAINT };
        let callout_tag = if active {
            ACCENT_HOT
        } else if loaded {
            ACCENT_HOVER
        } else {
            Color32::from_rgb(0x7A, 0x24, 0x28)
        };
        let line_color = if active {
            ACCENT_HOT
        } else if loaded {
            ACCENT
        } else {
            Color32::from_rgb(0x5A, 0x1D, 0x24)
        };
        let text_y_top = rect.top() + if compact { 28.0 } else { 37.0 };
        let text_y_bottom = rect.bottom() - if compact { 32.0 } else { 42.0 };
        let left_x = rect.left() + 14.0;
        let right_x = rect.right() - 14.0;
        let diag = radius * 0.707_106_77;
        let callout_font = if compact { 9.6 } else { 10.3 };
        for spec in [
            CalloutSpec {
                anchor: center + vec2(-diag, -diag),
                edge_x: left_x,
                text_y: text_y_top,
                side: CalloutSide::Left,
                tag: "RES",
                value: res_value,
                tag_color: callout_tag,
                value_color,
                line_color,
                font_size: callout_font,
            },
            CalloutSpec {
                anchor: center + vec2(diag, -diag),
                edge_x: right_x,
                text_y: text_y_top,
                side: CalloutSide::Right,
                tag: "DUR",
                value: dur_value,
                tag_color: callout_tag,
                value_color,
                line_color,
                font_size: callout_font,
            },
            CalloutSpec {
                anchor: center + vec2(-diag, diag),
                edge_x: left_x,
                text_y: text_y_bottom,
                side: CalloutSide::Left,
                tag: "SIZE",
                value: size_value,
                tag_color: callout_tag,
                value_color,
                line_color,
                font_size: callout_font,
            },
        ] {
            draw_herschel_callout(painter, &spec);
        }

        let large = !compact && rect.height() >= 375.0;
        let title_size = if compact {
            14.5
        } else if large {
            20.0
        } else {
            17.0
        };
        let max_chars = ((rect.width() - 42.0) / (title_size * 0.61)).max(10.0) as usize;
        let title = match &self.input_path {
            Some(path) => elide(
                &path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string()),
                max_chars,
            ),
            None => "DROP VIDEO HERE".to_string(),
        };
        let subtitle = if working {
            "Encoding in progress"
        } else if loaded {
            "Click or drag to replace"
        } else {
            "Click or drag to select a video"
        };
        let title_color = if loaded || active { ACCENT_HOT } else { TEXT };
        let title_y = center.y + radius + if compact { 14.0 } else { 21.0 };
        painter.text(
            pos2(center.x, title_y),
            Align2::CENTER_CENTER,
            title,
            FontId::monospace(title_size),
            title_color,
        );
        painter.text(
            pos2(
                center.x,
                title_y
                    + if compact {
                        16.0
                    } else if large {
                        22.0
                    } else {
                        19.0
                    },
            ),
            Align2::CENTER_CENTER,
            subtitle,
            FontId::monospace(if compact {
                9.4
            } else if large {
                11.0
            } else {
                10.0
            }),
            MUTED,
        );

        if response.clicked() && !working {
            self.browse_for_video();
        }
    }
}
impl VviseApp {
    fn draw_output(&mut self, ui: &mut egui::Ui) {
        let working = self.is_working();
        let has_input = self.input_path.is_some();
        let editable = has_input && !working;
        let mut filename_changed = false;
        let mut change_folder = false;

        tactical_card(ui, ACCENT_DARK, |ui| {
            ui.set_min_width(ui.available_width());
            section_heading(ui, "OUTPUT");
            ui.label(mono("OUTPUT FILENAME", 10.0, MUTED));
            let hint = if has_input {
                "output_vvise.mp4"
            } else {
                "Select a video file first"
            };
            ui.scope(|ui| {
                ui.style_mut().visuals.extreme_bg_color = FIELD_BG;
                ui.style_mut().visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
                ui.style_mut().visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
                ui.style_mut().visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT_HOVER);
            });
            let response = ui
                .add_enabled_ui(editable, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.output_file_name)
                            .hint_text(hint)
                            .desired_width(f32::INFINITY)
                            .margin(egui::Margin::symmetric(10, 6))
                            .font(egui::TextStyle::Monospace),
                    )
                })
                .inner;
            filename_changed = response.changed();

            ui.add_space(3.0);
            let has_folder = self.output_folder.is_some();
            let folder_text = self
                .output_folder
                .as_ref()
                .map(|folder| folder.display().to_string())
                .unwrap_or_else(|| "Select a video file first".to_string());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                ui.label(mono("SAVE FOLDER", 10.0, MUTED));
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    let change = egui::Button::new(mono("Change...", 11.0, TEXT))
                        .corner_radius(CornerRadius::ZERO)
                        .min_size(vec2(80.0, 26.0));
                    if ui.add_enabled(editable, change).clicked() {
                        change_folder = true;
                    }
                    ui.add_space(3.0);
                    let label =
                        ui.add(egui::Label::new(mono(&folder_text, 10.5, MUTED)).truncate());
                    if has_folder {
                        label.on_hover_text(folder_text);
                    }
                });
            });
        });

        if filename_changed {
            self.reset_result();
        }
        if change_folder {
            self.browse_for_folder();
        }
    }

    fn draw_settings(&mut self, ui: &mut egui::Ui) {
        let working = self.is_working();
        tactical_card(ui, ACCENT_DARK, |ui| {
            ui.set_min_width(ui.available_width());
            section_heading(ui, "ENCODING MODE");

            let gap = 7.0;
            let tab_width = ((ui.available_width() - gap) / 2.0).max(88.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                if mode_button(
                    ui,
                    "TARGET SIZE",
                    self.mode == InputMode::TargetSize,
                    tab_width,
                    30.0,
                    !working,
                ) {
                    self.mode = InputMode::TargetSize;
                }
                if mode_button(
                    ui,
                    "QUALITY (CRF)",
                    self.mode == InputMode::Quality,
                    tab_width,
                    30.0,
                    !working,
                ) {
                    self.mode = InputMode::Quality;
                }
            });

            match self.mode {
                InputMode::TargetSize => {
                    ui.label(mono("TARGET SIZE", 12.0, TEXT).strong());
                    let field_width = ui.available_width();
                    ui.scope(|ui| {
                        let style = ui.style_mut();
                        style.override_font_id = Some(FontId::monospace(16.5));
                        let widgets = &mut style.visuals.widgets;
                        widgets.inactive.weak_bg_fill = FIELD_BG;
                        widgets.hovered.weak_bg_fill = CARD_ALT;
                        widgets.active.weak_bg_fill = CARD_ALT;
                        widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
                        widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
                        widgets.active.bg_stroke = Stroke::new(1.0, ACCENT_HOVER);
                        ui.add_enabled(
                            !working,
                            egui::DragValue::new(&mut self.size_mb)
                                .range(1.0..=100_000.0)
                                .speed(0.5)
                                .min_decimals(1)
                                .max_decimals(2)
                                .suffix(" MB")
                                .min_size(vec2(field_width, 36.0)),
                        );
                    });
                    let note = if self.use_gpu && self.gpu_encoder.is_some() {
                        "Single-pass GPU bitrate target with strict size check."
                    } else {
                        "Two-pass H.264 with strict size check."
                    };
                    ui.label(mono(note, 10.0, MUTED));
                }
                InputMode::Quality => {
                    ui.horizontal(|ui| {
                        ui.label(mono(format!("CRF {}", self.crf), 14.0, TEXT).strong());
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            ui.label(mono("18 = higher quality, 35 = smaller file", 9.5, MUTED));
                        });
                    });
                    let slider_width = ui.available_width();
                    ui.scope(|ui| {
                        ui.spacing_mut().slider_width = slider_width;
                        ui.add_enabled(
                            !working,
                            egui::Slider::new(&mut self.crf, 18..=35)
                                .show_value(false)
                                .trailing_fill(true),
                        );
                    });
                    ui.label(mono(
                        "Lower CRF keeps more quality and makes a larger file.",
                        10.0,
                        MUTED,
                    ));
                }
            }

            ui.add_space(2.0);
            let (rule_rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 1.0), egui::Sense::hover());
            ui.painter()
                .rect_filled(rule_rect, CornerRadius::ZERO, BORDER_SOFT);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let response = ui.add_enabled(
                    !working,
                    egui::Checkbox::new(
                        &mut self.use_gpu,
                        mono("Use GPU acceleration", 12.0, TEXT),
                    ),
                );
                if response.changed() && self.use_gpu && !self.gpu_detected {
                    let encoder = select_encoder(true);
                    self.gpu_encoder = encoder.is_hardware().then_some(encoder);
                    self.gpu_detected = true;
                }
                if self.use_gpu {
                    match self.gpu_encoder {
                        Some(encoder) => {
                            ui.label(mono(
                                format!("// {}", encoder.ffmpeg_name()),
                                10.0,
                                ACCENT_HOT,
                            ));
                        }
                        None => {
                            ui.label(mono("// none found, using libx264", 10.0, MUTED));
                        }
                    }
                }
            });
            if self.use_gpu {
                let note = match (self.mode, self.gpu_encoder) {
                    (_, None) => "No hardware H.264 encoder is available; using libx264.",
                    (InputMode::TargetSize, Some(_)) => {
                        "Single-pass GPU bitrate target with strict size check."
                    }
                    (InputMode::Quality, Some(_)) => {
                        "Probes NVENC, AMF, or QSV, then falls back to libx264 if needed."
                    }
                };
                ui.label(mono(note, 10.0, MUTED));
            }
        });
    }

    fn draw_resolution(&mut self, ui: &mut egui::Ui) {
        let working = self.is_working();
        let source_info = self.source.as_ref().and_then(|media| media.info);
        tactical_card(ui, ACCENT_DARK, |ui| {
            ui.set_min_width(ui.available_width());
            section_heading(ui, "RESOLUTION");

            let gap = 7.0;
            let tab_width = ((ui.available_width() - gap * 3.0) / 4.0).max(50.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for percent in [100u8, 75, 50, 25] {
                    let label = format!("{percent}%");
                    if mode_button(
                        ui,
                        &label,
                        self.resolution_percent == percent,
                        tab_width,
                        30.0,
                        !working,
                    ) {
                        self.resolution_percent = percent;
                    }
                }
            });
            let note = match source_info {
                Some(info) => {
                    let (width, height) =
                        scaled_dimensions(info.width, info.height, self.resolution_percent);
                    format!("Output: {width}x{height}")
                }
                None if self.resolution_percent >= 100 => "Output: source resolution".to_string(),
                None => format!("Output: {}% of source resolution", self.resolution_percent),
            };
            ui.label(mono(note, 10.0, MUTED));
        });
    }

    fn draw_compress(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, height: f32) {
        let working = self.is_working();
        let enabled = self.input_path.is_some() && !working;
        let label = if working {
            format!("COMPRESSING... {:.0}%", self.displayed_progress * 100.0)
        } else {
            "COMPRESS".to_string()
        };
        if accent_button(
            ui,
            &label,
            enabled,
            vec2(ui.available_width(), height),
            if working { 15.0 } else { 18.0 },
        ) {
            self.start_compression(ctx);
        }
    }

    fn draw_progress(&self, ui: &mut egui::Ui) {
        let percent = self.displayed_progress.clamp(0.0, 1.0) * 100.0;
        tactical_card(ui, ACCENT, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 5.0;
            ui.horizontal(|ui| {
                ui.label(mono("ENCODING", 10.5, MUTED).strong());
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    ui.label(mono(format!("{percent:.0}%"), 14.0, ACCENT_HOT).strong());
                });
            });
            let (bar, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 12.0), egui::Sense::hover());
            paint_progress_bar(ui.painter(), bar, self.displayed_progress);
            let label = if self.status_label.trim().is_empty() {
                "Preparing...".to_string()
            } else {
                self.status_label.clone()
            };
            ui.add(egui::Label::new(mono(label, 10.0, MUTED)).truncate());
        });
    }
}

fn draw_done(ui: &mut egui::Ui, result: &JobResult) {
    tactical_card(ui, ACCENT, |ui| {
        ui.set_min_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 5.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            ui.label(mono("COMPLETE", 11.0, ACCENT_HOT).strong());
            if result.input_bytes > 0 {
                let ratio = result.output_bytes as f64 / result.input_bytes as f64 * 100.0;
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    ui.label(mono(format!("{ratio:.1}% of original"), 10.0, MUTED));
                });
            }
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 7.0;
            ui.label(
                mono(
                    format!(
                        "{} -> {}",
                        format_bytes(result.input_bytes),
                        format_bytes(result.output_bytes)
                    ),
                    13.5,
                    TEXT,
                )
                .strong(),
            );
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                let open = egui::Button::new(mono("Open Output Folder", 10.0, TEXT))
                    .corner_radius(CornerRadius::ZERO)
                    .min_size(vec2(154.0, 28.0));
                if ui.add(open).clicked() {
                    open_output_folder(&result.output);
                }
            });
        });
        let method = if result.attempts > 1 {
            format!("{} // {} attempts", result.method, result.attempts)
        } else {
            result.method.clone()
        };
        let detail = format!("{method} // {}", result.output.display());
        let detail_label = ui.add(egui::Label::new(mono(&detail, 9.5, MUTED)).truncate());
        detail_label.on_hover_text(detail);
    });
}

fn draw_error(ui: &mut egui::Ui, message: &str) {
    let response = egui::Frame::new()
        .fill(ERROR_FILL)
        .stroke(Stroke::new(1.0, ERROR_BORDER))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(egui::Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.label(mono("ERROR", 11.0, ACCENT).strong());
                ui.label(mono("COMPRESSION FAILED", 12.0, ERROR).strong());
            });
            let clipped = elide(message, 150);
            let label = ui.add(egui::Label::new(mono(&clipped, 10.3, TEXT)).wrap());
            if clipped != message {
                label.on_hover_text(message);
            }
        });
    let rect = response.response.rect;
    let painter = ui.painter();
    painter.line_segment(
        [
            rect.left_top() + vec2(1.0, 1.0),
            rect.right_top() + vec2(-1.0, 1.0),
        ],
        Stroke::new(1.0, PANEL_SHADOW),
    );
    draw_corner_brackets(painter, rect, ACCENT_DARK, BRACKET_ARM, 1.5);
}

#[derive(Debug, Clone, Copy)]
enum CalloutSide {
    Left,
    Right,
}

struct CalloutSpec {
    anchor: Pos2,
    edge_x: f32,
    text_y: f32,
    side: CalloutSide,
    tag: &'static str,
    value: String,
    tag_color: Color32,
    value_color: Color32,
    line_color: Color32,
    font_size: f32,
}

fn draw_herschel_callout(painter: &egui::Painter, spec: &CalloutSpec) {
    let font = FontId::monospace(spec.font_size);
    let tag_galley = painter.layout_no_wrap(spec.tag.to_string(), font.clone(), spec.tag_color);
    let val_galley = painter.layout_no_wrap(spec.value.clone(), font, spec.value_color);
    let tag_w = tag_galley.size().x;
    let val_w = val_galley.size().x;
    let gap = 7.0;
    let total = tag_w + gap + val_w;
    let text_h = tag_galley.size().y;
    let text_x = match spec.side {
        CalloutSide::Left => spec.edge_x,
        CalloutSide::Right => spec.edge_x - total,
    };
    let shelf_y = spec.text_y + text_h + 1.0;
    let shelf_len = total.max(40.0);
    let (outer_x, inner_x) = match spec.side {
        CalloutSide::Left => (spec.edge_x, spec.edge_x + shelf_len),
        CalloutSide::Right => (spec.edge_x, spec.edge_x - shelf_len),
    };
    let top = pos2(text_x, spec.text_y);
    painter.galley(top, tag_galley, spec.tag_color);
    painter.galley(top + vec2(tag_w + gap, 0.0), val_galley, spec.value_color);

    let line = Stroke::new(1.0, spec.line_color);
    painter.line_segment([pos2(outer_x, shelf_y), pos2(inner_x, shelf_y)], line);
    painter.line_segment([pos2(outer_x, shelf_y), pos2(outer_x, shelf_y + 3.0)], line);
    let dir = if spec.anchor.y >= shelf_y - 1.0 {
        1.0
    } else {
        -1.0
    };
    let corner = pos2(inner_x, shelf_y + dir * 4.5);
    painter.line_segment(
        [pos2(inner_x, shelf_y), corner],
        Stroke::new(1.3, spec.line_color),
    );
    painter.line_segment([corner, spec.anchor], Stroke::new(1.1, spec.line_color));
    painter.circle_filled(spec.anchor, 3.4, PANEL);
    painter.circle_filled(spec.anchor, 2.1, spec.line_color);
}

fn draw_arc(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    start_deg: f32,
    end_deg: f32,
    stroke: Stroke,
) {
    let segments = (((end_deg - start_deg).abs()) / 6.0).ceil().max(2.0) as usize;
    let mut points = Vec::with_capacity(segments + 1);
    for step in 0..=segments {
        let t = step as f32 / segments as f32;
        let angle = (start_deg + (end_deg - start_deg) * t).to_radians();
        points.push(center + vec2(angle.cos() * radius, angle.sin() * radius));
    }
    painter.add(egui::Shape::line(points, stroke));
}

fn draw_corner_brackets(
    painter: &egui::Painter,
    rect: Rect,
    color: Color32,
    arm: f32,
    thickness: f32,
) {
    let r = rect.shrink(0.75);
    let arm = arm.min(r.width() * 0.5).min(r.height() * 0.5);
    if arm <= 0.0 {
        return;
    }
    let stroke = Stroke::new(thickness, color);
    let tl = r.left_top();
    let tr = r.right_top();
    let bl = r.left_bottom();
    let br = r.right_bottom();
    painter.line_segment([tl, pos2(tl.x + arm, tl.y)], stroke);
    painter.line_segment([tl, pos2(tl.x, tl.y + arm)], stroke);
    painter.line_segment([tr, pos2(tr.x - arm, tr.y)], stroke);
    painter.line_segment([tr, pos2(tr.x, tr.y + arm)], stroke);
    painter.line_segment([bl, pos2(bl.x + arm, bl.y)], stroke);
    painter.line_segment([bl, pos2(bl.x, bl.y - arm)], stroke);
    painter.line_segment([br, pos2(br.x - arm, br.y)], stroke);
    painter.line_segment([br, pos2(br.x, br.y - arm)], stroke);
}

fn paint_progress_bar(painter: &egui::Painter, rect: Rect, fraction: f32) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    painter.rect_filled(rect, CornerRadius::ZERO, TRACK);
    let fraction = fraction.clamp(0.0, 1.0);
    let fill_width = rect.width() * fraction;
    if fill_width > 0.5 {
        let fill = Rect::from_min_size(rect.min, vec2(fill_width, rect.height()));
        painter.rect_filled(fill, CornerRadius::ZERO, ACCENT);
        painter.line_segment(
            [
                pos2(fill.left() + 1.0, fill.top() + 1.5),
                pos2(fill.right() - 1.0, fill.top() + 1.5),
            ],
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 170, 170, 80)),
        );
        painter.line_segment(
            [
                pos2(fill.left() + 1.0, fill.bottom() - 1.5),
                pos2(fill.right() - 1.0, fill.bottom() - 1.5),
            ],
            Stroke::new(1.0, ACCENT_DARK),
        );
        if fill_width < rect.width() - 1.0 {
            painter.line_segment(
                [
                    pos2(fill.right() - 0.5, rect.top() + 1.0),
                    pos2(fill.right() - 0.5, rect.bottom() - 1.0),
                ],
                Stroke::new(1.5, ACCENT_HOT),
            );
        }
    }
    for index in 1..10 {
        let x = rect.left() + rect.width() * index as f32 / 10.0;
        painter.line_segment(
            [pos2(x, rect.top() + 1.0), pos2(x, rect.bottom() - 1.0)],
            Stroke::new(1.0, PANEL_SHADOW),
        );
    }
    painter.rect_stroke(
        rect,
        CornerRadius::ZERO,
        Stroke::new(1.0, BORDER_SOFT),
        StrokeKind::Inside,
    );
}

fn configure_style(ctx: &egui::Context) {
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        style.spacing.item_spacing = vec2(9.0, 5.0);
        style.spacing.button_padding = vec2(11.0, 5.0);
        style.spacing.interact_size = vec2(48.0, 24.0);
        style.spacing.icon_width = 16.0;
        style.spacing.icon_width_inner = 9.5;
        style.spacing.slider_rail_height = 5.0;
        for (text_style, size) in [
            (egui::TextStyle::Small, 11.0),
            (egui::TextStyle::Body, 13.0),
            (egui::TextStyle::Monospace, 12.5),
            (egui::TextStyle::Button, 13.0),
            (egui::TextStyle::Heading, 20.0),
        ] {
            style
                .text_styles
                .insert(text_style, FontId::new(size, FontFamily::Monospace));
        }
        let visuals = &mut style.visuals;
        visuals.panel_fill = BG;
        visuals.window_fill = BG;
        visuals.extreme_bg_color = FIELD_BG;
        visuals.faint_bg_color = Color32::from_rgb(0x17, 0x17, 0x1B);
        visuals.override_text_color = Some(TEXT);
        visuals.selection.bg_fill = ACCENT;
        visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
        visuals.hyperlink_color = ACCENT_HOT;
        visuals.widgets.noninteractive.bg_fill = PANEL;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        visuals.widgets.noninteractive.corner_radius = CornerRadius::ZERO;
        visuals.widgets.inactive.weak_bg_fill = CARD_ALT;
        visuals.widgets.inactive.bg_fill = TRACK;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
        visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x25, 0x20, 0x24);
        visuals.widgets.hovered.bg_fill = CARD_ALT;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);
        visuals.widgets.active.weak_bg_fill = ACCENT_DARK;
        visuals.widgets.active.bg_fill = ACCENT;
        visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT_HOT);
        visuals.widgets.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
        visuals.widgets.open.weak_bg_fill = CARD_ALT;
        visuals.widgets.open.bg_fill = ACCENT;
        visuals.widgets.open.bg_stroke = Stroke::new(1.0, ACCENT_HOVER);
        visuals.widgets.inactive.corner_radius = CornerRadius::ZERO;
        visuals.widgets.hovered.corner_radius = CornerRadius::ZERO;
        visuals.widgets.active.corner_radius = CornerRadius::ZERO;
        visuals.widgets.open.corner_radius = CornerRadius::ZERO;
    });
}

fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(egui::Margin::symmetric(12, 9))
}

fn tactical_card<R>(
    ui: &mut egui::Ui,
    accent: Color32,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let response = card_frame().show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 5.0;
        add_contents(ui)
    });
    let rect = response.response.rect;
    let painter = ui.painter();
    painter.line_segment(
        [
            rect.left_top() + vec2(1.0, 1.0),
            rect.right_top() + vec2(-1.0, 1.0),
        ],
        Stroke::new(1.0, PANEL_SHADOW),
    );
    draw_corner_brackets(painter, rect, accent, BRACKET_ARM, 1.5);
    response.inner
}

fn section_heading(ui: &mut egui::Ui, title: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (mark_rect, _) = ui.allocate_exact_size(vec2(4.0, 13.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(mark_rect, CornerRadius::ZERO, ACCENT);
        ui.label(mono(title, 11.0, TEXT).strong());
    });
}

fn mono(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text).monospace().size(size).color(color)
}

fn header_button(ui: &mut egui::Ui, label: &str, min_width: f32) -> egui::Response {
    ui.scope(|ui| {
        let widgets = &mut ui.style_mut().visuals.widgets;
        widgets.inactive.weak_bg_fill = Color32::from_rgba_unmultiplied(22, 22, 27, 220);
        widgets.hovered.weak_bg_fill = CARD_ALT;
        widgets.active.weak_bg_fill = ACCENT_DARK;
        widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER_SOFT);
        widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
        widgets.active.bg_stroke = Stroke::new(1.0, ACCENT_HOVER);
        ui.add(
            egui::Button::new(mono(label, 10.0, MUTED))
                .min_size(vec2(min_width, 26.0))
                .corner_radius(CornerRadius::ZERO),
        )
    })
    .inner
}

fn compact_opacity_slider(ui: &mut egui::Ui, value: &mut u8, slider_width: f32) {
    let group_width = slider_width + 78.0;
    ui.allocate_ui_with_layout(
        vec2(group_width, 26.0),
        egui::Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.spacing_mut().slider_width = slider_width;
            ui.label(mono("Opacity", 9.5, MUTED));
            ui.add(
                egui::Slider::new(value, 0..=100)
                    .show_value(false)
                    .trailing_fill(true),
            );
            ui.label(mono(format!("{}%", *value), 9.5, MUTED));
        },
    );
}

fn mode_button(
    ui: &mut egui::Ui,
    label: &str,
    selected: bool,
    width: f32,
    height: f32,
    enabled: bool,
) -> bool {
    let text = RichText::new(label)
        .monospace()
        .size(12.0)
        .strong()
        .color(if selected { Color32::WHITE } else { TEXT });
    ui.scope(|ui| {
        let widgets = &mut ui.style_mut().visuals.widgets;
        if selected {
            widgets.inactive.weak_bg_fill = ACCENT_DARK;
            widgets.hovered.weak_bg_fill = ACCENT;
            widgets.active.weak_bg_fill = ACCENT;
            widgets.inactive.bg_stroke = Stroke::new(1.0, ACCENT);
            widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_HOT);
            widgets.active.bg_stroke = Stroke::new(1.0, ACCENT_HOT);
        } else {
            widgets.inactive.weak_bg_fill = FIELD_BG;
            widgets.hovered.weak_bg_fill = CARD_ALT;
            widgets.active.weak_bg_fill = CARD_ALT;
            widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
            widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
            widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
        }
        ui.add_enabled(
            enabled,
            egui::Button::new(text)
                .min_size(vec2(width, height))
                .corner_radius(CornerRadius::ZERO),
        )
    })
    .inner
    .clicked()
}

fn accent_button(
    ui: &mut egui::Ui,
    label: &str,
    enabled: bool,
    min_size: Vec2,
    font_size: f32,
) -> bool {
    let (base, hover, pressed, text_color, border, hover_border) = if enabled {
        (
            ACCENT,
            ACCENT_HOVER,
            ACCENT_DARK,
            Color32::WHITE,
            ACCENT_DARK,
            Color32::from_rgb(0xFC, 0xA5, 0xA5),
        )
    } else {
        let dim = Color32::from_rgb(0x39, 0x15, 0x1A);
        (
            dim,
            dim,
            dim,
            Color32::from_rgb(0x8D, 0x5E, 0x66),
            Color32::from_rgb(0x5A, 0x1C, 0x24),
            Color32::from_rgb(0x5A, 0x1C, 0x24),
        )
    };
    let response = ui
        .scope(|ui| {
            let widgets = &mut ui.style_mut().visuals.widgets;
            widgets.inactive.weak_bg_fill = base;
            widgets.hovered.weak_bg_fill = hover;
            widgets.active.weak_bg_fill = pressed;
            widgets.inactive.bg_stroke = Stroke::new(1.0, border);
            widgets.hovered.bg_stroke = Stroke::new(1.0, hover_border);
            widgets.active.bg_stroke = Stroke::new(1.0, hover_border);
            ui.add_enabled(
                enabled,
                egui::Button::new(
                    RichText::new(label)
                        .monospace()
                        .size(font_size)
                        .strong()
                        .color(text_color),
                )
                .min_size(min_size)
                .corner_radius(CornerRadius::ZERO),
            )
        })
        .inner;
    if enabled {
        let rect = response.rect;
        let painter = ui.painter();
        painter.line_segment(
            [
                rect.left_top() + vec2(1.0, 2.0),
                rect.right_top() + vec2(-1.0, 2.0),
            ],
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 190, 190, 90)),
        );
        painter.line_segment(
            [
                rect.left_bottom() + vec2(1.0, -3.0),
                rect.right_bottom() + vec2(-1.0, -3.0),
            ],
            Stroke::new(2.0, ACCENT_DARK),
        );
    }
    response.clicked()
}

fn pick_video_file() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Select a video file")
        .add_filter(
            "Video files",
            &[
                "mp4", "m4v", "mov", "mkv", "webm", "avi", "wmv", "flv", "ts", "mts", "m2ts",
                "mpg", "mpeg", "3gp",
            ],
        )
        .add_filter("All files", &["*"])
        .pick_file()
}

fn default_output_filename(input: &Path) -> String {
    let stem = input
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .filter(|stem| !stem.is_empty())
        .unwrap_or_else(|| "video".to_string());
    format!("{stem}_vvise.mp4")
}

fn default_output_folder(input: &Path) -> PathBuf {
    match input.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    }
}

fn validate_output_filename(name: &str) -> Result<&str, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("Enter an output file name.".to_string());
    }
    let mut components = Path::new(trimmed).components();
    match (components.next(), components.next()) {
        (Some(std::path::Component::Normal(_)), None) => Ok(trimmed),
        _ => Err("Output name must be a file name, not a folder path.".to_string()),
    }
}

fn open_output_folder(output: &Path) {
    let folder = output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe")
            .arg(folder)
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(folder).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(folder).spawn();
    }
}
impl VviseApp {
    fn draw_two_column_body(&mut self, parent: &mut egui::Ui, body: Rect, ctx: &egui::Context) {
        let gap = COLUMN_GAP;
        let (col_w, right_w) = column_widths(body.width());
        let left_rect = Rect::from_min_size(body.min, vec2(col_w, body.height()));
        let right_x = left_rect.right() + gap;
        let right_rect =
            Rect::from_min_size(pos2(right_x, body.top()), vec2(right_w, body.height()));
        {
            let mut left_ui = parent.new_child(
                UiBuilder::new()
                    .id_salt("vvise_left_column")
                    .max_rect(left_rect)
                    .layout(egui::Layout::top_down(Align::Min)),
            );
            left_ui.spacing_mut().item_spacing.y = 0.0;
            self.draw_left_column(&mut left_ui, body.height());
        }
        {
            let mut right_ui = parent.new_child(
                UiBuilder::new()
                    .id_salt("vvise_right_column")
                    .max_rect(right_rect)
                    .layout(egui::Layout::top_down(Align::Min)),
            );
            right_ui.spacing_mut().item_spacing.y = 0.0;
            if body.height() < RIGHT_COLUMN_SCROLL_THRESHOLD {
                egui::ScrollArea::vertical()
                    .id_salt("vvise_right_scroll")
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
                    .max_height(body.height())
                    .show(&mut right_ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        self.draw_right_column(ui, body.height(), ctx);
                        ui.add_space(10.0);
                    });
            } else {
                self.draw_right_column(&mut right_ui, body.height(), ctx);
            }
        }
    }

    fn draw_left_column(&mut self, ui: &mut egui::Ui, body_height: f32) {
        let gap = 10.0;
        let has_card = self.has_status_card();
        let reserve = match &self.job {
            JobState::Working => 88.0,
            JobState::Done(_) => 108.0,
            JobState::Failed(_) => 98.0,
            JobState::Idle => 0.0,
        };
        let drop_height = if has_card {
            (body_height - gap - reserve).max(200.0)
        } else {
            body_height
        };
        self.draw_drop_zone(ui, drop_height);
        if has_card {
            ui.add_space(gap);
            match &self.job {
                JobState::Working => self.draw_progress(ui),
                JobState::Done(result) => draw_done(ui, result),
                JobState::Failed(message) => draw_error(ui, message),
                JobState::Idle => {}
            }
        }
    }

    fn draw_right_column(&mut self, ui: &mut egui::Ui, body_height: f32, ctx: &egui::Context) {
        let column_bottom = ui.cursor().top() + body_height;
        self.draw_output(ui);
        ui.add_space(10.0);
        self.draw_settings(ui);
        ui.add_space(10.0);
        self.draw_resolution(ui);
        let button_height = 58.0;
        let remaining = column_bottom - ui.cursor().top();
        let gap = (remaining - button_height).max(10.0);
        ui.add_space(gap);
        self.draw_compress(ui, ctx, button_height);
    }

    fn draw_single_column(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.draw_drop_zone(ui, 292.0);
        if self.has_status_card() {
            ui.add_space(10.0);
            match &self.job {
                JobState::Working => self.draw_progress(ui),
                JobState::Done(result) => draw_done(ui, result),
                JobState::Failed(message) => draw_error(ui, message),
                JobState::Idle => {}
            }
        }
        ui.add_space(10.0);
        self.draw_output(ui);
        ui.add_space(10.0);
        self.draw_settings(ui);
        ui.add_space(10.0);
        self.draw_resolution(ui);
        ui.add_space(10.0);
        self.draw_compress(ui, ctx, 58.0);
    }

    fn draw_status_bar(&self, painter: &egui::Painter, rect: Rect, ctx: &egui::Context) {
        painter.rect_filled(rect, CornerRadius::ZERO, PANEL);
        painter.line_segment(
            [
                rect.left_top() + vec2(1.0, 1.0),
                rect.right_top() + vec2(-1.0, 1.0),
            ],
            Stroke::new(1.0, PANEL_SHADOW),
        );
        painter.rect_stroke(
            rect,
            CornerRadius::ZERO,
            Stroke::new(1.0, BORDER),
            StrokeKind::Inside,
        );
        painter.rect_filled(
            Rect::from_min_size(rect.min + vec2(1.0, 1.0), vec2(3.0, rect.height() - 2.0)),
            CornerRadius::ZERO,
            ACCENT,
        );

        let working = self.is_working();
        let time = ctx.input(|input| input.time);
        let pulse = ((time * 5.0).sin() * 0.5 + 0.5) as f32;
        let (status_text, status_color) = match &self.job {
            JobState::Idle => ("READY".to_string(), ACCENT_HOT),
            JobState::Working => (
                format!("COMPRESSING {:.0}%", self.displayed_progress * 100.0),
                ACCENT_HOT,
            ),
            JobState::Done(_) => ("COMPLETE".to_string(), ACCENT_HOT),
            JobState::Failed(_) => ("ERROR".to_string(), ERROR),
        };
        let dot_color = if working {
            if pulse > 0.5 { ACCENT_HOT } else { ACCENT_DARK }
        } else if matches!(self.job, JobState::Failed(_)) {
            ERROR
        } else if matches!(self.job, JobState::Done(_)) {
            ACCENT
        } else if matches!(self.job, JobState::Idle) {
            ACCENT_HOVER
        } else {
            ACCENT_DARK
        };
        let dot = Rect::from_center_size(pos2(rect.left() + 17.0, rect.center().y), vec2(6.0, 6.0));
        painter.rect_filled(dot, CornerRadius::ZERO, dot_color);

        let font = FontId::monospace(11.0);
        let brand = painter.layout_no_wrap("VVise".to_string(), font.clone(), TEXT);
        let slash = painter.layout_no_wrap(" // ".to_string(), font.clone(), MUTED);
        let status = painter.layout_no_wrap(status_text, font, status_color);
        let x0 = rect.left() + 29.0;
        let top = rect.center().y - brand.size().y * 0.5;
        let brand_w = brand.size().x;
        let slash_w = slash.size().x;
        painter.galley(pos2(x0, top), brand, TEXT);
        painter.galley(pos2(x0 + brand_w, top), slash, MUTED);
        painter.galley(
            pos2(x0 + brand_w + slash_w, top),
            status.clone(),
            status_color,
        );
        let left_used = brand_w + slash_w + status.size().x;

        let size_mb = if self.size_mb.is_finite() {
            self.size_mb.clamp(1.0, 100_000.0)
        } else {
            20.0
        };
        let mode_summary = match self.mode {
            InputMode::TargetSize => format!("TARGET {size_mb:.1} MB"),
            InputMode::Quality => format!("CRF {}", self.crf),
        };
        let right_text = if working && !self.status_label.trim().is_empty() {
            format!(
                "{} // {:.0}%",
                self.status_label.trim(),
                self.displayed_progress * 100.0
            )
        } else {
            format!("{mode_summary} // SCALE {}%", self.resolution_percent)
        };
        let right_space = rect.width() - 29.0 - left_used - 40.0;
        let max_chars = ((right_space / (10.0 * 0.61)).max(8.0)) as usize;
        let right_clipped = elide(&right_text, max_chars);
        painter.text(
            pos2(rect.right() - 12.0, rect.center().y),
            Align2::RIGHT_CENTER,
            right_clipped,
            FontId::monospace(10.0),
            MUTED,
        );
    }
}

fn paint_vignette(painter: &egui::Painter, rect: Rect) {
    let center = rect.center();
    let corner = Color32::from_rgba_unmultiplied(0, 0, 0, 64);
    let edge = Color32::from_rgba_unmultiplied(0, 0, 0, 30);
    let clear = Color32::from_rgba_unmultiplied(0, 0, 0, 0);

    let xs = [rect.left(), center.x, rect.right()];
    let ys = [rect.top(), center.y, rect.bottom()];
    let colors = [
        [corner, edge, corner],
        [edge, clear, edge],
        [corner, edge, corner],
    ];

    let mut mesh = egui::Mesh::default();
    for (row, y) in ys.into_iter().enumerate() {
        for (col, x) in xs.into_iter().enumerate() {
            mesh.colored_vertex(pos2(x, y), colors[row][col]);
        }
    }
    for triangle in [
        [0, 1, 4],
        [1, 2, 4],
        [2, 5, 4],
        [5, 8, 4],
        [8, 7, 4],
        [7, 6, 4],
        [6, 3, 4],
        [3, 0, 4],
    ] {
        mesh.add_triangle(triangle[0], triangle[1], triangle[2]);
    }
    painter.add(mesh);
}

fn paint_background(
    painter: &egui::Painter,
    rect: Rect,
    grain: &egui::TextureHandle,
    background: Option<(&egui::TextureHandle, u8)>,
) {
    painter.rect_filled(rect, CornerRadius::ZERO, BG);
    let grain_uv = Rect::from_min_size(Pos2::ZERO, rect.size() / GRAIN_TILE);
    if let Some((background, opacity_percent)) = background {
        let uv = aspect_fill_uv(background.resolution_vec2(), rect.size());
        painter.image(
            background.id(),
            rect,
            uv,
            background_image_tint(opacity_percent),
        );
        painter.image(grain.id(), rect, grain_uv, grain_over_background_tint());
    } else {
        painter.image(grain.id(), rect, grain_uv, Color32::WHITE);
    }
    paint_vignette(painter, rect);
}

impl eframe::App for VviseApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_worker(&ctx);

        if !self.is_working()
            && let Some(path) = ctx.input(|input| {
                input
                    .raw
                    .dropped_files
                    .iter()
                    .map(|file| file.path().to_path_buf())
                    .next()
            })
        {
            self.set_input(path);
        }

        if self.is_working() {
            if self.target_progress + 0.002 < self.displayed_progress {
                self.displayed_progress = self.target_progress;
            } else if self.displayed_progress < self.target_progress {
                let difference = self.target_progress - self.displayed_progress;
                self.displayed_progress += (difference * 0.2).max(0.0015);
                if self.target_progress - self.displayed_progress < 0.001 {
                    self.displayed_progress = self.target_progress;
                }
            }
            ctx.request_repaint_after(Duration::from_millis(16));
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::ZERO))
            .show(ui, |ui| {
                let full = ui.max_rect();
                paint_background(
                    ui.painter(),
                    full,
                    &self.grain,
                    self.background_image
                        .as_ref()
                        .map(|image| (image, self.background_opacity)),
                );
                let container = container_rect(full);
                let status_rect = Rect::from_min_size(
                    pos2(container.left(), container.bottom() - STATUS_BAR_HEIGHT),
                    vec2(container.width(), STATUS_BAR_HEIGHT),
                );
                let main_rect = Rect::from_min_max(
                    container.min,
                    pos2(container.right(), status_rect.top() - 8.0),
                );
                self.draw_status_bar(ui.painter(), status_rect, &ctx);

                match layout_mode(main_rect.width()) {
                    LayoutMode::TwoColumn => {
                        let mut main_ui = ui.new_child(
                            UiBuilder::new()
                                .id_salt("vvise_main_two")
                                .max_rect(main_rect)
                                .layout(egui::Layout::top_down(Align::Min)),
                        );
                        self.draw_header(&mut main_ui, &ctx);
                        let available_height = main_ui.available_height();
                        let body_top = main_ui.cursor().top();
                        let body_rect = Rect::from_min_size(
                            pos2(main_rect.left(), body_top),
                            vec2(main_rect.width(), available_height),
                        );
                        self.draw_two_column_body(&mut main_ui, body_rect, &ctx);
                    }
                    LayoutMode::SingleColumn => {
                        let mut main_ui = ui.new_child(
                            UiBuilder::new()
                                .id_salt("vvise_main_single")
                                .max_rect(main_rect)
                                .layout(egui::Layout::top_down(Align::Min)),
                        );
                        self.draw_header(&mut main_ui, &ctx);
                        let scroll_height = main_ui.available_height();
                        egui::ScrollArea::vertical()
                            .id_salt("vvise_single_scroll")
                            .auto_shrink([false, false])
                            .max_height(scroll_height)
                            .show(&mut main_ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                self.draw_single_column(ui, &ctx);
                                ui.add_space(10.0);
                            });
                    }
                }
            });
    }
}

fn run_job(
    input: &Path,
    output: &Path,
    crf: u8,
    max_size: Option<u64>,
    scale_percent: u8,
    gpu: bool,
    progress: &ChannelProgress,
) -> Result<JobResult, String> {
    let input_bytes = fs::metadata(input).map(|meta| meta.len()).unwrap_or(0);
    let info = probe::probe_video(input).map_err(|error| format!("{error:#}"))?;
    let options = CompressOptions {
        input,
        output,
        info: &info,
        crf,
        max_size,
        scale_percent,
        gpu,
        force: true,
    };
    let summary = compress::compress_video_with_progress(&options, progress)
        .map_err(|error| format!("{error:#}"))?;
    let scale_note = if scale_percent < compress::MAX_SCALE_PERCENT {
        format!(" · {scale_percent}% scale")
    } else {
        String::new()
    };
    let method = match summary.target_video_bps {
        Some(video_bps) if summary.encoder.is_hardware() => format!(
            "{} single-pass, {} kbps target{scale_note}",
            summary.encoder.ffmpeg_name(),
            video_bps / 1000
        ),
        Some(video_bps) => format!(
            "libx264 two-pass, {} kbps target{scale_note}",
            video_bps / 1000
        ),
        None => format!("{}, CRF {crf}{scale_note}", summary.encoder.ffmpeg_name()),
    };

    Ok(JobResult {
        output: output.to_path_buf(),
        output_bytes: summary.output_bytes,
        input_bytes,
        method,
        attempts: summary.attempts,
    })
}

struct ProgressState {
    total_ms: u64,
    position_ms: u64,
    label: String,
}

struct ChannelProgress {
    tx: Sender<WorkerMessage>,
    ctx: egui::Context,
    state: Mutex<ProgressState>,
}

impl ChannelProgress {
    fn new(tx: Sender<WorkerMessage>, ctx: egui::Context) -> Self {
        Self {
            tx,
            ctx,
            state: Mutex::new(ProgressState {
                total_ms: 1,
                position_ms: 0,
                label: String::new(),
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ProgressState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn send(&self) {
        let state = self.lock();
        let fraction = if state.total_ms == 0 {
            0.0
        } else {
            (state.position_ms as f32 / state.total_ms as f32).clamp(0.0, 1.0)
        };
        let message = WorkerMessage::Progress {
            fraction,
            label: state.label.clone(),
        };
        drop(state);
        let _ = self.tx.send(message);
        self.ctx.request_repaint();
    }
}

impl ProgressSink for ChannelProgress {
    fn begin(&self, total_ms: u64) {
        let mut state = self.lock();
        state.total_ms = total_ms.max(1);
        state.position_ms = 0;
        drop(state);
        self.send();
    }

    fn set_position(&self, position_ms: u64) {
        self.lock().position_ms = position_ms;
        self.send();
    }

    fn set_message(&self, message: &str) {
        self.lock().label = message.to_string();
        self.send();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_file_sizes() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1_500), "1.5 KB");
        assert_eq!(format_bytes(20_000_000), "20.0 MB");
        assert_eq!(format_bytes(1_250_000_000), "1.25 GB");
    }

    #[test]
    fn formats_durations() {
        assert_eq!(format_duration(0.0), "--:--");
        assert_eq!(format_duration(f64::NAN), "--:--");
        assert_eq!(format_duration(5.9), "00:05");
        assert_eq!(format_duration(65.0), "01:05");
        assert_eq!(format_duration(3_661.0), "1:01:01");
    }

    #[test]
    fn elides_long_file_names() {
        assert_eq!(elide("clip.mp4", 12), "clip.mp4");
        assert_eq!(elide("a very long video file name.mp4", 12), "a very lo...");
    }

    #[test]
    fn layout_switches_to_two_columns_at_720px() {
        assert_eq!(layout_mode(719.9), LayoutMode::SingleColumn);
        assert_eq!(layout_mode(720.0), LayoutMode::TwoColumn);
        assert_eq!(layout_mode(900.0), LayoutMode::TwoColumn);
    }

    #[test]
    fn container_is_centered_and_capped() {
        let fullscreen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1920.0, 1080.0));
        let container = container_rect(fullscreen);
        assert_eq!(container.width(), 1080.0);
        assert_eq!(container.height(), 660.0);
        assert!((container.center().x - fullscreen.center().x).abs() < 0.01);
        assert!((container.center().y - fullscreen.center().y).abs() < 0.01);

        let default_window = Rect::from_min_size(pos2(0.0, 0.0), vec2(760.0, 580.0));
        let container = container_rect(default_window);
        assert_eq!(container.width(), 736.0);
        assert_eq!(container.height(), 560.0);
        assert!((container.center().x - default_window.center().x).abs() < 0.01);
        assert!((container.center().y - default_window.center().y).abs() < 0.01);
    }

    #[test]
    fn columns_favor_the_left_input_at_54_percent() {
        let (left, right) = column_widths(1000.0);
        assert_eq!(left, 532.0);
        assert_eq!(right, 454.0);
        assert!((left / (left + right) - LEFT_COLUMN_FRACTION).abs() < 0.002);
        assert_eq!(column_widths(0.0), (0.0, 0.0));
    }

    #[test]
    fn background_opacity_maps_to_alpha() {
        assert_eq!(DEFAULT_BACKGROUND_OPACITY, 30);
        assert_eq!(background_alpha(0), 0);
        assert_eq!(background_alpha(30), 77);
        assert_eq!(background_alpha(100), 255);
        assert_eq!(background_alpha(150), 255);
    }

    #[test]
    fn background_aspect_fill_crops_without_stretching() {
        let exact = aspect_fill_uv(vec2(200.0, 100.0), vec2(400.0, 200.0));
        assert!(exact.min.x.abs() < 1e-6 && exact.min.y.abs() < 1e-6);
        assert!((exact.max.x - 1.0).abs() < 1e-6 && (exact.max.y - 1.0).abs() < 1e-6);

        let wide = aspect_fill_uv(vec2(200.0, 100.0), vec2(100.0, 100.0));
        assert!((wide.min.x - 0.25).abs() < 1e-6 && (wide.max.x - 0.75).abs() < 1e-6);
        assert!(wide.min.y.abs() < 1e-6 && (wide.max.y - 1.0).abs() < 1e-6);

        let tall = aspect_fill_uv(vec2(100.0, 200.0), vec2(100.0, 100.0));
        assert!(tall.min.x.abs() < 1e-6 && (tall.max.x - 1.0).abs() < 1e-6);
        assert!((tall.min.y - 0.25).abs() < 1e-6 && (tall.max.y - 0.75).abs() < 1e-6);
    }

    #[test]
    fn decodes_background_images_and_caps_dimensions() {
        let pixels = image::RgbaImage::from_pixel(4, 2, image::Rgba([12, 34, 56, 255]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(pixels)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();

        let decoded = decode_background_image(&bytes, 64).unwrap();
        assert_eq!(decoded.resolution(), [4, 2]);
        assert_eq!(
            decoded.pixels()[0],
            Color32::from_rgba_unmultiplied(12, 34, 56, 255)
        );

        let capped = decode_background_image(&bytes, 2).unwrap();
        assert!(capped.resolution()[0] <= 2 && capped.resolution()[1] <= 2);
    }

    #[test]
    fn scaled_dimensions_match_even_dimension_scale_filter() {
        assert_eq!(scaled_dimensions(1920, 1080, 100), (1920, 1080));
        assert_eq!(scaled_dimensions(1919, 1079, 100), (1918, 1078));
        assert_eq!(scaled_dimensions(1920, 1080, 50), (960, 540));
        assert_eq!(scaled_dimensions(320, 240, 50), (160, 120));
        assert_eq!(scaled_dimensions(641, 359, 25), (160, 88));
    }

    #[test]
    fn film_grain_is_dirty_industrial_256px_tile() {
        let grain = generate_film_grain();
        assert_eq!(grain.resolution(), [256, 256]);
        assert_eq!(grain.pixels().len(), 256 * 256);
        assert_eq!(grain, generate_film_grain());

        let mut total_luma = 0u64;
        let mut min_luma = u32::MAX;
        let mut max_luma = 0u32;
        let mut dust_specks = 0u32;
        for pixel in grain.pixels() {
            let luma = u32::from(pixel.r()) + u32::from(pixel.g()) + u32::from(pixel.b());
            total_luma += u64::from(luma);
            min_luma = min_luma.min(luma);
            max_luma = max_luma.max(luma);
            if pixel.r() > 90 || pixel.r() < 14 || (pixel.r() > pixel.b() + 8) {
                dust_specks += 1;
            }
        }
        let average_luma = total_luma as f64 / (grain.pixels().len() * 3) as f64;
        assert!(
            (26.0..40.0).contains(&average_luma),
            "average luma {average_luma}"
        );
        assert!(min_luma < 60 && max_luma > 150);
        assert!(dust_specks > 50);

        // Scanline rows are visibly darker than the rows between them.
        let row_mean = |row: usize| -> f64 {
            let mut sum = 0u64;
            for x in 0..GRAIN_SIZE {
                let pixel = grain.pixels()[row * GRAIN_SIZE + x];
                sum += u64::from(pixel.r()) + u64::from(pixel.g()) + u64::from(pixel.b());
            }
            sum as f64 / (GRAIN_SIZE * 3) as f64
        };
        let scan_mean = (0..GRAIN_SIZE)
            .filter(|row| row % 4 == 0)
            .map(row_mean)
            .sum::<f64>()
            / 64.0;
        let lit_mean = (0..GRAIN_SIZE)
            .filter(|row| row % 4 == 2)
            .map(row_mean)
            .sum::<f64>()
            / 64.0;
        assert!(
            scan_mean + 4.0 < lit_mean,
            "scanline {scan_mean} vs lit {lit_mean}"
        );
    }

    #[test]
    fn default_output_name_uses_the_input_stem() {
        assert_eq!(
            default_output_filename(Path::new("clips/holiday.mov")),
            "holiday_vvise.mp4"
        );
        assert_eq!(
            default_output_filename(Path::new("C:\\clips\\clip.final.mkv")),
            "clip.final_vvise.mp4"
        );
        assert_eq!(default_output_filename(Path::new("clip")), "clip_vvise.mp4");
    }

    #[test]
    fn validates_output_file_names() {
        assert_eq!(
            validate_output_filename("  holiday_vvise.mp4  "),
            Ok("holiday_vvise.mp4")
        );
        assert!(validate_output_filename("").is_err());
        assert!(validate_output_filename("   ").is_err());
        assert!(validate_output_filename("folder/clip.mp4").is_err());
        assert!(validate_output_filename("..").is_err());
    }

    #[test]
    fn default_output_folder_is_the_input_folder() {
        assert_eq!(
            default_output_folder(Path::new("clips/holiday.mov")),
            PathBuf::from("clips")
        );
        assert!(default_output_folder(Path::new("holiday.mov")).is_absolute());
    }
}
