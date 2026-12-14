<#
.SYNOPSIS
    Замер памяти и процессорного времени дерева процессов.

.DESCRIPTION
    Мерит одним и тем же счётчиком либо нативный клиент FastTracker, либо
    веб-страницу в Chromium-браузере (Chrome, Edge, Yandex Browser).

    Память берётся из Win32_PerfFormattedData_PerfProc_Process.WorkingSetPrivate —
    это ровно то число, которое диспетчер задач показывает в колонке «Память»
    («активный частный рабочий набор»). Процессор — из TotalProcessorTime
    (дельты), поэтому результат не зависит от языка системы и от того, как
    счётчики названы в локали.

    Суммируется всё дерево процессов: у браузера один таб — это renderer,
    плюс browser, GPU и network service, и без них сравнение было бы
    в пользу веба. У нативного клиента дерево состоит из одного процесса.

.PARAMETER Target
    App — запустить FastTracker (target\release\fasttracker.exe);
    Chrome / Edge — запустить браузер с отдельным профилем и одним табом;
    Custom — запустить произвольный exe (для проверки самого скрипта).

.PARAMETER ProcessId
    Не запускать ничего, а мерить уже работающие процессы. Для веб-страницы
    номер таба виден в собственном диспетчере браузера (Shift+Esc).

.PARAMETER Name
    То же, но по имени процесса.

.PARAMETER Url
    Адрес одного таба. about:blank даёт стоимость самого браузера — это
    база, которую надо вычесть из замера со страницей.

.EXAMPLE
    # сколько стоит пустой браузер
    .\measure.ps1 -Target Chrome -Url about:blank -Seconds 40 -Csv base.csv

.EXAMPLE
    # сколько стоит доска Трекера (профиль уже залогинен)
    .\measure.ps1 -Target Chrome -Url https://tracker.yandex.ru/boards -Seconds 120 -Csv web.csv

.EXAMPLE
    # нативный клиент тем же инструментом
    .\measure.ps1 -Target App -Seconds 120 -Csv native.csv

.EXAMPLE
    # уже открытый таб: номер из диспетчера браузера
    .\measure.ps1 -ProcessId 12345 -Seconds 60
#>
[CmdletBinding(DefaultParameterSetName = 'Launch')]
param(
    [ValidateSet('App', 'Chrome', 'Edge', 'Custom')]
    [string]$Target = 'App',

    [string]$Exe,
    [string]$ExtraArgs = '',
    [string]$Url = 'about:blank',
    [string]$ProfileDir,
    [switch]$Hidden,

    [Parameter(ParameterSetName = 'Attach')]
    [int[]]$ProcessId,

    [Parameter(ParameterSetName = 'Attach')]
    [string]$Name,

    [int]$Seconds = 60,
    [int]$IntervalMs = 2000,
    [int]$WarmupSeconds = 10,
    [string]$Csv,
    [switch]$KeepOpen
)

$ErrorActionPreference = 'Stop'
$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$cores = [Environment]::ProcessorCount

function Find-BrowserExe {
    param([string]$Kind)
    $candidates = if ($Kind -eq 'Chrome') {
        @(
            "$env:ProgramFiles\Google\Chrome\Application\chrome.exe",
            "${env:ProgramFiles(x86)}\Google\Chrome\Application\chrome.exe",
            "$env:LOCALAPPDATA\Google\Chrome\Application\chrome.exe"
        )
    }
    else {
        @(
            "$env:ProgramFiles\Microsoft\Edge\Application\msedge.exe",
            "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe"
        )
    }
    foreach ($path in $candidates) {
        if (Test-Path -LiteralPath $path) { return $path }
    }
    throw "Не найден $Kind. Укажите путь через -Exe."
}

