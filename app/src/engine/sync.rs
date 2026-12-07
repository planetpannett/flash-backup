//! Folder syncs: basic (copy new and changed), mirror (also delete), two-way (both sides, with
//! conflict copies) and real-time (watches the folder and copies changes within seconds).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use chrono::Local;
use serde::{Deserialize, Serialize};

use super::progress::{Meter, Warnings};
use super::RunCtx;
use crate::model::*;
use crate::util::*;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Stamp {
    #[serde(rename = "size")]
    pub size: i64,
    /// Unix seconds (UTC).
    #[serde(rename = "modified", with = "stamp_time")]
    pub modified: i64,
}

/// 2.x saved the time as a .NET date; read either form.
mod stamp_time {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &i64, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_i64(*v)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
        let v = serde_json::Value::deserialize(d)?;
        Ok(match v {
            serde_json::Value::Number(n) => n.as_i64().unwrap_or(0),
            serde_json::Value::String(s) => crate::util::dt::parse(&s).map(|d| d.timestamp()).unwrap_or(0),
            _ => 0,
        })
    }
}

pub fn differs(x: &Stamp, y: &Stamp) -> bool {
    x.size != y.size || (x.modified - y.modified).abs() > 2
}

#[derive(Default)]
struct Tree {
    files: HashMap<String, (String, Stamp)>, // lowercase rel → (rel as found, stamp)
    dirs: HashMap<String, String>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct SyncState {
    files: HashMap<String, Stamp>,
    dirs: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    CopyToB,
    CopyToA,
    DeleteA,
    DeleteB,
    ConflictToB,
    ConflictToA,
}

fn state_file(job_id: &str) -> PathBuf {
    data_dir().join("sync").join(format!("{job_id}.json"))
}

pub fn folders(job: &BackupJob) -> Res<(String, String)> {
    let a = job.sources.iter().find(|s| !s.trim().is_empty()).ok_or_else(|| Error::msg("Choose the folder to sync."))?;
    Ok((full_path(a), full_path(&job.destination)))
}

fn stamp_of(meta: &std::fs::Metadata) -> Stamp {
    let m = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0);
    Stamp { size: meta.len() as i64, modified: m }
}

fn scan(root: &str, ex: &Exclusions, warnings: Option<&Warnings>, ctx: Option<&RunCtx>) -> Res<Tree> {
    let mut tree = Tree::default();
    let mut stack = vec![String::new()];
    while let Some(rel) = stack.pop() {
        if let Some(c) = ctx {
            c.cancel.check()?;
        }
        let dir = if rel.is_empty() { with_slash(root) } else { format!("{}\\{}", root.trim_end_matches('\\'), rel) };
        let rd = match std::fs::read_dir(crate::win::long_path(&dir)) {
            Ok(r) => r,
            Err(e) => {
                if let Some(w) = warnings {
                    w.add(&format!("Couldn't read folder '{dir}': {}", io_message(&e)));
                }
                continue;
            }
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let child = if rel.is_empty() { name.clone() } else { format!("{rel}\\{name}") };
            if ex.is_excluded(&name, &child) {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                tree.dirs.insert(child.to_lowercase(), child.clone());
                stack.push(child);
            } else if let Ok(meta) = e.metadata() {
                if !crate::win::is_cloud_only(crate::win::attributes(&meta)) {
                    tree.files.insert(child.to_lowercase(), (child, stamp_of(&meta)));
                }
            }
        }
    }
    Ok(tree)
}

pub fn copy_file(from: &str, to: &str) -> std::io::Result<()> {
    let to_l = crate::win::long_path(to);
    if let Some(p) = Path::new(&to_l).parent() {
        std::fs::create_dir_all(p)?;
    }
    let tmp = format!("{to_l}.vlsync");
    std::fs::copy(crate::win::long_path(from), &tmp)?;
    if let Ok(m) = std::fs::metadata(&to_l) {
        if m.permissions().readonly() {
            crate::win::set_attributes(Path::new(&to_l), crate::win::attributes(&m) & !crate::win::ATTR_READONLY);
        }
    }
    let r = std::fs::rename(&tmp, &to_l);
    if r.is_err() {
        try_delete(Path::new(&tmp));
    }
    r
}

