//! The background service and the sign-in task (used by the installer and the Settings page).

use std::time::Duration;

use crate::util::*;
use crate::win;

fn sc(args: &[&str]) -> Res<String> {
    win::run_ok(&win::system_exe("sc.exe"), args, Duration::from_secs(60))
}

/// "Running", "Stopped", "StartPending"… or None when the service isn't installed.
pub fn service_state() -> Option<String> {
    let o = win::run(&win::system_exe("sc.exe"), &["query", SERVICE_NAME], Duration::from_secs(20)).ok()?;
    if o.code != 0 {
        return None;
    }
    let state = o.stdout.lines().find(|l| l.contains("STATE"))?.split_whitespace().last()?.to_string();
    Some(match state.as_str() {
        "RUNNING" => "Running".into(),
        "STOPPED" => "Stopped".into(),
        "START_PENDING" => "StartPending".into(),
        "STOP_PENDING" => "StopPending".into(),
        other => other.to_string(),
    })
}

pub fn install_service() -> Res<()> {
    let exe = exe_path();
    let bin = format!("\"{}\" --service", exe.display());
    if service_state().is_none() {
        sc(&["create", SERVICE_NAME, "binPath=", &bin, "start=", "delayed-auto", "DisplayName=", "Flash Backup Service"])?;
    } else {
        sc(&["config", SERVICE_NAME, "binPath=", &bin, "start=", "delayed-auto"])?;
    }
    let _ = sc(&["description", SERVICE_NAME, "Runs Flash Backup backups, syncs and schedules from start-up, even when nobody is signed in."]);
    let _ = sc(&["failure", SERVICE_NAME, "reset=", "86400", "actions=", "restart/60000/restart/60000/restart/300000"]);
    // Give "at shutdown" tasks up to 10 minutes before Windows shuts down.
    if let Ok(k) = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(format!(r"SYSTEM\CurrentControlSet\Services\{SERVICE_NAME}"), winreg::enums::KEY_SET_VALUE)
    {
        let _ = k.set_value("PreshutdownTimeout", &600_000u32);
    }
    start_service()
}

