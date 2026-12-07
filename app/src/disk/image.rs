//! Disk and partition images (one .vhd per partition plus layout.json), restoring them, cloning
//! disks and partitions, wiping, and checking images.

use std::fs::File;
use std::path::{Path, PathBuf};

use chrono::Local;

use super::native::{self, DriveLayout, LayoutEntry};
use super::vhd::{self, VhdReader, VhdWriter, BLOCK};
use super::{disks_of_path, list_disks, resolve_disk, resolve_partition, windows_letter};
use crate::engine::progress::{Meter, Warnings};
use crate::engine::vss::ShadowCopy;
use crate::engine::RunCtx;
use crate::model::*;
use crate::util::*;

/// Where blocks of partition data come from.
trait ChunkSource {
    fn chunk_count(&self) -> i64;
    fn needed(&self, chunk: i64) -> bool;
    fn read(&mut self, chunk: i64, buf: &mut [u8]) -> Res<()>;
}

struct VhdSource {
    reader: VhdReader,
    sparse: bool,
}

impl ChunkSource for VhdSource {
    fn chunk_count(&self) -> i64 {
        self.reader.block_count() - 1
    }
    fn needed(&self, chunk: i64) -> bool {
        !self.sparse || self.reader.is_allocated(chunk + 1)
    }
    fn read(&mut self, chunk: i64, buf: &mut [u8]) -> Res<()> {
        self.reader.read_block(chunk + 1, buf)
    }
}

/// A partition on a disk, read through a snapshot when possible; only used space is copied for NTFS.
struct PartitionSource {
    disk: File,
    volume: Option<File>,
    _snapshot: Option<ShadowCopy>,
    used: Option<Vec<bool>>,
    offset: i64,
    length: i64,
}

impl PartitionSource {
    fn open(disk_number: i32, offset: i64, length: i64, info: Option<&PartitionInfo>, snapshot: bool, warnings: &Warnings) -> Res<PartitionSource> {
        let disk = native::open(&native::physical_drive(disk_number), false)?;
        let mut snap = None;
        let mut volume = None;
        let mut used = None;
        let ntfs = info.map(|i| i.volume_path.is_some() && i.file_system.eq_ignore_ascii_case("NTFS")).unwrap_or(false);
        if ntfs && snapshot {
            let i = info.unwrap();
            let r: Res<(ShadowCopy, File, Vec<bool>)> = (|| {
                let s = ShadowCopy::create(i.volume_path.as_deref().unwrap())?;
                let v = native::open(s.device(), false)?;
                native::allow_extended_io(&v);
                let u = used_map(&v, length, BLOCK as i64)?;
                Ok((s, v, u))
            })();
            match r {
                Ok((s, v, u)) => {
                    snap = Some(s);
                    volume = Some(v);
                    used = Some(u);
                }
                Err(e) => warnings.add(&format!("Couldn't snapshot {}, so it is copied directly instead: {e}", i.title())),
            }
        } else if ntfs {
            if let Ok(live) = native::open(info.unwrap().volume_path.as_deref().unwrap().trim_end_matches('\\'), false) {
                used = used_map(&live, length, BLOCK as i64).ok();
            }
        } else if let Some(i) = info.filter(|i| !i.letter.is_empty()) {
            warnings.add(&format!(
                "{} ({}) can't be snapshotted; it is copied while in use, so avoid changing files on it during the backup.",
                i.title(),
                if i.file_system.is_empty() { "unknown file system" } else { &i.file_system }
            ));
        }
        Ok(PartitionSource { disk, volume, _snapshot: snap, used, offset, length })
    }

    fn sparse(&self) -> bool {
        self.used.is_some()
    }

    fn needed_bytes(&self) -> i64 {
        (0..self.chunk_count()).filter(|&c| self.needed(c)).map(|c| (BLOCK as i64).min(self.length - c * BLOCK as i64)).sum()
    }
}

impl ChunkSource for PartitionSource {
    fn chunk_count(&self) -> i64 {
        (self.length + BLOCK as i64 - 1) / BLOCK as i64
    }
    fn needed(&self, chunk: i64) -> bool {
        self.used.as_ref().map(|u| (chunk as usize) < u.len() && u[chunk as usize]).unwrap_or(true)
    }
    fn read(&mut self, chunk: i64, buf: &mut [u8]) -> Res<()> {
        let pos = chunk * BLOCK as i64;
        let len = (BLOCK as i64).min(self.length - pos) as usize;
        if len < BLOCK {
            buf[len..BLOCK].fill(0);
        }
        if let Some(v) = &self.volume {
            let got = native::read_fully(v, &mut buf[..len], pos, true)?;
            if got == len {
                return Ok(());
            }
            // The very end of a volume may not be readable through the snapshot: take it from the disk.
            native::read_fully(&self.disk, &mut buf[got..len], self.offset + pos + got as i64, false)?;
            return Ok(());
        }
        let read = native::read_fully(&self.disk, &mut buf[..len], self.offset + pos, false)?;
        if read < len {
            bail!("The disk ended unexpectedly while reading.");
        }
        Ok(())
    }
}

