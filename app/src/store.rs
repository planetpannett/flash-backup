//! Tasks, history and settings, saved as JSON in the data folder (same files as 2.x).

use std::path::PathBuf;
use std::sync::Mutex;

use chrono::{DateTime, Local};

use crate::model::*;
use crate::util::{data_dir, new_id, Error, KeptFile, Res};

pub struct JobStore {
    file: KeptFile,
    jobs: Mutex<Vec<BackupJob>>,
}

impl JobStore {
    pub fn new() -> Self {
        Self::at(data_dir().join("jobs.json"))
    }

    fn at(path: PathBuf) -> Self {
        let (file, jobs) = KeptFile::open::<Vec<BackupJob>>(path, true);
        JobStore { file, jobs: Mutex::new(jobs) }
    }

    pub fn all(&self) -> Vec<BackupJob> {
        self.jobs.lock().unwrap().clone()
    }

    pub fn get(&self, id: &str) -> Option<BackupJob> {
        self.jobs.lock().unwrap().iter().find(|j| j.id == id).cloned()
    }

    pub fn find_by_name(&self, name: &str) -> Option<BackupJob> {
        let jobs = self.jobs.lock().unwrap();
        jobs.iter()
            .find(|j| j.name.eq_ignore_ascii_case(name))
            .or_else(|| jobs.iter().find(|j| j.id == name))
            .cloned()
    }

    pub fn save(&self, mut job: BackupJob) -> Res<BackupJob> {
        let mut jobs = self.jobs.lock().unwrap();
        if let Some(read) = self.file.retry()? {
            *jobs = read;
        }
        job.modified_at = Local::now();
        job.imap_password = None;
        job.zip_password = None;
        job.net_password = None;
        if let Some(existing) = jobs.iter_mut().find(|j| j.id == job.id) {
            job.created_at = existing.created_at;
            *existing = job.clone();
        } else {
            if job.id.trim().is_empty() {
                job.id = new_id();
            }
            job.created_at = Local::now();
            jobs.push(job.clone());
        }
        self.file.save(&*jobs)?;
        Ok(job)
    }

    pub fn delete(&self, id: &str) -> Res<()> {
        let mut jobs = self.jobs.lock().unwrap();
        if let Some(read) = self.file.retry()? {
            *jobs = read;
        }
        jobs.retain(|j| j.id != id);
        self.file.save(&*jobs)
    }
}

const MAX_RECORDS: usize = 3000;

pub struct HistoryStore {
    file: KeptFile,
    items: Mutex<Vec<BackupRecord>>, // newest first
}

impl HistoryStore {
    pub fn new() -> Self {
        let (file, mut items) = KeptFile::open::<Vec<BackupRecord>>(data_dir().join("history.json"), false);
        // Anything still "Running" was interrupted by a crash, shutdown or power loss.
        let mut changed = false;
        for r in items.iter_mut().filter(|r| r.status == RunStatus::Running) {
            r.status = RunStatus::Failed;
            if r.finished.is_none() {
                r.finished = Some(r.started);
            }
            r.message = "Interrupted (the computer shut down or Flash Backup stopped while it was running).".into();
            changed = true;
        }
        let s = HistoryStore { file, items: Mutex::new(items) };
        if changed {
            s.persist(&s.items.lock().unwrap());
        }
        s
    }

    fn persist(&self, items: &[BackupRecord]) {
        if let Err(e) = self.file.save(&items) {
            crate::log::warn(&format!("Couldn't save the history: {e}"));
        }
    }

    pub fn all(&self) -> Vec<BackupRecord> {
        self.items.lock().unwrap().clone()
    }

    pub fn get(&self, id: &str) -> Option<BackupRecord> {
        self.items.lock().unwrap().iter().find(|r| r.id == id).cloned()
    }

    pub fn find_by_output(&self, output: &str) -> Option<BackupRecord> {
        self.items.lock().unwrap().iter().find(|r| r.kind == RunKind::Backup && r.output.eq_ignore_ascii_case(output)).cloned()
    }

    pub fn add(&self, record: &BackupRecord) {
        let mut items = self.items.lock().unwrap();
        // It couldn't be read when Flash Backup started: once it can be, put the older entries back.
        if let Ok(Some(mut old)) = self.file.retry::<Vec<BackupRecord>>() {
            old.retain(|o| !items.iter().any(|i| i.id == o.id));
            items.append(&mut old);
        }
        items.insert(0, record.clone());
        items.truncate(MAX_RECORDS);
        self.persist(&items);
    }

    pub fn update(&self, record: &BackupRecord) {
        let mut items = self.items.lock().unwrap();
        if let Some(r) = items.iter_mut().find(|r| r.id == record.id) {
            *r = record.clone();
        } else {
            items.insert(0, record.clone());
        }
        self.persist(&items);
    }

    pub fn mark_removed(&self, output: &str) {
        let mut items = self.items.lock().unwrap();
        for r in items.iter_mut().filter(|r| r.kind == RunKind::Backup && r.output.eq_ignore_ascii_case(output)) {
            r.removed = true;
        }
        self.persist(&items);
    }

