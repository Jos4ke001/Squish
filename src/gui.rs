use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use eframe::egui::{self, Align2, Color32, CornerRadius, FontFamily, FontId, RichText, Stroke};

use crate::cli;
use crate::compress::{self, CompressOptions, ProgressSink};
use crate::probe;

const TWO_COLUMN_MIN_WIDTH: f32 = 720.0;
const COLUMN_GAP: f32 = 12.0;
const CARD_RADIUS: CornerRadius = CornerRadius::same(2);
const BRACKET_ARM: f32 = 8.0;
const GRAIN_SIZE: usize = 256;
const GRAIN_TILE: f32 = GRAIN_SIZE as f32;

// VVise tactical telemetry palette: near-black CRT grain, semi-transparent
// gunmetal panels, and blood-crimson highlights.
const BG: Color32 = Color32::from_rgb(0x09, 0x09, 0x0B); // #09090B
const CARD_ALT: Color32 = Color32::from_rgb(0x1E, 0x1E, 0x24);
const FIELD_BG: Color32 = Color32::from_rgb(0x0E, 0x0E, 0x12);
const BORDER: Color32 = Color32::from_rgb(0x2E, 0x2E, 0x34); // #2E2E34
const TRACK: Color32 = Color32::from_rgb(0x1B, 0x1B, 0x21);
const ACCENT: Color32 = Color32::from_rgb(0xE1, 0x1D, 0x48); // #E11D48
const ACCENT_HOVER: Color32 = Color32::from_rgb(0xF4, 0x3F, 0x5E);
const ACCENT_GLOW: Color32 = Color32::from_rgb(0xFB, 0x71, 0x85);
const TEXT: Color32 = Color32::from_rgb(0xF4, 0xF4, 0xF5); // #F4F4F5
const MUTED: Color32 = Color32::from_rgb(0x8B, 0x8B, 0x96);
const ERROR: Color32 = Color32::from_rgb(0xFB, 0x71, 0x85);
const ERROR_BORDER: Color32 = Color32::from_rgb(0x7F, 0x1D, 0x35);

/// Semi-transparent tactical panels: the CRT grain bleeds through the dark fill.
fn panel_fill() -> Color32 {
    Color32::from_rgba_unmultiplied(16, 16, 20, 220)
}

fn accent_soft_fill() -> Color32 {
    Color32::from_rgba_unmultiplied(225, 29, 72, 32)
}

fn error_fill() -> Color32 {
    Color32::from_rgba_unmultiplied(34, 14, 18, 225)
}

/// Deterministic 256x256 tileable dark-charcoal film grain with faint CRT
/// scanlines and scattered dust specks. Generated once on startup.
fn generate_film_grain() -> egui::ColorImage {
    let mut state: u32 = 0x5EED_1A7E;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state
    };

    let total = GRAIN_SIZE * GRAIN_SIZE;
    let mut pixels = Vec::with_capacity(total);
    for y in 0..GRAIN_SIZE {
        for _ in 0..GRAIN_SIZE {
            let sample = next();
            let mut grain = (sample % 9) as i16 - 4;
            if y % 4 == 0 {
                grain -= 1;
            }
            if (next() & 0xFF) < 5 {
                grain += 2;
            }
            pixels.push(Color32::from_rgb(
                (9i16 + grain).clamp(0, 255) as u8,
                (9i16 + grain).clamp(0, 255) as u8,
                (11i16 + grain).clamp(0, 255) as u8,
            ));
        }
    }

    for _ in 0..96 {
        let index = next() as usize % total;
        let brightness = 28 + (next() % 46) as u8;
        pixels[index] = if (next() & 3) == 0 {
            Color32::from_rgb(brightness.saturating_add(12), brightness, brightness)
        } else {
            Color32::from_rgb(brightness, brightness, brightness.saturating_add(3))
        };
    }

    egui::ColorImage::new([GRAIN_SIZE, GRAIN_SIZE], pixels)
}

