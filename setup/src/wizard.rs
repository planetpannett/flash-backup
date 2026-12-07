//! The setup window (same design as Flash Monitors' setup): a sidebar with the logo, version and
//! numbered steps, the page on the right, and Back / Next / Cancel along the bottom.
use crate::install::{self, Found, Payload, Plan, Progress, Reporter, StepState, APP_EXE, APP_NAME, VERSION};
use crate::shell;
use crate::theme::{self, Kind, Pal, ACCENT, LINK, ON_ACCENT_SOFT, WHITE};
use egui::{
    pos2, vec2, Align, Align2, Color32, Layout, Margin, Pos2, Rect, RichText, Sense, Stroke, TextureHandle, Ui,
};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const LOGO: &[u8] = include_bytes!("../logo.png");
pub const INSTALL_TITLE: &str = "Flash Backup Setup";
pub const UNINSTALL_TITLE: &str = "Uninstall Flash Backup";
const SIDEBAR_W: f32 = 214.0;
const FOOTER_H: f32 = 66.0;

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Install,
    Uninstall,
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Welcome,
    Location,
    Options,
    Working,
    Finish,
}

enum Act {
    Back,
    Next,
    Cancel,
    Finish,
}

pub struct Wizard {
    pal: Pal,
    mode: Mode,
    page: Page,
    logo: Option<(TextureHandle, f32)>,
    found: Found,
    notice: Option<String>,
    payload: Option<Arc<Payload>>,
    dir: String,
    dir_error: Option<String>,
    options_ready: bool,
    service: bool,
    start_menu: bool,
    desktop: bool,
    startup: bool,
    move_vaultline: bool,
    launch_after: bool,
    remove_settings: bool,
    uninstall_dir: PathBuf,
    progress: Arc<Mutex<Progress>>,
    title_tries: u32,
}

