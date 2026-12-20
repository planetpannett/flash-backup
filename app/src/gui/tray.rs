//! The tray icon (on its own thread, so it works while the window is hidden) and the window
//! modes: hidden, the small pop-up in the corner, or the full window.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::state::{Mode, Shared, TrayAction};
use crate::model::RunKind;

pub const TITLE: &str = "Flash Backup";
pub const TOAST_W: f32 = 380.0;
pub const TOAST_H: f32 = 158.0;

static FULL_RECT: Mutex<Option<(i32, i32, i32, i32)>> = Mutex::new(None);

/// The logo drawn at `size` pixels. Small sizes use the bolder version (no arrowhead, thicker
/// circle) so they stay clear; bigger ones are scaled down from a 512 px master.
pub fn logo_rgba(size: u32) -> (Vec<u8>, u32, u32) {
    let bytes: &[u8] = if size > 0 && size <= 32 {
        include_bytes!("../../../assets/flashbackup-small-256.png")
    } else {
        include_bytes!("../../../assets/flashbackup.png")
    };
    let img = image::load_from_memory(bytes).map(|i| i.to_rgba8()).unwrap_or_else(|_| image::RgbaImage::new(1, 1));
    let img = if size > 0 && img.width() != size { image::imageops::resize(&img, size, size, image::imageops::FilterType::Lanczos3) } else { img };
    let (w, h) = img.dimensions();
    (img.into_raw(), w, h)
}

