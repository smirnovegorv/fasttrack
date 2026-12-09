//! Кеш изображений: память, диск и дедупликация одновременных загрузок.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use image::{DynamicImage, ImageFormat, RgbaImage};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::lru::LruCache;

/// Ошибка загрузки по сети.
#[derive(Debug, Error)]
#[error("не удалось скачать {url}: {message}")]
pub struct FetchError {
    pub url: String,
    pub message: String,
}

impl FetchError {
    pub fn new(url: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            message: message.into(),
        }
    }
}

/// Источник байтов изображения.
///
/// В приложении это HTTP-клиент Трекера, в тестах — заглушка. Благодаря
/// трейту кеш проверяется без сети.
pub trait ImageFetcher: Send + Sync {
    fn fetch(&self, url: &str) -> Result<Vec<u8>, FetchError>;
}

#[derive(Debug, Error)]
pub enum ImageError {
    #[error(transparent)]
    Fetch(#[from] FetchError),

    #[error("не удалось прочитать изображение {url}: {message}")]
    Decode { url: String, message: String },

    #[error("ошибка файлового кеша: {0}")]
    Io(String),
}

/// Декодирует картинку из памяти.
///
/// Нужно для встроенных значков: они лежат в исходниках, а не приходят по
/// сети, поэтому кеш и загрузчик здесь не участвуют.
pub fn decode_bytes(bytes: &[u8]) -> Result<DecodedImage, ImageError> {
    let dynamic = image::load_from_memory(bytes).map_err(|error| ImageError::Decode {
        url: "встроенный значок".to_owned(),
        message: error.to_string(),
    })?;
    let rgba = dynamic.to_rgba8();

    Ok(DecodedImage {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
    })
}

/// Декодированная картинка в формате RGBA8.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    /// Пиксели построчно, по четыре байта на точку.
    pub rgba: Vec<u8>,
}

impl DecodedImage {
    pub fn byte_size(&self) -> usize {
        self.rgba.len()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CacheConfig {
    /// До какого размера уменьшать картинку по длинной стороне.
    pub max_side: u32,
    /// Предел памяти под декодированные картинки.
    pub memory_limit: usize,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            max_side: 320,
            memory_limit: 64 * 1024 * 1024,
        }
    }
}

/// Счётчики обращений — по ним видно, работает ли кеш.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStatsSnapshot {
    pub memory_hits: u64,
    pub disk_hits: u64,
    pub network_hits: u64,
    pub downloaded_bytes: u64,
}

#[derive(Debug, Default)]
struct Counters {
    memory_hits: AtomicU64,
    disk_hits: AtomicU64,
    network_hits: AtomicU64,
    downloaded_bytes: AtomicU64,
}

impl Counters {
    fn snapshot(&self) -> CacheStatsSnapshot {
        CacheStatsSnapshot {
            memory_hits: self.memory_hits.load(Ordering::Relaxed),
            disk_hits: self.disk_hits.load(Ordering::Relaxed),
            network_hits: self.network_hits.load(Ordering::Relaxed),
            downloaded_bytes: self.downloaded_bytes.load(Ordering::Relaxed),
        }
    }
}

pub struct ImageCache<F: ImageFetcher> {
    fetcher: F,
    dir: PathBuf,
    config: CacheConfig,
    memory: Mutex<LruCache>,
    /// Замок на каждый адрес: пока один поток качает, остальные ждут.
    loading: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    counters: Counters,
}

impl<F: ImageFetcher> std::fmt::Debug for ImageCache<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageCache")
            .field("dir", &self.dir)
            .field("config", &self.config)
            .field("stats", &self.counters.snapshot())
            .finish_non_exhaustive()
    }
}

impl<F: ImageFetcher> ImageCache<F> {
    pub fn new(fetcher: F, dir: impl Into<PathBuf>, config: CacheConfig) -> Self {
        Self {
            fetcher,
            dir: dir.into(),
            config,
            memory: Mutex::new(LruCache::new(config.memory_limit)),
            loading: Mutex::new(HashMap::new()),
            counters: Counters::default(),
        }
    }

