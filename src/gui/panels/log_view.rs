use eframe::egui;

use crate::gui::state::{GuiState, LogLevel, LogLevelFilter};

pub fn show(ui: &mut egui::Ui, state: &mut GuiState) {
    ui.horizontal(|ui| {
        ui.strong("LOG");
        egui::ComboBox::from_id_salt("log_level")
            .selected_text(state.log_level_filter.label())
            .show_ui(ui, |ui| {
                for f in [
                    LogLevelFilter::All,
                    LogLevelFilter::Info,
                    LogLevelFilter::Warn,
                    LogLevelFilter::Error,
                ] {
                    ui.selectable_value(&mut state.log_level_filter, f, f.label());
                }
            });

        let mut names: Vec<String> = state.instances.iter().map(|i| i.id.clone()).collect();
        names.sort();
        egui::ComboBox::from_id_salt("log_instance")
            .selected_text(state.log_instance_filter.as_deref().unwrap_or("Tất cả instance"))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut state.log_instance_filter, None, "Tất cả instance");
                for n in names {
                    ui.selectable_value(&mut state.log_instance_filter, Some(n.clone()), n);
                }
            });

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Xóa log").clicked() {
                state.logs.clear();
            }
        });
    });
    ui.separator();

    egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
        for e in &state.logs {
            if !state.log_level_filter.matches(e.level) {
                continue;
            }
            if let Some(f) = &state.log_instance_filter
                && e.instance.as_ref() != Some(f)
            {
                continue;
            }
            let color = match e.level {
                LogLevel::Info => egui::Color32::LIGHT_GRAY,
                LogLevel::Warn => egui::Color32::YELLOW,
                LogLevel::Error => egui::Color32::LIGHT_RED,
            };
            let inst = e.instance.as_deref().map(|i| format!(" [{i}]")).unwrap_or_default();
            ui.label(
                egui::RichText::new(format!("[{}]{} {}", e.time.format("%H:%M:%S"), inst, e.message))
                    .monospace()
                    .color(color),
            );
        }
    });
}
