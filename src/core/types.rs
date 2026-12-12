use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Region {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResourceType {
    Food,
    Wood,
    Stone,
    Gold,
}

impl ResourceType {
    pub const ALL: [ResourceType; 4] = [Self::Food, Self::Wood, Self::Stone, Self::Gold];

    /// Tên tiếng Việt.
    pub fn label_vi(self) -> &'static str {
        match self {
            Self::Food => "Lương thực",
            Self::Wood => "Gỗ",
            Self::Stone => "Đá",
            Self::Gold => "Vàng",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GameState {
    #[default]
    Unknown,
    HomeScreen,
    WorldMap,
    Popup,
    CaptchaVerify,
    Loading,
    Disconnected,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceInfo {
    pub id: String,
    pub name: String,
    pub display_name: String,
    pub adb_port: Option<u16>,
    pub device_id: Option<String>,
    pub running: bool,
}
