//! Clone (Windows, a disk or a partition) and the partition manager.

use egui::{Align, Layout, RichText, Ui};
use serde_json::{json, Value};

use super::state::Pending;
use super::theme::*;
use super::{modal, Action, Confirm, Effect, Env};
use crate::model::*;
use crate::util::*;

const MB: i64 = 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CloneKind {
    System,
    Disk,
    Partition,
}

/// The partition dialog that's open.
struct Dialog {
    action: PartitionAction,
    disk: DiskInfo,
    part: Option<PartitionInfo>,
    /// For Create: the free gap (offset, length).
    gap: (i64, i64),
    size_mb: i32,
    offset_mb: i32,
    fs: String,
    label: String,
    letter: String,
    style: String,
    limits: Pending<PartitionLimits>,
}

pub struct DisksPage {
    disks: Pending<Vec<DiskInfo>>,
    clone_kind: CloneKind,
    source: String,
    target: String,
    keep_ids: bool,
    dialog: Option<Dialog>,
    seen_finished: Option<String>,
}

impl Default for DisksPage {
    fn default() -> Self {
        DisksPage { disks: Pending::default(), clone_kind: CloneKind::System, source: String::new(), target: String::new(), keep_ids: false, dialog: None, seen_finished: None }
    }
}

fn gaps(d: &DiskInfo) -> Vec<(i64, i64)> {
    let mut parts: Vec<(i64, i64)> = d.partitions.iter().map(|p| (p.offset, p.size)).collect();
    parts.sort();
    let mut out = Vec::new();
    let mut pos = MB;
    for (o, s) in parts {
        if o - pos >= 16 * MB {
            out.push((pos, o - pos));
        }
        pos = pos.max(o + s);
    }
    let end = d.size - MB;
    if end - pos >= 16 * MB {
        out.push((pos, end - pos));
    }
    out
}

impl DisksPage {
    fn refresh(&mut self, env: &Env) {
        self.disks.start(env.shared, |c| c.get("disks.list", Value::Null));
    }

    fn load(&mut self, env: &Env) -> Option<Vec<DiskInfo>> {
        self.disks.poll();
        // Re-read after anything finishes (a clone or partition change alters the layout).
        let finished = env.status().and_then(|s| s.last_finished.map(|r| r.id)).unwrap_or_default();
        let changed = self.seen_finished.as_deref() != Some(finished.as_str());
        if !self.disks.busy() && ((self.disks.value.is_none() && self.disks.error.is_none()) || changed) {
            self.seen_finished = Some(finished);
            self.refresh(env);
        }
        self.disks.value.clone()
    }

