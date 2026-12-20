//! The Backup and Sync pages: every task with its last result, and buttons to run, edit or delete.

use egui::{RichText, Ui};
use serde_json::{json, Value};

use super::home::{last_run_text, running_card, task_sub};
use super::theme::*;
use super::{kind_glyph, Action, Confirm, Effect, Env};
use crate::model::*;

#[derive(Default)]
pub struct TasksPage;

impl TasksPage {
    pub fn show(&mut self, ui: &mut Ui, env: &mut Env, sync: bool) {
        let status = env.status();
        let jobs: Vec<BackupJob> = env.jobs().into_iter().filter(|j| j.kind.is_sync() == sync).collect();
        let history = env.history();
        if sync {
            heading(ui, "Sync", "Keep folders the same: copy changes across on a schedule, or within seconds with real-time sync.");
        } else {
            heading(ui, "Backup", "Your backup tasks. Each run saves a zip (or an image) you can restore from.");
        }
        if let Some(c) = status.as_ref().and_then(|s| s.current.clone()) {
            if jobs.iter().any(|j| j.id == c.job_id) {
                running_card(ui, env, &c);
                ui.add_space(12.0);
            }
        }
        if jobs.is_empty() {
            card().show(ui, |ui| {
                row(ui, Some((icon::ADD, ACCENT_TEXT())), if sync { "No syncs yet" } else { "No backups yet" }, "Use the button below to add one.", |_| {});
            });
            return;
        }
        let running = status.as_ref().and_then(|s| s.current.as_ref().map(|c| c.job_id.clone()));
        let groups: Vec<(&str, Vec<&BackupJob>)> = if sync {
            vec![("Syncs", jobs.iter().collect())]
        } else {
            vec![
                ("Files and folders", jobs.iter().filter(|j| matches!(j.kind, JobKind::Files | JobKind::GameSaves)).collect()),
                ("Email and settings", jobs.iter().filter(|j| matches!(j.kind, JobKind::Outlook | JobKind::Email | JobKind::Settings | JobKind::Drivers)).collect()),
                ("Disks and system", jobs.iter().filter(|j| matches!(j.kind, JobKind::Disk | JobKind::Partition | JobKind::SystemImage)).collect()),
            ]
        };
        for (title, list) in groups {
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
                    let is_running = running.as_deref() == Some(j.id.as_str());
                    let resp = row(ui, Some((kind_glyph(j.kind), if j.enabled { ACCENT_TEXT() } else { FAINT() })), &j.name, &task_sub(j), |ui| {
                        if icon_button(ui, icon::DELETE, "Delete this task").clicked() {
                            env.fx.push(Effect::Confirm(Confirm {
                                title: format!("Delete \"{}\"?", j.name),
                                text: "The task is removed. Its backups stay where they are unless you tick the box.".into(),
                                ok: "Delete".into(),
                                danger: true,
                                action: Action::DeleteJob { id: j.id.clone() },
                                tick: (!j.kind.is_sync()).then(|| ("Also delete the backups it made".to_string(), false)),
                            }));
                        }
                        if icon_button(ui, icon::EDIT, "Edit").clicked() {
                            env.fx.push(Effect::Edit((*j).clone(), false));
                        }
                        if j.kind != JobKind::SyncRealTime {
                            if button_ex(ui, Kind::Secondary, Some(icon::PLAY), if is_running { "Running" } else { "Run" }, !is_running).clicked() {
                                env.fx.push(Effect::Run(Action::Call { cmd: "run".into(), data: json!(j.id), done: format!("{} started.", j.name) }));
                            }
                        }
                        let mut on = j.enabled;
                        if switch(ui, &mut on).on_hover_text(if on { "On: runs on its schedule" } else { "Off: only runs when you start it" }).changed() {
                            let mut job = (*j).clone();
                            job.enabled = on;
                            env.call("jobs.save", serde_json::to_value(&job).unwrap_or(Value::Null), if on { "Turned on." } else { "Turned off." });
                        }
                        // A fixed-width column, so the task's name keeps the rest of the row.
                        ui.allocate_ui_with_layout(egui::vec2(120.0, 34.0), egui::Layout::top_down(egui::Align::Max), |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.label(RichText::new(&when).font(font(11.5)).color(st.map(status_color).unwrap_or(MUTED())));
                            if let Some(s) = st {
                                ui.label(RichText::new(s.label()).font(font(11.0)).color(FAINT()));
                            }
                        });
                    });
                    if resp.double_clicked() {
                        env.fx.push(Effect::Edit((*j).clone(), false));
                    }
                }
            });
        }
    }
}
