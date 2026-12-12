//! Tầng điều khiển ADB.

use std::collections::HashSet;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use super::error::{CoreError, Result};
use super::vision::FrameBuffer;

const DEFAULT_TIMEOUT_SECS: u64 = 10;
const SCREENCAP_TIMEOUT_SECS: u64 = 15;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub trait AdbController: Send + Sync {
    fn devices(&self) -> Result<Vec<String>>;
    fn connect(&self, addr: &str) -> Result<()>;
    fn disconnect(&self, addr: &str) -> Result<()>;
    fn is_device_connected(&self, device: &str) -> bool;
    fn reconnect(&self, device: &str) -> Result<()>;
    fn shell(&self, device: &str, cmd: &str) -> Result<String>;
    fn screencap_png(&self, device: &str) -> Result<Vec<u8>>;
    fn screencap_raw(&self, device: &str) -> Result<FrameBuffer> {
        let png = self.screencap_png(device)?;
        FrameBuffer::from_png_bytes(&png)
    }
    fn screencap_frame(&self, device: &str) -> Result<FrameBuffer> {
        self.screencap_raw(device)
    }
    fn tap(&self, device: &str, x: i32, y: i32) -> Result<()>;
    fn swipe(&self, device: &str, x1: i32, y1: i32, x2: i32, y2: i32, duration_ms: u32)
    -> Result<()>;
    fn input_text(&self, device: &str, text: &str) -> Result<()>;
    fn key_event(&self, device: &str, keycode: u32) -> Result<()>;
    fn start_app(&self, device: &str, package: &str) -> Result<()>;
    fn stop_app(&self, device: &str, package: &str) -> Result<()>;
}

/// Triển khai gọi `adb.exe` qua `std::process::Command` (ẩn cửa sổ console trên Windows, có timeout).
#[derive(Debug)]
pub struct CliAdbController {
    pub adb_path: PathBuf,
    raw_unsupported: Mutex<HashSet<String>>,
}

impl Clone for CliAdbController {
    fn clone(&self) -> Self {
        let set = self
            .raw_unsupported
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        Self {
            adb_path: self.adb_path.clone(),
            raw_unsupported: Mutex::new(set),
        }
    }
}

impl CliAdbController {
    pub fn new(adb_path: impl Into<PathBuf>) -> Self {
        Self {
            adb_path: adb_path.into(),
            raw_unsupported: Mutex::new(HashSet::new()),
        }
    }

    fn run_with_timeout(&self, args: &[&str], timeout: Duration) -> Result<Vec<u8>> {
        let mut cmd = Command::new(&self.adb_path);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let mut child = cmd.spawn().map_err(|e| {
            CoreError::Adb(format!("Không chạy được '{}': {e}", self.adb_path.display()))
        })?;

        let mut stdout_pipe = child.stdout.take();
        let mut stderr_pipe = child.stderr.take();

        let out_handle = std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(ref mut r) = stdout_pipe {
                let _ = r.read_to_end(&mut buf);
            }
            buf
        });
        let err_handle = std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(ref mut r) = stderr_pipe {
                let _ = r.read_to_end(&mut buf);
            }
            buf
        });

        let deadline = Instant::now() + timeout;
        let status = loop {
            match child.try_wait()? {
                Some(status) => break status,
                None => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = out_handle.join();
                        let _ = err_handle.join();
                        return Err(CoreError::Adb(format!(
                            "ADB timeout sau {}s: {}",
                            timeout.as_secs(),
                            args.join(" ")
                        )));
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
            }
        };

        let stdout = out_handle.join().unwrap_or_default();
        let stderr = err_handle.join().unwrap_or_default();

        if !status.success() {
            let err_str = String::from_utf8_lossy(&stderr).trim().to_string();
            let out_str = String::from_utf8_lossy(&stdout).trim().to_string();
            let msg = if err_str.is_empty() { out_str } else { err_str };
            return Err(CoreError::Adb(msg));
        }

        Ok(stdout)
    }

    fn run(&self, args: &[&str]) -> Result<Vec<u8>> {
        self.run_with_timeout(args, Duration::from_secs(DEFAULT_TIMEOUT_SECS))
    }

    fn run_str(&self, args: &[&str]) -> Result<String> {
        Ok(String::from_utf8_lossy(&self.run(args)?).to_string())
    }

    fn parse_raw_rgba(raw: &[u8]) -> Option<FrameBuffer> {
        if raw.len() < 16 {
            return None;
        }
        let w = u32::from_le_bytes(raw[0..4].try_into().ok()?);
        let h = u32::from_le_bytes(raw[4..8].try_into().ok()?);
        let fmt = u32::from_le_bytes(raw[8..12].try_into().ok()?);
        if w == 0 || w > 4096 || h == 0 || h > 4096 || fmt != 1 {
            return None;
        }
        let body_bytes = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
        let header_len = raw.len().checked_sub(body_bytes)?;
        if header_len != 12 && header_len != 16 {
            return None;
        }
        Some(FrameBuffer::from_rgba(
            w,
            h,
            &raw[header_len..header_len + body_bytes],
        ))
    }

    fn normalize_png_bytes(raw: Vec<u8>) -> Vec<u8> {
        const PNG_HEADER: &[u8] = b"\x89PNG\r\n\x1a\n";
        const CRLF_PNG_HEADER: &[u8] = b"\x89PNG\r\r\n\x1a\n";
        if raw.starts_with(PNG_HEADER) || !raw.starts_with(CRLF_PNG_HEADER) {
            return raw;
        }
        let mut out = Vec::with_capacity(raw.len());
        let mut i = 0;
        while i < raw.len() {
            if i + 1 < raw.len() && raw[i] == b'\r' && raw[i + 1] == b'\n' {
                out.push(b'\n');
                i += 2;
            } else {
                out.push(raw[i]);
                i += 1;
            }
        }
        out
    }
}

