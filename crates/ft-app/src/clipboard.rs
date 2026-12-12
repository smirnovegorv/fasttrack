//! Вставка из буфера обмена: файлы из Проводника и картинки.
//!
//! Текст вставляет сам `TextEdit`, а файлы и картинки он не умеет — и, что
//! хуже, пути скопированных файлов подставил бы текстом. Поэтому вставку
//! забирает интерфейс: читает буфер, а загрузку делает фоновый поток.

use std::path::PathBuf;

use ft_api::AttachmentUpload;
use ft_core::mime_for;

/// Сколько файлов принимаем за одну вставку — как и MCP-инструменты.
pub const MAX_FILES: usize = 10;
/// Предел на один файл: больше Трекер всё равно не примет.
pub const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
/// Предел на всю вставку.
pub const MAX_TOTAL_BYTES: u64 = 100 * 1024 * 1024;

/// Что лежит в буфере, когда пользователь нажал Ctrl+V.
#[derive(Debug, PartialEq)]
pub enum Paste {
    /// Файлы, скопированные в Проводнике.
    Files(Vec<PathBuf>),
    /// Картинка из буфера: необработанные пиксели RGBA.
    Image {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
}

/// Читает буфер обмена, если там файлы или картинка.
///
/// `None` — обычный текст: его вставит `TextEdit`, вмешиваться не нужно.
pub fn read() -> Option<Paste> {
    let files = read_files();
    if !files.is_empty() {
        return Some(Paste::Files(files));
    }
    read_image()
}

/// Возвращает Ctrl+C, Ctrl+X и Ctrl+V в приложение.
///
/// eframe с выключенным `clipboard_shortcuts` отдаёт их обычными нажатиями,
/// а `TextEdit` понимает только события `Copy`, `Cut` и `Paste`. Текст
/// читаем здесь и подставляем событием; файлы и картинку оставляем нажатию
/// клавиши — их подхватывает панель задачи, потому что пути файлов текстом
/// вставлять нельзя.
pub fn translate(raw_input: &mut eframe::egui::RawInput) {
    use eframe::egui::{Event, Key};

    let command = |key: Key| {
        raw_input.events.iter().any(|event| {
            matches!(
                event,
                Event::Key {
                    key: pressed_key,
                    pressed: true,
                    modifiers,
                    ..
                } if *pressed_key == key
                    && modifiers.command
                    && !modifiers.shift
                    && !modifiers.alt
            )
        })
    };
    let shift = |key: Key| {
        raw_input.events.iter().any(|event| {
            matches!(
                event,
                Event::Key {
                    key: pressed_key,
                    pressed: true,
                    modifiers,
                    ..
                } if *pressed_key == key
                    && modifiers.shift
                    && !modifiers.command
                    && !modifiers.alt
            )
        })
    };

    let copy = command(Key::C) || command(Key::Insert);
    let cut = command(Key::X) || shift(Key::Delete);
    let paste = command(Key::V) || shift(Key::Insert);

    if !copy && !cut && !paste {
        return;
    }

    let files = if paste { read_files() } else { Vec::new() };
    // Текст важнее картинки, как и в штатной вставке egui: из браузера
    // часто копируется и то и другое. Файлы важнее обоих.
    let text = if paste && files.is_empty() {
        read_text()
    } else {
        None
    };
    let image = if paste && files.is_empty() && text.is_none() {
        read_image()
    } else {
        None
    };
    // Файл и картинку забирает интерфейс: нажатие V должно дойти до него.
    let keep_paste_key = !files.is_empty() || image.is_some();

    raw_input.events.retain(|event| {
        let Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } = event
        else {
            return true;
        };

        if modifiers.command && !modifiers.shift && !modifiers.alt {
            match key {
                Key::C | Key::X | Key::Insert => return false,
                Key::V => return keep_paste_key,
                _ => {}
            }
        }
        if modifiers.shift && !modifiers.command && !modifiers.alt {
            match key {
                Key::Insert | Key::Delete => return false,
                _ => {}
            }
        }
        true
    });