    pub fn delete(&self, id: &str, delete_file: bool) -> Res<()> {
        let mut items = self.items.lock().unwrap();
        let Some(pos) = items.iter().position(|r| r.id == id) else {
            return Err(Error::msg("That history entry no longer exists."));
        };
        let r = items[pos].clone();
        if r.status == RunStatus::Running {
            return Err(Error::msg("You can't remove a task that is still running."));
        }
        if delete_file && r.kind == RunKind::Backup && !r.removed && !r.output.is_empty() {
            if r.job_kind.is_zip() && r.output.to_lowercase().ends_with(".zip") {
                // Later incremental backups may still need files from this one.
                let dependents = crate::engine::archive::dependents_of(&r.output);
                if !dependents.is_empty() {
                    return Err(Error::msg(format!(
                        "{} later incremental backup(s) still use files stored in this one. Delete those first, or keep this file.",
                        dependents.len()
                    )));
                }
                std::fs::remove_file(&r.output).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) })?;
            } else if r.job_kind.is_image() && std::path::Path::new(&r.output).join("layout.json").exists() {
                std::fs::remove_dir_all(&r.output)?;
            }
        }
        items.remove(pos);
        self.persist(&items);
        Ok(())
    }

    /// Deletes the zip files and image folders a task made (system images are left alone).
    pub fn delete_backup_files(&self, job_id: &str) -> (i32, i64) {
        let mut items = self.items.lock().unwrap();
        let (mut count, mut bytes) = (0, 0i64);
        for r in items.iter_mut().filter(|r| r.kind == RunKind::Backup && r.job_id == job_id && !r.removed && !r.output.is_empty()) {
            let p = std::path::Path::new(&r.output);
            let result = if r.job_kind.is_zip() && p.is_file() {
                std::fs::remove_file(p)
            } else if r.job_kind.is_image() && p.join("layout.json").exists() {
                std::fs::remove_dir_all(p)
            } else {
                continue;
            };
            match result {
                Ok(()) => {
                    r.removed = true;
                    count += 1;
                    bytes += r.output_bytes;
                }
                Err(e) => crate::log::warn(&format!("Couldn't delete {}: {e}", r.output)),
            }
        }
        self.persist(&items);
        (count, bytes)
    }

    /// Start of the latest successful run, and the latest finished attempt, for a task.
    pub fn job_state(&self, job_id: &str) -> (Option<DateTime<Local>>, Option<BackupRecord>) {
        let items = self.items.lock().unwrap();
        let mut runs = items
            .iter()
            .filter(|r| matches!(r.kind, RunKind::Backup | RunKind::Sync) && r.job_id == job_id && r.status != RunStatus::Running);
        let last = runs.clone().next().cloned();
        let ok = runs.find(|r| r.is_success()).map(|r| r.started);
        (ok, last)
    }

    /// How many of a task's latest runs failed one after another (newest first).
    pub fn failures_in_a_row(&self, job_id: &str) -> usize {
        self.items
            .lock()
            .unwrap()
            .iter()
            .filter(|r| matches!(r.kind, RunKind::Backup | RunKind::Sync) && r.job_id == job_id && r.status != RunStatus::Running)
            .take_while(|r| r.status == RunStatus::Failed)
            .count()
    }

    /// Backups of a task that are still on disk, newest first.
    pub fn backups_of(&self, job_id: &str) -> Vec<BackupRecord> {
        self.items
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.kind == RunKind::Backup && r.job_id == job_id && r.is_restorable())
            .cloned()
            .collect()
    }
}

/// A single settings object saved as JSON.
pub struct SettingsStore<T> {
    file: KeptFile,
    value: Mutex<T>,
}

impl<T: Clone + Default + serde::Serialize + serde::de::DeserializeOwned> SettingsStore<T> {
    pub fn new(name: &str) -> Self {
        let (file, value) = KeptFile::open(data_dir().join(name), true);
        SettingsStore { file, value: Mutex::new(value) }
    }

    pub fn get(&self) -> T {
        self.value.lock().unwrap().clone()
    }

    pub fn set(&self, v: T) -> Res<()> {
        let mut cur = self.value.lock().unwrap();
        if let Some(read) = self.file.retry::<T>()? {
            // What's being saved was based on the defaults, not on the real settings.
            *cur = read;
            return Err(Error::msg("The saved settings can be read again now. Check them and make your change once more."));
        }
        self.file.save(&v)?;
        *cur = v;
        Ok(())
    }
}

/// Small state that must survive restarts: tasks to carry on, last drive state, last idle runs.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EngineState {
    /// Task ids stopped part-way that should carry on at the next start.
    pub resume: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> PathBuf {
        let d = std::env::temp_dir().join(format!("flashbackup-store-{}", new_id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn job(name: &str) -> BackupJob {
        BackupJob { name: name.into(), ..Default::default() }
    }

    #[cfg(windows)]
    #[test]
    fn a_locked_task_file_is_never_overwritten() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = folder();
        let file = d.join("jobs.json");
        JobStore::at(file.clone()).save(job("Photos")).unwrap();
        let before = std::fs::read(&file).unwrap();
        // Another program has it open and lets nobody else in.
        let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
        let s = JobStore::at(file.clone());
        assert!(s.all().is_empty());
        assert!(s.save(job("New")).is_err());
        drop(lock);
        assert_eq!(std::fs::read(&file).unwrap(), before);
        // Once it can be read, the old tasks are back and saving works.
        s.save(job("New")).unwrap();
        let names: Vec<String> = JobStore::at(file).all().into_iter().map(|j| j.name).collect();
        assert_eq!(names, vec!["Photos", "New"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_damaged_or_missing_task_file_comes_back_from_the_second_copy() {
        let d = folder();
        let file = d.join("jobs.json");
        JobStore::at(file.clone()).save(job("Photos")).unwrap();
        std::fs::write(&file, "[{\"na").unwrap();
        assert_eq!(JobStore::at(file.clone()).all().len(), 1);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(JobStore::at(file).all().len(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }
}
