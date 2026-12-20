//! Restore: pick a backup, browse it like a folder, preview pictures and text, and restore
//! files, folders, partitions or disks. Also searches every backup for a file.

use std::collections::BTreeSet;

use egui::{Align, Layout, RichText, Ui};
use serde_json::{json, Value};

use super::state::Pending;
use super::theme::*;
use super::{kind_glyph, modal, pick_folder, Action, Confirm, Effect, Env};
use crate::model::*;
use crate::util::*;

#[derive(Default)]
pub struct RestorePage {
    job_key: String,
    backup_id: String,
    folder: String,
    filter: String,
    browse: Pending<BrowseResult>,
    browse_key: String,
    selected: BTreeSet<String>,
    to_folder: bool,
    target: String,
    keep_existing: bool,
    password: String,
    password_typed: String,
    preview: Pending<PreviewResult>,
    preview_open: Option<String>,
    preview_tex: Option<egui::TextureHandle>,
    find: String,
    found: Pending<FileSearchResult>,
    layout: Pending<ImageLayout>,
    layout_for: String,
    disks: Pending<Vec<DiskInfo>>,
    target_part: String,
    target_disk: String,
    keep_ids: bool,
    mount: Pending<Vec<String>>,
}

fn key_of(r: &BackupRecord) -> String {
    if r.job_id.is_empty() {
        r.job_name.clone()
    } else {
        r.job_id.clone()
    }
}

impl RestorePage {
    fn password(&self) -> Option<String> {
        (!self.password.is_empty()).then(|| self.password.clone())
    }

    pub fn show(&mut self, ui: &mut Ui, env: &mut Env) {
        self.browse.poll();
        self.found.poll();
        self.layout.poll();
        self.disks.poll();
        if self.mount.poll() {
            match (&self.mount.value, &self.mount.error) {
                (Some(l), None) if !l.is_empty() => {
                    env.notice(format!("Opened as {}. Close it with \"Close opened images\" when you're done.", l.join(", ")), true);
                    crate::win::open(&l[0]);
                }
                (_, Some(e)) => env.notice(e.clone(), false),
                _ => env.notice("The image was opened but has no drive letters.", false),
            }
        }
        if self.preview.poll() {
            self.preview_tex = None;
            if let Some(p) = &self.preview.value {
                if p.kind == "image" {
                    use base64::Engine as _;
                    if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(&p.data) {
                        if let Ok(img) = image::load_from_memory(&bytes) {
                            let img = img.thumbnail(1400, 1000).to_rgba8();
                            let size = [img.width() as usize, img.height() as usize];
                            self.preview_tex = Some(ui.ctx().load_texture("preview", egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()), egui::TextureOptions::LINEAR));
                        }
                    }
                }
            }
        }

        heading(ui, "Restore", "Get files back from any backup: browse it like a folder, or search every backup for a file.");
        let history = env.history();
        let backups: Vec<BackupRecord> = history.iter().filter(|r| r.is_restorable()).cloned().collect();

