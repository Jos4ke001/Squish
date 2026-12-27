use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, RichText, Stroke};

use crate::cli;
use crate::compress::{self, CompressOptions, ProgressSink};
use crate::probe;

const MAX_CONTENT_WIDTH: f32 = 520.0;

// VVise palette: dirty-gray surfaces with crimson accents.
const BG: Color32 = Color32::from_rgb(0x16, 0x16, 0x18); // #161618
const CARD: Color32 = Color32::from_rgb(0x22, 0x22, 0x26); // #222226
const CARD_ALT: Color32 = Color32::from_rgb(0x2A, 0x2A, 0x2F);
const FIELD_BG: Color32 = Color32::from_rgb(0x1A, 0x1A, 0x1D);
const BORDER: Color32 = Color32::from_rgb(0x32, 0x32, 0x38); // #323238
const TRACK: Color32 = Color32::from_rgb(0x2A, 0x2A, 0x30);
const ACCENT: Color32 = Color32::from_rgb(0xC8, 0x1E, 0x1E); // #C81E1E
const ACCENT_HOVER: Color32 = Color32::from_rgb(0xE0, 0x24, 0x24); // #E02424
const ACCENT_SOFT: Color32 = Color32::from_rgb(0x32, 0x1B, 0x1D);
const TEXT: Color32 = Color32::from_rgb(0xEC, 0xEC, 0xEF);
const MUTED: Color32 = Color32::from_rgb(0x9A, 0x9A, 0xA4);
const SUCCESS: Color32 = Color32::from_rgb(74, 222, 128);
const SUCCESS_BG: Color32 = Color32::from_rgb(17, 40, 31);
const SUCCESS_BORDER: Color32 = Color32::from_rgb(32, 88, 61);
const ERROR: Color32 = Color32::from_rgb(248, 113, 113);
const ERROR_BG: Color32 = Color32::from_rgb(45, 23, 27);
const ERROR_BORDER: Color32 = Color32::from_rgb(96, 44, 51);

