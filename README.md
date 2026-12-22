# Flash Backup

Backup, sync, clone and restore for Windows. It sits in the system tray and starts when you sign in. An optional background service runs your schedules from start-up, even when nobody is signed in.

Version 1.0 is a complete rewrite in Rust: one small program (`FlashBackup.exe`) is the app, the tray icon, the background service and the command line. It reads the tasks, history and backups of every earlier version (2.x and Vaultline), and its setup replaces them.

<p align="center"><img src="assets/flashbackup-256.png" width="128" alt="Flash Backup logo"></p>

![Flash Backup in dark mode](docs/screenshots/home.png)

![Flash Backup in light mode](docs/screenshots/home-light.png)

*Dark and light: Settings → Window → Appearance (Auto follows Windows).*

![Settings](docs/screenshots/settings.png)

![Flash Backup setup updating 2.1.1](docs/screenshots/setup.png)

*The setup finding an older version and updating it.*

## New in 1.1

- **New logo**, sharp at every size: title bar, Start menu, tray and installer.
- **Appearance: Auto, Light or Dark.** Auto follows Windows' setting and switches when it does.
- **Backups over 4 GB fixed.** 1.0.2's zip library wrote wrong file positions past the first 4 GB, so big backups failed their check. Fixed with a newer zip library.
- **Your earlier backups are safe if a backup fails.** Old backups are only cleared away once the new one has finished and passed its check. A zip that fails its check is removed so it can't fill the drive.
- **No endless retries.** A failing scheduled task is tried three times, then waits for its next scheduled time.
- **Faster backups.** Big files go straight into the backup (they used to be written twice), compression uses the faster zlib-rs engine, and memory use stays flat.
- **Quick check afterwards.** Checking a backup now confirms the zip's structure in seconds; reading every byte back is an option in the task.
- **Tested on every build.** Real backups (full, incremental, encrypted and one over 4 GB) are made, checked and restored by the build.

## Features

### Backup

| Type | What it does | Saved as |
|---|---|---|
| **System backup** | Windows plus the hidden partitions it needs to start, using Windows' own `wbadmin` tool. Restored from Windows Recovery. | `X:\WindowsImageBackup` |
| **Disk backup** | Every partition on a disk, including hidden ones. | A folder of `.vhd` images plus `layout.json` |
| **Partition backup** | One partition or drive letter. | A folder with one `.vhd` image |
| **File backup** | Any mix of files, folders and whole drives. | `.zip` |
| **Outlook backup** | Outlook `.pst`/`.ost` data files and email signatures, read while Outlook is open. | `.zip` |
| **Email backup** | Every message in an IMAP mailbox (Gmail, Outlook.com, iCloud, Yahoo, …) as `.eml` files. | `.zip` |
| **Game saves** | Found for you at every run, for every user: Saved Games, Documents\My Games, Rockstar and EA folders, Steam userdata (without screenshots), Ubisoft Connect, Minecraft worlds. Add any other folders. | `.zip` |
| **Drivers** | Every add-on driver, exported with Windows' `pnputil`. Restoring to the original location installs them again. | `.zip` |
| **Settings & Wi-Fi** | Wi-Fi networks with their passwords, and Chrome, Edge, Brave, Vivaldi and Firefox bookmarks. Restoring to the original location adds the Wi-Fi networks back. | `.zip` |

How the backups work:

- **Incremental (new in 1.0):** zip backups can save only what changed since the last run. Every now and then (you choose how often) a new full backup starts a fresh chain. Each zip is still an ordinary zip; restoring a later one pulls unchanged files from the earlier zips automatically, and clean-up never deletes a zip that a kept backup still needs.
- **Encryption (new in 1.0):** zip backups can be encrypted with AES-256. They open in 7-Zip with the password. The password is stored on the PC, protected by Windows; without it nobody can restore them.
- **Stop and carry on (new in 1.0):** pause a running backup, or stop it and keep what's done. The part saved so far can be restored, and the next run carries on from there, even after a restart.
- **Speed (new in 1.0):** compression uses every core, and in Settings you can make backups go easier on the PC or cap how fast they read. They slow down further while a game is full-screen.
- **Snapshots:** disk, partition and file backups read from Volume Shadow Copy snapshots, so files that are open are included and the copy is consistent.
- **Used space only:** disk and partition images copy only the space NTFS is actually using.
- **Mountable images:** each partition image is a standard VHD, so Windows can mount it read-only.
- **Old backups (optional):** each task has a "Delete old backups automatically" toggle. It's off by default, so every backup is kept. Turn it on and either keep the newest N, or use **smart clean-up**: keep one backup per day, week, month and year (for example 7 daily, 4 weekly, 12 monthly, 2 yearly).

