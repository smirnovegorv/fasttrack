//! FastTracker — нативный клиент Яндекс Трекера.
//!
//! Пока это только служебный режим `smoke`: он читает настоящую доску и
//! печатает сводку. Интерфейс появится на следующем шаге.

mod args;
mod smoke;

const USAGE: &str = "\
FastTracker

  fasttracker smoke --org <идентификатор> --board <номер> [--kind 360|cloud]

Проверяет доступ к доске и печатает задачи по колонкам. Только чтение.
Токен берётся из переменной окружения FASTTRACKER_TOKEN.";

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();

    if argv.is_empty() {
        eprintln!("{USAGE}");
        std::process::exit(2);
    }

    if let Err(error) = run(&argv) {
        eprintln!("Ошибка: {error}");
        std::process::exit(1);
    }
}

fn run(argv: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    match argv[0].as_str() {
        "smoke" => smoke::run(&args::parse_smoke(&argv[1..])?),
        other => Err(format!("неизвестная команда: {other}\n\n{USAGE}").into()),
    }
}
