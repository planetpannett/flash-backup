//! Raw disk and volume access: partition tables, locking volumes, the NTFS used-space map.

use std::fs::File;

use crate::util::{Error, Res};

#[derive(Clone, Debug, Default)]
pub struct DriveLayout {
    /// 0 = MBR, 1 = GPT, 2 = raw.
    pub style: i32,
    pub mbr_signature: u32,
    pub gpt_disk_id: [u8; 16],
    pub gpt_starting_usable_offset: i64,
    pub gpt_usable_length: i64,
    pub gpt_max_partition_count: i32,
    pub entries: Vec<LayoutEntry>,
}

impl DriveLayout {
    pub fn first_data_offset(&self) -> i64 {
        self.entries.iter().filter(|e| e.is_data()).map(|e| e.offset).min().unwrap_or(1024 * 1024)
    }
}

#[derive(Clone, Debug, Default)]
pub struct LayoutEntry {
    pub offset: i64,
    pub length: i64,
    pub number: i32,
    pub mbr_type: u8,
    pub boot: bool,
    pub hidden_sectors: u32,
    pub gpt_type: [u8; 16],
    pub gpt_id: [u8; 16],
    pub gpt_attributes: u64,
    pub gpt_name: String,
}

impl LayoutEntry {
    pub fn is_container(&self) -> bool {
        matches!(self.mbr_type, 0x05 | 0x0F | 0x85)
    }
    pub fn is_data(&self) -> bool {
        self.length > 0 && !self.is_container()
    }
}

// ---------------------------------------------------------------- GUIDs (Windows byte order)

pub fn guid_to_string(b: &[u8; 16]) -> String {
    format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        u16::from_le_bytes([b[4], b[5]]),
        u16::from_le_bytes([b[6], b[7]]),
        b[8],
        b[9],
        b[10],
        b[11],
        b[12],
        b[13],
        b[14],
        b[15]
    )
}

