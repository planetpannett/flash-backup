//! Live progress, cancelling, pausing and speed limits for the running task.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Local;

use crate::model::{BackupRecord, ProgressInfo};
use crate::util::{Error, Res};

/// Why a run is being stopped.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StopReason {
    None = 0,
    /// The user cancelled: throw the partial work away.
    Cancel = 1,
    /// Paused for later or Windows is shutting down: save what's done so the next run carries on.
    SaveAndStop = 2,
}

#[derive(Clone, Default)]
pub struct Cancel {
    inner: Arc<CancelInner>,
}

#[derive(Default)]
struct CancelInner {
    reason: AtomicU8,
    paused: AtomicBool,
}

impl Cancel {
    pub fn new() -> Self {
        Cancel::default()
    }

    pub fn cancel(&self) {
        self.inner.reason.store(StopReason::Cancel as u8, Ordering::SeqCst);
        self.inner.paused.store(false, Ordering::SeqCst);
    }

    pub fn save_and_stop(&self) {
        let _ = self.inner.reason.compare_exchange(0, StopReason::SaveAndStop as u8, Ordering::SeqCst, Ordering::SeqCst);
        self.inner.paused.store(false, Ordering::SeqCst);
    }

    pub fn reason(&self) -> StopReason {
        match self.inner.reason.load(Ordering::SeqCst) {
            1 => StopReason::Cancel,
            2 => StopReason::SaveAndStop,
            _ => StopReason::None,
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.reason() != StopReason::None
    }

    pub fn set_paused(&self, paused: bool) {
        self.inner.paused.store(paused, Ordering::SeqCst);
    }

    pub fn is_paused(&self) -> bool {
        self.inner.paused.load(Ordering::SeqCst)
    }

    /// Fails with "cancelled" when stopping; waits here while paused.
    pub fn check(&self) -> Res<()> {
        while self.is_paused() && !self.is_cancelled() {
            std::thread::sleep(Duration::from_millis(200));
        }
        if self.is_cancelled() {
            Err(Error::cancelled())
        } else {
            Ok(())
        }
    }
}

/// Holds the live progress of the current run; read through the status call.
#[derive(Clone, Default)]
pub struct Progress {
    current: Arc<Mutex<Option<ProgressInfo>>>,
    pub warnings: Arc<AtomicI32>,
}

impl Progress {
    pub fn begin(&self, record: &BackupRecord, can_pause: bool) {
        self.warnings.store(0, Ordering::SeqCst);
        *self.current.lock().unwrap() = Some(ProgressInfo {
            run_id: record.id.clone(),
            job_id: record.job_id.clone(),
            job_name: record.display_name().to_string(),
            kind: record.kind,
            job_kind: record.job_kind,
            phase: "Preparing".into(),
            manual: record.manual,
            started: Local::now(),
            percent: -1.0,
            can_pause,
            ..Default::default()
        });
    }

    pub fn update(&self, f: impl FnOnce(&mut ProgressInfo)) {
        if let Some(p) = self.current.lock().unwrap().as_mut() {
            f(p);
        }
    }

    pub fn phase(&self, phase: &str) {
        let phase = phase.to_string();
        self.update(|p| p.phase = phase);
    }

    pub fn end(&self) {
        *self.current.lock().unwrap() = None;
    }

    pub fn snapshot(&self) -> Option<ProgressInfo> {
        let mut copy = self.current.lock().unwrap().clone()?;
        if let Some(ts) = copy.transfer_started {
            let secs = (Local::now() - ts).num_milliseconds() as f64 / 1000.0;
            copy.bytes_per_second = if secs > 1.0 { copy.bytes_done as f64 / secs } else { 0.0 };
        }
        Some(copy)
    }

    pub fn start_transfer(&self) {
        self.update(|p| {
            p.transfer_started = Some(Local::now());
            p.percent = 0.0;
        });
    }
}

/// Counts warnings for a run and logs the first few hundred.
#[derive(Clone)]
pub struct Warnings {
    progress: Progress,
}

impl Warnings {
    pub fn new(progress: &Progress) -> Self {
        Warnings { progress: progress.clone() }
    }

    pub fn add(&self, message: &str) {
        let c = self.progress.warnings.fetch_add(1, Ordering::SeqCst) + 1;
        self.progress.update(|p| p.warnings = c);
        if c <= 300 {
            crate::log::warn(message);
        } else if c == 301 {
            crate::log::warn("Further warnings for this run are not logged.");
        }
    }