/// Start the desktop GUI. Used when vvise.exe is launched with no arguments.
pub fn run() -> ExitCode {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("VVise - H.264 Video Compressor")
            .with_inner_size([760.0, 580.0])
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
    input_path: Option<PathBuf>,
    output_file_name: String,
    output_folder: Option<PathBuf>,
    mode: InputMode,
    size_mb: f64,
    crf: u8,
    resolution_percent: u8,
    use_gpu: bool,
    job: JobState,
    rx: Option<Receiver<WorkerMessage>>,
    displayed_progress: f32,
    target_progress: f32,
    status_label: String,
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
            input_path: None,
            output_file_name: String::new(),
            output_folder: None,
            mode: InputMode::TargetSize,
            size_mb: 20.0,
            crf: cli::DEFAULT_CRF,
            resolution_percent: 100,
            use_gpu: false,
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

    fn has_status(&self) -> bool {
        !matches!(self.job, JobState::Idle)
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

    fn draw_header(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let (mark_rect, _) =
                ui.allocate_exact_size(egui::vec2(4.0, 28.0), egui::Sense::hover());
            ui.painter()
                .rect_filled(mark_rect, CornerRadius::ZERO, ACCENT);
            ui.add_space(2.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(mono("VVise", 22.0, TEXT).strong());
                ui.label(mono(
                    "H.264 VIDEO COMPRESSOR // TACTICAL TELEMETRY",
                    8.5,
                    MUTED,
                ));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(mono(
                    format!("SYS // v{}", env!("CARGO_PKG_VERSION")),
                    9.5,
                    MUTED,
                ));
            });
        });
        ui.add_space(2.0);
        let (rule_rect, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(rule_rect, CornerRadius::ZERO, BORDER);
        ui.add_space(8.0);
    }

    fn draw_drop_zone(&mut self, ui: &mut egui::Ui, height: f32) {
        let working = self.is_working();
        let hovering = ui.ctx().input(|input| !input.raw.hovered_files.is_empty());
        let sense = if working {
            egui::Sense::hover()
        } else {
            egui::Sense::click()
        };

        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), height), sense);
        let active = (response.hovered() || hovering) && !working;
        let loaded = self.input_path.is_some();
        let (fill, border, width) = if active {
            (accent_soft_fill(), ACCENT_HOVER, 2.0)
        } else if loaded {
            (
                Color32::from_rgba_unmultiplied(20, 15, 19, 220),
                ACCENT,
                1.0,
            )
        } else {
            (panel_fill(), BORDER, 1.0)
        };
        let painter = ui.painter();
        painter.rect_filled(rect, CARD_RADIUS, fill);
        painter.rect_stroke(
            rect,
            CARD_RADIUS,
            Stroke::new(width, border),
            egui::StrokeKind::Inside,
        );
        draw_corner_brackets(
            painter,
            rect,
            if active { ACCENT_HOVER } else { ACCENT },
            BRACKET_ARM,
        );

        painter.text(
            rect.min + egui::vec2(14.0, 12.0),
            Align2::LEFT_TOP,
            "INPUT // CH-01",
            FontId::monospace(9.0),
            if active || loaded {
                ACCENT_HOVER
            } else {
                MUTED
            },
        );
        let target_state = if working {
            "RX // ENCODING"
        } else if active {
            "TGT // ACQUIRE"
        } else if loaded {
            "TGT // LOCKED"
        } else {
            "TGT // STANDBY"
        };
        painter.text(
            rect.right_top() + egui::vec2(-14.0, 12.0),
            Align2::RIGHT_TOP,
            target_state,
            FontId::monospace(8.5),
            if active || loaded {
                ACCENT_HOVER
            } else {
                MUTED
            },
        );

        // Crimson target reticle: subtle while idle, hot on hover or file lock.
        let center = rect.center();
        let compact = rect.height() < 160.0;
        let radius = if compact { 18.0 } else { 22.0 };
        let outer_tick = radius + if compact { 10.0 } else { 12.0 };
        let glow = active || loaded;
        let reticle = if glow {
            ACCENT_GLOW
        } else {
            Color32::from_rgba_unmultiplied(225, 29, 72, 115)
        };
        if glow {
            painter.circle_filled(
                center,
                radius + 8.0,
                Color32::from_rgba_unmultiplied(225, 29, 72, 20),
            );
            painter.circle_stroke(
                center,
                radius + 4.5,
                Stroke::new(1.0, Color32::from_rgba_unmultiplied(244, 63, 94, 85)),
            );
        }
        painter.circle_stroke(center, radius, Stroke::new(1.5, reticle));
        let inner = radius - 5.0;
        let plus = Stroke::new(1.0, reticle);
        painter.line_segment(
            [
                center - egui::vec2(inner, 0.0),
                center + egui::vec2(inner, 0.0),
            ],
            plus,
        );
        painter.line_segment(
            [
                center - egui::vec2(0.0, inner),
                center + egui::vec2(0.0, inner),
            ],
            plus,
        );
        let tick_stroke = Stroke::new(1.5, reticle);
        for (dx, dy) in [(1.0f32, 0.0f32), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
            let start = center + egui::vec2(dx * (radius + 4.0), dy * (radius + 4.0));
            let end = center + egui::vec2(dx * outer_tick, dy * outer_tick);
            painter.line_segment([start, end], tick_stroke);
        }
        painter.circle_filled(center, 1.5, reticle);

        let title_size = if compact { 13.5 } else { 15.0 };
        let subtitle_size = if compact { 9.0 } else { 9.5 };
        let max_chars = ((rect.width() - 32.0) / (title_size * 0.61)).max(12.0) as usize;
        let title = match &self.input_path {
            Some(path) => elide(
                &path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string()),
                max_chars,
            ),
            None => "Drop a video here".to_string(),
        };
        let subtitle = if working {
            "Compression in progress..."
        } else if loaded {
            "Click or drop another file to replace"
        } else {
            "or click to browse for a video file"
        };
        let title_color = if loaded || active { ACCENT_HOVER } else { TEXT };
        let text_y = center.y + if compact { 38.0 } else { 46.0 };
        painter.text(
            egui::pos2(center.x, text_y),
            Align2::CENTER_CENTER,
            title,
            FontId::monospace(title_size),
            title_color,
        );
        painter.text(
            egui::pos2(center.x, text_y + if compact { 15.0 } else { 17.0 }),
            Align2::CENTER_CENTER,
            subtitle,
            FontId::monospace(subtitle_size),
            MUTED,
        );

        let mut browse = response.clicked() && !working;
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let button = egui::Button::new(mono("Select Video File", 11.5, TEXT).strong())
                .corner_radius(CARD_RADIUS)
                .min_size(egui::vec2(150.0, 28.0));
            if ui.add_enabled(!working, button).clicked() {
                browse = true;
            }
            if !loaded {
                ui.add_space(2.0);
                ui.label(mono("MP4 // MOV // MKV // WEBM // AVI", 8.5, MUTED));
            }
        });

        if browse {
            self.browse_for_video();
        }
    }

    fn draw_output(&mut self, ui: &mut egui::Ui) {
        let working = self.is_working();
        let has_input = self.input_path.is_some();
        let editable = has_input && !working;
        let mut filename_changed = false;
        let mut change_folder = false;

        tactical_card(ui, true, |ui| {
            ui.set_min_width(ui.available_width());
            section_heading(ui, "OUTPUT");

            ui.label(mono("Filename", 11.0, MUTED));
            let hint = if has_input {
                "output_vvise.mp4"
            } else {
                "Select a video file first"
            };
            let response = ui
                .add_enabled_ui(editable, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.output_file_name)
                            .hint_text(hint)
                            .desired_width(f32::INFINITY)
                            .margin(egui::Margin::symmetric(9, 7))
                            .font(egui::TextStyle::Monospace),
                    )
                })
                .inner;
            filename_changed = response.changed();

            ui.add_space(4.0);
            let has_folder = self.output_folder.is_some();
            let folder_text = self
                .output_folder
                .as_ref()
                .map(|folder| folder.display().to_string())
                .unwrap_or_else(|| "Select a video file first".to_string());
            ui.horizontal(|ui| {
                ui.label(mono("Save folder", 11.0, MUTED));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let change = egui::Button::new(mono("Change...", 11.0, TEXT))
                        .corner_radius(CARD_RADIUS)
                        .min_size(egui::vec2(74.0, 26.0));
                    if ui.add_enabled(editable, change).clicked() {
                        change_folder = true;
                    }
                    ui.add_space(2.0);
                    let label =
                        ui.add(egui::Label::new(mono(&folder_text, 10.0, MUTED)).truncate());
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
        tactical_card(ui, false, |ui| {
            ui.set_min_width(ui.available_width());
            section_heading(ui, "ENCODING MODE");

            let gap = 6.0;
            let tab_width = ((ui.available_width() - gap) / 2.0).max(80.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                if mode_button(
                    ui,
                    "Target Size",
                    self.mode == InputMode::TargetSize,
                    tab_width,
                    28.0,
                    !working,
                ) {
                    self.mode = InputMode::TargetSize;
                }
                if mode_button(
                    ui,
                    "Quality (CRF)",
                    self.mode == InputMode::Quality,
                    tab_width,
                    28.0,
                    !working,
                ) {
                    self.mode = InputMode::Quality;
                }
            });

            ui.add_space(5.0);
            match self.mode {
                InputMode::TargetSize => {
                    ui.horizontal(|ui| {
                        ui.label(mono("Maximum file size", 11.5, TEXT));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.scope(|ui| {
                                ui.style_mut().override_font_id = Some(FontId::monospace(12.0));
                                ui.add_enabled(
                                    !working,
                                    egui::DragValue::new(&mut self.size_mb)
                                        .range(1.0..=100_000.0)
                                        .speed(0.5)
                                        .max_decimals(2)
                                        .suffix(" MB"),
                                );
                            });
                        });
                    });
                    ui.label(mono(
                        "Two-pass H.264 with strict size verification.",
                        10.0,
                        MUTED,
                    ));
                }
                InputMode::Quality => {
                    ui.horizontal(|ui| {
                        ui.label(mono(format!("CRF {}", self.crf), 12.0, TEXT).strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(mono("18 higher // 35 smaller", 9.0, MUTED));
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
                        "Lower CRF means higher quality and a larger file.",
                        10.0,
                        MUTED,
                    ));
                }
            }
        });
    }

    fn draw_resolution(&mut self, ui: &mut egui::Ui) {
        let working = self.is_working();
        tactical_card(ui, false, |ui| {
            ui.set_min_width(ui.available_width());
            section_heading(ui, "RESOLUTION");

            let gap = 6.0;
            let tab_width = ((ui.available_width() - gap * 3.0) / 4.0).max(44.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for percent in [100u8, 75, 50, 25] {
                    let label = format!("{percent}%");
                    if mode_button(
                        ui,
                        &label,
                        self.resolution_percent == percent,
                        tab_width,
                        28.0,
                        !working,
                    ) {
                        self.resolution_percent = percent;
                    }
                }
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(mono(
                    format!("{:>3}%", self.resolution_percent),
                    10.5,
                    ACCENT_HOVER,
                ));
                let note = if self.resolution_percent == 100 {
                    "Source resolution // aspect kept // even dimensions"
                } else {
                    "of source // aspect kept // even dimensions"
                };
                ui.add(egui::Label::new(mono(note, 9.0, MUTED)).truncate());
            });
        });
    }

    fn draw_gpu(&mut self, ui: &mut egui::Ui) {
        let working = self.is_working();
        tactical_card(ui, false, |ui| {
            ui.set_min_width(ui.available_width());
            ui.add_enabled(
                !working,
                egui::Checkbox::new(&mut self.use_gpu, mono("Use GPU acceleration", 11.5, TEXT)),
            );
            if self.use_gpu {
                ui.add_space(1.0);
                let note = match self.mode {
                    InputMode::TargetSize => {
                        "Size mode always uses two-pass libx264, even with GPU enabled."
                    }
                    InputMode::Quality => {
                        "Tries NVENC, AMF, or QSV, then falls back to libx264 if needed."
                    }
                };
                ui.label(mono(note, 9.5, MUTED));
            }
        });
    }

    fn draw_compress(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let working = self.is_working();
        let enabled = self.input_path.is_some() && !working;
        let label = if working {
            "Compressing..."
        } else {
            "Compress"
        };
        if accent_button(
            ui,
            label,
            enabled,
            egui::vec2(ui.available_width(), 38.0),
            14.0,
        ) {
            self.start_compression(ctx);
        }
    }

    fn draw_status(&self, ui: &mut egui::Ui) {
        match &self.job {
            JobState::Idle => {}
            JobState::Working => self.draw_progress(ui),
            JobState::Done(result) => draw_done(ui, result),
            JobState::Failed(message) => draw_error(ui, message),
        }
    }

    fn draw_progress(&self, ui: &mut egui::Ui) {
        tactical_card(ui, true, |ui| {
            ui.set_min_width(ui.available_width());
            section_heading(ui, "PROGRESS");
            let label = if self.status_label.is_empty() {
                "Compressing..."
            } else {
                self.status_label.as_str()
            };
            ui.horizontal(|ui| {
                let available = ui.available_width();
                ui.allocate_ui_with_layout(
                    egui::vec2((available - 52.0).max(40.0), 18.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.add(egui::Label::new(mono(label, 11.0, TEXT)).truncate());
                    },
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        mono(
                            format!("{:.0}%", self.displayed_progress * 100.0),
                            12.5,
                            ACCENT_HOVER,
                        )
                        .strong(),
                    );
                });
            });
            ui.add_space(7.0);
            draw_progress_bar(ui, self.displayed_progress, ACCENT);
        });
    }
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
                // A size-target retry restarted the encode: follow the bar back down.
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
            .frame(egui::Frame::new().fill(BG))
            .show(ui, |ui| {
                // Tile the procedural film grain across the full window background.
                let rect = ui.max_rect();
                let uv = egui::Rect::from_min_size(egui::Pos2::ZERO, rect.size() / GRAIN_TILE);
                ui.painter()
                    .image(self.grain.id(), rect, uv, Color32::WHITE);

                egui::Frame::new()
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                self.draw_header(ui);
                                let available = ui.available_width();
                                match layout_mode(available) {
                                    LayoutMode::TwoColumn => {
                                        let left_width =
                                            ((available - COLUMN_GAP) * 0.5).floor().max(0.0);
                                        let right_width =
                                            (available - COLUMN_GAP - left_width).max(0.0);
                                        ui.horizontal_top(|ui| {
                                            ui.spacing_mut().item_spacing.x = COLUMN_GAP;
                                            ui.vertical(|ui| {
                                                ui.set_width(left_width);
                                                self.draw_drop_zone(ui, 170.0);
                                                if self.has_status() {
                                                    ui.add_space(8.0);
                                                    self.draw_status(ui);
                                                }
                                            });
                                            ui.vertical(|ui| {
                                                ui.set_width(right_width);
                                                self.draw_output(ui);
                                                ui.add_space(8.0);
                                                self.draw_settings(ui);
                                                ui.add_space(8.0);
                                                self.draw_resolution(ui);
                                                ui.add_space(8.0);
                                                self.draw_gpu(ui);
                                                ui.add_space(8.0);
                                                self.draw_compress(ui, &ctx);
                                            });
                                        });
                                    }
                                    LayoutMode::SingleColumn => {
                                        self.draw_drop_zone(ui, 140.0);
                                        ui.add_space(8.0);
                                        self.draw_output(ui);
                                        ui.add_space(8.0);
                                        self.draw_settings(ui);
                                        ui.add_space(8.0);
                                        self.draw_resolution(ui);
                                        ui.add_space(8.0);
                                        self.draw_gpu(ui);
                                        ui.add_space(8.0);
                                        self.draw_compress(ui, &ctx);
                                        if self.has_status() {
                                            ui.add_space(8.0);
                                            self.draw_status(ui);
                                        }
                                    }
                                }
                            });
                    });
            });
    }
}