/// Start the desktop GUI. Used when vvise.exe is launched with no arguments.
pub fn run() -> ExitCode {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("VVise - H.264 Video Compressor")
            .with_inner_size([580.0, 700.0])
            .with_min_inner_size([500.0, 620.0]),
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
    input_path: Option<PathBuf>,
    output_file_name: String,
    output_folder: Option<PathBuf>,
    mode: InputMode,
    size_mb: f64,
    crf: u8,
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
        Self {
            input_path: None,
            output_file_name: String::new(),
            output_folder: None,
            mode: InputMode::TargetSize,
            size_mb: 20.0,
            crf: 23,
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
            let outcome = run_job(&input, &output, crf, max_size, gpu, &progress);
            let _ = tx.send(WorkerMessage::Finished(outcome));
            ctx_bg.request_repaint();
        });
    }

    fn draw_header(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new("VVise").size(28.0).strong().color(TEXT));
                ui.label(
                    RichText::new("Shrink videos with H.264")
                        .size(12.0)
                        .color(MUTED),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new("H.264 video compressor")
                        .size(11.5)
                        .color(MUTED),
                );
            });
        });
        ui.add_space(8.0);
    }

    fn draw_drop_zone(&mut self, ui: &mut egui::Ui) {
        let working = self.is_working();
        let hovering = ui.ctx().input(|input| !input.raw.hovered_files.is_empty());
        let sense = if working {
            egui::Sense::hover()
        } else {
            egui::Sense::click()
        };

        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 100.0), sense);
        let active = (response.hovered() || hovering) && !working;
        let (fill, border, width) = if active {
            (ACCENT_SOFT, ACCENT_HOVER, 2.0)
        } else {
            (CARD, BORDER, 1.0)
        };
        let radius = CornerRadius::same(12);
        let painter = ui.painter();
        painter.rect_filled(rect, radius, fill);
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(width, border),
            egui::StrokeKind::Inside,
        );

        let title = match &self.input_path {
            Some(path) => elide(
                &path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string()),
                46,
            ),
            None => "Drag and drop a video here".to_string(),
        };
        let subtitle = if working {
            "Compression in progress..."
        } else if self.input_path.is_some() {
            "Click or drop another file to change"
        } else {
            "or click to browse for a video file"
        };
        let title_color = if self.input_path.is_some() {
            ACCENT_HOVER
        } else {
            TEXT
        };
        painter.text(
            rect.center() - egui::vec2(0.0, 10.0),
            Align2::CENTER_CENTER,
            title,
            FontId::proportional(17.0),
            title_color,
        );
        painter.text(
            rect.center() + egui::vec2(0.0, 15.0),
            Align2::CENTER_CENTER,
            subtitle,
            FontId::proportional(12.5),
            MUTED,
        );

        let mut browse = response.clicked() && !working;
        let path_text = self
            .input_path
            .as_ref()
            .map(|path| path.display().to_string());

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let button =
                egui::Button::new(RichText::new("Select Video File").size(13.5).color(TEXT))
                    .corner_radius(8)
                    .min_size(egui::vec2(160.0, 32.0));
            if ui.add_enabled(!working, button).clicked() {
                browse = true;
            }
            ui.add_space(2.0);
            if let Some(path_text) = path_text {
                ui.add(
                    egui::Label::new(RichText::new(path_text).size(11.5).color(MUTED)).truncate(),
                );
            } else {
                ui.label(
                    RichText::new("MP4, MOV, MKV, WebM, AVI and more")
                        .size(11.5)
                        .color(MUTED),
                );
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

        egui::Frame::new()
            .fill(CARD)
            .stroke(Stroke::new(1.0, BORDER))
            .corner_radius(12)
            .inner_margin(egui::Margin::same(14))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(RichText::new("OUTPUT").size(10.5).strong().color(MUTED));
                ui.add_space(2.0);

                ui.label(RichText::new("Output filename").size(12.0).color(MUTED));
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
                                .margin(egui::Margin::symmetric(10, 7))
                                .font(egui::TextStyle::Body),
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
                    ui.label(RichText::new("Save folder").size(12.0).color(MUTED));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let change =
                            egui::Button::new(RichText::new("Change...").size(12.0).color(TEXT))
                                .corner_radius(8)
                                .min_size(egui::vec2(82.0, 28.0));
                        if ui.add_enabled(editable, change).clicked() {
                            change_folder = true;
                        }
                        ui.add_space(2.0);
                        let label = ui.add(
                            egui::Label::new(RichText::new(&folder_text).size(12.0).color(MUTED))
                                .truncate(),
                        );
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
        egui::Frame::new()
            .fill(CARD)
            .stroke(Stroke::new(1.0, BORDER))
            .corner_radius(12)
            .inner_margin(egui::Margin::same(14))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(
                    RichText::new("ENCODING MODE")
                        .size(10.5)
                        .strong()
                        .color(MUTED),
                );
                ui.add_space(4.0);

                let gap = 8.0;
                let tab_width = ((ui.available_width() - gap) / 2.0).max(100.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    if mode_button(
                        ui,
                        "Target File Size (MB)",
                        self.mode == InputMode::TargetSize,
                        tab_width,
                        !working,
                    ) {
                        self.mode = InputMode::TargetSize;
                    }
                    if mode_button(
                        ui,
                        "Quality (CRF)",
                        self.mode == InputMode::Quality,
                        tab_width,
                        !working,
                    ) {
                        self.mode = InputMode::Quality;
                    }
                });

                ui.add_space(8.0);
                match self.mode {
                    InputMode::TargetSize => {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Maximum file size").size(13.0).color(TEXT));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.add_enabled(
                                        !working,
                                        egui::DragValue::new(&mut self.size_mb)
                                            .range(1.0..=100_000.0)
                                            .speed(0.5)
                                            .max_decimals(2)
                                            .suffix(" MB"),
                                    );
                                },
                            );
                        });
                        ui.label(
                            RichText::new(
                                "Two-pass H.264 targeting this limit, with strict size verification.",
                            )
                            .size(11.5)
                            .color(MUTED),
                        );
                    }
                    InputMode::Quality => {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("CRF {}", self.crf))
                                    .size(13.0)
                                    .strong()
                                    .color(TEXT),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new("18 higher quality  ·  35 smaller")
                                            .size(11.5)
                                            .color(MUTED),
                                    );
                                },
                            );
                        });
                        ui.add_enabled(
                            !working,
                            egui::Slider::new(&mut self.crf, 18..=35)
                                .show_value(false)
                                .trailing_fill(true),
                        );
                        ui.label(
                            RichText::new("Lower CRF means higher quality and a larger file.")
                                .size(11.5)
                                .color(MUTED),
                        );
                    }
                }

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);
                ui.add_enabled(
                    !working,
                    egui::Checkbox::new(
                        &mut self.use_gpu,
                        RichText::new("Use GPU Acceleration").size(13.0).color(TEXT),
                    ),
                );
                if self.use_gpu {
                    let note = match self.mode {
                        InputMode::TargetSize => {
                            "Size mode always uses two-pass libx264, even with GPU enabled."
                        }
                        InputMode::Quality => {
                            "Tries NVENC, AMF, or QSV, then falls back to libx264 if needed."
                        }
                    };
                    ui.label(RichText::new(note).size(11.5).color(MUTED));
                }
            });
        ui.add_space(10.0);
    }

    fn draw_action(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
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
            egui::vec2(ui.available_width(), 42.0),
            16.0,
        ) {
            self.start_compression(ctx);
        }

        ui.add_space(8.0);
        match &self.job {
            JobState::Idle => {
                if self.input_path.is_none() {
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("Choose a video file to get started.")
                                .size(11.5)
                                .color(MUTED),
                        );
                    });
                }
            }
            JobState::Working => self.draw_progress(ui),
            JobState::Done(result) => draw_done(ui, result),
            JobState::Failed(message) => draw_error(ui, message),
        }
    }

    fn draw_progress(&self, ui: &mut egui::Ui) {
        egui::Frame::new()
            .fill(CARD)
            .stroke(Stroke::new(1.0, BORDER))
            .corner_radius(12)
            .inner_margin(egui::Margin::same(14))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    let label = if self.status_label.is_empty() {
                        "Compressing..."
                    } else {
                        self.status_label.as_str()
                    };
                    ui.label(RichText::new(label).size(12.5).color(TEXT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{:.0}%", self.displayed_progress * 100.0))
                                .size(12.5)
                                .strong()
                                .color(ACCENT_HOVER),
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
            .frame(
                egui::Frame::new()
                    .fill(BG)
                    .inner_margin(egui::Margin::same(16)),
            )
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let available = ui.available_width();
                        let content_width = available.min(MAX_CONTENT_WIDTH);
                        let side = ((available - content_width) / 2.0).max(0.0);
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.add_space(side);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                ui.set_width(content_width);
                                self.draw_header(ui);
                                self.draw_drop_zone(ui);
                                ui.add_space(10.0);
                                self.draw_output(ui);
                                ui.add_space(10.0);
                                self.draw_settings(ui);
                                self.draw_action(ui, &ctx);
                            });
                        });
                    });
            });
    }
}

