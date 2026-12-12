use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};

use eframe::egui;

use crate::config::{
    AppSettings, InstanceConfigMap, TargetCoords, save_instances, save_settings,
};
use crate::core::emulator::create_emulator_manager;
use crate::core::engine::{EngineEvent, EngineStartRequest, TransferEngine};
use crate::core::types::InstanceInfo;
use crate::gui::panels::control_bar::ControlAction;
use crate::gui::panels::{
    control_bar, instance_list, log_view, progress_table, settings_modal, transfer_config,
};
use crate::gui::state::{GuiState, InstanceRunStatus, LogLevel};
use crate::utils::constants::{DEFAULT_INSTANCES_PATH, DEFAULT_SETTINGS_PATH, resolve_app_path};

type ScanResult = std::result::Result<(Vec<InstanceInfo>, Option<String>), String>;

pub struct TransferRssApp {
    state: GuiState,
    engine: TransferEngine,
    scan_rx: Option<Receiver<ScanResult>>,
}

impl TransferRssApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        settings: AppSettings,
        instances: InstanceConfigMap,
    ) -> Self {
        configure_fonts_and_style(&cc.egui_ctx);
        let mut app = Self {
            state: GuiState::new(settings, instances),
            engine: TransferEngine::new(),
            scan_rx: None,
        };
        app.start_scan();
        app
    }

    fn start_scan(&mut self) {
        if self.state.is_scanning {
            return;
        }
        self.state.is_scanning = true;
        let settings = self.state.settings.clone();
        let (tx, rx) = mpsc::channel();
        self.scan_rx = Some(rx);
        std::thread::spawn(move || {
            let mgr = create_emulator_manager(&settings);
            let detected_adb = mgr
                .find_adb_path()
                .map(|p| p.to_string_lossy().to_string());
            let res = mgr
                .list_instances()
                .map(|list| (list, detected_adb))
                .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn poll_scan(&mut self) {
        let Some(rx) = &self.scan_rx else {
            return;
        };
        let Ok(res) = rx.try_recv() else {
            return;
        };
        self.state.is_scanning = false;
        self.scan_rx = None;
        match res {
            Ok((list, detected_adb)) => {
                for inst in &list {
                    self.state.instance_configs.entry(inst.id.clone()).or_default();
                    self.state
                        .instance_statuses
                        .entry(inst.id.clone())
                        .or_insert(InstanceRunStatus::Idle);
                }
                let adb_cfg = self.state.settings.adb_path.trim();
                let need_adb = adb_cfg.is_empty()
                    || adb_cfg.eq_ignore_ascii_case("adb")
                    || !Path::new(adb_cfg).exists();
                if need_adb && let Some(adb) = detected_adb {
                    self.state.settings.adb_path = adb;
                }
                self.state.log(
                    LogLevel::Info,
                    format!("Tìm thấy {} instance giả lập", list.len()),
                );
                self.state.instances = list;
            }
            Err(e) => {
                self.state.log(LogLevel::Warn, format!("Quét giả lập: {e}"));
            }
        }
    }

    fn poll_engine(&mut self) {
        for ev in self.engine.drain_events() {
            match ev {
                EngineEvent::Log {
                    level,
                    instance,
                    message,
                } => {
                    if let Some(inst) = instance {
                        self.state.log_for(level, &inst, message);
                    } else {
                        self.state.log(level, message);
                    }
                }
                EngineEvent::InstanceStatus {
                    instance_id,
                    status,
                } => {
                    self.state.instance_statuses.insert(instance_id, status);
                }
                EngineEvent::ProgressUpdate(row) => {
                    if let Some(existing) = self
                        .state
                        .progress_rows
                        .iter_mut()
                        .find(|r| r.instance == row.instance && r.character == row.character)
                    {
                        *existing = row;
                    } else {
                        self.state.progress_rows.push(row);
                    }
                }
                EngineEvent::Finished => {
                    self.state.is_running = false;
                }
            }
        }
    }

    fn handle_start(&mut self) {
        let selected: Vec<InstanceInfo> = self
            .state
            .instances
            .iter()
            .filter(|i| {
                self.state
                    .instance_configs
                    .get(&i.id)
                    .is_some_and(|c| c.selected)
            })
            .cloned()
            .collect();
        if selected.is_empty() {
            self.state.log(
                LogLevel::Warn,
                "Vui lòng chọn ít nhất 1 instance trước khi bắt đầu",
            );
            return;
        }
        if self.state.target_x == 0 && self.state.target_y == 0 {
            self.state.log(
                LogLevel::Warn,
                "Vui lòng nhập tọa độ acc chính hợp lệ (X, Y khác 0)",
            );
            return;
        }
        let has_resource = self
            .state
            .resource_rows
            .iter()
            .any(|r| r.enabled && r.max_trips != 0);
        if !has_resource {
            self.state.log(
                LogLevel::Warn,
                "Vui lòng chọn ít nhất 1 loại tài nguyên có số chuyến != 0",
            );
            return;
        }

        self.state.sync_to_settings();
        if let Err(e) = save_settings(resolve_app_path(DEFAULT_SETTINGS_PATH), &self.state.settings) {
            self.state
                .log(LogLevel::Warn, format!("Lưu settings.json thất bại: {e}"));
        }
        if let Err(e) = save_instances(
            resolve_app_path(DEFAULT_INSTANCES_PATH),
            &self.state.instance_configs,
        ) {
            self.state
                .log(LogLevel::Warn, format!("Lưu instances.json thất bại: {e}"));
        }

        self.state.progress_rows.clear();
        for inst in &selected {
            self.state
                .instance_statuses
                .insert(inst.id.clone(), InstanceRunStatus::Queued);
        }
        self.state.is_running = true;
        self.state.log(
            LogLevel::Info,
            format!(
                "Bắt đầu chuyển RSS cho {} instance -> X:{} Y:{}",
                selected.len(),
                self.state.target_x,
                self.state.target_y
            ),
        );

        let req = EngineStartRequest {
            settings: self.state.settings.clone(),
            instances: selected,
            target: TargetCoords {
                x: self.state.target_x,
                y: self.state.target_y,
            },
            resource_rows: self.state.resource_rows.clone(),
            options: self.state.options.clone(),
        };
        self.engine.start(req);
    }
}

/// Nạp font Windows để hiển thị đầy đủ dấu tiếng Việt.
fn configure_fonts_and_style(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let load = |paths: &[&str]| paths.iter().find_map(|p| std::fs::read(p).ok());

    if let Some(bytes) =
        load(&[r"C:\Windows\Fonts\segoeui.ttf", r"C:\Windows\Fonts\arial.ttf"])
    {
        fonts
            .font_data
            .insert("ui_font".into(), Arc::new(egui::FontData::from_owned(bytes)));
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "ui_font".into());
    }
    if let Some(bytes) = load(&[
        r"C:\Windows\Fonts\consola.ttf",
        r"C:\Windows\Fonts\segoeui.ttf",
    ]) {
        fonts
            .font_data
            .insert("mono_font".into(), Arc::new(egui::FontData::from_owned(bytes)));
        fonts
            .families
            .entry(egui::FontFamily::Monospace)
            .or_default()
            .insert(0, "mono_font".into());
    }
    ctx.set_fonts(fonts);
    ctx.set_visuals(egui::Visuals::dark());
    ctx.global_style_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 4.0);
    });
}

