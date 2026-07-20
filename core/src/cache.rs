use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::collections::hash_map::DefaultHasher;

/// SQL 模板缓存 - LRU 策略
/// 通过对 SQL 结构（忽略字面值）做哈希来判断缓存命中
pub struct SqlCache {
    /// COUNT 结果缓存: sql_hash -> count_sql
    count_cache: LruCache<u64, String>,
    /// 分页模板缓存: sql_hash -> base_sql (不含 LIMIT/OFFSET)
    pagination_cache: LruCache<u64, String>,
    /// ES DSL 缓存: (sql_hash, config_hash) -> es_dsl_json
    es_dsl_cache: LruCache<(u64, u64), String>,
}

impl SqlCache {
    /// 创建新的 SQL 缓存实例
    pub fn new(capacity: usize) -> Self {
        Self {
            count_cache: LruCache::new(capacity),
            pagination_cache: LruCache::new(capacity),
            es_dsl_cache: LruCache::new(capacity),
        }
    }

    /// 获取 COUNT 缓存
    pub fn get_count(&mut self, hash: &u64) -> Option<&String> {
        self.count_cache.get(hash)
    }

    /// 写入 COUNT 缓存
    pub fn insert_count(&mut self, hash: u64, value: String) {
        self.count_cache.insert(hash, value);
    }

    /// 获取分页基础 SQL 缓存
    pub fn get_pagination(&mut self, hash: &u64) -> Option<&String> {
        self.pagination_cache.get(hash)
    }

    /// 写入分页基础 SQL 缓存
    pub fn insert_pagination(&mut self, hash: u64, value: String) {
        self.pagination_cache.insert(hash, value);
    }

    /// 获取 ES DSL 缓存
    pub fn get_es_dsl(&mut self, sql_hash: &u64, config_hash: &u64) -> Option<&String> {
        self.es_dsl_cache.get(&(*sql_hash, *config_hash))
    }

    /// 写入 ES DSL 缓存
    pub fn insert_es_dsl(&mut self, sql_hash: u64, config_hash: u64, value: String) {
        self.es_dsl_cache.insert((sql_hash, config_hash), value);
    }

    /// 清空所有缓存
    pub fn clear(&mut self) {
        self.count_cache.clear();
        self.pagination_cache.clear();
        self.es_dsl_cache.clear();
    }
}

/// LRU 缓存实现（简洁版，不依赖外部 crate）
struct LruCache<K: Eq + Hash, V> {
    capacity: usize,
    map: HashMap<K, (V, u64)>, // value + access_time
    counter: u64,
}

impl<K: Eq + Hash, V> LruCache<K, V> {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            map: HashMap::with_capacity(capacity),
            counter: 0,
        }
    }

    fn get(&mut self, key: &K) -> Option<&V> {
        self.counter += 1;
        let counter = self.counter;
        if let Some(entry) = self.map.get_mut(key) {
            entry.1 = counter;
            Some(&entry.0)
        } else {
            None
        }
    }

    fn insert(&mut self, key: K, value: V) {
        self.counter += 1;
        let counter = self.counter;

        if self.map.len() >= self.capacity && !self.map.contains_key(&key) {
            // 淘汰最久未访问的条目
            self.evict();
        }

        self.map.insert(key, (value, counter));
    }

    fn evict(&mut self) {
        if self.map.is_empty() {
            return;
        }
        // 找到 access_time 最小的条目并删除
        let mut min_time = u64::MAX;

        for (_, (_, time)) in self.map.iter() {
            if *time < min_time {
                min_time = *time;
            }
        }

        self.map.retain(|_, (_, time)| *time != min_time);
    }

    fn clear(&mut self) {
        self.map.clear();
        self.counter = 0;
    }
}

/// 计算 SQL 的结构哈希（忽略字面值参数）
/// 例如: "SELECT * FROM users WHERE id = 123" 和 "SELECT * FROM users WHERE id = 456"
/// 会得到相同的哈希值
pub fn sql_structure_hash(sql: &str) -> u64 {
    let normalized = normalize_sql_for_hash(sql);
    let mut hasher = DefaultHasher::new();
    normalized.hash(&mut hasher);
    hasher.finish()
}

/// 计算字符串的哈希值（用于 config 等）
pub fn string_hash(s: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    s.hash(&mut hasher);
    hasher.finish()
}

