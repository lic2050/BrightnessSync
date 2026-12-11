use super::{MonitorInfoItem, PlatformBackend, PlatformCapabilities, PlatformEvent};
use std::collections::HashSet;
use std::ffi::{c_char, c_void, CStr, CString};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

// --- CoreFoundation / CoreGraphics / IOKit / Objective-C FFI 声明 ---

type CFTypeRef = *const c_void;
type CFAllocatorRef = *const c_void;
type CFStringRef = *const c_void;
type CFDictionaryRef = *const c_void;
type CFNumberRef = *const c_void;
type CFBooleanRef = *const c_void;
type CFRunLoopRef = *const c_void;
type CFRunLoopSourceRef = *const c_void;
type CFRunLoopTimerRef = *const c_void;
type CGDirectDisplayID = u32;
type IoObjectT = u32;
type IoIteratorT = u32;
type IoServiceT = u32;
type IoConnectT = u32;
type IONotificationPortRef = *mut c_void;

const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const K_CF_NUMBER_SINT64_TYPE: isize = 4;
const K_CF_NUMBER_SINT32_TYPE: isize = 3;
const K_IO_MAIN_PORT_DEFAULT: u32 = 0;
const K_CG_DISPLAY_BEGIN_CONFIGURATION_FLAG: u32 = 1 << 0;

const K_IO_MESSAGE_CAN_SYSTEM_SLEEP: u32 = 0xE000_0270;
const K_IO_MESSAGE_SYSTEM_WILL_SLEEP: u32 = 0xE000_0280;
const K_IO_MESSAGE_SYSTEM_HAS_POWERED_ON: u32 = 0xE000_0300;

#[repr(C)]
struct CFRunLoopTimerContext {
    version: isize,
    info: *mut c_void,
    retain: *const c_void,
    release: *const c_void,
    copy_description: *const c_void,
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFAllocatorDefault: CFAllocatorRef;
    static kCFRunLoopDefaultMode: CFStringRef;
    static kCFRunLoopCommonModes: CFStringRef;

    fn CFRelease(cf: CFTypeRef);
    fn CFGetTypeID(cf: CFTypeRef) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFDictionaryGetTypeID() -> usize;
    fn CFBooleanGetTypeID() -> usize;

    fn CFStringCreateWithCString(
        alloc: CFAllocatorRef,
        c_str: *const c_char,
        encoding: u32,
    ) -> CFStringRef;
    fn CFStringGetCString(
        the_string: CFStringRef,
        buffer: *mut c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> bool;
    fn CFDictionaryGetValue(the_dict: CFDictionaryRef, key: *const c_void) -> *const c_void;
    fn CFNumberGetValue(
        number: CFNumberRef,
        the_type: isize,
        value_ptr: *mut c_void,
    ) -> bool;
    fn CFBooleanGetValue(boolean: CFBooleanRef) -> bool;

    fn CFRunLoopGetCurrent() -> CFRunLoopRef;
    fn CFRunLoopRun();
    fn CFRunLoopStop(rl: CFRunLoopRef);
    fn CFRunLoopAddSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFStringRef);
    fn CFRunLoopTimerCreate(
        allocator: CFAllocatorRef,
        fire_date: f64,
        interval: f64,
        flags: usize,
        order: isize,
        callout: extern "C" fn(CFRunLoopTimerRef, *mut c_void),
        context: *mut CFRunLoopTimerContext,
    ) -> CFRunLoopTimerRef;
    fn CFRunLoopAddTimer(rl: CFRunLoopRef, timer: CFRunLoopTimerRef, mode: CFStringRef);
    fn CFRunLoopTimerInvalidate(timer: CFRunLoopTimerRef);
    fn CFAbsoluteTimeGetCurrent() -> f64;
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGGetOnlineDisplayList(
        max_displays: u32,
        online_displays: *mut CGDirectDisplayID,
        display_count: *mut u32,
    ) -> i32;
    fn CGDisplayIsBuiltin(display: CGDirectDisplayID) -> u32;
    fn CGDisplayIsMain(display: CGDirectDisplayID) -> u32;
    fn CGDisplayVendorNumber(display: CGDirectDisplayID) -> u32;
    fn CGDisplayModelNumber(display: CGDirectDisplayID) -> u32;
    fn CGDisplaySerialNumber(display: CGDirectDisplayID) -> u32;

    fn CGDisplayRegisterReconfigurationCallback(
        callback: extern "C" fn(CGDirectDisplayID, u32, *mut c_void),
        user_info: *mut c_void,
    ) -> i32;
    fn CGDisplayRemoveReconfigurationCallback(
        callback: extern "C" fn(CGDirectDisplayID, u32, *mut c_void),
        user_info: *mut c_void,
    ) -> i32;
}

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOServiceMatching(name: *const c_char) -> CFDictionaryRef;
    fn IOServiceGetMatchingServices(
        main_port: u32,
        matching: CFDictionaryRef,
        existing: *mut IoIteratorT,
    ) -> i32;
    fn IOIteratorNext(iterator: IoIteratorT) -> IoObjectT;
    fn IOObjectRelease(object: IoObjectT) -> i32;
    fn IORegistryEntryGetPath(
        entry: IoObjectT,
        plane: *const c_char,
        path: *mut c_char,
    ) -> i32;
    fn IORegistryEntryCreateCFProperty(
        entry: IoObjectT,
        key: CFStringRef,
        allocator: CFAllocatorRef,
        options: u32,
    ) -> CFTypeRef;

    fn IORegisterForSystemPower(
        refcon: *mut c_void,
        the_port_ref: *mut IONotificationPortRef,
        callback: extern "C" fn(*mut c_void, IoServiceT, u32, *mut c_void),
        notifier: *mut IoObjectT,
    ) -> IoConnectT;
    fn IONotificationPortGetRunLoopSource(notify: IONotificationPortRef) -> CFRunLoopSourceRef;
    fn IONotificationPortDestroy(notify: IONotificationPortRef);
    fn IODeregisterForSystemPower(notifier: *mut IoObjectT) -> i32;
    fn IOAllowPowerChange(kernel_port: IoConnectT, notification_id: isize) -> i32;
    fn IOServiceClose(connect: IoConnectT) -> i32;
}

#[cfg(target_arch = "x86_64")]
#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOFramebufferOpen(
        service: IoServiceT,
        owning_task: u32,
        connect_type: u32,
        connect: *mut IoConnectT,
    ) -> i32;
    fn IOFBGetI2CInterfaceCount(framebuffer: IoServiceT, count: *mut u32) -> i32;
    fn IOFBCopyI2CInterfaceForBus(
        framebuffer: IoServiceT,
        bus: u32,
        interface: *mut IoServiceT,
    ) -> i32;
    fn IOI2CInterfaceOpen(
        interface: IoServiceT,
        options: u32,
        connect: *mut IoConnectT,
    ) -> i32;
    fn IOI2CInterfaceClose(connect: IoConnectT, options: u32) -> i32;
    fn IOI2CSendRequest(
        connect: IoConnectT,
        options: u32,
        request: *mut IOI2CRequest,
    ) -> i32;
}

#[cfg(target_arch = "x86_64")]
#[repr(C)]
struct IOI2CRequest {
    send_transaction_type: u32,
    reply_transaction_type: u32,
    send_address: u32,
    reply_address: u32,
    send_sub_address: u8,
    reply_sub_address: u8,
    min_reply_delay: u64,
    result: i32,
    comm_flags: u32,
    send_bytes: u32,
    reply_bytes: u32,
    send_buffer: u64,
    reply_buffer: u64,
    completion: u64,
}

#[link(name = "objc")]
extern "C" {
    fn objc_getClass(name: *const c_char) -> *mut c_void;
    fn sel_registerName(name: *const c_char) -> *mut c_void;
    fn objc_msgSend();
}

