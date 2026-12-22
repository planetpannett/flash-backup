//! File, Outlook, game save, driver and settings backups: one zip per run.
//!
//! Files are compressed on several threads (each worker fills a small zip of its own, which is
//! then copied into the backup without recompressing). Incremental runs only store files that
//! changed since the last run; the index in the zip says where everything else is.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{BufWriter, Cursor, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Local;
use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{AesMode, CompressionMethod, ZipArchive, ZipWriter};

use super::archive::{self, Index, IndexFile};
use super::presets::{self, Root};
use super::progress::{StopReason, Warnings};
use super::vss::SnapshotSet;
use super::RunCtx;
use crate::model::*;
use crate::util::*;

const BUFFER: usize = 1 << 20;
/// Batches bigger than this are written to a temporary file instead of memory.
const MEMORY_BATCH: i64 = 48 << 20;
const BATCH_FILES: usize = 400;

pub const ALREADY_COMPRESSED: [&str; 40] = [
    ".zip", ".7z", ".rar", ".gz", ".bz2", ".xz", ".zst", ".cab", ".jpg", ".jpeg", ".png", ".gif", ".webp", ".heic", ".mp3",
    ".aac", ".m4a", ".ogg", ".flac", ".opus", ".mp4", ".m4v", ".mkv", ".avi", ".mov", ".wmv", ".webm", ".docx", ".xlsx",
    ".pptx", ".pdf", ".msi", ".iso", ".vhd", ".vhdx", ".pak", ".ucas", ".utoc", ".bk2", ".archive",
];

/// One file found by the scan.
#[derive(Clone, Debug)]
struct Found {
    entry: String,
    read: String,
    size: i64,
    mtime: i64,
}

/// What the last run of a task saved (kept in the data folder so the next run can compare).
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Cache {
    dir: String,
    encrypted: bool,
    incrementals: i32,
    /// path in zip → (size, mtime, zip file name)
    files: HashMap<String, (i64, i64, String)>,
}

fn cache_path(job_id: &str) -> PathBuf {
    data_dir().join("index").join(format!("{job_id}.json"))
}