    fn header(&mut self, ui: &mut Ui, env: &Env, title: &str, sub: &str) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| heading(ui, title, sub));
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                if button_ex(ui, Kind::Ghost, Some(icon::REFRESH), if self.disks.busy() { "Reading…" } else { "Refresh" }, !self.disks.busy()).clicked() {
                    self.refresh(env);
                }
            });
        });
    }

    // ------------------------------------------------------------------ clone

    pub fn show_clone(&mut self, ui: &mut Ui, env: &mut Env) {
        let disks = self.load(env);
        self.header(ui, env, "Clone", "Copy Windows, a whole disk or a partition onto another drive, ready to use.");
        let Some(disks) = disks else {
            card().show(ui, |ui| {
                row(ui, Some((icon::DRIVE, MUTED())), if self.disks.busy() { "Reading the disks…" } else { "Couldn't list the disks" }, self.disks.error.as_deref().unwrap_or(""), |_| {});
            });
            return;
        };

        ui.horizontal(|ui| {
            for (k, label) in [(CloneKind::System, "Windows to a new disk"), (CloneKind::Disk, "Disk to disk"), (CloneKind::Partition, "Partition to partition")] {
                if radio(ui, self.clone_kind == k, label).clicked() && self.clone_kind != k {
                    self.clone_kind = k;
                    self.source.clear();
                    self.target.clear();
                }
                ui.add_space(10.0);
            }
        });
        ui.add_space(4.0);

        let disk_opts = |filter: &dyn Fn(&DiskInfo) -> bool, first: &str| -> Vec<(String, String)> {
            let mut v = vec![(String::new(), first.to_string())];
            v.extend(disks.iter().filter(|d| filter(d)).map(|d| (d.id.clone(), format!("{} ({})", d.title(), fmt_bytes(d.size)))));
            v
        };
        let part_opts = |first: &str| -> Vec<(String, String)> {
            let mut v = vec![(String::new(), first.to_string())];
            for d in &disks {
                for p in &d.partitions {
                    v.push((format!("{}|{}", d.id, p.offset), format!("{} · {} (Disk {})", p.title(), fmt_bytes(p.size), d.number)));
                }
            }
            v
        };
        let find_part = |key: &str| disks.iter().flat_map(|d| d.partitions.iter()).find(|p| format!("{}|{}", p.disk_id, p.offset) == key).cloned();

        card().show(ui, |ui| match self.clone_kind {
            CloneKind::System => {
                let sys = disks.iter().find(|d| d.is_boot);
                row(ui, Some((icon::WINDOWS, ACCENT_TEXT())), "From the Windows disk", &sys.map(|d| format!("{} · {}", d.title(), d.details())).unwrap_or_else(|| "Couldn't find it".into()), |_| {});
                row_line(ui);
                let opts = disk_opts(&|d: &DiskInfo| !d.is_boot, "Choose the new disk");
                setting(ui, "To", "Everything on it is replaced. Start-up partitions are copied and the PC can start from it.", |ui| {
                    dropdown(ui, "ctarget", &mut self.target, &opts, 340.0);
                });
                if let (Some(s), Some(t)) = (sys, disks.iter().find(|d| d.id == self.target)) {
                    let used = s.used_end();
                    if t.size < used {
                        row_line(ui);
                        row(ui, Some((icon::INFO, MUTED())), "The new disk is smaller", "The Windows partition is shrunk to fit, as long as its files fit.", |_| {});
                    }
                }
            }
            CloneKind::Disk => {
                let opts = disk_opts(&|_| true, "Choose the disk to copy");
                setting(ui, "From", "", |ui| {
                    dropdown(ui, "csource", &mut self.source, &opts, 340.0);
                });
                row_line(ui);
                let src = self.source.clone();
                let opts = disk_opts(&|d: &DiskInfo| d.id != src && !d.is_boot, "Choose the target disk");
                setting(ui, "To", "Everything on it is replaced.", |ui| {
                    dropdown(ui, "ctarget", &mut self.target, &opts, 340.0);
                });
            }
            CloneKind::Partition => {
                let opts = part_opts("Choose the partition to copy");
                setting(ui, "From", "", |ui| {
                    dropdown(ui, "csource", &mut self.source, &opts, 340.0);
                });
                row_line(ui);
                let opts = part_opts("Choose the target partition");
                setting(ui, "To", "Must be at least as big as the used space of the source.", |ui| {
                    dropdown(ui, "ctarget", &mut self.target, &opts, 340.0);
                });
            }
        });

        section(ui, "Options");
        card().show(ui, |ui| {
            setting(ui, "Keep the disk IDs", "The copy can take over from the original. Unplug the original before starting from the copy.", |ui| {
                switch(ui, &mut self.keep_ids);
            });
        });

        ui.add_space(12.0);
        let ready = !self.target.is_empty() && (self.clone_kind == CloneKind::System || !self.source.is_empty()) && self.source != self.target;
        if button_ex(ui, Kind::Primary, Some(icon::CLONE), "Clone", ready).clicked() {
            let (title, data) = match self.clone_kind {
                CloneKind::System | CloneKind::Disk => {
                    let t = disks.iter().find(|d| d.id == self.target).cloned().unwrap_or_default();
                    let s = if self.clone_kind == CloneKind::System { disks.iter().find(|d| d.is_boot).cloned() } else { disks.iter().find(|d| d.id == self.source).cloned() };
                    let kind = if self.clone_kind == CloneKind::System { "SystemClone" } else { "DiskClone" };
                    (
                        t.title(),
                        json!({ "kind": kind, "sourceDiskId": s.as_ref().map(|d| d.id.clone()), "sourceDisk": s.map(|d| d.number).unwrap_or(-1), "targetDiskId": t.id, "targetDisk": t.number, "keepDiskId": self.keep_ids }),
                    )
                }
                CloneKind::Partition => {
                    let s = find_part(&self.source).map(|p| p.to_ref());
                    let t = find_part(&self.target);
                    (t.as_ref().map(|p| p.title()).unwrap_or_default(), json!({ "kind": "PartitionClone", "sourcePartition": s, "targetPartition": t.map(|p| p.to_ref()), "keepDiskId": self.keep_ids }))
                }
            };
            env.fx.push(Effect::Confirm(Confirm {
                title: format!("Replace everything on {title}?"),
                text: format!("{title} is overwritten with the copy. This can't be undone. You can carry on using the PC while it copies."),
                ok: "Clone".into(),
                danger: true,
                action: Action::Call { cmd: "op.start".into(), data, done: "Cloning started.".into() },
                tick: None,
            }));
        }
    }

    // ------------------------------------------------------------------ partitions

    pub fn show_partitions(&mut self, ui: &mut Ui, env: &mut Env) {
        let disks = self.load(env);
        self.header(ui, env, "Partitions", "See how each disk is laid out, and create, resize, format or remove partitions.");
        let Some(disks) = disks else {
            card().show(ui, |ui| {
                row(ui, Some((icon::DRIVE, MUTED())), if self.disks.busy() { "Reading the disks…" } else { "Couldn't list the disks" }, self.disks.error.as_deref().unwrap_or(""), |_| {});
            });
            return;
        };
        for d in &disks {
            section(ui, &d.title());
            card().show(ui, |ui| {
                egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 10.0)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(d.details()).font(font(12.5)).color(MUTED()));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if d.is_offline && button(ui, Kind::Secondary, "Bring online").clicked() {
                                self.quick(env, d, None, PartitionAction::OnlineDisk, "Bring the disk online");
                            }
                            if d.style.eq_ignore_ascii_case("RAW") || d.partitions.is_empty() {
                                if button(ui, Kind::Secondary, if d.style.eq_ignore_ascii_case("RAW") { "Set up the disk" } else { "Change GPT/MBR" }).clicked() {
                                    self.open(d, None, if d.style.eq_ignore_ascii_case("RAW") { PartitionAction::InitializeDisk } else { PartitionAction::ConvertDisk }, (0, 0));
                                }
                            }
                        });
                    });
                    ui.add_space(6.0);
                    layout_bar(ui, d);
                });
                for p in &d.partitions {
                    row_line(ui);
                    let mut flags = Vec::new();
                    if p.is_boot {
                        flags.push("Windows");
                    }
                    if p.is_system {
                        flags.push("Start-up");
                    }
                    let sub = format!("{}{}", p.details(), if flags.is_empty() { String::new() } else { format!(" · {}", flags.join(", ")) });
                    row(ui, Some((icon::DRIVE, if p.is_boot { ACCENT_TEXT() } else { MUTED() })), &p.title(), &sub, |ui| {
                        let menu = ui.menu_button(RichText::new("Change ▾").font(font(12.5)), |ui| {
                            ui.set_min_width(180.0);
                            let pick = |ui: &mut Ui, label: &str, a: PartitionAction| {
                                if ui.button(label).clicked() {
                                    ui.close_menu();
                                    Some(a)
                                } else {
                                    None
                                }
                            };
                            let mut chosen = None;
                            for (label, a) in [
                                ("Resize…", PartitionAction::Resize),
                                ("Move and resize…", PartitionAction::MoveResize),
                                ("Format…", PartitionAction::Format),
                                ("Change the letter…", PartitionAction::SetLetter),
                                ("Remove the letter", PartitionAction::RemoveLetter),
                                ("Rename…", PartitionAction::SetLabel),
                                ("Check for errors", PartitionAction::Check),
                                ("Repair", PartitionAction::Repair),
                                ("Delete…", PartitionAction::Delete),
                            ] {
                                if a == PartitionAction::RemoveLetter && p.letter.is_empty() {
                                    continue;
                                }
                                if let Some(a) = pick(ui, label, a) {
                                    chosen = Some(a);
                                }
                            }
                            chosen
                        });
                        if let Some(Some(a)) = menu.inner {
                            match a {
                                PartitionAction::RemoveLetter => self.quick(env, d, Some(p), a, &format!("Remove the letter from {}", p.title())),
                                PartitionAction::Check => self.quick(env, d, Some(p), a, &format!("Check {} for errors", p.title())),
                                PartitionAction::Repair => self.quick(env, d, Some(p), a, &format!("Repair {}", p.title())),
                                _ => self.open(d, Some(p), a, (0, 0)),
                            }
                        }
                        if !p.letter.is_empty() && icon_button(ui, icon::OPEN, "Open").clicked() {
                            crate::win::open(&format!("{}:\\", p.letter));
                        }
                    });
                }
                for (o, s) in gaps(d) {
                    row_line(ui);
                    row(ui, Some((icon::ADD, FAINT())), "Free space", &format!("{} not in use", fmt_bytes(s)), |ui| {
                        if button(ui, Kind::Secondary, "New partition…").clicked() {
                            self.open(d, None, PartitionAction::Create, (o, s));
                        }
                    });
                }
            });
        }
        self.dialog(ui.ctx(), env);
    }

    fn quick(&mut self, env: &mut Env, d: &DiskInfo, p: Option<&PartitionInfo>, action: PartitionAction, what: &str) {
        let req = PartitionActionRequest {
            action,
            disk_id: d.id.clone(),
            disk_number: d.number,
            offset: p.map(|p| p.offset).unwrap_or(0),
            size: p.map(|p| p.size).unwrap_or(0),
            description: what.to_string(),
            ..Default::default()
        };
        env.fx.push(Effect::Confirm(Confirm {
            title: format!("{what}?"),
            text: if action == PartitionAction::Repair { "Programs using the partition may be closed while it's repaired.".into() } else { "This runs now.".into() },
            ok: "Go".into(),
            danger: false,
            action: Action::Call { cmd: "op.start".into(), data: json!({ "kind": "ManagePartition", "manage": req }), done: format!("{what}: started.") },
            tick: None,
        }));
    }

    fn open(&mut self, d: &DiskInfo, p: Option<&PartitionInfo>, action: PartitionAction, gap: (i64, i64)) {
        let size_mb = match (action, p) {
            (PartitionAction::Create, _) => (gap.1 / MB) as i32,
            (_, Some(p)) => (p.size / MB) as i32,
            _ => 0,
        };
        self.dialog = Some(Dialog {
            action,
            disk: d.clone(),
            part: p.cloned(),
            gap,
            size_mb,
            offset_mb: p.map(|p| (p.offset / MB) as i32).unwrap_or((gap.0 / MB) as i32),
            fs: p.map(|p| p.file_system.clone()).filter(|f| !f.is_empty()).unwrap_or_else(|| "NTFS".into()),
            label: p.map(|p| p.label.clone()).unwrap_or_default(),
            letter: p.map(|p| p.letter.clone()).unwrap_or_default(),
            style: if d.style.eq_ignore_ascii_case("MBR") { "GPT".into() } else if d.style.eq_ignore_ascii_case("GPT") { "MBR".into() } else { "GPT".into() },
            limits: Pending::default(),
        });
    }

    fn dialog(&mut self, ctx: &egui::Context, env: &mut Env) {
        let Some(dl) = &mut self.dialog else { return };
        dl.limits.poll();
        if matches!(dl.action, PartitionAction::Resize | PartitionAction::MoveResize) && dl.limits.value.is_none() && !dl.limits.busy() && dl.limits.error.is_none() {
            if let Some(p) = &dl.part {
                let req = PartitionActionRequest { action: dl.action, disk_id: dl.disk.id.clone(), disk_number: dl.disk.number, offset: p.offset, size: p.size, ..Default::default() };
                dl.limits.start(env.shared, move |c| c.get("partition.limits", serde_json::to_value(req).unwrap_or(Value::Null)));
            }
        }
        let name = dl.part.as_ref().map(|p| p.title()).unwrap_or_else(|| dl.disk.title());
        let title = match dl.action {
            PartitionAction::Create => "New partition".to_string(),
            PartitionAction::Resize => format!("Resize {name}"),
            PartitionAction::MoveResize => format!("Move and resize {name}"),
            PartitionAction::Format => format!("Format {name}"),
            PartitionAction::SetLetter => format!("Letter for {name}"),
            PartitionAction::SetLabel => format!("Rename {name}"),
            PartitionAction::Delete => format!("Delete {name}?"),
            PartitionAction::InitializeDisk => format!("Set up {name}"),
            PartitionAction::ConvertDisk => format!("Change {name} to GPT or MBR"),
            _ => name.clone(),
        };
        let mut result = None;
        let fs_opts: Vec<(String, String)> = ["NTFS", "exFAT", "FAT32", "ReFS"].iter().map(|f| (f.to_string(), f.to_string())).collect();
        let letters: Vec<(String, String)> = std::iter::once((String::new(), "None".to_string())).chain(('D'..='Z').map(|c| (c.to_string(), format!("{c}:")))).collect();
        modal(ctx, "partdialog", &title, 480.0, |ui| {
            match dl.action {
                PartitionAction::Create => {
                    muted(ui, &format!("{} free on {}.", fmt_bytes(dl.gap.1), dl.disk.title()));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label("Size (MB)");
                        number_input(ui, &mut dl.size_mb, 16, (dl.gap.1 / MB) as i32, 110.0);
                    });
                    ui.horizontal(|ui| {
                        ui.label("File system");
                        dropdown(ui, "pfs", &mut dl.fs, &fs_opts, 120.0);
                        ui.label("Letter");
                        dropdown(ui, "plet", &mut dl.letter, &letters, 80.0);
                    });
                    ui.horizontal(|ui| {
                        ui.label("Name");
                        text_input(ui, &mut dl.label, "New Volume", 200.0);
                    });
                }
                PartitionAction::Resize | PartitionAction::MoveResize => match (&dl.limits.value, &dl.limits.error) {
                    (Some(l), _) => {
                        let (lo, hi) = ((l.min / MB) as i32 + 1, (l.max / MB) as i32);
                        muted(ui, &format!("Between {} and {}.", fmt_bytes(l.min), fmt_bytes(l.max)));
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.label("New size (MB)");
                            number_input(ui, &mut dl.size_mb, lo.min(hi), hi, 110.0);
                        });
                        if dl.action == PartitionAction::MoveResize {
                            ui.horizontal(|ui| {
                                ui.label("Start at (MB from the start of the disk)");
                                number_input(ui, &mut dl.offset_mb, 1, (dl.disk.size / MB) as i32, 110.0);
                            });
                            faint(ui, "Moving copies the whole partition and can take a long time. Back it up first.");
                        }
                    }
                    (_, Some(e)) => {
                        banner(ui, icon::WARNING, BAD(), e);
                    }
                    _ => {
                        muted(ui, "Working out how far it can grow or shrink…");
                    }
                },
                PartitionAction::Format => {
                    banner(ui, icon::WARNING, WARN(), "Everything on it is erased.");
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label("File system");
                        dropdown(ui, "pfs", &mut dl.fs, &fs_opts, 120.0);
                        ui.label("Name");
                        text_input(ui, &mut dl.label, "Name", 160.0);
                    });
                }
                PartitionAction::SetLetter => {
                    ui.horizontal(|ui| {
                        ui.label("Letter");
                        dropdown(ui, "plet", &mut dl.letter, &letters[1..], 80.0);
                    });
                }
                PartitionAction::SetLabel => {
                    text_input(ui, &mut dl.label, "Name", 260.0);
                }
                PartitionAction::Delete => {
                    banner(ui, icon::WARNING, BAD(), "Everything on it is lost. This can't be undone.");
                }
                PartitionAction::InitializeDisk | PartitionAction::ConvertDisk => {
                    if dl.action == PartitionAction::ConvertDisk {
                        muted(ui, "Only disks with no partitions can be converted.");
                    }
                    ui.horizontal(|ui| {
                        if radio(ui, dl.style == "GPT", "GPT (modern PCs)").clicked() {
                            dl.style = "GPT".into();
                        }
                        if radio(ui, dl.style == "MBR", "MBR (old PCs, up to 2 TB)").clicked() {
                            dl.style = "MBR".into();
                        }
                    });
                }
                _ => {}
            }
            ui.add_space(14.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let danger = matches!(dl.action, PartitionAction::Delete | PartitionAction::Format);
                let ok = match dl.action {
                    PartitionAction::Resize | PartitionAction::MoveResize => dl.limits.value.is_some(),
                    PartitionAction::SetLetter => !dl.letter.is_empty(),
                    _ => true,
                };
                if button_ex(ui, if danger { Kind::Danger } else { Kind::Primary }, None, if danger { "Yes, do it" } else { "OK" }, ok).clicked() {
                    result = Some(true);
                }
                if button(ui, Kind::Secondary, "Cancel").clicked() {
                    result = Some(false);
                }
            });
        });
        match result {
            Some(true) => {
                let p = dl.part.clone();
                let req = PartitionActionRequest {
                    action: dl.action,
                    disk_id: dl.disk.id.clone(),
                    disk_number: dl.disk.number,
                    offset: if dl.action == PartitionAction::Create { dl.gap.0 } else { p.as_ref().map(|p| p.offset).unwrap_or(0) },
                    size: if matches!(dl.action, PartitionAction::Create | PartitionAction::Resize | PartitionAction::MoveResize) { dl.size_mb as i64 * MB } else { p.as_ref().map(|p| p.size).unwrap_or(0) },
                    new_offset: dl.offset_mb as i64 * MB,
                    file_system: dl.fs.clone(),
                    label: dl.label.clone(),
                    letter: dl.letter.clone(),
                    style: dl.style.clone(),
                    description: title.trim_end_matches('?').to_string(),
                };
                env.call("op.start", json!({ "kind": "ManagePartition", "manage": req }), &format!("{}: started.", title.trim_end_matches('?')));
                self.dialog = None;
            }
            Some(false) => self.dialog = None,
            None => {}
        }
    }
}