// --- RAII 辅助封装 ---

struct CfRef(CFTypeRef);

impl CfRef {
    unsafe fn from_owned(ptr: CFTypeRef) -> Option<Self> {
        if ptr.is_null() {
            None
        } else {
            Some(Self(ptr))
        }
    }

    fn as_ptr(&self) -> CFTypeRef {
        self.0
    }
}

impl Drop for CfRef {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) };
        }
    }
}

struct IoObj(IoObjectT);

impl IoObj {
    fn new(obj: IoObjectT) -> Option<Self> {
        if obj == 0 {
            None
        } else {
            Some(Self(obj))
        }
    }
}

impl Drop for IoObj {
    fn drop(&mut self) {
        if self.0 != 0 {
            unsafe { IOObjectRelease(self.0) };
        }
    }
}

fn cf_str(s: &str) -> Option<CfRef> {
    let cs = CString::new(s).ok()?;
    let ptr = unsafe { CFStringCreateWithCString(kCFAllocatorDefault, cs.as_ptr(), K_CF_STRING_ENCODING_UTF8) };
    unsafe { CfRef::from_owned(ptr) }
}

unsafe fn cf_to_string(cf: CFTypeRef) -> Option<String> {
    if cf.is_null() || CFGetTypeID(cf) != CFStringGetTypeID() {
        return None;
    }
    let mut buf = [0i8; 512];
    if CFStringGetCString(cf, buf.as_mut_ptr(), buf.len() as isize, K_CF_STRING_ENCODING_UTF8) {
        let s = CStr::from_ptr(buf.as_ptr()).to_string_lossy().trim().to_string();
        if !s.is_empty() {
            return Some(s);
        }
    }
    None
}

unsafe fn cf_to_i64(cf: CFTypeRef) -> Option<i64> {
    if cf.is_null() {
        return None;
    }
    let tid = CFGetTypeID(cf);
    if tid == CFNumberGetTypeID() {
        let mut val: i64 = 0;
        if CFNumberGetValue(cf, K_CF_NUMBER_SINT64_TYPE, (&mut val as *mut i64).cast()) {
            return Some(val);
        }
        let mut val32: i32 = 0;
        if CFNumberGetValue(cf, K_CF_NUMBER_SINT32_TYPE, (&mut val32 as *mut i32).cast()) {
            return Some(val32 as i64);
        }
    } else if tid == CFBooleanGetTypeID() {
        return Some(if CFBooleanGetValue(cf) { 1 } else { 0 });
    }
    None
}

unsafe fn io_get_path(entry: IoObjectT) -> String {
    let mut buf = [0i8; 1024];
    let plane = c"IOService";
    if IORegistryEntryGetPath(entry, plane.as_ptr(), buf.as_mut_ptr()) == 0 {
        return CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned();
    }
    String::new()
}

unsafe fn io_prop(entry: IoObjectT, key: &str) -> Option<CfRef> {
    let k = cf_str(key)?;
    let v = IORegistryEntryCreateCFProperty(entry, k.as_ptr(), kCFAllocatorDefault, 0);
    CfRef::from_owned(v)
}

unsafe fn dict_get_str(dict: CFDictionaryRef, key: &str) -> Option<String> {
    if dict.is_null() || CFGetTypeID(dict) != CFDictionaryGetTypeID() {
        return None;
    }
    let k = cf_str(key)?;
    let v = CFDictionaryGetValue(dict, k.as_ptr());
    cf_to_string(v)
}

unsafe fn dict_get_i64(dict: CFDictionaryRef, key: &str) -> Option<i64> {
    if dict.is_null() || CFGetTypeID(dict) != CFDictionaryGetTypeID() {
        return None;
    }
    let k = cf_str(key)?;
    let v = CFDictionaryGetValue(dict, k.as_ptr());
    cf_to_i64(v)
}

// --- DisplayServices 私有框架动态绑定 ---

type DsGetBrightnessFn = unsafe extern "C" fn(CGDirectDisplayID, *mut f32) -> i32;
type DsSetBrightnessFn = unsafe extern "C" fn(CGDirectDisplayID, f32) -> i32;
type DsCanChangeFn = unsafe extern "C" fn(CGDirectDisplayID) -> bool;
type DsCallbackFn = unsafe extern "C" fn(*mut c_void, *mut c_void);
type DsRegisterNotifyFn = unsafe extern "C" fn(CGDirectDisplayID, *mut c_void, DsCallbackFn) -> i32;
type DsUnregisterNotifyFn = unsafe extern "C" fn(CGDirectDisplayID, *mut c_void) -> i32;

struct DisplayServicesApi {
    get_brightness: Option<DsGetBrightnessFn>,
    set_brightness: Option<DsSetBrightnessFn>,
    can_change: Option<DsCanChangeFn>,
    register_notify: Option<DsRegisterNotifyFn>,
    unregister_notify: Option<DsUnregisterNotifyFn>,
}

unsafe impl Send for DisplayServicesApi {}
unsafe impl Sync for DisplayServicesApi {}

fn display_services() -> &'static DisplayServicesApi {
    static API: OnceLock<DisplayServicesApi> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let path = c"/System/Library/PrivateFrameworks/DisplayServices.framework/DisplayServices";
        let handle = libc::dlopen(path.as_ptr(), libc::RTLD_LAZY);
        if handle.is_null() {
            return DisplayServicesApi {
                get_brightness: None,
                set_brightness: None,
                can_change: None,
                register_notify: None,
                unregister_notify: None,
            };
        }

        macro_rules! load_sym {
            ($name:expr, $ty:ty) => {{
                let sym = libc::dlsym(handle, $name.as_ptr());
                if sym.is_null() {
                    None
                } else {
                    Some(std::mem::transmute::<*mut c_void, $ty>(sym))
                }
            }};
        }

        DisplayServicesApi {
            get_brightness: load_sym!(c"DisplayServicesGetBrightness", DsGetBrightnessFn),
            set_brightness: load_sym!(c"DisplayServicesSetBrightness", DsSetBrightnessFn),
            can_change: load_sym!(c"DisplayServicesCanChangeBrightness", DsCanChangeFn),
            register_notify: load_sym!(
                c"DisplayServicesRegisterForBrightnessChangeNotifications",
                DsRegisterNotifyFn
            ),
            unregister_notify: load_sym!(
                c"DisplayServicesUnregisterForBrightnessChangeNotifications",
                DsUnregisterNotifyFn
            ),
        }
    })
}

// --- IOAVService 动态绑定（Apple Silicon DDC/CI） ---

type IoAvCreateFn = unsafe extern "C" fn(CFAllocatorRef, IoServiceT) -> CFTypeRef;
type IoAvReadI2CFn = unsafe extern "C" fn(CFTypeRef, u32, u32, *mut u8, u32) -> i32;
type IoAvWriteI2CFn = unsafe extern "C" fn(CFTypeRef, u32, u32, *const u8, u32) -> i32;

struct IoAvApi {
    create_with_service: Option<IoAvCreateFn>,
    read_i2c: Option<IoAvReadI2CFn>,
    write_i2c: Option<IoAvWriteI2CFn>,
}

unsafe impl Send for IoAvApi {}
unsafe impl Sync for IoAvApi {}

fn ioav_api() -> &'static IoAvApi {
    static API: OnceLock<IoAvApi> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let path = c"/System/Library/Frameworks/IOKit.framework/IOKit";
        let handle = libc::dlopen(path.as_ptr(), libc::RTLD_LAZY);
        if handle.is_null() {
            return IoAvApi {
                create_with_service: None,
                read_i2c: None,
                write_i2c: None,
            };
        }

        macro_rules! load_sym {
            ($name:expr, $ty:ty) => {{
                let sym = libc::dlsym(handle, $name.as_ptr());
                if sym.is_null() {
                    None
                } else {
                    Some(std::mem::transmute::<*mut c_void, $ty>(sym))
                }
            }};
        }

        IoAvApi {
            create_with_service: load_sym!(c"IOAVServiceCreateWithService", IoAvCreateFn),
            read_i2c: load_sym!(c"IOAVServiceReadI2C", IoAvReadI2CFn),
            write_i2c: load_sym!(c"IOAVServiceWriteI2C", IoAvWriteI2CFn),
        }
    })
}