/// Which `chunk`-sized pieces of an NTFS volume hold data.
pub fn used_map(volume: &File, length: i64, chunk: i64) -> Res<Vec<bool>> {
    let (cluster, total) = native::ntfs_info(volume)?;
    if cluster <= 0 {
        bail!("Unexpected cluster size.");
    }
    let chunks = ((length + chunk - 1) / chunk) as usize;
    let mut used = vec![false; chunks];
    native::read_volume_bitmap(volume, total, |start, bits, count| {
        let mut i = 0i64;
        while i < count {
            let byte = (i >> 3) as usize;
            if i & 7 == 0 && i + 8 <= count && bits[byte] == 0 {
                i += 8;
                continue;
            }
            if (bits[byte] >> (i & 7)) & 1 != 0 {
                let off = (start + i) * cluster;
                let (first, last) = (off / chunk, (off + cluster - 1) / chunk);
                for c in first..=last {
                    if (c as usize) < chunks {
                        used[c as usize] = true;
                    }
                }
            }
            i += 1;
        }
    })?;
    // Anything past the last cluster (such as NTFS's backup boot sector) is always copied.
    let from = (total * cluster / chunk) as usize;
    for u in used.iter_mut().skip(from) {
        *u = true;
    }
    if !used.is_empty() {
        used[0] = true;
    }
    Ok(used)
}

fn to_image_entry(e: &LayoutEntry) -> ImageEntry {
    ImageEntry {
        offset: e.offset,
        length: e.length,
        number: e.number,
        mbr_type: e.mbr_type as i32,
        boot: e.boot,
        hidden_sectors: e.hidden_sectors,
        gpt_type: native::guid_to_string(&e.gpt_type),
        gpt_id: native::guid_to_string(&e.gpt_id),
        gpt_attributes: e.gpt_attributes,
        gpt_name: e.gpt_name.clone(),
    }
}

fn to_layout_entry(e: &ImageEntry) -> LayoutEntry {
    LayoutEntry {
        offset: e.offset,
        length: e.length,
        number: e.number,
        mbr_type: e.mbr_type as u8,
        boot: e.boot,
        hidden_sectors: e.hidden_sectors,
        gpt_type: native::guid_from_string(&e.gpt_type),
        gpt_id: native::guid_from_string(&e.gpt_id),
        gpt_attributes: e.gpt_attributes,
        gpt_name: e.gpt_name.clone(),
    }
}

fn wrapper_type(style: i32, e: &LayoutEntry, info: Option<&PartitionInfo>) -> u8 {
    if style == 0 && e.mbr_type != 0 && !e.is_container() {
        return e.mbr_type;
    }
    let fs = info.map(|i| i.file_system.to_uppercase()).unwrap_or_default();
    if fs == "FAT32" {
        0x0C
    } else if fs.starts_with("FAT") {
        0x0E
    } else {
        0x07
    }
}

fn read_head(disk: &File, layout: &DriveLayout, sector: i32) -> Res<Vec<u8>> {
    let size = layout.first_data_offset().min(1024 * 1024);
    let size = (size / sector as i64 * sector as i64).max(sector as i64);
    let mut head = vec![0u8; size as usize];
    native::read_fully(disk, &mut head, 0, false)?;
    Ok(head)
}

pub fn load_layout(backup: &BackupRecord) -> Res<ImageLayout> {
    if !backup.job_kind.is_image() {
        bail!("That backup isn't a disk or partition image.");
    }
    let p = Path::new(&backup.output).join("layout.json");
    if !p.exists() {
        bail!("The image folder is missing or incomplete.");
    }
    load_json(&p).ok_or_else(|| Error::msg("The image description (layout.json) couldn't be read."))
}

// ===================================================================== backup

