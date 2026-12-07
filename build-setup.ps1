<#
    Builds the Flash Backup installer: dist\FlashBackup-Setup-<version>.exe
    (one file; run it on any Windows 10/11 PC - nothing else needs installing there).

    Needs Rust (https://rustup.rs) with the Visual Studio C++ build tools it asks for.

      BuildSetup.cmd   builds the installer
#>
param([switch]$Run)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
function Step([string]$text) { Write-Host "`n==> $text" -ForegroundColor Cyan }

Write-Host ''
Write-Host '  Flash Backup - build the installer' -ForegroundColor White

try {
    $version = (Select-String -Path (Join-Path $root 'Cargo.toml') -Pattern '^version\s*=\s*"([^"]+)"' |
        Select-Object -First 1).Matches[0].Groups[1].Value

    Step 'Checking for Rust'
    $cargo = (Get-Command cargo -ErrorAction SilentlyContinue).Source
    if (-not $cargo -and (Test-Path "$env:USERPROFILE\.cargo\bin\cargo.exe")) { $cargo = "$env:USERPROFILE\.cargo\bin\cargo.exe" }
    if (-not $cargo) {
        throw 'Rust is needed. Install it from https://rustup.rs (choose the default options), then run this again.'
    }
    Write-Host "    Using $cargo"

    Step "Building Flash Backup $version and the setup (the first build downloads crates and takes a few minutes)"
    Push-Location $root
    & $cargo build --release --workspace | Out-Host
    $code = $LASTEXITCODE
    Pop-Location
    if ($code -ne 0) { throw 'The build failed - see the errors above.' }

    Step 'Packing Flash Backup into the setup'
    $app = Join-Path $root 'build\app'
    Remove-Item $app -Recurse -Force -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force -Path $app | Out-Null
    Copy-Item (Join-Path $root 'target\release\FlashBackup.exe') $app
    $dist = Join-Path $root 'dist'
    New-Item -ItemType Directory -Force -Path $dist | Out-Null
    $setup = Join-Path $dist "FlashBackup-Setup-$version.exe"
    Remove-Item $setup -Force -ErrorAction SilentlyContinue
    $packer = Join-Path $root 'target\release\FlashBackupSetup.exe'
    # The setup normally asks for admin rights; packing doesn't need them, so skip the prompt.
    $env:__COMPAT_LAYER = 'RunAsInvoker'
    $p = Start-Process -FilePath $packer -ArgumentList @('--pack', "`"$app`"", "`"$setup`"") -Wait -PassThru -NoNewWindow
    Remove-Item Env:__COMPAT_LAYER -ErrorAction SilentlyContinue
    if ($p.ExitCode -ne 0 -or -not (Test-Path $setup)) { throw 'Packing failed.' }
    $mb = [math]::Round((Get-Item $setup).Length / 1MB, 1)

    Write-Host "`nDone: $setup ($mb MB)" -ForegroundColor Green
    Write-Host '  - double-click it to install or update Flash Backup (every older version, and Vaultline, is replaced)'
    Write-Host '  - add --silent to update without the wizard'

    if ($Run) {
        Step 'Starting the setup'
        Start-Process -FilePath $setup
    } else {
        Start-Process explorer.exe "/select,`"$setup`""
    }
}
catch {
    Write-Host "`nBuild failed: $($_.Exception.Message)" -ForegroundColor Red
    Write-Host 'Copy the errors above and send them over.'
    exit 1
}