// --- DDC/CI 数据句柄与硬件操作 ---

enum MacDdcHandle {
    None,
    #[cfg(target_arch = "aarch64")]
    AvService(CfRef),
    #[cfg(target_arch = "x86_64")]
    I2cService(IoObj),
}

unsafe impl Send for MacDdcHandle {}

struct MacDisplayTarget {
    device_key: String,
    friendly_name: String,
    display_id: CGDirectDisplayID,
    is_builtin: bool,
    is_primary: bool,
    is_ddc_supported: bool,
    hw_min: u32,
    hw_max: u32,
    current_percent: i32,
    ddc: MacDdcHandle,
}

#[derive(Clone, Debug)]
struct FramebufferInfo {
    path: String,
    disp_pipe: Option<String>,
    edid_uuid: Option<String>,
    mfr_id_str: Option<String>,
    legacy_mfr_id: Option<u32>,
    product_id: Option<u32>,
    serial_number: Option<u32>,
    alpha_serial: Option<String>,
    product_name: Option<String>,
}

struct AvProxyCandidate {
    service: IoObj,
    path: String,
    disp_pipe: Option<String>,
    dcp_index: Option<u32>,
}

fn extract_dispext_pipe(path: &str) -> Option<String> {
    for segment in path.split('/') {
        let lower = segment.to_ascii_lowercase();
        if let Some(pos) = lower.find("dispext") {
            let rest = &lower[pos + "dispext".len()..];
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty() {
                return Some(format!("dispext{digits}"));
            }
        }
    }
    None
}

fn extract_dcpext_index(path: &str) -> Option<u32> {
    for segment in path.split('/') {
        let lower = segment.to_ascii_lowercase();
        if let Some(pos) = lower.find("dcpext") {
            let rest = &lower[pos + "dcpext".len()..];
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(idx) = digits.parse::<u32>() {
                return Some(idx);
            }
        }
    }
    None
}

unsafe fn query_framebuffer_infos() -> Vec<FramebufferInfo> {
    let mut results = Vec::new();
    for class_name in [c"IOMobileFramebufferShim", c"AppleCLCD2"] {
        let matching = IOServiceMatching(class_name.as_ptr());
        if matching.is_null() {
            continue;
        }
        let mut iter: IoIteratorT = 0;
        if IOServiceGetMatchingServices(K_IO_MAIN_PORT_DEFAULT, matching, &mut iter) != 0 {
            continue;
        }
        let _iter_guard = IoObj::new(iter);
        loop {
            let svc = IOIteratorNext(iter);
            if svc == 0 {
                break;
            }
            let _svc_guard = IoObj::new(svc);
            let path = io_get_path(svc);
            let disp_pipe = extract_dispext_pipe(&path);

            let edid_uuid = io_prop(svc, "EDID UUID").and_then(|r| cf_to_string(r.as_ptr()));
            let attrs = io_prop(svc, "DisplayAttributes");

            let mut mfr_id_str = None;
            let mut legacy_mfr_id = None;
            let mut product_id = None;
            let mut serial_number = None;
            let mut alpha_serial = None;
            let mut product_name = None;

            if let Some(attrs_ref) = &attrs {
                let attrs_dict = attrs_ref.as_ptr();
                if !attrs_dict.is_null() && CFGetTypeID(attrs_dict) == CFDictionaryGetTypeID() {
                    let key_pa = cf_str("ProductAttributes");
                    if let Some(kpa) = key_pa {
                        let pa_dict = CFDictionaryGetValue(attrs_dict, kpa.as_ptr());
                        if !pa_dict.is_null() && CFGetTypeID(pa_dict) == CFDictionaryGetTypeID() {
                            mfr_id_str = dict_get_str(pa_dict, "ManufacturerID");
                            legacy_mfr_id =
                                dict_get_i64(pa_dict, "LegacyManufacturerID").map(|v| v as u32);
                            product_id = dict_get_i64(pa_dict, "ProductID").map(|v| v as u32);
                            serial_number =
                                dict_get_i64(pa_dict, "SerialNumber").map(|v| v as u32);
                            alpha_serial = dict_get_str(pa_dict, "AlphanumericSerialNumber");
                            product_name = dict_get_str(pa_dict, "ProductName");
                        }
                    }
                }
            }

            if product_name.is_some() || legacy_mfr_id.is_some() || edid_uuid.is_some() {
                results.push(FramebufferInfo {
                    path,
                    disp_pipe,
                    edid_uuid,
                    mfr_id_str,
                    legacy_mfr_id,
                    product_id,
                    serial_number,
                    alpha_serial,
                    product_name,
                });
            }
        }
    }
    results
}

#[cfg(target_arch = "aarch64")]
unsafe fn query_external_av_proxies() -> Vec<AvProxyCandidate> {
    let mut list = Vec::new();
    let matching = IOServiceMatching(c"DCPAVServiceProxy".as_ptr());
    if matching.is_null() {
        return list;
    }
    let mut iter: IoIteratorT = 0;
    if IOServiceGetMatchingServices(K_IO_MAIN_PORT_DEFAULT, matching, &mut iter) != 0 {
        return list;
    }
    let _iter_guard = IoObj::new(iter);

    loop {
        let svc = IOIteratorNext(iter);
        if svc == 0 {
            break;
        }
        let Some(svc_obj) = IoObj::new(svc) else {
            continue;
        };
        let location = io_prop(svc, "Location")
            .and_then(|r| cf_to_string(r.as_ptr()))
            .unwrap_or_default();
        if !location.eq_ignore_ascii_case("External") {
            continue;
        }
        let path = io_get_path(svc);
        let disp_pipe = extract_dispext_pipe(&path);
        let dcp_index = extract_dcpext_index(&path);

        list.push(AvProxyCandidate {
            service: svc_obj,
            path,
            disp_pipe,
            dcp_index,
        });
    }
    list
}

fn ddc_checksum(initial: u8, bytes: &[u8]) -> u8 {
    bytes.iter().fold(initial, |acc, &b| acc ^ b)
}

#[cfg(target_arch = "aarch64")]
fn read_ddc_luminance_av(av: &CfRef) -> Option<(u32, u32, u32)> {
    let api = ioav_api();
    let (Some(read_fn), Some(write_fn)) = (api.read_i2c, api.write_i2c) else {
        return None;
    };

    let mut send = [0x82u8, 0x01, 0x10, 0x00];
    send[3] = ddc_checksum((0x37u8 << 1) ^ 0x51, &send[..3]);

    for _attempt in 0..3 {
        let w_ret = unsafe { write_fn(av.as_ptr(), 0x37, 0x51, send.as_ptr(), send.len() as u32) };
        if w_ret != 0 {
            thread::sleep(Duration::from_millis(40));
            continue;
        }

        thread::sleep(Duration::from_millis(45));
        let mut recv = [0u8; 16];
        let r_ret = unsafe { read_fn(av.as_ptr(), 0x37, 0x00, recv.as_mut_ptr(), 12) };
        if r_ret == 0 && recv[0] == 0x6E && recv[2] == 0x02 && recv[3] == 0x00 && recv[4] == 0x10 {
            let payload_len = (recv[1] & 0x7F) as usize;
            let chk_idx = 2 + payload_len;
            let checksum_ok = chk_idx < recv.len()
                && ddc_checksum(0x50, &recv[..chk_idx]) == recv[chk_idx];

            let max_val = ((recv[6] as u32) << 8) | (recv[7] as u32);
            let cur_val = ((recv[8] as u32) << 8) | (recv[9] as u32);

            if max_val > 0 && (checksum_ok || recv[1] == 0x88) {
                return Some((0, cur_val.min(max_val), max_val));
            }
        }
        thread::sleep(Duration::from_millis(40));
    }
    None
}

