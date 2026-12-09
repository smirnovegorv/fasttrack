//! Один экземпляр приложения.
//!
//! Первый запуск занимает локальный порт и слушает его. Повторный запуск
//! видит занятый порт, просит показать окно и выходит — так пользователь
//! не получает второй процесс и вторую плитку в панели задач.
//!
//! Порт вместо именованного мьютекса: в проекте запрещён `unsafe`, а свой
//! системный вызов для мьютекса пришлось бы писать на нём.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

/// Локальный адрес, по которому первый экземпляр слушает просьбы.
const ADDRESS: &str = "127.0.0.1:43917";

/// Просьба показать окно.
const SHOW: &[u8] = b"show\n";

/// Есть ли непоказанная просьба показать окно.
static SHOW_REQUESTED: AtomicBool = AtomicBool::new(false);

/// Контекст интерфейса: через него слушающий поток будит окно.
static CONTEXT: Mutex<Option<eframe::egui::Context>> = Mutex::new(None);

/// Чем закончился захват единственного экземпляра.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Startup {
    /// Мы первые: порт занят нами, слушаем просьбы.
    Primary,
    /// Приложение уже запущено и попросило показать окно.
    AlreadyRunning,
}

/// Пытается стать единственным экземпляром.
pub fn acquire() -> Startup {
    start(ADDRESS).0
}

/// То же, но с явным адресом: тест берёт свободный порт.
fn start(address: &str) -> (Startup, Option<u16>) {
    match TcpListener::bind(address) {
        Ok(listener) => {
            let port = listener.local_addr().ok().map(|address| address.port());
            std::thread::spawn(move || listen(listener));
            (Startup::Primary, port)
        }
        // Порт занят: скорее всего это уже работающее приложение.
        Err(_) => {
            if let Ok(address) = address.parse_socket_address() {
                ask_to_show(address.port());
            }
            (Startup::AlreadyRunning, None)
        }
    }
}

/// Запоминает контекст, чтобы слушающий поток мог разбудить окно.
pub fn attach(ctx: &eframe::egui::Context) {
    let mut stored = CONTEXT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *stored = Some(ctx.clone());
}

/// Была ли просьба показать окно с прошлого раза.
pub fn take_show_request() -> bool {
    SHOW_REQUESTED.swap(false, Ordering::Relaxed)
}

/// Просит работающее приложение показать окно.
fn ask_to_show(port: u16) {
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
        return;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let _ = stream.write_all(SHOW);
}

/// Слушает просьбы, пока приложение работает.
fn listen(listener: TcpListener) {
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else {
            continue;
        };

        let mut buffer = [0u8; 64];
        let read = stream.read(&mut buffer).unwrap_or(0);
        if !buffer[..read].starts_with(b"show") {
            continue;
        }

        SHOW_REQUESTED.store(true, Ordering::Relaxed);
        if let Some(ctx) = CONTEXT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            ctx.request_repaint();
        }
    }
}

/// Порт из строки адреса вида `127.0.0.1:43917`.
trait SocketAddress {
    fn parse_socket_address(&self) -> Result<std::net::SocketAddr, ()>;
}

impl SocketAddress for str {
    fn parse_socket_address(&self) -> Result<std::net::SocketAddr, ()> {
        self.parse().map_err(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_launch_asks_to_show_and_stops() {
        // Свободный порт: тест не зависит от того, запущено ли приложение.
        let (first, port) = start("127.0.0.1:0");
        assert_eq!(first, Startup::Primary);
        let port = port.expect("порт известен");
        let _ = take_show_request();

        let (second, _) = start(&format!("127.0.0.1:{port}"));
        assert_eq!(second, Startup::AlreadyRunning);

        // Просьба доходит до первого экземпляра.
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            if take_show_request() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        panic!("первый экземпляр не получил просьбу");
    }
}