pub fn backup(job: &BackupJob, record: &mut BackupRecord, ctx: &RunCtx) -> Res<()> {
    let warnings = Warnings::new(&ctx.progress);
    let (disk, only_part) = if job.kind == JobKind::Disk {
        (resolve_disk(job.disk_id.as_deref(), job.disk_number)?, None)
    } else {
        let (d, p) = resolve_partition(job.partition.as_ref().ok_or_else(|| Error::msg("Choose a partition to back up."))?)?;
        (d, Some(p))
    };
    if disk.is_offline {
        bail!("Disk {} is offline. Bring it online in Disk Management first.", disk.number);
    }
    let dest = full_path(&job.destination);
    if job.kind == JobKind::Disk && disks_of_path(&dest).contains(&disk.number) {
        bail!("The backup can't be saved on Disk {} because that's the disk being backed up. Choose a folder on another drive.", disk.number);
    }
    if let Some(p) = only_part.as_ref().filter(|p| !p.letter.is_empty()) {
        if dest.to_uppercase().starts_with(&format!("{}:", p.letter)) {
            bail!("The backup can't be saved on {}: because that's the partition being backed up. Choose another drive.", p.letter);
        }
    }
    let (layout, head) = {
        let dh = native::open(&native::physical_drive(disk.number), false)?;
        let l = native::get_layout(&dh)?;
        let h = read_head(&dh, &l, disk.sector_size)?;
        (l, h)
    };
    let entries: Vec<LayoutEntry> = if job.kind == JobKind::Disk {
        layout.entries.iter().filter(|e| e.is_data()).cloned().collect()
    } else {
        let off = only_part.as_ref().unwrap().offset;
        layout.entries.iter().filter(|e| e.offset == off && e.length > 0).take(1).cloned().collect()
    };
    if entries.is_empty() {
        if job.kind == JobKind::Disk {
            bail!("Disk {} has no partitions to back up.", disk.number);
        }
        bail!("The partition couldn't be found in the disk's partition table.");
    }
    if !is_unc(&dest) && crate::win::is_fat32(&dest) {
        bail!("The destination drive is formatted as FAT32, which can't store files of 4 GB or more. Choose an NTFS or exFAT drive for image backups.");
    }
    let (job_dir, safe) = crate::engine::zipb::prepare_job_folder(job)?;
    let stamp = record.started.format("%Y-%m-%d_%H-%M-%S").to_string();
    let final_dir = job_dir.join(format!("{safe}_{stamp}"));
    let work_dir = PathBuf::from(format!("{}{}", final_dir.display(), PARTIAL_SUFFIX));
    std::fs::create_dir_all(&work_dir)?;
    native::try_disable_compression(&work_dir.to_string_lossy());
    record.source = if job.kind == JobKind::Disk {
        format!("{} ({})", disk.title(), fmt_bytes(disk.size))
    } else {
        format!("{} on Disk {}", only_part.as_ref().unwrap().title(), disk.number)
    };
    let mut image = ImageLayout {
        kind: if job.kind == JobKind::Disk { "Disk".into() } else { "Partition".into() },
        source_name: record.source.clone(),
        machine: machine_name(),
        created: record.started,
        disk_size: disk.size,
        sector_size: disk.sector_size,
        partition_style: layout.style,
        mbr_signature: layout.mbr_signature,
        gpt_disk_id: native::guid_to_string(&layout.gpt_disk_id),
        entries: layout.entries.iter().map(to_image_entry).collect(),
        ..Default::default()
    };

    let result: Res<()> = (|| {
        if job.kind == JobKind::Disk {
            image.head_file = Some("head.bin".into());
            std::fs::write(work_dir.join("head.bin"), &head)?;
        }
        ctx.progress.phase(if job.use_snapshot { "Creating snapshots" } else { "Preparing" });
        let mut opened: Vec<(LayoutEntry, Option<PartitionInfo>, PartitionSource)> = Vec::new();
        for e in &entries {
            ctx.cancel.check()?;
            if vhd::wrapped_size(e.length) > vhd::MAX_SIZE {
                bail!("Partitions larger than 2 TB can't be imaged yet.");
            }
            let info = disk.partitions.iter().find(|p| p.offset == e.offset).cloned();
            let src = PartitionSource::open(disk.number, e.offset, e.length, info.as_ref(), job.use_snapshot, &warnings)?;
            opened.push((e.clone(), info, src));
        }
        let total: i64 = opened.iter().map(|o| o.2.needed_bytes()).sum();
        let mut meter = Meter::new(&ctx.progress, total);
        let n = opened.len() as i64;
        ctx.progress.update(|p| {
            p.phase = "Imaging".into();
            p.bytes_total = total;
            p.files_total = n;
            p.transfer_started = Some(Local::now());
            p.percent = 0.0;
        });
        let mut buf = vec![0u8; BLOCK];
        for (k, (e, info, src)) in opened.iter_mut().enumerate() {
            let index = k as i32 + 1;
            let label = info.as_ref().map(|i| i.title()).unwrap_or_else(|| format!("Partition {}", e.number));
            let file = format!("partition{index}.vhd");
            let path = work_dir.join(&file);
            let mut writer = VhdWriter::create(&path, vhd::wrapped_size(e.length))?;
            buf.fill(0);
            buf[..512].copy_from_slice(&vhd::wrapper_mbr(e.length, wrapper_type(layout.style, e, info.as_ref())));
            writer.write_block(0, &buf)?;
            for c in 0..src.chunk_count() {
                ctx.cancel.check()?;
                if !src.needed(c) {
                    continue;
                }
                src.read(c, &mut buf)?;
                writer.write_block(c + 1, &buf)?;
                let len = (BLOCK as i64).min(e.length - c * BLOCK as i64);
                meter.add(len, &label);
                ctx.throttle.consumed(len as usize);
            }
            let hash = writer.complete()?;
            ctx.progress.update(|p| p.files_done = index as i64);
            let needed = src.needed_bytes();
            image.partitions.push(ImagePartition {
                index,
                number: e.number,
                offset: e.offset,
                length: e.length,
                file: file.clone(),
                sparse: src.sparse(),
                label: info.as_ref().map(|i| i.label.clone()).unwrap_or_default(),
                letter: info.as_ref().map(|i| i.letter.clone()).unwrap_or_default(),
                file_system: info.as_ref().map(|i| i.file_system.clone()).unwrap_or_default(),
                kind: info.as_ref().map(|i| i.kind.clone()).unwrap_or_default(),
                used_bytes: info.as_ref().filter(|i| i.free > 0).map(|i| i.size - i.free).unwrap_or(needed),
                hash,
            });
            record.output_bytes += std::fs::metadata(&path).map(|m| m.len() as i64).unwrap_or(0);
            record.source_bytes += needed;
        }
        drop(opened);
        save_json(&work_dir.join("layout.json"), &image)?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&work_dir);
        return Err(e);
    }
    std::fs::rename(&work_dir, &final_dir)?;
    record.output = final_dir.to_string_lossy().to_string();
    record.file_count = image.partitions.len() as i64;
    let w = warnings.count();
    record.warnings = w;
    record.message = format!(
        "{} partition(s), {} of data → {} image{}",
        image.partitions.len(),
        fmt_bytes(record.source_bytes),
        fmt_bytes(record.output_bytes),
        if w > 0 { format!(", {} warning(s) (see log)", group(w as i64)) } else { String::new() }
    );
    record.status = if w > 0 { RunStatus::CompletedWithWarnings } else { RunStatus::Succeeded };
    crate::engine::retention::apply(job, &job_dir, &safe, &ctx.history, true);
    Ok(())
}

