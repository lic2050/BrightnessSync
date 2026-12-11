mod config;
mod controller;
mod platform;
mod tray;

use crate::config::AppConfig;
use crate::controller::{show_main_window, AppCoordinator, UiStatePayload};
use crate::platform::PlatformEvent;
use std::sync::{mpsc, Arc};
use tauri::{AppHandle, Manager, State, WindowEvent};
#[cfg(not(target_os = "macos"))]
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

pub struct ManagedState {
    pub coordinator: Arc<AppCoordinator>,
}

/// 重新绑定全局快捷键，并将实际注册结果同步到协调器。
fn reload_global_shortcuts(app: &AppHandle, coordinator: &Arc<AppCoordinator>) {
    let cfg = coordinator.current_config();
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();

    if !cfg.enable_custom_hotkeys {
        coordinator.set_hotkey_status(false, false);
        return;
    }

    let mut up_ok = false;
    let mut down_ok = false;

    let up_acc = cfg.hotkey_up.trim().to_string();
    if !up_acc.is_empty() {
        let coord_up = Arc::clone(coordinator);
        if gs
            .on_shortcut(up_acc.as_str(), move |_app, _shortcut, event| {
                if event.state() == ShortcutState::Pressed {
                    let c = Arc::clone(&coord_up);
                    std::thread::spawn(move || c.step_master_brightness(1));
                }
            })
            .is_ok()
        {
            up_ok = true;
        }
    }

    let down_acc = cfg.hotkey_down.trim().to_string();
    if !down_acc.is_empty() {
        let coord_down = Arc::clone(coordinator);
        if gs
            .on_shortcut(down_acc.as_str(), move |_app, _shortcut, event| {
                if event.state() == ShortcutState::Pressed {
                    let c = Arc::clone(&coord_down);
                    std::thread::spawn(move || c.step_master_brightness(-1));
                }
            })
            .is_ok()
        {
            down_ok = true;
        }
    }

    coordinator.set_hotkey_status(up_ok, down_ok);
}

fn apply_autostart_setting(app: &AppHandle, coordinator: &Arc<AppCoordinator>, enabled: bool) -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    {
        let _ = app;
        let actual = platform::macos::autostart_set_enabled(enabled)?;
        coordinator.set_autostart_flag(actual);
        Ok(actual)
    }

    #[cfg(not(target_os = "macos"))]
    {
        let autolaunch = app.autolaunch();
        let res = if enabled {
            autolaunch.enable()
        } else {
            autolaunch.disable()
        };

        if let Err(err) = res {
            return Err(err.to_string());
        }

        let actual = autolaunch.is_enabled().unwrap_or(enabled);
        coordinator.set_autostart_flag(actual);
        Ok(actual)
    }
}

// --- Tauri IPC Commands ---

#[tauri::command]
fn get_state(state: State<'_, ManagedState>) -> UiStatePayload {
    state.coordinator.get_ui_state()
}

#[tauri::command]
fn set_master_brightness(state: State<'_, ManagedState>, value: i32, show_osd: Option<bool>) {
    let coord = Arc::clone(&state.coordinator);
    let osd = show_osd.unwrap_or(false);
    std::thread::spawn(move || {
        coord.set_master_brightness(value, osd, true);
    });
}

#[tauri::command]
fn step_master_brightness(state: State<'_, ManagedState>, direction: i32) {
    let coord = Arc::clone(&state.coordinator);
    std::thread::spawn(move || {
        coord.step_master_brightness(direction);
    });
}

#[tauri::command]
fn set_monitor_brightness(state: State<'_, ManagedState>, device_key: String, value: i32) {
    let coord = Arc::clone(&state.coordinator);
    std::thread::spawn(move || {
        coord.set_monitor_brightness(&device_key, value);
    });
}

#[tauri::command]
fn update_monitor_mapping(
    state: State<'_, ManagedState>,
    device_key: String,
    friendly_name: String,
    enabled: bool,
    min_brightness: i32,
    max_brightness: i32,
) {
    let coord = Arc::clone(&state.coordinator);
    std::thread::spawn(move || {
        coord.update_monitor_mapping(
            device_key,
            friendly_name,
            enabled,
            min_brightness,
            max_brightness,
        );
    });
}

#[tauri::command]
fn calibrate_monitors(state: State<'_, ManagedState>) -> Result<UiStatePayload, String> {
    state.coordinator.calibrate_from_current_hardware()?;
    Ok(state.coordinator.get_ui_state())
}

#[tauri::command]
fn refresh_monitors(state: State<'_, ManagedState>) -> UiStatePayload {
    state.coordinator.refresh_monitors();
    state.coordinator.get_ui_state()
}