    pub fn config(&self) -> CacheConfig {
        self.config
    }

    pub fn stats(&self) -> CacheStatsSnapshot {
        self.counters.snapshot()
    }

    pub fn memory_len(&self) -> usize {
        self.lock_memory().len()
    }

    /// Сколько байт занимают декодированные картинки в памяти.
    pub fn memory_bytes(&self) -> usize {
        self.lock_memory().bytes()
    }

    pub fn clear_memory(&self) {
        *self.lock_memory() = LruCache::new(self.config.memory_limit);
    }

    /// Отдаёт картинку: из памяти, с диска или из сети — в этом порядке.
    pub fn load(&self, url: &str) -> Result<Arc<DecodedImage>, ImageError> {
        self.load_keyed(url, url)
    }

    /// Загружает картинку по адресу, но кеширует под отдельным ключом.
    ///
    /// Нужно для ссылок, которые меняются: подписанные адреса S3 живут сутки,
    /// а картинка остаётся той же. Ключ должен быть стабильным (например,
    /// номер вложения), адрес — одноразовым.
    pub fn load_keyed(&self, key: &str, url: &str) -> Result<Arc<DecodedImage>, ImageError> {
        if let Some(image) = self.lock_memory().get(key) {
            self.counters.memory_hits.fetch_add(1, Ordering::Relaxed);
            return Ok(image);
        }

        // Пока качаем одну картинку, остальные потоки ждут её же, а не качают
        // то же самое повторно.
        let lock = self.url_lock(key);
        let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);

        if let Some(image) = self.lock_memory().get(key) {
            self.counters.memory_hits.fetch_add(1, Ordering::Relaxed);
            return Ok(image);
        }

        if let Some(image) = self.read_from_disk(key) {
            self.counters.disk_hits.fetch_add(1, Ordering::Relaxed);
            let image = Arc::new(image);
            self.lock_memory().put(key.to_owned(), image.clone());
            return Ok(image);
        }

        let bytes = self.fetcher.fetch(url)?;
        self.counters.network_hits.fetch_add(1, Ordering::Relaxed);
        self.counters
            .downloaded_bytes
            .fetch_add(bytes.len() as u64, Ordering::Relaxed);

        let image = self.decode(url, &bytes)?;

        // Диск — ускорение, а не источник истины: если запись не удалась,
        // картинка всё равно показывается.
        let _ = self.write_to_disk(key, &image);

