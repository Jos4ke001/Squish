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
const HEADER_SINGLE_ROW_MIN_WIDTH: f32 = 680.0;
const HEADER_VERSION_MIN_WIDTH: f32 = 760.0;
const HEADER_SUBTITLE_MIN_WIDTH: f32 = 900.0;
const ACCENT_CRIMSON: Color32 = Color32::from_rgb(0xE1, 0x1D, 0x48); // #E11D48
const ACCENT_CRIMSON_HOVER: Color32 = Color32::from_rgb(0xF4, 0x3F, 0x5E); // #F43F5E
const ACCENT_CRIMSON_DARK: Color32 = Color32::from_rgb(0x88, 0x13, 0x37); // #881337

fn background_alpha(opacity_percent: u8) -> u8 {
    ((u16::from(opacity_percent.min(100)) * 255 + 50) / 100) as u8
}

fn background_image_tint(opacity_percent: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(255, 255, 255, background_alpha(opacity_percent))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThemeMode {
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThemeIcon {
    Sun,
    Moon,
}

impl ThemeMode {
    fn toggled(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }

    fn toggle_icon(self) -> ThemeIcon {
        match self {
            Self::Dark => ThemeIcon::Sun,
            Self::Light => ThemeIcon::Moon,
        }
    }

    fn toggle_tooltip(self) -> &'static str {
        match self {
            Self::Dark => "Switch to light theme",
            Self::Light => "Switch to dark theme",
        }
    }

    fn default_background(self) -> BackgroundStyle {
        match self {
            Self::Dark => BackgroundStyle::DirtyGray,
            Self::Light => BackgroundStyle::DirtySnow,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BackgroundStyle {
    DirtyGray,
    VoidDust,
    DirtySnow,
    MicroGrid,
}

impl BackgroundStyle {
    const ALL: [Self; 4] = [
        Self::DirtyGray,
        Self::VoidDust,
        Self::DirtySnow,
        Self::MicroGrid,
    ];
    const COUNT: usize = 4;

    fn index(self) -> usize {
        match self {
            Self::DirtyGray => 0,
            Self::VoidDust => 1,
            Self::DirtySnow => 2,
            Self::MicroGrid => 3,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::DirtyGray => "Dirty Gray",
            Self::VoidDust => "Void Dust",
            Self::DirtySnow => "Dirty Snow",
            Self::MicroGrid => "Micro Grid",
        }
    }

    fn texture_name(self) -> &'static str {
        match self {
            Self::DirtyGray => "vvise_bg_dirty_gray",
            Self::VoidDust => "vvise_bg_void_dust",
            Self::DirtySnow => "vvise_bg_dirty_snow",
            Self::MicroGrid => "vvise_bg_micro_grid",
        }
    }

    fn base_color(self) -> Color32 {
        match self {
            Self::DirtyGray => Color32::from_rgb(0x20, 0x20, 0x24), // #202024
            Self::VoidDust => Color32::from_rgb(0x0B, 0x0B, 0x0D),  // #0B0B0D
            Self::DirtySnow => Color32::from_rgb(0xDC, 0xDC, 0xE0), // #DCDCE0
            Self::MicroGrid => Color32::from_rgb(0x1A, 0x1A, 0x1E), // #1A1A1E
        }
    }

    /// Every background preset owns a single harmonized foreground theme so
    /// the canvas and the UI chrome can never clash.
    fn theme(self) -> ThemeMode {
        match self {
            Self::DirtySnow => ThemeMode::Light,
            Self::DirtyGray | Self::VoidDust | Self::MicroGrid => ThemeMode::Dark,
        }
    }

    fn overlay_alpha(self) -> u8 {
        match self {
            Self::DirtyGray => 160,
            Self::VoidDust => 140,
            Self::DirtySnow => 70,
            Self::MicroGrid => 120,
        }
    }

    fn overlay_tint(self) -> Color32 {
        Color32::from_rgba_unmultiplied(255, 255, 255, self.overlay_alpha())
    }
}

#[derive(Debug, Clone, Copy)]
struct Palette {
    theme: ThemeMode,
    bg: Color32,
    panel: Color32,
    panel_shadow: Color32,
    field_bg: Color32,
    card_alt: Color32,
    border: Color32,
    border_soft: Color32,
    track: Color32,
    accent: Color32,
    accent_dark: Color32,
    accent_hover: Color32,
    accent_hot: Color32,
    text: Color32,
    muted: Color32,
    faint: Color32,
    error: Color32,
    error_border: Color32,
    error_fill: Color32,
    active_fill: Color32,
    loaded_fill: Color32,
    card_bracket: Color32,
    hover_fill: Color32,
    header_button_fill: Color32,
    header_button_solid: Color32,
    header_button_hover: Color32,
    header_button_active: Color32,
    accent_disabled_fill: Color32,
    accent_disabled_text: Color32,
    accent_disabled_border: Color32,
    progress_grid: Color32,
    progress_highlight: Color32,
    faint_bg: Color32,
    text_on_accent: Color32,
}

impl Palette {
    fn for_theme(theme: ThemeMode) -> Self {
        match theme {
            ThemeMode::Dark => Self {
                theme,
                bg: Color32::from_rgb(0x20, 0x20, 0x24), // #202024
                panel: Color32::from_rgb(0x14, 0x14, 0x17), // #141417
                panel_shadow: Color32::from_rgb(0x0A, 0x0A, 0x0C),
                field_bg: Color32::from_rgb(0x0F, 0x0F, 0x12),
                card_alt: Color32::from_rgb(0x1B, 0x1B, 0x20),
                border: Color32::from_rgb(0x38, 0x38, 0x40), // #383840
                border_soft: Color32::from_rgb(0x28, 0x28, 0x2F),
                track: Color32::from_rgb(0x19, 0x19, 0x1D),
                accent: ACCENT_CRIMSON,
                accent_dark: ACCENT_CRIMSON_DARK,
                accent_hover: ACCENT_CRIMSON_HOVER,
                accent_hot: Color32::from_rgb(0xFB, 0x71, 0x85),
                text: Color32::from_rgb(0xF4, 0xF4, 0xF5), // #F4F4F5
                muted: Color32::from_rgb(0x93, 0x92, 0x9A),
                faint: Color32::from_rgb(0x5F, 0x5E, 0x68),
                error: Color32::from_rgb(0xFB, 0x71, 0x85),
                error_border: Color32::from_rgb(0x9F, 0x12, 0x39),
                error_fill: Color32::from_rgb(0x24, 0x10, 0x16),
                active_fill: Color32::from_rgb(0x2A, 0x15, 0x1C),
                loaded_fill: Color32::from_rgb(0x19, 0x14, 0x18),
                card_bracket: ACCENT_CRIMSON_DARK,
                hover_fill: Color32::from_rgb(0x24, 0x1A, 0x1F),
                header_button_fill: Color32::from_rgba_unmultiplied(22, 22, 27, 220),
                header_button_solid: Color32::from_rgb(0x16, 0x16, 0x1B),
                header_button_hover: Color32::from_rgb(0x1B, 0x1B, 0x20),
                header_button_active: ACCENT_CRIMSON_DARK,
                accent_disabled_fill: Color32::from_rgb(0x39, 0x16, 0x20),
                accent_disabled_text: Color32::from_rgb(0x91, 0x66, 0x72),
                accent_disabled_border: Color32::from_rgb(0x5A, 0x1C, 0x2E),
                progress_grid: Color32::from_rgb(0x0A, 0x0A, 0x0C),
                progress_highlight: Color32::from_rgba_unmultiplied(255, 190, 204, 80),
                faint_bg: Color32::from_rgb(0x17, 0x17, 0x1B),
                text_on_accent: Color32::WHITE,
            },
            ThemeMode::Light => Self {
                theme,
                bg: Color32::from_rgb(0xDC, 0xDC, 0xE0), // #DCDCE0
                panel: Color32::from_rgb(0xFF, 0xFF, 0xFF), // #FFFFFF
                panel_shadow: Color32::from_rgb(0xE2, 0xE8, 0xF0),
                field_bg: Color32::from_rgb(0xF8, 0xFA, 0xFC),
                card_alt: Color32::from_rgb(0xF1, 0xF5, 0xF9),
                border: Color32::from_rgb(0xCB, 0xD5, 0xE1), // #CBD5E1
                border_soft: Color32::from_rgb(0xE2, 0xE8, 0xF0),
                track: Color32::from_rgb(0xE2, 0xE8, 0xF0),
                accent: ACCENT_CRIMSON,
                accent_dark: ACCENT_CRIMSON_DARK,
                accent_hover: ACCENT_CRIMSON_HOVER,
                accent_hot: Color32::from_rgb(0xBE, 0x12, 0x3C),
                text: Color32::from_rgb(0x09, 0x09, 0x0B), // #09090B
                muted: Color32::from_rgb(0x64, 0x74, 0x8B),
                faint: Color32::from_rgb(0x94, 0xA3, 0xB8),
                error: Color32::from_rgb(0xBE, 0x12, 0x3C),
                error_border: ACCENT_CRIMSON,
                error_fill: Color32::from_rgb(0xFF, 0xF1, 0xF2),
                active_fill: Color32::from_rgb(0xFF, 0xE4, 0xE6),
                loaded_fill: Color32::from_rgb(0xFF, 0xF1, 0xF2),
                card_bracket: ACCENT_CRIMSON,
                hover_fill: Color32::from_rgb(0xFF, 0xF1, 0xF2),
                header_button_fill: Color32::from_rgba_unmultiplied(255, 255, 255, 235),
                header_button_solid: Color32::from_rgb(0xFF, 0xFF, 0xFF),
                header_button_hover: Color32::from_rgb(0xFF, 0xF1, 0xF2),
                header_button_active: ACCENT_CRIMSON_DARK,
                accent_disabled_fill: Color32::from_rgb(0xF3, 0xD9, 0xDF),
                accent_disabled_text: Color32::from_rgb(0xB9, 0x8A, 0x96),
                accent_disabled_border: Color32::from_rgb(0xDB, 0xA9, 0xB6),
                progress_grid: Color32::from_rgb(0xE2, 0xE8, 0xF0),
                progress_highlight: Color32::from_rgba_unmultiplied(255, 235, 240, 90),
                faint_bg: Color32::from_rgb(0xEC, 0xEE, 0xF2),
                text_on_accent: Color32::WHITE,
            },
        }
    }

    /// Palette for the active background preset. Void Dust swaps the standard
    /// charcoal surfaces for deep obsidian so the panels sit seamlessly in the
    /// black starfield instead of reading as washed-out gray.
    fn for_style(style: BackgroundStyle) -> Self {
        let mut palette = Self::for_theme(style.theme());
        if style == BackgroundStyle::VoidDust {
            palette.bg = Color32::from_rgb(0x0B, 0x0B, 0x0D);
            palette.panel = Color32::from_rgb(0x0D, 0x0D, 0x11); // #0D0D11
            palette.panel_shadow = Color32::from_rgb(0x05, 0x05, 0x07);
            palette.field_bg = Color32::from_rgb(0x09, 0x09, 0x0C);
            palette.card_alt = Color32::from_rgb(0x12, 0x12, 0x17);
            palette.border = Color32::from_rgb(0x26, 0x26, 0x2E); // #26262E
            palette.border_soft = Color32::from_rgb(0x1B, 0x1B, 0x21);
            palette.track = Color32::from_rgb(0x0A, 0x0A, 0x0D);
            palette.header_button_fill = Color32::from_rgba_unmultiplied(13, 13, 17, 220);
            palette.header_button_solid = Color32::from_rgb(0x10, 0x10, 0x15);
            palette.header_button_hover = Color32::from_rgb(0x15, 0x15, 0x1B);
            palette.faint_bg = Color32::from_rgb(0x0E, 0x0E, 0x12);
        }
        palette
    }
}

fn header_single_row(available_width: f32) -> bool {
    available_width >= HEADER_SINGLE_ROW_MIN_WIDTH
}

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
    background_textures: [egui::TextureHandle; BackgroundStyle::COUNT],
    bg_style: BackgroundStyle,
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

struct XorShift(u32);

impl XorShift {
    fn new(seed: u32) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }
}

fn generate_background_texture(style: BackgroundStyle) -> egui::ColorImage {
    match style {
        BackgroundStyle::DirtyGray => generate_dirty_gray(),
        BackgroundStyle::VoidDust => generate_void_dust(),
        BackgroundStyle::DirtySnow => {
            generate_snow_grit(BackgroundStyle::DirtySnow.base_color(), 0x05A0_F1CE)
        }
        BackgroundStyle::MicroGrid => generate_micro_grid(),
    }
}

/// Deterministic 256x256 tileable dirty gray: heavy per-pixel noise over
/// #202024, coarse grime mottling, horizontal scanlines, faint scratches,
/// and subtle white dust specks.
fn generate_dirty_gray() -> egui::ColorImage {
    let mut rng = XorShift::new(0x5EED_1A7E);
    let mut coarse = [0i16; 16 * 16];
    for cell in &mut coarse {
        *cell = (rng.next() % 11) as i16 - 5;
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
            let sample = rng.next();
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
        let x = (rng.next() as usize) % GRAIN_SIZE;
        let y0 = (rng.next() as usize) % GRAIN_SIZE;
        let len = 6 + (rng.next() as usize) % 42;
        let bright = (rng.next() & 1) == 0;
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

    // Subtle white dust specks and dark grit.
    for _ in 0..200 {
        let index = (rng.next() as usize) % total;
        let color = match rng.next() % 20 {
            0..=7 => Color32::from_rgb(212, 212, 220),
            8..=12 => Color32::from_rgb(158, 158, 170),
            13..=16 => Color32::from_rgb(104, 104, 114),
            _ => Color32::from_rgb(8, 8, 10),
        };
        pixels[index] = color;
    }

    egui::ColorImage::new([GRAIN_SIZE, GRAIN_SIZE], pixels)
}

/// Deterministic 256x256 matte black void (#0B0B0D) with sparse fine white
/// dust specks.
fn generate_void_dust() -> egui::ColorImage {
    let mut rng = XorShift::new(0x0D_D057);
    let total = GRAIN_SIZE * GRAIN_SIZE;
    let mut pixels = Vec::with_capacity(total);
    for _ in 0..total {
        let sample = rng.next();
        let noise = (((sample & 0x0F) as i16) - 7) / 3;
        let tint = ((sample >> 8) & 0x03) as i16 - 1;
        let value = |base: i16, delta: i16| -> u8 { (base + noise + delta).clamp(0, 255) as u8 };
        pixels.push(Color32::from_rgb(
            value(11, 0),
            value(11, 0),
            value(13, tint),
        ));
    }

    for _ in 0..110 {
        let index = (rng.next() as usize) % total;
        pixels[index] = match rng.next() % 4 {
            0 => Color32::from_rgb(238, 238, 244),
            1 => Color32::from_rgb(204, 206, 216),
            2 => Color32::from_rgb(150, 152, 164),
            _ => Color32::from_rgb(242, 242, 248),
        };
    }

    egui::ColorImage::new([GRAIN_SIZE, GRAIN_SIZE], pixels)
}

/// Deterministic 256x256 tileable noise field for smooth blotches.
fn tile_noise_field(rng: &mut XorShift, cells: usize) -> Vec<f32> {
    (0..cells * cells)
        .map(|_| (rng.next() & 0xFF) as f32 / 255.0)
        .collect()
}

/// Bilinear smoothstep sample of a tileable square noise field at pixel
/// coordinates, wrapping across tile edges so the 256px texture repeats
/// without visible seams.
fn sample_tile_noise(field: &[f32], cells: usize, x: usize, y: usize) -> f32 {
    let fx = x as f32 * cells as f32 / GRAIN_SIZE as f32;
    let fy = y as f32 * cells as f32 / GRAIN_SIZE as f32;
    let ix = fx.floor() as usize;
    let iy = fy.floor() as usize;
    let tx = fx - ix as f32;
    let ty = fy - iy as f32;
    let sx = tx * tx * (3.0 - 2.0 * tx);
    let sy = ty * ty * (3.0 - 2.0 * ty);
    let x0 = ix % cells;
    let y0 = iy % cells;
    let x1 = (ix + 1) % cells;
    let y1 = (iy + 1) % cells;
    let top = field[y0 * cells + x0] * (1.0 - sx) + field[y0 * cells + x1] * sx;
    let bottom = field[y1 * cells + x0] * (1.0 - sx) + field[y1 * cells + x1] * sx;
    top * (1.0 - sy) + bottom * sy
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn blend_channel(from: u8, to: u8, factor: f32) -> f32 {
    f32::from(from) + (f32::from(to) - f32::from(from)) * factor
}

/// Deterministic 256x256 weathered frozen ash and slush tile over the
/// #DCDCE0 snow base: multi-scale smoothstep blotches of #9CA3AF and #71717A
/// grime, slush smears, fine grain, and dark grit speckles.
fn generate_snow_grit(base: Color32, seed: u32) -> egui::ColorImage {
    const ASH: Color32 = Color32::from_rgb(0x9C, 0xA3, 0xAF); // #9CA3AF
    const SLUDGE: Color32 = Color32::from_rgb(0x71, 0x71, 0x7A); // #71717A

    let mut rng = XorShift::new(seed);
    let coarse = tile_noise_field(&mut rng, 8);
    let medium = tile_noise_field(&mut rng, 16);
    let fine_patch = tile_noise_field(&mut rng, 32);

    let total = GRAIN_SIZE * GRAIN_SIZE;
    let mut pixels = Vec::with_capacity(total);
    for y in 0..GRAIN_SIZE {
        for x in 0..GRAIN_SIZE {
            let blotch = 0.50 * sample_tile_noise(&coarse, 8, x, y)
                + 0.30 * sample_tile_noise(&medium, 16, x, y)
                + 0.20 * sample_tile_noise(&fine_patch, 32, x, y);
            let ash_mix = smoothstep(0.50, 0.66, blotch);
            let sludge_mix = smoothstep(0.64, 0.82, blotch);
            let sample = rng.next();
            let grain = ((sample & 0xFF) as i16 - 128) as f32 * 10.0 / 128.0;
            let tint = ((sample >> 8) & 0x03) as i16 - 1;

            let mut r = blend_channel(base.r(), ASH.r(), ash_mix);
            let mut g = blend_channel(base.g(), ASH.g(), ash_mix);
            let mut b = blend_channel(base.b(), ASH.b(), ash_mix);
            r += (f32::from(SLUDGE.r()) - r) * sludge_mix;
            g += (f32::from(SLUDGE.g()) - g) * sludge_mix;
            b += (f32::from(SLUDGE.b()) - b) * sludge_mix;

            pixels.push(Color32::from_rgb(
                (r + grain).clamp(0.0, 255.0) as u8,
                (g + grain * 0.85).clamp(0.0, 255.0) as u8,
                (b + grain + f32::from(tint)).clamp(0.0, 255.0) as u8,
            ));
        }
    }

    // Slush smears: short directional streaks blended toward sludge or frost.
    for _ in 0..52 {
        let horizontal = (rng.next() & 1) == 0;
        let x0 = (rng.next() as usize) % GRAIN_SIZE;
        let y0 = (rng.next() as usize) % GRAIN_SIZE;
        let len = 12 + (rng.next() as usize) % 52;
        let strength = 0.16 + (rng.next() % 4) as f32 * 0.07;
        let toward_sludge = (rng.next() % 5) != 0;
        let target = if toward_sludge {
            SLUDGE
        } else {
            Color32::from_rgb(0xF1, 0xF1, 0xF4)
        };
        for step in 0..len {
            let (x, y) = if horizontal {
                ((x0 + step) % GRAIN_SIZE, y0)
            } else {
                (x0, (y0 + step) % GRAIN_SIZE)
            };
            let index = y * GRAIN_SIZE + x;
            let pixel = pixels[index];
            pixels[index] = Color32::from_rgb(
                blend_channel(pixel.r(), target.r(), strength).round() as u8,
                blend_channel(pixel.g(), target.g(), strength).round() as u8,
                blend_channel(pixel.b(), target.b(), strength).round() as u8,
            );
        }
    }

    // Fine dark grit speckles, occasionally clustered a pixel wide.
    for _ in 0..950 {
        let index = (rng.next() as usize) % total;
        let color = match rng.next() % 12 {
            0..=4 => Color32::from_rgb(0x71, 0x71, 0x7A),
            5..=8 => Color32::from_rgb(0x52, 0x52, 0x5B),
            9..=10 => Color32::from_rgb(0x3F, 0x3F, 0x46),
            _ => Color32::from_rgb(0x9C, 0xA3, 0xAF),
        };
        pixels[index] = color;
        if rng.next() % 4 == 0 {
            let x = (index % GRAIN_SIZE + 1) % GRAIN_SIZE;
            let y = index / GRAIN_SIZE;
            pixels[y * GRAIN_SIZE + x] = color;
        }
    }

    egui::ColorImage::new([GRAIN_SIZE, GRAIN_SIZE], pixels)
}

/// Deterministic 256x256 micro grid tile over #1A1A1E with faint 32px grid
/// lines and a subtle dot-matrix pattern every 16px.
fn generate_micro_grid() -> egui::ColorImage {
    let mut rng = XorShift::new(0x6D_1C20);
    let total = GRAIN_SIZE * GRAIN_SIZE;
    let mut pixels = Vec::with_capacity(total);
    for y in 0..GRAIN_SIZE {
        for x in 0..GRAIN_SIZE {
            let sample = rng.next();
            let noise = ((sample & 0x07) as i16) - 3;
            let mut r = 26i16 + noise;
            let mut g = 26i16 + noise;
            let mut b = 30i16 + noise;
            if x % 32 == 0 || y % 32 == 0 {
                r += 3;
                g += 3;
                b += 5;
            }
            let dx = (x % 16) as i16 - 8;
            let dy = (y % 16) as i16 - 8;
            let dist2 = dx * dx + dy * dy;
            if dist2 == 0 {
                r += 34;
                g += 34;
                b += 44;
            } else if dist2 == 1 {
                r += 14;
                g += 14;
                b += 18;
            } else if dist2 == 2 {
                r += 6;
                g += 6;
                b += 8;
            }
            pixels.push(Color32::from_rgb(
                r.clamp(0, 255) as u8,
                g.clamp(0, 255) as u8,
                b.clamp(0, 255) as u8,
            ));
        }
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
        let bg_style = ThemeMode::Dark.default_background();
        apply_theme(&cc.egui_ctx, bg_style);
        let mut handles = Vec::with_capacity(BackgroundStyle::COUNT);
        for style in BackgroundStyle::ALL {
            let image = generate_background_texture(style);
            handles.push(cc.egui_ctx.load_texture(
                style.texture_name(),
                image,
                egui::TextureOptions::NEAREST_REPEAT,
            ));
        }
        let background_textures: [egui::TextureHandle; BackgroundStyle::COUNT] = handles
            .try_into()
            .ok()
            .expect("background texture count matches style count");
        Self {
            background_textures,
            bg_style,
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

    fn palette(&self) -> Palette {
        Palette::for_style(self.bg_style)
    }

    fn theme(&self) -> ThemeMode {
        self.bg_style.theme()
    }

    fn background_texture(&self) -> &egui::TextureHandle {
        &self.background_textures[self.bg_style.index()]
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
        let p = self.palette();
        let mut pick_background = false;
        let mut reset_background = false;
        let mut toggle_theme = false;
        let has_background = self.background_image.is_some();
        let mut opacity = self.background_opacity;
        let mut style = self.bg_style;
        let (header_text, header_muted) = (p.text, p.muted);
        let header_top = ui.cursor().top();
        let header_left = ui.max_rect().left();
        let header_right = ui.max_rect().right();
        let scrim_index = has_background.then(|| ui.painter().add(egui::Shape::Noop));
        let available_width = ui.available_width();
        let single_row = header_single_row(available_width);
        let show_subtitle = available_width >= HEADER_SUBTITLE_MIN_WIDTH;
        let show_version = if single_row {
            available_width >= HEADER_VERSION_MIN_WIDTH
        } else {
            true
        };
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
            draw_header_brand(
                ui,
                &p,
                single_row && show_subtitle,
                header_text,
                header_muted,
            );
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if theme_toggle_button(ui, &p, self.theme()) {
                    toggle_theme = true;
                }
                if show_version {
                    ui.label(mono(
                        format!("v{}", env!("CARGO_PKG_VERSION")),
                        10.0,
                        header_muted,
                    ));
                }
                if single_row {
                    if has_background {
                        compact_opacity_slider(
                            ui,
                            header_muted,
                            &mut opacity,
                            opacity_slider_width,
                            true,
                        );
                    }
                    if has_background && header_button(ui, &p, "Reset", 56.0).clicked() {
                        reset_background = true;
                    }
                    if header_button(ui, &p, "Background Image...", 140.0).clicked() {
                        pick_background = true;
                    }
                    bg_style_selector(ui, &p, header_muted, &mut style, 86.0);
                }
            });
        });

        if !single_row {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                bg_style_selector(ui, &p, header_muted, &mut style, 82.0);
                if header_button(ui, &p, "Background Image...", 136.0).clicked() {
                    pick_background = true;
                }
                if has_background && header_button(ui, &p, "Reset", 52.0).clicked() {
                    reset_background = true;
                }
                if has_background {
                    compact_opacity_slider(ui, header_muted, &mut opacity, 46.0, false);
                }
            });
        }

        ui.add_space(6.0);
        let (rule_rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), 1.0), egui::Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(rule_rect, CornerRadius::ZERO, p.border);
        painter.rect_filled(
            Rect::from_min_size(rule_rect.min, vec2(84.0, 1.0)),
            CornerRadius::ZERO,
            p.accent,
        );
        if let Some(index) = scrim_index {
            let scrim_rect = Rect::from_min_max(
                pos2(header_left, header_top),
                pos2(header_right, rule_rect.bottom() + 3.0),
            );
            let scrim = Color32::from_rgba_unmultiplied(p.panel.r(), p.panel.g(), p.panel.b(), 230);
            ui.painter().set(
                index,
                egui::Shape::rect_filled(scrim_rect, CornerRadius::ZERO, scrim),
            );
        }
        ui.add_space(10.0);

        if style != self.bg_style {
            self.bg_style = style;
        }
        if toggle_theme {
            self.bg_style = self.theme().toggled().default_background();
        }
        if self.theme() != p.theme {
            apply_theme(ctx, self.bg_style);
            ctx.request_repaint();
        }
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
        let p = self.palette();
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

        let (fill, border, bracket) = if active {
            (p.active_fill, p.accent_hover, p.accent_hover)
        } else if loaded {
            (p.loaded_fill, p.accent, p.accent)
        } else {
            (p.panel, p.border, p.accent_dark)
        };
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::ZERO, fill);
        painter.line_segment(
            [
                rect.left_top() + vec2(1.0, 1.0),
                rect.right_top() + vec2(-1.0, 1.0),
            ],
            Stroke::new(1.0, p.panel_shadow),
        );
        painter.rect_stroke(
            rect,
            CornerRadius::ZERO,
            Stroke::new(1.0, border),
            StrokeKind::Inside,
        );
        draw_corner_brackets(painter, rect, bracket, 12.0, 2.0);

        let tag_color = if active {
            p.accent_hot
        } else if loaded {
            p.accent_hover
        } else {
            p.muted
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

        // Simple single-ring blood-crimson crosshair.
        let compact = rect.height() < 248.0;
        let radius = (rect.height() * 0.19).clamp(30.0, 122.0);
        let center = pos2(rect.center().x, rect.top() + rect.height() * 0.41);
        let ring_color = if active {
            p.accent_hover
        } else if loaded {
            p.accent
        } else {
            p.accent_dark
        };
        let tick_color = if active || loaded {
            p.accent_hover
        } else {
            p.accent
        };
        let dot_color = if active {
            p.accent_hot
        } else if loaded {
            p.accent_hover
        } else {
            p.accent
        };
        if active || loaded {
            painter.circle_filled(
                center,
                radius,
                Color32::from_rgba_unmultiplied(
                    p.accent.r(),
                    p.accent.g(),
                    p.accent.b(),
                    if active { 22 } else { 12 },
                ),
            );
        }
        painter.circle_stroke(center, radius, Stroke::new(1.4, ring_color));
        let tick_inner = radius + 5.0;
        let tick_outer = radius + if compact { 12.0 } else { 16.0 };
        for (dx, dy) in [(1.0f32, 0.0f32), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
            let dir = vec2(dx, dy);
            painter.line_segment(
                [center + dir * tick_inner, center + dir * tick_outer],
                Stroke::new(1.8, tick_color),
            );
        }
        painter.circle_filled(center, 2.3, dot_color);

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
        let value_color = if loaded { p.text } else { p.faint };
        let callout_tag = if active {
            p.accent_hot
        } else if loaded {
            p.accent_hover
        } else {
            p.accent_dark
        };
        let line_color = if active {
            p.accent_hot
        } else if loaded {
            p.accent
        } else {
            p.accent_dark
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
            draw_herschel_callout(painter, &spec, &p);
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
        let title_color = if loaded || active {
            p.accent_hot
        } else {
            p.text
        };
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
            p.muted,
        );

        if response.clicked() && !working {
            self.browse_for_video();
        }
    }
}
impl VviseApp {
    fn draw_output(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        let working = self.is_working();
        let has_input = self.input_path.is_some();
        let editable = has_input && !working;
        let mut filename_changed = false;
        let mut change_folder = false;

        tactical_card(ui, &p, p.card_bracket, |ui| {
            ui.set_min_width(ui.available_width());
            section_heading(ui, &p, "OUTPUT");
            ui.label(mono("OUTPUT FILENAME", 10.0, p.muted));
            let hint = if has_input {
                "output_vvise.mp4"
            } else {
                "Select a video file first"
            };
            ui.scope(|ui| {
                ui.style_mut().visuals.extreme_bg_color = p.field_bg;
                ui.style_mut().visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, p.border);
                ui.style_mut().visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, p.accent);
                ui.style_mut().visuals.widgets.active.bg_stroke = Stroke::new(1.0, p.accent_hover);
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
                ui.label(mono("SAVE FOLDER", 10.0, p.muted));
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    let change = egui::Button::new(mono("Change...", 11.0, p.text))
                        .corner_radius(CornerRadius::ZERO)
                        .min_size(vec2(80.0, 26.0));
                    if ui.add_enabled(editable, change).clicked() {
                        change_folder = true;
                    }
                    ui.add_space(3.0);
                    let label =
                        ui.add(egui::Label::new(mono(&folder_text, 10.5, p.muted)).truncate());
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
        let p = self.palette();
        let working = self.is_working();
        tactical_card(ui, &p, p.card_bracket, |ui| {
            ui.set_min_width(ui.available_width());
            section_heading(ui, &p, "ENCODING MODE");

            let gap = 7.0;
            let tab_width = ((ui.available_width() - gap) / 2.0).max(88.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                if mode_button(
                    ui,
                    &p,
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
                    &p,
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
                    ui.label(mono("TARGET SIZE", 12.0, p.text).strong());
                    let field_width = ui.available_width();
                    ui.scope(|ui| {
                        let style = ui.style_mut();
                        style.override_font_id = Some(FontId::monospace(16.5));
                        let widgets = &mut style.visuals.widgets;
                        widgets.inactive.weak_bg_fill = p.field_bg;
                        widgets.hovered.weak_bg_fill = p.card_alt;
                        widgets.active.weak_bg_fill = p.card_alt;
                        widgets.inactive.bg_stroke = Stroke::new(1.0, p.border);
                        widgets.hovered.bg_stroke = Stroke::new(1.0, p.accent);
                        widgets.active.bg_stroke = Stroke::new(1.0, p.accent_hover);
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
                    ui.label(mono(note, 10.0, p.muted));
                }
                InputMode::Quality => {
                    ui.horizontal(|ui| {
                        ui.label(mono(format!("CRF {}", self.crf), 14.0, p.text).strong());
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            ui.label(mono("18 = higher quality, 35 = smaller file", 9.5, p.muted));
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
                        p.muted,
                    ));
                }
            }

            ui.add_space(2.0);
            let (rule_rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 1.0), egui::Sense::hover());
            ui.painter()
                .rect_filled(rule_rect, CornerRadius::ZERO, p.border_soft);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let response = ui.add_enabled(
                    !working,
                    egui::Checkbox::new(
                        &mut self.use_gpu,
                        mono("Use GPU acceleration", 12.0, p.text),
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
                                p.accent_hot,
                            ));
                        }
                        None => {
                            ui.label(mono("// none found, using libx264", 10.0, p.muted));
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
                ui.label(mono(note, 10.0, p.muted));
            }
        });
    }

    fn draw_resolution(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        let working = self.is_working();
        let source_info = self.source.as_ref().and_then(|media| media.info);
        tactical_card(ui, &p, p.card_bracket, |ui| {
            ui.set_min_width(ui.available_width());
            section_heading(ui, &p, "RESOLUTION");

            let gap = 7.0;
            let tab_width = ((ui.available_width() - gap * 3.0) / 4.0).max(50.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for percent in [100u8, 75, 50, 25] {
                    let label = format!("{percent}%");
                    if mode_button(
                        ui,
                        &p,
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
            ui.label(mono(note, 10.0, p.muted));
        });
    }

    fn draw_compress(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, height: f32) {
        let p = self.palette();
        let working = self.is_working();
        let enabled = self.input_path.is_some() && !working;
        let label = if working {
            format!("COMPRESSING... {:.0}%", self.displayed_progress * 100.0)
        } else {
            "COMPRESS".to_string()
        };
        if accent_button(
            ui,
            &p,
            &label,
            enabled,
            vec2(ui.available_width(), height),
            if working { 15.0 } else { 18.0 },
        ) {
            self.start_compression(ctx);
        }
    }

    fn draw_progress(&self, ui: &mut egui::Ui) {
        let p = self.palette();
        let percent = self.displayed_progress.clamp(0.0, 1.0) * 100.0;
        tactical_card(ui, &p, p.accent, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 5.0;
            ui.horizontal(|ui| {
                ui.label(mono("ENCODING", 10.5, p.muted).strong());
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    ui.label(mono(format!("{percent:.0}%"), 14.0, p.accent_hot).strong());
                });
            });
            let (bar, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 12.0), egui::Sense::hover());
            paint_progress_bar(ui.painter(), bar, self.displayed_progress, &p);
            let label = if self.status_label.trim().is_empty() {
                "Preparing...".to_string()
            } else {
                self.status_label.clone()
            };
            ui.add(egui::Label::new(mono(label, 10.0, p.muted)).truncate());
        });
    }
}

fn draw_done(ui: &mut egui::Ui, p: &Palette, result: &JobResult) {
    tactical_card(ui, p, p.accent, |ui| {
        ui.set_min_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 5.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            ui.label(mono("COMPLETE", 11.0, p.accent_hot).strong());
            if result.input_bytes > 0 {
                let ratio = result.output_bytes as f64 / result.input_bytes as f64 * 100.0;
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    ui.label(mono(format!("{ratio:.1}% of original"), 10.0, p.muted));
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
                    p.text,
                )
                .strong(),
            );
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                let open = egui::Button::new(mono("Open Output Folder", 10.0, p.text))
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
        let detail_label = ui.add(egui::Label::new(mono(&detail, 9.5, p.muted)).truncate());
        detail_label.on_hover_text(detail);
    });
}

