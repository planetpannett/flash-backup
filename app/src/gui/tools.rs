//! Tools: clean-up, secure delete, wipes, restore points, Windows recovery, portable copy
//! and moving tasks between PCs.

use std::collections::BTreeSet;

use egui::{Align, Layout, RichText, Ui};
use serde_json::{json, Value};

use super::state::Pending;
use super::theme::*;
use super::{pick_files, pick_folder, Action, Confirm, Effect, Env};
use crate::model::*;
use crate::util::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Clean,
    Erase,
    System,
    Move,
}

pub struct ToolsPage {
    tab: Tab,
    scan: Pending<Vec<CleanItemInfo>>,
    picked: BTreeSet<String>,
    picked_init: bool,
    secure_clean: bool,
    shred_paths: Vec<String>,
    method: WipeMethod,
    passes: i32,
    free_drive: String,
    disks: Pending<Vec<DiskInfo>>,
    wipe_target: String,
    points: Pending<Vec<RestorePointInfo>>,
    point_name: String,
    make_point: Pending<String>,
    recovery: Pending<String>,
    local: Pending<Value>,
    portable_dir: String,
}

impl Default for ToolsPage {
    fn default() -> Self {
        ToolsPage {
            tab: Tab::Clean,
            scan: Pending::default(),
            picked: BTreeSet::new(),
            picked_init: false,
            secure_clean: false,
            shred_paths: vec![],
            method: WipeMethod::Zeros,
            passes: 3,
            free_drive: String::new(),
            disks: Pending::default(),
            wipe_target: String::new(),
            points: Pending::default(),
            point_name: "Before changes".into(),
            make_point: Pending::default(),
            recovery: Pending::default(),
            local: Pending::default(),
            portable_dir: String::new(),
        }
    }
}

impl ToolsPage {
    pub fn show(&mut self, ui: &mut Ui, env: &mut Env) {
        self.scan.poll();
        self.disks.poll();
        self.points.poll();
        self.recovery.poll();
        if self.make_point.poll() {
            match (&self.make_point.value, &self.make_point.error) {
                (Some(v), _) => {
                    env.notice(v.clone(), true);
                    self.points = Pending::default();
                }
                (_, Some(e)) => env.notice(e.clone(), false),
                _ => {}
            }
        }
        if self.local.poll() {
            match (&self.local.value, &self.local.error) {
                (Some(v), _) => env.notice(v.as_str().unwrap_or("Done.").to_string(), true),
                (_, Some(e)) => env.notice(e.clone(), false),
                _ => {}
            }
        }
        if self.scan.value.is_some() && !self.picked_init {
            self.picked_init = true;
            self.picked = self.scan.value.as_ref().unwrap().iter().filter(|i| i.available && i.selected_by_default).map(|i| i.id.clone()).collect();
        }

        heading(ui, "Tools", "Free up space, erase things for good, and look after Windows.");
        ui.horizontal(|ui| {
            for (t, label) in [(Tab::Clean, "Clean up"), (Tab::Erase, "Erase securely"), (Tab::System, "Windows"), (Tab::Move, "Move to another PC")] {
                if radio(ui, self.tab == t, label).clicked() {
                    self.tab = t;
                }
                ui.add_space(10.0);
            }
        });
        ui.add_space(4.0);
        match self.tab {
            Tab::Clean => self.clean(ui, env),
            Tab::Erase => self.erase(ui, env),
            Tab::System => self.system(ui, env),
            Tab::Move => self.moving(ui, env),
        }
    }

