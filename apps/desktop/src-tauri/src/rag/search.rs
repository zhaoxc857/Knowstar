use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rusqlite::{Connection, params_from_iter, types::Value as SqlValue};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::error::{AppError, AppResult};
use crate::materials::import::{EMBEDDING_DIM, f32_slice_to_le_bytes};
use crate::sidecar::EmbedParams;
use crate::state::AppState;

const RRF_K: f64 = 60.0;
const MATERIAL_BATCH_SIZE: usize = 200;
const MAX_LEXICAL_TERMS: usize = 40;
const MAX_EXACT_PHRASE_LIKE_BYTES: usize = 1024;
const MAX_SANITIZED_QUERY_BYTES: usize = 16 * 1024;
const QUERY_EMBED_CACHE_CAP: usize = 512;
const QUERY_EMBED_CACHE_TTL: Duration = Duration::from_secs(15 * 60);
const HYBRID_SEARCH_CACHE_CAP: usize = 256;
const HYBRID_SEARCH_CACHE_TTL: Duration = Duration::from_secs(5 * 60);
const MAX_CACHED_QUERY_BYTES: usize = 1024;
const LEXICAL_INDEX_CACHE_CAP: usize = 64;

type QueryCacheKey = (PathBuf, usize, u64, usize, String);
type HybridSearchCacheKey = (String, usize, u64, [u8; 32], String, usize);

struct LruSlot<K, V> {
    key: K,
    val: V,
    prev: Option<usize>,
    next: Option<usize>,
}

struct O1LruCache<K, V> {
    cap: usize,
    map: HashMap<K, usize>,
    slots: Vec<LruSlot<K, V>>,
    head: Option<usize>,
    tail: Option<usize>,
}

impl<K: Eq + Hash + Clone, V: Clone> O1LruCache<K, V> {
    fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            map: HashMap::with_capacity(cap.min(64)),
            slots: Vec::with_capacity(cap.min(64)),
            head: None,
            tail: None,
        }
    }

    fn move_to_front(&mut self, idx: usize) {
        if self.head == Some(idx) {
            return;
        }
        let prev = self.slots[idx].prev;
        let next = self.slots[idx].next;
        if let Some(p) = prev {
            self.slots[p].next = next;
        }
        if let Some(n) = next {
            self.slots[n].prev = prev;
        }
        if self.tail == Some(idx) {
            self.tail = prev;
        }
        self.slots[idx].prev = None;
        self.slots[idx].next = self.head;
        if let Some(h) = self.head {
            self.slots[h].prev = Some(idx);
        }
        self.head = Some(idx);
        if self.tail.is_none() {
            self.tail = Some(idx);
        }
    }

    fn get_ref(&mut self, key: &K) -> Option<&V> {
        let idx = *self.map.get(key)?;
        self.move_to_front(idx);
        Some(&self.slots[idx].val)
    }

    #[cfg(test)]
    fn get(&mut self, key: &K) -> Option<V> {
        self.get_ref(key).cloned()
    }

    fn insert(&mut self, key: K, val: V) {
        if let Some(&idx) = self.map.get(&key) {
            self.slots[idx].val = val;
            self.move_to_front(idx);
            return;
        }
        if self.slots.len() < self.cap {
            let idx = self.slots.len();
            self.slots.push(LruSlot {
                key: key.clone(),
                val,
                prev: None,
                next: self.head,
            });
            if let Some(h) = self.head {
                self.slots[h].prev = Some(idx);
            }
            self.head = Some(idx);
            if self.tail.is_none() {
                self.tail = Some(idx);
            }
            self.map.insert(key, idx);
            return;
        }
        let evict_idx = self.tail.expect("non-empty LRU has tail");
        self.map.remove(&self.slots[evict_idx].key);
        self.slots[evict_idx].key = key.clone();
        self.slots[evict_idx].val = val;
        self.map.insert(key, evict_idx);
        self.move_to_front(evict_idx);
    }
}

#[derive(Clone)]
struct TimedEmbedEntry {
    vec: Vec<f32>,
    inserted_at: Instant,
}

struct QueryEmbedCache {
    lru: O1LruCache<QueryCacheKey, TimedEmbedEntry>,
}

impl Default for QueryEmbedCache {
    fn default() -> Self {
        Self {
            lru: O1LruCache::new(QUERY_EMBED_CACHE_CAP),
        }
    }
}

impl QueryEmbedCache {
    fn get(&mut self, key: &QueryCacheKey) -> Option<Vec<f32>> {
        self.get_with_ttl(key, QUERY_EMBED_CACHE_TTL)
    }

    fn get_with_ttl(&mut self, key: &QueryCacheKey, ttl: Duration) -> Option<Vec<f32>> {
        let entry = self.lru.get_ref(key)?;
        if entry.inserted_at.elapsed() > ttl {
            return None;
        }
        Some(entry.vec.clone())
    }

    fn insert(&mut self, key: QueryCacheKey, vec: Vec<f32>) {
        self.lru.insert(
            key,
            TimedEmbedEntry {
                vec,
                inserted_at: Instant::now(),
            },
        );
    }
}

static QUERY_EMBED_CACHE: OnceLock<Mutex<QueryEmbedCache>> = OnceLock::new();

fn query_embed_cache() -> &'static Mutex<QueryEmbedCache> {
    QUERY_EMBED_CACHE.get_or_init(|| Mutex::new(QueryEmbedCache::default()))
}

#[derive(Clone)]
struct TimedHybridHits {
    hits: Vec<SearchHit>,
    inserted_at: Instant,
}

struct HybridSearchCache {
    lru: O1LruCache<HybridSearchCacheKey, TimedHybridHits>,
}

impl Default for HybridSearchCache {
    fn default() -> Self {
        Self {
            lru: O1LruCache::new(HYBRID_SEARCH_CACHE_CAP),
        }
    }
}

impl HybridSearchCache {
    fn get(&mut self, key: &HybridSearchCacheKey) -> Option<Vec<SearchHit>> {
        self.get_with_ttl(key, HYBRID_SEARCH_CACHE_TTL)
    }

    fn get_with_ttl(&mut self, key: &HybridSearchCacheKey, ttl: Duration) -> Option<Vec<SearchHit>> {
        let entry = self.lru.get_ref(key)?;
        if entry.inserted_at.elapsed() > ttl {
            return None;
        }
        Some(entry.hits.clone())
    }

    fn insert(&mut self, key: HybridSearchCacheKey, hits: Vec<SearchHit>) {
        self.lru.insert(
            key,
            TimedHybridHits {
                hits,
                inserted_at: Instant::now(),
            },
        );
    }
}

static HYBRID_SEARCH_CACHE: OnceLock<Mutex<HybridSearchCache>> = OnceLock::new();

fn hybrid_search_cache() -> &'static Mutex<HybridSearchCache> {
    HYBRID_SEARCH_CACHE.get_or_init(|| Mutex::new(HybridSearchCache::default()))
}

fn compute_scope_fingerprints_hash(
    conn: &Connection,
    eligible_ids: &[String],
    has_vecs: bool,
) -> AppResult<[u8; 32]> {
    let mut rows_acc: Vec<(String, String, i64, i64, i64)> =
        Vec::with_capacity(eligible_ids.len());
    for batch in eligible_ids.chunks(MATERIAL_BATCH_SIZE) {
        let placeholders = build_placeholders(batch.len());
        let sql = format!(
            "SELECT m.id, m.title, m.updated_at, COUNT(c.id), COALESCE(SUM(LENGTH(c.text)), 0)
             FROM material m
             LEFT JOIN chunk c ON c.material_id = m.id
             WHERE m.id IN ({placeholders})
             GROUP BY m.id"
        );
        let bind: Vec<SqlValue> = batch.iter().cloned().map(SqlValue::Text).collect();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })?;
        for r in rows {
            rows_acc.push(r?);
        }
    }
    rows_acc.sort_by(|a, b| a.0.cmp(&b.0));

    let mut hasher = Sha256::new();
    hasher.update([u8::from(has_vecs)]);
    for (mid, title, updated_at, chunk_count, total_text_len) in rows_acc {
        hasher.update(mid.as_bytes());
        hasher.update([0u8]);
        hasher.update(title.as_bytes());
        hasher.update([0u8]);
        hasher.update(updated_at.to_le_bytes());
        hasher.update(chunk_count.to_le_bytes());
        hasher.update(total_text_len.to_le_bytes());
    }
    Ok(hasher.finalize().into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MaterialFingerprint {
    updated_at: i64,
    chunk_count: i64,
    total_text_len: i64,
}

struct IndexedChunk {
    chunk_id: String,
    ord: i64,
    lower_text: String,
    lower_title: String,
    compact_text: String,
    compact_title: String,
    ascii_word_set: HashSet<String>,
}

struct MaterialLexicalIndex {
    fingerprint: MaterialFingerprint,
    chunks: Vec<IndexedChunk>,
    cjk_bigrams: HashMap<[char; 2], Vec<usize>>,
    cjk_unigrams: HashMap<char, Vec<usize>>,
    ascii_words: HashMap<String, Vec<usize>>,
}

struct LexicalIndexCache {
    lru: O1LruCache<(String, String), Arc<MaterialLexicalIndex>>,
}

impl Default for LexicalIndexCache {
    fn default() -> Self {
        Self {
            lru: O1LruCache::new(LEXICAL_INDEX_CACHE_CAP),
        }
    }
}

impl LexicalIndexCache {
    fn get_if_fresh(
        &mut self,
        key: &(String, String),
        fp: MaterialFingerprint,
    ) -> Option<Arc<MaterialLexicalIndex>> {
        let entry = self.lru.get_ref(key)?;
        if entry.fingerprint != fp {
            return None;
        }
        Some(Arc::clone(entry))
    }

    fn insert(&mut self, key: (String, String), idx: Arc<MaterialLexicalIndex>) {
        self.lru.insert(key, idx);
    }
}

static LEXICAL_INDEX_CACHE: OnceLock<Mutex<LexicalIndexCache>> = OnceLock::new();

fn lexical_index_cache() -> &'static Mutex<LexicalIndexCache> {
    LEXICAL_INDEX_CACHE.get_or_init(|| Mutex::new(LexicalIndexCache::default()))
}