#[cfg(target_arch = "aarch64")]
fn write_ddc_luminance_av(av: &CfRef, raw_val: u32) -> bool {
    let api = ioav_api();
    let Some(write_fn) = api.write_i2c else {
        return false;
    };

    let hi = ((raw_val >> 8) & 0xFF) as u8;
    let lo = (raw_val & 0xFF) as u8;
    let mut send = [0x84u8, 0x03, 0x10, hi, lo, 0x00];
    send[5] = ddc_checksum((0x37u8 << 1) ^ 0x51, &send[..5]);

    for attempt in 0..2 {
        let ret = unsafe { write_fn(av.as_ptr(), 0x37, 0x51, send.as_ptr(), send.len() as u32) };
        if ret == 0 {
            return true;
        }
        if attempt == 0 {
            thread::sleep(Duration::from_millis(25));
        }
    }
    false
}

#[cfg(target_arch = "x86_64")]
fn read_ddc_luminance_i2c(service: &IoObj) -> Option<(u32, u32, u32)> {
    let mut connect: IoConnectT = 0;
    if unsafe { IOI2CInterfaceOpen(service.0, 0, &mut connect) } != 0 || connect == 0 {
        return None;
    }

    let mut send = [0x51u8, 0x82, 0x01, 0x10, 0x00];
    send[4] = ddc_checksum(0x6E, &send[..4]);

    let result = (|| {
        for _ in 0..3 {
            let mut recv = [0u8; 16];
            let mut req = IOI2CRequest {
                send_transaction_type: 1,  // kIOI2CSimpleTransactionType
                reply_transaction_type: 1, // kIOI2CSimpleTransactionType
                send_address: 0x6E,
                reply_address: 0x6F,
                send_sub_address: 0,
                reply_sub_address: 0,
                min_reply_delay: 45_000_000,
                result: 0,
                comm_flags: 0,
                send_bytes: send.len() as u32,
                reply_bytes: 12,
                send_buffer: send.as_ptr() as u64,
                reply_buffer: recv.as_mut_ptr() as u64,
                completion: 0,
            };
            let ret = unsafe { IOI2CSendRequest(connect, 0, &mut req) };
            if ret == 0 && req.result == 0 && recv[0] == 0x6E && recv[2] == 0x02 && recv[4] == 0x10 {
                let max_val = ((recv[6] as u32) << 8) | (recv[7] as u32);
                let cur_val = ((recv[8] as u32) << 8) | (recv[9] as u32);
                if max_val > 0 {
                    return Some((0, cur_val.min(max_val), max_val));
                }
            }
            thread::sleep(Duration::from_millis(40));
        }
        None
    })();

    unsafe { IOI2CInterfaceClose(connect, 0) };
    result
}

#[cfg(target_arch = "x86_64")]
fn write_ddc_luminance_i2c(service: &IoObj, raw_val: u32) -> bool {
    let mut connect: IoConnectT = 0;
    if unsafe { IOI2CInterfaceOpen(service.0, 0, &mut connect) } != 0 || connect == 0 {
        return false;
    }
    let hi = ((raw_val >> 8) & 0xFF) as u8;
    let lo = (raw_val & 0xFF) as u8;
    let mut send = [0x51u8, 0x84, 0x03, 0x10, hi, lo, 0x00];
    send[6] = ddc_checksum(0x6E, &send[..6]);

    let mut req = IOI2CRequest {
        send_transaction_type: 1,
        reply_transaction_type: 0,
        send_address: 0x6E,
        reply_address: 0,
        send_sub_address: 0,
        reply_sub_address: 0,
        min_reply_delay: 0,
        result: 0,
        comm_flags: 0,
        send_bytes: send.len() as u32,
        reply_bytes: 0,
        send_buffer: send.as_ptr() as u64,
        reply_buffer: 0,
        completion: 0,
    };
    let ret = unsafe { IOI2CSendRequest(connect, 0, &mut req) };
    unsafe { IOI2CInterfaceClose(connect, 0) };
    ret == 0 && req.result == 0
}

// --- 共享状态：防回环与监听器上下文 ---

struct SelfWriteGuard {
    last_written_percent: i32,
    suppress_until: Instant,
}

impl Default for SelfWriteGuard {
    fn default() -> Self {
        Self {
            last_written_percent: -1,
            suppress_until: Instant::now(),
        }
    }
}

struct ListenerShared {
    event_tx: Option<Sender<PlatformEvent>>,
    self_write: Mutex<SelfWriteGuard>,
    builtin_id: Mutex<Option<CGDirectDisplayID>>,
    last_reported_builtin: Mutex<Option<i32>>,
    pending_reconfig_at: Mutex<Option<Instant>>,
    pending_wake_at: Mutex<Option<Instant>>,
    stop_flag: AtomicBool,
    run_loop: Mutex<Option<CFRunLoopRef>>,
}

unsafe impl Send for ListenerShared {}
unsafe impl Sync for ListenerShared {}

// 用于在静态 C 回调中查找共享上下文指针
static LISTENER_CTX: Mutex<Option<Arc<ListenerShared>>> = Mutex::new(None);

fn poll_and_emit_builtin_brightness(shared: &ListenerShared, display_id: CGDirectDisplayID) {
    let Some(pct) = read_builtin_brightness_for_id(display_id) else {
        return;
    };

    let in_suppress_window = {
        let guard = shared.self_write.lock().unwrap();
        Instant::now() <= guard.suppress_until && (pct - guard.last_written_percent).abs() <= 1
    };

    let mut last_guard = shared.last_reported_builtin.lock().unwrap();
    if in_suppress_window {
        *last_guard = Some(pct);
    } else if *last_guard != Some(pct) {
        let had_prev = last_guard.is_some();
        *last_guard = Some(pct);
        if had_prev {
            if let Some(tx) = &shared.event_tx {
                let _ = tx.send(PlatformEvent::BuiltinBrightnessChanged(pct));
            }
        }
    }
}

extern "C" fn on_display_services_brightness(_user_info: *mut c_void, _user_info2: *mut c_void) {
    let shared_opt = LISTENER_CTX.lock().ok().and_then(|g| g.clone());
    if let Some(shared) = shared_opt {
        let builtin = *shared.builtin_id.lock().unwrap();
        if let Some(id) = builtin {
            poll_and_emit_builtin_brightness(&shared, id);
        }
    }
}

extern "C" fn on_display_reconfigured(
    _display: CGDirectDisplayID,
    flags: u32,
    _user_info: *mut c_void,
) {
    if (flags & K_CG_DISPLAY_BEGIN_CONFIGURATION_FLAG) != 0 {
        return;
    }
    if let Ok(guard) = LISTENER_CTX.lock() {
        if let Some(shared) = guard.as_ref() {
            if let Ok(mut ts) = shared.pending_reconfig_at.lock() {
                *ts = Some(Instant::now() + Duration::from_millis(400));
            }
        }
    }
}

extern "C" fn on_system_power_message(
    refcon: *mut c_void,
    _service: IoServiceT,
    message_type: u32,
    message_argument: *mut c_void,
) {
    let root_port = refcon as usize as IoConnectT;
    match message_type {
        K_IO_MESSAGE_CAN_SYSTEM_SLEEP | K_IO_MESSAGE_SYSTEM_WILL_SLEEP => {
            if root_port != 0 {
                unsafe { IOAllowPowerChange(root_port, message_argument as isize) };
            }
        }
        K_IO_MESSAGE_SYSTEM_HAS_POWERED_ON => {
            if let Ok(guard) = LISTENER_CTX.lock() {
                if let Some(shared) = guard.as_ref() {
                    if let Ok(mut wake) = shared.pending_wake_at.lock() {
                        *wake = Some(Instant::now() + Duration::from_millis(1500));
                    }
                }
            }
        }
        _ => {}
    }
}

