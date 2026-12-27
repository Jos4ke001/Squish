<<<<<<< HEAD
# Squish: A video compressor that runs on your device locally

A small H.264 video compressor for Windows, with a native desktop GUI and a full command-line interface. squish uses ffprobe to read a clip's duration and resolution, then encodes it to H.264 and follows progress through ffmpeg's `-progress pipe:1` output.
=======
# VVise

A small H.264 video compressor for Windows with a native desktop GUI and a full command-line interface. `vvise` reads a clip's duration and resolution with `ffprobe`, then encodes it with H.264 while tracking `ffmpeg`'s `-progress pipe:1` output.
>>>>>>> bdc49ab (feat: rebrand to VVise with new UI and custom output path/rename)

There are two encoding modes:

- **Quality mode** does a single-pass H.264 CRF encode, optionally on a detected GPU encoder.
- **Size mode** does a two-pass libx264 encode at a bitrate calculated from your target size and the clip's duration. squish checks the finished file and keeps it only if it is at or below the limit.

## Requirements

<<<<<<< HEAD
- To build from source, Rust 1.95 or newer (the GUI uses eframe 0.38, and the project uses edition 2024).
- `ffmpeg` and `ffprobe`, found through `SQUISH_FFMPEG`/`SQUISH_FFPROBE`, next to `squish.exe`, or on `PATH`.
=======
- Rust 1.95 or newer (the GUI uses `eframe` 0.38; the project uses edition 2024) to build from source
- `ffmpeg` and `ffprobe` — resolved from `VVISE_FFMPEG`/`VVISE_FFPROBE`, next to `vvise.exe`, or on `PATH`
>>>>>>> bdc49ab (feat: rebrand to VVise with new UI and custom output path/rename)

The prebuilt folder in `dist/` already includes `ffmpeg.exe` and `ffprobe.exe`, so you don't need to install FFmpeg separately if you use it.

## Build

```
cargo build --release
```

The binary is written to `target/release/vvise` (`vvise.exe` on Windows). Release builds use the Windows GUI subsystem, so launching the app without arguments never opens a console window. Debug builds keep the console attached for development logs.

## Distribution

`dist/` is a Windows x64 folder you can share as is. It contains:

<<<<<<< HEAD
- `squish.exe`, the release build (GUI and CLI)
- `ffmpeg.exe` and `ffprobe.exe` from the FFmpeg 9.1 full build, placed beside `squish.exe` for portable use
- `README.md`, this documentation
- `squish-windows-x64.zip`, the same files as a zip

If you copy the app elsewhere, keep `squish.exe`, `ffmpeg.exe`, and `ffprobe.exe` in the same folder. squish looks for its tools in this order:

1. The `SQUISH_FFMPEG` / `SQUISH_FFPROBE` environment variables (a path or command name)
2. `ffmpeg.exe` / `ffprobe.exe` next to `squish.exe`
=======
- `vvise.exe` — the release GUI + CLI executable
- `ffmpeg.exe`, `ffprobe.exe` — FFmpeg 9.1 full build, placed beside `vvise.exe` for portable use
- `README.md` — this documentation
- `vvise-windows-x64.zip` — the same files packaged as a zip

Keep `vvise.exe`, `ffmpeg.exe`, and `ffprobe.exe` in the same folder when copying the app elsewhere. VVise looks for its tools in this order:

1. The `VVISE_FFMPEG` / `VVISE_FFPROBE` environment variables (path or command name)
2. `ffmpeg.exe` / `ffprobe.exe` sitting next to `vvise.exe`
>>>>>>> bdc49ab (feat: rebrand to VVise with new UI and custom output path/rename)
3. `ffmpeg` / `ffprobe` on `PATH`

The native dialog and window dependencies come from standard Windows system DLLs.

## Desktop GUI

<<<<<<< HEAD
Run `squish.exe` with no arguments (for example, by double-clicking it in Windows Explorer) to open the desktop window.

1. Choose a video: drag it onto the drop zone, click the drop zone, or click **Select Video File**.
2. Pick a mode with the segmented toggle:
   - **Target File Size (MB)** is a number input that defaults to 20 MB. It uses two-pass H.264 and strict size verification.
   - **Quality (CRF)** is a slider from 18 to 35 that defaults to 23. Lower values give higher quality and a larger file.
3. If you like, check **Use GPU Acceleration**. It only applies to Quality (CRF) mode. Target File Size always uses two-pass libx264, and the UI says so.
4. Click **Compress**. The encode runs on a background thread, so the window stays responsive while a progress bar and status line show the pass, bitrate, and percentage.
5. When it finishes, a result card shows the size before and after, the output file name, and the encoder or method, with an **Open Output Folder** button. Errors appear inline with the underlying message.

The GUI saves `<INPUT stem>.squished.mp4` next to the input file. Compressing the same file again replaces that output. You can't change the input or settings while an encode is running.
=======
Launch `vvise.exe` with **no arguments** — for example, double-click it in Windows Explorer — to open the native desktop window:

1. **Choose a video** by dragging and dropping it onto the drop zone, clicking the drop zone, or clicking **Select Video File**.
2. **Set the output** in the Output card:
   - **Output filename** defaults to `<INPUT stem>_vvise.mp4` and can be edited.
   - **Save folder** defaults to the input file's folder. Click **Change...** to pick another folder.
3. **Pick a mode** with the segmented toggle:
   - **Target File Size (MB)** — numeric input defaulting to **20 MB**, with two-pass H.264 and strict size verification.
   - **Quality (CRF)** — slider from **18 to 35**, defaulting to **23**. Lower is higher quality and a larger file.
4. Optionally check **Use GPU Acceleration**. GPU acceleration applies to Quality (CRF) mode; Target File Size always uses two-pass `libx264`, as noted in the UI.
5. Click **Compress**. The encode runs on a background thread, so the window stays responsive while a smooth progress bar and status line show pass, bitrate, and percentage progress.
6. When it finishes, a result card shows the before/after size, output path, encoder/method, and an **Open Output Folder** button. Errors are shown inline with the underlying message.

The GUI writes to the chosen save folder and filename, replacing an existing file with that name. Loading a new input refreshes the default filename and save folder. Changing the input or adjusting settings is disabled while an encode is running.
>>>>>>> bdc49ab (feat: rebrand to VVise with new UI and custom output path/rename)

## Command line

Passing any arguments runs the CLI instead of the GUI. If you start the release executable from an existing terminal, it attaches to that terminal so you can see help, progress, and errors. Redirected stdout/stderr and exit codes work as expected.

<<<<<<< HEAD
```
squish <INPUT> [OPTIONS]
=======
```text
vvise <INPUT> [OPTIONS]
>>>>>>> bdc49ab (feat: rebrand to VVise with new UI and custom output path/rename)
```

| Option | Description |
| --- | --- |
<<<<<<< HEAD
| `-o, --output <OUTPUT>` | Output file. Defaults to `<INPUT stem>.squished.mp4` next to the input. |
| `--crf <CRF>` | H.264 constant rate factor, 0 to 51. Default: 23. Lower values give higher quality and a larger file. Can't be combined with `--max-size`. |
| `--max-size [<SIZE>]` | Maximum output size. Without a value, it uses 20MB. Turns on two-pass size-targeted encoding. |
| `--gpu` | Prefer a hardware H.264 encoder (`h264_nvenc`, `h264_amf`, or `h264_qsv`), falling back to libx264. |
| `-f, --force` | Overwrite the output file if it exists. |
=======
| `-o, --output <OUTPUT>` | Output file. Defaults to `<INPUT stem>_vvise.mp4` next to the input. |
| `--crf <CRF>` | H.264 constant rate factor from 0 to 51. Default: `23`. Lower is higher quality and a larger file. Cannot be combined with `--max-size`. |
| `--max-size [<SIZE>]` | Maximum output size. Omitting the value uses `20MB`. Enables two-pass size-targeted encoding. |
| `--gpu` | Prefer a hardware H.264 encoder (`h264_nvenc`, `h264_amf`, or `h264_qsv`), falling back to `libx264`. |
| `-f, --force` | Overwrite the output file if it already exists. |
>>>>>>> bdc49ab (feat: rebrand to VVise with new UI and custom output path/rename)
| `-h, --help` | Show help. |
| `-V, --version` | Show version. |

Size suffixes are case-insensitive. `KB`, `MB`, and `GB` are decimal (1 MB = 1,000,000 bytes), while `KiB`, `MiB`, and `GiB` are binary (1 MiB = 1,048,576 bytes). `K`, `M`, and `G` also work and are decimal. A number without a suffix is a byte count. Fractions such as `1.5GB` are accepted and rounded down to whole bytes.

### Examples

<<<<<<< HEAD
```
# Writes clips/holiday.squished.mp4
squish clips/holiday.mov
=======
```sh
# Writes clips/holiday_vvise.mp4
vvise clips/holiday.mov
>>>>>>> bdc49ab (feat: rebrand to VVise with new UI and custom output path/rename)

# Higher quality, explicit output path
vvise clips/holiday.mov -o holiday-hq.mp4 --crf 18

# Strict 20,000,000-byte limit using two-pass encoding (bare --max-size also means 20MB)
vvise holiday.mov --max-size 20MB

# Other size limits
vvise holiday.mov --max-size 8MiB
vvise holiday.mov --max-size 500MB -o share.mp4

# Try NVENC, then AMF, then QSV; fall back to libx264 if none can initialize
vvise holiday.mov --gpu --crf 21

# Overwrite an existing output
vvise clip.mp4 -o smaller.mp4 --force
```

## Size-targeted two-pass mode

<<<<<<< HEAD
With `--max-size`, squish reserves 5% of the limit for container overhead and bitrate variance, then calculates:
=======
With `--max-size`, `vvise` reserves **5%** of the size limit for container overhead and bitrate variance, then computes:
>>>>>>> bdc49ab (feat: rebrand to VVise with new UI and custom output path/rename)