fn configure_style(ctx: &egui::Context) {
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        style.spacing.item_spacing = egui::vec2(8.0, 5.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        for (text_style, size) in [
            (egui::TextStyle::Small, 10.0),
            (egui::TextStyle::Body, 12.0),
            (egui::TextStyle::Monospace, 11.5),
            (egui::TextStyle::Button, 12.0),
            (egui::TextStyle::Heading, 18.0),
        ] {
            style
                .text_styles
                .insert(text_style, FontId::new(size, FontFamily::Monospace));
        }
        let visuals = &mut style.visuals;
        visuals.panel_fill = BG;
        visuals.window_fill = BG;
        visuals.extreme_bg_color = FIELD_BG;
        visuals.faint_bg_color = Color32::from_rgb(0x10, 0x10, 0x14);
        visuals.selection.bg_fill = ACCENT;
        visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
        visuals.hyperlink_color = ACCENT_HOVER;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        visuals.widgets.noninteractive.corner_radius = CARD_RADIUS;
        visuals.widgets.inactive.weak_bg_fill = CARD_ALT;
        visuals.widgets.inactive.bg_fill = TRACK;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
        visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x24, 0x24, 0x2C);
        visuals.widgets.hovered.bg_fill = CARD_ALT;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_HOVER);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);
        visuals.widgets.active.weak_bg_fill = ACCENT_HOVER;
        visuals.widgets.active.bg_fill = ACCENT;
        visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT_GLOW);
        visuals.widgets.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
        visuals.widgets.open.weak_bg_fill = CARD_ALT;
        visuals.widgets.open.bg_fill = ACCENT;
        visuals.widgets.open.bg_stroke = Stroke::new(1.0, ACCENT_HOVER);
        visuals.widgets.inactive.corner_radius = CARD_RADIUS;
        visuals.widgets.hovered.corner_radius = CARD_RADIUS;
        visuals.widgets.active.corner_radius = CARD_RADIUS;
        visuals.widgets.open.corner_radius = CARD_RADIUS;
    });
}

fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(panel_fill())
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CARD_RADIUS)
        .inner_margin(egui::Margin::same(10))
}

fn tactical_card<R>(
    ui: &mut egui::Ui,
    primary: bool,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let response = card_frame().show(ui, add_contents);
    if primary {
        draw_corner_brackets(ui.painter(), response.response.rect, ACCENT, BRACKET_ARM);
    }
    response.inner
}

/// Paints L-shaped corner brackets along each corner of `rect`.
fn draw_corner_brackets(painter: &egui::Painter, rect: egui::Rect, color: Color32, arm: f32) {
    let r = rect.shrink(0.5);
    let arm = arm.min(r.width() * 0.5).min(r.height() * 0.5);
    let stroke = Stroke::new(1.5, color);
    let top_left = r.left_top();
    let top_right = r.right_top();
    let bottom_left = r.left_bottom();
    let bottom_right = r.right_bottom();
    painter.line_segment([top_left, egui::pos2(top_left.x + arm, top_left.y)], stroke);
    painter.line_segment([top_left, egui::pos2(top_left.x, top_left.y + arm)], stroke);
    painter.line_segment(
        [top_right, egui::pos2(top_right.x - arm, top_right.y)],
        stroke,
    );
    painter.line_segment(
        [top_right, egui::pos2(top_right.x, top_right.y + arm)],
        stroke,
    );
    painter.line_segment(
        [bottom_left, egui::pos2(bottom_left.x + arm, bottom_left.y)],
        stroke,
    );
    painter.line_segment(
        [bottom_left, egui::pos2(bottom_left.x, bottom_left.y - arm)],
        stroke,
    );
    painter.line_segment(
        [
            bottom_right,
            egui::pos2(bottom_right.x - arm, bottom_right.y),
        ],
        stroke,
    );
    painter.line_segment(
        [
            bottom_right,
            egui::pos2(bottom_right.x, bottom_right.y - arm),
        ],
        stroke,
    );
}

