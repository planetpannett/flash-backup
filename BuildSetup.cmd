@echo off
rem Double-click to make dist\FlashBackup-Setup-<version>.exe, the Flash Backup installer.
powershell -NoProfile -ExecutionPolicy Bypass -NoExit -File "%~dp0build-setup.ps1"
