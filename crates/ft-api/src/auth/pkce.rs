//! PKCE: проверочный код и его хеш (RFC 7636).
//!
//! Смысл в том, чтобы перехваченный код авторизации нельзя было обменять на
//! токен: сервер сверяет хеш, а сам проверочный код по сети не уходит.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rand::RngCore;
use sha2::{Digest, Sha256};

/// 32 байта дают 43 символа в base64url — нижняя граница, разрешённая RFC.
const VERIFIER_BYTES: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PkceCode {
    verifier: String,
    challenge: String,
}

impl PkceCode {
    /// Новый случайный код.
    pub fn generate() -> Self {
        let mut bytes = [0u8; VERIFIER_BYTES];
        rand::rng().fill_bytes(&mut bytes);
        Self::from_verifier(URL_SAFE_NO_PAD.encode(bytes))
    }

    /// Код из готовой строки. Нужен в тестах и при восстановлении сессии.
    pub fn from_verifier(verifier: impl Into<String>) -> Self {
        let verifier = verifier.into();
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        Self {
            verifier,
            challenge,
        }
    }

    pub fn verifier(&self) -> &str {
        &self.verifier
    }

    pub fn challenge(&self) -> &str {
        &self.challenge
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Вектор из RFC 7636, приложение B — эталон для проверки алгоритма.
    #[test]
    fn matches_rfc_7636_test_vector() {
        let pkce = PkceCode::from_verifier("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk");
        assert_eq!(
            pkce.challenge(),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn challenge_is_url_safe_without_padding() {
        let pkce = PkceCode::generate();
        assert!(!pkce.challenge().contains('='));
        assert!(!pkce.challenge().contains('+'));
        assert!(!pkce.challenge().contains('/'));
    }

    #[test]
    fn verifier_is_long_enough_for_rfc() {
        let pkce = PkceCode::generate();
        assert!(
            pkce.verifier().len() >= 43,
            "RFC требует не короче 43 символов"
        );
    }

    #[test]
    fn generated_codes_differ() {
        assert_ne!(PkceCode::generate(), PkceCode::generate());
    }
}
