use crate::ffmpeg_manager::{self, FFmpegDownloadEvent, FFmpegDownloadHandle, FFmpegPaths};
use crate::preview::{format_ms, PreviewPlayer};
use crate::range_slider::RangeSliderState;
use crate::trim_engine::{self, TrimEvent, TrimHandle, TrimMode};
use crate::updater::{
    self, UpdateCheckResult, UpdateDownloadEvent, UpdateDownloadHandle, UpdateInfo, APP_VERSION,
};

use eframe::egui;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;

#[derive(Debug, Default, Serialize, Deserialize)]
struct AppSettings {
    dark_mode: bool,
}

fn settings_path() -> Option<PathBuf> {
    directories::ProjectDirs::from("com", "MediaTools", "Video Trimmer Pro")
        .map(|dirs| dirs.config_dir().join("settings.json"))
}

fn load_settings() -> AppSettings {
    let Some(path) = settings_path() else {
        return AppSettings::default();
    };
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_settings(settings: &AppSettings) {
    if let Some(path) = settings_path() {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(settings) {
            let _ = std::fs::write(path, json);
        }
    }
}

const VALID_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "ts", "flv", "webm", "wmv", "m4v",
];

enum ActiveModal {
    Message {
        title: String,
        body: String,
    },
    About,
    ConfirmOverwrite {
        output_path: PathBuf,
    },
    FFmpegPrompt,
    FFmpegDownloading {
        status: String,
        received: u64,
        total: u64,
    },
    UpdatePrompt(UpdateInfo),
    UpdateDownloading {
        version: String,
        received: u64,
        total: u64,
    },
}

pub struct VideoTrimmerApp {
    loaded_file: Option<PathBuf>,
    output_path: String,
    mode: TrimMode,
    progress_percent: u8,
    status_text: String,
    dark_mode: bool,

    slider: RangeSliderState,
    preview_player: PreviewPlayer,

    ffmpeg_paths: Option<FFmpegPaths>,
    ffmpeg_download: Option<FFmpegDownloadHandle>,

    trim_handle: Option<TrimHandle>,

    update_check_rx: Option<Receiver<(bool, UpdateCheckResult)>>,
    update_download: Option<UpdateDownloadHandle>,

    modal: Option<ActiveModal>,
    startup_initialized: bool,
}

