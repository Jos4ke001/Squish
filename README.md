# squish

A small H.264 video compressor for Windows with a native desktop GUI and a full command-line interface. `squish` reads a clip's duration and resolution with `ffprobe`, then encodes it with H.264 while tracking `ffmpeg`'s `-progress pipe:1` output.

It supports two encoding modes:

- **Quality mode:** single-pass H.264 CRF encoding, optionally on a detected GPU encoder.
- **Size mode:** two-pass `libx264` encoding at a bitrate calculated from the target size and the probed duration. The finished file is checked and strictly kept at or below the limit.

## Requirements

- Rust 1.95 or newer (the GUI uses `eframe` 0.38; the project uses edition 2024) to build from source
- `ffmpeg` and `ffprobe` — resolved from `SQUISH_FFMPEG`/`SQUISH_FFPROBE`, next to `squish.exe`, or on `PATH`

The prebuilt folder in `dist/` already includes `ffmpeg.exe` and `ffprobe.exe`, so no separate FFmpeg install is needed there.

## Build

```sh
cargo build --release
```

The binary is written to `target/release/squish` (`squish.exe` on Windows). Release builds use the Windows GUI subsystem, so launching the app without arguments never opens a console window. Debug builds keep the console attached for development logs.

## Distribution

`dist/` is a ready-to-share Windows x64 folder:

- `squish.exe` — the release GUI + CLI executable
- `ffmpeg.exe`, `ffprobe.exe` — FFmpeg 9.1 full build, placed beside `squish.exe` for portable use
- `README.md` — this documentation
- `squish-windows-x64.zip` — the same files packaged as a zip

Keep `squish.exe`, `ffmpeg.exe`, and `ffprobe.exe` in the same folder when copying the app elsewhere. Squish looks for its tools in this order:

1. The `SQUISH_FFMPEG` / `SQUISH_FFPROBE` environment variables (path or command name)
2. `ffmpeg.exe` / `ffprobe.exe` sitting next to `squish.exe`
3. `ffmpeg` / `ffprobe` on `PATH`

Native dialog and window dependencies come from standard Windows system DLLs.

## Desktop GUI

Launch `squish.exe` with **no arguments** — for example, double-click it in Windows Explorer — to open the native desktop window:

1. **Choose a video** by dragging and dropping it onto the drop zone, clicking the drop zone, or clicking **Select Video File**.
2. **Pick a mode** with the segmented toggle:
   - **Target File Size (MB)** — numeric input defaulting to **20 MB**, with two-pass H.264 and strict size verification.
   - **Quality (CRF)** — slider from **18 to 35**, defaulting to **23**. Lower is higher quality and a larger file.
3. Optionally check **Use GPU Acceleration**. GPU acceleration applies to Quality (CRF) mode; Target File Size always uses two-pass `libx264`, as noted in the UI.
4. Click **Compress**. The encode runs on a background thread, so the window stays responsive while a smooth progress bar and status line show pass, bitrate, and percentage progress.
5. When it finishes, a result card shows the before/after size, output file name, encoder/method, and an **Open Output Folder** button. Errors are shown inline with the underlying message.

The GUI writes `<INPUT stem>.squished.mp4` beside the input file. Re-compressing the same file replaces that `.squished.mp4` output. Changing the input or adjusting settings is disabled while an encode is running.

## Command line

Passing any arguments runs the CLI instead of opening the GUI. When the release executable is started from an existing terminal, it attaches back to that terminal so help, progress, and errors are visible; redirected stdout/stderr and exit codes work as expected.

```text
squish <INPUT> [OPTIONS]
```

| Option | Description |
| --- | --- |
| `-o, --output <OUTPUT>` | Output file. Defaults to `<INPUT stem>.squished.mp4` next to the input. |
| `--crf <CRF>` | H.264 constant rate factor from 0 to 51. Default: `23`. Lower is higher quality and a larger file. Cannot be combined with `--max-size`. |
| `--max-size [<SIZE>]` | Maximum output size. Omitting the value uses `20MB`. Enables two-pass size-targeted encoding. |
| `--gpu` | Prefer a hardware H.264 encoder (`h264_nvenc`, `h264_amf`, or `h264_qsv`), falling back to `libx264`. |
| `-f, --force` | Overwrite the output file if it already exists. |
| `-h, --help` | Show help. |
| `-V, --version` | Show version. |

