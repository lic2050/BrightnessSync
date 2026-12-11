use chrono::Local;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::PathBuf;

fn default_true() -> bool {
    true
}

fn default_false() -> bool {
    false
}

fn default_zero_i32() -> i32 {
    0
}

fn default_hundred_i32() -> i32 {
    100
}

pub const DEFAULT_STEP_PERCENT: i32 = 5;

fn default_master() -> i32 {
    80
}

fn default_show_osd() -> bool {
    true
}

fn default_consumer_up() -> u16 {
    0x006F
}

fn default_consumer_down() -> u16 {
    0x0070
}

fn default_hotkey_up() -> String {
    "CommandOrControl+Alt+Up".to_string()
}

fn default_hotkey_down() -> String {
    "CommandOrControl+Alt+Down".to_string()
}

fn default_win_mod() -> u32 {
    0x0002 | 0x0001
}

fn default_win_vk_up() -> u32 {
    0x26
}

fn default_win_vk_down() -> u32 {
    0x28
}

/// 单台显示器的亮度映射配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MonitorMapping {
    #[serde(default)]
    pub device_key: String,
    #[serde(default)]
    pub friendly_name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_zero_i32")]
    pub min_brightness: i32,
    #[serde(default = "default_hundred_i32")]
    pub max_brightness: i32,
}

impl Default for MonitorMapping {
    fn default() -> Self {
        Self {
            device_key: String::new(),
            friendly_name: String::new(),
            enabled: true,
            min_brightness: 0,
            max_brightness: 100,
        }
    }
}

impl MonitorMapping {
    /// 按线性区间将主亮度百分比映射为该显示器目标百分比。
    pub fn map_brightness(&self, master_percent: i32) -> i32 {
        let m = master_percent.clamp(0, 100) as f64;
        let min = self.min_brightness.clamp(0, 100) as f64;
        let max = self.max_brightness.clamp(0, 100) as f64;
        let val = min + (m / 100.0) * (max - min);
        (val.round() as i32).clamp(0, 100)
    }
}

/// 应用全局配置，沿用 PascalCase 字段以兼容历史 Windows 配置文件。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct AppConfig {
    #[serde(default = "default_master")]
    pub master_brightness: i32,
    #[serde(default = "default_show_osd")]
    pub show_osd: bool,
    #[serde(default = "default_true")]
    pub show_tray_icon: bool,
    #[serde(default = "default_false")]
    pub autostart_guide_dismissed: bool,

    // macOS 内置屏与休眠唤醒同步选项
    #[serde(default = "default_true")]
    pub follow_builtin_brightness: bool,
    #[serde(default = "default_true")]
    pub resync_on_wake: bool,

    // Windows HID Consumer 硬件亮度键配置
    #[serde(default = "default_true")]
    pub enable_consumer_keys: bool,
    #[serde(default = "default_consumer_up")]
    pub consumer_up_usage: u16,
    #[serde(default = "default_consumer_down")]
    pub consumer_down_usage: u16,

    // 全局快捷键配置（跨平台 Tauri 加速键 + 旧版 Win32 字段向后兼容）
    #[serde(default = "default_false")]
    pub enable_custom_hotkeys: bool,
    #[serde(default = "default_hotkey_up")]
    pub hotkey_up: String,
    #[serde(default = "default_hotkey_down")]
    pub hotkey_down: String,
    #[serde(default = "default_win_mod")]
    pub hotkey_up_modifiers: u32,
    #[serde(default = "default_win_vk_up")]
    pub hotkey_up_vk: u32,
    #[serde(default = "default_win_mod")]
    pub hotkey_down_modifiers: u32,
    #[serde(default = "default_win_vk_down")]
    pub hotkey_down_vk: u32,

    // Windows 电源计划亮度双向同步选项
    #[serde(default = "default_true")]
    pub listen_power_brightness: bool,
    #[serde(default = "default_true")]
    pub write_power_brightness: bool,

    #[serde(default)]
    pub monitors: Vec<MonitorMapping>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            master_brightness: default_master(),
            show_osd: default_show_osd(),
            show_tray_icon: true,
            autostart_guide_dismissed: false,
            follow_builtin_brightness: true,
            resync_on_wake: true,
            enable_consumer_keys: true,
            consumer_up_usage: default_consumer_up(),
            consumer_down_usage: default_consumer_down(),
            enable_custom_hotkeys: false,
            hotkey_up: default_hotkey_up(),
            hotkey_down: default_hotkey_down(),
            hotkey_up_modifiers: default_win_mod(),
            hotkey_up_vk: default_win_vk_up(),
            hotkey_down_modifiers: default_win_mod(),
            hotkey_down_vk: default_win_vk_down(),
            listen_power_brightness: true,
            write_power_brightness: true,
            monitors: Vec::new(),
        }
    }
}

