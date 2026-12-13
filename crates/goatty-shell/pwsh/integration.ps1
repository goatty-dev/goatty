# goatty shell integration for PowerShell (#278).
# Emits OSC 133 (A, B, C, D;<exit>) prompt marks, OSC 7 working directory URLs,
# checks the reload sentinel (Windows replacement for SIGURG), and binds
# OSC 7337 command-line widgets inside goatty panes.

$global:_goatty_marks = $true
if ((-not $global:_goatty_inside) -and (-not [string]::IsNullOrEmpty($env:VSCODE_SHELL_INTEGRATION))) {
    $global:_goatty_marks = $false
}

function global:_goatty_report_cwd {
    $loc = $executionContext.SessionState.Path.CurrentLocation
    if ($loc.Provider.Name -ne 'FileSystem') { return }
    $p = $loc.ProviderPath.Replace('\', '/')
    if (-not $p.StartsWith('/')) { $p = "/$p" }
    # Percent-encode bytes outside the URL-safe path set.
    $sb = [System.Text.StringBuilder]::new()
    $bytes = [System.Text.Encoding]::UTF8.GetBytes($p)
    foreach ($b in $bytes) {
        $ch = [char]$b
        if (($b -ge 0x41 -and $b -le 0x5A) -or ($b -ge 0x61 -and $b -le 0x7A) -or ($b -ge 0x30 -and $b -le 0x39) -or $ch -eq '/' -or $ch -eq '.' -or $ch -eq '_' -or $ch -eq '~' -or $ch -eq '-' -or $ch -eq ':') {
            [void]$sb.Append($ch)
        } else {
            [void]$sb.AppendFormat('%{0:X2}', $b)
        }
    }
    $hostName = $env:COMPUTERNAME
    if ([string]::IsNullOrEmpty($hostName)) { $hostName = [System.Net.Dns]::GetHostName() }
    $esc = [char]27
    [Console]::Write("$esc]7;file://$hostName$($sb.ToString())$esc\")
}

function global:_goatty_check_reload {
    $sentinel = $global:_goatty_reload_sentinel
    if ([string]::IsNullOrEmpty($sentinel) -or -not [System.IO.File]::Exists($sentinel)) { return }
    try {
        $val = [System.IO.File]::ReadAllText($sentinel).Trim()
        if ($val -ne $global:_goatty_reload_seen) {
            $global:_goatty_reload_seen = $val
            goatty-reload
        }
    } catch {}
}

# Wrap the active prompt (Starship or goatty's fallback) without clobbering it.
# Guard against double-wrapping on `goatty-reload`.
if (($null -eq $global:_goatty_inner_prompt_fn) -or ($function:prompt.ToString() -notlike '*_goatty_prompt_wrapper*' -and $function:prompt.ToString() -notlike '*_goatty_transient_wrapper*')) {
    $global:_goatty_inner_prompt_fn = $function:prompt
}

function global:prompt {
    # marker: _goatty_prompt_wrapper
    if ($global:_goatty_render_transient) {
        $global:_goatty_render_transient = $false
        $t = if ($global:_goatty_transient_last_ok) { $global:_goatty_transient_ok } else { $global:_goatty_transient_err }
        if ($global:_goatty_marks) {
            $esc = [char]27
            $bel = [char]7
            return "$esc]133;A$bel$t$esc]133;B$bel"
        }
        return $t
    }

    $lastOk = $?
    $lastExit = $global:LASTEXITCODE
    $exitCode = if ($lastOk) { 0 } elseif ($null -ne $lastExit -and $lastExit -ne 0) { $lastExit } else { 1 }
    $global:_goatty_transient_last_ok = $lastOk

    _goatty_check_reload
    if ($global:_goatty_hist_share) { _goatty_hist_sync }

    $esc = [char]27
    $bel = [char]7
    if ($global:_goatty_running) {
        [Console]::Write("$esc]133;D;$exitCode$bel")
        $global:_goatty_running = $false
        # Programs such as nvim and yazi leave a block cursor behind (CSI 2 q)
        # instead of the default: back to the cursor shape set in goatty.
        if ($global:_goatty_inside) { [Console]::Write("$esc[0 q") }
    }
    _goatty_report_cwd
    if ($global:_goatty_inside -and $global:_goatty_zle_bound) {
        [Console]::Write("$esc]7337;zle=1$bel")
    }

    # Restore $LASTEXITCODE (and $? via a clean command) before calling the inner prompt (e.g. Starship).
    $global:LASTEXITCODE = $lastExit
    $inner = $global:_goatty_inner_prompt_fn
    $text = if ($inner) {
        if ($lastOk) { $null = $true } else { $global:LASTEXITCODE = $exitCode }
        & $inner
    } else {
        "PS $($executionContext.SessionState.Path.CurrentLocation)> "
    }
    $global:LASTEXITCODE = $lastExit

    if ($global:_goatty_marks) {
        $s = [string]$text
        if (-not $s.Contains("$esc]133;A")) { $s = "$esc]133;A$bel$s" }
        if (-not $s.Contains("$esc]133;B")) { $s = "$s$esc]133;B$bel" }
        return $s
    }
    return $text
}

# Enter is bound once at the end of init.ps1 via `_goatty_enter_handler` so
# expansions, transient prompt redraw, and OSC 133;C cooperate cleanly.

# --- Command-line actions for goatty's right-click menu (OSC 7337) ----------
# goatty sends Ctrl+Alt+Shift+F7..F12 (`LineEdit::powershell_keys`), not zsh's
# `ESC [ 7337 ; n ~`: PSReadLine binds chords of at most two keys and ConPTY
# drops a CSI it doesn't know (#455).
$global:_goatty_zle_bound = $false
if ($global:_goatty_inside -and $global:_goatty_psreadline) {
    function global:_goatty_percent_encode([string]$text) {
        $sb = [System.Text.StringBuilder]::new()
        $bytes = [System.Text.Encoding]::UTF8.GetBytes($text)
        foreach ($b in $bytes) {
            $ch = [char]$b
            if (($b -ge 0x41 -and $b -le 0x5A) -or ($b -ge 0x61 -and $b -le 0x7A) -or ($b -ge 0x30 -and $b -le 0x39) -or $ch -eq '/' -or $ch -eq '.' -or $ch -eq '_' -or $ch -eq '~' -or $ch -eq ' ' -or $ch -eq '-') {
                [void]$sb.Append($ch)
            } else {
                [void]$sb.AppendFormat('%{0:X2}', $b)
            }
        }
        return $sb.ToString()
    }

    try {
        # 1: report buffer as OSC 7337;line=...
        Set-PSReadLineKeyHandler -Chord 'Ctrl+Alt+Shift+F9' -ScriptBlock {
            $line = $null; $cursor = $null
            [Microsoft.PowerShell.PSConsoleReadLine]::GetBufferState([ref]$line, [ref]$cursor)
            $enc = _goatty_percent_encode ([string]$line)
            $esc = [char]27; $bel = [char]7
            [Console]::Write("$esc]7337;line=$enc$bel")
        } -ErrorAction Stop
        # 2: toggle `sudo ` prefix (Windows 11 sudo / gsudo)
        Set-PSReadLineKeyHandler -Chord 'Ctrl+Alt+Shift+F10' -ScriptBlock {
            $line = $null; $cursor = $null
            [Microsoft.PowerShell.PSConsoleReadLine]::GetBufferState([ref]$line, [ref]$cursor)
            if ([string]::IsNullOrEmpty($line)) {
                [Microsoft.PowerShell.PSConsoleReadLine]::PreviousHistory()
                [Microsoft.PowerShell.PSConsoleReadLine]::GetBufferState([ref]$line, [ref]$cursor)
            }
            if ($line.StartsWith('sudo ')) {
                [Microsoft.PowerShell.PSConsoleReadLine]::Replace(0, 5, '')
            } else {
                [Microsoft.PowerShell.PSConsoleReadLine]::Replace(0, 0, 'sudo ')
            }
        } -ErrorAction Stop
        # 3: edit command line in $env:VISUAL / $env:EDITOR / notepad
        Set-PSReadLineKeyHandler -Chord 'Ctrl+Alt+Shift+F11' -ScriptBlock {
            $line = $null; $cursor = $null
            [Microsoft.PowerShell.PSConsoleReadLine]::GetBufferState([ref]$line, [ref]$cursor)
            $editor = if (-not [string]::IsNullOrEmpty($env:VISUAL)) { $env:VISUAL } elseif (-not [string]::IsNullOrEmpty($env:EDITOR)) { $env:EDITOR } else { 'notepad.exe' }
            $tmp = [System.IO.Path]::Combine([System.IO.Path]::GetTempPath(), "goatty-edit-$PID.ps1")
            $utf8 = [System.Text.UTF8Encoding]::new($false)
            [System.IO.File]::WriteAllText($tmp, [string]$line, $utf8)
            $esc = [char]27; $bel = [char]7
            [Console]::Write("$esc]7337;zle=0$bel")
            try {
                # A command line like `code --wait`: the program, then its arguments.
                $words = @([regex]::Matches($editor, '"[^"]*"|\S+') | ForEach-Object { $_.Value.Trim('"') })
                if (Test-Path -LiteralPath $editor -PathType Leaf) { $words = @($editor) }
                $editorArgs = @($words | Select-Object -Skip 1)
                & $words[0] @editorArgs $tmp
                if (Test-Path -LiteralPath $tmp) {
                    $edited = [System.IO.File]::ReadAllText($tmp, $utf8).TrimEnd("`r", "`n")
                    [Microsoft.PowerShell.PSConsoleReadLine]::Replace(0, $line.Length, $edited)
                }
            } finally {
                Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
                [Console]::Write("$esc]7337;zle=1$bel")
            }
        } -ErrorAction Stop
        # 4: clear command line
        Set-PSReadLineKeyHandler -Chord 'Ctrl+Alt+Shift+F12' -ScriptBlock {
            [Microsoft.PowerShell.PSConsoleReadLine]::RevertLine()
        } -ErrorAction Stop
        # 5: clear the screen and the scrollback, keeping the typed line (#486).
        # ClearScreen scrolls the screen into the scrollback, so ED 3 comes after.
        Set-PSReadLineKeyHandler -Chord 'Ctrl+Alt+Shift+F7' -ScriptBlock {
            [Microsoft.PowerShell.PSConsoleReadLine]::ClearScreen()
            [Console]::Write("$([char]27)[3J")
        } -ErrorAction Stop
        # 6: the same with the typed line emptied
        Set-PSReadLineKeyHandler -Chord 'Ctrl+Alt+Shift+F8' -ScriptBlock {
            [Microsoft.PowerShell.PSConsoleReadLine]::RevertLine()
            [Microsoft.PowerShell.PSConsoleReadLine]::ClearScreen()
            [Console]::Write("$([char]27)[3J")
        } -ErrorAction Stop
        $global:_goatty_zle_bound = $true
    } catch {
        $global:_goatty_zle_bound = $false
    }
}
