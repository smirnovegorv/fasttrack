//! Настройки приложения: сохранённые организации, выбранная доска и токен.
//!
//! Всё лежит в каталоге настроек пользователя. Токен, полученный входом через
//! Яндекс, приложение сохраняет там же, чтобы следующий запуск не спрашивал
//! вход заново; переменная окружения по-прежнему важнее файла. Каталог
//! принадлежит учётной записи Windows, другие пользователи машины в него не
//! попадают.

use std::path::{Path, PathBuf};

use ft_api::{OrgKind, Organization, Token};
use serde::{Deserialize, Serialize};

/// Имя каталога приложения в настройках пользователя.
const APP_DIR: &str = "FastTracker";
const CONFIG_FILE: &str = "config.json";
const TOKEN_FILE: &str = "token";

/// Порт MCP-сервера по умолчанию: соседний с портом единственного экземпляра.
pub const MCP_PORT: u16 = 43918;

/// Переменная окружения с токеном: удобна для запуска из консоли и CI.
pub const TOKEN_ENV: &str = "FASTTRACKER_TOKEN";

/// Переменная окружения с идентификатором OAuth-приложения.
pub const OAUTH_CLIENT_ENV: &str = "FASTTRACKER_OAUTH_CLIENT_ID";

/// Переменная окружения с адресом возврата браузера.
pub const OAUTH_REDIRECT_ENV: &str = "FASTTRACKER_OAUTH_REDIRECT";

/// Адрес возврата по умолчанию: его же показывает экран входа, чтобы можно
/// было сверить с настройками OAuth-приложения.
pub const DEFAULT_REDIRECT: &str = "http://127.0.0.1:21332/callback";

/// Версия формата снимка [`Config::watch`].
///
/// Снимок прошлой версии не знает о заголовке, приоритете и сроке: после
/// обновления любое такое поле выглядело бы изменённым, и уведомления
/// посыпались бы на все задачи. Поэтому снимок другой версии только
/// запоминается заново, без сравнения.
pub const WATCH_SNAPSHOT_VERSION: u32 = 2;

/// Состояние задачи в прошлую проверку: по нему видно, что изменилось.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchedIssue {
    pub key: String,
    #[serde(default)]
    pub status: String,
    /// Название статуса для текста уведомления.
    #[serde(default)]
    pub status_display: String,
    #[serde(default)]
    pub assignee: Option<String>,
    #[serde(default)]
    pub comments: u32,
    /// Заголовок на прошлую проверку: по нему видно переименование.
    #[serde(default)]
    pub summary: String,
    /// Ключ приоритета и его название: `None` — приоритет не задан.
    #[serde(default)]
    pub priority: Option<String>,
    #[serde(default)]
    pub priority_display: Option<String>,
    /// Срок в виде `ГГГГ-ММ-ДД`: так его проще сравнивать, чем дату.
    #[serde(default)]
    pub deadline: Option<String>,
}

/// Организация, которую пользователь добавил вручную.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedOrganization {
    pub id: String,
    pub kind: OrgKind,
    pub title: String,
}

impl SavedOrganization {
    pub fn new(id: impl Into<String>, kind: OrgKind, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind,
            title: title.into(),
        }
    }

    pub fn organization(&self) -> Organization {
        match self.kind {
            OrgKind::Cloud => Organization::cloud(&self.id),
            OrgKind::Yandex360 => Organization::yandex360(&self.id),
        }
    }
}

/// Положение и размер главного окна на экране.
///
/// Хранится в точках egui, как их отдаёт система: при следующем запуске окно
/// встаёт туда же и того же размера, а не по центру.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WindowGeometry {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// Было ли окно развёрнуто на весь экран.
    ///
    /// Поля `x`, `y`, `width` и `height` при этом хранят последнее обычное
    /// положение и размер: к ним окно вернётся, если его развернуть обратно.
    #[serde(default)]
    pub maximized: bool,
}

