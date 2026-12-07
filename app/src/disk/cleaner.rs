//! Clean-up: temporary files, caches and history (Windows and browsers).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use winreg::enums::{HKEY_USERS, KEY_ALL_ACCESS, KEY_READ};
use winreg::RegKey;

use super::image::PassBuffer;
use crate::engine::progress::{Cancel, Warnings};
use crate::engine::RunCtx;
use crate::model::*;
use crate::util::*;

enum Target {
    Folder { path: PathBuf, pattern: String, recursive: bool, min_age_hours: u64, keep: Vec<String> },
    File(PathBuf),
    FirefoxPlaces(PathBuf),
    ExplorerHistory,
}

fn folder(p: PathBuf) -> Target {
    Target::Folder { path: p, pattern: "*".into(), recursive: true, min_age_hours: 0, keep: vec![] }
}

fn folder_aged(p: PathBuf, hours: u64) -> Target {
    Target::Folder { path: p, pattern: "*".into(), recursive: true, min_age_hours: hours, keep: vec![] }
}

fn folder_pattern(p: PathBuf, pattern: &str, recursive: bool, hours: u64) -> Target {
    Target::Folder { path: p, pattern: pattern.into(), recursive, min_age_hours: hours, keep: vec![] }
}

struct Def {
    id: &'static str,
    group: &'static str,
    name: &'static str,
    description: &'static str,
    warning: Option<&'static str>,
    default: bool,
    process: Option<&'static str>,
    process_name: Option<&'static str>,
}

struct Ctx {
    profiles: Vec<crate::engine::presets::Profile>,
    windows: PathBuf,
    program_data: PathBuf,
    fixed: Vec<String>,
}

impl Ctx {
    fn new() -> Self {
        Ctx {
            profiles: crate::engine::presets::profiles(),
            windows: PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())),
            program_data: PathBuf::from(std::env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".into())),
            fixed: crate::win::ready_drives(),
        }
    }
}

const CHROMIUM: [(&str, &str, &str, &str); 4] = [
    ("chrome", "Google Chrome", "chrome", r"Google\Chrome\User Data"),
    ("edge", "Microsoft Edge", "msedge", r"Microsoft\Edge\User Data"),
    ("brave", "Brave", "brave", r"BraveSoftware\Brave-Browser\User Data"),
    ("vivaldi", "Vivaldi", "vivaldi", r"Vivaldi\User Data"),
];
const CHROMIUM_PROFILE_CACHES: [&str; 8] =
    ["Cache", "Code Cache", "GPUCache", "DawnCache", "DawnGraphiteCache", "DawnWebGPUCache", r"Service Worker\CacheStorage", r"Service Worker\ScriptCache"];
const CHROMIUM_SHARED_CACHES: [&str; 3] = ["ShaderCache", "GrShaderCache", "GraphiteDawnCache"];
const CHROMIUM_HISTORY: [&str; 9] = [
    "History",
    "History-journal",
    "Visited Links",
    "Top Sites",
    "Top Sites-journal",
    "Shortcuts",
    "Shortcuts-journal",
    "Network Action Predictor",
    "Network Action Predictor-journal",
];
const CHROMIUM_COOKIES: [&str; 4] = [r"Network\Cookies", r"Network\Cookies-journal", "Cookies", "Cookies-journal"];

