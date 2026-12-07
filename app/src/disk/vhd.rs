//! Dynamic VHD files (same format as 2.x): each partition image is a small virtual disk holding
//! one partition, so Windows can mount it. Empty 2 MB blocks aren't stored.

use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::util::{Error, Res};

pub const BLOCK: usize = 2 * 1024 * 1024;
pub const MAX_SIZE: i64 = 2040 * 1024 * 1024 * 1024;
/// Where the partition starts inside the virtual disk (the first block holds a small MBR).
pub const PARTITION_START: i64 = BLOCK as i64;
const BAT_OFFSET: u64 = 1536;
const SECTORS_PER_BLOCK: u64 = (BLOCK / 512) as u64;

pub fn round_up(v: i64, m: i64) -> i64 {
    (v + m - 1) / m * m
}

pub fn wrapped_size(partition_length: i64) -> i64 {
    round_up(PARTITION_START + partition_length, BLOCK as i64)
}

/// The MBR at the start of the virtual disk: one partition, starting at 2 MB.
pub fn wrapper_mbr(partition_length: i64, kind: u8) -> [u8; 512] {
    let mut s = [0u8; 512];
    let sig: [u8; 4] = rand::random();
    s[440..444].copy_from_slice(&sig);
    let e = 446;
    s[e] = 0;
    s[e + 1..e + 4].copy_from_slice(&[0xFE, 0xFF, 0xFF]);
    s[e + 4] = kind;
    s[e + 5..e + 8].copy_from_slice(&[0xFE, 0xFF, 0xFF]);
    s[e + 8..e + 12].copy_from_slice(&((PARTITION_START / 512) as u32).to_le_bytes());
    s[e + 12..e + 16].copy_from_slice(&((partition_length / 512) as u32).to_le_bytes());
    s[510] = 0x55;
    s[511] = 0xAA;
    s
}

fn checksum(data: &[u8]) -> u32 {
    !data.iter().fold(0u32, |a, &b| a.wrapping_add(b as u32))
}

pub struct VhdWriter {
    f: BufWriter<File>,
    size: i64,
    bat: Vec<u32>,
    hash: Sha256,
    id: [u8; 16],
    next_sector: u64,
    last_index: i64,
}

impl VhdWriter {
    pub fn create(path: &Path, size: i64) -> Res<VhdWriter> {
        if size % BLOCK as i64 != 0 {
            return Err(Error::msg("The image size must be a multiple of the block size."));
        }
        if size > MAX_SIZE {
            return Err(Error::msg("Partitions larger than 2 TB can't be imaged yet."));
        }
        let blocks = (size / BLOCK as i64) as usize;
        let next_sector = (BAT_OFFSET + round_up(blocks as i64 * 4, 512) as u64) / 512;
        let f = File::create(path)?;
        Ok(VhdWriter { f: BufWriter::with_capacity(1 << 20, f), size, bat: vec![0xFFFF_FFFF; blocks], hash: Sha256::new(), id: rand::random(), next_sector, last_index: -1 })
    }

    /// Writes block `index` (blocks must come in order; all-zero blocks aren't stored).
    pub fn write_block(&mut self, index: i64, block: &[u8]) -> Res<()> {
        if block.len() != BLOCK {
            return Err(Error::msg("Blocks must be exactly 2 MB."));
        }
        if index <= self.last_index || index as usize >= self.bat.len() {
            return Err(Error::msg("Blocks must be written in order."));
        }
        self.last_index = index;
        if block.iter().all(|&b| b == 0) {
            return Ok(());
        }
        self.bat[index as usize] = self.next_sector as u32;
        self.f.seek(SeekFrom::Start(self.next_sector * 512))?;
        self.f.write_all(&[0xFFu8; 512])?; // sector bitmap: all present
        self.f.write_all(block)?;
        self.next_sector += 1 + SECTORS_PER_BLOCK;
        self.hash.update(index.to_le_bytes());
        self.hash.update(block);
        Ok(())
    }

