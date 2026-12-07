//! Opening image files (.vhd / .vhdx) as drives so they can be browsed in File Explorer.

use std::sync::Mutex;
use std::time::Duration;

use crate::util::{Error, Res};
use crate::win::{powershell, ps_quote};

static MOUNTED: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn mounted() -> Vec<String> {
    MOUNTED.lock().unwrap().clone()
}

/// Mounts an image read-only and returns its drive letters ("E:\").
pub fn mount(image: &str) -> Res<Vec<String>> {
    let p = ps_quote(image);
    let script = format!(
        "$img = Get-DiskImage -ImagePath {p}\n\
         if (-not $img.Attached) {{ $img = Mount-DiskImage -ImagePath {p} -Access ReadOnly -PassThru }}\n\
         Start-Sleep -Seconds 2\n\
         $parts = @($img | Get-Disk | Get-Partition)\n\
         foreach ($pt in $parts) {{ if ([int]$pt.DriveLetter -eq 0 -and $pt.Size -gt 100MB) {{ try {{ $pt | Add-PartitionAccessPath -AssignDriveLetter -ErrorAction Stop }} catch {{ }} }} }}\n\
         Start-Sleep -Seconds 1\n\
         $img | Get-Disk | Get-Partition | Where-Object {{ [int]$_.DriveLetter -ne 0 }} | ForEach-Object {{ \"$($_.DriveLetter):\\\" }}"
    );
    let out = powershell(&script, Duration::from_secs(120)).map_err(|e| Error::msg(format!("Windows couldn't mount the image: {e}")))?;
    {
        let mut m = MOUNTED.lock().unwrap();
        if !m.iter().any(|x| x.eq_ignore_ascii_case(image)) {
            m.push(image.to_string());
        }
    }
    Ok(out.lines().map(str::trim).filter(|l| l.len() == 3 && l.as_bytes()[1] == b':').map(String::from).collect())
}

pub fn unmount_all() {
    let list = MOUNTED.lock().unwrap().clone();
    for path in list {
        if let Err(e) = powershell(&format!("Dismount-DiskImage -ImagePath {} | Out-Null", ps_quote(&path)), Duration::from_secs(60)) {
            crate::log::warn(&format!("Couldn't unmount {path}: {e}"));
        }
        MOUNTED.lock().unwrap().retain(|x| x != &path);
    }
}