// ===================================================================== restore

pub fn restore_partition(req: &OperationRequest, backup: &BackupRecord, record: &mut BackupRecord, ctx: &RunCtx) -> Res<()> {
    let image = load_layout(backup)?;
    let part = image.partitions.iter().find(|p| p.index == req.partition_index).ok_or_else(|| Error::msg("That partition isn't in the image."))?;
    let (disk, target) = resolve_partition(req.target_partition.as_ref().ok_or_else(|| Error::msg("Choose where to restore the partition."))?)?;
    check_target_partition(&disk, &target, part.length, Some(&backup.output), None)?;
    if part.length % disk.sector_size as i64 != 0 {
        bail!("The target disk uses {}-byte sectors, which doesn't match the image.", disk.sector_size);
    }
    record.source = format!("{} from {} ({})", part.title(), backup.job_name, fmt_when(Some(backup.started)));
    record.output = format!("{} on Disk {}", target.title(), disk.number);
    let reader = VhdReader::open(&Path::new(&backup.output).join(&part.file))?;
    let mut src = VhdSource { reader, sparse: part.sparse };
    write_to_partition(&disk, &target, &mut src, part.length, &part.title(), ctx)?;
    record.source_bytes = part.length;
    record.message = format!("Restored {} ({}) to {} on Disk {}.", part.title(), fmt_bytes(part.length), target.title(), disk.number);
    record.status = RunStatus::Succeeded;
    Ok(())
}

pub fn restore_disk(req: &OperationRequest, backup: &BackupRecord, record: &mut BackupRecord, ctx: &RunCtx) -> Res<()> {
    let image = load_layout(backup)?;
    if image.kind != "Disk" {
        bail!("Only disk images can be restored to a whole disk. Restore this partition instead.");
    }
    let target = resolve_disk(req.target_disk_id.as_deref(), req.target_disk)?;
    check_target_disk(&target, image.required_size(), Some(&backup.output), None)?;
    if target.sector_size != image.sector_size {
        bail!(
            "Disk {} uses {}-byte sectors but the image was made from a disk with {}-byte sectors.",
            target.number,
            target.sector_size,
            image.sector_size
        );
    }
    record.source = format!("{} ({})", backup.job_name, fmt_when(Some(backup.started)));
    record.output = target.title();
    let layout = DriveLayout {
        style: image.partition_style,
        mbr_signature: image.mbr_signature,
        gpt_disk_id: native::guid_from_string(&image.gpt_disk_id),
        entries: image.entries.iter().map(to_layout_entry).collect(),
        ..Default::default()
    };
    let head = image.head_file.as_ref().map(|h| Path::new(&backup.output).join(h)).filter(|p| p.exists()).and_then(|p| std::fs::read(p).ok());
    let mut parts: Vec<(i64, i64, Box<dyn ChunkSource>, String)> = Vec::new();
    for p in &image.partitions {
        let r = VhdReader::open(&Path::new(&backup.output).join(&p.file))?;
        parts.push((p.offset, p.length, Box::new(VhdSource { reader: r, sparse: p.sparse }), p.title()));
    }
    write_disk(&target, &layout, head.as_deref(), &mut parts, req.keep_disk_id, ctx)?;
    record.source_bytes = image.partitions.iter().map(|p| p.length).sum();
    record.file_count = image.partitions.len() as i64;
    record.message = format!("Restored {} partition(s) to {}.", image.partitions.len(), target.title());
    record.status = RunStatus::Succeeded;
    Ok(())
}

