use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrimMode {
    LosslessStreamCopy,
    AccurateTranscode,
}

impl TrimMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::LosslessStreamCopy => "Lossless Copy (Instant, Keyframe Snapped)",
            Self::AccurateTranscode => "Accurate Transcode (Frame-Exact, Re-encode)",
        }
    }
}

#[derive(Debug, Clone)]
pub enum TrimEvent {
    Status(String),
    Progress(u8),
    Finished(Result<(), String>),
}

pub struct TrimHandle {
    pub rx: Receiver<TrimEvent>,
    cancelled: Arc<AtomicBool>,
    active_child: Arc<Mutex<Option<u32>>>,
}

impl TrimHandle {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Ok(guard) = self.active_child.lock() {
            if let Some(pid) = *guard {
                kill_pid(pid);
            }
        }
    }
}

pub fn hide_console(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

#[cfg(windows)]
fn kill_pid(pid: u32) {
    let mut cmd = Command::new("taskkill");
    cmd.args(["/PID", &pid.to_string(), "/F", "/T"]);
    hide_console(&mut cmd);
    let _ = cmd.output();
}

#[cfg(not(windows))]
fn kill_pid(pid: u32) {
    let _ = Command::new("kill").args(["-9", &pid.to_string()]).output();
}

pub fn start_trim(
    ffmpeg_path: PathBuf,
    input_file: PathBuf,
    output_file: PathBuf,
    start_ms: u64,
    end_ms: u64,
    mode: TrimMode,
    ctx: egui::Context,
) -> TrimHandle {
    let (tx, rx) = mpsc::channel();
    let cancelled = Arc::new(AtomicBool::new(false));
    let active_child = Arc::new(Mutex::new(None));

    let cancelled_clone = Arc::clone(&cancelled);
    let active_child_clone = Arc::clone(&active_child);

    thread::spawn(move || {
        let send = |evt: TrimEvent| {
            let _ = tx.send(evt);
            ctx.request_repaint();
        };

        let result = run_trim(
            &ffmpeg_path,
            &input_file,
            &output_file,
            start_ms,
            end_ms,
            mode,
            &cancelled_clone,
            &active_child_clone,
            &send,
        );

        send(TrimEvent::Finished(result));
    });

    TrimHandle {
        rx,
        cancelled,
        active_child,
    }
}

#[allow(clippy::too_many_arguments)]
fn run_trim<F>(
    ffmpeg_path: &Path,
    input_file: &Path,
    output_file: &Path,
    start_ms: u64,
    end_ms: u64,
    mode: TrimMode,
    cancelled: &AtomicBool,
    active_child: &Mutex<Option<u32>>,
    send: &F,
) -> Result<(), String>
where
    F: Fn(TrimEvent),
{
    let target_duration_ms = end_ms.saturating_sub(start_ms).max(1);
    let start_str = format!("{:.3}", start_ms as f64 / 1000.0);
    let duration_str = format!("{:.3}", target_duration_ms as f64 / 1000.0);

    let mut cmd = Command::new(ffmpeg_path);
    cmd.arg("-y");

    match mode {
        TrimMode::LosslessStreamCopy => {
            send(TrimEvent::Status(
                "Performing instant lossless cut...".to_string(),
            ));
            cmd.args(["-ss", &start_str, "-i"])
                .arg(input_file)
                .args([
                    "-t",
                    &duration_str,
                    "-c",
                    "copy",
                    "-avoid_negative_ts",
                    "make_zero",
                    "-movflags",
                    "+faststart",
                ])
                .arg(output_file);
        }
        TrimMode::AccurateTranscode => {
            send(TrimEvent::Status(
                "Performing frame-accurate transcode...".to_string(),
            ));
            cmd.args(["-ss", &start_str, "-i"])
                .arg(input_file)
                .args([
                    "-t",
                    &duration_str,
                    "-c:v",
                    "libx264",
                    "-preset",
                    "fast",
                    "-crf",
                    "18",
                    "-c:a",
                    "aac",
                    "-b:a",
                    "192k",
                    "-movflags",
                    "+faststart",
                ])
                .arg(output_file);
        }
    }

    cmd.stdout(Stdio::null()).stderr(Stdio::piped());
    hide_console(&mut cmd);

    let mut child = cmd
        .spawn()
        .map_err(|_| "Failed to start FFmpeg process. Check FFmpeg installation.".to_string())?;

    set_active_child(active_child, Some(&child));

    let mut last_error_output = String::new();
    if let Some(stderr) = child.stderr.take() {
        let mut reader = BufReader::new(stderr);
        let mut buf = [0u8; 4096];
        let mut pending = String::new();

        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let chunk = String::from_utf8_lossy(&buf[..n]);
                    last_error_output.push_str(&chunk);
                    if last_error_output.len() > 2000 {
                        let start = last_error_output.len() - 2000;
                        let safe_start = ceil_char_boundary(&last_error_output, start);
                        last_error_output = last_error_output[safe_start..].to_string();
                    }

                    pending.push_str(&chunk);
                    while let Some(pos) = pending.find(['\r', '\n']) {
                        let line = pending[..pos].to_string();
                        pending = pending[pos + 1..].to_string();
                        if let Some(pct) = parse_progress_percent(&line, target_duration_ms) {
                            send(TrimEvent::Progress(pct));
                        }
                    }
                }
                Err(_) => break,
            }
        }
    }

    let status = child.wait();
    set_active_child(active_child, None);

    if cancelled.load(Ordering::SeqCst) {
        return Err("Operation aborted by user.".to_string());
    }

    match status {
        Ok(s) if s.success() => {
            send(TrimEvent::Progress(100));
            Ok(())
        }
        Ok(s) => {
            let tail_start = last_error_output.len().saturating_sub(400);
            let safe_start = ceil_char_boundary(&last_error_output, tail_start);
            Err(format!(
                "FFmpeg exited with code {}:\n{}",
                s.code().unwrap_or(-1),
                &last_error_output[safe_start..]
            ))
        }
        Err(e) => Err(format!("Failed waiting on FFmpeg process: {e}")),
    }
}

fn set_active_child(slot: &Mutex<Option<u32>>, child: Option<&Child>) {
    if let Ok(mut guard) = slot.lock() {
        *guard = child.map(Child::id);
    }
}

pub fn parse_progress_percent(line: &str, target_duration_ms: u64) -> Option<u8> {
    if target_duration_ms == 0 {
        return None;
    }
    let idx = line.find("time=")?;
    let rest = &line[idx + 5..];
    let token = rest.split_whitespace().next()?;
    let mut parts = token.split(':');
    let hours: u64 = parts.next()?.parse().ok()?;
    let mins: u64 = parts.next()?.parse().ok()?;
    let secs: f64 = parts.next()?.parse().ok()?;
    if !secs.is_finite() || secs < 0.0 {
        return None;
    }
    let current_ms = hours * 3_600_000 + mins * 60_000 + (secs * 1000.0) as u64;
    let pct = ((current_ms.saturating_mul(100)) / target_duration_ms).min(99) as u8;
    Some(pct)
}

fn ceil_char_boundary(s: &str, mut index: usize) -> usize {
    if index >= s.len() {
        return s.len();
    }
    while !s.is_char_boundary(index) {
        index += 1;
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ffmpeg_progress_lines() {
        let line = "frame=  60 fps=30 q=24.0 size= 512kB time=00:00:05.00 bitrate=800kbits/s";
        assert_eq!(parse_progress_percent(line, 10_000), Some(50));
        assert_eq!(parse_progress_percent(line, 4_000), Some(99));
        assert_eq!(parse_progress_percent(line, 0), None);
    }
}
