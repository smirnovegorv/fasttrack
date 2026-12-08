//! Обложка карточки задачи на доске.

/// Обложка карточки.
///
/// У своей картинки API с `expand=sfDecoration` подставляет подписанные ссылки
/// на S3. Они живут сутки (`X-Amz-Expires=86400`), поэтому адрес нельзя
/// считать постоянным: кеш обязан опираться на [`Cover::cache_key`], а не на URL.
///
/// У встроенной картинки из галереи адреса нет вовсе — только номер.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cover {
    File {
        /// Номер вложения в хранилище организации.
        attachment_id: u64,
        /// Подписанная ссылка на миниатюру, если API её отдал.
        thumbnail_url: Option<String>,
        /// Подписанная ссылка на оригинал.
        image_url: Option<String>,
    },
    Gallery {
        id: String,
    },
}

impl Cover {
    /// Ключ кеша изображения.
    ///
    /// Не зависит от подписанных ссылок: они меняются каждый день, и кеш по
    /// URL перестал бы попадать уже на следующий день.
    pub fn cache_key(&self, organization: &str) -> String {
        match self {
            Self::File { attachment_id, .. } => {
                format!("{organization}:cover:{attachment_id}")
            }
            Self::Gallery { id } => format!("{organization}:gallery:{id}"),
        }
    }

    /// Адрес для предпросмотра: миниатюра, иначе оригинал.
    pub fn preview_url(&self) -> Option<&str> {
        match self {
            Self::File {
                thumbnail_url,
                image_url,
                ..
            } => thumbnail_url.as_deref().or(image_url.as_deref()),
            Self::Gallery { .. } => None,
        }
    }

    /// Есть ли по этой обложке что загружать.
    pub fn is_loadable(&self) -> bool {
        self.preview_url().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file_cover() -> Cover {
        Cover::File {
            attachment_id: 2933,
            thumbnail_url: Some("https://s3.example/thumb?signature=abc".into()),
            image_url: Some("https://s3.example/full?signature=abc".into()),
        }
    }

    #[test]
    fn file_cover_prefers_thumbnail() {
        assert_eq!(
            file_cover().preview_url(),
            Some("https://s3.example/thumb?signature=abc")
        );
    }

    #[test]
    fn file_cover_falls_back_to_full_image() {
        let cover = Cover::File {
            attachment_id: 1,
            thumbnail_url: None,
            image_url: Some("https://s3.example/full".into()),
        };
        assert_eq!(cover.preview_url(), Some("https://s3.example/full"));
    }

    #[test]
    fn gallery_cover_has_no_url() {
        let cover = Cover::Gallery { id: "9".into() };
        assert_eq!(cover.preview_url(), None);
        assert!(!cover.is_loadable());
    }

    #[test]
    fn cache_key_ignores_rotating_urls() {
        let first = Cover::File {
            attachment_id: 2933,
            thumbnail_url: Some("https://s3.example/thumb?signature=AAA".into()),
            image_url: None,
        };
        let second = Cover::File {
            attachment_id: 2933,
            thumbnail_url: Some("https://s3.example/thumb?signature=BBB".into()),
            image_url: None,
        };

        assert_eq!(
            first.cache_key("7730273"),
            second.cache_key("7730273"),
            "подпись меняется — ключ кеша обязан остаться прежним"
        );
    }

    #[test]
    fn cache_key_separates_organizations() {
        assert_ne!(
            file_cover().cache_key("7730273"),
            file_cover().cache_key("1")
        );
    }

    #[test]
    fn gallery_cache_key_is_stable() {
        assert_eq!(
            Cover::Gallery { id: "9".into() }.cache_key("7730273"),
            "7730273:gallery:9"
        );
    }
}
