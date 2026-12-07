//! History: every run, with filters, details and clean-up.

use egui::{Align, Layout, RichText, Ui};
use serde_json::json;

use super::state::Pending;
use super::theme::*;
use super::{kind_glyph, Action, Confirm, Effect, Env};
use crate::model::*;
use crate::util::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Backups,
    Problems,
    Other,
}

pub struct HistoryPage {
    filter: Filter,
    search: String,
    open: Option<String>,
    storage: Pending<Vec<StorageDrive>>,
    storage_version: u64,
    shown: usize,
}

impl Default for HistoryPage {
    fn default() -> Self {
        HistoryPage { filter: Filter::All, search: String::new(), open: None, storage: Pending::default(), storage_version: u64::MAX, shown: 60 }
    }
}

impl HistoryPage {
    pub fn show(&mut self, ui: &mut Ui, env: &mut Env) {
        self.storage.poll();
        let version = env.shared.data_version.load(std::sync::atomic::Ordering::SeqCst);
        if version != self.storage_version && !self.storage.busy() {
            self.storage_version = version;
            self.storage.start(env.shared, |c| c.get("storage.summary", serde_json::Value::Null));
        }

        heading(ui, "History", "Every backup, sync, restore and tool run, newest first.");

        // Space used per drive.
        if let Some(drives) = self.storage.value.clone() {
            if !drives.is_empty() {
                section(ui, "Space used by backups");
                card().show(ui, |ui| {
                    for (i, d) in drives.iter().enumerate() {
                        if i > 0 {
                            row_line(ui);
                        }
                        let used: i64 = d.jobs.iter().map(|j| j.bytes).sum();
                        let title = if d.label.is_empty() { d.root.clone() } else { format!("{} {}", d.root, d.label) };
                        egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 10.0)).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(icon::DRIVE.to_string()).font(icon_font(16.0)).color(ACCENT_TEXT));
                                ui.label(RichText::new(&title).font(bold(14.0)).color(TEXT));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if d.total > 0 {
                                        ui.label(RichText::new(format!("{} backups · {} free of {}", fmt_bytes(used), fmt_bytes(d.free), fmt_bytes(d.total))).font(font(12.0)).color(MUTED));
                                    } else {
                                        ui.label(RichText::new(format!("{} backups", fmt_bytes(used))).font(font(12.0)).color(MUTED));
                                    }
                                });
                            });
                            if d.total > 0 {
                                ui.add_space(6.0);
                                progress_bar(ui, ((d.total - d.free) as f32 / d.total as f32).clamp(0.0, 1.0), 6.0);
                            }
                            ui.add_space(4.0);
                            for j in &d.jobs {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(&j.job_name).font(font(12.5)).color(TEXT_SOFT));
                                    ui.label(RichText::new(format!("{} backup(s), {}", j.count, fmt_bytes(j.bytes))).font(font(12.0)).color(FAINT));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if !j.folder.is_empty() && ui.link(RichText::new("Open").font(font(12.0))).clicked() {
                                            crate::win::open(&j.folder);
                                        }
                                    });
                                });
                            }
                        });
                    }
                });
            }
        }

        // Filters.
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            for (f, label) in [(Filter::All, "All"), (Filter::Backups, "Backups"), (Filter::Problems, "Problems"), (Filter::Other, "Restores and tools")] {
                if radio(ui, self.filter == f, label).clicked() {
                    self.filter = f;
                    self.shown = 60;
                }
                ui.add_space(8.0);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                text_input(ui, &mut self.search, "Search", 200.0);
            });
        });

        let term = self.search.trim().to_lowercase();
        let list: Vec<BackupRecord> = env
            .history()
            .into_iter()
            .filter(|r| match self.filter {
                Filter::All => true,
                Filter::Backups => matches!(r.kind, RunKind::Backup | RunKind::Sync),
                Filter::Problems => matches!(r.status, RunStatus::Failed | RunStatus::CompletedWithWarnings | RunStatus::Partial),
                Filter::Other => !matches!(r.kind, RunKind::Backup | RunKind::Sync),
            })
            .filter(|r| term.is_empty() || r.display_name().to_lowercase().contains(&term) || r.message.to_lowercase().contains(&term) || r.output.to_lowercase().contains(&term))
            .collect();

        section(ui, &format!("{} run(s)", group(list.len() as i64)));
        card().show(ui, |ui| {
            if list.is_empty() {
                row(ui, Some((icon::INFO, MUTED)), "Nothing here yet", "", |_| {});
            }
            for (i, r) in list.iter().take(self.shown).enumerate() {
                if i > 0 {
                    row_line(ui);
                }
                let open = self.open.as_deref() == Some(r.id.as_str());
                let glyph = match r.kind {
                    RunKind::Backup | RunKind::Sync => kind_glyph(r.job_kind),
                    RunKind::Restore => icon::RESTORE,
                    RunKind::Clone => icon::CLONE,
                    RunKind::Wipe => icon::SHREDDER,
                    RunKind::Verify => icon::CHECK,
                    RunKind::Manage => icon::DRIVE,
                    RunKind::Clean => icon::BROOM,
                };
                let mut sub = fmt_when(Some(r.started));
                if let Some(d) = r.duration_secs() {
                    sub.push_str(&format!(" · took {}", fmt_duration(d)));
                }
                if r.output_bytes > 0 {
                    sub.push_str(&format!(" · {}", fmt_bytes(r.output_bytes)));
                }
                if r.removed {
                    sub.push_str(" · deleted");
                }
                let resp = row(ui, Some((glyph, status_color(r.status))), r.display_name(), &sub, |ui| {
                    badge(ui, r.status.label(), status_color(r.status));
                    if !r.backup_type.is_empty() {
                        badge(ui, &r.backup_type, MUTED);
                    }
                    if r.encrypted {
                        ui.label(RichText::new(icon::LOCK.to_string()).font(icon_font(13.0)).color(MUTED)).on_hover_text("Encrypted");
                    }
                });
                if resp.interact(egui::Sense::click()).clicked() {
                    self.open = if open { None } else { Some(r.id.clone()) };
                }
                if open {
                    egui::Frame::none().fill(SELECTED).inner_margin(egui::Margin { left: 50.0, right: 16.0, top: 8.0, bottom: 12.0 }).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if !r.message.is_empty() {
                            ui.add(egui::Label::new(RichText::new(&r.message).font(font(13.0)).color(TEXT_SOFT)).wrap());
                            ui.add_space(4.0);
                        }
                        let mut facts = vec![format!("{}: {}", r.kind.noun(), if r.manual { "started by hand" } else { "scheduled" })];
                        if r.file_count > 0 {
                            facts.push(format!("{} file(s)", group(r.file_count)));
                        }
                        if r.source_bytes > 0 {
                            facts.push(format!("{} read", fmt_bytes(r.source_bytes)));
                        }
                        if r.warnings > 0 {
                            facts.push(format!("{} warning(s)", r.warnings));
                        }
                        faint(ui, &facts.join(" · "));
                        if !r.source.is_empty() {
                            faint(ui, &format!("From {}", r.source));
                        }
                        if !r.output.is_empty() {
                            faint(ui, &format!("Saved to {}", r.output));
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if r.is_restorable() && button_ex(ui, Kind::Secondary, Some(icon::RESTORE), "Restore", true).clicked() {
                                env.fx.push(Effect::Goto(super::Page::Restore));
                            }
                            if !r.output.is_empty() && !r.removed && button(ui, Kind::Secondary, "Show the file").clicked() {
                                crate::win::reveal(&r.output);
                            }
                            if button(ui, Kind::Ghost, "View the log").clicked() {
                                crate::win::open(&crate::log::file_for(r.started.date_naive()).to_string_lossy());
                            }
                            let can_delete_file = r.kind == RunKind::Backup && !r.output.is_empty() && !r.removed;
                            if button_ex(ui, Kind::Danger, Some(icon::DELETE), "Remove", r.status != RunStatus::Running).clicked() {
                                env.fx.push(Effect::Confirm(Confirm {
                                    title: "Remove from history?".into(),
                                    text: if can_delete_file {
                                        "The entry is removed from the list. Tick the box to delete the backup itself too. A backup that later incremental backups still need can't be deleted.".into()
                                    } else {
                                        "The entry is removed from the list.".into()
                                    },
                                    ok: "Remove".into(),
                                    danger: true,
                                    action: Action::Call { cmd: "history.delete".into(), data: json!({ "id": r.id, "deleteFile": "$tick" }), done: "Removed.".into() },
                                    tick: can_delete_file.then(|| ("Also delete the backup file".to_string(), false)),
                                }));
                                self.open = None;
                            }
                        });
                    });
                }
            }
            if list.len() > self.shown {
                row_line(ui);
                egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 10.0)).show(ui, |ui| {
                    if button(ui, Kind::Ghost, &format!("Show more ({} left)", list.len() - self.shown)).clicked() {
                        self.shown += 100;
                    }
                });
            }
        });
    }
}