extern "C" fn on_runloop_timer(_timer: CFRunLoopTimerRef, info: *mut c_void) {
    if info.is_null() {
        return;
    }
    let shared = unsafe { &*(info as *const ListenerShared) };
    if shared.stop_flag.load(Ordering::Acquire) {
        unsafe { CFRunLoopStop(CFRunLoopGetCurrent()) };
        return;
    }

    // 1. 处理防抖后的显示器热插拔 / 开合盖变化
    let trigger_reconfig = {
        let mut guard = shared.pending_reconfig_at.lock().unwrap();
        if let Some(deadline) = *guard {
            if Instant::now() >= deadline {
                *guard = None;
                true
            } else {
                false
            }
        } else {
            false
        }
    };

    if trigger_reconfig {
        // 清空内置缓存百分比以便重新识别新状态的内置屏
        if let Ok(mut last) = shared.last_reported_builtin.lock() {
            *last = None;
        }
        if let Some(tx) = &shared.event_tx {
            let _ = tx.send(PlatformEvent::DisplayConfigurationChanged {
                woke_from_sleep: false,
            });
        }
    }

    // 2. 处理系统唤醒延迟重同步
    let trigger_wake = {
        let mut guard = shared.pending_wake_at.lock().unwrap();
        if let Some(deadline) = *guard {
            if Instant::now() >= deadline {
                *guard = None;
                true
            } else {
                false
            }
        } else {
            false
        }
    };

    if trigger_wake {
        if let Some(tx) = &shared.event_tx {
            let _ = tx.send(PlatformEvent::DisplayConfigurationChanged {
                woke_from_sleep: true,
            });
        }
    }

    // 3. 校对内置屏当前亮度（响应 DisplayServices 回调或极轻量状态轮询）
    let current_builtin = find_active_builtin_display_id();
    let prev_builtin = { *shared.builtin_id.lock().unwrap() };

    if current_builtin != prev_builtin {
        let ds = display_services();
        if let Some(prev_id) = prev_builtin {
            if let Some(unreg) = ds.unregister_notify {
                unsafe { unreg(prev_id, info) };
            }
        }
        if let Some(new_id) = current_builtin {
            if let Some(reg) = ds.register_notify {
                unsafe { reg(new_id, info, on_display_services_brightness) };
            }
        }
        *shared.builtin_id.lock().unwrap() = current_builtin;
    }

    if let Some(id) = current_builtin {
        poll_and_emit_builtin_brightness(shared, id);
    } else {
        *shared.last_reported_builtin.lock().unwrap() = None;
    }
}

fn find_active_builtin_display_id() -> Option<CGDirectDisplayID> {
    let mut ids = [0u32; 16];
    let mut count: u32 = 0;
    if unsafe { CGGetOnlineDisplayList(16, ids.as_mut_ptr(), &mut count) } != 0 {
        return None;
    }
    let ds = display_services();
    let can_fn = ds.can_change;
    for &id in &ids[..count as usize] {
        if unsafe { CGDisplayIsBuiltin(id) } != 0 {
            let can = can_fn.map(|f| unsafe { f(id) }).unwrap_or(false);
            if can {
                return Some(id);
            }
        }
    }
    None
}

fn read_builtin_brightness_for_id(id: CGDirectDisplayID) -> Option<i32> {
    let ds = display_services();
    let get_fn = ds.get_brightness?;
    let mut val: f32 = -1.0;
    let ret = unsafe { get_fn(id, &mut val) };
    if ret == 0 && (0.0..=1.0).contains(&val) {
        Some((val * 100.0).round() as i32)
    } else {
        None
    }
}

// --- MacosBackend 实现 ---

pub struct MacosBackend {
    targets: Vec<MacDisplayTarget>,
    shared: Arc<ListenerShared>,
    listener_thread: Option<JoinHandle<()>>,
}

impl MacosBackend {
    pub fn new(event_tx: Option<Sender<PlatformEvent>>) -> Self {
        let has_listener = event_tx.is_some();
        let initial_builtin = find_active_builtin_display_id();
        let initial_pct = initial_builtin.and_then(read_builtin_brightness_for_id);

        let shared = Arc::new(ListenerShared {
            event_tx,
            self_write: Mutex::new(SelfWriteGuard::default()),
            builtin_id: Mutex::new(initial_builtin),
            last_reported_builtin: Mutex::new(initial_pct),
            pending_reconfig_at: Mutex::new(None),
            pending_wake_at: Mutex::new(None),
            stop_flag: AtomicBool::new(false),
            run_loop: Mutex::new(None),
        });

        let listener_thread = if has_listener {
            {
                let mut ctx = LISTENER_CTX.lock().unwrap();
                *ctx = Some(Arc::clone(&shared));
            }
            let shared_bg = Arc::clone(&shared);
            Some(
                thread::Builder::new()
                    .name("MacosSystemListener".to_string())
                    .spawn(move || Self::run_listener_loop(shared_bg))
                    .expect("failed to spawn macOS listener thread"),
            )
        } else {
            None
        };

        Self {
            targets: Vec::new(),
            shared,
            listener_thread,
        }
    }

    fn run_listener_loop(shared: Arc<ListenerShared>) {
        unsafe {
            let rl = CFRunLoopGetCurrent();
            *shared.run_loop.lock().unwrap() = Some(rl);

            let info_ptr = Arc::as_ptr(&shared) as *mut c_void;
            let ds = display_services();

            if let Some(id) = *shared.builtin_id.lock().unwrap() {
                if let Some(reg) = ds.register_notify {
                    reg(id, info_ptr, on_display_services_brightness);
                }
            }

            CGDisplayRegisterReconfigurationCallback(on_display_reconfigured, ptr::null_mut());

            let mut notify_port: IONotificationPortRef = ptr::null_mut();
            let mut power_notifier: IoObjectT = 0;
            // 先传入临时占位，使用 static refcon 或 root_port，注意先取得 root_port 传参较难，
            // 因此采用全局原子传递或用第一次拿到后即可；实际上 refcon 传 root_port 指针不合适，
            // 改在下面用全局变量记录 root_port。
            let root_port = IORegisterForSystemPower(
                ptr::null_mut(),
                &mut notify_port,
                on_system_power_message_global,
                &mut power_notifier,
            );
            ROOT_POWER_PORT.store(root_port, Ordering::Release);
            if !notify_port.is_null() {
                let src = IONotificationPortGetRunLoopSource(notify_port);
                if !src.is_null() {
                    CFRunLoopAddSource(rl, src, kCFRunLoopDefaultMode);
                }
            }

            let mut timer_ctx = CFRunLoopTimerContext {
                version: 0,
                info: info_ptr,
                retain: ptr::null(),
                release: ptr::null(),
                copy_description: ptr::null(),
            };
            let timer = CFRunLoopTimerCreate(
                kCFAllocatorDefault,
                CFAbsoluteTimeGetCurrent() + 0.25,
                0.25,
                0,
                0,
                on_runloop_timer,
                &mut timer_ctx,
            );
            if !timer.is_null() {
                CFRunLoopAddTimer(rl, timer, kCFRunLoopCommonModes);
            }

            CFRunLoopRun();

            // 清理资源
            if !timer.is_null() {
                CFRunLoopTimerInvalidate(timer);
                CFRelease(timer);
            }
            if let Some(id) = *shared.builtin_id.lock().unwrap() {
                if let Some(unreg) = ds.unregister_notify {
                    unreg(id, info_ptr);
                }
            }
            CGDisplayRemoveReconfigurationCallback(on_display_reconfigured, ptr::null_mut());
            if power_notifier != 0 {
                IODeregisterForSystemPower(&mut power_notifier);
            }
            if !notify_port.is_null() {
                IONotificationPortDestroy(notify_port);
            }
            if root_port != 0 {
                ROOT_POWER_PORT.store(0, Ordering::Release);
                IOServiceClose(root_port);
            }
        }
    }
}