fn defs() -> Vec<Def> {
    let w = "Windows";
    let mut v = vec![
        Def { id: "win.temp", group: w, name: "Windows temporary files", description: "Leftovers from installers and Windows itself, in the Windows Temp folder. Files from the last 24 hours are kept.", warning: None, default: true, process: None, process_name: None },
        Def { id: "user.temp", group: w, name: "Users' temporary files", description: "Every user's own Temp folder. Files from the last 24 hours are kept in case a program still needs them.", warning: None, default: true, process: None, process_name: None },
        Def { id: "win.update", group: w, name: "Windows Update downloads", description: "Update files Windows has already downloaded. Windows downloads them again if it needs them.", warning: None, default: true, process: None, process_name: None },
        Def { id: "win.delivery", group: w, name: "Delivery Optimization cache", description: "Update pieces Windows keeps to share with other PCs.", warning: None, default: true, process: None, process_name: None },
        Def { id: "win.errors", group: w, name: "Error reports and crash dumps", description: "Reports and memory dumps saved when programs or Windows crashed.", warning: None, default: true, process: None, process_name: None },
        Def { id: "win.logs", group: w, name: "Old Windows log files", description: "Setup and servicing logs in the Windows Logs folder older than a week.", warning: None, default: false, process: None, process_name: None },
        Def { id: "win.thumbs", group: w, name: "Thumbnail cache", description: "Picture and video previews File Explorer has saved. They are rebuilt as you browse.", warning: None, default: true, process: None, process_name: None },
        Def { id: "win.inetcache", group: w, name: "Windows internet cache", description: "Web files cached by Windows and apps that use its web components.", warning: None, default: true, process: None, process_name: None },
        Def { id: "win.shaders", group: w, name: "Graphics shader cache", description: "Compiled graphics shaders from DirectX and the graphics driver. Games rebuild them, so the first start may be slower.", warning: None, default: true, process: None, process_name: None },
        Def { id: "win.recent", group: w, name: "Recent files and jump lists", description: "The list of files you opened recently, in File Explorer and in taskbar jump lists. Your Quick Access pins are kept.", warning: Some("Items pinned to a program's jump list are removed too."), default: false, process: None, process_name: None },
        Def { id: "win.explorer", group: w, name: "Run box, address bar and search history", description: "What was typed into Run (Win+R), the File Explorer address bar and its search box. Only for users who are signed in.", warning: None, default: false, process: None, process_name: None },
        Def { id: "win.recycle", group: w, name: "Recycle Bin", description: "Empties the Recycle Bin for every user on every drive.", warning: Some("Files in the Recycle Bin can't be brought back afterwards."), default: false, process: None, process_name: None },
    ];
    for (key, name, process, _) in CHROMIUM {
        let id_c: &'static str = Box::leak(format!("{key}.cache").into_boxed_str());
        let id_h: &'static str = Box::leak(format!("{key}.history").into_boxed_str());
        let id_k: &'static str = Box::leak(format!("{key}.cookies").into_boxed_str());
        v.push(Def { id: id_c, group: name, name: "Cache", description: "Copies of pages, images and scripts saved to load sites faster.", warning: None, default: true, process: Some(process), process_name: Some(name) });
        v.push(Def { id: id_h, group: name, name: "Browsing and download history", description: "The sites you visited, the downloads list, recently closed tabs and the address bar's suggestions. Bookmarks and passwords are kept.", warning: None, default: false, process: Some(process), process_name: Some(name) });
        v.push(Def { id: id_k, group: name, name: "Cookies", description: "Small files websites store to remember you.", warning: Some("Signs you out of websites."), default: false, process: Some(process), process_name: Some(name) });
    }
    let ff = "Mozilla Firefox";
    v.push(Def { id: "firefox.cache", group: ff, name: "Cache", description: "Copies of pages, images and scripts saved to load sites faster.", warning: None, default: true, process: Some("firefox"), process_name: Some(ff) });
    v.push(Def { id: "firefox.history", group: ff, name: "Browsing and download history", description: "The sites you visited, the downloads list and saved sessions. Bookmarks and passwords are kept.", warning: None, default: false, process: Some("firefox"), process_name: Some(ff) });
    v.push(Def { id: "firefox.cookies", group: ff, name: "Cookies", description: "Small files websites store to remember you.", warning: Some("Signs you out of websites."), default: false, process: Some("firefox"), process_name: Some(ff) });
    v
}

fn chromium_profiles(user_data: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(user_data)
        .map(|r| r.flatten().map(|e| e.path()).filter(|p| p.join("Preferences").is_file()).collect())
        .unwrap_or_default()
}

fn sub_dirs(p: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(p).map(|r| r.flatten().map(|e| e.path()).filter(|x| x.is_dir()).collect()).unwrap_or_default()
}

