//! Everything that runs backups. Hosted by the Windows service (runs from start-up, no sign-in
//! needed) or inside the app when the service isn't installed.

pub mod archive;
pub mod email;
pub mod notify;
pub mod presets;
pub mod progress;
pub mod restore;
pub mod retention;
pub mod schedule;
pub mod sync;
pub mod sysimage;
pub mod updater;
pub mod vss;
pub mod zipb;

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local};
use serde_json::{json, Value};

use self::progress::{Cancel, Progress, StopReason, Throttle};
use crate::disk;
use crate::model::*;
use crate::secret::{protect, unprotect};
use crate::store::{EngineState, HistoryStore, JobStore, SettingsStore};
use crate::util::*;

/// What a running task gets: progress, stop/pause, speed limit and stores.
#[derive(Clone)]
pub struct RunCtx {
    pub progress: Progress,
    pub cancel: Cancel,
    pub throttle: Throttle,
    pub threads: usize,
    pub history: Arc<HistoryStore>,
    /// Make a full backup even if the task is incremental.
    pub force_full: bool,
    /// Carry on from a run that stopped part-way.
    pub resume: bool,
}

#[derive(Clone, Debug)]
enum Work {
    Job { id: String, manual: bool, full: bool, resume: bool },
    Restore(RestoreRequest),
    Op(OperationRequest),
}

impl Work {
    fn job_id(&self) -> Option<&str> {
        match self {
            Work::Job { id, .. } => Some(id),
            _ => None,
        }
    }
}

#[derive(Default)]
struct Runner {
    queue: VecDeque<Work>,
    current: Option<(Work, Cancel)>,
    last_finished: Option<BackupRecord>,
    stopping: bool,
}

pub struct Engine {
    pub mode: String,
    pub jobs: Arc<JobStore>,
    pub history: Arc<HistoryStore>,
    notify: SettingsStore<NotificationSettings>,
    pub settings: SettingsStore<AppSettings>,
    state: SettingsStore<EngineState>,
    progress: Progress,
    runner: Mutex<Runner>,
    wake: Condvar,
    realtime: sync::RealTime,
    pub update: Arc<Mutex<UpdateState>>,
    started: DateTime<Local>,
    idle_seconds: AtomicU64,
    idle_reported: Mutex<Option<Instant>>,
    drive_ready: Mutex<HashMap<String, bool>>,
    stop: AtomicBool,
    pub status_page_url: Mutex<Option<String>>,
}

impl Engine {
    /// Creates the engine and starts its worker and scheduler threads.
    pub fn start(mode: &str) -> Arc<Engine> {
        crate::log::init();
        if let Err(e) = crate::system::protect_data_folder() {
            crate::log::error(&format!("The data folder couldn't be limited to administrators: {e}"));
        }
        let engine = Arc::new_cyclic(|weak: &Weak<Engine>| {
            let w = weak.clone();
            let full_sync: Arc<dyn Fn(String) + Send + Sync> = Arc::new(move |id: String| {
                if let Some(e) = w.upgrade() {
                    let _ = e.start_job(&id, false, false, false);
                }
            });
            Engine {
                mode: mode.to_string(),
                jobs: Arc::new(JobStore::new()),
                history: Arc::new(HistoryStore::new()),
                notify: SettingsStore::new("notifications.json"),
                settings: SettingsStore::new("settings.json"),
                state: SettingsStore::new("state.json"),
                progress: Progress::default(),
                runner: Mutex::new(Runner::default()),
                wake: Condvar::new(),
                realtime: sync::RealTime::new(full_sync),
                update: Arc::new(Mutex::new(UpdateState::default())),
                started: Local::now(),
                idle_seconds: AtomicU64::new(0),
                idle_reported: Mutex::new(None),
                drive_ready: Mutex::new(HashMap::new()),
                stop: AtomicBool::new(false),
                status_page_url: Mutex::new(None),
            }
        });
        crate::log::info(&format!("Flash Backup {VERSION} engine started ({mode})."));
        // A downloaded update that's no longer newer (it was installed) is removed.
        if let Ok(rd) = std::fs::read_dir(updater::updates_dir()) {
            for e in rd.flatten() {
                let _ = std::fs::remove_file(e.path());
            }
        }
        let e1 = engine.clone();
        std::thread::Builder::new().name("worker".into()).spawn(move || e1.worker_loop()).ok();
        let e2 = engine.clone();
        std::thread::Builder::new().name("scheduler".into()).spawn(move || e2.scheduler_loop()).ok();
        engine
    }

    // ------------------------------------------------------------------ queue

    pub fn start_job(&self, id: &str, manual: bool, full: bool, resume: bool) -> Res<String> {
        let job = self.jobs.get(id).ok_or_else(|| Error::msg("That task no longer exists."))?;
        let mut r = self.runner.lock().unwrap();
        if r.stopping {
            bail!("Flash Backup is shutting down.");
        }
        if r.current.as_ref().and_then(|c| c.0.job_id()) == Some(id) {
            return Ok("running".into());
        }
        if r.queue.iter().any(|w| w.job_id() == Some(id)) {
            return Ok("queued".into());
        }
        let busy = r.current.is_some();
        r.queue.push_back(Work::Job { id: id.to_string(), manual, full, resume });
        self.wake.notify_all();
        if busy {
            crate::log::info(&format!("Task '{}' queued.", job.name));
            Ok("queued".into())
        } else {
            Ok("started".into())
        }
    }

    fn start_exclusive(&self, work: Work) -> Res<String> {
        let mut r = self.runner.lock().unwrap();
        if r.stopping {
            bail!("Flash Backup is shutting down.");
        }
        if r.current.is_some() {
            bail!("Another task is running. Try again when it finishes.");
        }
        r.queue.push_front(work);
        self.wake.notify_all();
        Ok("started".into())
    }

    fn is_running(&self, id: &str) -> bool {
        self.runner.lock().unwrap().current.as_ref().and_then(|c| c.0.job_id()) == Some(id)
    }

    fn remove_from_queue(&self, id: &str) {
        self.runner.lock().unwrap().queue.retain(|w| w.job_id() != Some(id));
    }

    fn current_cancel(&self) -> Option<Cancel> {
        self.runner.lock().unwrap().current.as_ref().map(|c| c.1.clone())
    }

    pub fn cancel(&self) {
        if let Some(c) = self.current_cancel() {
            c.cancel();
            self.progress.update(|p| {
                p.cancel_requested = true;
                p.phase = "Cancelling".into();
                p.paused = false;
            });
        }
    }

    pub fn set_paused(&self, paused: bool) {
        if let Some(c) = self.current_cancel() {
            c.set_paused(paused);
            self.progress.update(|p| p.paused = paused);
        }
    }

    /// Stops the running backup, keeping what's done; it carries on next time.
    pub fn stop_for_later(&self) {
        if let Some(c) = self.current_cancel() {
            c.save_and_stop();
            self.progress.update(|p| {
                p.phase = "Saving what's done".into();
                p.paused = false;
            });
        }
    }

