use super::{MonitorInfoItem, PlatformBackend, PlatformCapabilities, PlatformEvent};
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows_sys::core::GUID;
use windows_sys::Win32::Devices::Display::{
    DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, GetVCPFeatureAndVCPFeatureReply, SetMonitorBrightness,
    SetVCPFeature, PHYSICAL_MONITOR,
};
use windows_sys::Win32::Foundation::{
    BOOL, HANDLE, HLOCAL, HWND, LPARAM, LRESULT, RECT, TRUE, WPARAM, LocalFree,
};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, DISPLAY_DEVICEW, HDC, HMONITOR,
    MONITORINFOEXW,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Power::{
    PowerGetActiveScheme, PowerReadACValueIndex, PowerSetActiveScheme, PowerSettingRegisterNotification,
    PowerSettingUnregisterNotification, PowerWriteACValueIndex, PowerWriteDCValueIndex,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE,
    KEY_READ, REG_BINARY,
};
use windows_sys::Win32::UI::Input::{
    GetRawInputData, GetRawInputDeviceInfoW, RegisterRawInputDevices, HRAWINPUT, RAWINPUTDEVICE,
    RAWINPUTHEADER, RIDEV_INPUTSINK, RIDI_PREPARSEDDATA, RID_INPUT, RIM_TYPEHID,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, KillTimer,
    PostMessageW, RegisterClassExW, SetTimer, TranslateMessage, DEVICE_NOTIFY_WINDOW_HANDLE, MSG,
    PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_POWERSETTINGCHANGE, WM_APP, WM_DESTROY,
    WM_DISPLAYCHANGE, WM_INPUT, WM_POWERBROADCAST, WM_TIMER, WNDCLASSEXW,
};

const VCP_LUMINANCE: u8 = 0x10;
const WM_APP_STOP_BRIDGE: u32 = WM_APP + 10;
const REPEAT_TIMER_ID: usize = 1;
const HIDP_STATUS_SUCCESS: i32 = 0x0011_0000;
const HIDP_INPUT: i32 = 0;

// GUID_DEVICE_POWER_POLICY_VIDEO_BRIGHTNESS
const GUID_VIDEO_BRIGHTNESS: GUID = GUID {
    data1: 0xaded5e82,
    data2: 0xb909,
    data3: 0x4619,
    data4: [0x99, 0x49, 0xf5, 0xd7, 0x1d, 0xac, 0x0b, 0xcb],
};

// GUID_VIDEO_SUBGROUP
const GUID_SUB_VIDEO: GUID = GUID {
    data1: 0x7516b95f,
    data2: 0xf776,
    data3: 0x4464,
    data4: [0x8c, 0x53, 0x06, 0x16, 0x7f, 0x40, 0xcc, 0x99],
};

#[repr(C)]
struct HIDP_CAPS {
    usage: u16,
    usage_page: u16,
    input_report_byte_length: u16,
    output_report_byte_length: u16,
    feature_report_byte_length: u16,
    reserved: [u16; 17],
    number_link_collection_nodes: u16,
    number_input_button_caps: u16,
    number_input_value_caps: u16,
    number_input_data_indices: u16,
    number_output_button_caps: u16,
    number_output_value_caps: u16,
    number_output_data_indices: u16,
    number_feature_button_caps: u16,
    number_feature_value_caps: u16,
    number_feature_data_indices: u16,
}

#[repr(C)]
struct POWERBROADCAST_SETTING {
    power_setting: GUID,
    data_length: u32,
    data: [u8; 1],
}

#[link(name = "hid")]
extern "system" {
    fn HidP_GetCaps(preparsed_data: *const c_void, capabilities: *mut HIDP_CAPS) -> i32;
    fn HidP_GetUsages(
        report_type: i32,
        usage_page: u16,
        link_collection: u16,
        usage_list: *mut u16,
        usage_length: *mut u32,
        preparsed_data: *const c_void,
        report: *mut u8,
        report_length: u32,
    ) -> i32;
}

// --- 辅助工具 ---

