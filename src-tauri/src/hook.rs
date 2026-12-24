use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::AppHandle;

use crate::config::{AppConfig, AppStats};

static WINDOW_VISIBLE: AtomicBool = AtomicBool::new(true);

pub fn set_window_visible(visible: bool) {
    WINDOW_VISIBLE.store(visible, Ordering::Relaxed);
}

pub fn start_hook_thread(
    app: AppHandle,
    config: Arc<Mutex<AppConfig>>,
    stats: Arc<Mutex<AppStats>>,
    data_dir: std::path::PathBuf,
) {
    #[cfg(windows)]
    win::spawn(app, config, stats, data_dir);

    #[cfg(not(windows))]
    {
        let _ = (app, config, stats, data_dir);
    }
}

#[cfg(windows)]
mod win {
    use std::path::PathBuf;
    use std::ptr;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc::{self, Sender};
    use std::sync::{Arc, Mutex, OnceLock};
    use std::thread;
    use std::time::{Duration, Instant};

    use tauri::{AppHandle, Emitter};
    use windows_sys::Win32::Foundation::{CloseHandle, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, GetKeyState, GetKeyboardLayout, SendInput, INPUT, INPUT_0,
        INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, VK_BACK, VK_CAPITAL,
        VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LCONTROL, VK_LEFT,
        VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_NEXT, VK_PRIOR, VK_RCONTROL, VK_RETURN,
        VK_RIGHT, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
    };
    use windows_sys::Win32::UI::Shell::{
        QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GetForegroundWindow, GetMessageW,
        GetWindowThreadProcessId, PostMessageW, SetWindowsHookExW, TranslateMessage,
        UnhookWindowsHookEx, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG, WH_KEYBOARD_LL,
        WM_INPUTLANGCHANGEREQUEST, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };

    use super::WINDOW_VISIBLE;
    use crate::config::{save_stats, AppConfig, AppStats};
    use crate::engine::{LayoutLang, TextEngine};

    const REMKEYS_EXTRA_INFO: usize = 0x5245_4D4B;
    const QUNS_BUSY_VAL: i32 = 2;

    #[derive(Debug, Clone, Copy)]
    struct RawKeyEvent {
        vk: u32,
        is_down: bool,
        shifted: bool,
        caps: bool,
        ctrl_or_alt_or_win: bool,
    }

    static HOOK_TX: OnceLock<Sender<RawKeyEvent>> = OnceLock::new();

