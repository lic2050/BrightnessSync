use crate::config::{self, AppConfig};
use crate::platform::{
    self, MonitorInfoItem, PlatformBackend, PlatformCapabilities, PlatformEvent,
};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Debug, Clone)]
struct PendingTransition {
    start_percent: i32,
    target_percent: i32,
    start_at: Instant,
    duration_ms: u64,
}

struct WorkerState {
    pending_writes: HashMap<String, PendingTransition>,
    refresh_requested: bool,
    stop_requested: bool,
    monitors: Vec<MonitorInfoItem>,
    capabilities: PlatformCapabilities,
    prefer_low_level: HashSet<String>,
    pending_cfg_snapshot: Option<(bool, u16, u16, bool, bool)>,
}

/// 负责后台平滑下发外接显示器 DDC/CI 亮度并串行枚举硬件的工作器。
pub struct MonitorWorker {
    shared: Arc<(Mutex<WorkerState>, Condvar)>,
    refresh_done: Arc<(Mutex<u64>, Condvar)>,
    on_transition_finished: Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>,
    thread: Option<JoinHandle<()>>,
    // 独立的内置屏/电源同步能力句柄（只调线程安全系统接口，不触碰硬件列表）
    #[cfg(target_os = "macos")]
    builtin_reader: Arc<dyn Fn() -> Option<i32> + Send + Sync>,
    #[cfg(target_os = "macos")]
    builtin_writer: Arc<dyn Fn(i32) -> bool + Send + Sync>,
    power_writer: Arc<Mutex<Box<dyn Fn(i32) + Send>>>,
}

impl MonitorWorker {
    pub fn new(
        config: &AppConfig,
        event_tx: Option<Sender<PlatformEvent>>,
    ) -> Self {
        let mut backend = platform::create_platform_backend(
            event_tx,
            config.enable_consumer_keys,
            config.consumer_up_usage,
            config.consumer_down_usage,
            config.listen_power_brightness,
            config.write_power_brightness,
        );

        let initial_monitors = backend.enumerate_monitors(&[]);
        let initial_caps = backend.capabilities(&initial_monitors);

        let shared = Arc::new((
            Mutex::new(WorkerState {
                pending_writes: HashMap::new(),
                refresh_requested: false,
                stop_requested: false,
                monitors: initial_monitors,
                capabilities: initial_caps,
                prefer_low_level: HashSet::new(),
                pending_cfg_snapshot: None,
            }),
            Condvar::new(),
        ));
        let refresh_done = Arc::new((Mutex::new(0u64), Condvar::new()));
        let on_transition_finished: Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>> =
            Arc::new(Mutex::new(None));

        let shared_bg = Arc::clone(&shared);
        let refresh_bg = Arc::clone(&refresh_done);
        let finished_bg = Arc::clone(&on_transition_finished);

        let (fast_tx, fast_rx) = mpsc::channel::<FastCommand>();

        let thread = thread::Builder::new()
            .name("DdcWriteWorker".to_string())
            .spawn(move || {
                Self::worker_loop(backend, shared_bg, refresh_bg, fast_rx, finished_bg);
            })
            .expect("failed to spawn DdcWriteWorker thread");

        let fast_tx_reader = fast_tx.clone();
        let fast_tx_writer = fast_tx.clone();
        let fast_tx_power = fast_tx;
        let shared_reader = Arc::clone(&shared);
        let shared_writer = Arc::clone(&shared);
        let _ = (&fast_tx_reader, &fast_tx_writer, &shared_reader, &shared_writer);

        Self {
            shared,
            refresh_done,
            on_transition_finished,
            thread: Some(thread),
            #[cfg(target_os = "macos")]
            builtin_reader: Arc::new(move || {
                let (tx, rx) = mpsc::sync_channel(1);
                let _ = fast_tx_reader.send(FastCommand::ReadBuiltin(tx));
                shared_reader.1.notify_all();
                rx.recv_timeout(Duration::from_millis(500)).ok().flatten()
            }),
            #[cfg(target_os = "macos")]
            builtin_writer: Arc::new(move |pct: i32| {
                let (tx, rx) = mpsc::sync_channel(1);
                let _ = fast_tx_writer.send(FastCommand::WriteBuiltin(pct, tx));
                shared_writer.1.notify_all();
                rx.recv_timeout(Duration::from_millis(500)).unwrap_or(false)
            }),
            power_writer: Arc::new(Mutex::new(Box::new(move |pct: i32| {
                let _ = fast_tx_power.send(FastCommand::WritePower(pct));
            }))),
        }
    }

