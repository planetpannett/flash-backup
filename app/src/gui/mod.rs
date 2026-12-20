//! The app window: title bar, sidebar, pages, the pop-up in the corner, dialogs and notices.

mod disks;
mod editor;
mod history;
mod home;
mod restore;
mod settings;
mod state;
mod tasks;
pub mod theme;
mod tools;
mod tray;

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align, Align2, Color32, CursorIcon, Layout, Rect, RichText, Rounding, Sense, Stroke, ViewportCommand};
use serde_json::{json, Value};

use self::state::{Mode, Pending, Shared, TrayAction};
use self::theme::*;
use crate::model::*;
use crate::util::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Home,
    Backup,
    Sync,
    Clone,
    Partitions,
    Restore,
    Tools,
    History,
    Settings,
}

impl Page {
    const ALL: [Page; 9] = [Page::Home, Page::Backup, Page::Sync, Page::Clone, Page::Partitions, Page::Restore, Page::Tools, Page::History, Page::Settings];

    fn label(self) -> &'static str {
        match self {
            Page::Home => "Home",
            Page::Backup => "Backup",
            Page::Sync => "Sync",
            Page::Clone => "Clone",
            Page::Partitions => "Partitions",
            Page::Restore => "Restore",
            Page::Tools => "Tools",
            Page::History => "History",
            Page::Settings => "Settings",
        }
    }

    fn glyph(self) -> char {
        match self {
            Page::Home => icon::HOME,
            Page::Backup => icon::BACKUP,
            Page::Sync => icon::SYNC,
            Page::Clone => icon::CLONE,
            Page::Partitions => icon::DRIVE,
            Page::Restore => icon::RESTORE,
            Page::Tools => icon::TOOLS,
            Page::History => icon::HISTORY,
            Page::Settings => icon::SETTINGS,
        }
    }
}

/// What a confirmed dialog does.
#[derive(Clone, Debug)]
pub enum Action {
    /// Call the engine and show the answer (or error) as a notice.
    Call { cmd: String, data: Value, done: String },
    DeleteJob { id: String },
    InstallService,
    UninstallService,
    Exit,
    InstallUpdate,
}

#[derive(Clone)]
pub struct Confirm {
    pub title: String,
    pub text: String,
    pub ok: String,
    pub danger: bool,
    pub action: Action,
    /// Optional tick box (for example "also delete its backups").
    pub tick: Option<(String, bool)>,
}

/// Things pages ask the window to do once they're drawn.
pub enum Effect {
    Notice(String, bool),
    Confirm(Confirm),
    Edit(BackupJob, bool),
    NewTask(Vec<JobKind>),
    Goto(Page),
    Run(Action),
}

pub struct Env<'a> {
    pub shared: &'a Arc<Shared>,
    pub fx: &'a mut Vec<Effect>,
}

impl Env<'_> {
    pub fn notice(&mut self, text: impl Into<String>, ok: bool) {
        self.fx.push(Effect::Notice(text.into(), ok));
    }

    pub fn status(&self) -> Option<ServiceStatus> {
        self.shared.status()
    }

    pub fn jobs(&self) -> Vec<BackupJob> {
        self.shared.jobs.lock().unwrap().clone()
    }

    pub fn history(&self) -> Vec<BackupRecord> {
        self.shared.history.lock().unwrap().clone()
    }

    /// Runs a call in the background and shows its answer as a notice.
    pub fn call(&mut self, cmd: &str, data: Value, done: &str) {
        self.fx.push(Effect::Run(Action::Call { cmd: cmd.into(), data, done: done.into() }));
    }
}

struct Notice {
    text: String,
    ok: bool,
    until: Instant,
}

struct App {
    shared: Arc<Shared>,
    logo: Option<egui::TextureHandle>,
    page: Page,
    home: home::HomePage,
    tasks: tasks::TasksPage,
    restore: restore::RestorePage,
    history: history::HistoryPage,
    tools: tools::ToolsPage,
    disks: disks::DisksPage,
    settings: settings::SettingsPage,
    editor: Option<editor::Editor>,
    kind_picker: Option<Vec<JobKind>>,
    confirm: Option<Confirm>,
    notices: Vec<Notice>,
    calls: Vec<(Pending<Value>, String)>,
    update_banner_hidden: Option<String>,
    really_close: bool,
    /// When Auto appearance last looked at Windows' light/dark setting.
    appearance_checked: Option<std::time::Instant>,
}