// ===================================================================== clone

pub fn clone_disk(req: &OperationRequest, system: bool, record: &mut BackupRecord, ctx: &RunCtx) -> Res<()> {
    let warnings = Warnings::new(&ctx.progress);
    let source = if system {
        list_disks()?.into_iter().find(|d| d.is_boot).ok_or_else(|| Error::msg("The Windows disk couldn't be identified."))?
    } else {
        resolve_disk(req.source_disk_id.as_deref(), req.source_disk)?
    };
    let target = resolve_disk(req.target_disk_id.as_deref(), req.target_disk)?;
    if source.number == target.number {
        bail!("The source and target are the same disk.");
    }
    let (layout, head) = {
        let sh = native::open(&native::physical_drive(source.number), false)?;
        let l = native::get_layout(&sh)?;
        let h = read_head(&sh, &l, source.sector_size)?;
        (l, h)
    };
    if layout.style > 1 {
        bail!("Disk {} has no partitions to clone.", source.number);
    }
    let required = layout.entries.iter().filter(|e| e.length > 0).map(|e| e.offset + e.length).max().unwrap_or(0)
        + if layout.style == 1 { 1024 * 1024 } else { 0 };
    check_target_disk(&target, required, None, Some(&source))?;
    if target.sector_size != source.sector_size {
        bail!(
            "Disk {} uses {}-byte sectors but Disk {} uses {}-byte sectors, so it can't be cloned sector by sector.",
            target.number,
            target.sector_size,
            source.number,
            source.sector_size
        );
    }
    record.source = source.title();
    record.output = target.title();
    ctx.progress.phase("Creating snapshots");
    let mut parts: Vec<(i64, i64, Box<dyn ChunkSource>, String)> = Vec::new();
    let mut needed = 0i64;
    for e in layout.entries.iter().filter(|e| e.is_data()) {
        ctx.cancel.check()?;
        let info = source.partitions.iter().find(|p| p.offset == e.offset);
        let src = PartitionSource::open(source.number, e.offset, e.length, info, true, &warnings)?;
        needed += src.needed_bytes();
        parts.push((e.offset, e.length, Box::new(src), info.map(|i| i.title()).unwrap_or_else(|| format!("Partition {}", e.number))));
    }
    let count = parts.len();
    write_disk(&target, &layout, Some(&head), &mut parts, req.keep_disk_id, ctx)?;
    record.source_bytes = needed;
    record.file_count = count as i64;
    let w = warnings.count();
    record.warnings = w;
    record.message = format!(
        "Cloned {count} partition(s) from Disk {} to Disk {}{}{}",
        source.number,
        target.number,
        if req.keep_disk_id { ". Disconnect the original disk before starting from the clone." } else { "." },
        if target.size > required + 1024 * 1024 * 1024 { " Use Disk Management to extend the last partition into the extra space." } else { "" }
    );
    record.status = if w > 0 { RunStatus::CompletedWithWarnings } else { RunStatus::Succeeded };
    Ok(())
}

pub fn clone_partition(req: &OperationRequest, record: &mut BackupRecord, ctx: &RunCtx) -> Res<()> {
    let warnings = Warnings::new(&ctx.progress);
    let (sd, source) = resolve_partition(req.source_partition.as_ref().ok_or_else(|| Error::msg("Choose the partition to copy."))?)?;
    let (td, target) = resolve_partition(req.target_partition.as_ref().ok_or_else(|| Error::msg("Choose where to copy it."))?)?;
    if sd.number == td.number && source.offset == target.offset {
        bail!("The source and target are the same partition.");
    }
    check_target_partition(&td, &target, source.size, None, Some(&source))?;
    if td.sector_size != sd.sector_size {
        bail!("The two disks use different sector sizes, so the partition can't be copied sector by sector.");
    }
    record.source = format!("{} on Disk {}", source.title(), sd.number);
    record.output = format!("{} on Disk {}", target.title(), td.number);
    ctx.progress.phase("Creating snapshot");
    let mut src = PartitionSource::open(sd.number, source.offset, source.size, Some(&source), true, &warnings)?;
    let needed = src.needed_bytes();
    write_to_partition(&td, &target, &mut src, source.size, &source.title(), ctx)?;
    record.source_bytes = needed;
    let w = warnings.count();
    record.warnings = w;
    record.message = format!(
        "Copied {} ({}) to {} on Disk {}.{}",
        source.title(),
        fmt_bytes(source.size),
        target.title(),
        td.number,
        if target.size > source.size + 1024 * 1024 * 1024 { " Use Disk Management to extend it into the extra space." } else { "" }
    );
    record.status = if w > 0 { RunStatus::CompletedWithWarnings } else { RunStatus::Succeeded };
    Ok(())
}

