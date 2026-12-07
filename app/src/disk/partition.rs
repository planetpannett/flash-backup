//! Partition manager: create, delete, format, resize, letters, labels, check and repair (through
//! Windows' Storage commands, the same engine as Disk Management), plus moving partitions.

use std::fs::File;
use std::time::Duration;

use chrono::Local;

use super::native;
use super::{list_disks, resolve_disk, windows_letter};
use crate::engine::progress::Meter;
use crate::engine::RunCtx;
use crate::model::*;
use crate::util::*;
use crate::win::{powershell, ps_quote};

const FILE_SYSTEMS: [&str; 4] = ["NTFS", "exFAT", "FAT32", "ReFS"];
const MB: i64 = 1024 * 1024;

pub fn describe(a: &PartitionActionRequest) -> String {
    if a.description.trim().is_empty() {
        format!("{:?}", a.action)
    } else {
        a.description.clone()
    }
}

fn find_partition(disk: &DiskInfo, offset: i64) -> Res<PartitionInfo> {
    disk.partitions
        .iter()
        .find(|p| p.offset == offset)
        .cloned()
        .ok_or_else(|| Error::msg("That partition no longer exists. Refresh the partition list and try again."))
}

pub fn limits(a: &PartitionActionRequest) -> Res<PartitionLimits> {
    let disk = resolve_disk(Some(&a.disk_id), a.disk_number)?;
    let part = find_partition(&disk, a.offset)?;
    let out = powershell(
        &format!("$s = Get-PartitionSupportedSize -DiskNumber {} -PartitionNumber {}; \"$($s.SizeMin) $($s.SizeMax)\"", disk.number, part.partition_number),
        Duration::from_secs(180),
    )
    .map_err(|e| Error::msg(format!("Windows couldn't work out the size limits: {e}")))?;
    let nums: Vec<i64> = out.split_whitespace().filter_map(|x| x.parse().ok()).collect();
    if nums.len() < 2 {
        bail!("Windows didn't report the size limits.");
    }
    Ok(PartitionLimits { min: nums[0], max: nums[1] })
}

fn needs_partition(a: PartitionAction) -> bool {
    !matches!(a, PartitionAction::Create | PartitionAction::InitializeDisk | PartitionAction::ConvertDisk | PartitionAction::OnlineDisk)
}

fn file_system(fs: &str) -> Option<&'static str> {
    FILE_SYSTEMS.iter().copied().find(|f| f.eq_ignore_ascii_case(fs))
}

fn guard(a: &PartitionActionRequest, disk: &DiskInfo, part: Option<&PartitionInfo>) -> Res<()> {
    let win = windows_letter();
    let is_windows = part.map(|p| p.is_boot || p.letter.eq_ignore_ascii_case(&win)).unwrap_or(false);
    let is_startup = part.map(|p| p.is_system || p.kind == "EFI system" || p.kind == "Microsoft reserved").unwrap_or(false);
    let holds_data = part
        .map(|p| !p.letter.is_empty() && data_dir().to_string_lossy().to_uppercase().starts_with(&format!("{}:", p.letter.to_uppercase())))
        .unwrap_or(false);
    match a.action {
        PartitionAction::Delete | PartitionAction::Format => {
            if is_windows {
                bail!("This partition holds the running Windows, so it can't be deleted or formatted.");
            }
            if is_startup {
                bail!("This is one of Windows' start-up partitions. Removing it would stop the PC from starting.");
            }
            if holds_data {
                bail!("Flash Backup's own settings are on this partition.");
            }
        }
        PartitionAction::MoveResize => {
            if is_windows {
                bail!("The Windows partition can't be moved while Windows is running. Use Resize to grow or shrink it instead.");
            }
            if is_startup {
                bail!("Windows' start-up partitions can't be moved.");
            }
            if holds_data {
                bail!("Flash Backup's own settings are on this partition, so it can't be moved while Flash Backup is using it.");
            }
        }
        PartitionAction::SetLetter | PartitionAction::RemoveLetter => {
            if is_windows {
                bail!("The Windows drive letter can't be changed.");
            }
            if holds_data {
                bail!("Flash Backup's own settings are on this drive, so its letter can't be changed while Flash Backup is using it.");
            }
            if a.action == PartitionAction::SetLetter && (a.letter.len() != 1 || !a.letter.chars().all(|c| c.is_ascii_alphabetic())) {
                bail!("Choose a drive letter.");
            }
        }
        PartitionAction::Repair => {
            if is_windows {
                bail!("The Windows drive can't be repaired while Windows is running. Use Check instead; Windows fixes problems it finds at the next restart.");
            }
        }
        PartitionAction::Resize => {
            if is_startup {
                bail!("Windows' start-up partitions can't be resized.");
            }
            if a.size <= 0 {
                bail!("Choose the new size.");
            }
        }
        PartitionAction::Create => {
            if disk.style == "Not initialised" {
                bail!("Initialise the disk first.");
            }
            if a.size < 16 * MB {
                bail!("The new partition must be at least 16 MB.");
            }
            let Some(fs) = file_system(&a.file_system) else { bail!("Choose a file system.") };
            if fs == "FAT32" && a.size > 32 * 1024 * MB {
                bail!("Windows can only format FAT32 up to 32 GB. Use exFAT for larger USB drives.");
            }
        }
        PartitionAction::InitializeDisk => {
            if disk.style != "Not initialised" {
                bail!("That disk is already initialised.");
            }
        }
        PartitionAction::ConvertDisk => {
            if disk.is_boot || disk.is_system {
                bail!("The Windows disk can't be converted here.");
            }
            if !disk.partitions.is_empty() {
                bail!("Only an empty disk can be converted. Delete its partitions first (back them up if you need them).");
            }
        }
        _ => {}
    }
    if a.action == PartitionAction::Format {
        let Some(fs) = file_system(&a.file_system) else { bail!("Choose a file system.") };
        if fs == "FAT32" && part.map(|p| p.size).unwrap_or(0) > 32 * 1024 * MB {
            bail!("Windows can only format FAT32 up to 32 GB. Use exFAT for larger drives.");
        }
    }
    if disk.is_read_only && !matches!(a.action, PartitionAction::OnlineDisk | PartitionAction::Check) {
        bail!("{} is read-only.", disk.title());
    }
    Ok(())
}

