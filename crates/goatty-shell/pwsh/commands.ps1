# goatty managed PowerShell: on-demand commands and fzf process helpers.
# Loaded lazily by init.ps1 on first invocation so shell startup doesn't parse
# diagnostic/setup/fzf-invoke code on every new tab.

# Quote one argument for a Windows command line (CommandLineToArgvW rules).
function global:_goatty_win_arg([string]$s) {
    if ($s.Length -gt 0 -and $s -notmatch '[\s"]') { return $s }
    $s = [regex]::Replace($s, '(\\*)"', '$1$1\"')
    $s = [regex]::Replace($s, '(\\+)$', '$1$1')
    return '"' + $s + '"'
}

# fzf's path, looked up once (and again while it's missing).
if ($null -eq $ExecutionContext.SessionState.PSVariable.Get('global:_goatty_fzf_exe')) {
    $global:_goatty_fzf_exe = $null
}
function global:_goatty_fzf_path {
    if (-not $global:_goatty_fzf_exe) {
        $src = _goatty_which 'fzf'
        if ($src) { $global:_goatty_fzf_exe = $src }
    }
    return $global:_goatty_fzf_exe
}

# Run fzf from a PSReadLine key handler and return the lines it prints.
# Handlers run through ScriptBlock.Invoke, where `& fzf` gets a redirected
# stderr; fzf on Windows then can't draw inline (--height) and takes the
# whole screen, hiding the command line. Starting it as a process pipes only
# stdin and stdout and leaves stderr on the console. Without -InputLines fzf
# lists files itself (--walker).
function global:_goatty_fzf_invoke {
    param([string[]]$Arguments, [string[]]$InputLines)
    $exe = _goatty_fzf_path
    if (-not $exe) { return @() }
    $utf8 = [System.Text.UTF8Encoding]::new($false)
    $psi = [System.Diagnostics.ProcessStartInfo]::new($exe)
    $psi.Arguments = (@($Arguments | ForEach-Object { _goatty_win_arg $_ }) -join ' ')
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.StandardOutputEncoding = $utf8
    $psi.RedirectStandardInput = ($null -ne $InputLines)
    $psi.WorkingDirectory = (Get-Location -PSProvider FileSystem).ProviderPath
    $p = [System.Diagnostics.Process]::Start($psi)
    if ($null -ne $InputLines) {
        $bytes = $utf8.GetBytes(($InputLines -join "`n") + "`n")
        # fzf may exit (Esc) before it has read everything.
        try { $p.StandardInput.BaseStream.Write($bytes, 0, $bytes.Length) } catch {}
        try { $p.StandardInput.Close() } catch {}
    }
    $out = $p.StandardOutput.ReadToEnd()
    $p.WaitForExit()
    $p.Dispose()
    return @($out -split "`r?`n" | Where-Object { $_ -ne '' })
}

# --- Commands: goatty-status, goatty-setup, goatty-reload -------------------
function global:goatty-status {
    $keys = @($global:_goatty_state.Keys) | Sort-Object
    foreach ($k in $keys) {
        Write-Output "$k`t$($global:_goatty_state[$k])"
    }
}

