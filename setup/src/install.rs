//! What Flash Backup Setup does: finds what's installed already (this setup, the earlier Inno
//! setup, a copy installed with Install.cmd, or Vaultline, the app's earlier name), stops the app
//! and its service, removes the older copy, keeps your tasks and history, copies the new files,
//! sets up the background service, shortcuts and start-up, and adds the Apps entry. Also the
//! uninstaller, and packing the published app into the setup exe.
use crate::shell;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use winreg::enums::*;
use winreg::RegKey;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const APP_NAME: &str = "Flash Backup";
pub const APP_EXE: &str = "FlashBackup.exe";
/// The separate service program of the 2.x (C#) versions. 1.0 is one program: FlashBackup.exe --service.
pub const LEGACY_SERVICE_EXE: &str = "FlashBackup.Service.exe";
pub const UNINSTALLER: &str = "uninstall.exe";
/// Lists every file setup put in the install folder, so uninstall removes exactly those.
const FILE_LIST: &str = "uninstall-files.txt";
pub const APP_ID: &str = "FlashBackup.App";
pub const LNK_NAME: &str = "Flash Backup.lnk";
const DESCRIPTION: &str = "Backup, sync and restore";
const SERVICE: &str = "FlashBackup";
/// The app's sign-in task (made by FlashBackup.exe --register-startup)
const STARTUP_TASK: &str = "Flash Backup";
/// The app's earlier name
const LEGACY: &str = "Vaultline";

const UNINSTALL_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall";
/// This setup's Apps & features entry (all users)
pub const ARP_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\FlashBackup";
/// The earlier Inno Setup installer's entry (its AppId)
const INNO_ID: &str = "{6F0C2A9E-3B7D-4E51-A8C4-2D9F1B7E5A30}_is1";
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

const MAGIC: &[u8; 8] = b"FBSETUP1";

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn program_files() -> PathBuf {
    std::env::var("ProgramW6432")
        .or_else(|_| std::env::var("ProgramFiles"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("C:\\Program Files"))
}

fn program_data() -> PathBuf {
    std::env::var("ProgramData").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("C:\\ProgramData"))
}

/// Tasks, history, settings and logs.
pub fn data_dir() -> PathBuf {
    program_data().join(APP_NAME)
}

fn legacy_data_dir() -> PathBuf {
    program_data().join(LEGACY)
}

pub fn default_dir() -> PathBuf {
    program_files().join(APP_NAME)
}

// =============================================================================== payload

pub struct PayloadFile {
    /// Path inside the install folder, e.g. "FlashBackup.exe"
    pub name: String,
    pub data: Vec<u8>,
}

/// The published Flash Backup files (carried, compressed, inside the setup) and the setup
/// program on its own (which becomes uninstall.exe).
pub struct Payload {
    pub files: Vec<PayloadFile>,
    pub stub: Vec<u8>,
}

impl Payload {
    pub fn total_bytes(&self) -> usize {
        self.files.iter().map(|f| f.data.len()).sum::<usize>() + self.stub.len()
    }

    /// The app packed into this setup (None if this exe has nothing packed into it).
    pub fn load() -> Result<Option<Payload>, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let bytes = std::fs::read(&exe).map_err(|e| format!("couldn't read {}: {e}", exe.display()))?;
        let (stub_len, packed) = split(&bytes);
        let Some(range) = packed else { return Ok(None) };
        let files = unpack(&bytes[range])?;
        Ok(Some(Payload { files, stub: bytes[..stub_len].to_vec() }))
    }
}

/// Split an exe into (program, packed files) – the files sit at the end, followed by their
/// length and "FBSETUP1".
fn split(bytes: &[u8]) -> (usize, Option<std::ops::Range<usize>>) {
    let n = bytes.len();
    if n >= 16 && &bytes[n - 8..] == MAGIC {
        let mut len = [0u8; 8];
        len.copy_from_slice(&bytes[n - 16..n - 8]);
        let len = u64::from_le_bytes(len) as usize;
        if len > 0 && len <= n - 16 {
            let start = n - 16 - len;
            return (start, Some(start..n - 16));
        }
    }
    (n, None)
}

