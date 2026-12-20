//! Settings: background service, start-up, window, updates, speed, phone status page,
//! notifications and logs.

use egui::{RichText, Ui};
use serde_json::Value;

use super::state::Pending;
use super::theme;
use super::theme::*;
use super::{Action, Confirm, Effect, Env};
use crate::model::*;
use crate::util::*;

#[derive(Default)]
struct Secrets {
    smtp: String,
    ha: String,
    ntfy: String,
    discord: String,
    telegram: String,
}

#[derive(Default)]
pub struct SettingsPage {
    app: Option<AppSettings>,
    dirty: bool,
    save: Pending<Value>,
    startup: Option<bool>,
    startup_task: Pending<bool>,
    notify: Pending<NotificationSettings>,
    notify_edit: Option<NotificationSettings>,
    secrets: Secrets,
    notify_save: Pending<Value>,
    notify_test: Pending<Value>,
    check: Pending<UpdateState>,
    service_state: Pending<Option<String>>,
}

impl SettingsPage {
    pub fn show(&mut self, ui: &mut Ui, env: &mut Env) {
        if self.app.is_none() {
            self.app = Some(env.shared.settings.lock().unwrap().clone());
        }
        if self.save.poll() {
            if let Some(e) = &self.save.error {
                env.notice(e.clone(), false);
            }
        }
        if self.dirty && !self.save.busy() {
            self.dirty = false;
            let s = self.app.clone().unwrap_or_default();
            *env.shared.settings.lock().unwrap() = s.clone();
            self.save.start(env.shared, move |c| c.call("settings.set", serde_json::to_value(&s).unwrap_or(Value::Null)));
        }
        if self.startup.is_none() && !self.startup_task.busy() {
            self.startup_task.start(env.shared, |_| Ok(crate::system::startup_enabled()));
        }
        if self.startup_task.poll() {
            match (&self.startup_task.value, &self.startup_task.error) {
                (Some(v), _) => self.startup = Some(*v),
                (_, Some(e)) => env.notice(e.clone(), false),
                _ => {}
            }
        }
        if self.service_state.value.is_none() && !self.service_state.busy() {
            self.service_state.start(env.shared, |_| Ok(crate::system::service_state()));
        }
        self.service_state.poll();
        if self.notify.value.is_none() && !self.notify.busy() && self.notify.error.is_none() {
            self.notify.start(env.shared, |c| c.get("notify.get", Value::Null));
        }
        if self.notify.poll() {
            self.notify_edit = self.notify.value.clone();
        }
        if self.notify_save.poll() {
            match &self.notify_save.error {
                Some(e) => env.notice(e.clone(), false),
                None => {
                    env.notice("Notification settings saved.", true);
                    self.secrets = Secrets::default();
                    self.notify = Pending::default();
                }
            }
        }
        if self.notify_test.poll() {
            match (&self.notify_test.value, &self.notify_test.error) {
                (Some(v), _) => env.notice(v.as_str().unwrap_or("Sent.").to_string(), true),
                (_, Some(e)) => env.notice(e.clone(), false),
                _ => {}
            }
        }
        if self.check.poll() {
            match (&self.check.value, &self.check.error) {
                (Some(u), _) if u.available.is_some() => env.notice(format!("Version {} is available.", u.available.clone().unwrap_or_default()), true),
                (Some(u), _) if u.last_error.is_some() => env.notice(u.last_error.clone().unwrap_or_default(), false),
                (Some(_), _) => env.notice("You have the newest version.", true),
                (_, Some(e)) => env.notice(e.clone(), false),
                _ => {}
            }
        }

        heading(ui, "Settings", "");
        self.service(ui, env);
        self.window(ui, env);
        self.updates(ui, env);
        self.speed(ui);
        self.status_page(ui, env);
        self.notifications(ui, env);
        self.logs(ui, env);
    }

    fn changed(&mut self) {
        self.dirty = true;
    }

