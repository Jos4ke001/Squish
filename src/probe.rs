use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::tools;

/// Basic video metadata returned by `ffprobe`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VideoInfo {
    /// Duration in seconds.
    pub duration: f64,
    pub width: u32,
    pub height: u32,
}

impl VideoInfo {
    /// Duration in whole milliseconds for driving a progress bar.
    pub fn duration_millis(&self) -> u64 {
        (self.duration * 1000.0).round().max(1.0) as u64
    }
}

/// Ask `ffprobe` for the first video stream's resolution and the container duration.
pub fn probe_video(path: &Path) -> Result<VideoInfo> {
    let mut command = Command::new(tools::ffprobe());
    tools::hide_console(&mut command);
    let output = command
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height:format=duration",
            "-of",
            "default=noprint_wrappers=1",
        ])
        .arg(path)
        .output()
        .context("failed to run ffprobe; make sure ffmpeg (which includes ffprobe) is installed and on PATH")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let details = stderr.trim();
        if details.is_empty() {
            bail!("ffprobe exited with {}", output.status);
        }
        bail!("ffprobe exited with {}: {details}", output.status);
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_probe_output(&stdout)
}

fn parse_probe_output(output: &str) -> Result<VideoInfo> {
    let mut width = None;
    let mut height = None;
    let mut duration = None;

    for line in output.lines() {
        let Some((key, value)) = line.trim().split_once('=') else {
            continue;
        };

        let value = value.trim();
        match key.trim() {
            "width" => width = value.parse::<u32>().ok(),
            "height" => height = value.parse::<u32>().ok(),
            "duration" => duration = value.parse::<f64>().ok(),
            _ => {}
        }
    }

    let width = width.filter(|&value| value > 0).context(
        "ffprobe did not report a valid video width; does the input contain a video stream?",
    )?;
    let height = height.filter(|&value| value > 0).context(
        "ffprobe did not report a valid video height; does the input contain a video stream?",
    )?;
    let duration = duration
        .filter(|&value| value.is_finite() && value > 0.0)
        .context("ffprobe did not report a valid video duration")?;

    Ok(VideoInfo {
        duration,
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ffprobe_key_value_output() {
        let output = "\nwidth=1920\nheight=1080\nduration=83.456000\n";

        let info = parse_probe_output(output).unwrap();

        assert_eq!(
            info,
            VideoInfo {
                duration: 83.456,
                width: 1920,
                height: 1080,
            }
        );
        assert_eq!(info.duration_millis(), 83_456);
    }

    #[test]
    fn parses_wrapped_sections_too() {
        let output =
            "[STREAM]\nwidth=640\nheight=360\n[/STREAM]\n[FORMAT]\nduration=2.5\n[/FORMAT]\n";

        assert_eq!(
            parse_probe_output(output).unwrap(),
            VideoInfo {
                duration: 2.5,
                width: 640,
                height: 360,
            }
        );
    }

    #[test]
    fn rejects_missing_or_invalid_fields() {
        assert!(parse_probe_output("width=1920\nheight=1080\nduration=N/A\n").is_err());
        assert!(parse_probe_output("width=1920\nheight=1080\nduration=0\n").is_err());
        assert!(parse_probe_output("width=0\nheight=1080\nduration=10\n").is_err());
        assert!(parse_probe_output("width=1920\nduration=10\n").is_err());
        assert!(parse_probe_output("").is_err());
    }
}
