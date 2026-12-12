# goatty's built-in Starship plugin for PowerShell (PS 7 and Windows PowerShell 5.1).
# goatty generates starship.toml from the prompt settings (starship-plain.toml without
# Nerd Font icons for other terminals); your own config wins when prefer_user_config is on.

$_goatty_user_starship = [System.IO.Path]::Combine([System.IO.Path]::Combine($HOME, '.config'), 'starship.toml')
if (($goatty_settings['prefer_user_config'] -ne 'true') -or ([string]::IsNullOrEmpty($env:STARSHIP_CONFIG) -and (-not [System.IO.File]::Exists($_goatty_user_starship)))) {
    $env:STARSHIP_CONFIG = [System.IO.Path]::Combine($global:_goatty_dir, $global:_goatty_starship_toml)
}

# Keep Starship quiet when a module times out under load unless the user overrides it.
if ([string]::IsNullOrEmpty($env:STARSHIP_LOG)) {
    $env:STARSHIP_LOG = 'error'
}

$_goatty_ss_cfg = if ([string]::IsNullOrEmpty($env:STARSHIP_CONFIG)) { $_goatty_user_starship } else { $env:STARSHIP_CONFIG }
$_goatty_ss_key = 'none'
if ([System.IO.File]::Exists($_goatty_ss_cfg)) {
    $fi = [System.IO.FileInfo]::new($_goatty_ss_cfg)
    if ($fi.Exists) {
        $_goatty_ss_key = "$($fi.FullName):$($fi.Length):$($fi.LastWriteTimeUtc.Ticks)"
    }
}

# Bake the static continuation prompt into the cached init script so shell
# startup doesn't spawn `starship.exe prompt --continuation` (~250-350 ms) on
# every single tab/window, and replace the pipeline-heavy Get-Random session key.
$_goatty_ss_transform = {
    param([string]$code, [string]$bin)
    $contRx = '(?s)Set-PSReadLineOption\s+-ContinuationPrompt\s*\(\s*Invoke-Native\s+-Executable\s+[^\r\n]+-Arguments\s+@\(\s*"prompt"\s*,\s*"--continuation"\s*\)\s*\)'
    if ([regex]::IsMatch($code, $contRx)) {
        try {
            $contOut = (& $bin prompt --continuation 2>$null) -join "`n"
            $contEsc = $contOut.Replace("'", "''")
            $code = [regex]::Replace($code, $contRx, "Set-PSReadLineOption -ContinuationPrompt '$contEsc'")
        } catch {}
    }
    $randRx = '\-join\s*\(\(48\.\.57\)\s*\+\s*\(65\.\.90\)\s*\+\s*\(97\.\.122\)\s*\|\s*Get-Random\s+-Count\s+16\s*\|\s*ForEach-Object\s*\{\s*\[char\]\$_\s*\}\)'
    if ([regex]::IsMatch($code, $randRx)) {
        $code = [regex]::Replace($code, $randRx, "[System.Guid]::NewGuid().ToString('N').Substring(0, 16)")
    }
    # Avoid auto-importing Microsoft.PowerShell.Management/Utility on prompt #1.
    $code = $code.Replace('$cwd = Get-Location', '$cwd = $ExecutionContext.SessionState.Path.CurrentLocation')
    $code = $code.Replace('Test-Path function:Invoke-Starship-PreCommand', '$ExecutionContext.SessionState.InvokeProvider.Item.Exists(''Function:Invoke-Starship-PreCommand'')')
    $code = $code.Replace('Test-Path function:Invoke-Starship-TransientFunction', '$ExecutionContext.SessionState.InvokeProvider.Item.Exists(''Function:Invoke-Starship-TransientFunction'')')
    $psiRx = '(?s)\$startInfo\s*=\s*New-Object\s+System\.Diagnostics\.ProcessStartInfo\s+-ArgumentList\s+\$Executable\s+-Property\s*@\{.*?\};'
    if ([regex]::IsMatch($code, $psiRx)) {
        $psiFast = '$startInfo = [System.Diagnostics.ProcessStartInfo]::new($Executable); $startInfo.StandardOutputEncoding = [System.Text.Encoding]::UTF8; $startInfo.RedirectStandardOutput = $true; $startInfo.RedirectStandardError = $true; $startInfo.CreateNoWindow = $true; $startInfo.UseShellExecute = $false;'
        $code = [regex]::Replace($code, $psiRx, $psiFast)
    }
    return $code
}

$_goatty_ss_file = _goatty_cached_init -Name 'starship' -Extra $_goatty_ss_key -Command 'starship' -Arguments @('init', 'powershell', '--print-full-init') -Transform $_goatty_ss_transform
if (-not [string]::IsNullOrEmpty($_goatty_ss_file) -and [System.IO.File]::Exists($_goatty_ss_file)) {
    . $_goatty_ss_file
} elseif (-not [string]::IsNullOrEmpty($global:_goatty_init_code)) {
    Invoke-Expression $global:_goatty_init_code
    $global:_goatty_init_code = $null
}

# Transient prompt: shrink older prompts to a single character once a command runs.
# Handled by goatty's shared Enter handler and prompt wrapper (init.ps1 / integration.ps1)
# so expansions, transient redraw, and OSC 133;C cooperate without clobbering Enter.
if ($global:_goatty_prompt_transient) {
    $global:_goatty_transient_active = $true
}

foreach ($_v in @('_goatty_user_starship', '_goatty_ss_cfg', '_goatty_ss_key', '_goatty_ss_transform', '_goatty_ss_file')) { $ExecutionContext.SessionState.PSVariable.Remove($_v) }