impl VideoTrimmerApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let settings = load_settings();
        apply_theme(&cc.egui_ctx, settings.dark_mode);

        let ffmpeg_paths = ffmpeg_manager::detect_ffmpeg();
        let (status_text, initial_modal) = match &ffmpeg_paths {
            Some(paths) => (
                format!("FFmpeg detected: {}", paths.ffmpeg.display()),
                None,
            ),
            None => (
                "FFmpeg missing. Trimming is disabled until installed.".to_string(),
                Some(ActiveModal::FFmpegPrompt),
            ),
        };

        Self {
            loaded_file: None,
            output_path: String::new(),
            mode: TrimMode::LosslessStreamCopy,
            progress_percent: 0,
            status_text,
            dark_mode: settings.dark_mode,
            slider: RangeSliderState::default(),
            preview_player: PreviewPlayer::default(),
            ffmpeg_paths,
            ffmpeg_download: None,
            trim_handle: None,
            update_check_rx: None,
            update_download: None,
            modal: initial_modal,
            startup_initialized: false,
        }
    }

    fn is_trimming(&self) -> bool {
        self.trim_handle.is_some()
    }

    fn load_video(&mut self, path: PathBuf, ctx: &egui::Context) {
        if !path.is_file() {
            return;
        }

        self.preview_player.stop();
        self.loaded_file = Some(path.clone());

        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("video");
        let parent = path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_default();
        let suggested = parent.join(format!("{stem}_trimmed.mp4"));
        self.output_path = suggested.to_string_lossy().to_string();

        let fname = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("video");
        self.status_text = format!("Loaded: {fname}");

        if let Some(paths) = &self.ffmpeg_paths {
            self.preview_player
                .load_clip(&paths.ffmpeg, &paths.ffprobe, path, ctx.clone());
        }
    }

    fn open_video_dialog(&mut self, ctx: &egui::Context) {
        if let Some(file) = rfd::FileDialog::new()
            .set_title("Select Video File")
            .add_filter("Video Files", VALID_EXTENSIONS)
            .pick_file()
        {
            self.load_video(file, ctx);
        }
    }

    fn browse_output_dialog(&mut self) {
        let mut dlg = rfd::FileDialog::new()
            .set_title("Select Output File")
            .add_filter("MP4 Video", &["mp4"]);
        if !self.output_path.trim().is_empty() {
            let p = PathBuf::from(self.output_path.trim());
            if let Some(dir) = p.parent() {
                if dir.is_dir() {
                    dlg = dlg.set_directory(dir);
                }
            }
            if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                dlg = dlg.set_file_name(name);
            }
        }

        if let Some(mut path) = dlg.save_file() {
            let has_mp4 = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("mp4"))
                .unwrap_or(false);
            if !has_mp4 {
                let mut s = path.as_os_str().to_os_string();
                s.push(".mp4");
                path = PathBuf::from(s);
            }
            self.output_path = path.to_string_lossy().to_string();
        }
    }

    fn toggle_play_pause(&mut self, ctx: &egui::Context) {
        let Some(paths) = self.ffmpeg_paths.clone() else {
            return;
        };
        if !self.preview_player.has_clip() {
            return;
        }
        if self.preview_player.is_playing() {
            self.preview_player.pause();
        } else {
            let start = if self.slider.current_ms >= self.slider.end_ms {
                self.slider.start_ms
            } else {
                self.slider.current_ms
            };
            self.slider.set_current_ms(start);
            self.preview_player
                .play_from(&paths.ffmpeg, start, self.slider.end_ms, ctx.clone());
        }
    }

    fn try_start_trim(&mut self, ctx: &egui::Context) {
        if self.ffmpeg_paths.is_none() {
            if let Some(paths) = ffmpeg_manager::detect_ffmpeg() {
                self.ffmpeg_paths = Some(paths);
            } else {
                self.modal = Some(ActiveModal::FFmpegPrompt);
                return;
            }
        }

        let Some(input_file) = self.loaded_file.clone() else {
            return;
        };

        let trimmed = self.output_path.trim();
        if trimmed.is_empty() {
            self.modal = Some(ActiveModal::Message {
                title: "Missing Path".to_string(),
                body: "Please specify an output file destination.".to_string(),
            });
            return;
        }

        if self.slider.end_ms <= self.slider.start_ms {
            self.modal = Some(ActiveModal::Message {
                title: "Invalid Selection".to_string(),
                body: "Out-point must be after the In-point.".to_string(),
            });
            return;
        }

        let out_path = PathBuf::from(trimmed);
        let abs_out = std::fs::canonicalize(&out_path).unwrap_or_else(|_| out_path.clone());
        let abs_in = std::fs::canonicalize(&input_file).unwrap_or(input_file);
        if abs_out
            .to_string_lossy()
            .eq_ignore_ascii_case(&abs_in.to_string_lossy())
        {
            self.modal = Some(ActiveModal::Message {
                title: "Invalid Output Path".to_string(),
                body: "Output file cannot be the same as the source video file.".to_string(),
            });
            return;
        }

        if out_path.exists() {
            self.modal = Some(ActiveModal::ConfirmOverwrite {
                output_path: out_path,
            });
            return;
        }

        self.begin_trim(out_path, ctx);
    }

    fn begin_trim(&mut self, output_path: PathBuf, ctx: &egui::Context) {
        let (Some(paths), Some(input_file)) = (self.ffmpeg_paths.clone(), self.loaded_file.clone())
        else {
            return;
        };

        self.preview_player.pause();
        self.progress_percent = 0;

        let handle = trim_engine::start_trim(
            paths.ffmpeg,
            input_file,
            output_path,
            self.slider.start_ms,
            self.slider.end_ms,
            self.mode,
            ctx.clone(),
        );
        self.trim_handle = Some(handle);
    }

    fn poll_background_tasks(&mut self, ctx: &egui::Context) {
        if !self.startup_initialized {
            self.startup_initialized = true;
            self.update_check_rx = Some(updater::check_for_updates(false, ctx.clone()));
        }

        let ffmpeg_ref = self.ffmpeg_paths.as_ref().map(|p| p.ffmpeg.as_path());
        if let Some(duration_ms) = self.preview_player.poll(ffmpeg_ref, ctx) {
            if duration_ms > 0 {
                self.slider.set_duration(duration_ms);
            }
        }
        if self.preview_player.is_playing() {
            self.slider.set_current_ms(self.preview_player.position_ms());
        }

        // Poll trim engine
        let mut trim_done = false;
        if let Some(handle) = &self.trim_handle {
            while let Ok(evt) = handle.rx.try_recv() {
                match evt {
                    TrimEvent::Status(s) => self.status_text = s,
                    TrimEvent::Progress(p) => self.progress_percent = p,
                    TrimEvent::Finished(res) => {
                        trim_done = true;
                        match res {
                            Ok(()) => {
                                self.progress_percent = 100;
                                self.status_text = "Trim completed successfully.".to_string();
                                self.modal = Some(ActiveModal::Message {
                                    title: "Success".to_string(),
                                    body: "Video clip trimmed successfully!".to_string(),
                                });
                            }
                            Err(err) => {
                                self.status_text = format!("Trim failed: {err}");
                                self.modal = Some(ActiveModal::Message {
                                    title: "Error".to_string(),
                                    body: err,
                                });
                            }
                        }
                    }
                }
            }
        }
        if trim_done {
            self.trim_handle = None;
        }

        // Poll FFmpeg download
        let mut ffmpeg_done = false;
        let mut reload_after_ffmpeg: Option<PathBuf> = None;
        if let Some(handle) = &self.ffmpeg_download {
            while let Ok(evt) = handle.rx.try_recv() {
                match evt {
                    FFmpegDownloadEvent::Status(msg) => {
                        if let Some(ActiveModal::FFmpegDownloading { status, .. }) = &mut self.modal
                        {
                            *status = msg;
                        }
                    }
                    FFmpegDownloadEvent::Progress { received, total } => {
                        if let Some(ActiveModal::FFmpegDownloading {
                            received: r,
                            total: t,
                            ..
                        }) = &mut self.modal
                        {
                            *r = received;
                            *t = total;
                        }
                    }
                    FFmpegDownloadEvent::Finished(res) => {
                        ffmpeg_done = true;
                        match res {
                            Ok(paths) => {
                                self.status_text =
                                    format!("FFmpeg detected: {}", paths.ffmpeg.display());
                                reload_after_ffmpeg = self.loaded_file.clone();
                                self.ffmpeg_paths = Some(paths);
                                self.modal = Some(ActiveModal::Message {
                                    title: "Success".to_string(),
                                    body: "FFmpeg configured successfully.".to_string(),
                                });
                            }
                            Err(err) => {
                                self.status_text = "Error: FFmpeg configuration failed.".to_string();
                                self.modal = Some(ActiveModal::Message {
                                    title: "Setup Failed".to_string(),
                                    body: format!("Could not configure FFmpeg:\n{err}"),
                                });
                            }
                        }
                    }
                }
            }
        }
        if ffmpeg_done {
            self.ffmpeg_download = None;
        }
        if let Some(file) = reload_after_ffmpeg {
            self.load_video(file, ctx);
        }

        // Poll update check
        let mut check_done = false;
        if let Some(rx) = &self.update_check_rx {
            if let Ok((manual, res)) = rx.try_recv() {
                check_done = true;
                match res {
                    UpdateCheckResult::Available(info) => {
                        if self.modal.is_none() || manual {
                            self.modal = Some(ActiveModal::UpdatePrompt(info));
                        }
                    }
                    UpdateCheckResult::UpToDate(ver) => {
                        if manual {
                            self.modal = Some(ActiveModal::Message {
                                title: "Up to Date".to_string(),
                                body: format!("You are running the latest version (v{ver})."),
                            });
                        }
                    }
                    UpdateCheckResult::Failed(err) => {
                        if manual {
                            self.modal = Some(ActiveModal::Message {
                                title: "Update Check".to_string(),
                                body: format!("Unable to check for updates:\n{err}"),
                            });
                        }
                    }
                }
            }
        }
        if check_done {
            self.update_check_rx = None;
        }

        // Poll update download
        let mut update_done = false;
        if let Some(handle) = &self.update_download {
            while let Ok(evt) = handle.rx.try_recv() {
                match evt {
                    UpdateDownloadEvent::Progress { received, total } => {
                        if let Some(ActiveModal::UpdateDownloading {
                            received: r,
                            total: t,
                            ..
                        }) = &mut self.modal
                        {
                            *r = received;
                            *t = total;
                        }
                    }
                    UpdateDownloadEvent::Finished(res) => {
                        update_done = true;
                        match res {
                            Ok(installer_path) => {
                                self.modal = None;
                                if let Err(e) = updater::launch_installer_and_exit(&installer_path) {
                                    self.modal = Some(ActiveModal::Message {
                                        title: "Update Error".to_string(),
                                        body: e,
                                    });
                                }
                            }
                            Err(err) => {
                                self.modal = Some(ActiveModal::Message {
                                    title: "Update Error".to_string(),
                                    body: err,
                                });
                            }
                        }
                    }
                }
            }
        }
        if update_done {
            self.update_download = None;
        }
    }

    fn handle_file_drops_and_shortcuts(&mut self, ctx: &egui::Context) {
        if self.is_trimming() {
            return;
        }

        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if let Some(first) = dropped.into_iter().find(|p| p.is_file()) {
            self.load_video(first, ctx);
        }

        if self.modal.is_none() && self.loaded_file.is_some() && !ctx.wants_keyboard_input() {
            let (space, open_bracket, close_bracket) = ctx.input(|i| {
                (
                    i.key_pressed(egui::Key::Space),
                    i.key_pressed(egui::Key::OpenBracket),
                    i.key_pressed(egui::Key::CloseBracket),
                )
            });

            if space {
                self.toggle_play_pause(ctx);
            }
            if open_bracket {
                self.slider.set_start_ms(self.slider.current_ms);
            }
            if close_bracket {
                self.slider.set_end_ms(self.slider.current_ms);
            }
        }
    }

    fn render_menu_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("menu_bar").show(ctx, |ui| {
            egui::menu::bar(ui, |ui| {
                ui.menu_button("File", |ui| {
                    if ui
                        .add_enabled(!self.is_trimming(), egui::Button::new("Open Video File..."))
                        .clicked()
                    {
                        ui.close_menu();
                        self.open_video_dialog(ctx);
                    }
                    ui.separator();
                    if ui.button("Exit").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });

                ui.menu_button("View", |ui| {
                    let label = if self.dark_mode {
                        "Switch to Light Theme"
                    } else {
                        "Switch to Dark Theme"
                    };
                    if ui.button(label).clicked() {
                        self.dark_mode = !self.dark_mode;
                        apply_theme(ctx, self.dark_mode);
                        save_settings(&AppSettings {
                            dark_mode: self.dark_mode,
                        });
                        ui.close_menu();
                    }
                });

                ui.menu_button("Help", |ui| {
                    if ui.button("Check for Updates...").clicked() {
                        ui.close_menu();
                        self.update_check_rx = Some(updater::check_for_updates(true, ctx.clone()));
                    }
                    ui.separator();
                    if ui.button("About Video Trimmer Pro").clicked() {
                        ui.close_menu();
                        self.modal = Some(ActiveModal::About);
                    }
                });
            });
        });
    }

    fn render_thumbnail_tooltip(
        &self,
        ctx: &egui::Context,
        pos_ms: u64,
        anchor: egui::Pos2,
        label: &str,
    ) {
        let popup_w = 172.0_f32;
        let popup_h = 122.0_f32;
        let screen = ctx.screen_rect();
        let x = (anchor.x - popup_w / 2.0).clamp(screen.left() + 8.0, screen.right() - popup_w - 8.0);
        let y = (anchor.y - popup_h - 8.0).max(screen.top() + 8.0);

        egui::Area::new(egui::Id::new("thumb_preview_tooltip"))
            .order(egui::Order::Tooltip)
            .fixed_pos(egui::pos2(x, y))
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(egui::Color32::from_rgba_unmultiplied(33, 37, 41, 235))
                    .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(73, 80, 87)))
                    .rounding(egui::Rounding::same(6.0))
                    .inner_margin(egui::Margin::same(6.0))
                    .show(ui, |ui| {
                        ui.set_width(160.0);
                        let (img_rect, _) =
                            ui.allocate_exact_size(egui::vec2(160.0, 90.0), egui::Sense::hover());
                        ui.painter().rect_filled(
                            img_rect,
                            egui::Rounding::same(4.0),
                            egui::Color32::BLACK,
                        );
                        if let Some(tex) = self.preview_player.thumb_texture() {
                            ui.painter().image(
                                tex.id(),
                                img_rect,
                                egui::Rect::from_min_max(
                                    egui::pos2(0.0, 0.0),
                                    egui::pos2(1.0, 1.0),
                                ),
                                egui::Color32::WHITE,
                            );
                        }
                        ui.add_space(4.0);
                        ui.vertical_centered(|ui| {
                            ui.label(
                                egui::RichText::new(format!("{label}: {}", format_ms(pos_ms)))
                                    .color(egui::Color32::WHITE)
                                    .strong()
                                    .size(11.0),
                            );
                        });
                    });
            });
    }

    fn render_modals(&mut self, ctx: &egui::Context) {
        let mut close_modal = false;
        let mut start_ffmpeg_dl = false;
        let mut cancel_ffmpeg_dl = false;
        let mut overwrite_target: Option<PathBuf> = None;
        let mut start_update_dl: Option<UpdateInfo> = None;
        let mut cancel_update_dl = false;

        if let Some(modal) = &self.modal {
            let screen = ctx.screen_rect();
            egui::Area::new(egui::Id::new("modal_backdrop"))
                .order(egui::Order::Middle)
                .fixed_pos(screen.min)
                .show(ctx, |ui| {
                    ui.allocate_response(screen.size(), egui::Sense::click());
                    ui.painter()
                        .rect_filled(screen, 0.0, egui::Color32::from_black_alpha(110));
                });

            match modal {
                ActiveModal::Message { title, body } => {
                    egui::Window::new(title)
                        .collapsible(false)
                        .resizable(false)
                        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                        .order(egui::Order::Foreground)
                        .show(ctx, |ui| {
                            ui.set_min_width(340.0);
                            ui.set_max_width(480.0);
                            ui.label(body);
                            ui.add_space(12.0);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("OK").clicked() {
                                    close_modal = true;
                                }
                            });
                        });
                }
                ActiveModal::About => {
                    egui::Window::new("About Video Trimmer Pro")
                        .collapsible(false)
                        .resizable(false)
                        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                        .order(egui::Order::Foreground)
                        .show(ctx, |ui| {
                            ui.set_min_width(360.0);
                            ui.heading(format!("Video Trimmer Pro v{APP_VERSION}"));
                            ui.add_space(4.0);
                            ui.label("Built in native Rust with egui & FFmpeg.");
                            ui.add_space(6.0);
                            ui.label(
                                "Fast lossless and frame-accurate video trimming utility with \
                                 visual dual-handle timeline and live thumbnail scrubbing.",
                            );
                            ui.add_space(6.0);
                            ui.hyperlink_to(
                                "github.com/ripsnortntear/VideoTrimmerPro",
                                "https://github.com/ripsnortntear/VideoTrimmerPro",
                            );
                            ui.add_space(12.0);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("Close").clicked() {
                                    close_modal = true;
                                }
                            });
                        });
                }
                ActiveModal::ConfirmOverwrite { output_path } => {
                    egui::Window::new("Overwrite File?")
                        .collapsible(false)
                        .resizable(false)
                        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                        .order(egui::Order::Foreground)
                        .show(ctx, |ui| {
                            ui.set_min_width(360.0);
                            ui.label(format!(
                                "The output file already exists:\n{}\n\nOverwrite it?",
                                output_path.display()
                            ));
                            ui.add_space(12.0);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("No").clicked() {
                                    close_modal = true;
                                }
                                if ui.button("Yes, Overwrite").clicked() {
                                    overwrite_target = Some(output_path.clone());
                                    close_modal = true;
                                }
                            });
                        });
                }
                ActiveModal::FFmpegPrompt => {
                    egui::Window::new("FFmpeg Required")
                        .collapsible(false)
                        .resizable(false)
                        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                        .order(egui::Order::Foreground)
                        .show(ctx, |ui| {
                            ui.set_min_width(380.0);
                            ui.label(
                                "FFmpeg was not detected on your system.\n\n\
                                 Would you like Video Trimmer Pro to automatically download and \
                                 configure FFmpeg now?",
                            );
                            ui.add_space(12.0);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("Not Now").clicked() {
                                    close_modal = true;
                                }
                                if ui.button("Download FFmpeg").clicked() {
                                    start_ffmpeg_dl = true;
                                }
                            });
                        });
                }
                ActiveModal::FFmpegDownloading {
                    status,
                    received,
                    total,
                } => {
                    egui::Window::new("Setting Up FFmpeg")
                        .collapsible(false)
                        .resizable(false)
                        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                        .order(egui::Order::Foreground)
                        .show(ctx, |ui| {
                            ui.set_min_width(380.0);
                            ui.label(status);
                            ui.add_space(6.0);
                            if *total > 0 {
                                let frac = (*received as f32 / *total as f32).clamp(0.0, 1.0);
                                let mb_r = *received as f64 / (1024.0 * 1024.0);
                                let mb_t = *total as f64 / (1024.0 * 1024.0);
                                ui.add(egui::ProgressBar::new(frac).text(format!(
                                    "{mb_r:.1} MB / {mb_t:.1} MB ({:.0}%)",
                                    frac * 100.0
                                )));
                            } else {
                                ui.add(egui::ProgressBar::new(0.0).animate(true));
                            }
                            ui.add_space(10.0);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("Cancel").clicked() {
                                    cancel_ffmpeg_dl = true;
                                }
                            });
                        });
                }
                ActiveModal::UpdatePrompt(info) => {
                    egui::Window::new("Update Available")
                        .collapsible(false)
                        .resizable(false)
                        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                        .order(egui::Order::Foreground)
                        .show(ctx, |ui| {
                            ui.set_min_width(400.0);
                            ui.set_max_width(500.0);
                            ui.label(
                                egui::RichText::new(format!(
                                    "A new version ({}) of Video Trimmer Pro is available!",
                                    info.version
                                ))
                                .strong(),
                            );
                            ui.add_space(6.0);
                            egui::ScrollArea::vertical()
                                .max_height(180.0)
                                .show(ui, |ui| {
                                    let notes = if info.release_notes.trim().is_empty() {
                                        "Bug fixes and improvements."
                                    } else {
                                        &info.release_notes
                                    };
                                    ui.label(notes);
                                });
                            ui.add_space(12.0);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("Later").clicked() {
                                    close_modal = true;
                                }
                                if ui.button("Download & Install").clicked() {
                                    start_update_dl = Some(info.clone());
                                }
                            });
                        });
                }
                ActiveModal::UpdateDownloading {
                    version,
                    received,
                    total,
                } => {
                    egui::Window::new(format!("Downloading Update ({version})"))
                        .collapsible(false)
                        .resizable(false)
                        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                        .order(egui::Order::Foreground)
                        .show(ctx, |ui| {
                            ui.set_min_width(380.0);
                            if *total > 0 {
                                let frac = (*received as f32 / *total as f32).clamp(0.0, 1.0);
                                let mb_r = *received as f64 / (1024.0 * 1024.0);
                                let mb_t = *total as f64 / (1024.0 * 1024.0);
                                ui.label(format!(
                                    "Downloading update: {mb_r:.1} MB / {mb_t:.1} MB ({:.0}%)",
                                    frac * 100.0
                                ));
                                ui.add_space(6.0);
                                ui.add(egui::ProgressBar::new(frac).show_percentage());
                            } else {
                                let mb_r = *received as f64 / (1024.0 * 1024.0);
                                ui.label(if *received > 0 {
                                    format!("Downloaded {mb_r:.1} MB...")
                                } else {
                                    "Connecting to server...".to_string()
                                });
                                ui.add_space(6.0);
                                ui.add(egui::ProgressBar::new(0.0).animate(true));
                            }
                            ui.add_space(10.0);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("Cancel").clicked() {
                                    cancel_update_dl = true;
                                }
                            });
                        });
                }
            }
        }

        if close_modal {
            self.modal = None;
        }
        if let Some(target) = overwrite_target {
            self.begin_trim(target, ctx);
        }
        if start_ffmpeg_dl {
            self.ffmpeg_download = Some(ffmpeg_manager::start_ffmpeg_download(ctx.clone()));
            self.modal = Some(ActiveModal::FFmpegDownloading {
                status: "Connecting to FFmpeg build repository...".to_string(),
                received: 0,
                total: 0,
            });
        }
        if cancel_ffmpeg_dl {
            if let Some(handle) = &self.ffmpeg_download {
                handle.cancel();
            }
        }
        if let Some(info) = start_update_dl {
            let suggested = if info.asset_name.is_empty() {
                format!("VideoTrimmerPro_Setup_{}.exe", info.version)
            } else {
                info.asset_name
            };
            self.update_download = Some(updater::start_update_download(
                info.download_url,
                suggested,
                ctx.clone(),
            ));
            self.modal = Some(ActiveModal::UpdateDownloading {
                version: info.version,
                received: 0,
                total: 0,
            });
        }
        if cancel_update_dl {
            if let Some(handle) = &self.update_download {
                handle.cancel();
            }
        }
    }
}