fn load_cache(job_id: &str) -> Option<Cache> {
    let bytes = std::fs::read(cache_path(job_id)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn save_cache(job_id: &str, c: &Cache) {
    let p = cache_path(job_id);
    let _ = std::fs::create_dir_all(p.parent().unwrap());
    let tmp = p.with_extension("tmp");
    if let Ok(bytes) = serde_json::to_vec(c) {
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
    }
}

/// Forgets what was saved, so the next run is a full backup (after deleting backups by hand).
pub fn forget_cache(job_id: &str) {
    let _ = std::fs::remove_file(cache_path(job_id));
}

pub fn password_for(job: &BackupJob) -> Res<Option<String>> {
    if !job.encrypt {
        return Ok(None);
    }
    let pw = crate::secret::unprotect(job.zip_password_protected.as_deref())?;
    if pw.is_empty() {
        bail!("This task encrypts its backups but has no password saved. Edit the task and enter one.");
    }
    Ok(Some(pw))
}

pub fn run(job: &BackupJob, record: &mut BackupRecord, ctx: &RunCtx) -> Res<()> {
    let staging = matches!(job.kind, JobKind::Drivers | JobKind::Settings).then(|| data_dir().join("staging").join(&record.id));
    if let Some(s) = &staging {
        std::fs::create_dir_all(s)?;
    }
    let result = run_core(job, record, ctx, staging.as_deref());
    if let Some(s) = &staging {
        if let Err(e) = std::fs::remove_dir_all(s) {
            crate::log::warn(&format!("Couldn't remove the staging folder {}: {e}", s.display()));
        }
    }
    result
}

fn roots_for(job: &BackupJob, staging: Option<&Path>, warnings: &Warnings, ctx: &RunCtx) -> Res<Vec<Root>> {
    match job.kind {
        JobKind::Outlook => outlook_roots(job),
        JobKind::GameSaves => {
            ctx.progress.phase("Finding game saves");
            let mut roots = presets::game_save_roots();
            let mut used: HashSet<String> = roots.iter().map(|r| r.prefix.to_lowercase()).collect();
            for extra in file_roots(job, warnings) {
                if roots.iter().any(|r| r.path.eq_ignore_ascii_case(&extra.path)) {
                    continue;
                }
                let prefix = unique(&format!("Added/{}", extra.prefix), &mut used);
                roots.push(Root { prefix, ..extra });
            }
            if roots.is_empty() {
                bail!("No game saves were found on this PC. Add the folders your games save to.");
            }
            Ok(roots)
        }
        JobKind::Drivers => Ok(vec![presets::export_drivers(staging.unwrap(), &ctx.progress, &ctx.cancel)?]),
        JobKind::Settings => presets::settings_roots(job, staging.unwrap(), warnings, &ctx.progress, &ctx.cancel),
        _ => Ok(file_roots(job, warnings)),
    }
}

pub fn file_roots(job: &BackupJob, warnings: &Warnings) -> Vec<Root> {
    let mut list = Vec::new();
    let mut used = HashSet::new();
    for raw in job.sources.iter().filter(|s| !s.trim().is_empty()) {
        let path = full_path(raw);
        let p = Path::new(&path);
        let is_file = p.is_file();
        if !is_file && !p.is_dir() {
            warnings.add(&format!("'{path}' can't be found, so it was skipped."));
            continue;
        }
        let base = if is_file {
            file_name(&path)
        } else if path_root(&path).eq_ignore_ascii_case(&with_slash(&path)) {
            format!("{} drive", path.chars().next().unwrap_or('X'))
        } else {
            file_name(&path)
        };
        list.push(Root { path: path.clone(), prefix: unique(&safe_file_name(&base), &mut used), is_file, restore_as: None });
    }
    list
}

fn outlook_roots(job: &BackupJob) -> Res<Vec<Root>> {
    let profile = job
        .sources
        .iter()
        .find(|s| !s.trim().is_empty())
        .ok_or_else(|| Error::msg("This Outlook backup doesn't know which Windows user to back up."))?;
    let pf = Path::new(profile);
    if !pf.is_dir() {
        bail!("The user folder '{profile}' can't be found.");
    }
    let mut files = Vec::new();
    for dir in [pf.join(r"AppData\Local\Microsoft\Outlook"), pf.join(r"Documents\Outlook Files"), pf.join(r"OneDrive\Documents\Outlook Files")] {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let p = e.path();
            let ext = p.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
            if p.is_file() && (ext == "pst" || ext == "ost") {
                files.push(p);
            }
        }
    }
    if files.is_empty() {
        bail!("No Outlook data files (.pst or .ost) were found for this user. Outlook (new) and Outlook on the web keep mail online; use an email backup for those.");
    }
    let mut used = HashSet::new();
    let mut roots: Vec<Root> = files
        .iter()
        .map(|f| {
            let name = f.file_name().unwrap().to_string_lossy().to_string();
            Root { path: f.to_string_lossy().to_string(), prefix: format!("Outlook data/{}", unique(&name, &mut used)), is_file: true, restore_as: None }
        })
        .collect();
    let sig = pf.join(r"AppData\Roaming\Microsoft\Signatures");
    if sig.is_dir() {
        roots.push(Root { path: sig.to_string_lossy().to_string(), prefix: "Signatures".into(), is_file: false, restore_as: None });
    }
    Ok(roots)
}

/// Finds every file under a root. `on_folder` gets empty folders.
fn walk(
    root: &Root,
    read_root: &str,
    ex: &Exclusions,
    warnings: Option<&Warnings>,
    ctx: &RunCtx,
    cloud: &mut i64,
    out: &mut Vec<Found>,
    empty: &mut Vec<String>,
) -> Res<()> {
    let mtime = |m: &std::fs::Metadata| {
        m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0)
    };
    if root.is_file {
        match std::fs::metadata(crate::win::long_path(read_root)) {
            Ok(m) => {
                if crate::win::is_cloud_only(crate::win::attributes(&m)) {
                    *cloud += 1;
                } else {
                    out.push(Found { entry: root.prefix.clone(), read: read_root.to_string(), size: m.len() as i64, mtime: mtime(&m) });
                }
            }
            Err(e) => {
                if let Some(w) = warnings {
                    w.add(&format!("Couldn't read '{}': {}", root.path, io_message(&e)));
                }
            }
        }
        return Ok(());
    }
    let mut stack = vec![String::new()];
    let mut tick = Instant::now();
    while let Some(rel) = stack.pop() {
        ctx.cancel.check()?;
        let dir = if rel.is_empty() { with_slash(read_root) } else { format!("{}\\{}", read_root.trim_end_matches('\\'), rel) };
        let rd = match std::fs::read_dir(crate::win::long_path(&dir)) {
            Ok(r) => r,
            Err(e) => {
                if let Some(w) = warnings {
                    w.add(&format!("Couldn't read folder '{}': {}", if rel.is_empty() { &root.path } else { &rel }, io_message(&e)));
                }
                continue;
            }
        };
        let mut kept = 0;
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let child = if rel.is_empty() { name.clone() } else { format!("{rel}\\{name}") };
            if ex.is_excluded(&name, &child) {
                continue;
            }
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue; // junctions and links point elsewhere: don't follow them
            }
            if ft.is_dir() {
                stack.push(child);
                kept += 1;
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if crate::win::is_cloud_only(crate::win::attributes(&meta)) {
                *cloud += 1;
                continue;
            }
            kept += 1;
            out.push(Found {
                entry: format!("{}/{}", root.prefix, child.replace('\\', "/")),
                read: format!("{}\\{}", read_root.trim_end_matches('\\'), child),
                size: meta.len() as i64,
                mtime: mtime(&meta),
            });
        }
        if kept == 0 && !rel.is_empty() {
            empty.push(format!("{}/{}", root.prefix, rel.replace('\\', "/")));
        }
        if tick.elapsed() > Duration::from_millis(250) {
            tick = Instant::now();
            let (n, b) = (out.len() as i64, out.iter().map(|f| f.size).sum::<i64>());
            let item = rel.clone();
            ctx.progress.update(|p| {
                p.files_total = n;
                p.bytes_total = b;
                p.current_item = item;
            });
        }
    }
    Ok(())
}

pub fn compression_for(ext: &str, mode: CompressionMode) -> (CompressionMethod, Option<i64>) {
    if mode == CompressionMode::None || ALREADY_COMPRESSED.contains(&ext) {
        return (CompressionMethod::Stored, None);
    }
    let level = match mode {
        CompressionMode::Fastest => 1,
        CompressionMode::Smallest => 9,
        _ => 6,
    };
    (CompressionMethod::Deflated, Some(level))
}

fn options(f: &Found, mode: CompressionMode) -> SimpleFileOptions {
    let (method, level) = compression_for(&ext_lower(&f.entry), mode);
    let mtime = std::time::UNIX_EPOCH + Duration::from_secs(f.mtime.max(0) as u64);
    SimpleFileOptions::default()
        .compression_method(method)
        .compression_level(level)
        .last_modified_time(archive::to_zip_time(mtime))
        .large_file(f.size >= 0x7FFF_FFFF)
}

/// Work shared by the compression threads.
struct Shared {
    files: Vec<Found>,
    queue: Mutex<VecDeque<Vec<usize>>>,
    bytes_done: AtomicI64,
    files_done: AtomicI64,
    abort: AtomicBool,
    current: Mutex<String>,
}

enum Batch {
    Memory(Vec<u8>, Vec<usize>),
    Temp(PathBuf, Vec<usize>),
}