fn db_main_file_path(conn: &Connection) -> String {
    let mut stmt = match conn.prepare("PRAGMA database_list") {
        Ok(s) => s,
        Err(_) => return String::new(),
    };
    let rows = match stmt.query_map([], |r| Ok((r.get::<_, String>(1)?, r.get::<_, String>(2)?))) {
        Ok(r) => r,
        Err(_) => return String::new(),
    };
    for row in rows.flatten() {
        if row.0 == "main" {
            return row.1;
        }
    }
    String::new()
}

fn extract_ascii_words(lower: &str) -> HashSet<String> {
    let mut words = HashSet::new();
    let mut start: Option<usize> = None;
    for (idx, ch) in lower.char_indices() {
        if ch.is_ascii_alphanumeric() {
            if start.is_none() {
                start = Some(idx);
            }
        } else if let Some(s) = start.take() {
            words.insert(lower[s..idx].to_string());
        }
    }
    if let Some(s) = start {
        words.insert(lower[s..].to_string());
    }
    words
}

fn contains_ascii_word(lower: &str, word: &str) -> bool {
    find_ascii_word_byte(lower, word).is_some()
}

fn find_ascii_word_byte(lower: &str, word: &str) -> Option<usize> {
    if word.is_empty() {
        return None;
    }
    let bytes = lower.as_bytes();
    let mut search_from = 0usize;
    while let Some(rel) = lower[search_from..].find(word) {
        let start = search_from + rel;
        let end = start + word.len();
        let left_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return Some(start);
        }
        search_from = start + 1;
    }
    None
}

fn find_spaced_cjk_byte(text: &str, query_term: &str) -> Option<usize> {
    let needle: Vec<char> = query_term
        .chars()
        .filter(|c| !c.is_whitespace() && !is_outer_punct(*c))
        .flat_map(|c| c.to_lowercase())
        .collect();
    if needle.len() < 2 {
        return None;
    }

    let mut folded: Vec<(usize, char)> = Vec::new();
    for (idx, ch) in text.char_indices() {
        if ch.is_whitespace() || is_outer_punct(ch) {
            continue;
        }
        for lc in ch.to_lowercase() {
            folded.push((idx, lc));
        }
    }
    if folded.len() < needle.len() {
        return None;
    }
    for win in folded.windows(needle.len()) {
        if win.iter().zip(needle.iter()).all(|((_, a), b)| a == b) {
            return Some(win[0].0);
        }
    }
    None
}

fn build_material_lexical_index(
    conn: &Connection,
    material_id: &str,
    fingerprint: MaterialFingerprint,
) -> AppResult<MaterialLexicalIndex> {
    let mut stmt = conn.prepare(
        "SELECT c.id, c.ord, c.text, s.title
         FROM chunk c
         JOIN section s ON s.id = c.section_id
         WHERE c.material_id = ?1
         ORDER BY c.ord ASC",
    )?;
    let rows = stmt.query_map([material_id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
        ))
    })?;

    let mut chunks = Vec::new();
    let mut cjk_bigrams: HashMap<[char; 2], Vec<usize>> = HashMap::new();
    let mut cjk_unigrams: HashMap<char, Vec<usize>> = HashMap::new();
    let mut ascii_words: HashMap<String, Vec<usize>> = HashMap::new();

    for row in rows {
        let (chunk_id, ord, text, title) = row?;
        let chunk_idx = chunks.len();
        let lower_text = text.to_lowercase();
        let lower_title = title.to_lowercase();
        let compact_text = strip_whitespace_lower(&text);
        let compact_title = strip_whitespace_lower(&title);

        let mut word_set = extract_ascii_words(&lower_text);
        for w in extract_ascii_words(&lower_title) {
            word_set.insert(w);
        }
        for w in &word_set {
            ascii_words.entry(w.clone()).or_default().push(chunk_idx);
        }

        let mut seen_uni: HashSet<char> = HashSet::new();
        let mut seen_bi: HashSet<[char; 2]> = HashSet::new();
        for source in [&compact_text, &compact_title] {
            let mut prev_cjk: Option<char> = None;
            for ch in source.chars() {
                if is_cjk_char(ch) {
                    if seen_uni.insert(ch) {
                        cjk_unigrams.entry(ch).or_default().push(chunk_idx);
                    }
                    if let Some(p) = prev_cjk {
                        let bi = [p, ch];
                        if seen_bi.insert(bi) {
                            cjk_bigrams.entry(bi).or_default().push(chunk_idx);
                        }
                    }
                    prev_cjk = Some(ch);
                } else {
                    prev_cjk = None;
                }
            }
        }

        chunks.push(IndexedChunk {
            chunk_id,
            ord,
            lower_text,
            lower_title,
            compact_text,
            compact_title,
            ascii_word_set: word_set,
        });
    }

    Ok(MaterialLexicalIndex {
        fingerprint,
        chunks,
        cjk_bigrams,
        cjk_unigrams,
        ascii_words,
    })
}

fn load_material_lexical_indices(
    conn: &Connection,
    eligible_ids: &[String],
) -> AppResult<Vec<Arc<MaterialLexicalIndex>>> {
    if eligible_ids.is_empty() {
        return Ok(Vec::new());
    }
    let db_path = db_main_file_path(conn);
    let mut fps: HashMap<String, MaterialFingerprint> = HashMap::new();
    for batch in eligible_ids.chunks(MATERIAL_BATCH_SIZE) {
        let placeholders = build_placeholders(batch.len());
        let sql = format!(
            "SELECT m.id, m.updated_at, COUNT(c.id), COALESCE(SUM(LENGTH(c.text)), 0)
             FROM material m
             LEFT JOIN chunk c ON c.material_id = m.id
             WHERE m.id IN ({placeholders})
             GROUP BY m.id"
        );
        let bind: Vec<SqlValue> = batch.iter().cloned().map(SqlValue::Text).collect();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            Ok((
                r.get::<_, String>(0)?,
                MaterialFingerprint {
                    updated_at: r.get(1)?,
                    chunk_count: r.get(2)?,
                    total_text_len: r.get(3)?,
                },
            ))
        })?;
        for r in rows {
            let (mid, fp) = r?;
            fps.insert(mid, fp);
        }
    }

    let mut out = Vec::with_capacity(eligible_ids.len());
    if db_path.is_empty() {
        for mid in eligible_ids {
            if let Some(&fp) = fps.get(mid) {
                out.push(Arc::new(build_material_lexical_index(conn, mid, fp)?));
            }
        }
        return Ok(out);
    }

    let mut missing: Vec<(String, MaterialFingerprint)> = Vec::new();
    {
        let mut cache = lexical_index_cache()
            .lock()
            .map_err(|_| AppError::db("Lexical cache lock poisoned"))?;
        for mid in eligible_ids {
            if let Some(&fp) = fps.get(mid) {
                let key = (db_path.clone(), mid.clone());
                if let Some(hit) = cache.get_if_fresh(&key, fp) {
                    out.push(hit);
                } else {
                    missing.push((mid.clone(), fp));
                }
            }
        }
    }

    if !missing.is_empty() {
        let mut built = Vec::with_capacity(missing.len());
        for (mid, fp) in missing {
            let idx = Arc::new(build_material_lexical_index(conn, &mid, fp)?);
            built.push((mid, idx));
        }
        let mut cache = lexical_index_cache()
            .lock()
            .map_err(|_| AppError::db("Lexical cache lock poisoned"))?;
        for (mid, idx) in built {
            cache.insert((db_path.clone(), mid), Arc::clone(&idx));
            out.push(idx);
        }
    }

    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub chunk_id: String,
    pub material_id: String,
    pub material_title: String,
    pub course_id: String,
    pub section_id: String,
    pub section_title: String,
    pub page_start: i32,
    pub page_end: i32,
    pub bbox_json: Option<String>,
    pub snippet: String,
    pub score: f64,
}

fn resolve_eligible_material_ids(
    conn: &Connection,
    course_id: Option<&str>,
    material_id: Option<&str>,
    plan_id: Option<&str>,
    material_ids: Option<&[String]>,
) -> AppResult<Vec<String>> {
    if let Some(mids) = material_ids {
        let non_empty: Vec<String> = mids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if non_empty.is_empty() {
            return Ok(Vec::new());
        }
    }

    let mut sql = String::from(
        "SELECT m.id
         FROM material m
         JOIN course c ON c.id = m.course_id
         WHERE m.deleted_at IS NULL
           AND c.deleted_at IS NULL
           AND m.parse_status = 'ready'",
    );
    let mut bind: Vec<SqlValue> = Vec::new();

    if let Some(cid) = course_id.map(str::trim).filter(|s| !s.is_empty()) {
        sql.push_str(" AND m.course_id = ?");
        bind.push(SqlValue::Text(cid.to_string()));
    }
    if let Some(mid) = material_id.map(str::trim).filter(|s| !s.is_empty()) {
        sql.push_str(" AND m.id = ?");
        bind.push(SqlValue::Text(mid.to_string()));
    }
    if let Some(pid) = plan_id.map(str::trim).filter(|s| !s.is_empty()) {
        sql.push_str(
            " AND EXISTS (
                SELECT 1 FROM plan_material pm
                JOIN study_plan sp ON sp.id = pm.plan_id
                WHERE pm.material_id = m.id AND pm.plan_id = ? AND sp.deleted_at IS NULL
            )",
        );
        bind.push(SqlValue::Text(pid.to_string()));
    }
    if let Some(mids) = material_ids {
        let mut seen = HashSet::new();
        let unique: Vec<String> = mids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && seen.insert(s.clone()))
            .collect();
        if unique.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = build_placeholders(unique.len());
        sql.push_str(&format!(" AND m.id IN ({placeholders})"));
        for mid in unique {
            bind.push(SqlValue::Text(mid));
        }
    }

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(bind), |r| r.get::<_, String>(0))?;
    let mut ids = Vec::new();
    for r in rows {
        ids.push(r?);
    }
    Ok(ids)
}

