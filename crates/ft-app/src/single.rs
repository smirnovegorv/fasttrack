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
    match TcpListener::bind(ADDRESS) {
        Ok(listener) => {
            std::thread::spawn(move || listen(listener));
            Startup::Primary
        }
        // Порт занят: скорее всего это уже работающее приложение.
        Err(_) => {
            ask_to_show();
            Startup::AlreadyRunning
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
fn ask_to_show() {
    let Ok(mut stream) = TcpStream::connect(ADDRESS) else {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_launch_asks_to_show_and_stops() {
        // Первый запуск занимает порт.
        assert_eq!(acquire(), Startup::Primary);
        let _ = take_show_request();

        // Второй видит занятый порт и просит показать окно.
        assert_eq!(acquire(), Startup::AlreadyRunning);

        // Просьба доходит до первого экземпляра: слушающий поток успевает
        // её принять за доли секунды.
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
