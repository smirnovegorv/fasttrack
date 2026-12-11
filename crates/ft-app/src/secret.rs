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

/// Имя службы в хранилище: по нему запись видна пользователю.
const SERVICE: &str = "FastTracker";
/// Имя записи внутри службы.
const ACCOUNT: &str = "tracker-token";
/// Отдельная запись для токена MCP: его можно перевыпустить, не трогая вход.
const MCP_ACCOUNT: &str = "mcp-token";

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

#[cfg(test)]
mod tests {
    use super::*;

    /// Отдельная запись, чтобы тест не тронул настоящий токен.
    const TEST_SERVICE: &str = "FastTracker-test";
    const TEST_ACCOUNT: &str = "tracker-token";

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
}
