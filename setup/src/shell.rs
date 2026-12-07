//! The bits of Windows the setup needs (shared with Flash Monitors' setup): Start menu / desktop folders, shortcuts (with the app's
//! taskbar id, so a pinned shortcut and the running app group together), a dark title bar,
//! message boxes, a single-instance check, and running helper programs without a console window.
#![allow(non_snake_case, clippy::upper_case_acronyms)]

use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[repr(C)]
#[derive(Clone, Copy)]
struct GUID {
    d1: u32,
    d2: u16,
    d3: u16,
    d4: [u8; 8],
}

#[repr(C)]
struct PROPERTYKEY {
    fmtid: GUID,
    pid: u32,
}

#[repr(C)]
struct PROPVARIANT {
    vt: u16,
    r1: u16,
    r2: u16,
    r3: u16,
    data: [usize; 2],
}

const FOLDERID_PROGRAMS: GUID =
    GUID { d1: 0xA77F5D77, d2: 0x2E2B, d3: 0x44C3, d4: [0xA6, 0xA2, 0xAB, 0xA6, 0x01, 0x05, 0x4A, 0x51] };
/// Start menu Programs for all users (C:\ProgramData\Microsoft\Windows\Start Menu\Programs)
const FOLDERID_COMMON_PROGRAMS: GUID =
    GUID { d1: 0x0139D44E, d2: 0x6AFE, d3: 0x49F2, d4: [0x86, 0x90, 0x3D, 0xAF, 0xCA, 0xE6, 0xFF, 0xB8] };
/// The desktop every user sees (C:\Users\Public\Desktop)
const FOLDERID_PUBLIC_DESKTOP: GUID =
    GUID { d1: 0xC4AA340D, d2: 0xF20F, d3: 0x4863, d4: [0xAF, 0xEF, 0xF8, 0x7E, 0xF2, 0xE6, 0xBA, 0x25] };
const FOLDERID_DESKTOP: GUID =
    GUID { d1: 0xB4BFCC3A, d2: 0xDB2C, d3: 0x424C, d4: [0xB0, 0x29, 0x7F, 0xE9, 0x9A, 0x87, 0xC6, 0x41] };
const CLSID_SHELL_LINK: GUID =
    GUID { d1: 0x00021401, d2: 0x0000, d3: 0x0000, d4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46] };
const IID_ISHELL_LINK_W: GUID =
    GUID { d1: 0x000214F9, d2: 0x0000, d3: 0x0000, d4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46] };
const IID_IPERSIST_FILE: GUID =
    GUID { d1: 0x0000010B, d2: 0x0000, d3: 0x0000, d4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46] };
const IID_IPROPERTY_STORE: GUID =
    GUID { d1: 0x886D8EEB, d2: 0x8CF2, d3: 0x4446, d4: [0x8D, 0x02, 0xCD, 0xBA, 0x1D, 0xBD, 0xCF, 0x99] };
const PKEY_APP_USER_MODEL_ID: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID { d1: 0x9F4C2855, d2: 0x9F79, d3: 0x4B39, d4: [0xA8, 0xD0, 0xE1, 0xD4, 0x2D, 0xE1, 0xD5, 0xF3] },
    pid: 5,
};

const CLSCTX_INPROC_SERVER: u32 = 0x1;
const COINIT_APARTMENTTHREADED: u32 = 0x2;
const VT_LPWSTR: u16 = 31;
const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const DWMWA_CAPTION_COLOR: u32 = 35;
const MB_OK: u32 = 0x0;
const MB_ICONINFORMATION: u32 = 0x40;
const ERROR_ALREADY_EXISTS: u32 = 183;
const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;

#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, coinit: u32) -> i32;
    fn CoUninitialize();
    fn CoCreateInstance(
        clsid: *const GUID,
        outer: *mut c_void,
        ctx: u32,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> i32;
    fn CoTaskMemFree(p: *mut c_void);
}

#[link(name = "shell32")]
extern "system" {
    fn SHGetKnownFolderPath(rfid: *const GUID, flags: u32, token: isize, path: *mut *mut u16) -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn FindWindowW(class: *const u16, title: *const u16) -> isize;
    fn MessageBoxW(hwnd: isize, text: *const u16, caption: *const u16, kind: u32) -> i32;
}

