//! Update checks: looks at the GitHub releases, downloads a newer setup in the background and
//! checks it, then waits for the user to say "Install".

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Local;
use serde::Deserialize;
use sha2::Digest;

use crate::model::UpdateState;
use crate::util::*;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    published_at: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: i64,
    /// "sha256:…" (GitHub adds this to release files).
    #[serde(default)]
    digest: Option<String>,
}

pub fn updates_dir() -> PathBuf {
    data_dir().join("updates")
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(60))
        .user_agent(&format!("FlashBackup/{VERSION}"))
        .build()
}

fn newer(tag: &str) -> Option<semver::Version> {
    let v = semver::Version::parse(tag.trim().trim_start_matches(['v', 'V'])).ok()?;
    let mine = semver::Version::parse(VERSION).ok()?;
    (v > mine).then_some(v)
}

/// Checks GitHub and, when `download` is on, fetches the new setup. Updates `state` as it goes.
pub fn check(state: &Arc<Mutex<UpdateState>>, download: bool) -> Res<()> {
    let url = format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest");
    let result = agent().get(&url).set("Accept", "application/vnd.github+json").call();
    {
        let mut s = state.lock().unwrap();
        s.last_checked = Some(Local::now());
    }
    let rel: Release = match result {
        Ok(r) => r.into_json().map_err(|e| Error::msg(format!("Unexpected answer from GitHub: {e}")))?,
        Err(ureq::Error::Status(404, _)) => {
            // No releases yet, or the project isn't public.
            let mut s = state.lock().unwrap();
            s.last_error = None;
            s.available = None;
            return Ok(());
        }
        Err(e) => {
            let msg = format!("Couldn't check for updates: {e}");
            state.lock().unwrap().last_error = Some(msg.clone());
            return Err(Error::msg(msg));
        }
    };
    if rel.draft || rel.prerelease {
        return Ok(());
    }
    let Some(version) = newer(&rel.tag_name) else {
        let mut s = state.lock().unwrap();
        s.available = None;
        s.ready_file = None;
        s.last_error = None;
        return Ok(());
    };
    let asset = rel
        .assets
        .iter()
        .find(|a| a.name.to_lowercase().starts_with("flashbackup-setup") && a.name.to_lowercase().ends_with(".exe"))
        .ok_or_else(|| Error::msg("The new release has no setup file."))?;
    {
        let mut s = state.lock().unwrap();
        s.available = Some(version.to_string());
        s.release_notes = rel.body.trim().to_string();
        s.release_date = rel.published_at.get(..10).unwrap_or("").to_string();
        s.size = asset.size;
        s.last_error = None;
    }
    if !download {
        return Ok(());
    }
    let dir = updates_dir();
    std::fs::create_dir_all(&dir)?;
    let target = dir.join(&asset.name);
    if state.lock().unwrap().ready_file.as_deref() == Some(&*target.to_string_lossy()) && target.exists() {
        return Ok(());
    }
    // Remove older downloads.
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        if e.path() != target {
            let _ = std::fs::remove_file(e.path());
        }
    }
    state.lock().unwrap().downloading = true;
    let r = download_file(&asset.browser_download_url, &target, asset.digest.as_deref());
    let mut s = state.lock().unwrap();
    s.downloading = false;
    match r {
        Ok(()) => {
            crate::log::info(&format!("Update {version} downloaded to {}", target.display()));
            s.ready_file = Some(target.to_string_lossy().to_string());
            Ok(())
        }
        Err(e) => {
            try_delete(&target);
            s.last_error = Some(e.message.clone());
            Err(e)
        }
    }
}

/// True only when GitHub lists a SHA-256 for the file and it's this one.
fn matches_checksum(got: &str, digest: Option<&str>) -> bool {
    digest.and_then(|d| d.strip_prefix("sha256:")).is_some_and(|d| d.len() == 64 && d.eq_ignore_ascii_case(got))
}

fn download_file(url: &str, target: &std::path::Path, digest: Option<&str>) -> Res<()> {
    let resp = agent().get(url).call().map_err(|e| Error::msg(format!("Download failed: {e}")))?;
    let mut reader = resp.into_reader();
    let part = target.with_extension("part");
    let mut out = std::fs::File::create(&part)?;
    let mut hasher = sha2::Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n])?;
    }
    out.flush()?;
    drop(out);
    let got = hex::encode(hasher.finalize());
    if !matches_checksum(&got, digest) {
        try_delete(&part);
        bail!("The downloaded update didn't match its checksum, so it was thrown away.");
    }
    std::fs::rename(&part, target)?;
    Ok(())
}

/// Starts the downloaded setup silently. It stops Flash Backup, replaces the files and starts
/// everything again (including the tray app for the signed-in user).
pub fn install(state: &Arc<Mutex<UpdateState>>) -> Res<()> {
    let file = state.lock().unwrap().ready_file.clone().ok_or_else(|| Error::msg("No update is ready to install."))?;
    if !std::path::Path::new(&file).exists() {
        state.lock().unwrap().ready_file = None;
        bail!("The downloaded update is missing. Check for updates again.");
    }
    state.lock().unwrap().installing = true;
    crate::log::info(&format!("Installing update from {file}"));
    crate::win::spawn_detached(&file, &["--silent", "--relaunch"])
}

#[cfg(test)]
mod tests {
    use super::matches_checksum;

    #[test]
    fn a_download_needs_the_right_checksum() {
        let h = "ab".repeat(32);
        assert!(matches_checksum(&h, Some(&format!("sha256:{}", h.to_uppercase()))));
        assert!(!matches_checksum(&h, Some(&format!("sha256:{}", "cd".repeat(32)))));
        assert!(!matches_checksum(&h, None));
        assert!(!matches_checksum("", Some("sha256:")));
    }
}
