use eframe::egui;

use crate::config::save_settings;
use crate::gui::state::{GuiState, LogLevel};
use crate::utils::constants::{DEFAULT_SETTINGS_PATH, resolve_app_path};

pub fn show(ctx: &egui::Context, state: &mut GuiState) {
    if !state.show_settings {
        return;
    }
    let mut open = true;
    let mut save = false;
    let mut close = false;
    egui::Window::new("Cài đặt").open(&mut open).collapsible(false).resizable(false).show(
        ctx,
        |ui| {
            egui::Grid::new("settings_grid").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                let s = &mut state.settings;
                ui.label("MuMu path:");
                ui.text_edit_singleline(&mut s.mumu_path);
                ui.end_row();
                ui.label("ADB path:");
                ui.text_edit_singleline(&mut s.adb_path);
                ui.end_row();
                ui.label("Độ phân giải:");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut s.resolution.width));
                    ui.label("×");
                    ui.add(egui::DragValue::new(&mut s.resolution.height));
                });
                ui.end_row();
                ui.label("Game package:");
                ui.text_edit_singleline(&mut s.game_package);
                ui.end_row();
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("Lưu cấu hình").clicked() {
                    save = true;
                }
                if ui.button("Đóng").clicked() {
                    close = true;
                }
            });
        },
    );
    if save {
        state.sync_to_settings();
        match save_settings(resolve_app_path(DEFAULT_SETTINGS_PATH), &state.settings) {
            Ok(()) => state.log(LogLevel::Info, "Đã lưu cấu hình"),
            Err(e) => state.log(LogLevel::Error, format!("Lưu cấu hình thất bại: {e}")),
        }
    }
    if close || !open {
        state.show_settings = false;
    }
}
