//! Учётные данные: токен и организация.

use std::fmt;

/// Токен доступа.
///
/// Специально не выводится в отладочном выводе: токен утекает в логи именно
/// так — через `{:?}` для структуры с секретом.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Значение токена. Использовать только для подстановки в заголовок.
    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.trim().is_empty()
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(***)")
    }
}

/// Вид организации: от него зависит имя заголовка с её идентификатором.
///
/// Имена в файле настроек фиксированы: `cloud` и `yandex_360`. Менять их
/// нельзя — старые файлы перестанут читаться.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrgKind {
    /// Организация Yandex Cloud — заголовок `X-Cloud-Org-ID`.
    Cloud,
    /// Организация Яндекс 360 — заголовок `X-Org-ID`.
    #[serde(rename = "yandex_360")]
    Yandex360,
}

impl OrgKind {
    pub fn header_name(self) -> &'static str {
        match self {
            Self::Cloud => "X-Cloud-Org-ID",
            Self::Yandex360 => "X-Org-ID",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Organization {
    pub id: String,
    pub kind: OrgKind,
}

impl Organization {
    pub fn cloud(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: OrgKind::Cloud,
        }
    }

    pub fn yandex360(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: OrgKind::Yandex360,
        }
    }

    pub fn header_name(&self) -> &'static str {
        self.kind.header_name()
    }
}

/// Пара «токен + организация» — всё, что нужно для обращения к API.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Credentials {
    pub token: Token,
    pub organization: Organization,
}

impl Credentials {
    pub fn new(token: Token, organization: Organization) -> Self {
        Self {
            token,
            organization,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_is_not_printed() {
        let token = Token::new("y0__секрет");
        assert_eq!(format!("{token:?}"), "Token(***)");
        assert!(!format!("{token:?}").contains("секрет"));
    }

    #[test]
    fn token_exposes_value_on_demand() {
        assert_eq!(Token::new("abc").expose(), "abc");
    }

    #[test]
    fn empty_token_is_detected() {
        assert!(Token::new("   ").is_empty());
        assert!(!Token::new("x").is_empty());
    }

    #[test]
    fn cloud_organization_uses_cloud_header() {
        let org = Organization::cloud("bpfao0mqohdbr61ib8bb");
        assert_eq!(org.header_name(), "X-Cloud-Org-ID");
    }

    #[test]
    fn three_sixty_organization_uses_plain_header() {
        let org = Organization::yandex360("1234567");
        assert_eq!(org.header_name(), "X-Org-ID");
    }

    #[test]
    fn credentials_debug_hides_token() {
        let credentials = Credentials::new(Token::new("секрет"), Organization::cloud("org"));
        assert!(!format!("{credentials:?}").contains("секрет"));
    }
}
