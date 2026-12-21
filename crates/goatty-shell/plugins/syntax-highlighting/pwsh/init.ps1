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
# every program in PATH are listed in background processes, and until those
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
    $ExecutionContext.SessionState.PSVariable.Remove('_goatty_esc')

    $global:_goatty_hl_color = $global:_goatty_hl_ok
    $global:_goatty_hl_cache = @{}
    $global:_goatty_hl_cache_key = $null
    $global:_goatty_hl_loaded = $null

    $global:_goatty_hl_onwin = [System.IO.Path]::DirectorySeparatorChar -eq '\'
    $global:_goatty_hl_exe = if ($PSVersionTable.PSVersion.Major -ge 6) {
        [System.IO.Path]::Combine($PSHOME, $(if ($global:_goatty_hl_onwin) { 'pwsh.exe' } else { 'pwsh' }))
    } else {
        [System.IO.Path]::Combine($PSHOME, 'powershell.exe')
    }
    if (-not [System.IO.File]::Exists($global:_goatty_hl_exe)) {
        try { $global:_goatty_hl_exe = [System.Diagnostics.Process]::GetCurrentProcess().MainModule.FileName } catch { $global:_goatty_hl_exe = $null }
    }

    function global:_goatty_hl_stop {
        param($l)
        if ($l -and $l.proc) {
            try { if (-not $l.proc.HasExited) { $l.proc.Kill() } } catch {}
            try { $l.proc.Dispose() } catch {}
            $l.proc = $null
            $l.task = $null
            $l.err = $null
        }
    }

    # Name lists built in background child processes: `cmds` holds every command
    # PowerShell could autoload, `path` every program in PATH (a PATH with a
    # hundred folders takes ~150 ms to probe name by name from script).
    # Using child processes rather than in-process `[powershell]::Create()`
    # runspaces keeps `exit` and Ctrl+D instant: PowerShell's shutdown waits for
    # every open in-process runspace to finish its current cmdlet, and
    # `Get-Command` ignores Stop() while scanning PSModulePath (#447).
    if ($global:_goatty_hl_lists) {
        foreach ($_goatty_hl_l in @($global:_goatty_hl_lists.Values)) { _goatty_hl_stop $_goatty_hl_l }
        $ExecutionContext.SessionState.PSVariable.Remove('_goatty_hl_l')
    }
    $global:_goatty_hl_lists = @{}

    # Runs `$script` in a hidden child PowerShell that writes one name per UTF-8
    # line on stdout. ReadToEndAsync drains the pipe on a .NET thread-pool I/O
    # thread (never blocking typing or shell exit).
    function global:_goatty_hl_start {
        param([string]$which, [string]$script, [string]$key)
        # Kill any indexer still running when the shell exits so it doesn't linger.
        # Registered lazily on first background index so startup never auto-imports
        # Microsoft.PowerShell.Utility via Register-EngineEvent.
        if (-not $global:_goatty_hl_exit_hook) {
            try {
                Register-EngineEvent -SourceIdentifier ([System.Management.Automation.PsEngineEvent]::Exiting) -SupportEvent -Action {
                    foreach ($l in @($global:_goatty_hl_lists.Values)) { _goatty_hl_stop $l }
                } | Out-Null
                $global:_goatty_hl_exit_hook = $true
            } catch {}
        }
        try {
            if (-not $global:_goatty_hl_exe) { throw 'no powershell executable' }
            $b64 = [Convert]::ToBase64String([System.Text.Encoding]::Unicode.GetBytes($script))
            $utf8 = New-Object System.Text.UTF8Encoding($false)
            $psi = New-Object System.Diagnostics.ProcessStartInfo $global:_goatty_hl_exe
            $psi.Arguments = "-NoLogo -NoProfile -NonInteractive -OutputFormat Text -EncodedCommand $b64"
            $psi.UseShellExecute = $false
            $psi.CreateNoWindow = $true
            $psi.RedirectStandardInput = $true
            $psi.RedirectStandardOutput = $true
            $psi.RedirectStandardError = $true
            $psi.StandardOutputEncoding = $utf8
            $psi.StandardErrorEncoding = $utf8
            $p = [System.Diagnostics.Process]::Start($psi)
            try { $p.StandardInput.Close() } catch {}
            $outTask = $p.StandardOutput.ReadToEndAsync()
            $errTask = $p.StandardError.ReadToEndAsync()
            $global:_goatty_hl_lists[$which] = @{ proc = $p; task = $outTask; err = $errTask; set = $null; key = $key }
        } catch {
            # Never retried: names this would have listed stay unknown (green).
            $global:_goatty_hl_lists[$which] = @{ proc = $null; task = $null; err = $null; set = $null; key = $key }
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
        if (-not $l.task -or -not $l.task.IsCompleted) { return $null }
        $set = $null
        try {
            if (-not $l.task.IsFaulted -and -not $l.task.IsCanceled) {
                $out = $l.task.Result
                $s = New-Object 'System.Collections.Generic.HashSet[string]' ([System.StringComparer]::OrdinalIgnoreCase)
                if ($out) {
                    foreach ($line in ($out -split "`r?`n")) {
                        if ($line.Length -gt 0) { [void]$s.Add($line) }
                    }
                }
                # Only treat a completed cmds scan as valid if it produced names
                # (a crashed child would otherwise turn every command red).
                if ($which -ne 'cmds' -or $s.Count -gt 0) {
                    $set = $s
                }
            }
        } catch {}
        _goatty_hl_stop $l
        if ($null -eq $set) { return $null }
        $l.set = $set
        $global:_goatty_hl_cache = @{}
        return ,$set
    }

    function global:_goatty_hl_index_path {
        $exts = if ($global:_goatty_hl_onwin) { [string]$env:PATHEXT } else { '' }
        $key = [string]$env:PATH + "`n" + $exts
        $script = @'
$ProgressPreference = 'SilentlyContinue'
$ErrorActionPreference = 'SilentlyContinue'
try { [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false) } catch {}
$onWin = [System.IO.Path]::DirectorySeparatorChar -eq '\'
$seen = New-Object 'System.Collections.Generic.HashSet[string]' ([System.StringComparer]::OrdinalIgnoreCase)
$extSet = New-Object 'System.Collections.Generic.HashSet[string]' ([System.StringComparer]::OrdinalIgnoreCase)
# PowerShell runs a .ps1 on PATH by its name too (plugins' scripts, like gw).
[void]$extSet.Add('.ps1')
if ($onWin -and $env:PATHEXT) {
    foreach ($e in ($env:PATHEXT -split ';')) { if ($e) { [void]$extSet.Add($e) } }
}
foreach ($dir in ([string]$env:PATH -split [System.IO.Path]::PathSeparator)) {
    if (-not $dir) { continue }
    try { $files = [System.IO.Directory]::GetFiles($dir) } catch { continue }
    foreach ($f in $files) {
        $n = [System.IO.Path]::GetFileName($f)
        if ($seen.Add($n)) { [Console]::Out.WriteLine($n) }
        if ($extSet.Count -gt 0 -and $extSet.Contains([System.IO.Path]::GetExtension($n))) {
            $stem = [System.IO.Path]::GetFileNameWithoutExtension($n)
            if ($seen.Add($stem)) { [Console]::Out.WriteLine($stem) }
        }
    }
}
'@
        _goatty_hl_start 'path' $script $key
    }

    function global:_goatty_hl_index_cmds {
        $script = @'
$ProgressPreference = 'SilentlyContinue'
$ErrorActionPreference = 'SilentlyContinue'
try { [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false) } catch {}
$seen = New-Object 'System.Collections.Generic.HashSet[string]' ([System.StringComparer]::OrdinalIgnoreCase)
foreach ($c in Get-Command -CommandType Alias, Function, Filter, Cmdlet -ErrorAction Ignore) {
    if ($seen.Add($c.Name)) { [Console]::Out.WriteLine($c.Name) }
}
'@
        _goatty_hl_start 'cmds' $script ''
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
    $ExecutionContext.SessionState.PSVariable.Remove('_goatty_bf')
    $ExecutionContext.SessionState.PSVariable.Remove('_goatty_t')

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
                _goatty_hl_stop $p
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
        $allBound = @(Get-PSReadLineKeyHandler -Bound)
        $bound = [System.Collections.Generic.Dictionary[string, string]]::new([System.StringComparer]::Ordinal)
        foreach ($h in $allBound) { $bound[$h.Key] = $h.Function }

        # Batch all printable ASCII characters (plus Spacebar if unbound/SelfInsert)
        # into a single Set-PSReadLineKeyHandler call instead of 95 separate calls.
        $insertChords = [System.Collections.Generic.List[string]]::new(96)
        for ($i = 33; $i -le 126; $i++) {
            $ch = [string][char]$i
            $existing = $null
            if ($bound.TryGetValue($ch, [ref]$existing) -and $existing -ne 'SelfInsert') { continue }
            $insertChords.Add($ch)
        }
        $spFn = $null
        if (-not $bound.TryGetValue('Spacebar', [ref]$spFn) -or $spFn -eq 'SelfInsert') {
            $insertChords.Add('Spacebar')
        }
        if ($insertChords.Count -gt 0) {
            try {
                Set-PSReadLineKeyHandler -Chord $insertChords.ToArray() -ScriptBlock $_goatty_insert -ErrorAction Stop
            } catch {
                foreach ($ch in $insertChords) {
                    try { Set-PSReadLineKeyHandler -Chord $ch -ScriptBlock $_goatty_insert -ErrorAction Stop } catch {}
                }
            }
        }

        # Keys bound to a PSReadLine function that changes the line: run it,
        # then recolor. Keys bound to a script block are left alone; goatty's
        # own (expansions on Space and Backspace, fzf-tab) call the refresh.
        # DeleteCharOrExit stays unwrapped: it exits by throwing an exception
        # that PSReadLine only catches when it isn't called from a script
        # block, so wrapped, Ctrl+D on an empty line would just print an
        # error (#447). A character it deletes recolors on the next key.
        $editFns = [System.Collections.Generic.HashSet[string]]::new([string[]]@(
            'BackwardDeleteChar', 'DeleteChar', 'BackwardKillWord', 'KillWord',
            'BackwardKillLine', 'KillLine', 'BackwardDeleteLine', 'ForwardDeleteLine',
            'BackwardDeleteInput', 'ForwardDeleteInput', 'UnixWordRubout', 'ShellBackwardKillWord',
            'ShellKillWord', 'BackwardDeleteWord', 'DeleteWord', 'KillRegion', 'Cut', 'Paste',
            'Yank', 'YankPop', 'Undo', 'Redo', 'RevertLine', 'SwapCharacters', 'CapitalizeWord',
            'DowncaseWord', 'UpcaseWord', 'HistorySearchBackward', 'HistorySearchForward',
            'PreviousHistory', 'NextHistory', 'BeginningOfHistory', 'EndOfHistory',
            'ReverseSearchHistory', 'ForwardSearchHistory', 'MenuComplete', 'Complete',
            'TabCompleteNext', 'TabCompletePrevious', 'SelfInsert'
        ), [System.StringComparer]::Ordinal)
        $byFn = [System.Collections.Generic.Dictionary[string, System.Collections.Generic.List[string]]]::new([System.StringComparer]::Ordinal)
        foreach ($h in $allBound) {
            if (-not $editFns.Contains($h.Function)) { continue }
            if ($h.Key.Length -eq 1 -and $h.Function -eq 'SelfInsert') { continue }
            $fn = $h.Function
            $list = $null
            if (-not $byFn.TryGetValue($fn, [ref]$list)) {
                $list = [System.Collections.Generic.List[string]]::new()
                $byFn[$fn] = $list
            }
            $list.Add($h.Key)
        }
        foreach ($kv in $byFn.GetEnumerator()) {
            $fn = $kv.Key
            $chords = $kv.Value.ToArray()
            $sb = {
                param($key, $arg)
                [Microsoft.PowerShell.PSConsoleReadLine]::$fn($key, $arg)
                _goatty_hl_refresh
            }.GetNewClosure()
            try {
                Set-PSReadLineKeyHandler -Chord $chords -BriefDescription $fn -ScriptBlock $sb -ErrorAction Stop
            } catch {
                foreach ($c in $chords) {
                    try { Set-PSReadLineKeyHandler -Chord $c -BriefDescription $fn -ScriptBlock $sb -ErrorAction Stop } catch {}
                }
            }
        }
        $global:_goatty_hl_on = $true
    } catch {}
    foreach ($_v in @('_goatty_insert', 'allBound', 'bound', 'insertChords', 'spFn', 'editFns', 'byFn', 'kv', 'list', 'chords', 'h', 'i', 'ch', 'fn', 'sb')) { $ExecutionContext.SessionState.PSVariable.Remove($_v) }

    $global:_goatty_state['syntax-highlighting'] = "ok`tPSReadLine $($_goatty_psrl.Version)"
} else {
    $global:_goatty_state['syntax-highlighting'] = 'missing'
}
$ExecutionContext.SessionState.PSVariable.Remove('_goatty_psrl')
