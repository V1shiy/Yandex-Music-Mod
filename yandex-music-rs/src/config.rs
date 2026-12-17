use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::crypto::{generate_uuid_v4, sha256_hex};
use crate::json::JsonValue;

pub const APP_VERSION: &str = "5.113.2";
pub const APP_BRANCH: &str = "c08ee1f6b89a54c325f925c45a52fbdc6565594d";

#[derive(Debug, Clone)]
pub struct WindowBounds {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
}

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub uuid: String,
    pub device_id: String,
    pub close_to_tray: bool,
    pub has_recently_launched: bool,
    pub tracks_availability_updated_at: Option<u64>,
    pub repository_meta_updated_at: Option<u64>,
    pub window_bounds: Option<WindowBounds>,
}

impl AppConfig {
    pub fn config_dir() -> PathBuf {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("YandexMusicRs")
    }

    pub fn webview_data_dir() -> PathBuf {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(Self::config_dir)
            .join("YandexMusicRs")
            .join("WebView2")
    }

    pub fn config_path() -> PathBuf {
        Self::config_dir().join("config.json")
    }

    pub fn load_or_create() -> Self {
        let path = Self::config_path();
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(val) = JsonValue::parse(&raw) {
                if let Some(cfg) = Self::from_json(&val) {
                    return cfg;
                }
            }
        }
        let cfg = Self::new_generated();
        let _ = cfg.save();
        cfg
    }

    pub fn new_generated() -> Self {
        let uuid = generate_uuid_v4();
        let device_id = generate_device_id(&uuid);
        Self {
            uuid,
            device_id,
            close_to_tray: true,
            has_recently_launched: false,
            tracks_availability_updated_at: None,
            repository_meta_updated_at: None,
            window_bounds: None,
        }
    }

    pub fn from_json(v: &JsonValue) -> Option<Self> {
        let uuid = v.get("uuid")?.as_str()?.to_string();
        let device_id = v.get("device_id")?.as_str()?.to_string();
        if uuid.is_empty() || device_id.is_empty() {
            return None;
        }
        let close_to_tray = v.get("close_to_tray").and_then(|x| x.as_bool()).unwrap_or(true);
        let has_recently_launched = v
            .get("has_recently_launched")
            .and_then(|x| x.as_bool())
            .unwrap_or(false);
        let tracks_availability_updated_at =
            v.get("tracks_availability_updated_at").and_then(|x| x.as_u64());
        let repository_meta_updated_at =
            v.get("repository_meta_updated_at").and_then(|x| x.as_u64());
        let window_bounds = v.get("window_bounds").and_then(|b| {
            Some(WindowBounds {
                x: b.get("x")?.as_i32()?,
                y: b.get("y")?.as_i32()?,
                width: b.get("width")?.as_i32()?,
                height: b.get("height")?.as_i32()?,
                maximized: b.get("maximized").and_then(|m| m.as_bool()).unwrap_or(false),
            })
        });

        Some(Self {
            uuid,
            device_id,
            close_to_tray,
            has_recently_launched,
            tracks_availability_updated_at,
            repository_meta_updated_at,
            window_bounds,
        })
    }

    pub fn to_json(&self) -> JsonValue {
        let mut map = BTreeMap::new();
        map.insert("uuid".into(), JsonValue::Str(self.uuid.clone()));
        map.insert("device_id".into(), JsonValue::Str(self.device_id.clone()));
        map.insert("close_to_tray".into(), JsonValue::Bool(self.close_to_tray));
        map.insert(
            "has_recently_launched".into(),
            JsonValue::Bool(self.has_recently_launched),
        );
        if let Some(ts) = self.tracks_availability_updated_at {
            map.insert("tracks_availability_updated_at".into(), JsonValue::Number(ts as f64));
        }
        if let Some(ts) = self.repository_meta_updated_at {
            map.insert("repository_meta_updated_at".into(), JsonValue::Number(ts as f64));
        }
        if let Some(b) = &self.window_bounds {
            let mut bm = BTreeMap::new();
            bm.insert("x".into(), JsonValue::Number(b.x as f64));
            bm.insert("y".into(), JsonValue::Number(b.y as f64));
            bm.insert("width".into(), JsonValue::Number(b.width as f64));
            bm.insert("height".into(), JsonValue::Number(b.height as f64));
            bm.insert("maximized".into(), JsonValue::Bool(b.maximized));
            map.insert("window_bounds".into(), JsonValue::Object(bm));
        }
        JsonValue::Object(map)
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&Self::config_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create config dir {}: {e}", parent.display()))?;
        }
        fs::write(path, self.to_json().to_json_string())
            .map_err(|e| format!("Failed to write config {}: {e}", path.display()))
    }

    pub fn device_info_json(&self) -> JsonValue {
        let mut map = BTreeMap::new();
        map.insert("manufacturer".into(), JsonValue::Str(String::new()));
        map.insert("model".into(), JsonValue::Str(String::new()));
        map.insert("uuid".into(), JsonValue::Str(self.uuid.clone()));
        map.insert("os".into(), JsonValue::Str("win32".into()));
        map.insert("os_version".into(), JsonValue::Str(String::new()));
        map.insert("device_id".into(), JsonValue::Str(self.device_id.clone()));
        map.insert("clid".into(), JsonValue::Number(0.0));
        JsonValue::Object(map)
    }

    pub fn device_hostname() -> String {
        let raw = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| "desktop".to_string());
        raw.chars().take(50).collect::<String>().trim().to_string()
    }
}

pub fn generate_device_id(seed_uuid: &str) -> String {
    let host = AppConfig::device_hostname();
    let input = format!("{host},win32,x86_64,{seed_uuid}");
    sha256_hex(input.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults_and_roundtrip() {
        let cfg = AppConfig::new_generated();
        assert!(cfg.close_to_tray);
        assert_eq!(cfg.device_id.len(), 64);

        let raw = cfg.to_json().to_json_string();
        let parsed = AppConfig::from_json(&JsonValue::parse(&raw).unwrap()).unwrap();
        assert_eq!(parsed.uuid, cfg.uuid);
        assert_eq!(parsed.device_id, cfg.device_id);
        assert!(parsed.close_to_tray);
    }
}