fn configure_style(ctx: &egui::Context) {
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(12.0, 6.0);
        let visuals = &mut style.visuals;
        visuals.panel_fill = BG;
        visuals.window_fill = BG;
        visuals.extreme_bg_color = FIELD_BG;
        visuals.faint_bg_color = Color32::from_rgb(0x1C, 0x1C, 0x20);
        visuals.selection.bg_fill = ACCENT;
        visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
        visuals.hyperlink_color = ACCENT_HOVER;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        visuals.widgets.inactive.weak_bg_fill = CARD_ALT;
        visuals.widgets.inactive.bg_fill = TRACK;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
        visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x2E, 0x2E, 0x34);
        visuals.widgets.hovered.bg_fill = CARD_ALT;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);
        visuals.widgets.active.weak_bg_fill = ACCENT_HOVER;
        visuals.widgets.active.bg_fill = ACCENT;
        visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT_HOVER);
        visuals.widgets.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
        visuals.widgets.open.weak_bg_fill = CARD_ALT;
        visuals.widgets.open.bg_stroke = Stroke::new(1.0, ACCENT);
        visuals.widgets.inactive.corner_radius = CornerRadius::same(7);
        visuals.widgets.hovered.corner_radius = CornerRadius::same(7);
        visuals.widgets.active.corner_radius = CornerRadius::same(7);
        visuals.widgets.open.corner_radius = CornerRadius::same(7);
    });
}

