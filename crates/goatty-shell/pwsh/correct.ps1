# goatty command spelling correction for PowerShell (#482).
# Sourced by init.ps1 only when `shell.correct_commands` is enabled.

if (-not (Test-Path 'Variable:global:_goatty_correct_path')) { $global:_goatty_correct_path = $null }
if (-not (Test-Path 'Variable:global:_goatty_correct_mod_count')) { $global:_goatty_correct_mod_count = -1 }
if (-not (Test-Path 'Variable:global:_goatty_correct_base_cmds')) { $global:_goatty_correct_base_cmds = @() }
if (-not (Test-Path 'Variable:global:_goatty_correct_busy')) { $global:_goatty_correct_busy = $false }
if (-not (Test-Path 'Variable:global:_goatty_correct_last_miss')) { $global:_goatty_correct_last_miss = $null }

function global:_goatty_correct_distance {
    param([string]$a, [string]$b, [int]$limit)
    $la = $a.Length
    $lb = $b.Length
    if ([Math]::Abs($la - $lb) -gt $limit) { return ($limit + 1) }
    if ($la -eq 0) { return $lb }
    if ($lb -eq 0) { return $la }
    $prev2 = New-Object 'int[]' ($lb + 1)
    $prev1 = New-Object 'int[]' ($lb + 1)
    $curr = New-Object 'int[]' ($lb + 1)
    for ($j = 0; $j -le $lb; $j++) { $prev1[$j] = $j }
    for ($i = 1; $i -le $la; $i++) {
        $curr[0] = $i
        $rowMin = $i
        $ca = $a[$i - 1]
        for ($j = 1; $j -le $lb; $j++) {
            $cb = $b[$j - 1]
            $cost = if ($ca -eq $cb) { 0 } else { 1 }
            $del = $prev1[$j] + 1
            $ins = $curr[$j - 1] + 1
            $sub = $prev1[$j - 1] + $cost
            $v = if ($del -lt $ins) { $del } else { $ins }
            if ($sub -lt $v) { $v = $sub }
            if ($i -gt 1 -and $j -gt 1 -and $ca -eq $b[$j - 2] -and $a[$i - 2] -eq $cb) {
                $trans = $prev2[$j - 2] + 1
                if ($trans -lt $v) { $v = $trans }
            }
            $curr[$j] = $v
            if ($v -lt $rowMin) { $rowMin = $v }
        }
        if ($rowMin -gt $limit) { return ($limit + 1) }
        $tmp = $prev2
        $prev2 = $prev1
        $prev1 = $curr
        $curr = $tmp
    }
    return $prev1[$lb]
}