pub fn delete_file(path: &str) -> std::io::Result<()> {
    let p = crate::win::long_path(path);
    match std::fs::metadata(&p) {
        Ok(m) => {
            if m.permissions().readonly() {
                crate::win::set_attributes(Path::new(&p), crate::win::attributes(&m) & !crate::win::ATTR_READONLY);
            }
            std::fs::remove_file(&p)
        }
        Err(_) => Ok(()),
    }
}

fn keep_conflict_copy(path: &str) -> std::io::Result<()> {
    let p = Path::new(path);
    let Ok(meta) = std::fs::metadata(p) else { return Ok(()) };
    let dir = p.parent().unwrap_or(Path::new("."));
    let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let when: chrono::DateTime<Local> = meta.modified().unwrap_or(SystemTime::now()).into();
    let stamp = when.format("%Y-%m-%d %H%M").to_string();
    let mut target = dir.join(format!("{stem} (conflict {stamp}){ext}"));
    let mut i = 2;
    while target.exists() {
        target = dir.join(format!("{stem} (conflict {stamp} {i}){ext}"));
        i += 1;
    }
    std::fs::copy(p, target).map(|_| ())
}

fn join(base: &str, rel: &str) -> String {
    format!("{}\\{}", base.trim_end_matches('\\'), rel)
}