pub fn run(start_hidden: bool) {
    let mut single = Some(crate::win::SingleInstance::new("Local\\FlashBackup.App"));
    if single.as_ref().map(|s| s.already_running).unwrap_or(false) {
        crate::system::signal_show();
        return;
    }
    // Admin rights are needed for snapshots, disks and the service.
    if !crate::win::is_elevated() {
        let args = if start_hidden { "--tray" } else { "" };
        single = None; // let the elevated copy take the single-instance lock
        if crate::win::relaunch_elevated(args) {
            return;
        }
        crate::log::warn("Running without admin rights; some features won't work.");
    }
    crate::log::init();
    let shared = Shared::new();
    *shared.mode.lock().unwrap() = if start_hidden { Mode::Hidden } else { Mode::Full };
    state::start_poller(shared.clone());
    tray::start(shared.clone());
    {
        let s = shared.clone();
        crate::system::listen_for_show(move || tray::set_mode(&s, Mode::Full));
    }

    let (rgba, w, h) = tray::logo_rgba(64);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(tray::TITLE)
            .with_app_id("FlashBackup.App")
            .with_inner_size([1120.0, 760.0])
            .with_min_inner_size([360.0, 150.0])
            .with_decorations(false)
            .with_visible(!start_hidden)
            .with_icon(Arc::new(egui::IconData { rgba, width: w, height: h })),
        centered: true,
        ..Default::default()
    };
    let s2 = shared.clone();
    let r = eframe::run_native(
        tray::TITLE,
        options,
        Box::new(move |cc| {
            theme::install(&cc.egui_ctx);
            let _ = s2.ctx.set(cc.egui_ctx.clone());
            let (rgba, w, h) = tray::logo_rgba(128);
            let logo = Some(cc.egui_ctx.load_texture("logo", egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba), egui::TextureOptions::LINEAR));
            Ok(Box::new(App::new(s2, logo)))
        }),
    );
    if let Err(e) = r {
        crate::log::error(&format!("The window couldn't open: {e}"));
    }
    shared.exiting.store(true, Ordering::SeqCst);
    if let Some(e) = shared.engine.lock().unwrap().clone() {
        e.stop_all(Duration::from_secs(25));
    }
    drop(single);
}

impl App {
    fn new(shared: Arc<Shared>, logo: Option<egui::TextureHandle>) -> Self {
        App {
            shared,
            logo,
            page: Page::Home,
            home: Default::default(),
            tasks: Default::default(),
            restore: Default::default(),
            history: Default::default(),
            tools: Default::default(),
            disks: Default::default(),
            settings: Default::default(),
            editor: None,
            kind_picker: None,
            confirm: None,
            notices: vec![],
            calls: vec![],
            update_banner_hidden: None,
            really_close: false,
            appearance_checked: None,
        }
    }

    fn apply(&mut self, fx: Vec<Effect>) {
        for e in fx {
            match e {
                Effect::Notice(t, ok) => self.notice(t, ok),
                Effect::Confirm(c) => self.confirm = Some(c),
                Effect::Edit(job, new) => self.editor = Some(editor::Editor::new(job, new, &self.shared)),
                Effect::NewTask(kinds) => self.kind_picker = Some(kinds),
                Effect::Goto(p) => self.page = p,
                Effect::Run(a) => self.run_action(a),
            }
        }
    }

    fn notice(&mut self, text: impl Into<String>, ok: bool) {
        let text = text.into();
        let secs = if ok { 4 } else { 8 } + text.len() as u64 / 40;
        self.notices.push(Notice { text, ok, until: Instant::now() + Duration::from_secs(secs) });
    }