impl Wizard {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        mode: Mode,
        found: Found,
        payload: Option<Arc<Payload>>,
        uninstall_dir: PathBuf,
    ) -> Wizard {
        theme::install_fonts(&cc.egui_ctx);
        let pal = Pal::new();
        theme::apply(&cc.egui_ctx, &pal);
        let dir = found.previous_location().unwrap_or_else(install::default_dir);
        let labels: &[&str] =
            if mode == Mode::Install { &install::INSTALL_STEPS[..] } else { &install::UNINSTALL_STEPS[..] };
        Wizard {
            pal,
            mode,
            page: Page::Welcome,
            logo: None,
            notice: found.notice(),
            found,
            payload,
            dir: dir.display().to_string(),
            dir_error: None,
            options_ready: false,
            service: true,
            start_menu: true,
            desktop: false,
            startup: true,
            move_vaultline: true,
            launch_after: true,
            remove_settings: false,
            uninstall_dir,
            progress: Arc::new(Mutex::new(Progress::new(labels))),
            title_tries: 0,
        }
    }

    fn title(&self) -> &'static str {
        if self.mode == Mode::Install {
            INSTALL_TITLE
        } else {
            UNINSTALL_TITLE
        }
    }

    fn step_labels(&self) -> &'static [&'static str] {
        match self.mode {
            Mode::Install => &["Welcome", "Location", "Options", "Install", "Finish"],
            Mode::Uninstall => &["Confirm", "Remove", "Finish"],
        }
    }

    fn step_index(&self) -> usize {
        match (self.mode, self.page) {
            (Mode::Install, Page::Welcome) => 0,
            (Mode::Install, Page::Location) => 1,
            (Mode::Install, Page::Options) => 2,
            (Mode::Install, Page::Working) => 3,
            (Mode::Install, Page::Finish) => 4,
            (Mode::Uninstall, Page::Working) => 1,
            (Mode::Uninstall, Page::Finish) => 2,
            (Mode::Uninstall, _) => 0,
        }
    }

    fn ensure_logo(&mut self, ctx: &egui::Context) {
        let ppp = ctx.pixels_per_point();
        if self.logo.as_ref().map(|(_, p)| *p == ppp).unwrap_or(false) {
            return;
        }
        if let Ok(img) = image::load_from_memory(LOGO) {
            let px = (40.0 * ppp).round().max(16.0) as u32;
            let img = image::imageops::resize(&img.to_rgba8(), px, px, image::imageops::FilterType::Lanczos3);
            let ci = egui::ColorImage::from_rgba_unmultiplied([px as usize, px as usize], img.as_raw());
            self.logo = Some((ctx.load_texture("setup-logo", ci, egui::TextureOptions::LINEAR), ppp));
        }
    }

    // ------------------------------------------------------------------------- navigation

    fn options_defaults(&mut self) {
        if self.options_ready {
            return;
        }
        self.options_ready = true;
        let fresh = !self.found.anything();
        self.service = fresh || self.found.service || self.found.vaultline_service;
        self.startup = fresh || self.found.startup || self.found.has_vaultline();
        self.desktop = install::desktop_shortcut_exists();
        self.move_vaultline = true;
    }

    fn start_install(&mut self, ctx: &egui::Context) {
        let Some(payload) = self.payload.clone() else { return };
        let dir = match install::check_dir(&self.dir) {
            Ok(d) => d,
            Err(e) => {
                self.dir_error = Some(e);
                self.page = Page::Location;
                return;
            }
        };
        let plan = Plan {
            dir,
            move_vaultline: self.move_vaultline,
            service: self.service,
            start_menu: self.start_menu,
            desktop: self.desktop,
            startup: self.startup,
            found: self.found.clone(),
            payload,
        };
        let rep = Reporter { progress: self.progress.clone(), ctx: Some(ctx.clone()), pace: true };
        self.page = Page::Working;
        std::thread::spawn(move || install::run_install(plan, rep));
    }

    fn start_uninstall(&mut self, ctx: &egui::Context) {
        let rep = Reporter { progress: self.progress.clone(), ctx: Some(ctx.clone()), pace: true };
        let dir = self.uninstall_dir.clone();
        let with_settings = self.remove_settings;
        self.page = Page::Working;
        std::thread::spawn(move || install::run_uninstall(dir, with_settings, rep));
    }

    fn act(&mut self, act: Act, ctx: &egui::Context) {
        match act {
            Act::Cancel => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Act::Back => {
                self.page = match self.page {
                    Page::Options => Page::Location,
                    _ => Page::Welcome,
                };
            }
            Act::Next => match (self.mode, self.page) {
                (Mode::Install, Page::Welcome) => self.page = Page::Location,
                (Mode::Install, Page::Location) => match install::check_dir(&self.dir) {
                    Ok(d) => {
                        self.dir = d.display().to_string();
                        self.dir_error = None;
                        self.options_defaults();
                        self.page = Page::Options;
                    }
                    Err(e) => self.dir_error = Some(e),
                },
                (Mode::Install, Page::Options) => self.start_install(ctx),
                (Mode::Uninstall, Page::Welcome) => self.start_uninstall(ctx),
                _ => {}
            },
            Act::Finish => {
                let ok = self.progress.lock().map(|p| p.error.is_none()).unwrap_or(false);
                if self.mode == Mode::Install && ok && self.launch_after {
                    let dir = PathBuf::from(self.dir.trim());
                    let _ = std::process::Command::new(dir.join(APP_EXE)).current_dir(&dir).spawn();
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    // ------------------------------------------------------------------------- sidebar

    fn sidebar(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
            if let Some((t, _)) = &self.logo {
                ui.painter().image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
            ui.add_space(11.0);
            ui.vertical(|ui| {
                ui.add_space(1.0);
                ui.label(RichText::new(APP_NAME).font(theme::bold(15.0)).color(pal.text));
                ui.add_space(1.0);
                ui.label(RichText::new(format!("Version {VERSION}")).font(theme::font(12.0)).color(pal.muted));
            });
        });
        ui.add_space(30.0);

        let current = self.step_index();
        let finished_ok = self.page == Page::Finish;
        for (i, label) in self.step_labels().iter().enumerate() {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::hover());
            let c = pos2(r.left() + 13.0, r.center().y);
            let p = ui.painter();
            let done = i < current || (finished_ok && i == current);
            if i == current && !done {
                p.circle_filled(c, 13.0, ACCENT);
                p.text(c, Align2::CENTER_CENTER, (i + 1).to_string(), theme::bold(12.0), WHITE);
            } else if done {
                p.circle_filled(c, 13.0, pal.accent_soft);
                check_mark(p, c, 11.0, LINK, 1.8);
            } else {
                p.circle_stroke(c, 12.5, Stroke::new(1.5_f32, pal.outline));
                p.text(c, Align2::CENTER_CENTER, (i + 1).to_string(), theme::bold(12.0), pal.muted);
            }
            let (font, colour) = if i == current {
                (theme::bold(13.5), pal.text)
            } else if done {
                (theme::font(13.5), pal.text_soft)
            } else {
                (theme::font(13.5), pal.muted)
            };
            p.text(pos2(r.left() + 38.0, c.y), Align2::LEFT_CENTER, *label, font, colour);
        }
    }

    // ------------------------------------------------------------------------- footer

    fn footer(&mut self, ui: &mut Ui) -> Option<Act> {
        let pal = self.pal;
        let full = ui.max_rect().expand2(vec2(26.0, 0.0));
        ui.painter().line_segment([full.left_top(), full.right_top()], Stroke::new(1.0_f32, pal.border));
        let mut act = None;
        ui.horizontal_centered(|ui| {
            ui.label(RichText::new("Free  ·  No ads  ·  No data collected").font(theme::font(12.0)).color(pal.muted));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let h = 34.0;
                let w = Some(92.0);
                match (self.mode, self.page) {
                    (_, Page::Working) => {
                        theme::button(ui, &pal, "Cancel", None, Kind::Neutral, w, h, false);
                        let busy = if self.mode == Mode::Install { "Installing…" } else { "Removing…" };
                        theme::button(ui, &pal, busy, None, Kind::Accent, Some(110.0), h, false);
                    }
                    (_, Page::Finish) => {
                        let label = if self.mode == Mode::Install { "Finish" } else { "Close" };
                        if theme::button(ui, &pal, label, None, Kind::Accent, w, h, true).clicked() {
                            act = Some(Act::Finish);
                        }
                    }
                    (Mode::Uninstall, _) => {
                        if theme::button(ui, &pal, "Cancel", None, Kind::Neutral, w, h, true).clicked() {
                            act = Some(Act::Cancel);
                        }
                        if theme::button(ui, &pal, "Uninstall", None, Kind::Accent, w, h, true).clicked() {
                            act = Some(Act::Next);
                        }
                    }
                    (Mode::Install, page) => {
                        if theme::button(ui, &pal, "Cancel", None, Kind::Neutral, w, h, true).clicked() {
                            act = Some(Act::Cancel);
                        }
                        let next = if page == Page::Options { "Install" } else { "Next" };
                        let can = self.payload.is_some();
                        if theme::button(ui, &pal, next, None, Kind::Accent, w, h, can).clicked() {
                            act = Some(Act::Next);
                        }
                        if page != Page::Welcome
                            && theme::button(ui, &pal, "Back", None, Kind::Outline, w, h, true).clicked()
                        {
                            act = Some(Act::Back);
                        }
                    }
                }
            });
        });
        act
    }

    // ------------------------------------------------------------------------- pages

    fn welcome(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        if self.mode == Mode::Uninstall {
            heading(ui, &pal, "Uninstall Flash Backup");
            paragraph(
                ui,
                &pal,
                &format!(
                    "This removes Flash Backup from {}, along with its background service, shortcuts and start-up entry. Your backups and synced folders are never deleted.",
                    self.uninstall_dir.display()
                ),
            );
            ui.add_space(20.0);
            theme::card(&pal, 12.0).inner_margin(Margin::symmetric(16.0, 4.0)).show(ui, |ui| {
                toggle_row(
                    ui,
                    &pal,
                    "Also remove my tasks, history and logs",
                    "Leave this off to keep them for next time you install",
                    &mut self.remove_settings,
                    true,
                );
            });
            return;
        }

        heading(ui, &pal, "Welcome to Flash Backup");
        if let Some(n) = &self.notice {
            notice(ui, &pal, n);
            ui.add_space(16.0);
        }
        if self.payload.is_none() {
            notice(
                ui,
                &pal,
                "This copy of the setup doesn't contain Flash Backup. Build it with BuildSetup.cmd, which packs the app into the setup.",
            );
            ui.add_space(16.0);
        }
        paragraph(
            ui,
            &pal,
            "Setup will install Flash Backup on this PC. It backs up, syncs and restores your files, drives and whole system, on a schedule or when you plug in a drive.",
        );
        ui.add_space(20.0);
        feature(
            ui,
            &pal,
            "Backs up everything",
            "Files, drives, partitions, Windows itself, game saves, drivers and email",
        );
        ui.add_space(14.0);
        feature(
            ui,
            &pal,
            "Runs on its own",
            "Schedules run from start-up, even when nobody is signed in",
        );
        ui.add_space(14.0);
        feature(
            ui,
            &pal,
            "Restores in a few clicks",
            "Single files, whole drives or Windows, from any saved version",
        );
    }

    fn location(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        heading(ui, &pal, "Choose where to install");
        paragraph(
            ui,
            &pal,
            "Flash Backup installs for everyone on this PC. Your tasks, history and settings are kept separately (in ProgramData), so they stay put if you move or reinstall it.",
        );
        ui.add_space(22.0);
        ui.label(RichText::new("INSTALL FOLDER").font(theme::bold(11.0)).color(pal.muted));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let w = (ui.available_width() - 100.0).max(160.0);
            let edit = egui::TextEdit::singleline(&mut self.dir)
                .font(theme::font(13.0))
                .text_color(pal.text)
                .margin(Margin::symmetric(10.0, 9.0))
                .desired_width(w);
            if ui.add_sized([w, 36.0], edit).changed() {
                self.dir_error = None;
                self.options_ready = false;
            }
            if theme::button(ui, &pal, "Browse…", None, Kind::Outline, Some(92.0), 36.0, true).clicked() {
                let mut dlg = rfd::FileDialog::new().set_title("Choose where to install Flash Backup");
                let current = PathBuf::from(self.dir.trim());
                if let Some(start) = current.ancestors().find(|p| p.is_dir()) {
                    dlg = dlg.set_directory(start);
                }
                if let Some(picked) = dlg.pick_folder() {
                    // picking a parent folder installs into a "Flash Backup" folder inside it,
                    // unless it's already an install
                    let target = if picked.join(APP_EXE).exists()
                        || picked
                            .file_name()
                            .map(|n| n.to_string_lossy().eq_ignore_ascii_case(APP_NAME))
                            .unwrap_or(false)
                    {
                        picked
                    } else {
                        picked.join(APP_NAME)
                    };
                    self.dir = target.display().to_string();
                    self.dir_error = None;
                    self.options_ready = false;
                }
            }
        });
        ui.add_space(10.0);
        if let Some(e) = &self.dir_error {
            small(ui, pal.danger_text, e);
        } else {
            let here = PathBuf::from(self.dir.trim());
            let size_mb = self.payload.as_ref().map(|p| p.total_bytes() as f32 / 1_048_576.0).unwrap_or(0.0);
            let msg = match self.found.previous_location() {
                Some(prev) if install::same_dir(&prev, &here) => {
                    format!("The installed version is in this folder and will be updated. Space needed: {size_mb:.1} MB")
                }
                Some(_) => format!(
                    "The older version will be removed from its folder. Your tasks and history are kept. Space needed: {size_mb:.1} MB"
                ),
                None => format!("Space needed: {size_mb:.1} MB"),
            };
            small(ui, pal.muted, &msg);
        }
    }

    fn options(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        heading(ui, &pal, "Choose options");
        paragraph(ui, &pal, "You can change the background service and start-up later in Flash Backup's Settings.");
        ui.add_space(20.0);
        let vaultline = self.found.vaultline_data;
        theme::card(&pal, 12.0).inner_margin(Margin::symmetric(16.0, 4.0)).show(ui, |ui| {
            toggle_row(
                ui,
                &pal,
                "Background service",
                "Runs scheduled backups from start-up, even when nobody is signed in",
                &mut self.service,
                false,
            );
            theme::separator(ui, &pal);
            toggle_row(
                ui,
                &pal,
                "Start in the system tray when I sign in",
                "Shows progress and lets you start backups from the tray",
                &mut self.startup,
                false,
            );
            theme::separator(ui, &pal);
            toggle_row(ui, &pal, "Start menu shortcut", "Flash Backup in the Start menu", &mut self.start_menu, false);
            theme::separator(ui, &pal);
            toggle_row(ui, &pal, "Desktop shortcut", "An icon on the desktop", &mut self.desktop, false);
            if vaultline {
                theme::separator(ui, &pal);
                toggle_row(
                    ui,
                    &pal,
                    "Move my data from Vaultline",
                    "Brings its tasks, history and settings over to Flash Backup",
                    &mut self.move_vaultline,
                    false,
                );
            }
        });
        ui.add_space(14.0);
        small(ui, pal.muted, &format!("Installing to {}", self.dir.trim()));
    }

    fn working(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        let (title, sub) = if self.mode == Mode::Install {
            ("Installing Flash Backup", "This takes a minute or so.")
        } else {
            ("Removing Flash Backup", "This only takes a moment.")
        };
        heading(ui, &pal, title);
        paragraph(ui, &pal, sub);
        ui.add_space(20.0);
        let (fraction, steps) = match self.progress.lock() {
            Ok(p) => (p.fraction(), p.steps.clone()),
            Err(_) => (0.0, Vec::new()),
        };
        progress_bar(ui, &pal, fraction);
        ui.add_space(14.0);
        step_list(ui, &pal, &steps);
    }

    fn finish(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        let (error, warnings, moved, steps) = match self.progress.lock() {
            Ok(p) => (p.error.clone(), p.warnings.clone(), p.moved_vaultline, p.steps.clone()),
            Err(_) => (Some("Setup lost track of what happened.".into()), Vec::new(), false, Vec::new()),
        };
        if let Some(e) = error {
            heading(
                ui,
                &pal,
                if self.mode == Mode::Install { "Setup couldn't finish" } else { "Uninstall couldn't finish" },
            );
            notice(ui, &pal, &e);
            ui.add_space(14.0);
            paragraph(
                ui,
                &pal,
                "Close Flash Backup if it's open, then run setup again. Your tasks, history and backups haven't been touched.",
            );
            ui.add_space(14.0);
            step_list(ui, &pal, &steps);
            return;
        }

        if self.mode == Mode::Uninstall {
            heading(ui, &pal, "Flash Backup was removed");
            paragraph(
                ui,
                &pal,
                if self.remove_settings {
                    "Flash Backup, its service, shortcuts, tasks and history have been removed from this PC. Your backups are still where they were saved."
                } else {
                    "Flash Backup, its service and shortcuts have been removed. Your tasks and history were kept, so they'll be back if you install it again. Your backups are still where they were saved."
                },
            );
        } else {
            heading(ui, &pal, "Flash Backup is ready");
            let mut text = format!("Flash Backup {VERSION} is installed in {}.", self.dir.trim());
            if moved {
                text.push_str(" Your tasks, history and settings were brought over from Vaultline.");
            } else if self.found.anything() {
                text.push_str(" Your tasks, history and backups were kept.");
            }
            paragraph(ui, &pal, &text);
            ui.add_space(20.0);
            theme::card(&pal, 12.0).inner_margin(Margin::symmetric(16.0, 4.0)).show(ui, |ui| {
                toggle_row(
                    ui,
                    &pal,
                    "Open Flash Backup now",
                    "Opens its window; it keeps running in the tray",
                    &mut self.launch_after,
                    true,
                );
            });
        }
        for w in warnings {
            ui.add_space(10.0);
            small(ui, pal.danger_text, &w);
        }
    }
}