fn section_heading(ui: &mut egui::Ui, text: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(mono("//", 9.5, ACCENT).strong());
        ui.label(mono(text, 9.5, MUTED).strong());
    });
    ui.add_space(3.0);
}

fn mono(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text).monospace().size(size).color(color)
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
        .size(11.5)
        .strong()
        .color(if selected { Color32::WHITE } else { TEXT });
    ui.scope(|ui| {
        let widgets = &mut ui.style_mut().visuals.widgets;
        if selected {
            widgets.inactive.weak_bg_fill = ACCENT;
            widgets.hovered.weak_bg_fill = ACCENT_HOVER;
            widgets.active.weak_bg_fill = ACCENT_HOVER;
            widgets.inactive.bg_stroke = Stroke::new(1.0, ACCENT_GLOW);
            widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_GLOW);
            widgets.active.bg_stroke = Stroke::new(1.0, ACCENT_GLOW);
        } else {
            widgets.inactive.weak_bg_fill = FIELD_BG;
            widgets.hovered.weak_bg_fill = CARD_ALT;
            widgets.active.weak_bg_fill = CARD_ALT;
            widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
            widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_HOVER);
            widgets.active.bg_stroke = Stroke::new(1.0, ACCENT_HOVER);
        }
        ui.add_enabled(
            enabled,
            egui::Button::new(text)
                .min_size(egui::vec2(width, height))
                .corner_radius(CARD_RADIUS),
        )
    })
    .inner
    .clicked()
}