    fn run_action(&mut self, a: Action) {
        let sh = self.shared.clone();
        match a {
            Action::Call { cmd, mut data, done } => {
                // A confirm dialog's tick box fills any field set to "$tick".
                let tick = self.confirm.as_ref().and_then(|c| c.tick.as_ref()).map(|t| t.1).unwrap_or(false);
                if let Some(o) = data.as_object_mut() {
                    for v in o.values_mut() {
                        if v.as_str() == Some("$tick") {
                            *v = json!(tick);
                        }
                    }
                }
                let mut p = Pending::default();
                p.start(&sh, move |c| c.call(&cmd, data));
                self.calls.push((p, done));
            }
            Action::DeleteJob { id } => {
                let del = self.confirm.as_ref().and_then(|c| c.tick.as_ref()).map(|t| t.1).unwrap_or(false);
                let mut p = Pending::default();
                p.start(&sh, move |c| c.call("jobs.delete", json!({ "id": id, "deleteBackups": del })));
                self.calls.push((p, String::new()));
            }
            Action::InstallService => {
                let mut p = Pending::default();
                let sh2 = sh.clone();
                p.start(&sh2, move |_| {
                    // Hand the tasks over: stop the engine in the app first, then start the service.
                    if let Some(e) = sh.engine.lock().unwrap().take() {
                        e.stop_all(Duration::from_secs(20));
                    }
                    std::thread::sleep(Duration::from_millis(500));
                    crate::system::install_service()?;
                    sh.service_installed.store(true, Ordering::SeqCst);
                    state::connect(&sh);
                    Ok(json!("The background service is installed and running. Backups now run even when nobody is signed in."))
                });
                self.calls.push((p, String::new()));
            }
            Action::UninstallService => {
                let mut p = Pending::default();
                let sh2 = sh.clone();
                p.start(&sh2, move |_| {
                    crate::system::uninstall_service()?;
                    sh.service_installed.store(false, Ordering::SeqCst);
                    state::connect(&sh);
                    Ok(json!("The background service was removed. Tasks now run while this app is open."))
                });
                self.calls.push((p, String::new()));
            }
            Action::InstallUpdate => {
                let mut p = Pending::default();
                p.start(&sh, move |c| c.call("update.install", Value::Null).map(|_| json!("Installing the update. Flash Backup restarts by itself in a few seconds.")));
                self.calls.push((p, String::new()));
            }
            Action::Exit => {
                self.really_close = true;
                self.shared.exiting.store(true, Ordering::SeqCst);
                if let Some(c) = self.shared.ctx.get() {
                    c.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
    }

    fn poll_calls(&mut self) {
        let mut done = Vec::new();
        for (i, (p, msg)) in self.calls.iter_mut().enumerate() {
            if p.poll() {
                done.push(i);
                if let Some(e) = &p.error {
                    self.notices.push(Notice { text: e.clone(), ok: false, until: Instant::now() + Duration::from_secs(9) });
                } else {
                    let text = if !msg.is_empty() {
                        msg.clone()
                    } else {
                        p.value.as_ref().and_then(|v| v.as_str()).map(String::from).unwrap_or_else(|| "Done.".into())
                    };
                    self.notices.push(Notice { text, ok: true, until: Instant::now() + Duration::from_secs(5) });
                }
            }
        }
        if !done.is_empty() {
            for i in done.into_iter().rev() {
                self.calls.remove(i);
            }
            let sh = self.shared.clone();
            std::thread::spawn(move || sh.refresh_data());
        }
    }

    // ------------------------------------------------------------------ title bar

    fn title_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("title")
            .exact_height(44.0)
            .frame(egui::Frame::none().fill(SIDEBAR()).stroke(Stroke::new(1.0_f32, rgb_line())))
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                let drag = ui.interact(rect, ui.id().with("drag"), Sense::click_and_drag());
                if drag.drag_started_by(egui::PointerButton::Primary) {
                    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                }
                let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                if drag.double_clicked() {
                    ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
                }
                ui.allocate_ui_at_rect(rect, |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.add_space(14.0);
                        logo(ui, self.logo.as_ref(), 28.0);
                        ui.add_space(4.0);
                        ui.label(RichText::new("Flash Backup").font(font(13.5)).color(TEXT()));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            if caption_button(ui, icon::CLOSE, true).clicked() {
                                self.close_to_tray(ctx);
                            }
                            if caption_button(ui, if maximized { icon::UNMAXIMIZE } else { icon::MAXIMIZE }, false).clicked() {
                                ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
                            }
                            if caption_button(ui, icon::MINIMIZE, false).clicked() {
                                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                            }
                        });
                    });
                });
            });
    }

    fn close_to_tray(&mut self, ctx: &egui::Context) {
        let tray = self.shared.settings.lock().unwrap().minimize_to_tray;
        if tray {
            tray::set_mode(&self.shared, Mode::Hidden);
        } else {
            self.ask_exit();
        }
        ctx.request_repaint();
    }

    fn ask_exit(&mut self) {
        let local = self.shared.is_local();
        let busy = self.shared.status().and_then(|s| s.current).is_some();
        let text = if !local {
            "The background service keeps running your scheduled backups. Exit the app?".to_string()
        } else if busy {
            "A task is running. Exiting Flash Backup stops it (it carries on next time), and scheduled tasks won't run until Flash Backup is opened again.\n\nExit anyway?".into()
        } else {
            "Scheduled backups and real-time syncs won't run until Flash Backup is opened again (install the background service in Settings to avoid this).\n\nExit anyway?".into()
        };
        self.confirm = Some(Confirm { title: "Exit Flash Backup".into(), text, ok: "Exit".into(), danger: false, action: Action::Exit, tick: None });
    }

    // ------------------------------------------------------------------ sidebar

    fn sidebar(&mut self, ctx: &egui::Context) {
        let status = self.shared.status();
        egui::SidePanel::left("nav").exact_width(200.0).resizable(false).frame(egui::Frame::none().fill(SIDEBAR()).inner_margin(egui::Margin::symmetric(8.0, 14.0))).show(ctx, |ui| {
            let update_ready = status.as_ref().map(|s| s.update.ready_file.is_some()).unwrap_or(false);
            let syncing = status.as_ref().map(|s| s.real_time.iter().any(|r| r.watching)).unwrap_or(false);
            for p in Page::ALL {
                let dot = match p {
                    Page::Settings if update_ready => Some(ACCENT()),
                    Page::Sync if syncing => Some(OK()),
                    _ => None,
                };
                if nav_item(ui, p.glyph(), p.label(), self.page == p, dot).clicked() {
                    self.page = p;
                    self.editor = None;
                }
            }
            ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                ui.add_space(2.0);
                let connected = self.shared.connected.load(Ordering::SeqCst);
                let ver = match &status {
                    Some(s) => match (&s.update.available, s.update.ready_file.is_some()) {
                        (Some(v), true) => format!("Version {} · {v} ready", s.version),
                        _ => format!("Version {}", s.version),
                    },
                    None => format!("Version {VERSION}"),
                };
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    ui.label(RichText::new(ver).font(font(11.5)).color(FAINT()));
                });
                let (text, color) = if !connected {
                    ("Connecting…", WARN())
                } else if self.shared.is_local() {
                    ("Running in this app", OK())
                } else {
                    ("Service running", OK())
                };
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 4.0, color);
                    ui.label(RichText::new(text).font(font(12.5)).color(TEXT()));
                });
                ui.add_space(6.0);
                let r = ui.available_rect_before_wrap();
                ui.painter().hline(r.x_range().shrink(6.0), r.bottom(), Stroke::new(1.0_f32, LINE_SOFT()));
            });
        });
    }

    // ------------------------------------------------------------------ content

    fn content(&mut self, ctx: &egui::Context) {
        let mut fx = Vec::new();
        // Footer buttons for the page.
        let footer = matches!(self.page, Page::Home | Page::Backup | Page::Sync) && self.editor.is_none();
        if footer {
            egui::TopBottomPanel::bottom("footer").exact_height(56.0).frame(egui::Frame::none().fill(SIDEBAR()).inner_margin(egui::Margin::symmetric(18.0, 12.0))).show(ctx, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let backups: Vec<JobKind> = JobKind::ALL.iter().copied().filter(|k| !k.is_sync()).collect();
                    let syncs: Vec<JobKind> = JobKind::ALL.iter().copied().filter(|k| k.is_sync()).collect();
                    match self.page {
                        Page::Home => {
                            let jobs = self.shared.jobs.lock().unwrap().clone();
                            let has_backup = jobs.iter().any(|j| j.enabled && !j.kind.is_sync());
                            if button_ex(ui, Kind::Primary, Some(icon::PLAY), "Back up now", has_backup).clicked() {
                                for j in jobs.iter().filter(|j| j.enabled && !j.kind.is_sync()) {
                                    fx.push(Effect::Run(Action::Call { cmd: "run".into(), data: json!(j.id), done: "Started your backups.".into() }));
                                }
                            }
                            if button_ex(ui, Kind::Secondary, Some(icon::ADD), "Add task", true).clicked() {
                                fx.push(Effect::NewTask(JobKind::ALL.to_vec()));
                            }
                        }
                        Page::Backup => {
                            if button_ex(ui, Kind::Primary, Some(icon::ADD), "Add backup", true).clicked() {
                                fx.push(Effect::NewTask(backups));
                            }
                        }
                        _ => {
                            if button_ex(ui, Kind::Primary, Some(icon::ADD), "Add sync", true).clicked() {
                                fx.push(Effect::NewTask(syncs));
                            }
                        }
                    }
                });
            });
        }

        egui::CentralPanel::default().frame(egui::Frame::none().fill(CONTENT())).show(ctx, |ui| {
            // Update banner on every page until installed.
            if let Some(st) = self.shared.status() {
                if let (Some(v), true) = (&st.update.available, st.update.ready_file.is_some()) {
                    if self.update_banner_hidden.as_deref() != Some(v.as_str()) {
                        egui::Frame::none().fill(ACCENT_SOFT()).stroke(Stroke::new(1.0_f32, ACCENT_SOFT_LINE())).inner_margin(egui::Margin::symmetric(22.0, 9.0)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(icon::DOWNLOAD.to_string()).font(icon_font(16.0)).color(ACCENT_TEXT()));
                                ui.label(RichText::new(format!("Version {v} is downloaded and ready to install.")).font(font(13.0)).color(rgb_text_on_accent()));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if icon_button(ui, icon::CLOSE, "Hide until the next update").clicked() {
                                        self.update_banner_hidden = Some(v.clone());
                                    }
                                    if button(ui, Kind::Primary, "Install now").clicked() {
                                        fx.push(Effect::Run(Action::InstallUpdate));
                                    }
                                    if button(ui, Kind::Ghost, "What's new").clicked() {
                                        fx.push(Effect::Goto(Page::Settings));
                                    }
                                });
                            });
                        });
                    }
                }
            }
            let mut env = Env { shared: &self.shared, fx: &mut fx };
            if let Some(ed) = &mut self.editor {
                if ed.show(ui, &mut env) {
                    self.editor = None;
                }
                return;
            }
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                egui::Frame::none().inner_margin(egui::Margin { left: 26.0, right: 26.0, top: 20.0, bottom: 24.0 }).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    match self.page {
                        Page::Home => self.home.show(ui, &mut env),
                        Page::Backup => self.tasks.show(ui, &mut env, false),
                        Page::Sync => self.tasks.show(ui, &mut env, true),
                        Page::Clone => self.disks.show_clone(ui, &mut env),
                        Page::Partitions => self.disks.show_partitions(ui, &mut env),
                        Page::Restore => self.restore.show(ui, &mut env),
                        Page::Tools => self.tools.show(ui, &mut env),
                        Page::History => self.history.show(ui, &mut env),
                        Page::Settings => self.settings.show(ui, &mut env),
                    }
                });
            });
        });
        self.apply(fx);
    }

    // ------------------------------------------------------------------ pop-up

    fn toast(&mut self, ctx: &egui::Context) {
        let status = self.shared.status();
        let current = status.as_ref().and_then(|s| s.current.clone());
        let update = status.as_ref().and_then(|s| s.update.ready_file.as_ref().and(s.update.available.clone()));
        let finished = self.shared.toast_record.lock().unwrap().clone();
        let mut fx = Vec::new();
        // Hide a while after the task finishes (unless the mouse is over it).
        if current.is_none() {
            let mut hide_at = self.shared.toast_hide_at.lock().unwrap();
            if hide_at.is_none() {
                *hide_at = Some(Instant::now() + Duration::from_secs(if update.is_some() && finished.is_none() { 30 } else { 10 }));
            }
            let hovered = ctx.input(|i| i.pointer.has_pointer());
            if hovered {
                *hide_at = Some(Instant::now() + Duration::from_secs(5));
            }
            if hide_at.map(|t| Instant::now() > t).unwrap_or(false) {
                *hide_at = None;
                drop(hide_at);
                tray::set_mode(&self.shared, Mode::Hidden);
                return;
            }
            ctx.request_repaint_after(Duration::from_millis(500));
        } else {
            *self.shared.toast_hide_at.lock().unwrap() = None;
        }
        egui::CentralPanel::default().frame(egui::Frame::none().fill(CARD()).stroke(Stroke::new(1.0_f32, rgb_line())).inner_margin(egui::Margin::symmetric(16.0, 12.0))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                logo(ui, self.logo.as_ref(), 22.0);
                ui.label(RichText::new("Flash Backup").font(font(12.0)).color(MUTED()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(ui, icon::CLOSE, "Hide").clicked() {
                        if let Some(c) = &current {
                            *self.shared.dismissed_run.lock().unwrap() = Some(c.run_id.clone());
                        }
                        tray::set_mode(&self.shared, Mode::Hidden);
                    }
                });
            });
            ui.add_space(4.0);
            if let Some(c) = &current {
                ui.label(RichText::new(format!("{} {}", c.kind.verb(), c.job_name)).font(bold(14.0)).color(TEXT()));
                let pct = if c.percent >= 0.0 { format!(" · {:.0}%", c.percent) } else { String::new() };
                let rate = if c.bytes_per_second > 0.0 { format!(" · {}", fmt_rate(c.bytes_per_second)) } else { String::new() };
                ui.add(egui::Label::new(RichText::new(format!("{}{pct}{rate}", if c.paused { "Paused" } else { &c.phase })).font(font(12.0)).color(MUTED())).truncate());
                ui.add_space(6.0);
                progress_bar(ui, if c.percent >= 0.0 { c.percent as f32 / 100.0 } else { -1.0 }, 6.0);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if c.can_pause {
                        if button_ex(ui, Kind::Secondary, Some(if c.paused { icon::PLAY } else { icon::PAUSE }), if c.paused { "Resume" } else { "Pause" }, true).clicked() {
                            fx.push(Effect::Run(Action::Call { cmd: if c.paused { "resume" } else { "pause" }.into(), data: Value::Null, done: String::new() }));
                        }
                    }
                    if button_ex(ui, Kind::Secondary, None, "Cancel", !c.cancel_requested).clicked() {
                        fx.push(Effect::Run(Action::Call { cmd: "cancel".into(), data: Value::Null, done: "Cancelling.".into() }));
                    }
                    if button(ui, Kind::Ghost, "Open").clicked() {
                        tray::set_mode(&self.shared, Mode::Full);
                    }
                });
            } else if let (Some(v), None) = (&update, &finished) {
                ui.label(RichText::new(format!("Update ready: version {v}")).font(bold(14.0)).color(TEXT()));
                ui.add(egui::Label::new(RichText::new("Downloaded in the background. Installing takes a few seconds and keeps all your tasks.").font(font(12.0)).color(MUTED())).wrap());
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if button(ui, Kind::Primary, "Install now").clicked() {
                        fx.push(Effect::Run(Action::InstallUpdate));
                    }
                    if button(ui, Kind::Secondary, "What's new").clicked() {
                        self.page = Page::Settings;
                        tray::set_mode(&self.shared, Mode::Full);
                    }
                    if button(ui, Kind::Secondary, "Later").clicked() {
                        tray::set_mode(&self.shared, Mode::Hidden);
                    }
                });
            } else if let Some(r) = &finished {
                let (g, col) = match r.status {
                    RunStatus::Succeeded => (icon::DONE, OK()),
                    RunStatus::Failed => (icon::ERROR, BAD()),
                    RunStatus::Cancelled => (icon::INFO, MUTED()),
                    _ => (icon::WARNING, WARN()),
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(g.to_string()).font(icon_font(16.0)).color(col));
                    ui.label(RichText::new(format!("{} {}: {}", r.kind.noun(), r.status.label().to_lowercase(), r.display_name())).font(bold(14.0)).color(TEXT()));
                });
                ui.add(egui::Label::new(RichText::new(&r.message).font(font(12.0)).color(MUTED())).wrap());
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if button(ui, Kind::Secondary, "Open").clicked() {
                        self.page = Page::History;
                        tray::set_mode(&self.shared, Mode::Full);
                    }
                    if let Some(v) = &update {
                        if button(ui, Kind::Primary, &format!("Install update {v}")).clicked() {
                            fx.push(Effect::Run(Action::InstallUpdate));
                        }
                    }
                });
            } else {
                ui.label(RichText::new("Nothing is running.").font(font(13.0)).color(MUTED()));
            }
        });
        self.apply(fx);
        ctx.request_repaint_after(Duration::from_millis(300));
    }

    // ------------------------------------------------------------------ dialogs and notices

    fn dialogs(&mut self, ctx: &egui::Context) {
        // New task: pick the kind.
        if let Some(kinds) = self.kind_picker.clone() {
            let mut close = false;
            let mut chosen = None;
            modal(ctx, "kind", "What do you want to set up?", 620.0, |ui| {
                let cols = 2;
                egui::Grid::new("kinds").num_columns(cols).spacing([10.0, 10.0]).show(ui, |ui| {
                    for (i, k) in kinds.iter().enumerate() {
                        if kind_tile(ui, *k).clicked() {
                            chosen = Some(*k);
                        }
                        if i % cols == cols - 1 {
                            ui.end_row();
                        }
                    }
                });
                ui.add_space(10.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, Kind::Secondary, "Cancel").clicked() {
                        close = true;
                    }
                });
            });
            if let Some(k) = chosen {
                let job = editor::new_job(k);
                self.editor = Some(editor::Editor::new(job, true, &self.shared));
                self.page = if k.is_sync() { Page::Sync } else { Page::Backup };
                close = true;
            }
            if close {
                self.kind_picker = None;
            }
        }

        if let Some(mut c) = self.confirm.clone() {
            let mut result = None;
            modal(ctx, "confirm", &c.title, 460.0, |ui| {
                ui.add(egui::Label::new(RichText::new(&c.text).font(font(13.5)).color(TEXT_SOFT())).wrap());
                if let Some((label, value)) = &mut c.tick {
                    ui.add_space(8.0);
                    checkbox(ui, value, label);
                }
                ui.add_space(14.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, if c.danger { Kind::Danger } else { Kind::Primary }, &c.ok).clicked() {
                        result = Some(true);
                    }
                    if button(ui, Kind::Secondary, "Cancel").clicked() {
                        result = Some(false);
                    }
                });
            });
            match result {
                Some(true) => {
                    self.confirm = Some(c.clone());
                    let a = c.action.clone();
                    self.run_action(a);
                    self.confirm = None;
                }
                Some(false) => self.confirm = None,
                None => self.confirm = Some(c),
            }
        }
    }

    fn notices(&mut self, ctx: &egui::Context) {
        self.notices.retain(|n| Instant::now() < n.until);
        if self.notices.is_empty() {
            return;
        }
        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("notices")).order(egui::Order::Tooltip).anchor(Align2::CENTER_BOTTOM, vec2(100.0, -70.0)).show(ctx, |ui| {
            ui.set_max_width((screen.width() - 260.0).clamp(300.0, 640.0));
            for n in &self.notices {
                egui::Frame::none().fill(if n.ok { rgb_notice() } else { BAD_SOFT() }).stroke(Stroke::new(1.0_f32, if n.ok { ACCENT_SOFT_LINE() } else { BAD().gamma_multiply(0.5) })).rounding(Rounding::same(8.0)).inner_margin(egui::Margin::symmetric(14.0, 10.0)).shadow(egui::epaint::Shadow { offset: vec2(0.0, 4.0), blur: 14.0, spread: 0.0, color: Color32::from_black_alpha(110) }).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(if n.ok { icon::DONE } else { icon::WARNING }.to_string()).font(icon_font(15.0)).color(if n.ok { ACCENT_TEXT() } else { BAD() }));
                        ui.add(egui::Label::new(RichText::new(&n.text).font(font(13.0)).color(TEXT())).wrap());
                    });
                });
                ui.add_space(6.0);
            }
        });
        ctx.request_repaint_after(Duration::from_millis(500));
    }

    /// Lets the edges of the frameless window be dragged to resize it.
    fn resize_edges(&self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
            return;
        }
        let r = ctx.screen_rect();
        let Some(p) = ctx.input(|i| i.pointer.hover_pos()) else { return };
        let m = 5.0;
        let (l, ri, t, b) = (p.x <= r.left() + m, p.x >= r.right() - m, p.y <= r.top() + m, p.y >= r.bottom() - m);
        use egui::viewport::ResizeDirection as D;
        let dir = match (l, ri, t, b) {
            (true, _, true, _) => Some((D::NorthWest, CursorIcon::ResizeNwSe)),
            (_, true, true, _) => Some((D::NorthEast, CursorIcon::ResizeNeSw)),
            (true, _, _, true) => Some((D::SouthWest, CursorIcon::ResizeNeSw)),
            (_, true, _, true) => Some((D::SouthEast, CursorIcon::ResizeNwSe)),
            (true, ..) => Some((D::West, CursorIcon::ResizeHorizontal)),
            (_, true, ..) => Some((D::East, CursorIcon::ResizeHorizontal)),
            (_, _, true, _) => Some((D::North, CursorIcon::ResizeVertical)),
            (_, _, _, true) => Some((D::South, CursorIcon::ResizeVertical)),
            _ => None,
        };
        if let Some((d, c)) = dir {
            ctx.set_cursor_icon(c);
            if ctx.input(|i| i.pointer.primary_pressed()) {
                ctx.send_viewport_cmd(ViewportCommand::BeginResize(d));
            }
        }
    }
}