impl eframe::App for Wizard {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // dark title bar once the window exists
        if self.title_tries < 120 {
            self.title_tries += 1;
            if shell::dark_title_bar(self.title(), self.pal.card) {
                self.title_tries = 120;
            }
            ctx.request_repaint_after(Duration::from_millis(30));
        }
        // no closing half way through
        if self.page == Page::Working && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        if self.page == Page::Working {
            let done = self.progress.lock().map(|p| p.finished).unwrap_or(false);
            if done {
                self.page = Page::Finish;
            } else {
                ctx.request_repaint_after(Duration::from_millis(80));
            }
        }
        self.ensure_logo(ctx);

        let pal = self.pal;
        let side = egui::SidePanel::left("steps")
            .exact_width(SIDEBAR_W)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::none().fill(pal.card).inner_margin(Margin {
                left: 22.0,
                right: 16.0,
                top: 26.0,
                bottom: 18.0,
            }))
            .show(ctx, |ui| self.sidebar(ui));
        let side_right = side.response.rect.right();

        let act = egui::TopBottomPanel::bottom("footer")
            .exact_height(FOOTER_H)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::none().fill(pal.bg).inner_margin(Margin::symmetric(26.0, 0.0)))
            .show(ctx, |ui| self.footer(ui))
            .inner;

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(pal.bg).inner_margin(Margin {
                left: 34.0,
                right: 34.0,
                top: 30.0,
                bottom: 12.0,
            }))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match self.page {
                    Page::Welcome => self.welcome(ui),
                    Page::Location => self.location(ui),
                    Page::Options => self.options(ui),
                    Page::Working => self.working(ui),
                    Page::Finish => self.finish(ui),
                });
            });

        // the sidebar's edge
        let screen = ctx.screen_rect();
        ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("setup-edge"))).line_segment(
            [pos2(side_right, screen.top()), pos2(side_right, screen.bottom())],
            Stroke::new(1.0_f32, pal.border),
        );

        if let Some(a) = act {
            self.act(a, ctx);
        }
    }
}