    pub fn count(&self) -> i32 {
        self.progress.warnings.load(Ordering::SeqCst)
    }
}

/// Byte-based progress reporting.
pub struct Meter {
    progress: Progress,
    total: i64,
    done: i64,
    tick: Instant,
}

impl Meter {
    pub fn new(progress: &Progress, total: i64) -> Self {
        progress.update(|p| p.bytes_total = total);
        Meter { progress: progress.clone(), total, done: 0, tick: Instant::now() - Duration::from_secs(1) }
    }

    pub fn done(&self) -> i64 {
        self.done
    }

    pub fn add(&mut self, bytes: i64, item: &str) {
        self.done += bytes;
        if self.tick.elapsed() < Duration::from_millis(250) {
            return;
        }
        self.tick = Instant::now();
        self.report(item);
    }

    pub fn report(&self, item: &str) {
        let (d, t) = (self.done, self.total);
        let item = item.to_string();
        self.progress.update(|p| {
            p.bytes_done = d;
            p.bytes_total = t;
            p.current_item = item;
            p.percent = if t > 0 { (d as f64 * 100.0 / t as f64).min(100.0) } else { 0.0 };
        });
    }
}

/// Limits how fast a run reads, and slows down while a game or full-screen app is in front.
#[derive(Clone)]
pub struct Throttle {
    inner: Arc<Mutex<ThrottleState>>,
}

struct ThrottleState {
    bytes_per_sec: f64,
    gentle: i32,
    window_start: Instant,
    window_bytes: f64,
    last_fullscreen_check: Instant,
    fullscreen: bool,
}

impl Throttle {
    /// `gentle` 0..100 (0 = full speed); `max_mb` 0 = no cap.
    pub fn new(gentle: i32, max_mb: i32) -> Self {
        let gentle = gentle.clamp(0, 100);
        // Gentle mode alone caps at between 400 MB/s (a little) and 25 MB/s (the most).
        let gentle_cap = if gentle == 0 { 0.0 } else { (400.0 - (gentle as f64 / 100.0) * 375.0) * 1024.0 * 1024.0 };
        let user_cap = if max_mb > 0 { max_mb as f64 * 1024.0 * 1024.0 } else { 0.0 };
        let cap = match (gentle_cap > 0.0, user_cap > 0.0) {
            (true, true) => gentle_cap.min(user_cap),
            (true, false) => gentle_cap,
            (false, true) => user_cap,
            _ => 0.0,
        };
        Throttle {
            inner: Arc::new(Mutex::new(ThrottleState {
                bytes_per_sec: cap,
                gentle,
                window_start: Instant::now(),
                window_bytes: 0.0,
                last_fullscreen_check: Instant::now() - Duration::from_secs(60),
                fullscreen: false,
            })),
        }
    }

    pub fn unlimited() -> Self {
        Throttle::new(0, 0)
    }

    pub fn is_gentle(&self) -> bool {
        self.inner.lock().unwrap().gentle > 0
    }

    /// Call after reading `bytes`; sleeps when going faster than allowed.
    pub fn consumed(&self, bytes: usize) {
        let sleep = {
            let mut s = self.inner.lock().unwrap();
            if s.gentle > 0 && s.last_fullscreen_check.elapsed() > Duration::from_secs(5) {
                s.last_fullscreen_check = Instant::now();
                s.fullscreen = crate::win::fullscreen_app_running();
            }
            let mut cap = s.bytes_per_sec;
            if s.fullscreen && s.gentle > 0 {
                // A game is running: drop to a trickle so it isn't affected.
                cap = if cap > 0.0 { cap.min(20.0 * 1024.0 * 1024.0) } else { 20.0 * 1024.0 * 1024.0 };
            }
            if cap <= 0.0 {
                return;
            }
            s.window_bytes += bytes as f64;
            let elapsed = s.window_start.elapsed().as_secs_f64();
            let expected = s.window_bytes / cap;
            let sleep = if expected > elapsed { Duration::from_secs_f64(expected - elapsed) } else { Duration::ZERO };
            if elapsed > 2.0 {
                s.window_start = Instant::now();
                s.window_bytes = 0.0;
            }
            sleep
        };
        if !sleep.is_zero() {
            std::thread::sleep(sleep.min(Duration::from_millis(500)));
        }
    }
}