fn style(s: &str) -> &'static str {
    if s.eq_ignore_ascii_case("MBR") {
        "MBR"
    } else {
        "GPT"
    }
}

fn script_for(a: &PartitionActionRequest, disk: &DiskInfo, part: Option<&PartitionInfo>) -> Res<String> {
    let n = disk.number;
    let p = part.map(|p| p.partition_number).unwrap_or(0);
    let label = ps_quote(a.label.trim());
    let fs = file_system(&a.file_system).unwrap_or("NTFS");
    let get = format!("Get-Partition -DiskNumber {n} -PartitionNumber {p}");
    Ok(match a.action {
        PartitionAction::Create => {
            let offset = (a.offset + MB - 1) / MB * MB;
            // Keep the end where it was asked for, so aligning the start never runs past the free space.
            let size = a.size.min(a.offset + a.size - offset) / MB * MB;
            let letter = match a.letter.chars().next() {
                Some(c) if a.letter.len() == 1 && c.is_ascii_alphabetic() => format!("-DriveLetter {}", c.to_ascii_uppercase()),
                _ => "-AssignDriveLetter".into(),
            };
            format!(
                "$p = New-Partition -DiskNumber {n} -Offset {offset} -Size {size} {letter}\nStart-Sleep -Seconds 2\n$p | Format-Volume -FileSystem {fs} -NewFileSystemLabel {label} -Confirm:$false -Force | Out-Null"
            )
        }
        PartitionAction::Delete => format!("Remove-Partition -DiskNumber {n} -PartitionNumber {p} -Confirm:$false"),
        PartitionAction::Format => format!("{get} | Format-Volume -FileSystem {fs} -NewFileSystemLabel {label} -Confirm:$false -Force | Out-Null"),
        PartitionAction::Resize => format!("Resize-Partition -DiskNumber {n} -PartitionNumber {p} -Size {}", a.size),
        PartitionAction::SetLetter => format!("Set-Partition -DiskNumber {n} -PartitionNumber {p} -NewDriveLetter {}", a.letter.to_uppercase()),
        PartitionAction::RemoveLetter => {
            let l = part.map(|p| p.letter.clone()).unwrap_or_default();
            if l.is_empty() {
                bail!("That partition has no drive letter.");
            }
            format!("Remove-PartitionAccessPath -DiskNumber {n} -PartitionNumber {p} -AccessPath '{l}:\\'")
        }
        PartitionAction::SetLabel => format!("{get} | Get-Volume | Set-Volume -NewFileSystemLabel {label}"),
        PartitionAction::Check => format!("$r = {get} | Get-Volume | Repair-Volume -Scan\n\"$r\""),
        PartitionAction::Repair => format!("$r = {get} | Get-Volume | Repair-Volume -OfflineScanAndFix\n\"$r\""),
        PartitionAction::InitializeDisk => format!("Initialize-Disk -Number {n} -PartitionStyle {}", style(&a.style)),
        PartitionAction::ConvertDisk => format!("Set-Disk -Number {n} -PartitionStyle {}", style(&a.style)),
        PartitionAction::OnlineDisk => format!("Set-Disk -Number {n} -IsOffline $false\nSet-Disk -Number {n} -IsReadOnly $false"),
        PartitionAction::MoveResize => bail!("Unknown partition action."),
    })
}