// ----------------------------------------------------------------------------- page pieces

fn heading(ui: &mut Ui, pal: &Pal, text: &str) {
    ui.label(RichText::new(text).font(theme::bold(22.0)).color(pal.text));
    ui.add_space(14.0);
}

fn paragraph(ui: &mut Ui, pal: &Pal, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).font(theme::font(13.0)).color(pal.text_soft)).wrap());
}

fn small(ui: &mut Ui, colour: Color32, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).font(theme::font(12.0)).color(colour)).wrap());
}

/// The blue "already installed" box.
fn notice(ui: &mut Ui, pal: &Pal, text: &str) {
    egui::Frame::none()
        .fill(pal.accent_soft)
        .stroke(Stroke::new(1.0_f32, ACCENT.gamma_multiply(0.55)))
        .rounding(10.0)
        .inner_margin(Margin::symmetric(14.0, 11.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(text).font(theme::font(12.5)).color(ON_ACCENT_SOFT)).wrap());
        });
}

/// A feature line: a dot in a small square tile, a bold title and a grey line under it.
fn feature(ui: &mut Ui, pal: &Pal, title: &str, sub: &str) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
        ui.painter().rect_filled(r, 8.0, pal.input);
        ui.painter().circle_filled(r.center(), 4.0, LINK);
        ui.add_space(6.0);
        ui.vertical(|ui| {
            ui.label(RichText::new(title).font(theme::bold(13.0)).color(pal.text));
            ui.add_space(2.0);
            ui.add(egui::Label::new(RichText::new(sub).font(theme::font(12.0)).color(pal.muted)).wrap());
        });
    });
}

