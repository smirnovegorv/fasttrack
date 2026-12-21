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
    /// Идентификатор комментария, к которому приложен файл.
    ///
    /// Трекер отдаёт в этом поле длинный идентификатор комментария (`longId`),
    /// а не его номер. `None` означает вложение самой задачи: именно такие
    /// файлы показываются в блоке вложений карточки.
    pub comment_id: Option<String>,
}

impl Attachment {
    pub fn is_image(&self) -> bool {
        self.mime_type.starts_with("image/")
    }

    /// Приложен ли файл к самой задаче, а не к одному из комментариев.
    pub fn is_task_level(&self) -> bool {
        self.comment_id.is_none()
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

    /// Разметка ссылки на вложение для описания или комментария.
    ///
    /// Адрес относительный, как его пишет веб-клиент: абсолютный адрес API
    /// без токена в браузере не откроется. Картинка становится markdown-ссылкой,
    /// остальные файлы — ролью YFM `:file[…]`: интерфейс показывает по ней
    /// превью вложения.
    pub fn reference(&self) -> String {
        let label = markup_label(&self.name);
        if self.is_image() {
            format!("![{label}](/ajax/v2/attachments/{}?inline=true)", self.id)
        } else {
            format!(
                ":file[{label}](/ajax/v2/attachments/{}?inline=true){{type=\"{}\"}}",
                self.id, self.mime_type
            )
        }
    }
}

/// Тип файла по расширению: Трекер показывает его в списке вложений.
///
/// Набор нарочно небольшой: для остального достаточно
/// `application/octet-stream`, а угадывать по содержимому здесь незачем.
pub fn mime_for(name: &str) -> &'static str {
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_lowercase())
        .unwrap_or_default();

    match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "json" => "application/json",
        "csv" => "text/csv",
        "zip" => "application/zip",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        _ => "application/octet-stream",
    }
}

/// Подпись ссылки: скобки и переводы строк сломали бы разметку YFM.
fn markup_label(name: &str) -> String {
    let label: String = name
        .chars()
        .map(|character| match character {
            '[' | ']' | '\r' | '\n' => '_',
            other => other,
        })
        .collect();
    if label.trim().is_empty() {
        "файл".to_owned()
    } else {
        label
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
            comment_id: None,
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
    fn attachment_with_a_comment_owner_is_not_task_level() {
        let mut file = image();
        assert!(file.is_task_level());

        file.comment_id = Some("6b24190a76b8c36be4acd5fe".into());
        assert!(
            !file.is_task_level(),
            "вложение комментария не должно попадать в блок вложений задачи"
        );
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

    #[test]
    fn image_reference_is_markdown_picture() {
        assert_eq!(
            image().reference(),
            "![image.png](/ajax/v2/attachments/1638?inline=true)"
        );
    }

    #[test]
    fn file_reference_is_yfm_role_with_type() {
        let mut file = image();
        file.name = "лог.txt".into();
        file.mime_type = "text/plain".into();
        assert_eq!(
            file.reference(),
            ":file[лог.txt](/ajax/v2/attachments/1638?inline=true){type=\"text/plain\"}"
        );
    }

    #[test]
    fn reference_escapes_brackets_and_newlines() {
        let mut file = image();
        file.name = "a[b]\nc.txt".into();
        file.mime_type = "text/plain".into();
        assert!(file.reference().contains(":file[a_b__c.txt]"));
    }

    #[test]
    fn empty_name_gets_a_placeholder() {
        let mut file = image();
        file.name = "   ".into();
        file.mime_type = "text/plain".into();
        assert!(file.reference().contains(":file[файл]"));
    }

    #[test]
    fn mime_is_known_by_extension() {
        assert_eq!(mime_for("Снимок.PNG"), "image/png");
        assert_eq!(mime_for("log.txt"), "text/plain");
        assert_eq!(mime_for("archive.7z"), "application/octet-stream");
        assert_eq!(mime_for("no-extension"), "application/octet-stream");
    }
}
