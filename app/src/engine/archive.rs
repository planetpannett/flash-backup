//! The zip backup format.
//!
//! Every backup is an ordinary zip file (7-Zip and Windows can open it; encrypted ones need
//! 7-Zip). Flash Backup 1.0 adds `_vaultline/index.json`, listing every file the backup point
//! contains and which zip holds its data. A full backup holds everything itself; an incremental
//! one only holds what changed and points at older zips of the same task for the rest. The zip
//! comment (never encrypted) names the zips a backup depends on, so clean-up never deletes a
//! file another backup still needs.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
use serde::{Deserialize, Serialize};
use zip::ZipArchive;

use crate::util::{Error, Res, INDEX_ENTRY, META_FOLDER};

pub type Zip = ZipArchive<BufReader<File>>;

pub fn open(path: &Path) -> Res<Zip> {
    let f = File::open(path).map_err(|e| Error::msg(format!("Couldn't open {}: {}", path.display(), crate::util::io_message(&e))))?;
    Ok(ZipArchive::new(BufReader::with_capacity(1 << 16, f))?)
}

/// One file in a backup point.
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct IndexFile {
    /// Path inside the zip ("Documents/report.docx").
    pub p: String,
    /// Size in bytes.
    pub s: i64,
    /// Last change, as Unix seconds (used to spot changed files).
    pub m: i64,
    /// Zip file (name only, same folder) that holds the data; empty = this zip.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub z: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Index {
    pub version: i32,
    /// "Full" or "Incremental".
    #[serde(rename = "type")]
    pub kind: String,
    /// False when the run stopped part-way (the next run adds what's missing).
    pub complete: bool,
    pub files: Vec<IndexFile>,
    /// Empty folders.
    pub folders: Vec<String>,
}

/// What the (unencrypted) zip comment says.
#[derive(Clone, Debug, Default)]
pub struct ZipInfo {
    pub kind: String,
    pub refs: Vec<String>,
}

pub fn make_comment(kind: &str, refs: &[String]) -> String {
    format!("Flash Backup 1;type={};refs={}", kind, refs.join("|"))
}

pub fn parse_comment(c: &[u8]) -> Option<ZipInfo> {
    let s = String::from_utf8_lossy(c);
    if !s.starts_with("Flash Backup") {
        return None;
    }
    let mut info = ZipInfo::default();
    for part in s.split(';').skip(1) {
        if let Some(v) = part.strip_prefix("type=") {
            info.kind = v.to_string();
        } else if let Some(v) = part.strip_prefix("refs=") {
            info.refs = v.split('|').filter(|x| !x.is_empty()).map(String::from).collect();
        }
    }
    Some(info)
}

pub fn read_comment(path: &Path) -> Option<ZipInfo> {
    let z = open(path).ok()?;
    parse_comment(z.comment())
}

/// Later backups in the same folder that still need files stored in `zip_path`.
pub fn dependents_of(zip_path: &str) -> Vec<PathBuf> {
    let p = Path::new(zip_path);
    let Some(name) = p.file_name().map(|n| n.to_string_lossy().to_lowercase()) else { return vec![] };
    let Some(dir) = p.parent() else { return vec![] };
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    rd.flatten()
        .map(|e| e.path())
        .filter(|x| x != p && x.extension().map(|e| e.eq_ignore_ascii_case("zip")).unwrap_or(false))
        .filter(|x| read_comment(x).map(|i| i.refs.iter().any(|r| r.to_lowercase() == name)).unwrap_or(false))
        .collect()
}

/// Reads a backup's index, if it has one (backups from 2.x don't).
pub fn read_index(zip: &mut Zip, password: Option<&str>) -> Res<Option<Index>> {
    if zip.index_for_name(INDEX_ENTRY).is_none() {
        return Ok(None);
    }
    let mut text = String::new();
    {
        let mut f = match password {
            Some(pw) if !pw.is_empty() => zip.by_name_decrypt(INDEX_ENTRY, pw.as_bytes())?,
            _ => match zip.by_name(INDEX_ENTRY) {
                Ok(f) => f,
                Err(zip::result::ZipError::UnsupportedArchive(_)) | Err(zip::result::ZipError::InvalidPassword) => {
                    return Err(Error::msg("This backup is encrypted. Enter its password."))
                }
                Err(e) => return Err(e.into()),
            },
        };
        f.read_to_string(&mut text)?;
    }
    Ok(Some(serde_json::from_str(&text)?))
}