    pub fn set_on_transition_finished(&self, cb: Arc<dyn Fn() + Send + Sync>) {
        *self.on_transition_finished.lock().unwrap() = Some(cb);
    }

    pub fn monitors(&self) -> Vec<MonitorInfoItem> {
        self.shared.0.lock().unwrap().monitors.clone()
    }

    pub fn capabilities(&self) -> PlatformCapabilities {
        self.shared.0.lock().unwrap().capabilities.clone()
    }

    pub fn refresh_monitors(&self) {
        let current_seq = *self.refresh_done.0.lock().unwrap();
        {
            let mut st = self.shared.0.lock().unwrap();
            st.refresh_requested = true;
            self.shared.1.notify_all();
        }
        let mut seq_guard = self.refresh_done.0.lock().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while *seq_guard == current_seq {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                break;
            }
            let (g, timeout) = self.refresh_done.1.wait_timeout(seq_guard, rem).unwrap();
            seq_guard = g;
            if timeout.timed_out() {
                break;
            }
        }
    }

    pub fn queue_monitor_brightness(&self, device_key: &str, target_percent: i32) {
        let clamped = target_percent.clamp(0, 100);
        let mut st = self.shared.0.lock().unwrap();
        let cur = st
            .monitors
            .iter()
            .find(|m| m.device_key.eq_ignore_ascii_case(device_key))
            .map(|m| m.current_percent)
            .unwrap_or(0);
        let duration_ms = if (clamped - cur).abs() <= 1 { 0 } else { 180 };

        st.pending_writes.insert(
            device_key.to_string(),
            PendingTransition {
                start_percent: cur,
                target_percent: clamped,
                start_at: Instant::now(),
                duration_ms,
            },
        );
        self.shared.1.notify_all();
    }

    pub fn write_builtin_brightness_sync(&self, percent: i32) -> bool {
        #[cfg(target_os = "macos")]
        {
            (self.builtin_writer)(percent)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = percent;
            false
        }
    }

    pub fn read_builtin_brightness_sync(&self) -> Option<i32> {
        #[cfg(target_os = "macos")]
        {
            (self.builtin_reader)()
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }

    pub fn write_system_power_brightness(&self, percent: i32) {
        if let Ok(writer) = self.power_writer.lock() {
            writer(percent);
        }
        self.shared.1.notify_all();
    }

    pub fn update_config_snapshot(&self, cfg: &AppConfig) {
        let mut st = self.shared.0.lock().unwrap();
        st.pending_cfg_snapshot = Some((
            cfg.enable_consumer_keys,
            cfg.consumer_up_usage,
            cfg.consumer_down_usage,
            cfg.listen_power_brightness,
            cfg.write_power_brightness,
        ));
        self.shared.1.notify_all();
    }

    fn worker_loop(
        mut backend: Box<dyn PlatformBackend>,
        shared: Arc<(Mutex<WorkerState>, Condvar)>,
        refresh_done: Arc<(Mutex<u64>, Condvar)>,
        fast_rx: Receiver<FastCommand>,
        on_transition_finished: Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>,
    ) {
        loop {
            Self::drain_fast_commands(&mut *backend, &shared, &fast_rx);

            let (stop, need_refresh, cfg_snap, keys) = {
                let mut st = shared.0.lock().unwrap();
                if st.stop_requested {
                    break;
                }
                let snap = st.pending_cfg_snapshot.take();
                let need_refresh = st.refresh_requested;
                st.refresh_requested = false;
                let keys: Vec<String> = st.pending_writes.keys().cloned().collect();
                (st.stop_requested, need_refresh, snap, keys)
            };

            if stop {
                break;
            }

            if let Some((en, up, down, listen_p, write_p)) = cfg_snap {
                backend.update_config_snapshot(en, up, down, listen_p, write_p);
            }

            if need_refresh {
                Self::perform_refresh(&mut *backend, &shared, &refresh_done);
            }

            if keys.is_empty() {
                let st = shared.0.lock().unwrap();
                if st.stop_requested {
                    break;
                }
                if !st.refresh_requested && st.pending_writes.is_empty() && st.pending_cfg_snapshot.is_none() {
                    let _ = shared.1.wait_timeout(st, Duration::from_millis(80)).unwrap();
                }
                continue;
            }

            let mut any_remaining = false;
            let mut any_finished_wrote = false;
            for (idx, key) in keys.iter().enumerate() {
                Self::drain_fast_commands(&mut *backend, &shared, &fast_rx);

                let trans_opt = {
                    let st = shared.0.lock().unwrap();
                    st.pending_writes.get(key).cloned()
                };
                let Some(trans) = trans_opt else {
                    continue;
                };

                let progress = if trans.duration_ms == 0 {
                    1.0
                } else {
                    (trans.start_at.elapsed().as_secs_f64() * 1000.0 / trans.duration_ms as f64)
                        .min(1.0)
                };
                let eased = progress * progress * (3.0 - 2.0 * progress);
                let next_percent = if progress >= 1.0 {
                    trans.target_percent
                } else {
                    (trans.start_percent as f64
                        + (trans.target_percent - trans.start_percent) as f64 * eased)
                        .round() as i32
                };

                let cur_percent = {
                    let st = shared.0.lock().unwrap();
                    st.monitors
                        .iter()
                        .find(|m| m.device_key.eq_ignore_ascii_case(key))
                        .map(|m| m.current_percent)
                        .unwrap_or(0)
                };

                let mut wrote_ok = false;
                if next_percent != cur_percent {
                    match backend.write_monitor_brightness(key, next_percent, false) {
                        Ok(low_level) => {
                            wrote_ok = true;
                            let mut st = shared.0.lock().unwrap();
                            if low_level {
                                st.prefer_low_level.insert(key.to_ascii_uppercase());
                            }
                            if let Some(m) = st
                                .monitors
                                .iter_mut()
                                .find(|m| m.device_key.eq_ignore_ascii_case(key))
                            {
                                m.current_percent = next_percent;
                            }
                        }
                        Err(_) => {
                            config::append_log(
                                "ddc.log",
                                &format!(
                                    "Write failed for {key} target={next_percent}, refreshing handles and retrying."
                                ),
                            );
                            Self::perform_refresh(&mut *backend, &shared, &refresh_done);
                            thread::sleep(Duration::from_millis(25));
                            match backend.write_monitor_brightness(key, next_percent, true) {
                                Ok(low_level) => {
                                    wrote_ok = true;
                                    let mut st = shared.0.lock().unwrap();
                                    if low_level {
                                        st.prefer_low_level.insert(key.to_ascii_uppercase());
                                    }
                                    if let Some(m) = st
                                        .monitors
                                        .iter_mut()
                                        .find(|m| m.device_key.eq_ignore_ascii_case(key))
                                    {
                                        m.current_percent = next_percent;
                                    }
                                }
                                Err(err) => {
                                    config::append_log(
                                        "ddc.log",
                                        &format!(
                                            "Write retry STILL failed for {key} err={err}"
                                        ),
                                    );
                                    let mut st = shared.0.lock().unwrap();
                                    st.pending_writes.remove(key);
                                    continue;
                                }
                            }
                        }
                    }
                }

                {
                    let mut st = shared.0.lock().unwrap();
                    if let Some(latest) = st.pending_writes.get(key) {
                        if progress >= 1.0
                            && latest.start_at == trans.start_at
                            && latest.target_percent == trans.target_percent
                        {
                            st.pending_writes.remove(key);
                            if wrote_ok {
                                any_finished_wrote = true;
                            }
                        } else {
                            any_remaining = true;
                        }
                    }
                }

                if idx + 1 < keys.len() {
                    thread::sleep(Duration::from_millis(5));
                }
            }

            if any_finished_wrote {
                if let Some(cb) = on_transition_finished.lock().unwrap().as_ref().cloned() {
                    cb();
                }
            }

            if any_remaining {
                thread::sleep(Duration::from_millis(15));
            }
        }
    }

    fn drain_fast_commands(
        backend: &mut dyn PlatformBackend,
        shared: &Arc<(Mutex<WorkerState>, Condvar)>,
        fast_rx: &Receiver<FastCommand>,
    ) {
        while let Ok(cmd) = fast_rx.try_recv() {
            match cmd {
                FastCommand::ReadBuiltin(reply) => {
                    let _ = reply.send(backend.read_builtin_brightness());
                }
                FastCommand::WriteBuiltin(pct, reply) => {
                    let ok = backend.write_builtin_brightness(pct);
                    if ok {
                        let mut st = shared.0.lock().unwrap();
                        if let Some(m) = st.monitors.iter_mut().find(|m| m.is_builtin) {
                            m.current_percent = pct.clamp(0, 100);
                        }
                    }
                    let _ = reply.send(ok);
                }
                FastCommand::WritePower(pct) => {
                    backend.write_system_power_brightness(pct);
                }
            }
        }
    }

    fn perform_refresh(
        backend: &mut dyn PlatformBackend,
        shared: &Arc<(Mutex<WorkerState>, Condvar)>,
        refresh_done: &Arc<(Mutex<u64>, Condvar)>,
    ) {
        let prefer_list: Vec<String> = {
            let st = shared.0.lock().unwrap();
            st.prefer_low_level.iter().cloned().collect()
        };
        let list = backend.enumerate_monitors(&prefer_list);
        let caps = backend.capabilities(&list);
        {
            let mut st = shared.0.lock().unwrap();
            st.monitors = list;
            st.capabilities = caps;
        }
        {
            let mut seq = refresh_done.0.lock().unwrap();
            *seq += 1;
            refresh_done.1.notify_all();
        }
    }
}