        let image = Arc::new(image);
        self.lock_memory().put(key.to_owned(), image.clone());
        Ok(image)
    }

    fn lock_memory(&self) -> std::sync::MutexGuard<'_, LruCache> {
        self.memory.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn url_lock(&self, url: &str) -> Arc<Mutex<()>> {
        let mut loading = self.loading.lock().unwrap_or_else(PoisonError::into_inner);
        loading
            .entry(url.to_owned())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    fn decode(&self, url: &str, bytes: &[u8]) -> Result<DecodedImage, ImageError> {
        let dynamic = image::load_from_memory(bytes).map_err(|error| ImageError::Decode {
            url: url.to_owned(),
            message: error.to_string(),
        })?;

        // thumbnail уменьшает картинку и сохраняет пропорции, но не растягивает
        // маленькие изображения.
        let scaled =
            if dynamic.width() > self.config.max_side || dynamic.height() > self.config.max_side {
                dynamic.thumbnail(self.config.max_side, self.config.max_side)
            } else {
                dynamic
            };

        let rgba = scaled.to_rgba8();
        Ok(DecodedImage {
            width: rgba.width(),
            height: rgba.height(),
            rgba: rgba.into_raw(),
        })
    }

    fn disk_path(&self, url: &str) -> PathBuf {
        self.dir.join(format!("{}.png", hash_key(url)))
    }

    fn read_from_disk(&self, url: &str) -> Option<DecodedImage> {
        let path = self.disk_path(url);
        let bytes = std::fs::read(&path).ok()?;

        match self.decode(url, &bytes) {
            Ok(image) => Some(image),
            Err(_) => {
                // Битый файл кеша не должен мешать работать: удаляем и
                // в следующий раз скачаем заново.
                let _ = std::fs::remove_file(&path);
                None
            }
        }
    }

    fn write_to_disk(&self, url: &str, image: &DecodedImage) -> Result<(), ImageError> {
        std::fs::create_dir_all(&self.dir).map_err(|error| ImageError::Io(error.to_string()))?;

        let buffer = RgbaImage::from_raw(image.width, image.height, image.rgba.clone())
            .ok_or_else(|| ImageError::Io("размеры не совпали с числом пикселей".to_owned()))?;

        let mut encoded = Vec::new();
        DynamicImage::ImageRgba8(buffer)
            .write_to(&mut Cursor::new(&mut encoded), ImageFormat::Png)
            .map_err(|error| ImageError::Io(error.to_string()))?;

        std::fs::write(self.disk_path(url), encoded)
            .map_err(|error| ImageError::Io(error.to_string()))
    }
}

