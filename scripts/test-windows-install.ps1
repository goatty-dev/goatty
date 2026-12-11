# Test the Windows release packages on a clean machine (release.yml's
# test-windows job; it changes the user's PATH, Start Menu and goatty install,
# so don't run it on your own computer):
#   1. the portable .zip runs from wherever it's extracted, carries
#      Microsoft's ConPTY (#356), and its GUI draws its first window;
#   2. the MSI upgrades an older install while that install's goattyd is
#      running (it must stop it, without asking for a reboot) and replaces it
#      instead of installing a second copy;
#   3. the installed goatty works (its GUI too), has the bundled ConPTY, is on
#      PATH, has its Start Menu and desktop shortcuts and handles goatty://
#      links (#535);
#   4. uninstalling removes all of it;
#   5. DESKTOPSHORTCUT=0 skips the desktop shortcut, and an upgrade keeps that.
param(
    [Parameter(Mandatory)] [string]$Packages,
    [Parameter(Mandatory)] [string]$UpgradeTest
)
$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$root = Resolve-Path (Join-Path $PSScriptRoot "..")
$version = (Select-String -Path (Join-Path $root Cargo.toml) -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$upgradeCode = "{DCFDA8F6-615A-4ABF-9125-1EE2ABE2A257}" # packaging/windows/goatty.wxs
$dir = Join-Path $env:LOCALAPPDATA "Programs\goatty"
$shortcut = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\goatty.lnk"
$desktopShortcut = Join-Path ([Environment]::GetFolderPath("Desktop")) "goatty.lnk"
$scheme = "HKCU:\Software\Classes\goatty"

# scripts/fetch-conpty.ps1's files, beside goatty.exe and goattyd.exe.
$conpty = "conpty.dll", "x64\OpenConsole.exe", "arm64\OpenConsole.exe", "LICENSE-ConPTY.txt"

function Check-ConPty($in) {
    foreach ($f in $conpty) {
        if (-not (Test-Path (Join-Path $in $f))) { throw "no $f in $in" }
    }
    $sig = Get-AuthenticodeSignature (Join-Path $in "conpty.dll")
    if ($sig.Status -ne "Valid" -or $sig.SignerCertificate.Subject -notmatch 'CN=Microsoft Corporation') {
        throw "conpty.dll in $in isn't signed by Microsoft: $($sig.Status) $($sig.SignerCertificate.Subject)"
    }
    Write-Output "${in}: bundled ConPTY ok"
}

function Step($text) { Write-Output "`n=== $text" }

# Runs a binary and returns its output; goatty.exe (GUI subsystem) only
# writes to inherited handles, so always through a pipe.
function Run($exe) {
    $out = & $exe @args 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0) { throw "$exe $args exited with $LASTEXITCODE`n$out" }
    $out.Trim()
}

function Check-Version($exe, $name) {
    $got = Run $exe --version
    if ($got -ne "$name $version") { throw "$exe --version says '$got', expected '$name $version'" }
    Write-Output "${exe}: $got"
}

