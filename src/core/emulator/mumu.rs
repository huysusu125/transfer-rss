//! Quản lý MuMu Player 12 / MuMuNx.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use serde_json::Value;

use crate::core::error::{CoreError, Result};
use crate::core::types::InstanceInfo;

#[cfg(windows)]
use super::CREATE_NO_WINDOW;
use super::{EmulatorManager, run_hidden_command};

#[derive(Debug, Clone)]
pub struct MuMuManager {
    pub install_path: PathBuf,
}

impl MuMuManager {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        let raw = path.into();
        let raw_str = raw.to_string_lossy().to_string();
        let normalized = Self::normalize_install_dir(&raw_str);
        if !normalized.as_os_str().is_empty() && Self::is_valid_mumu_dir(&normalized) {
            Self { install_path: normalized }
        } else {
            Self { install_path: Self::auto_detect_path() }
        }
    }

    pub fn normalize_install_dir(raw: &str) -> PathBuf {
        let mut p = raw.trim().trim_matches('"').trim_matches('\'').to_string();
        if p.is_empty() {
            return PathBuf::new();
        }
        if let Some(pos) = p.to_lowercase().find(".exe") {
            p.truncate(pos + 4);
        }
        let mut cur = PathBuf::from(p.trim_end_matches(['\\', '/']));
        if cur.is_file()
            || cur
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        {
            if let Some(parent) = cur.parent() {
                cur = parent.to_path_buf();
            }
        }
        for _ in 0..4 {
            let base = cur
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_lowercase();
            let Some(parent) = cur.parent().map(Path::to_path_buf) else {
                break;
            };
            if parent == cur {
                break;
            }
            if matches!(base.as_str(), "nx_main" | "shell" | "bin") {
                cur = parent;
                continue;
            }
            let parent_name = parent
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_lowercase();
            if parent_name == "nx_device" {
                if let Some(grand) = parent.parent() {
                    cur = grand.to_path_buf();
                    continue;
                }
            }
            break;
        }
        cur
    }

    pub fn is_valid_mumu_dir(dir: &Path) -> bool {
        if !dir.exists() {
            return false;
        }
        let markers = [
            "nx_main/MuMuManager.exe",
            "shell/MuMuManager.exe",
            "MuMuManager.exe",
            "nx_main/MuMuNxMain.exe",
            "shell/MuMuPlayer.exe",
        ];
        markers.iter().any(|m| dir.join(m).exists())
    }

    pub fn auto_detect_path() -> PathBuf {
        // 1. Kiểm tra process MuMu đang chạy qua PowerShell
        let ps_cmd = "Get-CimInstance Win32_Process -Filter \"Name = 'MuMuNxMain.exe' or Name = 'MuMuNxDevice.exe' or Name = 'MuMuPlayer.exe' or Name = 'MuMuVMMHeadless.exe' or Name = 'MuMuNxHeadless.exe'\" | Select-Object -ExpandProperty ExecutablePath";
        if let Ok((_, stdout, _)) = run_hidden_command(
            "powershell",
            &["-NoProfile", "-Command", ps_cmd],
            None,
            5,
        ) {
            for line in stdout.lines() {
                let exe = line.trim();
                if !exe.is_empty() {
                    let dir = Self::normalize_install_dir(exe);
                    if Self::is_valid_mumu_dir(&dir) {
                        return dir;
                    }
                }
            }
        }

        // 2. Quét các đường dẫn phổ biến trên ổ đĩa C..G
        let common_rel = [
            r"Program Files\Netease\MuMuPlayer",
            r"Program Files\Netease\MuMuPlayerGlobal-12.0",
            r"Program Files\Netease\MuMuPlayer-12.0",
            r"Program Files (x86)\Netease\MuMuPlayer",
            r"Netease\MuMuPlayer",
            r"MuMuPlayer",
            r"MuMuPlayerGlobal-12.0",
            r"MuMuPlayer-12.0",
        ];
        for drive in ["C:", "D:", "E:", "F:", "G:"] {
            for rel in common_rel {
                let candidate = PathBuf::from(format!(r"{drive}\{rel}"));
                if Self::is_valid_mumu_dir(&candidate) {
                    return candidate;
                }
            }
        }

        PathBuf::from(r"C:\Program Files\Netease\MuMuPlayer")
    }

    fn mumu_manager_path(&self) -> Option<PathBuf> {
        [
            self.install_path.join("nx_main").join("MuMuManager.exe"),
            self.install_path.join("shell").join("MuMuManager.exe"),
            self.install_path.join("MuMuManager.exe"),
        ]
        .into_iter()
        .find(|p| p.exists())
    }

    pub fn adb_exe_path(&self) -> Option<PathBuf> {
        let mut candidates = vec![
            self.install_path.join("nx_main").join("adb.exe"),
            self.install_path.join("shell").join("adb.exe"),
            self.install_path.join("adb.exe"),
        ];
        let nx_device = self.install_path.join("nx_device");
        if let Ok(entries) = fs::read_dir(nx_device) {
            let mut subs: Vec<PathBuf> = entries
                .filter_map(|e| e.ok().map(|x| x.path()))
                .filter(|p| p.is_dir())
                .collect();
            subs.sort();
            subs.reverse();
            for sub in subs {
                candidates.push(sub.join("shell").join("adb.exe"));
            }
        }
        candidates.into_iter().find(|p| p.exists())
    }

    /// Trích xuất index VM từ CommandLine tiến trình MuMu.
    pub fn extract_vm_index_from_cmdline(cmd_line: &str) -> Option<u32> {
        let trimmed = cmd_line.trim();
        if trimmed.is_empty() {
            return None;
        }
        // 1. --vm MuMuPlayerGlobal-15.0-0 hoặc --comment ...-0
        for flag in ["--vm", "--comment"] {
            if let Some(pos) = trimmed.find(flag) {
                let after = trimmed[pos + flag.len()..].trim_start();
                if let Some(arg) = after.split_whitespace().next() {
                    let clean = arg.trim_matches('"').trim_matches('\'');
                    if let Some((_, tail)) = clean.rsplit_once('-')
                        && let Ok(idx) = tail.parse::<u32>()
                    {
                        return Some(idx);
                    }
                }
            }
        }
        // 2. -v 0 hoặc -v=0
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        for (i, tok) in tokens.iter().enumerate() {
            if *tok == "-v"
                && let Some(next) = tokens.get(i + 1)
                && let Ok(idx) = next.trim_matches('"').parse::<u32>()
            {
                return Some(idx);
            }
            if let Some(rest) = tok.strip_prefix("-v=")
                && let Ok(idx) = rest.trim_matches('"').parse::<u32>()
            {
                return Some(idx);
            }
            if let Some(rest) = tok.strip_prefix("index=")
                && let Ok(idx) = rest.trim_matches('"').parse::<u32>()
            {
                return Some(idx);
            }
        }
        None
    }

    fn running_process_pids_by_index(&self) -> HashMap<u32, Vec<u32>> {
        let mut map: HashMap<u32, Vec<u32>> = HashMap::new();
        let ps_cmd = "Get-CimInstance Win32_Process -Filter \"Name = 'MuMuNxDevice.exe' or Name = 'MuMuNxHeadless.exe' or Name = 'MuMuVMMHeadless.exe' or Name = 'MuMuPlayer.exe' or Name = 'NemuPlayer.exe' or Name = 'NemuHeadless.exe'\" | Select-Object ProcessId, Name, CommandLine | ConvertTo-Json";
        let Ok((_, stdout, _)) =
            run_hidden_command("powershell", &["-NoProfile", "-Command", ps_cmd], None, 5)
        else {
            return map;
        };
        let raw = stdout.trim();
        if raw.is_empty() {
            return map;
        }
        let Ok(val) = serde_json::from_str::<Value>(raw) else {
            return map;
        };
        let items: Vec<&Value> = match &val {
            Value::Array(arr) => arr.iter().collect(),
            Value::Object(_) => vec![&val],
            _ => Vec::new(),
        };
        for item in items {
            let cmd = item
                .get("CommandLine")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let pid = item.get("ProcessId").and_then(|v| v.as_u64());
            if let (Some(idx), Some(pid)) = (Self::extract_vm_index_from_cmdline(cmd), pid) {
                map.entry(idx).or_default().push(pid as u32);
            }
        }
        map
    }

    /// Parse chuỗi JSON trả về từ `MuMuManager.exe info -v all`.
    pub fn parse_mumu_info_json(raw_output: &str) -> Result<Vec<Value>> {
        let trimmed = raw_output.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let start = [trimmed.find('{'), trimmed.find('[')]
            .into_iter()
            .flatten()
            .min()
            .ok_or_else(|| CoreError::Emulator("Output MuMuManager không phải JSON".into()))?;
        let json_slice = &trimmed[start..];
        let val: Value = serde_json::from_str(json_slice)
            .map_err(|e| CoreError::Emulator(format!("Parse JSON MuMuManager thất bại: {e}")))?;

        let mut records = Vec::new();
        match val {
            Value::Array(arr) => {
                for (i, mut entry) in arr.into_iter().enumerate() {
                    if let Some(obj) = entry.as_object_mut() {
                        obj.entry("index".to_string())
                            .or_insert_with(|| Value::from(i as u64));
                        records.push(entry);
                    }
                }
            }
            Value::Object(mut obj) => {
                if obj.contains_key("index")
                    || obj.contains_key("name")
                    || obj.contains_key("player_state")
                {
                    obj.entry("index".to_string())
                        .or_insert_with(|| Value::from(0u64));
                    records.push(Value::Object(obj));
                } else {
                    for (key, mut entry) in obj {
                        if let Some(inner) = entry.as_object_mut() {
                            if !inner.contains_key("index")
                                && let Ok(idx) = key.parse::<u64>()
                            {
                                inner.insert("index".to_string(), Value::from(idx));
                            }
                            records.push(entry);
                        }
                    }
                }
            }
            _ => {}
        }
        records.sort_by_key(Self::entry_index);
        Ok(records)
    }

    fn entry_index(entry: &Value) -> u32 {
        match entry.get("index") {
            Some(Value::Number(n)) => n.as_u64().unwrap_or(0) as u32,
            Some(Value::String(s)) => s.parse::<u32>().unwrap_or(0),
            _ => 0,
        }
    }

    fn entry_u16(entry: &Value, key: &str) -> Option<u16> {
        match entry.get(key) {
            Some(Value::Number(n)) => n.as_u64().and_then(|x| u16::try_from(x).ok()),
            Some(Value::String(s)) => s.trim().parse::<u16>().ok(),
            _ => None,
        }
    }

    fn is_entry_running(entry: &Value, running_pids: &HashMap<u32, Vec<u32>>) -> bool {
        if entry.get("is_android_started").and_then(|v| v.as_bool()) == Some(true) {
            return true;
        }
        if entry
            .get("player_state")
            .and_then(|v| v.as_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("start_finished"))
        {
            return true;
        }
        if entry.get("is_process_started").and_then(|v| v.as_bool()) == Some(true) {
            return true;
        }
        let idx = Self::entry_index(entry);
        running_pids.contains_key(&idx)
    }

    fn resolve_index(&self, instance_id: &str) -> Result<u32> {
        if let Ok(idx) = instance_id.trim().parse::<u32>() {
            return Ok(idx);
        }
        let list = self.list_instances()?;
        list.into_iter()
            .find(|i| i.id == instance_id || i.name == instance_id || i.display_name == instance_id)
            .and_then(|i| i.id.parse::<u32>().ok())
            .ok_or_else(|| CoreError::Emulator(format!("Không tìm thấy MuMu instance '{instance_id}'")))
    }

    fn list_from_vms_dir(&self, running_pids: &HashMap<u32, Vec<u32>>) -> Vec<InstanceInfo> {
        let mut out = Vec::new();
        let vms_dir = self.install_path.join("vms");
        let Ok(entries) = fs::read_dir(vms_dir) else {
            return out;
        };
        for entry in entries.filter_map(|e| e.ok()) {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let folder_name = entry.file_name().to_string_lossy().to_string();
            let Some((_, tail)) = folder_name.rsplit_once('-') else {
                continue;
            };
            let Ok(idx) = tail.parse::<u32>() else {
                continue;
            };
            let mut name = format!("MuMuPlayer_{idx}");
            let mut adb_port = (16384 + 32 * idx) as u16;

            let extra_cfg = path.join("configs").join("extra_config.json");
            if let Ok(txt) = fs::read_to_string(extra_cfg)
                && let Ok(val) = serde_json::from_str::<Value>(&txt)
                && let Some(p_name) = val.get("playerName").and_then(|v| v.as_str())
                && !p_name.trim().is_empty()
            {
                name = p_name.trim().to_string();
            }

            let vm_cfg = path.join("configs").join("vm_config.json");
            if let Ok(txt) = fs::read_to_string(vm_cfg)
                && let Ok(val) = serde_json::from_str::<Value>(&txt)
                && let Some(hp) = val
                    .pointer("/vm/nat/port_forward/adb/host_port")
                    .and_then(|v| match v {
                        Value::Number(n) => n.as_u64().and_then(|x| u16::try_from(x).ok()),
                        Value::String(s) => s.parse::<u16>().ok(),
                        _ => None,
                    })
            {
                adb_port = hp;
            }

            let running = running_pids.contains_key(&idx);
            out.push(InstanceInfo {
                id: idx.to_string(),
                name: name.clone(),
                display_name: name,
                adb_port: Some(adb_port),
                device_id: running.then(|| format!("127.0.0.1:{adb_port}")),
                running,
            });
        }
        out.sort_by_key(|i| i.id.parse::<u32>().unwrap_or(0));
        out
    }
}

