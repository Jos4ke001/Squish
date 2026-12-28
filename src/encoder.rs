use std::process::{Command, Stdio};

use crate::tools;

/// libx264 with yuv420p requires even dimensions; round odd inputs down by 1px.
pub const EVEN_DIMENSIONS_FILTER: &str = "scale=trunc(iw/2)*2:trunc(ih/2)*2";

/// Platform sink used for the first pass of a two-pass encode.
pub fn null_sink() -> &'static str {
    if cfg!(windows) { "NUL" } else { "/dev/null" }
}

/// H.264 encoders supported by VVise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoEncoder {
    Nvenc,
    Amf,
    Qsv,
    X264,
}

impl VideoEncoder {
    /// Hardware encoder preference order used by `--gpu`.
    pub const HARDWARE_BY_PREFERENCE: [VideoEncoder; 3] =
        [VideoEncoder::Nvenc, VideoEncoder::Amf, VideoEncoder::Qsv];

    pub fn ffmpeg_name(self) -> &'static str {
        match self {
            VideoEncoder::Nvenc => "h264_nvenc",
            VideoEncoder::Amf => "h264_amf",
            VideoEncoder::Qsv => "h264_qsv",
            VideoEncoder::X264 => "libx264",
        }
    }

    pub fn is_hardware(self) -> bool {
        !matches!(self, VideoEncoder::X264)
    }

    /// Single-pass constrained-bitrate encoder arguments for size-targeted mode.
    ///
    /// Hardware encoders support rate control (`-b:v`, `-maxrate`, `-bufsize`)
    /// in a single pass, so they can be used with the size-check retry loop
    /// instead of falling back to CPU libx264 two-pass.
    pub fn constrained_bitrate_args(self, video_bps: u64) -> Vec<String> {
        let bitrate = video_bps.to_string();
        let maxrate = video_bps.to_string();
        let bufsize = video_bps.saturating_mul(2).to_string();
        let (codec, pix_fmt) = match self {
            VideoEncoder::X264 => (vec!["-c:v", "libx264", "-preset", "medium"], "yuv420p"),
            VideoEncoder::Nvenc => (
                vec!["-c:v", "h264_nvenc", "-preset", "medium", "-rc", "vbr"],
                "yuv420p",
            ),
            VideoEncoder::Amf => (
                vec!["-c:v", "h264_amf", "-quality", "quality", "-rc", "vbr_peak"],
                "yuv420p",
            ),
            VideoEncoder::Qsv => (vec!["-c:v", "h264_qsv", "-preset", "medium"], "nv12"),
        };

        let mut args: Vec<String> = codec.into_iter().map(String::from).collect();
        args.extend([
            "-b:v".to_string(),
            bitrate,
            "-maxrate".to_string(),
            maxrate,
            "-bufsize".to_string(),
            bufsize,
            "-pix_fmt".to_string(),
            pix_fmt.to_string(),
        ]);
        args
    }

    /// Video encoder arguments for constant-quality (CRF-style) mode.
    ///
    /// Each hardware encoder exposes its own quality control:
    /// NVENC uses VBR + CQ, AMF uses CQP, and QSV uses ICQ via global_quality.
    pub fn crf_args(self, crf: u8) -> Vec<String> {
        let quality = crf.to_string();
        match self {
            VideoEncoder::X264 => vec![
                "-c:v".into(),
                "libx264".into(),
                "-preset".into(),
                "medium".into(),
                "-crf".into(),
                quality,
                "-pix_fmt".into(),
                "yuv420p".into(),
            ],
            VideoEncoder::Nvenc => vec![
                "-c:v".into(),
                "h264_nvenc".into(),
                "-preset".into(),
                "medium".into(),
                "-rc".into(),
                "vbr".into(),
                "-cq".into(),
                quality,
                "-b:v".into(),
                "0".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
            ],
            VideoEncoder::Amf => vec![
                "-c:v".into(),
                "h264_amf".into(),
                "-quality".into(),
                "quality".into(),
                "-rc".into(),
                "cqp".into(),
                "-qp_i".into(),
                quality.clone(),
                "-qp_p".into(),
                quality,
                "-pix_fmt".into(),
                "yuv420p".into(),
            ],
            VideoEncoder::Qsv => vec![
                "-c:v".into(),
                "h264_qsv".into(),
                "-preset".into(),
                "medium".into(),
                "-global_quality".into(),
                quality,
                "-pix_fmt".into(),
                "nv12".into(),
            ],
        }
    }
}

/// Pick an encoder: `--gpu` probes NVENC, AMF, then QSV and falls back to libx264.
pub fn select_encoder(prefer_gpu: bool) -> VideoEncoder {
    select_encoder_with(prefer_gpu, encoder_works)
}

