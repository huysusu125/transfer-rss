use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("lỗi cấu hình: {0}")]
    Config(String),
    #[error("lỗi I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("lỗi ADB: {0}")]
    Adb(String),
    #[error("lỗi giả lập: {0}")]
    Emulator(String),
    #[error("lỗi nhận diện ảnh: {0}")]
    Vision(String),
    #[error("lỗi OCR: {0}")]
    Ocr(String),
    #[error("lỗi tác vụ: {0}")]
    Task(String),
    #[error("đã bị huỷ")]
    Cancelled,
    #[error("chưa được cài đặt: {0}")]
    NotImplemented(&'static str),
}

pub type Result<T> = std::result::Result<T, CoreError>;
