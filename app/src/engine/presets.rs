//! Ready-made sources: game saves, drivers (pnputil), Wi-Fi profiles (netsh) and browser bookmarks.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use winreg::enums::HKEY_LOCAL_MACHINE;
use winreg::RegKey;

use super::progress::{Cancel, Progress, Warnings};
use crate::model::{BackupJob, PresetPreview};
use crate::util::{unique, Error, Res};

pub const DRIVERS_MARKER: &str = "::drivers";
pub const WIFI_MARKER: &str = "::wifi";

/// A folder or file to put in a zip, under `prefix`. `restore_as` marks exports that are
/// imported into Windows rather than copied back.
#[derive(Clone, Debug)]
pub struct Root {
    pub path: String,
    pub prefix: String,
    pub is_file: bool,
    pub restore_as: Option<String>,
}

pub struct Profile {
    pub name: String,
    pub folder: PathBuf,
}

impl Profile {
    pub fn local(&self) -> PathBuf {
        self.folder.join("AppData").join("Local")
    }
    pub fn roaming(&self) -> PathBuf {
        self.folder.join("AppData").join("Roaming")
    }
}

fn expand_env(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(j) => {
                let name = &after[..j];
                out.push_str(&std::env::var(name).unwrap_or_else(|_| format!("%{name}%")));
                rest = &after[j + 1..];
            }
            None => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Every real user's profile folder on this PC.
pub fn profiles() -> Vec<Profile> {
    let mut list = Vec::new();
    if let Ok(key) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList") {
        for sid in key.enum_keys().flatten() {
            if !sid.starts_with("S-1-5-21-") {
                continue;
            }
            let Ok(sub) = key.open_subkey(&sid) else { continue };
            let Ok(folder) = sub.get_value::<String, _>("ProfileImagePath") else { continue };
            let folder = PathBuf::from(expand_env(&folder));
            if folder.is_dir() {
                let name = folder.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                list.push(Profile { name, folder });
            }
        }
    }
    if list.is_empty() {
        if let Ok(mine) = std::env::var("USERPROFILE") {
            if !mine.to_lowercase().contains("\\systemprofile") && Path::new(&mine).is_dir() {
                list.push(Profile { name: crate::util::file_name(&mine), folder: PathBuf::from(mine) });
            }
        }
    }
    list
}

// ------------------------------------------------------------------ game saves

pub const GAME_SAVE_EXCLUSIONS: [&str; 5] = [r"*\760", "shadercache", "Crashes", "CrashReports", "*.dmp"];

fn program_files_x86() -> PathBuf {
    PathBuf::from(std::env::var("ProgramFiles(x86)").unwrap_or_else(|_| r"C:\Program Files (x86)".into()))
}

fn steam_folder() -> Option<PathBuf> {
    for key in [r"SOFTWARE\WOW6432Node\Valve\Steam", r"SOFTWARE\Valve\Steam"] {
        if let Ok(k) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(key) {
            if let Ok(p) = k.get_value::<String, _>("InstallPath") {
                if Path::new(&p).is_dir() {
                    return Some(PathBuf::from(p));
                }
            }
        }
    }
    let fallback = program_files_x86().join("Steam");
    fallback.is_dir().then_some(fallback)
}

pub fn game_save_roots() -> Vec<Root> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |path: PathBuf, prefix: String| {
        let p = crate::util::full_path(&path.to_string_lossy());
        if !Path::new(&p).is_dir() || !seen.insert(p.to_lowercase()) {
            return;
        }
        let has_any = std::fs::read_dir(&p).map(|mut r| r.next().is_some()).unwrap_or(false);
        if has_any {
            found.push(Root { path: p, prefix, is_file: false, restore_as: None });
        }
    };
    for p in profiles() {
        add(p.folder.join("Saved Games"), format!("{}/Saved Games", p.name));
        for docs in [p.folder.join("Documents"), p.folder.join("OneDrive").join("Documents")] {
            add(docs.join("My Games"), format!("{}/My Games", p.name));
            add(docs.join("Rockstar Games"), format!("{}/Rockstar Games", p.name));
            add(docs.join("Electronic Arts"), format!("{}/Electronic Arts", p.name));
            add(docs.join("Respawn"), format!("{}/Respawn", p.name));
        }
        add(p.roaming().join(".minecraft").join("saves"), format!("{}/Minecraft saves", p.name));
        add(
            p.local().join(r"Packages\Microsoft.MinecraftUWP_8wekyb3d8bbwe\LocalState\games\com.mojang\minecraftWorlds"),
            format!("{}/Minecraft Bedrock worlds", p.name),
        );
    }
    if let Some(steam) = steam_folder() {
        add(steam.join("userdata"), "Steam userdata".into());
    }
    add(program_files_x86().join(r"Ubisoft\Ubisoft Game Launcher\savegames"), "Ubisoft Connect saves".into());
    found
}

pub fn preview_game_saves() -> PresetPreview {
    let mut p = PresetPreview::default();
    for r in game_save_roots() {
        p.bytes += crate::util::dir_size(Path::new(&r.path));
        p.folders.push(r.path);
    }
    p
}

// ------------------------------------------------------------------ drivers

fn last_line(s: &str) -> String {
    s.lines().map(str::trim).filter(|l| !l.is_empty()).last().unwrap_or("").to_string()
}

fn tool(exe: &str, args: &[&str], timeout: Duration, cancel: &Cancel) -> Res<(i32, String)> {
    let o = crate::win::run_with(&crate::win::system_exe(exe), args, timeout, &[], Some(cancel))?;
    Ok((o.code, format!("{}\n{}", o.stdout, o.stderr)))
}