impl eframe::App for App {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        theme::pal().window.to_normalized_gamma_f32()
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Light/dark: apply the setting, and with Auto follow Windows when it changes.
        let mode = self.shared.settings.lock().unwrap().theme;
        if self.appearance_checked.map(|t| t.elapsed().as_secs_f32() > 2.0).unwrap_or(true) {
            self.appearance_checked = Some(std::time::Instant::now());
            theme::apply_appearance(ctx, mode);
            if mode == crate::model::ThemeMode::Auto {
                ctx.request_repaint_after(std::time::Duration::from_secs(3));
            }
        }
        // Closing from the taskbar or Alt+F4 goes to the tray instead.
        if ctx.input(|i| i.viewport().close_requested()) && !self.really_close {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.close_to_tray(ctx);
        }
        let actions: Vec<TrayAction> = std::mem::take(&mut *self.shared.actions.lock().unwrap());
        for a in actions {
            match a {
                TrayAction::ShowFull => tray::set_mode(&self.shared, Mode::Full),
                TrayAction::ConfirmExit => self.ask_exit(),
                TrayAction::InstallUpdate => self.run_action(Action::InstallUpdate),
            }
        }
        self.poll_calls();

        match self.shared.mode() {
            Mode::Toast => self.toast(ctx),
            _ => {
                self.title_bar(ctx);
                self.sidebar(ctx);
                self.content(ctx);
                self.dialogs(ctx);
                self.resize_edges(ctx);
                let busy = self.shared.status().map(|s| s.current.is_some()).unwrap_or(false);
                ctx.request_repaint_after(Duration::from_millis(if busy { 400 } else { 1000 }));
            }
        }
        self.notices(ctx);
    }
}

