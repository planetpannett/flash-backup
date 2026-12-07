//! Keeping only the newest backups (or a smart daily/weekly/monthly/yearly set).
//! Zips that a kept incremental backup still needs are never deleted.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use chrono::{Datelike, NaiveDateTime};

use crate::model::BackupJob;
use crate::store::HistoryStore;

const STAMP_LEN: usize = 19; // yyyy-MM-dd_HH-mm-ss

fn stamp_of(name: &str, safe: &str) -> Option<NaiveDateTime> {
    let s = name.get(safe.len() + 1..safe.len() + 1 + STAMP_LEN)?;
    NaiveDateTime::parse_from_str(s, "%Y-%m-%d_%H-%M-%S").ok()
}

/// Newest first. `folders`: image folders (with layout.json) instead of zip files.
pub fn backups_in(job_dir: &Path, safe: &str, folders: bool) -> Vec<(PathBuf, NaiveDateTime)> {
    let expected = safe.len() + 1 + STAMP_LEN + if folders { 0 } else { 4 };
    let prefix = format!("{}_", safe.to_lowercase());
    let mut items: Vec<(PathBuf, NaiveDateTime)> = std::fs::read_dir(job_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let lower = name.to_lowercase();
            if name.chars().count() != expected || !lower.starts_with(&prefix) {
                return None;
            }
            let p = e.path();
            let ok = if folders { p.join("layout.json").exists() } else { lower.ends_with(".zip") && p.is_file() };
            if !ok {
                return None;
            }
            stamp_of(&name, safe).map(|t| (p, t))
        })
        .collect();
    items.sort_by(|a, b| b.1.cmp(&a.1));
    items
}

/// Which of the (newest first) backups smart clean-up keeps.
fn smart_keep(items: &[(PathBuf, NaiveDateTime)], job: &BackupJob) -> HashSet<PathBuf> {
    let mut keep = HashSet::new();
    if let Some(first) = items.first() {
        keep.insert(first.0.clone());
    }
    let mut per = |bucket: &dyn Fn(&NaiveDateTime) -> String, count: i32| {
        if count <= 0 {
            return;
        }
        let mut buckets = HashSet::new();
        for (p, t) in items {
            let b = bucket(t);
            if buckets.contains(&b) {
                continue;
            }
            if buckets.len() >= count as usize {
                break;
            }
            buckets.insert(b);
            keep.insert(p.clone());
        }
    };
    per(&|d: &NaiveDateTime| d.format("%Y-%m-%d").to_string(), job.keep_daily);
    per(&|d: &NaiveDateTime| format!("{}-{}", d.iso_week().year(), d.iso_week().week()), job.keep_weekly);
    per(&|d: &NaiveDateTime| d.format("%Y-%m").to_string(), job.keep_monthly);
    per(&|d: &NaiveDateTime| d.format("%Y").to_string(), job.keep_yearly);
    keep
}

pub fn apply(job: &BackupJob, job_dir: &Path, safe: &str, history: &HistoryStore, folders: bool) {
    if !job.limit_versions {
        return;
    }
    let items = backups_in(job_dir, safe, folders);
    if items.is_empty() {
        return;
    }
    let mut keep: HashSet<PathBuf> = if job.smart_retention {
        smart_keep(&items, job)
    } else {
        items.iter().take(job.keep_count.max(1) as usize).map(|i| i.0.clone()).collect()
    };
    if !folders {
        // Keep every zip a kept backup builds on.
        let kept: Vec<PathBuf> = keep.iter().cloned().collect();
        for k in kept {
            for dep in super::archive::chain_of(&k) {
                keep.insert(dep);
            }
        }
    }
    let lower_keep: HashSet<String> = keep.iter().map(|p| p.to_string_lossy().to_lowercase()).collect();
    for (p, _) in &items {
        if lower_keep.contains(&p.to_string_lossy().to_lowercase()) {
            continue;
        }
        let r = if folders { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
        match r {
            Ok(()) => {
                history.mark_removed(&p.to_string_lossy());
                crate::log::info(&format!("Clean-up: deleted old backup {}", p.display()));
            }
            Err(e) => crate::log::warn(&format!("Clean-up: couldn't delete {}: {e}", p.display())),
        }
    }
}