pub fn run(job: &BackupJob, record: &mut BackupRecord, ctx: &RunCtx) -> Res<()> {
    let warnings = Warnings::new(&ctx.progress);
    let (a, b) = folders(job)?;
    if !Path::new(&a).is_dir() {
        bail!("The folder '{a}' can't be found.");
    }
    if relative_if_inside(&a, &b).is_some() || relative_if_inside(&b, &a).is_some() {
        bail!("The two folders can't be the same or inside each other.");
    }
    std::fs::create_dir_all(crate::win::long_path(&b))?;
    record.source = a.clone();
    record.output = b.clone();

    let ex = Exclusions::new(job.exclude.iter(), true);
    ctx.progress.phase("Comparing folders");
    let left = scan(&a, &ex, Some(&warnings), Some(ctx))?;
    let right = scan(&b, &ex, Some(&warnings), Some(ctx))?;

    let two_way = job.kind == JobKind::SyncTwoWay;
    let mirror = job.kind == JobKind::SyncMirror || (job.kind == JobKind::SyncRealTime && job.sync_deletes);
    let state: Option<SyncState> = if two_way { load_json(&state_file(&job.id)) } else { None };
    let plan = if two_way { plan_two_way(&left, &right, state.as_ref()) } else { plan_one_way(&left, &right, mirror) };
    let (dirs_for_b, dirs_for_a, del_a, del_b) = plan_dirs(&left, &right, if two_way { state.as_ref() } else { None }, mirror);

    let size_of = |rel: &str, op: Op| -> i64 {
        match op {
            Op::CopyToB | Op::ConflictToB => left.files.get(rel).map(|f| f.1.size).unwrap_or(0),
            Op::CopyToA | Op::ConflictToA => right.files.get(rel).map(|f| f.1.size).unwrap_or(0),
            _ => 0,
        }
    };
    let total_bytes: i64 = plan.iter().map(|(r, o)| size_of(r, *o)).sum();
    let copies = plan.iter().filter(|(_, o)| !matches!(o, Op::DeleteA | Op::DeleteB)).count() as i64;
    let mut meter = Meter::new(&ctx.progress, total_bytes);
    ctx.progress.update(|p| {
        p.phase = "Syncing".into();
        p.files_total = copies;
        p.bytes_total = total_bytes;
        p.transfer_started = Some(Local::now());
        p.percent = if total_bytes > 0 { 0.0 } else { -1.0 };
    });

    for d in &dirs_for_b {
        if let Err(e) = std::fs::create_dir_all(crate::win::long_path(&join(&b, d))) {
            warnings.add(&format!("Couldn't create folder '{}': {}", join(&b, d), io_message(&e)));
        }
    }
    for d in &dirs_for_a {
        if let Err(e) = std::fs::create_dir_all(crate::win::long_path(&join(&a, d))) {
            warnings.add(&format!("Couldn't create folder '{}': {}", join(&a, d), io_message(&e)));
        }
    }

    let (mut copied, mut deleted, mut conflicts, mut done) = (0i64, 0i64, 0i64, 0i64);
    for (key, op) in &plan {
        ctx.cancel.check()?;
        // Use the name as it's spelled on the side it comes from.
        let rel = left.files.get(key).or_else(|| right.files.get(key)).map(|f| f.0.clone()).unwrap_or_else(|| key.clone());
        let (pa, pb) = (join(&a, &rel), join(&b, &rel));
        let r = match op {
            Op::CopyToB => copy_file(&pa, &pb).map(|_| copied += 1),
            Op::CopyToA => copy_file(&pb, &pa).map(|_| copied += 1),
            Op::ConflictToB => keep_conflict_copy(&pb).and_then(|_| copy_file(&pa, &pb)).map(|_| {
                copied += 1;
                conflicts += 1;
            }),
            Op::ConflictToA => keep_conflict_copy(&pa).and_then(|_| copy_file(&pb, &pa)).map(|_| {
                copied += 1;
                conflicts += 1;
            }),
            Op::DeleteA => delete_file(&pa).map(|_| deleted += 1),
            Op::DeleteB => delete_file(&pb).map(|_| deleted += 1),
        };
        let size = size_of(key, *op);
        ctx.throttle.consumed(size as usize);
        meter.add(size, &rel);
        if let Err(e) = r {
            warnings.add(&format!("Couldn't sync '{rel}': {}", io_message(&e)));
        }
        done += 1;
        ctx.progress.update(|p| p.files_done = done);
    }
    for d in &del_b {
        let _ = std::fs::remove_dir(crate::win::long_path(&join(&b, d)));
    }
    for d in &del_a {
        let _ = std::fs::remove_dir(crate::win::long_path(&join(&a, d)));
    }
    meter.report("");

    if two_way {
        // Remember what both sides look like now, to spot deletions next time.
        let now_a = scan(&a, &ex, None, None)?;
        let now_b = scan(&b, &ex, None, None)?;
        let mut st = SyncState::default();
        for (k, (_, s)) in &now_a.files {
            if let Some((_, o)) = now_b.files.get(k) {
                if !differs(s, o) {
                    st.files.insert(k.clone(), *s);
                }
            }
        }
        st.dirs = now_a.dirs.keys().filter(|d| now_b.dirs.contains_key(*d)).cloned().collect();
        save_json(&state_file(&job.id), &st)?;
    }

    let w = warnings.count();
    record.file_count = copied;
    record.source_bytes = meter.done();
    record.output_bytes = meter.done();
    record.warnings = w;
    let mut parts =
        vec![if copied == 0 && deleted == 0 { "Already in sync".to_string() } else { format!("Copied {} file(s) ({})", group(copied), fmt_bytes(meter.done())) }];
    if deleted > 0 {
        parts.push(format!("deleted {}", group(deleted)));
    }
    if conflicts > 0 {
        parts.push(format!("{} conflict(s) kept as \"(conflict …)\" copies", group(conflicts)));
    }
    if w > 0 {
        parts.push(format!("{} warning(s) (see log)", group(w as i64)));
    }
    record.message = parts.join(", ") + ".";
    record.status = if w > 0 { RunStatus::CompletedWithWarnings } else { RunStatus::Succeeded };
    Ok(())
}