fn utf16_to_string(slice: &[u16]) -> String {
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf16_lossy(&slice[..end]).trim().to_string()
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn normalize_device_key(device_id: &str, fallback: &str) -> String {
    if device_id.is_empty() {
        return if fallback.is_empty() {
            "UNKNOWN".to_string()
        } else {
            fallback.to_string()
        };
    }

    let mut s = device_id;
    if let Some(rest) = s.strip_prefix(r"\\?\DISPLAY#") {
        s = rest;
    } else if s.len() >= 12 && s[..12].eq_ignore_ascii_case(r"\\?\DISPLAY#") {
        s = &s[12..];
    } else if s.len() >= 8 && s[..8].eq_ignore_ascii_case(r"DISPLAY\") {
        s = &s[8..];
    }

    if let Some(idx) = s.find("#{") {
        s = &s[..idx];
    }

    s.replace('#', r"\").to_ascii_uppercase()
}

/// 从注册表 EDID 解析显示器友好名称（替代慢速 WMI COM 查询，键名归一化规则完全一致）。
fn query_registry_friendly_names() -> HashMap<String, String> {
    let mut map = HashMap::new();
    let subkey = to_wide_null(r"SYSTEM\CurrentControlSet\Enum\DISPLAY");
    let mut h_display: HKEY = ptr::null_mut();
    unsafe {
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_READ, &mut h_display) != 0 {
            return map;
        }
        let mut idx1 = 0u32;
        loop {
            let mut model_buf = [0u16; 256];
            let mut model_len = model_buf.len() as u32;
            if RegEnumKeyExW(
                h_display,
                idx1,
                model_buf.as_mut_ptr(),
                &mut model_len,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            ) != 0
            {
                break;
            }
            idx1 += 1;
            let model_name = utf16_to_string(&model_buf[..model_len as usize]);
            let model_w = to_wide_null(&model_name);
            let mut h_model: HKEY = ptr::null_mut();
            if RegOpenKeyExW(h_display, model_w.as_ptr(), 0, KEY_READ, &mut h_model) != 0 {
                continue;
            }

            let mut idx2 = 0u32;
            loop {
                let mut inst_buf = [0u16; 256];
                let mut inst_len = inst_buf.len() as u32;
                if RegEnumKeyExW(
                    h_model,
                    idx2,
                    inst_buf.as_mut_ptr(),
                    &mut inst_len,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                ) != 0
                {
                    break;
                }
                idx2 += 1;
                let inst_name = utf16_to_string(&inst_buf[..inst_len as usize]);
                let dp_sub = to_wide_null(&format!(r"{inst_name}\Device Parameters"));
                let mut h_dp: HKEY = ptr::null_mut();
                if RegOpenKeyExW(h_model, dp_sub.as_ptr(), 0, KEY_READ, &mut h_dp) != 0 {
                    continue;
                }

                let edid_val = to_wide_null("EDID");
                let mut reg_type = 0u32;
                let mut edid_buf = [0u8; 512];
                let mut edid_len = edid_buf.len() as u32;
                let rc = RegQueryValueExW(
                    h_dp,
                    edid_val.as_ptr(),
                    ptr::null_mut(),
                    &mut reg_type,
                    edid_buf.as_mut_ptr(),
                    &mut edid_len,
                );
                RegCloseKey(h_dp);

                if rc == 0 && reg_type == REG_BINARY && edid_len >= 128 {
                    if let Some(name) = parse_edid_friendly_name(&edid_buf[..edid_len as usize]) {
                        let key = format!(r"{model_name}\{inst_name}").to_ascii_uppercase();
                        map.insert(key, name);
                    }
                }
            }
            RegCloseKey(h_model);
        }
        RegCloseKey(h_display);
    }
    map
}

fn parse_edid_friendly_name(edid: &[u8]) -> Option<String> {
    // EDID 1.x 标准 4 个 18 字节描述符起始偏移为 54, 72, 90, 108
    for offset in [54usize, 72, 90, 108] {
        if offset + 18 > edid.len() {
            continue;
        }
        let block = &edid[offset..offset + 18];
        if block[0] == 0 && block[1] == 0 && block[2] == 0 && block[3] == 0xFC {
            let raw = &block[5..18];
            let s: String = raw
                .iter()
                .take_while(|&&b| b != 0x0A && b != 0x00)
                .map(|&b| b as char)
                .collect();
            let trimmed = s.trim().to_string();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

fn lookup_friendly_name(names: &HashMap<String, String>, norm_key: &str) -> Option<String> {
    let upper = norm_key.to_ascii_uppercase();
    if let Some(v) = names.get(&upper) {
        return Some(v.clone());
    }
    for (k, v) in names {
        if upper.starts_with(k) || k.starts_with(&upper) {
            return Some(v.clone());
        }
    }
    None
}

// --- DDC/CI 物理目标 ---

struct WinPhysicalTarget {
    device_key: String,
    friendly_name: String,
    display_name: String,
    raw_struct: PHYSICAL_MONITOR,
    hw_min: u32,
    hw_max: u32,
    current_percent: i32,
    is_ddc_supported: bool,
    use_low_level_vcp: bool,
    is_primary: bool,
}

unsafe impl Send for WinPhysicalTarget {}

struct EnumContext {
    names: HashMap<String, String>,
    prefer_low_level: HashSet<String>,
    targets: Vec<WinPhysicalTarget>,
}

unsafe extern "system" fn enum_monitor_proc(
    h_monitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let ctx = &mut *(lparam as *mut EnumContext);

    let mut mi: MONITORINFOEXW = std::mem::zeroed();
    mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(h_monitor, (&mut mi as *mut MONITORINFOEXW).cast()) == 0 {
        return TRUE;
    }

    let is_primary = (mi.monitorInfo.dwFlags & 1) != 0;
    let gdi_device = utf16_to_string(&mi.szDevice);

    let mut dd: DISPLAY_DEVICEW = std::mem::zeroed();
    dd.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
    let mut device_id = String::new();
    let mut device_string = String::new();
    if EnumDisplayDevicesW(mi.szDevice.as_ptr(), 0, &mut dd, 0x0000_0001) != 0 {
        device_id = utf16_to_string(&dd.DeviceID);
        device_string = utf16_to_string(&dd.DeviceString);
    } else {
        dd.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
        if EnumDisplayDevicesW(mi.szDevice.as_ptr(), 0, &mut dd, 0) != 0 {
            device_id = utf16_to_string(&dd.DeviceID);
            device_string = utf16_to_string(&dd.DeviceString);
        }
    }

    let norm_key = normalize_device_key(&device_id, &gdi_device);
    let friendly = lookup_friendly_name(&ctx.names, &norm_key).unwrap_or_else(|| {
        if !device_string.is_empty() {
            device_string
        } else {
            gdi_device.clone()
        }
    });

    let mut count: u32 = 0;
    if GetNumberOfPhysicalMonitorsFromHMONITOR(h_monitor, &mut count) != 0 && count > 0 {
        let mut arr: Vec<PHYSICAL_MONITOR> = vec![std::mem::zeroed(); count as usize];
        if GetPhysicalMonitorsFromHMONITOR(h_monitor, count, arr.as_mut_ptr()) != 0 {
            for (i, pm) in arr.into_iter().enumerate() {
                let key = if count == 1 {
                    norm_key.clone()
                } else {
                    format!("{norm_key}#{i}")
                };

                let mut use_low_level = ctx.prefer_low_level.contains(&key.to_ascii_uppercase());
                let mut min = 0u32;
                let mut cur = 0u32;
                let mut max = 100u32;
                let ok = probe_brightness_with_retry(
                    pm.hPhysicalMonitor,
                    &mut use_low_level,
                    &mut min,
                    &mut cur,
                    &mut max,
                );

                let pct = if ok && max > min {
                    (((cur - min) as f64 / (max - min) as f64) * 100.0).round() as i32
                } else {
                    0
                }
                .clamp(0, 100);

                if !ok {
                    crate::config::append_log(
                        "ddc.log",
                        &format!("Refresh probe failed for {friendly} ({key})"),
                    );
                }

                ctx.targets.push(WinPhysicalTarget {
                    device_key: key,
                    friendly_name: friendly.clone(),
                    display_name: gdi_device.clone(),
                    raw_struct: pm,
                    hw_min: min,
                    hw_max: max,
                    current_percent: pct,
                    is_ddc_supported: ok && max > min,
                    use_low_level_vcp: use_low_level,
                    is_primary,
                });
            }
        }
    }

    TRUE
}

fn probe_brightness_with_retry(
    h_monitor: HANDLE,
    use_low_level: &mut bool,
    min: &mut u32,
    cur: &mut u32,
    max: &mut u32,
) -> bool {
    *min = 0;
    *cur = 0;
    *max = 100;

    for _ in 0..3 {
        unsafe {
            if !*use_low_level
                && GetMonitorBrightness(h_monitor, min, cur, max) != 0
                && *max > *min
            {
                return true;
            }

            let mut v_type = 0i32;
            let mut v_cur = 0u32;
            let mut v_max = 0u32;
            if GetVCPFeatureAndVCPFeatureReply(
                h_monitor,
                VCP_LUMINANCE,
                &mut v_type,
                &mut v_cur,
                &mut v_max,
            ) != 0
                && v_max > 0
            {
                *min = 0;
                *cur = v_cur;
                *max = v_max;
                *use_low_level = true;
                return true;
            }

            if !*use_low_level
                && GetMonitorBrightness(h_monitor, min, cur, max) != 0
                && *max > *min
            {
                return true;
            }
        }
        thread::sleep(Duration::from_millis(35));
    }
    false
}

// --- 隐藏消息窗口桥接线程（HID + 电源计划亮度 + 热插拔） ---

struct BridgeConfigSnapshot {
    enable_consumer_keys: bool,
    consumer_up_usage: u16,
    consumer_down_usage: u16,
    listen_power_brightness: bool,
    write_power_brightness: bool,
}

struct PowerWriteGuard {
    last_written_power_value: i32,
    suppress_until: Instant,
}

struct BridgeShared {
    event_tx: Option<Sender<PlatformEvent>>,
    cfg: Mutex<BridgeConfigSnapshot>,
    power_guard: Mutex<PowerWriteGuard>,
    raw_input_registered: AtomicBool,
    hwnd: Mutex<isize>,
}

struct WindowBridgeState {
    shared: Arc<BridgeShared>,
    power_notify_handle: *mut c_void,
    ignore_initial_power_notify: bool,
    active_usages_by_device: HashMap<isize, HashSet<u16>>,
    preparsed_cache: HashMap<isize, Vec<u8>>,
    held_direction: i32,
    hold_start: Instant,
}

fn guid_eq(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

impl WindowBridgeState {
    fn handle_power_broadcast(&mut self, lparam: LPARAM) {
        if lparam == 0 {
            return;
        }
        unsafe {
            let setting = &*(lparam as *const POWERBROADCAST_SETTING);
            if !guid_eq(&setting.power_setting, &GUID_VIDEO_BRIGHTNESS) || setting.data_length < 4 {
                return;
            }
            let data_ptr = setting.data.as_ptr() as *const i32;
            let pct = ptr::read_unaligned(data_ptr).clamp(0, 100);

            if self.ignore_initial_power_notify {
                self.ignore_initial_power_notify = false;
                return;
            }

            {
                let guard = self.shared.power_guard.lock().unwrap();
                if Instant::now() <= guard.suppress_until && pct == guard.last_written_power_value
                {
                    return;
                }
            }

            let listen = self.shared.cfg.lock().unwrap().listen_power_brightness;
            if listen {
                if let Some(tx) = &self.shared.event_tx {
                    let _ = tx.send(PlatformEvent::SystemPowerBrightnessChanged(pct));
                }
            }
        }
    }

    fn handle_raw_input(&mut self, hwnd: HWND, h_raw_input: LPARAM) {
        unsafe {
            let mut size: u32 = 0;
            let header_size = std::mem::size_of::<RAWINPUTHEADER>() as u32;
            if GetRawInputData(
                h_raw_input as HRAWINPUT,
                RID_INPUT,
                ptr::null_mut(),
                &mut size,
                header_size,
            ) != 0
                || size == 0
            {
                return;
            }

            let mut buf = vec![0u8; size as usize];
            if GetRawInputData(
                h_raw_input as HRAWINPUT,
                RID_INPUT,
                buf.as_mut_ptr().cast(),
                &mut size,
                header_size,
            ) != size
            {
                return;
            }

            let header = ptr::read_unaligned(buf.as_ptr() as *const RAWINPUTHEADER);
            if header.dwType != RIM_TYPEHID {
                return;
            }

            let h_dev = header.hDevice as isize;
            let Some(preparsed) = self.get_preparsed_data(header.hDevice) else {
                return;
            };

            let raw_hid_offset = header_size as usize;
            if raw_hid_offset + 8 > buf.len() {
                return;
            }
            let dw_size_hid =
                u32::from_ne_bytes(buf[raw_hid_offset..raw_hid_offset + 4].try_into().unwrap());
            let dw_count = u32::from_ne_bytes(
                buf[raw_hid_offset + 4..raw_hid_offset + 8]
                    .try_into()
                    .unwrap(),
            );
            let data_offset = raw_hid_offset + 8;

            if dw_size_hid == 0
                || dw_count == 0
                || data_offset + (dw_size_hid as usize * dw_count as usize) > buf.len()
            {
                return;
            }

            let mut caps: HIDP_CAPS = std::mem::zeroed();
            if HidP_GetCaps(preparsed.as_ptr().cast(), &mut caps) != HIDP_STATUS_SUCCESS {
                return;
            }

            for i in 0..dw_count as usize {
                let start = data_offset + i * dw_size_hid as usize;
                let mut report = buf[start..start + dw_size_hid as usize].to_vec();

                let mut usage_count = caps.number_input_button_caps.max(8) as u32;
                let mut usages = vec![0u16; usage_count as usize];

                let status = HidP_GetUsages(
                    HIDP_INPUT,
                    0x0C,
                    0,
                    usages.as_mut_ptr(),
                    &mut usage_count,
                    preparsed.as_ptr().cast(),
                    report.as_mut_ptr(),
                    dw_size_hid,
                );

                if status == HIDP_STATUS_SUCCESS {
                    self.process_consumer_usages(hwnd, h_dev, &usages[..usage_count as usize]);
                }
            }
        }
    }

    fn get_preparsed_data(&mut self, h_device: HANDLE) -> Option<Vec<u8>> {
        let key = h_device as isize;
        if !self.preparsed_cache.contains_key(&key) {
            unsafe {
                let mut size: u32 = 0;
                GetRawInputDeviceInfoW(h_device, RIDI_PREPARSEDDATA, ptr::null_mut(), &mut size);
                if size == 0 {
                    return None;
                }
                let mut data = vec![0u8; size as usize];
                if GetRawInputDeviceInfoW(
                    h_device,
                    RIDI_PREPARSEDDATA,
                    data.as_mut_ptr().cast(),
                    &mut size,
                ) == u32::MAX
                {
                    return None;
                }
                self.preparsed_cache.insert(key, data);
            }
        }
        self.preparsed_cache.get(&key).cloned()
    }

    fn process_consumer_usages(&mut self, hwnd: HWND, dev_key: isize, usages: &[u16]) {
        let (enable, up_usage, down_usage) = {
            let cfg = self.shared.cfg.lock().unwrap();
            (
                cfg.enable_consumer_keys,
                cfg.consumer_up_usage,
                cfg.consumer_down_usage,
            )
        };

        let current: HashSet<u16> = usages.iter().copied().filter(|&u| u != 0).collect();
        let newly_pressed: Vec<u16> = {
            let prev = self.active_usages_by_device.get(&dev_key);
            current
                .iter()
                .copied()
                .filter(|u| prev.map_or(true, |p| !p.contains(u)))
                .collect()
        };

        for u in newly_pressed {
            if let Some(tx) = &self.shared.event_tx {
                let _ = tx.send(PlatformEvent::HidConsumerKeyDetected {
                    usage_page: 0x0C,
                    usage: u,
                });
            }
            if enable {
                if u == up_usage {
                    self.start_hold(hwnd, 1);
                } else if u == down_usage {
                    self.start_hold(hwnd, -1);
                }
            }
        }

        if self.held_direction == 1 && !current.contains(&up_usage) {
            self.stop_hold(hwnd);
        } else if self.held_direction == -1 && !current.contains(&down_usage) {
            self.stop_hold(hwnd);
        }

        self.active_usages_by_device.insert(dev_key, current);
    }

    fn start_hold(&mut self, hwnd: HWND, dir: i32) {
        self.held_direction = dir;
        self.hold_start = Instant::now();
        if let Some(tx) = &self.shared.event_tx {
            let _ = tx.send(PlatformEvent::BrightnessStepRequested(dir));
        }
        unsafe { SetTimer(hwnd, REPEAT_TIMER_ID, 75, None) };
    }

    fn stop_hold(&mut self, hwnd: HWND) {
        self.held_direction = 0;
        unsafe { KillTimer(hwnd, REPEAT_TIMER_ID) };
    }

    fn on_repeat_timer(&mut self, hwnd: HWND) {
        if self.held_direction == 0 {
            unsafe { KillTimer(hwnd, REPEAT_TIMER_ID) };
            return;
        }
        if self.hold_start.elapsed() < Duration::from_millis(380) {
            return;
        }
        if let Some(tx) = &self.shared.event_tx {
            let _ = tx.send(PlatformEvent::BrightnessStepRequested(self.held_direction));
        }
    }
}

unsafe extern "system" fn bridge_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_APP_STOP_BRIDGE {
        DestroyWindow(hwnd);
        return 0;
    }
    if msg == WM_DESTROY {
        windows_sys::Win32::UI::WindowsAndMessaging::PostQuitMessage(0);
        return 0;
    }

    let ptr = windows_sys::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(
        hwnd,
        windows_sys::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
    );
    if ptr != 0 {
        let state = &mut *(ptr as *mut WindowBridgeState);
        match msg {
            WM_INPUT => {
                state.handle_raw_input(hwnd, lparam);
            }
            WM_POWERBROADCAST => {
                let pbt = wparam as u32;
                if pbt == PBT_POWERSETTINGCHANGE {
                    state.handle_power_broadcast(lparam);
                } else if pbt == PBT_APMRESUMESUSPEND || pbt == PBT_APMRESUMEAUTOMATIC {
                    if let Some(tx) = &state.shared.event_tx {
                        let _ = tx.send(PlatformEvent::DisplayConfigurationChanged {
                            woke_from_sleep: true,
                        });
                    }
                }
            }
            WM_DISPLAYCHANGE => {
                if let Some(tx) = &state.shared.event_tx {
                    let _ = tx.send(PlatformEvent::DisplayConfigurationChanged {
                        woke_from_sleep: false,
                    });
                }
            }
            WM_TIMER => {
                if wparam == REPEAT_TIMER_ID {
                    state.on_repeat_timer(hwnd);
                }
            }
            _ => {}
        }
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}

// --- WindowsBackend 实现 ---

pub struct WindowsBackend {
    targets: Vec<WinPhysicalTarget>,
    shared: Arc<BridgeShared>,
    bridge_thread: Option<JoinHandle<()>>,
}

impl WindowsBackend {
    pub fn new(
        event_tx: Option<Sender<PlatformEvent>>,
        enable_consumer_keys: bool,
        up_usage: u16,
        down_usage: u16,
        listen_power: bool,
        write_power: bool,
    ) -> Self {
        let shared = Arc::new(BridgeShared {
            event_tx: event_tx.clone(),
            cfg: Mutex::new(BridgeConfigSnapshot {
                enable_consumer_keys,
                consumer_up_usage: up_usage,
                consumer_down_usage: down_usage,
                listen_power_brightness: listen_power,
                write_power_brightness: write_power,
            }),
            power_guard: Mutex::new(PowerWriteGuard {
                last_written_power_value: -1,
                suppress_until: Instant::now(),
            }),
            raw_input_registered: AtomicBool::new(false),
            hwnd: Mutex::new(0),
        });

        let bridge_thread = if event_tx.is_some() {
            let shared_bg = Arc::clone(&shared);
            let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<()>(1);
            let handle = thread::Builder::new()
                .name("WinBrightnessBridge".to_string())
                .spawn(move || Self::run_bridge_loop(shared_bg, ready_tx))
                .expect("failed to spawn windows bridge thread");
            let _ = ready_rx.recv_timeout(Duration::from_secs(2));
            Some(handle)
        } else {
            // 即便是 --probe 模式，也快速检测一次 RawInput 注册状态
            None
        };

        Self {
            targets: Vec::new(),
            shared,
            bridge_thread,
        }
    }

    fn run_bridge_loop(shared: Arc<BridgeShared>, ready_tx: std::sync::mpsc::SyncSender<()>) {
        unsafe {
            let h_inst = GetModuleHandleW(ptr::null());
            let class_name = to_wide_null("BrightnessSyncHiddenBridgeClass");
            let win_name = to_wide_null("BrightnessSyncHiddenBridge");

            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: 0,
                lpfnWndProc: Some(bridge_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: h_inst,
                hIcon: ptr::null_mut(),
                hCursor: ptr::null_mut(),
                hbrBackground: ptr::null_mut(),
                lpszMenuName: ptr::null(),
                lpszClassName: class_name.as_ptr(),
                hIconSm: ptr::null_mut(),
            };
            RegisterClassExW(&wc);

            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                win_name.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                h_inst,
                ptr::null(),
            );

            if hwnd.is_null() {
                let _ = ready_tx.send(());
                return;
            }

            *shared.hwnd.lock().unwrap() = hwnd as isize;

            let rid = [RAWINPUTDEVICE {
                usUsagePage: 0x0C,
                usUsage: 0x01,
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: hwnd,
            }];
            let raw_ok = RegisterRawInputDevices(
                rid.as_ptr(),
                1,
                std::mem::size_of::<RAWINPUTDEVICE>() as u32,
            ) != 0;
            shared.raw_input_registered.store(raw_ok, Ordering::Release);

            let mut power_notify_handle: *mut c_void = ptr::null_mut();
            let _ = PowerSettingRegisterNotification(
                &GUID_VIDEO_BRIGHTNESS,
                DEVICE_NOTIFY_WINDOW_HANDLE,
                hwnd as HANDLE,
                &mut power_notify_handle,
            );

            let mut state = Box::new(WindowBridgeState {
                shared: Arc::clone(&shared),
                power_notify_handle,
                ignore_initial_power_notify: true,
                active_usages_by_device: HashMap::new(),
                preparsed_cache: HashMap::new(),
                held_direction: 0,
                hold_start: Instant::now(),
            });

            windows_sys::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(
                hwnd,
                windows_sys::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
                (&mut *state as *mut WindowBridgeState) as isize,
            );

            let _ = ready_tx.send(());

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            windows_sys::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(
                hwnd,
                windows_sys::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
                0,
            );
            if !state.power_notify_handle.is_null() {
                let _ = PowerSettingUnregisterNotification(state.power_notify_handle as isize);
            }
            *shared.hwnd.lock().unwrap() = 0;
        }
    }

    fn dispose_targets(&mut self) {
        if !self.targets.is_empty() {
            let arr: Vec<PHYSICAL_MONITOR> = self.targets.iter().map(|t| t.raw_struct).collect();
            unsafe {
                let _ = DestroyPhysicalMonitors(arr.len() as u32, arr.as_ptr());
            }
            self.targets.clear();
        }
    }
}

impl Drop for WindowsBackend {
    fn drop(&mut self) {
        let hwnd = *self.shared.hwnd.lock().unwrap();
        if hwnd != 0 {
            unsafe { PostMessageW(hwnd as HWND, WM_APP_STOP_BRIDGE, 0, 0) };
        }
        if let Some(handle) = self.bridge_thread.take() {
            let _ = handle.join();
        }
        self.dispose_targets();
    }
}

impl PlatformBackend for WindowsBackend {
    fn enumerate_monitors(&mut self, prefer_low_level_keys: &[String]) -> Vec<MonitorInfoItem> {
        self.dispose_targets();

        let names = query_registry_friendly_names();
        let prefer_set: HashSet<String> = prefer_low_level_keys
            .iter()
            .map(|k| k.to_ascii_uppercase())
            .collect();

        let mut ctx = EnumContext {
            names,
            prefer_low_level: prefer_set,
            targets: Vec::new(),
        };

        unsafe {
            EnumDisplayMonitors(
                ptr::null_mut(),
                ptr::null(),
                Some(enum_monitor_proc),
                (&mut ctx as *mut EnumContext) as LPARAM,
            );
        }

        let items = ctx
            .targets
            .iter()
            .map(|t| MonitorInfoItem {
                device_key: t.device_key.clone(),
                friendly_name: t.friendly_name.clone(),
                display_name: t.display_name.clone(),
                hw_min: t.hw_min,
                hw_max: t.hw_max,
                current_percent: t.current_percent,
                is_ddc_supported: t.is_ddc_supported,
                is_primary: t.is_primary,
                is_builtin: false,
            })
            .collect();

        self.targets = ctx.targets;
        items
    }

    fn write_monitor_brightness(
        &mut self,
        device_key: &str,
        target_percent: i32,
        force_low_level_fallback: bool,
    ) -> Result<bool, i32> {
        let clamped = target_percent.clamp(0, 100);
        let Some(target) = self
            .targets
            .iter_mut()
            .find(|t| t.device_key.eq_ignore_ascii_case(device_key))
        else {
            return Err(-1);
        };

        if !target.is_ddc_supported || target.raw_struct.hPhysicalMonitor.is_null() {
            return Err(-2);
        }

        let handle = target.raw_struct.hPhysicalMonitor;
        let span = target.hw_max.saturating_sub(target.hw_min) as f64;
        let raw_val = target.hw_min + ((clamped as f64 / 100.0) * span).round() as u32;

        let mut switched_low_level = false;
        let ok = unsafe {
            if target.use_low_level_vcp || force_low_level_fallback {
                if SetVCPFeature(handle, VCP_LUMINANCE, raw_val) != 0 {
                    switched_low_level = true;
                    true
                } else {
                    thread::sleep(Duration::from_millis(35));
                    SetVCPFeature(handle, VCP_LUMINANCE, raw_val) != 0
                        || SetMonitorBrightness(handle, raw_val) != 0
                }
            } else if SetMonitorBrightness(handle, raw_val) != 0 {
                true
            } else {
                thread::sleep(Duration::from_millis(35));
                if SetVCPFeature(handle, VCP_LUMINANCE, raw_val) != 0 {
                    target.use_low_level_vcp = true;
                    switched_low_level = true;
                    true
                } else {
                    SetMonitorBrightness(handle, raw_val) != 0
                }
            }
        };

        if ok {
            target.current_percent = clamped;
            Ok(switched_low_level)
        } else {
            let err = unsafe { windows_sys::Win32::Foundation::GetLastError() as i32 };
            Err(err)
        }
    }

    fn read_builtin_brightness(&self) -> Option<i32> {
        None
    }

    fn write_builtin_brightness(&self, _percent: i32) -> bool {
        false
    }

    fn read_system_power_brightness(&self) -> Option<i32> {
        unsafe {
            let mut p_scheme: *mut GUID = ptr::null_mut();
            if PowerGetActiveScheme(ptr::null_mut(), &mut p_scheme) != 0 || p_scheme.is_null() {
                return None;
            }
            let scheme = *p_scheme;
            LocalFree(p_scheme as HLOCAL);

            let mut val: u32 = 0;
            if PowerReadACValueIndex(
                ptr::null_mut(),
                &scheme,
                &GUID_SUB_VIDEO,
                &GUID_VIDEO_BRIGHTNESS,
                &mut val,
            ) == 0
            {
                Some((val as i32).clamp(0, 100))
            } else {
                None
            }
        }
    }

    fn write_system_power_brightness(&self, percent: i32) {
        let should_write = self.shared.cfg.lock().unwrap().write_power_brightness;
        if !should_write {
            return;
        }
        let clamped = percent.clamp(0, 100);
        unsafe {
            let mut p_scheme: *mut GUID = ptr::null_mut();
            if PowerGetActiveScheme(ptr::null_mut(), &mut p_scheme) != 0 || p_scheme.is_null() {
                return;
            }
            let scheme = *p_scheme;
            LocalFree(p_scheme as HLOCAL);

            {
                let mut guard = self.shared.power_guard.lock().unwrap();
                guard.last_written_power_value = clamped;
                guard.suppress_until = Instant::now() + Duration::from_millis(800);
            }

            let _ = PowerWriteACValueIndex(
                ptr::null_mut(),
                &scheme,
                &GUID_SUB_VIDEO,
                &GUID_VIDEO_BRIGHTNESS,
                clamped as u32,
            );
            let _ = PowerWriteDCValueIndex(
                ptr::null_mut(),
                &scheme,
                &GUID_SUB_VIDEO,
                &GUID_VIDEO_BRIGHTNESS,
                clamped as u32,
            );
            let _ = PowerSetActiveScheme(ptr::null_mut(), &scheme);
        }
    }

    fn capabilities(&self, _monitors: &[MonitorInfoItem]) -> PlatformCapabilities {
        PlatformCapabilities {
            platform: "windows".to_string(),
            has_builtin_display: false,
            supports_hid_consumer: true,
            supports_power_brightness: true,
            raw_input_registered: self.shared.raw_input_registered.load(Ordering::Acquire),
        }
    }

    fn update_config_snapshot(
        &mut self,
        enable_consumer_keys: bool,
        up_usage: u16,
        down_usage: u16,
        listen_power: bool,
        write_power: bool,
    ) {
        let mut cfg = self.shared.cfg.lock().unwrap();
        cfg.enable_consumer_keys = enable_consumer_keys;
        cfg.consumer_up_usage = up_usage;
        cfg.consumer_down_usage = down_usage;
        cfg.listen_power_brightness = listen_power;
        cfg.write_power_brightness = write_power;
    }
}
