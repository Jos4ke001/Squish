use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use clap::Parser;

/// Default H.264 constant rate factor (x264's default).
pub const DEFAULT_CRF: u8 = 23;

/// Highest CRF value accepted by libx264.
pub const MAX_CRF: u8 = 51;

/// Maximum output size used when `--max-size` is passed without a value.
pub const DEFAULT_MAX_SIZE: &str = "20MB";

/// Default resolution scale: keep the source resolution.
pub const DEFAULT_SCALE_PERCENT: u8 = 100;

/// Compress a video with H.264 CRF or bitrate-targeted two-pass encoding.
#[derive(Debug, Parser)]
#[command(
    name = "vvise",
    version,
    about = "Shrink videos with H.264 compression",
    long_about = "Shrink videos with H.264 compression while showing a live progress bar. Use --max-size for a strict output size limit with size-targeted encoding, --scale to reduce resolution, or --gpu to prefer hardware decoding and encoding."
)]
pub struct Cli {
    /// Input video file
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output file [default: <INPUT stem>_vvise.mp4 next to INPUT]
    #[arg(short, long, value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// H.264 constant rate factor, 0-51 (lower is higher quality and a larger file)
    #[arg(
        long,
        value_name = "CRF",
        default_value_t = DEFAULT_CRF,
        value_parser = parse_crf,
        conflicts_with = "max_size"
    )]
    pub crf: u8,

    /// Maximum output size (e.g. 20MB, 1.5GB, 500MiB); omit the value for 20MB. Enables size-targeted encoding
    #[arg(
        long,
        value_name = "SIZE",
        num_args = 0..=1,
        default_missing_value = DEFAULT_MAX_SIZE,
        value_parser = parse_size
    )]
    pub max_size: Option<u64>,

    /// Scale output resolution by percentage, 10-100 (e.g. 50% or 50)
    #[arg(
        long,
        value_name = "PERCENT",
        default_value_t = DEFAULT_SCALE_PERCENT,
        value_parser = parse_scale
    )]
    pub scale: u8,

    /// Prefer a hardware H.264 encoder (NVENC, AMF, QSV), falling back to libx264
    #[arg(long)]
    pub gpu: bool,

    /// Overwrite OUTPUT if it already exists
    #[arg(short, long)]
    pub force: bool,
}

impl Cli {
    /// Return the explicit output path, or `<stem>_vvise.mp4` beside the input.
    pub fn output_path(&self) -> PathBuf {
        self.output
            .clone()
            .unwrap_or_else(|| default_output_path(&self.input))
    }
}

fn parse_crf(value: &str) -> Result<u8, String> {
    match value.parse::<i64>() {
        Ok(crf) if (0..=i64::from(MAX_CRF)).contains(&crf) => Ok(crf as u8),
        _ => Err(format!("CRF must be an integer between 0 and {MAX_CRF}")),
    }
}

fn parse_scale(value: &str) -> Result<u8, String> {
    let trimmed = value.trim();
    let number = trimmed.strip_suffix('%').unwrap_or(trimmed).trim();
    match number.parse::<i64>() {
        Ok(scale)
            if (i64::from(crate::compress::MIN_SCALE_PERCENT)
                ..=i64::from(crate::compress::MAX_SCALE_PERCENT))
                .contains(&scale) =>
        {
            Ok(scale as u8)
        }
        _ => Err(format!(
            "scale must be a percentage between {}% and {}% (for example 50% or 50)",
            crate::compress::MIN_SCALE_PERCENT,
            crate::compress::MAX_SCALE_PERCENT
        )),
    }
}

pub(crate) fn parse_size(value: &str) -> Result<u64, String> {
    let trimmed = value.trim();
    let split = trimmed
        .find(|character: char| !(character.is_ascii_digit() || character == '.'))
        .unwrap_or(trimmed.len());
    let (number, unit) = trimmed.split_at(split);
    let unit = unit.trim().to_ascii_lowercase();

    let number = number.parse::<f64>().map_err(|_| size_error())?;
    if !number.is_finite() || number <= 0.0 {
        return Err(size_error());
    }

    // KB/MB/GB are decimal (1 MB = 1,000,000 bytes); KiB/MiB/GiB are binary.
    let multiplier: u64 = match unit.as_str() {
        "" | "b" => 1,
        "k" | "kb" => 1_000,
        "m" | "mb" => 1_000_000,
        "g" | "gb" => 1_000_000_000,
        "ki" | "kib" => 1_024,
        "mi" | "mib" => 1_024 * 1_024,
        "gi" | "gib" => 1_024 * 1_024 * 1_024,
        _ => return Err(size_error()),
    };

    let bytes = number * multiplier as f64;
    if !bytes.is_finite() || bytes < 1.0 || bytes > u64::MAX as f64 {
        return Err("size is out of range".to_string());
    }

    let bytes = bytes.floor() as u64;
    if bytes == 0 {
        return Err("size must be at least 1 byte".to_string());
    }
    Ok(bytes)
}

fn size_error() -> String {
    "size must be a positive number with an optional unit, such as 20MB, 512KiB, 1.5GB, or a plain byte count".to_string()
}