fn explain(a: &PartitionActionRequest, e: &str) -> String {
    let l = e.to_lowercase();
    if a.action == PartitionAction::Resize && l.contains("not enough") {
        return "There isn't enough free space next to the partition. A partition can only grow into unallocated space directly after it.".into();
    }
    if a.action == PartitionAction::Resize && l.contains("size") {
        return format!("Windows couldn't resize the partition: {e} (Windows can only shrink NTFS down to where its last unmovable file sits.)");
    }
    format!("Windows couldn't do that: {e}")
}

pub fn run(op: &OperationRequest, record: &mut BackupRecord, ctx: &RunCtx) -> Res<()> {
    let a = op.manage.as_ref().ok_or_else(|| Error::msg("No partition action was given."))?;
    let disk = resolve_disk(Some(&a.disk_id), a.disk_number)?;
    let part = if needs_partition(a.action) { Some(find_partition(&disk, a.offset)?) } else { None };
    guard(a, &disk, part.as_ref())?;
    record.source = part.as_ref().map(|p| format!("{} on {}", p.title(), disk.title())).unwrap_or_else(|| disk.title());
    record.output = record.source.clone();
    let (phase, item) = (describe(a), record.source.clone());
    ctx.progress.update(|p| {
        p.phase = phase;
        p.current_item = item;
        p.percent = -1.0;
        p.transfer_started = Some(Local::now());
    });
    if a.action == PartitionAction::MoveResize {
        move_resize(a, &disk, part.as_ref().unwrap(), record, ctx)?;
        record.status = RunStatus::Succeeded;
        return Ok(());
    }
    let timeout = match a.action {
        PartitionAction::Check | PartitionAction::Repair => Duration::from_secs(12 * 3600),
        PartitionAction::Resize | PartitionAction::Format | PartitionAction::Create => Duration::from_secs(4 * 3600),
        _ => Duration::from_secs(600),
    };
    crate::log::info(&format!("Partition manager: {} ({})", describe(a), record.source));
    let out = powershell(&script_for(a, &disk, part.as_ref())?, timeout).map_err(|e| Error::msg(explain(a, &e.message)))?;
    let r = out.trim();
    record.status = RunStatus::Succeeded;
    record.message = match a.action {
        PartitionAction::Check => {
            if r.contains("NoErrorsFound") {
                "No errors found.".into()
            } else if r.contains("SpotFixNeeded") {
                "Problems were found. Use Repair (or restart, for the Windows drive) to fix them.".into()
            } else if r.contains("ScanNeeded") {
                "Windows needs to run a full scan. Use Repair to scan and fix it.".into()
            } else {
                format!("Check finished: {r}")
            }
        }
        PartitionAction::Repair => {
            if r.contains("NoErrorsFound") {
                "No errors found.".into()
            } else {
                format!("Repair finished: {r}")
            }
        }
        PartitionAction::Create => format!("Created a {} {} partition on {}.", fmt_bytes(a.size), file_system(&a.file_system).unwrap_or("NTFS"), disk.title()),
        PartitionAction::Resize => format!("{} is now {}.", part.as_ref().unwrap().title(), fmt_bytes(a.size)),
        _ => format!("{}: done.", describe(a)),
    };
    if a.action == PartitionAction::Check && !r.contains("NoErrorsFound") {
        record.status = RunStatus::CompletedWithWarnings;
    }
    Ok(())
}

// ------------------------------------------------------------------ moving

const CHUNK: i64 = 4 * MB;