fn targets(id: &str, c: &Ctx) -> Vec<Target> {
    let mut t = Vec::new();
    let w = &c.windows;
    match id {
        "win.temp" => t.push(folder_aged(w.join("Temp"), 24)),
        "user.temp" => t.extend(c.profiles.iter().map(|p| folder_aged(p.local().join("Temp"), 24))),
        "win.update" => t.push(folder_aged(w.join(r"SoftwareDistribution\Download"), 24)),
        "win.delivery" => t.push(folder(w.join(r"ServiceProfiles\NetworkService\AppData\Local\Microsoft\Windows\DeliveryOptimization\Cache"))),
        "win.errors" => {
            let wer = c.program_data.join(r"Microsoft\Windows\WER");
            t.push(folder(wer.join("ReportArchive")));
            t.push(folder(wer.join("ReportQueue")));
            t.push(folder(wer.join("Temp")));
            t.push(folder(w.join("Minidump")));
            t.push(Target::File(w.join("MEMORY.DMP")));
            t.push(folder_pattern(w.join("LiveKernelReports"), "*.dmp", true, 0));
            for p in &c.profiles {
                t.push(folder(p.local().join("CrashDumps")));
                t.push(folder(p.local().join(r"Microsoft\Windows\WER")));
            }
        }
        "win.logs" => {
            for pat in ["*.log", "*.etl", "*.cab"] {
                t.push(folder_pattern(w.join("Logs"), pat, true, 24 * 7));
            }
        }
        "win.thumbs" => t.extend(c.profiles.iter().map(|p| folder_pattern(p.local().join(r"Microsoft\Windows\Explorer"), "thumbcache_*.db", false, 0))),
        "win.inetcache" => t.extend(c.profiles.iter().map(|p| folder(p.local().join(r"Microsoft\Windows\INetCache")))),
        "win.shaders" => {
            for p in &c.profiles {
                for sub in ["D3DSCache", r"NVIDIA\DXCache", r"NVIDIA\GLCache", r"AMD\DxCache", r"AMD\GLCache"] {
                    t.push(folder(p.local().join(sub)));
                }
            }
        }
        "win.recent" => {
            for p in &c.profiles {
                let recent = p.roaming().join(r"Microsoft\Windows\Recent");
                t.push(folder_pattern(recent.clone(), "*.lnk", false, 0));
                // f01b4d95cf55d32a holds the Quick Access pins.
                t.push(Target::Folder { path: recent.join("AutomaticDestinations"), pattern: "*".into(), recursive: true, min_age_hours: 0, keep: vec!["f01b4d95cf55d32a".into()] });
                t.push(folder(recent.join("CustomDestinations")));
            }
        }
        "win.explorer" => t.push(Target::ExplorerHistory),
        "win.recycle" => {
            for d in &c.fixed {
                t.push(Target::Folder { path: Path::new(d).join("$Recycle.Bin"), pattern: "*".into(), recursive: true, min_age_hours: 0, keep: vec!["desktop.ini".into()] });
            }
        }
        "firefox.cache" => {
            for p in &c.profiles {
                for dir in sub_dirs(&p.local().join(r"Mozilla\Firefox\Profiles")) {
                    for sub in ["cache2", "startupCache", "thumbnails", "jumpListCache", "shader-cache"] {
                        t.push(folder(dir.join(sub)));
                    }
                }
            }
        }
        "firefox.history" => {
            for p in &c.profiles {
                for dir in sub_dirs(&p.roaming().join(r"Mozilla\Firefox\Profiles")) {
                    t.push(Target::FirefoxPlaces(dir.join("places.sqlite")));
                    t.push(Target::File(dir.join("sessionstore.jsonlz4")));
                    t.push(folder(dir.join("sessionstore-backups")));
                }
            }
        }
        "firefox.cookies" => {
            for p in &c.profiles {
                for dir in sub_dirs(&p.roaming().join(r"Mozilla\Firefox\Profiles")) {
                    for f in ["cookies.sqlite", "cookies.sqlite-wal", "cookies.sqlite-shm"] {
                        t.push(Target::File(dir.join(f)));
                    }
                }
            }
        }
        other => {
            if let Some((key, kind)) = other.split_once('.') {
                if let Some((_, _, _, rel)) = CHROMIUM.iter().find(|c| c.0 == key) {
                    for p in &c.profiles {
                        let ud = p.local().join(rel);
                        let profiles = chromium_profiles(&ud);
                        match kind {
                            "cache" => {
                                for pr in &profiles {
                                    t.extend(CHROMIUM_PROFILE_CACHES.iter().map(|s| folder(pr.join(s))));
                                }
                                t.extend(CHROMIUM_SHARED_CACHES.iter().map(|s| folder(ud.join(s))));
                            }
                            "history" => {
                                for pr in &profiles {
                                    t.extend(CHROMIUM_HISTORY.iter().map(|f| Target::File(pr.join(f))));
                                    t.push(folder(pr.join("Sessions")));
                                }
                            }
                            "cookies" => {
                                for pr in &profiles {
                                    t.extend(CHROMIUM_COOKIES.iter().map(|f| Target::File(pr.join(f))));
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }
    t
}

/// Files a folder target covers.
fn files_of(path: &Path, pattern: &str, recursive: bool, min_age_hours: u64, keep: &[String]) -> Vec<(PathBuf, i64)> {
    let mut out = Vec::new();
    let cutoff = SystemTime::now() - Duration::from_secs(min_age_hours * 3600);
    let mut stack = vec![path.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue; // never follow links out of the folder being cleaned
            }
            if ft.is_dir() {
                if recursive {
                    stack.push(e.path());
                }
                continue;
            }
            let name = e.file_name().to_string_lossy().to_string();
            if !wildcard(pattern, &name) || keep.iter().any(|k| name.to_lowercase().starts_with(&k.to_lowercase())) {
                continue;
            }
            let Ok(m) = e.metadata() else { continue };
            if min_age_hours > 0 {
                let newest = m.modified().ok().max(m.created().ok());
                if newest.map(|t| t > cutoff).unwrap_or(true) {
                    continue;
                }
            }
            out.push((e.path(), m.len() as i64));
        }
    }
    out
}

const EXPLORER_KEYS: [&str; 3] = [
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\RunMRU",
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\TypedPaths",
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\WordWheelQuery",
];

fn explorer_history(delete: bool) -> i64 {
    let users = RegKey::predef(HKEY_USERS);
    let mut total = 0;
    for sid in users.enum_keys().flatten().filter(|s| s.starts_with("S-1-5-21-") && !s.ends_with("_Classes")) {
        for path in EXPLORER_KEYS {
            let Ok(key) = users.open_subkey_with_flags(format!(r"{sid}\{path}"), if delete { KEY_ALL_ACCESS } else { KEY_READ }) else { continue };
            let values: Vec<String> = key.enum_values().flatten().map(|(n, _)| n).filter(|n| !n.is_empty()).collect();
            let subs: Vec<String> = key.enum_keys().flatten().collect();
            total += (values.len() + subs.len()) as i64;
            if delete {
                for v in values {
                    let _ = key.delete_value(v);
                }
                for s in subs {
                    let _ = key.delete_subkey_all(s);
                }
            }
        }
    }
    total
}

fn firefox_visits(db: &Path) -> i64 {
    rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .and_then(|c| c.query_row("SELECT COUNT(*) FROM moz_historyvisits", [], |r| r.get::<_, i64>(0)))
        .unwrap_or(0)
}

fn firefox_clean(db: &Path) -> Res<(i64, i64)> {
    if !db.exists() {
        return Ok((0, 0));
    }
    let before = std::fs::metadata(db).map(|m| m.len() as i64).unwrap_or(0);
    let visits = firefox_visits(db);
    let keep = "(SELECT fk FROM moz_bookmarks WHERE fk IS NOT NULL)";
    let statements = [
        "DELETE FROM moz_historyvisits".to_string(),
        "DELETE FROM moz_historyvisits_extra".into(),
        "DELETE FROM moz_inputhistory".into(),
        "DELETE FROM moz_places_metadata_search_queries".into(),
        "DELETE FROM moz_places_metadata".into(),
        format!("DELETE FROM moz_annos WHERE place_id NOT IN {keep}"),
        format!("DELETE FROM moz_places_extra WHERE place_id NOT IN {keep}"),
        format!("DELETE FROM moz_places WHERE id NOT IN {keep}"),
        "UPDATE moz_places SET visit_count = 0, last_visit_date = NULL".into(),
        "DELETE FROM moz_origins WHERE id NOT IN (SELECT origin_id FROM moz_places)".into(),
    ];
    {
        let conn = rusqlite::Connection::open(db).map_err(|e| Error::msg(format!("Couldn't open Firefox's history: {e}")))?;
        let _ = conn.execute_batch("PRAGMA secure_delete = ON");
        for sql in &statements {
            // Table names change between Firefox versions; skip any that don't exist.
            let _ = conn.execute_batch(sql);
        }
        conn.execute_batch("VACUUM").map_err(|e| Error::msg(format!("Couldn't compact Firefox's history: {e}")))?;
    }
    let after = std::fs::metadata(db).map(|m| m.len() as i64).unwrap_or(before);
    Ok(((before - after).max(0), visits))
}

fn running_processes() -> HashSet<String> {
    let mut set = HashSet::new();
    if let Ok(o) = crate::win::run(&crate::win::system_exe("tasklist.exe"), &["/fo", "csv", "/nh"], Duration::from_secs(30)) {
        for line in o.stdout.lines() {
            if let Some(name) = line.split(',').next() {
                let n = name.trim_matches('"').to_lowercase();
                set.insert(n.trim_end_matches(".exe").to_string());
            }
        }
    }
    set
}

fn measure(ts: &[Target]) -> (i64, i64) {
    let (mut b, mut n) = (0, 0);
    for t in ts {
        match t {
            Target::Folder { path, pattern, recursive, min_age_hours, keep } => {
                for (_, len) in files_of(path, pattern, *recursive, *min_age_hours, keep) {
                    b += len;
                    n += 1;
                }
            }
            Target::File(p) => {
                if let Ok(m) = std::fs::metadata(p) {
                    b += m.len() as i64;
                    n += 1;
                }
            }
            Target::FirefoxPlaces(db) => {
                if db.exists() {
                    let v = firefox_visits(db);
                    if v > 0 {
                        b += std::fs::metadata(db).map(|m| m.len() as i64).unwrap_or(0);
                        n += v;
                    }
                }
            }
            Target::ExplorerHistory => n += explorer_history(false),
        }
    }
    (b, n)
}

pub fn scan() -> Vec<CleanItemInfo> {
    let c = Ctx::new();
    let running = running_processes();
    defs()
        .into_iter()
        .map(|d| {
            let (bytes, files) = measure(&targets(d.id, &c));
            let mut info = CleanItemInfo {
                id: d.id.into(),
                group: d.group.into(),
                name: d.name.into(),
                description: d.description.into(),
                warning: d.warning.map(String::from),
                selected_by_default: d.default,
                available: files > 0,
                note: (files == 0).then(|| "Nothing to clean".into()),
                bytes,
                files,
            };
            if let Some(p) = d.process {
                if running.contains(p) && info.available {
                    info.available = false;
                    info.note = Some(format!("Close {} first", d.process_name.unwrap_or(p)));
                }
            }
            info
        })
        .collect()
}

fn try_delete_file(p: &Path) -> bool {
    if let Ok(m) = std::fs::metadata(p) {
        if crate::win::attributes(&m) & (crate::win::ATTR_READONLY | crate::win::ATTR_SYSTEM | crate::win::ATTR_HIDDEN) != 0 {
            crate::win::set_attributes(p, 0x80);
        }
    }
    std::fs::remove_file(p).is_ok() && !p.exists()
}

fn remove_empty_folders(root: &Path, keep_user_folders: bool) {
    let mut dirs = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            if e.file_type().map(|t| t.is_dir() && !t.is_symlink()).unwrap_or(false) {
                dirs.push(e.path());
                stack.push(e.path());
            }
        }
    }
    dirs.sort_by_key(|d| std::cmp::Reverse(d.as_os_str().len()));
    for d in dirs {
        // The Recycle Bin keeps one folder per user; keep those.
        if keep_user_folders && d.parent() == Some(root) {
            continue;
        }
        if std::fs::read_dir(&d).map(|mut r| r.next().is_none()).unwrap_or(false) {
            let _ = std::fs::remove_dir(&d);
        }
    }
}

pub fn run(op: &OperationRequest, record: &mut BackupRecord, ctx: &RunCtx) -> Res<()> {
    let ids: HashSet<String> = op.clean_items.iter().flatten().map(|s| s.to_lowercase()).collect();
    let chosen: Vec<Def> = defs().into_iter().filter(|d| ids.contains(d.id)).collect();
    if chosen.is_empty() {
        bail!("Choose at least one thing to clean.");
    }
    let c = Ctx::new();
    let warnings = Warnings::new(&ctx.progress);
    let running = running_processes();
    let (mut freed, mut removed, mut skipped) = (0i64, 0i64, 0i64);
    let passes = op.method.passes(op.passes);
    let mut buf = PassBuffer::new(1024 * 1024);
    let secure = op.secure_delete;
    let how = if secure { format!(" Files were overwritten first ({}).", op.method.describe(op.passes)) } else { String::new() };
    if secure {
        crate::log::info(&format!("Clean-up with secure delete: {}.", op.method.describe(op.passes)));
    }
    let nothing = Cancel::new();
    let mut delete = |p: &Path, cancel: &Cancel| -> Res<bool> {
        if secure {
            match super::tools::shred_file(p, &passes, &mut buf, None, None, cancel) {
                Ok(ok) => Ok(ok),
                Err(e) if e.cancelled => Err(e),
                Err(_) => Ok(false), // in use or not allowed: left alone, like a normal delete
            }
        } else {
            Ok(try_delete_file(p))
        }
    };
    let total = chosen.len() as i64;
    for (step, d) in chosen.iter().enumerate() {
        ctx.cancel.check()?;
        let label = if d.group == "Windows" { d.name.to_string() } else { format!("{}: {}", d.group, d.name) };
        let l2 = label.clone();
        ctx.progress.update(|p| {
            p.phase = l2;
            p.current_item.clear();
            p.files_done = step as i64;
            p.files_total = total;
            p.percent = step as f64 * 100.0 / total as f64;
        });
        if let Some(p) = d.process {
            if running.contains(p) {
                warnings.add(&format!("Skipped {label}: {} is open. Close it and run the clean-up again.", d.process_name.unwrap_or(p)));
                continue;
            }
        }
        let mut tick = Instant::now();
        for t in targets(d.id, &c) {
            ctx.cancel.check()?;
            match t {
                Target::Folder { path, pattern, recursive, min_age_hours, keep } => {
                    for (f, len) in files_of(&path, &pattern, recursive, min_age_hours, &keep) {
                        ctx.cancel.check()?;
                        if delete(&f, &ctx.cancel)? {
                            freed += len;
                            removed += 1;
                        } else {
                            skipped += 1;
                        }
                        if tick.elapsed() > Duration::from_millis(250) {
                            tick = Instant::now();
                            let (name, fr) = (f.to_string_lossy().to_string(), freed);
                            ctx.progress.update(|p| {
                                p.current_item = name;
                                p.bytes_done = fr;
                            });
                        }
                    }
                    if recursive && pattern == "*" {
                        remove_empty_folders(&path, path.to_string_lossy().to_lowercase().ends_with("$recycle.bin"));
                    }
                }
                Target::File(p) => {
                    if let Ok(m) = std::fs::metadata(&p) {
                        if delete(&p, &nothing)? {
                            freed += m.len() as i64;
                            removed += 1;
                        } else {
                            skipped += 1;
                        }
                    }
                }
                Target::FirefoxPlaces(db) => match firefox_clean(&db) {
                    Ok((b, n)) => {
                        freed += b;
                        removed += n;
                    }
                    Err(e) => warnings.add(&format!("{label}: {e}")),
                },
                Target::ExplorerHistory => removed += explorer_history(true),
            }
        }
        crate::log::info(&format!("Clean-up: {label} done."));
    }
    ctx.progress.update(|p| {
        p.percent = 100.0;
        p.files_done = total;
    });
    record.source_bytes = freed;
    record.file_count = removed;
    record.warnings = warnings.count();
    record.message = format!(
        "Freed {} by removing {} item(s).{}{how}",
        fmt_bytes(freed),
        group(removed),
        if skipped > 0 { format!(" {} file(s) were in use and were left alone.", group(skipped)) } else { String::new() }
    );
    if record.warnings > 0 {
        record.status = RunStatus::CompletedWithWarnings;
    }
    Ok(())
}