/// Default output path: `<stem>_vvise.mp4` beside the input.
pub(crate) fn default_output_path(input: &Path) -> PathBuf {
    let stem = input.file_stem().unwrap_or_else(|| OsStr::new("video"));
    let mut file_name = stem.to_os_string();
    file_name.push("_vvise.mp4");
    input.with_file_name(file_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_output_sits_beside_input() {
        let cli = Cli::try_parse_from(["vvise", "clips/holiday.mov"]).unwrap();

        assert_eq!(cli.input, PathBuf::from("clips/holiday.mov"));
        assert_eq!(cli.crf, DEFAULT_CRF);
        assert!(!cli.force);
        assert_eq!(cli.max_size, None);
        assert!(!cli.gpu);
        assert_eq!(cli.scale, DEFAULT_SCALE_PERCENT);
        assert_eq!(cli.output_path(), PathBuf::from("clips/holiday_vvise.mp4"));
    }

    #[test]
    fn explicit_output_and_options_are_parsed() {
        let cli = Cli::try_parse_from([
            "vvise",
            "input.webm",
            "--output",
            "out.mp4",
            "--crf",
            "28",
            "--force",
        ])
        .unwrap();

        assert_eq!(cli.output_path(), PathBuf::from("out.mp4"));
        assert_eq!(cli.crf, 28);
        assert!(cli.force);
    }

    #[test]
    fn max_size_without_a_value_defaults_to_20mb() {
        let cli = Cli::try_parse_from(["vvise", "input.mp4", "--max-size"]).unwrap();

        assert_eq!(cli.max_size, Some(20_000_000));
        assert_eq!(cli.crf, DEFAULT_CRF);
        assert!(!cli.gpu);
    }

    #[test]
    fn max_size_accepts_a_value_and_gpu_flag() {
        let cli =
            Cli::try_parse_from(["vvise", "input.mp4", "--max-size", "1.5GB", "--gpu"]).unwrap();

        assert_eq!(cli.max_size, Some(1_500_000_000));
        assert!(cli.gpu);
        assert_eq!(cli.crf, DEFAULT_CRF);
    }

    #[test]
    fn max_size_conflicts_with_an_explicit_crf() {
        let error =
            Cli::try_parse_from(["vvise", "input.mp4", "--max-size", "20MB", "--crf", "20"])
                .unwrap_err();

        assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict);
    }

    #[test]
    fn parse_size_supports_decimal_and_binary_units() {
        assert_eq!(parse_size("20MB"), Ok(20_000_000));
        assert_eq!(parse_size("20mb"), Ok(20_000_000));
        assert_eq!(parse_size("20M"), Ok(20_000_000));
        assert_eq!(parse_size("20MiB"), Ok(20 * 1_024 * 1_024));
        assert_eq!(parse_size("1.5GB"), Ok(1_500_000_000));
        assert_eq!(parse_size("512 KB"), Ok(512_000));
        assert_eq!(parse_size("2GiB"), Ok(2 * 1_024 * 1_024 * 1_024));
        assert_eq!(parse_size("1500"), Ok(1_500));
        assert_eq!(parse_size("1500B"), Ok(1_500));
    }

    #[test]
    fn parse_size_rejects_invalid_values() {
        assert!(parse_size("").is_err());
        assert!(parse_size("0").is_err());
        assert!(parse_size("0MB").is_err());
        assert!(parse_size("-20MB").is_err());
        assert!(parse_size("MB").is_err());
        assert!(parse_size("20TB").is_err());
        assert!(parse_size("20 flurbs").is_err());
        assert!(parse_size("NaN").is_err());
        assert!(parse_size("inf").is_err());
        assert!(parse_size("0.0000001B").is_err());
    }

    #[test]
    fn crf_accepts_the_full_libx264_range() {
        assert_eq!(parse_crf("0"), Ok(0));
        assert_eq!(parse_crf(&MAX_CRF.to_string()), Ok(MAX_CRF));
    }

    #[test]
    fn crf_rejects_values_outside_the_range() {
        assert!(parse_crf("-1").is_err());
        assert!(parse_crf("52").is_err());
        assert!(parse_crf("23.5").is_err());
        assert!(parse_crf("fast").is_err());
    }

    #[test]
    fn scale_accepts_percentages_and_bounds() {
        assert_eq!(parse_scale("50"), Ok(50));
        assert_eq!(parse_scale("50%"), Ok(50));
        assert_eq!(parse_scale(" 75 % "), Ok(75));
        assert_eq!(parse_scale("10"), Ok(10));
        assert_eq!(parse_scale("100"), Ok(100));
        assert!(parse_scale("0").is_err());
        assert!(parse_scale("9").is_err());
        assert!(parse_scale("101").is_err());
        assert!(parse_scale("-50").is_err());
        assert!(parse_scale("half").is_err());
        assert!(parse_scale("50.5").is_err());
    }

    #[test]
    fn cli_parses_scale_option() {
        let cli = Cli::try_parse_from(["vvise", "input.mp4", "--scale", "50%"]).unwrap();
        assert_eq!(cli.scale, 50);
        assert_eq!(cli.crf, DEFAULT_CRF);

        let error = Cli::try_parse_from(["vvise", "input.mp4", "--scale", "5"]).unwrap_err();
        assert_eq!(error.kind(), clap::error::ErrorKind::ValueValidation);
    }

    #[test]
    fn clap_reports_invalid_crf() {
        let error = Cli::try_parse_from(["vvise", "input.mp4", "--crf", "99"]).unwrap_err();

        assert_eq!(error.kind(), clap::error::ErrorKind::ValueValidation);
        assert!(error.to_string().contains("between 0 and 51"));
    }
}