impl AppConfig {
    /// 获取或创建指定显示器的比例映射，并同步刷新友好名称。
    pub fn get_or_create_mapping(
        &mut self,
        device_key: &str,
        friendly_name: &str,
    ) -> &mut MonitorMapping {
        let idx = self
            .monitors
            .iter()
            .position(|m| m.device_key.eq_ignore_ascii_case(device_key));

        if let Some(i) = idx {
            if !friendly_name.is_empty() {
                self.monitors[i].friendly_name = friendly_name.to_string();
            }
            return &mut self.monitors[i];
        }

        self.monitors.push(MonitorMapping {
            device_key: device_key.to_string(),
            friendly_name: friendly_name.to_string(),
            enabled: true,
            min_brightness: 0,
            max_brightness: 100,
        });
        let last = self.monitors.len() - 1;
        &mut self.monitors[last]
    }
}

pub fn config_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(local).join("BrightnessSync");
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            return PathBuf::from(profile)
                .join("AppData")
                .join("Local")
                .join("BrightnessSync");
        }
        PathBuf::from(".").join("BrightnessSync")
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("BrightnessSync");
        }
        PathBuf::from(".").join("BrightnessSync")
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            return PathBuf::from(xdg).join("BrightnessSync");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(".config").join("BrightnessSync");
        }
        PathBuf::from(".").join("BrightnessSync")
    }
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.json")
}

/// 将旧版 Windows 虚拟键码与修饰位转换为 Tauri 全局快捷键字符串。
fn legacy_win_hotkey_to_accelerator(mods: u32, vk: u32) -> Option<String> {
    if vk == 0 {
        return None;
    }
    let key = match vk {
        0x26 => "Up".to_string(),
        0x28 => "Down".to_string(),
        0x25 => "Left".to_string(),
        0x27 => "Right".to_string(),
        0x20 => "Space".to_string(),
        0x0D => "Enter".to_string(),
        0x1B => "Escape".to_string(),
        0x30..=0x39 => format!("Digit{}", (vk - 0x30)),
        0x41..=0x5A => ((vk as u8) as char).to_string(),
        0x70..=0x7B => format!("F{}", vk - 0x70 + 1),
        0xBB => "Equal".to_string(),
        0xBD => "Minus".to_string(),
        _ => return None,
    };

    let mut parts: Vec<&str> = Vec::new();
    if (mods & 0x0002) != 0 {
        parts.push("Control");
    }
    if (mods & 0x0001) != 0 {
        parts.push("Alt");
    }
    if (mods & 0x0004) != 0 {
        parts.push("Shift");
    }
    if (mods & 0x0008) != 0 {
        parts.push("Super");
    }
    if parts.is_empty() {
        return None;
    }
    Some(format!("{}+{}", parts.join("+"), key))
}

pub fn load_config() -> AppConfig {
    let path = config_path();
    let Ok(bytes) = fs::read(&path) else {
        return AppConfig::default();
    };

    // 解析原始 JSON 以便判断旧配置文件是否显式携带 HotkeyUp / HotkeyDown 字段
    let raw_val = serde_json::from_slice::<serde_json::Value>(&bytes).ok();
    let Ok(mut cfg) = serde_json::from_slice::<AppConfig>(&bytes) else {
        return AppConfig::default();
    };

    cfg.master_brightness = cfg.master_brightness.clamp(0, 100);
    if cfg.consumer_up_usage == 0 {
        cfg.consumer_up_usage = default_consumer_up();
    }
    if cfg.consumer_down_usage == 0 {
        cfg.consumer_down_usage = default_consumer_down();
    }

    if let Some(serde_json::Value::Object(map)) = raw_val {
        if !map.contains_key("HotkeyUp") && cfg.hotkey_up_vk != 0 {
            if let Some(acc) = legacy_win_hotkey_to_accelerator(cfg.hotkey_up_modifiers, cfg.hotkey_up_vk) {
                cfg.hotkey_up = acc;
            }
        }
        if !map.contains_key("HotkeyDown") && cfg.hotkey_down_vk != 0 {
            if let Some(acc) = legacy_win_hotkey_to_accelerator(cfg.hotkey_down_modifiers, cfg.hotkey_down_vk) {
                cfg.hotkey_down = acc;
            }
        }
    }

    for mon in &mut cfg.monitors {
        mon.min_brightness = mon.min_brightness.clamp(0, 100);
        mon.max_brightness = mon.max_brightness.clamp(0, 100);
    }

    cfg
}

pub fn save_config(config: &AppConfig) {
    let dir = config_dir();
    if let Err(err) = fs::create_dir_all(&dir) {
        append_log("error.log", &format!("Failed to create config dir: {err}"));
        return;
    }

    let Ok(json) = serde_json::to_string_pretty(config) else {
        return;
    };

    let target = config_path();
    let tmp = dir.join("config.json.tmp");
    if fs::write(&tmp, json.as_bytes()).is_ok() {
        if fs::rename(&tmp, &target).is_err() {
            let _ = fs::write(&target, json.as_bytes());
            let _ = fs::remove_file(&tmp);
        }
    }
}

pub fn append_log(file_name: &str, message: &str) {
    let dir = config_dir();
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join(file_name);
    let ts = Local::now().format("%Y-%m-%d %H:%M:%S");
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{ts} {message}");
    }
}
