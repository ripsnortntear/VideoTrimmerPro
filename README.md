# Video Trimmer Pro ✂️

A fast, lightweight, and modern native **Rust** desktop utility (built with `egui`/`eframe`) that trims video files with dual cutting engines: instant lossless stream copying and millisecond-precise re-encoding — with zero external runtime DLLs.

---

## Features

- **Native Rust Single Binary:** Rewritten from C++/Qt 6 to pure Rust (`eframe`/`egui`) — dramatically smaller installer (~4.3 MB vs ~45 MB), instant startup, memory-safe, and zero Qt runtime DLLs.
- **Dual Cut Modes:**
  - **Lossless Copy:** Instantaneous cuts without re-encoding by stream copying at keyframes (`-c copy -avoid_negative_ts make_zero`). Zero quality loss and near-zero render time.
  - **Accurate Transcode:** Re-encodes using `libx264` (CRF 18) and `aac` (192k) to hit millisecond-accurate cut boundaries down to individual frames.
- **Visual Dual-Handle Range Slider & Live Thumbnails:** Scrub through your footage while dragging start (green) and end (red) trim handles with a floating live thumbnail preview tooltip.
- **Keyboard & In-App Shortcuts:**
  - `Space` — Play / Pause preview (auto-pauses at Out-Point)
  - `[` / `]` — Set In-Point / Out-Point at the current playhead position
  - `←` / `→` — Fine-nudge the selected handle by 33ms (~1 frame), or hold `Shift` for 200ms jumps
- **Embedded Playback Preview:** Integrated FFmpeg/FFprobe frame preview and playback with resolution & codec metadata display.
- **Automatic FFmpeg Management:** Detects local, AppData, or system `PATH` FFmpeg binaries, or automatically downloads and extracts an official 64-bit Windows build in-app using pure-Rust ZIP extraction.
- **Integrated Auto-Updater:** Pure-Rust TLS (`ureq`/`rustls`) GitHub Releases updater with live MB/% progress and seamless Inno Setup upgrades.
- **Light & Dark Themes:** Clean modern interface with a Light/Dark toggle in the `View` menu.

---

## Supported Formats

- **Input:** `.mp4`, `.mkv`, `.avi`, `.mov`, `.ts`, `.flv`, `.webm`, `.wmv`, `.m4v`
- **Output:** `.mp4` (with `+faststart`)

---

## Building from Source

### Prerequisites
- [Rust](https://rustup.rs/) (stable toolchain, 1.80+)
- FFmpeg & FFprobe (optional at build time; auto-bootstrapped at runtime on Windows)

### Build & Run
```bash
git clone https://github.com/ripsnortntear/VideoTrimmerPro.git
cd VideoTrimmerPro
cargo run --release
```

### Run Tests
```bash
cargo test
```

### Creating the Windows Installer
Install [Inno Setup 6](https://jrsoftware.org/isinfo.php), build the release binary, and compile `installer_trimmer.iss`:
```powershell
cargo build --release
"C:\Program Files (x86)\Inno Setup 6\ISCC.exe" installer_trimmer.iss
```
The installer will be generated in `Output\VideoTrimmerPro_Setup_v2.0.0.exe`.

---

## Technology Stack

- **Language:** Rust (2021 edition)
- **GUI Framework:** `eframe` / `egui`
- **HTTP / TLS:** `ureq` (rustls)
- **Media Engine:** FFmpeg & FFprobe
- **Packaging:** Inno Setup 6 & GitHub Actions

---

## License

This project is licensed under the GNU General Public License v3.0 (GPLv3). See the [LICENSE](LICENSE) file for details.
