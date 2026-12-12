use std::path::Path;

use transfer_rss::config::{AppSettings, InstanceConfigMap};

#[test]
fn example_settings_parse() {
    let text = std::fs::read_to_string(Path::new("config/settings.example.json")).unwrap();
    let s: AppSettings = serde_json::from_str(&text).unwrap();
    assert_eq!(s.resolution.width, 1280);
    assert_eq!(s.transfer_resources.len(), 4);
}

#[test]
fn example_instances_parse() {
    let text = std::fs::read_to_string(Path::new("config/instances.example.json")).unwrap();
    let m: InstanceConfigMap = serde_json::from_str(&text).unwrap();
    assert!(m.contains_key("example_instance"));
}

#[test]
fn default_settings_roundtrip() {
    let s = AppSettings::default();
    let json = serde_json::to_string(&s).unwrap();
    let back: AppSettings = serde_json::from_str(&json).unwrap();
    assert_eq!(back.game_package, s.game_package);
    assert_eq!(back.mumu_path, s.mumu_path);
}

#[test]
fn legacy_emulator_fields_ignored_on_load() {
    let legacy = r#"{
        "emulator_type": "ldplayer",
        "bluestacks_path": "C:\\Program Files\\BlueStacks_nxt",
        "ldplayer_path": "C:\\LDPlayer\\LDPlayer14",
        "mumu_path": "C:\\Program Files\\Netease\\MuMuPlayer",
        "game_package": "com.lilithgame.roc.gp"
    }"#;
    let parsed: AppSettings = serde_json::from_str(legacy).unwrap();
    assert_eq!(parsed.mumu_path, "C:\\Program Files\\Netease\\MuMuPlayer");
    assert_eq!(parsed.game_package, "com.lilithgame.roc.gp");
}