fn draw_error(ui: &mut egui::Ui, p: &Palette, message: &str) {
    let response = egui::Frame::new()
        .fill(p.error_fill)
        .stroke(Stroke::new(1.0, p.error_border))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(egui::Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.label(mono("ERROR", 11.0, p.accent).strong());
                ui.label(mono("COMPRESSION FAILED", 12.0, p.error).strong());
            });
            let clipped = elide(message, 150);
            let label = ui.add(egui::Label::new(mono(&clipped, 10.3, p.text)).wrap());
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
        Stroke::new(1.0, p.panel_shadow),
    );
    draw_corner_brackets(painter, rect, p.card_bracket, BRACKET_ARM, 1.5);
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

fn draw_herschel_callout(painter: &egui::Painter, spec: &CalloutSpec, p: &Palette) {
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
    painter.circle_filled(spec.anchor, 3.4, p.panel);
    painter.circle_filled(spec.anchor, 2.1, spec.line_color);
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

fn paint_progress_bar(painter: &egui::Painter, rect: Rect, fraction: f32, p: &Palette) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    painter.rect_filled(rect, CornerRadius::ZERO, p.track);
    let fraction = fraction.clamp(0.0, 1.0);
    let fill_width = rect.width() * fraction;
    if fill_width > 0.5 {
        let fill = Rect::from_min_size(rect.min, vec2(fill_width, rect.height()));
        painter.rect_filled(fill, CornerRadius::ZERO, p.accent);
        painter.line_segment(
            [
                pos2(fill.left() + 1.0, fill.top() + 1.5),
                pos2(fill.right() - 1.0, fill.top() + 1.5),
            ],
            Stroke::new(1.0, p.progress_highlight),
        );
        painter.line_segment(
            [
                pos2(fill.left() + 1.0, fill.bottom() - 1.5),
                pos2(fill.right() - 1.0, fill.bottom() - 1.5),
            ],
            Stroke::new(1.0, p.accent_dark),
        );
        if fill_width < rect.width() - 1.0 {
            painter.line_segment(
                [
                    pos2(fill.right() - 0.5, rect.top() + 1.0),
                    pos2(fill.right() - 0.5, rect.bottom() - 1.0),
                ],
                Stroke::new(1.5, p.accent_hot),
            );
        }
    }
    for index in 1..10 {
        let x = rect.left() + rect.width() * index as f32 / 10.0;
        painter.line_segment(
            [pos2(x, rect.top() + 1.0), pos2(x, rect.bottom() - 1.0)],
            Stroke::new(1.0, p.progress_grid),
        );
    }
    painter.rect_stroke(
        rect,
        CornerRadius::ZERO,
        Stroke::new(1.0, p.border_soft),
        StrokeKind::Inside,
    );
}