    fn worker_loop(self: Arc<Self>) {
        vss::cleanup_leftovers();
        crate::disk::tools::cleanup_leftovers();
        loop {
            let (work, cancel) = {
                let mut r = self.runner.lock().unwrap();
                loop {
                    if r.stopping {
                        return;
                    }
                    if let Some(w) = r.queue.pop_front() {
                        let c = Cancel::new();
                        r.current = Some((w.clone(), c.clone()));
                        break (w, c);
                    }
                    r = self.wake.wait(r).unwrap();
                }
            };
            let record = self.execute(&work, &cancel);
            let mut r = self.runner.lock().unwrap();
            r.current = None;
            if let Some(rec) = record {
                r.last_finished = Some(rec);
            }
            // Skip queued tasks that were deleted meanwhile.
            let jobs = self.jobs.clone();
            r.queue.retain(|w| w.job_id().map(|id| jobs.get(id).is_some()).unwrap_or(true));
        }
    }

    fn run_ctx(&self, cancel: &Cancel, force_full: bool, resume: bool, gentle_job: bool) -> RunCtx {
        let s = self.settings.get();
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        let mut threads = if s.threads > 0 { s.threads as usize } else { (cores / 2).clamp(1, 6) };
        if s.throttle >= 50 || gentle_job {
            threads = threads.min(2);
        }
        if s.throttle >= 80 {
            threads = 1;
        }
        RunCtx {
            progress: self.progress.clone(),
            cancel: cancel.clone(),
            throttle: Throttle::new(s.throttle, s.max_mb_per_sec),
            threads,
            history: self.history.clone(),
            force_full,
            resume,
        }
    }

    fn set_resume(&self, id: &str, pending: bool) {
        let mut st = self.state.get();
        let had = st.resume.iter().any(|x| x == id);
        if pending && !had {
            st.resume.push(id.to_string());
        } else if !pending && had {
            st.resume.retain(|x| x != id);
        } else {
            return;
        }
        let _ = self.state.set(st);
    }

    fn execute(&self, work: &Work, cancel: &Cancel) -> Option<BackupRecord> {
        let mut job: Option<BackupJob> = None;
        let mut backup: Option<BackupRecord> = None;
        let (force_full, resume) = match work {
            Work::Job { full, resume, .. } => (*full, *resume),
            _ => (false, false),
        };
        let mut record = match work {
            Work::Op(op) => {
                backup = op.backup_id.as_deref().and_then(|id| self.history.get(id));
                let title = operation_title(op, backup.as_ref());
                BackupRecord {
                    kind: operation_run_kind(op.kind),
                    job_id: backup.as_ref().map(|b| b.job_id.clone()).unwrap_or_default(),
                    job_name: backup.as_ref().map(|b| b.job_name.clone()).unwrap_or_else(|| title.clone()),
                    title,
                    job_kind: backup.as_ref().map(|b| b.job_kind).unwrap_or(JobKind::Disk),
                    manual: true,
                    ..Default::default()
                }
            }
            Work::Restore(req) => {
                backup = self.history.get(&req.backup_id);
                let b = backup.as_ref()?;
                BackupRecord {
                    kind: RunKind::Restore,
                    job_id: b.job_id.clone(),
                    job_name: b.job_name.clone(),
                    title: format!("Restore from {}", b.job_name),
                    job_kind: b.job_kind,
                    manual: true,
                    source: b.output.clone(),
                    ..Default::default()
                }
            }
            Work::Job { id, manual, .. } => {
                let j = self.jobs.get(id)?;
                let r = BackupRecord {
                    kind: if j.kind.is_sync() { RunKind::Sync } else { RunKind::Backup },
                    job_id: j.id.clone(),
                    job_name: j.name.clone(),
                    job_kind: j.kind,
                    manual: *manual,
                    ..Default::default()
                };
                job = Some(j);
                r
            }
        };
        self.history.add(&record);
        let can_pause = matches!(work, Work::Restore(_)) || job.as_ref().map(|j| j.kind != JobKind::SystemImage).unwrap_or(false);
        self.progress.begin(&record, can_pause);
        crate::log::info(&format!("{:?} '{}' started.", record.kind, record.display_name()));
        let ctx = self.run_ctx(cancel, force_full, resume, job.as_ref().map(|j| j.low_priority).unwrap_or(false));

        let result: Res<()> = (|| {
            let _awake = crate::win::KeepAwake::new();
            match work {
                Work::Op(op) => self.run_operation(op, backup.as_ref(), &mut record, &ctx),
                Work::Restore(req) => {
                    let b = backup.as_ref().unwrap();
                    let pw = self.password_for_backup(b, req.password.as_deref())?;
                    restore::run(b, req, &mut record, pw.as_deref(), &ctx)
                }
                Work::Job { .. } => self.run_job(job.as_ref().unwrap(), &mut record, &ctx),
            }
        })();

        match result {
            Ok(()) => {
                if record.status == RunStatus::Running {
                    record.status = RunStatus::Succeeded;
                }
            }
            Err(e) if e.cancelled => {
                if cancel.reason() == StopReason::SaveAndStop {
                    record.status = RunStatus::Cancelled;
                    record.message = "Stopped before anything was saved. It carries on the next time Flash Backup starts.".into();
                    if let Some(j) = &job {
                        self.set_resume(&j.id, true);
                    }
                } else {
                    record.status = RunStatus::Cancelled;
                    record.message = "Cancelled.".into();
                }
            }
            Err(e) => {
                record.status = RunStatus::Failed;
                record.message = e.message.clone();
                crate::log::error(&format!("{:?} '{}' failed: {}", record.kind, record.display_name(), e.message));
            }
        }
        if let Some(j) = &job {
            match record.status {
                RunStatus::Partial => self.set_resume(&j.id, true),
                RunStatus::Succeeded | RunStatus::CompletedWithWarnings => self.set_resume(&j.id, false),
                _ => {}
            }
            if !j.run_after.trim().is_empty() {
                self.progress.phase("Running the \"after\" command");
                match run_hook(j, &j.run_after, &record, &format!("{:?}", record.status), &Cancel::new()) {
                    Ok(0) => {}
                    Ok(code) => crate::log::warn(&format!("The \"after\" command for '{}' exited with code {code}.", j.name)),
                    Err(e) => crate::log::warn(&format!("The \"after\" command for '{}' couldn't run: {e}", j.name)),
                }
            }
        }
        record.finished = Some(Local::now());
        self.history.update(&record);
        self.progress.end();
        crate::log::info(&format!("{:?} '{}' finished: {:?}. {}", record.kind, record.display_name(), record.status, record.message));
        notify::notify(self.notify.get(), record.clone());
        Some(record)
    }