impl EmulatorManager for MuMuManager {
    fn find_adb_path(&self) -> Option<PathBuf> {
        self.adb_exe_path()
    }

    fn list_instances(&self) -> Result<Vec<InstanceInfo>> {
        let running_pids = self.running_process_pids_by_index();
        if let Some(mgr) = self.mumu_manager_path()
            && let Ok((code, stdout, _)) =
                run_hidden_command(&mgr, &["info", "-v", "all"], mgr.parent(), 10)
            && code == 0
            && !stdout.trim().is_empty()
            && let Ok(records) = Self::parse_mumu_info_json(&stdout)
            && !records.is_empty()
        {
            let mut list = Vec::with_capacity(records.len());
            for entry in records {
                let idx = Self::entry_index(&entry);
                let name = entry
                    .get("name")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("MuMuPlayer_{idx}"));
                let adb_port = Self::entry_u16(&entry, "adb_port")
                    .unwrap_or_else(|| (16384 + 32 * idx) as u16);
                let running = Self::is_entry_running(&entry, &running_pids);
                list.push(InstanceInfo {
                    id: idx.to_string(),
                    name: name.clone(),
                    display_name: name,
                    adb_port: Some(adb_port),
                    device_id: running.then(|| format!("127.0.0.1:{adb_port}")),
                    running,
                });
            }
            return Ok(list);
        }

