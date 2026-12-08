//! FastTracker — нативный клиент Яндекс Трекера.
//!
//! Пока это служебные режимы: `smoke` читает доску, `write-test` проверяет
//! запись в разрешённой очереди. Интерфейс появится на следующем шаге.

mod args;
mod smoke;
mod write_test;

const USAGE: &str = "\
FastTracker

  fasttracker smoke --org <идентификатор> --board <номер> [--kind 360|cloud]
      Читает доску и печатает задачи по колонкам.

  fasttracker write-test --org <идентификатор> --queue <ключ очереди> [--kind 360|cloud]
      Проверяет запись: создаёт задачу, меняет статус, комментирует, правит
      поля и закрывает её. Пишет только в указанную очередь.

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
        "write-test" => write_test::run(&args::parse_write_test(&argv[1..])?),
        other => Err(format!("неизвестная команда: {other}\n\n{USAGE}").into()),
    }
}