/// 将 SQL 规范化用于哈希：替换字面值为占位符
fn normalize_sql_for_hash(sql: &str) -> String {
    let mut result = String::with_capacity(sql.len());
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        let ch = bytes[i] as char;

        // 处理单引号字符串 'xxx'
        if ch == '\'' {
            result.push('?');
            i += 1;
            // 跳过字符串内容，处理转义的单引号 ''
            while i < len {
                if bytes[i] == b'\'' {
                    i += 1;
                    // 转义的单引号 ''
                    if i < len && bytes[i] == b'\'' {
                        i += 1;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            continue;
        }

        // 处理双引号字符串 "xxx"（标识符，保留结构）
        if ch == '"' {
            result.push('"');
            i += 1;
            while i < len {
                result.push(bytes[i] as char);
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }

        // 处理数字字面值
        if ch.is_ascii_digit()
            || (ch == '-' && i + 1 < len && bytes[i + 1].is_ascii_digit()
                && (i == 0 || matches!(bytes[i - 1], b' ' | b'(' | b',' | b'=' | b'>' | b'<')))
        {
            // 检查前一个非空字符是否为字母/下划线（标识符的一部分，如表名 t1）
            let is_identifier_part = if i > 0 {
                let prev = bytes[i - 1];
                prev.is_ascii_alphanumeric() || prev == b'_'
            } else {
                false
            };

            if is_identifier_part {
                // 这是标识符的一部分（如 table1），保留
                result.push(ch);
                i += 1;
            } else {
                // 这是数字字面值，替换为 ?
                result.push('?');
                if ch == '-' {
                    i += 1;
                }
                // 跳过数字（包括小数点）
                while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                    i += 1;
                }
            }
            continue;
        }

        // 普通字符保留
        result.push(ch);
        i += 1;
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sql_structure_hash_same_structure() {
        let hash1 = sql_structure_hash("SELECT * FROM users WHERE id = 123");
        let hash2 = sql_structure_hash("SELECT * FROM users WHERE id = 456");
        assert_eq!(hash1, hash2, "Same structure different values should produce same hash");
    }

    #[test]
    fn test_sql_structure_hash_different_strings() {
        let hash1 = sql_structure_hash("SELECT * FROM users WHERE name = 'Alice'");
        let hash2 = sql_structure_hash("SELECT * FROM users WHERE name = 'Bob'");
        assert_eq!(hash1, hash2, "Same structure different string values should produce same hash");
    }

    #[test]
    fn test_sql_structure_hash_different_structure() {
        let hash1 = sql_structure_hash("SELECT * FROM users WHERE id = 123");
        let hash2 = sql_structure_hash("SELECT * FROM orders WHERE id = 123");
        assert_ne!(hash1, hash2, "Different tables should produce different hash");
    }

    #[test]
    fn test_sql_structure_hash_preserves_identifiers() {
        let hash1 = sql_structure_hash("SELECT * FROM table1 WHERE col1 = 1");
        let hash2 = sql_structure_hash("SELECT * FROM table1 WHERE col1 = 2");
        assert_eq!(hash1, hash2, "Identifiers with numbers should be preserved");
    }

    #[test]
    fn test_normalize_sql_strings() {
        let normalized = normalize_sql_for_hash("SELECT * FROM users WHERE name = 'hello world'");
        assert!(!normalized.contains("hello"));
        assert!(normalized.contains("?"));
    }

    #[test]
    fn test_normalize_sql_numbers() {
        let normalized = normalize_sql_for_hash("SELECT * FROM users WHERE age > 18 LIMIT 10");
        assert!(!normalized.contains("18"));
        assert!(!normalized.contains("10"));
    }

    #[test]
    fn test_lru_cache_basic() {
        let mut cache: LruCache<u64, String> = LruCache::new(2);
        cache.insert(1, "one".to_string());
        cache.insert(2, "two".to_string());
        assert_eq!(cache.get(&1), Some(&"one".to_string()));
        assert_eq!(cache.get(&2), Some(&"two".to_string()));
    }

    #[test]
    fn test_lru_cache_eviction() {
        let mut cache: LruCache<u64, String> = LruCache::new(2);
        cache.insert(1, "one".to_string());
        cache.insert(2, "two".to_string());
        // Access 1 to make it more recent
        cache.get(&1);
        // Insert 3, should evict 2 (least recently used)
        cache.insert(3, "three".to_string());
        assert_eq!(cache.get(&1), Some(&"one".to_string()));
        assert_eq!(cache.get(&2), None);
        assert_eq!(cache.get(&3), Some(&"three".to_string()));
    }

    #[test]
    fn test_sql_cache_count() {
        let mut cache = SqlCache::new(100);
        let hash = sql_structure_hash("SELECT * FROM users WHERE id = 1");
        cache.insert_count(hash, "SELECT COUNT(*) FROM users WHERE id = 1".to_string());
        assert!(cache.get_count(&hash).is_some());
    }

    #[test]
    fn test_sql_cache_clear() {
        let mut cache = SqlCache::new(100);
        cache.insert_count(1, "test".to_string());
        cache.clear();
        assert!(cache.get_count(&1).is_none());
    }
}
