//! Quản lý giả lập MuMu Player.

pub mod mumu;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use crate::config::AppSettings;

use super::error::{CoreError, Result};
use super::types::InstanceInfo;

#[cfg(windows)]
pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub trait EmulatorManager: Send + Sync {
    fn list_instances(&self) -> Result<Vec<InstanceInfo>>;
    fn list_running_instances(&self) -> Result<Vec<InstanceInfo>> {
        Ok(self.list_instances()?.into_iter().filter(|i| i.running).collect())
    }
    fn launch(&self, instance_id: &str) -> Result<()>;
    fn stop(&self, instance_id: &str) -> Result<()>;
    fn find_adb_path(&self) -> Option<PathBuf> {
        None
    }
    fn launch_game(&self, _instance_id: &str, _package: &str) -> Result<bool> {
        Ok(false)
    }
}

pub fn create_emulator_manager(settings: &AppSettings) -> Box<dyn EmulatorManager> {
    Box::new(mumu::MuMuManager::new(&settings.mumu_path))
}

/// Chạy lệnh hệ thống ẩn cửa sổ console trên Windows với timeout và thu stdout/stderr.
pub(crate) fn run_hidden_command(
    program: impl AsRef<Path>,
    args: &[&str],
    cwd: Option<&Path>,
    timeout_secs: u64,
) -> Result<(i32, String, String)> {
    let mut cmd = Command::new(program.as_ref());
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let mut child = cmd.spawn().map_err(|e| {
        CoreError::Emulator(format!(
            "Không chạy được '{}': {e}",
            program.as_ref().display()
        ))
    })?;

    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut r) = out_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut r) = err_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + Duration::from_secs(timeout_secs.max(1));
    let status = loop {
        match child.try_wait()? {
            Some(st) => break st,
            None => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_handle.join();
                    let _ = err_handle.join();
                    return Err(CoreError::Emulator(format!(
                        "Lệnh '{}' timeout sau {}s",
                        program.as_ref().display(),
                        timeout_secs
                    )));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    };

    let stdout = String::from_utf8_lossy(&out_handle.join().unwrap_or_default()).to_string();
    let stderr = String::from_utf8_lossy(&err_handle.join().unwrap_or_default()).to_string();
    Ok((status.code().unwrap_or(-1), stdout, stderr))
}