/// Copies one file into a zip. Ok(false) when it couldn't be read (skipped with a warning).
fn add_file<W: Write + Seek>(
    zip: &mut ZipWriter<W>,
    f: &Found,
    mode: CompressionMode,
    password: Option<&str>,
    buf: &mut [u8],
    shared: &Shared,
    ctx: &RunCtx,
    warnings: &Warnings,
) -> Res<bool> {
    let mut src = match crate::win::open_shared(Path::new(&crate::win::long_path(&f.read))) {
        Ok(s) => s,
        Err(e) => {
            warnings.add(&format!("Skipped '{}': {}", f.entry, io_message(&e)));
            shared.bytes_done.fetch_add(f.size, Ordering::Relaxed);
            return Ok(false);
        }
    };
    let opts = options(f, mode);
    match password {
        Some(pw) => zip.start_file(f.entry.as_str(), opts.with_aes_encryption(AesMode::Aes256, pw))?,
        None => zip.start_file(f.entry.as_str(), opts)?,
    }
    *shared.current.lock().unwrap() = f.entry.clone();
    let mut copied = 0i64;
    loop {
        if shared.abort.load(Ordering::Relaxed) || ctx.cancel.reason() == StopReason::Cancel {
            return Err(Error::cancelled());
        }
        while ctx.cancel.is_paused() && !ctx.cancel.is_cancelled() {
            std::thread::sleep(Duration::from_millis(200));
        }
        let n = match src.read(buf) {
            Ok(n) => n,
            Err(e) => {
                warnings.add(&format!("Read error in '{}', the copy in the zip is incomplete: {}", f.entry, io_message(&e)));
                break;
            }
        };
        if n == 0 {
            break;
        }
        zip.write_all(&buf[..n])?; // errors here (disk full) fail the whole backup
        copied += n as i64;
        shared.bytes_done.fetch_add(n as i64, Ordering::Relaxed);
        ctx.throttle.consumed(n);
    }
    // A file that shrank while being read: count the difference as done so the bar finishes.
    if copied < f.size {
        shared.bytes_done.fetch_add(f.size - copied, Ordering::Relaxed);
    }
    Ok(true)
}

fn fill_batch<W: Write + Seek>(
    mut zip: ZipWriter<W>,
    batch: &[usize],
    mode: CompressionMode,
    password: Option<&str>,
    buf: &mut [u8],
    shared: &Shared,
    ctx: &RunCtx,
    warnings: &Warnings,
) -> Res<(W, Vec<usize>)> {
    let mut written = Vec::with_capacity(batch.len());
    for &i in batch {
        // Stopping to carry on later: finish here, keeping what's done.
        if ctx.cancel.reason() == StopReason::SaveAndStop {
            break;
        }
        if add_file(&mut zip, &shared.files[i], mode, password, buf, shared, ctx, warnings)? {
            written.push(i);
        }
        shared.files_done.fetch_add(1, Ordering::Relaxed);
    }
    Ok((zip.finish()?, written))
}

fn worker(
    shared: Arc<Shared>,
    tx: mpsc::SyncSender<Res<Batch>>,
    mode: CompressionMode,
    password: Option<String>,
    temp_base: PathBuf,
    ctx: RunCtx,
    warnings: Warnings,
    background: bool,
    n: usize,
) {
    let _bg = background.then(crate::win::BackgroundMode::enter);
    let mut buf = vec![0u8; BUFFER];
    let mut temp_count = 0;
    loop {
        if shared.abort.load(Ordering::Relaxed) || ctx.cancel.is_cancelled() {
            break;
        }
        let Some(batch) = shared.queue.lock().unwrap().pop_front() else { break };
        let bytes: i64 = batch.iter().map(|&i| shared.files[i].size).sum();
        let pw = password.as_deref();
        let result = if bytes > MEMORY_BATCH {
            temp_count += 1;
            let path = PathBuf::from(format!("{}{}-{}", temp_base.display(), n, temp_count));
            (|| {
                let file = File::create(&path)?;
                let w = ZipWriter::new(BufWriter::with_capacity(BUFFER, file));
                let (inner, written) = fill_batch(w, &batch, mode, pw, &mut buf, &shared, &ctx, &warnings)?;
                drop(inner);
                Ok(Batch::Temp(path.clone(), written))
            })()
            .map_err(|e: Error| {
                try_delete(&path);
                e
            })
        } else {
            let w = ZipWriter::new(Cursor::new(Vec::with_capacity(bytes as usize / 2 + 4096)));
            fill_batch(w, &batch, mode, pw, &mut buf, &shared, &ctx, &warnings).map(|(c, written)| Batch::Memory(c.into_inner(), written))
        };
        let failed = result.is_err();
        if tx.send(result).is_err() || failed {
            break;
        }
    }
}

/// Adds a finished batch from a compression thread to the backup (already compressed: copied as is).
fn merge_batch<W: Write + Seek>(zip: &mut ZipWriter<W>, batch: Batch, written: &mut Vec<usize>) -> Res<()> {
    match batch {
        Batch::Memory(bytes, w) => {
            written.extend(w);
            zip.merge_archive(ZipArchive::new(Cursor::new(bytes))?)?;
            Ok(())
        }
        Batch::Temp(path, w) => {
            written.extend(w);
            let r = File::open(&path)
                .map_err(Error::from)
                .and_then(|f| ZipArchive::new(std::io::BufReader::new(f)).map_err(Error::from))
                .and_then(|a| zip.merge_archive(a).map_err(Error::from));
            try_delete(&path);
            r
        }
    }
}

/// Splits the files into batches of small files for the compression threads. Big files are
/// returned separately: they're written straight into the backup (each byte written once).
fn make_batches(files: &[Found], order: &[usize]) -> (VecDeque<Vec<usize>>, VecDeque<usize>) {
    let mut out = VecDeque::new();
    let mut big = VecDeque::new();
    let mut cur = Vec::new();
    let mut cur_bytes = 0i64;
    for &i in order {
        let s = files[i].size;
        if s > MEMORY_BATCH {
            big.push_back(i);
            continue;
        }
        if !cur.is_empty() && (cur_bytes + s > MEMORY_BATCH || cur.len() >= BATCH_FILES) {
            out.push_back(std::mem::take(&mut cur));
            cur_bytes = 0;
        }
        cur.push(i);
        cur_bytes += s;
    }
    if !cur.is_empty() {
        out.push_back(cur);
    }
    (out, big)
}