fn sanitize_search_query(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c == '\0' || (c.is_control() && !c.is_whitespace()) {
                ' '
            } else {
                c
            }
        })
        .collect();
    cleaned.trim().to_string()
}

fn is_outer_punct(c: char) -> bool {
    c.is_ascii_punctuation()
        || matches!(
            c,
            '“' | '”'
                | '‘'
                | '’'
                | '「'
                | '」'
                | '『'
                | '』'
                | '（'
                | '）'
                | '【'
                | '】'
                | '《'
                | '》'
                | '〈'
                | '〉'
                | '、'
                | '。'
                | '，'
                | '；'
                | '：'
                | '？'
                | '！'
                | '—'
                | '…'
                | '·'
        )
}

fn build_placeholders(count: usize) -> String {
    vec!["?"; count].join(", ")
}

fn is_cjk_char(c: char) -> bool {
    matches!(
        c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x3040..=0x30FF | 0xAC00..=0xD7AF
    )
}

fn strip_whitespace_lower(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_whitespace() && !is_outer_punct(*c))
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn clean_snippet_text(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| match c {
            '\u{F070}' | '\u{F06C}' | '\u{F0A7}' | '\u{F0B7}' | '\u{F0D8}' | '\u{F0FC}' => '•',
            '\u{E000}'..='\u{F8FF}' => ' ',
            '\0' => ' ',
            c if c.is_control() && c != '\n' => ' ',
            _ => c,
        })
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Splits a raw whitespace token along punctuation and CJK <-> ASCII-alphanumeric script boundaries,
/// and decomposes long continuous CJK phrases (>= 4 chars) into overlapping 2–3 char sub-terms
/// so FTS5 trigram and lexical coverage work accurately for unspaced Chinese queries.
fn expand_query_tokens(raw_token: &str) -> Vec<String> {
    let cleaned = raw_token.trim_matches(is_outer_punct);
    if cleaned.is_empty() {
        return Vec::new();
    }

    let mut tokens: Vec<String> = Vec::new();
    tokens.push(cleaned.to_string());

    // Split on internal punctuation (`-`, `_`, `/`, `：`, `（`, `）`, etc.) AND CJK <-> ASCII boundaries.
    let mut segment = String::new();
    let mut prev_kind: Option<u8> = None; // 1 = CJK, 2 = ASCII alnum/latin
    let flush_seg = |seg: &mut String, out: &mut Vec<String>| {
        let t = seg.trim_matches(is_outer_punct);
        if !t.is_empty() && !out.iter().any(|existing| existing == t) {
            out.push(t.to_string());
        }
        seg.clear();
    };

    for ch in cleaned.chars() {
        if is_outer_punct(ch) || ch.is_whitespace() {
            flush_seg(&mut segment, &mut tokens);
            prev_kind = None;
            continue;
        }
        let kind = if is_cjk_char(ch) { 1u8 } else { 2u8 };
        if let Some(pk) = prev_kind
            && pk != kind
        {
            flush_seg(&mut segment, &mut tokens);
        }
        segment.push(ch);
        prev_kind = Some(kind);
    }
    flush_seg(&mut segment, &mut tokens);

    // For continuous CJK segments of >= 4 chars (e.g. "快速傅里叶变换运算量"), add overlapping
    // 3-char FTS5 sub-terms and 2-char edge/core bigrams to prevent zero-match on long CJK phrases.
    let base_snapshot = tokens.clone();
    for seg in base_snapshot {
        let chars: Vec<char> = seg.chars().collect();
        if chars.len() >= 4 && chars.iter().all(|c| is_cjk_char(*c)) {
            let step = if chars.len() > 10 { 2 } else { 1 };
            let mut i = 0usize;
            let mut added = 0usize;
            while i + 3 <= chars.len() && added < 10 {
                let tri: String = chars[i..i + 3].iter().collect();
                if !tokens.iter().any(|e| e == &tri) {
                    tokens.push(tri);
                    added += 1;
                }
                i += step;
            }
            if chars.len() <= 12 {
                // Also include non-overlapping 2-char chunks + tail bigram (e.g. "蝶形", "运算", "乘法").
                let mut j = 0usize;
                let mut bi_added = 0usize;
                while j + 2 <= chars.len() && bi_added < 8 {
                    let bi: String = chars[j..j + 2].iter().collect();
                    if !tokens.iter().any(|e| e == &bi) {
                        tokens.push(bi);
                        bi_added += 1;
                    }
                    j += 2;
                }
                let tail_bi: String = chars[chars.len() - 2..].iter().collect();
                if !tokens.iter().any(|e| e == &tail_bi) {
                    tokens.push(tail_bi);
                }
            }
        }
    }

    tokens
}

struct LexicalCandidate {
    has_fts: bool,
    bm25: f64,
    long_matches: usize,
    short_matches: usize,
    title_matches: usize,
    exact_phrase: bool,
    compact_phrase: bool,
    ord: i64,
}

#[derive(Debug, Clone)]
struct LexicalHit {
    chunk_id: String,
    exact_phrase: bool,
    compact_phrase: bool,
    title_matches: usize,
    term_coverage: f64,
}

struct PartitionedQuery {
    long_fts_terms: Vec<String>,
    long_raw_lower: Vec<String>,
    short_terms: Vec<String>,
    short_lower: Vec<String>,
    compact_query: String,
}

impl PartitionedQuery {
    fn total_terms(&self) -> usize {
        self.long_raw_lower.len() + self.short_lower.len()
    }
}

fn is_ascii_alnum_word(term: &str) -> bool {
    !term.is_empty() && term.chars().all(|c| c.is_ascii_alphanumeric())
}

fn short_term_matches_strings(
    term_lower: &str,
    lower_text: &str,
    lower_title: &str,
    compact_text: &str,
    compact_title: &str,
) -> bool {
    if is_ascii_alnum_word(term_lower) {
        contains_ascii_word(lower_text, term_lower) || contains_ascii_word(lower_title, term_lower)
    } else if term_lower.chars().any(is_cjk_char) {
        let compact_term = strip_whitespace_lower(term_lower);
        !compact_term.is_empty()
            && (compact_text.contains(&compact_term) || compact_title.contains(&compact_term))
    } else {
        lower_text.contains(term_lower) || lower_title.contains(term_lower)
    }
}

fn short_term_matches_title(term_lower: &str, lower_title: &str, compact_title: &str) -> bool {
    if is_ascii_alnum_word(term_lower) {
        contains_ascii_word(lower_title, term_lower)
    } else if term_lower.chars().any(is_cjk_char) {
        let compact_term = strip_whitespace_lower(term_lower);
        !compact_term.is_empty() && compact_title.contains(&compact_term)
    } else {
        lower_title.contains(term_lower)
    }
}

fn partition_query_terms(query: &str) -> PartitionedQuery {
    let mut long_fts_terms = Vec::new();
    let mut long_raw_lower = Vec::new();
    let mut short_terms = Vec::new();
    let mut short_lower = Vec::new();
    let mut seen_long = HashSet::new();
    let mut seen_long_lower = HashSet::new();
    let mut seen_short = HashSet::new();

    for raw in query.split_whitespace().map(str::trim).filter(|t| !t.is_empty()) {
        for term in expand_query_tokens(raw) {
            if term.is_empty() {
                continue;
            }
            if term.chars().count() >= 3 {
                if long_raw_lower.len() < MAX_LEXICAL_TERMS
                    && term.len() <= MAX_EXACT_PHRASE_LIKE_BYTES
                {
                    let lower = term.to_lowercase();
                    if seen_long_lower.insert(lower.clone()) {
                        long_raw_lower.push(lower.clone());
                        let mut variants = vec![term.clone()];
                        if !term.is_ascii() {
                            if lower != term {
                                variants.push(lower);
                            }
                            let upper = term.to_uppercase();
                            if upper != term && !variants.contains(&upper) {
                                variants.push(upper);
                            }
                        }
                        for variant in variants {
                            let quoted = format!("\"{}\"", variant.replace('"', "\"\""));
                            if seen_long.insert(quoted.clone()) {
                                long_fts_terms.push(quoted);
                            }
                        }
                    }
                }
            } else if short_terms.len() < MAX_LEXICAL_TERMS {
                let lower = term.to_lowercase();
                if seen_short.insert(lower.clone()) {
                    short_terms.push(term);
                    short_lower.push(lower);
                }
            }
        }
    }

    let compact_query = strip_whitespace_lower(query);

    PartitionedQuery {
        long_fts_terms,
        long_raw_lower,
        short_terms,
        short_lower,
        compact_query,
    }
}

