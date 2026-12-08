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

/// Переменная окружения с токеном: удобна для запуска из консоли и CI.
pub const TOKEN_ENV: &str = "FASTTRACKER_TOKEN";

/// Переменная окружения с идентификатором OAuth-приложения.
pub const OAUTH_CLIENT_ENV: &str = "FASTTRACKER_OAUTH_CLIENT_ID";

/// Переменная окружения с адресом возврата браузера.
pub const OAUTH_REDIRECT_ENV: &str = "FASTTRACKER_OAUTH_REDIRECT";

/// Адрес возврата по умолчанию: его же показывает экран входа, чтобы можно
/// было сверить с настройками OAuth-приложения.
pub const DEFAULT_REDIRECT: &str = "http://127.0.0.1:21332/callback";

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

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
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
    /// Очереди, в которых приложению разрешено менять данные.
    ///
    /// Пустой список означает «только чтение»: так безопасен первый запуск
    /// и так коллега ничего не испортит, пока сам не разрешит.
    #[serde(default)]
    pub write_queues: Vec<String>,
    /// Идентификатор OAuth-приложения Яндекса для входа через браузер.
    ///
    /// Выдаётся при регистрации приложения на `oauth.yandex.ru`.
    #[serde(default)]
    pub oauth_client_id: Option<String>,
    /// Адрес возврата браузера: должен совпадать с тем, что указан при
    /// регистрации OAuth-приложения.
    #[serde(default)]
    pub oauth_redirect: Option<String>,
}

impl Config {
    /// Идентификатор OAuth-приложения: переменная окружения важнее настроек.
    pub fn oauth_client_id(&self) -> Option<String> {
        let from_env = std::env::var(OAUTH_CLIENT_ENV)
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());

        from_env.or_else(|| {
            self.oauth_client_id
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        })
    }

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

    /// Путь к файлу настроек.
    pub fn default_path() -> Option<PathBuf> {
        dirs::config_dir().map(|dir| dir.join(APP_DIR).join(CONFIG_FILE))
    }

    /// Путь к каталогу с кешем изображений.
    pub fn cache_dir() -> Option<PathBuf> {
        dirs::cache_dir().map(|dir| dir.join(APP_DIR).join("images"))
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
    fn config_without_write_queues_is_read_only() {
        let path = temp_path("readonly");
        let mut config = Config::default();
        config.add_organization(SavedOrganization::new("1", OrgKind::Cloud, "Орг"));
        config.save(&path).expect("сохранено");

        let loaded = Config::load(&path);
        assert!(
            loaded.write_queues.is_empty(),
            "по умолчанию запись запрещена"
        );
        std::fs::remove_file(&path).ok();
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
    }
}