// ------------------------------------------------------------------ small pieces

fn rgb_line() -> Color32 {
    theme::pal().title_line
}

fn rgb_notice() -> Color32 {
    theme::pal().notice
}

fn rgb_text_on_accent() -> Color32 {
    if theme::is_light() { theme::pal().accent_text } else { Color32::from_rgb(0xDC, 0xE8, 0xFF) }
}

fn caption_button(ui: &mut egui::Ui, glyph: char, close: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(46.0, 44.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, Rounding::ZERO, if close { CLOSE_RED() } else { BUTTON_HOVER() });
    }
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, glyph, icon_font(10.0), if resp.hovered() { TEXT() } else { MUTED() });
    resp
}

fn nav_item(ui: &mut egui::Ui, glyph: char, label: &str, selected: bool, dot: Option<Color32>) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
    let p = ui.painter();
    if selected || resp.hovered() {
        p.rect_filled(rect, Rounding::same(6.0), if selected { SELECTED() } else { theme::pal().tile });
    }
    if selected {
        p.rect_filled(Rect::from_min_size(pos2(rect.left(), rect.top() + 9.0), vec2(3.0, rect.height() - 18.0)), Rounding::same(2.0), ACCENT());
    }
    let fg = if selected { TEXT() } else { TEXT_SOFT() };
    p.text(pos2(rect.left() + 26.0, rect.center().y), Align2::CENTER_CENTER, glyph, icon_font(16.0), if selected { TEXT() } else { MUTED() });
    p.text(pos2(rect.left() + 44.0, rect.center().y), Align2::LEFT_CENTER, label, font(13.5), fg);
    if let Some(c) = dot {
        p.circle_filled(pos2(rect.right() - 14.0, rect.center().y), 3.5, c);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// A centred dialog over a dimmed window.
pub fn modal(ctx: &egui::Context, id: &str, title: &str, width: f32, body: impl FnOnce(&mut egui::Ui)) {
    let screen = ctx.screen_rect();
    // A dimmed layer that also stops clicks reaching the page underneath.
    egui::Area::new(egui::Id::new(("dim", id))).order(egui::Order::Middle).fixed_pos(screen.min).interactable(true).show(ctx, |ui| {
        let (r, _) = ui.allocate_exact_size(screen.size(), Sense::click_and_drag());
        ui.painter().rect_filled(r, Rounding::ZERO, Color32::from_black_alpha(150));
    });
    let wid = egui::Id::new(("modal", id));
    egui::Window::new(title)
        .id(wid)
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .min_width(width)
        .max_width(width)
        .frame(egui::Frame::none().fill(CARD()).stroke(Stroke::new(1.0_f32, LINE())).rounding(Rounding::same(10.0)).inner_margin(egui::Margin::same(20.0)))
        .show(ctx, |ui| {
            ui.label(RichText::new(title).font(bold(17.0)).color(TEXT()));
            ui.add_space(10.0);
            body(ui);
        });
    ctx.move_to_top(egui::LayerId::new(egui::Order::Middle, wid));
}

pub fn kind_glyph(k: JobKind) -> char {
    match k {
        JobKind::Files => icon::FOLDER,
        JobKind::Outlook | JobKind::Email => icon::MAIL,
        JobKind::Partition | JobKind::Disk => icon::DRIVE,
        JobKind::SystemImage => icon::WINDOWS,
        JobKind::SyncBasic | JobKind::SyncMirror | JobKind::SyncTwoWay | JobKind::SyncRealTime => icon::SYNC,
        JobKind::GameSaves => icon::GAME,
        JobKind::Drivers => icon::DEVICES,
        JobKind::Settings => icon::WIFI,
    }
}

pub fn kind_blurb(k: JobKind) -> &'static str {
    match k {
        JobKind::Files => "Folders and files into a zip, on a schedule",
        JobKind::GameSaves => "Steam, Epic, Ubisoft and more, found for you",
        JobKind::Outlook => "Outlook's .pst and .ost files and signatures",
        JobKind::Email => "Every message from an IMAP mailbox",
        JobKind::Settings => "Wi-Fi networks and browser bookmarks",
        JobKind::Drivers => "Every add-on driver, ready to reinstall",
        JobKind::SystemImage => "Windows' own system image (wbadmin)",
        JobKind::Disk => "A whole disk as an image you can restore",
        JobKind::Partition => "One partition as an image",
        JobKind::SyncBasic => "Copy new and changed files to another folder",
        JobKind::SyncMirror => "Make another folder an exact copy",
        JobKind::SyncTwoWay => "Keep two folders the same, both ways",
        JobKind::SyncRealTime => "Copy changes within seconds, all the time",
    }
}