static ROOT_POWER_PORT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

extern "C" fn on_system_power_message_global(
    _refcon: *mut c_void,
    service: IoServiceT,
    message_type: u32,
    message_argument: *mut c_void,
) {
    let root_port = ROOT_POWER_PORT.load(Ordering::Acquire);
    on_system_power_message(
        root_port as usize as *mut c_void,
        service,
        message_type,
        message_argument,
    );
}

impl Drop for MacosBackend {
    fn drop(&mut self) {
        self.shared.stop_flag.store(true, Ordering::Release);
        if let Ok(guard) = self.shared.run_loop.lock() {
            if let Some(rl) = *guard {
                unsafe { CFRunLoopStop(rl) };
            }
        }
        if let Some(handle) = self.listener_thread.take() {
            let _ = handle.join();
        }
        if let Ok(mut ctx) = LISTENER_CTX.lock() {
            *ctx = None;
        }
    }
}

impl PlatformBackend for MacosBackend {
    fn enumerate_monitors(&mut self, _prefer_low_level_keys: &[String]) -> Vec<MonitorInfoItem> {
        let mut ids = [0u32; 16];
        let mut count: u32 = 0;
        if unsafe { CGGetOnlineDisplayList(16, ids.as_mut_ptr(), &mut count) } != 0 {
            self.targets.clear();
            return Vec::new();
        }

        let fb_infos = unsafe { query_framebuffer_infos() };
        let mut used_fb = vec![false; fb_infos.len()];

        #[cfg(target_arch = "aarch64")]
        let av_proxies = unsafe { query_external_av_proxies() };
        #[cfg(target_arch = "aarch64")]
        let mut used_proxy = vec![false; av_proxies.len()];

        let ds = display_services();
        let mut new_targets = Vec::new();
        let mut used_keys: HashSet<String> = HashSet::new();

        for &id in &ids[..count as usize] {
            let is_builtin = unsafe { CGDisplayIsBuiltin(id) } != 0;
            let is_primary = unsafe { CGDisplayIsMain(id) } != 0;
            let vendor = unsafe { CGDisplayVendorNumber(id) };
            let model = unsafe { CGDisplayModelNumber(id) };
            let serial = unsafe { CGDisplaySerialNumber(id) };

            if is_builtin {
                let can_change = ds.can_change.map(|f| unsafe { f(id) }).unwrap_or(false);
                if !can_change {
                    continue;
                }
                let cur = read_builtin_brightness_for_id(id).unwrap_or(50);
                let base_key = format!("MAC-BUILTIN-{vendor:04X}-{model:04X}");
                let device_key = dedupe_key(&base_key, &mut used_keys);
                new_targets.push(MacDisplayTarget {
                    device_key,
                    friendly_name: "MacBook 内置显示器".to_string(),
                    display_id: id,
                    is_builtin: true,
                    is_primary,
                    is_ddc_supported: false,
                    hw_min: 0,
                    hw_max: 100,
                    current_percent: cur,
                    ddc: MacDdcHandle::None,
                });
                continue;
            }

            // 匹配 IOMobileFramebufferShim 获取友好名称、字母序列号和 dispext 管线名
            let fb_idx = match_framebuffer_index(&fb_infos, &used_fb, vendor, model, serial);
            let fb = fb_idx.map(|i| {
                used_fb[i] = true;
                &fb_infos[i]
            });

            let friendly_name = fb
                .and_then(|f| f.product_name.clone())
                .unwrap_or_else(|| format!("外接显示器 {vendor:04X}:{model:04X}"));

            let base_key = if let Some(f) = fb {
                let mfr = f
                    .mfr_id_str
                    .clone()
                    .unwrap_or_else(|| format!("{vendor:04X}"));
                let ser = f
                    .alpha_serial
                    .clone()
                    .filter(|s| !s.is_empty())
                    .or_else(|| f.edid_uuid.clone())
                    .unwrap_or_else(|| format!("{serial:08X}"));
                format!("MAC-{}-{:04X}-{}", mfr.to_uppercase(), model, ser.to_uppercase())
            } else {
                format!("MAC-{vendor:04X}-{model:04X}-{serial:08X}")
            };
            let device_key = dedupe_key(&base_key, &mut used_keys);

            let mut ddc_handle = MacDdcHandle::None;
            let mut hw_min = 0u32;
            let mut hw_max = 100u32;
            let mut current_percent = 0i32;
            let mut is_ddc_supported = false;

            #[cfg(target_arch = "aarch64")]
            {
                let external_display_count = ids[..count as usize]
                    .iter()
                    .filter(|&&d| unsafe { CGDisplayIsBuiltin(d) } == 0)
                    .count();
                if let Some(p_idx) = match_av_proxy_index(
                    fb,
                    &av_proxies,
                    &used_proxy,
                    external_display_count,
                ) {
                    used_proxy[p_idx] = true;
                    if let Some(create_fn) = ioav_api().create_with_service {
                        let ptr = unsafe {
                            create_fn(kCFAllocatorDefault, av_proxies[p_idx].service.0)
                        };
                        if let Some(av_ref) = unsafe { CfRef::from_owned(ptr) } {
                            if let Some((min, cur, max)) = read_ddc_luminance_av(&av_ref) {
                                hw_min = min;
                                hw_max = max;
                                current_percent = if max > min {
                                    (((cur - min) as f64 / (max - min) as f64) * 100.0)
                                        .round() as i32
                                } else {
                                    0
                                }
                                .clamp(0, 100);
                                is_ddc_supported = max > min;
                            }
                            ddc_handle = MacDdcHandle::AvService(av_ref);
                        }
                    }
                }
            }

            #[cfg(target_arch = "x86_64")]
            {
                if let Some(i2c_svc) = unsafe { find_i2c_service_for_intel(fb) } {
                    if let Some((min, cur, max)) = read_ddc_luminance_i2c(&i2c_svc) {
                        hw_min = min;
                        hw_max = max;
                        current_percent = if max > min {
                            (((cur - min) as f64 / (max - min) as f64) * 100.0).round() as i32
                        } else {
                            0
                        }
                        .clamp(0, 100);
                        is_ddc_supported = max > min;
                    }
                    ddc_handle = MacDdcHandle::I2cService(i2c_svc);
                }
            }

            if !is_ddc_supported {
                crate::config::append_log(
                    "ddc.log",
                    &format!("Refresh probe failed or unsupported for {friendly_name} ({device_key})"),
                );
            }

            new_targets.push(MacDisplayTarget {
                device_key,
                friendly_name,
                display_id: id,
                is_builtin: false,
                is_primary,
                is_ddc_supported,
                hw_min,
                hw_max,
                current_percent,
                ddc: ddc_handle,
            });
        }

        // 将内置屏置于列表最前，其余按主屏优先排序
        new_targets.sort_by_key(|t| (!t.is_builtin, !t.is_primary));

        let items = new_targets
            .iter()
            .map(|t| MonitorInfoItem {
                device_key: t.device_key.clone(),
                friendly_name: t.friendly_name.clone(),
                display_name: format!("CGDisplay({})", t.display_id),
                hw_min: t.hw_min,
                hw_max: t.hw_max,
                current_percent: t.current_percent,
                is_ddc_supported: t.is_ddc_supported,
                is_primary: t.is_primary,
                is_builtin: t.is_builtin,
            })
            .collect();

        self.targets = new_targets;
        items
    }