// ===================================================================== wipe

pub fn wipe_disk(req: &OperationRequest, record: &mut BackupRecord, ctx: &RunCtx) -> Res<()> {
    let target = resolve_disk(req.target_disk_id.as_deref(), req.target_disk)?;
    check_target_disk(&target, 0, None, None)?;
    record.source = target.title();
    record.output = target.title();
    let _locks = lock_volumes(&target, ctx)?;
    let dh = native::open(&native::physical_drive(target.number), true)?;
    native::delete_layout(&dh);
    native::update_properties(&dh);
    let length = native::get_length(&dh)?;
    fill(&dh, 0, length, req, &target.title(), ctx)?;
    native::update_properties(&dh);
    record.source_bytes = length;
    record.message = format!("{} was wiped ({}). Initialise it in Disk Management to use it again.", target.title(), req.method.describe(req.passes));
    record.status = RunStatus::Succeeded;
    Ok(())
}

pub fn wipe_partition(req: &OperationRequest, record: &mut BackupRecord, ctx: &RunCtx) -> Res<()> {
    let (disk, target) = resolve_partition(req.target_partition.as_ref().ok_or_else(|| Error::msg("Choose a partition to wipe."))?)?;
    check_target_partition(&disk, &target, 0, None, None)?;
    record.source = format!("{} on Disk {}", target.title(), disk.number);
    record.output = record.source.clone();
    let _lock = match &target.volume_path {
        Some(vp) => {
            ctx.progress.phase("Locking the partition");
            Some(native::lock_volume(vp)?)
        }
        None => None,
    };
    let dh = native::open(&native::physical_drive(disk.number), true)?;
    fill(&dh, target.offset, target.size, req, &target.title(), ctx)?;
    native::update_properties(&dh);
    record.source_bytes = target.size;
    record.message = format!("{} was wiped ({}). Format it in Disk Management to use it again.", target.title(), req.method.describe(req.passes));
    record.status = RunStatus::Succeeded;
    Ok(())
}

/// Bytes for one overwrite pass, keeping multi-byte patterns aligned to the position.
pub struct PassBuffer {
    buf: Vec<u8>,
    pattern: Option<Vec<u8>>,
    chunk: usize,
}

impl PassBuffer {
    pub fn new(chunk: usize) -> Self {
        PassBuffer { buf: vec![0u8; chunk + 3], pattern: Some(vec![0]), chunk }
    }

    pub fn chunk(&self) -> usize {
        self.chunk
    }

    pub fn set(&mut self, pass: &Option<Vec<u8>>) {
        self.pattern = pass.clone();
        if let Some(p) = &self.pattern {
            for (i, b) in self.buf.iter_mut().enumerate() {
                *b = p[i % p.len()];
            }
        }
    }

    pub fn get(&mut self, position: i64, len: usize) -> &[u8] {
        match &self.pattern {
            Some(p) => {
                let start = (position % p.len() as i64) as usize;
                &self.buf[start..start + len]
            }
            None => {
                rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut self.buf[..len]);
                &self.buf[..len]
            }
        }
    }
}

fn fill(dh: &File, offset: i64, length: i64, req: &OperationRequest, label: &str, ctx: &RunCtx) -> Res<()> {
    let passes = req.method.passes(req.passes);
    let mut buf = PassBuffer::new(4 * 1024 * 1024);
    let mut meter = Meter::new(&ctx.progress, length * passes.len() as i64);
    ctx.progress.start_transfer();
    for (i, pass) in passes.iter().enumerate() {
        let phase = if passes.len() > 1 { format!("Wiping (pass {} of {})", i + 1, passes.len()) } else { "Wiping".into() };
        ctx.progress.phase(&phase);
        buf.set(pass);
        let mut pos = 0i64;
        while pos < length {
            ctx.cancel.check()?;
            let len = (buf.chunk() as i64).min(length - pos) as usize;
            native::write_at(dh, buf.get(pos, len), offset + pos)?;
            meter.add(len as i64, label);
            pos += len as i64;
        }
    }
    Ok(())
}

// ===================================================================== check

