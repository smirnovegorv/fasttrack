# Окружение разработчика

Сборка, проверки и служебные режимы. Общее устройство проекта и правила —
[AGENTS.md](../AGENTS.md).

## Что нужно

- Rust 1.100+ (`rustup`), компоненты `rustfmt` и `clippy`:

  ```
  rustup component add rustfmt clippy
  ```

- Линкер — см. раздел для своей платформы.
- Системные шрифты Windows (Segoe UI): приложение берёт их для интерфейса.

## Windows

### MinGW (текущая сборочная среда проекта)

```
winget install Rustlang.Rustup
winget install BrechtSanders.WinLibs.POSIX.UCRT
rustup default stable-x86_64-pc-windows-gnu
rustup component add rustfmt clippy
```

`cargo` ищет компилятор по имени `gcc`, поэтому каталог `mingw64\bin` из
пакета WinLibs должен быть в `PATH` при сборке — вместе с `~\.cargo\bin`:

```powershell
$env:Path = "$env:USERPROFILE\.cargo\bin;C:\Users\<пользователь>\AppData\Local\Microsoft\WinGet\Packages\BrechtSanders.WinLibs.POSIX.UCRT_*\mingw64\bin;$env:Path"
```

### MSVC (альтернатива)

Нужны Visual Studio Build Tools с рабочей нагрузкой «Разработка классических
приложений на C++»; после установки ничего настраивать не требуется,
`rustup` по умолчанию использует `stable-x86_64-pc-windows-msvc`.

## macOS и Linux

```
# macOS
xcode-select --install

# Debian/Ubuntu
sudo apt install libgl1-mesa-dev libxkbcommon-dev libwayland-dev
```

На этих системах связка ключей для токена не подключена: он сохраняется в файл
`token` в каталоге настроек.

## Проверки перед коммитом

```powershell
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Тесты не обращаются к сети и не требуют токена: клиент работает через
заглушку транспорта, данные берутся из `crates/ft-api/tests/fixtures`.
Фикстуры обезличены — настоящих ключей задач, имён и почт в них нет.

## Запуск

```
run.cmd
```

Ярлык берёт токен из `~/.yandex/tracker.token` (или из переменной
окружения `FASTTRACKER_TOKEN`) и открывает собранное приложение. Вручную:

```
set FASTTRACKER_TOKEN=<токен>
target\release\fasttracker.exe
```

Вход через Яндекс настраивается один раз — см. раздел «Вход через Яндекс»
в [README.md](../README.md).

## Служебные режимы без окна

```
fasttracker smoke --org <идентификатор> --board <номер> [--query <запрос>] [--kind 360|cloud]
fasttracker write-test --org <идентификатор> --queue ARCHGAN [--key <задача>]
```

`smoke` печатает состав доски — удобно проверять запросы и тайминги.
`write-test` создаёт и закрывает тестовую задачу; запускать только в очереди,
где запись разрешена.

## Токен для ручной проверки

Токен запрашивается через OAuth-приложение Яндекса с правами
`tracker:read` (для записи — `tracker:write`). В запросах передаётся
заголовком `Authorization: OAuth <токен>`, организация — `X-Org-ID`
(Яндекс 360) или `X-Cloud-Org-ID` (Yandex Cloud).

Приложение хранит токен в «Хранилище учётных данных» Windows (запись
`FastTracker` / `tracker-token`), файл — только запасной путь. Печатать
токен в вывод и коммитить нельзя.

Для списка облачных организаций используется отдельный IAM-токен Yandex Cloud
(запись `FastTracker` / `cloud-token`): его выдаёт браузерный вход через
`auth.yandex.cloud` с публичным клиентом Yandex Cloud CLI, и он живёт около
12 часов. В запросах к Organization Manager он передаётся как `Bearer`.

Рабочую доску менять нельзя — см. [api-notes.md](api-notes.md).

## Установщик и обновления

Установщик собирает [Velopack](https://docs.velopack.io/): он же отвечает за
обновления и удаление. Нужен .NET SDK (только на машине сборки, в готовом
продукте его нет) и инструмент `vpk`:

```powershell
dotnet tool install -g vpk
.\packaging\pack.ps1 -Version 0.2.0
```

Скрипт собирает `target\release\fasttracker.exe` и кладёт в `build\releases`:

| Файл | Что это |
|---|---|
| `FastTracker-win.msi` | установщик со страницей лицензии (`--instLicense`), ставит в профиль пользователя |
| `FastTracker-win-Setup.exe` | тот же установщик в режиме «в один клик», без страниц |
| `FastTracker-<версия>-full.nupkg` | полный пакет обновления |
| `FastTracker-<версия>-delta.nupkg` | разница с прошлой версией (если прошлый релиз скачан) |
| `releases.win.json` | лента релизов: по ней приложение узнаёт о новой версии |

Версия должна совпадать с `[workspace.package].version` в `Cargo.toml`:
приложение показывает её в «О программе», а Velopack по ней решает, что
обновление новее.

Релиз публикуется workflow `.github/workflows/release.yml` по тегу `v*`:
он скачивает прошлый релиз (для разностного пакета), собирает MSI и
выкладывает ассеты в GitHub Releases через `vpk upload github`.

Приложение проверяет ленту при запуске и по пункту «Проверить обновления»
в меню «⋯»; установка перезапускает его, после чего Velopack заменяет файлы.
Подробности — в [docs/legal/PRIVACY.md](legal/PRIVACY.md).