Task options (in each task's editor):

- **When:** only by hand, every day, on chosen days, every few hours, **when the PC is idle** for a while, or **when Windows shuts down** (needs the background service; a backup that's still running when Windows can't wait any longer carries on next time).
- **Network folders:** save to `\\server\share` with a user name and password for the share (the service runs as Windows itself, so it needs them).
- **Also run when the backup drive is plugged in**, with a minimum gap between runs.
- **Check the backup straight after it finishes:** reads it back to confirm nothing is damaged.
- **Low priority:** Windows' background mode for CPU and disk, so games and apps stay smooth.
- **Run a command before and after**, for example to stop and restart Plex. `%FLASHBACKUP_STATUS%` holds the result; output goes in the log.

### Sync

Sync copies plain files; nothing is zipped.

- **Basic sync:** copies new and changed files from a source folder to a target folder.
- **Real-time sync:** watches the source and copies changes within a few seconds. It can also copy deletions.
- **Mirror sync:** makes the target an exact copy of the source, deleting anything extra.
- **Two-way sync:** keeps two folders in step whichever one changes. Deletions are followed. If the same file changes on both sides, both versions are kept as "(conflict …)" copies.

### Clone

- **System clone:** copies the Windows disk to another disk, for example a new SSD.
- **Disk clone:** copies every partition from one disk to another.
- **Partition clone:** copies one partition over another of the same size or larger.

### Partitions

A GParted-style view of every disk: a coloured bar per disk shows each partition, its used space, and any unallocated space. Click a block to act on it:

- **Create** a partition in unallocated space (NTFS, exFAT or FAT32, with a name and drive letter).
- **Move / resize:** slide a partition left or right into free space and grow or shrink it at the same time. This is something Windows' Disk Management can't do.
  - The data is copied block by block in the safe direction, then the partition table and boot sector are updated.
  - Only NTFS partitions can change size. Other file systems can be moved but keep their size.
- **Resize**, **Format**, **Delete**, **Rename**.
- **Change / remove drive letter**.
- **Check** for errors and **Repair**.
- **Disk set-up:** initialise a new disk (GPT or MBR), convert an empty disk between GPT and MBR, or bring an offline disk online.

Limits:
- Windows' start-up partitions (EFI and Microsoft reserved) can't be changed.
- The running Windows partition can be resized, renamed and checked, but not moved, formatted or deleted. Moving it would need Windows to be shut down, which is what GParted Live and similar boot discs are for.
- **Moving rewrites the whole partition.** Back it up first and keep the PC plugged in: if power is lost mid-move, the partition is lost.

None of this uses GParted's code. It's written for Windows from scratch, so Flash Backup isn't bound by GParted's GPL licence.

### Restore

- **Preview (new in 1.0):** look at pictures and text files inside a backup before restoring them.
- **Find a file in every backup:** type part of a name and see every saved copy across all your zip backups, newest first, then restore that version to where it came from or to another folder.
- Browse or search inside zip backups, tick what you want, and restore it to the original place or another folder.
- **Explore** mounts disk and partition images (and system backups) read-only in File Explorer so you can copy files out.
- Restore a partition image over any partition that isn't running Windows.
- Restore a whole disk image onto another disk.

### Tools

| Tool | What it does |
|---|---|
| Create bootable media | Opens Windows' Recovery Drive tool to make a recovery USB. |
| Recovery environment | Shows whether Windows Recovery is turned on and lets you restart into it. |
| Explore image | Mounts an image or system backup read-only in File Explorer. |
| Check image | Re-reads a backup and confirms it isn't damaged: CRC check for zips, SHA-256 check for images. After a backup, a quick structural check runs by default (seconds); the full read-back is an option per task. |
| Disk wipe | Erases a disk or partition. Methods: 1 pass zeros, 1 pass random, DoD 5220.22-M (3 passes), DoD 5220.22-M ECE (7), Gutmann (35), or a custom number of passes (1–35). |
| Wipe free space | Overwrites a drive's empty space with any of the wipe methods above (and, on NTFS, unused file records) so deleted files can't be recovered. Existing files aren't touched. Fill files are removed afterwards, and again at next start if Flash Backup was stopped mid-way. |
| Secure delete files | Shreds chosen files and folders: overwrites them in place with the chosen passes (including cluster slack), renames them to random names, empties and deletes them. Windows, Program Files, whole drives and user profiles are refused. On SSDs this can't be guaranteed; see the in-app note. |
| Temp & history cleaner | Scans, then removes temp files, Windows Update downloads, error reports, thumbnail and shader caches, recent items, Run/Explorer history, the Recycle Bin, and the cache, history and cookies of Chrome, Edge, Brave, Vivaldi and Firefox, for every user. Firefox history is removed with SQL so bookmarks stay. Files in use, and browsers that are open, are skipped. Optionally each file is overwritten first with any wipe method (DoD, Gutmann, custom passes…), and Firefox history rows are zeroed inside the database. |
| Find a file in every backup | Opens the Restore page's search across all backups. |
| Windows restore points | Lists restore points, creates one, and opens Windows' System Restore to roll back. |
| Notifications | Tells you when a task completes, has warnings or fails, by email, phone push (ntfy), Discord or Telegram. Home Assistant is updated after every task: `sensor.flash_backup_last_result`, one sensor per task, and an optional webhook event for automations. Each channel has a test button. |
| Storage management | Shows each backup drive's free space and how much each task uses. |
| View logs | Shows Flash Backup's log, one file per day. |
| Phone status page (new in 1.0) | An optional read-only page on your home network showing what's running, the last results and what's next. Open it on your phone. |
| Updates (new in 1.0) | Checks GitHub for a newer release every few hours and downloads it in the background. You're only told when there is one (a pop-up, a banner and a blue dot); it installs when you say so, or by itself when the PC is idle if you turn that on. |
| Import / export settings | Copies your tasks to another PC. Passwords aren't exported. |
| Create portable version | Copies Flash Backup to a USB stick. The copy keeps its own settings next to it. |

## Requirements

- Windows 10 or 11, 64-bit. Nothing else needs installing: it's one self-contained program.
- System backups need Windows **Pro, Enterprise or Education**, because Home doesn't include `wbadmin`. On Home, use a disk backup.
- Flash Backup asks for **administrator rights** when you open it. Snapshots, disk imaging and cloning all need them. When it starts with Windows it uses a scheduled task, so there's no prompt then.

## Install

**FlashBackup-Setup-1.1.1.exe** is a normal Windows installer:

- Welcome, Location, Options, Install and Finish steps.
- Options: background service, start in the tray at sign-in, Start menu and desktop shortcuts.
- It finds **any earlier Flash Backup** (the 2.x versions included, even though their numbers are higher, from this setup, the earlier Inno setup or Install.cmd) or **Vaultline**, closes everything, stops the service, removes the old program files and installs 1.0 in their place. Your tasks, history and backups are kept; Vaultline's are moved across.
- It adds an uninstaller to *Settings → Apps*.
- `FlashBackup-Setup-1.1.1.exe --silent` updates without the wizard, keeping your choices.

### Making the installer

Double-click **BuildSetup.cmd**. It makes `dist\FlashBackup-Setup-<version>.exe`. It needs **Rust** (<https://rustup.rs>).

Or on GitHub: `.github/workflows/build-installer.yml` builds the installer on every push (download it from the run's **Artifacts**). Push a tag such as `v1.0.0` to publish it as a release.

## Command line

```
FlashBackup run "Task name" [--full]   start a task (--full forces a full backup)
FlashBackup list                       list tasks and when they next run
FlashBackup status                     what's running now
FlashBackup cancel                     stop what's running
```

Open Terminal or Command Prompt as administrator for these: tasks can only be controlled with administrator rights.

### The background service (optional)

Install or remove it at any time from **Settings → Background service**.

| | Without the service | With the service |
|---|---|---|
| Who runs tasks | The Flash Backup app | The *Flash Backup* service (`FlashBackup.exe --service`) |
| When scheduled tasks and real-time syncs run | Only while the app is open (it opens when you sign in) | From the moment Windows starts, even when nobody is signed in |
| Exiting the tray app | Stops scheduled tasks | Doesn't affect backups |

## Where things live

| What | Where |
|---|---|
| Program | `C:\Program Files\Flash Backup` |
| Tasks, history, settings | `C:\ProgramData\Flash Backup` |
| Logs (one file per day, kept 30 days) | `C:\ProgramData\Flash Backup\logs` |
| Zip backups | `<destination>\<task name>\<task name>_2026-10-13_02-00-00.zip` (`…_inc.zip` for incremental ones) |
| Disk and partition images | `<destination>\<task name>\<task name>_2026-10-13_02-00-00\partition1.vhd …` |
| System backups | `<drive>\WindowsImageBackup\<PC name>` |

## Important notes

> **Clone, partition and disk restore, wipe, and partition moving overwrite disks.** They were written carefully and include safety checks:
> - they refuse the Windows disk;
> - they refuse the disk holding the backup;
> - they refuse a target that's too small;
> - you must type ERASE to confirm.
>
> They haven't been tested on real hardware yet, so **try them on a spare disk first.**

- Full backups are complete, standalone copies; incremental ones need the earlier zips of their chain. Make sure the destination has room for the number of copies you keep.
- Partitions larger than 2 TB can't be imaged yet (a limit of the VHD format used). Back them up with a file backup.
- Restoring over the running Windows partition isn't possible. To roll Windows back, use a system backup (restored from Windows Recovery), or restore a disk image onto the disk from another PC.
- After a clone or restore onto a larger disk, use Disk Management to extend the last partition into the extra space.
- When a clone keeps the original disk IDs (needed to start Windows from the copy), disconnect the original disk before starting from the clone.
- Email backups need an **app password** for Gmail, Outlook.com, iCloud and Yahoo. To avoid duplicates, Gmail's "All Mail" folder is skipped unless you list it.
- OneDrive "online-only" files are skipped because they aren't stored on the PC.

## Uninstall

*Settings → Apps → Flash Backup → Uninstall*. It removes the program, the background service, start-up entry and shortcuts. Tick "Also remove my tasks, history and logs" to delete `C:\ProgramData\Flash Backup` too. **Your backups and synced folders are never deleted.**

## Project layout

```
app/src/main.rs        Command line and switches (--service, --tray, --install-service …)
app/src/engine/        Scheduler, zip backups (incremental, AES), restore, sync, email, system image,
                       VSS snapshots, retention, notifications, updater
app/src/disk/          Disk layout and raw I/O, VHD images, clone/restore/wipe, partitions, cleaner
app/src/gui/           The window (egui): pages, task editor, tray icon and progress pop-up
app/src/api.rs         Local API the app, command line and phone status page use
app/src/service.rs     The Windows service
setup/                 The installer and uninstaller (Rust, egui)
assets/                Logo and icons
build-setup.ps1        Builds everything and packs FlashBackup.exe into the setup
```

When the service isn't installed, the app runs the engine itself. When it is installed, the app talks to the service through a local API on `127.0.0.1` that needs a key only administrators can read.

### Credits

The free-space wipe and clean-up tools use the same general techniques as [BleachBit](https://www.bleachbit.org/) (GPL v3). No BleachBit code is included; Flash Backup's versions are written from scratch.
