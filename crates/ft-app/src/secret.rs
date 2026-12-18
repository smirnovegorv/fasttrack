//! Хранение токена в системном хранилище секретов.
//!
//! На Windows это «Хранилище учётных данных» (Credential Manager): токен
//! лежит в зашифрованном виде под учётной записью пользователя, а не в файле.
//! Пользователь видит запись в панели управления и может удалить её сам.
//!
//! На других системах связка ключей подключается отдельной возможностью
//! `keyring`. Где её нет, функции возвращают ошибку, и вызывающая сторона
//! сохраняет токен в файл.

use keyring::Entry;
use serde::{Deserialize, Serialize};

/// Имя службы в хранилище: по нему запись видна пользователю.
const SERVICE: &str = "FastTracker";
/// Имя записи внутри службы.
const ACCOUNT: &str = "tracker-token";
/// Отдельная запись для токена MCP: его можно перевыпустить, не трогая вход.
const MCP_ACCOUNT: &str = "mcp-token";
/// IAM-токен Yandex Cloud: нужен только для списка облачных организаций.
const CLOUD_ACCOUNT: &str = "cloud-token";

/// Запас до истечения IAM-токена: не начинать запрос, который вот-вот
/// станет недействительным.
const CLOUD_TOKEN_MARGIN: i64 = 60;

/// IAM-токен Yandex Cloud и момент его окончания.
///
/// Хранится в том же хранилище секретов, что и токен Трекера: это тоже
/// доступ к данным пользователя, хотя и короткоживущий.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudToken {
    pub token: String,
    pub expires_at: i64,
}

impl CloudToken {
    pub fn new(token: impl Into<String>, expires_at: i64) -> Self {
        Self {
            token: token.into(),
            expires_at,
        }
    }

    /// Токен ещё не истёк в момент `now` (секунды Unix).
    pub fn is_valid_at(&self, now: i64) -> bool {
        self.expires_at - CLOUD_TOKEN_MARGIN > now
    }

    /// Токен ещё не истёк сейчас.
    pub fn is_valid(&self) -> bool {
        self.is_valid_at(unix_now())
    }
}

/// Кладёт токен в хранилище системы.
pub fn save(token: &str) -> Result<(), String> {
    save_as(SERVICE, ACCOUNT, token)
}

/// Читает токен из хранилища. `None` — записи нет или хранилище недоступно.
pub fn load() -> Option<String> {
    load_from(SERVICE, ACCOUNT)
}

/// Удаляет токен из хранилища.
pub fn clear() {
    clear_in(SERVICE, ACCOUNT);
}

/// Кладёт в хранилище токен MCP.
pub fn save_mcp_token(token: &str) -> Result<(), String> {
    save_as(SERVICE, MCP_ACCOUNT, token)
}

/// Читает токен MCP.
pub fn load_mcp_token() -> Option<String> {
    load_from(SERVICE, MCP_ACCOUNT)
}

/// Удаляет токен MCP: при удалении приложения не должно оставаться записей.
pub fn clear_mcp_token() {
    clear_in(SERVICE, MCP_ACCOUNT);
}

/// Кладёт IAM-токен Yandex Cloud с моментом окончания.
pub fn save_cloud_token(token: &str, expires_at: i64) -> Result<(), String> {
    save_cloud_as(SERVICE, CLOUD_ACCOUNT, token, expires_at)
}

/// Читает IAM-токен Yandex Cloud. `None` — записи нет или она повреждена.
pub fn load_cloud_token() -> Option<CloudToken> {
    load_cloud_from(SERVICE, CLOUD_ACCOUNT)
}

/// Удаляет IAM-токен Yandex Cloud.
pub fn clear_cloud_token() {
    clear_in(SERVICE, CLOUD_ACCOUNT);
}

fn save_as(service: &str, account: &str, token: &str) -> Result<(), String> {
    Entry::new(service, account)
        .and_then(|entry| entry.set_password(token))
        .map_err(|error| error.to_string())
}

fn load_from(service: &str, account: &str) -> Option<String> {
    let entry = Entry::new(service, account).ok()?;
    match entry.get_password() {
        Ok(token) if !token.trim().is_empty() => Some(token),
        _ => None,
    }
}

fn clear_in(service: &str, account: &str) {
    if let Ok(entry) = Entry::new(service, account) {
        let _ = entry.delete_credential();
    }
}

fn save_cloud_as(service: &str, account: &str, token: &str, expires_at: i64) -> Result<(), String> {
    let value = serde_json::to_string(&CloudToken::new(token, expires_at))
        .map_err(|error| error.to_string())?;
    save_as(service, account, &value)
}

fn load_cloud_from(service: &str, account: &str) -> Option<CloudToken> {
    let value = load_from(service, account)?;
    serde_json::from_str(&value).ok()
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Отдельная запись, чтобы тест не тронул настоящий токен.
    const TEST_SERVICE: &str = "FastTracker-test";
    const TEST_ACCOUNT: &str = "tracker-token";
    const TEST_CLOUD_ACCOUNT: &str = "cloud-token";

    fn storage_available() -> bool {
        Entry::new(TEST_SERVICE, TEST_ACCOUNT).is_ok()
    }

    #[test]
    fn saves_reads_and_removes_the_token() {
        if !storage_available() {
            return;
        }

        save_as(TEST_SERVICE, TEST_ACCOUNT, "test-token-value").expect("сохранение");
        assert_eq!(
            load_from(TEST_SERVICE, TEST_ACCOUNT).as_deref(),
            Some("test-token-value")
        );

        clear_in(TEST_SERVICE, TEST_ACCOUNT);
        assert!(
            load_from(TEST_SERVICE, TEST_ACCOUNT).is_none(),
            "после удаления записи нет"
        );
    }

    #[test]
    fn saves_reads_and_removes_the_cloud_token() {
        if !storage_available() {
            return;
        }

        save_cloud_as(TEST_SERVICE, TEST_CLOUD_ACCOUNT, "iam-token", 1_900_000_000)
            .expect("сохранение");
        let found = load_cloud_from(TEST_SERVICE, TEST_CLOUD_ACCOUNT).expect("запись есть");
        assert_eq!(found.token, "iam-token");
        assert_eq!(found.expires_at, 1_900_000_000);

        clear_in(TEST_SERVICE, TEST_CLOUD_ACCOUNT);
        assert!(load_cloud_from(TEST_SERVICE, TEST_CLOUD_ACCOUNT).is_none());
    }

    #[test]
    fn cloud_token_expires_with_a_margin() {
        let token = CloudToken::new("iam-token", 1_000);
        assert!(token.is_valid_at(939));
        assert!(
            !token.is_valid_at(940),
            "последнюю минуту уже не используем"
        );
        assert!(!token.is_valid_at(1_001));
    }
}