impl WindowGeometry {
    /// Годится ли сохранённое значение для запуска окна.
    ///
    /// Битый файл настроек или запись от другой системы могут дать нули и
    /// `NaN` — тогда окно открывается размером по умолчанию.
    pub fn is_usable(self) -> bool {
        let finite = [self.x, self.y, self.width, self.height]
            .iter()
            .all(|value| value.is_finite());
        finite && self.width >= 320.0 && self.height >= 240.0
    }
}

/// По чему сортируются карточки на доске.
///
/// Имена значений фиксированы в файле настроек: переименование сделает
/// сохранённую сортировку неизвестной, и доска откроется по умолчанию.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedSortKey {
    #[default]
    Created,
    Updated,
    Priority,
}

/// Выбранная тема оформления.
///
/// По умолчанию приложение следует теме Windows. Имена значений фиксированы
/// в файле настроек: переименование сделает выбор неизвестным, и тема снова
/// станет системной.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedTheme {
    /// Как в Windows: светлая или тёмная; контрастная схема важнее выбора.
    #[default]
    System,
    /// Всегда светлая.
    Light,
    /// Всегда тёмная.
    Dark,
}

/// Состояние отображения доски: порядок карточек и свёрнутые колонки.
///
/// Хранится для каждой доски отдельно: колонки у досок разные, и свернуть
/// «Готово» на одной не значит свернуть одноимённую на другой. Организация
/// входит в ключ, потому что номера досок уникальны только внутри неё.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedBoardView {
    #[serde(default)]
    pub organization: String,
    #[serde(default)]
    pub board: u64,
    #[serde(default)]
    pub sort: SavedSortKey,
    #[serde(default)]
    pub descending: bool,
    /// Идентификаторы свёрнутых колонок этой доски.
    #[serde(default)]
    pub collapsed: Vec<String>,
}