pub fn guid_from_string(s: &str) -> [u8; 16] {
    let hex: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    let mut out = [0u8; 16];
    if hex.len() != 32 {
        return out;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap_or(0);
    let raw: Vec<u8> = (0..16).map(byte).collect();
    out[0..4].copy_from_slice(&[raw[3], raw[2], raw[1], raw[0]]);
    out[4..6].copy_from_slice(&[raw[5], raw[4]]);
    out[6..8].copy_from_slice(&[raw[7], raw[6]]);
    out[8..16].copy_from_slice(&raw[8..16]);
    out
}

pub fn new_guid() -> [u8; 16] {
    let mut b = *uuid::Uuid::new_v4().as_bytes();
    // uuid gives big-endian fields; convert to Windows layout.
    b[0..4].reverse();
    b[4..6].reverse();
    b[6..8].reverse();
    b
}

// ---------------------------------------------------------------- Windows calls

#[cfg(windows)]
mod imp {
    use super::*;
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use windows_sys::Win32::Foundation::{GetLastError, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;

    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;

    pub fn open(path: &str, write: bool) -> Res<File> {
        open_flags(path, write, 0)
    }

    pub fn open_flags(path: &str, write: bool, flags: u32) -> Res<File> {
        let w = crate::win::wide(path);
        let h = unsafe {
            CreateFileW(
                w.as_ptr(),
                GENERIC_READ | if write { GENERIC_WRITE } else { 0 },
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                flags,
                std::ptr::null_mut(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            let err = std::io::Error::from_raw_os_error(unsafe { GetLastError() } as i32);
            return Err(Error::msg(format!("Couldn't open {path}: {}", crate::util::io_message(&err))));
        }
        Ok(unsafe { File::from_raw_handle(h as _) })
    }

    pub fn try_ioctl(f: &File, code: u32, input: Option<&[u8]>, output: Option<&mut [u8]>) -> (bool, u32, u32) {
        let mut returned = 0u32;
        let (ip, il) = input.map(|i| (i.as_ptr() as *const _, i.len() as u32)).unwrap_or((std::ptr::null(), 0));
        let (op, ol) = match output {
            Some(o) => (o.as_mut_ptr() as *mut _, o.len() as u32),
            None => (std::ptr::null_mut(), 0),
        };
        let ok = unsafe { DeviceIoControl(f.as_raw_handle() as _, code, ip, il, op, ol, &mut returned, std::ptr::null_mut()) };
        let err = if ok == 0 { unsafe { GetLastError() } } else { 0 };
        (ok != 0, returned, err)
    }

    pub fn backup_semantics() -> u32 {
        FILE_FLAG_BACKUP_SEMANTICS
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub fn open(path: &str, write: bool) -> Res<File> {
        std::fs::OpenOptions::new().read(true).write(write).open(path).map_err(Error::from)
    }
    pub fn open_flags(path: &str, write: bool, _: u32) -> Res<File> {
        open(path, write)
    }
    pub fn try_ioctl(_: &File, _: u32, _: Option<&[u8]>, _: Option<&mut [u8]>) -> (bool, u32, u32) {
        (false, 0, 1)
    }
    pub fn backup_semantics() -> u32 {
        0
    }
}

pub use imp::{open, try_ioctl};

pub const IOCTL_DISK_GET_DRIVE_LAYOUT_EX: u32 = 0x0007_0050;
pub const IOCTL_DISK_SET_DRIVE_LAYOUT_EX: u32 = 0x0007_C054;
pub const IOCTL_DISK_CREATE_DISK: u32 = 0x0007_C058;
pub const IOCTL_DISK_DELETE_DRIVE_LAYOUT: u32 = 0x0007_C100;
pub const IOCTL_DISK_UPDATE_PROPERTIES: u32 = 0x0007_0140;
pub const IOCTL_DISK_GET_LENGTH_INFO: u32 = 0x0007_405C;
pub const FSCTL_LOCK_VOLUME: u32 = 0x0009_0018;
pub const FSCTL_DISMOUNT_VOLUME: u32 = 0x0009_0020;
pub const FSCTL_GET_NTFS_VOLUME_DATA: u32 = 0x0009_0064;
pub const FSCTL_GET_VOLUME_BITMAP: u32 = 0x0009_006F;
pub const FSCTL_ALLOW_EXTENDED_DASD_IO: u32 = 0x0009_0083;
pub const FSCTL_SET_COMPRESSION: u32 = 0x0009_C040;
pub const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x0056_0000;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_MORE_DATA: u32 = 234;
const LAYOUT_HEADER: usize = 48;
const ENTRY_SIZE: usize = 144;

fn win_err(code: u32) -> String {
    crate::util::io_message(&std::io::Error::from_raw_os_error(code as i32))
}

pub fn ioctl(f: &File, code: u32, input: Option<&[u8]>, out_size: usize, what: &str) -> Res<Vec<u8>> {
    let mut size = out_size;
    for _ in 0..8 {
        let mut buf = vec![0u8; size];
        let (ok, returned, err) = try_ioctl(f, code, input, if size > 0 { Some(&mut buf) } else { None });
        if ok {
            buf.truncate(returned as usize);
            return Ok(buf);
        }
        if (err == ERROR_INSUFFICIENT_BUFFER || err == ERROR_MORE_DATA) && size > 0 {
            size *= 4;
            continue;
        }
        return Err(Error::msg(format!("{what} failed: {}", win_err(err))));
    }
    Err(Error::msg(format!("{what} failed: the result was too large.")))
}

pub fn physical_drive(n: i32) -> String {
    format!(r"\\.\PhysicalDrive{n}")
}

/// Turns NTFS compression off on the image folder (compressed .vhd files can't be mounted).
pub fn try_disable_compression(dir: &str) {
    if let Ok(f) = imp::open_flags(dir, true, imp::backup_semantics()) {
        let _ = try_ioctl(&f, FSCTL_SET_COMPRESSION, Some(&[0, 0]), None);
    }
}

pub fn get_length(f: &File) -> Res<i64> {
    let b = ioctl(f, IOCTL_DISK_GET_LENGTH_INFO, None, 8, "Reading the size")?;
    Ok(i64::from_le_bytes(b[0..8].try_into().unwrap()))
}

pub fn update_properties(f: &File) {
    let _ = try_ioctl(f, IOCTL_DISK_UPDATE_PROPERTIES, None, None);
}

pub fn allow_extended_io(f: &File) {
    let _ = try_ioctl(f, FSCTL_ALLOW_EXTENDED_DASD_IO, None, None);
}

/// Locks and dismounts a volume (keeps going if the lock is refused: the dismount still works).
pub fn lock_volume(volume_path: &str) -> Res<File> {
    let h = open(volume_path.trim_end_matches('\\'), true)?;
    let mut locked = false;
    for _ in 0..5 {
        locked = try_ioctl(&h, FSCTL_LOCK_VOLUME, None, None).0;
        if locked {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(400));
    }
    let _ = try_ioctl(&h, FSCTL_DISMOUNT_VOLUME, None, None);
    if !locked {
        let _ = try_ioctl(&h, FSCTL_LOCK_VOLUME, None, None);
    }
    Ok(h)
}

pub fn try_lock_volume(volume_path: &str, attempts: usize) -> Option<File> {
    let h = open(volume_path.trim_end_matches('\\'), true).ok()?;
    for _ in 0..attempts {
        if try_ioctl(&h, FSCTL_LOCK_VOLUME, None, None).0 {
            return Some(h);
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    None
}

pub fn dismount(f: &File) {
    let _ = try_ioctl(f, FSCTL_DISMOUNT_VOLUME, None, None);
}

// ---------------------------------------------------------------- reading / writing

#[cfg(windows)]
fn read_at(f: &File, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
    use std::os::windows::fs::FileExt;
    f.seek_read(buf, offset)
}

#[cfg(not(windows))]
fn read_at(f: &File, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
    use std::os::unix::fs::FileExt;
    f.read_at(buf, offset)
}

#[cfg(windows)]
fn write_at_raw(f: &File, buf: &[u8], offset: u64) -> std::io::Result<usize> {
    use std::os::windows::fs::FileExt;
    f.seek_write(buf, offset)
}

#[cfg(not(windows))]
fn write_at_raw(f: &File, buf: &[u8], offset: u64) -> std::io::Result<usize> {
    use std::os::unix::fs::FileExt;
    f.write_at(buf, offset)
}

/// Reads as much as it can at `offset`; with `tolerate_errors` a read error ends the read early.
pub fn read_fully(f: &File, buf: &mut [u8], offset: i64, tolerate_errors: bool) -> Res<usize> {
    let mut total = 0;
    while total < buf.len() {
        match read_at(f, &mut buf[total..], (offset + total as i64) as u64) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(_) if tolerate_errors => break,
            Err(e) => return Err(Error::msg(format!("Reading the disk failed: {}", crate::util::io_message(&e)))),
        }
    }
    Ok(total)
}

pub fn write_at(f: &File, data: &[u8], offset: i64) -> Res<()> {
    let mut done = 0;
    while done < data.len() {
        let n = write_at_raw(f, &data[done..], (offset + done as i64) as u64)
            .map_err(|e| Error::msg(format!("Writing to the disk failed: {}", crate::util::io_message(&e))))?;
        if n == 0 {
            return Err(Error::msg("Writing to the disk failed: nothing was written."));
        }
        done += n;
    }
    Ok(())
}

// ---------------------------------------------------------------- partition tables

fn rd_i32(b: &[u8], o: usize) -> i32 {
    i32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn rd_u32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn rd_i64(b: &[u8], o: usize) -> i64 {
    i64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}
fn rd_u64(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}
fn rd_guid(b: &[u8], o: usize) -> [u8; 16] {
    b[o..o + 16].try_into().unwrap()
}

pub fn get_layout(disk: &File) -> Res<DriveLayout> {
    let b = ioctl(disk, IOCTL_DISK_GET_DRIVE_LAYOUT_EX, None, LAYOUT_HEADER + ENTRY_SIZE * 128, "Reading the partition table")?;
    if b.len() < LAYOUT_HEADER {
        return Err(Error::msg("Reading the partition table failed: unexpected answer."));
    }
    let mut l = DriveLayout { style: rd_i32(&b, 0), ..Default::default() };
    let count = rd_i32(&b, 4).max(0) as usize;
    if l.style == 0 {
        l.mbr_signature = rd_u32(&b, 8);
    } else if l.style == 1 {
        l.gpt_disk_id = rd_guid(&b, 8);
        l.gpt_starting_usable_offset = rd_i64(&b, 24);
        l.gpt_usable_length = rd_i64(&b, 32);
        l.gpt_max_partition_count = rd_i32(&b, 40);
    }
    for i in 0..count {
        let o = LAYOUT_HEADER + i * ENTRY_SIZE;
        if o + ENTRY_SIZE > b.len() {
            break;
        }
        let mut e = LayoutEntry { offset: rd_i64(&b, o + 8), length: rd_i64(&b, o + 16), number: rd_i32(&b, o + 24), ..Default::default() };
        if l.style == 0 {
            e.mbr_type = b[o + 32];
            e.boot = b[o + 33] != 0;
            e.hidden_sectors = rd_u32(&b, o + 36);
        } else if l.style == 1 {
            e.gpt_type = rd_guid(&b, o + 32);
            e.gpt_id = rd_guid(&b, o + 48);
            e.gpt_attributes = rd_u64(&b, o + 64);
            let units: Vec<u16> = b[o + 72..o + 144].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            e.gpt_name = crate::win::from_wide(&units);
        }
        l.entries.push(e);
    }
    Ok(l)
}

pub fn set_layout(disk: &File, l: &DriveLayout) -> Res<()> {
    let mut count = l.entries.len();
    if l.style == 0 {
        // MBR layouts must contain a multiple of four entries.
        count = count.max(4);
        while count % 4 != 0 {
            count += 1;
        }
    }
    let mut b = vec![0u8; LAYOUT_HEADER + ENTRY_SIZE * count];
    b[0..4].copy_from_slice(&l.style.to_le_bytes());
    b[4..8].copy_from_slice(&(count as i32).to_le_bytes());
    if l.style == 0 {
        b[8..12].copy_from_slice(&l.mbr_signature.to_le_bytes());
    } else {
        b[8..24].copy_from_slice(&l.gpt_disk_id);
        b[24..32].copy_from_slice(&l.gpt_starting_usable_offset.to_le_bytes());
        b[32..40].copy_from_slice(&l.gpt_usable_length.to_le_bytes());
        let max = if l.gpt_max_partition_count > 0 { l.gpt_max_partition_count } else { 128 };
        b[40..44].copy_from_slice(&max.to_le_bytes());
    }
    for i in 0..count {
        let o = LAYOUT_HEADER + i * ENTRY_SIZE;
        b[o..o + 4].copy_from_slice(&l.style.to_le_bytes());
        b[o + 28] = 1; // RewritePartition
        let Some(e) = l.entries.get(i) else { continue };
        b[o + 8..o + 16].copy_from_slice(&e.offset.to_le_bytes());
        b[o + 16..o + 24].copy_from_slice(&e.length.to_le_bytes());
        b[o + 24..o + 28].copy_from_slice(&e.number.to_le_bytes());
        if l.style == 0 {
            b[o + 32] = e.mbr_type;
            b[o + 33] = e.boot as u8;
            b[o + 34] = (e.mbr_type != 0) as u8;
            b[o + 36..o + 40].copy_from_slice(&e.hidden_sectors.to_le_bytes());
        } else {
            b[o + 32..o + 48].copy_from_slice(&e.gpt_type);
            b[o + 48..o + 64].copy_from_slice(&e.gpt_id);
            b[o + 64..o + 72].copy_from_slice(&e.gpt_attributes.to_le_bytes());
            let name: Vec<u16> = e.gpt_name.encode_utf16().take(36).collect();
            for (k, u) in name.iter().enumerate() {
                b[o + 72 + k * 2..o + 74 + k * 2].copy_from_slice(&u.to_le_bytes());
            }
        }
    }
    ioctl(disk, IOCTL_DISK_SET_DRIVE_LAYOUT_EX, Some(&b), 0, "Writing the partition table")?;
    Ok(())
}

pub fn create_disk(disk: &File, style: i32, mbr_signature: u32, gpt_disk_id: &[u8; 16]) -> Res<()> {
    let mut b = vec![0u8; 24];
    b[0..4].copy_from_slice(&style.to_le_bytes());
    if style == 0 {
        b[4..8].copy_from_slice(&mbr_signature.to_le_bytes());
    } else {
        b[4..20].copy_from_slice(gpt_disk_id);
        b[20..24].copy_from_slice(&128i32.to_le_bytes());
    }
    ioctl(disk, IOCTL_DISK_CREATE_DISK, Some(&b), 0, "Initialising the target disk")?;
    Ok(())
}

pub fn delete_layout(disk: &File) {
    let _ = try_ioctl(disk, IOCTL_DISK_DELETE_DRIVE_LAYOUT, None, None);
}

// ---------------------------------------------------------------- NTFS used-space map

/// (cluster size, total clusters).
pub fn ntfs_info(volume: &File) -> Res<(i64, i64)> {
    let b = ioctl(volume, FSCTL_GET_NTFS_VOLUME_DATA, None, 512, "Reading the NTFS details")?;
    Ok((rd_u32(&b, 44) as i64, rd_i64(&b, 16)))
}

pub fn read_volume_bitmap(volume: &File, total_clusters: i64, mut on_chunk: impl FnMut(i64, &[u8], i64)) -> Res<()> {
    let mut start = 0i64;
    let mut output = vec![0u8; 16 + 1024 * 1024];
    while start < total_clusters {
        let input = start.to_le_bytes();
        let (ok, returned, err) = try_ioctl(volume, FSCTL_GET_VOLUME_BITMAP, Some(&input), Some(&mut output));
        if !ok && err != ERROR_MORE_DATA {
            return Err(Error::msg(format!("Reading the used-space map failed: {}", win_err(err))));
        }
        let out_start = rd_i64(&output, 0);
        let bitmap_size = rd_i64(&output, 8);
        let bits = ((returned as i64 - 16) * 8).min(bitmap_size);
        if bits <= 0 {
            break;
        }
        let bytes = ((bits + 7) / 8) as usize;
        on_chunk(out_start, &output[16..16 + bytes], bits);
        start = out_start + bits;
        if ok {
            break;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- volumes → disks

/// (disk number, offset, length) of each piece of a volume.
pub fn volume_extents(volume_path: &str) -> Res<Vec<(i32, i64, i64)>> {
    let h = open(volume_path.trim_end_matches('\\'), false)?;
    let b = ioctl(&h, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, None, 8 + 24 * 16, "Reading volume extents")?;
    let count = rd_i32(&b, 0).max(0) as usize;
    let mut list = Vec::new();
    for i in 0..count {
        let o = 8 + i * 24;
        if o + 24 > b.len() {
            break;
        }
        list.push((rd_i32(&b, o), rd_i64(&b, o + 8), rd_i64(&b, o + 16)));
    }
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guid_round_trip() {
        let s = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b";
        assert_eq!(guid_to_string(&guid_from_string(s)), s);
    }
}
