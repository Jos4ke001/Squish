# VVise

A small H.264 video compressor for Windows with a native desktop GUI and a full command-line interface. `vvise` reads a clip's duration and resolution with `ffprobe`, then encodes it with H.264 while tracking `ffmpeg`'s `-progress pipe:1` output.

It supports two encoding modes:

- **Quality mode:** single-pass H.264 CRF encoding, optionally on a detected GPU encoder.
- **Size mode:** a bitrate calculated from the target size and probed duration, encoded as either single-pass constrained-bitrate GPU encoding (when `--gpu` is enabled and a hardware encoder is available) or two-pass `libx264`. The finished file is checked and strictly kept at or below the limit.

## Requirements

- Rust 1.95 or newer (the GUI uses `eframe` 0.38; the project uses edition 2024) to build from source
- `ffmpeg` and `ffprobe` — resolved from `VVISE_FFMPEG`/`VVISE_FFPROBE`, next to the executable, or on `PATH`

The prebuilt folder in `dist/` already includes `ffmpeg.exe` and `ffprobe.exe`, so no separate FFmpeg install is needed there.

## Build

```sh
cargo build --release
```

The binary is written to `target/release/vvise` (`vvise.exe` on Windows). Release builds use the Windows GUI subsystem, so launching the app without arguments never opens a console window. Debug builds keep the console attached for development logs.

## Distribution

`dist/` is a ready-to-share Windows x64 folder:

- `VVise.exe` — the release GUI + CLI executable
- `ffmpeg.exe`, `ffprobe.exe` — FFmpeg 9.1 full build, placed beside `VVise.exe` for portable use
- `README.md` — this documentation
- `vvise-windows-x64.zip` — the same files packaged as a zip

Keep `VVise.exe`, `ffmpeg.exe`, and `ffprobe.exe` in the same folder when copying the app elsewhere. VVise looks for its tools in this order:

1. The `VVISE_FFMPEG` / `VVISE_FFPROBE` environment variables (path or command name)
2. `ffmpeg.exe` / `ffprobe.exe` sitting next to `VVise.exe`
3. `ffmpeg` / `ffprobe` on `PATH`

Native dialog and window dependencies come from standard Windows system DLLs.

## Desktop GUI

Launch `VVise.exe` with **no arguments** — for example, double-click it in Windows Explorer — to open the native desktop window. It uses a cold blood-crimson tactical terminal look: a procedural textured canvas that fills the entire window, recessed charcoal panels with sharp 1px borders and blood-crimson (`#E11D48`) corner brackets, high-contrast monospace type, and a single-ring crosshair drop zone with four short ticks, a subtle center dot, and angled source callouts for resolution, duration, and size. **Dark Mode** is the default: a weathered **Dirty Gray** canvas (`#202024`) with subtle white dust specks, `#141417` panels with `#383840` borders, and `#F4F4F5` text. The icon-only sun/moon button in the top-right header switches to **Light Mode** — the gritty **Dirty Snow** canvas, crisp `#FFFFFF` panels with steel `#CBD5E1` borders, jet-black monospace text (`#09090B`), and `#E11D48` accents and corner brackets — and back to **Dark Mode** on **Dirty Gray**. The **BG Style** header selector switches between four built-in procedural `ColorImage` textures: **Dirty Gray**, **Void Dust** (matte `#0B0B0D` black with sparse fine white specks; its dark foreground panels shift to deep obsidian `#0D0D11` with `#26262E` borders), **Dirty Snow** (weathered frozen ash and slush over a `#DCDCE0` base with multi-scale `#9CA3AF` / `#71717A` grime patches and fine dark grit speckles), and **Micro Grid** (`#1A1A1E` charcoal with a faint dot-matrix grid). The **BG Style** selector and the theme toggle are always synchronized: selecting **Dirty Snow** switches the UI to Light Mode, selecting **Dirty Gray**, **Void Dust**, or **Micro Grid** switches it to Dark Mode, and the sun/moon button jumps straight to **Dirty Snow** (Light) or **Dirty Gray** (Dark). The default window is **1000×680** (minimum **460×520**). On large or fullscreen displays the interface stays centered inside a **1080×660** container over the full-window background. At widths of **720px or more** the container splits into two columns — **54%** for the input drop zone and **46%** for controls — above a thin bottom status bar showing `VVise // READY`: the drop zone with a live progress bar or result card directly underneath on the left; **OUTPUT**, **ENCODING MODE**, **RESOLUTION**, and a large crimson **COMPRESS** button anchored at the bottom on the right. If the window is too short, the right column scrolls; narrower windows stack into one scrollable column, and the header wraps its background controls onto a second row below 680px.