# Дерево процессов: все потомки корней, включая сами корни.
function Get-TreeIds {
    param([int[]]$Roots)

    $all = Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId -ErrorAction SilentlyContinue
    $children = @{}
    foreach ($proc in $all) {
        $parent = [int]$proc.ParentProcessId
        if (-not $children.ContainsKey($parent)) { $children[$parent] = [System.Collections.Generic.List[int]]::new() }
        $children[$parent].Add([int]$proc.ProcessId)
    }

    $seen = [System.Collections.Generic.HashSet[int]]::new()
    $stack = [System.Collections.Generic.Stack[int]]::new()
    foreach ($root in $Roots) { $stack.Push($root) }
    while ($stack.Count -gt 0) {
        $current = $stack.Pop()
        if (-not $seen.Add($current)) { continue }
        if ($children.ContainsKey($current)) {
            foreach ($child in $children[$current]) { $stack.Push($child) }
        }
    }
    return @($seen)
}

function Get-Snapshot {
    param([int[]]$Roots)

    $ids = Get-TreeIds -Roots $Roots
    if ($ids.Count -eq 0) { return $null }

    $privateWs = 0.0
    $workingSet = 0.0
    $privateBytes = 0.0
    $counterOk = $true
    try {
        $perf = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -Property IDProcess, WorkingSetPrivate, WorkingSet, PrivateBytes -ErrorAction Stop
        $wanted = [System.Collections.Generic.HashSet[int]]::new()
        foreach ($procId in $ids) { $null = $wanted.Add($procId) }
        $found = [System.Collections.Generic.HashSet[int]]::new()
        foreach ($row in $perf) {
            $rowId = [int]$row.IDProcess
            if ($rowId -eq 0 -or -not $wanted.Contains($rowId)) { continue }
            if (-not $found.Add($rowId)) { continue }
            $privateWs += [double]$row.WorkingSetPrivate
            $workingSet += [double]$row.WorkingSet
            $privateBytes += [double]$row.PrivateBytes
        }
    }
    catch {
        $counterOk = $false
    }

    $threads = 0
    $handles = 0
    $cpu = [TimeSpan]::Zero
    $live = 0
    foreach ($procId in $ids) {
        $proc = Get-Process -Id $procId -ErrorAction SilentlyContinue
        if ($null -eq $proc) { continue }
        $live++
        $threads += $proc.Threads.Count
        $handles += $proc.HandleCount
        # Вышедший между запросами процесс отдаёт null вместо времени.
        if ($proc.TotalProcessorTime) { $cpu += $proc.TotalProcessorTime }
        if (-not $counterOk) {
            # Запасной путь: частный рабочий набор недоступен, берём фиксированный размер.
            $privateWs += [double]$proc.PrivateMemorySize64
            $workingSet += [double]$proc.WorkingSet64
            $privateBytes += [double]$proc.PrivateMemorySize64
        }
    }
    if (-not $counterOk) { $privateWs = $privateBytes }

    [pscustomobject]@{
        Processes      = $live
        Threads        = $threads
        Handles        = $handles
        PrivateWsMb    = [math]::Round($privateWs / 1MB, 1)
        WorkingSetMb   = [math]::Round($workingSet / 1MB, 1)
        PrivateBytesMb = [math]::Round($privateBytes / 1MB, 1)
        Cpu            = $cpu
        PrivateWsSource = if ($counterOk) { 'perf' } else { 'commit' }
    }
}