/// A bar showing the disk's partitions to scale.
fn layout_bar(ui: &mut Ui, d: &DiskInfo) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 22.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, INPUT());
    if d.size <= 0 {
        return;
    }
    for p in &d.partitions {
        let x0 = rect.left() + width * (p.offset as f32 / d.size as f32);
        let w = (width * (p.size as f32 / d.size as f32)).max(3.0);
        let r = egui::Rect::from_min_size(egui::pos2(x0, rect.top()), egui::vec2(w, rect.height())).shrink2(egui::vec2(1.0, 0.0));
        let color = if p.is_boot {
            ACCENT()
        } else if p.is_system || p.is_hidden {
            BUTTON_LINE()
        } else {
            ACCENT_SOFT_LINE()
        };
        painter.rect_filled(r, 3.0, color);
        if p.free > 0 && p.size > 0 {
            let used = 1.0 - p.free as f32 / p.size as f32;
            let u = egui::Rect::from_min_size(r.left_bottom() - egui::vec2(0.0, 3.0), egui::vec2(r.width() * used, 3.0));
            painter.rect_filled(u, 0.0, TEXT_SOFT().gamma_multiply(0.5));
        }
        if r.width() > 40.0 {
            painter.text(r.center(), egui::Align2::CENTER_CENTER, p.title(), font(11.0), TEXT());
        }
    }
}