/// Crimson primary button that switches to the brighter hover accent on pointer-over.
fn accent_button(
    ui: &mut egui::Ui,
    label: &str,
    enabled: bool,
    min_size: egui::Vec2,
    font_size: f32,
) -> bool {
    let (base, hover, text_color) = if enabled {
        (ACCENT, ACCENT_HOVER, Color32::WHITE)
    } else {
        let dim = Color32::from_rgb(0x3B, 0x16, 0x22);
        (dim, dim, Color32::from_rgb(0x9A, 0x6B, 0x77))
    };
    ui.scope(|ui| {
        let widgets = &mut ui.style_mut().visuals.widgets;
        widgets.inactive.weak_bg_fill = base;
        widgets.hovered.weak_bg_fill = hover;
        widgets.active.weak_bg_fill = hover;
        widgets.inactive.bg_stroke = Stroke::new(1.0, base);
        widgets.hovered.bg_stroke = Stroke::new(1.0, hover);
        widgets.active.bg_stroke = Stroke::new(1.0, hover);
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
            .corner_radius(CARD_RADIUS),
        )
    })
    .inner
    .clicked()
}

fn draw_progress_bar(ui: &mut egui::Ui, fraction: f32, color: Color32) {
    let fraction = fraction.clamp(0.0, 1.0);
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 8.0), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CARD_RADIUS, TRACK);
    if fraction > 0.0 {
        let width = (rect.width() * fraction).clamp(0.0, rect.width());
        if width > 0.5 {
            let fill_rect = egui::Rect::from_min_size(rect.min, egui::vec2(width, rect.height()));
            painter.rect_filled(fill_rect, CARD_RADIUS, color);
        }
    }
    // Segmented telemetry ticks cut across the bar every 10%.
    for step in 1..10 {
        let x = rect.left() + rect.width() * (step as f32 / 10.0);
        painter.line_segment(
            [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
            Stroke::new(1.0, BG),
        );
    }
}

