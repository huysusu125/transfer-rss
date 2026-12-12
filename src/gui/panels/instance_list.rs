use eframe::egui;

use crate::gui::state::{GuiState, InstanceRunStatus};

pub fn show(ui: &mut egui::Ui, state: &mut GuiState) {
    ui.heading("DANH SÁCH GIẢ LẬP");
    ui.label(format!("{} instance", state.instances.len()));
    ui.add(
        egui::TextEdit::singleline(&mut state.instance_search).hint_text("Tìm instance..."),
    );
    ui.horizontal(|ui| {
        if ui.button("Chọn tất cả").clicked() {
            set_all(state, true);
        }
        if ui.button("Bỏ chọn").clicked() {
            set_all(state, false);
        }
    });
    ui.separator();

    if state.instances.is_empty() {
        ui.label("Chưa có instance nào. Bấm \"Quét\" để tìm giả lập.");
        return;
    }

    let query = state.instance_search.to_lowercase();
    let rows: Vec<_> = state
        .instances
        .iter()
        .filter(|i| query.is_empty() || i.display_name.to_lowercase().contains(&query))
        .map(|i| (i.id.clone(), i.display_name.clone(), i.running, i.adb_port))
        .collect();

    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        for (id, name, running, port) in rows {
            let status = state.instance_statuses.get(&id).cloned().unwrap_or(InstanceRunStatus::Idle);
            let color = match &status {
                InstanceRunStatus::Running { .. } => egui::Color32::from_rgb(90, 200, 120),
                InstanceRunStatus::Queued => egui::Color32::from_rgb(230, 190, 70),
                InstanceRunStatus::Done { .. } => egui::Color32::from_rgb(90, 160, 230),
                InstanceRunStatus::Error(_) => egui::Color32::from_rgb(230, 90, 90),
                InstanceRunStatus::Idle if running => egui::Color32::LIGHT_GRAY,
                InstanceRunStatus::Idle => egui::Color32::GRAY,
            };
            let cfg = state.instance_configs.entry(id.clone()).or_default();
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.checkbox(&mut cfg.selected, "");
                    ui.colored_label(color, if running { "●" } else { "○" });
                    ui.strong(&name);
                    if let Some(p) = port {
                        ui.weak(format!("(:{p})"));
                    }
                });
                ui.colored_label(color, status.text());
            });
        }
    });
}

fn set_all(state: &mut GuiState, value: bool) {
    let ids: Vec<String> = state.instances.iter().map(|i| i.id.clone()).collect();
    for id in ids {
        state.instance_configs.entry(id).or_default().selected = value;
    }
}
