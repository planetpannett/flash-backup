//! Flash Backup: backups, syncs, restores and disk tools for Windows.
//!
//!   FlashBackup.exe                 open the app
//!   FlashBackup.exe --tray          start in the tray (sign-in)
//!   FlashBackup.exe --service       run as the Windows service
//!   FlashBackup.exe run "Task"      run a task from the command line (add --full for a full backup)
//!   FlashBackup.exe list | status | cancel | help

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[macro_use]
mod util;
mod api;
mod disk;
mod engine;
mod gui;
mod log;
mod model;
mod secret;
mod service;
mod store;
mod system;
mod win;

use serde_json::{json, Value};

fn attach_console() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

const HELP: &str = "Flash Backup command line

  FlashBackup.exe run \"Task name\" [--full]   Start a task (--full: a full backup even if it's incremental)
  FlashBackup.exe list                       List the tasks
  FlashBackup.exe status                     Show what's running
  FlashBackup.exe cancel                     Cancel the running task

The app or the background service must be running.";

fn cli(args: &[String]) -> i32 {
    attach_console();
    println!();
    let client = api::Client::new();
    let cmd = args[0].to_lowercase();
    let result: util::Res<String> = match cmd.as_str() {
        "help" | "/?" | "-h" | "--help" => Ok(HELP.into()),
        "run" => {
            let name = args.iter().skip(1).find(|a| !a.starts_with("--")).cloned().unwrap_or_default();
            if name.is_empty() {
                Err(util::Error::msg("Give the task name, for example: FlashBackup.exe run \"Documents\""))
            } else {
                let full = args.iter().any(|a| a.eq_ignore_ascii_case("--full"));
                client.call("run", json!({ "name": name, "full": full })).map(|v| match v.as_str() {
                    Some("queued") => format!("'{name}' is queued and will start after the current task."),
                    Some("running") => format!("'{name}' is already running."),
                    _ => format!("'{name}' started."),
                })
            }
        }
        "list" => client.get::<Vec<model::BackupJob>>("jobs.list", Value::Null).map(|jobs| {
            if jobs.is_empty() {
                return "No tasks yet.".into();
            }
            jobs.iter()
                .map(|j| format!("  {}{}  ({}, {})", j.name, if j.enabled { "" } else { " [off]" }, j.kind.label(), j.schedule_text()))
                .collect::<Vec<_>>()
                .join("\n")
        }),
        "status" => client.get::<model::ServiceStatus>("status", Value::Null).map(|s| match s.current {
            Some(c) => format!(
                "{} {}: {}{}",
                c.kind.verb(),
                c.job_name,
                c.phase,
                if c.percent >= 0.0 { format!(" ({:.0}%)", c.percent) } else { String::new() }
            ),
            None => format!("Nothing is running. Flash Backup {} ({}).", s.version, s.mode),
        }),
        "cancel" => client.call("cancel", Value::Null).map(|_| "Cancelling.".into()),
        _ => Err(util::Error::msg(format!("Unknown command '{}'.\n\n{HELP}", args[0]))),
    };
    match result {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let first = args.first().map(|a| a.to_lowercase()).unwrap_or_default();

    // Crashes go to the log instead of vanishing.
    std::panic::set_hook(Box::new(|info| {
        crate::log::error(&format!("Crash: {info}"));
    }));

    let code = match first.as_str() {
        "--service" => match service::run() {
            Ok(()) => 0,
            Err(e) => {
                attach_console();
                eprintln!("{e}");
                1
            }
        },
        "--install-service" => report(system::install_service()),
        "--uninstall-service" => report(system::uninstall_service()),
        "--register-startup" => report(system::set_startup(true)),
        "--unregister-startup" => report(system::set_startup(false)),
        "--version" => {
            attach_console();
            println!("{}", util::VERSION);
            0
        }
        "run" | "list" | "status" | "cancel" | "help" | "/?" | "-h" | "--help" => cli(&args),
        _ => {
            gui::run(first == "--tray");
            0
        }
    };
    std::process::exit(code);
}

fn report(r: util::Res<()>) -> i32 {
    match r {
        Ok(()) => 0,
        Err(e) => {
            crate::log::error(&e.message);
            attach_console();
            eprintln!("{e}");
            1
        }
    }
}