    fn run_job(&self, job: &BackupJob, record: &mut BackupRecord, ctx: &RunCtx) -> Res<()> {
        let _bg = job.low_priority.then(crate::win::BackgroundMode::enter);
        // Network destination: sign in to the share first.
        let share = (is_unc(&job.destination) && !job.net_user.trim().is_empty()).then(|| job.destination.clone());
        if let Some(dest) = &share {
            ctx.progress.phase("Connecting to the network folder");
            let pw = unprotect(job.net_password_protected.as_deref())?;
            crate::win::connect_share(dest, job.net_user.trim(), &pw)?;
        }
        let result = (|| {
            if !job.run_before.trim().is_empty() {
                ctx.progress.phase("Running the \"before\" command");
                let code = run_hook(job, &job.run_before, record, "", &ctx.cancel)?;
                if code != 0 {
                    if job.stop_if_before_fails {
                        bail!("The \"before\" command failed (exit code {code}), so the backup didn't run. See the log for its output.");
                    }
                    crate::log::warn(&format!("The \"before\" command for '{}' failed (exit code {code}); continuing.", job.name));
                }
            }
            match job.kind {
                JobKind::Files | JobKind::Outlook | JobKind::GameSaves | JobKind::Drivers | JobKind::Settings => zipb::run(job, record, ctx)?,
                JobKind::Email => email::run(job, record, ctx)?,
                JobKind::SystemImage => sysimage::run(job, record, ctx)?,
                JobKind::Disk | JobKind::Partition => disk::image::backup(job, record, ctx)?,
                _ => sync::run(job, record, ctx)?,
            }
            if job.verify_after && !record.output.is_empty() && matches!(record.status, RunStatus::Running | RunStatus::Succeeded | RunStatus::CompletedWithWarnings) {
                self.verify_after(job, record, ctx)?;
            }
            // Old backups are only cleared away once the new one is known to be good, so a
            // failed or damaged backup can never cost you the ones that worked.
            if job.kind.has_retention()
                && !record.output.is_empty()
                && matches!(record.status, RunStatus::Succeeded | RunStatus::CompletedWithWarnings | RunStatus::Partial)
            {
                let safe = safe_file_name(&job.name);
                let dir = Path::new(&full_path(&job.destination)).join(&safe);
                retention::apply(job, &dir, &safe, &self.history, job.kind.is_image());
            }
            Ok(())
        })();
        if let Some(dest) = &share {
            crate::win::disconnect_share(dest);
        }
        result
    }

    fn verify_after(&self, job: &BackupJob, record: &mut BackupRecord, ctx: &RunCtx) -> Res<()> {
        if !(job.kind.is_zip() || job.kind.is_image()) {
            return Ok(());
        }
        ctx.progress.update(|p| {
            p.phase = "Checking the backup".into();
            p.percent = 0.0;
            p.bytes_done = 0;
            p.files_done = 0;
            p.transfer_started = Some(Local::now());
        });
        let mut check = BackupRecord { kind: RunKind::Verify, ..Default::default() };
        if job.kind.is_zip() {
            let pw = zipb::password_for(job)?;
            // A zip that can't even be opened is a failed check, not a crash of the run.
            if let Err(e) = zipb::verify(record, &mut check, pw.as_deref(), ctx, job.verify_full) {
                if e.cancelled {
                    return Err(e);
                }
                check.status = RunStatus::Failed;
                check.message = e.message;
            }
        } else {
            self.history.update(record);
            disk::image::verify(record, &mut check, ctx)?;
        }
        if check.status == RunStatus::Failed {
            record.status = RunStatus::Failed;
            record.message = format!("{} The check afterwards found a problem: {}", record.message, check.message).trim().to_string();
            if job.kind.is_zip() && !check.message.contains("older backup") {
                // A damaged zip can't be trusted, and a full one can be very big: remove it.
                if std::fs::remove_file(&record.output).is_ok() {
                    crate::log::warn(&format!("Deleted the damaged backup {}", record.output));
                    record.removed = true;
                    record.message.push_str(" The damaged zip was deleted; your earlier backups were kept.");
                }
            }
        } else {
            record.message = format!("{} Checked afterwards: no damage found.", record.message).trim().to_string();
        }
        Ok(())
    }

    fn run_operation(&self, op: &OperationRequest, backup: Option<&BackupRecord>, record: &mut BackupRecord, ctx: &RunCtx) -> Res<()> {
        use disk::image;
        match op.kind {
            OperationKind::SystemClone => image::clone_disk(op, true, record, ctx),
            OperationKind::DiskClone => image::clone_disk(op, false, record, ctx),
            OperationKind::PartitionClone => image::clone_partition(op, record, ctx),
            OperationKind::RestoreDisk => image::restore_disk(op, need(backup)?, record, ctx),
            OperationKind::RestorePartition => image::restore_partition(op, need(backup)?, record, ctx),
            OperationKind::WipeDisk => image::wipe_disk(op, record, ctx),
            OperationKind::WipePartition => image::wipe_partition(op, record, ctx),
            OperationKind::CheckImage => image::verify(need(backup)?, record, ctx),
            OperationKind::CheckZip => {
                let b = need(backup)?;
                let pw = self.password_for_backup(b, None)?;
                zipb::verify(b, record, pw.as_deref(), ctx, true)
            }
            OperationKind::ManagePartition => disk::partition::run(op, record, ctx),
            OperationKind::WipeFreeSpace => disk::tools::wipe_free_space(op, record, ctx),
            OperationKind::CleanUp => disk::cleaner::run(op, record, ctx),
            OperationKind::ShredFiles => disk::tools::shred(op, record, ctx),
        }
    }

    /// The password for an encrypted backup: the one typed in, or the task's saved one.
    fn password_for_backup(&self, backup: &BackupRecord, given: Option<&str>) -> Res<Option<String>> {
        if let Some(p) = given.filter(|p| !p.is_empty()) {
            return Ok(Some(p.to_string()));
        }
        if !backup.encrypted {
            return Ok(None);
        }
        match self.jobs.get(&backup.job_id) {
            Some(j) if j.zip_password_protected.is_some() => Ok(Some(unprotect(j.zip_password_protected.as_deref())?)),
            _ => Err(Error::msg("This backup is encrypted. Enter its password.")),
        }
    }

    // ------------------------------------------------------------------ scheduler

    fn scheduler_loop(self: Arc<Self>) {
        let mut first = true;
        let mut last_update_check: Option<Instant> = None;
        while !self.stop.load(Ordering::SeqCst) {
            let jobs = self.jobs.all();
            self.realtime.refresh(&jobs);
            if first {
                first = false;
                // Carry on with backups that stopped part-way (paused, or Windows shut down).
                for id in self.state.get().resume {
                    if self.jobs.get(&id).is_some() {
                        crate::log::info(&format!("Carrying on with task {id}, which stopped part-way."));
                        let _ = self.start_job(&id, false, false, true);
                    } else {
                        self.set_resume(&id, false);
                    }
                }
            }
            if let Err(e) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.check_schedules(&jobs))) {
                crate::log::error(&format!("Schedule check failed: {e:?}"));
            }
            // Updates: check at start and every 6 hours.
            let s = self.settings.get();
            if s.check_updates && last_update_check.map(|t| t.elapsed() > Duration::from_secs(6 * 3600)).unwrap_or(true) {
                last_update_check = Some(Instant::now());
                let (u, dl) = (self.update.clone(), s.download_updates);
                std::thread::spawn(move || {
                    if let Err(e) = updater::check(&u, dl) {
                        crate::log::warn(&e.message);
                    }
                });
            }
            if s.install_when_idle && self.update.lock().unwrap().ready_file.is_some() {
                let busy = self.runner.lock().unwrap().current.is_some();
                if !busy && self.idle_secs() > 15 * 60 {
                    let _ = updater::install(&self.update);
                }
            }
            for _ in 0..40 {
                if self.stop.load(Ordering::SeqCst) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    }

    /// Seconds without keyboard or mouse use (reported by the app when the service runs tasks).
    fn idle_secs(&self) -> u64 {
        if self.mode == "Local" {
            return crate::win::idle_seconds();
        }
        match *self.idle_reported.lock().unwrap() {
            Some(t) if t.elapsed() < Duration::from_secs(120) => self.idle_seconds.load(Ordering::SeqCst) + t.elapsed().as_secs(),
            _ => 0,
        }
    }

