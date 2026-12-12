use eframe::egui;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectedHandle {
    None,
    Start,
    End,
    Playhead,
}

#[derive(Debug, Default)]
pub struct SliderOutput {
    pub seek_to_ms: Option<u64>,
    pub active_thumb_preview: Option<(u64, egui::Pos2, &'static str)>,
}

pub struct RangeSliderState {
    pub duration_ms: u64,
    pub start_ms: u64,
    pub end_ms: u64,
    pub current_ms: u64,
    pub active_drag: SelectedHandle,
    pub selected_handle: SelectedHandle,
}

impl Default for RangeSliderState {
    fn default() -> Self {
        Self {
            duration_ms: 1000,
            start_ms: 0,
            end_ms: 1000,
            current_ms: 0,
            active_drag: SelectedHandle::None,
            selected_handle: SelectedHandle::Playhead,
        }
    }
}

impl RangeSliderState {
    pub fn set_duration(&mut self, duration_ms: u64) {
        let dur = duration_ms.max(1);
        self.duration_ms = dur;
        self.start_ms = 0;
        self.end_ms = dur;
        self.current_ms = 0;
        self.active_drag = SelectedHandle::None;
        self.selected_handle = SelectedHandle::Playhead;
    }

    pub fn set_start_ms(&mut self, pos: u64) {
        let min_gap = 100.min(self.duration_ms);
        let upper = self.end_ms.saturating_sub(min_gap);
        self.start_ms = pos.min(upper);
        self.selected_handle = SelectedHandle::Start;
    }

    pub fn set_end_ms(&mut self, pos: u64) {
        let min_gap = 100.min(self.duration_ms);
        let lower = (self.start_ms + min_gap).min(self.duration_ms);
        self.end_ms = pos.clamp(lower, self.duration_ms);
        self.selected_handle = SelectedHandle::End;
    }

    pub fn set_current_ms(&mut self, pos: u64) {
        self.current_ms = pos.min(self.duration_ms);
    }