fn draw_done(ui: &mut egui::Ui, result: &JobResult) {
    tactical_card(ui, true, |ui| {
        ui.set_min_width(ui.available_width());
        section_heading(ui, "RESULT");
        ui.label(mono("Compression complete", 12.5, ACCENT_HOVER).strong());
        ui.add_space(3.0);
        let ratio = if result.input_bytes > 0 {
            format!(
                "{:.1}% OF ORIGINAL",
                result.output_bytes as f64 / result.input_bytes as f64 * 100.0
            )
        } else {
            String::new()
        };
        ui.horizontal(|ui| {
            ui.label(
                mono(
                    format!(
                        "{} -> {}",
                        format_bytes(result.input_bytes),
                        format_bytes(result.output_bytes)
                    ),
                    13.0,
                    TEXT,
                )
                .strong(),
            );
            if !ratio.is_empty() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(mono(ratio, 9.0, MUTED));
                });
            }
        });
        let method = if result.attempts > 1 {
            format!("{} // {} attempts", result.method, result.attempts)
        } else {
            result.method.clone()
        };
        ui.label(mono(method, 10.0, MUTED));
        let output_text = result.output.display().to_string();
        let output_label = ui.add(egui::Label::new(mono(&output_text, 9.0, MUTED)).truncate());
        output_label.on_hover_text(output_text);
        ui.add_space(8.0);
        let open = egui::Button::new(mono("Open Output Folder", 11.0, TEXT))
            .corner_radius(CARD_RADIUS)
            .min_size(egui::vec2(170.0, 30.0));
        if ui.add(open).clicked() {
            open_output_folder(&result.output);
        }
    });
}