/// Имя файла кеша: хеш адреса, чтобы имя было безопасным и уникальным.
fn hash_key(url: &str) -> String {
    Sha256::digest(url.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    #[derive(Debug)]
    struct FakeFetcher {
        png: Vec<u8>,
        delay: Duration,
    }

    impl FakeFetcher {
        fn new(png: Vec<u8>) -> Self {
            Self {
                png,
                delay: Duration::ZERO,
            }
        }

        fn with_delay(mut self, delay: Duration) -> Self {
            self.delay = delay;
            self
        }
    }

    impl ImageFetcher for FakeFetcher {
        fn fetch(&self, url: &str) -> Result<Vec<u8>, FetchError> {
            if !self.delay.is_zero() {
                std::thread::sleep(self.delay);
            }
            let _ = url;
            Ok(self.png.clone())
        }
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let buffer = RgbaImage::from_pixel(width, height, image::Rgba([10, 20, 30, 255]));
        let mut bytes = Vec::new();
        DynamicImage::ImageRgba8(buffer)
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .expect("PNG кодируется");
        bytes
    }

    fn temp_dir(name: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("время идёт")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("ft-images-{name}-{stamp}"));
        std::fs::create_dir_all(&dir).expect("временный каталог создан");
        dir
    }

    fn cache(dir: PathBuf, fetcher: FakeFetcher) -> ImageCache<FakeFetcher> {
        ImageCache::new(fetcher, dir, CacheConfig::default())
    }

    #[test]
    fn keyed_load_reuses_cache_for_rotating_urls() {
        let cache = cache(temp_dir("keyed"), FakeFetcher::new(png(8, 8)));

        cache
            .load_keyed(
                "7730273:cover:2933",
                "https://s3.example/thumb?signature=AAA",
            )
            .expect("загружено");
        cache
            .load_keyed(
                "7730273:cover:2933",
                "https://s3.example/thumb?signature=BBB",
            )
            .expect("загружено");

        let stats = cache.stats();
        assert_eq!(
            stats.network_hits, 1,
            "новая подпись не повод качать заново"
        );
        assert_eq!(stats.memory_hits, 1);
        assert_eq!(cache.memory_len(), 1);
    }

    #[test]
    fn same_url_under_different_keys_is_stored_twice() {
        let cache = cache(temp_dir("two-keys"), FakeFetcher::new(png(4, 4)));

        cache
            .load_keyed("a", "https://example/x.png")
            .expect("загружено");
        cache
            .load_keyed("b", "https://example/x.png")
            .expect("загружено");

        assert_eq!(cache.memory_len(), 2);
    }

    #[test]
    fn first_load_goes_to_network_second_to_memory() {
        let cache = cache(temp_dir("memory"), FakeFetcher::new(png(4, 4)));

        cache.load("https://example/1.png").expect("загружено");
        cache.load("https://example/1.png").expect("загружено");

        let stats = cache.stats();
        assert_eq!(stats.network_hits, 1);
        assert_eq!(stats.memory_hits, 1);
        assert_eq!(cache.memory_len(), 1);
        assert_eq!(cache.memory_bytes(), 4 * 4 * 4);
    }

    #[test]
    fn second_cache_reads_from_disk_without_network() {
        let dir = temp_dir("disk");
        {
            let first = cache(dir.clone(), FakeFetcher::new(png(8, 8)));
            first.load("https://example/2.png").expect("загружено");
        }

        let second = cache(dir, FakeFetcher::new(png(8, 8)));
        second.load("https://example/2.png").expect("загружено");

        let stats = second.stats();
        assert_eq!(stats.network_hits, 0, "сеть не нужна");
        assert_eq!(stats.disk_hits, 1);
    }

    #[test]
    fn large_image_is_scaled_down() {
        let cache = cache(temp_dir("scale"), FakeFetcher::new(png(800, 600)));
        let image = cache.load("https://example/big.png").expect("загружено");

        assert!(image.width <= 320 && image.height <= 320);
        // Пропорции 4:3 сохраняются.
        assert_eq!((image.width, image.height), (320, 240));
    }

    #[test]
    fn small_image_is_not_enlarged() {
        let cache = cache(temp_dir("small"), FakeFetcher::new(png(100, 80)));
        let image = cache.load("https://example/small.png").expect("загружено");

        assert_eq!((image.width, image.height), (100, 80));
        assert_eq!(image.rgba.len(), 100 * 80 * 4);
    }

    #[test]
    fn concurrent_loads_hit_network_once() {
        let fetcher = FakeFetcher::new(png(16, 16)).with_delay(Duration::from_millis(40));
        let cache = Arc::new(cache(temp_dir("dedup"), fetcher));

        let mut handles = Vec::new();
        for _ in 0..8 {
            let cache = Arc::clone(&cache);
            handles.push(std::thread::spawn(move || {
                cache.load("https://example/3.png").expect("загружено");
            }));
        }
        for handle in handles {
            handle.join().expect("поток завершился");
        }

        assert_eq!(cache.stats().network_hits, 1, "скачали один раз");
    }

    #[test]
    fn broken_image_is_reported() {
        let cache = cache(
            temp_dir("broken"),
            FakeFetcher::new("не картинка".as_bytes().to_vec()),
        );
        let error = cache
            .load("https://example/bad.png")
            .expect_err("должна быть ошибка");
        assert!(matches!(error, ImageError::Decode { .. }));
    }

    #[test]
    fn broken_disk_entry_is_dropped_and_reloaded() {
        let dir = temp_dir("bad-disk");
        let cache = cache(dir.clone(), FakeFetcher::new(png(4, 4)));
        let path = cache.disk_path("https://example/4.png");
        std::fs::write(&path, "мусор".as_bytes()).expect("файл записан");

        cache.load("https://example/4.png").expect("загружено");

        assert_eq!(cache.stats().network_hits, 1, "битый кеш перекачан");
        assert!(!std::fs::read(&path).expect("файл есть").is_empty());
    }

    #[test]
    fn cache_filename_is_a_hash_of_the_url() {
        let cache = cache(temp_dir("hash"), FakeFetcher::new(png(2, 2)));
        let first = cache.disk_path("https://example/a.png");
        let second = cache.disk_path("https://example/b.png");

        assert_ne!(first, second);
        assert_eq!(
            first.file_stem().expect("есть имя").len(),
            64,
            "длина хеша SHA-256 в hex"
        );
    }
}