function Get-ProcessBreakdown {
    # Разбивка по типам процессов: у Chromium строка renderer — это и есть
    # цена самой страницы, остальные строки — накладные расходы браузера.
    param([int[]]$Roots)

    $ids = Get-TreeIds -Roots $Roots
    $wanted = [System.Collections.Generic.HashSet[int]]::new()
    foreach ($procId in $ids) { $null = $wanted.Add($procId) }

    $perfById = @{}
    try {
        foreach ($row in (Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -Property IDProcess, WorkingSetPrivate)) {
            $rowId = [int]$row.IDProcess
            if ($rowId -gt 0 -and -not $perfById.ContainsKey($rowId)) { $perfById[$rowId] = [double]$row.WorkingSetPrivate }
        }
    }
    catch { }

    $rows = @{}
    foreach ($proc in (Get-CimInstance Win32_Process -Property ProcessId, Name, CommandLine)) {
        $procId = [int]$proc.ProcessId
        if (-not $wanted.Contains($procId)) { continue }

        $type = $proc.Name
        $cmd = [string]$proc.CommandLine
        if ($cmd -match '--type=([a-zA-Z0-9_-]+)') {
            $type = $Matches[1]
            if ($type -eq 'utility' -and $cmd -match 'network\.mojom') { $type = 'utility (сеть)' }
        }
        elseif ($cmd -match '--user-data-dir') { $type = 'browser (главный)' }

        $mb = if ($perfById.ContainsKey($procId)) { $perfById[$procId] / 1MB }
        else { ((Get-Process -Id $procId -ErrorAction SilentlyContinue).PrivateMemorySize64) / 1MB }
        if (-not $rows.ContainsKey($type)) { $rows[$type] = [pscustomobject]@{ Type = $type; Count = 0; Mb = 0.0 } }
        $rows[$type].Count++
        $rows[$type].Mb += [double]$mb
    }
    return @($rows.Values | Sort-Object -Property Mb -Descending)
}

function Remove-Tree {
    param([int[]]$Roots)
    # Два прохода: Chromium успевает перезапустить убитого потомка, пока мы идём по списку.
    for ($pass = 0; $pass -lt 2; $pass++) {
        foreach ($procId in (Get-TreeIds -Roots $Roots)) {
            Stop-Process -Id $procId -Force -ErrorAction SilentlyContinue
        }
        Start-Sleep -Milliseconds 300
    }
}

# --- запуск -------------------------------------------------------------

$roots = @()
$launched = $null
$label = ''

if ($PSCmdlet.ParameterSetName -eq 'Attach') {
    if ($ProcessId) {
        $roots = @($ProcessId | Where-Object { Get-Process -Id $_ -ErrorAction SilentlyContinue })
        $label = "процессы $($roots -join ', ')"
    }
    else {
        $found = @(Get-Process -Name $Name -ErrorAction SilentlyContinue)
        if ($found.Count -eq 0) { throw "Нет процессов с именем '$Name'." }
        $roots = @($found | ForEach-Object { $_.Id })
        $label = "$Name ($($roots.Count) шт.)"
    }
}
else {
    if (-not $Exe) {
        $Exe = switch ($Target) {
            'App' { Join-Path $repoRoot 'target\release\fasttracker.exe' }
            'Chrome' { Find-BrowserExe 'Chrome' }
            'Edge' { Find-BrowserExe 'Edge' }
            default { throw 'Для -Target Custom укажите -Exe.' }
        }
    }
    if (-not (Test-Path -LiteralPath $Exe)) {
        # Имя без пути (cmd.exe) ищем в PATH, как это сделал бы Start-Process.
        $fromPath = Get-Command -Name $Exe -ErrorAction SilentlyContinue
        if ($fromPath) { $Exe = $fromPath.Source } else { throw "Не найден $Exe" }
    }

    $argList = New-Object System.Collections.Generic.List[string]
    if ($Target -eq 'Chrome' -or $Target -eq 'Edge') {
        if (-not $ProfileDir) { $ProfileDir = Join-Path $env:LOCALAPPDATA 'FastTracker\bench\chromium' }
        New-Item -ItemType Directory -Path $ProfileDir -Force | Out-Null
        # Чистый профиль, один таб, без расширений: мерим продукт, а не зоопарк.
        $argList.Add("--user-data-dir=$ProfileDir")
        $argList.Add('--no-first-run')
        $argList.Add('--no-default-browser-check')
        $argList.Add('--disable-extensions')
        $argList.Add('--window-size=1600,1000')
        $argList.Add('--window-position=40,40')
        if ($Url) { $argList.Add($Url) }
        $label = "$([System.IO.Path]::GetFileName($Exe)) $Url"
    }
    else {
        if ($ExtraArgs) { $argList.Add($ExtraArgs) }
        $label = "$([System.IO.Path]::GetFileName($Exe)) $ExtraArgs"
    }

    $startInfo = @{
        FilePath    = $Exe
        PassThru    = $true
        ErrorAction = 'Stop'
    }
    if ($argList.Count -gt 0) { $startInfo.ArgumentList = $argList }
    if ($Hidden) { $startInfo.WindowStyle = 'Hidden' }
    $launched = Start-Process @startInfo
    $roots = @($launched.Id)
    Start-Sleep -Milliseconds 800
    $roots = @($roots | Where-Object { Get-Process -Id $_ -ErrorAction SilentlyContinue })
    if ($roots.Count -eq 0) { throw 'Процесс сразу завершился — мерить нечего.' }
}