fn apply_theme(ctx: &egui::Context, style: BackgroundStyle) {
    let p = Palette::for_style(style);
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
        visuals.panel_fill = p.bg;
        visuals.window_fill = p.panel;
        visuals.window_stroke = Stroke::new(1.0, p.border);
        visuals.extreme_bg_color = p.field_bg;
        visuals.faint_bg_color = p.faint_bg;
        visuals.override_text_color = Some(p.text);
        visuals.selection.bg_fill = p.accent;
        visuals.selection.stroke = Stroke::new(1.0, p.text_on_accent);
        visuals.hyperlink_color = p.accent_hot;
        visuals.widgets.noninteractive.bg_fill = p.panel;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
        visuals.widgets.noninteractive.corner_radius = CornerRadius::ZERO;
        visuals.widgets.inactive.weak_bg_fill = p.card_alt;
        visuals.widgets.inactive.bg_fill = p.track;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, p.border);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text);
        visuals.widgets.hovered.weak_bg_fill = p.hover_fill;
        visuals.widgets.hovered.bg_fill = p.card_alt;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, p.accent);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, p.text);
        visuals.widgets.active.weak_bg_fill = p.accent_dark;
        visuals.widgets.active.bg_fill = p.accent;
        visuals.widgets.active.bg_stroke = Stroke::new(1.0, p.accent_hover);
        visuals.widgets.active.fg_stroke = Stroke::new(1.0, p.text_on_accent);
        visuals.widgets.open.weak_bg_fill = p.card_alt;
        visuals.widgets.open.bg_fill = p.accent;
        visuals.widgets.open.bg_stroke = Stroke::new(1.0, p.accent_hover);
        visuals.widgets.inactive.corner_radius = CornerRadius::ZERO;
        visuals.widgets.hovered.corner_radius = CornerRadius::ZERO;
        visuals.widgets.active.corner_radius = CornerRadius::ZERO;
        visuals.widgets.open.corner_radius = CornerRadius::ZERO;
    });
}