/// A row with a title, a grey line under it, and a switch (or a checkbox) on the right.
/// The whole row can be clicked.
fn toggle_row(ui: &mut Ui, pal: &Pal, title: &str, sub: &str, on: &mut bool, as_checkbox: bool) {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 58.0), Sense::click());
    let p = ui.painter();
    p.text(pos2(rect.left(), rect.center().y - 9.0), Align2::LEFT_CENTER, title, theme::bold(13.0), pal.text);
    p.text(pos2(rect.left(), rect.center().y + 10.0), Align2::LEFT_CENTER, sub, theme::font(12.0), pal.muted);
    let control = if as_checkbox {
        Rect::from_center_size(pos2(rect.right() - 12.0, rect.center().y), vec2(24.0, 24.0))
    } else {
        Rect::from_center_size(pos2(rect.right() - 22.0, rect.center().y), vec2(44.0, 24.0))
    };
    let value = *on;
    let c = ui.put(
        control,
        |ui: &mut Ui| {
            if as_checkbox {
                theme::checkbox(ui, pal, value)
            } else {
                theme::switch(ui, pal, value)
            }
        },
    );
    if c.clicked() || resp.clicked() {
        *on = !*on;
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
}

fn progress_bar(ui: &mut Ui, pal: &Pal, fraction: f32) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
    ui.painter().rect_filled(r, 3.0, pal.input);
    let t = ui.ctx().animate_value_with_time(egui::Id::new("setup-progress"), fraction.clamp(0.0, 1.0), 0.25);
    if t > 0.0 {
        let fill = Rect::from_min_size(r.min, vec2((r.width() * t).max(6.0), r.height()));
        ui.painter().rect_filled(fill, 3.0, ACCENT);
    }
}