pub fn verify(backup: &BackupRecord, record: &mut BackupRecord, ctx: &RunCtx) -> Res<()> {
    record.source = backup.output.clone();
    record.job_kind = backup.job_kind;
    record.job_id = backup.job_id.clone();
    if !backup.job_kind.is_image() {
        bail!("System images are checked by Windows when you restore them.");
    }
    let image = load_layout(backup)?;
    let mut readers = Vec::new();
    let mut total = 0i64;
    for p in &image.partitions {
        let r = VhdReader::open(&Path::new(&backup.output).join(&p.file))?;
        total += r.allocated_blocks() * BLOCK as i64;
        readers.push((p.clone(), r));
    }
    let mut meter = Meter::new(&ctx.progress, total);
    let n = readers.len() as i64;
    ctx.progress.update(|p| {
        p.phase = "Checking image".into();
        p.transfer_started = Some(Local::now());
        p.files_total = n;
    });
    let mut bad = Vec::new();
    for (i, (part, reader)) in readers.iter_mut().enumerate() {
        let title = part.title();
        let hash = reader.compute_hash(|b| {
            ctx.cancel.check()?;
            meter.add(b, &title);
            ctx.throttle.consumed(b as usize);
            Ok(())
        })?;
        if !hash.eq_ignore_ascii_case(&part.hash) {
            bad.push(title);
        }
        ctx.progress.update(|p| p.files_done = i as i64 + 1);
    }
    record.file_count = n;
    record.source_bytes = total;
    if !bad.is_empty() {
        record.status = RunStatus::Failed;
        record.message = format!("The image is damaged: {} didn't match what was saved.", bad.join(", "));
    } else {
        record.status = RunStatus::Succeeded;
        record.message = format!("Image is intact: {n} partition(s), {} checked.", fmt_bytes(total));
    }
    Ok(())
}

// ===================================================================== shared

fn check_target_disk(t: &DiskInfo, min: i64, image_path: Option<&str>, source: Option<&DiskInfo>) -> Res<()> {
    if t.is_boot || t.is_system || disks_of_path(&crate::win::system_dir()).contains(&t.number) {
        bail!("Disk {} holds Windows or its start-up files, so it can't be overwritten.", t.number);
    }
    if t.is_read_only {
        bail!("Disk {} is read-only.", t.number);
    }
    if source.map(|s| s.number == t.number).unwrap_or(false) {
        bail!("The source and target are the same disk.");
    }
    if let Some(p) = image_path {
        if disks_of_path(p).contains(&t.number) {
            bail!("The backup is stored on Disk {}, so it can't be restored onto that disk.", t.number);
        }
    }
    if disks_of_path(&data_dir().to_string_lossy()).contains(&t.number) {
        bail!("Flash Backup's own settings are stored on Disk {}, so it can't be overwritten.", t.number);
    }
    if t.size < min {
        bail!("Disk {} is too small: it needs at least {} but has {}.", t.number, fmt_bytes(min), fmt_bytes(t.size));
    }
    Ok(())
}

fn check_target_partition(disk: &DiskInfo, t: &PartitionInfo, min: i64, image_path: Option<&str>, source: Option<&PartitionInfo>) -> Res<()> {
    if t.is_boot || t.is_system || t.letter.eq_ignore_ascii_case(&windows_letter()) {
        bail!("{} holds Windows or its start-up files, so it can't be overwritten while Windows is running.", t.title());
    }
    if disk.is_read_only {
        bail!("Disk {} is read-only.", disk.number);
    }
    if source.map(|s| s.disk_number == t.disk_number && s.offset == t.offset).unwrap_or(false) {
        bail!("The source and target are the same partition.");
    }
    if !t.letter.is_empty() {
        let prefix = format!("{}:", t.letter.to_uppercase());
        if image_path.map(|p| full_path(p).to_uppercase().starts_with(&prefix)).unwrap_or(false) {
            bail!("The backup is stored on {}:, so it can't be restored onto it.", t.letter);
        }
        if data_dir().to_string_lossy().to_uppercase().starts_with(&prefix) {
            bail!("Flash Backup's own settings are on {}:, so it can't be overwritten.", t.letter);
        }
    }
    if t.size < min {
        bail!("{} is too small: it needs at least {} but has {}.", t.title(), fmt_bytes(min), fmt_bytes(t.size));
    }
    Ok(())
}

fn lock_volumes(disk: &DiskInfo, ctx: &RunCtx) -> Res<Vec<File>> {
    ctx.progress.phase("Locking the target disk");
    let mut locks = Vec::new();
    for p in disk.partitions.iter().filter_map(|p| p.volume_path.as_ref()) {
        locks.push(native::lock_volume(p)?);
    }
    Ok(locks)
}

fn needed_bytes(src: &dyn ChunkSource, length: i64) -> i64 {
    (0..src.chunk_count())
        .take_while(|c| c * (BLOCK as i64) < length)
        .filter(|&c| src.needed(c))
        .map(|c| (BLOCK as i64).min(length - c * BLOCK as i64))
        .sum()
}

fn copy_chunks(src: &mut dyn ChunkSource, dh: &File, target_offset: i64, length: i64, meter: &mut Meter, label: &str, ctx: &RunCtx) -> Res<()> {
    let mut buf = vec![0u8; BLOCK];
    for c in 0..src.chunk_count() {
        let pos = c * BLOCK as i64;
        if pos >= length {
            break;
        }
        ctx.cancel.check()?;
        if !src.needed(c) {
            continue;
        }
        src.read(c, &mut buf)?;
        let len = (BLOCK as i64).min(length - pos) as usize;
        native::write_at(dh, &buf[..len], target_offset + pos)?;
        meter.add(len as i64, label);
        ctx.throttle.consumed(len);
    }
    Ok(())
}

