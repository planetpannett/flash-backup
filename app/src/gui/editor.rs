//! Adding and editing a task.

use std::sync::Arc;

use egui::{Align, Layout, RichText, Ui};
use serde_json::{json, Value};

use super::state::{Pending, Shared};
use super::theme::*;
use super::{kind_blurb, kind_glyph, pick_files, pick_folder, Action, Confirm, Effect, Env};
use crate::model::*;
use crate::util::*;

/// A new task with sensible settings for its kind.
pub fn new_job(kind: JobKind) -> BackupJob {
    let mut j = BackupJob { kind, name: kind.label().to_string(), ..Default::default() };
    match kind {
        JobKind::Outlook => {
            j.name = "Outlook".into();
            j.sources = vec![std::env::var("USERPROFILE").unwrap_or_default()];
        }
        JobKind::Files => j.name = "Documents".into(),
        JobKind::GameSaves => {
            j.name = "Game saves".into();
            j.incremental = true;
        }
        JobKind::Settings => j.name = "Wi-Fi and bookmarks".into(),
        JobKind::Drivers => {
            j.name = "Drivers".into();
            j.schedule = ScheduleKind::Weekly;
        }
        JobKind::SystemImage => {
            j.name = "System image".into();
            j.schedule = ScheduleKind::Weekly;
        }
        JobKind::Disk | JobKind::Partition => {
            j.schedule = ScheduleKind::Weekly;
            j.limit_versions = true;
            j.keep_count = 3;
        }
        JobKind::SyncRealTime => {
            j.name = "Real-time sync".into();
            j.schedule = ScheduleKind::Manual;
        }
        k if k.is_sync() => {
            j.schedule = ScheduleKind::EveryHours;
            j.every_hours = 1;
        }
        _ => {}
    }
    j
}

pub struct Editor {
    job: BackupJob,
    is_new: bool,
    exclude: String,
    folders: String,
    zip_pw: String,
    zip_pw2: String,
    imap_pw: String,
    net_pw: String,
    disks: Pending<Vec<DiskInfo>>,
    presets: Pending<PresetPreview>,
    test: Pending<Value>,
    save: Pending<BackupJob>,
    error: Option<String>,
}

impl Editor {
    pub fn new(job: BackupJob, is_new: bool, shared: &Arc<Shared>) -> Self {
        let mut e = Editor {
            exclude: job.exclude.join("\n"),
            folders: job.email_folders.join(", "),
            job,
            is_new,
            zip_pw: String::new(),
            zip_pw2: String::new(),
            imap_pw: String::new(),
            net_pw: String::new(),
            disks: Pending::default(),
            presets: Pending::default(),
            test: Pending::default(),
            save: Pending::default(),
            error: None,
        };
        if matches!(e.job.kind, JobKind::Disk | JobKind::Partition) {
            e.disks.start(shared, |c| c.get("disks.list", Value::Null));
        }
        if e.job.kind == JobKind::GameSaves {
            e.presets.start(shared, |c| c.get("presets.gamesaves", Value::Null));
        }
        e
    }

