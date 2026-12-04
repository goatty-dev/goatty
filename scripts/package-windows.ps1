# Package a Windows dist build into OutDir (default dist\): the portable
# archive goatty-<version>-x86_64-windows.zip, the per-user installer
# goatty-<version>-x86_64-windows.msi (packaging/windows/goatty.wxs) and
# goattyd-x86_64-windows.exe for remote Windows hosts. The .zip and the MSI
# carry Microsoft's ConPTY beside goatty.exe and goattyd.exe (#356); the
# standalone goattyd doesn't, and uses the in-box ConPTY unless conpty.dll and
# its OpenConsole.exe folders are put beside it. release.yml runs this;
# locally (PowerShell 7, WiX 5 with the Util and UI extensions, see release.yml):
#   cargo build --profile dist --locked -p goatty-app -p goatty-daemon
#   pwsh scripts/fetch-conpty.ps1 -OutDir target\dist
#   # goattyds for remote hosts in remote\: goattyd-<arch>-linux (static) and
#   # goattyd-<arch>-macos (see release.yml)
#   pwsh scripts/package-windows.ps1
# -MsiVersion builds only the MSI, with another version (release.yml's
# upgrade test).
param(
    [string]$OutDir = "dist",
    [string]$MsiVersion = ""
)
$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest
$PSNativeCommandUseErrorActionPreference = $true

$root = Resolve-Path (Join-Path $PSScriptRoot "..")
Set-Location $root
$bin = "target\dist"

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$arch, $wixArch = switch ($env:PROCESSOR_ARCHITECTURE) {
    "AMD64" { "x86_64", "x64" }
    "ARM64" { "aarch64", "arm64" }
    default { throw "unsupported architecture: $env:PROCESSOR_ARCHITECTURE" }
}

foreach ($b in "goatty", "goattyd") {
    $exe = Join-Path $bin "$b.exe"
    if (-not (Test-Path $exe)) {
        throw "missing $exe; build with: cargo build --profile dist --locked -p goatty-app -p goatty-daemon"
    }
    # Through a pipe: goatty.exe is a GUI-subsystem binary and only writes to
    # inherited handles.
    $got = (& $exe --version | Out-String).Trim()
    if ($got -ne "$b $version") { throw "$exe --version says '$got', expected '$b $version'" }
}
# What scripts/fetch-conpty.ps1 puts beside the binaries.
$conpty = @("conpty.dll", "LICENSE-ConPTY.txt") + $(if ($arch -eq "x86_64") { "x64\OpenConsole.exe", "arm64\OpenConsole.exe" } else { "arm64\OpenConsole.exe" })
foreach ($f in $conpty) {
    if (-not (Test-Path (Join-Path $bin $f))) { throw "missing $bin\$f; fetch it with: pwsh scripts/fetch-conpty.ps1 -OutDir $bin" }
}
# What packaging\windows\goatty.wxs lists.
$remoteNames = "goattyd-x86_64-linux", "goattyd-aarch64-linux", "goattyd-x86_64-macos", "goattyd-aarch64-macos"
foreach ($r in $remoteNames) {
    if (-not (Test-Path (Join-Path remote $r))) { throw "missing remote\$r (goattyds for remote hosts, see release.yml)" }
}
$remotes = @($remoteNames | ForEach-Object { Get-Item (Join-Path remote $_) })

New-Item -ItemType Directory -Force $OutDir | Out-Null
$OutDir = Resolve-Path $OutDir
$name = "goatty-$version-$arch-windows"
$stage = Join-Path ([IO.Path]::GetTempPath()) "goatty-package-$PID"
$dir = Join-Path $stage $name
New-Item -ItemType Directory -Force (Join-Path $dir "remote") | Out-Null
try {
    Copy-Item "$bin\goatty.exe", "$bin\goattyd.exe", README.md, LICENSE-MIT, LICENSE-APACHE $dir
    Copy-Item $remotes.FullName (Join-Path $dir "remote")
    foreach ($f in $conpty) {
        $to = Join-Path $dir $f
        New-Item -ItemType Directory -Force (Split-Path $to) | Out-Null
        Copy-Item (Join-Path $bin $f) $to
    }

    # MSI versions are numeric: a pre-release (0.3.0-rc.1) installs as 0.3.0.
    $numeric = if ($MsiVersion) { $MsiVersion } else { $version -replace '-.*$', '' }
    $msiName = if ($MsiVersion) { "goatty-$MsiVersion-$arch-windows.msi" } else { "$name.msi" }
    wix build packaging\windows\goatty.wxs -arch $wixArch `
        -ext WixToolset.Util.wixext -ext WixToolset.UI.wixext `
        -d "Version=$numeric" -d "Source=$dir" -d "Packaging=$root\packaging\windows" `
        -o (Join-Path $OutDir $msiName)
    # The .wixpdb next to the MSI is debugging data, not a release asset.
    Remove-Item (Join-Path $OutDir "*.wixpdb") -ErrorAction SilentlyContinue
    Write-Output (Join-Path $OutDir $msiName)
    if ($MsiVersion) { return }

    $zip = Join-Path $OutDir "$name.zip"
    Remove-Item $zip -ErrorAction SilentlyContinue
    Compress-Archive -Path $dir -DestinationPath $zip
    Write-Output $zip

    $standalone = Join-Path $OutDir "goattyd-$arch-windows.exe"
    Copy-Item "$bin\goattyd.exe" $standalone
    Write-Output $standalone
}
finally {
    Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
}
