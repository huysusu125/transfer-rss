use eframe::egui;

use crate::gui::state::GuiState;
use crate::tasks::transfer_rss::format_thousands;

pub fn show(ui: &mut egui::Ui, state: &GuiState) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.heading("TIẾN ĐỘ & TỔNG KẾT PHIÊN");
        ui.add_space(4.0);

        egui::Grid::new("progress_grid").striped(true).num_columns(6).show(ui, |ui| {
            for h in ["Instance", "Nhân vật", "Chuyến", "Lương / Gỗ / Đá / Vàng", "Tổng", "Trạng thái"] {
                ui.strong(h);
            }
            ui.end_row();
            for r in &state.progress_rows {
                ui.label(&r.instance);
                ui.label(&r.character);
                ui.label(r.trips.to_string());
                ui.label(format!(
                    "{} / {} / {} / {}",
                    format_thousands(r.food),
                    format_thousands(r.wood),
                    format_thousands(r.stone),
                    format_thousands(r.gold),
                ));
                ui.label(format_thousands(r.total()));
                ui.label(&r.status);
                ui.end_row();
            }
        });

        let trips: u32 = state.progress_rows.iter().map(|r| r.trips).sum();
        let total: u64 = state.progress_rows.iter().map(|r| r.total()).sum();
        let total_food: u64 = state.progress_rows.iter().map(|r| r.food).sum();
        let total_wood: u64 = state.progress_rows.iter().map(|r| r.wood).sum();
        let total_stone: u64 = state.progress_rows.iter().map(|r| r.stone).sum();
        let total_gold: u64 = state.progress_rows.iter().map(|r| r.gold).sum();
        ui.separator();
        ui.strong(format!(
            "Tổng: {trips} chuyến · {} RSS (Lương: {} · Gỗ: {} · Đá: {} · Vàng: {})",
            format_thousands(total),
            format_thousands(total_food),
            format_thousands(total_wood),
            format_thousands(total_stone),
            format_thousands(total_gold),
        ));
    });
}
