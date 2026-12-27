#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cli;
mod compress;
mod encoder;
mod gui;
mod probe;
mod tools;

use std::fs;
use std::path::Path;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::Parser;

use crate::cli::Cli;
use crate::compress::CompressOptions;

fn main() -> ExitCode {
    // No arguments (for example double-clicking vvise.exe) opens the desktop GUI.
    if std::env::args_os().len() == 1 {
        return gui::run();
    }

    #[cfg(all(windows, not(debug_assertions)))]
    attach_parent_console();

    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

/// Release builds use the Windows GUI subsystem so no console flashes when the
/// app is launched without arguments. When invoked with CLI arguments from a
/// terminal, reattach to that terminal so help, progress, and errors are visible.
#[cfg(all(windows, not(debug_assertions)))]
fn attach_parent_console() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(dw_process_id: u32) -> i32;
    }

    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();

    if !cli.input.is_file() {
        bail!("input file not found: {}", cli.input.display());
    }

    let output = cli.output_path();
    compress_and_report(
        &cli.input,
        &output,
        cli.crf,
        cli.max_size,
        cli.scale,
        cli.gpu,
        cli.force,
    )
}

/// Probe and compress one file, printing the header and result summary.
#[allow(clippy::too_many_arguments)]
fn compress_and_report(
    input: &Path,
    output: &Path,
    crf: u8,
    max_size: Option<u64>,
    scale_percent: u8,
    gpu: bool,
    force: bool,
) -> Result<()> {
    let info = probe::probe_video(input)
        .with_context(|| format!("failed to inspect {}", input.display()))?;

    let original_bytes = fs::metadata(input).ok().map(|meta| meta.len());
    let mode = match max_size {
        Some(max_size) => format!("H.264 two-pass, max {}", format_size(max_size)),
        None => format!("H.264 CRF {crf}"),
    };
    let scale_note = if scale_percent < compress::MAX_SCALE_PERCENT {
        format!("  {}% scale", scale_percent)
    } else {
        String::new()
    };

    eprintln!(
        "{}  {}x{}  {}  {mode}{scale_note}",
        input.display(),
        info.width,
        info.height,
        format_duration(info.duration),
    );

    let summary = compress::compress_video(&CompressOptions {
        input,
        output,
        info: &info,
        crf,
        max_size,
        scale_percent,
        gpu,
        force,
    })?;

    let size_note = match original_bytes {
        Some(before) if before > 0 => format!(
            " ({:.1}% of original size)",
            summary.output_bytes as f64 / before as f64 * 100.0
        ),
        _ => String::new(),
    };
    let method = match summary.target_video_bps {
        Some(video_bps) => format!("libx264 two-pass, {} kbps target", video_bps / 1000),
        None => format!("{}, CRF {crf}", summary.encoder.ffmpeg_name()),
    };
    let retry_note = if summary.attempts > 1 {
        format!(", {} attempts", summary.attempts)
    } else {
        String::new()
    };

    println!(
        "Wrote {}{} [{method}{retry_note}]",
        output.display(),
        size_note
    );

    Ok(())
}

fn format_duration(seconds: f64) -> String {
    let total_seconds = seconds.max(0.0) as u64;
    format!(
        "{:02}:{:02}:{:02}",
        total_seconds / 3600,
        (total_seconds % 3600) / 60,
        total_seconds % 60
    )
}

fn format_size(bytes: u64) -> String {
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