#[cfg(windows)]
mod win32 {
    use super::*;
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let out = &mut *(lparam as *mut isize);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid != GetCurrentProcessId() {
            return 1;
        }
        let mut buf = [0u16; 64];
        let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if n > 0 && String::from_utf16_lossy(&buf[..n as usize]) == TITLE {
            *out = hwnd as isize;
            return 0;
        }
        1
    }

    pub fn find_main_window() -> isize {
        let mut found: isize = 0;
        unsafe {
            EnumWindows(Some(enum_proc), &mut found as *mut isize as LPARAM);
        }
        found
    }

    fn scale(hwnd: isize) -> f32 {
        let dpi = unsafe { GetDpiForWindow(hwnd as HWND) };
        if dpi == 0 {
            1.0
        } else {
            dpi as f32 / 96.0
        }
    }

    fn work_area() -> RECT {
        let mut r = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
        unsafe {
            SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut r as *mut RECT as *mut _, 0);
        }
        r
    }

    pub fn is_visible(hwnd: isize) -> bool {
        unsafe { IsWindowVisible(hwnd as HWND) != 0 && IsIconic(hwnd as HWND) == 0 }
    }

    fn remember_full(hwnd: isize) {
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        unsafe {
            if IsWindowVisible(hwnd as HWND) != 0 && IsIconic(hwnd as HWND) == 0 && IsZoomed(hwnd as HWND) == 0 && GetWindowRect(hwnd as HWND, &mut r) != 0 {
                *FULL_RECT.lock().unwrap() = Some((r.left, r.top, r.right - r.left, r.bottom - r.top));
            }
        }
    }

    pub fn hide(hwnd: isize, was_full: bool) {
        if was_full {
            remember_full(hwnd);
        }
        unsafe {
            ShowWindow(hwnd as HWND, SW_HIDE);
        }
    }

    pub fn show_toast(hwnd: isize, was_full: bool) {
        if was_full {
            remember_full(hwnd);
        }
        let s = scale(hwnd);
        let wa = work_area();
        let (w, h) = ((TOAST_W * s) as i32, (TOAST_H * s) as i32);
        let margin = (14.0 * s) as i32;
        unsafe {
            SetWindowPos(hwnd as HWND, HWND_TOPMOST, wa.right - w - margin, wa.bottom - h - margin, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            ShowWindow(hwnd as HWND, SW_SHOWNOACTIVATE);
        }
    }

    pub fn show_full(hwnd: isize) {
        let s = scale(hwnd);
        let wa = work_area();
        let (x, y, w, h) = FULL_RECT.lock().unwrap().unwrap_or_else(|| {
            let (w, h) = ((1120.0 * s) as i32, (760.0 * s) as i32);
            let w = w.min(wa.right - wa.left);
            let h = h.min(wa.bottom - wa.top);
            (wa.left + (wa.right - wa.left - w) / 2, wa.top + (wa.bottom - wa.top - h) / 2, w, h)
        });
        unsafe {
            if IsIconic(hwnd as HWND) != 0 {
                ShowWindow(hwnd as HWND, SW_RESTORE);
            }
            SetWindowPos(hwnd as HWND, HWND_NOTOPMOST, x, y, w, h, SWP_SHOWWINDOW);
            ShowWindow(hwnd as HWND, SW_SHOW);
            SetForegroundWindow(hwnd as HWND);
        }
    }

    pub fn pump() {
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

#[cfg(not(windows))]
mod win32 {
    pub fn find_main_window() -> isize {
        0
    }
    pub fn is_visible(_: isize) -> bool {
        true
    }
    pub fn hide(_: isize, _: bool) {}
    pub fn show_toast(_: isize, _: bool) {}
    pub fn show_full(_: isize) {}
    pub fn pump() {}
}

fn hwnd(shared: &Shared) -> isize {
    let mut h = shared.hwnd.load(Ordering::SeqCst);
    if h == 0 {
        h = win32::find_main_window();
        shared.hwnd.store(h, Ordering::SeqCst);
    }
    h
}

pub fn set_mode(shared: &Shared, mode: Mode) {
    let h = hwnd(shared);
    let was_full = shared.mode() == Mode::Full && win32::is_visible(h);
    *shared.mode.lock().unwrap() = mode;
    if h != 0 {
        match mode {
            Mode::Hidden => win32::hide(h, was_full),
            Mode::Toast => win32::show_toast(h, was_full),
            Mode::Full => win32::show_full(h),
        }
    }
    shared.repaint();
}

/// Starts the tray icon thread. It also decides when the pop-up should appear while the window
/// is hidden (a backup started, or an update is ready).
pub fn start(shared: Arc<Shared>) {
    std::thread::Builder::new()
        .name("tray".into())
        .spawn(move || {
            use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
            use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

            let (rgba, w, h) = logo_rgba(32);
            let icon = Icon::from_rgba(rgba.clone(), w, h).ok();
            // The same icon with a blue dot, for "update ready".
            let dotted = {
                let mut px = rgba.clone();
                for y in 0..h {
                    for x in 0..w {
                        let (dx, dy) = (x as f32 - (w as f32 - 6.0), y as f32 - 6.0);
                        if dx * dx + dy * dy <= 30.0 {
                            let i = ((y * w + x) * 4) as usize;
                            let inner = dx * dx + dy * dy <= 20.0;
                            px[i..i + 4].copy_from_slice(if inner { &[0x3B, 0x82, 0xF6, 255] } else { &[0x1B, 0x1B, 0x1B, 255] });
                        }
                    }
                }
                Icon::from_rgba(px, w, h).ok()
            };

            let menu = Menu::new();
            let open = MenuItem::new("Open Flash Backup", true, None);
            let pause = MenuItem::new("Pause the running task", false, None);
            let cancel = MenuItem::new("Cancel the running task", false, None);
            let update = MenuItem::new("No updates waiting", false, None);
            let exit = MenuItem::new("Exit", true, None);
            let _ = menu.append_items(&[
                &open,
                &PredefinedMenuItem::separator(),
                &pause,
                &cancel,
                &PredefinedMenuItem::separator(),
                &update,
                &PredefinedMenuItem::separator(),
                &exit,
            ]);
            let mut builder = TrayIconBuilder::new().with_menu(Box::new(menu)).with_tooltip(TITLE).with_menu_on_left_click(false);
            if let Some(i) = icon.clone() {
                builder = builder.with_icon(i);
            }
            let tray = match builder.build() {
                Ok(t) => t,
                Err(e) => {
                    crate::log::warn(&format!("The tray icon couldn't be created: {e}"));
                    return;
                }
            };

            let mut last_tip = String::new();
            let mut dotted_shown = false;
            let mut last_check = Instant::now();
            while !shared.exiting.load(Ordering::SeqCst) {
                win32::pump();
                while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
                    match ev {
                        TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }
                        | TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } => set_mode(&shared, Mode::Full),
                        _ => {}
                    }
                }
                while let Ok(ev) = MenuEvent::receiver().try_recv() {
                    if ev.id == *open.id() {
                        set_mode(&shared, Mode::Full);
                    } else if ev.id == *pause.id() {
                        let paused = shared.status().and_then(|s| s.current).map(|c| c.paused).unwrap_or(false);
                        let c = shared.client.clone();
                        std::thread::spawn(move || {
                            let _ = c.call(if paused { "resume" } else { "pause" }, Value::Null);
                        });
                    } else if ev.id == *cancel.id() {
                        let c = shared.client.clone();
                        std::thread::spawn(move || {
                            let _ = c.call("cancel", Value::Null);
                        });
                    } else if ev.id == *update.id() {
                        shared.push_action(TrayAction::InstallUpdate);
                        set_mode(&shared, Mode::Full);
                    } else if ev.id == *exit.id() {
                        shared.push_action(TrayAction::ConfirmExit);
                        set_mode(&shared, Mode::Full);
                    }
                }

                if last_check.elapsed() > Duration::from_millis(400) {
                    last_check = Instant::now();
                    let status = shared.status();
                    let current = status.as_ref().and_then(|s| s.current.clone());
                    // Tooltip and menu.
                    let tip = match &current {
                        Some(c) if c.paused => format!("Flash Backup – paused: {}", c.job_name),
                        Some(c) if c.percent >= 0.0 => format!("Flash Backup – {} {} ({:.0}%)", c.kind.verb().to_lowercase(), c.job_name, c.percent),
                        Some(c) => format!("Flash Backup – {} {}", c.kind.verb().to_lowercase(), c.job_name),
                        None if !shared.connected.load(Ordering::SeqCst) => "Flash Backup – not connected".into(),
                        None => "Flash Backup".into(),
                    };
                    let tip: String = tip.chars().take(120).collect();
                    if tip != last_tip {
                        let _ = tray.set_tooltip(Some(&tip));
                        last_tip = tip;
                    }
                    pause.set_enabled(current.as_ref().map(|c| c.can_pause).unwrap_or(false));
                    pause.set_text(if current.as_ref().map(|c| c.paused).unwrap_or(false) { "Resume the running task" } else { "Pause the running task" });
                    cancel.set_enabled(current.is_some());
                    let ready = status.as_ref().and_then(|s| s.update.ready_file.as_ref().and(s.update.available.clone()));
                    match &ready {
                        Some(v) => {
                            update.set_text(format!("Install update {v}"));
                            update.set_enabled(true);
                        }
                        None => {
                            update.set_text("No updates waiting");
                            update.set_enabled(false);
                        }
                    }
                    if ready.is_some() != dotted_shown {
                        dotted_shown = ready.is_some();
                        let _ = tray.set_icon(if dotted_shown { dotted.clone() } else { icon.clone() });
                    }

                    // While hidden: show the pop-up for a starting task or a new update.
                    if shared.mode() == Mode::Hidden && !shared.exiting.load(Ordering::SeqCst) {
                        let popup = shared.settings.lock().unwrap().show_progress_popup;
                        let mut show = false;
                        if let Some(c) = &current {
                            let dismissed = shared.dismissed_run.lock().unwrap().as_deref() == Some(c.run_id.as_str());
                            // Automatic syncs (hourly or real-time catch-up) run quietly.
                            if popup && !dismissed && (c.manual || c.kind != RunKind::Sync) {
                                show = true;
                            }
                        }
                        if let Some(v) = &ready {
                            let mut a = shared.announced_update.lock().unwrap();
                            if a.as_deref() != Some(v.as_str()) {
                                *a = Some(v.clone());
                                show = true;
                            }
                        }
                        if show {
                            *shared.toast_hide_at.lock().unwrap() = None;
                            set_mode(&shared, Mode::Toast);
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            drop(tray);
        })
        .ok();
}
