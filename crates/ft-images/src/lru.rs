//! LRU-кеш декодированных картинок с ограничением по памяти.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use crate::cache::DecodedImage;

#[derive(Debug)]
pub(crate) struct LruCache {
    entries: HashMap<String, Arc<DecodedImage>>,
    /// Ключи в порядке использования: спереди самый старый.
    order: VecDeque<String>,
    bytes: usize,
    limit: usize,
}

impl LruCache {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            limit,
        }
    }

    pub(crate) fn get(&mut self, key: &str) -> Option<Arc<DecodedImage>> {
        let image = self.entries.get(key)?.clone();
        self.touch(key);
        Some(image)
    }

    pub(crate) fn put(&mut self, key: String, image: Arc<DecodedImage>) {
        if let Some(previous) = self.entries.remove(&key) {
            self.bytes = self.bytes.saturating_sub(previous.byte_size());
            self.order.retain(|entry| entry != &key);
        }

        self.bytes += image.byte_size();
        self.order.push_back(key.clone());
        self.entries.insert(key, image);

        self.evict();
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    fn touch(&mut self, key: &str) {
        if let Some(position) = self.order.iter().position(|entry| entry == key) {
            let key = self
                .order
                .remove(position)
                .expect("позиция только что найдена");
            self.order.push_back(key);
        }
    }

    fn evict(&mut self) {
        while self.bytes > self.limit {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(image) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(image.byte_size());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(side: u32) -> Arc<DecodedImage> {
        Arc::new(DecodedImage {
            width: side,
            height: side,
            rgba: vec![0; (side * side * 4) as usize],
        })
    }

    #[test]
    fn stores_and_returns_images() {
        let mut cache = LruCache::new(1024);
        cache.put("a".into(), image(2));
        assert!(cache.get("a").is_some());
        assert!(cache.get("b").is_none());
    }

    #[test]
    fn evicts_oldest_when_limit_exceeded() {
        // Каждая картинка 4×4 = 64 байта, лимит — две штуки.
        let mut cache = LruCache::new(128);
        cache.put("a".into(), image(4));
        cache.put("b".into(), image(4));
        cache.put("c".into(), image(4));

        assert!(cache.get("a").is_none(), "самая старая вытеснена");
        assert!(cache.get("b").is_some());
        assert!(cache.get("c").is_some());
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn recent_use_protects_from_eviction() {
        let mut cache = LruCache::new(128);
        cache.put("a".into(), image(4));
        cache.put("b".into(), image(4));
        // Обращаемся к «a» — теперь старейшая это «b».
        assert!(cache.get("a").is_some());
        cache.put("c".into(), image(4));

        assert!(cache.get("a").is_some());
        assert!(cache.get("b").is_none());
    }

    #[test]
    fn remembers_bytes_used() {
        let mut cache = LruCache::new(1024);
        cache.put("a".into(), image(4));
        assert_eq!(cache.bytes(), 64);

        cache.put("a".into(), image(4));
        assert_eq!(cache.bytes(), 64, "повторная вставка не удваивает память");
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn zero_limit_keeps_nothing() {
        let mut cache = LruCache::new(0);
        cache.put("a".into(), image(4));
        assert!(cache.get("a").is_none());
        assert_eq!(cache.bytes(), 0);
    }
}