    if copy {
        raw_input.events.push(Event::Copy);
    }
    if cut {
        raw_input.events.push(Event::Cut);
    }
    if let Some(text) = text {
        raw_input.events.push(Event::Paste(text));
    }
}

/// Файлы, скопированные в Проводнике: формат `CF_HDROP`.
#[cfg(windows)]
fn read_files() -> Vec<PathBuf> {
    use clipboard_win::{formats::FileList, get_clipboard};

    let paths: Vec<String> = match get_clipboard(FileList) {
        Ok(paths) => paths,
        Err(_) => return Vec::new(),
    };
    paths.into_iter().map(PathBuf::from).collect()
}

/// На других системах списка файлов в буфере не читаем: вставка текста
/// работает как раньше.
#[cfg(not(windows))]
fn read_files() -> Vec<PathBuf> {
    Vec::new()
}

fn read_image() -> Option<Paste> {
    let mut clipboard = arboard::Clipboard::new().ok()?;
    let image = clipboard.get_image().ok()?;
    if image.width == 0 || image.height == 0 {
        return None;
    }
    Some(Paste::Image {
        width: u32::try_from(image.width).ok()?,
        height: u32::try_from(image.height).ok()?,
        rgba: image.bytes.into_owned(),
    })
}

fn read_text() -> Option<String> {
    let mut clipboard = arboard::Clipboard::new().ok()?;
    let text = clipboard.get_text().ok()?;
    (!text.is_empty()).then_some(text)
}

/// Готовит содержимое буфера к загрузке.
///
/// Ошибки не прерывают остальные файлы: один недоступный файл не должен
/// мешать загрузить соседние. Картинка кодируется в PNG здесь, а не в
/// интерфейсе: пережатие большого снимка занимает заметное время.
pub fn prepare(paste: Paste) -> (Vec<AttachmentUpload>, Vec<String>) {
    match paste {
        Paste::Files(paths) => prepare_files(paths),
        Paste::Image {
            width,
            height,
            rgba,
        } => match prepare_image(width, height, rgba) {
            Ok(upload) => (vec![upload], Vec::new()),
            Err(error) => (Vec::new(), vec![error]),
        },
    }
}

fn prepare_files(paths: Vec<PathBuf>) -> (Vec<AttachmentUpload>, Vec<String>) {
    let mut uploads = Vec::new();
    let mut errors = Vec::new();
    let mut total = 0u64;

    if paths.len() > MAX_FILES {
        errors.push(format!(
            "файлов больше {MAX_FILES}: взяты первые {MAX_FILES}"
        ));
    }

    for path in paths.into_iter().take(MAX_FILES) {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "файл".to_owned());

        let metadata = match std::fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) => {
                errors.push(format!("{name}: {error}"));
                continue;
            }
        };
        if !metadata.is_file() {
            errors.push(format!("{name}: это не файл"));
            continue;
        }
        if metadata.len() > MAX_FILE_BYTES {
            errors.push(format!(
                "{name}: больше {} МБ",
                MAX_FILE_BYTES / 1024 / 1024
            ));
            continue;
        }
        if total + metadata.len() > MAX_TOTAL_BYTES {
            errors.push(format!(
                "{name}: вся вставка больше {} МБ",
                MAX_TOTAL_BYTES / 1024 / 1024
            ));
            continue;
        }

        match std::fs::read(&path) {
            Ok(bytes) => {
                total += bytes.len() as u64;
                uploads.push(AttachmentUpload::new(
                    name,
                    mime_for(&path.to_string_lossy()),
                    bytes,
                ));
            }
            Err(error) => errors.push(format!("{name}: {error}")),
        }
    }

    (uploads, errors)
}

