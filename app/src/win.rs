//! Windows helpers: running tools, PowerShell, drives, elevation, power and idle state.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::util::{Error, Res};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const DETACHED_PROCESS: u32 = 0x0000_0008;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub fn system_dir() -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    format!(r"{root}\System32")
}

pub fn system_exe(name: &str) -> String {
    format!(r"{}\{}", system_dir(), name)
}

/// Output of a finished program.
pub struct Output {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    pub fn text(&self) -> String {
        format!("{} {}", self.stderr.trim(), self.stdout.trim()).trim().to_string()
    }
}

fn decode(bytes: &[u8]) -> String {
    // Console tools write in the OEM code page; PowerShell is set to UTF-8 below. Lossy is fine for logs.
    String::from_utf8_lossy(bytes).to_string()
}

/// Runs a program without a window and waits for it (killing it after `timeout`).
pub fn run(exe: &str, args: &[&str], timeout: Duration) -> Res<Output> {
    run_with(exe, args, timeout, &[], None)
}

pub fn run_with(
    exe: &str,
    args: &[&str],
    timeout: Duration,
    env: &[(&str, &str)],
    cancel: Option<&crate::engine::progress::Cancel>,
) -> Res<Output> {
    let mut cmd = Command::new(exe);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd.spawn().map_err(|e| Error::msg(format!("Couldn't start {exe}: {}", crate::util::io_message(&e))))?;
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let t1 = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = out.read_to_end(&mut b);
        b
    });
    let t2 = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = err.read_to_end(&mut b);
        b
    });
    let start = Instant::now();
    let code = loop {
        if let Some(st) = child.try_wait()? {
            break st.code().unwrap_or(-1);
        }
        if cancel.map(|c| c.is_cancelled()).unwrap_or(false) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::cancelled());
        }
        if start.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::msg(format!("{} took too long and was stopped.", crate::util::file_name(exe))));
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let stdout = decode(&t1.join().unwrap_or_default());
    let stderr = decode(&t2.join().unwrap_or_default());
    Ok(Output { code, stdout, stderr })
}

/// Runs a program and fails with its output when the exit code isn't 0.
pub fn run_ok(exe: &str, args: &[&str], timeout: Duration) -> Res<String> {
    let o = run(exe, args, timeout)?;
    if o.code != 0 {
        let t = o.text();
        return Err(Error::msg(format!(
            "{} failed: {}",
            crate::util::file_name(exe).trim_end_matches(".exe"),
            if t.is_empty() { format!("exit code {}", o.code) } else { t }
        )));
    }
    Ok(o.stdout)
}

/// Starts a program and doesn't wait for it.
pub fn spawn_detached(exe: &str, args: &[&str]) -> Res<()> {
    let mut cmd = Command::new(exe);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
    cmd.spawn().map_err(|e| Error::msg(format!("Couldn't start {exe}: {}", crate::util::io_message(&e))))?;
    Ok(())
}

/// Runs a PowerShell script and returns what it printed. Errors stop the script.
pub fn powershell(script: &str, timeout: Duration) -> Res<String> {
    let full = format!(
        "$ProgressPreference='SilentlyContinue'; $ErrorActionPreference='Stop'; [Console]::OutputEncoding=[Text.Encoding]::UTF8\n{script}"
    );
    let encoded: String = {
        let utf16: Vec<u8> = full.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(utf16)
    };
    let exe = format!(r"{}\WindowsPowerShell\v1.0\powershell.exe", system_dir());
    let o = run(&exe, &["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &encoded], timeout)?;
    if o.code != 0 {
        let mut msg = o.stderr.trim().to_string();
        if msg.is_empty() {
            msg = o.stdout.trim().to_string();
        }
        // Keep the first meaningful line of a PowerShell error.
        let first = msg.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
        return Err(Error::msg(if first.is_empty() { format!("PowerShell exit code {}", o.code) } else { first }));
    }
    Ok(o.stdout)
}

/// PowerShell that prints JSON (ConvertTo-Json), parsed. A single object is turned into a list.
pub fn powershell_list(script: &str, timeout: Duration) -> Res<Vec<serde_json::Value>> {
    let text = powershell(script, timeout)?;
    let t = text.trim();
    if t.is_empty() {
        return Ok(vec![]);
    }
    let v: serde_json::Value = serde_json::from_str(t).map_err(|e| Error::msg(format!("Unexpected answer from Windows: {e}")))?;
    Ok(match v {
        serde_json::Value::Array(a) => a,
        serde_json::Value::Null => vec![],
        other => vec![other],
    })
}

/// Quotes text for a PowerShell single-quoted string.
pub fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

// ------------------------------------------------------------------ elevation

#[cfg(windows)]
pub fn is_elevated() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elev = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            &mut elev as *mut _ as *mut _,
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        );
        CloseHandle(token);
        ok != 0 && elev.TokenIsElevated != 0
    }
}