        let fallback = self.list_from_vms_dir(&running_pids);
        if !fallback.is_empty() {
            return Ok(fallback);
        }

        if !Self::is_valid_mumu_dir(&self.install_path) {
            return Err(CoreError::Emulator(format!(
                "Không tìm thấy thư mục cài đặt MuMu Player tại '{}'",
                self.install_path.display()
            )));
        }

        Ok(Vec::new())
    }

    fn launch(&self, instance_id: &str) -> Result<()> {
        let idx = self.resolve_index(instance_id)?;
        let idx_str = idx.to_string();

        if let Some(mgr) = self.mumu_manager_path()
            && let Ok((code, _, _)) =
                run_hidden_command(&mgr, &["control", "-v", &idx_str, "launch"], mgr.parent(), 15)
            && code == 0
        {
            return Ok(());
        }

        for rel in ["nx_main/MuMuNxMain.exe", "shell/MuMuPlayer.exe"] {
            let player = self.install_path.join(rel);
            if player.exists() {
                let mut cmd = Command::new(&player);
                cmd.args(["-v", &idx_str])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                #[cfg(windows)]
                cmd.creation_flags(CREATE_NO_WINDOW);
                cmd.spawn().map_err(|e| {
                    CoreError::Emulator(format!("Không mở được {}: {e}", player.display()))
                })?;
                return Ok(());
            }
        }

        Err(CoreError::Emulator(format!(
            "Không tìm thấy MuMuManager.exe hoặc MuMuNxMain.exe trong '{}'",
            self.install_path.display()
        )))
    }

    fn stop(&self, instance_id: &str) -> Result<()> {
        let idx = self.resolve_index(instance_id)?;
        let idx_str = idx.to_string();

        let mut sent_shutdown = false;
        if let Some(mgr) = self.mumu_manager_path()
            && run_hidden_command(&mgr, &["control", "-v", &idx_str, "shutdown"], mgr.parent(), 10)
                .is_ok()
        {
            sent_shutdown = true;
        }

        let mut pids = self
            .running_process_pids_by_index()
            .remove(&idx)
            .unwrap_or_default();

        if sent_shutdown && !pids.is_empty() {
            for _ in 0..8 {
                std::thread::sleep(Duration::from_millis(500));
                pids = self
                    .running_process_pids_by_index()
                    .remove(&idx)
                    .unwrap_or_default();
                if pids.is_empty() {
                    break;
                }
            }
        }

        for pid in pids {
            let pid_str = pid.to_string();
            let _ = run_hidden_command("taskkill", &["/F", "/PID", &pid_str], None, 5);
        }
        Ok(())
    }

    fn launch_game(&self, instance_id: &str, package: &str) -> Result<bool> {
        let idx = self.resolve_index(instance_id)?;
        let idx_str = idx.to_string();
        if let Some(mgr) = self.mumu_manager_path()
            && let Ok((code, _, _)) = run_hidden_command(
                &mgr,
                &["control", "-v", &idx_str, "app", "launch", "-pkg", package],
                mgr.parent(),
                10,
            )
        {
            return Ok(code == 0);
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::MuMuManager;

    #[test]
    fn parses_mumu_dict_single_and_array_json() {
        let dict_raw = r#"WARN: something
{"0": {"index": "0", "name": "Farm 01", "adb_port": 16384, "is_android_started": true},
 "1": {"name": "Farm 02", "player_state": "stopped"}}"#;
        let recs = MuMuManager::parse_mumu_info_json(dict_raw).unwrap();
        assert_eq!(recs.len(), 2);
        assert_eq!(recs[0].get("name").and_then(|v| v.as_str()), Some("Farm 01"));
        assert_eq!(recs[1].get("index").and_then(|v| v.as_u64()), Some(1));

        let single_raw = r#"{"index": 2, "name": "Solo", "adb_port": 16448}"#;
        let single = MuMuManager::parse_mumu_info_json(single_raw).unwrap();
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].get("name").and_then(|v| v.as_str()), Some("Solo"));

        let arr_raw = r#"[{"name": "A"}, {"index": 3, "name": "B"}]"#;
        let arr = MuMuManager::parse_mumu_info_json(arr_raw).unwrap();
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0].get("index").and_then(|v| v.as_u64()), Some(0));
        assert_eq!(arr[1].get("index").and_then(|v| v.as_u64()), Some(3));
    }

    #[test]
    fn extracts_vm_index_from_cmdline() {
        assert_eq!(
            MuMuManager::extract_vm_index_from_cmdline(
                r#""C:\MuMu\MuMuNxDevice.exe" --vm MuMuPlayerGlobal-15.0-3"#
            ),
            Some(3)
        );
        assert_eq!(
            MuMuManager::extract_vm_index_from_cmdline("MuMuPlayer.exe -v 2"),
            Some(2)
        );
        assert_eq!(
            MuMuManager::extract_vm_index_from_cmdline("NemuPlayer.exe index=4"),
            Some(4)
        );
        assert_eq!(MuMuManager::extract_vm_index_from_cmdline(""), None);
    }
}
