//! Engine điều phối worker qua nhiều giả lập và gửi sự kiện thời gian thực về GUI.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use chrono::Local;
use serde::Serialize;

use crate::config::{AppSettings, TargetCoords};
use crate::core::adb::{AdbController, CliAdbController};
use crate::core::character_switcher::CharacterSwitcher;
use crate::core::emulator::{EmulatorManager, create_emulator_manager};
use crate::core::error::{CoreError, Result};
use crate::core::input::{AdbInputBackend, InputSimulator};
use crate::core::state_machine::GameStateMachine;
use crate::core::types::{GameState, InstanceInfo, ResourceType};
use crate::core::vision::{ImageProcVisionEngine, OcrEngine, VisionEngine, WinOcrEngine};
use crate::gui::state::{InstanceRunStatus, LogLevel, ProgressRow, ResourceRow, TransferOptions};
use crate::tasks::transfer_rss::{
    SessionTotals, TransferConfig, TransferResult, TransferRssTask, format_thousands,
};
use crate::tasks::{Task, TaskContext};
use crate::utils::constants::{
    DEFAULT_EMULATOR_AD_CLEANUP_WAIT_SECS, DEFAULT_EMULATOR_BOOT_TIMEOUT_SECS,
    DEFAULT_GAME_LOAD_WAIT_SECS, DEFAULT_MIN_TRANSFER_BATCH, MUMU_AD_CLOSE_OFFSET_X,
    MUMU_AD_CLOSE_OFFSET_Y, MUMU_AD_CLOSE_TEMPLATE, ROK_PACKAGES, STATE_DIR, TEMPLATES_DIR,
    resolve_app_path,
};

#[derive(Debug, Clone)]
pub struct EngineStartRequest {
    pub settings: AppSettings,
    pub instances: Vec<InstanceInfo>,
    pub target: TargetCoords,
    pub resource_rows: Vec<ResourceRow>,
    pub options: TransferOptions,
}

#[derive(Debug, Clone)]
pub enum EngineEvent {
    Log {
        level: LogLevel,
        instance: Option<String>,
        message: String,
    },
    InstanceStatus {
        instance_id: String,
        status: InstanceRunStatus,
    },
    ProgressUpdate(ProgressRow),
    Finished,
}

#[derive(Debug, Serialize)]
struct SessionCharacterSummary {
    character: String,
    trips_sent: u32,
    total_transferred: u64,
    stop_reason: String,
    food: u64,
    wood: u64,
    stone: u64,
    gold: u64,
}

#[derive(Debug, Serialize)]
struct SessionInstanceSummary {
    instance_id: String,
    instance_name: String,
    total_trips: u32,
    total_transferred: u64,
    characters: Vec<SessionCharacterSummary>,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct SessionReport {
    finished_at: String,
    target_x: u32,
    target_y: u32,
    dry_run: bool,
    instances: Vec<SessionInstanceSummary>,
}

pub struct TransferEngine {
    stop: Arc<AtomicBool>,
    tx: Sender<EngineEvent>,
    rx: Receiver<EngineEvent>,
    handle: Option<JoinHandle<()>>,
}

impl Default for TransferEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for TransferEngine {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl TransferEngine {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            stop: Arc::new(AtomicBool::new(false)),
            tx,
            rx,
            handle: None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.handle.as_ref().is_some_and(|h| !h.is_finished())
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    pub fn drain_events(&self) -> Vec<EngineEvent> {
        self.rx.try_iter().collect()
    }

    pub fn start(&mut self, req: EngineStartRequest) {
        if self.is_running() {
            return;
        }
        self.stop.store(false, Ordering::SeqCst);
        let stop = Arc::clone(&self.stop);
        let tx = self.tx.clone();

        self.handle = Some(std::thread::spawn(move || {
            Self::run_orchestrator(req, stop, tx);
        }));
    }

    fn emit_log(tx: &Sender<EngineEvent>, level: LogLevel, instance: Option<&str>, msg: impl Into<String>) {
        let _ = tx.send(EngineEvent::Log {
            level,
            instance: instance.map(str::to_string),
            message: msg.into(),
        });
    }

    fn resolve_adb_path(settings: &AppSettings, emulator: &dyn EmulatorManager) -> PathBuf {
        let cfg = settings.adb_path.trim();
        if !cfg.is_empty() && !cfg.eq_ignore_ascii_case("adb") && Path::new(cfg).exists() {
            return PathBuf::from(cfg);
        }
        if let Some(detected) = emulator.find_adb_path() {
            return detected;
        }
        if cfg.is_empty() {
            PathBuf::from("adb")
        } else {
            PathBuf::from(cfg)
        }
    }