#[cfg(not(windows))]
pub fn is_elevated() -> bool {
    true
}

/// Starts this program again with admin rights (shows the UAC prompt). Returns false if refused.
#[cfg(windows)]
pub fn relaunch_elevated(args: &str) -> bool {
    shell_execute("runas", &crate::util::exe_path().to_string_lossy(), args)
}

#[cfg(not(windows))]
pub fn relaunch_elevated(_: &str) -> bool {
    false
}

#[cfg(windows)]
pub fn shell_execute(verb: &str, file: &str, args: &str) -> bool {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let v = wide(verb);
    let f = wide(file);
    let a = wide(args);
    let r = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            if verb.is_empty() { std::ptr::null() } else { v.as_ptr() },
            f.as_ptr(),
            if args.is_empty() { std::ptr::null() } else { a.as_ptr() },
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    r as isize > 32
}

#[cfg(not(windows))]
pub fn shell_execute(_: &str, _: &str, _: &str) -> bool {
    false
}

/// Opens a file, folder or web address with its usual program.
pub fn open(target: &str) {
    if !shell_execute("open", target, "") {
        crate::log::warn(&format!("Couldn't open {target}"));
    }
}

/// Opens Explorer with the item selected.
pub fn reveal(path: &str) {
    let _ = spawn_detached("explorer.exe", &[&format!("/select,{path}")]);
}

// ------------------------------------------------------------------ power and priority

/// Stops Windows going to sleep while a task is running on this thread.
pub struct KeepAwake;

impl KeepAwake {
    pub fn new() -> Self {
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED};
            SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED);
        }
        KeepAwake
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS};
            SetThreadExecutionState(ES_CONTINUOUS);
        }
    }
}

/// Background priority for the current thread: Windows lowers its CPU, disk and memory priority
/// so games and apps aren't slowed down by a backup.
pub struct BackgroundMode {
    on: bool,
}

impl BackgroundMode {
    pub fn enter() -> Self {
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
            return BackgroundMode { on: SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) != 0 };
        }
        #[allow(unreachable_code)]
        BackgroundMode { on: false }
    }
}

impl Drop for BackgroundMode {
    fn drop(&mut self) {
        if !self.on {
            return;
        }
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_END};
            SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END);
        }
    }
}

/// Seconds since the last keyboard or mouse input (only meaningful in a signed-in session).
#[cfg(windows)]
pub fn idle_seconds() -> u64 {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    unsafe {
        let mut lii = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
        if GetLastInputInfo(&mut lii) == 0 {
            return 0;
        }
        (GetTickCount().wrapping_sub(lii.dwTime) / 1000) as u64
    }
}

#[cfg(not(windows))]
pub fn idle_seconds() -> u64 {
    0
}