fn card_frame(p: &Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(p.panel)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(egui::Margin::symmetric(12, 9))
}

fn tactical_card<R>(
    ui: &mut egui::Ui,
    p: &Palette,
    accent: Color32,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let response = card_frame(p).show(ui, |ui| {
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
        Stroke::new(1.0, p.panel_shadow),
    );
    draw_corner_brackets(painter, rect, accent, BRACKET_ARM, 1.5);
    response.inner
}

fn section_heading(ui: &mut egui::Ui, p: &Palette, title: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (mark_rect, _) = ui.allocate_exact_size(vec2(4.0, 13.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(mark_rect, CornerRadius::ZERO, p.accent);
        ui.label(mono(title, 11.0, p.text).strong());
    });
}

fn mono(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text).monospace().size(size).color(color)
}

fn draw_header_brand(
    ui: &mut egui::Ui,
    p: &Palette,
    show_subtitle: bool,
    title_color: Color32,
    subtitle_color: Color32,
) {
    let (mark_rect, _) = ui.allocate_exact_size(vec2(6.0, 36.0), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(mark_rect, CornerRadius::ZERO, p.accent);
    painter.rect_filled(
        Rect::from_min_max(
            pos2(mark_rect.left(), mark_rect.bottom() - 11.0),
            mark_rect.max,
        ),
        CornerRadius::ZERO,
        p.accent_dark,
    );
    ui.add_space(5.0);
    ui.label(mono("VVise", 26.0, title_color).strong());
    if show_subtitle {
        ui.add_space(3.0);
        ui.label(mono("H.264 Video Compression", 11.0, subtitle_color));
    }
}

fn style_header_widgets(widgets: &mut egui::style::Widgets, p: &Palette) {
    widgets.inactive.weak_bg_fill = p.header_button_fill;
    widgets.hovered.weak_bg_fill = p.header_button_hover;
    widgets.active.weak_bg_fill = p.header_button_active;
    widgets.inactive.bg_stroke = Stroke::new(1.0, p.border_soft);
    widgets.hovered.bg_stroke = Stroke::new(1.0, p.accent);
    widgets.active.bg_stroke = Stroke::new(1.0, p.accent_hover);
}

fn draw_sun_icon(painter: &egui::Painter, center: Pos2, color: Color32) {
    let stroke = Stroke::new(1.2, color);
    painter.circle_stroke(center, 3.0, stroke);
    for index in 0..8 {
        let angle = index as f32 * std::f32::consts::TAU / 8.0;
        let dir = vec2(angle.cos(), angle.sin());
        painter.line_segment([center + dir * 5.0, center + dir * 6.8], stroke);
    }
}

fn draw_moon_icon(painter: &egui::Painter, center: Pos2, color: Color32, cutout: Color32) {
    painter.circle_filled(center + vec2(-0.4, 0.0), 5.4, color);
    painter.circle_filled(center + vec2(2.4, -1.7), 4.7, cutout);
}

fn theme_toggle_button(ui: &mut egui::Ui, p: &Palette, theme: ThemeMode) -> bool {
    let tooltip = theme.toggle_tooltip();
    ui.scope(|ui| {
        let widgets = &mut ui.style_mut().visuals.widgets;
        style_header_widgets(widgets, p);
        widgets.inactive.weak_bg_fill = p.header_button_solid;
        let response = ui.add(
            egui::Button::new("")
                .min_size(vec2(26.0, 26.0))
                .corner_radius(CornerRadius::ZERO),
        );
        let painter = ui.painter();
        match theme.toggle_icon() {
            ThemeIcon::Sun => draw_sun_icon(painter, response.rect.center(), p.text),
            ThemeIcon::Moon => {
                let cutout = if response.hovered() {
                    p.header_button_hover
                } else {
                    p.header_button_solid
                };
                draw_moon_icon(painter, response.rect.center(), p.text, cutout);
            }
        }
        response.on_hover_text(tooltip).clicked()
    })
    .inner
}

fn bg_style_selector(
    ui: &mut egui::Ui,
    p: &Palette,
    label_color: Color32,
    style: &mut BackgroundStyle,
    combo_width: f32,
) {
    let label_width = ui
        .painter()
        .layout_no_wrap("BG Style".to_string(), FontId::monospace(9.5), label_color)
        .size()
        .x;
    let widest_label = BackgroundStyle::ALL
        .iter()
        .map(|option| {
            ui.painter()
                .layout_no_wrap(option.label().to_string(), FontId::monospace(10.0), p.text)
                .size()
                .x
        })
        .fold(0.0_f32, f32::max);
    let combo_width = combo_width.max(widest_label + 38.0);
    let group_width = label_width + 4.0 + combo_width;
    ui.allocate_ui_with_layout(
        vec2(group_width, 26.0),
        egui::Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(mono("BG Style", 9.5, label_color));
            ui.scope(|ui| {
                style_header_widgets(&mut ui.style_mut().visuals.widgets, p);
                egui::ComboBox::from_id_salt("vvise_bg_style")
                    .selected_text(mono(style.label(), 10.0, p.text))
                    .width(combo_width)
                    .show_ui(ui, |ui| {
                        for option in BackgroundStyle::ALL {
                            let selected = *style == option;
                            let text = mono(
                                option.label(),
                                10.5,
                                if selected { p.text_on_accent } else { p.text },
                            );
                            if ui.selectable_label(selected, text).clicked() {
                                *style = option;
                            }
                        }
                    });
            });
        },
    );
}