Write-Host ("Замер: {0}" -f $label)
Write-Host ("{0} с, шаг {1} мс, прогрев {2} с, ядер в системе: {3}" -f $Seconds, $IntervalMs, $WarmupSeconds, $cores)
Write-Host ''
Write-Host ("{0,7} {1,4} {2,6} {3,7} {4,9} {5,9} {6,9} {7,7}" -f 't,с', 'проц', 'поток', 'хэндл', 'памятьМБ', 'commitМБ', 'WSМБ', 'ядер')
Write-Host ('-' * 68)

$watch = [System.Diagnostics.Stopwatch]::StartNew()
$prevCpu = $null
$prevAt = $null
$samples = [System.Collections.Generic.List[object]]::new()
$breakdown = @()

try {
    while ($watch.Elapsed.TotalSeconds -lt $Seconds) {
        $tick = [System.Diagnostics.Stopwatch]::StartNew()
        $snap = Get-Snapshot -Roots $roots
        if ($null -eq $snap -or $snap.Processes -eq 0) {
            # Процесс закрылся или упал посреди замера: итог по набранным точкам
            # полезнее, чем исключение на весь запуск.
            Write-Host ''
            Write-Host 'Дерево процессов завершилось — замер прекращён.'
            break
        }

        $now = $watch.Elapsed.TotalSeconds
        $coresUsed = $null
        if ($null -ne $prevCpu -and $now -gt $prevAt) {
            $coresUsed = [math]::Round(($snap.Cpu - $prevCpu).TotalSeconds / ($now - $prevAt), 3)
        }
        $prevCpu = $snap.Cpu
        $prevAt = $now

        $row = [pscustomobject]@{
            elapsed_s      = [math]::Round($now, 2)
            processes      = $snap.Processes
            threads        = $snap.Threads
            handles        = $snap.Handles
            private_ws_mb  = $snap.PrivateWsMb
            private_bytes_mb = $snap.PrivateBytesMb
            working_set_mb = $snap.WorkingSetMb
            cpu_cores      = $coresUsed
        }
        $samples.Add($row)

        $coreText = if ($null -eq $coresUsed) { '—' } else { '{0:N3}' -f $coresUsed }
        Write-Host ("{0,7:N1} {1,4} {2,6} {3,7} {4,9:N1} {5,9:N1} {6,9:N1} {7,7}" -f `
                $row.elapsed_s, $row.processes, $row.threads, $row.handles,
            $row.private_ws_mb, $row.private_bytes_mb, $row.working_set_mb, $coreText)

        # Один замер стоит около 0,7 с (WMI отдаёт частный рабочий набор только так),
        # поэтому шаг отсчитывается от начала итерации, а не после неё.
        $left = $IntervalMs - $tick.ElapsedMilliseconds
        if ($left -gt 0) { Start-Sleep -Milliseconds $left }
    }

    $breakdown = Get-ProcessBreakdown -Roots $roots
}
finally {
    if ($Csv -and $samples.Count -gt 0) {
        $path = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Csv)
        $samples | Export-Csv -LiteralPath $path -NoTypeInformation -Encoding utf8
        Write-Host ''
        Write-Host "CSV: $path"
    }
    if ($launched -and -not $KeepOpen) { Remove-Tree -Roots $roots }
}

function Get-Stats {
    param([double[]]$Values)
    if ($Values.Count -eq 0) { return $null }
    $sorted = @($Values | Sort-Object)
    $n = $sorted.Count
    $median = if ($n % 2 -eq 1) { $sorted[[int](($n - 1) / 2)] } else { ($sorted[[int]($n / 2 - 1)] + $sorted[[int]($n / 2)]) / 2 }
    $index95 = [int][math]::Max(0, [math]::Min($n - 1, [math]::Ceiling($n * 0.95) - 1))
    [pscustomobject]@{
        Median = [math]::Round($median, 1)
        Mean   = [math]::Round(($sorted | Measure-Object -Average).Average, 1)
        P95    = [math]::Round($sorted[$index95], 1)
        Min    = [math]::Round($sorted[0], 1)
        Max    = [math]::Round($sorted[$n - 1], 1)
    }
}

# Прогрев выбрасываем: старт (разбор кешей, первая отрисовка) — отдельная метрика.
$steady = @($samples | Where-Object { $_.elapsed_s -ge $WarmupSeconds })
if ($steady.Count -eq 0) { $steady = @($samples) }

$mem = Get-Stats -Values @($steady | ForEach-Object { [double]$_.private_ws_mb })
$commit = Get-Stats -Values @($steady | ForEach-Object { [double]$_.private_bytes_mb })
$cpuStats = Get-Stats -Values @($steady | Where-Object { $null -ne $_.cpu_cores } | ForEach-Object { [double]$_.cpu_cores })
$procStats = Get-Stats -Values @($steady | ForEach-Object { [double]$_.processes })

Write-Host ''
Write-Host ("Итог по установившемуся режиму (t >= {0} с, точек: {1})" -f $WarmupSeconds, $steady.Count)
if ($mem) {
    Write-Host ("  память, МБ      медиана {0,7:N1}   среднее {1,7:N1}   p95 {2,7:N1}   мин {3,7:N1}   макс {4,7:N1}" -f $mem.Median, $mem.Mean, $mem.P95, $mem.Min, $mem.Max)
}
if ($commit) {
    Write-Host ("  commit, МБ      медиана {0,7:N1}   среднее {1,7:N1}   p95 {2,7:N1}" -f $commit.Median, $commit.Mean, $commit.P95)
}
if ($cpuStats) {
    $pct = 100.0 * $cpuStats.Median / $cores
    Write-Host ("  процессор       медиана {0:N3} ядра ({1:N2} % системы)   p95 {2:N3} ядра   макс {3:N3}" -f $cpuStats.Median, $pct, $cpuStats.P95, $cpuStats.Max)
}
if ($procStats) {
    Write-Host ("  процессов       медиана {0:N0}   макс {1:N0}" -f $procStats.Median, $procStats.Max)
}
if ($samples.Count -gt 0 -and $samples[0].private_ws_mb -gt 0) {
    Write-Host ("  первый замер    {0:N1} МБ (старт, в итог не входит)" -f $samples[0].private_ws_mb)
}

if ($breakdown.Count -gt 0) {
    Write-Host ''
    Write-Host 'Из чего сложилось (последний снимок дерева):'
    foreach ($part in $breakdown) {
        Write-Host ("  {0,-22} {1,3} шт.   {2,9:N1} МБ" -f $part.Type, $part.Count, $part.Mb)
    }
    $renderer = $breakdown | Where-Object { $_.Type -eq 'renderer' }
    if ($renderer) {
        Write-Host ("  в том числе страница (renderer): {0:N1} МБ" -f (($renderer | Measure-Object -Property Mb -Sum).Sum))
    }
}
