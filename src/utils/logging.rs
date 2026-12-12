//! Khởi tạo logging bằng `tracing`.

use tracing_subscriber::EnvFilter;

/// Khởi tạo logging với mức log mặc định (có thể ghi đè bằng `RUST_LOG`).
pub fn init_logging(level: &str) {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(level));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}