    pub fn spawn(
        app: AppHandle,
        config: Arc<Mutex<AppConfig>>,
        stats: Arc<Mutex<AppStats>>,
        data_dir: PathBuf,
    ) {
        let (tx, rx) = mpsc::channel::<RawKeyEvent>();
        let _ = HOOK_TX.set(tx);

        // Рабочий поток (никакой тяжёлой логики и SendInput внутри самого хука!)
        thread::spawn(move || {
            let mut engine = TextEngine::default();
            let mut shift_down = false;
            let mut shift_interrupted = false;
            let mut last_shift_tap: Option<Instant> = None;
            let mut last_ru_hkl: Option<usize> = None;
            let mut last_en_hkl: Option<usize> = None;

            for ev in rx {
                let is_shift = ev.vk == VK_SHIFT as u32
                    || ev.vk == VK_LSHIFT as u32
                    || ev.vk == VK_RSHIFT as u32;

                if is_shift {
                    if ev.is_down {
                        if !shift_down {
                            shift_down = true;
                            shift_interrupted = false;
                        }
                    } else if shift_down {
                        shift_down = false;
                        if !shift_interrupted {
                            let cfg_snapshot = config.lock().map(|c| c.clone()).unwrap_or_default();
                            if !cfg_snapshot.paused && cfg_snapshot.double_shift_undo {
                                let now = Instant::now();
                                if let Some(prev) = last_shift_tap {
                                    if now.duration_since(prev) <= Duration::from_millis(450) {
                                        last_shift_tap = None;
                                        if let Some((bs, restore, restore_lang)) = engine.take_undo() {
                                            if should_process_foreground(&cfg_snapshot) {
                                                thread::sleep(Duration::from_millis(12));
                                                send_backspaces(bs);
                                                send_unicode(&restore);
                                                if let Some(lang) = restore_lang {
                                                    switch_active_layout(lang, last_ru_hkl, last_en_hkl);
                                                }
                                                if let Ok(mut st) = stats.lock() {
                                                    st.record_undo();
                                                    save_stats(&data_dir, &st);
                                                    let _ = app.emit("stats-updated", st.clone());
                                                }
                                            }
                                        }
                                        continue;
                                    }
                                }
                                last_shift_tap = Some(now);
                            }
                        }
                    }
                    continue;
                }

                if !ev.is_down {
                    continue;
                }

                // Любая другая клавиша сбрасывает двойной Shift
                if shift_down {
                    shift_interrupted = true;
                }
                last_shift_tap = None;

                let cfg_snapshot = match config.lock() {
                    Ok(c) => c.clone(),
                    Err(_) => continue,
                };
                if cfg_snapshot.paused {
                    engine.reset_context();
                    continue;
                }

                // Проверка активного процесса и полноэкранного режима
                if !should_process_foreground(&cfg_snapshot) {
                    engine.reset_context();
                    continue;
                }

                // Комбинации с Ctrl / Alt / Win
                if ev.ctrl_or_alt_or_win {
                    engine.reset_context();
                    continue;
                }

                // Навигация и Enter/Tab сбрасывают буфер, чтобы не стереть лишнее
                if ev.vk == VK_RETURN as u32
                    || ev.vk == VK_TAB as u32
                    || ev.vk == VK_ESCAPE as u32
                    || ev.vk == VK_LEFT as u32
                    || ev.vk == VK_RIGHT as u32
                    || ev.vk == VK_UP as u32
                    || ev.vk == VK_DOWN as u32
                    || ev.vk == VK_HOME as u32
                    || ev.vk == VK_END as u32
                    || ev.vk == VK_PRIOR as u32
                    || ev.vk == VK_NEXT as u32
                    || ev.vk == VK_DELETE as u32
                {
                    engine.reset_context();
                    continue;
                }

                if ev.vk == VK_BACK as u32 {
                    engine.pop_key();
                    continue;
                }

                // Определяем текущую раскладку активного окна
                let (active_lang, raw_hkl) = active_keyboard_layout();
                match active_lang {
                    LayoutLang::Ru => last_ru_hkl = raw_hkl,
                    LayoutLang::En => last_en_hkl = raw_hkl,
                }

                if ev.vk == VK_SPACE as u32 {
                    if let Some(corr) = engine.on_space(active_lang, &cfg_snapshot) {
                        thread::sleep(Duration::from_millis(10));
                        send_backspaces(corr.backspaces);
                        if !corr.replacement.is_empty() {
                            send_unicode(&corr.replacement);
                        }
                        if let Some(target_lang) = corr.switch_layout {
                            switch_active_layout(target_lang, last_ru_hkl, last_en_hkl);
                        }
                        if let Ok(mut st) = stats.lock() {
                            st.record_fix(corr.saved_keystrokes);
                            save_stats(&data_dir, &st);
                            let _ = app.emit("stats-updated", st.clone());
                        }
                    }
                    continue;
                }

                if let Some(ch) = engine.push_key(ev.vk, ev.shifted, ev.caps, active_lang) {
                    if WINDOW_VISIBLE.load(Ordering::Relaxed) {
                        let _ = app.emit("key-pulse", ch.to_lowercase().to_string());
                    }
                }
            }
        });

        // Поток низкоуровневого хука клавиатуры
        thread::spawn(move || unsafe {
            let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), ptr::null_mut(), 0);
            if hook.is_null() {
                return;
            }
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            UnhookWindowsHookEx(hook);
        });
    }

    unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 && lparam != 0 {
            let kb = &*(lparam as *const KBDLLHOOKSTRUCT);
            let is_injected = (kb.flags & LLKHF_INJECTED) != 0
                || kb.dwExtraInfo == REMKEYS_EXTRA_INFO;

            if !is_injected {
                let msg = wparam as u32;
                let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
                let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
                if is_down || is_up {
                    let shifted = key_down(VK_SHIFT as i32)
                        || key_down(VK_LSHIFT as i32)
                        || key_down(VK_RSHIFT as i32);
                    let caps = (GetKeyState(VK_CAPITAL as i32) & 1) != 0;
                    let mod_held = key_down(VK_CONTROL as i32)
                        || key_down(VK_LCONTROL as i32)
                        || key_down(VK_RCONTROL as i32)
                        || key_down(VK_MENU as i32)
                        || key_down(VK_LMENU as i32)
                        || key_down(VK_RMENU as i32)
                        || key_down(VK_LWIN as i32)
                        || key_down(VK_RWIN as i32);

                    if let Some(tx) = HOOK_TX.get() {
                        let _ = tx.send(RawKeyEvent {
                            vk: kb.vkCode,
                            is_down,
                            shifted,
                            caps,
                            ctrl_or_alt_or_win: mod_held,
                        });
                    }
                }
            }
        }
        CallNextHookEx(ptr::null_mut(), code, wparam, lparam)
    }

    unsafe fn key_down(vk: i32) -> bool {
        ((GetAsyncKeyState(vk) as u16) & 0x8000) != 0
    }

    fn active_keyboard_layout() -> (LayoutLang, Option<usize>) {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() {
                return (LayoutLang::En, None);
            }
            let mut pid: u32 = 0;
            let tid = GetWindowThreadProcessId(hwnd, &mut pid);
            let hkl = GetKeyboardLayout(tid);
            let hkl_val = hkl as usize;
            let primary_lang = hkl_val & 0x03FF;
            let lang = if primary_lang == 0x0019 {
                LayoutLang::Ru
            } else {
                LayoutLang::En
            };
            (lang, if hkl_val == 0 { None } else { Some(hkl_val) })
        }
    }

    fn switch_active_layout(target: LayoutLang, last_ru: Option<usize>, last_en: Option<usize>) {
        let hkl_opt = match target {
            LayoutLang::Ru => last_ru,
            LayoutLang::En => last_en,
        };
        if let Some(hkl_val) = hkl_opt {
            unsafe {
                let hwnd = GetForegroundWindow();
                if !hwnd.is_null() {
                    PostMessageW(hwnd, WM_INPUTLANGCHANGEREQUEST, 0, hkl_val as isize);
                }
            }
        }
    }

    fn foreground_process_name() -> Option<String> {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() {
                return None;
            }
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == 0 {
                return None;
            }
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return None;
            }
            let mut buf = [0u16; 512];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
            CloseHandle(handle);
            if ok == 0 || len == 0 {
                return None;
            }
            let full = String::from_utf16_lossy(&buf[..len as usize]);
            full.rsplit(['\\', '/']).next().map(|s| s.to_lowercase())
        }
    }

    fn should_process_foreground(cfg: &AppConfig) -> bool {
        // 1. Полноэкранный режим (эксклюзивные D3D игры не трогаем)
        unsafe {
            let mut state: i32 = 0;
            if SHQueryUserNotificationState(&mut state) == 0 {
                if state == QUNS_RUNNING_D3D_FULL_SCREEN {
                    return false;
                }
                if state == QUNS_BUSY_VAL && !cfg.work_in_fullscreen {
                    return false;
                }
            }
        }

        // 2. Список процессов
        if let Some(exe) = foreground_process_name() {
            // Само окно RemKeys не трогаем (внутри формы настроек удобно печатать)
            if exe == "remkeys.exe" {
                return false;
            }
            for rule in &cfg.programs {
                if !rule.enabled && exe == rule.exe.to_lowercase() {
                    return false;
                }
            }
        }

        true
    }

    fn send_backspaces(count: usize) {
        if count == 0 {
            return;
        }
        let mut inputs = Vec::with_capacity(count * 2);
        for _ in 0..count {
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VK_BACK,
                        wScan: 0,
                        dwFlags: 0,
                        time: 0,
                        dwExtraInfo: REMKEYS_EXTRA_INFO,
                    },
                },
            });
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VK_BACK,
                        wScan: 0,
                        dwFlags: KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: REMKEYS_EXTRA_INFO,
                    },
                },
            });
        }
        unsafe {
            SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            );
        }
    }

    fn send_unicode(text: &str) {
        if text.is_empty() {
            return;
        }
        let mut inputs = Vec::with_capacity(text.len() * 2);
        for ch in text.chars() {
            let mut buf = [0u16; 2];
            for &mut unit in ch.encode_utf16(&mut buf) {
                inputs.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: 0,
                            wScan: unit,
                            dwFlags: KEYEVENTF_UNICODE,
                            time: 0,
                            dwExtraInfo: REMKEYS_EXTRA_INFO,
                        },
                    },
                });
                inputs.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: 0,
                            wScan: unit,
                            dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                            time: 0,
                            dwExtraInfo: REMKEYS_EXTRA_INFO,
                        },
                    },
                });
            }
        }
        unsafe {
            SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            );
        }
    }
}
