use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use indicatif::{ProgressBar, ProgressStyle};

use crate::encoder::{EVEN_DIMENSIONS_FILTER, VideoEncoder, null_sink, select_encoder};
use crate::probe::VideoInfo;
use crate::tools;

const PROGRESS_TEMPLATE: &str = "{spinner:.green} [{elapsed_precise}] [{wide_bar:.cyan/blue}] {percent:3}% ({eta_precise}) {msg}";

/// Audio bitrate reserved by the size-targeting math and passed to ffmpeg.
pub const AUDIO_BITRATE_BPS: u64 = 128_000;
const AUDIO_BITRATE_ARG: &str = "128k";

/// Percentage of the maximum size held back for container overhead and bitrate variance.
pub const SIZE_SAFETY_PERCENT: u8 = 5;

/// Lowest video bitrate worth attempting in size-targeted mode.
pub const MIN_VIDEO_BITRATE_BPS: u64 = 1_000;

/// Extra headroom removed from the video bitrate when retrying an oversized encode.
const RETRY_HEADROOM_PERCENT: u64 = 2;

/// Total two-pass attempts allowed before giving up on a size target.
const MAX_SIZE_ATTEMPTS: u32 = 4;

/// Destination for compression progress updates: the CLI progress bar or the GUI.
pub trait ProgressSink {
    /// Start a run whose full bar spans `total_ms`.
    fn begin(&self, total_ms: u64);
    fn set_position(&self, position_ms: u64);
    fn set_message(&self, message: &str);
}

impl ProgressSink for ProgressBar {
    fn begin(&self, total_ms: u64) {
        self.set_length(total_ms);
    }

    fn set_position(&self, position_ms: u64) {
        ProgressBar::set_position(self, position_ms);
    }

    fn set_message(&self, message: &str) {
        ProgressBar::set_message(self, message.to_string());
    }
}

/// Lowest resolution scale accepted by VVise.
pub const MIN_SCALE_PERCENT: u8 = 10;

/// Highest resolution scale accepted by VVise.
pub const MAX_SCALE_PERCENT: u8 = 100;

#[derive(Debug, Clone, Copy)]
pub struct CompressOptions<'a> {
    pub input: &'a Path,
    pub output: &'a Path,
    pub info: &'a VideoInfo,
    pub crf: u8,
    pub max_size: Option<u64>,
    /// Output resolution percentage, from 10 to 100 (100 keeps the source size).
    pub scale_percent: u8,
    pub gpu: bool,
    pub force: bool,
}

/// Build the ffmpeg video filter for resolution scaling while keeping both
/// dimensions even for H.264 4:2:0 encoding.
pub fn scale_filter(scale_percent: u8) -> String {
    if scale_percent >= MAX_SCALE_PERCENT {
        EVEN_DIMENSIONS_FILTER.to_string()
    } else {
        format!("scale=trunc(iw*{scale_percent}/100/2)*2:trunc(ih*{scale_percent}/100/2)*2")
    }
}