function global:_goatty_correct_commands {
    $curPath = [string]$env:PATH
    $modCount = @(Get-Module -ErrorAction SilentlyContinue).Count
    if ($global:_goatty_correct_path -ne $curPath -or $global:_goatty_correct_mod_count -ne $modCount) {
        $exts = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
        $rawExt = if ([string]::IsNullOrEmpty($env:PATHEXT)) { '.COM;.EXE;.BAT;.CMD;.PS1' } else { $env:PATHEXT }
        foreach ($e in $rawExt.Split(';')) {
            $t = $e.Trim()
            if ($t.Length -gt 0) { [void]$exts.Add($t) }
        }
        $seen = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
        $list = [System.Collections.Generic.List[string]]::new()

        # Cmdlets from loaded modules only (-ListImported avoids PS 5.1 scanning every module on PSModulePath).
        foreach ($c in (Get-Command -CommandType Cmdlet -ListImported -ErrorAction SilentlyContinue)) {
            $n = $c.Name
            if ([string]::IsNullOrEmpty($n) -or $n.StartsWith('_') -or $n.Length -lt 2) { continue }
            if ($n.IndexOfAny([char[]]@(':', '\', '/')) -lt 0 -and $seen.Add($n)) {
                $list.Add($n)
            }
        }

        # Scan PATH directories directly with .NET instead of `Get-Command -CommandType Application`,
        # which instantiates thousands of ApplicationInfo objects and can take 10-20s on large PATHs.
        $seenDirs = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
        if (-not [string]::IsNullOrEmpty($curPath)) {
            foreach ($rawDir in $curPath.Split(';')) {
                $dir = $rawDir.Trim().Trim('"')
                if ([string]::IsNullOrEmpty($dir)) { continue }
                $norm = $dir.TrimEnd('\', '/')
                if (-not $seenDirs.Add($norm)) { continue }
                if (-not [System.IO.Directory]::Exists($dir)) { continue }
                try {
                    foreach ($f in [System.IO.Directory]::EnumerateFiles($dir)) {
                        $ext = [System.IO.Path]::GetExtension($f)
                        if ($ext.Length -eq 0 -or (-not $exts.Contains($ext))) { continue }
                        $n = [System.IO.Path]::GetFileNameWithoutExtension($f)
                        if ($n.Length -ge 2 -and (-not $n.StartsWith('_')) -and $n.IndexOfAny([char[]]@(':', '\', '/')) -lt 0 -and $seen.Add($n)) {
                            $list.Add($n)
                        }
                    }
                } catch {}
            }
        }

        $global:_goatty_correct_base_cmds = $list.ToArray()
        $global:_goatty_correct_path = $curPath
        $global:_goatty_correct_mod_count = $modCount
    }

    $allSeen = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
    $all = [System.Collections.Generic.List[string]]::new()
    foreach ($c in (Get-ChildItem -Path Alias:,Function: -ErrorAction SilentlyContinue)) {
        $n = $c.Name
        if ([string]::IsNullOrEmpty($n) -or $n.StartsWith('_') -or $n.Length -lt 2) { continue }
        if ($n.IndexOfAny([char[]]@(':', '\', '/')) -ge 0) { continue }
        if ($allSeen.Add($n)) { $all.Add($n) }
    }
    foreach ($n in $global:_goatty_correct_base_cmds) {
        if ($allSeen.Add($n)) { $all.Add($n) }
    }
    return $all.ToArray()
}

function global:_goatty_correct_find {
    param([string]$CommandName)
    if ([string]::IsNullOrEmpty($CommandName)) { return $null }
    if ($CommandName.Length -lt 2) { return $null }
    if ($CommandName.StartsWith('_') -or $CommandName.StartsWith('.') -or $CommandName.StartsWith('$')) { return $null }
    if ($CommandName.IndexOfAny([char[]]@('\', '/', ':')) -ge 0) { return $null }

    $needle = $CommandName.ToLowerInvariant()
    $nLen = $needle.Length
    $maxDist = if ($nLen -le 4) { 1 } elseif ($nLen -le 8) { 2 } else { 3 }
    $n0 = $needle[0]
    $n1 = $needle[1]
    $nLast = $needle[$nLen - 1]
    $nPrev = if ($nLen -ge 4) { $needle[$nLen - 2] } else { $nLast }

    $bestName = $null
    $bestDist = $maxDist + 1
    $bestSameFirst = $false
    $bestLenDiff = [int]::MaxValue

    foreach ($cand in @(_goatty_correct_commands)) {
        $cLen = $cand.Length
        $lenDiff = [Math]::Abs($nLen - $cLen)
        $limit = if ($bestDist -le $maxDist) { $bestDist } else { $maxDist }
        if ($lenDiff -gt $limit) { continue }
        $cLower = $cand.ToLowerInvariant()
        if ($cLower -eq $needle) { continue }
        if ($limit -eq 1 -and $n0 -ne $cLower[0] -and $n1 -ne $cLower[1] -and $n0 -ne $cLower[1] -and $n1 -ne $cLower[0]) {
            continue
        }
        if ($limit -eq 2 -and $nLen -ge 3 -and $cLower.IndexOf($n0) -lt 0 -and $cLower.IndexOf($n1) -lt 0 -and $cLower.IndexOf($nLast) -lt 0) {
            continue
        }
        if ($limit -eq 3 -and $nLen -ge 4 -and $cLower.IndexOf($n0) -lt 0 -and $cLower.IndexOf($n1) -lt 0 -and $cLower.IndexOf($nPrev) -lt 0 -and $cLower.IndexOf($nLast) -lt 0) {
            continue
        }
        $d = _goatty_correct_distance $needle $cLower $limit
        if ($d -gt $limit) { continue }
        $sameFirst = ($needle[0] -eq $cLower[0])
        $better = $false
        if ($d -lt $bestDist) {
            $better = $true
        } elseif ($d -eq $bestDist) {
            if ($sameFirst -and (-not $bestSameFirst)) {
                $better = $true
            } elseif ($sameFirst -eq $bestSameFirst) {
                if ($lenDiff -lt $bestLenDiff) {
                    $better = $true
                } elseif ($lenDiff -eq $bestLenDiff -and ($null -eq $bestName -or [string]::CompareOrdinal($cLower, $bestName.ToLowerInvariant()) -lt 0)) {
                    $better = $true
                }
            }
        }
        if ($better) {
            $bestName = $cand
            $bestDist = $d
            $bestSameFirst = $sameFirst
            $bestLenDiff = $lenDiff
        }
    }
    return $bestName
}