    fn write_monitor_brightness(
        &mut self,
        device_key: &str,
        target_percent: i32,
        _force_low_level_fallback: bool,
    ) -> Result<bool, i32> {
        let clamped = target_percent.clamp(0, 100);
        let Some(idx) = self
            .targets
            .iter()
            .position(|t| t.device_key.eq_ignore_ascii_case(device_key))
        else {
            return Err(-1);
        };

        if self.targets[idx].is_builtin {
            let ok = self.write_builtin_brightness(clamped);
            if ok {
                self.targets[idx].current_percent = clamped;
                return Ok(false);
            }
            return Err(-2);
        }

        let target = &mut self.targets[idx];

        if !target.is_ddc_supported {
            return Err(-3);
        }

        let span = target.hw_max.saturating_sub(target.hw_min) as f64;
        let raw_val = target.hw_min + ((clamped as f64 / 100.0) * span).round() as u32;

        let ok = match &target.ddc {
            MacDdcHandle::None => false,
            #[cfg(target_arch = "aarch64")]
            MacDdcHandle::AvService(av) => write_ddc_luminance_av(av, raw_val),
            #[cfg(target_arch = "x86_64")]
            MacDdcHandle::I2cService(svc) => write_ddc_luminance_i2c(svc, raw_val),
        };

        if ok {
            target.current_percent = clamped;
            Ok(false)
        } else {
            Err(-4)
        }
    }

    fn read_builtin_brightness(&self) -> Option<i32> {
        find_active_builtin_display_id().and_then(read_builtin_brightness_for_id)
    }

    fn write_builtin_brightness(&self, percent: i32) -> bool {
        let clamped = percent.clamp(0, 100);
        let Some(id) = find_active_builtin_display_id() else {
            return false;
        };
        let ds = display_services();
        let Some(set_fn) = ds.set_brightness else {
            return false;
        };

        // 设置 450ms 自写抑制窗口，避免 DisplayServices 回调回环触发重复同步
        if let Ok(mut guard) = self.shared.self_write.lock() {
            guard.last_written_percent = clamped;
            guard.suppress_until = Instant::now() + Duration::from_millis(450);
        }
        if let Ok(mut last) = self.shared.last_reported_builtin.lock() {
            *last = Some(clamped);
        }

        unsafe { set_fn(id, clamped as f32 / 100.0) == 0 }
    }

    fn read_system_power_brightness(&self) -> Option<i32> {
        None
    }

    fn write_system_power_brightness(&self, _percent: i32) {}

    fn capabilities(&self, monitors: &[MonitorInfoItem]) -> PlatformCapabilities {
        PlatformCapabilities {
            platform: "macos".to_string(),
            has_builtin_display: monitors.iter().any(|m| m.is_builtin),
            supports_hid_consumer: false,
            supports_power_brightness: false,
            raw_input_registered: false,
        }
    }

    fn update_config_snapshot(
        &mut self,
        _enable_consumer_keys: bool,
        _up_usage: u16,
        _down_usage: u16,
        _listen_power: bool,
        _write_power: bool,
    ) {
    }
}

fn dedupe_key(base: &str, used: &mut HashSet<String>) -> String {
    if used.insert(base.to_string()) {
        return base.to_string();
    }
    let mut i = 1;
    loop {
        let candidate = format!("{base}#{i}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        i += 1;
    }
}

fn match_framebuffer_index(
    fbs: &[FramebufferInfo],
    used: &[bool],
    vendor: u32,
    model: u32,
    serial: u32,
) -> Option<usize> {
    // 1. 优先匹配 vendor + model + serial 完全一致的外接 FB
    for (i, fb) in fbs.iter().enumerate() {
        if used[i] {
            continue;
        }
        if fb.legacy_mfr_id == Some(vendor)
            && fb.product_id == Some(model)
            && (fb.serial_number == Some(serial) || serial == 0)
        {
            return Some(i);
        }
    }
    // 2. 次选 vendor + model 匹配
    for (i, fb) in fbs.iter().enumerate() {
        if used[i] {
            continue;
        }
        if fb.legacy_mfr_id == Some(vendor) && fb.product_id == Some(model) {
            return Some(i);
        }
    }
    None
}

#[cfg(target_arch = "aarch64")]
fn match_av_proxy_index(
    fb: Option<&FramebufferInfo>,
    proxies: &[AvProxyCandidate],
    used: &[bool],
    external_display_count: usize,
) -> Option<usize> {
    if let Some(fb_info) = fb {
        // 1. 精确匹配 dispext<N> 管线名（例如 M4 Pro 上的 dispext0 -> dispext0:dcpav-service-epic:0）
        if let Some(pipe) = &fb_info.disp_pipe {
            for (i, p) in proxies.iter().enumerate() {
                if !used[i] && p.disp_pipe.as_deref() == Some(pipe.as_str()) {
                    return Some(i);
                }
            }
            if let Some(idx_str) = pipe.strip_prefix("dispext") {
                if let Ok(idx) = idx_str.parse::<u32>() {
                    for (i, p) in proxies.iter().enumerate() {
                        if !used[i] && p.dcp_index == Some(idx) {
                            return Some(i);
                        }
                    }
                }
            }
        }
        // 2. 兼容 M1/M2 的祖先路径前缀关系
        let fb_parent = fb_info
            .path
            .rsplit_once('/')
            .map(|(p, _)| p)
            .unwrap_or(&fb_info.path);
        for (i, p) in proxies.iter().enumerate() {
            if !used[i] && p.path.starts_with(fb_parent) {
                return Some(i);
            }
        }
    }

    // 3. 单外接屏兜底：若当前仅连 1 台外接屏且只剩 1 个 External DCPAVServiceProxy
    let remaining: Vec<usize> = used
        .iter()
        .enumerate()
        .filter_map(|(i, &u)| if !u { Some(i) } else { None })
        .collect();
    if external_display_count == 1 && remaining.len() == 1 {
        return Some(remaining[0]);
    }
    None
}

#[cfg(target_arch = "x86_64")]
unsafe fn find_i2c_service_for_intel(fb: Option<&FramebufferInfo>) -> Option<IoObj> {
    let matching = IOServiceMatching(c"IOFramebuffer".as_ptr());
    if matching.is_null() {
        return None;
    }
    let mut iter: IoIteratorT = 0;
    if IOServiceGetMatchingServices(K_IO_MAIN_PORT_DEFAULT, matching, &mut iter) != 0 {
        return None;
    }
    let _iter_guard = IoObj::new(iter);
    loop {
        let svc = IOIteratorNext(iter);
        if svc == 0 {
            break;
        }
        let _svc_guard = IoObj::new(svc);
        let path = io_get_path(svc);
        if let Some(fb_info) = fb {
            if !fb_info.path.is_empty() && !path.contains(&fb_info.path) && !fb_info.path.contains(&path) {
                continue;
            }
        }
        let mut count: u32 = 0;
        if IOFBGetI2CInterfaceCount(svc, &mut count) == 0 && count > 0 {
            let mut iface: IoServiceT = 0;
            if IOFBCopyI2CInterfaceForBus(svc, 0, &mut iface) == 0 && iface != 0 {
                return IoObj::new(iface);
            }
        }
    }
    None
}

// --- macOS 原生 OSD 无焦点跨全屏配置 ---

const NS_WINDOW_COLLECTION_BEHAVIOR_CAN_JOIN_ALL_SPACES: usize = 1 << 0;
const NS_WINDOW_COLLECTION_BEHAVIOR_STATIONARY: usize = 1 << 4;
const NS_WINDOW_COLLECTION_BEHAVIOR_FULL_SCREEN_AUXILIARY: usize = 1 << 8;

/// 配置 OSD 窗口为无焦点、鼠标穿透、跨桌面与全屏空间悬浮。
pub fn configure_macos_osd_window(window: &tauri::WebviewWindow) {
    let Ok(ns_win) = window.ns_window() else {
        return;
    };
    if ns_win.is_null() {
        return;
    }
    unsafe {
        type SetLevelFn = unsafe extern "C" fn(*mut c_void, *mut c_void, isize);
        type SetBehaviorFn = unsafe extern "C" fn(*mut c_void, *mut c_void, usize);
        type SetBoolFn = unsafe extern "C" fn(*mut c_void, *mut c_void, i8);

        let set_level: SetLevelFn = std::mem::transmute(objc_msgSend as *const c_void);
        set_level(ns_win, sel_registerName(c"setLevel:".as_ptr()), 25);

        let set_behavior: SetBehaviorFn = std::mem::transmute(objc_msgSend as *const c_void);
        set_behavior(
            ns_win,
            sel_registerName(c"setCollectionBehavior:".as_ptr()),
            NS_WINDOW_COLLECTION_BEHAVIOR_CAN_JOIN_ALL_SPACES
                | NS_WINDOW_COLLECTION_BEHAVIOR_STATIONARY
                | NS_WINDOW_COLLECTION_BEHAVIOR_FULL_SCREEN_AUXILIARY,
        );

        let set_bool: SetBoolFn = std::mem::transmute(objc_msgSend as *const c_void);
        set_bool(ns_win, sel_registerName(c"setIgnoresMouseEvents:".as_ptr()), 1);
        set_bool(ns_win, sel_registerName(c"setHidesOnDeactivate:".as_ptr()), 0);
    }
}

/// 在不抢占当前前台应用焦点的前提下显示 OSD 浮窗。
pub fn show_macos_osd_without_focus(window: &tauri::WebviewWindow) {
    configure_macos_osd_window(window);
    let Ok(ns_win) = window.ns_window() else {
        return;
    };
    if ns_win.is_null() {
        return;
    }
    unsafe {
        type VoidCallFn = unsafe extern "C" fn(*mut c_void, *mut c_void);
        let order_front: VoidCallFn = std::mem::transmute(objc_msgSend as *const c_void);
        order_front(ns_win, sel_registerName(c"orderFrontRegardless".as_ptr()));
    }
}

// --- macOS 原生 SMAppService 登录项自启动（绑定 App Bundle 图标，消除后台活动黑框） ---

const MACOS_BUNDLE_ID: &str = "io.github.lic2050.brightnesssync";

fn launch_agents_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join("Library").join("LaunchAgents"))
}

