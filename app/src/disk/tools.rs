//! Wiping free space, securely deleting files, and Windows restore points.

use std::fs::{File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::Local;

use super::image::PassBuffer;
use crate::engine::progress::{Cancel, Meter, Warnings};
use crate::engine::RunCtx;
use crate::model::*;
use crate::util::*;

pub const FREE_SPACE_FOLDER: &str = "FlashBackupFreeSpace.tmp";
const FAT_MAX_FILE: i64 = 4 * 1024 * 1024 * 1024 - 1;
const FILL_FILE: i64 = 16 * 1024 * 1024 * 1024;
const FILES_PER_FOLDER: i64 = 5000;
const MAX_RECORD_FILES: i64 = 3_000_000;

fn is_disk_full(e: &std::io::Error) -> bool {
    matches!(e.raw_os_error(), Some(39) | Some(112))
}

/// Removes free-space fill folders left behind by a crash.
pub fn cleanup_leftovers() {
    for d in crate::win::ready_drives() {
        for name in [FREE_SPACE_FOLDER, "VaultlineFreeSpace.tmp"] {
            let dir = Path::new(&d).join(name);
            if dir.exists() {
                match std::fs::remove_dir_all(&dir) {
                    Ok(()) => crate::log::info(&format!("Removed a free-space wipe folder left behind on {d}.")),
                    Err(e) => crate::log::warn(&format!("Couldn't remove the leftover free-space wipe folder {}: {e}", dir.display())),
                }
            }
        }
    }
}

fn open_write_through(path: &Path, create_new: bool) -> std::io::Result<File> {
    let mut o = OpenOptions::new();
    o.write(true);
    if create_new {
        o.create_new(true);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.custom_flags(0x8000_0000); // FILE_FLAG_WRITE_THROUGH
    }
    o.open(path)
}

pub fn wipe_free_space(op: &OperationRequest, record: &mut BackupRecord, ctx: &RunCtx) -> Res<()> {
    let drive = op.drive.as_deref().map(str::trim).filter(|d| !d.is_empty()).ok_or_else(|| Error::msg("Choose a drive."))?;
    let root = with_slash(&path_root(&full_path(drive)));
    let (_, fs) = crate::win::volume_info(&root).ok_or_else(|| Error::msg(format!("Drive {root} isn't ready.")))?;
    if is_unc(&root) {
        bail!("Only drives in or plugged into this PC can have their free space wiped.");
    }
    let ntfs = fs.eq_ignore_ascii_case("NTFS");
    let max_file = if fs.to_uppercase().starts_with("FAT") && !fs.eq_ignore_ascii_case("exFAT") { FAT_MAX_FILE } else { FILL_FILE };
    let passes = op.method.passes(op.passes);
    let random_names = passes.last().map(|p| p.is_none()).unwrap_or(false);
    record.source = root.clone();
    record.output = root.clone();
    let warnings = Warnings::new(&ctx.progress);
    let dir = Path::new(&root).join(FREE_SPACE_FOLDER);
    let mut written = 0i64;
    let mut records = 0i64;
    let result: Res<()> = (|| {
        if dir.exists() {
            std::fs::remove_dir_all(&dir)?;
        }
        std::fs::create_dir_all(&dir)?;
        crate::win::set_attributes(&dir, crate::win::ATTR_HIDDEN | 0x2000 | 0x10); // hidden, not indexed, directory
        if ntfs {
            super::native::try_disable_compression(&dir.to_string_lossy());
        }
        let free = crate::win::drive_space(&root).map(|s| s.free).unwrap_or(0);
        crate::log::info(&format!("Free-space wipe of {root}: {} free, {}.", fmt_bytes(free), op.method.describe(op.passes)));
        let mut meter = Meter::new(&ctx.progress, free * passes.len() as i64);
        ctx.progress.start_transfer();
        let mut buf = PassBuffer::new(4 * 1024 * 1024);
        for (i, pass) in passes.iter().enumerate() {
            let phase = if passes.len() > 1 { format!("Overwriting free space (pass {} of {})", i + 1, passes.len()) } else { "Overwriting free space".into() };
            ctx.progress.phase(&phase);
            buf.set(pass);
            written += fill_space(&dir, max_file, &mut buf, &mut meter, &ctx.cancel)?;
            if i < passes.len() - 1 {
                ctx.progress.update(|p| p.current_item = "Removing this pass's fill files".into());
                for e in std::fs::read_dir(&dir)?.flatten() {
                    if e.file_name().to_string_lossy().starts_with("fill") {
                        let _ = std::fs::remove_file(e.path());
                    }
                }
            }
        }
        if ntfs {
            ctx.progress.update(|p| {
                p.phase = "Overwriting deleted file names".into();
                p.percent = -1.0;
                p.current_item.clear();
            });
            records = fill_file_records(&dir, random_names, ctx)?;
        }
        Ok(())
    })();
    ctx.progress.update(|p| {
        p.phase = "Removing the fill files".into();
        p.percent = -1.0;
        p.current_item.clear();
    });
    remove_folder(&dir, &warnings);
    result.map_err(|e| if e.cancelled { e } else { Error::msg(format!("Couldn't write to {root}: {e}")) })?;
    record.source_bytes = written;
    record.file_count = records;
    record.warnings = warnings.count();
    record.message = format!(
        "Overwrote the free space on {root} ({}, {} written){} Your files were not touched.",
        op.method.describe(op.passes),
        fmt_bytes(written),
        if ntfs { format!(" and {} unused file records.", group(records)) } else { ".".into() }
    );
    if record.warnings > 0 {
        record.status = RunStatus::CompletedWithWarnings;
    }
    Ok(())
}

fn fill_space(dir: &Path, max_file: i64, buf: &mut PassBuffer, meter: &mut Meter, cancel: &Cancel) -> Res<i64> {
    let mut total = 0;
    for index in 0.. {
        cancel.check()?;
        let path = dir.join(format!("fill{index:05}.bin"));
        let mut f = open_write_through(&path, true)?;
        let (bytes, full) = fill_file(&mut f, max_file, buf, meter, cancel, &path)?;
        total += bytes;
        if full || bytes == 0 {
            break;
        }
    }
    Ok(total)
}

fn fill_file(f: &mut File, max_file: i64, buf: &mut PassBuffer, meter: &mut Meter, cancel: &Cancel, path: &Path) -> Res<(i64, bool)> {
    let mut pos = 0i64;
    let name = path.file_name().unwrap().to_string_lossy().to_string();
    // Big writes first; when the drive is nearly full, smaller ones fill the last few clusters.
    for chunk in [buf.chunk() as i64, 256 * 1024, 16 * 1024, 4096, 512] {
        while pos < max_file {
            cancel.check()?;
            let n = chunk.min(max_file - pos) as usize;
            f.seek(SeekFrom::Start(pos as u64))?;
            match f.write_all(buf.get(pos, n)) {
                Ok(()) => {
                    pos += n as i64;
                    meter.add(n as i64, &name);
                }
                Err(e) if is_disk_full(&e) => {
                    pos = f.metadata().map(|m| m.len() as i64).unwrap_or(pos);
                    break;
                }
                Err(e) => return Err(e.into()),
            }
        }
        if pos >= max_file {
            return Ok((pos, false));
        }
    }
    let _ = f.sync_all();
    meter.report("");
    Ok((pos, true))
}

fn random_name(len: usize) -> String {
    use rand::Rng;
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut rng = rand::thread_rng();
    (0..len).map(|_| CHARS[rng.gen_range(0..CHARS.len())] as char).collect()
}

fn fill_file_records(dir: &Path, random: bool, ctx: &RunCtx) -> Res<i64> {
    let mut payload = vec![0u8; 640];
    let (mut created, mut failures) = (0i64, 0);
    let mut folder = PathBuf::new();
    while created < MAX_RECORD_FILES {
        ctx.cancel.check()?;
        if created % FILES_PER_FOLDER == 0 {
            folder = dir.join(format!("r{:04}", created / FILES_PER_FOLDER));
            if std::fs::create_dir_all(&folder).is_err() {
                break;
            }
        }
        // Long names use more of each record, overwriting more of what was there.
        let path = folder.join(random_name(60));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                if random {
                    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut payload);
                }
                if let Err(e) = f.write_all(&payload) {
                    if is_disk_full(&e) {
                        let _ = f.set_len(0);
                    }
                }
                created += 1;
                failures = 0;
            }
            Err(e) if is_disk_full(&e) => {
                failures += 1;
                if failures >= 3 {
                    break;
                }
            }
            Err(_) => break,
        }
        if created % 500 == 0 {
            let c = created;
            ctx.progress.update(|p| p.current_item = format!("{} file records overwritten", group(c)));
        }
    }
    Ok(created)
}

