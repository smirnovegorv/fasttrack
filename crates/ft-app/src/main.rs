//! FastTracker — нативный клиент Яндекс Трекера.
//!
//! Без аргументов открывается окно. Служебные режимы `smoke` и `write-test`
//! остаются для проверки API из консоли.

// В release окно приложения не должно тянуть за собой консоль: служебные
// режимы запускают из уже открытого терминала, и вывод наследуется от него.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod about;
mod app;
mod args;
mod attachments;
mod autostart;
mod board_view;
mod build_info;
mod clipboard;
mod config;
mod description;
mod diagnostics;
mod issue_cache;
mod issue_panel;
mod journal_window;
mod login;
mod mcp;
mod model;
mod move_form;
mod notifications;
mod secret;
mod settings;
mod single;
mod smoke;
mod system;
mod theme;
mod tray;
mod uninstall;
mod updates;
mod widgets;
mod worker;
mod write_test;

use eframe::egui;

use crate::config::Config;

const USAGE: &str = "\
FastTracker

  fasttracker
      Открывает окно приложения.

  fasttracker --version
      Печатает версию, дату сборки и коммит.

  fasttracker smoke --org <идентификатор> --board <номер> [--query <запрос>] [--kind 360|cloud]
      Читает доску и печатает задачи по колонкам.

  fasttracker write-test --org <идентификатор> --queue <ключ очереди> [--key <задача>] [--kind 360|cloud]
      Проверяет запись: создаёт задачу, меняет статус, комментирует, правит
      поля и закрывает её. Пишет только в указанную очередь.

Токен берётся из переменной окружения FASTTRACKER_TOKEN.
Журнал: %LOCALAPPDATA%\\FastTracker\\logs. Подробнее — FASTTRACKER_LOG=debug.";

fn main() {
    // Velopack первым: при установке, обновлении и удалении он запускает
    // приложение с особыми аргументами (`--veloapp-*`) и ждёт быстрого
    // выхода. До удаления вызывается наш хук: он стирает настройки и токен,
    // которые лежат вне папки установки.
    velopack_startup();

    let argv: Vec<String> = std::env::args().skip(1).collect();

    // Журнал настраивается до всего остального: иначе ошибка запуска не
    // попадёт никуда — в release-сборке консоли нет.
    diagnostics::init();

    if let Err(error) = run(&argv) {
        ft_log::error("app", format!("ошибка запуска: {error}"));
        eprintln!("Ошибка: {error}");
        std::process::exit(1);
    }
}

/// Обрабатывает события установки, обновления и удаления.
///
/// На Windows Velopack умеет вызывать наш код перед удалением; на других
/// системах установщика нет, и вызов остаётся холостым.
#[cfg(windows)]
fn velopack_startup() {
    velopack::VelopackApp::build()
        .on_before_uninstall_fast_callback(|_version| uninstall::run())
        .run();
}

#[cfg(not(windows))]
fn velopack_startup() {
    velopack::VelopackApp::build().run();
}

fn run(argv: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    match argv.first().map(String::as_str) {
        None => run_window(),
        Some("--version" | "-V" | "version") => {
            println!("{}", build_info::title_line());
            Ok(())
        }
        Some("smoke") => smoke::run(&args::parse_smoke(&argv[1..])?),
        Some("write-test") => write_test::run(&args::parse_write_test(&argv[1..])?),
        Some("--help" | "-h" | "help") => {
            println!("{USAGE}");
            Ok(())
        }
        Some(other) => Err(format!("неизвестная команда: {other}\n\n{USAGE}").into()),
    }
}

/// Параметры окна: размеры, положение, заголовок и значок приложения.
///
/// Положение и размер берутся из настроек: окно должно открываться там, где
/// его оставили, а не по центру каждый раз.
fn viewport_builder(config: &Config) -> egui::ViewportBuilder {
    let mut builder = egui::ViewportBuilder::default()
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([1000.0, 640.0])
        .with_title("FastTracker");

    if let Some(window) = config.window.filter(|window| window.is_usable()) {
        builder = builder
            .with_inner_size([window.width, window.height])
            .with_position([window.x, window.y])
            // Развёрнутое окно открывается развёрнутым: размер и место нужны
            // как запасные — к ним окно вернётся, если его развернуть обратно.
            .with_maximized(window.maximized);
    }

    match tray::window_icon() {
        Some(icon) => builder.with_icon(icon),
        None => builder,
    }
}

fn run_window() -> Result<(), Box<dyn std::error::Error>> {
    // Второй экземпляр только просит показать уже открытое окно.
    if single::acquire() == single::Startup::AlreadyRunning {
        ft_log::info("app", "второй экземпляр: прошу показать окно");
        return Ok(());
    }

    // Отметка о запуске: если процесс завершится не штатно, следующий старт
    // скажет об этом в журнале и в строке состояния.
    diagnostics::begin_run();

    let config = Config::default_path()
        .as_deref()
        .map(Config::load)
        .unwrap_or_default();
    let options = eframe::NativeOptions {
        // wgpu на этой машине не поднимается, поэтому рендерер задаётся явно.
        renderer: eframe::Renderer::Glow,
        viewport: viewport_builder(&config),
        // Ctrl+V с файлами в буфере не порождает события вставки: путь файла
        // не текст, а картинку eframe обрабатывает отдельно. Поэтому клавиши
        // забираем сами — `clipboard::translate`.
        clipboard_shortcuts: false,
        ..Default::default()
    };

    let result = eframe::run_native(
        "fasttracker",
        options,
        Box::new(|cc| {
            theme::install(&cc.egui_ctx);
            single::attach(&cc.egui_ctx);
            Ok(Box::new(app::FastTrackerApp::new(cc)))
        }),
    );

    // Обычно отметку снимает `on_exit`; здесь — на случай, если eframe вышел
    // с ошибкой, не дойдя до него.
    diagnostics::finish_run();
    result?;

    Ok(())
}