    /// Writes the footer, header and block table; returns the hash of the data.
    pub fn complete(mut self) -> Res<String> {
        let footer = self.footer();
        self.f.seek(SeekFrom::Start(self.next_sector * 512))?;
        self.f.write_all(&footer)?;
        self.f.seek(SeekFrom::Start(0))?;
        self.f.write_all(&footer)?;
        self.f.seek(SeekFrom::Start(512))?;
        self.f.write_all(&self.dynamic_header())?;
        let mut bat = vec![0xFFu8; round_up(self.bat.len() as i64 * 4, 512) as usize];
        for (i, v) in self.bat.iter().enumerate() {
            bat[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
        }
        self.f.seek(SeekFrom::Start(BAT_OFFSET))?;
        self.f.write_all(&bat)?;
        self.f.flush()?;
        self.f.get_ref().sync_all()?;
        Ok(hex::encode_upper(self.hash.finalize_reset()))
    }

    fn footer(&self) -> [u8; 512] {
        let mut f = [0u8; 512];
        f[0..8].copy_from_slice(b"conectix");
        f[8..12].copy_from_slice(&2u32.to_be_bytes());
        f[12..16].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        f[16..24].copy_from_slice(&512u64.to_be_bytes());
        let stamp = (chrono::Utc::now().timestamp() - 946_684_800).max(0) as u32;
        f[24..28].copy_from_slice(&stamp.to_be_bytes());
        f[28..32].copy_from_slice(b"vltl");
        f[32..36].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        f[36..40].copy_from_slice(b"Wi2k");
        f[40..48].copy_from_slice(&(self.size as u64).to_be_bytes());
        f[48..56].copy_from_slice(&(self.size as u64).to_be_bytes());
        f[56..60].copy_from_slice(&geometry(self.size).to_be_bytes());
        f[60..64].copy_from_slice(&3u32.to_be_bytes()); // dynamic disk
        f[68..84].copy_from_slice(&self.id);
        let c = checksum(&f);
        f[64..68].copy_from_slice(&c.to_be_bytes());
        f
    }

    fn dynamic_header(&self) -> [u8; 1024] {
        let mut h = [0u8; 1024];
        h[0..8].copy_from_slice(b"cxsparse");
        h[8..16].copy_from_slice(&u64::MAX.to_be_bytes());
        h[16..24].copy_from_slice(&BAT_OFFSET.to_be_bytes());
        h[24..28].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        h[28..32].copy_from_slice(&(self.bat.len() as u32).to_be_bytes());
        h[32..36].copy_from_slice(&(BLOCK as u32).to_be_bytes());
        let c = checksum(&h);
        h[36..40].copy_from_slice(&c.to_be_bytes());
        h
    }
}

fn geometry(size: i64) -> u32 {
    let mut total = size / 512;
    if total > 65535 * 16 * 255 {
        total = 65535 * 16 * 255;
    }
    let (mut spt, mut heads, mut cth);
    if total >= 65535 * 16 * 63 {
        spt = 255;
        heads = 16;
        cth = total / spt;
    } else {
        spt = 17;
        cth = total / spt;
        heads = (cth + 1023) / 1024;
        if heads < 4 {
            heads = 4;
        }
        if cth >= heads * 1024 || heads > 16 {
            spt = 31;
            heads = 16;
            cth = total / spt;
        }
        if cth >= heads * 1024 {
            spt = 63;
            heads = 16;
            cth = total / spt;
        }
    }
    let cylinders = (cth / heads).min(65535);
    ((cylinders << 16) | (heads << 8) | spt) as u32
}

pub struct VhdReader {
    f: File,
    pub size: i64,
    bat: Vec<u32>,
}

impl VhdReader {
    pub fn open(path: &Path) -> Res<VhdReader> {
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let mut f = File::open(path).map_err(|_| Error::msg(format!("The image file {name} is missing.")))?;
        let len = f.metadata()?.len();
        if len < 1536 {
            return Err(Error::msg(format!("{name} isn't a valid image file.")));
        }
        let mut footer = [0u8; 512];
        f.seek(SeekFrom::Start(len - 512))?;
        f.read_exact(&mut footer)?;
        if &footer[0..8] != b"conectix" {
            return Err(Error::msg(format!("{name} isn't a valid image file.")));
        }
        if u32::from_be_bytes(footer[60..64].try_into().unwrap()) != 3 {
            return Err(Error::msg(format!("{name} isn't a Flash Backup image.")));
        }
        let size = u64::from_be_bytes(footer[48..56].try_into().unwrap()) as i64;
        let mut dyn_header = [0u8; 1024];
        f.seek(SeekFrom::Start(u64::from_be_bytes(footer[16..24].try_into().unwrap())))?;
        f.read_exact(&mut dyn_header)?;
        let bat_offset = u64::from_be_bytes(dyn_header[16..24].try_into().unwrap());
        let entries = u32::from_be_bytes(dyn_header[28..32].try_into().unwrap()) as usize;
        if u32::from_be_bytes(dyn_header[32..36].try_into().unwrap()) as usize != BLOCK {
            return Err(Error::msg(format!("{name} uses an unsupported block size.")));
        }
        let mut raw = vec![0u8; entries * 4];
        f.seek(SeekFrom::Start(bat_offset))?;
        f.read_exact(&mut raw)?;
        let bat = raw.chunks(4).map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]])).collect();
        Ok(VhdReader { f, size, bat })
    }

    pub fn block_count(&self) -> i64 {
        self.bat.len() as i64
    }

    pub fn is_allocated(&self, i: i64) -> bool {
        i >= 0 && (i as usize) < self.bat.len() && self.bat[i as usize] != 0xFFFF_FFFF
    }

    pub fn allocated_blocks(&self) -> i64 {
        self.bat.iter().filter(|&&b| b != 0xFFFF_FFFF).count() as i64
    }

    pub fn read_block(&mut self, i: i64, buf: &mut [u8]) -> Res<()> {
        if !self.is_allocated(i) {
            buf[..BLOCK].fill(0);
            return Ok(());
        }
        self.f.seek(SeekFrom::Start(self.bat[i as usize] as u64 * 512 + 512))?; // skip the sector bitmap
        self.f.read_exact(&mut buf[..BLOCK])?;
        Ok(())
    }

    /// Hash of the stored blocks (to compare with the one saved when the image was made).
    pub fn compute_hash(&mut self, mut on_block: impl FnMut(i64) -> Res<()>) -> Res<String> {
        let mut h = Sha256::new();
        let mut buf = vec![0u8; BLOCK];
        for i in 0..self.bat.len() as i64 {
            if !self.is_allocated(i) {
                continue;
            }
            self.read_block(i, &mut buf)?;
            h.update(i.to_le_bytes());
            h.update(&buf);
            on_block(BLOCK as i64)?;
        }
        Ok(hex::encode_upper(h.finalize()))
    }
}