/// 清理历史 LaunchAgent plist 文件，返回是否曾存在旧版文件。
fn cleanup_legacy_launch_agents() -> bool {
    let Some(dir) = launch_agents_dir() else {
        return false;
    };
    let mut removed = false;
    let uid = unsafe { libc::getuid() };
    for name in ["BrightnessSync.plist", &format!("{MACOS_BUNDLE_ID}.plist")] {
        let path = dir.join(name);
        if path.exists() {
            let _ = std::process::Command::new("launchctl")
                .args(["bootout", &format!("gui/{uid}"), &path.to_string_lossy()])
                .output();
            if std::fs::remove_file(&path).is_ok() {
                removed = true;
            }
        }
    }
    removed
}

fn sm_main_app_service() -> *mut c_void {
    static SM_LOADED: OnceLock<()> = OnceLock::new();
    SM_LOADED.get_or_init(|| unsafe {
        libc::dlopen(
            c"/System/Library/Frameworks/ServiceManagement.framework/ServiceManagement".as_ptr(),
            libc::RTLD_LAZY,
        );
    });

    unsafe {
        let cls = objc_getClass(c"SMAppService".as_ptr());
        if cls.is_null() {
            return ptr::null_mut();
        }
        type MainAppFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
        let get_main: MainAppFn = std::mem::transmute(objc_msgSend as *const c_void);
        get_main(cls, sel_registerName(c"mainAppService".as_ptr()))
    }
}

fn sm_app_status(service: *mut c_void) -> isize {
    if service.is_null() {
        return 3; // kSMAppServiceStatusNotFound
    }
    unsafe {
        type StatusFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> isize;
        let get_status: StatusFn = std::mem::transmute(objc_msgSend as *const c_void);
        get_status(service, sel_registerName(c"status".as_ptr()))
    }
}

/// 读取当前开机自启状态；若检测到旧版 LaunchAgent 配置则自动迁移为 SMAppService 登录项。
pub fn autostart_is_enabled() -> bool {
    let had_legacy = cleanup_legacy_launch_agents();
    let svc = sm_main_app_service();
    let mut status = sm_app_status(svc);
    if had_legacy && status != 1 && status != 2 {
        if autostart_set_enabled(true).is_ok() {
            status = sm_app_status(svc);
        }
    }
    status == 1 || status == 2
}

/// 通过 macOS 原生 SMAppService.mainApp 注册或取消「登录时打开」登录项。
pub fn autostart_set_enabled(enabled: bool) -> Result<bool, String> {
    cleanup_legacy_launch_agents();
    let svc = sm_main_app_service();
    if svc.is_null() {
        return Err("当前系统版本不支持 SMAppService".to_string());
    }

    unsafe {
        type RegErrFn =
            unsafe extern "C" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> i8;
        let call_fn: RegErrFn = std::mem::transmute(objc_msgSend as *const c_void);
        let sel = if enabled {
            sel_registerName(c"registerAndReturnError:".as_ptr())
        } else {
            sel_registerName(c"unregisterAndReturnError:".as_ptr())
        };
        let mut err: *mut c_void = ptr::null_mut();
        let ok = call_fn(svc, sel, &mut err) != 0;
        let status = sm_app_status(svc);
        if !ok && enabled && status != 1 && status != 2 {
            return Err("请在安装后的 BrightnessSync.app 中开启开机自动启动".to_string());
        }
        Ok(status == 1 || status == 2)
    }
}

/// 判断应用本次是否由 macOS 登录项（SMAppService / Login Items）在登录时拉起。
pub fn was_launched_as_login_item() -> bool {
    const K_AE_OPEN_APPLICATION: u32 = 0x6F61_7070; // 'oapp'
    const KEY_AE_PROP_DATA: u32 = 0x7072_6474; // 'prdt'
    const KEY_AE_LAUNCHED_AS_LOGIN_ITEM: u32 = 0x6C67_6974; // 'lgit'

    unsafe {
        let mgr_cls = objc_getClass(c"NSAppleEventManager".as_ptr());
        if mgr_cls.is_null() {
            return false;
        }
        type IdVoidFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
        type EventIdFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> u32;
        type ParamDescFn = unsafe extern "C" fn(*mut c_void, *mut c_void, u32) -> *mut c_void;

        let id_call: IdVoidFn = std::mem::transmute(objc_msgSend as *const c_void);
        let mgr = id_call(mgr_cls, sel_registerName(c"sharedAppleEventManager".as_ptr()));
        if mgr.is_null() {
            return false;
        }
        let evt = id_call(mgr, sel_registerName(c"currentAppleEvent".as_ptr()));
        if evt.is_null() {
            return false;
        }

        let u32_call: EventIdFn = std::mem::transmute(objc_msgSend as *const c_void);
        if u32_call(evt, sel_registerName(c"eventID".as_ptr())) != K_AE_OPEN_APPLICATION {
            return false;
        }

        let param_call: ParamDescFn = std::mem::transmute(objc_msgSend as *const c_void);
        let desc = param_call(
            evt,
            sel_registerName(c"paramDescriptorForKeyword:".as_ptr()),
            KEY_AE_PROP_DATA,
        );
        if desc.is_null() {
            return false;
        }

        u32_call(desc, sel_registerName(c"enumCodeValue".as_ptr())) == KEY_AE_LAUNCHED_AS_LOGIN_ITEM
    }
}