fn validate_scale(scale_percent: u8) -> Result<()> {
    if (MIN_SCALE_PERCENT..=MAX_SCALE_PERCENT).contains(&scale_percent) {
        Ok(())
    } else {
        bail!(
            "resolution scale must be between {MIN_SCALE_PERCENT}% and {MAX_SCALE_PERCENT}% (got {scale_percent}%)"
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompressionSummary {
    /// Encoder used for the final output.
    pub encoder: VideoEncoder,
    pub output_bytes: u64,
    /// Video bitrate used for a size-targeted encode.
    pub target_video_bps: Option<u64>,
    /// Number of size-targeting attempts needed to fit the limit (1 when not size-targeted).
    pub attempts: u32,
}

/// Bitrate plan for fitting a video under a maximum file size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BitrateTarget {
    pub max_size_bytes: u64,
    /// Total video + audio bitrate after the safety reserve.
    pub total_bps: u64,
    pub audio_bps: u64,
    pub video_bps: u64,
}

/// Convert a maximum file size and duration into a two-pass video bitrate target.
///
/// The usable budget is `max_size_bytes * 8 * (100 - SIZE_SAFETY_PERCENT) / 100`
/// bits. Dividing by duration gives the total bitrate; the reserved audio bitrate
/// is then subtracted to leave the video bitrate.
pub fn calculate_bitrate_target(max_size_bytes: u64, duration_secs: f64) -> Result<BitrateTarget> {
    if max_size_bytes == 0 {
        bail!("maximum size must be greater than zero");
    }
    if !duration_secs.is_finite() || duration_secs <= 0.0 {
        bail!("video duration must be a positive finite number of seconds");
    }

    let usable_bits = u128::from(max_size_bytes) * 8 * u128::from(100 - SIZE_SAFETY_PERCENT) / 100;
    let total_bps_f = usable_bits as f64 / duration_secs;
    if !total_bps_f.is_finite() || total_bps_f > u64::MAX as f64 {
        bail!("maximum size {max_size_bytes} bytes is too large to target");
    }

    let total_bps = total_bps_f.floor() as u64;
    let video_bps = total_bps.saturating_sub(AUDIO_BITRATE_BPS);
    if total_bps <= AUDIO_BITRATE_BPS || video_bps < MIN_VIDEO_BITRATE_BPS {
        bail!(
            "a maximum size of {max_size_bytes} bytes is too small for {duration_secs:.2}s of video with {} kbps audio (usable total bitrate: {} bps)",
            AUDIO_BITRATE_BPS / 1000,
            total_bps
        );
    }

    Ok(BitrateTarget {
        max_size_bytes,
        total_bps,
        audio_bps: AUDIO_BITRATE_BPS,
        video_bps,
    })
}

/// Compress `options.input` to `options.output`.
///
/// With `max_size`, a hardware GPU encoder (when selected) runs a single-pass
/// constrained-bitrate encode at a target derived from the probed duration;
/// otherwise libx264 runs a two-pass encode. The output is checked afterwards
/// and retried with a lower video bitrate if container overhead or bitrate
/// variance pushed it over the limit.
/// Without `max_size`, a single CRF pass is used, optionally with a GPU encoder.
pub fn compress_video(options: &CompressOptions<'_>) -> Result<CompressionSummary> {
    validate_paths(options.input, options.output, options.force)?;

    let encoder = select_encoder(options.gpu);
    let pass_ms = options.info.duration_millis();
    let two_pass = options.max_size.is_some() && !encoder.is_hardware();
    let total_ms = if two_pass {
        pass_ms.saturating_mul(2)
    } else {
        pass_ms
    };

    let bar = ProgressBar::new(total_ms);
    bar.set_style(progress_style());
    bar.enable_steady_tick(Duration::from_millis(100));

    let result = compress_video_with_sink(options, encoder, &bar);

    match result {
        Ok(summary) => {
            bar.set_position(total_ms);
            bar.finish_with_message(format!("saved {}", options.output.display()));
            Ok(summary)
        }
        Err(error) => {
            bar.abandon_with_message("compression failed".to_string());
            Err(error)
        }
    }
}

/// Compress with progress forwarded to a custom sink (used by the desktop GUI).
pub fn compress_video_with_progress(
    options: &CompressOptions<'_>,
    progress: &dyn ProgressSink,
) -> Result<CompressionSummary> {
    let encoder = select_encoder(options.gpu);
    compress_video_with_sink(options, encoder, progress)
}

fn compress_video_with_sink(
    options: &CompressOptions<'_>,
    encoder: VideoEncoder,
    sink: &dyn ProgressSink,
) -> Result<CompressionSummary> {
    validate_scale(options.scale_percent)?;
    validate_paths(options.input, options.output, options.force)?;

    let pass_ms = options.info.duration_millis();
    let two_pass = options.max_size.is_some() && !encoder.is_hardware();
    let total_ms = if two_pass {
        pass_ms.saturating_mul(2)
    } else {
        pass_ms
    };
    sink.begin(total_ms);
    match (options.max_size, encoder.is_hardware()) {
        (Some(_), true) => {
            sink.set_message(&format!("{} · bitrate target", encoder.ffmpeg_name()));
        }
        (Some(_), false) => sink.set_message("preparing two-pass encode"),
        (None, _) => sink.set_message(&format!("H.264 CRF {}", options.crf)),
    }

    match options.max_size {
        Some(max_size) => compress_to_size(options, max_size, pass_ms, sink, encoder),
        None => compress_with_crf(options, pass_ms, sink, encoder),
    }
}

/// Single-pass constant-quality encode, optionally on a detected GPU encoder.
fn compress_with_crf(
    options: &CompressOptions<'_>,
    pass_ms: u64,
    sink: &dyn ProgressSink,
    encoder: VideoEncoder,
) -> Result<CompressionSummary> {
    if options.gpu && !encoder.is_hardware() {
        eprintln!("note: no supported GPU H.264 encoder is available; falling back to libx264");
    }

    sink.set_message(&format!("{} · CRF {}", encoder.ffmpeg_name(), options.crf));
    let args = build_crf_args(
        options.input,
        options.output,
        options.crf,
        options.force,
        encoder,
        options.scale_percent,
        options.gpu,
    );

    if let Err(error) = run_ffmpeg_pass(&args, sink, 0, pass_ms) {
        if !options.force {
            let _ = fs::remove_file(options.output);
        }
        return Err(error);
    }

    let output_bytes = fs::metadata(options.output)
        .with_context(|| {
            format!(
                "failed to read output metadata for {}",
                options.output.display()
            )
        })?
        .len();

    Ok(CompressionSummary {
        encoder,
        output_bytes,
        target_video_bps: None,
        attempts: 1,
    })
}

/// Size-targeted encode that verifies the output against `max_size` and retries
/// with a lower video bitrate when needed.
fn compress_to_size(
    options: &CompressOptions<'_>,
    max_size: u64,
    pass_ms: u64,
    sink: &dyn ProgressSink,
    encoder: VideoEncoder,
) -> Result<CompressionSummary> {
    if encoder.is_hardware() {
        compress_to_size_hardware(options, max_size, pass_ms, sink, encoder)
    } else {
        compress_to_size_two_pass(options, max_size, pass_ms, sink)
    }
}

/// Single-pass constrained-bitrate hardware encode for size-targeted mode.
fn compress_to_size_hardware(
    options: &CompressOptions<'_>,
    max_size: u64,
    pass_ms: u64,
    sink: &dyn ProgressSink,
    encoder: VideoEncoder,
) -> Result<CompressionSummary> {
    let mut target = calculate_bitrate_target(max_size, options.info.duration)?;

    for attempt in 0..MAX_SIZE_ATTEMPTS {
        let attempt_note = if attempt == 0 {
            String::new()
        } else {
            format!(" · retry {}", attempt)
        };
        sink.set_position(0);
        sink.set_message(&format!(
            "{} · {} kbps{attempt_note}",
            encoder.ffmpeg_name(),
            target.video_bps / 1000
        ));
        let args = build_hardware_bitrate_args(
            options.input,
            options.output,
            encoder,
            target.video_bps,
            options.force || attempt > 0,
            options.scale_percent,
        );
        if let Err(error) = run_ffmpeg_pass(&args, sink, 0, pass_ms) {
            let _ = fs::remove_file(options.output);
            return Err(error)
                .with_context(|| format!("{} encode failed{attempt_note}", encoder.ffmpeg_name()));
        }

        let actual_size = fs::metadata(options.output)
            .with_context(|| {
                format!(
                    "failed to read output metadata for {}",
                    options.output.display()
                )
            })?
            .len();

        if actual_size <= max_size {
            return Ok(CompressionSummary {
                encoder,
                output_bytes: actual_size,
                target_video_bps: Some(target.video_bps),
                attempts: attempt + 1,
            });
        }

        // Never leave an oversized file behind.
        let _ = fs::remove_file(options.output);

        let attempts_used = attempt + 1;
        if attempts_used >= MAX_SIZE_ATTEMPTS {
            bail!(
                "could not fit the output under {max_size} bytes after {attempts_used} attempts (last output was {actual_size} bytes)"
            );
        }

        let next_bps = reduce_video_bitrate(
            target.video_bps,
            actual_size,
            max_size,
            options.info.duration,
        );
        if next_bps < MIN_VIDEO_BITRATE_BPS {
            bail!(
                "could not fit the output under {max_size} bytes: output was {actual_size} bytes even at the minimum video bitrate"
            );
        }

        eprintln!(
            "note: output was {actual_size} bytes, over the {max_size}-byte limit; retrying the {} encode at {} kbps video",
            encoder.ffmpeg_name(),
            next_bps / 1000
        );
        target.video_bps = next_bps;
        target.total_bps = next_bps.saturating_add(target.audio_bps);
    }

    bail!("could not fit the output under {max_size} bytes after {MAX_SIZE_ATTEMPTS} attempts")
}

/// Two-pass libx264 bitrate encode that verifies the output against `max_size`.
fn compress_to_size_two_pass(
    options: &CompressOptions<'_>,
    max_size: u64,
    pass_ms: u64,
    sink: &dyn ProgressSink,
) -> Result<CompressionSummary> {
    if options.gpu {
        eprintln!(
            "note: no supported GPU H.264 encoder is available; falling back to two-pass libx264"
        );
    }

    let mut target = calculate_bitrate_target(max_size, options.info.duration)?;
    let log_dir = PassLogDir::new()?;

    for attempt in 0..MAX_SIZE_ATTEMPTS {
        let passlogfile = log_dir.path().join(format!("x264-{attempt}"));
        let attempt_note = if attempt == 0 {
            String::new()
        } else {
            format!(" · retry {}", attempt)
        };
        sink.set_position(0);

        sink.set_message(&format!(
            "pass 1/2 · {} kbps{attempt_note}",
            target.video_bps / 1000
        ));
        let pass1_args = build_two_pass_args(
            options.input,
            None,
            1,
            target.video_bps,
            &passlogfile,
            false,
            options.scale_percent,
            options.gpu,
        );
        run_ffmpeg_pass(&pass1_args, sink, 0, pass_ms)
            .with_context(|| format!("ffmpeg pass 1 failed{attempt_note}"))?;

        sink.set_message(&format!(
            "pass 2/2 · {} kbps{attempt_note}",
            target.video_bps / 1000
        ));
        let pass2_args = build_two_pass_args(
            options.input,
            Some(options.output),
            2,
            target.video_bps,
            &passlogfile,
            options.force || attempt > 0,
            options.scale_percent,
            options.gpu,
        );
        if let Err(error) = run_ffmpeg_pass(&pass2_args, sink, pass_ms, pass_ms) {
            // Pass 2 writes directly to the output path. Never leave a partial or
            // oversized file there, even when --force allowed overwriting.
            let _ = fs::remove_file(options.output);
            return Err(error).with_context(|| format!("ffmpeg pass 2 failed{attempt_note}"));
        }

        let actual_size = fs::metadata(options.output)
            .with_context(|| {
                format!(
                    "failed to read output metadata for {}",
                    options.output.display()
                )
            })?
            .len();

        if actual_size <= max_size {
            return Ok(CompressionSummary {
                encoder: VideoEncoder::X264,
                output_bytes: actual_size,
                target_video_bps: Some(target.video_bps),
                attempts: attempt + 1,
            });
        }

        // Never leave an oversized file behind.
        let _ = fs::remove_file(options.output);

        let attempts_used = attempt + 1;
        if attempts_used >= MAX_SIZE_ATTEMPTS {
            bail!(
                "could not fit the output under {max_size} bytes after {attempts_used} attempts (last output was {actual_size} bytes)"
            );
        }

        let next_bps = reduce_video_bitrate(
            target.video_bps,
            actual_size,
            max_size,
            options.info.duration,
        );
        if next_bps < MIN_VIDEO_BITRATE_BPS {
            bail!(
                "could not fit the output under {max_size} bytes: output was {actual_size} bytes even at the minimum video bitrate"
            );
        }

        eprintln!(
            "note: output was {actual_size} bytes, over the {max_size}-byte limit; retrying the two-pass encode at {} kbps video",
            next_bps / 1000
        );
        target.video_bps = next_bps;
        target.total_bps = next_bps.saturating_add(target.audio_bps);
    }

    bail!("could not fit the output under {max_size} bytes after {MAX_SIZE_ATTEMPTS} attempts")
}

/// Lower the video bitrate after an oversized result.
///
/// Removes enough video bitrate to cover the excess bytes over the remaining
/// duration, plus a small headroom margin, then floors at zero.
fn reduce_video_bitrate(
    current_video_bps: u64,
    actual_size_bytes: u64,
    max_size_bytes: u64,
    duration_secs: f64,
) -> u64 {
    if actual_size_bytes <= max_size_bytes || !duration_secs.is_finite() || duration_secs <= 0.0 {
        return current_video_bps;
    }

    let excess_bytes = actual_size_bytes - max_size_bytes;
    let excess_bps = ((excess_bytes as f64) * 8.0 / duration_secs).ceil() as u64;
    let headroom_bps =
        ((current_video_bps as f64) * RETRY_HEADROOM_PERCENT as f64 / 100.0).ceil() as u64;

    current_video_bps.saturating_sub(excess_bps.saturating_add(headroom_bps))
}

/// Run one ffmpeg pass, streaming its `-progress pipe:1` updates into `sink`.
fn run_ffmpeg_pass(
    args: &[OsString],
    sink: &dyn ProgressSink,
    progress_offset_ms: u64,
    progress_span_ms: u64,
) -> Result<()> {
    let mut command = Command::new(tools::ffmpeg());
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    tools::hide_console(&mut command);
    let mut child = command
        .spawn()
        .context("failed to start ffmpeg; make sure it is installed and available on PATH")?;

    let stdout = child
        .stdout
        .take()
        .context("failed to capture ffmpeg progress output")?;
    let mut stderr = child
        .stderr
        .take()
        .context("failed to capture ffmpeg error output")?;

    // Drain stderr on a separate thread so a verbose error cannot fill the pipe and
    // deadlock ffmpeg while the main thread is reading progress from stdout.
    let stderr_reader = thread::spawn(move || {
        let mut details = String::new();
        let _ = stderr.read_to_string(&mut details);
        details
    });

    let progress_result = pump_progress_range(stdout, sink, progress_offset_ms, progress_span_ms);
    let status_result = child.wait().context("failed to wait for ffmpeg");
    let stderr_output = stderr_reader.join().unwrap_or_default();

    progress_result?;
    let status = status_result?;

    if !status.success() {
        let details = stderr_output.trim();
        if details.is_empty() {
            bail!("ffmpeg exited with {status}");
        }
        bail!("ffmpeg exited with {status}: {details}");
    }

    Ok(())
}

/// Read `ffmpeg` progress lines and advance `sink` within one pass's slice.
fn pump_progress_range(
    stdout: impl Read,
    sink: &dyn ProgressSink,
    offset_ms: u64,
    span_ms: u64,
) -> Result<()> {
    for line in BufReader::new(stdout).lines() {
        let line = line.context("failed to read ffmpeg progress output")?;
        match parse_progress_line(&line) {
            Some(ProgressEvent::Time(elapsed)) => {
                let elapsed_ms = (elapsed.as_secs_f64() * 1000.0).round() as u64;
                sink.set_position(offset_ms.saturating_add(elapsed_ms.min(span_ms)));
            }
            Some(ProgressEvent::End) => sink.set_position(offset_ms.saturating_add(span_ms)),
            None => {}
        }
    }
    Ok(())
}

/// Single-pass progress helper retained for the original unit tests.
#[cfg(test)]
fn pump_progress(stdout: impl Read, bar: &ProgressBar, total_ms: u64) -> Result<()> {
    pump_progress_range(stdout, bar, 0, total_ms)
}

fn progress_style() -> ProgressStyle {
    ProgressStyle::with_template(PROGRESS_TEMPLATE)
        .expect("progress bar template should be valid")
        .progress_chars("=>-")
}

/// Temporary directory holding x264 two-pass log files; removed on drop.
struct PassLogDir {
    path: PathBuf,
}

impl PassLogDir {
    fn new() -> Result<Self> {
        let base = std::env::temp_dir();
        let pid = std::process::id();
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);

        for counter in 0..100u32 {
            let candidate = base.join(format!("vvise-{pid}-{stamp}-{counter}"));
            match fs::create_dir(&candidate) {
                Ok(()) => return Ok(Self { path: candidate }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(error).with_context(|| {
                        format!(
                            "failed to create temporary directory for two-pass logs: {}",
                            candidate.display()
                        )
                    });
                }
            }
        }

        bail!("failed to create a unique temporary directory for two-pass logs")
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for PassLogDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Check output safety before spending time probing or encoding.
fn validate_paths(input: &Path, output: &Path, force: bool) -> Result<()> {
    if !input.is_file() {
        bail!("input is not a file: {}", input.display());
    }

    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty())
        && !parent.is_dir()
    {
        bail!("output directory does not exist: {}", parent.display());
    }

    if output.exists() {
        if output.is_dir() {
            bail!("output path is a directory: {}", output.display());
        }
        if same_file(input, output) {
            bail!(
                "output path must be different from the input: {}",
                output.display()
            );
        }
        if !force {
            bail!(
                "output already exists: {} (pass --force to overwrite)",
                output.display()
            );
        }
    }

    Ok(())
}

fn same_file(input: &Path, output: &Path) -> bool {
    if input == output {
        return true;
    }
    match (fs::canonicalize(input), fs::canonicalize(output)) {
        (Ok(input), Ok(output)) => input == output,
        _ => false,
    }
}

fn push_args(args: &mut Vec<OsString>, values: &[&str]) {
    args.extend(values.iter().map(|value| OsString::from(*value)));
}

fn ffmpeg_header(overwrite: bool, gpu: bool) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        if overwrite { "-y" } else { "-n" },
        "-progress",
        "pipe:1",
        "-nostats",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    if gpu {
        push_args(&mut args, &["-hwaccel", "auto"]);
    }
    args.push(OsString::from("-i"));
    args
}

/// Original libx264 CRF command builder retained for the existing unit tests.
#[cfg(test)]
fn build_ffmpeg_args(input: &Path, output: &Path, crf: u8, overwrite: bool) -> Vec<OsString> {
    build_crf_args(
        input,
        output,
        crf,
        overwrite,
        VideoEncoder::X264,
        MAX_SCALE_PERCENT,
        false,
    )
}

/// Build a single-pass constant-quality encode command for the selected encoder.
fn build_crf_args(
    input: &Path,
    output: &Path,
    crf: u8,
    overwrite: bool,
    encoder: VideoEncoder,
    scale_percent: u8,
    gpu: bool,
) -> Vec<OsString> {
    let mut args = ffmpeg_header(overwrite, gpu);
    args.push(input.as_os_str().to_os_string());
    args.extend(encoder.crf_args(crf).into_iter().map(OsString::from));
    let video_filter = scale_filter(scale_percent);
    push_args(
        &mut args,
        &[
            "-vf",
            video_filter.as_str(),
            "-c:a",
            "aac",
            "-b:a",
            AUDIO_BITRATE_ARG,
        ],
    );

    if is_mp4_family(output) {
        push_args(&mut args, &["-movflags", "+faststart"]);
    }

    args.push(output.as_os_str().to_os_string());
    args
}

/// Build a single-pass constrained-bitrate encode command for a hardware encoder.
fn build_hardware_bitrate_args(
    input: &Path,
    output: &Path,
    encoder: VideoEncoder,
    video_bps: u64,
    overwrite: bool,
    scale_percent: u8,
) -> Vec<OsString> {
    let mut args = ffmpeg_header(overwrite, true);
    args.push(input.as_os_str().to_os_string());
    args.extend(
        encoder
            .constrained_bitrate_args(video_bps)
            .into_iter()
            .map(OsString::from),
    );
    let video_filter = scale_filter(scale_percent);
    push_args(
        &mut args,
        &[
            "-vf",
            video_filter.as_str(),
            "-c:a",
            "aac",
            "-b:a",
            AUDIO_BITRATE_ARG,
        ],
    );

    if is_mp4_family(output) {
        push_args(&mut args, &["-movflags", "+faststart"]);
    }

    args.push(output.as_os_str().to_os_string());
    args
}

/// Build pass 1 (video-only to the null muxer) or pass 2 (final muxed output) of a
/// libx264 bitrate-targeted encode.
#[allow(clippy::too_many_arguments)]
fn build_two_pass_args(
    input: &Path,
    output: Option<&Path>,
    pass: u8,
    video_bps: u64,
    passlogfile: &Path,
    overwrite: bool,
    scale_percent: u8,
    gpu: bool,
) -> Vec<OsString> {
    debug_assert!(pass == 1 || pass == 2);

    let video_filter = scale_filter(scale_percent);
    let mut args = ffmpeg_header(overwrite, gpu);
    args.push(input.as_os_str().to_os_string());

    let video_bps_arg = video_bps.to_string();
    let pass_arg = pass.to_string();
    push_args(
        &mut args,
        &[
            "-c:v",
            "libx264",
            "-preset",
            "medium",
            "-b:v",
            video_bps_arg.as_str(),
            "-pass",
            pass_arg.as_str(),
            "-passlogfile",
        ],
    );
    args.push(passlogfile.as_os_str().to_os_string());
    push_args(
        &mut args,
        &["-pix_fmt", "yuv420p", "-vf", video_filter.as_str()],
    );

    if pass == 1 {
        push_args(&mut args, &["-an"]);
    } else {
        push_args(&mut args, &["-c:a", "aac", "-b:a", AUDIO_BITRATE_ARG]);
    }

    if let Some(output) = output {
        if is_mp4_family(output) {
            push_args(&mut args, &["-movflags", "+faststart"]);
        }
        args.push(output.as_os_str().to_os_string());
    } else {
        push_args(&mut args, &["-f", "null", null_sink()]);
    }

    args
}

fn is_mp4_family(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["mp4", "m4v", "mov"]
                .iter()
                .any(|candidate| extension.eq_ignore_ascii_case(candidate))
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProgressEvent {
    Time(Duration),
    End,
}

/// Parse one line of `ffmpeg -progress pipe:1` output.
fn parse_progress_line(line: &str) -> Option<ProgressEvent> {
    let (key, value) = line.trim().split_once('=')?;
    let value = value.trim();

    match key.trim() {
        // Both fields are emitted by ffmpeg in microseconds. `out_time_ms` is a
        // long-standing misnomer in ffmpeg; `out_time_us` is the newer spelling.
        "out_time_us" | "out_time_ms" => {
            let micros = value.parse::<u64>().ok()?;
            Some(ProgressEvent::Time(Duration::from_micros(micros)))
        }
        "out_time" => parse_timestamp(value).map(ProgressEvent::Time),
        "progress" if value == "end" => Some(ProgressEvent::End),
        _ => None,
    }
}

fn parse_timestamp(value: &str) -> Option<Duration> {
    let mut parts = value.split(':');
    let hours = parts.next()?.parse::<u64>().ok()?;
    let minutes = parts.next()?.parse::<u64>().ok()?;
    let seconds = parts.next()?.parse::<f64>().ok()?;

    if parts.next().is_some() || !seconds.is_finite() || seconds < 0.0 {
        return None;
    }

    let whole_seconds = hours
        .checked_mul(3600)?
        .checked_add(minutes.checked_mul(60)?)?;
    Duration::from_secs(whole_seconds).checked_add(Duration::try_from_secs_f64(seconds).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: Vec<OsString>) -> Vec<String> {
        args.into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn parses_microsecond_progress_fields() {
        assert_eq!(
            parse_progress_line("out_time_us=1234567"),
            Some(ProgressEvent::Time(Duration::from_micros(1_234_567)))
        );
        // ffmpeg's `out_time_ms` is also in microseconds, despite the name.
        assert_eq!(
            parse_progress_line("out_time_ms=1234567"),
            Some(ProgressEvent::Time(Duration::from_micros(1_234_567)))
        );
    }

    #[test]
    fn parses_timestamp_fallback() {
        assert_eq!(
            parse_progress_line("out_time=01:02:03.500000"),
            Some(ProgressEvent::Time(
                Duration::from_secs(3600 + 120 + 3) + Duration::from_millis(500)
            ))
        );
        assert_eq!(parse_progress_line("out_time=N/A"), None);
        assert_eq!(parse_progress_line("out_time=00:00:-1"), None);
    }

    #[test]
    fn detects_completion_and_ignores_other_lines() {
        assert_eq!(
            parse_progress_line("progress=end"),
            Some(ProgressEvent::End)
        );
        assert_eq!(parse_progress_line("progress=continue"), None);
        assert_eq!(parse_progress_line("frame=42"), None);
        assert_eq!(parse_progress_line("speed=N/A"), None);
        assert_eq!(parse_progress_line("not a progress line"), None);
    }

    #[test]
    fn pump_progress_advances_the_bar_and_clamps_at_the_total() {
        let bar =
            ProgressBar::with_draw_target(Some(1_000), indicatif::ProgressDrawTarget::hidden());

        pump_progress(std::io::Cursor::new(b"out_time_us=400000\n"), &bar, 1_000).unwrap();
        assert_eq!(bar.position(), 400);

        pump_progress(
            std::io::Cursor::new(b"out_time_us=1500000\nprogress=end\n"),
            &bar,
            1_000,
        )
        .unwrap();
        assert_eq!(bar.position(), 1_000);
    }

    #[test]
    fn pump_progress_offsets_the_second_pass() {
        let bar =
            ProgressBar::with_draw_target(Some(2_000), indicatif::ProgressDrawTarget::hidden());

        pump_progress_range(
            std::io::Cursor::new(b"out_time_us=500000\n"),
            &bar,
            1_000,
            1_000,
        )
        .unwrap();
        assert_eq!(bar.position(), 1_500);

        pump_progress_range(
            std::io::Cursor::new(b"out_time_us=5000000\nprogress=end\n"),
            &bar,
            1_000,
            1_000,
        )
        .unwrap();
        assert_eq!(bar.position(), 2_000);
    }

    #[test]
    fn builds_h264_crf_ffmpeg_arguments() {
        let args = strings(build_ffmpeg_args(
            Path::new("input clip.mkv"),
            Path::new("output.mp4"),
            27,
            false,
        ));

        let joined = args.join(" ");
        assert!(joined.contains("-progress pipe:1"));
        assert!(joined.contains("-c:v libx264"));
        assert!(joined.contains("-crf 27"));
        assert!(joined.contains("-pix_fmt yuv420p"));
        assert!(joined.contains("-vf scale=trunc(iw/2)*2:trunc(ih/2)*2"));
        assert!(joined.contains("-c:a aac"));
        assert!(joined.contains("-movflags +faststart"));
        assert!(joined.contains("-n"));
        assert!(joined.contains("-i input clip.mkv"));
        assert_eq!(args.last().map(String::as_str), Some("output.mp4"));
    }

    #[test]
    fn uses_force_flag_and_skips_mp4_only_flags_for_mkv() {
        let args = strings(build_ffmpeg_args(
            Path::new("input.mp4"),
            Path::new("output.mkv"),
            23,
            true,
        ));

        let joined = args.join(" ");
        assert!(joined.contains("-y"));
        assert!(!joined.contains("-movflags"));
    }

    #[test]
    fn mp4_family_detection_is_case_insensitive() {
        assert!(is_mp4_family(Path::new("clip.MP4")));
        assert!(is_mp4_family(Path::new("clip.mov")));
        assert!(is_mp4_family(Path::new("clip.m4v")));
        assert!(!is_mp4_family(Path::new("clip.mkv")));
        assert!(!is_mp4_family(Path::new("clip")));
    }

    #[test]
    fn rejects_overwriting_output_without_force() {
        let dir = std::env::temp_dir().join(format!("vvise-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("input.mp4");
        let output = dir.join("output.mp4");
        fs::write(&input, b"input").unwrap();
        fs::write(&output, b"output").unwrap();

        let error = validate_paths(&input, &output, false).unwrap_err();
        assert!(error.to_string().contains("pass --force"));

        validate_paths(&input, &output, true).unwrap();

        let same_file_error = validate_paths(&input, &input, true).unwrap_err();
        assert!(
            same_file_error
                .to_string()
                .contains("different from the input")
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn builds_gpu_crf_arguments() {
        let nvenc_args = strings(build_crf_args(
            Path::new("input.mp4"),
            Path::new("output.mp4"),
            21,
            false,
            VideoEncoder::Nvenc,
            MAX_SCALE_PERCENT,
            true,
        ));
        let nvenc = nvenc_args.join(" ");
        assert!(nvenc.contains("-hwaccel auto"));
        assert!(nvenc.find("-hwaccel auto").unwrap() < nvenc.find("-i input.mp4").unwrap());
        assert!(nvenc.contains("-c:v h264_nvenc"));
        assert!(nvenc.contains("-rc vbr"));
        assert!(nvenc.contains("-cq 21"));
        assert!(!nvenc.contains("-crf"));
        assert!(nvenc.contains("-vf scale=trunc(iw/2)*2:trunc(ih/2)*2"));
        assert!(nvenc.contains("-c:a aac"));
        assert!(nvenc.contains("-movflags +faststart"));

        let qsv = strings(build_crf_args(
            Path::new("input.mp4"),
            Path::new("output.mp4"),
            21,
            false,
            VideoEncoder::Qsv,
            MAX_SCALE_PERCENT,
            true,
        ))
        .join(" ");
        assert!(qsv.contains("-c:v h264_qsv"));
        assert!(qsv.contains("-global_quality 21"));
        assert!(qsv.contains("-pix_fmt nv12"));

        let cpu = strings(build_crf_args(
            Path::new("input.mp4"),
            Path::new("output.mp4"),
            21,
            false,
            VideoEncoder::X264,
            MAX_SCALE_PERCENT,
            false,
        ))
        .join(" ");
        assert!(!cpu.contains("-hwaccel"));
    }

    #[test]
    fn builds_hardware_single_pass_bitrate_arguments() {
        for (encoder, codec, rate_control) in [
            (VideoEncoder::Nvenc, "h264_nvenc", "-rc vbr"),
            (VideoEncoder::Amf, "h264_amf", "-rc vbr_peak"),
            (VideoEncoder::Qsv, "h264_qsv", "-preset medium"),
        ] {
            let args = strings(build_hardware_bitrate_args(
                Path::new("input clip.mp4"),
                Path::new("output.mp4"),
                encoder,
                1_392_000,
                false,
                50,
            ));
            let joined = args.join(" ");
            assert!(joined.contains("-hwaccel auto"));
            assert!(
                joined.find("-hwaccel auto").unwrap() < joined.find("-i input clip.mp4").unwrap()
            );
            assert!(joined.contains(&format!("-c:v {codec}")));
            assert!(joined.contains(rate_control));
            assert!(joined.contains("-b:v 1392000"));
            assert!(joined.contains("-maxrate 1392000"));
            assert!(joined.contains("-bufsize 2784000"));
            assert!(joined.contains("-vf scale=trunc(iw*50/100/2)*2:trunc(ih*50/100/2)*2"));
            assert!(joined.contains("-c:a aac"));
            assert!(joined.contains("-b:a 128k"));
            assert!(joined.contains("-movflags +faststart"));
            assert!(!joined.contains("-pass"));
            assert_eq!(args.first().map(String::as_str), Some("-hide_banner"));
            assert_eq!(args.last().map(String::as_str), Some("output.mp4"));
        }
    }

    #[test]
    fn builds_two_pass_ffmpeg_arguments() {
        let log = Path::new("passlogs/x264");
        let pass1 = strings(build_two_pass_args(
            Path::new("input clip.mov"),
            None,
            1,
            1_392_000,
            log,
            false,
            MAX_SCALE_PERCENT,
            false,
        ));
        let joined1 = pass1.join(" ");
        assert!(joined1.contains("-progress pipe:1"));
        assert!(joined1.contains("-c:v libx264"));
        assert!(joined1.contains("-preset medium"));
        assert!(joined1.contains("-b:v 1392000"));
        assert!(joined1.contains("-pass 1"));
        assert!(joined1.contains("-passlogfile passlogs/x264"));
        assert!(joined1.contains("-pix_fmt yuv420p"));
        assert!(joined1.contains("-vf scale=trunc(iw/2)*2:trunc(ih/2)*2"));
        assert!(joined1.contains("-an"));
        assert!(joined1.contains(&format!("-f null {}", null_sink())));
        assert!(!joined1.contains("-c:a"));
        assert_eq!(pass1.last().map(String::as_str), Some(null_sink()));

        let pass2 = strings(build_two_pass_args(
            Path::new("input clip.mov"),
            Some(Path::new("output.mp4")),
            2,
            1_392_000,
            log,
            true,
            MAX_SCALE_PERCENT,
            false,
        ));
        let joined2 = pass2.join(" ");
        assert!(joined2.contains("-progress pipe:1"));
        assert!(joined2.contains("-pass 2"));
        assert!(joined2.contains("-b:v 1392000"));
        assert!(joined2.contains("-c:a aac"));
        assert!(joined2.contains("-b:a 128k"));
        assert!(joined2.contains("-movflags +faststart"));
        assert!(joined2.contains("-y"));
        assert_eq!(pass2.last().map(String::as_str), Some("output.mp4"));
    }

    #[test]
    fn scale_filter_preserves_even_dimensions_at_each_scale() {
        assert_eq!(
            scale_filter(MAX_SCALE_PERCENT),
            "scale=trunc(iw/2)*2:trunc(ih/2)*2"
        );
        assert_eq!(
            scale_filter(50),
            "scale=trunc(iw*50/100/2)*2:trunc(ih*50/100/2)*2"
        );
        assert_eq!(
            scale_filter(75),
            "scale=trunc(iw*75/100/2)*2:trunc(ih*75/100/2)*2"
        );
    }

    #[test]
    fn crf_and_two_pass_commands_apply_the_resolution_scale() {
        let scaled = strings(build_crf_args(
            Path::new("input.mp4"),
            Path::new("output.mp4"),
            23,
            true,
            VideoEncoder::X264,
            50,
            false,
        ))
        .join(" ");
        assert!(scaled.contains("-vf scale=trunc(iw*50/100/2)*2:trunc(ih*50/100/2)*2"));

        let pass1 = strings(build_two_pass_args(
            Path::new("input.mp4"),
            None,
            1,
            1_000_000,
            Path::new("logs/x264"),
            true,
            25,
            true,
        ))
        .join(" ");
        assert!(pass1.contains("-vf scale=trunc(iw*25/100/2)*2:trunc(ih*25/100/2)*2"));
        assert!(pass1.contains("-hwaccel auto"));
    }

    #[test]
    fn rejects_out_of_range_resolution_scales() {
        assert!(validate_scale(100).is_ok());
        assert!(validate_scale(10).is_ok());
        assert!(validate_scale(0).is_err());
        assert!(validate_scale(9).is_err());
        assert!(validate_scale(101).is_err());
    }

    #[test]
    fn calculates_bitrate_target_from_size_duration_audio_and_reserve() {
        // 20 MB * 8 bits * 95% / 100 s = 1,520,000 bps usable; minus 128 kbps audio.
        let target = calculate_bitrate_target(20_000_000, 100.0).unwrap();

        assert_eq!(target.max_size_bytes, 20_000_000);
        assert_eq!(target.total_bps, 1_520_000);
        assert_eq!(target.audio_bps, AUDIO_BITRATE_BPS);
        assert_eq!(target.video_bps, 1_392_000);

        // The same budget spread over 10 s gives ten times the bitrate.
        let short = calculate_bitrate_target(20_000_000, 10.0).unwrap();
        assert_eq!(short.total_bps, 15_200_000);
        assert_eq!(short.video_bps, 15_072_000);

        // 1000 s leaves 152 kbps total, 24 kbps after audio.
        let long = calculate_bitrate_target(20_000_000, 1_000.0).unwrap();
        assert_eq!(long.total_bps, 152_000);
        assert_eq!(long.video_bps, 24_000);
    }

    #[test]
    fn target_bitrate_always_fits_inside_the_reserved_budget() {
        let max_size = 20_000_000;
        let usable_bits = max_size as f64 * 8.0 * (100.0 - SIZE_SAFETY_PERCENT as f64) / 100.0;

        for duration in [0.5, 1.0, 7.3, 42.0, 83.456, 600.0, 1_000.0] {
            let target = calculate_bitrate_target(max_size, duration).unwrap();
            let planned_bits = (target.video_bps + target.audio_bps) as f64 * duration;

            assert!(
                planned_bits <= usable_bits + 1e-3,
                "{planned_bits} planned bits exceeded {usable_bits} usable bits for {duration}s"
            );
            assert!(planned_bits < max_size as f64 * 8.0);
            assert_eq!(target.video_bps + target.audio_bps, target.total_bps);
        }
    }

    #[test]
    fn longer_videos_get_lower_bitrate_targets() {
        let short = calculate_bitrate_target(20_000_000, 30.0).unwrap();
        let long = calculate_bitrate_target(20_000_000, 300.0).unwrap();

        assert!(short.video_bps > long.video_bps);
        assert!(long.video_bps >= MIN_VIDEO_BITRATE_BPS);
    }

    #[test]
    fn rejects_invalid_or_impossible_size_targets() {
        // 20 MB over 10,000 s is only 15.2 kbps in total, less than the audio alone.
        assert!(calculate_bitrate_target(20_000_000, 10_000.0).is_err());
        // A 1 MB limit over 100 s cannot hold 128 kbps audio plus any video.
        assert!(calculate_bitrate_target(1_000_000, 100.0).is_err());
        assert!(calculate_bitrate_target(0, 10.0).is_err());
        assert!(calculate_bitrate_target(20_000_000, 0.0).is_err());
        assert!(calculate_bitrate_target(20_000_000, -5.0).is_err());
        assert!(calculate_bitrate_target(20_000_000, f64::NAN).is_err());
        assert!(calculate_bitrate_target(20_000_000, f64::INFINITY).is_err());
        assert!(calculate_bitrate_target(u64::MAX, 1.0).is_err());
    }

    #[test]
    fn retry_bitrate_covers_excess_and_adds_headroom() {
        // 1,000,000 excess bytes over 100 s = 80,000 excess bps; 2% of 1,392,000 = 27,840.
        let next = reduce_video_bitrate(1_392_000, 21_000_000, 20_000_000, 100.0);
        assert_eq!(next, 1_284_160);

        assert_eq!(
            reduce_video_bitrate(1_392_000, 19_000_000, 20_000_000, 100.0),
            1_392_000
        );
        assert_eq!(
            reduce_video_bitrate(50_000, 100_000_000, 20_000_000, 100.0),
            0
        );
    }
}
