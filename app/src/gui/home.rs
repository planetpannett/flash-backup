//! Home: what's running, every task at a glance, and what runs next.

use egui::{Align, Layout, RichText, Ui};
use serde_json::{json, Value};

use super::theme::*;
use super::{kind_glyph, Action, Effect, Env, Page};
use crate::model::*;
use crate::util::*;

#[derive(Default)]
pub struct HomePage;

/// The card for the running task (also used on the Backup and Sync pages).
pub fn running_card(ui: &mut Ui, env: &mut Env, c: &ProgressInfo) {
    card().show(ui, |ui| {
        egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 14.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(kind_glyph(c.job_kind).to_string()).font(icon_font(22.0)).color(ACCENT_TEXT()));
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new(format!("{} {}", c.kind.verb(), c.job_name)).font(bold(15.0)).color(TEXT()));
                    let mut sub = if c.paused { "Paused".to_string() } else { c.phase.clone() };
                    if c.percent >= 0.0 {
                        sub.push_str(&format!(" · {:.0}%", c.percent));
                    }
                    if c.files_total > 0 {
                        sub.push_str(&format!(" · {} of {} files", group(c.files_done), group(c.files_total)));
                    } else if c.bytes_total > 0 {
                        sub.push_str(&format!(" · {} of {}", fmt_bytes(c.bytes_done), fmt_bytes(c.bytes_total)));
                    }
                    if c.bytes_per_second > 0.0 && !c.paused {
                        sub.push_str(&format!(" · {}", fmt_rate(c.bytes_per_second)));
                        if c.bytes_total > c.bytes_done {
                            let left = ((c.bytes_total - c.bytes_done) as f64 / c.bytes_per_second) as i64;
                            sub.push_str(&format!(" · about {} left", fmt_duration(left)));
                        }
                    }
                    if c.warnings > 0 {
                        sub.push_str(&format!(" · {} warning(s)", c.warnings));
                    }
                    ui.label(RichText::new(sub).font(font(12.5)).color(MUTED()));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button_ex(ui, Kind::Secondary, Some(icon::STOP), "Cancel", !c.cancel_requested).clicked() {
                        env.call("cancel", Value::Null, "Cancelling.");
                    }
                    if c.can_pause {
                        if c.kind == RunKind::Backup && c.job_kind.can_be_incremental() {
                            if button_ex(ui, Kind::Secondary, None, "Finish later", true)
                                .on_hover_text("Saves what's done now and carries on the next time it runs (or when Flash Backup next starts).")
                                .clicked()
                            {
                                env.call("stopLater", Value::Null, "Saving what's done; it carries on next time.");
                            }
                        }
                        let (g, t, cmd) = if c.paused { (icon::PLAY, "Resume", "resume") } else { (icon::PAUSE, "Pause", "pause") };
                        if button_ex(ui, Kind::Secondary, Some(g), t, true).clicked() {
                            env.call(cmd, Value::Null, "");
                        }
                    }
                });
            });
            ui.add_space(10.0);
            progress_bar(ui, if c.percent >= 0.0 { c.percent as f32 / 100.0 } else { -1.0 }, 6.0);
            if !c.current_item.is_empty() {
                ui.add_space(6.0);
                ui.add(egui::Label::new(RichText::new(&c.current_item).font(font(11.5)).color(FAINT())).truncate());
            }
        });
    });
}

/// A short "last run" text for a task.
pub fn last_run_text(history: &[BackupRecord], job: &BackupJob) -> (String, Option<RunStatus>) {
    match history.iter().find(|r| r.job_id == job.id && matches!(r.kind, RunKind::Backup | RunKind::Sync) && r.status != RunStatus::Running) {
        Some(r) => (fmt_when(Some(r.started)), Some(r.status)),
        None => ("Not run yet".into(), None),
    }
}

pub fn task_sub(job: &BackupJob) -> String {
    let dest = match job.kind {
        JobKind::Email => format!("{} → {}", job.imap_user, job.destination),
        JobKind::SystemImage => format!("Windows → {}", job.destination),
        JobKind::Disk => format!("{} → {}", if job.disk_name.is_empty() { format!("Disk {}", job.disk_number) } else { job.disk_name.clone() }, job.destination),
        JobKind::Partition => format!("{} → {}", job.partition.as_ref().map(|p| p.display.clone()).unwrap_or_default(), job.destination),
        JobKind::GameSaves => format!("Game saves → {}", job.destination),
        JobKind::Drivers => format!("Drivers → {}", job.destination),
        JobKind::Settings => format!("Wi-Fi and bookmarks → {}", job.destination),
        _ => {
            let src = match job.sources.len() {
                0 => String::new(),
                1 => job.sources[0].clone(),
                n => format!("{} and {} more", job.sources[0], n - 1),
            };
            format!("{src} → {}", job.destination)
        }
    };
    let mut extra = vec![job.schedule_text()];
    if job.incremental {
        extra.push("incremental".into());
    }
    if job.encrypt {
        extra.push("encrypted".into());
    }
    if job.limit_versions {
        extra.push(if job.smart_retention { "smart clean-up".into() } else { format!("keeps {}", job.keep_count) });
    }
    format!("{dest} · {}", extra.join(" · "))
}