fn lexical_search_scored(
    conn: &Connection,
    query: &str,
    eligible_ids: &[String],
    candidate_k: usize,
) -> AppResult<Vec<LexicalHit>> {
    let sanitized = sanitize_search_query(query);
    let trimmed = sanitized.as_str();
    if eligible_ids.is_empty() || candidate_k == 0 || trimmed.is_empty() {
        return Ok(Vec::new());
    }

    let terms = partition_query_terms(trimmed);
    if terms.long_fts_terms.is_empty() && terms.short_terms.is_empty() {
        return Ok(Vec::new());
    }

    let lower_query = trimmed.to_lowercase();
    let total_query_terms = (terms.long_raw_lower.len() + terms.short_lower.len()).max(1);
    let sql_limit = (candidate_k.saturating_mul(8)).max(250) as i64;
    let mut candidates: HashMap<String, LexicalCandidate> = HashMap::new();

    if !terms.long_fts_terms.is_empty() {
        let fts_expr = terms.long_fts_terms.join(" OR ");
        for batch in eligible_ids.chunks(MATERIAL_BATCH_SIZE) {
            let placeholders = build_placeholders(batch.len());
            let sql = format!(
                "SELECT c.id, bm25(chunk_fts) AS bm25_score, c.text, c.ord, s.title
                 FROM chunk_fts f
                 JOIN chunk c ON c.rowid = f.rowid
                 JOIN section s ON s.id = c.section_id
                 WHERE f.chunk_fts MATCH ?
                   AND c.material_id IN ({placeholders})
                 ORDER BY bm25(chunk_fts) ASC, c.ord ASC
                 LIMIT ?"
            );

            let mut bind: Vec<SqlValue> = Vec::with_capacity(batch.len() + 2);
            bind.push(SqlValue::Text(fts_expr.clone()));
            for mid in batch {
                bind.push(SqlValue::Text(mid.clone()));
            }
            bind.push(SqlValue::Integer(sql_limit));

            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(bind), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, f64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })?;

            for r in rows {
                let (chunk_id, bm25_score, text, ord, sec_title) = r?;
                let lower_text = text.to_lowercase();
                let lower_title = sec_title.to_lowercase();
                let compact_text = strip_whitespace_lower(&text);
                let compact_title = strip_whitespace_lower(&sec_title);

                let long_matches = terms
                    .long_raw_lower
                    .iter()
                    .filter(|t| {
                        lower_text.contains(t.as_str())
                            || lower_title.contains(t.as_str())
                            || compact_text.contains(t.as_str())
                    })
                    .count()
                    .max(1);
                let short_matches = terms
                    .short_lower
                    .iter()
                    .filter(|t| {
                        short_term_matches_strings(
                            t.as_str(),
                            &lower_text,
                            &lower_title,
                            &compact_text,
                            &compact_title,
                        )
                    })
                    .count();
                let title_matches = terms
                    .long_raw_lower
                    .iter()
                    .filter(|t| lower_title.contains(t.as_str()) || compact_title.contains(t.as_str()))
                    .count()
                    + terms
                        .short_lower
                        .iter()
                        .filter(|t| short_term_matches_title(t.as_str(), &lower_title, &compact_title))
                        .count();
                let exact_phrase =
                    lower_text.contains(&lower_query) || lower_title.contains(&lower_query);
                let compact_phrase = !terms.compact_query.is_empty()
                    && terms.compact_query.chars().count() >= 2
                    && (compact_text.contains(&terms.compact_query)
                        || compact_title.contains(&terms.compact_query));

                candidates
                    .entry(chunk_id)
                    .and_modify(|e| {
                        e.has_fts = true;
                        if bm25_score < e.bm25 {
                            e.bm25 = bm25_score;
                        }
                        e.long_matches = e.long_matches.max(long_matches);
                        e.short_matches = e.short_matches.max(short_matches);
                        e.title_matches = e.title_matches.max(title_matches);
                        e.exact_phrase |= exact_phrase;
                        e.compact_phrase |= compact_phrase;
                    })
                    .or_insert(LexicalCandidate {
                        has_fts: true,
                        bm25: bm25_score,
                        long_matches,
                        short_matches,
                        title_matches,
                        exact_phrase,
                        compact_phrase,
                        ord,
                    });
            }
        }
    }

    let needs_cjk_spaced_recall = terms
        .long_raw_lower
        .iter()
        .any(|t| t.chars().any(is_cjk_char));

    if !terms.short_terms.is_empty() || needs_cjk_spaced_recall {
        let indices = load_material_lexical_indices(conn, eligible_ids)?;
        for mat_idx in indices {
            let mut matched_chunk_indices: HashSet<usize> = HashSet::new();

            for term_lower in &terms.short_lower {
                if is_ascii_alnum_word(term_lower) {
                    if let Some(list) = mat_idx.ascii_words.get(term_lower.as_str()) {
                        matched_chunk_indices.extend(list.iter().copied());
                    }
                } else if term_lower.chars().any(is_cjk_char) {
                    let cjk_chars: Vec<char> = term_lower.chars().filter(|c| is_cjk_char(*c)).collect();
                    if cjk_chars.len() >= 2 {
                        if let Some(list) = mat_idx.cjk_bigrams.get(&[cjk_chars[0], cjk_chars[1]]) {
                            matched_chunk_indices.extend(list.iter().copied());
                        }
                    } else if let Some(&c0) = cjk_chars.first()
                        && let Some(list) = mat_idx.cjk_unigrams.get(&c0)
                    {
                        matched_chunk_indices.extend(list.iter().copied());
                    }
                } else {
                    for (ci, chk) in mat_idx.chunks.iter().enumerate() {
                        if chk.lower_text.contains(term_lower.as_str())
                            || chk.lower_title.contains(term_lower.as_str())
                        {
                            matched_chunk_indices.insert(ci);
                        }
                    }
                }
            }

            if needs_cjk_spaced_recall {
                for term_lower in &terms.long_raw_lower {
                    let cjk_chars: Vec<char> = term_lower.chars().filter(|c| is_cjk_char(*c)).collect();
                    if cjk_chars.len() >= 2
                        && let Some(list) = mat_idx.cjk_bigrams.get(&[cjk_chars[0], cjk_chars[1]])
                    {
                        matched_chunk_indices.extend(list.iter().copied());
                    }
                }
            }

            for ci in matched_chunk_indices {
                let chk = &mat_idx.chunks[ci];
                let long_matches = terms
                    .long_raw_lower
                    .iter()
                    .filter(|t| {
                        chk.lower_text.contains(t.as_str())
                            || chk.lower_title.contains(t.as_str())
                            || chk.compact_text.contains(t.as_str())
                            || chk.compact_title.contains(t.as_str())
                    })
                    .count();
                let short_matches = terms
                    .short_lower
                    .iter()
                    .filter(|t| {
                        if is_ascii_alnum_word(t) {
                            chk.ascii_word_set.contains(t.as_str())
                        } else {
                            short_term_matches_strings(
                                t.as_str(),
                                &chk.lower_text,
                                &chk.lower_title,
                                &chk.compact_text,
                                &chk.compact_title,
                            )
                        }
                    })
                    .count();

                if long_matches == 0 && short_matches == 0 {
                    continue;
                }

                let title_matches = terms
                    .long_raw_lower
                    .iter()
                    .filter(|t| {
                        chk.lower_title.contains(t.as_str()) || chk.compact_title.contains(t.as_str())
                    })
                    .count()
                    + terms
                        .short_lower
                        .iter()
                        .filter(|t| {
                            short_term_matches_title(
                                t.as_str(),
                                &chk.lower_title,
                                &chk.compact_title,
                            )
                        })
                        .count();
                let exact_phrase = chk.lower_text.contains(&lower_query)
                    || chk.lower_title.contains(&lower_query);
                let compact_phrase = !terms.compact_query.is_empty()
                    && terms.compact_query.chars().count() >= 2
                    && (chk.compact_text.contains(&terms.compact_query)
                        || chk.compact_title.contains(&terms.compact_query));

                candidates
                    .entry(chk.chunk_id.clone())
                    .and_modify(|e| {
                        e.long_matches = e.long_matches.max(long_matches);
                        e.short_matches = e.short_matches.max(short_matches);
                        e.title_matches = e.title_matches.max(title_matches);
                        e.exact_phrase |= exact_phrase;
                        e.compact_phrase |= compact_phrase;
                    })
                    .or_insert(LexicalCandidate {
                        has_fts: false,
                        bm25: 0.0,
                        long_matches,
                        short_matches,
                        title_matches,
                        exact_phrase,
                        compact_phrase,
                        ord: chk.ord,
                    });
            }
        }
    }

    let mut ranked: Vec<(String, LexicalCandidate)> = candidates.into_iter().collect();
    ranked.sort_by(|a, b| {
        let a_hits = a.1.long_matches + a.1.short_matches;
        let b_hits = b.1.long_matches + b.1.short_matches;
        b.1.exact_phrase
            .cmp(&a.1.exact_phrase)
            .then_with(|| b.1.compact_phrase.cmp(&a.1.compact_phrase))
            .then_with(|| b_hits.cmp(&a_hits))
            .then_with(|| b.1.title_matches.cmp(&a.1.title_matches))
            .then_with(|| b.1.has_fts.cmp(&a.1.has_fts))
            .then_with(|| a.1.bm25.total_cmp(&b.1.bm25))
            .then_with(|| a.1.ord.cmp(&b.1.ord))
            .then_with(|| a.0.cmp(&b.0))
    });
    ranked.truncate(candidate_k);
    Ok(ranked
        .into_iter()
        .map(|(id, c)| {
            let coverage = ((c.long_matches + c.short_matches) as f64 / total_query_terms as f64)
                .clamp(0.0, 1.0);
            LexicalHit {
                chunk_id: id,
                exact_phrase: c.exact_phrase,
                compact_phrase: c.compact_phrase,
                title_matches: c.title_matches,
                term_coverage: coverage,
            }
        })
        .collect())
}

#[cfg(test)]
fn lexical_search(
    conn: &Connection,
    query: &str,
    eligible_ids: &[String],
    candidate_k: usize,
) -> AppResult<Vec<String>> {
    Ok(lexical_search_scored(conn, query, eligible_ids, candidate_k)?
        .into_iter()
        .map(|h| h.chunk_id)
        .collect())
}

fn has_any_chunk_vectors(conn: &Connection, eligible_ids: &[String]) -> AppResult<bool> {
    if eligible_ids.is_empty() {
        return Ok(false);
    }
    for batch in eligible_ids.chunks(MATERIAL_BATCH_SIZE) {
        let placeholders = build_placeholders(batch.len());
        let sql = format!(
            "SELECT EXISTS(SELECT 1 FROM chunk_vec WHERE material_id IN ({placeholders}))"
        );
        let bind: Vec<SqlValue> = batch.iter().cloned().map(SqlValue::Text).collect();
        let exists: i64 = conn.query_row(&sql, params_from_iter(bind), |r| r.get(0))?;
        if exists != 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

fn vector_search_scored(
    conn: &Connection,
    query_emb: &[f32],
    eligible_ids: &[String],
    candidate_k: usize,
) -> AppResult<Vec<(String, f64)>> {
    if eligible_ids.is_empty() || candidate_k == 0 {
        return Ok(Vec::new());
    }
    let emb_bytes = f32_slice_to_le_bytes(query_emb);
    let mut best_by_chunk: HashMap<String, f64> = HashMap::new();

    for batch in eligible_ids.chunks(MATERIAL_BATCH_SIZE) {
        let placeholders = build_placeholders(batch.len());
        let sql = format!(
            "SELECT chunk_id, distance
             FROM chunk_vec
             WHERE embedding MATCH ?
               AND k = ?
               AND material_id IN ({placeholders})
             ORDER BY distance ASC"
        );
        let mut bind: Vec<SqlValue> = Vec::with_capacity(batch.len() + 2);
        bind.push(SqlValue::Blob(emb_bytes.clone()));
        bind.push(SqlValue::Integer(candidate_k as i64));
        for mid in batch {
            bind.push(SqlValue::Text(mid.clone()));
        }

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))
        })?;
        for r in rows {
            let (chunk_id, dist) = r?;
            best_by_chunk
                .entry(chunk_id)
                .and_modify(|cur| {
                    if dist.total_cmp(cur).is_lt() {
                        *cur = dist;
                    }
                })
                .or_insert(dist);
        }
    }

    let mut merged: Vec<(String, f64)> = best_by_chunk.into_iter().collect();
    merged.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    merged.truncate(candidate_k);
    Ok(merged)
}