    fn wait_interruptible(stop: &AtomicBool, total_ms: u64) -> Result<()> {
        let deadline = Instant::now() + Duration::from_millis(total_ms);
        loop {
            if stop.load(Ordering::SeqCst) {
                return Err(CoreError::Cancelled);
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(());
            }
            std::thread::sleep((deadline - now).min(Duration::from_millis(100)));
        }
    }

    fn run_orchestrator(
        req: EngineStartRequest,
        stop: Arc<AtomicBool>,
        tx: Sender<EngineEvent>,
    ) {
        let templates_override = resolve_app_path(TEMPLATES_DIR);
        let vision: Arc<dyn VisionEngine> =
            match ImageProcVisionEngine::new_with_embedded(Some(&templates_override)) {
                Ok(v) => Arc::new(v),
                Err(e) => {
                    Self::emit_log(&tx, LogLevel::Error, None, format!("Không thể tải template: {e}"));
                    let _ = tx.send(EngineEvent::Finished);
                    return;
                }
            };
        let ocr: Arc<dyn OcrEngine> = Arc::new(WinOcrEngine::new());
        let emulator: Arc<dyn EmulatorManager> = Arc::from(create_emulator_manager(&req.settings));
        let adb_path = Self::resolve_adb_path(&req.settings, emulator.as_ref());
        let adb: Arc<dyn AdbController> = Arc::new(CliAdbController::new(&adb_path));

        Self::emit_log(
            &tx,
            LogLevel::Info,
            None,
            format!("Khởi chạy engine (ADB: {}, {} instance)", adb_path.display(), req.instances.len()),
        );

        let queue = Arc::new(Mutex::new(VecDeque::from(req.instances.clone())));
        let summaries = Arc::new(Mutex::new(Vec::<SessionInstanceSummary>::new()));
        let worker_count = (req.options.max_parallel as usize)
            .clamp(1, 8)
            .min(req.instances.len().max(1));

        let mut workers = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            let queue = Arc::clone(&queue);
            let summaries = Arc::clone(&summaries);
            let req = req.clone();
            let stop = Arc::clone(&stop);
            let tx = tx.clone();
            let vision = Arc::clone(&vision);
            let ocr = Arc::clone(&ocr);
            let emulator = Arc::clone(&emulator);
            let adb = Arc::clone(&adb);

            workers.push(std::thread::spawn(move || {
                loop {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let inst = {
                        let mut guard = queue.lock().unwrap();
                        guard.pop_front()
                    };
                    let Some(inst) = inst else {
                        break;
                    };

                    let summary = Self::process_instance(
                        &inst,
                        &req,
                        &stop,
                        &tx,
                        emulator.as_ref(),
                        &adb,
                        &vision,
                        &ocr,
                    );
                    summaries.lock().unwrap().push(summary);
                }
            }));
        }

        for w in workers {
            let _ = w.join();
        }

        let report = SessionReport {
            finished_at: Local::now().to_rfc3339(),
            target_x: req.target.x,
            target_y: req.target.y,
            dry_run: req.options.dry_run,
            instances: summaries.lock().unwrap().drain(..).collect(),
        };
        let state_dir = resolve_app_path(STATE_DIR);
        let _ = std::fs::create_dir_all(&state_dir);
        if let Ok(json) = serde_json::to_string_pretty(&report) {
            let _ = std::fs::write(state_dir.join("last_session.json"), json);
        }

        Self::emit_log(&tx, LogLevel::Info, None, "Hoàn tất phiên chuyển tài nguyên");
        let _ = tx.send(EngineEvent::Finished);
    }

