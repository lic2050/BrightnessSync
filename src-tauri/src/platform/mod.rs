use serde::Serialize;
use std::path::Path;
use std::sync::mpsc::Sender;

#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(target_os = "windows")]
pub mod windows;

/// 显示器对外信息模型（用于 UI 展示与状态同步）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorInfoItem {
    pub device_key: String,
    pub friendly_name: String,
    pub display_name: String,
    pub hw_min: u32,
    pub hw_max: u32,
    pub current_percent: i32,
    pub is_ddc_supported: bool,
    pub is_primary: bool,
    pub is_builtin: bool,
}

/// 平台能力声明，决定前端展示哪些触发源与设置项。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformCapabilities {
    pub platform: String,
    pub has_builtin_display: bool,
    pub supports_hid_consumer: bool,
    pub supports_power_brightness: bool,
    pub raw_input_registered: bool,
}

/// 平台底层向调度层推送的事件。
#[derive(Debug, Clone)]
pub enum PlatformEvent {
    BuiltinBrightnessChanged(i32),
    BrightnessStepRequested(i32),
    SystemPowerBrightnessChanged(i32),
    DisplayConfigurationChanged { woke_from_sleep: bool },
    HidConsumerKeyDetected { usage_page: u16, usage: u16 },
    ShowSettingsRequested,
}

/// 平台硬件与系统桥接抽象（在独立工作线程与监听线程中运行）。
pub trait PlatformBackend: Send {
    /// 枚举当前在线显示器及硬件句柄，并返回只读快照列表。
    fn enumerate_monitors(&mut self, prefer_low_level_keys: &[String]) -> Vec<MonitorInfoItem>;

    /// 向指定显示器写入目标亮度百分比（0..=100）；返回是否成功以及是否发现需要切到低阶 VCP。
    fn write_monitor_brightness(
        &mut self,
        device_key: &str,
        target_percent: i32,
        force_low_level_fallback: bool,
    ) -> Result<bool, i32>;

    /// 读取当前活跃内置屏亮度（仅 macOS 笔记本有效）。
    fn read_builtin_brightness(&self) -> Option<i32>;

    /// 直通写入内置屏亮度（不做比例映射；同时设置防回环窗口）。
    fn write_builtin_brightness(&self, percent: i32) -> bool;

    /// 读取系统电源计划亮度（仅 Windows 有效）。
    fn read_system_power_brightness(&self) -> Option<i32>;

    /// 写回系统电源计划亮度（仅 Windows 有效，含自写抑制窗口）。
    fn write_system_power_brightness(&self, percent: i32);

    /// 返回当前平台能力。
    fn capabilities(&self, monitors: &[MonitorInfoItem]) -> PlatformCapabilities;

    /// 更新桥接层配置镜像（如 HID Consumer 键值、电源监听开关等）。
    fn update_config_snapshot(&mut self, enable_consumer_keys: bool, up_usage: u16, down_usage: u16, listen_power: bool, write_power: bool);
}

pub fn create_platform_backend(
    event_tx: Option<Sender<PlatformEvent>>,
    enable_consumer_keys: bool,
    up_usage: u16,
    down_usage: u16,
    listen_power: bool,
    write_power: bool,
) -> Box<dyn PlatformBackend> {
    #[cfg(target_os = "macos")]
    {
        let _ = (
            enable_consumer_keys,
            up_usage,
            down_usage,
            listen_power,
            write_power,
        );
        Box::new(macos::MacosBackend::new(event_tx))
    }
    #[cfg(target_os = "windows")]
    {
        let _ = ();
        Box::new(windows::WindowsBackend::new(
            event_tx,
            enable_consumer_keys,
            up_usage,
            down_usage,
            listen_power,
            write_power,
        ))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        compile_error!("BrightnessSync currently supports macOS and Windows only.");
    }
}

/// 在系统文件管理器中打开配置目录。
pub fn open_directory_in_file_manager(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(path).spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer.exe").arg(path).spawn();
    }
}

/// 打开系统的开机自启 / 登录项管理页面。
pub fn open_login_items_settings() {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open")
            .arg("x-apple.systempreferences:com.apple.LoginItems-Settings.extension")
            .spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer.exe")
            .arg("ms-settings:startupapps")
            .spawn();
    }
}