```
usable_bits    = max_size_bytes * 8 * 95 / 100
total_bps      = floor(usable_bits / duration_seconds)
video_bps      = total_bps - 128,000   (AAC audio at 128 kbps)
```

That video bitrate is used for two libx264 passes at the medium preset:

1. Pass 1 analyzes the video and writes x264 statistics to a temporary directory. Audio is disabled and the output is discarded.
2. Pass 2 encodes the final file with video at `-b:v <video_bps>` and AAC audio at `-b:a 128k`.

<<<<<<< HEAD
The temporary pass logs are removed afterwards. If the target is too small to fit 128 kbps audio plus at least 1 kbps of video, squish reports an error before encoding.
=======
Temporary pass logs are removed afterwards. If the target is too small to fit 128 kbps audio plus at least 1 kbps of video, `vvise` reports an error before encoding.
>>>>>>> bdc49ab (feat: rebrand to VVise with new UI and custom output path/rename)

After the second pass, squish checks the actual file size. If container overhead or encoder variance pushed it over the limit, squish deletes the file and retries with a lower video bitrate (enough to cover the excess, plus 2% headroom), up to four attempts. Only a file at or below the limit is ever left at the output path.

GPU encoders don't support FFmpeg's two-pass statistics, so `--max-size` (and Target File Size mode in the GUI) always uses libx264. If you also pass `--gpu` on the command line, a note explains that two-pass libx264 is being used.

## GPU encoding

<<<<<<< HEAD
GPU acceleration is opt-in. squish tests each hardware encoder by running a tiny synthetic encode with that encoder's real quality options, in this order:
=======
GPU acceleration is opt-in. VVise probes hardware encoders in this order by running a tiny synthetic encode with each encoder's real quality options:
>>>>>>> bdc49ab (feat: rebrand to VVise with new UI and custom output path/rename)

1. `h264_nvenc` (NVIDIA): VBR rate control with `-cq <crf> -b:v 0`
2. `h264_amf` (AMD): CQP rate control with `-qp_i <crf> -qp_p <crf>`
3. `h264_qsv` (Intel Quick Sync): ICQ via `-global_quality <crf>`
4. `libx264`: the fallback when none of the above works

<<<<<<< HEAD
A missing driver or GPU makes detection skip that encoder without failing the run. If no hardware encoder works, squish prints a note (or shows a status note in the GUI) and uses libx264.

## How it works

- `src/main.rs` sends launches without arguments to the GUI and launches with arguments to the CLI.
- `src/gui.rs` contains the eframe/egui desktop app: file dialog and drag-and-drop handling, the background worker thread, progress interpolation, and the result and error cards.
- `src/cli.rs` parses arguments with clap's derive API, including human-readable sizes.
- `src/tools.rs` finds ffmpeg and ffprobe, and hides console windows for child processes started by the GUI.
- `src/probe.rs` runs ffprobe to get the container duration and the width and height of the first video stream.
- `src/encoder.rs` defines the encoder choices, their quality arguments, and hardware detection with fallback.
- `src/compress.rs` converts target sizes to bitrates, builds the ffmpeg commands, runs one or two passes, reads the `-progress pipe:1` updates (`out_time_us`/`out_time_ms`/`out_time`), updates the CLI progress bar or the GUI progress sink, and checks the size limit.
=======
A driver or GPU that is missing causes detection to skip that encoder rather than fail the run. If no hardware encoder works, VVise prints a note (or shows a status note in the GUI) and falls back to `libx264`.

## How it works

- **`src/main.rs`** dispatches no-argument launches to the GUI and argument launches to the CLI.
- **`src/gui.rs`** implements the `eframe`/`egui` desktop app, file dialog and drag-and-drop handling, output filename/folder controls, background worker thread, progress interpolation, and result/error cards.
- **`src/cli.rs`** parses arguments with `clap`'s derive API and parses human-readable sizes.
- **`src/tools.rs`** resolves `ffmpeg`/`ffprobe` and hides console windows for child processes spawned by the GUI.
- **`src/probe.rs`** runs `ffprobe` to get the container duration and the first video stream's width and height.
- **`src/encoder.rs`** defines the encoder choices, encoder-specific quality arguments, and hardware detection with fallback.
- **`src/compress.rs`** computes size-to-bitrate targets, builds the ffmpeg commands, runs one pass or two, reads `-progress pipe:1` updates (`out_time_us`/`out_time_ms`/`out_time`), advances either the CLI progress bar or the GUI progress sink, and verifies the size limit.
>>>>>>> bdc49ab (feat: rebrand to VVise with new UI and custom output path/rename)

Video is encoded as H.264 in 8-bit `yuv420p`, and odd dimensions are automatically rounded to even ones. Audio is encoded as AAC at 128 kbps. MP4-family outputs (`.mp4`, `.m4v`, `.mov`) use `+faststart`. In two-pass mode, one progress bar covers both passes.

squish probes the input before writing any output. The CLI never overwrites an existing file unless you pass `--force`, and it rejects using the input path as the output.