#[cfg(test)]
fn vector_search(
    conn: &Connection,
    query_emb: &[f32],
    eligible_ids: &[String],
    candidate_k: usize,
) -> AppResult<Vec<String>> {
    Ok(vector_search_scored(conn, query_emb, eligible_ids, candidate_k)?
        .into_iter()
        .map(|(id, _)| id)
        .collect())
}

fn build_snippet(text: &str, query: &str, max_chars: usize) -> String {
    let cleaned = clean_snippet_text(text);
    let trimmed = cleaned.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }

    let lower_text = trimmed.to_lowercase();
    let mut match_byte = lower_text.find(&query.trim().to_lowercase());
    if match_byte.is_none() {
        for raw in query.split_whitespace() {
            for tok in expand_query_tokens(raw) {
                let lower_term = tok.to_lowercase();
                if lower_term.chars().count() >= 2 {
                    if is_ascii_alnum_word(&lower_term) {
                        if let Some(pos) = find_ascii_word_byte(&lower_text, &lower_term) {
                            match_byte = Some(pos);
                            break;
                        }
                    } else if let Some(pos) = lower_text.find(&lower_term) {
                        match_byte = Some(pos);
                        break;
                    } else if lower_term.chars().any(is_cjk_char)
                        && let Some(pos) = find_spaced_cjk_byte(trimmed, &lower_term)
                    {
                        match_byte = Some(pos);
                        break;
                    }
                }
            }
            if match_byte.is_some() {
                break;
            }
        }
    }

    let chars: Vec<(usize, char)> = trimmed.char_indices().collect();
    let total_chars = chars.len();
    let center_char = match_byte
        .and_then(|b| chars.iter().position(|(idx, _)| *idx >= b))
        .unwrap_or(0);

    let half = max_chars / 2;
    let start_char = center_char.saturating_sub(half);
    let end_char = (start_char + max_chars).min(total_chars);
    let adjusted_start = end_char.saturating_sub(max_chars);

    let start_byte = chars[adjusted_start].0;
    let end_byte = if end_char < total_chars {
        chars[end_char].0
    } else {
        trimmed.len()
    };

    let mut out = String::new();
    if adjusted_start > 0 {
        out.push('…');
    }
    out.push_str(trimmed[start_byte..end_byte].trim());
    if end_char < total_chars {
        out.push('…');
    }
    out
}

pub async fn rag_search(
    state: &Arc<AppState>,
    query: String,
    course_id: Option<String>,
    material_id: Option<String>,
    plan_id: Option<String>,
    limit: Option<u32>,
) -> AppResult<Vec<SearchHit>> {
    rag_search_materials(state, query, course_id, material_id, plan_id, None, limit).await
}