#[tauri::command]
fn update_preferences(
    app: AppHandle,
    state: State<'_, ManagedState>,
    config: AppConfig,
) -> UiStatePayload {
    let saved = state.coordinator.update_preferences(config);
    if let Some(tray) = app.tray_by_id("main-tray") {
        let _ = tray.set_visible(saved.show_tray_icon);
    }
    reload_global_shortcuts(&app, &state.coordinator);
    state.coordinator.get_ui_state()
}

#[tauri::command]
fn bind_hid_usage(state: State<'_, ManagedState>, bind_up: bool) -> UiStatePayload {
    state.coordinator.bind_last_hid(bind_up);
    state.coordinator.get_ui_state()
}

#[tauri::command]
fn set_autostart(
    app: AppHandle,
    state: State<'_, ManagedState>,
    enabled: bool,
) -> Result<bool, String> {
    apply_autostart_setting(&app, &state.coordinator, enabled)
}

#[tauri::command]
fn dismiss_autostart_guide(state: State<'_, ManagedState>) -> UiStatePayload {
    state.coordinator.dismiss_autostart_guide();
    state.coordinator.get_ui_state()
}

#[tauri::command]
fn open_login_items_settings() {
    platform::open_login_items_settings();
}

#[tauri::command]
fn open_config_dir() {
    let dir = config::config_dir();
    let _ = std::fs::create_dir_all(&dir);
    platform::open_directory_in_file_manager(&dir);
}

#[tauri::command]
fn hide_main_window(app: AppHandle) {
    let app_handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(win) = app_handle.get_webview_window("main") {
            let _ = win.hide();
        }
    });
}

#[tauri::command]
fn hide_osd_window(app: AppHandle) {
    let app_handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(win) = app_handle.get_webview_window("osd") {
            let _ = win.hide();
        }
    });
}

pub fn run_probe() -> i32 {
    controller::run_probe()
}

pub fn run() {
    let start_minimized = std::env::args().any(|a| a.eq_ignore_ascii_case("--minimized"));

    std::panic::set_hook(Box::new(|info| {
        config::append_log("error.log", &format!("Panic: {info}"));
    }));

    #[allow(unused_mut)]
    let mut builder = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main_window(app);
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build());

    #[cfg(not(target_os = "macos"))]
    {
        builder = builder.plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ));
    }

    builder
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            {
                let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
                if let Some(osd_win) = app.get_webview_window("osd") {
                    platform::macos::configure_macos_osd_window(&osd_win);
                }
            }

            #[cfg(target_os = "macos")]
            let autostart_enabled = platform::macos::autostart_is_enabled();
            #[cfg(not(target_os = "macos"))]
            let autostart_enabled = app.autolaunch().is_enabled().unwrap_or(false);
            let (event_tx, event_rx) = mpsc::channel::<PlatformEvent>();
            let coordinator =
                AppCoordinator::new(app.handle().clone(), event_tx, autostart_enabled);

            let app_for_autostart = app.handle().clone();
            let coord_for_autostart = Arc::clone(&coordinator);
            let on_toggle_autostart: Arc<dyn Fn(bool) + Send + Sync> =
                Arc::new(move |checked| {
                    let _ = apply_autostart_setting(
                        &app_for_autostart,
                        &coord_for_autostart,
                        checked,
                    );
                });

            let tray_icon = tray::setup_tray(
                app.handle(),
                Arc::clone(&coordinator),
                autostart_enabled,
                on_toggle_autostart,
            )?;
            app.manage(tray_icon);
            app.manage(ManagedState {
                coordinator: Arc::clone(&coordinator),
            });

            // 后台事件派发线程
            let coord_events = Arc::clone(&coordinator);
            std::thread::Builder::new()
                .name("PlatformEventLoop".to_string())
                .spawn(move || {
                    while let Ok(evt) = event_rx.recv() {
                        coord_events.handle_platform_event(evt);
                    }
                })
                .expect("failed to spawn event loop thread");

            reload_global_shortcuts(app.handle(), &coordinator);

            #[cfg(target_os = "macos")]
            let launched_minimized =
                start_minimized || platform::macos::was_launched_as_login_item();
            #[cfg(not(target_os = "macos"))]
            let launched_minimized = start_minimized;

            if !launched_minimized {
                show_main_window(app.handle());
            }

            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "main" {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_state,
            set_master_brightness,
            step_master_brightness,
            set_monitor_brightness,
            update_monitor_mapping,
            calibrate_monitors,
            refresh_monitors,
            update_preferences,
            bind_hid_usage,
            set_autostart,
            dismiss_autostart_guide,
            open_login_items_settings,
            open_config_dir,
            hide_main_window,
            hide_osd_window,
        ])
        .build(tauri::generate_context!())
        .expect("error while building BrightnessSync")
        .run(|app_handle, event| {
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = event {
                show_main_window(app_handle);
            }
            #[cfg(not(target_os = "macos"))]
            let _ = (app_handle, event);
        });
}