    fn drive_plugged_in(&self, job: &BackupJob, last_success: Option<DateTime<Local>>, now: DateTime<Local>) -> bool {
        let ready = crate::win::drive_ready(&job.destination);
        let mut map = self.drive_ready.lock().unwrap();
        let was = map.insert(job.id.clone(), ready);
        // Only on the change from "not connected" to "connected".
        if was != Some(false) || !ready {
            return false;
        }
        last_success.map(|s| now - s >= chrono::Duration::hours(job.min_hours_between_drive_runs.max(0) as i64)).unwrap_or(true)
    }

    fn check_schedules(&self, jobs: &[BackupJob]) {
        let now = Local::now();
        let idle = self.idle_secs();
        for job in jobs.iter().filter(|j| j.enabled && j.kind != JobKind::SyncRealTime) {
            {
                let r = self.runner.lock().unwrap();
                if r.current.as_ref().and_then(|c| c.0.job_id()) == Some(&job.id) || r.queue.iter().any(|w| w.job_id() == Some(&job.id)) {
                    continue;
                }
            }
            let (last_ok, last) = self.history.job_state(&job.id);
            if job.run_when_drive_plugged && !job.kind.is_sync() && self.drive_plugged_in(job, last_ok, now) {
                crate::log::info(&format!("The backup drive for '{}' was plugged in.", job.name));
                let _ = self.start_job(&job.id, false, false, false);
                continue;
            }
            if schedule::idle_due(job, idle, last.as_ref(), now) {
                crate::log::info(&format!("The PC is idle: running '{}'.", job.name));
                let _ = self.start_job(&job.id, false, false, false);
                continue;
            }
            if schedule::is_due(job, last_ok, last.as_ref(), self.history.failures_in_a_row(&job.id), now, self.started) {
                crate::log::info(&format!("Scheduled task '{}' is due.", job.name));
                let _ = self.start_job(&job.id, false, false, false);
            }
        }
    }