fn write_to_partition(disk: &DiskInfo, target: &PartitionInfo, src: &mut dyn ChunkSource, length: i64, label: &str, ctx: &RunCtx) -> Res<()> {
    let _lock = match &target.volume_path {
        Some(vp) => {
            ctx.progress.phase("Locking the target partition");
            Some(native::lock_volume(vp)?)
        }
        None => None,
    };
    let dh = native::open(&native::physical_drive(disk.number), true)?;
    let total = needed_bytes(src, length);
    let mut meter = Meter::new(&ctx.progress, total);
    ctx.progress.update(|p| {
        p.phase = "Writing".into();
        p.transfer_started = Some(Local::now());
        p.bytes_total = total;
        p.percent = 0.0;
    });
    copy_chunks(src, &dh, target.offset, length, &mut meter, label, ctx)?;
    native::update_properties(&dh);
    Ok(())
}

fn write_disk(
    target: &DiskInfo,
    source_layout: &DriveLayout,
    head: Option<&[u8]>,
    parts: &mut [(i64, i64, Box<dyn ChunkSource>, String)],
    keep_ids: bool,
    ctx: &RunCtx,
) -> Res<()> {
    let mut locks = lock_volumes(target, ctx)?;
    let dh = native::open(&native::physical_drive(target.number), true)?;
    ctx.progress.phase("Writing the partition table");
    let disk_id = if keep_ids { source_layout.gpt_disk_id } else { native::new_guid() };
    let signature = if keep_ids { source_layout.mbr_signature } else { (rand::random::<u32>() & 0x7FFF_FFFF).max(1) };
    native::delete_layout(&dh);
    native::update_properties(&dh);
    native::create_disk(&dh, source_layout.style, signature, &disk_id)?;
    native::update_properties(&dh);
    let fresh = native::get_layout(&dh)?;
    let layout = DriveLayout {
        style: source_layout.style,
        mbr_signature: signature,
        gpt_disk_id: disk_id,
        gpt_starting_usable_offset: fresh.gpt_starting_usable_offset,
        gpt_usable_length: fresh.gpt_usable_length,
        gpt_max_partition_count: if fresh.gpt_max_partition_count > 0 { fresh.gpt_max_partition_count } else { 128 },
        entries: source_layout
            .entries
            .iter()
            .map(|e| {
                let mut c = e.clone();
                if !keep_ids && source_layout.style == 1 && c.length > 0 {
                    c.gpt_id = native::new_guid();
                }
                c
            })
            .collect(),
    };
    if layout.style == 1 {
        let end = layout.gpt_starting_usable_offset + layout.gpt_usable_length;
        if layout.entries.iter().any(|e| e.length > 0 && e.offset + e.length > end) {
            bail!("The target disk is too small for the partition layout.");
        }
    }
    native::set_layout(&dh, &layout)?;
    native::update_properties(&dh);

    if let Some(h) = head.filter(|h| layout.style == 0 && h.len() >= 512) {
        // MBR disks: copy the boot code and anything stored before the first partition.
        let ss = target.sector_size as usize;
        let mut sector = vec![0u8; ss];
        native::read_fully(&dh, &mut sector, 0, false)?;
        sector[..440].copy_from_slice(&h[..440]);
        native::write_at(&dh, &sector, 0)?;
        let gap_end = (h.len() as i64).min(layout.first_data_offset()) as usize;
        if gap_end > ss {
            native::write_at(&dh, &h[ss..gap_end], ss as i64)?;
        }
    }

    // Windows may have mounted the new (empty) partitions; lock them before writing their data.
    std::thread::sleep(std::time::Duration::from_millis(1500));
    if let Ok(disks) = list_disks() {
        if let Some(d) = disks.iter().find(|d| d.number == target.number) {
            for vp in d.partitions.iter().filter_map(|p| p.volume_path.as_ref()) {
                if let Ok(l) = native::lock_volume(vp) {
                    locks.push(l);
                }
            }
        }
    }

    let total: i64 = parts.iter().map(|p| needed_bytes(p.2.as_ref(), p.1)).sum();
    let mut meter = Meter::new(&ctx.progress, total);
    let n = parts.len() as i64;
    ctx.progress.update(|p| {
        p.phase = "Copying partitions".into();
        p.transfer_started = Some(Local::now());
        p.bytes_total = total;
        p.percent = 0.0;
        p.files_total = n;
    });
    for (i, (offset, length, src, label)) in parts.iter_mut().enumerate() {
        copy_chunks(src.as_mut(), &dh, *offset, *length, &mut meter, label, ctx)?;
        ctx.progress.update(|p| p.files_done = i as i64 + 1);
    }
    meter.report("");
    native::update_properties(&dh);
    drop(locks);
    Ok(())
}