pub fn is_encrypted(zip: &mut Zip) -> bool {
    (0..zip.len()).any(|i| zip.by_index_raw(i).map(|f| f.encrypted()).unwrap_or(false))
}

/// zip date → local time.
pub fn zip_time(d: Option<zip::DateTime>) -> Option<DateTime<Local>> {
    let d = d?;
    let n = NaiveDateTime::new(
        chrono::NaiveDate::from_ymd_opt(d.year() as i32, d.month() as u32, d.day() as u32)?,
        chrono::NaiveTime::from_hms_opt(d.hour() as u32, d.minute() as u32, d.second() as u32)?,
    );
    Local.from_local_datetime(&n).earliest()
}

/// Local time → zip date (zip can't store dates before 1980).
pub fn to_zip_time(t: std::time::SystemTime) -> zip::DateTime {
    let local: DateTime<Local> = t.into();
    let n = local.naive_local();
    let n = if n.and_utc().timestamp() < 315_532_800 + 86_400 {
        NaiveDateTime::parse_from_str("1980-01-02 00:00:00", "%Y-%m-%d %H:%M:%S").unwrap()
    } else {
        n
    };
    zip::DateTime::try_from(n).unwrap_or_default()
}

/// One file or folder of a backup point, with where its data is.
#[derive(Clone, Debug)]
pub struct ViewEntry {
    pub path: String,
    pub size: i64,
    pub modified: Option<DateTime<Local>>,
    pub is_folder: bool,
    /// The zip holding the data.
    pub zip: PathBuf,
}

/// Everything a backup point contains, whether it's a full, incremental or 2.x backup.
pub struct View {
    pub entries: Vec<ViewEntry>,
    pub index: Option<Index>,
    pub encrypted: bool,
}

impl View {
    pub fn load(zip_path: &Path, password: Option<&str>) -> Res<View> {
        let mut zip = open(zip_path)?;
        let encrypted = is_encrypted(&mut zip);
        if encrypted && password.map(|p| p.is_empty()).unwrap_or(true) {
            return Err(Error::msg("This backup is encrypted. Enter its password."));
        }
        let index = read_index(&mut zip, password)?;
        let dir = zip_path.parent().unwrap_or(Path::new("."));
        let mut entries = Vec::new();
        if let Some(ix) = &index {
            // Modified times come from the zips themselves (the index keeps Unix seconds).
            for f in &ix.files {
                let holder = if f.z.is_empty() { zip_path.to_path_buf() } else { dir.join(&f.z) };
                entries.push(ViewEntry {
                    path: f.p.clone(),
                    size: f.s,
                    modified: Local.timestamp_opt(f.m, 0).single(),
                    is_folder: false,
                    zip: holder,
                });
            }
            for d in &ix.folders {
                entries.push(ViewEntry { path: d.clone(), size: 0, modified: None, is_folder: true, zip: zip_path.to_path_buf() });
            }
        } else {
            for i in 0..zip.len() {
                let f = zip.by_index_raw(i)?;
                let name = f.name()?.replace('\\', "/");
                if name.starts_with(META_FOLDER) {
                    continue;
                }
                let is_dir = name.ends_with('/');
                entries.push(ViewEntry {
                    path: name.trim_end_matches('/').to_string(),
                    size: f.size() as i64,
                    modified: zip_time(f.last_modified()),
                    is_folder: is_dir,
                    zip: zip_path.to_path_buf(),
                });
            }
        }
        Ok(View { entries, index, encrypted })
    }

    /// Zips this point needs that are missing (an incremental whose older backups were deleted).
    pub fn missing_zips(&self) -> Vec<PathBuf> {
        let mut seen = HashSet::new();
        self.entries
            .iter()
            .filter(|e| seen.insert(e.zip.clone()))
            .filter(|e| !e.zip.exists())
            .map(|e| e.zip.clone())
            .collect()
    }