fn plan_one_way(left: &Tree, right: &Tree, mirror: bool) -> Vec<(String, Op)> {
    let mut plan = Vec::new();
    for (k, (_, s)) in &left.files {
        match right.files.get(k) {
            Some((_, r)) if !differs(s, r) => {}
            _ => plan.push((k.clone(), Op::CopyToB)),
        }
    }
    if mirror {
        for k in right.files.keys() {
            if !left.files.contains_key(k) {
                plan.push((k.clone(), Op::DeleteB));
            }
        }
    }
    plan
}

fn plan_two_way(left: &Tree, right: &Tree, state: Option<&SyncState>) -> Vec<(String, Op)> {
    let empty = HashMap::new();
    let known: HashMap<String, Stamp> =
        state.map(|s| &s.files).unwrap_or(&empty).iter().map(|(k, v)| (k.to_lowercase(), *v)).collect();
    let all: HashSet<&String> = left.files.keys().chain(right.files.keys()).collect();
    let mut plan = Vec::new();
    for k in all {
        let a = left.files.get(k).map(|f| f.1);
        let b = right.files.get(k).map(|f| f.1);
        let s = known.get(k).copied();
        match (a, b) {
            (Some(sa), Some(sb)) => {
                if !differs(&sa, &sb) {
                    continue;
                }
                let ca = s.map(|ss| differs(&sa, &ss)).unwrap_or(true);
                let cb = s.map(|ss| differs(&sb, &ss)).unwrap_or(true);
                let op = if ca && !cb {
                    Op::CopyToB
                } else if cb && !ca {
                    Op::CopyToA
                } else if sa.modified >= sb.modified {
                    Op::ConflictToB
                } else {
                    Op::ConflictToA
                };
                plan.push((k.clone(), op));
            }
            (Some(sa), None) => plan.push((k.clone(), if s.map(|ss| !differs(&sa, &ss)).unwrap_or(false) { Op::DeleteA } else { Op::CopyToB })),
            (None, Some(sb)) => plan.push((k.clone(), if s.map(|ss| !differs(&sb, &ss)).unwrap_or(false) { Op::DeleteB } else { Op::CopyToA })),
            _ => {}
        }
    }
    plan
}

fn plan_dirs(left: &Tree, right: &Tree, state: Option<&SyncState>, mirror: bool) -> (Vec<String>, Vec<String>, Vec<String>, Vec<String>) {
    let known: HashSet<String> = state.map(|s| s.dirs.iter().map(|d| d.to_lowercase()).collect()).unwrap_or_default();
    let (mut for_b, mut for_a, mut del_a, mut del_b) = (vec![], vec![], vec![], vec![]);
    for (k, d) in &left.dirs {
        if right.dirs.contains_key(k) {
            continue;
        }
        if state.is_some() && known.contains(k) {
            del_a.push(d.clone())
        } else {
            for_b.push(d.clone())
        }
    }
    for (k, d) in &right.dirs {
        if left.dirs.contains_key(k) {
            continue;
        }
        if state.is_some() {
            if known.contains(k) {
                del_b.push(d.clone())
            } else {
                for_a.push(d.clone())
            }
        } else if mirror {
            del_b.push(d.clone());
        }
    }
    del_a.sort_by_key(|d| std::cmp::Reverse(d.len()));
    del_b.sort_by_key(|d| std::cmp::Reverse(d.len()));
    for_a.sort_by_key(|d| d.len());
    for_b.sort_by_key(|d| d.len());
    (for_b, for_a, del_a, del_b)
}

// ------------------------------------------------------------------ real-time

struct Watch {
    job: BackupJob,
    _watcher: notify::RecommendedWatcher,
    state: Arc<Mutex<RealTimeState>>,
    stop: Arc<AtomicBool>,
}

