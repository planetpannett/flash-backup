//! Data shared by the engine, the API and the app. The JSON layout (camelCase names, enums as
//! strings) matches what Flash Backup 2.x saved, so existing tasks and history load unchanged.

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};

use crate::util::dt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum JobKind {
    #[default]
    Files,
    Outlook,
    Email,
    Partition,
    Disk,
    SystemImage,
    SyncBasic,
    SyncRealTime,
    SyncMirror,
    SyncTwoWay,
    GameSaves,
    Drivers,
    Settings,
}

impl JobKind {
    pub const ALL: [JobKind; 13] = [
        JobKind::Files,
        JobKind::GameSaves,
        JobKind::Outlook,
        JobKind::Email,
        JobKind::Settings,
        JobKind::Drivers,
        JobKind::SystemImage,
        JobKind::Disk,
        JobKind::Partition,
        JobKind::SyncBasic,
        JobKind::SyncMirror,
        JobKind::SyncTwoWay,
        JobKind::SyncRealTime,
    ];

    pub fn is_sync(self) -> bool {
        matches!(self, JobKind::SyncBasic | JobKind::SyncRealTime | JobKind::SyncMirror | JobKind::SyncTwoWay)
    }

    /// Backups saved as zip files.
    pub fn is_zip(self) -> bool {
        matches!(
            self,
            JobKind::Files | JobKind::Outlook | JobKind::Email | JobKind::GameSaves | JobKind::Drivers | JobKind::Settings
        )
    }

    /// Backups saved as Flash Backup partition images (.vhd).
    pub fn is_image(self) -> bool {
        matches!(self, JobKind::Disk | JobKind::Partition)
    }

    pub fn has_retention(self) -> bool {
        self.is_zip() || self.is_image()
    }

    /// Zip backups that can be incremental (email is always a full copy of the mailbox).
    pub fn can_be_incremental(self) -> bool {
        matches!(self, JobKind::Files | JobKind::Outlook | JobKind::GameSaves | JobKind::Settings)
    }