Size suffixes are case-insensitive. `KB`, `MB`, and `GB` are decimal (1 MB = 1,000,000 bytes); `KiB`, `MiB`, and `GiB` are binary (1 MiB = 1,048,576 bytes). Single-letter `K`, `M`, and `G` are also accepted as decimal. A number without a suffix is a byte count. Fractional values such as `1.5GB` are accepted and rounded down to whole bytes.

### Examples

```sh
# Writes clips/holiday.squished.mp4
squish clips/holiday.mov

# Higher quality, explicit output path
squish clips/holiday.mov -o holiday-hq.mp4 --crf 18

# Strict 20,000,000-byte limit using two-pass encoding (bare --max-size also means 20MB)
squish holiday.mov --max-size 20MB

# Other size limits
squish holiday.mov --max-size 8MiB
squish holiday.mov --max-size 500MB -o share.mp4

# Try NVENC, then AMF, then QSV; fall back to libx264 if none can initialize
squish holiday.mov --gpu --crf 21

# Overwrite an existing output
squish clip.mp4 -o smaller.mp4 --force
```

## Size-targeted two-pass mode

With `--max-size`, `squish` reserves **5%** of the size limit for container overhead and bitrate variance, then computes:

```text
usable_bits    = max_size_bytes * 8 * 95 / 100
total_bps      = floor(usable_bits / duration_seconds)
video_bps      = total_bps - 128,000   (AAC audio at 128 kbps)
```

The resulting video bitrate is used for two `libx264` passes at the `medium` preset:

1. Pass 1 analyzes the video and writes x264 statistics to a temporary directory (audio disabled, output discarded).
2. Pass 2 encodes the final file with video at `-b:v <video_bps>` and AAC audio at `-b:a 128k`.

Temporary pass logs are removed afterwards. If the target is too small to fit 128 kbps audio plus at least 1 kbps of video, `squish` reports an error before encoding.

After the second pass, the actual output file size is checked. If container overhead or encoder variance still pushed it above the limit, the oversized file is deleted and the encode is retried with a lower video bitrate (enough to cover the excess plus 2% headroom), up to four attempts. Only a file at or below the limit is ever left at the output path.

Because GPU encoders do not support FFmpeg's two-pass statistics, `--max-size` (and the GUI's Target File Size mode) always uses `libx264`. If `--gpu` is also passed on the CLI, a note explains that two-pass `libx264` is being used.

## GPU encoding

GPU acceleration is opt-in. Squish probes hardware encoders in this order by running a tiny synthetic encode with each encoder's real quality options:

1. `h264_nvenc` (NVIDIA) — VBR rate control with `-cq <crf> -b:v 0`
2. `h264_amf` (AMD) — CQP rate control with `-qp_i <crf> -qp_p <crf>`
3. `h264_qsv` (Intel Quick Sync) — ICQ via `-global_quality <crf>`
4. `libx264` — fallback when none is usable

A driver or GPU that is missing causes detection to skip that encoder rather than fail the run. If no hardware encoder works, squish prints a note (or shows a status note in the GUI) and falls back to `libx264`.

## How it works

- **`src/main.rs`** dispatches no-argument launches to the GUI and argument launches to the CLI.
- **`src/gui.rs`** implements the `eframe`/`egui` desktop app, file dialog and drag-and-drop handling, background worker thread, progress interpolation, and result/error cards.
- **`src/cli.rs`** parses arguments with `clap`'s derive API and parses human-readable sizes.
- **`src/tools.rs`** resolves `ffmpeg`/`ffprobe` and hides console windows for child processes spawned by the GUI.
- **`src/probe.rs`** runs `ffprobe` to get the container duration and the first video stream's width and height.
- **`src/encoder.rs`** defines the encoder choices, encoder-specific quality arguments, and hardware detection with fallback.
- **`src/compress.rs`** computes size-to-bitrate targets, builds the ffmpeg commands, runs one pass or two, reads `-progress pipe:1` updates (`out_time_us`/`out_time_ms`/`out_time`), advances either the CLI progress bar or the GUI progress sink, and verifies the size limit.

Video is encoded as H.264 with 8-bit `yuv420p` and automatic rounding of odd dimensions to even sizes. Audio is encoded to AAC at 128 kbps. MP4-family outputs (`.mp4`, `.m4v`, `.mov`) use `+faststart`. Two-pass progress spans both passes on the same bar.

The output is not written until the input has been probed, and an existing CLI output is never overwritten unless `--force` is passed. Passing the input path as the output is rejected.