pub async fn rag_search_materials(
    state: &Arc<AppState>,
    query: String,
    course_id: Option<String>,
    material_id: Option<String>,
    plan_id: Option<String>,
    material_ids: Option<Vec<String>>,
    limit: Option<u32>,
) -> AppResult<Vec<SearchHit>> {
    let sanitized = sanitize_search_query(&query);
    if sanitized.is_empty() {
        return Ok(Vec::new());
    }
    let trimmed = if sanitized.len() > MAX_SANITIZED_QUERY_BYTES {
        let mut cut = MAX_SANITIZED_QUERY_BYTES;
        while !sanitized.is_char_boundary(cut) {
            cut -= 1;
        }
        sanitized[..cut].to_string()
    } else {
        sanitized
    };

    let limit = limit.unwrap_or(10).clamp(1, 100) as usize;
    let candidate_k = (limit * 4).max(40);
    let sidecar_ptr = Arc::as_ptr(&state.sidecar) as *const () as usize;
    let embed_epoch = state.sidecar.embed_cache_epoch();

    let (eligible_ids, fts_ranked, has_vecs, hybrid_cache_key) = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let eligible_ids = resolve_eligible_material_ids(
            &conn,
            course_id.as_deref(),
            material_id.as_deref(),
            plan_id.as_deref(),
            material_ids.as_deref(),
        )?;
        if eligible_ids.is_empty() {
            return Ok(Vec::new());
        }
        let has_vecs = has_any_chunk_vectors(&conn, &eligible_ids)?;
        let hybrid_key = if trimmed.len() <= MAX_CACHED_QUERY_BYTES {
            let db_path = db_main_file_path(&conn);
            let scope_db_id = if !db_path.is_empty() {
                db_path
            } else {
                format!("mem:{:p}", Arc::as_ptr(state))
            };
            let fp_hash = compute_scope_fingerprints_hash(&conn, &eligible_ids, has_vecs)?;
            let key = (
                scope_db_id,
                sidecar_ptr,
                embed_epoch,
                fp_hash,
                trimmed.clone(),
                limit,
            );
            if let Ok(mut hcache) = hybrid_search_cache().lock()
                && let Some(cached_hits) = hcache.get(&key)
            {
                return Ok(cached_hits);
            }
            Some(key)
        } else {
            None
        };
        let fts_ranked = lexical_search_scored(&conn, &trimmed, &eligible_ids, candidate_k)?;
        (eligible_ids, fts_ranked, has_vecs, hybrid_key)
    };

    let vec_ranked = if has_vecs {
        let cache_key = if trimmed.len() <= MAX_CACHED_QUERY_BYTES {
            Some((
                state.data_dir.clone(),
                Arc::as_ptr(&state.sidecar) as *const () as usize,
                state.sidecar.embed_cache_epoch(),
                EMBEDDING_DIM,
                trimmed.clone(),
            ))
        } else {
            None
        };

        let cached_emb = cache_key.as_ref().and_then(|key| {
            query_embed_cache()
                .lock()
                .ok()
                .and_then(|mut cache| cache.get(key))
        });

        let query_emb = if let Some(emb) = cached_emb {
            emb
        } else {
            let resp = state
                .sidecar
                .embed(EmbedParams {
                    texts: vec![trimmed.clone()],
                    batch_size: Some(1),
                })
                .await?;

            let emb = resp
                .embeddings
                .into_iter()
                .next()
                .filter(|v| v.len() == EMBEDDING_DIM)
                .ok_or_else(|| {
                    AppError::embed_failed(format!(
                        "Expected 1 embedding of dimension {EMBEDDING_DIM} for search query"
                    ))
                })?;

            if let Some(key) = cache_key
                && let Ok(mut cache) = query_embed_cache().lock()
            {
                cache.insert(key, emb.clone());
            }
            emb
        };

        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        vector_search_scored(&conn, &query_emb, &eligible_ids, candidate_k)?
    } else {
        Vec::new()
    };

    let mut rrf_scores: HashMap<String, f64> = HashMap::new();
    let mut lexical_ids: HashSet<String> = HashSet::new();
    let has_strong_lexical = fts_ranked
        .iter()
        .any(|h| h.exact_phrase || h.compact_phrase || h.title_matches > 0 || h.term_coverage >= 0.5);
    let is_multi_word = trimmed.split_whitespace().count() >= 2
        || partition_query_terms(&trimmed).total_terms() >= 2;
    let has_exact_phrase = fts_ranked
        .iter()
        .any(|h| h.exact_phrase || h.compact_phrase);
    let vec_rank_cap = if has_strong_lexical && (!is_multi_word || has_exact_phrase) {
        5
    } else {
        limit.max(12).min(candidate_k)
    };

    for (rank, hit) in fts_ranked.iter().enumerate() {
        lexical_ids.insert(hit.chunk_id.clone());
        let mut lex_weight = 1.25_f64;
        if hit.exact_phrase {
            lex_weight += 0.55;
        } else if hit.compact_phrase {
            lex_weight += 0.40;
        }
        if hit.title_matches > 0 {
            lex_weight += 0.25;
        }
        lex_weight += 0.30 * hit.term_coverage;
        *rrf_scores.entry(hit.chunk_id.clone()).or_default() +=
            lex_weight / (RRF_K + (rank + 1) as f64);
    }

    let best_vec_dist = vec_ranked.first().map(|(_, d)| *d).unwrap_or(0.0);
    // When strong lexical hits exist, prune weak vector-only tail noise so page-sorted results
    // don't surface unrelated early pages.
    let vec_tail_cutoff = (best_vec_dist + 0.22).max(best_vec_dist * 1.25);

    for (rank, (chunk_id, dist)) in vec_ranked.into_iter().enumerate() {
        let in_lexical = lexical_ids.contains(&chunk_id);
        if has_strong_lexical && !in_lexical && (dist > vec_tail_cutoff || rank >= vec_rank_cap) {
            continue;
        }
        let dist_bonus = if best_vec_dist > 0.0 {
            (best_vec_dist / dist.max(best_vec_dist)).clamp(0.5, 1.0)
        } else {
            1.0
        };
        *rrf_scores.entry(chunk_id).or_default() +=
            (0.95 * dist_bonus) / (RRF_K + (rank + 1) as f64);
    }

    if rrf_scores.is_empty() {
        if let Some(key) = hybrid_cache_key
            && let Ok(mut hcache) = hybrid_search_cache().lock()
        {
            hcache.insert(key, Vec::new());
        }
        return Ok(Vec::new());
    }

    let mut ranked: Vec<(String, f64)> = rrf_scores.into_iter().collect();
    ranked.sort_by(|a, b| {
        b.1.total_cmp(&a.1)
            .then_with(|| a.0.cmp(&b.0))
    });
    // Prune weak tail results far below top score when strong lexical matches exist.
    if has_strong_lexical && ranked.len() > 3 {
        let top_score = ranked[0].1;
        let min_keep = top_score * 0.32;
        ranked.retain(|(id, sc)| *sc >= min_keep || lexical_ids.contains(id));
    }
    ranked.truncate(limit);

    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    let mut hits = Vec::with_capacity(ranked.len());

    let mut stmt = conn.prepare(
        "SELECT c.id, c.material_id, m.title, m.course_id, c.section_id, s.title,
                c.page_start, c.page_end, c.bbox_json, c.text
         FROM chunk c
         JOIN section s ON s.id = c.section_id
         JOIN material m ON m.id = c.material_id
         WHERE c.id = ?1 AND m.deleted_at IS NULL",
    )?;

    for (chunk_id, score) in ranked {
        if let Ok(hit) = stmt.query_row([&chunk_id], |r| {
            let text: String = r.get(9)?;
            Ok(SearchHit {
                chunk_id: r.get(0)?,
                material_id: r.get(1)?,
                material_title: r.get(2)?,
                course_id: r.get(3)?,
                section_id: r.get(4)?,
                section_title: r.get(5)?,
                page_start: r.get(6)?,
                page_end: r.get(7)?,
                bbox_json: r.get(8)?,
                snippet: build_snippet(&text, &trimmed, 200),
                score,
            })
        }) {
            hits.push(hit);
        }
    }

    if let Some(key) = hybrid_cache_key
        && let Ok(mut hcache) = hybrid_search_cache().lock()
    {
        hcache.insert(key, hits.clone());
    }

    Ok(hits)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use futures_util::future::BoxFuture;
    use tempfile::tempdir;
    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::db::{now_millis, open_memory};
    use crate::llm::gateway::LlmGateway;
    use crate::materials::{StudyPlanInput, course_create, plan_upsert};
    use crate::secrets::MemoryStore;
    use crate::sidecar::{
        DocTree, EmbedResponse, OcrParams, OcrResponse, ParseParams, SidecarClient, SidecarInfo,
        SidecarProgress,
    };

    struct SearchTestSidecar;

    fn mock_vec_for_text(text: &str) -> Vec<f32> {
        let mut v = vec![0.0_f32; EMBEDDING_DIM];
        if text.contains("eigen") || text.contains("特征值") || text.contains("矩阵") {
            v[0] = 0.95;
            v[1] = 0.05;
        } else if text.contains("bayes") || text.contains("概率") {
            v[2] = 0.95;
            v[3] = 0.05;
        } else {
            v[4] = 1.0;
        }
        v
    }

    impl SidecarClient for SearchTestSidecar {
        fn ping(&self) -> BoxFuture<'_, AppResult<SidecarInfo>> {
            Box::pin(async {
                Ok(SidecarInfo {
                    version: "0.1.0".into(),
                    python: "3.12.0".into(),
                    ..Default::default()
                })
            })
        }

        fn parse(
            &self,
            _params: ParseParams,
            _progress_tx: Option<tokio::sync::mpsc::UnboundedSender<SidecarProgress>>,
        ) -> BoxFuture<'_, AppResult<DocTree>> {
            unreachable!()
        }

        fn ocr(&self, _params: OcrParams) -> BoxFuture<'_, AppResult<OcrResponse>> {
            unreachable!()
        }

        fn embed(&self, params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>> {
            Box::pin(async move {
                let embeddings = params.texts.iter().map(|t| mock_vec_for_text(t)).collect();
                Ok(EmbedResponse {
                    embeddings,
                    dim: EMBEDDING_DIM,
                })
            })
        }

        fn export_anki(
            &self,
            _params: crate::sidecar::ExportAnkiParams,
        ) -> BoxFuture<'_, AppResult<crate::sidecar::ExportAnkiResponse>> {
            Box::pin(async { unreachable!() })
        }
    }

    #[tokio::test]
    async fn hybrid_rrf_search_supports_trigram_short_queries_punctuation_and_scoping() {
        let dir = tempdir().unwrap();
        let mut conn = open_memory().unwrap();
        let now = now_millis();

        let c1 = course_create(&conn, "Linear Algebra", None).unwrap();
        let c2 = course_create(&conn, "Probability", None).unwrap();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m1', ?1, 'pdf', 'LA Book', '/tmp/la.pdf', 's1', 20, 'ready', ?2, ?2)",
            rusqlite::params![c1.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m2', ?1, 'pdf', 'Prob Book', '/tmp/pr.pdf', 's2', 15, 'ready', ?2, ?2)",
            rusqlite::params![c2.id, now],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('sec1', 'm1', NULL, 0, 1, 'Ch3 Eigenvalues', 10, 15)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('sec2', 'm2', NULL, 0, 1, 'Ch1 Bayes', 1, 5)",
            [],
        )
        .unwrap();

        let ch1_text = "矩阵的特征值分解和 bge-m3 向量检索说明";
        let ch2_text = "Conditional probability and Bayes theorem";
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
             VALUES ('ch1', 'sec1', 'm1', 0, ?1, 12, 12, '[{\"page\":12,\"bbox\":[1,2,3,4]}]', 18)",
            [ch1_text],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
             VALUES ('ch2', 'sec2', 'm2', 0, ?1, 3, 4, NULL, 10)",
            [ch2_text],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO chunk_vec (chunk_id, material_id, embedding) VALUES ('ch1', 'm1', ?1)",
            [f32_slice_to_le_bytes(&mock_vec_for_text(ch1_text))],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk_vec (chunk_id, material_id, embedding) VALUES ('ch2', 'm2', ?1)",
            [f32_slice_to_le_bytes(&mock_vec_for_text(ch2_text))],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Prob Only Plan".to_string(),
                goal: None,
                deadline: None,
                course_id: None,
                material_ids: vec!["m2".to_string()],
            },
        )
        .unwrap();

        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
            tasks: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
            sidecar: Arc::new(SearchTestSidecar),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        });

        // 3+ char query hits both FTS5 trigram + vec0 -> page 12 citation
        let hits = rag_search(&state, "特征值".to_string(), None, None, None, Some(5))
            .await
            .unwrap();
        assert!(!hits.is_empty());
        assert_eq!(hits[0].chunk_id, "ch1");
        assert_eq!(hits[0].page_start, 12);
        assert_eq!(hits[0].material_title, "LA Book");
        assert_eq!(hits[0].section_title, "Ch3 Eigenvalues");
        assert!(hits[0].score > 0.02);

        // <3 char query ("矩阵") uses LIKE fallback + vec0
        let short_hits = rag_search(&state, "矩阵".to_string(), None, None, None, Some(5))
            .await
            .unwrap();
        assert_eq!(short_hits[0].chunk_id, "ch1");

        // Punctuation query ("bge-m3") must not error on FTS5 syntax
        let punct_hits = rag_search(&state, "bge-m3".to_string(), None, None, None, Some(5))
            .await
            .unwrap();
        assert!(punct_hits.iter().any(|h| h.chunk_id == "ch1"));

        // Scoped by plan_id -> only m2 returned
        let plan_hits = rag_search(
            &state,
            "特征值".to_string(),
            None,
            None,
            Some(plan.id),
            Some(5),
        )
        .await
        .unwrap();
        assert!(plan_hits.iter().all(|h| h.material_id == "m2"));

        // Scoped by course_id -> only c1 returned
        let course_hits = rag_search(
            &state,
            "bayes".to_string(),
            Some(c1.id),
            None,
            None,
            Some(5),
        )
        .await
        .unwrap();
        assert!(course_hits.iter().all(|h| h.material_id == "m1"));
    }

    #[tokio::test]
    async fn vector_search_batches_over_200_eligible_materials_without_noise_starvation() {
        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let now = now_millis();

        let target_course = course_create(&conn, "Target Large Course", None).unwrap();
        let noise_course = course_create(&conn, "Noise Course", None).unwrap();

        let mut target_vec = vec![0.0_f32; EMBEDDING_DIM];
        target_vec[0] = 0.8;
        target_vec[1] = 0.6;
        let target_bytes = f32_slice_to_le_bytes(&target_vec);

        let noise_vec = mock_vec_for_text("矩阵");
        let noise_bytes = f32_slice_to_le_bytes(&noise_vec);

        let mut eligible_ids = Vec::with_capacity(205);
        for idx in 0..205 {
            let mid = format!("t-mat-{idx:03}");
            let sid = format!("t-sec-{idx:03}");
            let cid = format!("t-chk-{idx:03}");
            conn.execute(
                "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
                 VALUES (?1, ?2, 'pdf', 'Target', '/tmp/t.pdf', ?3, 1, 'ready', ?4, ?4)",
                rusqlite::params![mid, target_course.id, format!("t-sha-{idx}"), now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
                 VALUES (?1, ?2, NULL, 0, 1, 'Sec', 1, 1)",
                rusqlite::params![sid, mid],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
                 VALUES (?1, ?2, ?3, 0, 'unrelated lexical content', 1, 1, NULL, 5)",
                rusqlite::params![cid, sid, mid],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO chunk_vec (chunk_id, material_id, embedding) VALUES (?1, ?2, ?3)",
                rusqlite::params![cid, mid, target_bytes],
            )
            .unwrap();
            eligible_ids.push(mid);
        }

        for idx in 0..600 {
            let mid = format!("n-mat-{idx:03}");
            let sid = format!("n-sec-{idx:03}");
            let cid = format!("n-chk-{idx:03}");
            conn.execute(
                "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
                 VALUES (?1, ?2, 'pdf', 'Noise', '/tmp/n.pdf', ?3, 1, 'ready', ?4, ?4)",
                rusqlite::params![mid, noise_course.id, format!("n-sha-{idx}"), now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
                 VALUES (?1, ?2, NULL, 0, 1, 'Sec', 1, 1)",
                rusqlite::params![sid, mid],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
                 VALUES (?1, ?2, ?3, 0, 'noise lexical content', 1, 1, NULL, 5)",
                rusqlite::params![cid, sid, mid],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO chunk_vec (chunk_id, material_id, embedding) VALUES (?1, ?2, ?3)",
                rusqlite::params![cid, mid, noise_bytes],
            )
            .unwrap();
        }

        assert!(vector_search(&conn, &noise_vec, &eligible_ids, 0).unwrap().is_empty());

        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
            tasks: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
            sidecar: Arc::new(SearchTestSidecar),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        });

        let hits = rag_search(
            &state,
            "矩阵".to_string(),
            Some(target_course.id.clone()),
            None,
            None,
            Some(10),
        )
        .await
        .unwrap();
        assert_eq!(hits.len(), 10);
        assert!(hits.iter().all(|h| h.course_id == target_course.id));
    }

    #[tokio::test]
    async fn lexical_search_handles_mixed_and_multi_short_terms_and_ranks_multi_match_higher() {
        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let now = now_millis();

        let course = course_create(&conn, "AI & Math", None).unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m1', ?1, 'pdf', 'Notes', '/tmp/notes.pdf', 'sha-lex', 4, 'ready', ?2, ?2)",
            rusqlite::params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('sec1', 'm1', NULL, 0, 1, 'Overview', 1, 4)",
            [],
        )
        .unwrap();

        let chunks = [
            ("c_both", 0, "AI 与 矩阵 分解基础"),
            ("c_ai_only", 1, "Pure AI fundamentals"),
            ("c_eig_ai", 2, "特征值和 AI 联合应用"),
            ("c_eig_only", 3, "矩阵的特征值分解"),
        ];
        for (cid, ord, text) in chunks {
            conn.execute(
                "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
                 VALUES (?1, 'sec1', 'm1', ?2, ?3, 1, 1, NULL, 8)",
                rusqlite::params![cid, ord, text],
            )
            .unwrap();
        }

        let eligible = vec!["m1".to_string()];
        assert!(lexical_search(&conn, "   \t ", &eligible, 10).unwrap().is_empty());
        assert!(lexical_search(&conn, "", &eligible, 10).unwrap().is_empty());

        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
            tasks: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
            sidecar: Arc::new(SearchTestSidecar),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        });

        let hits_two_short = rag_search(&state, "AI 矩阵".to_string(), None, None, None, Some(10))
            .await
            .unwrap();
        assert!(!hits_two_short.is_empty());
        assert_eq!(hits_two_short[0].chunk_id, "c_both");
        assert!(hits_two_short.iter().any(|h| h.chunk_id == "c_ai_only"));

        let hits_mixed = rag_search(&state, "AI 特征值".to_string(), None, None, None, Some(10))
            .await
            .unwrap();
        assert!(!hits_mixed.is_empty());
        assert_eq!(hits_mixed[0].chunk_id, "c_eig_ai");
        assert!(hits_mixed.iter().any(|h| h.chunk_id == "c_eig_only"));
        assert!(hits_mixed.iter().any(|h| h.chunk_id == "c_ai_only"));
    }

    #[tokio::test]
    async fn lexical_search_does_not_drop_multi_term_hit_behind_single_term_noise() {
        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let now = now_millis();

        let course = course_create(&conn, "Noise Test", None).unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m1', ?1, 'pdf', 'Notes', '/tmp/notes.pdf', 'sha-noise', 10, 'ready', ?2, ?2)",
            rusqlite::params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('sec1', 'm1', NULL, 0, 1, 'Section', 1, 10)",
            [],
        )
        .unwrap();

        for i in 0..45 {
            conn.execute(
                "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
                 VALUES (?1, 'sec1', 'm1', ?2, 'algorithm only', 1, 1, NULL, 2)",
                rusqlite::params![format!("noise_alg_{i}"), i],
            )
            .unwrap();
        }
        for i in 0..45 {
            conn.execute(
                "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
                 VALUES (?1, 'sec1', 'm1', ?2, 'ai only', 2, 2, NULL, 2)",
                rusqlite::params![format!("noise_ai_{i}"), 45 + i],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
             VALUES ('target_both', 'sec1', 'm1', 90, 'This longer lecture covers algorithm and ai together in depth.', 3, 3, NULL, 12)",
            [],
        )
        .unwrap();

        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
            tasks: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
            sidecar: Arc::new(SearchTestSidecar),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        });

        let hits = rag_search(&state, "algorithm ai".to_string(), None, None, None, Some(10))
            .await
            .unwrap();
        assert!(!hits.is_empty());
        assert_eq!(
            hits[0].chunk_id, "target_both",
            "expected multi-term target_both to rank #1, got {:?}",
            hits.iter().map(|h| &h.chunk_id).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn lexical_search_handles_punctuation_nul_huge_queries_and_unicode_case_folding() {
        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let now = now_millis();

        let course = course_create(&conn, "Adversarial Search", None).unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m1', ?1, 'pdf', 'Adv', '/tmp/adv.pdf', 'sha-adv', 2, 'ready', ?2, ?2)",
            rusqlite::params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('sec1', 'm1', NULL, 0, 1, 'Sec', 1, 2)",
            [],
        )
        .unwrap();

        let rows = [
            ("c_eig", 0, "Eigenvalue decomposition of symmetric matrices"),
            ("c_ab", 1, "a and b together in one chunk"),
            ("c_uber", 2, "über das Wesen der Mathematik"),
            ("c_uber_upper", 3, "ÜBER DIE GRUNDLAGEN"),
        ];
        for (cid, ord, text) in rows {
            conn.execute(
                "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
                 VALUES (?1, 'sec1', 'm1', ?2, ?3, 1, 1, NULL, 8)",
                rusqlite::params![cid, ord, text],
            )
            .unwrap();
        }

        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
            tasks: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
            sidecar: Arc::new(SearchTestSidecar),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        });

        let hits_comma = rag_search(&state, "eigenvalue,".to_string(), None, None, None, Some(5))
            .await
            .unwrap();
        assert_eq!(hits_comma[0].chunk_id, "c_eig");

        let hits_parens = rag_search(&state, "(eigenvalue)".to_string(), None, None, None, Some(5))
            .await
            .unwrap();
        assert_eq!(hits_parens[0].chunk_id, "c_eig");

        let hits_nul = rag_search(&state, "a\0b".to_string(), None, None, None, Some(5))
            .await
            .unwrap();
        assert!(hits_nul.iter().any(|h| h.chunk_id == "c_ab"));

        let huge_query = format!("a {}", "longword ".repeat(7000));
        assert!(huge_query.len() > 55_000);
        let hits_huge = rag_search(&state, huge_query, None, None, None, Some(5))
            .await
            .unwrap();
        assert!(!hits_huge.is_empty());

        let hits_unicode_upper = rag_search(&state, "ÜBER".to_string(), None, None, None, Some(5))
            .await
            .unwrap();
        assert!(hits_unicode_upper.iter().any(|h| h.chunk_id == "c_uber"));
        assert!(hits_unicode_upper.iter().any(|h| h.chunk_id == "c_uber_upper"));

        let hits_unicode_lower = rag_search(&state, "über".to_string(), None, None, None, Some(5))
            .await
            .unwrap();
        assert!(hits_unicode_lower.iter().any(|h| h.chunk_id == "c_uber"));
        assert!(hits_unicode_lower.iter().any(|h| h.chunk_id == "c_uber_upper"));
    }

    #[tokio::test]
    async fn cjk_continuous_and_mixed_script_queries_match_spaced_pdf_text_and_section_titles() {
        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let now = now_millis();

        let course = course_create(&conn, "DSP", None).unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m_fft', ?1, 'pdf', 'FFT', '/tmp/fft.pdf', 'sha-fft', 69, 'ready', ?2, ?2)",
            rusqlite::params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('sec_dit', 'm_fft', NULL, 0, 1, '基2时间抽选FFT算法', 10, 27)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('sec_other', 'm_fft', NULL, 1, 1, '离散时间信号基础', 1, 5)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
             VALUES ('c_dit', 'sec_dit', 'm_fft', 0, 'FFT ：基 2 时间抽选法（ DIT-FFT ）利用蝶形运算把复数乘法降到 N/2 log2 N', 15, 16, NULL, 30)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
             VALUES ('c_other', 'sec_other', 'm_fft', 1, '第 1 页目录简介：信号取样与重建', 1, 1, NULL, 12)",
            [],
        )
        .unwrap();

        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
            tasks: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
            sidecar: Arc::new(SearchTestSidecar),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        });

        let hits = rag_search(&state, "基2时间抽选法".to_string(), None, None, None, Some(5))
            .await
            .unwrap();
        assert!(!hits.is_empty());
        assert_eq!(hits[0].chunk_id, "c_dit");

        let hits2 = rag_search(&state, "蝶形运算复数乘法".to_string(), None, None, None, Some(5))
            .await
            .unwrap();
        assert!(!hits2.is_empty());
        assert_eq!(hits2[0].chunk_id, "c_dit");
    }

    #[tokio::test]
    async fn query_embed_lru_cache_hits_and_invalidates_on_epoch_bump() {
        use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

        struct CountingSidecar {
            embed_calls: AtomicUsize,
            epoch: AtomicU64,
        }

        impl SidecarClient for CountingSidecar {
            fn ping(&self) -> BoxFuture<'_, AppResult<SidecarInfo>> {
                Box::pin(async {
                    Ok(SidecarInfo {
                        version: "0.1.0".into(),
                        python: "3.12.0".into(),
                        ..Default::default()
                    })
                })
            }
            fn parse(
                &self,
                _params: ParseParams,
                _progress_tx: Option<tokio::sync::mpsc::UnboundedSender<SidecarProgress>>,
            ) -> BoxFuture<'_, AppResult<DocTree>> {
                unreachable!()
            }
            fn ocr(&self, _params: OcrParams) -> BoxFuture<'_, AppResult<OcrResponse>> {
                unreachable!()
            }
            fn embed(&self, params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>> {
                self.embed_calls.fetch_add(1, Ordering::SeqCst);
                Box::pin(async move {
                    Ok(EmbedResponse {
                        embeddings: params.texts.iter().map(|t| mock_vec_for_text(t)).collect(),
                        dim: EMBEDDING_DIM,
                    })
                })
            }
            fn export_anki(
                &self,
                _params: crate::sidecar::ExportAnkiParams,
            ) -> BoxFuture<'_, AppResult<crate::sidecar::ExportAnkiResponse>> {
                unreachable!()
            }
            fn embed_cache_epoch(&self) -> u64 {
                self.epoch.load(Ordering::SeqCst)
            }
        }

        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let now = now_millis();
        let course = course_create(&conn, "Embed Cache", None).unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m_ec', ?1, 'pdf', 'Notes', '/tmp/ec.pdf', 'sha-ec', 1, 'ready', ?2, ?2)",
            rusqlite::params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('sec_ec', 'm_ec', NULL, 0, 1, 'Sec', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
             VALUES ('chk_ec', 'sec_ec', 'm_ec', 0, 'eigenvalue theorem', 1, 1, NULL, 4)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk_vec (chunk_id, material_id, embedding) VALUES ('chk_ec', 'm_ec', ?1)",
            [f32_slice_to_le_bytes(&mock_vec_for_text("eigenvalue"))],
        )
        .unwrap();

        let sidecar = Arc::new(CountingSidecar {
            embed_calls: AtomicUsize::new(0),
            epoch: AtomicU64::new(1),
        });
        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
            tasks: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
            sidecar: sidecar.clone(),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        });

        let h1 = rag_search(&state, "eigenvalue".to_string(), None, None, None, Some(5))
            .await
            .unwrap();
        let h2 = rag_search(&state, "eigenvalue".to_string(), None, None, None, Some(5))
            .await
            .unwrap();
        assert_eq!(h1[0].chunk_id, "chk_ec");
        assert_eq!(h2[0].chunk_id, "chk_ec");
        assert_eq!(sidecar.embed_calls.load(Ordering::SeqCst), 1);

        sidecar.epoch.fetch_add(1, Ordering::SeqCst);
        let _ = rag_search(&state, "eigenvalue".to_string(), None, None, None, Some(5))
            .await
            .unwrap();
        assert_eq!(sidecar.embed_calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn short_cjk_spaced_recall_word_boundary_ascii_and_multiword_vector_tail() {
        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let now = now_millis();
        let course = course_create(&conn, "Precision", None).unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m_prec', ?1, 'pdf', 'Precision PDF', '/tmp/prec.pdf', 'sha-prec', 10, 'ready', ?2, ?2)",
            rusqlite::params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('sec_p', 'm_prec', NULL, 0, 1, 'Linear Algebra', 1, 10)",
            [],
        )
        .unwrap();

        let padded_prefix = "Introduction background paragraph ".repeat(4);
        let spaced_cjk_chunk = format!("{padded_prefix} 在这一节中讨论 特 征 值 与 矩 阵 分解。");
        let rows = [
            ("c_spaced_cjk", 0, spaced_cjk_chunk.as_str()),
            ("c_detail_noise", 1, "This paragraph explains every detail of the proof in plain English."),
            ("c_ai_exact", 2, "Introduction to AI agents and reasoning."),
        ];
        for (cid, ord, txt) in rows {
            conn.execute(
                "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
                 VALUES (?1, 'sec_p', 'm_prec', ?2, ?3, 1, 1, NULL, 12)",
                rusqlite::params![cid, ord, txt],
            )
            .unwrap();
        }

        // Also add 8 chunks for multi-word vector tail test
        let mut target_vec = vec![0.0_f32; EMBEDDING_DIM];
        target_vec[0] = 0.95;
        target_vec[1] = 0.05;
        for i in 0..8 {
            let cid = format!("c_vec_{i}");
            let txt = if i == 0 {
                "neural network optimization"
            } else if i == 6 {
                // Rank 6 in vector search (beyond rank 5!) with close semantic vector and no exact phrase
                "deep representation learning backprop"
            } else {
                "neural baseline filler"
            };
            conn.execute(
                "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
                 VALUES (?1, 'sec_p', 'm_prec', ?2, ?3, 2, 2, NULL, 6)",
                rusqlite::params![cid, 10 + i, txt],
            )
            .unwrap();
            let mut v = vec![0.0_f32; EMBEDDING_DIM];
            v[0] = 0.95 - (i as f32) * 0.005;
            v[1] = 0.05 + (i as f32) * 0.005;
            conn.execute(
                "INSERT INTO chunk_vec (chunk_id, material_id, embedding) VALUES (?1, 'm_prec', ?2)",
                rusqlite::params![cid, f32_slice_to_le_bytes(&v)],
            )
            .unwrap();
        }

        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
            tasks: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
            sidecar: Arc::new(SearchTestSidecar),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        });

        // <3-char CJK "矩阵" matches PDF-spaced "矩 阵"
        let h_mat = rag_search(&state, "矩阵".to_string(), None, None, None, Some(5))
            .await
            .unwrap();
        assert_eq!(h_mat[0].chunk_id, "c_spaced_cjk");

        // >=3-char CJK "特征值" matches PDF-spaced "特 征 值" and snippet centers on it
        let h_eig = rag_search(&state, "特征值".to_string(), None, None, None, Some(5))
            .await
            .unwrap();
        assert_eq!(h_eig[0].chunk_id, "c_spaced_cjk");
        assert!(h_eig[0].snippet.contains("特 征 值"), "snippet={}", h_eig[0].snippet);

        // Short ASCII "AI" matches "AI" word, NOT "detail"
        let h_ai = rag_search(&state, "AI".to_string(), None, None, None, Some(5))
            .await
            .unwrap();
        assert_eq!(h_ai[0].chunk_id, "c_ai_exact");
        assert!(!h_ai.iter().any(|h| h.chunk_id == "c_detail_noise"));

        // Multi-word query "eigen optimization" keeps rank 6 vector-only hit within vec_tail_cutoff
        let h_multi = rag_search(&state, "eigen optimization".to_string(), None, None, None, Some(10))
            .await
            .unwrap();
        assert!(
            h_multi.iter().any(|h| h.chunk_id == "c_vec_6"),
            "Expected rank-6 semantic hit to survive multi-word tail cap; got {:?}",
            h_multi.iter().map(|h| &h.chunk_id).collect::<Vec<_>>()
        );
    }

    #[test]
    fn o1_lru_cache_evicts_least_recently_used_and_respects_512_cap() {
        assert_eq!(QUERY_EMBED_CACHE_CAP, 512);
        let mut lru: O1LruCache<usize, usize> = O1LruCache::new(3);
        lru.insert(1, 10);
        lru.insert(2, 20);
        lru.insert(3, 30);
        // Touch 1 so 2 becomes least recently used
        assert_eq!(lru.get(&1), Some(10));
        lru.insert(4, 40);
        assert_eq!(lru.get(&2), None);
        assert_eq!(lru.get(&1), Some(10));
        assert_eq!(lru.get(&3), Some(30));
        assert_eq!(lru.get(&4), Some(40));

        // Stress cap=512
        let mut big: O1LruCache<usize, usize> = O1LruCache::new(QUERY_EMBED_CACHE_CAP);
        for i in 0..600 {
            big.insert(i, i * 2);
        }
        assert!(big.get(&0).is_none());
        assert!(big.get(&87).is_none());
        assert_eq!(big.get(&88), Some(176));
        assert_eq!(big.get(&599), Some(1198));
    }

    #[tokio::test]
    async fn hybrid_search_cache_hits_and_invalidates_on_material_fingerprint_change() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("hybrid_cache.db");
        let conn = crate::db::open_db(&db_path).unwrap();
        let now = now_millis();

        let course = course_create(&conn, "Hybrid Cache Course", None).unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m_hc', ?1, 'pdf', 'Lecture 1', '/tmp/hc.pdf', 'sha-hc', 3, 'ready', ?2, ?2)",
            rusqlite::params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('s_hc', 'm_hc', NULL, 0, 1, 'Transformers', 1, 3)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
             VALUES ('c_hc_1', 's_hc', 'm_hc', 0, 'Rotary position embedding improves long context extrapolation', 1, 1, NULL, 10)",
            [],
        )
        .unwrap();

        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(crate::secrets::MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(crate::llm::gateway::LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SearchTestSidecar),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
        });

        let hits1 = rag_search(
            &state,
            "rotary position embedding".to_string(),
            Some(course.id.clone()),
            None,
            None,
            Some(5),
        )
        .await
        .unwrap();
        assert_eq!(hits1.len(), 1);
        assert_eq!(hits1[0].chunk_id, "c_hc_1");

        // Repeat identical query -> served from HybridSearchCache cleanly
        let hits_cached = rag_search(
            &state,
            "rotary position embedding".to_string(),
            Some(course.id.clone()),
            None,
            None,
            Some(5),
        )
        .await
        .unwrap();
        assert_eq!(hits_cached, hits1);

        // Mutate material chunks -> scope fingerprint hash changes automatically -> zero stale hits!
        {
            let conn = state.db.lock().unwrap();
            conn.execute(
                "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
                 VALUES ('c_hc_2', 's_hc', 'm_hc', 1, 'Rotary position embedding scaling laws and YaRN interpolation', 2, 2, NULL, 10)",
                [],
            )
            .unwrap();
            conn.execute(
                "UPDATE material SET updated_at = updated_at + 1 WHERE id = 'm_hc'",
                [],
            )
            .unwrap();
        }

        let hits_after = rag_search(
            &state,
            "rotary position embedding".to_string(),
            Some(course.id),
            None,
            None,
            Some(5),
        )
        .await
        .unwrap();
        assert_eq!(hits_after.len(), 2);

        // Verify QueryEmbedCache TTL expiration helper
        let mut qcache = QueryEmbedCache::default();
        let qkey = (PathBuf::from("db"), 1usize, 0u64, EMBEDDING_DIM, "q".to_string());
        qcache.insert(qkey.clone(), vec![0.5; EMBEDDING_DIM]);
        assert!(qcache.get_with_ttl(&qkey, Duration::from_secs(60)).is_some());
        std::thread::sleep(Duration::from_millis(5));
        assert!(qcache.get_with_ttl(&qkey, Duration::ZERO).is_none());
    }
}