/// Archive layout (then deflate-compressed): file count (u32), and for each file the name length
/// (u32), the name (UTF-8), the data length (u64) and the data.
fn unpack(packed: &[u8]) -> Result<Vec<PayloadFile>, String> {
    let mut raw = Vec::new();
    DeflateDecoder::new(packed).read_to_end(&mut raw).map_err(|e| format!("the packed files are damaged: {e}"))?;
    let mut r = Reader { data: &raw, pos: 0 };
    let count = r.u32()? as usize;
    let mut files = Vec::with_capacity(count);
    for _ in 0..count {
        let name_len = r.u32()? as usize;
        let name = String::from_utf8(r.take(name_len)?.to_vec()).map_err(|_| "a packed file name isn't valid".to_string())?;
        let data_len = r.u64()? as usize;
        let data = r.take(data_len)?.to_vec();
        if name.contains("..") || name.starts_with(['\\', '/']) || name.contains(':') {
            return Err(format!("unexpected file name in the setup: {name}"));
        }
        files.push(PayloadFile { name, data });
    }
    Ok(files)
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.pos + n > self.data.len() {
            return Err("the packed files are incomplete".into());
        }
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    fn u32(&mut self) -> Result<u32, String> {
        let mut b = [0u8; 4];
        b.copy_from_slice(self.take(4)?);
        Ok(u32::from_le_bytes(b))
    }

    fn u64(&mut self) -> Result<u64, String> {
        let mut b = [0u8; 8];
        b.copy_from_slice(self.take(8)?);
        Ok(u64::from_le_bytes(b))
    }
}

fn collect(dir: &Path, base: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("couldn't read {}: {e}", dir.display()))?;
    for e in rd.flatten() {
        let path = e.path();
        if path.is_dir() {
            collect(&path, base, out)?;
        } else {
            let name = path.strip_prefix(base).map_err(|e| e.to_string())?.to_string_lossy().replace('/', "\\");
            if name.to_lowercase().ends_with(".pdb") {
                continue;
            }
            out.push((name, path));
        }
    }
    Ok(())
}

/// `FlashBackupSetup.exe --pack <publish folder> <out.exe>`: this program + every file in the
/// folder = the setup. Returns (files, setup size).
pub fn pack(folder: &Path, out: &Path) -> Result<(usize, usize), String> {
    let mut list = Vec::new();
    collect(folder, folder, &mut list)?;
    list.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    if !list.iter().any(|(n, _)| n.eq_ignore_ascii_case(APP_EXE)) {
        return Err(format!("{} isn't in {} – build Flash Backup first", APP_EXE, folder.display()));
    }

    let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
    let io = |e: std::io::Error| e.to_string();
    enc.write_all(&(list.len() as u32).to_le_bytes()).map_err(io)?;
    for (name, path) in &list {
        let data = std::fs::read(path).map_err(|e| format!("couldn't read {}: {e}", path.display()))?;
        enc.write_all(&(name.len() as u32).to_le_bytes()).map_err(io)?;
        enc.write_all(name.as_bytes()).map_err(io)?;
        enc.write_all(&(data.len() as u64).to_le_bytes()).map_err(io)?;
        enc.write_all(&data).map_err(io)?;
    }
    let packed = enc.finish().map_err(io)?;

    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let me = std::fs::read(&exe).map_err(|e| format!("couldn't read {}: {e}", exe.display()))?;
    let (stub_len, _) = split(&me);
    let mut data = Vec::with_capacity(stub_len + packed.len() + 16);
    data.extend_from_slice(&me[..stub_len]);
    data.extend_from_slice(&packed);
    data.extend_from_slice(&(packed.len() as u64).to_le_bytes());
    data.extend_from_slice(MAGIC);
    if let Some(parent) = out.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(out, &data).map_err(|e| format!("couldn't write {}: {e}", out.display()))?;
    Ok((list.len(), data.len()))
}

// =============================================================================== finding older copies

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Root {
    Machine64,
    Machine32,
    User,
}

impl Root {
    fn open(self, path: &str) -> Option<RegKey> {
        let (hive, view) = match self {
            Root::User => (HKEY_CURRENT_USER, 0),
            Root::Machine64 => (HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY),
            Root::Machine32 => (HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY),
        };
        RegKey::predef(hive).open_subkey_with_flags(path, KEY_READ | view).ok()
    }
}

const ROOTS: [Root; 3] = [Root::Machine64, Root::Machine32, Root::User];

#[derive(Clone, Debug)]
pub struct InnoInstall {
    pub root: Root,
    pub version: String,
    pub location: Option<PathBuf>,
    pub uninstaller: Option<PathBuf>,
}

/// Everything setup found about what's installed already.
#[derive(Clone, Debug, Default)]
pub struct Found {
    /// installed by this setup before: (version, folder)
    pub ours: Option<(String, Option<PathBuf>)>,
    /// installed by the earlier Inno setup (FlashBackup-Setup.exe)
    pub inno: Vec<InnoInstall>,
    /// installed with Install.cmd (no Apps entry)
    pub script_dir: Option<PathBuf>,
    /// Vaultline's program folder
    pub vaultline_dir: Option<PathBuf>,
    pub vaultline_service: bool,
    /// Vaultline's tasks and history are waiting to be moved (and Flash Backup has none yet)
    pub vaultline_data: bool,
    /// The Flash Backup service is installed
    pub service: bool,
    /// Flash Backup starts at sign-in
    pub startup: bool,
}

