//! Обложка карточки задачи на доске.

/// Обложка карточки.
///
/// Трекер отдаёт только ссылку на обложку, но не адрес картинки:
/// у своей картинки — номер вложения, у встроенной — номер в галерее.
/// Поэтому тип хранит именно ссылку, а способ получить изображение решается
/// на уровне клиента.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cover {
    /// Своя картинка. Трекер хранит её отдельно от вложений задачи,
    /// поэтому в списке вложений её нет.
    File { attachment_id: u64 },
    /// Картинка из встроенной галереи Трекера.
    Gallery { id: String },
}

impl Cover {
    /// Номер вложения для своей картинки.
    pub fn attachment_id(&self) -> Option<u64> {
        match self {
            Self::File { attachment_id } => Some(*attachment_id),
            Self::Gallery { .. } => None,
        }
    }

    /// Номер картинки в галерее.
    pub fn gallery_id(&self) -> Option<&str> {
        match self {
            Self::File { .. } => None,
            Self::Gallery { id } => Some(id),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_cover_exposes_attachment_id() {
        let cover = Cover::File {
            attachment_id: 2933,
        };
        assert_eq!(cover.attachment_id(), Some(2933));
        assert_eq!(cover.gallery_id(), None);
    }

    #[test]
    fn gallery_cover_exposes_gallery_id() {
        let cover = Cover::Gallery { id: "9".into() };
        assert_eq!(cover.gallery_id(), Some("9"));
        assert_eq!(cover.attachment_id(), None);
    }
}