    /// Windows is shutting down: run "at shutdown" tasks (within `limit`), then stop the
    /// running backup keeping what's done, so it carries on next time.
    pub fn on_shutdown(&self, limit: Duration) {
        let start = Instant::now();
        let now = Local::now();
        let due: Vec<BackupJob> = self
            .jobs
            .all()
            .into_iter()
            .filter(|j| schedule::shutdown_due(j, self.history.job_state(&j.id).1.as_ref(), now))
            .collect();
        for j in &due {
            crate::log::info(&format!("Windows is shutting down: running '{}'.", j.name));
            let _ = self.start_job(&j.id, false, false, false);
        }
        if !due.is_empty() {
            let ids: Vec<String> = due.iter().map(|j| j.id.clone()).collect();
            while start.elapsed() < limit.saturating_sub(Duration::from_secs(20)) {
                let r = self.runner.lock().unwrap();
                let busy = r.current.as_ref().and_then(|c| c.0.job_id()).map(|id| ids.iter().any(|x| x == id)).unwrap_or(false)
                    || r.queue.iter().any(|w| w.job_id().map(|id| ids.iter().any(|x| x == id)).unwrap_or(false));
                drop(r);
                if !busy {
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        }
        self.stop_all(Duration::from_secs(15));
    }

    /// Stops everything (keeping partial work where possible) and waits up to `wait`.
    pub fn stop_all(&self, wait: Duration) {
        self.stop.store(true, Ordering::SeqCst);
        self.realtime.stop_all();
        {
            let mut r = self.runner.lock().unwrap();
            r.stopping = true;
            r.queue.clear();
            if let Some((_, c)) = &r.current {
                c.save_and_stop();
            }
            self.wake.notify_all();
        }
        let start = Instant::now();
        while start.elapsed() < wait {
            if self.runner.lock().unwrap().current.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        crate::log::info("Flash Backup engine stopped.");
    }

    // ------------------------------------------------------------------ status

    pub fn status(&self) -> ServiceStatus {
        let now = Local::now();
        let mut s = ServiceStatus { version: VERSION.into(), mode: self.mode.clone(), current: self.progress.snapshot(), ..Default::default() };
        {
            let r = self.runner.lock().unwrap();
            s.last_finished = r.last_finished.clone();
            s.queued = r.queue.len() as i32;
        }
        for job in self.jobs.all().iter().filter(|j| j.enabled && j.kind != JobKind::SyncRealTime) {
            let when = match job.schedule {
                ScheduleKind::Manual | ScheduleKind::WhenIdle | ScheduleKind::AtShutdown => None,
                _ => schedule::next_slot(job, now, self.history.job_state(&job.id).0),
            };
            if when.is_some() {
                s.next_runs.push(NextRun { job_id: job.id.clone(), job_name: job.name.clone(), when });
            }
        }
        s.next_runs.sort_by_key(|n| n.when);
        s.real_time = self.realtime.states();
        s.mounted = disk::mount::mounted();
        s.update = self.update.lock().unwrap().clone();
        s.resume_pending = self.state.get().resume;
        s.status_page_url = self.status_page_url.lock().unwrap().clone();
        s
    }

    // ------------------------------------------------------------------ commands

    /// Handles one call from the app, the command line or the status page.
    pub fn handle(&self, cmd: &str, data: Value) -> Res<Value> {
        fn arg<T: serde::de::DeserializeOwned>(cmd: &str, v: Value) -> Res<T> {
            serde_json::from_value(v).map_err(|e| Error::msg(format!("Command '{cmd}' got an invalid argument: {e}")))
        }
        fn text(v: &Value) -> String {
            v.as_str().map(String::from).unwrap_or_else(|| v.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string())
        }
        let ok = |v: Value| -> Res<Value> { Ok(v) };
        match cmd {
            "status" => ok(serde_json::to_value(self.status())?),
            "jobs.list" => ok(serde_json::to_value(self.jobs.all())?),
            "jobs.save" => {
                let job = validate(arg(cmd, data)?, &self.jobs.all())?;
                let saved = self.jobs.save(job)?;
                self.realtime.refresh(&self.jobs.all());
                ok(serde_json::to_value(saved)?)
            }
            "jobs.delete" => {
                let req: DeleteJobRequest = if data.is_string() { DeleteJobRequest { id: text(&data), delete_backups: false } } else { arg(cmd, data)? };
                ok(json!(self.delete_job(&req)?))
            }
            "jobs.forgetIndex" => {
                zipb::forget_cache(&text(&data));
                ok(json!("The next backup of this task will be a full backup."))
            }
            "run" => {
                let req: RunRequest = if data.is_string() { RunRequest { id: text(&data), ..Default::default() } } else { arg(cmd, data)? };
                let id = match &req.name {
                    Some(n) if !n.is_empty() => self.jobs.find_by_name(n).ok_or_else(|| Error::msg(format!("There's no task called '{n}'.")))?.id,
                    _ => req.id.clone(),
                };
                ok(json!(self.start_job(&id, true, req.full, false)?))
            }
            "cancel" => {
                self.cancel();
                ok(Value::Null)
            }
            "pause" => {
                self.set_paused(true);
                ok(Value::Null)
            }
            "resume" => {
                self.set_paused(false);
                ok(Value::Null)
            }
            "stopLater" => {
                self.stop_for_later();
                ok(Value::Null)
            }
            "history.list" => ok(serde_json::to_value(self.history.all())?),
            "history.delete" => {
                let req: DeleteHistoryRequest = arg(cmd, data)?;
                self.history.delete(&req.id, req.delete_file)?;
                ok(Value::Null)
            }
            "restore" => {
                let req: RestoreRequest = arg(cmd, data)?;
                let b = self.history.get(&req.backup_id).ok_or_else(|| Error::msg("That backup isn't in the history any more."))?;
                if !b.is_restorable() {
                    bail!("Only completed backups that are still on disk can be restored.");
                }
                ok(json!(self.start_exclusive(Work::Restore(req))?))
            }
            "backup.browse" => {
                let req: BrowseRequest = arg(cmd, data)?;
                let b = self.history.get(&req.backup_id).ok_or_else(|| Error::msg("That backup isn't in the history any more."))?;
                let pw = self.password_for_backup(&b, req.password.as_deref())?;
                ok(serde_json::to_value(restore::browse(&b, &req, pw.as_deref())?)?)
            }
            "backup.preview" => {
                let req: PreviewRequest = arg(cmd, data)?;
                let b = self.history.get(&req.backup_id).ok_or_else(|| Error::msg("That backup isn't in the history any more."))?;
                let pw = self.password_for_backup(&b, req.password.as_deref())?;
                ok(serde_json::to_value(restore::preview(&b, &req, pw.as_deref())?)?)
            }
            "backup.extract" => {
                let req: PreviewRequest = arg(cmd, data)?;
                let b = self.history.get(&req.backup_id).ok_or_else(|| Error::msg("That backup isn't in the history any more."))?;
                let pw = self.password_for_backup(&b, req.password.as_deref())?;
                ok(json!(restore::extract_temp(&b, &req.path, pw.as_deref())?.to_string_lossy()))
            }
            "files.search" => {
                let term = text(&data);
                let jobs = self.jobs.clone();
                let r = restore::search_all(&self.history.all(), &term, |b| {
                    if !b.encrypted {
                        return None;
                    }
                    jobs.get(&b.job_id).and_then(|j| unprotect(j.zip_password_protected.as_deref()).ok()).filter(|p| !p.is_empty())
                })?;
                ok(serde_json::to_value(r)?)
            }
            "disks.list" => ok(serde_json::to_value(disk::list_disks()?)?),
            "op.start" => {
                let op: OperationRequest = arg(cmd, data)?;
                ok(json!(self.start_exclusive(Work::Op(op))?))
            }
            "image.info" => {
                let b = self.history.get(&text(&data)).ok_or_else(|| Error::msg("That backup isn't in the history any more."))?;
                ok(serde_json::to_value(disk::image::load_layout(&b)?)?)
            }
            "image.mount" => {
                let req: MountRequest = arg(cmd, data)?;
                ok(serde_json::to_value(self.mount(&req)?)?)
            }
            "image.unmount" => {
                disk::mount::unmount_all();
                ok(Value::Null)
            }
            "partition.limits" => ok(serde_json::to_value(disk::partition::limits(&arg(cmd, data)?)?)?),
            "clean.scan" => ok(serde_json::to_value(disk::cleaner::scan())?),
            "email.test" => {
                let job: BackupJob = arg(cmd, data)?;
                let pw = match job.imap_password.as_deref().filter(|p| !p.is_empty()) {
                    Some(p) => p.to_string(),
                    None => unprotect(self.jobs.get(&job.id).and_then(|j| j.imap_password_protected).or(job.imap_password_protected.clone()).as_deref())?,
                };
                if pw.is_empty() {
                    bail!("Enter the password first.");
                }
                ok(json!(email::test(&job, &pw)?))
            }
            "notify.get" => {
                let mut s = self.notify.get();
                s.has_password = s.password_protected.as_deref().map(|x| !x.is_empty()).unwrap_or(false);
                s.has_ha_token = s.ha_token_protected.as_deref().map(|x| !x.is_empty()).unwrap_or(false);
                s.has_ntfy_token = s.ntfy_token_protected.as_deref().map(|x| !x.is_empty()).unwrap_or(false);
                s.has_discord_webhook = s.discord_webhook_protected.as_deref().map(|x| !x.is_empty()).unwrap_or(false);
                s.has_telegram_token = s.telegram_token_protected.as_deref().map(|x| !x.is_empty()).unwrap_or(false);
                strip_notify_secrets(&mut s, true);
                ok(serde_json::to_value(s)?)
            }
            "notify.save" => {
                let merged = self.merge_notify(arg(cmd, data)?)?;
                self.notify.set(merged)?;
                ok(Value::Null)
            }
            "notify.test" => {
                let req: NotifyTestRequest = arg(cmd, data)?;
                let merged = self.merge_notify(req.settings)?;
                notify::send_test(req.channel, &merged)?;
                ok(json!(match req.channel {
                    NotifyChannel::Email => "Test email sent.",
                    NotifyChannel::HomeAssistant => "Sent. Look for sensor.flash_backup_last_result in Home Assistant.",
                    _ => "Test message sent.",
                }))
            }
            "restorepoints.list" => ok(serde_json::to_value(disk::tools::restore_points()?)?),
            "restorepoints.create" => ok(json!(disk::tools::create_restore_point(&text(&data))?)),
            "presets.gamesaves" => ok(serde_json::to_value(presets::preview_game_saves())?),
            "storage.summary" => ok(serde_json::to_value(self.storage_summary())?),
            "config.export" => {
                let mut jobs = self.jobs.all();
                for j in &mut jobs {
                    j.imap_password = None;
                    j.imap_password_protected = None;
                    j.zip_password = None;
                    j.zip_password_protected = None;
                    j.net_password = None;
                    j.net_password_protected = None;
                }
                let mut n = self.notify.get();
                strip_notify_secrets(&mut n, true);
                ok(serde_json::to_value(ConfigExport { jobs, notifications: Some(n), ..Default::default() })?)
            }
            "config.import" => ok(json!(self.import(arg(cmd, data)?)?)),
            "settings.get" => ok(serde_json::to_value(self.settings.get())?),
            "settings.set" => {
                let mut s: AppSettings = arg(cmd, data)?;
                s.throttle = s.throttle.clamp(0, 100);
                s.max_mb_per_sec = s.max_mb_per_sec.clamp(0, 100_000);
                s.threads = s.threads.clamp(0, 32);
                if s.status_page_port < 1024 {
                    s.status_page_port = 8765;
                }
                self.settings.set(s)?;
                ok(Value::Null)
            }
            "update.check" => {
                let dl = self.settings.get().download_updates;
                updater::check(&self.update, dl)?;
                ok(serde_json::to_value(self.update.lock().unwrap().clone())?)
            }
            "update.install" => {
                if self.runner.lock().unwrap().current.is_some() {
                    bail!("A task is running. Install the update when it finishes.");
                }
                updater::install(&self.update)?;
                ok(Value::Null)
            }
            "idle" => {
                let r: IdleReport = arg(cmd, data)?;
                self.idle_seconds.store(r.idle_seconds, Ordering::SeqCst);
                *self.idle_reported.lock().unwrap() = Some(Instant::now());
                ok(Value::Null)
            }
            "system.recoveryRestart" => {
                crate::system::restart_into_recovery()?;
                ok(json!("Restarting into the Windows recovery screens…"))
            }
            "log.path" => ok(json!(crate::log::today_file().to_string_lossy())),
            _ => bail!("Unknown command '{cmd}'."),
        }
    }

    fn delete_job(&self, req: &DeleteJobRequest) -> Res<String> {
        let job = self.jobs.get(&req.id).ok_or_else(|| Error::msg("That task no longer exists. Refresh the page."))?;
        if self.is_running(&job.id) {
            bail!("\"{}\" is running right now. Cancel it (or wait for it to finish), then delete it.", job.name);
        }
        self.remove_from_queue(&job.id);
        self.jobs.delete(&job.id)?;
        self.realtime.refresh(&self.jobs.all());
        let _ = std::fs::remove_file(data_dir().join("sync").join(format!("{}.json", job.id)));
        zipb::forget_cache(&job.id);
        self.set_resume(&job.id, false);
        crate::log::info(&format!("Task '{}' deleted.", job.name));
        if !req.delete_backups {
            return Ok(format!("\"{}\" was deleted.", job.name));
        }
        let (count, bytes) = self.history.delete_backup_files(&job.id);
        Ok(format!("\"{}\" was deleted, along with {count} backup(s) ({} freed).", job.name, fmt_bytes(bytes)))
    }

    fn merge_notify(&self, mut n: NotificationSettings) -> Res<NotificationSettings> {
        let existing = self.notify.get();
        let pick = |plain: &Option<String>, saved: &Option<String>| -> Res<Option<String>> {
            match plain.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
                Some(p) => Ok(Some(protect(p)?)),
                None => Ok(saved.clone()),
            }
        };
        n.password_protected = pick(&n.password, &existing.password_protected)?;
        n.ha_token_protected = pick(&n.ha_token, &existing.ha_token_protected)?;
        n.ntfy_token_protected = pick(&n.ntfy_token, &existing.ntfy_token_protected)?;
        n.discord_webhook_protected = pick(&n.discord_webhook, &existing.discord_webhook_protected)?;
        n.telegram_token_protected = pick(&n.telegram_token, &existing.telegram_token_protected)?;
        strip_notify_secrets(&mut n, false);
        n.has_password = false;
        n.has_ha_token = false;
        n.has_ntfy_token = false;
        n.has_discord_webhook = false;
        n.has_telegram_token = false;
        n.smtp_port = n.smtp_port.clamp(1, 65535);
        Ok(n)
    }

    fn mount(&self, req: &MountRequest) -> Res<Vec<String>> {
        let b = self.history.get(&req.backup_id).ok_or_else(|| Error::msg("That backup isn't in the history any more."))?;
        if !b.is_restorable() {
            bail!("Only completed backups that are still on disk can be explored.");
        }
        let mut letters = Vec::new();
        if b.job_kind.is_image() {
            let layout = disk::image::load_layout(&b)?;
            for p in layout.partitions.iter().filter(|p| req.partition_index < 0 || p.index == req.partition_index) {
                if req.partition_index < 0 && p.file_system.is_empty() {
                    continue;
                }
                letters.extend(disk::mount::mount(&std::path::Path::new(&b.output).join(&p.file).to_string_lossy())?);
            }
        } else if b.job_kind == JobKind::SystemImage {
            let mut newest: Option<(std::time::SystemTime, std::path::PathBuf)> = None;
            for e in std::fs::read_dir(&b.output).map_err(|_| Error::msg("The system image folder can't be found."))?.flatten() {
                if e.file_name().to_string_lossy().starts_with("Backup ") {
                    let t = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
                    if newest.as_ref().map(|n| t > n.0).unwrap_or(true) {
                        newest = Some((t, e.path()));
                    }
                }
            }
            let (_, dir) = newest.ok_or_else(|| Error::msg("The system image folder doesn't contain an image."))?;
            let mut vhdx: Vec<(u64, std::path::PathBuf)> = std::fs::read_dir(&dir)?
                .flatten()
                .filter(|e| e.path().extension().map(|x| x.eq_ignore_ascii_case("vhdx")).unwrap_or(false))
                .map(|e| (e.metadata().map(|m| m.len()).unwrap_or(0), e.path()))
                .collect();
            vhdx.sort_by(|a, b| b.0.cmp(&a.0));
            for (_, p) in vhdx {
                letters.extend(disk::mount::mount(&p.to_string_lossy())?);
            }
        } else {
            bail!("Zip backups are browsed in the Restore page.");
        }
        Ok(letters)
    }

    fn storage_summary(&self) -> Vec<StorageDrive> {
        let mut drives: Vec<StorageDrive> = Vec::new();
        let mut groups: Vec<(String, Vec<BackupRecord>)> = Vec::new();
        for r in self.history.all().into_iter().filter(|r| r.is_restorable() && !r.output.is_empty()) {
            let key = format!("{}|{}", r.job_id, r.job_name);
            match groups.iter_mut().find(|g| g.0 == key) {
                Some(g) => g.1.push(r),
                None => groups.push((key, vec![r])),
            }
        }
        for (_, records) in groups {
            let first = &records[0];
            let root = path_root(&first.output);
            if root.is_empty() {
                continue;
            }
            let folder = if first.job_kind == JobKind::SystemImage {
                first.output.clone()
            } else {
                std::path::Path::new(&first.output).parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|| first.output.clone())
            };
            let idx = match drives.iter().position(|d| d.root.eq_ignore_ascii_case(&root)) {
                Some(i) => i,
                None => {
                    let mut d = StorageDrive { root: root.clone(), ..Default::default() };
                    if let Some(sp) = crate::win::drive_space(&root) {
                        d.total = sp.total;
                        d.free = sp.free;
                    }
                    if let Some((label, _)) = crate::win::volume_info(&root) {
                        d.label = label;
                    }
                    drives.push(d);
                    drives.len() - 1
                }
            };
            let sys = first.job_kind == JobKind::SystemImage;
            drives[idx].jobs.push(StorageJob {
                job_name: first.job_name.clone(),
                folder,
                count: if sys { 1 } else { records.len() as i32 },
                bytes: if sys { first.output_bytes } else { records.iter().map(|r| r.output_bytes).sum() },
            });
        }
        drives.sort_by(|a, b| a.root.cmp(&b.root));
        drives
    }

    fn import(&self, config: ConfigExport) -> Res<String> {
        let (mut added, mut updated) = (0, 0);
        for mut job in config.jobs {
            if let Some(cur) = self.jobs.get(&job.id) {
                if job.imap_password_protected.is_none() {
                    job.imap_password_protected = cur.imap_password_protected;
                }
                if job.zip_password_protected.is_none() {
                    job.zip_password_protected = cur.zip_password_protected;
                }
                if job.net_password_protected.is_none() {
                    job.net_password_protected = cur.net_password_protected;
                }
                updated += 1;
            } else {
                added += 1;
            }
            job.imap_password = None;
            self.jobs.save(job)?;
        }
        if let Some(mut n) = config.notifications {
            let cur = self.notify.get();
            strip_notify_secrets(&mut n, false);
            n.password_protected = cur.password_protected;
            n.ha_token_protected = cur.ha_token_protected;
            n.ntfy_token_protected = cur.ntfy_token_protected;
            n.discord_webhook_protected = cur.discord_webhook_protected;
            n.telegram_token_protected = cur.telegram_token_protected;
            self.notify.set(n)?;
        }
        self.realtime.refresh(&self.jobs.all());
        Ok(format!(
            "Imported {added} new and {updated} updated task(s). Re-enter any passwords for new tasks, as they aren't included in exports."
        ))
    }
}

fn need(b: Option<&BackupRecord>) -> Res<&BackupRecord> {
    b.ok_or_else(|| Error::msg("That backup isn't in the history any more."))
}

fn strip_notify_secrets(s: &mut NotificationSettings, also_protected: bool) {
    s.password = None;
    s.ha_token = None;
    s.ntfy_token = None;
    s.discord_webhook = None;
    s.telegram_token = None;
    if also_protected {
        s.password_protected = None;
        s.ha_token_protected = None;
        s.ntfy_token_protected = None;
        s.discord_webhook_protected = None;
        s.telegram_token_protected = None;
    }
}

fn operation_title(op: &OperationRequest, backup: Option<&BackupRecord>) -> String {
    let name = backup.map(|b| b.job_name.clone()).unwrap_or_default();
    match op.kind {
        OperationKind::SystemClone => "System clone".into(),
        OperationKind::DiskClone => "Disk clone".into(),
        OperationKind::PartitionClone => "Partition clone".into(),
        OperationKind::RestoreDisk => format!("Restore disk from {name}"),
        OperationKind::RestorePartition => format!("Restore partition from {name}"),
        OperationKind::WipeDisk => "Disk wipe".into(),
        OperationKind::WipePartition => "Partition wipe".into(),
        OperationKind::CheckImage => format!("Check image: {name}"),
        OperationKind::CheckZip => format!("Check backup: {name}"),
        OperationKind::ManagePartition => format!("Partitions: {}", op.manage.as_ref().map(disk::partition::describe).unwrap_or_else(|| "change".into())),
        OperationKind::WipeFreeSpace => format!("Wipe free space on {}", op.drive.clone().unwrap_or_default()),
        OperationKind::CleanUp => "Clean temporary files and history".into(),
        OperationKind::ShredFiles => match op.paths.as_deref() {
            Some([one]) => format!("Secure delete: {}", file_name(one)),
            Some(list) => format!("Secure delete: {} items", list.len()),
            None => "Secure delete".into(),
        },
    }
}

fn operation_run_kind(k: OperationKind) -> RunKind {
    match k {
        OperationKind::SystemClone | OperationKind::DiskClone | OperationKind::PartitionClone => RunKind::Clone,
        OperationKind::RestoreDisk | OperationKind::RestorePartition => RunKind::Restore,
        OperationKind::WipeDisk | OperationKind::WipePartition | OperationKind::WipeFreeSpace | OperationKind::ShredFiles => RunKind::Wipe,
        OperationKind::CleanUp => RunKind::Clean,
        OperationKind::ManagePartition => RunKind::Manage,
        OperationKind::CheckImage | OperationKind::CheckZip => RunKind::Verify,
    }
}

/// Runs a task's "before" or "after" command with cmd.exe and logs its output.
fn run_hook(job: &BackupJob, command: &str, record: &BackupRecord, status: &str, cancel: &Cancel) -> Res<i32> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(crate::win::system_exe("cmd.exe"));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.raw_arg(format!("/d /s /c \"{command}\"")).creation_flags(crate::win::CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    cmd.arg(command);
    cmd.current_dir(crate::win::system_dir())
        .env("FLASHBACKUP_TASK", &job.name)
        .env("FLASHBACKUP_STATUS", status)
        .env("FLASHBACKUP_OUTPUT", &record.output)
        .env("FLASHBACKUP_DESTINATION", &job.destination)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::log::info(&format!("Running command for '{}': {command}", job.name));
    let mut child = cmd.spawn().map_err(|e| Error::msg(format!("The command couldn't be started: {e}")))?;
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let t1 = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        s
    });
    let t2 = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    let start = Instant::now();
    let code = loop {
        if let Some(st) = child.try_wait()? {
            break st.code().unwrap_or(-1);
        }
        if cancel.is_cancelled() || start.elapsed() > Duration::from_secs(3600) {
            let _ = child.kill();
            if cancel.is_cancelled() {
                return Err(Error::cancelled());
            }
            bail!("The command was still running after an hour and was stopped.");
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let output = format!("{}{}", t1.join().unwrap_or_default(), t2.join().unwrap_or_default());
    for l in output.lines().take(200) {
        crate::log::info(&format!("  > {l}"));
    }
    Ok(code)
}

// ------------------------------------------------------------------ task checks

fn require_destination(job: &mut BackupJob) -> Res<()> {
    if job.destination.trim().is_empty() {
        bail!("Choose where to save the backups.");
    }
    job.destination = full_path(&job.destination);
    if is_unc(&job.destination) {
        if !job.net_user.trim().is_empty() {
            let pw = match job.net_password.as_deref().filter(|p| !p.is_empty()) {
                Some(p) => p.to_string(),
                None => unprotect(job.net_password_protected.as_deref())?,
            };
            crate::win::connect_share(&job.destination, job.net_user.trim(), &pw)?;
        }
        if !std::path::Path::new(&job.destination).exists() {
            std::fs::create_dir_all(&job.destination)
                .map_err(|e| Error::msg(format!("The network folder '{}' can't be reached: {}", job.destination, io_message(&e))))?;
        }
        return Ok(());
    }
    let root = path_root(&job.destination);
    if root.is_empty() || !std::path::Path::new(&root).exists() {
        bail!("The destination drive '{root}' isn't available.");
    }
    Ok(())
}

/// Checks a task before it's saved, tidies it and encrypts any new passwords.
pub fn validate(mut job: BackupJob, existing: &[BackupJob]) -> Res<BackupJob> {
    job.name = job.name.trim().to_string();
    if job.name.is_empty() {
        bail!("Give the task a name.");
    }
    if existing.iter().any(|e| e.id != job.id && safe_file_name(&e.name).eq_ignore_ascii_case(&safe_file_name(&job.name))) {
        bail!("Another task already uses that name.");
    }
    let stored = existing.iter().find(|e| e.id == job.id);

    job.run_before = job.run_before.trim().to_string();
    job.run_after = job.run_after.trim().to_string();
    job.keep_daily = job.keep_daily.clamp(0, 999);
    job.keep_weekly = job.keep_weekly.clamp(0, 999);
    job.keep_monthly = job.keep_monthly.clamp(0, 999);
    job.keep_yearly = job.keep_yearly.clamp(0, 99);
    if job.limit_versions && job.smart_retention && job.keep_daily + job.keep_weekly + job.keep_monthly + job.keep_yearly == 0 {
        bail!("Smart clean-up needs at least one daily, weekly, monthly or yearly backup to keep.");
    }
    job.min_hours_between_drive_runs = job.min_hours_between_drive_runs.clamp(0, 24 * 31);
    job.min_hours_between_runs = job.min_hours_between_runs.clamp(0, 24 * 31);
    job.idle_minutes = job.idle_minutes.clamp(1, 24 * 60);
    job.full_every = job.full_every.clamp(0, 365);
    if job.kind.is_sync() {
        job.run_when_drive_plugged = false;
    }

    // Saved secrets: a newly typed one replaces the saved one; otherwise keep what was saved.
    let keep = |plain: &mut Option<String>, protected: &mut Option<String>, saved: Option<&Option<String>>| -> Res<()> {
        match plain.take().filter(|p| !p.is_empty()) {
            Some(p) => *protected = Some(protect(&p)?),
            None => {
                if let Some(s) = saved {
                    if protected.is_none() {
                        *protected = s.clone();
                    }
                }
            }
        }
        Ok(())
    };
    keep(&mut job.net_password, &mut job.net_password_protected, stored.map(|s| &s.net_password_protected))?;
    let mut net_plain = None;
    if is_unc(&job.destination) && !job.net_user.trim().is_empty() {
        net_plain = Some(unprotect(job.net_password_protected.as_deref())?);
    }

    match job.kind {
        JobKind::Files | JobKind::GameSaves => {
            let mut sources: Vec<String> = Vec::new();
            for s in job.sources.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
                let full = full_path(s);
                if !std::path::Path::new(&full).exists() {
                    bail!("'{full}' can't be found.");
                }
                if !sources.iter().any(|x| x.eq_ignore_ascii_case(&full)) {
                    sources.push(full);
                }
            }
            if sources.is_empty() && job.kind == JobKind::Files {
                bail!("Add at least one file or folder to back up.");
            }
            job.sources = sources;
            job.net_password = net_plain.clone();
            require_destination(&mut job)?;
            if job.sources.iter().any(|s| std::path::Path::new(s).is_dir() && relative_if_inside(s, &job.destination).as_deref() == Some("")) {
                bail!("The destination can't be one of the folders being backed up.");
            }
        }
        JobKind::Outlook => {
            let first = job.sources.first().cloned().unwrap_or_default();
            if first.is_empty() || !std::path::Path::new(&first).is_dir() {
                bail!("The Windows user folder for this Outlook backup can't be found.");
            }
            job.sources = vec![full_path(&first)];
            job.net_password = net_plain.clone();
            require_destination(&mut job)?;
        }
        JobKind::Email => {
            job.imap_host = job.imap_host.trim().to_string();
            job.imap_user = job.imap_user.trim().to_string();
            if job.imap_host.is_empty() {
                bail!("Enter the incoming mail (IMAP) server, for example imap.gmail.com.");
            }
            if job.imap_user.is_empty() {
                bail!("Enter the email username (usually your email address).");
            }
            if !(1..=65535).contains(&job.imap_port) {
                bail!("Enter a valid port, such as 993.");
            }
            keep(&mut job.imap_password, &mut job.imap_password_protected, stored.map(|s| &s.imap_password_protected))?;
            if job.imap_password_protected.as_deref().map(|p| p.is_empty()).unwrap_or(true) {
                bail!("Enter the email password (or app password).");
            }
            let mut seen = std::collections::HashSet::new();
            job.email_folders = job
                .email_folders
                .iter()
                .map(|f| f.trim().to_string())
                .filter(|f| !f.is_empty() && seen.insert(f.to_lowercase()))
                .collect();
            job.net_password = net_plain.clone();
            require_destination(&mut job)?;
        }
        JobKind::Partition => {
            if job.partition.is_none() {
                bail!("Choose the partition to back up.");
            }
            job.net_password = net_plain.clone();
            require_destination(&mut job)?;
        }
        JobKind::Disk => {
            if job.disk_id.as_deref().map(|d| d.is_empty()).unwrap_or(true) && job.disk_number < 0 {
                bail!("Choose the disk to back up.");
            }
            job.net_password = net_plain.clone();
            require_destination(&mut job)?;
        }
        JobKind::SystemImage => {
            let system = path_root(&crate::win::system_dir());
            job.sources = vec![system.clone()];
            if job.destination.trim().is_empty() {
                bail!("Choose the drive to save the system image on.");
            }
            job.destination = path_root(&full_path(&job.destination));
            if job.destination.eq_ignore_ascii_case(&system) {
                bail!("The system image must be saved on a different drive from Windows.");
            }
            if !std::path::Path::new(&sysimage::wbadmin()).exists() {
                bail!("System backups need Windows' wbadmin tool, which isn't included in Windows Home editions. Use a disk backup instead.");
            }
        }
        JobKind::Drivers => {
            job.sources.clear();
            job.net_password = net_plain.clone();
            require_destination(&mut job)?;
        }
        JobKind::Settings => {
            job.sources.clear();
            if !job.include_wifi && !job.include_bookmarks {
                bail!("Choose Wi-Fi profiles, browser bookmarks, or both.");
            }
            job.net_password = net_plain.clone();
            require_destination(&mut job)?;
        }
        _ => {
            let src = job.sources.first().map(|s| s.trim().to_string()).unwrap_or_default();
            if src.is_empty() {
                bail!("Choose the folder to sync.");
            }
            let src = full_path(&src);
            if !std::path::Path::new(&src).is_dir() {
                bail!("The folder '{src}' can't be found.");
            }
            if job.destination.trim().is_empty() {
                bail!("Choose the target folder.");
            }
            let dst = full_path(&job.destination);
            if relative_if_inside(&src, &dst).is_some() || relative_if_inside(&dst, &src).is_some() {
                bail!("The two folders can't be the same or inside each other.");
            }
            job.sources = vec![src];
            job.destination = dst;
            job.net_password = net_plain.clone();
            require_destination(&mut job)?;
            if job.kind == JobKind::SyncRealTime {
                job.schedule = ScheduleKind::Manual;
            }
        }
    }
    job.net_password = None;

    // Encryption: a password is needed once; it's saved encrypted for this PC.
    if job.encrypt && job.kind.is_zip() {
        keep(&mut job.zip_password, &mut job.zip_password_protected, stored.map(|s| &s.zip_password_protected))?;
        if job.zip_password_protected.as_deref().map(|p| p.is_empty()).unwrap_or(true) {
            bail!("Enter a password to encrypt the backups with.");
        }
        // Changing the password starts a new chain (old incrementals keep the old password).
        if let Some(s) = stored {
            let old = unprotect(s.zip_password_protected.as_deref()).unwrap_or_default();
            let new = unprotect(job.zip_password_protected.as_deref()).unwrap_or_default();
            if old != new {
                zipb::forget_cache(&job.id);
            }
        }
    } else {
        job.encrypt = false;
        job.zip_password = None;
        if stored.map(|s| s.encrypt).unwrap_or(false) {
            zipb::forget_cache(&job.id);
        }
    }
    if !job.kind.can_be_incremental() {
        job.incremental = false;
    }

    if job.kind != JobKind::SyncRealTime && matches!(job.schedule, ScheduleKind::Daily | ScheduleKind::Weekly) {
        let t = chrono::NaiveTime::parse_from_str(job.time_of_day.trim(), "%H:%M")
            .or_else(|_| chrono::NaiveTime::parse_from_str(job.time_of_day.trim(), "%H:%M:%S"))
            .map_err(|_| Error::msg("Enter the time as HH:mm, for example 02:00 or 21:30."))?;
        job.time_of_day = t.format("%H:%M").to_string();
    }
    if job.kind != JobKind::SyncRealTime && job.schedule == ScheduleKind::Weekly && job.days.is_empty() {
        bail!("Pick at least one day for a weekly schedule.");
    }
    job.every_hours = job.every_hours.clamp(1, 168);
    job.keep_count = job.keep_count.clamp(1, 999);
    if !job.kind.has_retention() {
        job.limit_versions = false;
    }
    let mut seen_days = Vec::new();
    for d in &job.days {
        if !seen_days.contains(d) {
            seen_days.push(*d);
        }
    }
    job.days = seen_days;
    let mut seen = std::collections::HashSet::new();
    job.exclude = job.exclude.iter().map(|e| e.trim().to_string()).filter(|e| !e.is_empty() && seen.insert(e.to_lowercase())).collect();
    Ok(job)
}