fn select_encoder_with<F>(prefer_gpu: bool, mut works: F) -> VideoEncoder
where
    F: FnMut(VideoEncoder) -> bool,
{
    if !prefer_gpu {
        return VideoEncoder::X264;
    }

    VideoEncoder::HARDWARE_BY_PREFERENCE
        .into_iter()
        .find(|&encoder| works(encoder))
        .unwrap_or(VideoEncoder::X264)
}

/// Check that an encoder can actually initialize on this machine, not just that
/// ffmpeg was compiled with it. A tiny synthetic encode catches missing drivers,
/// unsupported GPUs, and unsupported quality options.
fn encoder_works(encoder: VideoEncoder) -> bool {
    let mut command = Command::new(tools::ffmpeg());
    tools::hide_console(&mut command);
    command
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=256x256:r=30:d=0.2",
            "-vf",
            EVEN_DIMENSIONS_FILTER,
            "-frames:v",
            "5",
        ])
        .args(encoder.crf_args(23))
        .args(["-an", "-f", "null", null_sink()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_gpu_flag_libx264_is_used_without_probing() {
        let mut probed = false;
        let selected = select_encoder_with(false, |_| {
            probed = true;
            true
        });

        assert_eq!(selected, VideoEncoder::X264);
        assert!(!probed);
    }

    #[test]
    fn gpu_selection_prefers_nvenc_then_amf_then_qsv() {
        assert_eq!(select_encoder_with(true, |_| true), VideoEncoder::Nvenc);
        assert_eq!(
            select_encoder_with(true, |encoder| encoder != VideoEncoder::Nvenc),
            VideoEncoder::Amf
        );
        assert_eq!(
            select_encoder_with(true, |encoder| encoder == VideoEncoder::Qsv),
            VideoEncoder::Qsv
        );
    }

    #[test]
    fn gpu_selection_falls_back_to_libx264_when_nothing_works() {
        assert_eq!(select_encoder_with(true, |_| false), VideoEncoder::X264);
    }

    #[test]
    fn crf_args_use_encoder_specific_quality_controls() {
        let x264 = VideoEncoder::X264.crf_args(21).join(" ");
        assert!(x264.contains("-c:v libx264"));
        assert!(x264.contains("-crf 21"));
        assert!(x264.contains("-pix_fmt yuv420p"));

        let nvenc = VideoEncoder::Nvenc.crf_args(21).join(" ");
        assert!(nvenc.contains("-c:v h264_nvenc"));
        assert!(nvenc.contains("-rc vbr"));
        assert!(nvenc.contains("-cq 21"));
        assert!(!nvenc.contains("-crf"));
        assert!(nvenc.contains("-pix_fmt yuv420p"));

        let amf = VideoEncoder::Amf.crf_args(21).join(" ");
        assert!(amf.contains("-c:v h264_amf"));
        assert!(amf.contains("-rc cqp"));
        assert!(amf.contains("-qp_i 21"));
        assert!(amf.contains("-qp_p 21"));
        assert!(amf.contains("-pix_fmt yuv420p"));

        let qsv = VideoEncoder::Qsv.crf_args(21).join(" ");
        assert!(qsv.contains("-c:v h264_qsv"));
        assert!(qsv.contains("-global_quality 21"));
        assert!(qsv.contains("-pix_fmt nv12"));
    }

    #[test]
    fn constrained_bitrate_args_use_single_pass_rate_control() {
        let nvenc = VideoEncoder::Nvenc
            .constrained_bitrate_args(1_392_000)
            .join(" ");
        assert!(nvenc.contains("-c:v h264_nvenc"));
        assert!(nvenc.contains("-rc vbr"));
        assert!(nvenc.contains("-b:v 1392000"));
        assert!(nvenc.contains("-maxrate 1392000"));
        assert!(nvenc.contains("-bufsize 2784000"));
        assert!(nvenc.contains("-pix_fmt yuv420p"));
        assert!(!nvenc.contains("-pass"));

        let amf = VideoEncoder::Amf
            .constrained_bitrate_args(1_392_000)
            .join(" ");
        assert!(amf.contains("-c:v h264_amf"));
        assert!(amf.contains("-rc vbr_peak"));
        assert!(amf.contains("-b:v 1392000"));
        assert!(amf.contains("-maxrate 1392000"));
        assert!(amf.contains("-bufsize 2784000"));
        assert!(amf.contains("-pix_fmt yuv420p"));
        assert!(!amf.contains("-pass"));

        let qsv = VideoEncoder::Qsv
            .constrained_bitrate_args(1_392_000)
            .join(" ");
        assert!(qsv.contains("-c:v h264_qsv"));
        assert!(qsv.contains("-b:v 1392000"));
        assert!(qsv.contains("-maxrate 1392000"));
        assert!(qsv.contains("-bufsize 2784000"));
        assert!(qsv.contains("-pix_fmt nv12"));
        assert!(!qsv.contains("-pass"));
    }
}