fn move_resize(a: &PartitionActionRequest, disk: &DiskInfo, part: &PartitionInfo, record: &mut BackupRecord, ctx: &RunCtx) -> Res<()> {
    let (old_offset, old_size) = (part.offset, part.size);
    let new_offset = a.new_offset / MB * MB;
    let new_size = if (a.size - old_size).abs() < MB { old_size } else { a.size / MB * MB };
    if new_offset == old_offset && new_size == old_size {
        bail!("The new position and size are the same as now.");
    }
    if new_size < 16 * MB {
        bail!("The partition must be at least 16 MB.");
    }
    check_room(disk, old_offset, new_offset, new_size)?;
    let mut current = old_size;
    if new_size < old_size {
        ctx.progress.phase("Shrinking the file system");
        resize(disk.number, old_offset, new_size)?;
        current = new_size;
    }
    if new_offset != old_offset {
        let refreshed = list_disks()?.into_iter().find(|d| d.id == disk.id).ok_or_else(|| Error::msg("The disk disappeared."))?;
        let cur = refreshed
            .partitions
            .iter()
            .find(|p| p.offset == old_offset)
            .cloned()
            .ok_or_else(|| Error::msg("The partition couldn't be found after shrinking."))?;
        move_data(&refreshed, &cur, new_offset, cur.size, ctx)?;
        current = cur.size;
    }
    if new_size > current {
        ctx.progress.update(|p| {
            p.phase = "Extending the file system".into();
            p.percent = -1.0;
        });
        resize(disk.number, new_offset, new_size)?;
    }
    record.message = format!(
        "{}{}",
        if new_offset != old_offset { format!("Moved {} by {}", part.title(), fmt_bytes((new_offset - old_offset).abs())) } else { format!("Resized {}", part.title()) },
        if new_size != old_size { format!("; it's now {}.", fmt_bytes(new_size)) } else { ".".into() }
    );
    Ok(())
}

fn check_room(disk: &DiskInfo, old_offset: i64, new_offset: i64, new_size: i64) -> Res<()> {
    let dh = native::open(&native::physical_drive(disk.number), false)?;
    let layout = native::get_layout(&dh)?;
    let entry = layout
        .entries
        .iter()
        .find(|e| e.offset == old_offset && e.length > 0)
        .ok_or_else(|| Error::msg("The partition isn't in the disk's partition table."))?;
    if layout.style == 0 && layout.entries.iter().any(|c| c.is_container() && c.offset < old_offset && c.offset + c.length > old_offset) {
        bail!("Logical partitions inside an MBR extended partition can't be moved.");
    }
    if entry.is_container() {
        bail!("An MBR extended partition can't be moved.");
    }
    let mut start = if layout.style == 1 { layout.gpt_starting_usable_offset } else { MB };
    let mut end = if layout.style == 1 { layout.gpt_starting_usable_offset + layout.gpt_usable_length } else { native::get_length(&dh)? };
    for e in layout.entries.iter().filter(|e| e.length > 0 && e.offset != old_offset) {
        if e.offset + e.length <= old_offset {
            start = start.max(e.offset + e.length);
        } else if e.offset >= old_offset {
            end = end.min(e.offset);
        }
    }
    if new_offset < start || new_offset + new_size > end {
        bail!("There isn't room there. The partition can use from {} to {} on the disk.", fmt_bytes(start), fmt_bytes(end));
    }
    Ok(())
}

fn resize(disk: i32, offset: i64, size: i64) -> Res<()> {
    powershell(
        &format!(
            "$p = Get-Partition -DiskNumber {disk} | Where-Object {{ $_.Offset -eq {offset} }}\nif (-not $p) {{ throw 'The partition could not be found.' }}\nResize-Partition -DiskNumber {disk} -PartitionNumber $p.PartitionNumber -Size {size}"
        ),
        Duration::from_secs(4 * 3600),
    )
    .map_err(|e| Error::msg(format!("Windows couldn't resize the partition: {e} (NTFS can only shrink down to where its last unmovable file sits.)")))?;
    Ok(())
}

