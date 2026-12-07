//! Restoring zip backups (full, incremental and 2.x), browsing them, quick previews and the
//! search across every backup.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use chrono::Local;

use super::archive::{Reader, View};
use super::presets;
use super::progress::Warnings;
use super::RunCtx;
use crate::model::*;
use crate::util::*;

const TEMP_SUFFIX: &str = ".vlrestore";
const MAX_LISTED: usize = 5000;
const MAX_SEARCH: usize = 500;

/// The last backup listed, so clicking through folders doesn't re-read a big zip each time.
static VIEW_CACHE: Mutex<Option<(String, SystemTime, std::sync::Arc<View>)>> = Mutex::new(None);

fn view_for(backup: &BackupRecord, password: Option<&str>) -> Res<std::sync::Arc<View>> {
    if !backup.job_kind.is_zip() {
        bail!("Only zip backups can be browsed here. Use Explore to open an image.");
    }
    let path = Path::new(&backup.output);
    let stamp = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .map_err(|_| Error::msg("The backup file no longer exists. It may have been deleted or moved."))?;
    {
        let c = VIEW_CACHE.lock().unwrap();
        if let Some((p, s, v)) = c.as_ref() {
            if p == &backup.output && *s == stamp {
                return Ok(v.clone());
            }
        }
    }
    let v = std::sync::Arc::new(View::load(path, password)?);
    *VIEW_CACHE.lock().unwrap() = Some((backup.output.clone(), stamp, v.clone()));
    Ok(v)
}

pub fn browse(backup: &BackupRecord, req: &BrowseRequest, password: Option<&str>) -> Res<BrowseResult> {
    let view = view_for(backup, password)?;
    let mut result = BrowseResult::default();
    if let Some(term) = req.search.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        let t = term.to_lowercase();
        for e in view.entries.iter().filter(|e| !e.is_folder) {
            let name = e.path.rsplit('/').next().unwrap_or(&e.path);
            if !name.to_lowercase().contains(&t) {
                continue;
            }
            result.total_matches += 1;
            if result.items.len() < MAX_SEARCH {
                result.items.push(ArchiveNode {
                    name: name.to_string(),
                    path: e.path.clone(),
                    is_folder: false,
                    size: e.size,
                    file_count: 1,
                    modified: e.modified,
                });
            }
        }
        result.truncated = result.total_matches as usize > result.items.len();
        return Ok(result);
    }
    let all = view.browse(req.folder.replace('\\', "/").trim_start_matches('/'));
    result.total_matches = all.len() as i64;
    result.truncated = all.len() > MAX_LISTED;
    result.items = all.into_iter().take(MAX_LISTED).collect();
    Ok(result)
}

/// Where a path inside the zip goes back to, and the folder it must stay within.
fn map_entry(name: &str, backup: &BackupRecord, target: Option<&str>, import_dir: Option<&Path>) -> Res<(String, String)> {
    let rel = name.replace('/', "\\");
    if let Some(t) = target {
        return Ok((format!("{}\\{}", t.trim_end_matches('\\'), rel), t.to_string()));
    }
    if backup.roots.is_empty() {
        let base = full_path(&backup.source);
        return Ok((format!("{}\\{}", base.trim_end_matches('\\'), rel), base));
    }
    let mut roots: Vec<&RootMap> = backup.roots.iter().collect();
    roots.sort_by_key(|r| std::cmp::Reverse(r.prefix.len()));
    for root in roots {
        let mut root_path = root.path.clone();
        if root_path.starts_with("::") {
            let Some(dir) = import_dir else { bail!("choose a folder to restore it to") };
            root_path = dir.join(root.prefix.replace('/', "\\")).to_string_lossy().to_string();
        }
        if name.eq_ignore_ascii_case(&root.prefix) {
            return Ok((root_path.clone(), root_path));
        }
        let pre = format!("{}/", root.prefix);
        if !root.is_file && name.len() > pre.len() && name[..pre.len()].eq_ignore_ascii_case(&pre) {
            let rest = name[pre.len()..].replace('/', "\\");
            return Ok((format!("{}\\{}", root_path.trim_end_matches('\\'), rest), root_path));
        }
    }
    bail!("its original location isn't known")
}

/// Stops "zip slip": nothing may be written outside the chosen folder or original root.
fn is_within(path: &str, base: &str) -> bool {
    let p = normalise(path).to_lowercase();
    let b = normalise(base).to_lowercase();
    p == b || p.starts_with(&with_slash(&b))
}