/// True when a full-screen app or game is in front (so gentle mode can slow down further).
#[cfg(windows)]
pub fn fullscreen_app_running() -> bool {
    use windows_sys::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN};
    unsafe {
        let mut state = 0;
        if SHQueryUserNotificationState(&mut state) != 0 {
            return false;
        }
        state == QUNS_BUSY || state == QUNS_RUNNING_D3D_FULL_SCREEN
    }
}

#[cfg(not(windows))]
pub fn fullscreen_app_running() -> bool {
    false
}

// ------------------------------------------------------------------ drives

#[derive(Clone, Debug, Default)]
pub struct DriveSpace {
    pub total: i64,
    pub free: i64,
}

#[cfg(windows)]
pub fn drive_space(path: &str) -> Option<DriveSpace> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let root = crate::util::with_slash(&crate::util::path_root(path));
    let w = wide(&root);
    let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
    let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut avail, &mut total, &mut free) };
    (ok != 0).then(|| DriveSpace { total: total as i64, free: avail as i64 })
}

#[cfg(not(windows))]
pub fn drive_space(_: &str) -> Option<DriveSpace> {
    None
}

/// (label, file system) of the drive holding `path`.
#[cfg(windows)]
pub fn volume_info(path: &str) -> Option<(String, String)> {
    use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;
    let root = crate::util::with_slash(&crate::util::path_root(path));
    let w = wide(&root);
    let mut label = [0u16; 261];
    let mut fs = [0u16; 261];
    let ok = unsafe {
        GetVolumeInformationW(
            w.as_ptr(),
            label.as_mut_ptr(),
            label.len() as u32,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            fs.as_mut_ptr(),
            fs.len() as u32,
        )
    };
    (ok != 0).then(|| (from_wide(&label), from_wide(&fs)))
}

#[cfg(not(windows))]
pub fn volume_info(_: &str) -> Option<(String, String)> {
    None
}

pub fn drive_ready(path: &str) -> bool {
    let root = crate::util::path_root(path);
    !root.is_empty() && Path::new(&root).exists() && volume_info(&root).is_some()
}

pub fn is_fat32(path: &str) -> bool {
    volume_info(path).map(|(_, fs)| fs.eq_ignore_ascii_case("FAT32")).unwrap_or(false)
}

/// Fixed and removable drives that are ready, as "C:\".
#[cfg(windows)]
pub fn ready_drives() -> Vec<String> {
    use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| format!("{}:\\", (b'A' + i) as char))
        .filter(|r| volume_info(r).is_some())
        .collect()
}

#[cfg(not(windows))]
pub fn ready_drives() -> Vec<String> {
    vec![]
}

// ------------------------------------------------------------------ file attributes

pub const ATTR_READONLY: u32 = 0x1;
pub const ATTR_HIDDEN: u32 = 0x2;
pub const ATTR_SYSTEM: u32 = 0x4;
pub const ATTR_REPARSE: u32 = 0x400;
pub const ATTR_OFFLINE: u32 = 0x1000;
pub const ATTR_RECALL_ON_OPEN: u32 = 0x4_0000;
pub const ATTR_RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;

pub fn attributes(meta: &std::fs::Metadata) -> u32 {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes()
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        0
    }
}

/// OneDrive "online-only" and similar files that aren't stored on this PC.
pub fn is_cloud_only(attrs: u32) -> bool {
    attrs & (ATTR_OFFLINE | ATTR_RECALL_ON_OPEN | ATTR_RECALL_ON_DATA_ACCESS) != 0
}

/// Sets a file's attributes (to clear read-only before overwriting or deleting).
#[cfg(windows)]
pub fn set_attributes(path: &Path, attrs: u32) {
    use windows_sys::Win32::Storage::FileSystem::SetFileAttributesW;
    let w = wide(&path.to_string_lossy());
    unsafe {
        SetFileAttributesW(w.as_ptr(), attrs);
    }
}

#[cfg(not(windows))]
pub fn set_attributes(_: &Path, _: u32) {}