impl HomePage {
    pub fn show(&mut self, ui: &mut Ui, env: &mut Env) {
        let status = env.status();
        let jobs = env.jobs();
        let history = env.history();
        let last = status.as_ref().and_then(|s| s.last_finished.clone()).or_else(|| history.iter().find(|r| r.status != RunStatus::Running).cloned());
        let failing: Vec<&BackupJob> =
            jobs.iter().filter(|j| j.enabled && matches!(last_run_text(&history, j).1, Some(RunStatus::Failed))).collect();
        let sub = match &last {
            Some(r) => format!("Everything Flash Backup does on this PC. Last run {}: {}.", fmt_when(Some(r.started)).to_lowercase(), r.status.label().to_lowercase()),
            None => "Everything Flash Backup does on this PC.".into(),
        };
        heading(ui, "Home", &sub);

        if let Some(c) = status.as_ref().and_then(|s| s.current.clone()) {
            running_card(ui, env, &c);
            ui.add_space(12.0);
        } else if !jobs.is_empty() {
            let (g, col, title, text) = if failing.is_empty() {
                (icon::SHIELD, OK(), "All backups up to date".to_string(), "Nothing needs your attention.".to_string())
            } else {
                (icon::WARNING, BAD(), format!("{} task(s) need attention", failing.len()), failing.iter().map(|j| j.name.as_str()).collect::<Vec<_>>().join(", "))
            };
            card().show(ui, |ui| {
                row(ui, Some((g, col)), &title, &text, |ui| {
                    if !failing.is_empty() && button(ui, Kind::Secondary, "See history").clicked() {
                        env.fx.push(Effect::Goto(Page::History));
                    }
                });
            });
            ui.add_space(12.0);
        }
        if let Some(st) = &status {
            if !st.resume_pending.is_empty() && st.current.is_none() {
                let names: Vec<String> = st.resume_pending.iter().filter_map(|id| jobs.iter().find(|j| &j.id == id)).map(|j| j.name.clone()).collect();
                if !names.is_empty() {
                    banner(ui, icon::INFO, ACCENT_TEXT(), &format!("{} stopped part-way and will carry on the next time it runs.", names.join(", ")));
                    ui.add_space(10.0);
                }
            }
        }

        if jobs.is_empty() {
            card().show(ui, |ui| {
                egui::Frame::none().inner_margin(egui::Margin::same(26.0)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new(icon::SHIELD.to_string()).font(icon_font(34.0)).color(ACCENT_TEXT()));
                        ui.add_space(6.0);
                        ui.label(RichText::new("Set up your first backup").font(bold(17.0)).color(TEXT()));
                        ui.label(RichText::new("Pick what to protect and where to keep it. It takes a minute.").font(font(13.0)).color(MUTED()));
                        ui.add_space(10.0);
                        if button_ex(ui, Kind::Primary, Some(icon::ADD), "Add task", true).clicked() {
                            env.fx.push(Effect::NewTask(JobKind::ALL.to_vec()));
                        }
                    });
                });
            });
            return;
        }

        let running_id = status.as_ref().and_then(|s| s.current.as_ref().map(|c| c.job_id.clone()));
        for (title, sync) in [("Backups", false), ("Syncs", true)] {
            let list: Vec<&BackupJob> = jobs.iter().filter(|j| j.kind.is_sync() == sync).collect();
            if list.is_empty() {
                continue;
            }
            section(ui, title);
            card().show(ui, |ui| {
                for (i, j) in list.iter().enumerate() {
                    if i > 0 {
                        row_line(ui);
                    }
                    let (when, st) = last_run_text(&history, j);
                    let col = if !j.enabled { FAINT() } else { ACCENT_TEXT() };
                    let resp = row(ui, Some((kind_glyph(j.kind), col)), &j.name, &task_sub(j), |ui| {
                        if j.kind == JobKind::SyncRealTime {
                            let mut on = j.enabled;
                            if switch(ui, &mut on).changed() {
                                let mut job = (*j).clone();
                                job.enabled = on;
                                env.call("jobs.save", serde_json::to_value(&job).unwrap_or(Value::Null), if on { "Real-time sync is on." } else { "Real-time sync is paused." });
                            }
                            let watching = status.as_ref().and_then(|s| s.real_time.iter().find(|r| r.job_id == j.id).cloned());
                            let text = match watching {
                                Some(w) if w.watching => format!("Watching · {} copied", group(w.files_copied)),
                                _ => "Paused".into(),
                            };
                            ui.label(RichText::new(text).font(font(11.5)).color(MUTED()));
                        } else {
                            let running = running_id.as_deref() == Some(j.id.as_str());
                            if button_ex(ui, Kind::Secondary, Some(icon::PLAY), if running { "Running" } else { "Run" }, !running && j.enabled).clicked() {
                                env.fx.push(Effect::Run(Action::Call { cmd: "run".into(), data: json!(j.id), done: format!("{} started.", j.name) }));
                            }
                            ui.label(RichText::new(&when).font(font(11.5)).color(st.map(status_color).unwrap_or(MUTED())));
                        }
                    });
                    if resp.double_clicked() {
                        env.fx.push(Effect::Edit((*j).clone(), false));
                    }
                }
            });
        }

        if let Some(st) = &status {
            if !st.next_runs.is_empty() {
                section(ui, "Coming up");
                card().show(ui, |ui| {
                    for (i, n) in st.next_runs.iter().take(5).enumerate() {
                        if i > 0 {
                            row_line(ui);
                        }
                        row(ui, Some((icon::CLOCK, MUTED())), &n.job_name, "", |ui| {
                            ui.label(RichText::new(fmt_when(n.when)).font(font(12.5)).color(TEXT_SOFT()));
                        });
                    }
                });
            }
        }
    }
}