fn move_data(disk: &DiskInfo, part: &PartitionInfo, new_offset: i64, length: i64, ctx: &RunCtx) -> Res<()> {
    let old_offset = part.offset;
    let letter = part.letter.clone();
    ctx.progress.phase("Locking the partition");
    let mut _volume: Option<File> = None;
    let mut used: Option<Vec<bool>> = None;
    if let Some(vp) = &part.volume_path {
        let v = native::try_lock_volume(vp, 10)
            .ok_or_else(|| Error::msg(format!("{} is in use. Close any programs and windows using it (including File Explorer) and try again.", part.title())))?;
        if part.file_system.eq_ignore_ascii_case("NTFS") {
            used = super::image::used_map(&v, length, CHUNK).ok();
        }
        native::dismount(&v);
        _volume = Some(v);
    }
    crate::log::info(&format!(
        "Moving partition on disk {}: offset {old_offset} → {new_offset}, length {length}. If this is interrupted the partition will need restoring from a backup.",
        disk.number
    ));
    let dh = native::open(&native::physical_drive(disk.number), true)?;
    let chunks = (length + CHUNK - 1) / CHUNK;
    let need = |c: i64| used.as_ref().map(|u| u[c as usize]).unwrap_or(true);
    let total: i64 = (0..chunks).filter(|&c| need(c)).map(|c| CHUNK.min(length - c * CHUNK)).sum();
    let mut meter = Meter::new(&ctx.progress, total);
    ctx.progress.update(|p| {
        p.phase = "Moving data — don't switch off the PC".into();
        p.transfer_started = Some(Local::now());
        p.percent = 0.0;
        p.bytes_total = total;
        p.can_pause = false;
    });
    // Copy in the direction that never overwrites data that hasn't been copied yet. Cancelling
    // half-way would leave the partition broken, so the move always completes.
    let mut buf = vec![0u8; CHUNK as usize];
    let ascending = new_offset < old_offset;
    for i in 0..chunks {
        let c = if ascending { i } else { chunks - 1 - i };
        if !need(c) {
            continue;
        }
        let pos = c * CHUNK;
        let len = CHUNK.min(length - pos) as usize;
        let read = native::read_fully(&dh, &mut buf[..len], old_offset + pos, false)?;
        if read != len {
            bail!("The disk couldn't be read during the move. The partition is likely damaged; restore it from a backup.");
        }
        native::write_at(&dh, &buf[..len], new_offset + pos)?;
        meter.add(len as i64, &part.title());
    }
    ctx.progress.phase("Updating the partition table");
    let mut layout = native::get_layout(&dh)?;
    if let Some(e) = layout.entries.iter_mut().find(|e| e.offset == old_offset && e.length > 0) {
        e.offset = new_offset;
        if layout.style == 0 {
            e.hidden_sectors = (new_offset / disk.sector_size as i64) as u32;
        }
    }
    native::set_layout(&dh, &layout)?;
    native::update_properties(&dh);
    patch_boot_sector(&dh, new_offset, disk.sector_size);
    native::update_properties(&dh);
    drop(_volume);
    // MBR disks key drive letters by offset, so put the letter back if Windows changed it.
    if !letter.is_empty() {
        std::thread::sleep(Duration::from_secs(2));
        let _ = powershell(
            &format!(
                "$p = Get-Partition -DiskNumber {} | Where-Object {{ $_.Offset -eq {new_offset} }}\nif ($p -and [string]$p.DriveLetter -ne '{letter}') {{ try {{ $p | Set-Partition -NewDriveLetter {letter} }} catch {{ }} }}",
                disk.number
            ),
            Duration::from_secs(60),
        );
    }
    Ok(())
}

/// NTFS and FAT32 record where they start; update it after a move.
fn patch_boot_sector(dh: &File, offset: i64, sector_size: i32) {
    let mut sector = vec![0u8; sector_size.max(512) as usize];
    if native::read_fully(dh, &mut sector, offset, true).unwrap_or(0) != sector.len() {
        return;
    }
    let bps = u16::from_le_bytes([sector[0x0B], sector[0x0C]]) as i64;
    if !matches!(bps, 512 | 1024 | 2048 | 4096) {
        return;
    }
    let hidden = (offset / bps) as u32;
    let ntfs = &sector[3..11] == b"NTFS    ";
    let fat32 = &sector[0x52..0x5A] == b"FAT32   ";
    if !ntfs && !fat32 {
        return;
    }
    sector[0x1C..0x20].copy_from_slice(&hidden.to_le_bytes());
    if native::write_at(dh, &sector, offset).is_err() {
        return;
    }
    let backup = if ntfs {
        offset + i64::from_le_bytes(sector[0x28..0x30].try_into().unwrap()) * bps
    } else {
        offset + u16::from_le_bytes([sector[0x32], sector[0x33]]) as i64 * bps
    };
    if backup <= offset {
        return;
    }
    let mut copy = vec![0u8; sector.len()];
    if native::read_fully(dh, &mut copy, backup, true).unwrap_or(0) != copy.len() {
        return;
    }
    let same = if ntfs { &copy[3..11] == b"NTFS    " } else { &copy[0x52..0x5A] == b"FAT32   " };
    if !same {
        return;
    }
    copy[0x1C..0x20].copy_from_slice(&hidden.to_le_bytes());
    let _ = native::write_at(dh, &copy, backup);
}