    pub fn show(&mut self, ui: &mut egui::Ui, enabled: bool) -> SliderOutput {
        let mut output = SliderOutput::default();

        let desired_size = egui::vec2(ui.available_width(), 44.0);
        let sense = if enabled {
            egui::Sense::click_and_drag()
        } else {
            egui::Sense::hover()
        };
        let (rect, response) = ui.allocate_exact_size(desired_size, sense);

        let pad_x = 16.0_f32;
        let track_left = rect.left() + pad_x;
        let track_right = (rect.right() - pad_x).max(track_left + 1.0);
        let track_w = track_right - track_left;

        let duration_ms = self.duration_ms.max(1);
        let pos_to_x = |ms: u64| -> f32 {
            let frac = (ms as f32 / duration_ms as f32).clamp(0.0, 1.0);
            track_left + frac * track_w
        };
        let x_to_pos = |x: f32| -> u64 {
            let frac = ((x - track_left) / track_w).clamp(0.0, 1.0);
            (frac as f64 * duration_ms as f64).round() as u64
        };

        let left_x = pos_to_x(self.start_ms);
        let right_x = pos_to_x(self.end_ms);
        let play_x = pos_to_x(self.current_ms);

        // Mouse interaction
        if enabled {
            if response.drag_started() || response.clicked() {
                if let Some(pointer) = response.interact_pointer_pos() {
                    let x = pointer.x;
                    if (x - left_x).abs() <= 11.0 {
                        self.active_drag = SelectedHandle::Start;
                        self.selected_handle = SelectedHandle::Start;
                        output.seek_to_ms = Some(self.start_ms);
                    } else if (x - right_x).abs() <= 11.0 {
                        self.active_drag = SelectedHandle::End;
                        self.selected_handle = SelectedHandle::End;
                        output.seek_to_ms = Some(self.end_ms);
                    } else if (x - play_x).abs() <= 11.0 {
                        self.active_drag = SelectedHandle::Playhead;
                        self.selected_handle = SelectedHandle::Playhead;
                    } else {
                        self.active_drag = SelectedHandle::Playhead;
                        self.selected_handle = SelectedHandle::Playhead;
                        let pos = x_to_pos(x);
                        self.current_ms = pos;
                        output.seek_to_ms = Some(pos);
                    }
                }
            }

            if response.dragged() {
                if let Some(pointer) = response.interact_pointer_pos() {
                    let pos = x_to_pos(pointer.x);
                    match self.active_drag {
                        SelectedHandle::Start => {
                            self.set_start_ms(pos);
                            output.seek_to_ms = Some(self.start_ms);
                        }
                        SelectedHandle::End => {
                            self.set_end_ms(pos);
                            output.seek_to_ms = Some(self.end_ms);
                        }
                        SelectedHandle::Playhead => {
                            self.current_ms = pos;
                            output.seek_to_ms = Some(pos);
                        }
                        SelectedHandle::None => {}
                    }
                }
            }

            if response.drag_stopped() {
                self.active_drag = SelectedHandle::None;
            }

            // Keyboard nudging (Left/Right arrow: 33ms, Shift+Arrow: 200ms)
            if !ui.ctx().wants_keyboard_input() {
                let (left_pressed, right_pressed, shift_held) = ui.input(|i| {
                    (
                        i.key_pressed(egui::Key::ArrowLeft),
                        i.key_pressed(egui::Key::ArrowRight),
                        i.modifiers.shift,
                    )
                });
                if left_pressed || right_pressed {
                    let step: i64 = if shift_held { 200 } else { 33 };
                    let delta: i64 = if left_pressed { -step } else { step };
                    match self.selected_handle {
                        SelectedHandle::Start => {
                            let next = (self.start_ms as i64 + delta).max(0) as u64;
                            self.set_start_ms(next);
                            output.seek_to_ms = Some(self.start_ms);
                        }
                        SelectedHandle::End => {
                            let next = (self.end_ms as i64 + delta).max(0) as u64;
                            self.set_end_ms(next);
                            output.seek_to_ms = Some(self.end_ms);
                        }
                        SelectedHandle::Playhead | SelectedHandle::None => {
                            let next = (self.current_ms as i64 + delta)
                                .clamp(0, self.duration_ms as i64)
                                as u64;
                            self.current_ms = next;
                            output.seek_to_ms = Some(next);
                        }
                    }
                }
            }
        }

        // Recompute handle x positions after interaction
        let left_x = pos_to_x(self.start_ms);
        let right_x = pos_to_x(self.end_ms);
        let play_x = pos_to_x(self.current_ms);

        // Emit floating thumbnail preview anchor when dragging In or Out handles
        if enabled {
            match self.active_drag {
                SelectedHandle::Start => {
                    output.active_thumb_preview =
                        Some((self.start_ms, egui::pos2(left_x, rect.top()), "In Cut"));
                }
                SelectedHandle::End => {
                    output.active_thumb_preview =
                        Some((self.end_ms, egui::pos2(right_x, rect.top()), "Out Cut"));
                }
                _ => {}
            }
        }

        // Paint slider
        let painter = ui.painter();
        let center_y = rect.center().y;
        let track_h = 6.0_f32;
        let track_rect = egui::Rect::from_min_max(
            egui::pos2(track_left, center_y - track_h / 2.0),
            egui::pos2(track_right, center_y + track_h / 2.0),
        );
        painter.rect_filled(
            track_rect,
            egui::Rounding::same(3.0),
            egui::Color32::from_rgb(206, 212, 218),
        );

        let sel_rect = egui::Rect::from_min_max(
            egui::pos2(left_x, center_y - track_h / 2.0),
            egui::pos2(right_x.max(left_x + 2.0), center_y + track_h / 2.0),
        );
        painter.rect_filled(
            sel_rect,
            egui::Rounding::same(2.0),
            egui::Color32::from_rgb(13, 110, 253),
        );

        // Green In-Cut Handle
        let in_rect = egui::Rect::from_min_max(
            egui::pos2(left_x - 6.0, rect.top() + 6.0),
            egui::pos2(left_x + 6.0, rect.bottom() - 6.0),
        );
        let in_stroke = if self.selected_handle == SelectedHandle::Start {
            egui::Stroke::new(2.0_f32, egui::Color32::BLACK)
        } else {
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(20, 108, 67))
        };
        painter.rect(
            in_rect,
            egui::Rounding::same(3.0),
            egui::Color32::from_rgb(25, 135, 84),
            in_stroke,
        );

        // Red Out-Cut Handle
        let out_rect = egui::Rect::from_min_max(
            egui::pos2(right_x - 6.0, rect.top() + 6.0),
            egui::pos2(right_x + 6.0, rect.bottom() - 6.0),
        );
        let out_stroke = if self.selected_handle == SelectedHandle::End {
            egui::Stroke::new(2.0_f32, egui::Color32::BLACK)
        } else {
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(176, 42, 55))
        };
        painter.rect(
            out_rect,
            egui::Rounding::same(3.0),
            egui::Color32::from_rgb(220, 53, 69),
            out_stroke,
        );

        // Playhead circle
        let play_stroke = if self.selected_handle == SelectedHandle::Playhead {
            egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(13, 110, 253))
        } else {
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(33, 37, 41))
        };
        painter.circle(
            egui::pos2(play_x, center_y),
            7.0,
            egui::Color32::WHITE,
            play_stroke,
        );

        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_min_gap_safely_on_short_videos() {
        let mut s = RangeSliderState::default();
        s.set_duration(50);
        s.set_start_ms(40);
        assert_eq!(s.start_ms, 0);
        s.set_end_ms(10);
        assert_eq!(s.end_ms, 50);

        s.set_duration(10_000);
        s.set_start_ms(3_000);
        assert_eq!(s.start_ms, 3_000);
        s.set_end_ms(3_050);
        assert_eq!(s.end_ms, 3_100);
    }
}