# Extra arguments are MSI properties (NAME=VALUE).
function Msiexec($verb, $msi) {
    $log = "$msi.$verb.log"
    $p = Start-Process msiexec.exe -ArgumentList (@("/$verb", "`"$msi`"", "/qn", "/norestart", "/l*v", "`"$log`"") + $args) -Wait -PassThru
    # 3010: succeeded, but a file was in use and needs a reboot to be replaced.
    if ($p.ExitCode -ne 0) {
        Get-Content $log -Tail 120
        throw "msiexec /$verb $msi exited with $($p.ExitCode)"
    }
    Write-Output "msiexec /$verb ${msi}: ok"
}

# Product codes of the installed MSIs with goatty's UpgradeCode. PowerShell
# unrolls what a function returns, so callers wrap it in @().
function Installed-Products {
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $installer.RelatedProducts($upgradeCode)
}

# goatty --smoke-test in its own sandbox (scripts/gui-smoke.ps1), in a child
# PowerShell so the sandbox's environment stays there.
function Check-Gui($exe) {
    & pwsh -NoProfile -File (Join-Path $PSScriptRoot "gui-smoke.ps1") -Goatty $exe
    if ($LASTEXITCODE -ne 0) { throw "$exe didn't draw its first window" }
}

function Start-Goattyd {
    $p = Start-Process (Join-Path $dir "goattyd.exe") -WindowStyle Hidden -PassThru
    $deadline = (Get-Date).AddSeconds(20)
    while ($true) {
        & (Join-Path $dir "goattyd.exe") list *> $null
        if ($LASTEXITCODE -eq 0) { break }
        if ($p.HasExited) { throw "goattyd exited with $($p.ExitCode)" }
        if ((Get-Date) -gt $deadline) { throw "goattyd didn't start listening" }
        Start-Sleep -Milliseconds 200
    }
    Write-Host "goattyd running (pid $($p.Id))"
    $p
}

Step "portable archive"
$zip = Get-ChildItem $Packages -Filter "goatty-$version-x86_64-windows.zip" | Select-Object -First 1
if (-not $zip) { throw "no goatty-$version-x86_64-windows.zip in $Packages" }
$portable = Join-Path ([IO.Path]::GetTempPath()) "goatty-portable"
Expand-Archive $zip.FullName $portable -Force
$pdir = Join-Path $portable "goatty-$version-x86_64-windows"
Check-Version (Join-Path $pdir "goatty.exe") goatty
Check-Version (Join-Path $pdir "goattyd.exe") goattyd
foreach ($r in "goattyd-x86_64-linux", "goattyd-aarch64-linux", "goattyd-x86_64-macos", "goattyd-aarch64-macos") {
    if (-not (Test-Path (Join-Path $pdir "remote\$r"))) { throw "the archive has no remote\$r" }
}
Check-ConPty $pdir
Check-Gui (Join-Path $pdir "goatty.exe")
Check-Version (Get-ChildItem $Packages -Filter "goattyd-x86_64-windows.exe").FullName goattyd

Step "install an older version and start its goattyd"
if (Test-Path $scheme) { throw "$scheme exists before any install" }
$old = (Get-ChildItem $UpgradeTest -Filter "*.msi" | Select-Object -First 1).FullName
$new = (Get-ChildItem $Packages -Filter "goatty-$version-x86_64-windows.msi" | Select-Object -First 1).FullName
Msiexec i $old
$daemon = Start-Goattyd

Step "upgrade"
Msiexec i $new
if (-not $daemon.WaitForExit(10000)) { throw "the upgrade didn't stop the running goattyd" }
$products = @(Installed-Products)
if ($products.Count -ne 1) { throw "expected one installed goatty, found $($products.Count): $products" }
Write-Output "installed: $products"

Step "installed files"
Check-Version (Join-Path $dir "goatty.exe") goatty
Check-Version (Join-Path $dir "goattyd.exe") goattyd
foreach ($r in "goattyd-x86_64-linux", "goattyd-aarch64-linux", "goattyd-x86_64-macos", "goattyd-aarch64-macos") {
    if (-not (Test-Path (Join-Path $dir "remote\$r"))) { throw "no remote\$r installed" }
}
Check-ConPty $dir
Check-Gui (Join-Path $dir "goatty.exe")
$completions = Run (Join-Path $dir "goatty.exe") completions powershell
if ($completions -notmatch "Register-ArgumentCompleter") { throw "goatty completions powershell printed no completer" }

function Check-Shortcut($path) {
    if (-not (Test-Path $path)) { throw "no shortcut at $path" }
    $shell = New-Object -ComObject Shell.Application
    $lnk = $shell.Namespace((Split-Path $path)).ParseName((Split-Path $path -Leaf))
    $aumid = $lnk.ExtendedProperty("System.AppUserModel.ID")
    if ($aumid -ne "dev.goatty.goatty") { throw "$path's AppUserModel.ID is '$aumid', expected dev.goatty.goatty" }
    Write-Output "shortcut: $path ($aumid)"
}

# The goatty:// URL scheme, as browsers look it up (docs/links.md).
function Check-Scheme {
    if (-not (Test-Path $scheme)) { throw "goatty:// isn't registered: no $scheme" }
    $key = Get-Item $scheme
    if ($key.GetValue("") -ne "URL:goatty") { throw "$scheme's default value is '$($key.GetValue(''))'" }
    if ($null -eq $key.GetValue("URL Protocol")) { throw "$scheme has no 'URL Protocol' value" }
    $exe = Join-Path $dir "goatty.exe"
    $icon = (Get-Item "$scheme\DefaultIcon").GetValue("")
    if ($icon -ne "`"$exe`",0") { throw "$scheme\DefaultIcon is '$icon'" }
    $command = (Get-Item "$scheme\shell\open\command").GetValue("")
    if ($command -ne "`"$exe`" open `"%1`"") { throw "$scheme\shell\open\command is '$command'" }
    Write-Output "goatty:// opens with: $command"
}

Step "PATH, shortcuts and the goatty:// scheme"
$userPath = [Environment]::GetEnvironmentVariable("PATH", "User")
Write-Output "user PATH: $userPath"
if (-not ($userPath -split ";" | Where-Object { $_.TrimEnd("\") -eq $dir })) { throw "$dir isn't on the user's PATH" }
Check-Shortcut $shortcut
Check-Shortcut $desktopShortcut
Check-Scheme

Step "uninstall"
$daemon = Start-Goattyd
Msiexec x $new
if (-not $daemon.WaitForExit(10000)) { throw "uninstalling didn't stop the running goattyd" }
if (Test-Path $dir) { throw "$dir is still there: $(Get-ChildItem -Recurse $dir)" }
if (Test-Path $shortcut) { throw "the Start Menu shortcut is still there" }
if (Test-Path $desktopShortcut) { throw "the desktop shortcut is still there" }
if (Test-Path $scheme) { throw "goatty:// is still registered: $scheme is still there" }
$userPath = [Environment]::GetEnvironmentVariable("PATH", "User")
if ($userPath -and ($userPath -split ";" | Where-Object { $_.TrimEnd("\") -eq $dir })) { throw "$dir is still on the user's PATH" }
if (@(Installed-Products).Count -ne 0) { throw "goatty is still registered as installed" }

Step "without a desktop shortcut, kept by an upgrade"
Msiexec i $old DESKTOPSHORTCUT=0
if (Test-Path $desktopShortcut) { throw "DESKTOPSHORTCUT=0 made a desktop shortcut" }
Msiexec i $new
if (Test-Path $desktopShortcut) { throw "the upgrade made a desktop shortcut the first install left out" }
Check-Shortcut $shortcut
Msiexec x $new
if (@(Installed-Products).Count -ne 0) { throw "goatty is still registered as installed" }
Write-Output "`nall good"