fn remove_folder(dir: &Path, warnings: &Warnings) {
    for attempt in 0..5 {
        if !dir.exists() {
            return;
        }
        match std::fs::remove_dir_all(dir) {
            Ok(()) => return,
            Err(e) => {
                if attempt == 4 {
                    warnings.add(&format!(
                        "Couldn't remove {}: {e}. Delete it yourself to get the space back (Flash Backup also tries again when it next starts).",
                        dir.display()
                    ));
                    return;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
}

// ------------------------------------------------------------------ secure delete

fn check_allowed(path: &str) -> Res<()> {
    let trimmed = path.trim_end_matches('\\');
    if path_root(path).trim_end_matches('\\').eq_ignore_ascii_case(trimmed) {
        bail!("{path} is a whole drive. Use Disk wipe or Wipe free space instead.");
    }
    let windows = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let blocked = [
        windows.clone(),
        std::env::var("ProgramFiles").unwrap_or_default(),
        std::env::var("ProgramFiles(x86)").unwrap_or_default(),
        std::env::var("ProgramData").unwrap_or_default(),
        data_dir().to_string_lossy().to_string(),
        exe_dir().to_string_lossy().to_string(),
    ];
    for b in blocked.iter().filter(|b| !b.is_empty()).map(|b| b.trim_end_matches('\\')) {
        if relative_if_inside(b, trimmed).is_some() || relative_if_inside(trimmed, b).is_some() {
            bail!("{path} can't be securely deleted: it is, or contains, a folder Windows or Flash Backup needs ({b}).");
        }
    }
    let users = format!("{}Users", path_root(&windows));
    let parent = Path::new(trimmed).parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    if trimmed.eq_ignore_ascii_case(&users) || parent.eq_ignore_ascii_case(&users) {
        bail!("{path} is a whole user profile. Choose the files or folders inside it instead.");
    }
    Ok(())
}

fn rename_randomly(path: &Path, is_folder: bool) -> PathBuf {
    let dir = path.parent().unwrap_or(Path::new("."));
    let len = path.file_name().map(|n| n.len()).unwrap_or(8).clamp(8, 200);
    let mut current = path.to_path_buf();
    for _ in 0..3 {
        let next = dir.join(random_name(len));
        let ok = if is_folder { std::fs::rename(&current, &next).is_ok() } else { std::fs::rename(&current, &next).is_ok() };
        if !ok {
            break;
        }
        current = next;
    }
    current
}

/// Overwrites a file with the passes, empties it, renames it randomly and deletes it.
pub fn shred_file(path: &Path, passes: &[Option<Vec<u8>>], buf: &mut PassBuffer, mut meter: Option<&mut Meter>, warnings: Option<&Warnings>, cancel: &Cancel) -> Res<bool> {
    let meta = std::fs::symlink_metadata(path)?;
    let attrs = crate::win::attributes(&meta);
    if attrs & crate::win::ATTR_REPARSE != 0 && !crate::win::is_cloud_only(attrs) {
        // A link: removing it doesn't touch what it points to.
        std::fs::remove_file(path)?;
        return Ok(true);
    }
    if crate::win::is_cloud_only(attrs) {
        if let Some(w) = warnings {
            w.add(&format!("Skipped {}: it's only stored online (OneDrive or similar). Delete it there.", path.display()));
        }
        return Ok(false);
    }
    if attrs & (0x800 | 0x4000 | 0x200) != 0 {
        if let Some(w) = warnings {
            w.add(&format!(
                "{} is compressed, encrypted or sparse, so Windows may have kept older copies of its data elsewhere on the disk. It was overwritten and deleted anyway.",
                path.display()
            ));
        }
    }
    if attrs & (crate::win::ATTR_READONLY | crate::win::ATTR_HIDDEN | crate::win::ATTR_SYSTEM) != 0 {
        crate::win::set_attributes(path, 0x80); // normal
    }
    let length = meta.len() as i64;
    // Also cover the unused end of the last cluster. Files under 4 KB may live inside the file
    // table itself, so they're overwritten at their own size to keep them there.
    let target = if length < 4096 { length } else { (length + 4095) / 4096 * 4096 };
    {
        let mut f = OpenOptions::new().write(true).open(path)?;
        for pass in passes {
            buf.set(pass);
            let mut pos = 0i64;
            while pos < target {
                cancel.check()?;
                let n = (buf.chunk() as i64).min(target - pos) as usize;
                f.seek(SeekFrom::Start(pos as u64))?;
                f.write_all(buf.get(pos, n))?;
                if let Some(m) = meter.as_deref_mut() {
                    m.add((n as i64).min((length - pos).max(0)), &path.file_name().unwrap_or_default().to_string_lossy());
                }
                pos += n as i64;
            }
            f.sync_all()?;
        }
        f.set_len(0)?;
        f.sync_all()?;
    }
    let renamed = rename_randomly(path, false);
    std::fs::remove_file(renamed)?;
    Ok(true)
}

pub fn shred(op: &OperationRequest, record: &mut BackupRecord, ctx: &RunCtx) -> Res<()> {
    let mut inputs: Vec<String> = Vec::new();
    for p in op.paths.iter().flatten().map(|p| p.trim()).filter(|p| !p.is_empty()) {
        let f = full_path(p);
        if !inputs.iter().any(|x| x.eq_ignore_ascii_case(&f)) {
            inputs.push(f);
        }
    }
    if inputs.is_empty() {
        bail!("Choose the files or folders to delete.");
    }
    for p in &inputs {
        check_allowed(p)?;
    }
    let passes = op.method.passes(op.passes);
    let warnings = Warnings::new(&ctx.progress);
    record.source = if inputs.len() == 1 { inputs[0].clone() } else { format!("{} items", inputs.len()) };
    record.output = record.source.clone();
    ctx.progress.phase("Finding files");
    let mut files: Vec<PathBuf> = Vec::new();
    let mut folders: Vec<PathBuf> = Vec::new();
    for path in &inputs {
        ctx.cancel.check()?;
        let p = Path::new(path);
        if p.is_file() {
            files.push(p.to_path_buf());
        } else if p.is_dir() {
            folders.push(p.to_path_buf());
            let mut stack = vec![p.to_path_buf()];
            while let Some(d) = stack.pop() {
                match std::fs::read_dir(&d) {
                    Ok(rd) => {
                        for e in rd.flatten() {
                            let ft = match e.file_type() {
                                Ok(t) => t,
                                Err(_) => continue,
                            };
                            if ft.is_dir() || (ft.is_symlink() && e.path().is_dir()) {
                                folders.push(e.path());
                                if !ft.is_symlink() {
                                    stack.push(e.path());
                                }
                            } else {
                                files.push(e.path());
                            }
                        }
                    }
                    Err(e) => warnings.add(&format!("Couldn't read {}: {}", d.display(), io_message(&e))),
                }
            }
        } else {
            warnings.add(&format!("{path} no longer exists."));
        }
    }
    let total: i64 = files.iter().map(|f| std::fs::metadata(f).map(|m| m.len() as i64).unwrap_or(0)).sum::<i64>() * passes.len() as i64;
    let mut meter = Meter::new(&ctx.progress, total.max(1));
    let mut buf = PassBuffer::new(1024 * 1024);
    let n = files.len() as i64;
    let phase = if passes.len() > 1 { format!("Overwriting files ({} passes each)", passes.len()) } else { "Overwriting files".into() };
    ctx.progress.update(|p| {
        p.phase = phase;
        p.files_total = n;
        p.transfer_started = Some(Local::now());
    });
    let (mut shredded, mut bytes) = (0i64, 0i64);
    for f in &files {
        ctx.cancel.check()?;
        let len = std::fs::metadata(f).map(|m| m.len() as i64).unwrap_or(0);
        match shred_file(f, &passes, &mut buf, Some(&mut meter), Some(&warnings), &ctx.cancel) {
            Ok(true) => {
                shredded += 1;
                bytes += len;
            }
            Ok(false) => {}
            Err(e) if e.cancelled => return Err(e),
            Err(e) => warnings.add(&format!("Couldn't securely delete {}: {e}", f.display())),
        }
        ctx.progress.update(|p| p.files_done = shredded);
    }
    ctx.progress.update(|p| {
        p.phase = "Removing folders".into();
        p.current_item.clear();
    });
    folders.sort_by_key(|f| std::cmp::Reverse(f.as_os_str().len()));
    for folder in &folders {
        let link = std::fs::symlink_metadata(folder).map(|m| m.file_type().is_symlink()).unwrap_or(false);
        let r = if link {
            std::fs::remove_dir(folder)
        } else if std::fs::read_dir(folder).map(|mut r| r.next().is_some()).unwrap_or(true) {
            continue; // something was left behind
        } else {
            std::fs::remove_dir(rename_randomly(folder, true))
        };
        if let Err(e) = r {
            warnings.add(&format!("Couldn't remove the folder {}: {}", folder.display(), io_message(&e)));
        }
    }
    record.file_count = shredded;
    record.source_bytes = bytes;
    record.warnings = warnings.count();
    record.message = format!(
        "Securely deleted {} of {} file(s), {} ({}).",
        group(shredded),
        group(files.len() as i64),
        fmt_bytes(bytes),
        op.method.describe(op.passes)
    );
    if record.warnings > 0 {
        record.status = RunStatus::CompletedWithWarnings;
    }
    Ok(())
}

// ------------------------------------------------------------------ restore points

pub fn restore_points() -> Res<Vec<RestorePointInfo>> {
    let list = crate::win::powershell_list(
        "@(Get-CimInstance -Namespace root/default -ClassName SystemRestore | ForEach-Object { [pscustomobject]@{ s=$_.SequenceNumber; d=$_.Description; t=$_.RestorePointType; c=([Management.ManagementDateTimeConverter]::ToDateTime($_.CreationTime)).ToString('s') } }) | ConvertTo-Json -Compress",
        Duration::from_secs(60),
    )
    .map_err(|e| Error::msg(format!("Couldn't read the restore points: {e}")))?;
    let mut out: Vec<RestorePointInfo> = list
        .iter()
        .map(|v| RestorePointInfo {
            sequence: v.get("s").and_then(|x| x.as_i64()).unwrap_or(0) as i32,
            description: v.get("d").and_then(|x| x.as_str()).unwrap_or("").to_string(),
            created: v.get("c").and_then(|x| x.as_str()).and_then(dt::parse),
            kind: match v.get("t").and_then(|x| x.as_i64()).unwrap_or(-1) {
                0 => "App installed",
                1 => "App removed",
                10 => "Driver installed",
                12 => "Settings changed",
                13 => "Cancelled change",
                _ => "Restore point",
            }
            .into(),
        })
        .collect();
    out.sort_by(|a, b| b.created.cmp(&a.created));
    Ok(out)
}

pub fn create_restore_point(description: &str) -> Res<String> {
    let mut d = description.trim().to_string();
    if d.is_empty() {
        d = "Flash Backup restore point".into();
    }
    if d.chars().count() > 200 {
        d = d.chars().take(200).collect();
    }
    let before = restore_points().map(|l| l.len()).unwrap_or(0);
    let out = crate::win::powershell(
        &format!(
            "$r = Invoke-CimMethod -Namespace root/default -ClassName SystemRestore -MethodName CreateRestorePoint -Arguments @{{Description={}; RestorePointType=[uint32]12; EventType=[uint32]100}}\n$r.ReturnValue",
            crate::win::ps_quote(&d)
        ),
        Duration::from_secs(600),
    )
    .map_err(|e| Error::msg(format!("Windows couldn't create the restore point: {e}")))?;
    let code: u32 = out.trim().lines().last().unwrap_or("1").trim().parse().unwrap_or(1);
    if code == 1058 {
        bail!("System Protection is off for the Windows drive. Turn it on in System Protection (button below), then try again.");
    }
    if code != 0 {
        bail!("Windows couldn't create the restore point (error {code}). Check that System Protection is on for the Windows drive.");
    }
    crate::log::info(&format!("Restore point requested: {d}"));
    Ok(if restore_points().map(|l| l.len()).unwrap_or(0) > before {
        format!("Restore point \"{d}\" created.")
    } else {
        "Windows didn't create a new restore point: by default it only allows one every 24 hours, and one was made recently.".into()
    })
}
