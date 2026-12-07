//! Disks and partitions: listing them, images, clones, partition changes, wiping and clean-up.

pub mod cleaner;
pub mod image;
pub mod mount;
pub mod native;
pub mod partition;
pub mod tools;
pub mod vhd;

use std::collections::HashSet;
use std::time::Duration;

use serde_json::Value;

use crate::model::{DiskInfo, PartitionInfo, PartitionRef};
use crate::util::{Error, Res};

fn s(v: &Value, k: &str) -> String {
    match v.get(k) {
        Some(Value::String(x)) => x.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn n(v: &Value, k: &str) -> i64 {
    match v.get(k) {
        Some(Value::Number(x)) => x.as_i64().or_else(|| x.as_u64().map(|u| u as i64)).or_else(|| x.as_f64().map(|f| f as i64)).unwrap_or(0),
        Some(Value::String(x)) => x.parse().unwrap_or(0),
        _ => 0,
    }
}

fn b(v: &Value, k: &str) -> bool {
    matches!(v.get(k), Some(Value::Bool(true)))
}

fn letter(v: &Value) -> String {
    match v.get("DriveLetter") {
        Some(Value::String(x)) => x.chars().next().filter(|c| c.is_ascii_alphabetic()).map(|c| c.to_ascii_uppercase().to_string()).unwrap_or_default(),
        Some(Value::Number(x)) => {
            let c = x.as_u64().unwrap_or(0) as u8;
            if c.is_ascii_alphabetic() {
                (c as char).to_ascii_uppercase().to_string()
            } else {
                String::new()
            }
        }
        _ => String::new(),
    }
}

fn bus_name(bus: i64) -> &'static str {
    match bus {
        1 => "SCSI",
        3 => "ATA",
        7 => "USB",
        8 => "RAID",
        10 => "SAS",
        11 => "SATA",
        12 => "SD card",
        13 => "MMC",
        15 => "Virtual",
        17 => "NVMe",
        _ => "",
    }
}

fn type_name(gpt: &str, mbr: i64, fs: &str) -> String {
    if !gpt.is_empty() {
        return match gpt.to_lowercase().trim_matches(|c| c == '{' || c == '}') {
            "c12a7328-f81f-11d2-ba4b-00a0c93ec93b" => "EFI system",
            "e3c9e316-0b5c-4db8-817d-f92df00215ae" => "Microsoft reserved",
            "de94bba4-06d1-4d40-a16a-bfd50179d6ac" => "Recovery",
            "ebd0a0a2-b9e5-4433-87c0-68b6b72699c7" => "Basic data",
            "5808c8aa-7e8f-42e0-85d2-e1e90434cfb3" => "LDM metadata",
            "af9b60a0-1431-4f62-bc68-3311714a69ad" => "LDM data",
            _ => "Other",
        }
        .into();
    }
    match mbr {
        0 => "Empty".into(),
        0x07 => {
            if fs.is_empty() {
                "NTFS/exFAT".into()
            } else {
                fs.into()
            }
        }
        0x0B | 0x0C => "FAT32".into(),
        0x05 | 0x0F => "Extended".into(),
        0x27 => "Recovery".into(),
        _ => {
            if fs.is_empty() {
                format!("Type 0x{mbr:02X}")
            } else {
                fs.into()
            }
        }
    }
}

/// Every disk and its partitions (from Windows' storage management).
pub fn list_disks() -> Res<Vec<DiskInfo>> {
    let script = "$ns='root/Microsoft/Windows/Storage'\n\
        $v=@(Get-CimInstance -Namespace $ns -ClassName MSFT_Volume | Select-Object Path,FileSystemLabel,FileSystem,SizeRemaining)\n\
        $d=@(Get-CimInstance -Namespace $ns -ClassName MSFT_Disk | Select-Object Number,UniqueId,Guid,Signature,FriendlyName,Size,PartitionStyle,IsSystem,IsBoot,IsOffline,IsReadOnly,BusType,LogicalSectorSize)\n\
        $p=@(Get-CimInstance -Namespace $ns -ClassName MSFT_Partition | Select-Object DiskNumber,PartitionNumber,Offset,Size,@{n='DriveLetter';e={[int][char]$_.DriveLetter}},AccessPaths,IsSystem,IsBoot,IsHidden,GptType,MbrType)\n\
        @{v=$v;d=$d;p=$p} | ConvertTo-Json -Depth 4 -Compress";
    let text = crate::win::powershell(script, Duration::from_secs(120))?;
    let root: Value = serde_json::from_str(text.trim()).map_err(|e| Error::msg(format!("Couldn't read the disk list: {e}")))?;
    let arr = |k: &str| -> Vec<Value> {
        match root.get(k) {
            Some(Value::Array(a)) => a.clone(),
            Some(Value::Null) | None => vec![],
            Some(o) => vec![o.clone()],
        }
    };
    let volumes: Vec<(String, String, String, i64)> =
        arr("v").iter().map(|v| (s(v, "Path").to_lowercase(), s(v, "FileSystemLabel"), s(v, "FileSystem"), n(v, "SizeRemaining"))).collect();

    let mut disks: Vec<DiskInfo> = arr("d")
        .iter()
        .map(|d| {
            let number = n(d, "Number") as i32;
            let unique = s(d, "UniqueId");
            let guid = s(d, "Guid");
            let sig = n(d, "Signature");
            let friendly = s(d, "FriendlyName").trim().to_string();
            DiskInfo {
                number,
                id: if !unique.is_empty() {
                    unique
                } else if !guid.is_empty() {
                    format!("guid:{guid}")
                } else if sig > 0 {
                    format!("sig:{sig}")
                } else {
                    format!("num:{number}")
                },
                name: if friendly.is_empty() { format!("Disk {number}") } else { friendly },
                size: n(d, "Size"),
                style: match n(d, "PartitionStyle") {
                    1 => "MBR",
                    2 => "GPT",
                    _ => "Not initialised",
                }
                .into(),
                is_system: b(d, "IsSystem"),
                is_boot: b(d, "IsBoot"),
                is_offline: b(d, "IsOffline"),
                is_read_only: b(d, "IsReadOnly"),
                bus: bus_name(n(d, "BusType")).into(),
                sector_size: n(d, "LogicalSectorSize").max(512) as i32,
                partitions: vec![],
            }
        })
        .collect();

    for p in arr("p") {
        let dn = n(&p, "DiskNumber") as i32;
        let Some(disk) = disks.iter_mut().find(|d| d.number == dn) else { continue };
        let volume_path = match p.get("AccessPaths") {
            Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str()).find(|x| x.to_lowercase().starts_with(r"\\?\volume{")).map(String::from),
            Some(Value::String(x)) if x.to_lowercase().starts_with(r"\\?\volume{") => Some(x.clone()),
            _ => None,
        };
        let mut info = PartitionInfo {
            disk_number: dn,
            disk_id: disk.id.clone(),
            partition_number: n(&p, "PartitionNumber") as i32,
            offset: n(&p, "Offset"),
            size: n(&p, "Size"),
            letter: letter(&p),
            volume_path: volume_path.clone(),
            is_system: b(&p, "IsSystem"),
            is_boot: b(&p, "IsBoot"),
            is_hidden: b(&p, "IsHidden"),
            ..Default::default()
        };
        if let Some(vp) = &volume_path {
            if let Some(v) = volumes.iter().find(|v| v.0 == vp.to_lowercase()) {
                info.label = v.1.clone();
                info.file_system = v.2.clone();
                info.free = v.3;
            }
        }
        info.kind = type_name(&s(&p, "GptType"), n(&p, "MbrType"), &info.file_system);
        disk.partitions.push(info);
    }
    for d in &mut disks {
        d.partitions.sort_by_key(|p| p.offset);
    }
    disks.sort_by_key(|d| d.number);
    Ok(disks)
}

