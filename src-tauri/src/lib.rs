mod config;
mod dict;
mod engine;
mod hook;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use config::{load_config, load_stats, save_config, save_stats, AppConfig, AppStats};
use serde::Serialize;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tauri_plugin_autostart::ManagerExt;

struct SharedState {
    config: Arc<Mutex<AppConfig>>,
    stats: Arc<Mutex<AppStats>>,
    data_dir: PathBuf,
}

#[derive(Serialize)]
struct StatsResponse {
    total_fixes: u64,
    saved_keystrokes: u64,
    undone_fixes: u64,
    last_7_days: Vec<(String, u64)>,
}

#[tauri::command]
fn get_config(state: State<'_, SharedState>) -> AppConfig {
    state.config.lock().map(|c| c.clone()).unwrap_or_default()
}

#[tauri::command]
fn save_app_config(
    app: AppHandle,
    state: State<'_, SharedState>,
    new_config: AppConfig,
) -> Result<(), String> {
    let autostart_want = new_config.autostart;
    if let Ok(mut guard) = state.config.lock() {
        *guard = new_config.clone();
    }
    save_config(&state.data_dir, &new_config);

    let al = app.autolaunch();
    if autostart_want {
        let _ = al.enable();
    } else {
        let _ = al.disable();
    }

    let _ = app.emit("config-updated", new_config);
    Ok(())
}

#[tauri::command]
fn get_stats(state: State<'_, SharedState>) -> StatsResponse {
    let guard = state.stats.lock().map(|s| s.clone()).unwrap_or_default();
    StatsResponse {
        total_fixes: guard.total_fixes,
        saved_keystrokes: guard.saved_keystrokes,
        undone_fixes: guard.undone_fixes,
        last_7_days: guard.last_7_days(),
    }
}

#[tauri::command]
fn reset_stats(state: State<'_, SharedState>) -> StatsResponse {
    let empty = AppStats::default();
    if let Ok(mut guard) = state.stats.lock() {
        *guard = empty.clone();
    }
    save_stats(&state.data_dir, &empty);
    StatsResponse {
        total_fixes: 0,
        saved_keystrokes: 0,
        undone_fixes: 0,
        last_7_days: empty.last_7_days(),
    }
}

#[tauri::command]
fn hide_to_tray(app: AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.hide();
        hook::set_window_visible(false);
    }
}

#[tauri::command]
fn minimize_main_window(app: AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.minimize();
        hook::set_window_visible(false);
    }
}

fn show_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
        hook::set_window_visible(true);
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let start_minimized = std::env::args().any(|a| a == "--minimized");

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main_window(app);
        }))
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .args(["--minimized"])
                .build(),
        )
        .setup(move |app| {
            let data_dir = app
                .path()
                .app_config_dir()
                .unwrap_or_else(|_| PathBuf::from("."));

            let cfg = Arc::new(Mutex::new(load_config(&data_dir)));
            let stats = Arc::new(Mutex::new(load_stats(&data_dir)));

            app.manage(SharedState {
                config: cfg.clone(),
                stats: stats.clone(),
                data_dir: data_dir.clone(),
            });

            // Системный трей
            let open_i = MenuItem::with_id(app, "open", "Открыть RemKeys", true, None::<&str>)?;
            let pause_i = MenuItem::with_id(app, "pause", "Пауза / Возобновить", true, None::<&str>)?;
            let quit_i = MenuItem::with_id(app, "quit", "Выход", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open_i, &pause_i, &quit_i])?;

            let mut tray_builder = TrayIconBuilder::new()
                .menu(&menu)
                .show_menu_on_left_click(false)
                .tooltip("RemKeys — Умный ввод")
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => show_main_window(app),
                    "pause" => {
                        if let Some(st) = app.try_state::<SharedState>() {
                            if let Ok(mut guard) = st.config.lock() {
                                guard.paused = !guard.paused;
                                let cloned = guard.clone();
                                save_config(&st.data_dir, &cloned);
                                let _ = app.emit("config-updated", cloned);
                            }
                        }
                    }
                    "quit" => {
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_main_window(tray.app_handle());
                    }
                });

            if let Some(icon) = app.default_window_icon() {
                tray_builder = tray_builder.icon(icon.clone());
            }
            let _tray = tray_builder.build(app)?;

            if start_minimized {
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.hide();
                    hook::set_window_visible(false);
                }
            }

            hook::start_hook_thread(app.handle().clone(), cfg, stats, data_dir);
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
                hook::set_window_visible(false);
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_config,
            save_app_config,
            get_stats,
            reset_stats,
            hide_to_tray,
            minimize_main_window,
        ])
        .run(tauri::generate_context!())
        .expect("error while running RemKeys");
}