fn header_button(ui: &mut egui::Ui, p: &Palette, label: &str, min_width: f32) -> egui::Response {
    ui.scope(|ui| {
        style_header_widgets(&mut ui.style_mut().visuals.widgets, p);
        ui.add(
            egui::Button::new(mono(label, 10.0, p.muted))
                .min_size(vec2(min_width, 26.0))
                .corner_radius(CornerRadius::ZERO),
        )
    })
    .inner
}

fn compact_opacity_slider(
    ui: &mut egui::Ui,
    label_color: Color32,
    value: &mut u8,
    slider_width: f32,
    show_label: bool,
) {
    let group_width = slider_width + if show_label { 78.0 } else { 32.0 };
    ui.allocate_ui_with_layout(
        vec2(group_width, 26.0),
        egui::Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.spacing_mut().slider_width = slider_width;
            if show_label {
                ui.label(mono("Opacity", 9.5, label_color));
            }
            ui.add(
                egui::Slider::new(value, 0..=100)
                    .show_value(false)
                    .trailing_fill(true),
            )
            .on_hover_text("Background image opacity");
            ui.label(mono(format!("{}%", *value), 9.5, label_color));
        },
    );
}

fn mode_button(
    ui: &mut egui::Ui,
    p: &Palette,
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
        .color(if selected { p.text_on_accent } else { p.text });
    ui.scope(|ui| {
        let widgets = &mut ui.style_mut().visuals.widgets;
        if selected {
            widgets.inactive.weak_bg_fill = p.accent_dark;
            widgets.hovered.weak_bg_fill = p.accent;
            widgets.active.weak_bg_fill = p.accent;
            widgets.inactive.bg_stroke = Stroke::new(1.0, p.accent);
            widgets.hovered.bg_stroke = Stroke::new(1.0, p.accent_hot);
            widgets.active.bg_stroke = Stroke::new(1.0, p.accent_hot);
        } else {
            widgets.inactive.weak_bg_fill = p.field_bg;
            widgets.hovered.weak_bg_fill = p.card_alt;
            widgets.active.weak_bg_fill = p.card_alt;
            widgets.inactive.bg_stroke = Stroke::new(1.0, p.border);
            widgets.hovered.bg_stroke = Stroke::new(1.0, p.accent);
            widgets.active.bg_stroke = Stroke::new(1.0, p.accent);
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
    p: &Palette,
    label: &str,
    enabled: bool,
    min_size: Vec2,
    font_size: f32,
) -> bool {
    let (base, hover, pressed, text_color, border, hover_border) = if enabled {
        (
            p.accent,
            p.accent_hover,
            p.accent_dark,
            p.text_on_accent,
            p.accent_dark,
            p.accent_hot,
        )
    } else {
        (
            p.accent_disabled_fill,
            p.accent_disabled_fill,
            p.accent_disabled_fill,
            p.accent_disabled_text,
            p.accent_disabled_border,
            p.accent_disabled_border,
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
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 220, 228, 90)),
        );
        painter.line_segment(
            [
                rect.left_bottom() + vec2(1.0, -3.0),
                rect.right_bottom() + vec2(-1.0, -3.0),
            ],
            Stroke::new(2.0, p.accent_dark),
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
            let p = self.palette();
            match &self.job {
                JobState::Working => self.draw_progress(ui),
                JobState::Done(result) => draw_done(ui, &p, result),
                JobState::Failed(message) => draw_error(ui, &p, message),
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
            let p = self.palette();
            match &self.job {
                JobState::Working => self.draw_progress(ui),
                JobState::Done(result) => draw_done(ui, &p, result),
                JobState::Failed(message) => draw_error(ui, &p, message),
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
        let p = self.palette();
        painter.rect_filled(rect, CornerRadius::ZERO, p.panel);
        painter.line_segment(
            [
                rect.left_top() + vec2(1.0, 1.0),
                rect.right_top() + vec2(-1.0, 1.0),
            ],
            Stroke::new(1.0, p.panel_shadow),
        );
        painter.rect_stroke(
            rect,
            CornerRadius::ZERO,
            Stroke::new(1.0, p.border),
            StrokeKind::Inside,
        );
        painter.rect_filled(
            Rect::from_min_size(rect.min + vec2(1.0, 1.0), vec2(3.0, rect.height() - 2.0)),
            CornerRadius::ZERO,
            p.accent,
        );

        let working = self.is_working();
        let time = ctx.input(|input| input.time);
        let pulse = ((time * 5.0).sin() * 0.5 + 0.5) as f32;
        let (status_text, status_color) = match &self.job {
            JobState::Idle => ("READY".to_string(), p.accent_hot),
            JobState::Working => (
                format!("COMPRESSING {:.0}%", self.displayed_progress * 100.0),
                p.accent_hot,
            ),
            JobState::Done(_) => ("COMPLETE".to_string(), p.accent_hot),
            JobState::Failed(_) => ("ERROR".to_string(), p.error),
        };
        let dot_color = if working {
            if pulse > 0.5 {
                p.accent_hot
            } else {
                p.accent_dark
            }
        } else if matches!(self.job, JobState::Failed(_)) {
            p.error
        } else if matches!(self.job, JobState::Done(_)) {
            p.accent
        } else if matches!(self.job, JobState::Idle) {
            p.accent_hover
        } else {
            p.accent_dark
        };
        let dot = Rect::from_center_size(pos2(rect.left() + 17.0, rect.center().y), vec2(6.0, 6.0));
        painter.rect_filled(dot, CornerRadius::ZERO, dot_color);

        let font = FontId::monospace(11.0);
        let brand = painter.layout_no_wrap("VVise".to_string(), font.clone(), p.text);
        let slash = painter.layout_no_wrap(" // ".to_string(), font.clone(), p.muted);
        let status = painter.layout_no_wrap(status_text, font, status_color);
        let x0 = rect.left() + 29.0;
        let top = rect.center().y - brand.size().y * 0.5;
        let brand_w = brand.size().x;
        let slash_w = slash.size().x;
        painter.galley(pos2(x0, top), brand, p.text);
        painter.galley(pos2(x0 + brand_w, top), slash, p.muted);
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
            p.muted,
        );
    }
}

fn paint_vignette(painter: &egui::Painter, rect: Rect, p: &Palette) {
    let center = rect.center();
    let (r, g, b, corner_alpha, edge_alpha) = match p.theme {
        ThemeMode::Dark => (0u8, 0u8, 0u8, 64u8, 30u8),
        ThemeMode::Light => (15u8, 23u8, 42u8, 18u8, 8u8),
    };
    let corner = Color32::from_rgba_unmultiplied(r, g, b, corner_alpha);
    let edge = Color32::from_rgba_unmultiplied(r, g, b, edge_alpha);
    let clear = Color32::from_rgba_unmultiplied(r, g, b, 0);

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
    p: &Palette,
    style: BackgroundStyle,
    texture: &egui::TextureHandle,
    background: Option<(&egui::TextureHandle, u8)>,
) {
    let base = style.base_color();
    painter.rect_filled(rect, CornerRadius::ZERO, base);
    let tile_uv = Rect::from_min_size(Pos2::ZERO, rect.size() / GRAIN_TILE);
    painter.image(texture.id(), rect, tile_uv, Color32::WHITE);
    if let Some((background, opacity_percent)) = background {
        let uv = aspect_fill_uv(background.resolution_vec2(), rect.size());
        painter.image(
            background.id(),
            rect,
            uv,
            background_image_tint(opacity_percent),
        );
        painter.image(texture.id(), rect, tile_uv, style.overlay_tint());
    }
    paint_vignette(painter, rect, p);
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

        let p = self.palette();
        let background_style = self.bg_style;
        let background_texture = self.background_texture().clone();
        let background_image = self.background_image.clone();
        let background_opacity = self.background_opacity;
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(p.bg)
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ui, |ui| {
                let full = ui.max_rect();
                paint_background(
                    ui.painter(),
                    full,
                    &p,
                    background_style,
                    &background_texture,
                    background_image
                        .as_ref()
                        .map(|image| (image, background_opacity)),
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

    fn mean_luma(image: &egui::ColorImage) -> f64 {
        let total: u64 = image
            .pixels()
            .iter()
            .map(|pixel| u64::from(pixel.r()) + u64::from(pixel.g()) + u64::from(pixel.b()))
            .sum();
        total as f64 / (image.pixels().len() * 3) as f64
    }

    fn pixel_has_no_warm_cast(pixel: &Color32) -> bool {
        pixel.r() <= pixel.b()
    }

    #[test]
    fn theme_palettes_use_blood_crimson_and_expected_surfaces() {
        let dark = Palette::for_theme(ThemeMode::Dark);
        assert_eq!(dark.theme, ThemeMode::Dark);
        assert_eq!(dark.bg, Color32::from_rgb(0x20, 0x20, 0x24));
        assert_eq!(dark.panel, Color32::from_rgb(0x14, 0x14, 0x17));
        assert_eq!(dark.text, Color32::from_rgb(0xF4, 0xF4, 0xF5));
        assert_eq!(dark.accent, Color32::from_rgb(0xE1, 0x1D, 0x48));
        assert_eq!(dark.accent_hover, Color32::from_rgb(0xF4, 0x3F, 0x5E));
        assert_eq!(dark.accent_dark, Color32::from_rgb(0x88, 0x13, 0x37));

        let light = Palette::for_theme(ThemeMode::Light);
        assert_eq!(light.theme, ThemeMode::Light);
        assert_eq!(light.bg, Color32::from_rgb(0xDC, 0xDC, 0xE0));
        assert_eq!(light.panel, Color32::from_rgb(0xFF, 0xFF, 0xFF));
        assert_eq!(light.border, Color32::from_rgb(0xCB, 0xD5, 0xE1));
        assert_eq!(light.text, Color32::from_rgb(0x09, 0x09, 0x0B));
        assert_eq!(light.accent, Color32::from_rgb(0xE1, 0x1D, 0x48));
        assert_eq!(light.accent_hover, Color32::from_rgb(0xF4, 0x3F, 0x5E));
        assert_eq!(light.accent_dark, Color32::from_rgb(0x88, 0x13, 0x37));
        assert_eq!(light.card_bracket, Color32::from_rgb(0xE1, 0x1D, 0x48));
    }

    #[test]
    fn void_dust_uses_deep_obsidian_panels_and_borders() {
        let gray = Palette::for_style(BackgroundStyle::DirtyGray);
        let void = Palette::for_style(BackgroundStyle::VoidDust);
        assert_eq!(void.theme, ThemeMode::Dark);
        assert_eq!(void.panel, Color32::from_rgb(0x0D, 0x0D, 0x11));
        assert_eq!(void.border, Color32::from_rgb(0x26, 0x26, 0x2E));
        assert_eq!(void.bg, Color32::from_rgb(0x0B, 0x0B, 0x0D));
        let luma = |c: Color32| u32::from(c.r()) + u32::from(c.g()) + u32::from(c.b());
        assert!(luma(void.panel) < luma(gray.panel));
        assert!(luma(void.border) < luma(gray.border));
        assert!(luma(void.field_bg) < luma(gray.field_bg));
        assert!(luma(void.border_soft) < luma(gray.border_soft));
        assert_eq!(void.accent, gray.accent);
        // Non-void dark presets keep the standard charcoal palette.
        for style in [BackgroundStyle::DirtyGray, BackgroundStyle::MicroGrid] {
            assert_eq!(Palette::for_style(style).panel, gray.panel);
        }
    }

    #[test]
    fn theme_toggle_icons_and_defaults() {
        assert_eq!(ThemeMode::Dark.toggled(), ThemeMode::Light);
        assert_eq!(ThemeMode::Light.toggled(), ThemeMode::Dark);
        assert_eq!(ThemeMode::Dark.toggle_icon(), ThemeIcon::Sun);
        assert_eq!(ThemeMode::Light.toggle_icon(), ThemeIcon::Moon);
        assert_eq!(
            ThemeMode::Dark.default_background(),
            BackgroundStyle::DirtyGray
        );
        assert_eq!(
            ThemeMode::Light.default_background(),
            BackgroundStyle::DirtySnow
        );
        // Presets own their foreground theme so the two controls stay synced.
        assert_eq!(BackgroundStyle::DirtySnow.theme(), ThemeMode::Light);
        for style in [
            BackgroundStyle::DirtyGray,
            BackgroundStyle::VoidDust,
            BackgroundStyle::MicroGrid,
        ] {
            assert_eq!(style.theme(), ThemeMode::Dark);
        }
        // Toggling the icon jumps straight to the other theme's canonical preset.
        assert_eq!(
            BackgroundStyle::DirtySnow
                .theme()
                .toggled()
                .default_background(),
            BackgroundStyle::DirtyGray
        );
        assert_eq!(
            BackgroundStyle::VoidDust
                .theme()
                .toggled()
                .default_background(),
            BackgroundStyle::DirtySnow
        );
    }

    #[test]
    fn background_styles_match_presets_and_overlays() {
        assert_eq!(BackgroundStyle::ALL.len(), 4);
        assert_eq!(
            BackgroundStyle::DirtyGray.base_color(),
            Color32::from_rgb(0x20, 0x20, 0x24)
        );
        assert_eq!(
            BackgroundStyle::VoidDust.base_color(),
            Color32::from_rgb(0x0B, 0x0B, 0x0D)
        );
        assert_eq!(
            BackgroundStyle::DirtySnow.base_color(),
            Color32::from_rgb(0xDC, 0xDC, 0xE0)
        );
        assert_eq!(
            BackgroundStyle::MicroGrid.base_color(),
            Color32::from_rgb(0x1A, 0x1A, 0x1E)
        );
        assert_eq!(
            Palette::for_style(BackgroundStyle::DirtySnow).bg,
            BackgroundStyle::DirtySnow.base_color()
        );
        for style in BackgroundStyle::ALL {
            assert!(style.overlay_alpha() > 0);
            assert_eq!(style.overlay_tint().a(), style.overlay_alpha());
            assert!(!style.label().is_empty());
            assert!(!style.texture_name().is_empty());
            assert!(style.index() < BackgroundStyle::COUNT);
        }
        let indices: std::collections::HashSet<_> =
            BackgroundStyle::ALL.iter().map(|s| s.index()).collect();
        assert_eq!(indices.len(), 4);
        let names: std::collections::HashSet<_> = BackgroundStyle::ALL
            .iter()
            .map(|s| s.texture_name())
            .collect();
        assert_eq!(names.len(), 4);
    }

    #[test]
    fn preset_luminance_matches_its_foreground_theme() {
        let snow_luma = mean_luma(&generate_background_texture(BackgroundStyle::DirtySnow));
        assert!(
            (160.0..220.0).contains(&snow_luma),
            "dirty snow luma {snow_luma}"
        );
        for style in [
            BackgroundStyle::DirtyGray,
            BackgroundStyle::VoidDust,
            BackgroundStyle::MicroGrid,
        ] {
            let luma = mean_luma(&generate_background_texture(style));
            assert!(luma < 60.0, "{} luma {luma}", style.label());
            assert_eq!(style.theme(), ThemeMode::Dark);
        }
        let light_bg = Palette::for_style(BackgroundStyle::DirtySnow).bg;
        assert!(u32::from(light_bg.r()) + u32::from(light_bg.g()) + u32::from(light_bg.b()) > 500);
    }

    #[test]
    fn header_switches_to_two_rows_on_narrow_layouts() {
        assert!(!header_single_row(436.0));
        assert!(!header_single_row(679.9));
        assert!(header_single_row(680.0));
        assert!(header_single_row(1080.0));
    }

    #[test]
    fn procedural_backgrounds_are_deterministic_256px_tiles() {
        let mut textures = Vec::new();
        for style in BackgroundStyle::ALL {
            let texture = generate_background_texture(style);
            assert_eq!(texture.resolution(), [256, 256]);
            assert_eq!(texture.pixels().len(), GRAIN_SIZE * GRAIN_SIZE);
            assert_eq!(texture, generate_background_texture(style));
            textures.push(texture);
        }
        for left in 0..textures.len() {
            for right in (left + 1)..textures.len() {
                assert_ne!(textures[left], textures[right]);
            }
        }
    }

    #[test]
    fn dirty_gray_is_weathered_gray_with_subtle_white_dust() {
        let grain = generate_background_texture(BackgroundStyle::DirtyGray);
        let average_luma = mean_luma(&grain);
        assert!(
            (26.0..40.0).contains(&average_luma),
            "average luma {average_luma}"
        );

        let mut min_luma = u32::MAX;
        let mut max_luma = 0u32;
        let mut dust_specks = 0u32;
        for pixel in grain.pixels() {
            assert!(
                pixel_has_no_warm_cast(pixel),
                "warm pixel {:?}",
                (pixel.r(), pixel.g(), pixel.b())
            );
            let luma = u32::from(pixel.r()) + u32::from(pixel.g()) + u32::from(pixel.b());
            min_luma = min_luma.min(luma);
            max_luma = max_luma.max(luma);
            if pixel.r() > 90 || pixel.r() < 14 {
                dust_specks += 1;
            }
        }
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
    fn void_dust_is_matte_black_with_sparse_fine_white_specks() {
        let void = generate_background_texture(BackgroundStyle::VoidDust);
        let average_luma = mean_luma(&void);
        assert!(
            (10.0..16.0).contains(&average_luma),
            "average luma {average_luma}"
        );

        let total = void.pixels().len();
        let mut near_base = 0usize;
        let mut bright_specks = 0usize;
        let mut max_luma = 0u32;
        for pixel in void.pixels() {
            assert!(pixel_has_no_warm_cast(pixel));
            let luma = u32::from(pixel.r()) + u32::from(pixel.g()) + u32::from(pixel.b());
            max_luma = max_luma.max(luma);
            if pixel.r() <= 20 && pixel.g() <= 20 && pixel.b() <= 24 {
                near_base += 1;
            }
            if pixel.r() >= 140 {
                bright_specks += 1;
            }
        }
        assert!(near_base as f64 / (total as f64) > 0.985);
        assert!(
            (60..220).contains(&bright_specks),
            "bright specks {bright_specks}"
        );
        assert!(bright_specks as f64 / (total as f64) <= 0.004);
        assert!(max_luma > 600);
    }

    #[test]
    fn dirty_snow_is_gritty_frozen_ash_and_slush() {
        let snow = generate_background_texture(BackgroundStyle::DirtySnow);
        let average_luma = mean_luma(&snow);
        assert!(
            (150.0..205.0).contains(&average_luma),
            "dirty snow luma {average_luma}"
        );

        let mut near_base = 0usize;
        let mut ash_grime = 0usize;
        let mut sludge_grime = 0usize;
        let mut dark_grit = 0usize;
        let mut min_luma = u32::MAX;
        let mut max_luma = 0u32;
        for pixel in snow.pixels() {
            assert!(pixel_has_no_warm_cast(pixel));
            let luma = u32::from(pixel.r()) + u32::from(pixel.g()) + u32::from(pixel.b());
            min_luma = min_luma.min(luma);
            max_luma = max_luma.max(luma);
            if pixel.r() >= 205 {
                near_base += 1;
            } else if pixel.r() >= 130 {
                ash_grime += 1;
            } else if pixel.r() >= 95 {
                sludge_grime += 1;
            } else {
                dark_grit += 1;
            }
        }
        let total = snow.pixels().len() as f64;
        assert!(max_luma >= 630, "bright snow base missing: {max_luma}");
        assert!(min_luma < 240, "dark grit missing: {min_luma}");
        assert!(
            near_base as f64 / total > 0.20 && near_base as f64 / total < 0.75,
            "base share {}",
            near_base as f64 / total
        );
        assert!(
            ash_grime as f64 / total > 0.10,
            "ash grime share {}",
            ash_grime as f64 / total
        );
        assert!(
            sludge_grime as f64 / total > 0.04,
            "sludge grime share {}",
            sludge_grime as f64 / total
        );
        assert!(
            dark_grit > 300,
            "fine dark grit speckles missing: {dark_grit}"
        );

        // Multi-scale blotches make 16px tile averages vary dramatically.
        let mut block_means = Vec::new();
        for by in 0..16 {
            for bx in 0..16 {
                let mut sum = 0u64;
                for y in 0..16 {
                    for x in 0..16 {
                        let pixel = snow.pixels()[(by * 16 + y) * GRAIN_SIZE + bx * 16 + x];
                        sum += u64::from(pixel.r()) + u64::from(pixel.g()) + u64::from(pixel.b());
                    }
                }
                block_means.push(sum as f64 / (16.0 * 16.0 * 3.0));
            }
        }
        let block_min = block_means.iter().cloned().fold(f64::INFINITY, f64::min);
        let block_max = block_means
            .iter()
            .cloned()
            .fold(f64::NEG_INFINITY, f64::max);
        let block_mean = block_means.iter().sum::<f64>() / block_means.len() as f64;
        let block_var = block_means
            .iter()
            .map(|mean| (mean - block_mean).powi(2))
            .sum::<f64>()
            / block_means.len() as f64;
        assert!(
            block_max - block_min > 60.0,
            "blotch range {block_min:.1}..{block_max:.1}"
        );
        assert!(
            block_var.sqrt() > 12.0,
            "blotch stddev {}",
            block_var.sqrt()
        );
    }

    #[test]
    fn micro_grid_has_base_tone_and_faint_dot_matrix() {
        let grid = generate_background_texture(BackgroundStyle::MicroGrid);
        let average_luma = mean_luma(&grid);
        assert!(
            (25.0..31.0).contains(&average_luma),
            "micro grid luma {average_luma}"
        );

        let mut dot_total = 0u64;
        let mut dot_count = 0u64;
        for y in (8..GRAIN_SIZE).step_by(16) {
            for x in (8..GRAIN_SIZE).step_by(16) {
                let pixel = grid.pixels()[y * GRAIN_SIZE + x];
                assert!(pixel_has_no_warm_cast(&pixel));
                dot_total += u64::from(pixel.r()) + u64::from(pixel.g()) + u64::from(pixel.b());
                dot_count += 1;
            }
        }
        let dot_mean = dot_total as f64 / (dot_count * 3) as f64;
        assert!(
            dot_mean > average_luma + 20.0,
            "dot mean {dot_mean} vs background {average_luma}"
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