fn text(key: &RegKey, name: &str) -> Option<String> {
    key.get_value::<String, _>(name).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn folder(s: Option<String>) -> Option<PathBuf> {
    s.map(|s| PathBuf::from(s.trim().trim_matches('"').trim_end_matches(['\\', '/'])))
        .filter(|p| !p.as_os_str().is_empty())
}

/// `"C:\path\Program.exe" /args` -> C:\path\Program.exe
fn exe_of_command(cmd: &str) -> PathBuf {
    let c = cmd.trim();
    let exe = if let Some(rest) = c.strip_prefix('"') {
        rest.split('"').next().unwrap_or("")
    } else {
        c.split(' ').next().unwrap_or("")
    };
    PathBuf::from(exe)
}

/// Same folder? (case-insensitive, ignores a trailing backslash)
pub fn same_dir(a: &Path, b: &Path) -> bool {
    let n = |p: &Path| p.to_string_lossy().trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase();
    n(a) == n(b)
}

fn service_exists(name: &str) -> bool {
    shell::run_hidden("sc.exe", &["query", name]) == Some(0)
}

fn task_exists(name: &str) -> bool {
    shell::run_hidden("schtasks.exe", &["/Query", "/TN", name]) == Some(0)
}

impl Found {
    pub fn detect() -> Found {
        let mut f = Found::default();

        if let Some(k) = Root::Machine64.open(ARP_KEY) {
            let version = text(&k, "DisplayVersion").unwrap_or_default();
            f.ours = Some((version, folder(text(&k, "InstallLocation"))));
        }

        let inno_path = format!("{UNINSTALL_KEY}\\{INNO_ID}");
        for root in ROOTS {
            let Some(k) = root.open(&inno_path) else { continue };
            let location = folder(text(&k, "InstallLocation"));
            if f.inno.iter().any(|i| match (&i.location, &location) {
                (Some(a), Some(b)) => same_dir(a, b),
                _ => false,
            }) {
                continue; // the same install seen through two registry views
            }
            f.inno.push(InnoInstall {
                root,
                version: text(&k, "DisplayVersion").unwrap_or_default(),
                location,
                uninstaller: text(&k, "UninstallString").map(|s| exe_of_command(&s)),
            });
        }

        let script = default_dir();
        let mut known: Vec<PathBuf> = f.inno.iter().filter_map(|i| i.location.clone()).collect();
        if let Some((_, Some(dir))) = &f.ours {
            known.push(dir.clone());
        }
        if script.join(APP_EXE).is_file() && !known.iter().any(|k| same_dir(k, &script)) {
            f.script_dir = Some(script);
        }

        let vaultline = program_files().join(LEGACY);
        if vaultline.join(format!("{LEGACY}.exe")).is_file() {
            f.vaultline_dir = Some(vaultline);
        }
        f.vaultline_service = service_exists(LEGACY);
        f.vaultline_data = legacy_data_dir().is_dir() && !data_dir().is_dir();
        f.service = service_exists(SERVICE);
        f.startup = task_exists(STARTUP_TASK);
        f
    }

    /// The version that's installed now, if any.
    pub fn previous_version(&self) -> Option<String> {
        self.ours
            .as_ref()
            .map(|o| o.0.clone())
            .or_else(|| self.inno.first().map(|i| i.version.clone()))
            .map(|v| if v.is_empty() { "An earlier version".into() } else { v })
    }

    /// The folder the installed version lives in.
    pub fn previous_location(&self) -> Option<PathBuf> {
        self.ours
            .as_ref()
            .and_then(|o| o.1.clone())
            .or_else(|| self.inno.iter().find_map(|i| i.location.clone()))
            .or_else(|| self.script_dir.clone())
    }

    pub fn has_vaultline(&self) -> bool {
        self.vaultline_dir.is_some() || self.vaultline_service || self.vaultline_data
    }

    pub fn anything(&self) -> bool {
        self.ours.is_some() || !self.inno.is_empty() || self.script_dir.is_some() || self.has_vaultline() || self.service
    }

    /// The blue notice on the welcome page.
    pub fn notice(&self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(v) = self.previous_version() {
            parts.push(if v == VERSION {
                format!(
                    "{APP_NAME} {v} is already installed. Setup will close it, stop the background service and install {VERSION} again."
                )
            } else {
                format!(
                    "{APP_NAME} {v} is already installed. Setup will close it, stop the background service and update it to {VERSION}."
                )
            });
        } else if self.script_dir.is_some() {
            parts.push(format!(
                "{APP_NAME} is already installed (with Install.cmd). Setup will close it, stop the background service and update it to {VERSION}."
            ));
        }
        if self.has_vaultline() {
            parts.push(
                "Vaultline (Flash Backup's earlier name) is on this PC. Setup will remove it and bring its tasks, history and settings over."
                    .into(),
            );
        }
        if parts.is_empty() {
            None
        } else {
            parts.push("Your tasks, history and backups are kept.".into());
            Some(parts.join(" "))
        }
    }
}

pub fn desktop_shortcut_exists() -> bool {
    shell::public_desktop_dir().map(|d| d.join(LNK_NAME).exists()).unwrap_or(false)
        || shell::desktop_dir().map(|d| d.join(LNK_NAME).exists()).unwrap_or(false)
}

/// Is this a folder setup can install to? Doesn't create anything.
pub fn check_dir(input: &str) -> Result<PathBuf, String> {
    let s = input.trim().trim_matches('"').trim_end_matches(['\\', '/']);
    if s.is_empty() {
        return Err("Choose a folder to install to.".into());
    }
    let dir = PathBuf::from(s);
    if !dir.is_absolute() || s.len() < 4 {
        return Err("Use a full folder path, like C:\\Program Files\\Flash Backup (not a whole drive).".into());
    }
    if dir.is_file() {
        return Err("That's a file, not a folder.".into());
    }
    let windows = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    if dir.starts_with(&windows) {
        return Err("Choose a folder outside the Windows folder.".into());
    }
    if dir.is_dir() && !dir.join(APP_EXE).exists() {
        let busy = std::fs::read_dir(&dir).map(|mut r| r.next().is_some()).unwrap_or(false);
        let named = dir.file_name().map(|n| n.to_string_lossy().eq_ignore_ascii_case(APP_NAME)).unwrap_or(false);
        if busy && !named {
            return Err("That folder already has other things in it. Choose an empty folder, or one named Flash Backup.".into());
        }
    }
    // the nearest folder that exists must be writable
    let mut probe_dir = dir.clone();
    while !probe_dir.is_dir() {
        match probe_dir.parent() {
            Some(p) => probe_dir = p.to_path_buf(),
            None => return Err("That drive isn't available.".into()),
        }
    }
    let probe = probe_dir.join(format!(".flashbackup-setup-{}", std::process::id()));
    match std::fs::write(&probe, b"") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            Ok(dir)
        }
        Err(e) => Err(format!("Setup can't write to that folder ({e}).")),
    }
}