impl Drop for MonitorWorker {
    fn drop(&mut self) {
        {
            let mut st = self.shared.0.lock().unwrap();
            st.stop_requested = true;
            self.shared.1.notify_all();
        }
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

enum FastCommand {
    ReadBuiltin(mpsc::SyncSender<Option<i32>>),
    WriteBuiltin(i32, mpsc::SyncSender<bool>),
    WritePower(i32),
}

// --- 对外业务协调器 ---

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UiStatePayload {
    pub config: AppConfig,
    pub monitors: Vec<MonitorInfoItem>,
    pub capabilities: PlatformCapabilities,
    pub hotkey_up_registered: bool,
    pub hotkey_down_registered: bool,
    pub autostart_enabled: bool,
    pub last_hid_usage: Option<u16>,
    pub last_hid_usage_page: Option<u16>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OsdPayload {
    pub master_percent: i32,
    pub title: String,
    pub summaries: Vec<String>,
}

struct CoordinatorInner {
    config: AppConfig,
    hotkey_up_registered: bool,
    hotkey_down_registered: bool,
    autostart_enabled: bool,
    last_hid_usage: Option<u16>,
    last_hid_usage_page: Option<u16>,
}

pub struct AppCoordinator {
    inner: Mutex<CoordinatorInner>,
    worker: MonitorWorker,
    app_handle: AppHandle,
    tray_updater: Mutex<Option<Arc<dyn Fn(i32, bool) + Send + Sync>>>,
}

impl AppCoordinator {
    pub fn new(
        app_handle: AppHandle,
        event_tx: Sender<PlatformEvent>,
        autostart_enabled: bool,
    ) -> Arc<Self> {
        let mut cfg = config::load_config();
        let worker = MonitorWorker::new(&cfg, Some(event_tx));

        let monitors = worker.monitors();
        let caps = worker.capabilities();

        // 首次启动或存在活跃内置屏时对齐主亮度
        if caps.has_builtin_display {
            if let Some(builtin_cur) = monitors
                .iter()
                .find(|m| m.is_builtin)
                .map(|m| m.current_percent)
                .or_else(|| worker.read_builtin_brightness_sync())
            {
                cfg.master_brightness = builtin_cur.clamp(0, 100);
            }
            for m in &monitors {
                if !m.is_builtin && m.is_ddc_supported {
                    cfg.get_or_create_mapping(&m.device_key, &m.friendly_name);
                }
            }
            config::save_config(&cfg);
        } else if cfg.monitors.is_empty() {
            let mut max_cur = 0;
            let mut count = 0;
            for m in &monitors {
                if !m.is_ddc_supported {
                    continue;
                }
                count += 1;
                if m.current_percent > max_cur {
                    max_cur = m.current_percent;
                }
            }
            if count > 0 && max_cur > 0 {
                cfg.master_brightness = max_cur;
                for m in &monitors {
                    if !m.is_ddc_supported {
                        continue;
                    }
                    let map = cfg.get_or_create_mapping(&m.device_key, &m.friendly_name);
                    map.min_brightness = 0;
                    map.max_brightness =
                        ((m.current_percent as f64 * 100.0) / max_cur as f64).round() as i32;
                    map.max_brightness = map.max_brightness.max(10);
                }
                config::save_config(&cfg);
            }
        }

        let coordinator = Arc::new(Self {
            inner: Mutex::new(CoordinatorInner {
                config: cfg,
                hotkey_up_registered: false,
                hotkey_down_registered: false,
                autostart_enabled,
                last_hid_usage: None,
                last_hid_usage_page: None,
            }),
            worker,
            app_handle,
            tray_updater: Mutex::new(None),
        });

        let weak_coord = Arc::downgrade(&coordinator);
        coordinator
            .worker
            .set_on_transition_finished(Arc::new(move || {
                if let Some(coord) = weak_coord.upgrade() {
                    coord.emit_state_updated();
                }
            }));

        // 启动若连接外接屏且开启了跟随内置屏，先提取配置释放锁再同步一次外接屏
        if caps.has_builtin_display {
            let (should_sync, cfg_snap, master) = {
                let g = coordinator.inner.lock().unwrap();
                (
                    g.config.follow_builtin_brightness,
                    g.config.clone(),
                    g.config.master_brightness,
                )
            };
            if should_sync {
                coordinator.apply_external_monitors(&cfg_snap, master);
            }
        }

        coordinator
    }

    pub fn set_tray_updater(&self, updater: Arc<dyn Fn(i32, bool) + Send + Sync>) {
        *self.tray_updater.lock().unwrap() = Some(updater);
    }

    pub fn set_hotkey_status(&self, up_ok: bool, down_ok: bool) {
        {
            let mut g = self.inner.lock().unwrap();
            g.hotkey_up_registered = up_ok;
            g.hotkey_down_registered = down_ok;
        }
        self.emit_state_updated();
    }

    pub fn set_autostart_flag(&self, enabled: bool) {
        {
            let mut g = self.inner.lock().unwrap();
            g.autostart_enabled = enabled;
            if enabled && !g.config.autostart_guide_dismissed {
                g.config.autostart_guide_dismissed = true;
                config::save_config(&g.config);
            }
        }
        self.update_tray();
        self.emit_state_updated();
    }

    pub fn dismiss_autostart_guide(&self) {
        {
            let mut g = self.inner.lock().unwrap();
            if !g.config.autostart_guide_dismissed {
                g.config.autostart_guide_dismissed = true;
                config::save_config(&g.config);
            }
        }
        self.emit_state_updated();
    }

    pub fn current_config(&self) -> AppConfig {
        self.inner.lock().unwrap().config.clone()
    }

    pub fn get_ui_state(&self) -> UiStatePayload {
        let mut g = self.inner.lock().unwrap();
        let monitors = self.worker.monitors();
        let caps = self.worker.capabilities();
        let mut changed = false;
        for m in &monitors {
            if m.is_builtin {
                continue;
            }
            if !g
                .config
                .monitors
                .iter()
                .any(|x| x.device_key.eq_ignore_ascii_case(&m.device_key))
            {
                g.config.get_or_create_mapping(&m.device_key, &m.friendly_name);
                changed = true;
            }
        }
        if changed {
            config::save_config(&g.config);
        }

        UiStatePayload {
            config: g.config.clone(),
            monitors,
            capabilities: caps,
            hotkey_up_registered: g.hotkey_up_registered,
            hotkey_down_registered: g.hotkey_down_registered,
            autostart_enabled: g.autostart_enabled,
            last_hid_usage: g.last_hid_usage,
            last_hid_usage_page: g.last_hid_usage_page,
        }
    }

    pub fn step_master_brightness(&self, direction: i32) {
        let (next, show_osd) = {
            let g = self.inner.lock().unwrap();
            let next = g.config.master_brightness + direction * config::DEFAULT_STEP_PERCENT;
            (next, g.config.show_osd)
        };
        self.set_master_brightness(next, show_osd, true);
    }

    pub fn set_master_brightness(&self, new_master: i32, show_osd: bool, write_source: bool) {
        let clamped = new_master.clamp(0, 100);
        let cfg_snapshot = {
            let mut g = self.inner.lock().unwrap();
            g.config.master_brightness = clamped;
            config::save_config(&g.config);
            g.config.clone()
        };

        let caps = self.worker.capabilities();
        if write_source {
            if caps.has_builtin_display {
                self.worker.write_builtin_brightness_sync(clamped);
            } else if caps.supports_power_brightness {
                self.worker.write_system_power_brightness(clamped);
            }
        }

        self.apply_external_monitors(&cfg_snapshot, clamped);
        self.update_tray();
        self.emit_state_updated();

        if show_osd {
            self.trigger_osd(&cfg_snapshot, clamped, caps.has_builtin_display);
        }
    }

    /// 独立调节单个显示器的硬件亮度，不联动其他显示器。
    pub fn set_monitor_brightness(&self, device_key: &str, value: i32) {
        let clamped = value.clamp(0, 100);
        let monitors = self.worker.monitors();
        let Some(mon) = monitors
            .iter()
            .find(|m| m.device_key.eq_ignore_ascii_case(device_key))
        else {
            return;
        };

        if mon.is_builtin {
            if self.worker.write_builtin_brightness_sync(clamped) {
                {
                    let mut g = self.inner.lock().unwrap();
                    g.config.master_brightness = clamped;
                    config::save_config(&g.config);
                }
                self.update_tray();
                self.emit_state_updated();
            }
            return;
        }

        if mon.is_ddc_supported {
            self.worker.queue_monitor_brightness(&mon.device_key, clamped);
        }
    }

    fn apply_external_monitors(&self, cfg: &AppConfig, master: i32) {
        let monitors = self.worker.monitors();
        let mut mutable_cfg = cfg.clone();
        let mut added = false;

        for mon in &monitors {
            if mon.is_builtin || !mon.is_ddc_supported {
                continue;
            }
            let existed = mutable_cfg
                .monitors
                .iter()
                .any(|m| m.device_key.eq_ignore_ascii_case(&mon.device_key));
            let mapping = mutable_cfg
                .get_or_create_mapping(&mon.device_key, &mon.friendly_name)
                .clone();
            if !existed {
                added = true;
            }
            if !mapping.enabled {
                continue;
            }
            let mapped = mapping.map_brightness(master);
            self.worker.queue_monitor_brightness(&mon.device_key, mapped);
        }

        if added {
            let mut g = self.inner.lock().unwrap();
            g.config.monitors = mutable_cfg.monitors;
            config::save_config(&g.config);
        }
    }

    pub fn update_monitor_mapping(
        &self,
        device_key: String,
        friendly_name: String,
        enabled: bool,
        min_brightness: i32,
        max_brightness: i32,
    ) {
        let (cfg_snapshot, master) = {
            let mut g = self.inner.lock().unwrap();
            let map = g.config.get_or_create_mapping(&device_key, &friendly_name);
            map.enabled = enabled;
            map.min_brightness = min_brightness.clamp(0, 100);
            map.max_brightness = max_brightness.clamp(0, 100);
            config::save_config(&g.config);
            (g.config.clone(), g.config.master_brightness)
        };

        self.apply_external_monitors(&cfg_snapshot, master);
        self.emit_state_updated();
    }

    pub fn calibrate_from_current_hardware(&self) -> Result<(), String> {
        self.worker.refresh_monitors();
        let monitors = self.worker.monitors();
        let builtin_opt = monitors.iter().find(|m| m.is_builtin);

        let mut g = self.inner.lock().unwrap();

        if let Some(builtin) = builtin_opt {
            let master = builtin.current_percent.clamp(0, 100);
            if master <= 0 {
                return Err("内置屏当前亮度为 0%，请先调高内置屏亮度后再校准。".to_string());
            }
            let enabled_ext_count = monitors
                .iter()
                .filter(|m| {
                    !m.is_builtin
                        && m.is_ddc_supported
                        && g.config
                            .get_or_create_mapping(&m.device_key, &m.friendly_name)
                            .enabled
                })
                .count();
            if enabled_ext_count == 0 {
                return Err("未找到已启用的外接 DDC/CI 显示器。".to_string());
            }

            g.config.master_brightness = master;
            for mon in &monitors {
                if mon.is_builtin || !mon.is_ddc_supported {
                    continue;
                }
                let map = g.config.get_or_create_mapping(&mon.device_key, &mon.friendly_name);
                if !map.enabled {
                    continue;
                }
                let ext_cur = mon.current_percent.clamp(0, 100);
                if ext_cur <= master {
                    map.min_brightness = 0;
                    map.max_brightness =
                        (((ext_cur as f64 * 100.0) / master as f64).round() as i32).clamp(1, 100);
                } else if master < 100 {
                    map.max_brightness = 100;
                    map.min_brightness =
                        ((((ext_cur - master) as f64 * 100.0) / (100 - master) as f64).round()
                            as i32)
                            .clamp(0, 100);
                } else {
                    map.min_brightness = 0;
                    map.max_brightness = 100;
                }
            }
        } else {
            let mut max_cur = 0;
            for mon in &monitors {
                if !mon.is_ddc_supported {
                    continue;
                }
                let map = g.config.get_or_create_mapping(&mon.device_key, &mon.friendly_name);
                if map.enabled && mon.current_percent > max_cur {
                    max_cur = mon.current_percent;
                }
            }
            if max_cur <= 0 {
                return Err("无法从已启用的显示器读取有效亮度。".to_string());
            }
            g.config.master_brightness = max_cur;
            for mon in &monitors {
                if !mon.is_ddc_supported {
                    continue;
                }
                let map = g.config.get_or_create_mapping(&mon.device_key, &mon.friendly_name);
                if !map.enabled {
                    continue;
                }
                map.min_brightness = 0;
                map.max_brightness =
                    (((mon.current_percent as f64 * 100.0) / max_cur as f64).round() as i32)
                        .clamp(1, 100);
            }
        }

        config::save_config(&g.config);
        drop(g);
        self.update_tray();
        self.emit_state_updated();
        Ok(())
    }

    pub fn refresh_monitors(&self) {
        self.worker.refresh_monitors();
        let monitors = self.worker.monitors();
        let caps = self.worker.capabilities();
        if caps.has_builtin_display {
            if let Some(builtin) = monitors.iter().find(|m| m.is_builtin) {
                let mut g = self.inner.lock().unwrap();
                g.config.master_brightness = builtin.current_percent.clamp(0, 100);
                config::save_config(&g.config);
            }
        }
        self.update_tray();
        self.emit_state_updated();
    }

    pub fn update_preferences(&self, mut next_cfg: AppConfig) -> AppConfig {
        let saved = {
            let mut g = self.inner.lock().unwrap();
            next_cfg.master_brightness = g.config.master_brightness;
            next_cfg.monitors = g.config.monitors.clone();
            next_cfg.autostart_guide_dismissed = g.config.autostart_guide_dismissed;
            if next_cfg.consumer_up_usage == 0 {
                next_cfg.consumer_up_usage = g.config.consumer_up_usage;
            }
            if next_cfg.consumer_down_usage == 0 {
                next_cfg.consumer_down_usage = g.config.consumer_down_usage;
            }
            g.config = next_cfg;
            config::save_config(&g.config);
            g.config.clone()
        };

        self.worker.update_config_snapshot(&saved);
        self.emit_state_updated();
        saved
    }

    pub fn bind_last_hid(&self, bind_up: bool) {
        let saved = {
            let mut g = self.inner.lock().unwrap();
            let Some(usage) = g.last_hid_usage else {
                return;
            };
            if bind_up {
                g.config.consumer_up_usage = usage;
            } else {
                g.config.consumer_down_usage = usage;
            }
            config::save_config(&g.config);
            g.config.clone()
        };
        self.worker.update_config_snapshot(&saved);
        self.emit_state_updated();
    }

    pub fn handle_platform_event(&self, evt: PlatformEvent) {
        match evt {
            PlatformEvent::BuiltinBrightnessChanged(pct) => {
                let (follow, show_osd) = {
                    let g = self.inner.lock().unwrap();
                    (g.config.follow_builtin_brightness, g.config.show_osd)
                };
                if follow {
                    self.set_master_brightness(pct, show_osd, false);
                } else {
                    // 即使关闭了自动跟随外接屏，也同步更新 UI 里的内置屏当前亮度显示
                    self.worker.refresh_monitors();
                    self.emit_state_updated();
                }
            }
            PlatformEvent::BrightnessStepRequested(dir) => {
                self.step_master_brightness(dir);
            }
            PlatformEvent::SystemPowerBrightnessChanged(pct) => {
                let show_osd = self.inner.lock().unwrap().config.show_osd;
                self.set_master_brightness(pct, show_osd, false);
            }
            PlatformEvent::DisplayConfigurationChanged { woke_from_sleep } => {
                self.worker.refresh_monitors();
                let monitors = self.worker.monitors();
                let caps = self.worker.capabilities();

                let (resync_on_wake, follow_builtin, mut master) = {
                    let mut g = self.inner.lock().unwrap();
                    if caps.has_builtin_display {
                        if let Some(b) = monitors.iter().find(|m| m.is_builtin) {
                            g.config.master_brightness = b.current_percent.clamp(0, 100);
                            config::save_config(&g.config);
                        }
                    }
                    (
                        g.config.resync_on_wake,
                        g.config.follow_builtin_brightness,
                        g.config.master_brightness,
                    )
                };

                if woke_from_sleep && resync_on_wake {
                    if caps.has_builtin_display && follow_builtin {
                        if let Some(b) = self.worker.read_builtin_brightness_sync() {
                            master = b;
                            let mut g = self.inner.lock().unwrap();
                            g.config.master_brightness = master;
                            config::save_config(&g.config);
                        }
                    }
                    let cfg_snap = self.inner.lock().unwrap().config.clone();
                    self.apply_external_monitors(&cfg_snap, master);
                }

                self.update_tray();
                self.emit_state_updated();
            }
            PlatformEvent::HidConsumerKeyDetected { usage_page, usage } => {
                {
                    let mut g = self.inner.lock().unwrap();
                    g.last_hid_usage = Some(usage);
                    g.last_hid_usage_page = Some(usage_page);
                }
                self.emit_state_updated();
            }
            PlatformEvent::ShowSettingsRequested => {
                show_main_window(&self.app_handle);
            }
        }
    }

    fn update_tray(&self) {
        let (master, autostart) = {
            let g = self.inner.lock().unwrap();
            (g.config.master_brightness, g.autostart_enabled)
        };
        if let Some(cb) = self.tray_updater.lock().unwrap().as_ref() {
            cb(master, autostart);
        }
    }

    fn emit_state_updated(&self) {
        let payload = self.get_ui_state();
        let _ = self.app_handle.emit_to("main", "state-updated", payload);
    }

    fn trigger_osd(&self, cfg: &AppConfig, master: i32, has_builtin: bool) {
        let monitors = self.worker.monitors();
        let mut summaries = Vec::new();
        for m in &monitors {
            if m.is_builtin || !m.is_ddc_supported {
                continue;
            }
            let map = cfg
                .monitors
                .iter()
                .find(|x| x.device_key.eq_ignore_ascii_case(&m.device_key));
            if let Some(mapping) = map {
                if !mapping.enabled {
                    continue;
                }
                summaries.push(format!(
                    "{}: {}%",
                    m.friendly_name,
                    mapping.map_brightness(master)
                ));
            } else {
                summaries.push(format!("{}: {}%", m.friendly_name, master));
            }
        }

        let payload = OsdPayload {
            master_percent: master,
            title: if has_builtin {
                "内置屏亮度同步".to_string()
            } else {
                "系统亮度".to_string()
            },
            summaries,
        };

        let app_handle = self.app_handle.clone();
        let _ = self.app_handle.run_on_main_thread(move || {
            if let Some(osd_win) = app_handle.get_webview_window("osd") {
                position_osd_top_center(&osd_win);
                #[cfg(target_os = "macos")]
                {
                    crate::platform::macos::show_macos_osd_without_focus(&osd_win);
                }
                #[cfg(not(target_os = "macos"))]
                {
                    let _ = osd_win.show();
                }
                let _ = osd_win.emit("osd-update", payload);
            }
        });
    }
}

pub fn show_main_window(app: &AppHandle) {
    let app_handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(win) = app_handle.get_webview_window("main") {
            let _ = win.unminimize();
            let _ = win.show();
            let _ = win.set_focus();
        }
    });
}

fn position_osd_top_center(osd_win: &tauri::WebviewWindow) {
    if let Ok(Some(monitor)) = osd_win.primary_monitor() {
        let size = monitor.size();
        let pos = monitor.position();
        let scale = monitor.scale_factor();
        let win_w = (372.0 * scale) as i32;
        let x = pos.x + ((size.width as i32 - win_w) / 2);
        let y = pos.y + (56.0 * scale) as i32;
        let _ = osd_win.set_position(tauri::PhysicalPosition::new(x, y));
    }
}

/// 命令行 `--probe` 模式：直接输出显示器、亮度与映射诊断信息后退出。
pub fn run_probe() -> i32 {
    let mut cfg = config::load_config();
    let mut backend = platform::create_platform_backend(
        None,
        cfg.enable_consumer_keys,
        cfg.consumer_up_usage,
        cfg.consumer_down_usage,
        cfg.listen_power_brightness,
        cfg.write_power_brightness,
    );

    let monitors = backend.enumerate_monitors(&[]);
    let caps = backend.capabilities(&monitors);

    println!("Platform={}", caps.platform);
    println!("HasBuiltinDisplay={}", caps.has_builtin_display);
    if caps.has_builtin_display {
        let b = backend.read_builtin_brightness();
        println!(
            "BuiltinBrightness={}",
            b.map(|v| v.to_string()).unwrap_or_else(|| "N/A".to_string())
        );
    }
    if caps.supports_hid_consumer {
        println!("RawInputRegistered={}", caps.raw_input_registered);
    }
    if caps.supports_power_brightness {
        let p = backend.read_system_power_brightness();
        println!(
            "SystemPowerBrightness={}",
            p.map(|v| v.to_string()).unwrap_or_else(|| "N/A".to_string())
        );
    }

    println!("MonitorCount={}", monitors.len());
    for m in &monitors {
        if m.is_builtin {
            println!(
                "Monitor: {} | Key={} | Builtin=true | Primary={} | Current={}% | Mode=DirectMaster",
                m.friendly_name, m.device_key, m.is_primary, m.current_percent
            );
        } else {
            let master = if caps.has_builtin_display {
                backend
                    .read_builtin_brightness()
                    .unwrap_or(cfg.master_brightness)
            } else {
                cfg.master_brightness
            };
            let map = cfg.get_or_create_mapping(&m.device_key, &m.friendly_name);
            println!(
                "Monitor: {} | Key={} | Builtin=false | Primary={} | DDC={} | Range={}..{} | Current={}% | Mapped({}%)={}%",
                m.friendly_name,
                m.device_key,
                m.is_primary,
                m.is_ddc_supported,
                m.hw_min,
                m.hw_max,
                m.current_percent,
                master,
                map.map_brightness(master)
            );
        }
    }

    0
}