/// Opens a file for reading while other programs keep it open for writing.
pub fn open_shared(path: &Path) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, FILE_FLAG_SEQUENTIAL_SCAN
        o.share_mode(0x1 | 0x2 | 0x4).custom_flags(0x0800_0000);
    }
    o.open(path)
}

/// Long paths: turns "C:\x" into "\\?\C:\x" so paths over 260 characters work.
pub fn long_path(p: &str) -> String {
    if p.starts_with("\\\\?\\") || p.starts_with("\\\\.\\") {
        p.to_string()
    } else if let Some(rest) = p.strip_prefix("\\\\") {
        format!("\\\\?\\UNC\\{rest}")
    } else if p.len() >= 2 && p.as_bytes()[1] == b':' {
        format!("\\\\?\\{p}")
    } else {
        p.to_string()
    }
}

// ------------------------------------------------------------------ network shares

/// Connects to \\server\share with a user name and password for this process' session.
#[cfg(windows)]
pub fn connect_share(unc: &str, user: &str, password: &str) -> Res<()> {
    use windows_sys::Win32::NetworkManagement::WNet::{WNetAddConnection2W, NETRESOURCEW, RESOURCETYPE_DISK};
    let root = crate::util::path_root(unc);
    let remote = wide(root.trim_end_matches('\\'));
    let u = wide(user);
    let p = wide(password);
    let mut nr: NETRESOURCEW = unsafe { std::mem::zeroed() };
    nr.dwType = RESOURCETYPE_DISK;
    nr.lpRemoteName = remote.as_ptr() as *mut u16;
    let r = unsafe { WNetAddConnection2W(&nr, p.as_ptr(), if user.is_empty() { std::ptr::null() } else { u.as_ptr() }, 0) };
    match r {
        0 | 1219 => Ok(()), // 1219: already connected with other credentials, use that connection
        1326 => Err(Error::msg(format!("Couldn't sign in to {root}: the user name or password is wrong."))),
        53 | 67 => Err(Error::msg(format!("{root} can't be reached. Check the computer is on and the share name is right."))),
        code => Err(Error::msg(format!("Couldn't connect to {root} (error {code})."))),
    }
}

#[cfg(not(windows))]
pub fn connect_share(_: &str, _: &str, _: &str) -> Res<()> {
    Ok(())
}

#[cfg(windows)]
pub fn disconnect_share(unc: &str) {
    use windows_sys::Win32::NetworkManagement::WNet::WNetCancelConnection2W;
    let root = crate::util::path_root(unc);
    let remote = wide(root.trim_end_matches('\\'));
    unsafe {
        WNetCancelConnection2W(remote.as_ptr(), 0, 0);
    }
}

#[cfg(not(windows))]
pub fn disconnect_share(_: &str) {}

// ------------------------------------------------------------------ single instance

/// A named mutex; the second copy of the app sees `already_running`.
pub struct SingleInstance {
    #[cfg(windows)]
    handle: windows_sys::Win32::Foundation::HANDLE,
    pub already_running: bool,
}

impl SingleInstance {
    pub fn new(name: &str) -> Self {
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
            use windows_sys::Win32::System::Threading::CreateMutexW;
            let w = wide(name);
            let handle = CreateMutexW(std::ptr::null(), 0, w.as_ptr());
            let already = GetLastError() == ERROR_ALREADY_EXISTS;
            return SingleInstance { handle, already_running: already };
        }
        #[allow(unreachable_code)]
        SingleInstance {
            #[cfg(windows)]
            handle: std::ptr::null_mut(),
            already_running: false,
        }
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            if !self.handle.is_null() {
                windows_sys::Win32::Foundation::CloseHandle(self.handle);
            }
        }
    }
}

/// Short wait that wakes up early when cancelled.
pub fn sleep_unless(cancel: &crate::engine::progress::Cancel, d: Duration) -> bool {
    let end = Instant::now() + d;
    while Instant::now() < end {
        if cancel.is_cancelled() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100).min(end - Instant::now()));
    }
    true
}