    fn service(&mut self, ui: &mut Ui, env: &mut Env) {
        section(ui, "Background service");
        let installed = env.shared.service_installed.load(std::sync::atomic::Ordering::SeqCst);
        let state = self.service_state.value.clone().flatten();
        card().show(ui, |ui| {
            let (title, sub, color) = if installed {
                ("Installed", format!("Tasks run even when nobody is signed in{}.", state.as_deref().map(|s| format!(" · {s}")).unwrap_or_default()), OK())
            } else {
                ("Not installed", "Tasks only run while this app is open (it can stay in the tray).".to_string(), WARN())
            };
            row(ui, Some((icon::SHIELD, color)), title, &sub, |ui| {
                if installed {
                    if button(ui, Kind::Secondary, "Remove").clicked() {
                        env.fx.push(Effect::Confirm(Confirm {
                            title: "Remove the background service?".into(),
                            text: "Tasks then only run while Flash Backup is open. \"When Windows shuts down\" tasks stop working.".into(),
                            ok: "Remove".into(),
                            danger: true,
                            action: Action::UninstallService,
                            tick: None,
                        }));
                        self.service_state = Pending::default();
                    }
                } else if button(ui, Kind::Primary, "Install").clicked() {
                    env.fx.push(Effect::Run(Action::InstallService));
                    self.service_state = Pending::default();
                }
            });
            row_line(ui);
            let mut on = self.startup.unwrap_or(false);
            setting(ui, "Start with Windows", "Opens in the tray when you sign in.", |ui| {
                if switch(ui, &mut on).changed() && !self.startup_task.busy() {
                    self.startup = None;
                    self.startup_task.start(env.shared, move |_| {
                        crate::system::set_startup(on)?;
                        Ok(on)
                    });
                }
            });
        });
    }

    fn window(&mut self, ui: &mut Ui, _env: &mut Env) {
        section(ui, "Window");
        let mut changed = false;
        card().show(ui, |ui| {
            let s = self.app.as_mut().unwrap();
            let before = s.theme;
            setting(ui, "Appearance", "Auto follows Windows' light or dark setting.", |ui| {
                changed |= segmented(ui, &mut s.theme, &[(ThemeMode::Auto, "Auto"), (ThemeMode::Light, "Light"), (ThemeMode::Dark, "Dark")]);
            });
            if s.theme != before {
                theme::apply_appearance(ui.ctx(), s.theme);
            }
            row_line(ui);
            setting(ui, "Keep running in the tray", "Closing the window hides it to the tray instead of exiting.", |ui| {
                changed |= switch(ui, &mut s.minimize_to_tray).changed();
            });
            row_line(ui);
            setting(ui, "Show a pop-up while tasks run", "A small window above the tray with progress and the result.", |ui| {
                changed |= switch(ui, &mut s.show_progress_popup).changed();
            });
        });
        if changed {
            self.changed();
        }
    }