// =============================================================================== progress

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum StepState {
    Waiting,
    Working,
    Done,
    Skipped,
    Failed,
}

#[derive(Debug)]
pub struct Progress {
    pub steps: Vec<(String, StepState)>,
    pub finished: bool,
    pub error: Option<String>,
    pub warnings: Vec<String>,
    /// tasks and history were moved over from Vaultline
    pub moved_vaultline: bool,
}

impl Progress {
    pub fn new(labels: &[&str]) -> Progress {
        Progress {
            steps: labels.iter().map(|l| (l.to_string(), StepState::Waiting)).collect(),
            finished: false,
            error: None,
            warnings: Vec::new(),
            moved_vaultline: false,
        }
    }

    pub fn fraction(&self) -> f32 {
        if self.finished {
            return 1.0;
        }
        let n = self.steps.len().max(1) as f32;
        let done = self
            .steps
            .iter()
            .map(|(_, s)| match s {
                StepState::Done | StepState::Skipped | StepState::Failed => 1.0,
                StepState::Working => 0.5,
                StepState::Waiting => 0.0,
            })
            .sum::<f32>();
        done / n
    }
}

/// Updates the shared progress (and redraws the window, if there is one).
#[derive(Clone)]
pub struct Reporter {
    pub progress: Arc<Mutex<Progress>>,
    pub ctx: Option<egui::Context>,
    /// a short pause between steps so you can see them tick off (none in silent mode)
    pub pace: bool,
}

impl Reporter {
    fn with(&self, f: impl FnOnce(&mut Progress)) {
        if let Ok(mut p) = self.progress.lock() {
            f(&mut p);
        }
        if let Some(ctx) = &self.ctx {
            ctx.request_repaint();
        }
    }

    fn set(&self, i: usize, s: StepState) {
        self.with(|p| {
            if let Some(step) = p.steps.get_mut(i) {
                step.1 = s;
            }
        });
        if self.pace && s != StepState::Working {
            std::thread::sleep(ms(150));
        }
    }

    fn warn(&self, w: String) {
        self.with(|p| p.warnings.push(w));
    }

    fn finish(&self, error: Option<String>) {
        self.with(|p| {
            p.finished = true;
            p.error = error;
        });
    }
}

// =============================================================================== helpers

