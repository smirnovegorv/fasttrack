//! Связь MCP-сервера с работающим приложением.
//!
//! Сервер живёт в отдельном потоке и не имеет доступа к модели окна. Всё, что
//! ему действительно нужно от интерфейса, собрано в [`AppLink`]: какая доска
//! открыта, под какой учётной записью работает пользователь и куда сообщить
//! об изменении, чтобы окно перечитало данные.

use ft_api::Credentials;
use ft_core::{Board, IssueKey};

/// Что известно о текущей доске.
///
/// Задачи сюда не входят: их сервер читает из API свежими, чтобы агент видел
/// состояние Трекера, а не то, что успело загрузиться в окно.
#[derive(Clone, Debug)]
pub struct BoardView {
    pub board: Board,
    /// Сколько задач доски загружено в интерфейсе.
    pub loaded: usize,
    /// Есть ли в Трекере задачи за пределами загруженных страниц.
    pub has_more: bool,
}

/// Изменение, сделанное через MCP: по нему окно перечитывает данные.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub key: IssueKey,
    /// Что именно изменили: «текст», «статус», «комментарий».
    pub action: String,
}

/// Приложение, к которому подключён сервер.
///
/// Реализация должна быть потокобезопасной: методы зовутся из потоков
/// HTTP-сервера.
pub trait AppLink: Send + Sync {
    /// Текущая доска или `None`, пока пользователь не открыл доску.
    fn board(&self) -> Option<BoardView>;

    /// Учётные данные Трекера. `None` — пользователь ещё не вошёл.
    fn credentials(&self) -> Option<Credentials>;

    /// Сообщает окну, что задача изменена.
    fn changed(&self, change: Change);
}

#[cfg(test)]
pub mod testing {
    //! Заглушки для тестов без окна.

    use std::sync::{Arc, Mutex};

    use super::*;

    /// Приложение-заглушка: доска и учётные данные задаются тестом.
    #[derive(Debug, Default)]
    pub struct FakeLink {
        pub board: Mutex<Option<BoardView>>,
        pub credentials: Mutex<Option<Credentials>>,
        pub changes: Mutex<Vec<Change>>,
    }

    impl FakeLink {
        pub fn new() -> Arc<Self> {
            Arc::new(Self::default())
        }
    }

    impl AppLink for FakeLink {
        fn board(&self) -> Option<BoardView> {
            self.board.lock().expect("доска не отравлена").clone()
        }

        fn credentials(&self) -> Option<Credentials> {
            self.credentials
                .lock()
                .expect("учётные данные не отравлены")
                .clone()
        }

        fn changed(&self, change: Change) {
            self.changes
                .lock()
                .expect("журнал изменений не отравлен")
                .push(change);
        }
    }
}