fn step_list(ui: &mut Ui, pal: &Pal, steps: &[(String, StepState)]) {
    for (label, state) in steps {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
        let c = pos2(r.left() + 10.0, r.center().y);
        let icon = Rect::from_center_size(c, vec2(18.0, 18.0));
        let colour = match state {
            StepState::Waiting => pal.muted,
            StepState::Working => pal.text,
            StepState::Done => pal.text_soft,
            StepState::Skipped => pal.muted,
            StepState::Failed => pal.danger_text,
        };
        match state {
            StepState::Waiting => {
                ui.painter().circle_stroke(c, 8.0, Stroke::new(1.5_f32, pal.outline));
            }
            StepState::Working => {
                ui.put(icon, egui::Spinner::new().size(17.0).color(LINK));
            }
            StepState::Done => {
                ui.painter().circle_filled(c, 9.0, pal.accent_soft);
                check_mark(ui.painter(), c, 8.0, LINK, 1.7);
            }
            StepState::Skipped => {
                ui.painter().circle_stroke(c, 8.0, Stroke::new(1.5_f32, pal.outline));
                ui.painter().line_segment([pos2(c.x - 3.5, c.y), pos2(c.x + 3.5, c.y)], Stroke::new(1.5_f32, pal.muted));
            }
            StepState::Failed => {
                ui.painter().circle_filled(c, 9.0, pal.danger_hover);
                let s = 3.5;
                let st = Stroke::new(1.7_f32, pal.danger_text);
                ui.painter().line_segment([pos2(c.x - s, c.y - s), pos2(c.x + s, c.y + s)], st);
                ui.painter().line_segment([pos2(c.x - s, c.y + s), pos2(c.x + s, c.y - s)], st);
            }
        }
        let text = if *state == StepState::Skipped { format!("{label} – nothing to do") } else { label.clone() };
        ui.painter().text(pos2(r.left() + 30.0, c.y), Align2::LEFT_CENTER, text, theme::font(13.0), colour);
    }
}

fn check_mark(p: &egui::Painter, c: Pos2, size: f32, colour: Color32, width: f32) {
    let s = size;
    let a = pos2(c.x - s * 0.42, c.y + s * 0.02);
    let b = pos2(c.x - s * 0.12, c.y + s * 0.32);
    let d = pos2(c.x + s * 0.45, c.y - s * 0.3);
    p.line_segment([a, b], Stroke::new(width, colour));
    p.line_segment([b, d], Stroke::new(width, colour));
}
