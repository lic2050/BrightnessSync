use crate::controller::{show_main_window, AppCoordinator};
use std::sync::Arc;
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
#[cfg(not(target_os = "macos"))]
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
#[cfg(target_os = "macos")]
use tauri::tray::{TrayIcon, TrayIconBuilder};
use tauri::{AppHandle, Wry};

pub fn setup_tray(
    app: &AppHandle,
    coordinator: Arc<AppCoordinator>,
    autostart_enabled: bool,
    on_toggle_autostart: Arc<dyn Fn(bool) + Send + Sync>,
) -> tauri::Result<TrayIcon<Wry>> {
    let item_open = MenuItem::with_id(app, "open_settings", "打开设置面板", true, None::<&str>)?;
    let initial_master = coordinator.current_config().master_brightness;
    let item_status = MenuItem::with_id(
        app,
        "status_master",
        format!("当前主亮度: {initial_master}%"),
        false,
        None::<&str>,
    )?;
    let item_up = MenuItem::with_id(app, "bright_up", "亮度增加 (+)", true, None::<&str>)?;
    let item_down = MenuItem::with_id(app, "bright_down", "亮度降低 (-)", true, None::<&str>)?;
    let item_refresh = MenuItem::with_id(app, "refresh", "刷新显示器", true, None::<&str>)?;
    let item_autostart = CheckMenuItem::with_id(
        app,
        "autostart",
        "开机自动启动",
        true,
        autostart_enabled,
        None::<&str>,
    )?;
    let item_exit = MenuItem::with_id(app, "quit", "退出 BrightnessSync", true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[
            &item_open,
            &PredefinedMenuItem::separator(app)?,
            &item_status,
            &item_up,
            &item_down,
            &item_refresh,
            &PredefinedMenuItem::separator(app)?,
            &item_autostart,
            &PredefinedMenuItem::separator(app)?,
            &item_exit,
        ],
    )?;

    #[cfg(target_os = "macos")]
    let icon = Image::from_bytes(include_bytes!("../icons/tray-macos.png"))?;
    #[cfg(not(target_os = "macos"))]
    let icon = Image::from_bytes(include_bytes!("../icons/tray-win.png"))?;

    let mut builder = TrayIconBuilder::with_id("main-tray")
        .menu(&menu)
        .tooltip(format!("BrightnessSync - 系统亮度 {initial_master}%"));

    #[cfg(target_os = "macos")]
    {
        builder = builder.icon_templated(icon).show_menu_on_left_click(true);
    }

    #[cfg(not(target_os = "macos"))]
    {
        builder = builder.icon(icon).show_menu_on_left_click(false);
    }

    let coord_menu = Arc::clone(&coordinator);
    let autostart_item_for_menu = item_autostart.clone();
    let autostart_cb = Arc::clone(&on_toggle_autostart);

    let tray = builder
        .on_menu_event(move |app_handle, event| match event.id().as_ref() {
            "open_settings" => {
                show_main_window(app_handle);
            }
            "bright_up" => {
                let c = Arc::clone(&coord_menu);
                std::thread::spawn(move || c.step_master_brightness(1));
            }
            "bright_down" => {
                let c = Arc::clone(&coord_menu);
                std::thread::spawn(move || c.step_master_brightness(-1));
            }
            "refresh" => {
                let c = Arc::clone(&coord_menu);
                std::thread::spawn(move || c.refresh_monitors());
            }
            "autostart" => {
                let checked = autostart_item_for_menu.is_checked().unwrap_or(false);
                autostart_cb(checked);
            }
            "quit" => {
                app_handle.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray_icon, event| {
            #[cfg(not(target_os = "macos"))]
            {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    show_main_window(tray_icon.app_handle());
                }
            }
            #[cfg(target_os = "macos")]
            {
                let _ = (tray_icon, event);
            }
        })
        .build(app)?;

    let show_tray = coordinator.current_config().show_tray_icon;
    let _ = tray.set_visible(show_tray);

    let app_for_update = app.clone();
    let tray_for_update = tray.clone();
    let status_for_update = item_status;
    let autostart_for_update = item_autostart;

    coordinator.set_tray_updater(Arc::new(move |master, autostart| {
        let status_item = status_for_update.clone();
        let autostart_item = autostart_for_update.clone();
        let tray_item = tray_for_update.clone();
        let _ = app_for_update.run_on_main_thread(move || {
            let _ = status_item.set_text(format!("当前主亮度: {master}%"));
            let _ = autostart_item.set_checked(autostart);
            let _ = tray_item.set_tooltip(Some(format!("BrightnessSync - 系统亮度 {master}%")));
        });
    }));

    Ok(tray)
}