fn kind_tile(ui: &mut egui::Ui, k: JobKind) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(280.0, 58.0), Sense::click());
    let p = ui.painter();
    p.rect(rect, Rounding::same(8.0), if resp.hovered() { CARD_HOVER() } else { theme::pal().tile }, Stroke::new(1.0_f32, if resp.hovered() { ACCENT_SOFT_LINE() } else { LINE() }));
    p.text(pos2(rect.left() + 24.0, rect.center().y), Align2::CENTER_CENTER, kind_glyph(k), icon_font(20.0), ACCENT_TEXT());
    p.text(pos2(rect.left() + 48.0, rect.top() + 19.0), Align2::LEFT_CENTER, k.label(), font(14.0), TEXT());
    p.text(pos2(rect.left() + 48.0, rect.top() + 39.0), Align2::LEFT_CENTER, kind_blurb(k), font(11.5), FAINT());
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Picks a folder with the Windows dialog.
pub fn pick_folder(start: &str) -> Option<String> {
    let mut d = rfd::FileDialog::new();
    if !start.trim().is_empty() && std::path::Path::new(start).exists() {
        d = d.set_directory(start);
    }
    d.pick_folder().map(|p| p.to_string_lossy().to_string())
}

pub fn pick_files() -> Vec<String> {
    rfd::FileDialog::new().pick_files().unwrap_or_default().into_iter().map(|p| p.to_string_lossy().to_string()).collect()
}
