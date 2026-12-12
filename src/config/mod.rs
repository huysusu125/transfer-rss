//! Đọc/ghi cấu hình JSON.

pub mod models;

use std::fs;
use std::path::Path;

use serde::{Serialize, de::DeserializeOwned};

use crate::core::error::CoreError;
pub use models::{
    AppSettings, InstanceConfig, InstanceConfigMap, Resolution, SavedResourceRow,
    SavedTransferOptions, TargetCoords,
};

fn load_json<T: DeserializeOwned + Default>(path: &Path) -> Result<T, CoreError> {
    if !path.exists() {
        return Ok(T::default());
    }
    let text = fs::read_to_string(path)?;
    serde_json::from_str(&text).map_err(|e| CoreError::Config(format!("{}: {e}", path.display())))
}

fn save_json<T: Serialize>(path: &Path, value: &T) -> Result<(), CoreError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(value)
        .map_err(|e| CoreError::Config(e.to_string()))?;
    fs::write(path, text)?;
    Ok(())
}

pub fn load_settings(path: impl AsRef<Path>) -> Result<AppSettings, CoreError> {
    load_json(path.as_ref())
}

pub fn save_settings(path: impl AsRef<Path>, settings: &AppSettings) -> Result<(), CoreError> {
    save_json(path.as_ref(), settings)
}

pub fn load_instances(path: impl AsRef<Path>) -> Result<InstanceConfigMap, CoreError> {
    load_json(path.as_ref())
}

pub fn save_instances(path: impl AsRef<Path>, map: &InstanceConfigMap) -> Result<(), CoreError> {
    save_json(path.as_ref(), map)
}
