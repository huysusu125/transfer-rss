use eframe::egui;

use crate::gui::state::{GuiState, LogLevel, parse_coords_input};

pub fn show(ui: &mut egui::Ui, state: &mut GuiState) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.heading("CẤU HÌNH CHUYỂN TÀI NGUYÊN");
        ui.add_space(4.0);

        ui.strong("Tọa độ acc chính");
        ui.horizontal(|ui| {
            ui.label("X:");
            ui.add(egui::DragValue::new(&mut state.target_x).range(0..=2000));
            ui.label("Y:");
            ui.add(egui::DragValue::new(&mut state.target_y).range(0..=2000));
        });
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut state.paste_coords_input)
                    .hint_text("X:696 Y:1021")
                    .desired_width(160.0),
            );
            if ui.button("Áp dụng").clicked() {
                match parse_coords_input(&state.paste_coords_input) {
                    Some((x, y)) => {
                        state.target_x = x;
                        state.target_y = y;
                        state.log(LogLevel::Info, format!("Đặt tọa độ mục tiêu ({x}, {y})"));
                    }
                    None => state.log(LogLevel::Warn, "Tọa độ không hợp lệ (0..2000)"),
                }
            }
        });

        ui.add_space(8.0);
        ui.strong("Tài nguyên & thứ tự (-1 = chuyển hết, 0 = bỏ qua)");
        let n = state.resource_rows.len();
        let mut swap: Option<(usize, usize)> = None;
        for (i, row) in state.resource_rows.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.checkbox(&mut row.enabled, row.resource.label_vi());
                ui.add(egui::DragValue::new(&mut row.max_trips).range(-1..=999));
                ui.weak(match row.max_trips {
                    -1 => "Chuyển hết".to_string(),
                    0 => "Bỏ qua".to_string(),
                    t => format!("{t} chuyến"),
                });
                if ui.add_enabled(i > 0, egui::Button::new("↑")).clicked() {
                    swap = Some((i, i - 1));
                }
                if ui.add_enabled(i + 1 < n, egui::Button::new("↓")).clicked() {
                    swap = Some((i, i + 1));
                }
            });
        }
        if let Some((a, b)) = swap {
            state.resource_rows.swap(a, b);
        }

        ui.add_space(8.0);
        ui.strong("Tùy chọn");
        egui::Grid::new("options_grid").num_columns(2).show(ui, |ui| {
            ui.checkbox(&mut state.options.all_characters, "Chuyển toàn bộ nhân vật");
            ui.checkbox(&mut state.options.recall_armies, "Thu hồi quân đang farm");
            ui.end_row();
            ui.checkbox(&mut state.options.fast_mode, "Chế độ tăng tốc");
            ui.checkbox(&mut state.options.shutdown_after, "Tắt giả lập sau khi xong");
            ui.end_row();
        });
    });
}
