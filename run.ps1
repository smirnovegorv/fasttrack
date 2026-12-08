# Запуск FastTracker.
#
# Токен берётся из переменной FASTTRACKER_TOKEN, а если её нет — из файла
# ~/.yandex/tracker.token (формат «TOKEN=...» или просто строка с токеном).
# Так токен не нужно копировать в настройки приложения.

$ErrorActionPreference = 'Stop'

$exe = Join-Path $PSScriptRoot 'target\release\fasttracker.exe'
if (-not (Test-Path $exe)) {
    Write-Host 'Сначала соберите приложение: cargo build --release -p ft-app' -ForegroundColor Yellow
    exit 1
}

if (-not $env:FASTTRACKER_TOKEN) {
    $tokenFile = Join-Path $env:USERPROFILE '.yandex\tracker.token'
    if (Test-Path $tokenFile) {
        $line = (Get-Content $tokenFile | Where-Object { $_ -match '\S' } | Select-Object -First 1).Trim()
        if ($line -match '^\s*TOKEN\s*=\s*(.+)$') {
            $env:FASTTRACKER_TOKEN = $Matches[1].Trim()
        } else {
            $env:FASTTRACKER_TOKEN = $line
        }
        Write-Host "Токен взят из $tokenFile" -ForegroundColor DarkGray
    } else {
        Write-Host 'Токен не найден: задайте FASTTRACKER_TOKEN или положите файл token в каталог настроек приложения.' -ForegroundColor Yellow
    }
}

Start-Process -FilePath $exe