/// Stop a service and wait (up to a minute) until it has.
fn stop_service(name: &str) {
    if !service_exists(name) {
        return;
    }
    shell::run_hidden("sc.exe", &["stop", name]);
    for _ in 0..120 {
        let out = std::process::Command::new("sc.exe")
            .args(["query", name])
            .creation_flags_hidden()
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_uppercase())
            .unwrap_or_default();
        if out.is_empty() || out.contains("STOPPED") {
            return;
        }
        std::thread::sleep(ms(500));
    }
}

trait HiddenCommand {
    fn creation_flags_hidden(&mut self) -> &mut Self;
}

impl HiddenCommand for std::process::Command {
    fn creation_flags_hidden(&mut self) -> &mut Self {
        use std::os::windows::process::CommandExt;
        self.creation_flags(shell::CREATE_NO_WINDOW)
    }
}

/// Run Flash Backup with one of its installer switches (--install-service and so on).
fn run_app(dir: &Path, switch: &str) -> Option<i32> {
    let exe = dir.join(APP_EXE);
    if !exe.is_file() {
        return None;
    }
    std::process::Command::new(&exe).arg(switch).current_dir(dir).status().ok().and_then(|s| s.code())
}

fn kill(image: &str) -> bool {
    shell::run_hidden("taskkill.exe", &["/F", "/IM", image]) == Some(0)
}

/// Wait (up to `secs`) until a registry key is gone.
fn wait_for_key_gone(root: Root, path: &str, secs: u64) -> bool {
    for _ in 0..secs * 4 {
        if root.open(path).is_none() {
            return true;
        }
        std::thread::sleep(ms(250));
    }
    root.open(path).is_none()
}

fn remove_with_retry(path: &Path) -> std::io::Result<()> {
    let mut last = Ok(());
    for _ in 0..15 {
        match std::fs::remove_file(path) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => {
                last = Err(e);
                std::thread::sleep(ms(300));
            }
        }
    }
    last
}

fn write_with_retry(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("couldn't create {}: {e}", parent.display()))?;
    }
    let mut last = String::new();
    for _ in 0..20 {
        match std::fs::write(path, bytes) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last = e.to_string();
                std::thread::sleep(ms(300));
            }
        }
    }
    Err(format!("couldn't write {} ({last}). Close Flash Backup and try again.", path.display()))
}

/// Remove folders under `dir` (deepest first) that are now empty, then `dir` itself if empty.
fn remove_empty_dirs(dir: &Path) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if e.path().is_dir() {
                remove_empty_dirs(&e.path());
            }
        }
    }
    let _ = std::fs::remove_dir(dir);
}

/// Delete the files setup installed in `dir` (from its file list), then empty folders.
fn remove_installed_files(dir: &Path) -> bool {
    let list = std::fs::read_to_string(dir.join(FILE_LIST)).unwrap_or_default();
    let mut names: Vec<String> = list.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
    // in case the list is missing: at least the programs themselves
    for n in [APP_EXE, LEGACY_SERVICE_EXE, UNINSTALLER, FILE_LIST] {
        if !names.iter().any(|x| x.eq_ignore_ascii_case(n)) {
            names.push(n.to_string());
        }
    }
    let mut ok = true;
    for n in &names {
        if n.contains("..") || n.contains(':') {
            continue;
        }
        if remove_with_retry(&dir.join(n)).is_err() {
            ok = false;
        }
    }
    remove_empty_dirs(dir);
    ok
}

// =============================================================================== install

pub const INSTALL_STEPS: [&str; 8] = [
    "Closing Flash Backup",
    "Stopping the background service",
    "Removing the older version",
    "Keeping your tasks and history",
    "Copying files",
    "Setting up the background service",
    "Creating shortcuts",
    "Finishing up",
];

pub struct Plan {
    pub dir: PathBuf,
    /// move Vaultline's tasks and history over (when there are some)
    pub move_vaultline: bool,
    pub service: bool,
    pub startup: bool,
    pub start_menu: bool,
    pub desktop: bool,
    pub found: Found,
    pub payload: Arc<Payload>,
}