        // Search every backup.
        card().show(ui, |ui| {
            egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 10.0)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::SEARCH.to_string()).font(icon_font(16.0)).color(MUTED()));
                    let r = text_input(ui, &mut self.find, "Find a file in every backup (part of its name)", ui.available_width() - 110.0);
                    let go = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (button_ex(ui, Kind::Secondary, None, if self.found.busy() { "Searching…" } else { "Search" }, !self.found.busy()).clicked() || go) && !self.found.busy() {
                        let term = self.find.clone();
                        self.found.start(env.shared, move |c| c.get("files.search", json!(term)));
                    }
                });
            });
        });
        if let Some(e) = &self.found.error {
            ui.add_space(6.0);
            banner(ui, icon::WARNING, BAD(), e);
        }
        if let Some(res) = self.found.value.clone() {
            section(ui, &format!("{} version(s) found in {} backup(s){}", res.hits.len(), res.backups_searched, if res.truncated { " (showing the first 1,000)" } else { "" }));
            card().show(ui, |ui| {
                if res.hits.is_empty() {
                    row(ui, Some((icon::INFO, MUTED())), "Nothing found", "Try fewer letters.", |_| {});
                }
                for (i, h) in res.hits.iter().take(200).enumerate() {
                    if i > 0 {
                        row_line(ui);
                    }
                    let sub = format!("{} · {} · {} · saved {}", h.job_name, fmt_bytes(h.size), if h.original_path.is_empty() { &h.entry_path } else { &h.original_path }, fmt_when(h.backup_time));
                    row(ui, Some((icon::FILE, MUTED())), &h.name, &sub, |ui| {
                        if button(ui, Kind::Secondary, "Restore").clicked() {
                            env.fx.push(Effect::Confirm(Confirm {
                                title: format!("Restore {}?", h.name),
                                text: format!("This version (saved {}) is put back where it came from{}.", fmt_when(h.backup_time), if self.keep_existing { "" } else { ", replacing the file there now" }),
                                ok: "Restore".into(),
                                danger: false,
                                action: Action::Call {
                                    cmd: "restore".into(),
                                    data: json!({ "backupId": h.backup_id, "items": [h.entry_path], "overwrite": !self.keep_existing }),
                                    done: "Restore started.".into(),
                                },
                                tick: None,
                            }));
                        }
                        if icon_button(ui, icon::EYE, "Preview").clicked() {
                            self.open_preview(env, &h.backup_id, &h.entry_path);
                        }
                    });
                }
            });
            if button(ui, Kind::Ghost, "Clear the search").clicked() {
                self.found = Pending::default();
            }
            ui.add_space(8.0);
        }

        if backups.is_empty() {
            section(ui, "Backups");
            card().show(ui, |ui| {
                row(ui, Some((icon::INFO, MUTED())), "No backups yet", "Backups appear here once a backup task has run.", |_| {});
            });
            return;
        }

        // Choose the task, then the backup.
        let mut tasks: Vec<(String, String)> = Vec::new();
        for b in &backups {
            let k = key_of(b);
            if !tasks.iter().any(|t| t.0 == k) {
                tasks.push((k, b.job_name.clone()));
            }
        }
        if self.job_key.is_empty() || !tasks.iter().any(|t| t.0 == self.job_key) {
            self.job_key = tasks[0].0.clone();
        }
        section(ui, "Backups");
        card().show(ui, |ui| {
            setting(ui, "Task", "", |ui| {
                if dropdown(ui, "rtask", &mut self.job_key, &tasks, 280.0).changed() {
                    self.backup_id.clear();
                }
            });
            let list: Vec<&BackupRecord> = backups.iter().filter(|b| key_of(b) == self.job_key).collect();
            if self.backup_id.is_empty() || !list.iter().any(|b| b.id == self.backup_id) {
                if let Some(b) = list.first() {
                    self.select_backup(&b.id);
                }
            }
            for b in list.iter().take(40) {
                row_line(ui);
                let selected = b.id == self.backup_id;
                let mut sub = format!("{} · {}", fmt_bytes(b.output_bytes), b.message);
                if b.status == RunStatus::Partial {
                    sub = format!("Stopped part-way · {sub}");
                }
                let resp = row(ui, Some((if selected { icon::CHECK } else { kind_glyph(b.job_kind) }, if selected { ACCENT_TEXT() } else { MUTED() })), &fmt_when(Some(b.started)), &sub, |ui| {
                    if b.encrypted {
                        badge(ui, "Encrypted", ACCENT_TEXT());
                    }
                    if !b.backup_type.is_empty() {
                        badge(ui, &b.backup_type, if b.backup_type == "Full" { OK() } else { MUTED() });
                    }
                });
                if resp.clicked() {
                    self.select_backup(&b.id);
                }
            }
        });

        let Some(b) = backups.iter().find(|b| b.id == self.backup_id).cloned() else { return };
        ui.add_space(8.0);
        if b.job_kind.is_zip() {
            self.zip_browser(ui, env, &b);
        } else if b.job_kind.is_image() {
            self.image_panel(ui, env, &b);
        } else {
            section(ui, "System image");
            card().show(ui, |ui| {
                row(ui, Some((icon::WINDOWS, ACCENT_TEXT())), "Restore it from the Windows recovery screens", "Settings → System → Recovery → Advanced start-up → Troubleshoot → System Image Recovery. You can also open it to copy single files.", |ui| {
                    if button_ex(ui, Kind::Secondary, None, if self.mount.busy() { "Opening…" } else { "Open" }, !self.mount.busy()).clicked() {
                        let id = b.id.clone();
                        self.mount.start(env.shared, move |c| c.get("image.mount", json!({ "backupId": id, "partitionIndex": -1 })));
                    }
                });
            });
        }
        self.preview_dialog(ui.ctx());
    }

    fn select_backup(&mut self, id: &str) {
        if self.backup_id != id {
            self.backup_id = id.to_string();
            self.folder.clear();
            self.filter.clear();
            self.selected.clear();
            self.browse_key.clear();
            self.browse = Pending::default();
        }
    }

    fn open_preview(&mut self, env: &mut Env, backup_id: &str, path: &str) {
        let (id, p, pw) = (backup_id.to_string(), path.to_string(), self.password());
        self.preview_open = Some(path.to_string());
        self.preview_tex = None;
        self.preview.start(env.shared, move |c| c.get("backup.preview", json!({ "backupId": id, "path": p, "password": pw })));
    }

    fn zip_browser(&mut self, ui: &mut Ui, env: &mut Env, b: &BackupRecord) {
        let key = format!("{}|{}|{}|{}", b.id, self.folder, self.filter.trim(), self.password.len());
        if key != self.browse_key && !self.browse.busy() {
            self.browse_key = key;
            let req = json!({ "backupId": b.id, "folder": self.folder, "search": if self.filter.trim().is_empty() { None } else { Some(self.filter.trim().to_string()) }, "password": self.password() });
            self.browse.start(env.shared, move |c| c.get("backup.browse", req));
        }
        section(ui, "Contents");
        let needs_password = self.browse.error.as_deref().map(|e| e.contains("password") || e.contains("encrypted")).unwrap_or(false);
        if needs_password {
            card().show(ui, |ui| {
                setting(ui, "This backup is encrypted", if self.browse.error.as_deref().map(|e| e.contains("wrong")).unwrap_or(false) { "That password is wrong." } else { "Enter its password to open it." }, |ui| {
                    let go = button(ui, Kind::Primary, "Open").clicked();
                    let r = password_input(ui, &mut self.password_typed, "Password", 220.0);
                    if go || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                        self.password = self.password_typed.clone();
                        self.browse_key.clear();
                        self.browse.error = None;
                    }
                });
            });
            return;
        }
        card().show(ui, |ui| {
            egui::Frame::none().inner_margin(egui::Margin::symmetric(12.0, 8.0)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    if icon_button(ui, icon::BACK, "Up a folder").clicked() && !self.folder.is_empty() {
                        let t = self.folder.trim_end_matches('/');
                        self.folder = t.rfind('/').map(|i| t[..=i].to_string()).unwrap_or_default();
                    }
                    // Breadcrumb.
                    if ui.link(RichText::new(&b.job_name).font(font(13.0))).clicked() {
                        self.folder.clear();
                    }
                    let mut acc = String::new();
                    let folder = self.folder.clone();
                    for part in folder.trim_end_matches('/').split('/').filter(|p| !p.is_empty()) {
                        acc.push_str(part);
                        acc.push('/');
                        ui.label(RichText::new(icon::CHEVRON_RIGHT.to_string()).font(icon_font(9.0)).color(FAINT()));
                        if ui.link(RichText::new(part).font(font(13.0))).clicked() {
                            self.folder = acc.clone();
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        text_input(ui, &mut self.filter, "Filter by name", 200.0);
                    });
                });
            });
            row_line(ui);
            let (value, busy, error) = (self.browse.value.clone(), self.browse.busy(), self.browse.error.clone());
            match (&value, busy, &error) {
                (_, _, Some(e)) => {
                    row(ui, Some((icon::ERROR, BAD())), "Couldn't open this backup", e, |_| {});
                }
                (None, true, _) => {
                    row(ui, None, "Reading the backup…", "", |_| {});
                }
                (Some(res), _, _) => {
                    let items = res.items.clone();
                    if items.is_empty() {
                        row(ui, Some((icon::INFO, MUTED())), "Empty", "", |_| {});
                    }
                    for (i, n) in items.iter().take(800).enumerate() {
                        if i > 0 {
                            row_line(ui);
                        }
                        let mut sel = self.selected.contains(&n.path);
                        let sub = if n.is_folder {
                            format!("{} file(s), {}", group(n.file_count), fmt_bytes(n.size))
                        } else {
                            format!("{} · {}", fmt_bytes(n.size), fmt_when(n.modified))
                        };
                        let shown = if self.filter.trim().is_empty() { n.name.clone() } else { n.path.clone() };
                        egui::Frame::none().inner_margin(egui::Margin::symmetric(12.0, 6.0)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                if checkbox(ui, &mut sel, "").changed() {
                                    if sel {
                                        self.selected.insert(n.path.clone());
                                    } else {
                                        self.selected.remove(&n.path);
                                    }
                                }
                                ui.label(RichText::new(if n.is_folder { icon::FOLDER } else { icon::FILE }.to_string()).font(icon_font(15.0)).color(if n.is_folder { WARN() } else { MUTED() }));
                                let name = ui.add(egui::Label::new(RichText::new(&shown).font(font(13.5)).color(TEXT())).truncate().sense(egui::Sense::click()));
                                if n.is_folder && name.clicked() {
                                    self.folder = n.path.clone();
                                    self.filter.clear();
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if !n.is_folder && icon_button(ui, icon::EYE, "Preview").clicked() {
                                        self.open_preview(env, &b.id, &n.path);
                                    }
                                    ui.label(RichText::new(sub).font(font(11.5)).color(FAINT()));
                                });
                            });
                        });
                    }
                    if res.truncated {
                        row_line(ui);
                        row(ui, Some((icon::INFO, MUTED())), "Showing the first part of the list", "Use the filter to find what you're after.", |_| {});
                    }
                }
                _ => {}
            }
        });

        section(ui, "Restore");
        card().show(ui, |ui| {
            setting(ui, "Put it back", "", |ui| {
                if radio(ui, self.to_folder, "In another folder").clicked() {
                    self.to_folder = true;
                }
                if radio(ui, !self.to_folder, "Where it came from").clicked() {
                    self.to_folder = false;
                }
            });
            if self.to_folder {
                row_line(ui);
                setting(ui, "Folder", "", |ui| {
                    if button(ui, Kind::Secondary, "Browse…").clicked() {
                        if let Some(f) = pick_folder(&self.target) {
                            self.target = f;
                        }
                    }
                    text_input(ui, &mut self.target, r"D:\Restored", 280.0);
                });
            }
            row_line(ui);
            setting(ui, "Keep files that are already there", "Off: files are replaced with the backed-up version.", |ui| {
                switch(ui, &mut self.keep_existing);
            });
            row_line(ui);
            egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 10.0)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    let what = if self.selected.is_empty() { "Restore everything".to_string() } else { format!("Restore {} selected", self.selected.len()) };
                    let ok = !self.to_folder || !self.target.trim().is_empty();
                    if button_ex(ui, Kind::Primary, Some(icon::RESTORE), &what, ok).clicked() {
                        let items: Vec<String> = self.selected.iter().cloned().collect();
                        let target = if self.to_folder { Some(self.target.clone()) } else { None };
                        let where_ = target.clone().unwrap_or_else(|| "where they came from".into());
                        env.fx.push(Effect::Confirm(Confirm {
                            title: "Restore files?".into(),
                            text: format!(
                                "{} from the backup of {} are put back {}{}.",
                                if items.is_empty() { "All the files".to_string() } else { format!("{} item(s)", items.len()) },
                                fmt_when(Some(b.started)),
                                if self.to_folder { format!("in {where_}") } else { where_ },
                                if self.keep_existing { ", keeping files that are already there" } else { ", replacing files that are already there" }
                            ),
                            ok: "Restore".into(),
                            danger: !self.keep_existing && !self.to_folder,
                            action: Action::Call {
                                cmd: "restore".into(),
                                data: json!({ "backupId": b.id, "targetFolder": target, "overwrite": !self.keep_existing, "items": items, "password": self.password() }),
                                done: "Restore started.".into(),
                            },
                            tick: None,
                        }));
                    }
                    if !self.selected.is_empty() && button(ui, Kind::Ghost, "Clear selection").clicked() {
                        self.selected.clear();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button(ui, Kind::Secondary, "Check this backup").clicked() {
                            env.call("op.start", json!({ "kind": "CheckZip", "backupId": b.id }), "Checking the backup.");
                        }
                        if button(ui, Kind::Ghost, "Show the file").clicked() {
                            crate::win::reveal(&b.output);
                        }
                    });
                });
            });
        });
    }

    fn image_panel(&mut self, ui: &mut Ui, env: &mut Env, b: &BackupRecord) {
        if self.layout_for != b.id && !self.layout.busy() {
            self.layout_for = b.id.clone();
            let id = b.id.clone();
            self.layout.start(env.shared, move |c| c.get("image.info", json!(id)));
            if self.disks.value.is_none() && !self.disks.busy() {
                self.disks.start(env.shared, |c| c.get("disks.list", Value::Null));
            }
        }
        let Some(layout) = self.layout.value.clone() else {
            section(ui, "Image");
            card().show(ui, |ui| {
                row(ui, None, if self.layout.busy() { "Reading the image…" } else { "Couldn't read the image" }, self.layout.error.as_deref().unwrap_or(""), |_| {});
            });
            return;
        };
        section(ui, &format!("Partitions in this image ({})", layout.source_name));
        let disks = self.disks.value.clone().unwrap_or_default();
        card().show(ui, |ui| {
            for (i, p) in layout.partitions.iter().enumerate() {
                if i > 0 {
                    row_line(ui);
                }
                let sub = format!("{} · {} used{}", fmt_bytes(p.length), fmt_bytes(p.used_bytes), if p.file_system.is_empty() { String::new() } else { format!(" · {}", p.file_system) });
                row(ui, Some((icon::DRIVE, ACCENT_TEXT())), &p.title(), &sub, |ui| {
                    if !p.file_system.is_empty() && button_ex(ui, Kind::Secondary, Some(icon::OPEN), "Open", !self.mount.busy()).clicked() {
                        let (id, idx) = (b.id.clone(), p.index);
                        self.mount.start(env.shared, move |c| c.get("image.mount", json!({ "backupId": id, "partitionIndex": idx })));
                    }
                });
            }
            row_line(ui);
            egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 10.0)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    if button(ui, Kind::Secondary, "Check the image").clicked() {
                        env.call("op.start", json!({ "kind": "CheckImage", "backupId": b.id }), "Checking the image.");
                    }
                    if button(ui, Kind::Secondary, "Close opened images").clicked() {
                        env.call("image.unmount", Value::Null, "Closed.");
                    }
                    if button(ui, Kind::Ghost, "Show the folder").clicked() {
                        crate::win::open(&b.output);
                    }
                });
            });
        });

        section(ui, "Restore a partition");
        card().show(ui, |ui| {
            let mut parts: Vec<(String, String)> = vec![(String::new(), "Choose the target partition".into())];
            for d in &disks {
                for p in &d.partitions {
                    parts.push((format!("{}|{}", d.id, p.offset), format!("{} · {} (Disk {})", p.title(), fmt_bytes(p.size), d.number)));
                }
            }
            for p in &layout.partitions {
                setting(ui, &format!("{} →", p.title()), "Everything on the target partition is replaced.", |ui| {
                    let ok = !self.target_part.is_empty();
                    if button_ex(ui, Kind::Danger, None, "Restore", ok).clicked() {
                        let target = disks.iter().flat_map(|d| d.partitions.iter().map(move |x| (d, x))).find(|(d, x)| format!("{}|{}", d.id, x.offset) == self.target_part).map(|(_, x)| x.to_ref());
                        if let Some(t) = target {
                            env.fx.push(Effect::Confirm(Confirm {
                                title: format!("Replace {}?", t.display),
                                text: format!("Everything on {} is replaced with {} from the image. This can't be undone.", t.display, p.title()),
                                ok: "Replace it".into(),
                                danger: true,
                                action: Action::Call {
                                    cmd: "op.start".into(),
                                    data: json!({ "kind": "RestorePartition", "backupId": b.id, "partitionIndex": p.index, "targetPartition": t }),
                                    done: "Restoring the partition.".into(),
                                },
                                tick: None,
                            }));
                        }
                    }
                    dropdown(ui, &format!("tp{}", p.index), &mut self.target_part, &parts, 300.0);
                });
                row_line(ui);
            }
            if layout.kind == "Disk" {
                let mut ds: Vec<(String, String)> = vec![(String::new(), "Choose the target disk".into())];
                ds.extend(disks.iter().map(|d| (d.id.clone(), format!("{} ({})", d.title(), fmt_bytes(d.size)))));
                setting(ui, "Whole disk →", &format!("Needs at least {}. Everything on the target disk is replaced.", fmt_bytes(layout.required_size())), |ui| {
                    let ok = !self.target_disk.is_empty();
                    if button_ex(ui, Kind::Danger, None, "Restore", ok).clicked() {
                        if let Some(d) = disks.iter().find(|d| d.id == self.target_disk) {
                            env.fx.push(Effect::Confirm(Confirm {
                                title: format!("Replace everything on Disk {}?", d.number),
                                text: format!("{} is wiped and replaced with the disk image. This can't be undone.", d.title()),
                                ok: "Replace the disk".into(),
                                danger: true,
                                action: Action::Call {
                                    cmd: "op.start".into(),
                                    data: json!({ "kind": "RestoreDisk", "backupId": b.id, "targetDiskId": d.id, "targetDisk": d.number, "keepDiskId": self.keep_ids }),
                                    done: "Restoring the disk.".into(),
                                },
                                tick: None,
                            }));
                        }
                    }
                    dropdown(ui, "tdisk", &mut self.target_disk, &ds, 300.0);
                });
                row_line(ui);
                setting(ui, "Keep the original disk IDs", "Needed to start Windows from the restored disk. Disconnect the original before starting.", |ui| {
                    switch(ui, &mut self.keep_ids);
                });
            }
        });
    }

    fn preview_dialog(&mut self, ctx: &egui::Context) {
        let Some(path) = self.preview_open.clone() else { return };
        let mut close = false;
        let name = path.rsplit('/').next().unwrap_or(&path).to_string();
        modal(ctx, "preview", &name, 760.0, |ui| {
            match (&self.preview.value, self.preview.busy(), &self.preview.error) {
                (_, true, _) => {
                    ui.label("Loading…");
                }
                (_, _, Some(e)) => {
                    banner(ui, icon::WARNING, BAD(), e);
                }
                (Some(p), _, _) => {
                    if let Some(t) = &self.preview_tex {
                        let size = t.size_vec2();
                        let scale = (720.0 / size.x).min(520.0 / size.y).min(1.0);
                        ui.add(egui::Image::new(t).fit_to_exact_size(size * scale));
                    } else if p.kind == "text" {
                        egui::ScrollArea::vertical().max_height(480.0).show(ui, |ui| {
                            ui.add(egui::Label::new(RichText::new(&p.data).monospace().size(12.0)).wrap());
                        });
                        if p.truncated {
                            faint(ui, "Only the start of the file is shown.");
                        }
                    } else {
                        muted(ui, &p.message);
                    }
                    faint(ui, &fmt_bytes(p.size));
                }
                _ => {}
            }
            ui.add_space(10.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, Kind::Secondary, "Close").clicked() {
                    close = true;
                }
            });
        });
        if close {
            self.preview_open = None;
            self.preview_tex = None;
        }
    }
}