pub struct RealTime {
    watches: Mutex<HashMap<String, Watch>>,
    request_full_sync: Arc<dyn Fn(String) + Send + Sync>,
}

impl RealTime {
    pub fn new(request_full_sync: Arc<dyn Fn(String) + Send + Sync>) -> Self {
        RealTime { watches: Mutex::new(HashMap::new()), request_full_sync }
    }

    pub fn states(&self) -> Vec<RealTimeState> {
        self.watches.lock().unwrap().values().map(|w| w.state.lock().unwrap().clone()).collect()
    }

    pub fn refresh(&self, jobs: &[BackupJob]) {
        let mut watches = self.watches.lock().unwrap();
        let wanted: HashMap<&str, &BackupJob> =
            jobs.iter().filter(|j| j.kind == JobKind::SyncRealTime && j.enabled).map(|j| (j.id.as_str(), j)).collect();
        let ids: Vec<String> = watches.keys().cloned().collect();
        for id in ids {
            let keep = wanted.get(id.as_str()).map(|j| j.modified_at == watches[&id].job.modified_at).unwrap_or(false);
            if !keep {
                if let Some(w) = watches.remove(&id) {
                    w.stop.store(true, Ordering::SeqCst);
                }
            }
        }
        for job in wanted.values() {
            if watches.contains_key(&job.id) {
                continue;
            }
            match self.start(job) {
                Ok(w) => {
                    crate::log::info(&format!("Real-time sync '{}' is watching {}", job.name, job.sources.first().cloned().unwrap_or_default()));
                    watches.insert(job.id.clone(), w);
                    (self.request_full_sync)(job.id.clone()); // catch up on changes made while not watching
                }
                Err(e) => crate::log::warn(&format!("Real-time sync '{}' couldn't start watching: {e}", job.name)),
            }
        }
    }

    pub fn stop_all(&self) {
        for (_, w) in self.watches.lock().unwrap().drain() {
            w.stop.store(true, Ordering::SeqCst);
        }
    }

    fn start(&self, job: &BackupJob) -> Res<Watch> {
        use notify::{RecursiveMode, Watcher};
        let (source, target) = folders(job)?;
        if !Path::new(&source).is_dir() {
            bail!("'{source}' can't be found.");
        }
        let pending: Arc<Mutex<(HashSet<String>, Option<Instant>)>> = Arc::new(Mutex::new((HashSet::new(), None)));
        let state = Arc::new(Mutex::new(RealTimeState {
            job_id: job.id.clone(),
            job_name: job.name.clone(),
            watching: true,
            since: Some(Local::now()),
            ..Default::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));

        let p2 = pending.clone();
        let src2 = source.clone();
        let full = self.request_full_sync.clone();
        let id2 = job.id.clone();
        let name2 = job.name.clone();
        let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| match res {
            Ok(ev) => {
                let mut p = p2.lock().unwrap();
                for path in ev.paths {
                    if let Some(rel) = relative_if_inside(&src2, &path.to_string_lossy()) {
                        if !rel.is_empty() {
                            p.0.insert(rel);
                        }
                    }
                }
                p.1 = Some(Instant::now() + Duration::from_secs(2));
            }
            Err(e) => {
                crate::log::warn(&format!("Real-time sync '{name2}' missed some changes ({e}); running a full sync."));
                full(id2.clone());
            }
        })
        .map_err(|e| Error::msg(format!("Couldn't watch the folder: {e}")))?;
        watcher.watch(Path::new(&source), RecursiveMode::Recursive).map_err(|e| Error::msg(format!("Couldn't watch the folder: {e}")))?;

        // The flusher copies what changed once things have been quiet for 2 seconds.
        let ex = Exclusions::new(job.exclude.iter(), true);
        let (st, stp, deletes, name) = (state.clone(), stop.clone(), job.sync_deletes, job.name.clone());
        std::thread::spawn(move || {
            while !stp.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(500));
                let items: Vec<String> = {
                    let mut p = pending.lock().unwrap();
                    match p.1 {
                        Some(due) if Instant::now() >= due => {
                            p.1 = None;
                            p.0.drain().collect()
                        }
                        _ => continue,
                    }
                };
                let retry = flush(&items, &source, &target, &ex, deletes, &st);
                if !retry.is_empty() {
                    let mut p = pending.lock().unwrap();
                    p.0.extend(retry);
                    p.1 = Some(Instant::now() + Duration::from_secs(5));
                }
            }
            crate::log::info(&format!("Real-time sync '{name}' stopped watching."));
        });
        Ok(Watch { job: job.clone(), _watcher: watcher, state, stop })
    }
}