/// Remove the older installs. Returns true if there was something to remove.
fn remove_old(plan: &Plan, rep: &Reporter) -> bool {
    let mut removed = false;

    // the earlier Inno Setup installer: run its uninstaller quietly
    let inno_path = format!("{UNINSTALL_KEY}\\{INNO_ID}");
    for inno in &plan.found.inno {
        removed = true;
        match &inno.uninstaller {
            Some(unins) if unins.is_file() => {
                let u = unins.to_string_lossy().to_string();
                shell::run_hidden(&u, &["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"]);
                if !wait_for_key_gone(inno.root, &inno_path, 60) {
                    rep.warn(format!("The older version {} may not have been fully removed.", inno.version));
                }
            }
            _ => {
                if let Some(loc) = &inno.location {
                    if !same_dir(loc, &plan.dir) {
                        remove_installed_files(loc);
                    }
                }
                let _ = RegKey::predef(HKEY_LOCAL_MACHINE).delete_subkey_all(&inno_path);
            }
        }
    }

    // an earlier copy of this setup, or an Install.cmd copy, in a different folder
    let mut old_dirs: Vec<PathBuf> = Vec::new();
    if let Some((_, Some(old))) = &plan.found.ours {
        old_dirs.push(old.clone());
    }
    if let Some(old) = &plan.found.script_dir {
        old_dirs.push(old.clone());
    }
    for old in old_dirs {
        if same_dir(&old, &plan.dir) {
            continue; // updated in place
        }
        removed = true;
        if old.join(FILE_LIST).is_file() {
            remove_installed_files(&old);
        } else if old.join(APP_EXE).is_file() {
            // Install.cmd copied the whole build folder there
            let _ = std::fs::remove_dir_all(&old);
        }
    }

    // Vaultline: service, sign-in task, program folder, shortcut and old Run entry
    if plan.found.has_vaultline() {
        removed = true;
        stop_service(LEGACY);
        kill("Vaultline.Service.exe");
        if service_exists(LEGACY) {
            shell::run_hidden("sc.exe", &["delete", LEGACY]);
        }
        shell::run_hidden("schtasks.exe", &["/Delete", "/TN", LEGACY, "/F"]);
        if let Some(dir) = &plan.found.vaultline_dir {
            std::thread::sleep(ms(500));
            if std::fs::remove_dir_all(dir).is_err() {
                rep.warn(format!("Some of Vaultline's files couldn't be removed from {}. You can delete that folder yourself.", dir.display()));
            }
        }
        for place in [shell::common_programs_dir(), shell::programs_dir()].into_iter().flatten() {
            let _ = std::fs::remove_file(place.join(format!("{LEGACY}.lnk")));
        }
        if let Ok(k) = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN_KEY, KEY_ALL_ACCESS) {
            let _ = k.delete_value(LEGACY);
        }
    }
    removed
}

/// Move Vaultline's tasks, history and logs to Flash Backup's data folder.
fn keep_data(plan: &Plan) -> Result<bool, String> {
    if !plan.found.vaultline_data || !plan.move_vaultline {
        return Ok(false);
    }
    let (from, to) = (legacy_data_dir(), data_dir());
    if to.exists() || !from.is_dir() {
        return Ok(false);
    }
    std::fs::rename(&from, &to).map_err(|e| format!("couldn't move {} to {}: {e}", from.display(), to.display()))?;
    Ok(true)
}

/// Files the 2.x (C#/.NET) versions put next to FlashBackup.exe. 1.0 is a single program, so
/// when updating in place these are removed rather than left behind.
fn is_dotnet_leftover(name: &str) -> bool {
    let n = name.to_lowercase();
    n.ends_with(".dll")
        || n.ends_with(".pdb")
        || n.ends_with(".deps.json")
        || n.ends_with(".runtimeconfig.json")
        || n == LEGACY_SERVICE_EXE.to_lowercase()
        || n == "flashbackup.service.exe.config"
        || n == "createdump.exe"
}

/// Remove what an earlier version installed in this folder and 1.0 no longer has.
fn clear_old_files(plan: &Plan) {
    let dir = &plan.dir;
    let new_names: Vec<String> = plan.payload.files.iter().map(|f| f.name.to_lowercase()).collect();
    let keep = |n: &str| new_names.contains(&n.to_lowercase()) || n.eq_ignore_ascii_case(UNINSTALLER) || n.eq_ignore_ascii_case(FILE_LIST);
    let listed: Vec<String> = std::fs::read_to_string(dir.join(FILE_LIST)).unwrap_or_default().lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
    for n in &listed {
        if !keep(n) && !n.contains("..") && !n.contains(':') {
            let _ = remove_with_retry(&dir.join(n));
        }
    }
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let path = e.path();
            if path.is_file() && is_dotnet_leftover(&name) && !keep(&name) {
                let _ = remove_with_retry(&path);
            } else if path.is_dir() && (name.eq_ignore_ascii_case("runtimes") || name.eq_ignore_ascii_case("assets") && !new_names.iter().any(|n| n.starts_with("assets"))) {
                let _ = std::fs::remove_dir_all(&path);
            }
        }
    }
    remove_empty_dirs(dir);
}

fn write_files(plan: &Plan) -> Result<(), String> {
    if plan.dir.is_dir() {
        clear_old_files(plan);
    }
    std::fs::create_dir_all(&plan.dir).map_err(|e| format!("couldn't create {}: {e}", plan.dir.display()))?;
    let mut names = Vec::new();
    for f in &plan.payload.files {
        write_with_retry(&plan.dir.join(&f.name), &f.data)?;
        names.push(f.name.clone());
    }
    write_with_retry(&plan.dir.join(UNINSTALLER), &plan.payload.stub)?;
    names.push(UNINSTALLER.to_string());
    names.push(FILE_LIST.to_string());
    write_with_retry(&plan.dir.join(FILE_LIST), names.join("\r\n").as_bytes())?;
    Ok(())
}