#[link(name = "dwmapi")]
extern "system" {
    fn DwmSetWindowAttribute(hwnd: isize, attr: u32, value: *const c_void, size: u32) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(attrs: *const c_void, owner: i32, name: *const u16) -> isize;
    fn GetLastError() -> u32;
    fn AttachConsole(pid: u32) -> i32;
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wide_path(p: &Path) -> Vec<u16> {
    wide(&p.to_string_lossy())
}

unsafe fn from_pwstr(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut len = 0;
    while *p.add(len) != 0 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
}

// ------------------------------------------------------------------------------- COM helpers

struct Com(bool);

impl Com {
    fn init() -> Com {
        let hr = unsafe { CoInitializeEx(std::ptr::null_mut(), COINIT_APARTMENTTHREADED) };
        Com(hr == 0 || hr == 1)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

/// A COM object pointer, released when dropped.
struct Obj(*mut c_void);

impl Obj {
    unsafe fn method<F: Copy>(&self, index: usize) -> F {
        let vtbl = *(self.0 as *const *const usize);
        let f = *vtbl.add(index);
        std::mem::transmute_copy::<usize, F>(&f)
    }

    /// QueryInterface
    unsafe fn query(&self, iid: &GUID) -> Option<Obj> {
        let qi: QueryFn = self.method(0);
        let mut out: *mut c_void = std::ptr::null_mut();
        (qi(self.0, iid, &mut out) >= 0 && !out.is_null()).then_some(Obj(out))
    }
}

impl Drop for Obj {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let release: unsafe extern "system" fn(*mut c_void) -> u32 = self.method(2);
                release(self.0);
            }
        }
    }
}

// IUnknown: 0 QueryInterface
// IShellLinkW: 7 SetDescription, 9 SetWorkingDirectory, 17 SetIconLocation, 20 SetPath
// IPersistFile: 6 Save
// IPropertyStore: 6 SetValue, 7 Commit
type QueryFn = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32;
type SetStrFn = unsafe extern "system" fn(*mut c_void, *const u16) -> i32;
type SetIconFn = unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32;
type SaveFn = unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32;
type SetValueFn = unsafe extern "system" fn(*mut c_void, *const PROPERTYKEY, *const PROPVARIANT) -> i32;
type CommitFn = unsafe extern "system" fn(*mut c_void) -> i32;

// ------------------------------------------------------------------------------- folders

fn known_folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let mut p: *mut u16 = std::ptr::null_mut();
        let hr = SHGetKnownFolderPath(id, 0, 0, &mut p);
        let out = if hr >= 0 && !p.is_null() { Some(PathBuf::from(from_pwstr(p))) } else { None };
        if !p.is_null() {
            CoTaskMemFree(p as *mut c_void);
        }
        out
    }
}

/// The Start menu's Programs folder (for this user).
pub fn programs_dir() -> Option<PathBuf> {
    known_folder(&FOLDERID_PROGRAMS).or_else(|| {
        std::env::var("APPDATA")
            .ok()
            .map(|a| PathBuf::from(a).join("Microsoft").join("Windows").join("Start Menu").join("Programs"))
    })
}

/// This user's desktop (follows OneDrive / a moved desktop).
pub fn desktop_dir() -> Option<PathBuf> {
    known_folder(&FOLDERID_DESKTOP)
        .or_else(|| std::env::var("USERPROFILE").ok().map(|u| PathBuf::from(u).join("Desktop")))
}

/// The Start menu's Programs folder for every user on this PC.
pub fn common_programs_dir() -> Option<PathBuf> {
    known_folder(&FOLDERID_COMMON_PROGRAMS).or_else(|| {
        std::env::var("ProgramData")
            .ok()
            .map(|a| PathBuf::from(a).join("Microsoft").join("Windows").join("Start Menu").join("Programs"))
    })
}

/// The public desktop (shortcuts here show on every user's desktop).
pub fn public_desktop_dir() -> Option<PathBuf> {
    known_folder(&FOLDERID_PUBLIC_DESKTOP)
        .or_else(|| std::env::var("PUBLIC").ok().map(|u| PathBuf::from(u).join("Desktop")))
}

// ------------------------------------------------------------------------------- shortcuts

/// Make a .lnk shortcut. Tries Windows' shell objects first, then PowerShell.
pub fn create_shortcut(
    lnk: &Path,
    target: &Path,
    work_dir: &Path,
    description: &str,
    app_id: &str,
) -> Result<(), String> {
    if let Some(parent) = lnk.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match create_shortcut_com(lnk, target, work_dir, description, app_id) {
        Ok(()) => Ok(()),
        Err(first) => {
            create_shortcut_powershell(lnk, target, work_dir, description).map_err(|e| format!("{first}; {e}"))
        }
    }
}