impl eframe::App for TransferRssApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll_scan();
        self.poll_engine();

        egui::Panel::top("control_bar").show(ui, |ui| {
            match control_bar::show(ui, &mut self.state) {
                Some(ControlAction::Scan) => self.start_scan(),
                Some(ControlAction::Start) => self.handle_start(),
                Some(ControlAction::Stop) => {
                    self.engine.stop();
                    self.state.log(LogLevel::Info, "Yêu cầu dừng");
                }
                None => {}
            }
        });
        egui::Panel::bottom("log_view")
            .resizable(true)
            .default_size(170.0)
            .min_size(110.0)
            .show(ui, |ui| {
                log_view::show(ui, &mut self.state);
            });
        egui::Panel::left("instance_list")
            .resizable(true)
            .default_size(310.0)
            .min_size(240.0)
            .show(ui, |ui| {
                instance_list::show(ui, &mut self.state);
            });
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                transfer_config::show(ui, &mut self.state);
                ui.add_space(10.0);
                progress_table::show(ui, &self.state);
            });
        });

        settings_modal::show(ui.ctx(), &mut self.state);

        if self.state.is_running || self.state.is_scanning {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    fn on_exit(&mut self) {
        self.engine.stop();
        self.state.sync_to_settings();
        let _ = save_settings(resolve_app_path(DEFAULT_SETTINGS_PATH), &self.state.settings);
        let _ = save_instances(
            resolve_app_path(DEFAULT_INSTANCES_PATH),
            &self.state.instance_configs,
        );
    }
}

fn load_app_icon() -> Option<egui::IconData> {
    const ICON_PNG: &[u8] =
        include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/icon.png"));
    let img = image::load_from_memory_with_format(ICON_PNG, image::ImageFormat::Png)
        .ok()?
        .to_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

pub fn run_gui(settings: AppSettings, instances: InstanceConfigMap) -> eframe::Result {
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1120.0, 740.0])
        .with_min_inner_size([880.0, 560.0])
        .with_title("Transfer RSS - Rise of Kingdoms");
    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "Transfer RSS",
        options,
        Box::new(|cc| Ok(Box::new(TransferRssApp::new(cc, settings, instances)))),
    )
}
