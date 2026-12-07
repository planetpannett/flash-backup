//! Flash Backup Setup – installs, updates and uninstalls Flash Backup.
//!
//!   FlashBackup-Setup-x.y.z.exe            the install wizard
//!   FlashBackup-Setup-x.y.z.exe --silent   install/update with the usual choices, no window
//!   ... --silent --relaunch                 (the app's updater) also opens Flash Backup again
//!   uninstall.exe --uninstall [--silent]   (Apps & features runs this) the uninstall wizard
//!   FlashBackupSetup.exe --pack <folder> <out.exe>
//!                                          build-setup.ps1: packs FlashBackup.exe into the setup
//!
//! The published Flash Backup files travel inside the setup exe (compressed, appended to the end
//! of it), so the setup is one file. It installs for all users, so it asks for admin rights.
#![windows_subsystem = "windows"]

mod install;
#[allow(dead_code)]
mod shell;
#[allow(dead_code)]
mod theme;
mod wizard;

use install::{Found, Payload, Plan, Progress, Reporter};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use wizard::{Mode, Wizard};

const SETUP_MUTEX: &str = "Global\\FlashBackup.Setup";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a.eq_ignore_ascii_case(flag));
    let value_of =
        |flag: &str| args.iter().position(|a| a.eq_ignore_ascii_case(flag)).and_then(|i| args.get(i + 1)).cloned();

    if let Some(i) = args.iter().position(|a| a == "--pack") {
        std::process::exit(pack(&args[i + 1..]));
    }

    let silent = has("--silent") || has("/S") || has("/VERYSILENT");

    if has("--uninstall") {
        match value_of("--dir") {
            Some(dir) => uninstall(PathBuf::from(dir), silent),
            None => relaunch_uninstaller_from_temp(silent),
        }
        return;
    }

    install(silent, has("--relaunch"));
}

fn pack(args: &[String]) -> i32 {
    shell::attach_console();
    let (Some(folder), Some(out)) = (args.first(), args.get(1)) else {
        eprintln!("usage: FlashBackupSetup.exe --pack <publish folder> <output setup.exe>");
        return 2;
    };
    match install::pack(PathBuf::from(folder).as_path(), PathBuf::from(out).as_path()) {
        Ok((files, bytes)) => {
            println!("Packed {files} files from {folder} into {out} ({:.1} MB)", bytes as f64 / 1_048_576.0);
            0
        }
        Err(e) => {
            eprintln!("Packing failed: {e}");
            1
        }
    }
}

fn window_icon() -> Option<egui::IconData> {
    let img = image::load_from_memory(wizard::LOGO).ok()?.to_rgba8();
    let (w, h) = (img.width(), img.height());
    Some(egui::IconData { rgba: img.into_raw(), width: w, height: h })
}

fn open_window(title: &str, make: impl FnOnce(&eframe::CreationContext<'_>) -> Wizard + 'static) {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(title)
        .with_inner_size([740.0, 520.0])
        .with_resizable(false)
        .with_maximize_button(false);
    if let Some(icon) = window_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    if let Err(e) = eframe::run_native(title, options, Box::new(move |cc| Ok(Box::new(make(cc))))) {
        shell::message_box(title, &format!("The setup window couldn't open:\n\n{e}"));
    }
}

fn install(silent: bool, relaunch: bool) {
    if shell::already_running(SETUP_MUTEX) {
        if !silent {
            shell::message_box(wizard::INSTALL_TITLE, "Flash Backup Setup is already open.");
        }
        return;
    }
    let payload = match Payload::load() {
        Ok(p) => p.map(Arc::new),
        Err(e) => {
            if !silent {
                shell::message_box(wizard::INSTALL_TITLE, &format!("Setup couldn't read itself:\n\n{e}"));
            }
            return;
        }
    };
    let found = Found::detect();

    if silent {
        // updates without asking: same folder, same service / start-up / shortcut choices
        let Some(payload) = payload else { std::process::exit(2) };
        let fresh = !found.anything();
        let dir = found.previous_location().unwrap_or_else(install::default_dir);
        let plan = Plan {
            dir: dir.clone(),
            move_vaultline: true,
            service: fresh || found.service || found.vaultline_service,
            startup: fresh || found.startup || found.has_vaultline(),
            start_menu: true,
            desktop: install::desktop_shortcut_exists(),
            found,
            payload,
        };
        let progress = Arc::new(Mutex::new(Progress::new(&install::INSTALL_STEPS)));
        install::run_install(plan, Reporter { progress: progress.clone(), ctx: None, pace: false });
        let failed = progress.lock().map(|p| p.error.is_some()).unwrap_or(true);
        if relaunch {
            install::relaunch(&dir);
        }
        std::process::exit(if failed { 1 } else { 0 });
    }

    open_window(wizard::INSTALL_TITLE, move |cc| Wizard::new(cc, Mode::Install, found, payload, PathBuf::new()));
}

/// uninstall.exe lives in the folder it removes, so it hands over to a copy of itself in %TEMP%.
fn relaunch_uninstaller_from_temp(silent: bool) {
    let Ok(exe) = std::env::current_exe() else { return };
    let dir = exe.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let temp = std::env::temp_dir().join(format!("FlashBackup-Uninstall-{}.exe", std::process::id()));
    let mut cmd = match std::fs::copy(&exe, &temp) {
        Ok(_) => std::process::Command::new(&temp),
        Err(_) => std::process::Command::new(&exe), // run in place; uninstall.exe stays behind
    };
    cmd.arg("--uninstall").arg("--dir").arg(&dir);
    if silent {
        cmd.arg("--silent");
    }
    if cmd.spawn().is_err() {
        uninstall(dir, silent);
    }
}

fn uninstall(dir: PathBuf, silent: bool) {
    let cleanup_self = || {
        if let Ok(me) = std::env::current_exe() {
            let name = me.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            if name.starts_with("FlashBackup-Uninstall-") {
                shell::delete_after_exit(&me);
            }
        }
    };
    if shell::already_running(SETUP_MUTEX) {
        if !silent {
            shell::message_box(wizard::UNINSTALL_TITLE, "Flash Backup Setup is already open.");
        }
        cleanup_self();
        return;
    }

    if silent {
        let progress = Arc::new(Mutex::new(Progress::new(&install::UNINSTALL_STEPS)));
        install::run_uninstall(dir, false, Reporter { progress, ctx: None, pace: false });
    } else {
        let found = Found::default();
        open_window(wizard::UNINSTALL_TITLE, move |cc| Wizard::new(cc, Mode::Uninstall, found, None, dir));
    }
    cleanup_self();
}