fn create_shortcut_com(
    lnk: &Path,
    target: &Path,
    work_dir: &Path,
    description: &str,
    app_id: &str,
) -> Result<(), String> {
    let _com = Com::init();
    unsafe {
        let mut out: *mut c_void = std::ptr::null_mut();
        let hr = CoCreateInstance(
            &CLSID_SHELL_LINK,
            std::ptr::null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_ISHELL_LINK_W,
            &mut out,
        );
        if hr < 0 || out.is_null() {
            return Err(format!("shell link unavailable ({hr:#x})"));
        }
        let link = Obj(out);
        let target_w = wide_path(target);
        let dir_w = wide_path(work_dir);
        let desc_w = wide(description);
        let set_path: SetStrFn = link.method(20);
        let set_dir: SetStrFn = link.method(9);
        let set_desc: SetStrFn = link.method(7);
        let set_icon: SetIconFn = link.method(17);
        if set_path(link.0, target_w.as_ptr()) < 0 {
            return Err("couldn't set the shortcut's target".into());
        }
        set_dir(link.0, dir_w.as_ptr());
        set_desc(link.0, desc_w.as_ptr());
        set_icon(link.0, target_w.as_ptr(), 0);

        // the taskbar id, so the shortcut and the running app are the same taskbar button
        if let Some(store) = link.query(&IID_IPROPERTY_STORE) {
            let id_w = wide(app_id);
            let mut pv: PROPVARIANT = std::mem::zeroed();
            pv.vt = VT_LPWSTR;
            pv.data[0] = id_w.as_ptr() as usize;
            let set_value: SetValueFn = store.method(6);
            let commit: CommitFn = store.method(7);
            if set_value(store.0, &PKEY_APP_USER_MODEL_ID, &pv) >= 0 {
                commit(store.0);
            }
        }

        let Some(file) = link.query(&IID_IPERSIST_FILE) else {
            return Err("couldn't save the shortcut".into());
        };
        let save: SaveFn = file.method(6);
        let lnk_w = wide_path(lnk);
        let hr = save(file.0, lnk_w.as_ptr(), 1);
        if hr < 0 {
            return Err(format!("couldn't save the shortcut ({hr:#x})"));
        }
    }
    Ok(())
}

fn create_shortcut_powershell(lnk: &Path, target: &Path, work_dir: &Path, description: &str) -> Result<(), String> {
    let q = |p: &str| p.replace('\'', "''");
    let script = format!(
        "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{}');$s.TargetPath='{}';$s.WorkingDirectory='{}';$s.IconLocation='{},0';$s.Description='{}';$s.Save()",
        q(&lnk.to_string_lossy()),
        q(&target.to_string_lossy()),
        q(&work_dir.to_string_lossy()),
        q(&target.to_string_lossy()),
        q(description)
    );
    let status = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| format!("PowerShell: {e}"))?;
    if status.success() && lnk.exists() {
        Ok(())
    } else {
        Err("PowerShell couldn't make the shortcut".into())
    }
}

// ------------------------------------------------------------------------------- window bits

/// Dark title bar in the setup's colours. Returns false until the window exists.
pub fn dark_title_bar(title: &str, colour: egui::Color32) -> bool {
    let t = wide(title);
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), t.as_ptr());
        if hwnd == 0 {
            return false;
        }
        let on: i32 = 1;
        DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const i32 as *const c_void, 4);
        // Windows 11 can colour the caption to match the sidebar (ignored on Windows 10)
        let colorref: u32 = colour.r() as u32 | (colour.g() as u32) << 8 | (colour.b() as u32) << 16;
        DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, &colorref as *const u32 as *const c_void, 4);
    }
    true
}

pub fn message_box(title: &str, text: &str) {
    let t = wide(title);
    let m = wide(text);
    unsafe {
        MessageBoxW(0, m.as_ptr(), t.as_ptr(), MB_OK | MB_ICONINFORMATION);
    }
}

/// True if another copy of the setup is already open (held for the life of the process).
pub fn already_running(name: &str) -> bool {
    let w = wide(name);
    unsafe {
        let _h = CreateMutexW(std::ptr::null(), 0, w.as_ptr()); // deliberately never closed
        GetLastError() == ERROR_ALREADY_EXISTS
    }
}

/// Lets `--pack` print to the command prompt that started it.
pub fn attach_console() {
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

/// Run a program hidden and wait for it. Returns its exit code (None if it couldn't start).
pub fn run_hidden(program: &str, args: &[&str]) -> Option<i32> {
    std::process::Command::new(program).args(args).creation_flags(CREATE_NO_WINDOW).status().ok().and_then(|s| s.code())
}

/// Run a program and wait for it (with whatever window it wants, e.g. msiexec's progress).
pub fn run_visible(program: &str, args: &[&str]) -> Option<i32> {
    std::process::Command::new(program).args(args).status().ok().and_then(|s| s.code())
}

/// Delete a file a couple of seconds after this process exits (used by the uninstaller copy
/// that runs from %TEMP%).
pub fn delete_after_exit(path: &Path) {
    // raw_arg: cmd.exe has its own quoting rules, so pass the line exactly as written
    let cmd = format!("/d /c ping -n 3 127.0.0.1 >nul & del /f /q \"{}\"", path.to_string_lossy());
    let _ = std::process::Command::new("cmd.exe").raw_arg(&cmd).creation_flags(CREATE_NO_WINDOW).spawn();
}
