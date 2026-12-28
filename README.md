<div align="center">

# VVise

### Too big to send? Squeeze it to size.

A fast, private video compressor app for Windows(for now).
Drop in a clip, set a size limit, press Compress.

[**⬇ Download for Windows (x64)**](https://github.com/Jos4ke001/VVise/releases/latest)

<img src="docs/screenshot.png" alt="VVise main window with a video drop zone, target size, resolution and GPU options" width="800">

</div>

## Why VVise?
-  **Entirely runs on your machine.**
-  **Hits your size limit.** Ask for 20 MB and get a file at or under 20 MB. VVise checks the result and retries if it came out too big.
- **Your videos stay on your PC.** No uploads and no accounts.
-  **Runs on almost every card** Optional hardware encoding with NVIDIA, AMD or Intel, with automatic fallback to the CPU.
-  **Size or quality, your call.** Set a target size, or pick a quality level.
-  **Easy downscaling.** Keep 100% resolution, or drop to 75%, 50% or 25%.
-  **Portable.** Unzip and run. FFmpeg is included.
-  **Make it yours.** Add your own background image among the background pickers

## Get started in 30 seconds

1. [Download](https://github.com/Jos4ke001/VVise/releases/latest) `vvise-windows-x64.zip` and unzip it.
2. Open `VVise.exe`.
3. Drag your video into the window.
4. Choose a target size.
5. Click **COMPRESS**.

Your new file is saved next to the original as `yourvideo_vvise.mp4`.

> Keep `VVise.exe`, `ffmpeg.exe` and `ffprobe.exe` together in the same folder.

## Great for

- Sharing game clips in chat apps
- Fitting videos under email or upload limits
- Saving disk space on screen recordings

## For power users

VVise also works from the command line:

```sh
vvise holiday.mov --max-size 20MB     # stay under 20 MB
vvise holiday.mov --crf 18            # higher quality
vvise holiday.mov --scale 50% --gpu   # half resolution, hardware encoding
```

| Option | What it does |
| --- | --- |
| `-o, --output <FILE>` | Choose the output file |
| `--max-size [SIZE]` | Set a size limit (default `20MB`) |
| `--crf <0-51>` | Set quality; lower is better (default `23`) |
| `--scale <10-100>` | Scale the resolution by percentage |
| `--gpu` | Prefer a hardware encoder |
| `-f, --force` | Overwrite an existing file |

`--crf` and `--max-size` can't be combined.

## Build from source

You need Rust 1.95 or newer, plus `ffmpeg` and `ffprobe` on your `PATH`.

```sh
git clone https://github.com/Jos4ke001/VVise
cd VVise
cargo build --release
```

---

<div align="center">

**Enjoying VVise?** Give it a ⭐ and [report bugs or ideas](https://github.com/Jos4ke001/VVise/issues).

</div>