    fn updates(&mut self, ui: &mut Ui, env: &mut Env) {
        section(ui, "Updates");
        let st = env.status();
        let up = st.as_ref().map(|s| s.update.clone()).unwrap_or_default();
        let version = st.as_ref().map(|s| s.version.clone()).filter(|v| !v.is_empty()).unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
        let mut changed = false;
        card().show(ui, |ui| {
            let (title, sub, glyph, color) = match (&up.available, &up.ready_file) {
                (Some(v), Some(_)) => (format!("Version {v} is ready to install"), format!("You have {version}. {}", if up.release_date.is_empty() { String::new() } else { format!("Released {}.", up.release_date) }), icon::DOWNLOAD, ACCENT_TEXT()),
                (Some(v), None) => (format!("Version {v} is available"), if up.downloading { "Downloading…".to_string() } else { format!("You have {version}.") }, icon::DOWNLOAD, ACCENT_TEXT()),
                _ => (
                    format!("Flash Backup {version}"),
                    match (&up.last_error, up.last_checked) {
                        (Some(e), _) => format!("Couldn't check: {e}"),
                        (None, Some(t)) => format!("Up to date · checked {}", fmt_when(Some(t))),
                        _ => "Not checked yet".into(),
                    },
                    icon::DONE,
                    OK(),
                ),
            };
            row(ui, Some((glyph, color)), &title, &sub, |ui| {
                if up.ready_file.is_some() {
                    if button_ex(ui, Kind::Primary, None, if up.installing { "Installing…" } else { "Install now" }, !up.installing).clicked() {
                        env.fx.push(Effect::Confirm(Confirm {
                            title: format!("Install version {}?", up.available.clone().unwrap_or_default()),
                            text: "Flash Backup closes, updates and opens again by itself. Your tasks and backups are kept.".into(),
                            ok: "Install".into(),
                            danger: false,
                            action: Action::InstallUpdate,
                            tick: None,
                        }));
                    }
                } else if up.available.is_some() && !up.downloading && button(ui, Kind::Secondary, "Open the release page").clicked() {
                    crate::win::open(&format!("https://github.com/{GITHUB_REPO}/releases/latest"));
                }
                if button_ex(ui, Kind::Secondary, Some(icon::REFRESH), if self.check.busy() { "Checking…" } else { "Check now" }, !self.check.busy()).clicked() {
                    self.check.start(env.shared, |c| c.get("update.check", Value::Null));
                }
            });
            if up.available.is_some() && !up.release_notes.trim().is_empty() {
                row_line(ui);
                egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 10.0)).show(ui, |ui| {
                    ui.label(RichText::new("What's new").font(bold(13.0)).color(TEXT()));
                    egui::ScrollArea::vertical().id_salt("notes").max_height(140.0).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(up.release_notes.trim()).font(font(12.5)).color(TEXT_SOFT())).wrap());
                    });
                });
            }
            let s = self.app.as_mut().unwrap();
            row_line(ui);
            setting(ui, "Check for updates", "Looks at GitHub every few hours. You're only told when there's a newer version.", |ui| {
                changed |= switch(ui, &mut s.check_updates).changed();
            });
            if s.check_updates {
                row_line(ui);
                setting(ui, "Download them in the background", "So installing takes seconds. Nothing is installed without you saying so.", |ui| {
                    changed |= switch(ui, &mut s.download_updates).changed();
                });
                row_line(ui);
                setting(ui, "Install when the PC is idle", "Installs a downloaded update by itself when nothing is running and nobody is using the PC.", |ui| {
                    changed |= switch(ui, &mut s.install_when_idle).changed();
                });
            }
        });
        if changed {
            self.changed();
        }
    }

    fn speed(&mut self, ui: &mut Ui) {
        section(ui, "Speed");
        let mut changed = false;
        card().show(ui, |ui| {
            let s = self.app.as_mut().unwrap();
            setting(ui, "Go easy on the PC", "Higher keeps the PC more responsive while backups run. Backups slow down further while a game is full-screen.", |ui| {
                ui.label(RichText::new(match s.throttle {
                    0 => "Full speed".to_string(),
                    100 => "Gentlest".to_string(),
                    t => format!("{t}%"),
                }).font(font(12.5)).color(MUTED()));
                changed |= ui.add(egui::Slider::new(&mut s.throttle, 0..=100).show_value(false)).changed();
            });
            row_line(ui);
            setting(ui, "Read speed limit", "MB per second. 0 = no limit.", |ui| {
                ui.label("MB/s");
                changed |= number_input(ui, &mut s.max_mb_per_sec, 0, 100_000, 90.0).changed();
            });
            row_line(ui);
            let opts: Vec<(i32, String)> = std::iter::once((0, "Automatic".to_string())).chain([1, 2, 4, 6, 8, 12, 16].into_iter().map(|n| (n, n.to_string()))).collect();
            setting(ui, "Compression threads", "How many processor cores compress at once.", |ui| {
                changed |= dropdown(ui, "threads", &mut s.threads, &opts, 130.0).changed();
            });
        });
        if changed {
            self.changed();
        }
    }

    fn status_page(&mut self, ui: &mut Ui, env: &mut Env) {
        section(ui, "Phone status page");
        let url = env.status().and_then(|s| s.status_page_url);
        let mut changed = false;
        card().show(ui, |ui| {
            let s = self.app.as_mut().unwrap();
            setting(ui, "Show the status on the home network", "A small page you can open on your phone: what's running, the last results and what's next. Read-only.", |ui| {
                changed |= switch(ui, &mut s.status_page).changed();
            });
            if s.status_page {
                row_line(ui);
                setting(ui, "Port", "", |ui| {
                    let mut p = s.status_page_port as i32;
                    if number_input(ui, &mut p, 1024, 65535, 90.0).changed() {
                        s.status_page_port = p as u16;
                        changed = true;
                    }
                });
                row_line(ui);
                setting(ui, "Key", "Optional. When set, the page only opens with ?key=… on the end.", |ui| {
                    if button(ui, Kind::Ghost, "Make one").clicked() {
                        s.status_page_key = crate::util::new_id().replace('-', "")[..12].to_string();
                        changed = true;
                    }
                    changed |= text_input(ui, &mut s.status_page_key, "No key", 160.0).lost_focus();
                });
                if let Some(u) = &url {
                    row_line(ui);
                    row(ui, Some((icon::PHONE, ACCENT_TEXT())), u, "Open this on a phone on the same Wi-Fi.", |ui| {
                        if button(ui, Kind::Secondary, "Open").clicked() {
                            crate::win::open(u);
                        }
                        if button(ui, Kind::Ghost, "Copy").clicked() {
                            ui.ctx().copy_text(u.clone());
                        }
                    });
                }
            }
        });
        if changed {
            self.changed();
        }
    }

    fn notifications(&mut self, ui: &mut Ui, env: &mut Env) {
        section(ui, "Notifications");
        let Some(n) = self.notify_edit.as_mut() else {
            card().show(ui, |ui| {
                row(ui, Some((icon::BELL, MUTED())), if self.notify.busy() { "Loading…" } else { "Couldn't load the notification settings" }, self.notify.error.as_deref().unwrap_or(""), |_| {});
            });
            return;
        };
        let mut test: Option<NotifyChannel> = None;
        card().show(ui, |ui| {
            setting(ui, "Tell me when a task", "", |ui| {
                checkbox(ui, &mut n.on_failure, "Fails");
                checkbox(ui, &mut n.on_warning, "Has warnings");
                checkbox(ui, &mut n.on_success, "Succeeds");
            });
        });

        // Email
        ui.add_space(6.0);
        card().show(ui, |ui| {
            setting(ui, "Email", "Sends a short report by email.", |ui| {
                switch(ui, &mut n.enabled);
            });
            if n.enabled {
                row_line(ui);
                setting(ui, "Mail server (SMTP)", "", |ui| {
                    number_input(ui, &mut n.smtp_port, 1, 65535, 70.0);
                    text_input(ui, &mut n.smtp_host, "smtp.gmail.com", 220.0);
                });
                row_line(ui);
                let opts = vec![(SmtpSecurity::Auto, "Automatic".to_string()), (SmtpSecurity::StartTls, "STARTTLS".into()), (SmtpSecurity::SslOnConnect, "SSL".into()), (SmtpSecurity::None, "None".into())];
                setting(ui, "Security", "", |ui| {
                    dropdown(ui, "smtpsec", &mut n.security, &opts, 140.0);
                });
                row_line(ui);
                setting(ui, "Sign in", if n.has_password { "Password saved. Type a new one to change it." } else { "Gmail and Outlook.com need an app password." }, |ui| {
                    password_input(ui, &mut self.secrets.smtp, if n.has_password { "••••••••" } else { "Password" }, 150.0);
                    text_input(ui, &mut n.user, "User name", 180.0);
                });
                row_line(ui);
                setting(ui, "From and to", "", |ui| {
                    text_input(ui, &mut n.to, "To", 170.0);
                    text_input(ui, &mut n.from, "From (optional)", 170.0);
                });
                row_line(ui);
                egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 8.0)).show(ui, |ui| {
                    if button(ui, Kind::Secondary, "Send a test email").clicked() {
                        test = Some(NotifyChannel::Email);
                    }
                });
            }
        });

        // Home Assistant
        ui.add_space(6.0);
        card().show(ui, |ui| {
            setting(ui, "Home Assistant", "Updates sensor.flash_backup_last_result, and calls a webhook if you set one.", |ui| {
                switch(ui, &mut n.ha_enabled);
            });
            if n.ha_enabled {
                row_line(ui);
                setting(ui, "Address", "", |ui| {
                    text_input(ui, &mut n.ha_url, "http://homeassistant.local:8123", 280.0);
                });
                row_line(ui);
                setting(ui, "Long-lived access token", if n.has_ha_token { "Saved. Paste a new one to change it." } else { "Profile → Security → Long-lived access tokens." }, |ui| {
                    password_input(ui, &mut self.secrets.ha, if n.has_ha_token { "••••••••" } else { "Token" }, 280.0);
                });
                row_line(ui);
                setting(ui, "Webhook ID", "Optional, for automations.", |ui| {
                    text_input(ui, &mut n.ha_webhook_id, "flash_backup", 200.0);
                });
                row_line(ui);
                egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 8.0)).show(ui, |ui| {
                    if button(ui, Kind::Secondary, "Send a test").clicked() {
                        test = Some(NotifyChannel::HomeAssistant);
                    }
                });
            }
        });

        // ntfy
        ui.add_space(6.0);
        card().show(ui, |ui| {
            setting(ui, "ntfy", "Phone notifications through ntfy.sh or your own ntfy server.", |ui| {
                switch(ui, &mut n.ntfy_enabled);
            });
            if n.ntfy_enabled {
                row_line(ui);
                setting(ui, "Server and topic", "", |ui| {
                    text_input(ui, &mut n.ntfy_topic, "Topic", 150.0);
                    text_input(ui, &mut n.ntfy_server, "https://ntfy.sh", 200.0);
                });
                row_line(ui);
                setting(ui, "Access token", "Only for protected topics.", |ui| {
                    password_input(ui, &mut self.secrets.ntfy, if n.has_ntfy_token { "••••••••" } else { "Optional" }, 200.0);
                });
                row_line(ui);
                egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 8.0)).show(ui, |ui| {
                    if button(ui, Kind::Secondary, "Send a test").clicked() {
                        test = Some(NotifyChannel::Ntfy);
                    }
                });
            }
        });

        // Discord
        ui.add_space(6.0);
        card().show(ui, |ui| {
            setting(ui, "Discord", "Posts to a channel through a webhook.", |ui| {
                switch(ui, &mut n.discord_enabled);
            });
            if n.discord_enabled {
                row_line(ui);
                setting(ui, "Webhook address", if n.has_discord_webhook { "Saved. Paste a new one to change it." } else { "Channel settings → Integrations → Webhooks." }, |ui| {
                    password_input(ui, &mut self.secrets.discord, if n.has_discord_webhook { "••••••••" } else { "https://discord.com/api/webhooks/…" }, 300.0);
                });
                row_line(ui);
                egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 8.0)).show(ui, |ui| {
                    if button(ui, Kind::Secondary, "Send a test").clicked() {
                        test = Some(NotifyChannel::Discord);
                    }
                });
            }
        });

        // Telegram
        ui.add_space(6.0);
        card().show(ui, |ui| {
            setting(ui, "Telegram", "Messages from your own bot.", |ui| {
                switch(ui, &mut n.telegram_enabled);
            });
            if n.telegram_enabled {
                row_line(ui);
                setting(ui, "Bot token", if n.has_telegram_token { "Saved. Paste a new one to change it." } else { "From @BotFather." }, |ui| {
                    password_input(ui, &mut self.secrets.telegram, if n.has_telegram_token { "••••••••" } else { "Token" }, 260.0);
                });
                row_line(ui);
                setting(ui, "Chat ID", "Message your bot, then look it up with @userinfobot.", |ui| {
                    text_input(ui, &mut n.telegram_chat_id, "123456789", 160.0);
                });
                row_line(ui);
                egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 8.0)).show(ui, |ui| {
                    if button(ui, Kind::Secondary, "Send a test").clicked() {
                        test = Some(NotifyChannel::Telegram);
                    }
                });
            }
        });

        ui.add_space(8.0);
        let mut save = false;
        ui.horizontal(|ui| {
            save = button_ex(ui, Kind::Primary, Some(icon::SAVE), if self.notify_save.busy() { "Saving…" } else { "Save notification settings" }, !self.notify_save.busy()).clicked();
        });

        let with_secrets = |n: &NotificationSettings, s: &Secrets| {
            let mut n = n.clone();
            let opt = |v: &str| (!v.trim().is_empty()).then(|| v.trim().to_string());
            n.password = opt(&s.smtp);
            n.ha_token = opt(&s.ha);
            n.ntfy_token = opt(&s.ntfy);
            n.discord_webhook = opt(&s.discord);
            n.telegram_token = opt(&s.telegram);
            n
        };
        if let Some(ch) = test {
            if !self.notify_test.busy() {
                let req = NotifyTestRequest { channel: ch, settings: with_secrets(n, &self.secrets) };
                self.notify_test.start(env.shared, move |c| c.call("notify.test", serde_json::to_value(&req).unwrap_or(Value::Null)));
            }
        }
        if save {
            let v = with_secrets(n, &self.secrets);
            self.notify_save.start(env.shared, move |c| c.call("notify.save", serde_json::to_value(&v).unwrap_or(Value::Null)));
        }
    }

    fn logs(&mut self, ui: &mut Ui, env: &mut Env) {
        section(ui, "Logs and data");
        card().show(ui, |ui| {
            setting(ui, "Logs", "A file per day, kept for 30 days.", |ui| {
                if button(ui, Kind::Secondary, "Open the folder").clicked() {
                    crate::win::open(&log_dir().to_string_lossy());
                }
                if button(ui, Kind::Secondary, "Today's log").clicked() {
                    let f = crate::log::today_file();
                    crate::win::open(&if f.exists() { f } else { log_dir() }.to_string_lossy());
                }
            });
            row_line(ui);
            setting(ui, "Settings folder", &data_dir().to_string_lossy(), |ui| {
                if button(ui, Kind::Secondary, "Open").clicked() {
                    crate::win::open(&data_dir().to_string_lossy());
                }
            });
            row_line(ui);
            let mode = env.status().map(|s| s.mode).unwrap_or_default();
            row(ui, Some((icon::INFO, MUTED())), &format!("Flash Backup {}", env!("CARGO_PKG_VERSION")), &format!("{} · {}", if mode == "Service" { "Tasks run in the background service" } else { "Tasks run in this app" }, if is_portable() { "portable copy" } else { "installed" }), |ui| {
                if ui.link(RichText::new("GitHub").font(font(12.5))).clicked() {
                    crate::win::open(&format!("https://github.com/{GITHUB_REPO}"));
                }
            });
        });
    }
}
