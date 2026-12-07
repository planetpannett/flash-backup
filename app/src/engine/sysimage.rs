//! System backups with Windows' own wbadmin (not in Windows Home).

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Local;

use super::RunCtx;
use crate::model::*;
use crate::util::*;

pub fn wbadmin() -> String {
    crate::win::system_exe("wbadmin.exe")
}

pub fn run(job: &BackupJob, record: &mut BackupRecord, ctx: &RunCtx) -> Res<()> {
    let exe = wbadmin();
    if !std::path::Path::new(&exe).exists() {
        bail!("System backups need Windows' wbadmin tool, which isn't included in Windows Home editions.");
    }
    let source = path_root(&crate::win::system_dir()).trim_end_matches('\\').to_string();
    let target = path_root(&full_path(&job.destination)).trim_end_matches('\\').to_string();
    if target.is_empty() {
        bail!("Choose a drive to save the system image to.");
    }
    if source.eq_ignore_ascii_case(&target) {
        bail!("A system image must be saved to a different drive from Windows.");
    }
    if !std::path::Path::new(&format!("{target}\\")).exists() {
        bail!("The target drive {target} isn't available.");
    }
    record.source = format!("Windows ({source})");
    if let Some(sp) = crate::win::drive_space(&format!("{source}\\")) {
        record.source_bytes = sp.total - sp.free;
        let b = record.source_bytes;
        ctx.progress.update(|p| p.bytes_total = b);
    }
    ctx.progress.update(|p| {
        p.phase = "Creating system image".into();
        p.transfer_started = Some(Local::now());
        p.percent = -1.0;
    });
    let args = [
        "start".to_string(),
        "backup".into(),
        format!("-backupTarget:{target}"),
        format!("-include:{source}"),
        "-allCritical".into(),
        "-quiet".into(),
    ];
    crate::log::info(&format!("Running wbadmin {}", args.join(" ")));
    let mut cmd = Command::new(&exe);
    cmd.args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::win::CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| Error::msg(format!("Couldn't start wbadmin: {e}")))?;
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let mut readers = Vec::new();
    for stream in [child.stdout.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>), child.stderr.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>)]
        .into_iter()
        .flatten()
    {
        let (lines, progress) = (lines.clone(), ctx.progress.clone());
        readers.push(std::thread::spawn(move || {
            for line in BufReader::new(stream).split(b'\n').flatten() {
                let l = String::from_utf8_lossy(&line).trim().to_string();
                if l.is_empty() {
                    continue;
                }
                let pct = l.find('%').and_then(|i| {
                    let start = l[..i].trim_end().rfind(|c: char| !c.is_ascii_digit()).map(|s| s + 1).unwrap_or(0);
                    l[start..i].trim().parse::<f64>().ok()
                });
                let item = l.clone();
                progress.update(|p| {
                    p.current_item = item;
                    if let Some(pc) = pct {
                        p.percent = pc.clamp(0.0, 100.0);
                        if p.bytes_total > 0 {
                            p.bytes_done = (p.bytes_total as f64 * p.percent / 100.0) as i64;
                        }
                    }
                });
                lines.lock().unwrap().push(l);
            }
        }));
    }
    let code = loop {
        if let Some(st) = child.try_wait()? {
            break st.code().unwrap_or(-1);
        }
        if ctx.cancel.is_cancelled() {
            ctx.progress.phase("Cancelling");
            let _ = crate::win::run(&exe, &["stop", "job", "-quiet"], Duration::from_secs(60));
            for _ in 0..120 {
                if child.try_wait()?.is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            let _ = child.kill();
            return Err(Error::cancelled());
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    for r in readers {
        let _ = r.join();
    }
    if code != 0 {
        let all = lines.lock().unwrap();
        let tail: Vec<&str> = all.iter().rev().take(3).rev().map(|s| s.as_str()).collect();
        bail!("wbadmin reported an error (exit code {code}): {}", tail.join(" "));
    }
    let dir = format!("{target}\\WindowsImageBackup\\{}", machine_name());
    record.output = dir.clone();
    record.output_bytes = dir_size(std::path::Path::new(&dir));
    record.status = RunStatus::Succeeded;
    record.message = format!("System image of {source} saved to {dir} ({}).", fmt_bytes(record.output_bytes));
    Ok(())
}