fn run_core(job: &BackupJob, record: &mut BackupRecord, ctx: &RunCtx, staging: Option<&Path>) -> Res<()> {
    let warnings = Warnings::new(&ctx.progress);
    let password = password_for(job)?;
    let roots = roots_for(job, staging, &warnings, ctx)?;
    if roots.is_empty() {
        bail!("None of the items to back up could be found.");
    }

    let dest_base = full_path(&job.destination);
    let mut extra: Vec<String> = job.exclude.clone();
    if job.kind == JobKind::GameSaves {
        extra.extend(presets::GAME_SAVE_EXCLUSIONS.iter().map(|s| s.to_string()));
    }
    let mut exclusions = Vec::new();
    for r in &roots {
        let mut ex = Exclusions::new(extra.iter(), false);
        if !r.is_file {
            match relative_if_inside(&r.path, &dest_base) {
                Some(rel) if rel.is_empty() => bail!("The destination can't be the same folder as '{}'.", r.path),
                Some(rel) => ex.add_relative_folder(&rel),
                None => {}
            }
        }
        exclusions.push(ex);
    }

    let (job_dir, safe) = prepare_job_folder(job)?;
    record.roots = roots
        .iter()
        .map(|r| RootMap { prefix: r.prefix.clone(), path: r.restore_as.clone().unwrap_or_else(|| r.path.clone()), is_file: r.is_file })
        .collect();
    record.source = match job.kind {
        JobKind::Drivers => "Installed drivers".into(),
        JobKind::Settings => {
            let mut parts = vec![];
            if roots.iter().any(|r| r.restore_as.as_deref() == Some(presets::WIFI_MARKER)) {
                parts.push("Wi-Fi profiles");
            }
            if roots.iter().any(|r| r.restore_as.is_none()) {
                parts.push("browser bookmarks");
            }
            parts.join(" and ")
        }
        _ if roots.len() == 1 => roots[0].path.clone(),
        _ => {
            let first: Vec<&str> = roots.iter().take(3).map(|r| r.path.as_str()).collect();
            let more = if roots.len() > 3 { format!(" and {} more", roots.len() - 3) } else { String::new() };
            format!("{}{more}", first.join(", "))
        }
    };

    // Staged exports are fresh copies, so they don't need a snapshot.
    let use_snapshot = !matches!(job.kind, JobKind::Drivers | JobKind::Settings) && (job.use_snapshot || job.kind == JobKind::Outlook);
    let mut snaps = SnapshotSet::new(use_snapshot, &warnings);
    ctx.progress.phase(if use_snapshot { "Creating snapshot" } else { "Preparing" });
    let read_roots: Vec<String> = roots.iter().map(|r| snaps.map(&r.path)).collect();

    // Pass 1: find every file.
    ctx.progress.phase("Scanning files");
    let mut found = Vec::new();
    let mut empty = Vec::new();
    let mut cloud = 0i64;
    for (i, r) in roots.iter().enumerate() {
        walk(r, &read_roots[i], &exclusions[i], Some(&warnings), ctx, &mut cloud, &mut found, &mut empty)?;
    }
    let total_bytes: i64 = found.iter().map(|f| f.size).sum();
    crate::log::info(&format!("Scan for '{}': {} files, {}", job.name, found.len(), fmt_bytes(total_bytes)));

    // Full or incremental?
    let cache = load_cache(&job.id);
    let wants_incremental = (job.incremental && job.kind.can_be_incremental()) || ctx.resume;
    let mut incremental = false;
    if let (true, false, Some(c)) = (wants_incremental, ctx.force_full, cache.as_ref()) {
        let same_dir = c.dir.eq_ignore_ascii_case(&job_dir.to_string_lossy());
        let chain_ok = c.files.values().map(|v| v.2.as_str()).collect::<HashSet<_>>().iter().all(|z| job_dir.join(z).exists());
        let due_full = job.full_every > 0 && c.incrementals >= job.full_every && !ctx.resume;
        incremental = same_dir && chain_ok && c.encrypted == password.is_some() && !due_full && !c.files.is_empty();
        if !incremental && same_dir && !chain_ok {
            warnings.add("An earlier backup this task builds on is missing, so a full backup was made instead.");
        }
    }

    let mut to_write = Vec::new();
    let mut unchanged = Vec::new();
    for (i, f) in found.iter().enumerate() {
        let prev = if incremental { cache.as_ref().and_then(|c| c.files.get(&f.entry.to_lowercase())) } else { None };
        match prev {
            Some((s, m, z)) if *s == f.size && *m == f.mtime => unchanged.push((i, z.clone())),
            _ => to_write.push(i),
        }
    }
    let write_bytes: i64 = to_write.iter().map(|&i| found[i].size).sum();
    let write_files = to_write.len() as i64;
    record.backup_type = if incremental { "Incremental".into() } else { "Full".into() };
    record.encrypted = password.is_some();
    ctx.progress.update(|p| {
        p.files_total = write_files;
        p.bytes_total = write_bytes;
        p.current_item.clear();
    });

    if is_fat32_path(&dest_base) && write_bytes > 3 * 1024 * 1024 * 1024 {
        warnings.add("The destination drive is FAT32, which can't store files of 4 GB or more. If the zip grows past that the backup will fail; use an NTFS or exFAT drive.");
    }
    if let Some(space) = crate::win::drive_space(&dest_base) {
        if space.free < write_bytes / 3 {
            warnings.add(&format!(
                "Only {} free on {} for {} of data; the backup may run out of space.",
                fmt_bytes(space.free),
                path_root(&dest_base),
                fmt_bytes(write_bytes)
            ));
        }
    }

    // Pass 2: write the zip.
    let stamp = record.started.format("%Y-%m-%d_%H-%M-%S").to_string();
    let final_name = format!("{safe}_{stamp}.zip");
    let final_path = job_dir.join(&final_name);
    let partial_path = PathBuf::from(format!("{}{}", final_path.display(), PARTIAL_SUFFIX));
    let temp_base = PathBuf::from(format!("{}.vlpart", final_path.display()));
    record.output = final_path.to_string_lossy().to_string();
    ctx.progress.update(|p| {
        p.phase = if incremental { "Saving changes".into() } else { "Compressing".into() };
        p.transfer_started = Some(Local::now());
        p.percent = 0.0;
    });

    let threads = ctx.threads.max(1);
    let (batches, mut big_files) = make_batches(&found, &to_write);
    let shared = Arc::new(Shared {
        queue: Mutex::new(batches),
        files: found,
        bytes_done: AtomicI64::new(0),
        files_done: AtomicI64::new(0),
        abort: AtomicBool::new(false),
        current: Mutex::new(String::new()),
    });

    let outcome: Res<(Vec<usize>, i64)> = (|| {
        let file = File::create(&partial_path)?;
        let mut zip = ZipWriter::new(BufWriter::with_capacity(BUFFER, file));
        // Bounded, so finished batches never pile up in memory while a big file is being written.
        let (tx, rx) = mpsc::sync_channel::<Res<Batch>>(threads * 2);
        let background = job.low_priority || ctx.throttle.is_gentle();
        let mut handles = Vec::new();
        for n in 0..threads {
            let (shared, tx, pw, tb, c, w) = (shared.clone(), tx.clone(), password.clone(), temp_base.clone(), ctx.clone(), warnings.clone());
            let mode = job.compression;
            handles.push(std::thread::spawn(move || worker(shared, tx, mode, pw, tb, c, w, background, n)));
        }
        drop(tx);

        // Progress is reported by its own small thread, so it keeps moving while a big file is
        // being written.
        let progress_done = Arc::new(AtomicBool::new(false));
        let progress_thread = {
            let (shared, done, c) = (shared.clone(), progress_done.clone(), ctx.clone());
            std::thread::spawn(move || {
                while !done.load(Ordering::Relaxed) {
                    let (b, f) = (shared.bytes_done.load(Ordering::Relaxed), shared.files_done.load(Ordering::Relaxed));
                    let item = shared.current.lock().unwrap().clone();
                    c.progress.update(|p| {
                        p.bytes_done = b;
                        p.files_done = f;
                        p.current_item = item;
                        p.percent = if write_bytes > 0 {
                            (b as f64 * 100.0 / write_bytes as f64).min(100.0)
                        } else if write_files > 0 {
                            (f as f64 * 100.0 / write_files as f64).min(100.0)
                        } else {
                            100.0
                        };
                        p.paused = c.cancel.is_paused();
                    });
                    std::thread::sleep(Duration::from_millis(250));
                }
            })
        };
        let mut written: Vec<usize> = Vec::with_capacity(to_write.len());
        let mut failure: Option<Error> = None;
        let mut main_buf = vec![0u8; BUFFER];
        let main_password = password.clone();
        loop {
            // While the threads compress small files, this thread writes the big ones straight
            // into the backup (before, they went through a temporary zip and were written twice).
            if failure.is_none() && !shared.abort.load(Ordering::Relaxed) && ctx.cancel.reason() != StopReason::SaveAndStop {
                match rx.try_recv() {
                    Ok(Ok(batch)) => {
                        // A batch is ready: add it first, so the threads never wait on us for long.
                        if let Err(e) = merge_batch(&mut zip, batch, &mut written) {
                            failure = Some(e);
                            shared.abort.store(true, Ordering::SeqCst);
                        }
                        continue;
                    }
                    Ok(Err(e)) => {
                        failure = Some(e);
                        shared.abort.store(true, Ordering::SeqCst);
                        continue;
                    }
                    Err(_) => {}
                }
                if let Some(i) = big_files.pop_front() {
                    let r = add_file(&mut zip, &shared.files[i], job.compression, main_password.as_deref(), &mut main_buf, &shared, ctx, &warnings);
                    match r {
                        Ok(true) => written.push(i),
                        Ok(false) => {}
                        Err(e) => {
                            failure = Some(e);
                            shared.abort.store(true, Ordering::SeqCst);
                        }
                    }
                    shared.files_done.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
            }
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(Ok(batch)) => {
                    let merge = merge_batch(&mut zip, batch, &mut written);
                    if let Err(e) = merge {
                        failure = Some(e);
                        shared.abort.store(true, Ordering::SeqCst);
                    }
                }
                Ok(Err(e)) => {
                    if failure.is_none() {
                        failure = Some(e);
                    }
                    shared.abort.store(true, Ordering::SeqCst);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        for h in handles {
            let _ = h.join();
        }
        progress_done.store(true, Ordering::SeqCst);
        let _ = progress_thread.join();
        // Clean any temporary batch files left by a failure.
        for n in 0..threads {
            for k in 1..1000 {
                let p = PathBuf::from(format!("{}{}-{}", temp_base.display(), n, k));
                if !p.exists() {
                    break;
                }
                try_delete(&p);
            }
        }
        if let Some(e) = failure {
            return Err(e);
        }
        if ctx.cancel.reason() == StopReason::Cancel {
            return Err(Error::cancelled());
        }

        // The index: everything this backup point contains, and where.
        ctx.progress.update(|p| {
            p.phase = "Finishing".into();
            p.percent = 100.0;
        });
        let stopped_early = ctx.cancel.reason() == StopReason::SaveAndStop;
        let mut index = Index {
            version: 1,
            kind: record.backup_type.clone(),
            complete: !stopped_early,
            files: Vec::with_capacity(written.len() + unchanged.len()),
            folders: empty.clone(),
        };
        let mut refs: Vec<String> = Vec::new();
        let mut written_bytes = 0i64;
        for &i in &written {
            let f = &shared.files[i];
            written_bytes += f.size;
            index.files.push(IndexFile { p: f.entry.clone(), s: f.size, m: f.mtime, z: String::new() });
        }
        for (i, z) in &unchanged {
            let f = &shared.files[*i];
            if !refs.iter().any(|r| r.eq_ignore_ascii_case(z)) {
                refs.push(z.clone());
            }
            index.files.push(IndexFile { p: f.entry.clone(), s: f.size, m: f.mtime, z: z.clone() });
        }
        for d in &empty {
            let opts = SimpleFileOptions::default();
            zip.add_directory(format!("{d}/"), opts)?;
        }
        let meta_opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let json = serde_json::to_vec(&index)?;
        match &password {
            Some(pw) => zip.start_file(crate::util::INDEX_ENTRY, meta_opts.with_aes_encryption(AesMode::Aes256, pw))?,
            None => zip.start_file(crate::util::INDEX_ENTRY, meta_opts)?,
        }
        zip.write_all(&json)?;
        let manifest = serde_json::json!({
            "app": APP_NAME,
            "version": VERSION,
            "jobId": job.id,
            "jobName": job.name,
            "jobKind": format!("{:?}", job.kind),
            "type": record.backup_type,
            "complete": !stopped_early,
            "roots": record.roots,
            "started": record.started.to_rfc3339(),
            "machine": machine_name(),
            "files": index.files.len(),
            "bytes": index.files.iter().map(|f| f.s).sum::<i64>(),
            "fromSnapshot": snaps.count() > 0,
        });
        match &password {
            Some(pw) => zip.start_file(crate::util::MANIFEST_ENTRY, meta_opts.with_aes_encryption(AesMode::Aes256, pw))?,
            None => zip.start_file(crate::util::MANIFEST_ENTRY, meta_opts)?,
        }
        zip.write_all(&serde_json::to_vec_pretty(&manifest)?)?;
        // Clean-up reads this to see which older zips are still needed, so it has to be saved.
        zip.set_comment(archive::make_comment(&record.backup_type, &refs))
            .map_err(|e| Error::msg(format!("This backup builds on too many older ones ({e}). Run a full backup to start again.")))?;
        let mut inner = zip.finish()?;
        inner.flush()?;
        drop(inner);
        std::fs::rename(&partial_path, &final_path)?;

        // Remember what's saved for the next incremental run.
        let mut files = HashMap::with_capacity(index.files.len());
        for f in &index.files {
            files.insert(f.p.to_lowercase(), (f.s, f.m, if f.z.is_empty() { final_name.clone() } else { f.z.clone() }));
        }
        let prev_count = cache.as_ref().map(|c| c.incrementals).unwrap_or(0);
        save_cache(
            &job.id,
            &Cache {
                dir: job_dir.to_string_lossy().to_string(),
                encrypted: password.is_some(),
                incrementals: if incremental { prev_count + 1 } else { 0 },
                files,
            },
        );
        Ok((written, written_bytes))
    })();

    let (written, written_bytes) = match outcome {
        Ok(v) => v,
        Err(e) => {
            try_delete(&partial_path);
            record.output.clear();
            return Err(e);
        }
    };

    if cloud > 0 {
        warnings.add(&format!(
            "{} cloud-only file(s) (for example OneDrive 'online-only') were skipped because they aren't stored on this PC.",
            group(cloud)
        ));
    }
    let total_in_point = written.len() + unchanged.len();
    record.file_count = written.len() as i64;
    record.source_bytes = written_bytes;
    record.output_bytes = std::fs::metadata(&final_path).map(|m| m.len() as i64).unwrap_or(0);
    record.warnings = warnings.count();
    let mut msg = if incremental {
        format!(
            "Incremental: {} changed file(s), {} → {} zip ({} files in this backup point)",
            group(written.len() as i64),
            fmt_bytes(written_bytes),
            fmt_bytes(record.output_bytes),
            group(total_in_point as i64)
        )
    } else {
        format!("{} files, {} → {} zip", group(written.len() as i64), fmt_bytes(written_bytes), fmt_bytes(record.output_bytes))
    };
    if record.warnings > 0 {
        msg.push_str(&format!(", {} warning(s) (see log)", group(record.warnings as i64)));
    }
    if snaps.count() > 0 {
        msg.push_str(", from snapshot");
    }
    if password.is_some() {
        msg.push_str(", encrypted");
    }
    if ctx.cancel.reason() == StopReason::SaveAndStop {
        record.status = RunStatus::Partial;
        msg = format!(
            "Stopped part-way: {} of {} file(s) saved. The rest is saved the next time this task runs. {msg}",
            group(written.len() as i64),
            group(write_files)
        );
    } else {
        record.status = if record.warnings > 0 { RunStatus::CompletedWithWarnings } else { RunStatus::Succeeded };
    }
    record.message = msg;
    drop(snaps);
    Ok(())
}

fn is_fat32_path(p: &str) -> bool {
    !is_unc(p) && crate::win::is_fat32(p)
}

/// Makes `destination\task name` and clears leftovers from runs that never finished.
pub fn prepare_job_folder(job: &BackupJob) -> Res<(PathBuf, String)> {
    let base = full_path(&job.destination);
    let root = path_root(&base);
    if root.is_empty() || !Path::new(&root).exists() {
        bail!("The destination '{}' isn't available.", if root.is_empty() { &base } else { &root });
    }
    let safe = safe_file_name(&job.name);
    let dir = Path::new(&base).join(&safe);
    std::fs::create_dir_all(&dir)?;
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_lowercase();
        if name.ends_with(PARTIAL_SUFFIX) || name.contains(".zip.vlpart") {
            if e.path().is_dir() {
                let _ = std::fs::remove_dir_all(e.path());
            } else {
                try_delete(&e.path());
            }
        }
    }
    Ok((dir, safe))
}

/// Checks a zip backup. `full`: reads every file back (zip checks each file's CRC or AES code).
/// Otherwise a quick check: every entry's header is found where the zip's directory says, with
/// the right name and sizes — which catches a damaged or wrongly written zip in seconds.
pub fn verify(backup: &BackupRecord, record: &mut BackupRecord, password: Option<&str>, ctx: &RunCtx, full: bool) -> Res<()> {
    let path = Path::new(&backup.output);
    if !path.exists() {
        bail!("The backup file no longer exists.");
    }
    let mut zip = archive::open(path)?;
    let mut names = Vec::new();
    let mut total = 0i64;
    for i in 0..zip.len() {
        let f = zip.by_index_raw(i)?;
        if !f.is_dir() {
            names.push(f.name()?.to_string());
            total += f.size() as i64;
        }
    }
    if !full {
        ctx.progress.update(|p| {
            p.phase = "Checking the zip".into();
            p.files_total = names.len() as i64;
        });
        let mut bad = 0i64;
        let n = zip.len();
        for i in 0..n {
            ctx.cancel.check()?;
            // Opening an entry reads its local header from where the directory points.
            if zip.by_index_raw(i).is_err() {
                bad += 1;
            }
            if i % 2000 == 0 {
                let done = i as i64;
                ctx.progress.update(|p| {
                    p.files_done = done;
                    p.percent = done as f64 * 100.0 / n.max(1) as f64;
                });
            }
        }
        let view = archive::View::load(path, password);
        let missing = view.as_ref().map(|v| v.missing_zips()).unwrap_or_default();
        record.file_count = names.len() as i64;
        record.source_bytes = total;
        if bad > 0 {
            record.status = RunStatus::Failed;
            record.message = format!("{} of {} file(s) in the zip are damaged.", group(bad), group(n as i64));
        } else if !missing.is_empty() {
            record.status = RunStatus::Failed;
            record.message = format!("The zip is intact, but {} older backup(s) it builds on are missing.", missing.len());
        } else {
            record.status = RunStatus::Succeeded;
            record.message = format!("Zip structure is intact: {} files.", group(names.len() as i64));
        }
        return Ok(());
    }
    let mut meter = super::progress::Meter::new(&ctx.progress, total);
    let n_files = names.len() as i64;
    ctx.progress.update(|p| {
        p.phase = "Checking the zip".into();
        p.files_total = n_files;
        p.transfer_started = Some(Local::now());
    });
    let mut buf = vec![0u8; BUFFER];
    let mut bad = Vec::new();
    let mut files = 0i64;
    for name in &names {
        ctx.cancel.check()?;
        let r: Res<()> = (|| {
            let mut f = match password {
                Some(pw) => zip.by_name_decrypt(name, pw.as_bytes())?,
                None => zip.by_name(name)?,
            };
            loop {
                let n = f.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                meter.add(n as i64, name);
                ctx.throttle.consumed(n);
            }
            Ok(())
        })();
        if let Err(e) = r {
            if e.message.contains("password") || e.message.contains("encrypted") {
                return Err(e);
            }
            bad.push(name.clone());
        }
        files += 1;
        ctx.progress.update(|p| p.files_done = files);
    }
    // An incremental backup also needs the older zips it points at.
    let view = archive::View::load(path, password);
    let missing = view.as_ref().map(|v| v.missing_zips()).unwrap_or_default();

    record.file_count = files;
    record.source_bytes = total;
    if !bad.is_empty() {
        for b in bad.iter().take(50) {
            crate::log::warn(&format!("Damaged in {}: {b}", backup.output));
        }
        record.status = RunStatus::Failed;
        record.message = format!("{} of {} file(s) in the zip are damaged (listed in the log).", group(bad.len() as i64), group(files));
    } else if !missing.is_empty() {
        record.status = RunStatus::Failed;
        record.message = format!(
            "The zip is intact, but {} older backup(s) it builds on are missing: {}.",
            missing.len(),
            missing.iter().map(|m| m.file_name().unwrap_or_default().to_string_lossy().to_string()).collect::<Vec<_>>().join(", ")
        );
    } else {
        record.status = RunStatus::Succeeded;
        record.message = format!("Zip is intact: {} files, {} checked.", group(files), fmt_bytes(total));
    }
    Ok(())
}

/// Real backups made, checked and restored on the build machine. They guard against problems
/// like the one in 1.0.2, where zips over 4 GB were written with wrong file positions.
#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::engine::progress::{Cancel, Progress, Throttle};
    use crate::engine::restore;
    use crate::store::HistoryStore;
    use std::io::Read;

    fn ctx() -> RunCtx {
        RunCtx {
            progress: Progress::default(),
            cancel: Cancel::new(),
            throttle: Throttle::new(0, 0),
            threads: 4,
            history: Arc::new(HistoryStore::new()),
            force_full: false,
            resume: false,
        }
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fb-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Bytes that don't compress (so sizes are real) but are quick to make.
    fn noise(seed: u64, len: usize) -> Vec<u8> {
        let mut x = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    fn job(src: &Path, dest: &Path, name: &str) -> BackupJob {
        BackupJob {
            id: crate::util::new_id(),
            name: name.into(),
            kind: JobKind::Files,
            sources: vec![src.to_string_lossy().to_string()],
            destination: dest.to_string_lossy().to_string(),
            compression: CompressionMode::Balanced,
            use_snapshot: false,
            ..Default::default()
        }
    }

    fn backup(job: &BackupJob, c: &RunCtx) -> BackupRecord {
        let mut r = BackupRecord { id: crate::util::new_id(), job_id: job.id.clone(), job_name: job.name.clone(), job_kind: job.kind, kind: RunKind::Backup, ..Default::default() };
        run(job, &mut r, c).unwrap();
        assert!(Path::new(&r.output).exists(), "the zip was made");
        r
    }

    fn check(r: &BackupRecord, pw: Option<&str>, c: &RunCtx) {
        for full in [false, true] {
            let mut v = BackupRecord::default();
            verify(r, &mut v, pw, c, full).unwrap();
            assert_eq!(v.status, RunStatus::Succeeded, "check (full={full}) failed: {}", v.message);
        }
    }

    /// Every file under `a` is in `b` with the same content.
    fn same_tree(a: &Path, b: &Path) {
        for e in walkdir(a) {
            let rel = e.strip_prefix(a).unwrap();
            let other = b.join(rel);
            assert!(other.exists(), "{} was restored", rel.display());
            assert_eq!(std::fs::read(&e).unwrap(), std::fs::read(&other).unwrap(), "{} has the same content", rel.display());
        }
    }

    fn walkdir(p: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(p).unwrap().flatten() {
            let path = e.path();
            if path.is_dir() {
                out.extend(walkdir(&path));
            } else {
                out.push(path);
            }
        }
        out
    }

    fn restore_to(r: &BackupRecord, to: &Path, pw: Option<&str>, c: &RunCtx) {
        let req = RestoreRequest { backup_id: r.id.clone(), target_folder: Some(to.to_string_lossy().to_string()), overwrite: true, items: vec![], password: pw.map(|s| s.to_string()) };
        let mut rec = BackupRecord::default();
        restore::run(r, &req, &mut rec, pw, c).unwrap();
    }

    /// The restored copy of `src` (restores keep the source folder's name under the target).
    fn restored_root(to: &Path, src: &Path) -> PathBuf {
        let named = to.join(src.file_name().unwrap());
        if named.exists() {
            named
        } else {
            to.to_path_buf()
        }
    }

    fn make_source(src: &Path) {
        for i in 0..1500u64 {
            let d = src.join(format!("folder{}", i / 300));
            std::fs::create_dir_all(&d).unwrap();
            let len = 200 + (i as usize * 7919) % 60_000;
            let data = if i % 3 == 0 { vec![b'a'; len] } else { noise(i, len) };
            std::fs::write(d.join(format!("file{i}.{}", if i % 2 == 0 { "txt" } else { "jpg" })), data).unwrap();
        }
        // Two files bigger than a batch: written straight into the backup.
        std::fs::write(src.join("big1.bin"), noise(99, 60 << 20)).unwrap();
        std::fs::write(src.join("big2.log"), vec![b'x'; 70 << 20]).unwrap();
    }

    #[test]
    fn full_backup_checks_and_restores() {
        let (src, dest, out) = (temp("src1"), temp("dest1"), temp("out1"));
        make_source(&src);
        let c = ctx();
        let j = job(&src, &dest, "Full test");
        let r = backup(&j, &c);
        check(&r, None, &c);
        restore_to(&r, &out, None, &c);
        same_tree(&src, &restored_root(&out, &src));
    }

    #[test]
    fn incremental_saves_only_changes_and_restores_everything() {
        let (src, dest, out) = (temp("src2"), temp("dest2"), temp("out2"));
        make_source(&src);
        let c = ctx();
        let mut j = job(&src, &dest, "Incremental test");
        j.incremental = true;
        let first = backup(&j, &c);
        std::thread::sleep(Duration::from_secs(2));
        std::fs::write(src.join("folder0").join("file0.txt"), b"changed").unwrap();
        std::fs::write(src.join("new.txt"), b"new file").unwrap();
        let second = backup(&j, &c);
        assert!(second.output_bytes < first.output_bytes / 10, "the incremental zip only holds the changes");
        check(&second, None, &c);
        restore_to(&second, &out, None, &c);
        same_tree(&src, &restored_root(&out, &src));
    }

    #[test]
    fn encrypted_backup_needs_its_password() {
        let (src, dest, out) = (temp("src3"), temp("dest3"), temp("out3"));
        make_source(&src);
        let c = ctx();
        let mut j = job(&src, &dest, "Encrypted test");
        j.encrypt = true;
        j.zip_password_protected = Some(crate::secret::protect("correct horse battery").unwrap());
        let r = backup(&j, &c);
        check(&r, Some("correct horse battery"), &c);
        let mut zip = ZipArchive::new(File::open(&r.output).unwrap()).unwrap();
        let name = (0..zip.len()).map(|i| zip.by_index_raw(i).unwrap().name().unwrap().to_string()).find(|n| n.ends_with(".txt")).unwrap();
        assert!(zip.by_name(&name).map(|mut f| f.read(&mut [0u8; 8]).is_ok()).unwrap_or(false) == false, "can't be read without the password");
        restore_to(&r, &out, Some("correct horse battery"), &c);
        same_tree(&src, &restored_root(&out, &src));
    }

    /// Over 4 GB, with both big files and batches past the 4 GB mark (the 1.0.2 bug).
    /// Stored (.jpg) and zero-filled so it's quick to make.
    #[test]
    fn backup_over_4gb_is_intact() {
        if std::env::var("FB_BIG_TEST").is_err() {
            return;
        }
        let (src, dest) = (temp("src4"), temp("dest4"));
        let chunk = vec![0u8; 64 << 20];
        for i in 0..40 {
            std::fs::write(src.join(format!("big{i}.jpg")), &chunk).unwrap(); // 2.5 GB in big files
        }
        let small = vec![0u8; 1 << 20];
        for i in 0..2200 {
            let d = src.join(format!("s{}", i / 500));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join(format!("p{i}.jpg")), &small).unwrap(); // 2.2 GB in batches
        }
        let c = ctx();
        let r = backup(&job(&src, &dest, "Big test"), &c);
        assert!(r.output_bytes > 4_400_000_000, "the zip is over 4 GB");
        check(&r, None, &c);
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dest);
    }
}