    pub fn label(self) -> &'static str {
        match self {
            JobKind::Files => "File backup",
            JobKind::Outlook => "Outlook backup",
            JobKind::Email => "Email backup",
            JobKind::Partition => "Partition backup",
            JobKind::Disk => "Disk backup",
            JobKind::SystemImage => "System backup",
            JobKind::SyncBasic => "Basic sync",
            JobKind::SyncRealTime => "Real-time sync",
            JobKind::SyncMirror => "Mirror sync",
            JobKind::SyncTwoWay => "Two-way sync",
            JobKind::GameSaves => "Game saves backup",
            JobKind::Drivers => "Driver backup",
            JobKind::Settings => "Settings and Wi-Fi backup",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ScheduleKind {
    Manual,
    #[default]
    Daily,
    Weekly,
    EveryHours,
    /// New in 1.0: when the PC has been idle for a while.
    WhenIdle,
    /// New in 1.0: before Windows shuts down (needs the background service).
    AtShutdown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CompressionMode {
    #[default]
    Balanced,
    Fastest,
    Smallest,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum RunStatus {
    #[default]
    Running,
    Succeeded,
    CompletedWithWarnings,
    Failed,
    Cancelled,
    /// New in 1.0: stopped part-way (paused, or Windows shut down); the next run carries on.
    Partial,
}

impl RunStatus {
    pub fn label(self) -> &'static str {
        match self {
            RunStatus::Running => "Running",
            RunStatus::Succeeded => "Completed",
            RunStatus::CompletedWithWarnings => "Completed with warnings",
            RunStatus::Failed => "Failed",
            RunStatus::Cancelled => "Cancelled",
            RunStatus::Partial => "Stopped part-way",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum RunKind {
    #[default]
    Backup,
    Sync,
    Restore,
    Clone,
    Wipe,
    Verify,
    Manage,
    Clean,
}

impl RunKind {
    pub fn noun(self) -> &'static str {
        match self {
            RunKind::Backup => "Backup",
            RunKind::Sync => "Sync",
            RunKind::Restore => "Restore",
            RunKind::Clone => "Clone",
            RunKind::Wipe => "Wipe",
            RunKind::Verify => "Check",
            RunKind::Manage => "Partition change",
            RunKind::Clean => "Clean-up",
        }
    }

    pub fn verb(self) -> &'static str {
        match self {
            RunKind::Backup => "Backing up",
            RunKind::Sync => "Syncing",
            RunKind::Restore => "Restoring",
            RunKind::Clone => "Cloning",
            RunKind::Wipe => "Wiping",
            RunKind::Verify => "Checking",
            RunKind::Manage => "Working on",
            RunKind::Clean => "Cleaning",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum OperationKind {
    #[default]
    SystemClone,
    DiskClone,
    PartitionClone,
    RestoreDisk,
    RestorePartition,
    WipeDisk,
    WipePartition,
    CheckImage,
    ManagePartition,
    WipeFreeSpace,
    ShredFiles,
    CleanUp,
    /// New in 1.0: check a zip backup (or a whole incremental chain).
    CheckZip,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PartitionAction {
    #[default]
    Create,
    Delete,
    Format,
    Resize,
    SetLetter,
    RemoveLetter,
    SetLabel,
    Check,
    Repair,
    InitializeDisk,
    ConvertDisk,
    OnlineDisk,
    MoveResize,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PartitionActionRequest {
    pub action: PartitionAction,
    pub disk_id: String,
    pub disk_number: i32,
    pub offset: i64,
    pub size: i64,
    pub new_offset: i64,
    pub file_system: String,
    pub label: String,
    pub letter: String,
    pub style: String,
    pub description: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PartitionLimits {
    pub min: i64,
    pub max: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum WipeMethod {
    #[default]
    Zeros,
    Random,
    ThreePass,
    Dod3,
    Dod7,
    Gutmann,
    Custom,
}

impl WipeMethod {
    pub const OFFERED: [WipeMethod; 6] =
        [WipeMethod::Zeros, WipeMethod::Random, WipeMethod::Dod3, WipeMethod::Dod7, WipeMethod::Gutmann, WipeMethod::Custom];

    pub fn label(self) -> &'static str {
        match self {
            WipeMethod::Zeros => "1 pass: zeros (fastest)",
            WipeMethod::Random => "1 pass: random data",
            WipeMethod::ThreePass => "3 passes: zeros, ones, random",
            WipeMethod::Dod3 => "3 passes: DoD 5220.22-M",
            WipeMethod::Dod7 => "7 passes: DoD 5220.22-M ECE",
            WipeMethod::Gutmann => "35 passes: Gutmann (very slow)",
            WipeMethod::Custom => "Custom number of passes",
        }
    }

    pub fn describe(self, custom: i32) -> String {
        match self {
            WipeMethod::Zeros => "1 pass of zeros".into(),
            WipeMethod::Random => "1 pass of random data".into(),
            WipeMethod::ThreePass => "3 passes".into(),
            WipeMethod::Dod3 => "DoD 5220.22-M, 3 passes".into(),
            WipeMethod::Dod7 => "DoD 5220.22-M ECE, 7 passes".into(),
            WipeMethod::Gutmann => "Gutmann, 35 passes".into(),
            WipeMethod::Custom => format!("{} passes of random data", custom.clamp(1, 35)),
        }
    }

    /// The overwrite passes: a repeating byte pattern, or None for random data.
    pub fn passes(self, custom: i32) -> Vec<Option<Vec<u8>>> {
        let b = |p: &[u8]| Some(p.to_vec());
        match self {
            WipeMethod::Zeros => vec![b(&[0])],
            WipeMethod::Random => vec![None],
            WipeMethod::ThreePass | WipeMethod::Dod3 => vec![b(&[0]), b(&[0xFF]), None],
            WipeMethod::Dod7 => vec![b(&[0]), b(&[0xFF]), None, None, b(&[0]), b(&[0xFF]), None],
            WipeMethod::Gutmann => {
                let mut v = vec![None, None, None, None, b(&[0x55]), b(&[0xAA]), b(&[0x92, 0x49, 0x24]), b(&[0x49, 0x24, 0x92]), b(&[0x24, 0x92, 0x49])];
                for i in 0..16u8 {
                    v.push(b(&[i.wrapping_mul(0x11)]));
                }
                v.extend([
                    b(&[0x92, 0x49, 0x24]),
                    b(&[0x49, 0x24, 0x92]),
                    b(&[0x24, 0x92, 0x49]),
                    b(&[0x6D, 0xB6, 0xDB]),
                    b(&[0xB6, 0xDB, 0x6D]),
                    b(&[0xDB, 0x6D, 0xB6]),
                ]);
                v.extend([None, None, None, None]);
                v
            }
            WipeMethod::Custom => (0..custom.clamp(1, 35)).map(|_| None).collect(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SmtpSecurity {
    #[default]
    Auto,
    SslOnConnect,
    StartTls,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DayOfWeek {
    Sunday,
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
}

impl DayOfWeek {
    pub const WEEK: [DayOfWeek; 7] = [
        DayOfWeek::Monday,
        DayOfWeek::Tuesday,
        DayOfWeek::Wednesday,
        DayOfWeek::Thursday,
        DayOfWeek::Friday,
        DayOfWeek::Saturday,
        DayOfWeek::Sunday,
    ];

    pub fn from_chrono(d: chrono::Weekday) -> Self {
        match d {
            chrono::Weekday::Mon => DayOfWeek::Monday,
            chrono::Weekday::Tue => DayOfWeek::Tuesday,
            chrono::Weekday::Wed => DayOfWeek::Wednesday,
            chrono::Weekday::Thu => DayOfWeek::Thursday,
            chrono::Weekday::Fri => DayOfWeek::Friday,
            chrono::Weekday::Sat => DayOfWeek::Saturday,
            chrono::Weekday::Sun => DayOfWeek::Sunday,
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            DayOfWeek::Sunday => "Sun",
            DayOfWeek::Monday => "Mon",
            DayOfWeek::Tuesday => "Tue",
            DayOfWeek::Wednesday => "Wed",
            DayOfWeek::Thursday => "Thu",
            DayOfWeek::Friday => "Fri",
            DayOfWeek::Saturday => "Sat",
        }
    }
}

/// Identifies a partition in a way that survives disk renumbering.
#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct PartitionRef {
    pub disk_id: String,
    pub disk_number: i32,
    pub partition_number: i32,
    pub offset: i64,
    pub size: i64,
    pub volume_path: Option<String>,
    pub display: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BackupJob {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub kind: JobKind,
    pub sources: Vec<String>,
    pub destination: String,

    // Disk / partition backups
    pub disk_id: Option<String>,
    pub disk_number: i32,
    pub disk_name: String,
    pub partition: Option<PartitionRef>,

    // Email (IMAP)
    pub imap_host: String,
    pub imap_port: i32,
    pub imap_ssl: bool,
    pub imap_user: String,
    /// Only sent when the password is being changed; never stored.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub imap_password: Option<String>,
    pub imap_password_protected: Option<String>,
    pub email_folders: Vec<String>,

    // Schedule
    pub schedule: ScheduleKind,
    pub time_of_day: String,
    pub days: Vec<DayOfWeek>,
    pub every_hours: i32,
    pub catch_up_missed: bool,
    /// WhenIdle: minutes without keyboard or mouse use.
    pub idle_minutes: i32,
    /// WhenIdle / AtShutdown: at most once every this many hours.
    pub min_hours_between_runs: i32,

    // Retention
    pub limit_versions: bool,
    pub keep_count: i32,
    pub smart_retention: bool,
    pub keep_daily: i32,
    pub keep_weekly: i32,
    pub keep_monthly: i32,
    pub keep_yearly: i32,

    // Extra triggers
    pub run_when_drive_plugged: bool,
    pub min_hours_between_drive_runs: i32,

    // Protection and options
    pub verify_after: bool,
    /// Read every byte back when checking (slow); otherwise a quick check of the zip's structure.
    pub verify_full: bool,
    pub low_priority: bool,
    pub run_before: String,
    pub run_after: String,
    pub stop_if_before_fails: bool,

    // Settings backups
    pub include_wifi: bool,
    pub include_bookmarks: bool,

    pub compression: CompressionMode,
    pub use_snapshot: bool,
    pub exclude: Vec<String>,
    pub sync_deletes: bool,

    // New in 1.0
    /// Incremental: after a full backup, each run only stores what changed.
    pub incremental: bool,
    /// Make a new full backup after this many incremental ones (0 = never).
    pub full_every: i32,
    /// Encrypt the zip with AES-256 (the password itself is never stored in the clear).
    pub encrypt: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zip_password: Option<String>,
    pub zip_password_protected: Option<String>,
    /// Network destination sign-in (\\server\share).
    pub net_user: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub net_password: Option<String>,
    pub net_password_protected: Option<String>,

    #[serde(with = "dt")]
    pub created_at: DateTime<Local>,
    #[serde(with = "dt")]
    pub modified_at: DateTime<Local>,
}

impl Default for BackupJob {
    fn default() -> Self {
        let now = Local::now();
        BackupJob {
            id: crate::util::new_id(),
            name: "New task".into(),
            enabled: true,
            kind: JobKind::Files,
            sources: vec![],
            destination: String::new(),
            disk_id: None,
            disk_number: -1,
            disk_name: String::new(),
            partition: None,
            imap_host: String::new(),
            imap_port: 993,
            imap_ssl: true,
            imap_user: String::new(),
            imap_password: None,
            imap_password_protected: None,
            email_folders: vec![],
            schedule: ScheduleKind::Daily,
            time_of_day: "02:00".into(),
            days: vec![DayOfWeek::Sunday],
            every_hours: 6,
            catch_up_missed: true,
            idle_minutes: 15,
            min_hours_between_runs: 12,
            limit_versions: false,
            keep_count: 5,
            smart_retention: false,
            keep_daily: 7,
            keep_weekly: 4,
            keep_monthly: 12,
            keep_yearly: 2,
            run_when_drive_plugged: false,
            min_hours_between_drive_runs: 12,
            verify_after: false,
            verify_full: false,
            low_priority: false,
            run_before: String::new(),
            run_after: String::new(),
            stop_if_before_fails: true,
            include_wifi: true,
            include_bookmarks: true,
            compression: CompressionMode::Balanced,
            use_snapshot: true,
            exclude: vec![],
            sync_deletes: false,
            incremental: false,
            full_every: 7,
            encrypt: false,
            zip_password: None,
            zip_password_protected: None,
            net_user: String::new(),
            net_password: None,
            net_password_protected: None,
            created_at: now,
            modified_at: now,
        }
    }
}

impl BackupJob {
    pub fn schedule_text(&self) -> String {
        if self.kind == JobKind::SyncRealTime {
            return if self.enabled { "Real-time (continuous)".into() } else { "Paused".into() };
        }
        let mut s = match self.schedule {
            ScheduleKind::Manual => "Manual only".to_string(),
            ScheduleKind::Daily => format!("Every day at {}", self.time_of_day),
            ScheduleKind::Weekly => {
                if self.days.is_empty() {
                    "Weekly (no days chosen)".into()
                } else {
                    let days: Vec<&str> =
                        DayOfWeek::WEEK.iter().filter(|d| self.days.contains(d)).map(|d| d.short()).collect();
                    format!("Every {} at {}", days.join(", "), self.time_of_day)
                }
            }
            ScheduleKind::EveryHours => {
                if self.every_hours <= 1 {
                    "Every hour".into()
                } else {
                    format!("Every {} hours", self.every_hours)
                }
            }
            ScheduleKind::WhenIdle => format!("When the PC is idle for {} min", self.idle_minutes.max(1)),
            ScheduleKind::AtShutdown => "When Windows shuts down".into(),
        };
        if self.run_when_drive_plugged {
            s.push_str(", and when the drive is plugged in");
        }
        s
    }
}

/// Maps a top-level name inside a zip backup to where it came from.
#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct RootMap {
    pub prefix: String,
    pub path: String,
    pub is_file: bool,
}

/// One entry in the history.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BackupRecord {
    pub id: String,
    pub kind: RunKind,
    pub job_id: String,
    pub job_name: String,
    pub title: String,
    pub job_kind: JobKind,
    pub manual: bool,
    pub source: String,
    pub output: String,
    pub roots: Vec<RootMap>,
    #[serde(with = "dt")]
    pub started: DateTime<Local>,
    #[serde(with = "dt::option")]
    pub finished: Option<DateTime<Local>>,
    pub status: RunStatus,
    pub file_count: i64,
    pub source_bytes: i64,
    pub output_bytes: i64,
    pub warnings: i32,
    pub message: String,
    pub removed: bool,
    // New in 1.0
    /// "Full" or "Incremental" for zip backups made by 1.0.
    pub backup_type: String,
    pub encrypted: bool,
}

impl Default for BackupRecord {
    fn default() -> Self {
        BackupRecord {
            id: crate::util::new_id(),
            kind: RunKind::Backup,
            job_id: String::new(),
            job_name: String::new(),
            title: String::new(),
            job_kind: JobKind::Files,
            manual: false,
            source: String::new(),
            output: String::new(),
            roots: vec![],
            started: Local::now(),
            finished: None,
            status: RunStatus::Running,
            file_count: 0,
            source_bytes: 0,
            output_bytes: 0,
            warnings: 0,
            message: String::new(),
            removed: false,
            backup_type: String::new(),
            encrypted: false,
        }
    }
}

impl BackupRecord {
    pub fn is_success(&self) -> bool {
        matches!(self.status, RunStatus::Succeeded | RunStatus::CompletedWithWarnings)
    }

    pub fn display_name(&self) -> &str {
        if self.title.is_empty() {
            &self.job_name
        } else {
            &self.title
        }
    }

    /// Partial backups can be restored too: they hold everything saved before they stopped.
    pub fn is_restorable(&self) -> bool {
        self.kind == RunKind::Backup && (self.is_success() || self.status == RunStatus::Partial) && !self.removed
    }

    pub fn duration_secs(&self) -> Option<i64> {
        self.finished.map(|f| (f - self.started).num_seconds())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProgressInfo {
    pub run_id: String,
    pub job_id: String,
    pub job_name: String,
    pub kind: RunKind,
    pub job_kind: JobKind,
    pub phase: String,
    pub current_item: String,
    pub files_done: i64,
    pub files_total: i64,
    pub bytes_done: i64,
    pub bytes_total: i64,
    /// 0-100, or -1 when unknown.
    pub percent: f64,
    pub bytes_per_second: f64,
    #[serde(with = "dt")]
    pub started: DateTime<Local>,
    #[serde(with = "dt::option")]
    pub transfer_started: Option<DateTime<Local>>,
    pub warnings: i32,
    pub cancel_requested: bool,
    pub manual: bool,
    /// New in 1.0
    pub paused: bool,
    pub can_pause: bool,
}

impl Default for ProgressInfo {
    fn default() -> Self {
        ProgressInfo {
            run_id: String::new(),
            job_id: String::new(),
            job_name: String::new(),
            kind: RunKind::Backup,
            job_kind: JobKind::Files,
            phase: String::new(),
            current_item: String::new(),
            files_done: 0,
            files_total: 0,
            bytes_done: 0,
            bytes_total: 0,
            percent: -1.0,
            bytes_per_second: 0.0,
            started: Local::now(),
            transfer_started: None,
            warnings: 0,
            cancel_requested: false,
            manual: false,
            paused: false,
            can_pause: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct NextRun {
    pub job_id: String,
    pub job_name: String,
    #[serde(with = "dt::option")]
    pub when: Option<DateTime<Local>>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RealTimeState {
    pub job_id: String,
    pub job_name: String,
    pub watching: bool,
    #[serde(with = "dt::option")]
    pub since: Option<DateTime<Local>>,
    pub files_copied: i64,
    pub files_deleted: i64,
    #[serde(with = "dt::option")]
    pub last_change: Option<DateTime<Local>>,
    pub last_error: Option<String>,
}

/// What the update checker knows (new in 1.0).
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct UpdateState {
    /// Newest version found on GitHub, when it's newer than this one.
    pub available: Option<String>,
    /// The downloaded and checked setup, ready to install.
    pub ready_file: Option<String>,
    pub release_notes: String,
    pub release_date: String,
    pub size: i64,
    #[serde(with = "dt::option")]
    pub last_checked: Option<DateTime<Local>>,
    pub last_error: Option<String>,
    pub downloading: bool,
    pub installing: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ServiceStatus {
    pub version: String,
    /// "Service" when the Windows service runs the tasks, "Local" when the app does.
    pub mode: String,
    pub current: Option<ProgressInfo>,
    pub last_finished: Option<BackupRecord>,
    pub queued: i32,
    pub next_runs: Vec<NextRun>,
    pub real_time: Vec<RealTimeState>,
    pub mounted: Vec<String>,
    pub update: UpdateState,
    /// Tasks waiting to carry on after being stopped part-way.
    pub resume_pending: Vec<String>,
    pub status_page_url: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RestoreRequest {
    pub backup_id: String,
    /// None or empty restores to the original locations.
    pub target_folder: Option<String>,
    pub overwrite: bool,
    /// Zip paths to restore ("folder/" restores a folder). Empty means everything.
    pub items: Vec<String>,
    /// For encrypted backups whose task no longer has the password saved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct BrowseRequest {
    pub backup_id: String,
    pub folder: String,
    pub search: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ArchiveNode {
    pub name: String,
    pub path: String,
    pub is_folder: bool,
    pub size: i64,
    pub file_count: i64,
    #[serde(with = "dt::option")]
    pub modified: Option<DateTime<Local>>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct BrowseResult {
    pub items: Vec<ArchiveNode>,
    pub total_matches: i64,
    pub truncated: bool,
}

/// A file pulled out of a backup for a quick look (new in 1.0).
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PreviewRequest {
    pub backup_id: String,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PreviewResult {
    /// "image", "text" or "none".
    pub kind: String,
    /// Image: base64 of the file. Text: the first part of the text.
    pub data: String,
    pub size: i64,
    pub truncated: bool,
    pub message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct DeleteJobRequest {
    pub id: String,
    pub delete_backups: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct DeleteHistoryRequest {
    pub id: String,
    pub delete_file: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OperationRequest {
    pub kind: OperationKind,
    pub source_disk_id: Option<String>,
    pub source_disk: i32,
    pub source_partition: Option<PartitionRef>,
    pub target_disk_id: Option<String>,
    pub target_disk: i32,
    pub target_partition: Option<PartitionRef>,
    pub backup_id: Option<String>,
    pub partition_index: i32,
    pub keep_disk_id: bool,
    pub method: WipeMethod,
    pub passes: i32,
    pub manage: Option<PartitionActionRequest>,
    pub drive: Option<String>,
    pub paths: Option<Vec<String>>,
    pub secure_delete: bool,
    pub clean_items: Option<Vec<String>>,
}

impl Default for OperationRequest {
    fn default() -> Self {
        OperationRequest {
            kind: OperationKind::SystemClone,
            source_disk_id: None,
            source_disk: -1,
            source_partition: None,
            target_disk_id: None,
            target_disk: -1,
            target_partition: None,
            backup_id: None,
            partition_index: -1,
            keep_disk_id: false,
            method: WipeMethod::Zeros,
            passes: 3,
            manage: None,
            drive: None,
            paths: None,
            secure_delete: false,
            clean_items: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct MountRequest {
    pub backup_id: String,
    pub partition_index: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct DiskInfo {
    pub number: i32,
    pub id: String,
    pub name: String,
    pub size: i64,
    pub style: String,
    pub is_system: bool,
    pub is_boot: bool,
    pub is_offline: bool,
    pub is_read_only: bool,
    pub bus: String,
    pub sector_size: i32,
    pub partitions: Vec<PartitionInfo>,
}

impl DiskInfo {
    pub fn title(&self) -> String {
        format!("Disk {} · {}", self.number, self.name)
    }

    pub fn details(&self) -> String {
        let mut s = format!("{} · {}", crate::util::fmt_bytes(self.size), self.style);
        if !self.bus.is_empty() {
            s.push_str(&format!(" · {}", self.bus));
        }
        if self.is_boot {
            s.push_str(" · Windows");
        }
        if self.is_offline {
            s.push_str(" · offline");
        }
        s
    }

    pub fn used_end(&self) -> i64 {
        self.partitions.iter().map(|p| p.offset + p.size).max().unwrap_or(0)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PartitionInfo {
    pub disk_number: i32,
    pub disk_id: String,
    pub partition_number: i32,
    pub offset: i64,
    pub size: i64,
    pub letter: String,
    pub volume_path: Option<String>,
    pub label: String,
    pub file_system: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub free: i64,
    pub is_system: bool,
    pub is_boot: bool,
    pub is_hidden: bool,
}

impl PartitionInfo {
    pub fn title(&self) -> String {
        if !self.letter.is_empty() {
            if self.label.is_empty() {
                format!("{}:", self.letter)
            } else {
                format!("{}: {}", self.letter, self.label)
            }
        } else if !self.label.is_empty() {
            self.label.clone()
        } else if self.kind.is_empty() {
            format!("Partition {}", self.partition_number)
        } else {
            format!("{} partition", self.kind)
        }
    }

    pub fn details(&self) -> String {
        let mut s = crate::util::fmt_bytes(self.size);
        if !self.file_system.is_empty() {
            s.push_str(&format!(" · {}", self.file_system));
        }
        if self.free > 0 {
            s.push_str(&format!(" · {} free", crate::util::fmt_bytes(self.free)));
        }
        s.push_str(&format!(" · Disk {}, partition {}", self.disk_number, self.partition_number));
        s
    }

    pub fn to_ref(&self) -> PartitionRef {
        PartitionRef {
            disk_id: self.disk_id.clone(),
            disk_number: self.disk_number,
            partition_number: self.partition_number,
            offset: self.offset,
            size: self.size,
            volume_path: self.volume_path.clone(),
            display: self.title(),
        }
    }
}

/// Contents of layout.json in a disk/partition image folder.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ImageLayout {
    pub version: i32,
    pub kind: String,
    pub source_name: String,
    pub machine: String,
    #[serde(with = "dt")]
    pub created: DateTime<Local>,
    pub disk_size: i64,
    pub sector_size: i32,
    /// 0 = MBR, 1 = GPT.
    pub partition_style: i32,
    pub mbr_signature: u32,
    pub gpt_disk_id: String,
    pub head_file: Option<String>,
    pub entries: Vec<ImageEntry>,
    pub partitions: Vec<ImagePartition>,
}

impl Default for ImageLayout {
    fn default() -> Self {
        ImageLayout {
            version: 1,
            kind: "Disk".into(),
            source_name: String::new(),
            machine: String::new(),
            created: Local::now(),
            disk_size: 0,
            sector_size: 512,
            partition_style: 0,
            mbr_signature: 0,
            gpt_disk_id: crate::util::NIL_GUID.into(),
            head_file: None,
            entries: vec![],
            partitions: vec![],
        }
    }
}

impl ImageLayout {
    pub fn required_size(&self) -> i64 {
        let end = self.entries.iter().filter(|e| e.length > 0).map(|e| e.offset + e.length).max().unwrap_or(0);
        end + if self.partition_style == 1 { 1024 * 1024 } else { 0 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ImageEntry {
    pub offset: i64,
    pub length: i64,
    pub number: i32,
    pub mbr_type: i32,
    pub boot: bool,
    pub hidden_sectors: u32,
    pub gpt_type: String,
    pub gpt_id: String,
    pub gpt_attributes: u64,
    pub gpt_name: String,
}

impl Default for ImageEntry {
    fn default() -> Self {
        ImageEntry {
            offset: 0,
            length: 0,
            number: 0,
            mbr_type: 0,
            boot: false,
            hidden_sectors: 0,
            gpt_type: crate::util::NIL_GUID.into(),
            gpt_id: crate::util::NIL_GUID.into(),
            gpt_attributes: 0,
            gpt_name: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ImagePartition {
    pub index: i32,
    pub number: i32,
    pub offset: i64,
    pub length: i64,
    pub file: String,
    pub sparse: bool,
    pub label: String,
    pub letter: String,
    pub file_system: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub used_bytes: i64,
    pub hash: String,
}

impl ImagePartition {
    pub fn title(&self) -> String {
        if !self.letter.is_empty() {
            if self.label.is_empty() {
                format!("{}:", self.letter)
            } else {
                format!("{}: {}", self.letter, self.label)
            }
        } else if !self.label.is_empty() {
            self.label.clone()
        } else if self.kind.is_empty() {
            format!("Partition {}", self.number)
        } else {
            format!("{} partition", self.kind)
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NotificationSettings {
    pub enabled: bool,
    pub smtp_host: String,
    pub smtp_port: i32,
    pub security: SmtpSecurity,
    pub user: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    pub password_protected: Option<String>,
    pub has_password: bool,
    pub from: String,
    pub to: String,
    pub on_success: bool,
    pub on_warning: bool,
    pub on_failure: bool,

    pub ha_enabled: bool,
    pub ha_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ha_token: Option<String>,
    pub ha_token_protected: Option<String>,
    pub has_ha_token: bool,
    pub ha_webhook_id: String,

    pub ntfy_enabled: bool,
    pub ntfy_server: String,
    pub ntfy_topic: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ntfy_token: Option<String>,
    pub ntfy_token_protected: Option<String>,
    pub has_ntfy_token: bool,

    pub discord_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discord_webhook: Option<String>,
    pub discord_webhook_protected: Option<String>,
    pub has_discord_webhook: bool,

    pub telegram_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub telegram_token: Option<String>,
    pub telegram_token_protected: Option<String>,
    pub has_telegram_token: bool,
    pub telegram_chat_id: String,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        NotificationSettings {
            enabled: false,
            smtp_host: String::new(),
            smtp_port: 587,
            security: SmtpSecurity::Auto,
            user: String::new(),
            password: None,
            password_protected: None,
            has_password: false,
            from: String::new(),
            to: String::new(),
            on_success: false,
            on_warning: true,
            on_failure: true,
            ha_enabled: false,
            ha_url: String::new(),
            ha_token: None,
            ha_token_protected: None,
            has_ha_token: false,
            ha_webhook_id: String::new(),
            ntfy_enabled: false,
            ntfy_server: "https://ntfy.sh".into(),
            ntfy_topic: String::new(),
            ntfy_token: None,
            ntfy_token_protected: None,
            has_ntfy_token: false,
            discord_enabled: false,
            discord_webhook: None,
            discord_webhook_protected: None,
            has_discord_webhook: false,
            telegram_enabled: false,
            telegram_token: None,
            telegram_token_protected: None,
            has_telegram_token: false,
            telegram_chat_id: String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum NotifyChannel {
    #[default]
    Email,
    HomeAssistant,
    Ntfy,
    Discord,
    Telegram,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct NotifyTestRequest {
    pub channel: NotifyChannel,
    pub settings: NotificationSettings,
}

/// Light or dark look; Auto follows Windows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    #[default]
    Auto,
    Light,
    Dark,
}

/// App-wide settings (new in 1.0).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub check_updates: bool,
    pub download_updates: bool,
    pub install_when_idle: bool,
    /// 0 = full speed … 100 = gentlest. Lowers priority and limits disk reads during backups.
    pub throttle: i32,
    /// Optional cap on how fast backups read, in MB/s (0 = no cap).
    pub max_mb_per_sec: i32,
    /// Worker threads for compression (0 = automatic).
    pub threads: i32,
    pub status_page: bool,
    pub status_page_port: u16,
    /// Optional key the status page needs (?key=…); empty = open to the local network.
    pub status_page_key: String,
    pub minimize_to_tray: bool,
    pub show_progress_popup: bool,
    /// Auto (follow Windows), Light or Dark.
    pub theme: ThemeMode,
}

impl Default for AppSettings {
    fn default() -> Self {
        AppSettings {
            check_updates: true,
            download_updates: true,
            install_when_idle: false,
            throttle: 0,
            max_mb_per_sec: 0,
            threads: 0,
            status_page: false,
            status_page_port: 8765,
            status_page_key: String::new(),
            minimize_to_tray: true,
            show_progress_popup: true,
            theme: ThemeMode::Auto,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct FileVersionHit {
    pub backup_id: String,
    pub job_name: String,
    #[serde(with = "dt::option")]
    pub backup_time: Option<DateTime<Local>>,
    pub entry_path: String,
    pub name: String,
    pub original_path: String,
    pub size: i64,
    #[serde(with = "dt::option")]
    pub modified: Option<DateTime<Local>>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct FileSearchResult {
    pub hits: Vec<FileVersionHit>,
    pub backups_searched: i32,
    pub truncated: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RestorePointInfo {
    pub sequence: i32,
    pub description: String,
    #[serde(with = "dt::option")]
    pub created: Option<DateTime<Local>>,
    #[serde(rename = "type")]
    pub kind: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PresetPreview {
    pub folders: Vec<String>,
    pub bytes: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct StorageDrive {
    pub root: String,
    pub label: String,
    pub total: i64,
    pub free: i64,
    pub jobs: Vec<StorageJob>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct StorageJob {
    pub job_name: String,
    pub folder: String,
    pub count: i32,
    pub bytes: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ConfigExport {
    pub version: i32,
    #[serde(with = "dt")]
    pub exported: DateTime<Local>,
    pub machine: String,
    pub jobs: Vec<BackupJob>,
    pub notifications: Option<NotificationSettings>,
}

impl Default for ConfigExport {
    fn default() -> Self {
        ConfigExport {
            version: 1,
            exported: Local::now(),
            machine: crate::util::machine_name(),
            jobs: vec![],
            notifications: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct CleanItemInfo {
    pub id: String,
    pub group: String,
    pub name: String,
    pub description: String,
    pub warning: Option<String>,
    pub selected_by_default: bool,
    pub available: bool,
    pub note: Option<String>,
    pub bytes: i64,
    pub files: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RunRequest {
    pub id: String,
    /// Run by name instead of id (command line).
    pub name: Option<String>,
    /// Force a full backup even when the task is incremental.
    pub full: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct EmailTestRequest {
    pub job: BackupJob,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct IdleReport {
    /// Seconds since the last keyboard or mouse input in the signed-in session.
    pub idle_seconds: u64,
}
