//! Вложения задачи.

/// Файл, прикреплённый к задаче.
///
/// Трекер отдаёт два адреса: оригинал и миниатюру предпросмотра. Миниатюра
/// в разы меньше — на реальном примере 37 КБ против 509 КБ, — поэтому для
/// карточек и списков используется именно она.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    pub id: String,
    pub name: String,
    pub mime_type: String,
    /// Размер файла в байтах.
    pub size: u64,
    pub content_url: String,
    pub thumbnail_url: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

impl Attachment {
    pub fn is_image(&self) -> bool {
        self.mime_type.starts_with("image/")
    }

    /// Адрес для предпросмотра: миниатюра, если Трекер её отдал.
    pub fn preview_url(&self) -> &str {
        self.thumbnail_url.as_deref().unwrap_or(&self.content_url)
    }

    /// Размеры изображения в виде «747×492».
    pub fn dimensions(&self) -> Option<(u32, u32)> {
        match (self.width, self.height) {
            (Some(width), Some(height)) => Some((width, height)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image() -> Attachment {
        Attachment {
            id: "1638".into(),
            name: "image.png".into(),
            mime_type: "image/png".into(),
            size: 509_423,
            content_url: "https://api.tracker.yandex.net/v3/issues/RP-1/attachments/1638/image.png"
                .into(),
            thumbnail_url: Some(
                "https://api.tracker.yandex.net/v3/issues/RP-1/thumbnails/1638".into(),
            ),
            width: Some(747),
            height: Some(492),
        }
    }

    #[test]
    fn detects_images() {
        assert!(image().is_image());
    }

    #[test]
    fn archive_is_not_an_image() {
        let mut file = image();
        file.mime_type = "application/zip".into();
        assert!(!file.is_image());
    }

    #[test]
    fn preview_prefers_thumbnail() {
        assert!(image().preview_url().contains("/thumbnails/"));
    }

    #[test]
    fn preview_falls_back_to_content() {
        let mut file = image();
        file.thumbnail_url = None;
        assert!(file.preview_url().contains("/attachments/"));
    }

    #[test]
    fn dimensions_come_in_pairs() {
        assert_eq!(image().dimensions(), Some((747, 492)));
        let mut broken = image();
        broken.height = None;
        assert_eq!(broken.dimensions(), None);
    }
}
