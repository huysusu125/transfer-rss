use eframe::egui;

use crate::gui::state::GuiState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlAction {
    Scan,
    Start,
    Stop,
}

pub fn show(ui: &mut egui::Ui, state: &mut GuiState) -> Option<ControlAction> {
    let mut action = None;
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.strong("MuMu Player");

        let scan_label = if state.is_scanning {
            "Đang quét..."
        } else {
            "Quét"
        };
        if ui
            .add_enabled(!state.is_scanning && !state.is_running, egui::Button::new(scan_label))
            .clicked()
        {
            action = Some(ControlAction::Scan);
        }
        if ui.button("Cài đặt").clicked() {
            state.show_settings = !state.show_settings;
        }

        ui.separator();
        ui.checkbox(&mut state.options.dry_run, "Dry-run");

        let start = egui::Button::new("▶ Bắt đầu").fill(egui::Color32::from_rgb(35, 120, 60));
        if ui.add_enabled(!state.is_running, start).clicked() {
            action = Some(ControlAction::Start);
        }
        let stop = egui::Button::new("⏹ Dừng").fill(egui::Color32::from_rgb(150, 45, 45));
        if ui.add_enabled(state.is_running, stop).clicked() {
            action = Some(ControlAction::Stop);
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let total = state.instances.len();
            let selected = state
                .instances
                .iter()
                .filter(|i| state.instance_configs.get(&i.id).is_some_and(|c| c.selected))
                .count();
            let (text, color) = if state.is_running {
                ("● Đang chạy", egui::Color32::from_rgb(90, 200, 120))
            } else if state.is_scanning {
                ("● Đang quét", egui::Color32::from_rgb(230, 190, 70))
            } else {
                ("● Sẵn sàng", egui::Color32::LIGHT_GRAY)
            };
            ui.colored_label(color, text);
            ui.label(format!("Đã chọn: {selected}/{total}"));
        });
    });
    ui.add_space(4.0);
    action
}