/// Install or update the background service to run from the new folder (or remove it).
fn setup_service(plan: &Plan, rep: &Reporter) -> StepState {
    let exists = service_exists(SERVICE);
    if plan.service {
        if exists {
            // point the existing service at the new folder
            let bin = format!("\"{}\" --service", plan.dir.join(APP_EXE).display());
            shell::run_hidden("sc.exe", &["config", SERVICE, "binPath=", &bin]);
        }
        match run_app(&plan.dir, "--install-service") {
            Some(0) => StepState::Done,
            _ => {
                rep.warn("The background service couldn't be set up. You can install it later in Flash Backup's Settings.".into());
                StepState::Failed
            }
        }
    } else if exists {
        run_app(&plan.dir, "--uninstall-service");
        StepState::Done
    } else {
        StepState::Skipped
    }
}

fn shortcuts(plan: &Plan, rep: &Reporter) -> bool {
    let exe = plan.dir.join(APP_EXE);
    let mut made = false;
    for (want, place) in [(plan.start_menu, shell::common_programs_dir()), (plan.desktop, shell::public_desktop_dir())] {
        let Some(place) = place else { continue };
        let lnk = place.join(LNK_NAME);
        if want {
            match shell::create_shortcut(&lnk, &exe, &plan.dir, DESCRIPTION, APP_ID) {
                Ok(()) => made = true,
                Err(e) => rep.warn(format!("Couldn't create the shortcut {}: {e}", lnk.display())),
            }
        } else {
            let _ = std::fs::remove_file(&lnk);
        }
    }
    // per-user shortcuts from earlier versions would be duplicates (and can carry the old icon)
    for place in [shell::desktop_dir(), shell::programs_dir()].into_iter().flatten() {
        let _ = std::fs::remove_file(place.join(LNK_NAME));
    }
    // Windows caches shortcut icons by path, so the Start menu and taskbar can keep showing an
    // earlier version's logo. Ask Explorer to drop its cached icons.
    shell::run_hidden("ie4uinit.exe", &["-show"]);
    shell::run_hidden("ie4uinit.exe", &["-ClearIconCache"]);
    made
}

fn finish_up(plan: &Plan, rep: &Reporter) -> Result<(), String> {
    // start in the tray at sign-in (the app makes a scheduled task, as it needs admin rights)
    let switch = if plan.startup { "--register-startup" } else { "--unregister-startup" };
    if run_app(&plan.dir, switch) != Some(0) && plan.startup {
        rep.warn("Couldn't set Flash Backup to start when you sign in. You can turn it on in its Settings.".into());
    }

    // Apps & features
    let (k, _) = RegKey::predef(HKEY_LOCAL_MACHINE)
        .create_subkey_with_flags(ARP_KEY, KEY_ALL_ACCESS | KEY_WOW64_64KEY)
        .map_err(|e| format!("couldn't add Flash Backup to Apps: {e}"))?;
    let exe = plan.dir.join(APP_EXE);
    let uninst = plan.dir.join(UNINSTALLER);
    let size_kb = (plan.payload.total_bytes() / 1024) as u32;
    let _ = k.set_value("DisplayName", &APP_NAME.to_string());
    let _ = k.set_value("DisplayVersion", &VERSION.to_string());
    let _ = k.set_value("Publisher", &"Flash".to_string());
    let _ = k.set_value("DisplayIcon", &format!("\"{}\",0", exe.display()));
    let _ = k.set_value("InstallLocation", &plan.dir.display().to_string());
    let _ = k.set_value("UninstallString", &format!("\"{}\" --uninstall", uninst.display()));
    let _ = k.set_value("QuietUninstallString", &format!("\"{}\" --uninstall --silent", uninst.display()));
    let _ = k.set_value("NoModify", &1u32);
    let _ = k.set_value("NoRepair", &1u32);
    let _ = k.set_value("EstimatedSize", &size_kb);
    if let Some(date) = today_yyyymmdd() {
        let _ = k.set_value("InstallDate", &date);
    }
    Ok(())
}

/// Today's date as YYYYMMDD (UTC is close enough for Apps & features).
fn today_yyyymmdd() -> Option<String> {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
    let days = secs.div_euclid(86_400);
    // civil-from-days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    Some(format!("{y:04}{m:02}{d:02}"))
}