fn has_files(dir: &Path, ext: &str) -> bool {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().map(|x| x.eq_ignore_ascii_case(ext)).unwrap_or(false) {
                return true;
            }
        }
    }
    false
}

pub fn export_drivers(staging: &Path, progress: &Progress, cancel: &Cancel) -> Res<Root> {
    let dir = staging.join("drivers");
    std::fs::create_dir_all(&dir)?;
    progress.phase("Exporting drivers");
    let d = dir.to_string_lossy().to_string();
    let (code, output) = tool("pnputil.exe", &["/export-driver", "*", &d], Duration::from_secs(1800), cancel)?;
    let empty = std::fs::read_dir(&dir).map(|mut r| r.next().is_none()).unwrap_or(true);
    if code != 0 && empty {
        crate::bail!("Windows couldn't export the drivers (pnputil error {code}). {}", last_line(&output));
    }
    if !has_files(&dir, "inf") {
        crate::bail!("No add-on drivers were found to back up (Windows' own drivers come with Windows and don't need backing up).");
    }
    Ok(Root { path: d, prefix: "Drivers".into(), is_file: false, restore_as: Some(DRIVERS_MARKER.into()) })
}

// ------------------------------------------------------------------ settings

fn sub_dirs(p: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(p).map(|r| r.flatten().map(|e| e.path()).filter(|x| x.is_dir()).collect()).unwrap_or_default()
}

pub fn settings_roots(job: &BackupJob, staging: &Path, warnings: &Warnings, progress: &Progress, cancel: &Cancel) -> Res<Vec<Root>> {
    let mut roots = Vec::new();
    if job.include_wifi {
        progress.phase("Exporting Wi-Fi profiles");
        let dir = staging.join("wifi");
        std::fs::create_dir_all(&dir)?;
        let d = dir.to_string_lossy().to_string();
        let folder_arg = format!("folder={d}");
        let (code, output) = tool("netsh.exe", &["wlan", "export", "profile", "key=clear", &folder_arg], Duration::from_secs(120), cancel)?;
        let any_xml = std::fs::read_dir(&dir)
            .map(|r| r.flatten().any(|e| e.path().extension().map(|x| x.eq_ignore_ascii_case("xml")).unwrap_or(false)))
            .unwrap_or(false);
        if any_xml {
            roots.push(Root { path: d, prefix: "Wi-Fi profiles".into(), is_file: false, restore_as: Some(WIFI_MARKER.into()) });
        } else if code != 0 {
            warnings.add(&format!("Wi-Fi profiles weren't saved: {}", last_line(&output)));
        } else {
            crate::log::info("No Wi-Fi profiles to save.");
        }
    }
    if job.include_bookmarks {
        let mut used = HashSet::new();
        for profile in profiles() {
            let browsers: [(&str, PathBuf); 4] = [
                ("Chrome", profile.local().join(r"Google\Chrome\User Data")),
                ("Edge", profile.local().join(r"Microsoft\Edge\User Data")),
                ("Brave", profile.local().join(r"BraveSoftware\Brave-Browser\User Data")),
                ("Vivaldi", profile.local().join(r"Vivaldi\User Data")),
            ];
            for (name, data) in browsers {
                for dir in sub_dirs(&data) {
                    let file = dir.join("Bookmarks");
                    if !file.is_file() {
                        continue;
                    }
                    let dn = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    let prefix = unique(&format!("Bookmarks/{}/{} - {}", profile.name, name, dn), &mut used);
                    roots.push(Root { path: file.to_string_lossy().to_string(), prefix, is_file: true, restore_as: None });
                }
            }
            for dir in sub_dirs(&profile.roaming().join(r"Mozilla\Firefox\Profiles")) {
                let backups = dir.join("bookmarkbackups");
                if !backups.is_dir() {
                    continue;
                }
                let dn = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let prefix = unique(&format!("Bookmarks/{}/Firefox - {}", profile.name, dn), &mut used);
                roots.push(Root { path: backups.to_string_lossy().to_string(), prefix, is_file: false, restore_as: None });
            }
        }
    }
    if roots.is_empty() {
        crate::bail!("There were no Wi-Fi profiles or browser bookmarks to back up.");
    }
    Ok(roots)
}

// ------------------------------------------------------------------ restore

/// Imports restored drivers or Wi-Fi profiles into Windows.
pub fn import(marker: &str, folder: &Path, cancel: &Cancel) -> Res<String> {
    if marker == DRIVERS_MARKER {
        let pattern = folder.join("*.inf").to_string_lossy().to_string();
        let (code, output) = tool("pnputil.exe", &["/add-driver", &pattern, "/subdirs", "/install"], Duration::from_secs(3600), cancel)?;
        if !matches!(code, 0 | 3010 | 259) {
            crate::bail!("Windows couldn't install the drivers (pnputil error {code}). {}", last_line(&output));
        }
        return Ok(if code == 3010 { "Drivers installed. Restart the PC to finish.".into() } else { "Drivers installed.".into() });
    }
    if marker == WIFI_MARKER {
        let (mut ok, mut failed) = (0, 0);
        let mut stack = vec![folder.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().map(|x| x.eq_ignore_ascii_case("xml")).unwrap_or(false) {
                    let arg = format!("filename={}", p.display());
                    let (code, _) = tool("netsh.exe", &["wlan", "add", "profile", &arg, "user=all"], Duration::from_secs(60), cancel)?;
                    if code == 0 {
                        ok += 1
                    } else {
                        failed += 1
                    }
                }
            }
        }
        return Ok(if failed == 0 {
            format!("{ok} Wi-Fi profile(s) added.")
        } else {
            format!("{ok} Wi-Fi profile(s) added, {failed} couldn't be added (is Wi-Fi turned on?).")
        });
    }
    Err(Error::msg("Unknown restore type."))
}