    /// Draws the editor; returns true when it should close.
    pub fn show(&mut self, ui: &mut Ui, env: &mut Env) -> bool {
        self.disks.poll();
        self.presets.poll();
        if self.test.poll() {
            if let Some(v) = &self.test.value {
                env.notice(v.as_str().unwrap_or("Done.").to_string(), true);
            }
            if let Some(e) = &self.test.error {
                env.notice(e.clone(), false);
            }
        }
        if self.save.poll() {
            if self.save.value.is_some() {
                env.notice(if self.is_new { format!("\"{}\" was added.", self.job.name) } else { "Saved.".into() }, true);
                let sh = env.shared.clone();
                std::thread::spawn(move || sh.refresh_data());
                return true;
            }
            self.error = self.save.error.clone();
        }
        let mut close = false;
        egui::TopBottomPanel::bottom("editor_footer").exact_height(56.0).frame(egui::Frame::none().fill(SIDEBAR()).inner_margin(egui::Margin::symmetric(18.0, 12.0))).show_inside(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(e) = &self.error {
                    ui.label(RichText::new(icon::WARNING.to_string()).font(icon_font(14.0)).color(BAD()));
                    ui.add(egui::Label::new(RichText::new(e).font(font(12.5)).color(rgb_err())).truncate());
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button_ex(ui, Kind::Primary, None, if self.save.busy() { "Saving…" } else if self.is_new { "Add task" } else { "Save" }, !self.save.busy()).clicked() {
                        self.start_save(env.shared);
                    }
                    if button(ui, Kind::Secondary, "Cancel").clicked() {
                        close = true;
                    }
                    if !self.is_new && button_ex(ui, Kind::Danger, Some(icon::DELETE), "Delete", true).clicked() {
                        env.fx.push(Effect::Confirm(Confirm {
                            title: format!("Delete \"{}\"?", self.job.name),
                            text: "The task is removed. Its backups stay where they are unless you tick the box.".into(),
                            ok: "Delete".into(),
                            danger: true,
                            action: Action::DeleteJob { id: self.job.id.clone() },
                            tick: (!self.job.kind.is_sync()).then(|| ("Also delete the backups it made".to_string(), false)),
                        }));
                        close = true;
                    }
                });
            });
        });
        egui::CentralPanel::default().frame(egui::Frame::none().fill(CONTENT())).show_inside(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                egui::Frame::none().inner_margin(egui::Margin { left: 26.0, right: 26.0, top: 18.0, bottom: 24.0 }).show(ui, |ui| {
                    ui.set_width(ui.available_width().min(860.0));
                    ui.horizontal(|ui| {
                        if icon_button(ui, icon::BACK, "Back").clicked() {
                            close = true;
                        }
                        ui.label(RichText::new(kind_glyph(self.job.kind).to_string()).font(icon_font(20.0)).color(ACCENT_TEXT()));
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.label(RichText::new(if self.is_new { format!("New {}", self.job.kind.label().to_lowercase()) } else { self.job.name.clone() }).font(bold(20.0)).color(TEXT()));
                            ui.label(RichText::new(kind_blurb(self.job.kind)).font(font(12.5)).color(MUTED()));
                        });
                    });
                    ui.add_space(12.0);
                    self.body(ui, env);
                });
            });
        });
        close
    }

    fn start_save(&mut self, shared: &Arc<Shared>) {
        let mut job = self.job.clone();
        job.exclude = self.exclude.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
        job.email_folders = self.folders.split([',', ';', '\n']).map(|f| f.trim().to_string()).filter(|f| !f.is_empty()).collect();
        if job.encrypt && !self.zip_pw.is_empty() {
            if self.zip_pw != self.zip_pw2 {
                self.error = Some("The two passwords don't match.".into());
                return;
            }
            if self.zip_pw.chars().count() < 8 {
                self.error = Some("Use a password of at least 8 characters.".into());
                return;
            }
            job.zip_password = Some(self.zip_pw.clone());
        }
        if !self.imap_pw.is_empty() {
            job.imap_password = Some(self.imap_pw.clone());
        }
        if !self.net_pw.is_empty() {
            job.net_password = Some(self.net_pw.clone());
        }
        self.error = None;
        self.save.start(shared, move |c| c.get("jobs.save", serde_json::to_value(&job).unwrap_or(Value::Null)));
    }

    fn body(&mut self, ui: &mut Ui, env: &mut Env) {
        let k = self.job.kind;
        section(ui, "Task");
        card().show(ui, |ui| {
            setting(ui, "Name", "Also the name of the folder the backups go into.", |ui| {
                text_input(ui, &mut self.job.name, "Name", 300.0);
            });
            row_line(ui);
            setting(ui, "Turned on", "Off: it only runs when you start it.", |ui| {
                switch(ui, &mut self.job.enabled);
            });
        });

        // ---------------------------------------------------------- what
        section(ui, if k.is_sync() { "Folders" } else { "What to back up" });
        card().show(ui, |ui| match k {
            JobKind::Files | JobKind::GameSaves => self.sources(ui, k == JobKind::GameSaves),
            JobKind::Outlook => {
                setting(ui, "Windows user folder", "Outlook's data files (.pst/.ost) and signatures in this user's folder are backed up.", |ui| {
                    if button(ui, Kind::Secondary, "Browse…").clicked() {
                        if let Some(f) = pick_folder(self.job.sources.first().map(|s| s.as_str()).unwrap_or("")) {
                            self.job.sources = vec![f];
                        }
                    }
                    let mut s = self.job.sources.first().cloned().unwrap_or_default();
                    if text_input(ui, &mut s, r"C:\Users\Name", 300.0).changed() {
                        self.job.sources = vec![s];
                    }
                });
            }
            JobKind::Email => self.email(ui, env),
            JobKind::Settings => {
                setting(ui, "Wi-Fi networks", "Network names and passwords, ready to add back to Windows.", |ui| {
                    switch(ui, &mut self.job.include_wifi);
                });
                row_line(ui);
                setting(ui, "Browser bookmarks", "Chrome, Edge, Brave, Vivaldi and Firefox, for every user.", |ui| {
                    switch(ui, &mut self.job.include_bookmarks);
                });
            }
            JobKind::Drivers => {
                row(ui, Some((icon::INFO, MUTED())), "Every add-on driver on this PC", "Exported with Windows' own pnputil. Restoring reinstalls them in one go.", |_| {});
            }
            JobKind::SystemImage => {
                row(ui, Some((icon::INFO, MUTED())), "The Windows drive and everything needed to start it", "Made with Windows' own wbadmin; restore it from the Windows recovery screens.", |_| {});
            }
            JobKind::Disk | JobKind::Partition => self.disk_picker(ui),
            _ => self.sync_folders(ui),
        });

        // ---------------------------------------------------------- where
        if !k.is_sync() {
            section(ui, "Where to save it");
            card().show(ui, |ui| {
                if k == JobKind::SystemImage {
                    setting(ui, "Drive", "A different drive from Windows (wbadmin saves to the drive's root).", |ui| {
                        let sys = path_root(&crate::win::system_dir());
                        let mut options: Vec<(String, String)> = crate::win::ready_drives()
                            .into_iter()
                            .filter(|d| !d.eq_ignore_ascii_case(&sys))
                            .map(|d| {
                                let label = crate::win::volume_info(&d).map(|v| if v.0.is_empty() { d.clone() } else { format!("{d} {}", v.0) }).unwrap_or_else(|| d.clone());
                                (d, label)
                            })
                            .collect();
                        if options.is_empty() {
                            options.push((String::new(), "No other drives".into()));
                        }
                        dropdown(ui, "sysdrive", &mut self.job.destination, &options, 220.0);
                    });
                } else {
                    self.destination(ui);
                }
            });
        }

        // ---------------------------------------------------------- when
        section(ui, "When");
        card().show(ui, |ui| self.schedule(ui));

        // ---------------------------------------------------------- how
        if k.is_zip() {
            section(ui, "Backup type and security");
            card().show(ui, |ui| self.zip_options(ui));
        }
        if k.has_retention() {
            section(ui, "Keep");
            card().show(ui, |ui| self.retention(ui));
        }
        section(ui, "Options");
        card().show(ui, |ui| self.options(ui, env));
    }

    fn sources(&mut self, ui: &mut Ui, games: bool) {
        if games {
            let text = match (&self.presets.value, self.presets.busy()) {
                (_, true) => "Looking for game saves…".to_string(),
                (Some(p), _) if p.folders.is_empty() => "No game save folders were found on this PC.".into(),
                (Some(p), _) => format!("{} folder(s) found, {} in total. Found again at every run.", p.folders.len(), fmt_bytes(p.bytes)),
                _ => String::new(),
            };
            row(ui, Some((icon::GAME, ACCENT_TEXT())), "Found automatically", &text, |_| {});
            if let Some(p) = &self.presets.value {
                for f in p.folders.iter().take(12) {
                    row_line(ui);
                    row(ui, None, f, "", |_| {});
                }
            }
            row_line(ui);
        }
        let mut remove = None;
        for (i, s) in self.job.sources.iter().enumerate() {
            if i > 0 || games {
                row_line(ui);
            }
            let is_dir = std::path::Path::new(s).is_dir();
            row(ui, Some((if is_dir { icon::FOLDER } else { icon::FILE }, MUTED())), s, if std::path::Path::new(s).exists() { "" } else { "Can't be found" }, |ui| {
                if icon_button(ui, icon::DELETE, "Remove").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            self.job.sources.remove(i);
        }
        if !self.job.sources.is_empty() || games {
            row_line(ui);
        }
        egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 10.0)).show(ui, |ui| {
            ui.horizontal(|ui| {
                if button_ex(ui, Kind::Secondary, Some(icon::FOLDER), if games { "Add a folder" } else { "Add folder" }, true).clicked() {
                    if let Some(f) = pick_folder("") {
                        if !self.job.sources.iter().any(|s| s.eq_ignore_ascii_case(&f)) {
                            self.job.sources.push(f);
                        }
                    }
                }
                if !games && button_ex(ui, Kind::Secondary, Some(icon::FILE), "Add files", true).clicked() {
                    for f in pick_files() {
                        if !self.job.sources.iter().any(|s| s.eq_ignore_ascii_case(&f)) {
                            self.job.sources.push(f);
                        }
                    }
                }
            });
        });
        row_line(ui);
        egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 10.0)).show(ui, |ui| {
            ui.label(RichText::new("Skip these").font(font(14.0)).color(TEXT()));
            faint(ui, "One per line. Names like *.tmp or node_modules match anywhere; paths like Downloads\\Big match from the top of each folder.");
            ui.add_space(4.0);
            ui.add(egui::TextEdit::multiline(&mut self.exclude).desired_rows(3).desired_width(f32::INFINITY).hint_text("*.tmp\nnode_modules"));
        });
    }

    fn email(&mut self, ui: &mut Ui, env: &mut Env) {
        setting(ui, "Incoming mail server (IMAP)", "For example imap.gmail.com or outlook.office365.com.", |ui| {
            text_input(ui, &mut self.job.imap_host, "imap.example.com", 260.0);
        });
        row_line(ui);
        setting(ui, "Port and security", "993 with SSL is usual.", |ui| {
            checkbox(ui, &mut self.job.imap_ssl, "SSL");
            number_input(ui, &mut self.job.imap_port, 1, 65535, 80.0);
        });
        row_line(ui);
        setting(ui, "Username", "Usually your email address.", |ui| {
            text_input(ui, &mut self.job.imap_user, "you@example.com", 260.0);
        });
        row_line(ui);
        let has = self.job.imap_password_protected.is_some();
        setting(ui, "Password", if has { "Saved. Type a new one to change it." } else { "Gmail, Outlook.com, iCloud and Yahoo need an app password." }, |ui| {
            password_input(ui, &mut self.imap_pw, if has { "••••••••" } else { "Password" }, 260.0);
        });
        row_line(ui);
        setting(ui, "Folders", "Leave empty for every folder, or list them (Inbox, Sent…).", |ui| {
            text_input(ui, &mut self.folders, "All folders", 260.0);
        });
        row_line(ui);
        egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 10.0)).show(ui, |ui| {
            if button_ex(ui, Kind::Secondary, None, if self.test.busy() { "Testing…" } else { "Test the connection" }, !self.test.busy()).clicked() {
                let mut j = self.job.clone();
                if !self.imap_pw.is_empty() {
                    j.imap_password = Some(self.imap_pw.clone());
                }
                self.test.start(env.shared, move |c| c.call("email.test", serde_json::to_value(&j).unwrap_or(Value::Null)));
            }
        });
    }

    fn disk_picker(&mut self, ui: &mut Ui) {
        let Some(disks) = self.disks.value.clone() else {
            row(ui, Some((icon::DRIVE, MUTED())), if self.disks.busy() { "Reading the disks…" } else { "Couldn't list the disks" }, self.disks.error.as_deref().unwrap_or(""), |_| {});
            return;
        };
        if self.job.kind == JobKind::Disk {
            let mut options: Vec<(String, String)> = disks.iter().map(|d| (d.id.clone(), format!("{} ({})", d.title(), fmt_bytes(d.size)))).collect();
            options.insert(0, (String::new(), "Choose a disk".into()));
            let mut sel = self.job.disk_id.clone().unwrap_or_default();
            setting(ui, "Disk", "Every partition on it is imaged; only used space is stored for NTFS.", |ui| {
                if dropdown(ui, "disk", &mut sel, &options, 340.0).changed() {
                    if let Some(d) = disks.iter().find(|d| d.id == sel) {
                        self.job.disk_id = Some(d.id.clone());
                        self.job.disk_number = d.number;
                        self.job.disk_name = d.title();
                    }
                }
            });
        } else {
            let mut options: Vec<(String, String)> = vec![(String::new(), "Choose a partition".into())];
            for d in &disks {
                for p in &d.partitions {
                    options.push((format!("{}|{}", d.id, p.offset), format!("{} · {} (Disk {})", p.title(), fmt_bytes(p.size), d.number)));
                }
            }
            let mut sel = self.job.partition.as_ref().map(|p| format!("{}|{}", p.disk_id, p.offset)).unwrap_or_default();
            setting(ui, "Partition", "Only used space is stored for NTFS.", |ui| {
                if dropdown(ui, "part", &mut sel, &options, 340.0).changed() {
                    for d in &disks {
                        if let Some(p) = d.partitions.iter().find(|p| format!("{}|{}", d.id, p.offset) == sel) {
                            self.job.partition = Some(p.to_ref());
                        }
                    }
                }
            });
        }
        row_line(ui);
        setting(ui, "Use a snapshot", "Copies a frozen moment of the drive, so files in use are consistent.", |ui| {
            switch(ui, &mut self.job.use_snapshot);
        });
    }

    fn sync_folders(&mut self, ui: &mut Ui) {
        let mut src = self.job.sources.first().cloned().unwrap_or_default();
        setting(ui, "Folder", "The folder to copy from.", |ui| {
            if button(ui, Kind::Secondary, "Browse…").clicked() {
                if let Some(f) = pick_folder(&src) {
                    src = f;
                }
            }
            text_input(ui, &mut src, r"C:\Folder", 320.0);
        });
        self.job.sources = if src.is_empty() { vec![] } else { vec![src] };
        row_line(ui);
        let hint = if self.job.kind == JobKind::SyncTwoWay { "The other folder (changes go both ways)." } else { "Where the copy is kept. A network folder works too." };
        setting(ui, "Copy to", hint, |ui| {
            if button(ui, Kind::Secondary, "Browse…").clicked() {
                if let Some(f) = pick_folder(&self.job.destination) {
                    self.job.destination = f;
                }
            }
            text_input(ui, &mut self.job.destination, r"D:\Copy or \\nas\share", 320.0);
        });
        if is_unc(&self.job.destination) {
            row_line(ui);
            self.net_login(ui);
        }
        if self.job.kind == JobKind::SyncRealTime {
            row_line(ui);
            setting(ui, "Also delete", "Delete files in the copy when they're deleted from the folder.", |ui| {
                switch(ui, &mut self.job.sync_deletes);
            });
        }
        row_line(ui);
        egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 10.0)).show(ui, |ui| {
            ui.label(RichText::new("Skip these").font(font(14.0)).color(TEXT()));
            faint(ui, "One per line, such as *.tmp or node_modules. Office's ~$ lock files are always skipped.");
            ui.add_space(4.0);
            ui.add(egui::TextEdit::multiline(&mut self.exclude).desired_rows(3).desired_width(f32::INFINITY));
        });
    }

    fn destination(&mut self, ui: &mut Ui) {
        setting(ui, "Folder", "A drive, a USB disk or a network folder (\\\\server\\share).", |ui| {
            if button(ui, Kind::Secondary, "Browse…").clicked() {
                if let Some(f) = pick_folder(&self.job.destination) {
                    self.job.destination = f;
                }
            }
            text_input(ui, &mut self.job.destination, r"D:\Backups or \\nas\backups", 320.0);
        });
        if !self.job.destination.trim().is_empty() && !is_unc(&self.job.destination) {
            if let Some(sp) = crate::win::drive_space(&self.job.destination) {
                row_line(ui);
                row(ui, Some((icon::DRIVE, MUTED())), &format!("{} free of {}", fmt_bytes(sp.free), fmt_bytes(sp.total)), &format!("Saved in {}\\{}", self.job.destination.trim_end_matches('\\'), safe_file_name(&self.job.name)), |_| {});
            }
        }
        if is_unc(&self.job.destination) {
            row_line(ui);
            self.net_login(ui);
        }
    }

    fn net_login(&mut self, ui: &mut Ui) {
        let has = self.job.net_password_protected.is_some();
        setting(ui, "Network sign-in", "Needed when the share asks for a user name (the service runs as Windows itself, not as you).", |ui| {
            password_input(ui, &mut self.net_pw, if has { "Saved password" } else { "Password" }, 150.0);
            text_input(ui, &mut self.job.net_user, r"NAS\user", 150.0);
        });
    }

    fn schedule(&mut self, ui: &mut Ui) {
        let k = self.job.kind;
        if k == JobKind::SyncRealTime {
            row(ui, Some((icon::SYNC, ACCENT_TEXT())), "All the time", "Changes are copied a couple of seconds after they're saved, while Flash Backup is running.", |_| {});
            return;
        }
        let options = vec![
            (ScheduleKind::Manual, "Only when I start it".to_string()),
            (ScheduleKind::Daily, "Every day".into()),
            (ScheduleKind::Weekly, "On chosen days".into()),
            (ScheduleKind::EveryHours, "Every few hours".into()),
            (ScheduleKind::WhenIdle, "When the PC is idle".into()),
            (ScheduleKind::AtShutdown, "When Windows shuts down".into()),
        ];
        setting(ui, "Run", "", |ui| {
            dropdown(ui, "sched", &mut self.job.schedule, &options, 220.0);
        });
        match self.job.schedule {
            ScheduleKind::Daily | ScheduleKind::Weekly => {
                row_line(ui);
                setting(ui, "At", "24-hour time, such as 02:00.", |ui| {
                    text_input(ui, &mut self.job.time_of_day, "02:00", 80.0);
                });
                if self.job.schedule == ScheduleKind::Weekly {
                    row_line(ui);
                    egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 10.0)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for d in DayOfWeek::WEEK {
                                let mut on = self.job.days.contains(&d);
                                if checkbox(ui, &mut on, d.short()).changed() {
                                    if on {
                                        self.job.days.push(d);
                                    } else {
                                        self.job.days.retain(|x| *x != d);
                                    }
                                }
                                ui.add_space(6.0);
                            }
                        });
                    });
                }
                row_line(ui);
                setting(ui, "Catch up", "If the PC was off at that time, run as soon as it's back on.", |ui| {
                    switch(ui, &mut self.job.catch_up_missed);
                });
            }
            ScheduleKind::EveryHours => {
                row_line(ui);
                setting(ui, "Every", "Hours between runs.", |ui| {
                    ui.label("hours");
                    number_input(ui, &mut self.job.every_hours, 1, 168, 70.0);
                });
            }
            ScheduleKind::WhenIdle => {
                row_line(ui);
                setting(ui, "Idle for", "Minutes without keyboard or mouse use.", |ui| {
                    ui.label("minutes");
                    number_input(ui, &mut self.job.idle_minutes, 1, 1440, 70.0);
                });
                row_line(ui);
                setting(ui, "At most every", "Hours between idle runs.", |ui| {
                    ui.label("hours");
                    number_input(ui, &mut self.job.min_hours_between_runs, 1, 744, 70.0);
                });
            }
            ScheduleKind::AtShutdown => {
                row_line(ui);
                setting(ui, "At most every", "Hours between runs, so restarts don't trigger it each time. 0 = every shutdown.", |ui| {
                    ui.label("hours");
                    number_input(ui, &mut self.job.min_hours_between_runs, 0, 744, 70.0);
                });
                row_line(ui);
                row(ui, Some((icon::INFO, MUTED())), "Needs the background service", "Windows waits up to 10 minutes; a backup still running then carries on next time.", |_| {});
            }
            ScheduleKind::Manual => {}
        }
        if !k.is_sync() {
            row_line(ui);
            setting(ui, "When the drive is plugged in", "Also run when the backup drive is connected.", |ui| {
                if self.job.run_when_drive_plugged {
                    ui.label("h apart");
                    number_input(ui, &mut self.job.min_hours_between_drive_runs, 0, 744, 60.0);
                    ui.label("at most every");
                }
                switch(ui, &mut self.job.run_when_drive_plugged);
            });
        }
    }

    fn zip_options(&mut self, ui: &mut Ui) {
        let k = self.job.kind;
        if k.can_be_incremental() {
            setting(ui, "Incremental", "After a full backup, each run only saves what changed. Much faster and smaller.", |ui| {
                switch(ui, &mut self.job.incremental);
            });
            if self.job.incremental {
                row_line(ui);
                setting(ui, "New full backup every", "Starts a fresh chain now and then. 0 = never.", |ui| {
                    ui.label("runs");
                    number_input(ui, &mut self.job.full_every, 0, 365, 70.0);
                });
            }
            row_line(ui);
        }
        let options = vec![
            (CompressionMode::Balanced, "Balanced".to_string()),
            (CompressionMode::Fastest, "Fastest".into()),
            (CompressionMode::Smallest, "Smallest".into()),
            (CompressionMode::None, "None (just store)".into()),
        ];
        setting(ui, "Compression", "Photos, videos and other already-compressed files are stored as they are.", |ui| {
            dropdown(ui, "comp", &mut self.job.compression, &options, 180.0);
        });
        row_line(ui);
        setting(ui, "Encrypt", "AES-256. The zips open in 7-Zip with the password. Without it nobody can restore them, not even you.", |ui| {
            switch(ui, &mut self.job.encrypt);
        });
        if self.job.encrypt {
            row_line(ui);
            let has = self.job.zip_password_protected.is_some();
            setting(ui, "Password", if has { "Saved on this PC. Typing a new one starts a new full backup." } else { "At least 8 characters. Keep a copy somewhere safe." }, |ui| {
                password_input(ui, &mut self.zip_pw2, "Again", 150.0);
                password_input(ui, &mut self.zip_pw, if has { "New password" } else { "Password" }, 150.0);
            });
        }
        if !matches!(k, JobKind::Drivers | JobKind::Settings | JobKind::Email) {
            row_line(ui);
            setting(ui, "Use a snapshot", "Reads files that are open (Outlook, games) from a frozen copy of the drive.", |ui| {
                switch(ui, &mut self.job.use_snapshot);
            });
        }
    }

    fn retention(&mut self, ui: &mut Ui) {
        setting(ui, "Delete old backups", "Off: every backup is kept.", |ui| {
            switch(ui, &mut self.job.limit_versions);
        });
        if !self.job.limit_versions {
            return;
        }
        row_line(ui);
        egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 10.0)).show(ui, |ui| {
            ui.horizontal(|ui| {
                if radio(ui, !self.job.smart_retention, "Keep the newest").clicked() {
                    self.job.smart_retention = false;
                }
                ui.add_space(12.0);
                if radio(ui, self.job.smart_retention, "Smart: daily, weekly, monthly and yearly").clicked() {
                    self.job.smart_retention = true;
                }
            });
            ui.add_space(6.0);
            if self.job.smart_retention {
                ui.horizontal(|ui| {
                    for (label, v, max) in [("days", &mut self.job.keep_daily, 999), ("weeks", &mut self.job.keep_weekly, 999), ("months", &mut self.job.keep_monthly, 999), ("years", &mut self.job.keep_yearly, 99)] {
                        number_input(ui, v, 0, max, 60.0);
                        ui.label(label);
                        ui.add_space(8.0);
                    }
                });
                faint(ui, "Keeps the newest backup of each of the last few days, weeks, months and years.");
            } else {
                ui.horizontal(|ui| {
                    number_input(ui, &mut self.job.keep_count, 1, 999, 70.0);
                    ui.label("backups");
                });
            }
            if self.job.incremental {
                faint(ui, "Older backups that a kept incremental backup still needs are kept too.");
            }
        });
    }

    fn options(&mut self, ui: &mut Ui, env: &mut Env) {
        if self.job.kind.is_zip() || self.job.kind.is_image() {
            setting(ui, "Check the backup afterwards", "A quick check that the zip is written correctly (a few seconds).", |ui| {
                switch(ui, &mut self.job.verify_after);
            });
            row_line(ui);
            if self.job.verify_after && self.job.kind.is_zip() {
                setting(ui, "Read every file back", "A thorough check of every byte. As slow as the backup itself.", |ui| {
                    switch(ui, &mut self.job.verify_full);
                });
                row_line(ui);
            }
        }
        setting(ui, "Low priority", "Runs gently in the background so games and apps stay smooth.", |ui| {
            switch(ui, &mut self.job.low_priority);
        });
        row_line(ui);
        setting(ui, "Before it runs", "A command (cmd.exe), such as stopping a server.", |ui| {
            text_input(ui, &mut self.job.run_before, "Command", 320.0);
        });
        if !self.job.run_before.trim().is_empty() {
            row_line(ui);
            setting(ui, "Stop if that command fails", "", |ui| {
                switch(ui, &mut self.job.stop_if_before_fails);
            });
        }
        row_line(ui);
        setting(ui, "After it runs", "FLASHBACKUP_STATUS holds the result (Succeeded, Failed…).", |ui| {
            text_input(ui, &mut self.job.run_after, "Command", 320.0);
        });
        if !self.is_new && self.job.incremental {
            row_line(ui);
            setting(ui, "Next backup", "Make the next run a full backup.", |ui| {
                if button(ui, Kind::Secondary, "Full backup next time").clicked() {
                    env.call("jobs.forgetIndex", json!(self.job.id), "The next backup of this task will be a full backup.");
                }
            });
        }
    }
}

fn rgb_err() -> egui::Color32 {
    super::theme::pal().danger_text
}