fn flush(items: &[String], source: &str, target: &str, ex: &Exclusions, deletes: bool, state: &Mutex<RealTimeState>) -> Vec<String> {
    let mut sorted: Vec<&String> = items.iter().collect();
    sorted.sort_by_key(|r| r.len());
    let mut retry = Vec::new();
    for rel in sorted {
        if ex.is_excluded_path(rel) {
            continue;
        }
        let (src, dst) = (join(source, rel), join(target, rel));
        let src_l = crate::win::long_path(&src);
        let r: std::io::Result<()> = (|| {
            let meta = std::fs::metadata(&src_l);
            match meta {
                Ok(m) if m.is_file() => {
                    if crate::win::is_cloud_only(crate::win::attributes(&m)) {
                        return Ok(());
                    }
                    if let Ok(dm) = std::fs::metadata(crate::win::long_path(&dst)) {
                        if !differs(&stamp_of(&m), &stamp_of(&dm)) {
                            return Ok(());
                        }
                    }
                    copy_file(&src, &dst)?;
                    let mut s = state.lock().unwrap();
                    s.files_copied += 1;
                    s.last_change = Some(Local::now());
                    s.last_error = None;
                }
                Ok(m) if m.is_dir() => copy_tree(source, target, &src, ex, state)?,
                _ if deletes => {
                    let dl = crate::win::long_path(&dst);
                    if let Ok(dm) = std::fs::metadata(&dl) {
                        if dm.is_dir() {
                            std::fs::remove_dir_all(&dl)?;
                        } else {
                            delete_file(&dst)?;
                        }
                        let mut s = state.lock().unwrap();
                        s.files_deleted += 1;
                        s.last_change = Some(Local::now());
                    }
                }
                _ => {}
            }
            Ok(())
        })();
        if let Err(e) = r {
            // Usually the file is still being written; try again shortly.
            state.lock().unwrap().last_error = Some(format!("{rel}: {}", io_message(&e)));
            retry.push(rel.clone());
        }
    }
    retry
}

fn copy_tree(source: &str, target: &str, dir: &str, ex: &Exclusions, state: &Mutex<RealTimeState>) -> std::io::Result<()> {
    let mut stack = vec![dir.to_string()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(crate::win::long_path(&d))?.flatten() {
            let p = format!("{}\\{}", d.trim_end_matches('\\'), e.file_name().to_string_lossy());
            let Some(rel) = relative_if_inside(source, &p) else { continue };
            if ex.is_excluded_path(&rel) {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                std::fs::create_dir_all(crate::win::long_path(&join(target, &rel)))?;
                stack.push(p);
                continue;
            }
            let Ok(m) = e.metadata() else { continue };
            if crate::win::is_cloud_only(crate::win::attributes(&m)) {
                continue;
            }
            let dst = join(target, &rel);
            if let Ok(dm) = std::fs::metadata(crate::win::long_path(&dst)) {
                if !differs(&stamp_of(&m), &stamp_of(&dm)) {
                    continue;
                }
            }
            copy_file(&p, &dst)?;
            let mut s = state.lock().unwrap();
            s.files_copied += 1;
            s.last_change = Some(Local::now());
        }
    }
    Ok(())
}