pub fn resolve_disk(id: Option<&str>, number: i32) -> Res<DiskInfo> {
    let disks = list_disks()?;
    if let Some(id) = id.filter(|i| !i.is_empty()) {
        return disks.into_iter().find(|d| d.id == id).ok_or_else(|| Error::msg("The disk couldn't be found. It may have been disconnected."));
    }
    disks.into_iter().find(|d| d.number == number).ok_or_else(|| Error::msg(format!("Disk {number} couldn't be found.")))
}

pub fn resolve_partition(r: &PartitionRef) -> Res<(DiskInfo, PartitionInfo)> {
    let disks = list_disks()?;
    if let Some(vp) = r.volume_path.as_deref().filter(|v| !v.is_empty()) {
        for d in &disks {
            if let Some(p) = d.partitions.iter().find(|p| p.volume_path.as_deref().map(|x| x.eq_ignore_ascii_case(vp)).unwrap_or(false)) {
                return Ok((d.clone(), p.clone()));
            }
        }
    }
    let disk = if !r.disk_id.is_empty() { disks.iter().find(|d| d.id == r.disk_id) } else { disks.iter().find(|d| d.number == r.disk_number) };
    let part = disk.and_then(|d| d.partitions.iter().find(|p| p.offset == r.offset));
    match (disk, part) {
        (Some(d), Some(p)) => Ok((d.clone(), p.clone())),
        _ => Err(Error::msg(format!("The partition \"{}\" couldn't be found. Its disk may have been disconnected or changed.", r.display))),
    }
}

/// Disk numbers a path is stored on.
pub fn disks_of_path(path: &str) -> HashSet<i32> {
    let root = crate::util::path_root(&crate::util::full_path(path));
    if root.len() < 2 || root.as_bytes()[1] != b':' {
        return HashSet::new();
    }
    native::volume_extents(&format!(r"\\.\{}", &root[..2])).map(|v| v.into_iter().map(|e| e.0).collect()).unwrap_or_default()
}

pub fn windows_letter() -> String {
    crate::util::path_root(&crate::win::system_dir()).chars().next().map(|c| c.to_string()).unwrap_or_else(|| "C".into())
}