    #[allow(clippy::too_many_arguments)]
    fn process_instance(
        inst: &InstanceInfo,
        req: &EngineStartRequest,
        stop: &Arc<AtomicBool>,
        tx: &Sender<EngineEvent>,
        emulator: &dyn EmulatorManager,
        adb: &Arc<dyn AdbController>,
        vision: &Arc<dyn VisionEngine>,
        ocr: &Arc<dyn OcrEngine>,
    ) -> SessionInstanceSummary {
        let name = inst.display_name.clone();
        let _ = tx.send(EngineEvent::InstanceStatus {
            instance_id: inst.id.clone(),
            status: InstanceRunStatus::Running {
                char_index: 1,
                char_total: 1,
                trips: 0,
            },
        });

        let mut char_summaries = Vec::new();
        let mut session_totals = SessionTotals::default();

        let run_res = Self::run_instance_inner(
            inst,
            req,
            stop,
            tx,
            emulator,
            adb,
            vision,
            ocr,
            &mut session_totals,
            &mut char_summaries,
        );

        let err_msg = match run_res {
            Ok(()) => {
                let _ = tx.send(EngineEvent::InstanceStatus {
                    instance_id: inst.id.clone(),
                    status: InstanceRunStatus::Done {
                        trips: session_totals.trips,
                    },
                });
                None
            }
            Err(CoreError::Cancelled) => {
                Self::emit_log(tx, LogLevel::Warn, Some(&name), "Đã dừng theo yêu cầu");
                let _ = tx.send(EngineEvent::InstanceStatus {
                    instance_id: inst.id.clone(),
                    status: InstanceRunStatus::Done {
                        trips: session_totals.trips,
                    },
                });
                Some("Đã hủy".into())
            }
            Err(e) => {
                let msg = e.to_string();
                Self::emit_log(tx, LogLevel::Error, Some(&name), &msg);
                let _ = tx.send(EngineEvent::InstanceStatus {
                    instance_id: inst.id.clone(),
                    status: InstanceRunStatus::Error(msg.clone()),
                });
                Some(msg)
            }
        };

        if req.options.shutdown_after && !req.options.dry_run && !stop.load(Ordering::SeqCst) {
            Self::emit_log(tx, LogLevel::Info, Some(&name), "Đang tắt giả lập sau khi xong...");
            if let Err(e) = emulator.stop(&inst.id) {
                Self::emit_log(tx, LogLevel::Warn, Some(&name), format!("Tắt giả lập lỗi: {e}"));
            }
        }

        SessionInstanceSummary {
            instance_id: inst.id.clone(),
            instance_name: name,
            total_trips: session_totals.trips,
            total_transferred: session_totals.transferred,
            characters: char_summaries,
            error: err_msg,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn run_instance_inner(
        inst: &InstanceInfo,
        req: &EngineStartRequest,
        stop: &Arc<AtomicBool>,
        tx: &Sender<EngineEvent>,
        emulator: &dyn EmulatorManager,
        adb: &Arc<dyn AdbController>,
        vision: &Arc<dyn VisionEngine>,
        ocr: &Arc<dyn OcrEngine>,
        session_totals: &mut SessionTotals,
        char_summaries: &mut Vec<SessionCharacterSummary>,
    ) -> Result<()> {
        let inst_name = &inst.display_name;
        let device_id = Self::prepare_instance(inst, stop, tx, emulator, adb, vision)?;

        let backend = Arc::new(AdbInputBackend::new(Arc::clone(adb), &device_id));
        let input = InputSimulator::new(backend, Arc::clone(stop), req.options.fast_mode);
        let state_machine = Arc::new(GameStateMachine::new(
            Arc::clone(adb),
            &device_id,
            Arc::clone(vision),
            Arc::clone(ocr),
            input.clone(),
            Arc::clone(stop),
        ));

        Self::ensure_rok_running(
            inst,
            &device_id,
            &req.settings,
            stop,
            tx,
            emulator,
            adb,
            vision,
            &input,
            &state_machine,
        )?;

        let mut resources = Vec::new();
        let mut resource_limits = HashMap::new();
        for row in &req.resource_rows {
            if row.enabled && row.max_trips != 0 {
                resources.push(row.resource);
                resource_limits.insert(row.resource, row.max_trips);
            }
        }
        if resources.is_empty() {
            return Err(CoreError::Config("Không có tài nguyên nào được bật để chuyển".into()));
        }

        let transfer_cfg = TransferConfig {
            target: req.target,
            resources: resources.clone(),
            resource_limits: resource_limits.clone(),
            recall_armies: req.options.recall_armies,
            fast_mode: req.options.fast_mode,
            dry_run: req.options.dry_run,
            max_trips: req.options.max_trips_per_char,
            min_batch: if req.options.min_batch > 0 {
                req.options.min_batch
            } else {
                DEFAULT_MIN_TRANSFER_BATCH
            },
            recall_wait_timeout_secs: 180,
        };

        let mut char_switcher = CharacterSwitcher::new(
            Arc::clone(adb),
            &device_id,
            Arc::clone(vision),
            input.clone(),
            Arc::clone(&state_machine),
            Arc::clone(stop),
        );
        char_switcher.reset_round();

        let mut char_order = 1usize;
        let ctx = TaskContext::with_stop(Arc::clone(stop));

        loop {
            ctx.check_cancelled()?;
            let char_total = char_switcher.total_characters.max(char_order);
            let char_label = if char_switcher.total_characters > 0 {
                format!("{char_order}/{}", char_switcher.total_characters)
            } else {
                format!("#{char_order}")
            };

            Self::emit_log(
                tx,
                LogLevel::Info,
                Some(inst_name),
                format!("── Nhân vật {char_label}: bắt đầu chuyển RSS ──"),
            );
            let _ = tx.send(EngineEvent::InstanceStatus {
                instance_id: inst.id.clone(),
                status: InstanceRunStatus::Running {
                    char_index: char_order,
                    char_total,
                    trips: session_totals.trips,
                },
            });

            let mut task = TransferRssTask::new(
                transfer_cfg.clone(),
                Arc::clone(adb),
                &device_id,
                Arc::clone(vision),
                Arc::clone(ocr),
                input.clone(),
                Arc::clone(&state_machine),
            );
            task.session_totals = Some(session_totals.clone());

            let tx_log = tx.clone();
            let inst_for_log = inst_name.clone();
            task.on_log = Some(Arc::new(move |msg: &str| {
                Self::emit_log(&tx_log, LogLevel::Info, Some(&inst_for_log), msg);
            }));

            let tx_prog = tx.clone();
            let inst_id_prog = inst.id.clone();
            let inst_name_prog = inst_name.clone();
            let char_label_prog = char_label.clone();
            let base_trips = session_totals.trips;
            task.on_progress = Some(Arc::new(move |res: &TransferResult| {
                let _ = tx_prog.send(EngineEvent::ProgressUpdate(Self::build_progress_row(
                    &inst_name_prog,
                    &char_label_prog,
                    res,
                    "Đang chạy",
                )));
                let _ = tx_prog.send(EngineEvent::InstanceStatus {
                    instance_id: inst_id_prog.clone(),
                    status: InstanceRunStatus::Running {
                        char_index: char_order,
                        char_total,
                        trips: base_trips + res.trips_sent,
                    },
                });
            }));

            let task_res = task.run(&ctx);
            if let Some(updated_sess) = task.session_totals.take() {
                *session_totals = updated_sess;
            }

            let status_text = match &task_res {
                Ok(_) => Self::stop_reason_vi(&task.result.stop_reason),
                Err(CoreError::Cancelled) => "Đã dừng",
                Err(_) => "Lỗi",
            };
            let _ = tx.send(EngineEvent::ProgressUpdate(Self::build_progress_row(
                inst_name,
                &char_label,
                &task.result,
                status_text,
            )));

            char_summaries.push(SessionCharacterSummary {
                character: char_label,
                trips_sent: task.result.trips_sent,
                total_transferred: task.result.total_transferred,
                stop_reason: task.result.stop_reason.clone(),
                food: *task.result.resource_transferred.get(&ResourceType::Food).unwrap_or(&0),
                wood: *task.result.resource_transferred.get(&ResourceType::Wood).unwrap_or(&0),
                stone: *task.result.resource_transferred.get(&ResourceType::Stone).unwrap_or(&0),
                gold: *task.result.resource_transferred.get(&ResourceType::Gold).unwrap_or(&0),
            });

            task_res?;

            if !req.options.all_characters || req.options.dry_run {
                break;
            }
            if Self::all_session_limits_reached(&resources, &resource_limits, session_totals) {
                Self::emit_log(
                    tx,
                    LogLevel::Info,
                    Some(inst_name),
                    "Đã đạt đủ giới hạn chuyến cho tất cả loại tài nguyên",
                );
                break;
            }

            if let Err(e) = state_machine.ensure_home_screen() {
                Self::emit_log(
                    tx,
                    LogLevel::Warn,
                    Some(inst_name),
                    format!("Không thể về màn hình chính để đổi nhân vật: {e}"),
                );
                break;
            }

            let log_cb = |msg: &str| Self::emit_log(tx, LogLevel::Info, Some(inst_name), msg);
            let switched = char_switcher.switch_to_next_with_retry(2, &log_cb)?;
            if !switched {
                if char_switcher.round_finished {
                    Self::emit_log(
                        tx,
                        LogLevel::Info,
                        Some(inst_name),
                        "Đã xoay hết tất cả nhân vật trong tài khoản",
                    );
                } else {
                    Self::emit_log(
                        tx,
                        LogLevel::Warn,
                        Some(inst_name),
                        "Chuyển nhân vật thất bại, kết thúc instance",
                    );
                }
                break;
            }
            char_order += 1;
        }

        Self::emit_log(
            tx,
            LogLevel::Info,
            Some(inst_name),
            format!(
                "Tổng kết {}: {} chuyến · ~{} RSS",
                inst_name,
                session_totals.trips,
                format_thousands(session_totals.transferred)
            ),
        );
        Ok(())
    }

    fn prepare_instance(
        inst: &InstanceInfo,
        stop: &AtomicBool,
        tx: &Sender<EngineEvent>,
        emulator: &dyn EmulatorManager,
        adb: &Arc<dyn AdbController>,
        vision: &Arc<dyn VisionEngine>,
    ) -> Result<String> {
        let inst_name = &inst.display_name;
        let device_id = inst
            .device_id
            .clone()
            .or_else(|| inst.adb_port.map(|p| format!("127.0.0.1:{p}")))
            .ok_or_else(|| {
                CoreError::Emulator(format!("Instance '{inst_name}' không có cổng ADB"))
            })?;

        if !inst.running {
            Self::emit_log(tx, LogLevel::Info, Some(inst_name), "Đang khởi động giả lập...");
            emulator.launch(&inst.id)?;

            let deadline = Instant::now() + Duration::from_secs(DEFAULT_EMULATOR_BOOT_TIMEOUT_SECS);
            let mut booted = false;
            while Instant::now() < deadline {
                if stop.load(Ordering::SeqCst) {
                    return Err(CoreError::Cancelled);
                }
                if adb.connect(&device_id).is_ok() && adb.is_device_connected(&device_id) {
                    if let Ok(out) = adb.shell(
                        &device_id,
                        "getprop ro.build.version.sdk; getprop sys.boot_completed",
                    ) {
                        let lines: Vec<&str> = out.lines().map(str::trim).collect();
                        let sdk_ok = lines
                            .first()
                            .is_some_and(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()));
                        let boot_done = lines.get(1).is_some_and(|s| *s == "1");
                        if !sdk_ok || boot_done {
                            booted = true;
                            break;
                        }
                    }
                }
                Self::wait_interruptible(stop, 2000)?;
            }
            if !booted {
                return Err(CoreError::Emulator(format!(
                    "Timeout chờ '{inst_name}' boot & kết nối ADB"
                )));
            }

            if DEFAULT_EMULATOR_AD_CLEANUP_WAIT_SECS > 0 {
                Self::emit_log(
                    tx,
                    LogLevel::Info,
                    Some(inst_name),
                    format!("Chờ {DEFAULT_EMULATOR_AD_CLEANUP_WAIT_SECS}s dọn quảng cáo giả lập..."),
                );
                Self::wait_interruptible(stop, DEFAULT_EMULATOR_AD_CLEANUP_WAIT_SECS * 1000)?;
            }

            if let Ok(frame) = adb.screencap_frame(&device_id)
                && let Ok(Some(ad)) =
                    vision.find_template(&frame, MUMU_AD_CLOSE_TEMPLATE, None, 0.80)
            {
                let _ = adb.tap(
                    &device_id,
                    ad.center.x + MUMU_AD_CLOSE_OFFSET_X,
                    ad.center.y + MUMU_AD_CLOSE_OFFSET_Y,
                );
                Self::wait_interruptible(stop, 500)?;
            }

            for _ in 0..3 {
                let _ = adb.key_event(&device_id, 3);
                Self::wait_interruptible(stop, 600)?;
            }
            let _ = adb.shell(&device_id, "am kill-all");
        } else if !adb.is_device_connected(&device_id) {
            Self::emit_log(
                tx,
                LogLevel::Info,
                Some(inst_name),
                format!("Đang kết nối ADB tới {device_id}..."),
            );
            adb.connect(&device_id)?;
        }

        Ok(device_id)
    }

    #[allow(clippy::too_many_arguments)]
    fn ensure_rok_running(
        inst: &InstanceInfo,
        device_id: &str,
        settings: &AppSettings,
        stop: &AtomicBool,
        tx: &Sender<EngineEvent>,
        emulator: &dyn EmulatorManager,
        adb: &Arc<dyn AdbController>,
        vision: &Arc<dyn VisionEngine>,
        input: &InputSimulator,
        state_machine: &GameStateMachine,
    ) -> Result<()> {
        let inst_name = &inst.display_name;
        if let Ok(frame) = adb.screencap_frame(device_id) {
            let st = state_machine.detect_state_from_frame(&frame);
            if matches!(st, GameState::HomeScreen | GameState::WorldMap) {
                return Ok(());
            }
            Self::emit_log(tx, LogLevel::Info, Some(inst_name), "Đang mở Rise of Kingdoms...");
            if let Ok(Some(m)) = vision.find_template(&frame, "buttons/rok_icon.png", None, 0.80) {
                input.tap_box(m.center.x, m.center.y, None, true)?;
            }
        }

        let mut packages: Vec<&str> = Vec::new();
        if !settings.game_package.trim().is_empty() {
            packages.push(settings.game_package.trim());
        }
        for p in ROK_PACKAGES {
            if !packages.contains(&p) {
                packages.push(p);
            }
        }

        let mut launched = false;
        for pkg in &packages {
            if emulator.launch_game(&inst.id, pkg).unwrap_or(false) {
                launched = true;
                break;
            }
        }
        if !launched {
            for pkg in &packages {
                if adb.start_app(device_id, pkg).is_ok() {
                    break;
                }
            }
        }

        let deadline = Instant::now() + Duration::from_secs(DEFAULT_GAME_LOAD_WAIT_SECS);
        while Instant::now() < deadline {
            Self::wait_interruptible(stop, 2500)?;
            if let Ok(frame) = adb.screencap_frame(device_id) {
                if let Ok(Some(ad)) =
                    vision.find_template(&frame, MUMU_AD_CLOSE_TEMPLATE, None, 0.80)
                {
                    let _ = adb.tap(
                        device_id,
                        ad.center.x + MUMU_AD_CLOSE_OFFSET_X,
                        ad.center.y + MUMU_AD_CLOSE_OFFSET_Y,
                    );
                    continue;
                }
                let st = state_machine.detect_state_from_frame(&frame);
                if matches!(st, GameState::HomeScreen | GameState::WorldMap) {
                    Self::emit_log(tx, LogLevel::Info, Some(inst_name), "Đã vào game Rise of Kingdoms");
                    Self::wait_interruptible(stop, 1200)?;
                    return Ok(());
                }
            }
        }

        Self::emit_log(
            tx,
            LogLevel::Warn,
            Some(inst_name),
            "Hết thời gian chờ màn chính, tiếp tục kiểm tra trạng thái...",
        );
        Ok(())
    }

    fn all_session_limits_reached(
        resources: &[ResourceType],
        limits: &HashMap<ResourceType, i32>,
        totals: &SessionTotals,
    ) -> bool {
        !resources.is_empty()
            && resources.iter().all(|r| {
                let lim = *limits.get(r).unwrap_or(&-1);
                if lim < 0 {
                    false
                } else if lim == 0 {
                    true
                } else {
                    *totals.resource_trips.get(r).unwrap_or(&0) >= lim as u32
                }
            })
    }

    fn build_progress_row(
        instance: &str,
        character: &str,
        res: &TransferResult,
        status: &str,
    ) -> ProgressRow {
        let amt = |r: ResourceType| -> u64 {
            *res.resource_transferred.get(&r).unwrap_or(&0)
        };
        ProgressRow {
            instance: instance.to_string(),
            character: character.to_string(),
            trips: res.trips_sent,
            food: amt(ResourceType::Food),
            wood: amt(ResourceType::Wood),
            stone: amt(ResourceType::Stone),
            gold: amt(ResourceType::Gold),
            status: status.to_string(),
        }
    }

    fn stop_reason_vi(reason: &str) -> &'static str {
        match reason {
            "out_of_rss" => "Hết RSS",
            "resource_limits_reached" => "Đủ giới hạn",
            "no_assist_button" => "Không có HỖ TRỢ",
            "coord_mismatch" => "Sai tọa độ",
            "march_full_timeout" => "Đầy hàng đợi",
            "below_min_batch" => "Dưới ngưỡng",
            "max_trips_reached" => "Đủ chuyến/NV",
            "dry_run_ok" => "Dry-run OK",
            "transfer_blocked" => "Bị chặn",
            "world_map_error" => "Lỗi bản đồ",
            "stopped" => "Đã dừng",
            "" => "Hoàn tất",
            _ => "Xong",
        }
    }
}