fn prepare_image(width: u32, height: u32, mut rgba: Vec<u8>) -> Result<AttachmentUpload, String> {
    let expected = usize::try_from(width)
        .ok()
        .and_then(|width| {
            usize::try_from(height)
                .ok()
                .and_then(|height| width.checked_mul(height))
        })
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| "картинка слишком большая".to_owned())?;

    if expected as u64 > MAX_FILE_BYTES {
        return Err(format!(
            "картинка больше {} МБ",
            MAX_FILE_BYTES / 1024 / 1024
        ));
    }
    if rgba.len() != expected {
        return Err("картинка в буфере повреждена".to_owned());
    }

    // Некоторые программы кладут снимок с alpha = 0 во всех пикселях:
    // на белом фоне он выглядел бы пустым. Такую картинку считаем непрозрачной.
    if rgba.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0) {
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
    }

    let image = image::RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| "картинка в буфере повреждена".to_owned())?;
    let mut png = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|error| format!("картинку не удалось сжать: {error}"))?;

    Ok(AttachmentUpload::new(
        image_name(chrono::Local::now()),
        "image/png",
        png,
    ))
}

/// Имя для вставленной картинки: по нему её видно в списке вложений.
fn image_name(now: chrono::DateTime<chrono::Local>) -> String {
    format!("снимок-{}.png", now.format("%Y%m%d-%H%M%S"))
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn temporary(name: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("ft-paste-{stamp}-{name}"))
    }

    #[test]
    fn reads_file_and_guesses_type() {
        let path = temporary("лог.txt");
        std::fs::write(&path, b"hello").unwrap();

        let (uploads, errors) = prepare(Paste::Files(vec![path.clone()]));
        let _ = std::fs::remove_file(&path);

        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(uploads.len(), 1);
        assert_eq!(uploads[0].mime, "text/plain");
        assert_eq!(uploads[0].bytes, b"hello".to_vec());
        assert!(uploads[0].name.ends_with("лог.txt"));
    }

    #[test]
    fn missing_file_is_reported_and_others_go_on() {
        let path = temporary("есть.txt");
        std::fs::write(&path, b"ok").unwrap();
        let missing = temporary("нет.txt");

        let (uploads, errors) = prepare(Paste::Files(vec![missing, path.clone()]));
        let _ = std::fs::remove_file(&path);

        assert_eq!(uploads.len(), 1);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("нет.txt"), "{errors:?}");
    }

    #[test]
    fn too_many_files_are_cut_with_a_note() {
        let paths = (0..MAX_FILES + 1)
            .map(|index| temporary(&format!("{index}.txt")))
            .collect();
        let (uploads, errors) = prepare(Paste::Files(paths));
        assert!(uploads.is_empty());
        assert!(errors[0].contains("файлов больше"), "{errors:?}");
    }

    #[test]
    fn image_is_encoded_as_png() {
        let rgba = vec![255u8; 4 * 2 * 2];
        let upload = prepare_image(2, 2, rgba).unwrap();
        assert_eq!(upload.mime, "image/png");
        assert!(upload.name.starts_with("снимок-"));
        assert!(upload.name.ends_with(".png"));
        assert_eq!(&upload.bytes[..8], b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn broken_image_is_rejected() {
        let error = prepare_image(2, 2, vec![0; 3]).unwrap_err();
        assert!(error.contains("повреждена"), "{error}");
    }

    #[test]
    fn huge_image_is_rejected_before_encoding() {
        let error = prepare_image(4000, 4000, Vec::new()).unwrap_err();
        assert!(error.contains("больше"), "{error}");
    }

    #[test]
    fn image_name_has_a_second_precision() {
        use chrono::TimeZone;
        let now = chrono::Local
            .with_ymd_and_hms(2026, 12, 12, 9, 5, 7)
            .unwrap();
        assert_eq!(image_name(now), "снимок-20261212-090507.png");
    }

    #[test]
    fn screenshot_without_alpha_stays_visible() {
        let upload = prepare_image(1, 1, vec![10, 20, 30, 0]).unwrap();
        let decoded = image::load_from_memory(&upload.bytes).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0).0, [10, 20, 30, 255]);
    }
}
