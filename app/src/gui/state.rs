//! State shared by the window, the tray and the background poller, and a small helper for
//! running API calls without freezing the window.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::api::Client;
use crate::engine::Engine;
use crate::model::*;
use crate::util::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Only in the tray.
    Hidden,
    /// The small pop-up in the bottom-right corner.
    Toast,
    /// The full window.
    Full,
}

#[derive(Clone, Debug)]
pub enum TrayAction {
    ShowFull,
    ConfirmExit,
    InstallUpdate,
}

pub struct Shared {
    pub client: Client,
    pub engine: Mutex<Option<Arc<Engine>>>,
    pub status: Mutex<Option<ServiceStatus>>,
    pub connected: AtomicBool,
    pub jobs: Mutex<Vec<BackupJob>>,
    pub history: Mutex<Vec<BackupRecord>>,
    pub settings: Mutex<AppSettings>,
    /// Bumped when jobs or history change, so pages can refresh what they derived.
    pub data_version: AtomicU64,
    pub mode: Mutex<Mode>,
    pub hwnd: AtomicIsize,
    pub ctx: OnceLock<egui::Context>,
    pub actions: Mutex<Vec<TrayAction>>,
    /// Run the user hid the pop-up for (it isn't shown again for that run).
    pub dismissed_run: Mutex<Option<String>>,
    /// The last finished run the pop-up showed.
    pub toast_record: Mutex<Option<BackupRecord>>,
    pub toast_hide_at: Mutex<Option<Instant>>,
    /// Update the pop-up already announced.
    pub announced_update: Mutex<Option<String>>,
    pub exiting: AtomicBool,
    pub service_installed: AtomicBool,
}

impl Shared {
    pub fn new() -> Arc<Shared> {
        Arc::new(Shared {
            client: Client::new(),
            engine: Mutex::new(None),
            status: Mutex::new(None),
            connected: AtomicBool::new(false),
            jobs: Mutex::new(vec![]),
            history: Mutex::new(vec![]),
            settings: Mutex::new(AppSettings::default()),
            data_version: AtomicU64::new(0),
            mode: Mutex::new(Mode::Full),
            hwnd: AtomicIsize::new(0),
            ctx: OnceLock::new(),
            actions: Mutex::new(vec![]),
            dismissed_run: Mutex::new(None),
            toast_record: Mutex::new(None),
            toast_hide_at: Mutex::new(None),
            announced_update: Mutex::new(None),
            exiting: AtomicBool::new(false),
            service_installed: AtomicBool::new(false),
        })
    }

    pub fn repaint(&self) {
        if let Some(c) = self.ctx.get() {
            c.request_repaint();
        }
    }

    pub fn mode(&self) -> Mode {
        *self.mode.lock().unwrap()
    }

    pub fn status(&self) -> Option<ServiceStatus> {
        self.status.lock().unwrap().clone()
    }

    pub fn is_local(&self) -> bool {
        self.engine.lock().unwrap().is_some()
    }

    pub fn push_action(&self, a: TrayAction) {
        self.actions.lock().unwrap().push(a);
        self.repaint();
    }

    pub fn refresh_data(&self) {
        if let Ok(j) = self.client.get::<Vec<BackupJob>>("jobs.list", Value::Null) {
            *self.jobs.lock().unwrap() = j;
        }
        if let Ok(h) = self.client.get::<Vec<BackupRecord>>("history.list", Value::Null) {
            *self.history.lock().unwrap() = h;
        }
        if let Ok(s) = self.client.get::<AppSettings>("settings.get", Value::Null) {
            *self.settings.lock().unwrap() = s;
        }
        self.data_version.fetch_add(1, Ordering::SeqCst);
        self.repaint();
    }
}