impl SavedBoardView {
    pub fn new(organization: impl Into<String>, board: u64) -> Self {
        Self {
            organization: organization.into(),
            board,
            sort: SavedSortKey::default(),
            descending: false,
            collapsed: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub organizations: Vec<SavedOrganization>,
    /// Идентификатор выбранной организации.
    #[serde(default)]
    pub selected: Option<String>,
    /// Номер выбранной доски.
    #[serde(default)]
    pub board: Option<u64>,
    /// Название выбранной доски: нужно, чтобы открыть её сразу при запуске,
    /// не дожидаясь списка досок.
    #[serde(default)]
    pub board_name: Option<String>,
    /// Когда последний раз проверяли изменения в своих задачах.
    #[serde(default)]
    pub last_watch: Option<String>,
    /// Задачи, за которыми следим: снимок на момент прошлой проверки.
    ///
    /// Хранится не одним ответом, а накопленным состоянием: проверка отдаёт
    /// только изменившиеся задачи, и по её ответу не понять, что было раньше.
    #[serde(default)]
    pub watch: Vec<WatchedIssue>,
    /// Версия формата снимка `watch`.
    #[serde(default)]
    pub watch_version: u32,
    /// Идентификатор OAuth-приложения Яндекса для входа через браузер.
    ///
    /// Выдаётся при регистрации приложения на `oauth.yandex.ru`.
    #[serde(default)]
    pub oauth_client_id: Option<String>,
    /// Адрес возврата браузера: должен совпадать с тем, что указан при
    /// регистрации OAuth-приложения.
    #[serde(default)]
    pub oauth_redirect: Option<String>,
    /// Включён ли MCP-сервер при запуске.
    #[serde(default)]
    pub mcp_enabled: bool,
    /// Тема интерфейса: системная, светлая или тёмная.
    #[serde(default)]
    pub theme: SavedTheme,
    /// Запускать ли приложение при входе в Windows.
    #[serde(default)]
    pub autostart: bool,
    /// Порт MCP-сервера. `None` — порт по умолчанию.
    #[serde(default)]
    pub mcp_port: Option<u16>,
    /// Отдавать ли через MCP только чтение: правка задач запрещена.
    #[serde(default)]
    pub mcp_read_only: bool,
    /// Где стояло окно и какого размера было в прошлый раз.
    #[serde(default)]
    pub window: Option<WindowGeometry>,
    /// Куда была прокручена доска: горизонталь и вертикаль в точках.
    #[serde(default)]
    pub board_scroll: Option<[f32; 2]>,
    /// Задача, открытая в прошлый раз: её видно сразу после запуска.
    #[serde(default)]
    pub open_issue: Option<String>,
    /// Состояние отображения досок: сортировка и свёрнутые колонки.
    #[serde(default)]
    pub board_views: Vec<SavedBoardView>,
}

/// Идентификатор OAuth-приложения из переменной окружения.
///
/// Экран входа заполняет им поле ClientID: правка в поле действует до
/// перезапуска, потому что переменная по-прежнему важнее настроек.
pub fn client_id_from_env() -> Option<String> {
    std::env::var(OAUTH_CLIENT_ENV)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

impl Config {
    /// Адрес возврата: переменная окружения важнее настроек, иначе — адрес
    /// по умолчанию с первым из портов CLI Трекера.
    pub fn oauth_redirect(&self) -> Option<String> {
        let value = std::env::var(OAUTH_REDIRECT_ENV)
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());

        value.or_else(|| {
            self.oauth_redirect
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        })
    }

    /// Каталог настроек: в нём `config.json` и запасной файл токена.
    ///
    /// Отдельной функцией, потому что его же удаляет установщик: после
    /// удаления приложения в профиле не должно остаться ни настроек, ни
    /// токена.
    pub fn settings_dir() -> Option<PathBuf> {
        dirs::config_dir().map(|dir| dir.join(APP_DIR))
    }

    /// Путь к файлу настроек.
    pub fn default_path() -> Option<PathBuf> {
        Self::settings_dir().map(|dir| dir.join(CONFIG_FILE))
    }

    /// Порт MCP-сервера: значение из настроек или стандартный.
    ///
    /// Порты ниже 1024 не принимаем: их может занять только администратор,
    /// и ошибка «занято» выглядела бы загадочно.
    pub fn mcp_port(&self) -> u16 {
        self.mcp_port
            .filter(|port| *port >= 1024)
            .unwrap_or(MCP_PORT)
    }

    /// Каталог приложения в локальном профиле: кеш, журнал и файлы MCP.
    ///
    /// Установщик кладёт сюда же саму программу, поэтому при удалении он
    /// сносит весь каталог; приложение дополнительно убирает только свои
    /// подкаталоги.
    pub fn local_dir() -> Option<PathBuf> {
        dirs::cache_dir().map(|dir| dir.join(APP_DIR))
    }

    /// Путь к каталогу с кешем изображений.
    pub fn cache_dir() -> Option<PathBuf> {
        Self::local_dir().map(|dir| dir.join("images"))
    }

    /// Каталог журнала: рядом с кешем, чтобы всё, что приложение пишет само,
    /// лежало в одном месте и легко удалялось.
    pub fn log_dir() -> Option<PathBuf> {
        Self::local_dir().map(|dir| dir.join("logs"))
    }

    /// Файл журнала: его открывает [`crate::diagnostics::init`] при запуске.
    pub fn log_file() -> Option<PathBuf> {
        Self::log_dir().map(|dir| dir.join("fasttracker.log"))
    }

    /// Читает настройки. Отсутствующий или битый файл — это пустые настройки,
    /// а не ошибка запуска: приложение должно открыться в любом случае.
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(path, text)
    }

    /// Добавляет организацию, заменяя запись с тем же идентификатором.
    ///
    /// Замена, а не добавление: название могло измениться, а дубли в списке
    /// переключения только мешают.
    pub fn add_organization(&mut self, organization: SavedOrganization) {
        match self
            .organizations
            .iter_mut()
            .find(|saved| saved.id == organization.id)
        {
            Some(existing) => *existing = organization,
            None => self.organizations.push(organization),
        }
    }

    pub fn selected(&self) -> Option<&SavedOrganization> {
        let id = self.selected.as_deref()?;
        self.organizations.iter().find(|saved| saved.id == id)
    }

    pub fn select(&mut self, id: impl Into<String>) {
        self.selected = Some(id.into());
    }

    /// Состояние отображения доски: сохранённое или вид по умолчанию.
    pub fn board_view(&self, organization: &str, board: u64) -> SavedBoardView {
        self.board_views
            .iter()
            .find(|view| view.organization == organization && view.board == board)
            .cloned()
            .unwrap_or_else(|| SavedBoardView::new(organization, board))
    }

    /// Состояние отображения выбранной доски.
    ///
    /// Пока организация или доска не выбраны, сохранённого вида нет:
    /// возвращается вид по умолчанию.
    pub fn current_board_view(&self) -> SavedBoardView {
        match (self.selected.as_deref(), self.board) {
            (Some(organization), Some(board)) => self.board_view(organization, board),
            _ => SavedBoardView::default(),
        }
    }

    /// Запоминает состояние отображения доски, заменяя прежнее.
    pub fn remember_board_view(&mut self, view: SavedBoardView) {
        match self
            .board_views
            .iter_mut()
            .find(|saved| saved.organization == view.organization && saved.board == view.board)
        {
            Some(saved) => *saved = view,
            None => self.board_views.push(view),
        }
    }
}

/// Кладёт токен в системное хранилище секретов.
///
/// Если хранилище недоступно, токен пишется в файл настроек: вход не должен
/// пропадать из-за окружения. Переменная окружения по-прежнему важнее обоих.
pub fn save_token(token: &Token) -> std::io::Result<()> {
    if crate::secret::save(token.expose()).is_ok() {
        // Файл от прежней версии или ручного входа больше не нужен.
        let _ = remove_token_file();
        return Ok(());
    }

    let dir = dirs::config_dir()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "нет каталога настроек"))?
        .join(APP_DIR);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join(TOKEN_FILE), token.expose())
}