impl eframe::App for VideoTrimmerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_background_tasks(ctx);
        self.handle_file_drops_and_shortcuts(ctx);

        self.render_menu_bar(ctx);

        let trimming = self.is_trimming();
        let has_video = self.loaded_file.is_some();

        let mut thumb_tooltip: Option<(u64, egui::Pos2, &'static str)> = None;

        egui::CentralPanel::default()
            .frame(
                egui::Frame::central_panel(&ctx.style()).inner_margin(egui::Margin::same(16.0)),
            )
            .show(ctx, |ui| {
                // Top row: Open button + metadata badge
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!trimming, egui::Button::new("Open Video File..."))
                        .clicked()
                    {
                        self.open_video_dialog(ctx);
                    }

                    if let Some(path) = &self.loaded_file {
                        let name = path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("video");
                        ui.label(egui::RichText::new(name).strong());
                    }

                    let meta = self.preview_player.metadata().summary();
                    if !meta.is_empty() {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(egui::RichText::new(meta).small().weak());
                        });
                    }
                });

                ui.add_space(8.0);

                // Video preview viewport
                let reserved_bottom = 195.0;
                let viewport_h = (ui.available_height() - reserved_bottom).max(240.0);
                let viewport_w = ui.available_width();

                egui::Frame::none()
                    .fill(egui::Color32::BLACK)
                    .rounding(egui::Rounding::same(4.0))
                    .show(ui, |ui| {
                        let (rect, _) = ui.allocate_exact_size(
                            egui::vec2(viewport_w, viewport_h),
                            egui::Sense::hover(),
                        );

                        if let Some(tex) = self.preview_player.texture() {
                            let tex_size = tex.size_vec2();
                            if tex_size.x > 0.0 && tex_size.y > 0.0 {
                                let scale =
                                    (rect.width() / tex_size.x).min(rect.height() / tex_size.y);
                                let draw_size = tex_size * scale;
                                let draw_rect =
                                    egui::Rect::from_center_size(rect.center(), draw_size);
                                ui.painter().image(
                                    tex.id(),
                                    draw_rect,
                                    egui::Rect::from_min_max(
                                        egui::pos2(0.0, 0.0),
                                        egui::pos2(1.0, 1.0),
                                    ),
                                    egui::Color32::WHITE,
                                );
                            }
                        } else {
                            let msg = if has_video {
                                "Loading preview..."
                            } else {
                                "Drop a video file here or click \"Open Video File...\""
                            };
                            ui.painter().text(
                                rect.center(),
                                egui::Align2::CENTER_CENTER,
                                msg,
                                egui::FontId::proportional(15.0),
                                egui::Color32::from_gray(165),
                            );
                        }
                    });

                ui.add_space(6.0);

                // Dual-handle range slider
                let slider_out = self.slider.show(ui, has_video && !trimming);
                if let Some(seek_ms) = slider_out.seek_to_ms {
                    if let Some(paths) = &self.ffmpeg_paths {
                        self.preview_player.seek(
                            &paths.ffmpeg,
                            seek_ms,
                            self.slider.end_ms,
                            ctx.clone(),
                        );
                    }
                }
                if let Some((pos_ms, anchor, label)) = slider_out.active_thumb_preview {
                    if let Some(paths) = &self.ffmpeg_paths {
                        self.preview_player
                            .request_thumbnail(&paths.ffmpeg, pos_ms, ctx.clone());
                    }
                    thumb_tooltip = Some((pos_ms, anchor, label));
                }

                ui.add_space(4.0);

                // Playback & In/Out controls
                ui.horizontal(|ui| {
                    let play_label = if self.preview_player.is_playing() {
                        "Pause"
                    } else {
                        "Play"
                    };
                    if ui
                        .add_enabled(
                            has_video && !trimming && self.ffmpeg_paths.is_some(),
                            egui::Button::new(play_label).min_size(egui::vec2(60.0, 26.0)),
                        )
                        .clicked()
                    {
                        self.toggle_play_pause(ctx);
                    }

                    if ui
                        .add_enabled(has_video && !trimming, egui::Button::new("Set In-Point ["))
                        .clicked()
                    {
                        self.slider.set_start_ms(self.slider.current_ms);
                    }

                    if ui
                        .add_enabled(has_video && !trimming, egui::Button::new("Set Out-Point ]"))
                        .clicked()
                    {
                        self.slider.set_end_ms(self.slider.current_ms);
                    }

                    ui.add_space(8.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "In: {} | Out: {}",
                            format_ms(self.slider.start_ms),
                            format_ms(self.slider.end_ms)
                        ))
                        .strong()
                        .monospace(),
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let sel_ms = self.slider.end_ms.saturating_sub(self.slider.start_ms);
                        ui.label(
                            egui::RichText::new(format!("Selection: {}", format_ms(sel_ms)))
                                .strong()
                                .monospace()
                                .color(egui::Color32::from_rgb(13, 110, 253)),
                        );
                    });
                });

                ui.add_space(8.0);

                // Output File row
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Output File:").strong());
                    let edit_w = (ui.available_width() - 95.0).max(160.0);
                    ui.add_enabled(
                        !trimming,
                        egui::TextEdit::singleline(&mut self.output_path)
                            .desired_width(edit_w)
                            .hint_text("Select output file path (*.mp4)..."),
                    );
                    if ui
                        .add_enabled(!trimming, egui::Button::new("Browse..."))
                        .clicked()
                    {
                        self.browse_output_dialog();
                    }
                });

                ui.add_space(8.0);

                // Cut Mode + Progress + Export Trim + Cancel
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Cut Mode:").strong());
                    ui.add_enabled_ui(!trimming, |ui| {
                        egui::ComboBox::from_id_salt("trim_mode_combo")
                            .selected_text(self.mode.label())
                            .width(275.0)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut self.mode,
                                    TrimMode::LosslessStreamCopy,
                                    TrimMode::LosslessStreamCopy.label(),
                                );
                                ui.selectable_value(
                                    &mut self.mode,
                                    TrimMode::AccurateTranscode,
                                    TrimMode::AccurateTranscode.label(),
                                );
                            });
                    });

                    let bar_w = (ui.available_width() - 205.0).max(100.0);
                    ui.add(
                        egui::ProgressBar::new(self.progress_percent as f32 / 100.0)
                            .desired_width(bar_w)
                            .show_percentage(),
                    );

                    let export_btn = egui::Button::new(
                        egui::RichText::new("Export Trim")
                            .strong()
                            .color(egui::Color32::WHITE),
                    )
                    .fill(egui::Color32::from_rgb(0, 120, 212))
                    .min_size(egui::vec2(105.0, 28.0));

                    let can_trim = has_video && !trimming && self.ffmpeg_paths.is_some();
                    if ui.add_enabled(can_trim, export_btn).clicked() {
                        self.try_start_trim(ctx);
                    }

                    if ui
                        .add_enabled(
                            trimming,
                            egui::Button::new("Cancel").min_size(egui::vec2(72.0, 28.0)),
                        )
                        .clicked()
                    {
                        if let Some(handle) = &self.trim_handle {
                            self.status_text = "Aborting trim...".to_string();
                            handle.cancel();
                        }
                    }
                });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(&self.status_text).small().weak());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(
                                "Shortcuts: Space (Play/Pause) • [ / ] (In/Out) • ← / → (Nudge, Shift = 200ms)",
                            )
                            .small()
                            .weak(),
                        );
                    });
                });
            });

        if let Some((pos_ms, anchor, label)) = thumb_tooltip {
            self.render_thumbnail_tooltip(ctx, pos_ms, anchor, label);
        }

        // Visual feedback when dragging a video over the window
        if !ctx.input(|i| i.raw.hovered_files.is_empty()) && !trimming {
            let screen = ctx.screen_rect();
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("drop_overlay"),
            ));
            painter.rect_filled(
                screen,
                0.0,
                egui::Color32::from_rgba_unmultiplied(13, 110, 253, 45),
            );
            painter.rect_stroke(
                screen.shrink(8.0),
                8.0,
                egui::Stroke::new(3.0_f32, egui::Color32::from_rgb(13, 110, 253)),
            );
            painter.text(
                screen.center(),
                egui::Align2::CENTER_CENTER,
                "Drop video file to open",
                egui::FontId::proportional(20.0),
                egui::Color32::WHITE,
            );
        }

        self.render_modals(ctx);
    }
}

fn apply_theme(ctx: &egui::Context, dark: bool) {
    let mut visuals = if dark {
        egui::Visuals::dark()
    } else {
        let mut v = egui::Visuals::light();
        v.panel_fill = egui::Color32::from_rgb(248, 249, 250);
        v.window_fill = egui::Color32::WHITE;
        v.extreme_bg_color = egui::Color32::WHITE;
        v.selection.bg_fill = egui::Color32::from_rgb(13, 110, 253);
        v.selection.stroke = egui::Stroke::new(1.0_f32, egui::Color32::WHITE);
        v
    };
    visuals.widgets.active.rounding = egui::Rounding::same(4.0);
    visuals.widgets.hovered.rounding = egui::Rounding::same(4.0);
    visuals.widgets.inactive.rounding = egui::Rounding::same(4.0);
    ctx.set_visuals(visuals);
}