    /// The files under `items` ("folder/" means a folder); all files when `items` is empty.
    pub fn select(&self, items: &[String]) -> Vec<&ViewEntry> {
        if items.is_empty() {
            return self.entries.iter().collect();
        }
        let folders: Vec<String> = items.iter().filter(|i| i.ends_with('/')).map(|i| i.to_lowercase()).collect();
        let files: HashSet<String> = items.iter().filter(|i| !i.ends_with('/')).map(|i| i.to_lowercase()).collect();
        self.entries
            .iter()
            .filter(|e| {
                let p = e.path.to_lowercase();
                files.contains(&p) || folders.iter().any(|f| p.starts_with(f.as_str()) || format!("{p}/") == *f)
            })
            .collect()
    }

    /// Children of `folder` ("" = top), as folders and files with totals.
    pub fn browse(&self, folder: &str) -> Vec<crate::model::ArchiveNode> {
        let prefix = if folder.is_empty() { String::new() } else { format!("{}/", folder.trim_end_matches('/')) };
        let lower = prefix.to_lowercase();
        let mut dirs: BTreeMap<String, (i64, i64, Option<DateTime<Local>>)> = BTreeMap::new();
        let mut files = Vec::new();
        for e in &self.entries {
            if !e.path.to_lowercase().starts_with(&lower) || e.path.len() == prefix.len() {
                continue;
            }
            let rest = &e.path[prefix.len()..];
            match rest.find('/') {
                Some(i) => {
                    let d = dirs.entry(rest[..i].to_string()).or_default();
                    if !e.is_folder {
                        d.0 += e.size;
                        d.1 += 1;
                        if e.modified > d.2 {
                            d.2 = e.modified;
                        }
                    }
                }
                None if e.is_folder => {
                    dirs.entry(rest.to_string()).or_default();
                }
                None => files.push(crate::model::ArchiveNode {
                    name: rest.to_string(),
                    path: e.path.clone(),
                    is_folder: false,
                    size: e.size,
                    file_count: 1,
                    modified: e.modified,
                }),
            }
        }
        let mut out: Vec<crate::model::ArchiveNode> = dirs
            .into_iter()
            .map(|(name, (size, count, modified))| crate::model::ArchiveNode {
                path: format!("{prefix}{name}/"),
                name,
                is_folder: true,
                size,
                file_count: count,
                modified,
            })
            .collect();
        files.sort_by_key(|f| f.name.to_lowercase());
        out.extend(files);
        out
    }
}

/// Opens zips on demand and reads files out of them (one handle per zip).
pub struct Reader {
    zips: HashMap<PathBuf, Zip>,
    password: Option<String>,
}

impl Reader {
    pub fn new(password: Option<&str>) -> Self {
        Reader { zips: HashMap::new(), password: password.filter(|p| !p.is_empty()).map(String::from) }
    }

    /// Calls `f` with a reader for one file's data.
    pub fn with_file<T>(&mut self, zip_path: &Path, name: &str, f: impl FnOnce(&mut dyn Read) -> Res<T>) -> Res<T> {
        if !self.zips.contains_key(zip_path) {
            let z = open(zip_path).map_err(|_| {
                Error::msg(format!(
                    "{} is missing, so files stored in it can't be restored.",
                    zip_path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
                ))
            })?;
            self.zips.insert(zip_path.to_path_buf(), z);
        }
        let zip = self.zips.get_mut(zip_path).unwrap();
        let mut file = match &self.password {
            Some(pw) => zip.by_name_decrypt(name, pw.as_bytes()),
            None => zip.by_name(name),
        }
        .map_err(|e| match e {
            zip::result::ZipError::FileNotFound => Error::msg(format!("'{name}' isn't in {}.", zip_path.display())),
            zip::result::ZipError::UnsupportedArchive(m) if m.contains("assword") => {
                Error::msg("This backup is encrypted. Enter its password.")
            }
            other => Error::from(other),
        })?;
        f(&mut file)
    }
}

/// Every zip a backup point depends on, including itself (for clean-up).
pub fn chain_of(zip_path: &Path) -> Vec<PathBuf> {
    let mut out = vec![zip_path.to_path_buf()];
    if let Some(info) = read_comment(zip_path) {
        let dir = zip_path.parent().unwrap_or(Path::new("."));
        out.extend(info.refs.iter().map(|r| dir.join(r)));
    }
    out
}