/// Connects to the service, or starts the engine inside the app when there's no service.
pub fn connect(shared: &Arc<Shared>) {
    let installed = crate::system::service_state();
    shared.service_installed.store(installed.is_some(), Ordering::SeqCst);
    if shared.client.alive() {
        shared.connected.store(true, Ordering::SeqCst);
        return;
    }
    if let Some(state) = installed {
        if state != "Running" {
            crate::log::info("The background service isn't running; starting it.");
            let _ = crate::system::start_service();
        }
        for _ in 0..40 {
            if shared.client.alive() {
                shared.connected.store(true, Ordering::SeqCst);
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        crate::log::warn("The background service didn't answer; running tasks in the app instead.");
    }
    let engine = Engine::start("Local");
    crate::api::serve(engine.clone());
    *shared.engine.lock().unwrap() = Some(engine);
    for _ in 0..40 {
        if shared.client.alive() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    shared.connected.store(true, Ordering::SeqCst);
}

/// Polls the engine: status several times a second, tasks and history when they change.
pub fn start_poller(shared: Arc<Shared>) {
    std::thread::Builder::new()
        .name("poller".into())
        .spawn(move || {
            connect(&shared);
            shared.refresh_data();
            let mut last_finished: Option<String> = None;
            let mut last_refresh = Instant::now();
            let mut last_idle = Instant::now() - Duration::from_secs(60);
            let mut last_page_sync = Instant::now() - Duration::from_secs(60);
            while !shared.exiting.load(Ordering::SeqCst) {
                match shared.client.get::<ServiceStatus>("status", Value::Null) {
                    Ok(s) => {
                        let fin = s.last_finished.as_ref().map(|r| r.id.clone());
                        let changed = fin.is_some() && fin != last_finished;
                        if changed {
                            if last_finished.is_some() || shared.toast_record.lock().unwrap().is_none() {
                                *shared.toast_record.lock().unwrap() = s.last_finished.clone();
                            }
                            last_finished = fin;
                        }
                        *shared.status.lock().unwrap() = Some(s);
                        shared.connected.store(true, Ordering::SeqCst);
                        if changed || last_refresh.elapsed() > Duration::from_secs(20) {
                            last_refresh = Instant::now();
                            shared.refresh_data();
                        }
                    }
                    Err(_) => {
                        shared.connected.store(false, Ordering::SeqCst);
                        // The service may have restarted (an update): reconnect, or take over.
                        if !shared.is_local() && !shared.client.alive() {
                            std::thread::sleep(Duration::from_secs(2));
                            if !shared.client.alive() && crate::system::service_state().as_deref() != Some("Running") {
                                connect(&shared);
                            }
                        }
                    }
                }
                // The service can't see keyboard and mouse use, so the app tells it (for "when idle" tasks).
                if !shared.is_local() && last_idle.elapsed() > Duration::from_secs(30) {
                    last_idle = Instant::now();
                    let _ = shared.client.call("idle", json!({ "idleSeconds": crate::win::idle_seconds() }));
                }
                if last_page_sync.elapsed() > Duration::from_secs(10) {
                    last_page_sync = Instant::now();
                    if let Some(e) = shared.engine.lock().unwrap().clone() {
                        crate::api::sync_status_page(&e);
                    }
                }
                shared.repaint();
                std::thread::sleep(Duration::from_millis(600));
            }
        })
        .ok();
}

/// The result of a call made in the background.
pub struct Task<T> {
    slot: Arc<Mutex<Option<Res<T>>>>,
}

impl<T: Send + 'static> Task<T> {
    pub fn spawn(shared: &Arc<Shared>, f: impl FnOnce(&Client) -> Res<T> + Send + 'static) -> Task<T> {
        let slot = Arc::new(Mutex::new(None));
        let (s2, sh) = (slot.clone(), shared.clone());
        std::thread::spawn(move || {
            let r = f(&sh.client);
            *s2.lock().unwrap() = Some(r);
            sh.repaint();
        });
        Task { slot }
    }

    /// The result once it's there (only returned once).
    pub fn take(&self) -> Option<Res<T>> {
        self.slot.lock().unwrap().take()
    }
}

/// Holds one background call and its outcome for a page.
pub struct Pending<T> {
    task: Option<Task<T>>,
    pub value: Option<T>,
    pub error: Option<String>,
}

impl<T: Send + 'static> Default for Pending<T> {
    fn default() -> Self {
        Pending { task: None, value: None, error: None }
    }
}

impl<T: Send + 'static> Pending<T> {
    pub fn start(&mut self, shared: &Arc<Shared>, f: impl FnOnce(&Client) -> Res<T> + Send + 'static) {
        self.task = Some(Task::spawn(shared, f));
        self.error = None;
    }

    pub fn busy(&self) -> bool {
        self.task.is_some()
    }

    /// Collects the result; returns true when it just arrived.
    pub fn poll(&mut self) -> bool {
        if let Some(t) = &self.task {
            if let Some(r) = t.take() {
                self.task = None;
                match r {
                    Ok(v) => {
                        self.value = Some(v);
                        self.error = None;
                    }
                    Err(e) => self.error = Some(e.message),
                }
                return true;
            }
        }
        false
    }
}