fn draw_error(ui: &mut egui::Ui, message: &str) {
    let response = egui::Frame::new()
        .fill(error_fill())
        .stroke(Stroke::new(1.0, ERROR_BORDER))
        .corner_radius(CARD_RADIUS)
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            section_heading(ui, "FAULT");
            ui.label(mono("Compression failed", 12.0, ERROR).strong());
            ui.add_space(2.0);
            ui.add(egui::Label::new(mono(message, 10.0, TEXT)).wrap());
        });
    draw_corner_brackets(ui.painter(), response.response.rect, ACCENT, BRACKET_ARM);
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

fn elide(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut shortened: String = text.chars().take(max_chars.saturating_sub(3)).collect();
        shortened.push_str("...");
        shortened
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_sizes_for_the_result_card() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1_500), "1.5 KB");
        assert_eq!(format_bytes(20_000_000), "20.0 MB");
        assert_eq!(format_bytes(1_250_000_000), "1.25 GB");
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
    fn film_grain_is_a_deterministic_dark_256px_tile() {
        let grain = generate_film_grain();
        assert_eq!(grain.resolution(), [256, 256]);
        assert_eq!(grain.pixels().len(), 256 * 256);
        assert_eq!(grain, generate_film_grain());

        let mut total_luma = 0u64;
        let mut dust_specks = 0u32;
        for pixel in grain.pixels() {
            assert!(pixel.r() <= 90 && pixel.g() <= 90 && pixel.b() <= 95);
            total_luma += pixel.r() as u64 + pixel.g() as u64 + pixel.b() as u64;
            if pixel.r() > 20 || pixel.g() > 20 || pixel.b() > 20 {
                dust_specks += 1;
            }
        }
        let average_luma = total_luma as f64 / (grain.pixels().len() * 3) as f64;
        assert!(average_luma < 14.0);
        assert!(dust_specks > 0);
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