impl AdbController for CliAdbController {
    fn devices(&self) -> Result<Vec<String>> {
        let out = self.run_str(&["devices"])?;
        Ok(out
            .lines()
            .skip(1)
            .filter_map(|l| {
                let mut it = l.split_whitespace();
                match (it.next(), it.next()) {
                    (Some(id), Some("device")) => Some(id.to_string()),
                    _ => None,
                }
            })
            .collect())
    }

    fn connect(&self, addr: &str) -> Result<()> {
        let out = self.run_str(&["connect", addr])?;
        let lower = out.to_lowercase();
        if lower.contains("connected")
            && !lower.contains("cannot")
            && !lower.contains("failed")
            && !lower.contains("unable")
        {
            Ok(())
        } else {
            Err(CoreError::Adb(format!(
                "Kết nối ADB tới {addr} thất bại: {}",
                out.trim()
            )))
        }
    }

    fn disconnect(&self, addr: &str) -> Result<()> {
        let _ = self.run_str(&["disconnect", addr]);
        Ok(())
    }

    fn is_device_connected(&self, device: &str) -> bool {
        self.devices()
            .map(|list| list.iter().any(|d| d == device))
            .unwrap_or(false)
    }

    fn reconnect(&self, device: &str) -> Result<()> {
        let _ = self.disconnect(device);
        std::thread::sleep(Duration::from_millis(300));
        self.connect(device)?;
        if self.is_device_connected(device) {
            Ok(())
        } else {
            Err(CoreError::Adb(format!(
                "Thiết bị {device} chưa sẵn sàng sau reconnect"
            )))
        }
    }

    fn shell(&self, device: &str, cmd: &str) -> Result<String> {
        self.run_str(&["-s", device, "shell", cmd])
    }

    fn screencap_png(&self, device: &str) -> Result<Vec<u8>> {
        let raw = self.run_with_timeout(
            &["-s", device, "exec-out", "screencap", "-p"],
            Duration::from_secs(SCREENCAP_TIMEOUT_SECS),
        )?;
        Ok(Self::normalize_png_bytes(raw))
    }

    fn screencap_raw(&self, device: &str) -> Result<FrameBuffer> {
        let unsupported = self
            .raw_unsupported
            .lock()
            .map(|s| s.contains(device))
            .unwrap_or(false);

        if !unsupported {
            if let Ok(raw) = self.run_with_timeout(
                &["-s", device, "exec-out", "screencap"],
                Duration::from_secs(SCREENCAP_TIMEOUT_SECS),
            ) {
                if let Some(frame) = Self::parse_raw_rgba(&raw) {
                    return Ok(frame);
                }
                if !raw.is_empty()
                    && let Ok(mut guard) = self.raw_unsupported.lock()
                {
                    guard.insert(device.to_string());
                }
            }
        }

        let png = self.screencap_png(device)?;
        FrameBuffer::from_png_bytes(&png)
    }

    fn screencap_frame(&self, device: &str) -> Result<FrameBuffer> {
        for attempt in 0..3 {
            match self.screencap_raw(device) {
                Ok(frame) => return Ok(frame),
                Err(e) => {
                    if attempt == 2 {
                        return Err(e);
                    }
                    let _ = self.reconnect(device);
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
        }
        Err(CoreError::Adb("Screencap thất bại".into()))
    }

    fn tap(&self, device: &str, x: i32, y: i32) -> Result<()> {
        self.shell(device, &format!("input tap {x} {y}")).map(|_| ())
    }

    fn swipe(&self, device: &str, x1: i32, y1: i32, x2: i32, y2: i32, duration_ms: u32)
    -> Result<()> {
        self.shell(device, &format!("input swipe {x1} {y1} {x2} {y2} {duration_ms}"))
            .map(|_| ())
    }

    fn input_text(&self, device: &str, text: &str) -> Result<()> {
        self.shell(device, &format!("input text {}", text.replace(' ', "%s")))
            .map(|_| ())
    }

    fn key_event(&self, device: &str, keycode: u32) -> Result<()> {
        self.shell(device, &format!("input keyevent {keycode}"))
            .map(|_| ())
    }

    fn start_app(&self, device: &str, package: &str) -> Result<()> {
        self.shell(
            device,
            &format!("monkey -p {package} -c android.intent.category.LAUNCHER 1"),
        )
        .map(|_| ())
    }

    fn stop_app(&self, device: &str, package: &str) -> Result<()> {
        self.shell(device, &format!("am force-stop {package}"))
            .map(|_| ())
    }
}