pub fn start_service() -> Res<()> {
    if service_state().as_deref() == Some("Running") {
        return Ok(());
    }
    let _ = sc(&["start", SERVICE_NAME]);
    for _ in 0..90 {
        if service_state().as_deref() == Some("Running") {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    bail!("The background service didn't start. See the log for details.")
}

pub fn stop_service() {
    if service_state().is_none() {
        return;
    }
    let _ = sc(&["stop", SERVICE_NAME]);
    for _ in 0..120 {
        if matches!(service_state().as_deref(), Some("Stopped") | None) {
            return;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

pub fn uninstall_service() -> Res<()> {
    if service_state().is_none() {
        return Ok(());
    }
    stop_service();
    sc(&["delete", SERVICE_NAME]).map(|_| ())
}

pub fn startup_enabled() -> bool {
    win::run(&win::system_exe("schtasks.exe"), &["/Query", "/TN", STARTUP_TASK], Duration::from_secs(20)).map(|o| o.code == 0).unwrap_or(false)
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Starts the app in the tray at sign-in, with admin rights and no UAC prompt (a scheduled task
/// with "highest privileges").
pub fn set_startup(enabled: bool) -> Res<()> {
    let schtasks = win::system_exe("schtasks.exe");
    if !enabled {
        let _ = win::run(&schtasks, &["/Delete", "/TN", STARTUP_TASK, "/F"], Duration::from_secs(30));
        return Ok(());
    }
    let user = std::env::var("USERDOMAIN").map(|d| format!("{d}\\{}", std::env::var("USERNAME").unwrap_or_default())).unwrap_or_default();
    let exe = exe_path().to_string_lossy().to_string();
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Starts the Flash Backup tray app when you sign in.</Description></RegistrationInfo>
  <Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{u}</UserId><Delay>PT10S</Delay></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{u}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <IdleSettings><StopOnIdleEnd>false</StopOnIdleEnd><RestartOnIdle>false</RestartOnIdle></IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author"><Exec><Command>{e}</Command><Arguments>--tray</Arguments></Exec></Actions>
</Task>"#,
        u = xml_escape(&user),
        e = xml_escape(&exe)
    );
    let tmp = std::env::temp_dir().join(format!("flashbackup-task-{}.xml", new_id()));
    let mut bytes = vec![0xFF, 0xFE];
    for u in xml.encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    std::fs::write(&tmp, bytes)?;
    let r = win::run_ok(&schtasks, &["/Create", "/TN", STARTUP_TASK, "/XML", &tmp.to_string_lossy(), "/F"], Duration::from_secs(60));
    let _ = std::fs::remove_file(&tmp);
    r.map(|_| ())
}

/// Starts the tray app for the signed-in user (used after an update).
pub fn launch_tray_for_user() {
    if startup_enabled() {
        let _ = win::run(&win::system_exe("schtasks.exe"), &["/Run", "/TN", STARTUP_TASK], Duration::from_secs(30));
    }
}

/// Makes a portable copy: the program plus portable.txt, so it keeps its data next to itself.
pub fn create_portable(folder: &str) -> Res<()> {
    let exe = exe_path();
    std::fs::create_dir_all(folder)?;
    let target = std::path::Path::new(folder).join("FlashBackup.exe");
    if full_path(&target.to_string_lossy()).eq_ignore_ascii_case(&full_path(&exe.to_string_lossy())) {
        bail!("Choose a different folder from where Flash Backup is installed.");
    }
    std::fs::copy(&exe, &target)?;
    std::fs::write(
        std::path::Path::new(folder).join("portable.txt"),
        "Flash Backup portable copy.\r\nSettings, history and logs are kept in the FlashBackupData folder next to this file.\r\nDelete this file to make the copy use the normal settings in C:\\ProgramData\\Flash Backup instead.\r\n",
    )?;
    Ok(())
}

// ------------------------------------------------------------------ recovery environment

pub fn recovery_status() -> String {
    match win::run(&win::system_exe("reagentc.exe"), &["/info"], Duration::from_secs(60)) {
        Ok(o) if o.code == 0 => o
            .stdout
            .lines()
            .map(str::trim)
            .find(|l| l.to_lowercase().contains("windows re status"))
            .map(|l| l.split(':').last().unwrap_or(l).trim().to_string())
            .unwrap_or_else(|| "Unknown".into()),
        _ => "Couldn't read the recovery environment status.".into(),
    }
}

pub fn enable_recovery() -> Res<()> {
    win::run_ok(&win::system_exe("reagentc.exe"), &["/enable"], Duration::from_secs(120)).map(|_| ())
}

pub fn restart_into_recovery() -> Res<()> {
    win::run_ok(&win::system_exe("shutdown.exe"), &["/r", "/o", "/t", "5"], Duration::from_secs(30)).map(|_| ())
}

pub fn create_recovery_drive() {
    win::open(&win::system_exe("RecoveryDrive.exe"));
}

// ------------------------------------------------------------------ "show yourself" signal

const SHOW_EVENT: &str = "Local\\FlashBackup.Tray.Show";

/// Asks the copy of the app that's already running to show its window.
#[cfg(windows)]
pub fn signal_show() {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE};
    let w = win::wide(SHOW_EVENT);
    unsafe {
        let h = OpenEventW(EVENT_MODIFY_STATE, 0, w.as_ptr());
        if !h.is_null() {
            SetEvent(h);
            CloseHandle(h);
        }
    }
}

#[cfg(not(windows))]
pub fn signal_show() {}

/// Calls `on_show` each time another copy asks this one to show itself.
#[cfg(windows)]
pub fn listen_for_show(on_show: impl Fn() + Send + 'static) {
    use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};
    let w = win::wide(SHOW_EVENT);
    let h = unsafe { CreateEventW(std::ptr::null(), 0, 0, w.as_ptr()) } as usize;
    if h == 0 {
        return;
    }
    std::thread::spawn(move || loop {
        unsafe { WaitForSingleObject(h as _, INFINITE) };
        on_show();
    });
}

#[cfg(not(windows))]
pub fn listen_for_show(_: impl Fn() + Send + 'static) {}