/// Удаляет сохранённый токен: следующий запуск снова попросит вход.
pub fn clear_token() -> std::io::Result<()> {
    crate::secret::clear();
    remove_token_file()
}

fn remove_token_file() -> std::io::Result<()> {
    let Some(dir) = dirs::config_dir() else {
        return Ok(());
    };
    let path = dir.join(APP_DIR).join(TOKEN_FILE);

    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Читает токен: сначала переменная окружения, затем системное хранилище
/// секретов, затем файл в настройках.
pub fn load_token() -> Option<Token> {
    if let Ok(value) = std::env::var(TOKEN_ENV) {
        let value = value.trim();
        if !value.is_empty() {
            return Some(Token::new(value));
        }
    }

    if let Some(token) = crate::secret::load() {
        return Some(Token::new(token.trim()));
    }

    let path = dirs::config_dir()?.join(APP_DIR).join(TOKEN_FILE);
    let text = std::fs::read_to_string(path).ok()?;
    let value = text.trim();
    (!value.is_empty()).then(|| Token::new(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("время идёт")
            .as_nanos();
        std::env::temp_dir().join(format!("ft-config-{name}-{stamp}.json"))
    }

    #[test]
    fn missing_file_gives_empty_config() {
        let config = Config::load(Path::new("нет-такого-файла.json"));
        assert!(config.organizations.is_empty());
        assert!(config.selected.is_none());
    }

    #[test]
    fn saves_and_reads_back() {
        let path = temp_path("roundtrip");
        let mut config = Config::default();
        config.add_organization(SavedOrganization::new(
            "7730273",
            OrgKind::Yandex360,
            "Urban-ITMO",
        ));
        config.select("7730273");
        config.board = Some(5);
        config.board_name = Some("Генератор Архитектурных Концепций".to_owned());
        config.save(&path).expect("сохранено");

        let loaded = Config::load(&path);
        assert_eq!(loaded, config);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn adds_organization_once() {
        let mut config = Config::default();
        config.add_organization(SavedOrganization::new("1", OrgKind::Cloud, "Первая"));
        config.add_organization(SavedOrganization::new("1", OrgKind::Cloud, "Переименована"));

        assert_eq!(config.organizations.len(), 1);
        assert_eq!(config.organizations[0].title, "Переименована");
    }

    #[test]
    fn selects_saved_organization() {
        let mut config = Config::default();
        config.add_organization(SavedOrganization::new("1", OrgKind::Cloud, "Первая"));
        config.add_organization(SavedOrganization::new("2", OrgKind::Yandex360, "Вторая"));

        config.select("2");
        assert_eq!(
            config.selected().map(|org| org.title.as_str()),
            Some("Вторая")
        );

        config.select("3");
        assert!(config.selected().is_none());
    }

    #[test]
    fn organization_kind_becomes_header() {
        let cloud = SavedOrganization::new("bpf1", OrgKind::Cloud, "Cloud").organization();
        let three_sixty =
            SavedOrganization::new("7730273", OrgKind::Yandex360, "360").organization();

        assert_eq!(cloud.header_name(), "X-Cloud-Org-ID");
        assert_eq!(three_sixty.header_name(), "X-Org-ID");
    }

    #[test]
    fn organization_kind_has_stable_names() {
        let cloud = serde_json::to_string(&SavedOrganization::new("bpf1", OrgKind::Cloud, "C"))
            .expect("сериализуется");
        let three_sixty =
            serde_json::to_string(&SavedOrganization::new("1", OrgKind::Yandex360, "T"))
                .expect("сериализуется");

        assert!(cloud.contains("\"cloud\""));
        assert!(
            three_sixty.contains("\"yandex_360\""),
            "имя вида организации фиксировано в файле настроек"
        );
    }

    #[test]
    fn broken_file_is_not_an_error() {
        let path = temp_path("broken");
        std::fs::write(&path, "это не json").expect("файл записан");
        assert_eq!(Config::load(&path), Config::default());
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn config_paths_are_under_app_directory() {
        if let Some(path) = Config::default_path() {
            assert!(path.ends_with("FastTracker/config.json"));
        }
        if let Some(path) = Config::cache_dir() {
            assert!(path.ends_with("FastTracker/images"));
        }
        if let Some(path) = Config::log_dir() {
            assert!(path.ends_with("FastTracker/logs"));
        }
        if let Some(path) = Config::log_file() {
            assert!(path.ends_with("FastTracker/logs/fasttracker.log"));
        }
    }

    #[test]
    fn window_and_session_survive_restart() {
        let path = temp_path("session");
        let config = Config {
            window: Some(WindowGeometry {
                x: 120.0,
                y: 64.0,
                width: 1440.0,
                height: 900.0,
                maximized: true,
            }),
            board_scroll: Some([320.0, 48.0]),
            open_issue: Some("ARCHGAN-7".to_owned()),
            ..Config::default()
        };
        config.save(&path).expect("сохранено");

        let loaded = Config::load(&path);
        assert_eq!(loaded.window, config.window);
        assert!(loaded.window.is_some_and(|window| window.maximized));
        assert_eq!(loaded.board_scroll, Some([320.0, 48.0]));
        assert_eq!(loaded.open_issue.as_deref(), Some("ARCHGAN-7"));
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn board_view_survives_restart() {
        let path = temp_path("board-view");
        let mut config = Config::default();
        config.select("7730273");
        config.board = Some(5);
        config.remember_board_view(SavedBoardView {
            organization: "7730273".to_owned(),
            board: 5,
            sort: SavedSortKey::Priority,
            descending: true,
            collapsed: vec!["3".to_owned(), "4".to_owned()],
        });
        config.save(&path).expect("сохранено");

        let loaded = Config::load(&path);
        let view = loaded.board_view("7730273", 5);
        assert_eq!(view.sort, SavedSortKey::Priority);
        assert!(view.descending);
        assert_eq!(view.collapsed, ["3", "4"]);
        assert_eq!(
            loaded.current_board_view(),
            view,
            "выбранная доска отдаёт свой вид"
        );

        // Чужая доска и чужая организация получают вид по умолчанию: колонки
        // у них свои, и применять чужие номера нельзя.
        let other = loaded.board_view("7730273", 7);
        assert_eq!(other.sort, SavedSortKey::Created);
        assert!(!other.descending);
        assert!(other.collapsed.is_empty());
        assert_eq!(loaded.board_view("bpf1", 5).collapsed, Vec::<String>::new());
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn remembering_board_view_replaces_previous() {
        let mut config = Config::default();
        config.select("1");
        config.board = Some(5);
        assert_eq!(
            config.current_board_view(),
            SavedBoardView::new("1", 5),
            "без сохранённого вида — вид по умолчанию"
        );

        let mut view = config.board_view("1", 5);
        view.collapsed = vec!["2".to_owned()];
        config.remember_board_view(view);
        let mut view = config.board_view("1", 5);
        view.collapsed = vec!["3".to_owned()];
        config.remember_board_view(view);

        assert_eq!(config.board_views.len(), 1, "вторая запись заменяет первую");
        assert_eq!(config.current_board_view().collapsed, ["3"]);
    }

    #[test]
    fn sort_key_names_are_stable() {
        assert_eq!(
            serde_json::to_string(&SavedSortKey::Created).expect("сериализуется"),
            "\"created\""
        );
        assert_eq!(
            serde_json::to_string(&SavedSortKey::Priority).expect("сериализуется"),
            "\"priority\"",
            "имя вида сортировки фиксировано в файле настроек"
        );
    }

    #[test]
    fn theme_defaults_to_system_and_roundtrips() {
        assert_eq!(Config::default().theme, SavedTheme::System);
        assert_eq!(
            serde_json::to_string(&SavedTheme::System).expect("сериализуется"),
            "\"system\""
        );
        assert_eq!(
            serde_json::to_string(&SavedTheme::Light).expect("сериализуется"),
            "\"light\""
        );
        assert_eq!(
            serde_json::to_string(&SavedTheme::Dark).expect("сериализуется"),
            "\"dark\"",
            "имя темы фиксировано в файле настроек"
        );

        let path = temp_path("theme");
        let config = Config {
            theme: SavedTheme::Dark,
            ..Config::default()
        };
        config.save(&path).expect("сохранено");
        assert_eq!(Config::load(&path).theme, SavedTheme::Dark);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn autostart_is_off_by_default_and_survives_restart() {
        assert!(!Config::default().autostart);

        let path = temp_path("autostart");
        let config = Config {
            autostart: true,
            ..Config::default()
        };
        config.save(&path).expect("сохранено");
        assert!(Config::load(&path).autostart);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn config_from_previous_version_still_loads() {
        let path = temp_path("old");
        std::fs::write(&path, r#"{"board":5,"board_name":"Доска"}"#).expect("файл записан");

        let config = Config::load(&path);
        assert_eq!(config.board, Some(5));
        assert!(config.window.is_none(), "полей ещё не было");
        assert!(config.board_scroll.is_none());
        assert!(config.open_issue.is_none());
        assert!(
            config.board_views.is_empty(),
            "состояние доски ещё не писали"
        );
        assert_eq!(
            config.theme,
            SavedTheme::System,
            "без сохранённого выбора тема системная"
        );
        assert!(!config.autostart, "автозапуск по умолчанию выключен");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn old_window_geometry_without_maximized_loads_as_normal() {
        let path = temp_path("old-window");
        std::fs::write(
            &path,
            r#"{"window":{"x":10,"y":20,"width":1200,"height":800}}"#,
        )
        .expect("файл записан");

        let window = Config::load(&path).window.expect("геометрия сохранена");
        assert_eq!(
            (window.x, window.y, window.width, window.height),
            (10.0, 20.0, 1200.0, 800.0)
        );
        assert!(!window.maximized, "раньше признака не было — окно обычное");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn unusable_geometry_is_rejected() {
        assert!(!WindowGeometry::default().is_usable(), "нули не годятся");
        assert!(
            !WindowGeometry {
                x: 0.0,
                y: 0.0,
                width: f32::NAN,
                height: 800.0,
                maximized: false,
            }
            .is_usable(),
            "NaN не годится"
        );
        assert!(
            WindowGeometry {
                x: -1200.0,
                y: 40.0,
                width: 1280.0,
                height: 800.0,
                maximized: false,
            }
            .is_usable(),
            "второй монитор слева — нормальное положение"
        );
    }
}
