# Start the goatty GUI and check that it draws its first window
# (`goatty --smoke-test`, crates/goatty-app/src/smoke.rs). release.yml's
# test-windows job runs it on the built packages (scripts/test-windows-install.ps1),
# so a release whose app crashes on startup isn't published (docs/releasing.md).
#
#   scripts/gui-smoke.ps1 -Goatty path\to\goatty.exe [-StartMenuShortcut goatty.lnk]
#
# With -StartMenuShortcut (the installer's), a copy goes into the sandbox's
# Start Menu, and goatty must give it its App User Model ID
# (crates/goatty-app/src/start_menu.rs).
#
# Sandboxed: its own USERPROFILE/HOME, APPDATA, LOCALAPPDATA and GOATTY_SOCKET
# (set for this process and the ones it starts), so it never sees a running
# goattyd; it stops the goattyd it started.
param(
    [Parameter(Mandatory)] [string]$Goatty,
    [string]$StartMenuShortcut
)
$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$Goatty = (Resolve-Path $Goatty).Path
$goattyd = Join-Path (Split-Path $Goatty) "goattyd.exe"
$sandbox = Join-Path ([IO.Path]::GetTempPath()) "goatty-smoke-$([guid]::NewGuid().ToString('N').Substring(0, 8))"
foreach ($d in "home", "roaming", "local") { New-Item -ItemType Directory -Force (Join-Path $sandbox $d) | Out-Null }
$env:USERPROFILE = Join-Path $sandbox "home"
$env:HOME = $env:USERPROFILE
$env:APPDATA = Join-Path $sandbox "roaming"
$env:LOCALAPPDATA = Join-Path $sandbox "local"
$env:GOATTY_SOCKET = Join-Path $sandbox "goattyd.sock"
$programs = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"
if ($StartMenuShortcut) {
    New-Item -ItemType Directory -Force $programs | Out-Null
    Copy-Item $StartMenuShortcut (Join-Path $programs "goatty.lnk")
}

$out = Join-Path $sandbox "stdout.txt"
$err = Join-Path $sandbox "stderr.txt"
Write-Output "gui-smoke: $Goatty --smoke-test"
try {
    # goatty.exe is a GUI-subsystem program: started like this it writes to
    # the files, and PowerShell waits for it.
    $p = Start-Process $Goatty -ArgumentList "--smoke-test" -NoNewWindow -PassThru `
        -RedirectStandardOutput $out -RedirectStandardError $err
    # Without the handle cached, ExitCode is empty once the process is gone.
    $null = $p.Handle
    # goatty gives up by itself after 90s; this is in case even that hangs.
    $finished = $p.WaitForExit(150000)
    if (-not $finished) { $p.Kill() }
    Get-Content $out, $err -ErrorAction SilentlyContinue
    if (-not $finished) { throw "gui-smoke: goatty hung" }
    if ($p.ExitCode -ne 0) { throw "gui-smoke: goatty exited with $($p.ExitCode) before drawing its first window" }
    if ($StartMenuShortcut) {
        $lnk = (New-Object -ComObject Shell.Application).Namespace($programs).ParseName("goatty.lnk")
        $aumid = $lnk.ExtendedProperty("System.AppUserModel.ID")
        if ($aumid -ne "dev.goatty.goatty") { throw "gui-smoke: goatty left its Start Menu shortcut's AppUserModel.ID at '$aumid', expected dev.goatty.goatty" }
        Write-Output "gui-smoke: Start Menu shortcut has AppUserModel.ID $aumid"
    }
    Write-Output "gui-smoke: ok"
} finally {
    if (Test-Path $goattyd) { & $goattyd stop *> $null }
    $global:LASTEXITCODE = 0
    Remove-Item -Recurse -Force $sandbox -ErrorAction SilentlyContinue
}