fn mode_button(ui: &mut egui::Ui, label: &str, selected: bool, width: f32, enabled: bool) -> bool {
    let text = RichText::new(label).size(13.0).strong().color(if selected {
        Color32::WHITE
    } else {
        TEXT
    });
    ui.scope(|ui| {
        let widgets = &mut ui.style_mut().visuals.widgets;
        if selected {
            widgets.inactive.weak_bg_fill = ACCENT;
            widgets.hovered.weak_bg_fill = ACCENT_HOVER;
            widgets.active.weak_bg_fill = ACCENT_HOVER;
            widgets.inactive.bg_stroke = Stroke::new(1.0, ACCENT);
            widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_HOVER);
            widgets.active.bg_stroke = Stroke::new(1.0, ACCENT_HOVER);
        } else {
            widgets.inactive.weak_bg_fill = FIELD_BG;
            widgets.hovered.weak_bg_fill = CARD_ALT;
            widgets.active.weak_bg_fill = CARD_ALT;
            widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
            widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
            widgets.active.bg_stroke = Stroke::new(1.0, ACCENT_HOVER);
        }
        ui.add_enabled(
            enabled,
            egui::Button::new(text)
                .min_size(egui::vec2(width, 32.0))
                .corner_radius(8),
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
        let dim = Color32::from_rgb(0x3A, 0x22, 0x24);
        (dim, dim, Color32::from_rgb(0x93, 0x76, 0x78))
    };
    ui.scope(|ui| {
        let widgets = &mut ui.style_mut().visuals.widgets;
        widgets.inactive.weak_bg_fill = base;
        widgets.hovered.weak_bg_fill = hover;
        widgets.active.weak_bg_fill = hover;
        widgets.inactive.bg_stroke = Stroke::NONE;
        widgets.hovered.bg_stroke = Stroke::NONE;
        widgets.active.bg_stroke = Stroke::NONE;
        ui.add_enabled(
            enabled,
            egui::Button::new(
                RichText::new(label)
                    .size(font_size)
                    .strong()
                    .color(text_color),
            )
            .min_size(min_size)
            .corner_radius(10),
        )
    })
    .inner
    .clicked()
}

fn draw_progress_bar(ui: &mut egui::Ui, fraction: f32, color: Color32) {
    let fraction = fraction.clamp(0.0, 1.0);
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 12.0), egui::Sense::hover());
    let radius = CornerRadius::same(6);
    ui.painter().rect_filled(rect, radius, TRACK);
    if fraction > 0.0 {
        let width = (rect.width() * fraction).clamp(0.0, rect.width());
        if width > 0.5 {
            let fill_rect = egui::Rect::from_min_size(rect.min, egui::vec2(width, rect.height()));
            let fill_radius = CornerRadius::same((width.min(12.0) / 2.0).round() as u8);
            ui.painter().rect_filled(fill_rect, fill_radius, color);
        }
    }
}

fn draw_done(ui: &mut egui::Ui, result: &JobResult) {
    egui::Frame::new()
        .fill(SUCCESS_BG)
        .stroke(Stroke::new(1.0, SUCCESS_BORDER))
        .corner_radius(12)
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                RichText::new("Compression complete")
                    .size(14.5)
                    .strong()
                    .color(SUCCESS),
            );
            ui.add_space(2.0);
            let ratio = if result.input_bytes > 0 {
                format!(
                    " ({:.1}% of original)",
                    result.output_bytes as f64 / result.input_bytes as f64 * 100.0
                )
            } else {
                String::new()
            };
            ui.label(
                RichText::new(format!(
                    "{} -> {}{}",
                    format_bytes(result.input_bytes),
                    format_bytes(result.output_bytes),
                    ratio
                ))
                .size(12.5)
                .color(TEXT),
            );
            let method = if result.attempts > 1 {
                format!("{} · {} attempts", result.method, result.attempts)
            } else {
                result.method.clone()
            };
            ui.label(RichText::new(method).size(11.5).color(MUTED));
            let output_text = result.output.display().to_string();
            let output_label = ui.add(
                egui::Label::new(RichText::new(&output_text).size(11.5).color(MUTED)).truncate(),
            );
            output_label.on_hover_text(output_text);
            ui.add_space(6.0);
            if accent_button(
                ui,
                "Open Output Folder",
                true,
                egui::vec2(190.0, 34.0),
                13.5,
            ) {
                open_output_folder(&result.output);
            }
        });
}

fn draw_error(ui: &mut egui::Ui, message: &str) {
    egui::Frame::new()
        .fill(ERROR_BG)
        .stroke(Stroke::new(1.0, ERROR_BORDER))
        .corner_radius(12)
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                RichText::new("Compression failed")
                    .size(14.5)
                    .strong()
                    .color(ERROR),
            );
            ui.add_space(2.0);
            ui.add(egui::Label::new(RichText::new(message).size(12.0).color(TEXT)).wrap());
        });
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
        gpu,
        force: true,
    };
    let summary = compress::compress_video_with_progress(&options, progress)
        .map_err(|error| format!("{error:#}"))?;
    let method = match summary.target_video_bps {
        Some(video_bps) => format!("libx264 two-pass, {} kbps target", video_bps / 1000),
        None => format!("{}, CRF {crf}", summary.encoder.ffmpeg_name()),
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
