# Окружение разработчика

## Что нужно

- Rust 1.95+ (`rustup`), компоненты `rustfmt` и `clippy`:
  ```
  rustup component add rustfmt clippy
  ```
- Линкер — см. раздел для своей платформы.

## Windows

Проект собирается двумя способами.

### MSVC (стандартный путь)

Нужны Visual Studio Build Tools с рабочей нагрузкой «Разработка классических
приложений на C++». После установки ничего настраивать не требуется:
`rustup` по умолчанию использует таргет `stable-x86_64-pc-windows-msvc`.

### MinGW (без прав администратора)

Если установить Build Tools нельзя, подойдёт MinGW:

```
winget install Rustlang.Rustup
winget install BrechtSanders.WinLibs.POSIX.UCRT
rustup default stable-x86_64-pc-windows-gnu
rustup component add rustfmt clippy
```

Каталог `mingw64\bin` из пакета WinLibs должен быть в `PATH` при сборке.
`cargo` найдёт компилятор по имени `gcc`.

Ограничение: часть библиотек с C-зависимостями на таргете `gnu` собирается
хуже, чем на `msvc`. Для текущего набора зависимостей всё работает.

## macOS и Linux

Линкер и системные библиотеки для egui:

```
# macOS
xcode-select --install

# Debian/Ubuntu
sudo apt install libgl1-mesa-dev libxkbcommon-dev libwayland-dev
```

## Проверки перед коммитом

```
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Тесты не обращаются к сети и не требуют токена: клиент работает через
заглушку транспорта, данные берутся из `crates/ft-api/tests/fixtures`.

## Токен для ручной проверки

Если нужно вручную дёрнуть API (только чтение), токен запрашивается через
OAuth-приложение Яндекса с правами `tracker:read` и передаётся заголовком
`Authorization: OAuth <токен>`. Идентификатор организации обязателен:
`X-Cloud-Org-ID` для Yandex Cloud, `X-Org-ID` для Яндекс 360.

Рабочую доску при этом менять нельзя — см. [api-notes.md](api-notes.md).
