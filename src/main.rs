#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use transfer_rss::config::{load_instances, load_settings};
use transfer_rss::gui::app::run_gui;
use transfer_rss::utils::constants::{DEFAULT_INSTANCES_PATH, DEFAULT_SETTINGS_PATH, resolve_app_path};
use transfer_rss::utils::logging::init_logging;

fn main() -> eframe::Result {
    let settings = load_settings(resolve_app_path(DEFAULT_SETTINGS_PATH)).unwrap_or_default();
    init_logging(&settings.log_level);
    let instances = load_instances(resolve_app_path(DEFAULT_INSTANCES_PATH)).unwrap_or_default();
    run_gui(settings, instances)
}