fn normalise(p: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let p = p.replace('/', "\\");
    let (prefix, rest) = if let Some(r) = p.strip_prefix("\\\\") { ("\\\\", r) } else { ("", p.as_str()) };
    for part in rest.split('\\') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            x => parts.push(x),
        }
    }
    format!("{prefix}{}", parts.join("\\"))
}

pub fn run(backup: &BackupRecord, req: &RestoreRequest, record: &mut BackupRecord, password: Option<&str>, ctx: &RunCtx) -> Res<()> {
    if !backup.job_kind.is_zip() {
        bail!("Disk, partition and system images are restored from the image options instead.");
    }
    if !Path::new(&backup.output).exists() {
        bail!("The backup file no longer exists. It may have been deleted or moved.");
    }
    let target = req.target_folder.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(full_path);
    if target.is_none() && backup.job_kind == JobKind::Email {
        bail!("Email backups are restored as .eml files: choose a folder to restore them to.");
    }
    if target.is_none() && backup.roots.is_empty() && backup.source.trim().is_empty() {
        bail!("This backup doesn't record where its files came from; choose a folder to restore to.");
    }
    if let Some(t) = &target {
        std::fs::create_dir_all(t)?;
    }
    record.output = target.clone().unwrap_or_else(|| "Original locations".into());
    let warnings = Warnings::new(&ctx.progress);
    ctx.progress.phase("Reading backup");

    // Drivers and Wi-Fi profiles go back in through Windows: extract them first, then import.
    let markers: Vec<RootMap> =
        if target.is_none() { backup.roots.iter().filter(|r| r.path.starts_with("::")).cloned().collect() } else { vec![] };
    let import_dir = (!markers.is_empty()).then(|| data_dir().join("staging").join(format!("restore-{}", record.id)));
    let result = (|| {
        restore_entries(backup, req, record, ctx, target.as_deref(), &warnings, import_dir.as_deref(), password)?;
        let mut imported = Vec::new();
        for root in &markers {
            let dir = import_dir.as_ref().unwrap().join(root.prefix.replace('/', "\\"));
            if !dir.exists() {
                continue;
            }
            let phase = if root.path == presets::DRIVERS_MARKER { "Installing drivers" } else { "Adding Wi-Fi profiles" };
            ctx.progress.update(|p| {
                p.phase = phase.into();
                p.percent = -1.0;
            });
            match presets::import(&root.path, &dir, &ctx.cancel) {
                Ok(m) => imported.push(m),
                Err(e) if e.cancelled => return Err(e),
                Err(e) => warnings.add(&e.message),
            }
        }
        if !imported.is_empty() {
            let w = warnings.count();
            record.message = imported.join(" ") + &if w > 0 { format!(" {} warning(s) (see log).", group(w as i64)) } else { String::new() };
            record.warnings = w;
            record.status = if w > 0 { RunStatus::CompletedWithWarnings } else { RunStatus::Succeeded };
        }
        Ok(())
    })();
    if let Some(d) = &import_dir {
        if d.exists() {
            if let Err(e) = std::fs::remove_dir_all(d) {
                crate::log::warn(&format!("Couldn't remove {}: {e}", d.display()));
            }
        }
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn restore_entries(
    backup: &BackupRecord,
    req: &RestoreRequest,
    record: &mut BackupRecord,
    ctx: &RunCtx,
    target: Option<&str>,
    warnings: &Warnings,
    import_dir: Option<&Path>,
    password: Option<&str>,
) -> Res<()> {
    let items: Vec<String> =
        req.items.iter().map(|i| i.replace('\\', "/").trim_start_matches('/').to_string()).filter(|i| !i.is_empty()).collect();
    let view = View::load(Path::new(&backup.output), password)?;
    let missing = view.missing_zips();
    if !missing.is_empty() {
        warnings.add(&format!(
            "Some older backups this one builds on are missing ({}); files stored in them can't be restored.",
            missing.iter().map(|m| m.file_name().unwrap_or_default().to_string_lossy().to_string()).collect::<Vec<_>>().join(", ")
        ));
    }
    let selected = view.select(&items);
    let total_bytes: i64 = selected.iter().filter(|e| !e.is_folder).map(|e| e.size).sum();
    let total_files = selected.iter().filter(|e| !e.is_folder).count() as i64;
    ctx.progress.update(|p| {
        p.phase = "Restoring".into();
        p.files_total = total_files;
        p.bytes_total = total_bytes;
        p.transfer_started = Some(Local::now());
        p.percent = 0.0;
    });

    let mut reader = Reader::new(password);
    let mut buf = vec![0u8; 1 << 20];
    let (mut files_done, mut bytes_done, mut skipped) = (0i64, 0i64, 0i64);
    let mut tick = Instant::now();
    let report = |files: i64, bytes: i64, item: &str, tick: &mut Instant, force: bool| {
        if !force && tick.elapsed() < Duration::from_millis(200) {
            return;
        }
        *tick = Instant::now();
        let item = item.to_string();
        ctx.progress.update(|p| {
            p.files_done = files;
            p.bytes_done = bytes;
            p.current_item = item;
            p.percent = if total_bytes > 0 {
                (bytes as f64 * 100.0 / total_bytes as f64).min(100.0)
            } else if total_files > 0 {
                files as f64 * 100.0 / total_files as f64
            } else {
                100.0
            };
        });
    };

    for e in selected {
        ctx.cancel.check()?;
        let (dest, base) = match map_entry(&e.path, backup, target, import_dir) {
            Ok(v) => v,
            Err(err) => {
                warnings.add(&format!("Skipped '{}': {err}", e.path));
                continue;
            }
        };
        if !is_within(&dest, &base) {
            warnings.add(&format!("Skipped '{}': it points outside the restore location.", e.path));
            continue;
        }
        let dest_long = crate::win::long_path(&dest);
        if e.is_folder {
            if let Err(err) = std::fs::create_dir_all(&dest_long) {
                warnings.add(&format!("Couldn't create folder '{dest}': {}", io_message(&err)));
            }
            continue;
        }
        if Path::new(&dest_long).exists() && !req.overwrite {
            skipped += 1;
            files_done += 1;
            bytes_done += e.size;
            report(files_done, bytes_done, &e.path, &mut tick, false);
            continue;
        }
        let temp = format!("{dest_long}{TEMP_SUFFIX}");
        let r: Res<()> = (|| {
            if let Some(parent) = Path::new(&dest_long).parent() {
                std::fs::create_dir_all(parent)?;
            }
            {
                let mut out = std::fs::File::create(&temp)?;
                reader.with_file(&e.zip, &e.path, |src| {
                    loop {
                        ctx.cancel.check()?;
                        let n = src.read(&mut buf)?;
                        if n == 0 {
                            break;
                        }
                        out.write_all(&buf[..n])?;
                        bytes_done += n as i64;
                        ctx.throttle.consumed(n);
                        report(files_done, bytes_done, &e.path, &mut tick, false);
                    }
                    Ok(())
                })?;
            }
            if let Ok(m) = std::fs::metadata(&dest_long) {
                if m.permissions().readonly() {
                    crate::win::set_attributes(Path::new(&dest_long), crate::win::attributes(&m) & !crate::win::ATTR_READONLY);
                }
            }
            std::fs::rename(&temp, &dest_long)?;
            if let Some(m) = e.modified {
                let t: SystemTime = m.into();
                if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&dest_long) {
                    let _ = f.set_modified(t);
                }
            }
            Ok(())
        })();
        try_delete(Path::new(&temp));
        if let Err(err) = r {
            if err.cancelled {
                return Err(err);
            }
            warnings.add(&format!("Couldn't restore '{}': {err}", e.path));
        }
        files_done += 1;
        report(files_done, bytes_done, &e.path, &mut tick, false);
    }
    report(files_done, bytes_done, "", &mut tick, true);

    let w = warnings.count();
    record.file_count = files_done - skipped;
    record.source_bytes = bytes_done;
    record.output_bytes = bytes_done;
    record.warnings = w;
    let to = if record.output == "Original locations" { "their original locations".to_string() } else { record.output.clone() };
    let mut msg = format!("Restored {} files ({}) to {to}", group(files_done - skipped), fmt_bytes(bytes_done));
    if skipped > 0 {
        msg.push_str(&format!(", skipped {} that already existed", group(skipped)));
    }
    if w > 0 {
        msg.push_str(&format!(", {} warning(s) (see log)", group(w as i64)));
    }
    record.message = msg;
    record.status = if w > 0 { RunStatus::CompletedWithWarnings } else { RunStatus::Succeeded };
    Ok(())
}

/// Searches every zip backup for files whose name contains `term`. Encrypted backups are
/// searched when their task still has the password.
pub fn search_all(backups: &[BackupRecord], term: &str, password_for: impl Fn(&BackupRecord) -> Option<String>) -> Res<FileSearchResult> {
    let term = term.trim().to_lowercase();
    if term.chars().count() < 2 {
        bail!("Type at least two letters of the file name.");
    }
    const MAX_HITS: usize = 1000;
    let mut result = FileSearchResult::default();
    let mut list: Vec<&BackupRecord> = backups.iter().filter(|b| b.is_restorable() && b.job_kind.is_zip()).collect();
    list.sort_by(|a, b| b.started.cmp(&a.started));
    for backup in list {
        let path = Path::new(&backup.output);
        if !path.exists() {
            continue;
        }
        result.backups_searched += 1;
        let pw = password_for(backup);
        let view = match View::load(path, pw.as_deref()) {
            Ok(v) => v,
            Err(e) => {
                crate::log::warn(&format!("Couldn't search {}: {e}", backup.output));
                continue;
            }
        };
        // For incremental backups only list the files actually saved in this run (the versions).
        for e in view.entries.iter().filter(|e| !e.is_folder && e.zip == path) {
            let name = e.path.rsplit('/').next().unwrap_or(&e.path);
            if !name.to_lowercase().contains(&term) {
                continue;
            }
            if result.hits.len() >= MAX_HITS {
                result.truncated = true;
                return Ok(result);
            }
            let original = map_entry(&e.path, backup, None, None).map(|m| m.0).unwrap_or_default();
            result.hits.push(FileVersionHit {
                backup_id: backup.id.clone(),
                job_name: backup.display_name().to_string(),
                backup_time: Some(backup.started),
                entry_path: e.path.clone(),
                name: name.to_string(),
                original_path: original,
                size: e.size,
                modified: e.modified,
            });
        }
    }
    Ok(result)
}

const IMAGE_EXT: [&str; 7] = [".png", ".jpg", ".jpeg", ".gif", ".bmp", ".webp", ".ico"];
const TEXT_EXT: [&str; 28] = [
    ".txt", ".log", ".md", ".csv", ".json", ".xml", ".ini", ".cfg", ".conf", ".yaml", ".yml", ".toml", ".html", ".htm",
    ".css", ".js", ".ts", ".py", ".rs", ".cs", ".c", ".cpp", ".h", ".bat", ".cmd", ".ps1", ".reg", ".sql",
];

/// Reads one file out of a backup for a quick look (pictures and text).
pub fn preview(backup: &BackupRecord, req: &PreviewRequest, password: Option<&str>) -> Res<PreviewResult> {
    let view = view_for(backup, password)?;
    let entry = view
        .entries
        .iter()
        .find(|e| e.path.eq_ignore_ascii_case(&req.path) && !e.is_folder)
        .ok_or_else(|| Error::msg("That file isn't in this backup."))?;
    let ext = ext_lower(&entry.path);
    let is_image = IMAGE_EXT.contains(&ext.as_str());
    let is_text = TEXT_EXT.contains(&ext.as_str());
    if !is_image && !is_text {
        return Ok(PreviewResult { kind: "none".into(), size: entry.size, message: "No preview for this kind of file.".into(), ..Default::default() });
    }
    let limit: usize = if is_image { 20 << 20 } else { 256 << 10 };
    if is_image && entry.size as usize > limit {
        return Ok(PreviewResult { kind: "none".into(), size: entry.size, message: "This picture is too big to preview.".into(), ..Default::default() });
    }
    let mut reader = Reader::new(password);
    let mut data = Vec::new();
    reader.with_file(&entry.zip, &entry.path, |src| {
        let mut chunk = vec![0u8; 64 << 10];
        while data.len() < limit {
            let n = src.read(&mut chunk)?;
            if n == 0 {
                break;
            }
            data.extend_from_slice(&chunk[..n.min(limit - data.len())]);
        }
        Ok(())
    })?;
    if is_image {
        use base64::Engine as _;
        Ok(PreviewResult { kind: "image".into(), data: base64::engine::general_purpose::STANDARD.encode(&data), size: entry.size, ..Default::default() })
    } else {
        Ok(PreviewResult {
            kind: "text".into(),
            truncated: (data.len() as i64) < entry.size,
            data: String::from_utf8_lossy(&data).to_string(),
            size: entry.size,
            ..Default::default()
        })
    }
}

/// Extracts one file to a temporary folder and returns its path (to open it with its program).
pub fn extract_temp(backup: &BackupRecord, path: &str, password: Option<&str>) -> Res<PathBuf> {
    let view = view_for(backup, password)?;
    let entry = view
        .entries
        .iter()
        .find(|e| e.path.eq_ignore_ascii_case(path) && !e.is_folder)
        .ok_or_else(|| Error::msg("That file isn't in this backup."))?;
    let dir = std::env::temp_dir().join("Flash Backup preview");
    std::fs::create_dir_all(&dir)?;
    let out_path = dir.join(safe_file_name(entry.path.rsplit('/').next().unwrap_or("file")));
    let mut reader = Reader::new(password);
    let mut out = std::fs::File::create(&out_path)?;
    reader.with_file(&entry.zip, &entry.path, |src| {
        std::io::copy(src, &mut out)?;
        Ok(())
    })?;
    Ok(out_path)
}
