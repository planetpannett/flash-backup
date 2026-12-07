//! Volume shadow copies: a frozen copy of a drive, so files that are open (Outlook, games,
//! databases) can be read in a consistent state.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use super::progress::Warnings;
use crate::util::{data_dir, path_root, Error, Res};
use crate::win::{powershell, ps_quote};

static REGISTRY_LOCK: Mutex<()> = Mutex::new(());

fn registry_file() -> std::path::PathBuf {
    data_dir().join("snapshots.txt")
}

pub struct ShadowCopy {
    id: String,
    device: String,
}

fn describe(code: u32) -> String {
    match code {
        1 => "access denied".into(),
        2 => "invalid argument".into(),
        3 => "the volume was not found".into(),
        4 => "the volume doesn't support snapshots".into(),
        5 => "unsupported snapshot context".into(),
        6 => "not enough storage for the snapshot".into(),
        7 => "the volume is in use".into(),
        8 => "too many snapshots on this volume".into(),
        9 => "another snapshot is being created".into(),
        10 => "the snapshot provider failed".into(),
        11 => "the snapshot provider is not registered".into(),
        12 => "the snapshot provider failed to start".into(),
        c => format!("error {c}"),
    }
}

impl ShadowCopy {
    pub fn create(volume: &str) -> Res<ShadowCopy> {
        let volume = crate::util::with_slash(volume);
        let script = format!(
            "$r = Invoke-CimMethod -ClassName Win32_ShadowCopy -MethodName Create -Arguments @{{Volume={}; Context='ClientAccessible'}}\n\
             if ($r.ReturnValue -ne 0) {{ \"ERR $($r.ReturnValue)\"; exit 0 }}\n\
             $s = Get-CimInstance Win32_ShadowCopy -Filter \"ID='$($r.ShadowID)'\"\n\
             \"$($r.ShadowID)|$($s.DeviceObject)\"",
            ps_quote(&volume)
        );
        let out = powershell(&script, Duration::from_secs(300))?;
        let line = out.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        if let Some(code) = line.strip_prefix("ERR ") {
            return Err(Error::msg(format!("Windows couldn't create a snapshot ({}).", describe(code.trim().parse().unwrap_or(0)))));
        }
        let (id, device) = line.split_once('|').ok_or_else(|| Error::msg("The snapshot was created but could not be found."))?;
        if device.is_empty() {
            delete(id);
            return Err(Error::msg("The snapshot was created but could not be found."));
        }
        remember(id);
        Ok(ShadowCopy { id: id.to_string(), device: device.trim_end_matches('\\').to_string() })
    }

    /// The snapshot's device path, such as \\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy5.
    pub fn device(&self) -> &str {
        &self.device
    }

    /// Where a live path can be read inside the snapshot.
    pub fn map(&self, live: &str) -> String {
        let root = path_root(live);
        let rest = if live.len() > root.len() { &live[root.len()..] } else { "" };
        format!("{}\\{}", self.device, rest)
    }
}

impl Drop for ShadowCopy {
    fn drop(&mut self) {
        delete(&self.id);
    }
}

fn delete(id: &str) {
    let script = format!("Get-CimInstance Win32_ShadowCopy -Filter \"ID='{}'\" | Remove-CimInstance", id.replace(['\'', '"'], ""));
    let _ = powershell(&script, Duration::from_secs(120));
    forget(id);
}

fn remember(id: &str) {
    let _g = REGISTRY_LOCK.lock().unwrap();
    let mut s = std::fs::read_to_string(registry_file()).unwrap_or_default();
    s.push_str(id);
    s.push_str("\r\n");
    let _ = std::fs::write(registry_file(), s);
}

fn forget(id: &str) {
    let _g = REGISTRY_LOCK.lock().unwrap();
    let Ok(s) = std::fs::read_to_string(registry_file()) else { return };
    let rest: Vec<&str> = s.lines().map(str::trim).filter(|l| !l.is_empty() && *l != id).collect();
    if rest.is_empty() {
        let _ = std::fs::remove_file(registry_file());
    } else {
        let _ = std::fs::write(registry_file(), rest.join("\r\n") + "\r\n");
    }
}

/// Removes snapshots left behind by a crash or power cut.
pub fn cleanup_leftovers() {
    let ids: Vec<String> = {
        let _g = REGISTRY_LOCK.lock().unwrap();
        std::fs::read_to_string(registry_file())
            .unwrap_or_default()
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect()
    };
    for id in ids {
        crate::log::info(&format!("Removing leftover snapshot {id}"));
        delete(&id);
    }
}

/// Snapshots made on demand, one per drive, removed when dropped.
pub struct SnapshotSet {
    enabled: bool,
    snaps: HashMap<String, Option<ShadowCopy>>,
    warnings: Warnings,
}

impl SnapshotSet {
    pub fn new(enabled: bool, warnings: &Warnings) -> Self {
        SnapshotSet { enabled, snaps: HashMap::new(), warnings: warnings.clone() }
    }

    pub fn count(&self) -> usize {
        self.snaps.values().filter(|s| s.is_some()).count()
    }

    pub fn map(&mut self, live: &str) -> String {
        if !self.enabled {
            return live.to_string();
        }
        let root = path_root(live);
        if root.is_empty() || root.starts_with("\\\\") {
            return live.to_string(); // network paths can't be snapshotted
        }
        let key = root.to_lowercase();
        if !self.snaps.contains_key(&key) {
            let snap = match ShadowCopy::create(&root) {
                Ok(s) => {
                    crate::log::info(&format!("Snapshot of {root} ready at {}", s.device));
                    Some(s)
                }
                Err(e) => {
                    self.warnings.add(&format!("Couldn't snapshot {root}, so files in use there may be skipped: {e}"));
                    None
                }
            };
            self.snaps.insert(key.clone(), snap);
        }
        match self.snaps.get(&key).and_then(|s| s.as_ref()) {
            Some(s) => s.map(live),
            None => live.to_string(),
        }
    }
}
