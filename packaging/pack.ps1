# Сборка установщика FastTracker.
#
# Собирает exe и упаковывает его Velopack-релизом: MSI со страницей лицензии,
# пакеты полного и разностного обновления, ленту releases.win.json — по ней
# приложение узнаёт о новой версии.
#
# Пример:
#   .\packaging\pack.ps1 -Version 0.2.0
#   .\packaging\pack.ps1 -Version 0.2.0 -SkipBuild
#
# vpk — инструмент .NET; поставить его один раз:
#   dotnet tool install -g vpk

[CmdletBinding()]
param(
    # Версия релиза в формате semver2. По умолчанию — из Cargo.toml.
    [string]$Version,

    # Куда положить готовые файлы (от корня репозитория).
    [string]$OutputDir = "build\releases",

    # Не пересобирать exe: брать уже готовый target\release\fasttracker.exe.
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
$stage = Join-Path $root "build\pack"
$releases = Join-Path $root $OutputDir
$exe = Join-Path $root "target\release\fasttracker.exe"

function Get-WorkspaceVersion {
    $manifest = Get-Content (Join-Path $root "Cargo.toml") -Raw
    if ($manifest -match '(?m)^\[workspace\.package\][\s\S]*?^version\s*=\s*"([^"]+)"') {
        return $Matches[1]
    }
    throw "не нашёл версию в Cargo.toml: раздел [workspace.package]"
}

if (-not $Version) {
    $Version = Get-WorkspaceVersion
}
$Version = $Version.TrimStart("v")
if ($Version -notmatch '^\d+\.\d+\.\d+([-.+].+)?$') {
    throw "версия '$Version' не похожа на semver2 (нужно, например, 0.2.0)"
}

# vpk ставится как инструмент .NET и живёт в профиле пользователя.
$env:Path = "$env:USERPROFILE\.dotnet\tools;$env:Path"
$vpk = Get-Command vpk -ErrorAction SilentlyContinue
if (-not $vpk) {
    throw "не найден vpk: установите его командой 'dotnet tool install -g vpk'"
}

if (-not $SkipBuild) {
    Push-Location $root
    try {
        Write-Host "Сборка exe…" -ForegroundColor Cyan
        & cargo build --release -p ft-app
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build завершился с ошибкой"
        }
    }
    finally {
        Pop-Location
    }
}

if (-not (Test-Path $exe)) {
    throw "нет файла ${exe}: соберите release-сборку без -SkipBuild"
}

# В пакет кладём только сам exe: в target\release рядом лежат каталоги
# сборки, и упаковщик втянул бы их в установщик.
if (Test-Path $stage) {
    Remove-Item $stage -Recurse -Force
}
New-Item -ItemType Directory -Path $stage | Out-Null
Copy-Item $exe $stage

Write-Host "Упаковка FastTracker $Version…" -ForegroundColor Cyan
& vpk pack `
    --packId FastTracker `
    --packVersion $Version `
    --packDir $stage `
    --mainExe fasttracker.exe `
    --packTitle "FastTracker" `
    --icon (Join-Path $root "crates\ft-app\assets\icon.ico") `
    --runtime win-x64 `
    --outputDir $releases `
    --msi `
    --instLocation PerUser `
    --instLicense (Join-Path $root "docs\legal\EULA-INSTALLER.txt")

if ($LASTEXITCODE -ne 0) {
    throw "vpk pack завершился с ошибкой"
}

Write-Host ""
Write-Host "Готово: $releases" -ForegroundColor Green
Get-ChildItem $releases | Sort-Object Name | ForEach-Object { "  $($_.Name)" }