Use the **Background Image...** button in the header to choose a PNG, JPG/JPEG, or WebP image. It is drawn aspect-filled across the full window background at 30% opacity by default, layered on top of any selected **BG Style** preset, followed by the preset's texture overlay and a subtle theme-aware vignette. When an image is loaded, a compact **Opacity** slider (0–100%) appears beside **Background Image...** and **Reset** so you can adjust how strongly it shows through, and a translucent header scrim keeps the title and controls readable over the image; **Reset** removes the custom image and restores the 30% default while keeping the selected preset.

1. **Choose a video** by dragging and dropping it onto the drop zone or clicking the drop zone. Once loaded, the drop zone callouts show the source resolution, duration, and size.
2. **Set the output** in the OUTPUT card:
   - **Output filename** defaults to `<INPUT stem>_vvise.mp4` and can be edited.
   - **Save folder** defaults to the input file's folder. Click **Change...** to pick another folder.
3. **Pick a mode** in the ENCODING MODE card with the segmented toggle:
   - **Target Size** — full-width numeric input defaulting to **20.0 MB**, with strict size verification. Without a GPU encoder it uses two-pass `libx264`; with GPU acceleration and a detected hardware encoder it uses single-pass constrained-bitrate encoding.
   - **Quality (CRF)** — slider from **18 to 35**, defaulting to **23**. Lower is higher quality and a larger file.
4. **Choose a resolution scale** in the RESOLUTION card — **100%** (source), **75%**, **50%**, or **25%**. Scaling preserves the aspect ratio and rounds both dimensions down to even values.
5. Optionally check **Use GPU acceleration**. VVise probes hardware encoders and shows the detected encoder name (for example `h264_amf` or `h264_qsv`) next to the checkbox. GPU mode also passes `-hwaccel auto` for hardware-accelerated decoding. If no hardware encoder is available, VVise falls back to `libx264` (two-pass in Target Size mode).
6. Click **COMPRESS**. The encode runs on a background thread, so the window stays responsive. A live progress bar with the current pass/status appears directly below the drop zone, while the button and the bottom status bar show percentage progress.
7. When it finishes, a compact result card directly below the drop zone shows the before/after size, percentage of the original, output path, encoder/method, and an **Open Output Folder** button. Errors are shown in the same spot with the underlying message.

The GUI writes to the chosen save folder and filename, replacing an existing file with that name. Loading a new input refreshes the default filename and save folder. Changing the input or adjusting settings is disabled while an encode is running.

## Command line

Passing any arguments runs the CLI instead of opening the GUI. When the release executable is started from an existing terminal, it attaches back to that terminal so help, progress, and errors are visible; redirected stdout/stderr and exit codes work as expected.

```text
vvise <INPUT> [OPTIONS]
```

| Option | Description |
| --- | --- |
| `-o, --output <OUTPUT>` | Output file. Defaults to `<INPUT stem>_vvise.mp4` next to the input. |
| `--crf <CRF>` | H.264 constant rate factor from 0 to 51. Default: `23`. Lower is higher quality and a larger file. Cannot be combined with `--max-size`. |
| `--max-size [<SIZE>]` | Maximum output size. Omitting the value uses `20MB`. Enables size-targeted encoding with strict size verification. |
| `--scale <PERCENT>` | Scale output resolution by percentage from `10` to `100` (for example `--scale 50%` or `--scale 50`). Preserves aspect ratio and even dimensions. Default: `100`. |
| `--gpu` | Prefer a hardware H.264 encoder (`h264_nvenc`, `h264_amf`, or `h264_qsv`), falling back to `libx264`. |
| `-f, --force` | Overwrite the output file if it already exists. |
| `-h, --help` | Show help. |
| `-V, --version` | Show version. |

Size suffixes are case-insensitive. `KB`, `MB`, and `GB` are decimal (1 MB = 1,000,000 bytes); `KiB`, `MiB`, and `GiB` are binary (1 MiB = 1,048,576 bytes). Single-letter `K`, `M`, and `G` are also accepted as decimal. A number without a suffix is a byte count. Fractional values such as `1.5GB` are accepted and rounded down to whole bytes.

### Examples

```sh
# Writes clips/holiday_vvise.mp4
vvise clips/holiday.mov

# Higher quality, explicit output path
vvise clips/holiday.mov -o holiday-hq.mp4 --crf 18

# Strict 20,000,000-byte limit using two-pass encoding (bare --max-size also means 20MB)
vvise holiday.mov --max-size 20MB

# Other size limits
vvise holiday.mov --max-size 8MiB
vvise holiday.mov --max-size 500MB -o share.mp4

# Half-resolution output (aspect ratio kept, even dimensions)
vvise holiday.mov --scale 50%

# Try NVENC, then AMF, then QSV; fall back to libx264 if none can initialize
vvise holiday.mov --gpu --crf 21

# Overwrite an existing output
vvise clip.mp4 -o smaller.mp4 --force
```

## Size-targeted mode

With `--max-size`, `vvise` reserves **5%** of the size limit for container overhead and bitrate variance, then computes:

```text
usable_bits    = max_size_bytes * 8 * 95 / 100
total_bps      = floor(usable_bits / duration_seconds)
video_bps      = total_bps - 128,000   (AAC audio at 128 kbps)
```

Without a hardware encoder, the resulting video bitrate is used for two `libx264` passes at the `medium` preset:

1. Pass 1 analyzes the video and writes x264 statistics to a temporary directory (audio disabled, output discarded).
2. Pass 2 encodes the final file with video at `-b:v <video_bps>` and AAC audio at `-b:a 128k`.

Temporary pass logs are removed afterwards. If the target is too small to fit 128 kbps audio plus at least 1 kbps of video, `vvise` reports an error before encoding.

When `--gpu` is enabled and a hardware encoder is available, `--max-size` instead runs a **single-pass constrained-bitrate** encode on that hardware encoder with `-b:v <video_bps>`, `-maxrate <video_bps>`, and `-bufsize <2 × video_bps>` (using `vbr_peak` on AMF, `vbr` on NVENC, and standard bitrate control on QSV). This avoids the slow CPU two-pass fallback.

After the encode, the actual output file size is checked. If container overhead or encoder variance still pushed it above the limit, the oversized file is deleted and the encode is retried with a lower video bitrate (enough to cover the excess plus 2% headroom), up to four attempts. Only a file at or below the limit is ever left at the output path.

If `--gpu` is passed but no hardware encoder can initialize, VVise reports a note and falls back to the two-pass `libx264` path.

## GPU encoding

GPU acceleration is opt-in. VVise probes hardware encoders in this order by running a tiny synthetic encode with each encoder's real quality options:

1. `h264_nvenc` (NVIDIA) — CRF via VBR with `-cq <crf> -b:v 0`; target size via constrained VBR
2. `h264_amf` (AMD) — CRF via CQP with `-qp_i <crf> -qp_p <crf>`; target size via `-rc vbr_peak` constrained bitrate
3. `h264_qsv` (Intel Quick Sync) — CRF via ICQ with `-global_quality <crf>`; target size via constrained bitrate
4. `libx264` — fallback when none is usable

When GPU acceleration is enabled, VVise passes `-hwaccel auto` before `-i` so compatible inputs are decoded on the GPU as well as encoded there. A driver or GPU that is missing causes detection to skip that encoder rather than fail the run. If no hardware encoder works, VVise prints a note (or shows a message next to the checkbox in the GUI) and falls back to `libx264`.

## How it works

- **`src/main.rs`** dispatches no-argument launches to the GUI and argument launches to the CLI.
- **`src/gui.rs`** implements the responsive `eframe`/`egui` desktop app: four deterministic procedural 256px background textures (Dirty Gray, Void Dust, Dirty Snow, Micro Grid), synchronized BG Style/theme state, per-preset Dark palettes (obsidian Void Dust panels), Dark/Light palettes with a custom-drawn icon-only theme toggle, optional custom background images (PNG/JPEG/WebP, aspect-filled with a 0–100% opacity slider, preset texture overlay, translucent header scrim over custom images, and vignette), centered max-size container, 54/46 two-column layout, single-ring crosshair drop zone and source callouts, live progress bar, result/error cards, bottom status bar, file dialog and drag-and-drop handling, output filename/folder controls, segmented mode controls, wide target-size input, resolution selector, GPU encoder detection display, background worker thread, and progress interpolation.
- **`src/cli.rs`** parses arguments with `clap`'s derive API and parses human-readable sizes and scale percentages.
- **`src/tools.rs`** resolves `ffmpeg`/`ffprobe` and hides console windows for child processes spawned by the GUI.
- **`src/probe.rs`** runs `ffprobe` to get the container duration and the first video stream's width and height.
- **`src/encoder.rs`** defines the encoder choices, encoder-specific CRF and constrained-bitrate arguments, and hardware detection with fallback.
- **`src/compress.rs`** computes size-to-bitrate targets, builds the ffmpeg commands (including `-hwaccel auto` for GPU mode and the resolution scale filter), runs one pass (CRF or single-pass GPU constrained bitrate) or two (CPU size-targeted), reads `-progress pipe:1` updates (`out_time_us`/`out_time_ms`/`out_time`), advances either the CLI progress bar or the GUI progress sink, and verifies the size limit.

Video is encoded as H.264 in 8-bit `yuv420p`, and odd dimensions are automatically rounded to even ones. Resolution scaling uses an FFmpeg `scale` filter that preserves the aspect ratio and keeps both dimensions even. Audio is encoded as AAC at 128 kbps. MP4-family outputs (`.mp4`, `.m4v`, `.mov`) use `+faststart`. In two-pass mode, one progress bar covers both passes; single-pass GPU size mode uses one pass.

The output is not written until the input has been probed, and an existing CLI output is never overwritten unless `--force` is passed. Passing the input path as the output is rejected.
