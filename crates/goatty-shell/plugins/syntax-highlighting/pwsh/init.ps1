# goatty's built-in syntax highlighting plugin for PowerShell (PS 7 and PS 5.1).
# Configures PSReadLine's native syntax highlighting using the terminal's 16 ANSI
# colors so command-line highlighting follows goatty's active color theme.
#
# PSReadLine colors a command name by its token kind alone, so `gitx` is as green
# as `git`. To show unknown commands the way zsh-syntax-highlighting does, the
# keys that edit the line also look up every command name on it and switch
# PSReadLine's Command color to red while one of them doesn't resolve.
#
# Lookups never block typing on a module search (a miss through Get-Command
# costs ~100 ms): on the first key, names of every command in PSModulePath and
# every program in PATH are listed on background runspaces, and until those
# lists arrive an unknown name stays green.
# Aliases, functions, commands of loaded modules and paths are checked directly. Results are cached until PATH changes or a command runs.

$_goatty_psrl = Get-Module -Name PSReadLine
if ($_goatty_psrl) {
    $_goatty_esc = [char]27
    $global:_goatty_hl_ok = "$_goatty_esc[32m"
    $global:_goatty_hl_bad = "$_goatty_esc[31m"
    try {
        Set-PSReadLineOption -Colors @{
            Command   = $global:_goatty_hl_ok
            Parameter = "$_goatty_esc[36m"
            Operator  = "$_goatty_esc[35m"
            Variable  = "$_goatty_esc[33m"
            String    = "$_goatty_esc[33m"
            Number    = "$_goatty_esc[35m"
            Type      = "$_goatty_esc[34m"
            Comment   = "$_goatty_esc[90m"
            Keyword   = "$_goatty_esc[35m"
            Error     = "$_goatty_esc[31m"
            Member    = "$_goatty_esc[34m"
            Default   = "$_goatty_esc[0m"
        } -ErrorAction SilentlyContinue
    } catch {}
    Remove-Variable -Name _goatty_esc -ErrorAction SilentlyContinue

    $global:_goatty_hl_color = $global:_goatty_hl_ok
    $global:_goatty_hl_cache = @{}
    $global:_goatty_hl_cache_key = $null
    $global:_goatty_hl_loaded = $null

    # Name lists built on a background runspace: `cmds` holds every command
    # PowerShell could autoload, `path` every program in PATH (a PATH with a
    # hundred folders takes ~150 ms to probe name by name from script).
    $global:_goatty_hl_lists = @{}

    # Stop a list still being built when the shell exits: in Windows
    # PowerShell its runspace keeps the process alive until it finishes, so
    # `exit` or Ctrl+D right after the first keys hung for seconds (#447).
    # -SupportEvent keeps the subscription out of Get-Job and Get-EventSubscriber.
    try {
        Register-EngineEvent -SourceIdentifier ([System.Management.Automation.PsEngineEvent]::Exiting) -SupportEvent -Action {
            foreach ($l in @($global:_goatty_hl_lists.Values)) {
                if ($l.ps) {
                    try { $l.ps.Stop() } catch {}
                    try { $l.ps.Dispose() } catch {}
                }
            }
        } | Out-Null
    } catch {}

    # `$script` returns one HashSet, built over there so taking it costs nothing.
    function global:_goatty_hl_start {
        param([string]$which, [scriptblock]$script, [object[]]$argv)
        try {
            $ps = [powershell]::Create()
            [void]$ps.AddScript($script)
            foreach ($a in $argv) { [void]$ps.AddArgument($a) }
            $global:_goatty_hl_lists[$which] = @{ ps = $ps; job = $ps.BeginInvoke(); set = $null; key = $argv -join "`n" }
        } catch {
            # Never retried: names this would have listed stay unknown (green).
            $global:_goatty_hl_lists[$which] = @{ ps = $null; job = $null; set = $null; key = $argv -join "`n" }
        }
    }

    # The finished list, or $null while it is still being built. The first
    # call starts building it, so a shell nobody types into never pays for it.
    function global:_goatty_hl_list {
        param([string]$which)
        $l = $global:_goatty_hl_lists[$which]
        if (-not $l) {
            if ($which -eq 'cmds') { _goatty_hl_index_cmds } else { _goatty_hl_index_path }
            return $null
        }
        if ($null -ne $l.set) { return ,$l.set }
        if (-not $l.job -or -not $l.job.IsCompleted) { return $null }
        $set = $null
        try {
            $r = $l.ps.EndInvoke($l.job)
            if ($r.Count -gt 0) { $set = $r[0].psobject.BaseObject }
        } catch {}
        if ($set -isnot [System.Collections.Generic.HashSet[string]]) {
            $set = New-Object 'System.Collections.Generic.HashSet[string]' ([System.StringComparer]::OrdinalIgnoreCase)
        }
        try { $l.ps.Dispose() } catch {}
        $l.ps = $null; $l.job = $null; $l.set = $set
        $global:_goatty_hl_cache = @{}
        return ,$set
    }

    $global:_goatty_hl_onwin = [System.IO.Path]::DirectorySeparatorChar -eq '\'

    function global:_goatty_hl_index_path {
        $exts = if ($global:_goatty_hl_onwin) { [string]$env:PATHEXT } else { '' }
        _goatty_hl_start 'path' {
            param($path, $exts)
            $set = New-Object 'System.Collections.Generic.HashSet[string]' ([System.StringComparer]::OrdinalIgnoreCase)
            $extSet = New-Object 'System.Collections.Generic.HashSet[string]' ([System.StringComparer]::OrdinalIgnoreCase)
            foreach ($e in ($exts -split ';')) { if ($e) { [void]$extSet.Add($e) } }
            foreach ($dir in ($path -split [System.IO.Path]::PathSeparator)) {
                if (-not $dir) { continue }
                try { $files = [System.IO.Directory]::GetFiles($dir) } catch { continue }
                foreach ($f in $files) {
                    $n = [System.IO.Path]::GetFileName($f)
                    [void]$set.Add($n)
                    if ($extSet.Count -gt 0 -and $extSet.Contains([System.IO.Path]::GetExtension($n))) {
                        [void]$set.Add([System.IO.Path]::GetFileNameWithoutExtension($n))
                    }
                }
            }
            Write-Output -NoEnumerate $set
        } @([string]$env:PATH, $exts)
    }

    function global:_goatty_hl_index_cmds {
        _goatty_hl_start 'cmds' {
            $set = New-Object 'System.Collections.Generic.HashSet[string]' ([System.StringComparer]::OrdinalIgnoreCase)
            foreach ($c in Get-Command -CommandType Alias, Function, Filter, Cmdlet -ErrorAction Ignore) {
                [void]$set.Add($c.Name)
            }
            Write-Output -NoEnumerate $set
        } @()
    }

    # PSReadLine has no public "redraw the line" call; ForceRender is private
    # but present from 2.0 to 2.4. Without it a color change shows on the next key.
    try {
        $_goatty_bf = [System.Reflection.BindingFlags]'NonPublic,Instance,Static'
        $_goatty_t = [Microsoft.PowerShell.PSConsoleReadLine]
        $global:_goatty_hl_render = $_goatty_t.GetMethod('ForceRender', $_goatty_bf, $null, [type[]]@(), $null)
        $global:_goatty_hl_rl = $_goatty_t.GetField('_singleton', $_goatty_bf)
        if (-not $global:_goatty_hl_render -or -not $global:_goatty_hl_rl) {
            $global:_goatty_hl_render = $null
        }
    } catch {
        $global:_goatty_hl_render = $null
    }
    Remove-Variable -Name _goatty_bf, _goatty_t -ErrorAction SilentlyContinue

    # Whether `$name` runs something. $null means "don't know yet".
    function global:_goatty_hl_resolve {
        param([string]$name)
        if (Test-Path -LiteralPath "alias:$name") { return $true }
        if (Test-Path -LiteralPath "function:$name") { return $true }
        if ($null -eq $global:_goatty_hl_loaded) {
            $set = New-Object 'System.Collections.Generic.HashSet[string]' ([System.StringComparer]::OrdinalIgnoreCase)
            foreach ($m in Get-Module) {
                foreach ($k in $m.ExportedCommands.Keys) {
                    [void]$set.Add($k)
                    [void]$set.Add("$($m.Name)\$k")
                }
            }
            $global:_goatty_hl_loaded = $set
        }
        if ($global:_goatty_hl_loaded.Contains($name)) { return $true }

        if ($name.IndexOfAny([char[]]@('\', '/')) -ge 0 -or $name.StartsWith('~')) {
            $exts = @('', '.ps1')
            if ($global:_goatty_hl_onwin) { $exts += @(([string]$env:PATHEXT -split ';') | Where-Object { $_ }) }
            try {
                $full = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($name)
                foreach ($e in $exts) {
                    if ([System.IO.File]::Exists($full + $e)) { return $true }
                }
            } catch {}
            return $false
        }

        $known = $true
        $path = _goatty_hl_list 'path'
        if ($null -eq $path) { $known = $false } elseif ($path.Contains($name)) { return $true }
        $cmds = _goatty_hl_list 'cmds'
        if ($null -eq $cmds) { $known = $false } elseif ($cmds.Contains($name)) { return $true }
        if ($known) { return $false }
        return $null
    }

    # Recolors command names for `$line` (the buffer as it is, or as it will be
    # after the key being handled). Returns whether the color changed.
    function global:_goatty_hl_update {
        param([string]$line)
        $key = "$env:PATH`n$((Get-History -Count 1).Id)"
        if ($key -ne $global:_goatty_hl_cache_key) {
            $global:_goatty_hl_cache_key = $key
            $p = $global:_goatty_hl_lists['path']
            if ($p -and $p.key -ne ([string]$env:PATH + "`n" + $(if ($global:_goatty_hl_onwin) { [string]$env:PATHEXT } else { '' }))) {
                if ($p.ps) { try { $p.ps.Dispose() } catch {} }
                _goatty_hl_index_path
            }
            $global:_goatty_hl_cache = @{}
            $global:_goatty_hl_loaded = $null
        }
        $ok = $true
        if (-not [string]::IsNullOrWhiteSpace($line)) {
            $tokens = $null; $errors = $null
            $ast = [System.Management.Automation.Language.Parser]::ParseInput($line, [ref]$tokens, [ref]$errors)
            $cmds = $ast.FindAll({ $args[0] -is [System.Management.Automation.Language.CommandAst] }, $true)
            foreach ($c in $cmds) {
                $name = $c.GetCommandName()
                if ([string]::IsNullOrEmpty($name)) { continue }
                $found = $global:_goatty_hl_cache[$name]
                if ($null -eq $found) {
                    $found = _goatty_hl_resolve $name
                    if ($null -ne $found) { $global:_goatty_hl_cache[$name] = $found }
                }
                if ($found -eq $false) { $ok = $false; break }
            }
        }
        $want = if ($ok) { $global:_goatty_hl_ok } else { $global:_goatty_hl_bad }
        if ($want -eq $global:_goatty_hl_color) { return $false }
        $global:_goatty_hl_color = $want
        Set-PSReadLineOption -Colors @{ Command = $want }
        return $true
    }

    # After a key has edited the line: recolor, and redraw if the color changed.
    function global:_goatty_hl_refresh {
        try {
            $line = $null; $cursor = $null
            [Microsoft.PowerShell.PSConsoleReadLine]::GetBufferState([ref]$line, [ref]$cursor)
            if ((_goatty_hl_update $line) -and $global:_goatty_hl_render) {
                $global:_goatty_hl_render.Invoke($global:_goatty_hl_rl.GetValue($null), @())
            }
        } catch {}
    }

    # Typing a character: recolor for the line it produces before inserting,
    # so PSReadLine draws it once, in the right color.
    $_goatty_insert = {
        param($key, $arg)
        try {
            $line = $null; $cursor = $null
            [Microsoft.PowerShell.PSConsoleReadLine]::GetBufferState([ref]$line, [ref]$cursor)
            $selStart = 0; $selLen = 0
            [Microsoft.PowerShell.PSConsoleReadLine]::GetSelectionState([ref]$selStart, [ref]$selLen)
            $from = $cursor; $to = $cursor
            if ($selLen -gt 0) { $from = $selStart; $to = $selStart + $selLen }
            [void](_goatty_hl_update ($line.Substring(0, $from) + $key.KeyChar + $line.Substring($to)))
        } catch {}
        [Microsoft.PowerShell.PSConsoleReadLine]::SelfInsert($key, $arg)
    }

    try {
        $bound = @{}
        foreach ($h in Get-PSReadLineKeyHandler -Bound) { $bound[$h.Key] = $h.Function }
        for ($i = 33; $i -le 126; $i++) {
            $ch = [string][char]$i
            if ($bound.ContainsKey($ch) -and $bound[$ch] -ne 'SelfInsert') { continue }
            try { Set-PSReadLineKeyHandler -Chord $ch -ScriptBlock $_goatty_insert -ErrorAction Stop } catch {}
        }
        # A space splits a word, so it can change the command name too.
        if (-not $bound.ContainsKey('Spacebar') -or $bound['Spacebar'] -eq 'SelfInsert') {
            try { Set-PSReadLineKeyHandler -Chord 'Spacebar' -ScriptBlock $_goatty_insert -ErrorAction Stop } catch {}
        }

        # Keys bound to a PSReadLine function that changes the line: run it,
        # then recolor. Keys bound to a script block are left alone; goatty's
        # own (expansions on Space and Backspace, fzf-tab) call the refresh.
        # DeleteCharOrExit stays unwrapped: it exits by throwing an exception
        # that PSReadLine only catches when it isn't called from a script
        # block, so wrapped, Ctrl+D on an empty line would just print an
        # error (#447). A character it deletes recolors on the next key.
        $editFns = @(
            'BackwardDeleteChar', 'DeleteChar', 'BackwardKillWord', 'KillWord',
            'BackwardKillLine', 'KillLine', 'BackwardDeleteLine', 'ForwardDeleteLine',
            'BackwardDeleteInput', 'ForwardDeleteInput', 'UnixWordRubout', 'ShellBackwardKillWord',
            'ShellKillWord', 'BackwardDeleteWord', 'DeleteWord', 'KillRegion', 'Cut', 'Paste',
            'Yank', 'YankPop', 'Undo', 'Redo', 'RevertLine', 'SwapCharacters', 'CapitalizeWord',
            'DowncaseWord', 'UpcaseWord', 'HistorySearchBackward', 'HistorySearchForward',
            'PreviousHistory', 'NextHistory', 'BeginningOfHistory', 'EndOfHistory',
            'ReverseSearchHistory', 'ForwardSearchHistory', 'MenuComplete', 'Complete',
            'TabCompleteNext', 'TabCompletePrevious', 'SelfInsert'
        )
        foreach ($h in Get-PSReadLineKeyHandler -Bound) {
            if ($editFns -notcontains $h.Function) { continue }
            if ($h.Key.Length -eq 1 -and $h.Function -eq 'SelfInsert') { continue }
            $fn = $h.Function
            $sb = {
                param($key, $arg)
                [Microsoft.PowerShell.PSConsoleReadLine]::$fn($key, $arg)
                _goatty_hl_refresh
            }.GetNewClosure()
            try {
                Set-PSReadLineKeyHandler -Chord $h.Key -BriefDescription $fn -ScriptBlock $sb -ErrorAction Stop
            } catch {}
        }
        $global:_goatty_hl_on = $true
    } catch {}
    Remove-Variable -Name _goatty_insert, bound, editFns, h, i, ch, fn, sb -ErrorAction SilentlyContinue

    $global:_goatty_state['syntax-highlighting'] = "ok`tPSReadLine $($_goatty_psrl.Version)"
} else {
    $global:_goatty_state['syntax-highlighting'] = 'missing'
}
Remove-Variable -Name _goatty_psrl -ErrorAction SilentlyContinue