function global:_goatty_outdated_tools {
    $out = [System.Collections.Generic.List[string]]::new()
    if (-not $global:_goatty_pins) { return $out }
    $binDir = $global:_goatty_bin.TrimEnd('\', '/')
    foreach ($k in ($global:_goatty_pins.Keys | Sort-Object)) {
        $v = $global:_goatty_state[$k]
        if (-not $v -or -not $v.StartsWith("ok`t")) { continue }
        $detail = $v.Substring(3)
        if (-not $detail.StartsWith($binDir, [System.StringComparison]::OrdinalIgnoreCase)) { continue }
        $ownerFile = [System.IO.Path]::Combine($binDir, '.' + [System.IO.Path]::GetFileName($detail) + '.goatty')
        if (-not [System.IO.File]::Exists($ownerFile)) { continue }
        $lines = [System.IO.File]::ReadAllLines($ownerFile)
        if ($lines.Length -ge 2 -and $lines[1].Trim() -ne $global:_goatty_pins[$k]) {
            $out.Add($k)
        }
    }
    return $out
}

function global:goatty-reload {
    $_gr_entry = [System.IO.Path]::Combine($global:_goatty_dir, 'init.ps1')
    if (-not [System.IO.File]::Exists($_gr_entry)) {
        return
    }
    # Snapshot visible functions and local variables before dot-sourcing so any
    # non-global functions, aliases, or variables defined by the user's $PROFILE,
    # profile.ps1, or plugin init scripts are promoted to global scope instead of
    # disappearing when goatty-reload returns.
    $_gr_pre_fns = [System.Collections.Hashtable]::new([System.StringComparer]::OrdinalIgnoreCase)
    foreach ($_gr_f in (Get-ChildItem -Path 'Function:' -ErrorAction SilentlyContinue)) {
        $_gr_pre_fns[$_gr_f.Name] = $_gr_f.ScriptBlock
    }
    $_gr_skip_vars = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
    foreach ($_gr_v in (Get-Variable -Scope Local -ErrorAction SilentlyContinue)) {
        [void]$_gr_skip_vars.Add($_gr_v.Name)
    }
    foreach ($_gr_auto in @('?', '^', '$', '_', 'LASTEXITCODE', 'Matches', 'foreach', 'switch', 'input', 'args', 'this', 'MyInvocation', 'PSBoundParameters', 'PSCmdlet', 'PSScriptRoot', 'PSCommandPath', 'Error', 'null', 'true', 'false', 'PWD', 'HOME', 'PID', 'Host', 'PROFILE', 'PSVersionTable', 'ExecutionContext')) {
        [void]$_gr_skip_vars.Add($_gr_auto)
    }

    . $_gr_entry

    foreach ($_gr_f in (Get-ChildItem -Path 'Function:' -ErrorAction SilentlyContinue)) {
        if ((-not $_gr_pre_fns.ContainsKey($_gr_f.Name)) -or (-not [object]::ReferenceEquals($_gr_pre_fns[$_gr_f.Name], $_gr_f.ScriptBlock))) {
            Set-Item -LiteralPath ("Function:global:" + $_gr_f.Name) -Value $_gr_f.ScriptBlock -Force -ErrorAction SilentlyContinue
        }
    }
    foreach ($_gr_a in (Get-Alias -Scope Local -ErrorAction SilentlyContinue)) {
        Set-Alias -Name $_gr_a.Name -Value $_gr_a.Definition -Scope Global -Force -ErrorAction SilentlyContinue
    }
    foreach ($_gr_v in (Get-Variable -Scope Local -ErrorAction SilentlyContinue)) {
        if ($_gr_skip_vars.Contains($_gr_v.Name) -or $_gr_v.Name.StartsWith('_goatty_') -or $_gr_v.Name.StartsWith('_gr_')) {
            continue
        }
        if (($_gr_v.Options -band [System.Management.Automation.ScopedItemOptions]::Constant) -ne 0) {
            continue
        }
        Set-Variable -Name $_gr_v.Name -Value $_gr_v.Value -Scope Global -Force -ErrorAction SilentlyContinue
    }
}

function global:goatty-setup {
    $daemon = if ([string]::IsNullOrEmpty($global:_goatty_daemon)) { 'goattyd' } else { $global:_goatty_daemon }
    if ($args.Count -ge 1 -and $args[0] -eq '--dismiss') {
        & $daemon shell dismiss
        return
    }
    if ($args.Count -eq 0) {
        $todo = [System.Collections.Generic.List[string]]::new()
        foreach ($d in $global:_goatty_setup_defaults) {
            if ($global:_goatty_state[$d] -eq 'missing' -and -not $todo.Contains($d)) {
                $todo.Add($d)
            }
        }
        foreach ($o in (_goatty_outdated_tools)) {
            if (-not $todo.Contains($o)) { $todo.Add($o) }
        }
        if ($todo.Count -eq 0) {
            & $daemon shell install
            if ($LASTEXITCODE -eq 0) { goatty-reload }
            return
        }
        & $daemon shell install -- @todo
        if ($LASTEXITCODE -eq 0) { goatty-reload }
        return
    }
    & $daemon shell install -- @args
    if ($LASTEXITCODE -eq 0) { goatty-reload }
}