pub fn run_install(plan: Plan, rep: Reporter) {
    use StepState::*;
    let result = (|| -> Result<(), String> {
        rep.set(0, Working);
        // Stop the service first: killing it would make Windows restart it (its recovery actions).
        if service_exists(SERVICE) {
            stop_service(SERVICE);
        }
        // Every earlier version (2.x and Vaultline included) is closed so its files can be replaced.
        let closed = kill(APP_EXE) | kill(LEGACY_SERVICE_EXE) | kill("Vaultline.exe") | kill("Vaultline.Service.exe");
        if closed {
            std::thread::sleep(ms(800)); // let Windows let go of the files
        }
        rep.set(0, Done);

        rep.set(1, Working);
        if service_exists(SERVICE) {
            stop_service(SERVICE);
            kill(LEGACY_SERVICE_EXE);
            rep.set(1, Done);
        } else {
            rep.set(1, Skipped);
        }

        rep.set(2, Working);
        let removed = remove_old(&plan, &rep);
        rep.set(2, if removed { Done } else { Skipped });

        rep.set(3, Working);
        match keep_data(&plan) {
            Ok(true) => {
                rep.with(|p| p.moved_vaultline = true);
                rep.set(3, Done);
            }
            Ok(false) => rep.set(3, if data_dir().is_dir() { Done } else { Skipped }),
            Err(e) => {
                rep.warn(format!("Your Vaultline tasks and history couldn't be moved: {e}. Flash Backup moves them itself when it first starts."));
                rep.set(3, Failed);
            }
        }

        rep.set(4, Working);
        if let Err(e) = write_files(&plan) {
            rep.set(4, Failed);
            return Err(e);
        }
        rep.set(4, Done);

        rep.set(5, Working);
        let s = setup_service(&plan, &rep);
        rep.set(5, s);

        rep.set(6, Working);
        let made = shortcuts(&plan, &rep);
        rep.set(6, if made { Done } else { Skipped });

        rep.set(7, Working);
        if let Err(e) = finish_up(&plan, &rep) {
            rep.set(7, Failed);
            return Err(e);
        }
        rep.set(7, Done);
        Ok(())
    })();
    rep.finish(result.err());
}

/// After a silent update: open Flash Backup again in the signed-in user's tray. The start-up task
/// runs it in the user's session even when setup itself was started by the service.
pub fn relaunch(dir: &Path) {
    if task_exists(STARTUP_TASK) && shell::run_hidden("schtasks.exe", &["/Run", "/TN", STARTUP_TASK]) == Some(0) {
        return;
    }
    let _ = std::process::Command::new(dir.join(APP_EXE)).arg("--tray").current_dir(dir).spawn();
}

// =============================================================================== uninstall

pub const UNINSTALL_STEPS: [&str; 5] = [
    "Closing Flash Backup",
    "Removing the background service",
    "Removing shortcuts and start-up",
    "Removing files",
    "Cleaning up",
];

pub fn run_uninstall(dir: PathBuf, remove_data: bool, rep: Reporter) {
    use StepState::*;
    rep.set(0, Working);
    kill(APP_EXE);
    kill(LEGACY_SERVICE_EXE);
    rep.set(0, Done);

    rep.set(1, Working);
    if service_exists(SERVICE) {
        if run_app(&dir, "--uninstall-service") != Some(0) {
            stop_service(SERVICE);
            kill(LEGACY_SERVICE_EXE);
            kill(APP_EXE);
            shell::run_hidden("sc.exe", &["delete", SERVICE]);
        }
        rep.set(1, if service_exists(SERVICE) { Failed } else { Done });
    } else {
        rep.set(1, Skipped);
    }

    rep.set(2, Working);
    if run_app(&dir, "--unregister-startup").is_none() {
        shell::run_hidden("schtasks.exe", &["/Delete", "/TN", STARTUP_TASK, "/F"]);
    }
    for place in [shell::common_programs_dir(), shell::public_desktop_dir(), shell::programs_dir(), shell::desktop_dir()]
        .into_iter()
        .flatten()
    {
        let _ = std::fs::remove_file(place.join(LNK_NAME));
    }
    rep.set(2, Done);

    rep.set(3, Working);
    std::thread::sleep(ms(500));
    let ok = remove_installed_files(&dir);
    if !ok || dir.join(APP_EXE).exists() {
        rep.warn(format!("Some files couldn't be removed from {}. You can delete the folder yourself.", dir.display()));
        rep.set(3, Failed);
    } else {
        rep.set(3, Done);
    }

    rep.set(4, Working);
    let _ = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(UNINSTALL_KEY, KEY_ALL_ACCESS | KEY_WOW64_64KEY)
        .and_then(|k| k.delete_subkey_all("FlashBackup"));
    if remove_data {
        let data = data_dir();
        if data.is_dir() && std::fs::remove_dir_all(&data).is_err() {
            rep.warn(format!("Some of your settings couldn't be removed from {}.", data.display()));
        }
    }
    rep.set(4, Done);
    rep.finish(None);
}