    fn clean(&mut self, ui: &mut Ui, env: &mut Env) {
        if self.scan.value.is_none() && !self.scan.busy() && self.scan.error.is_none() {
            self.scan.start(env.shared, |c| c.get("clean.scan", Value::Null));
        }
        let Some(items) = self.scan.value.clone() else {
            section(ui, "Junk files");
            card().show(ui, |ui| {
                row(ui, Some((icon::BROOM, MUTED())), if self.scan.busy() { "Looking for junk files…" } else { "Couldn't look for junk files" }, self.scan.error.as_deref().unwrap_or(""), |_| {});
            });
            return;
        };
        let mut groups: Vec<String> = Vec::new();
        for i in &items {
            if !groups.contains(&i.group) {
                groups.push(i.group.clone());
            }
        }
        for g in &groups {
            section(ui, g);
            card().show(ui, |ui| {
                for (n, i) in items.iter().filter(|i| &i.group == g).enumerate() {
                    if n > 0 {
                        row_line(ui);
                    }
                    let mut on = self.picked.contains(&i.id);
                    egui::Frame::none().inner_margin(egui::Margin::symmetric(14.0, 8.0)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.add_enabled_ui(i.available, |ui| {
                                if checkbox(ui, &mut on, "").changed() {
                                    if on {
                                        self.picked.insert(i.id.clone());
                                    } else {
                                        self.picked.remove(&i.id);
                                    }
                                }
                            });
                            // Size on the right first, so the description wraps in what's left.
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.allocate_ui_with_layout(egui::vec2(80.0, 20.0), Layout::right_to_left(Align::Center), |ui| {
                                    if i.bytes > 0 || i.files > 0 {
                                        ui.label(RichText::new(fmt_bytes(i.bytes)).font(bold(12.5)).color(TEXT_SOFT()));
                                    }
                                });
                                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                    ui.spacing_mut().item_spacing.y = 1.0;
                                    ui.label(RichText::new(&i.name).font(font(13.5)).color(if i.available { TEXT() } else { FAINT() }));
                                    let mut sub = i.description.clone();
                                    if let Some(n) = &i.note {
                                        sub = format!("{sub} {n}");
                                    }
                                    ui.add(egui::Label::new(RichText::new(sub).font(font(11.5)).color(MUTED())).wrap());
                                    if let Some(w) = &i.warning {
                                        ui.label(RichText::new(w).font(font(11.5)).color(WARN()));
                                    }
                                });
                            });
                        });
                    });
                }
            });
        }
        let total: i64 = items.iter().filter(|i| self.picked.contains(&i.id)).map(|i| i.bytes).sum();
        ui.add_space(10.0);
        card().show(ui, |ui| {
            setting(ui, "Erase them securely", "Overwrites the files before deleting them. Slower.", |ui| {
                switch(ui, &mut self.secure_clean);
            });
            row_line(ui);
            egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 10.0)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    let label = format!("Clean {} item(s), about {}", self.picked.len(), fmt_bytes(total));
                    if button_ex(ui, Kind::Primary, Some(icon::BROOM), &label, !self.picked.is_empty()).clicked() {
                        let ids: Vec<String> = self.picked.iter().cloned().collect();
                        env.fx.push(Effect::Confirm(Confirm {
                            title: "Clean up?".into(),
                            text: "The ticked items are deleted. Close your browsers first so their files can be removed.".into(),
                            ok: "Clean".into(),
                            danger: false,
                            action: Action::Call { cmd: "op.start".into(), data: json!({ "kind": "CleanUp", "cleanItems": ids, "secureDelete": self.secure_clean }), done: "Cleaning up.".into() },
                            tick: None,
                        }));
                        self.scan = Pending::default();
                        self.picked_init = false;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button_ex(ui, Kind::Ghost, Some(icon::REFRESH), "Look again", !self.scan.busy()).clicked() {
                            self.scan = Pending::default();
                            self.picked_init = false;
                        }
                    });
                });
            });
        });
    }

    fn method_picker(&mut self, ui: &mut Ui) {
        let options: Vec<(WipeMethod, String)> = WipeMethod::OFFERED.iter().map(|m| (*m, m.label().to_string())).collect();
        setting(ui, "How", "One pass is enough for modern drives. On SSDs nothing can promise every old copy is gone.", |ui| {
            if self.method == WipeMethod::Custom {
                ui.label("passes");
                number_input(ui, &mut self.passes, 1, 35, 60.0);
            }
            dropdown(ui, "wmethod", &mut self.method, &options, 250.0);
        });
    }

    fn erase(&mut self, ui: &mut Ui, env: &mut Env) {
        section(ui, "Method");
        card().show(ui, |ui| self.method_picker(ui));

        section(ui, "Files and folders");
        card().show(ui, |ui| {
            let mut remove = None;
            for (i, p) in self.shred_paths.iter().enumerate() {
                if i > 0 {
                    row_line(ui);
                }
                let dir = std::path::Path::new(p).is_dir();
                row(ui, Some((if dir { icon::FOLDER } else { icon::FILE }, MUTED())), p, "", |ui| {
                    if icon_button(ui, icon::DELETE, "Take off the list").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                self.shred_paths.remove(i);
            }
            if !self.shred_paths.is_empty() {
                row_line(ui);
            }
            egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 10.0)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    if button_ex(ui, Kind::Secondary, Some(icon::FILE), "Add files", true).clicked() {
                        for f in pick_files() {
                            if !self.shred_paths.contains(&f) {
                                self.shred_paths.push(f);
                            }
                        }
                    }
                    if button_ex(ui, Kind::Secondary, Some(icon::FOLDER), "Add folder", true).clicked() {
                        if let Some(f) = pick_folder("") {
                            if !self.shred_paths.contains(&f) {
                                self.shred_paths.push(f);
                            }
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button_ex(ui, Kind::Danger, Some(icon::SHREDDER), "Erase for good", !self.shred_paths.is_empty()).clicked() {
                            let paths = self.shred_paths.clone();
                            env.fx.push(Effect::Confirm(Confirm {
                                title: format!("Erase {} item(s) for good?", paths.len()),
                                text: "They're overwritten and deleted. Nothing, including Flash Backup, can bring them back.".into(),
                                ok: "Erase".into(),
                                danger: true,
                                action: Action::Call { cmd: "op.start".into(), data: json!({ "kind": "ShredFiles", "paths": paths, "method": self.method, "passes": self.passes }), done: "Erasing.".into() },
                                tick: None,
                            }));
                            self.shred_paths.clear();
                        }
                    });
                });
            });
        });

        section(ui, "Free space");
        card().show(ui, |ui| {
            let drives: Vec<(String, String)> = crate::win::ready_drives().into_iter().map(|d| (d.clone(), d)).collect();
            if self.free_drive.is_empty() {
                if let Some(d) = drives.first() {
                    self.free_drive = d.0.clone();
                }
            }
            setting(ui, "Wipe the free space on a drive", "Overwrites what deleted files left behind. Your files aren't touched.", |ui| {
                if button(ui, Kind::Secondary, "Wipe").clicked() {
                    let d = self.free_drive.clone();
                    env.fx.push(Effect::Confirm(Confirm {
                        title: format!("Wipe the free space on {d}?"),
                        text: "The drive fills up for a while, then the space is given back. It can take a long time on big drives.".into(),
                        ok: "Wipe".into(),
                        danger: false,
                        action: Action::Call { cmd: "op.start".into(), data: json!({ "kind": "WipeFreeSpace", "drive": d, "method": self.method, "passes": self.passes }), done: "Wiping the free space.".into() },
                        tick: None,
                    }));
                }
                dropdown(ui, "fdrive", &mut self.free_drive, &drives, 100.0);
            });
        });

        section(ui, "Whole disk or partition");
        card().show(ui, |ui| {
            if self.disks.value.is_none() && !self.disks.busy() && self.disks.error.is_none() {
                self.disks.start(env.shared, |c| c.get("disks.list", Value::Null));
            }
            let disks = self.disks.value.clone().unwrap_or_default();
            let mut options: Vec<(String, String)> = vec![(String::new(), "Choose what to wipe".into())];
            for d in &disks {
                if !d.is_boot && !d.is_system {
                    options.push((format!("disk|{}", d.id), format!("All of {} ({})", d.title(), fmt_bytes(d.size))));
                }
                for p in &d.partitions {
                    if !p.is_boot && !p.is_system {
                        options.push((format!("part|{}|{}", d.id, p.offset), format!("{} · {} (Disk {})", p.title(), fmt_bytes(p.size), d.number)));
                    }
                }
            }
            setting(ui, "Wipe", "Everything on it is destroyed. The Windows disk isn't offered.", |ui| {
                if button_ex(ui, Kind::Danger, None, "Wipe", !self.wipe_target.is_empty()).clicked() {
                    let parts: Vec<&str> = self.wipe_target.split('|').collect();
                    let (title, data) = if parts[0] == "disk" {
                        let d = disks.iter().find(|d| d.id == parts[1]);
                        (d.map(|d| d.title()).unwrap_or_default(), json!({ "kind": "WipeDisk", "targetDiskId": parts[1], "targetDisk": d.map(|d| d.number).unwrap_or(-1), "method": self.method, "passes": self.passes }))
                    } else {
                        let p = disks.iter().flat_map(|d| d.partitions.iter()).find(|p| p.disk_id == parts[1] && p.offset.to_string() == parts.get(2).copied().unwrap_or(""));
                        (p.map(|p| p.title()).unwrap_or_default(), json!({ "kind": "WipePartition", "targetPartition": p.map(|p| p.to_ref()), "method": self.method, "passes": self.passes }))
                    };
                    env.fx.push(Effect::Confirm(Confirm {
                        title: format!("Wipe {title}?"),
                        text: format!("Everything on {title} is destroyed. This can't be undone."),
                        ok: "Wipe it".into(),
                        danger: true,
                        action: Action::Call { cmd: "op.start".into(), data, done: "Wiping.".into() },
                        tick: None,
                    }));
                    self.wipe_target.clear();
                }
                dropdown(ui, "wtarget", &mut self.wipe_target, &options, 340.0);
            });
        });
    }

    fn system(&mut self, ui: &mut Ui, env: &mut Env) {
        if self.points.value.is_none() && !self.points.busy() && self.points.error.is_none() {
            self.points.start(env.shared, |c| c.get("restorepoints.list", Value::Null));
        }
        section(ui, "Restore points");
        card().show(ui, |ui| {
            setting(ui, "Make a restore point", "A Windows snapshot of system files and settings to go back to.", |ui| {
                if button_ex(ui, Kind::Primary, None, if self.make_point.busy() { "Making it…" } else { "Make one" }, !self.make_point.busy()).clicked() {
                    let name = self.point_name.clone();
                    self.make_point.start(env.shared, move |c| c.get("restorepoints.create", json!(name)));
                }
                text_input(ui, &mut self.point_name, "Description", 200.0);
            });
            match (&self.points.value, &self.points.error) {
                (Some(list), _) => {
                    for p in list.iter().rev().take(10) {
                        row_line(ui);
                        row(ui, Some((icon::POINT, MUTED())), &p.description, &format!("{} · {}", fmt_when(p.created), p.kind), |_| {});
                    }
                }
                (_, Some(e)) => {
                    row_line(ui);
                    row(ui, Some((icon::WARNING, WARN())), "Couldn't list restore points", e, |_| {});
                }
                _ => {}
            }
            row_line(ui);
            setting(ui, "Go back to one", "Opens Windows' System Restore.", |ui| {
                if button(ui, Kind::Secondary, "Open System Restore").clicked() {
                    crate::win::shell_execute("open", "rstrui.exe", "");
                }
            });
        });

        if self.recovery.value.is_none() && !self.recovery.busy() {
            self.recovery.start(env.shared, |_| Ok(crate::system::recovery_status()));
        }
        section(ui, "Windows recovery");
        card().show(ui, |ui| {
            let status = self.recovery.value.clone().unwrap_or_default();
            row(ui, Some((icon::SHIELD, ACCENT_TEXT())), "Recovery environment", &status, |ui| {
                if status.to_lowercase().contains("disabled") && button(ui, Kind::Secondary, "Turn it on").clicked() {
                    self.local.start(env.shared, |_| crate::system::enable_recovery().map(|_| json!("The Windows recovery environment is turned on.")));
                    self.recovery = Pending::default();
                }
            });
            row_line(ui);
            setting(ui, "Restart into recovery", "For restoring a system image or fixing start-up problems.", |ui| {
                if button(ui, Kind::Secondary, "Restart now").clicked() {
                    env.fx.push(Effect::Confirm(Confirm {
                        title: "Restart into recovery?".into(),
                        text: "Save your work first. The PC restarts straight into the Windows recovery screens.".into(),
                        ok: "Restart".into(),
                        danger: true,
                        action: Action::Call { cmd: "system.recoveryRestart".into(), data: Value::Null, done: "Restarting…".into() },
                        tick: None,
                    }));
                }
            });
            row_line(ui);
            setting(ui, "Make a recovery USB drive", "Starts Windows' own Recovery Drive maker.", |ui| {
                if button(ui, Kind::Secondary, "Open").clicked() {
                    crate::system::create_recovery_drive();
                }
            });
        });

        section(ui, "Portable copy");
        card().show(ui, |ui| {
            setting(ui, "Put Flash Backup on a USB stick", "Runs without installing and keeps its tasks on the stick. Handy for restoring a PC that won't start Windows normally.", |ui| {
                if button_ex(ui, Kind::Secondary, None, "Copy", !self.portable_dir.trim().is_empty() && !self.local.busy()).clicked() {
                    let dir = self.portable_dir.clone();
                    self.local.start(env.shared, move |_| crate::system::create_portable(&dir).map(|_| json!(format!("Copied to {dir}."))));
                }
                if button(ui, Kind::Secondary, "Browse…").clicked() {
                    if let Some(f) = pick_folder(&self.portable_dir) {
                        self.portable_dir = f;
                    }
                }
                text_input(ui, &mut self.portable_dir, r"E:\FlashBackup", 180.0);
            });
        });
    }

    fn moving(&mut self, ui: &mut Ui, env: &mut Env) {
        section(ui, "Tasks and settings");
        card().show(ui, |ui| {
            setting(ui, "Export", "Saves every task and notification setting to a file. Passwords aren't included.", |ui| {
                if button_ex(ui, Kind::Secondary, Some(icon::EXPORT), "Export…", !self.local.busy()).clicked() {
                    if let Some(path) = rfd::FileDialog::new().set_file_name("Flash Backup tasks.json").add_filter("Flash Backup tasks", &["json"]).save_file() {
                        self.local.start(env.shared, move |c| {
                            let v = c.call("config.export", Value::Null)?;
                            std::fs::write(&path, serde_json::to_vec_pretty(&v).unwrap_or_default()).map_err(|e| Error::msg(io_message(&e)))?;
                            Ok(json!(format!("Saved to {}.", path.display())))
                        });
                    }
                }
            });
            row_line(ui);
            setting(ui, "Import", "Adds the tasks from an exported file. Tasks with the same name are updated.", |ui| {
                if button_ex(ui, Kind::Secondary, Some(icon::IMPORT), "Import…", !self.local.busy()).clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter("Flash Backup tasks", &["json"]).pick_file() {
                        let sh = env.shared.clone();
                        self.local.start(env.shared, move |c| {
                            let text = std::fs::read_to_string(&path).map_err(|e| Error::msg(io_message(&e)))?;
                            let v: Value = serde_json::from_str(&text).map_err(|_| Error::msg("That isn't a Flash Backup export file."))?;
                            let r = c.call("config.import", v)?;
                            sh.refresh_data();
                            Ok(r)
                        });
                    }
                }
            });
        });
        ui.add_space(6.0);
        faint(ui, "On the new PC, check each task's folders and enter passwords again (encryption, email, network).");
    }
}
