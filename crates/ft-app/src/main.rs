//! FastTracker — нативный клиент Яндекс Трекера.
//!
//! Без аргументов открывается окно. Служебные режимы `smoke` и `write-test`
//! остаются для проверки API из консоли.

// В release окно приложения не должно тянуть за собой консоль: служебные
// режимы запускают из уже открытого терминала, и вывод наследуется от него.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod args;
mod attachments;
mod board_view;
mod config;
mod description;
mod issue_cache;
mod issue_panel;
mod login;
mod mcp;
mod model;
mod secret;
mod single;
mod smoke;
mod theme;
mod tray;
mod widgets;
mod worker;
mod write_test;

use eframe::egui;

const USAGE: &str = "\
FastTracker

  fasttracker
      Открывает окно приложения.

  fasttracker smoke --org <идентификатор> --board <номер> [--query <запрос>] [--kind 360|cloud]
      Читает доску и печатает задачи по колонкам.

  fasttracker write-test --org <идентификатор> --queue <ключ очереди> [--key <задача>] [--kind 360|cloud]
      Проверяет запись: создаёт задачу, меняет статус, комментирует, правит
      поля и закрывает её. Пишет только в указанную очередь.

Токен берётся из переменной окружения FASTTRACKER_TOKEN.";

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();

    if let Err(error) = run(&argv) {
        eprintln!("Ошибка: {error}");
        std::process::exit(1);
    }
}

fn run(argv: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    match argv.first().map(String::as_str) {
        None => run_window(),
        Some("smoke") => smoke::run(&args::parse_smoke(&argv[1..])?),
        Some("write-test") => write_test::run(&args::parse_write_test(&argv[1..])?),
        Some("--help" | "-h" | "help") => {
            println!("{USAGE}");
            Ok(())
        }
        Some(other) => Err(format!("неизвестная команда: {other}\n\n{USAGE}").into()),
    }
}

/// Параметры окна: размеры, заголовок и значок приложения.
fn viewport_builder() -> egui::ViewportBuilder {
    let builder = egui::ViewportBuilder::default()
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([1000.0, 640.0])
        .with_title("FastTracker");

    match tray::window_icon() {
        Some(icon) => builder.with_icon(icon),
        None => builder,
    }
}

fn run_window() -> Result<(), Box<dyn std::error::Error>> {
    // Второй экземпляр только просит показать уже открытое окно.
    if single::acquire() == single::Startup::AlreadyRunning {
        return Ok(());
    }

    let options = eframe::NativeOptions {
        // wgpu на этой машине не поднимается, поэтому рендерер задаётся явно.
        renderer: eframe::Renderer::Glow,
        viewport: viewport_builder(),
        ..Default::default()
    };

    eframe::run_native(
        "fasttracker",
        options,
        Box::new(|cc| {
            theme::install(&cc.egui_ctx);
            single::attach(&cc.egui_ctx);
            Ok(Box::new(app::FastTrackerApp::new(cc)))
        }),
    )?;

    Ok(())
}
