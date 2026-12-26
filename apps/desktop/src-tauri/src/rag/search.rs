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
const MAX_CJK_TRIGRAMS: usize = 10;
const MAX_EXACT_PHRASE_LIKE_BYTES: usize = 1024;
const MAX_SANITIZED_QUERY_BYTES: usize = 16 * 1024;
const QUERY_EMBED_CACHE_CAP: usize = 512;
const QUERY_EMBED_CACHE_TTL: Duration = Duration::from_secs(15 * 60);
const HYBRID_SEARCH_CACHE_CAP: usize = 256;
const HYBRID_SEARCH_CACHE_TTL: Duration = Duration::from_secs(5 * 60);
const MAX_CACHED_QUERY_BYTES: usize = 1024;
const LEXICAL_INDEX_CACHE_CAP: usize = 512;
const LEXICAL_INDEX_CACHE_MAX_BYTES: usize = 64 * 1024 * 1024;
const RERANK_CANDIDATE_CAP: usize = 32;
const RERANK_DOC_MAX_CHARS: usize = 1_200;
const MAX_NEIGHBOR_CONTEXT_CHARS: usize = 600;
const MAX_CENTER_CONTEXT_CHARS: usize = 1_200;
const MAX_CONTEXT_WINDOW_CHARS: usize = 2_400;

type QueryCacheKey = (PathBuf, usize, u64, usize, String);
type HybridSearchCacheKey = (String, usize, u64, [u8; 32], String, usize);
type RawLexicalChunkRow = (String, i64, String, String);

struct LruSlot<K, V> {
    key: K,
    val: V,
    prev: Option<usize>,
    next: Option<usize>,
}

struct O1LruCache<K, V> {
    cap: usize,
    map: HashMap<K, usize>,
    slots: Vec<Option<LruSlot<K, V>>>,
    free_slots: Vec<usize>,
    head: Option<usize>,
    tail: Option<usize>,
}

impl<K: Eq + Hash + Clone, V: Clone> O1LruCache<K, V> {
    fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            map: HashMap::with_capacity(cap.min(64)),
            slots: Vec::with_capacity(cap.min(64)),
            free_slots: Vec::new(),
            head: None,
            tail: None,
        }
    }

    fn len(&self) -> usize {
        self.map.len()
    }

    fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    fn unlink_slot(&mut self, idx: usize, prev: Option<usize>, next: Option<usize>) {
        if let Some(p) = prev {
            if let Some(ps) = self.slots[p].as_mut() {
                ps.next = next;
            }
        } else if self.head == Some(idx) {
            self.head = next;
        }
        if let Some(n) = next {
            if let Some(ns) = self.slots[n].as_mut() {
                ns.prev = prev;
            }
        } else if self.tail == Some(idx) {
            self.tail = prev;
        }
    }

    fn move_to_front(&mut self, idx: usize) {
        if self.head == Some(idx) {
            return;
        }
        let Some((prev, next)) = self.slots[idx].as_ref().map(|s| (s.prev, s.next)) else {
            return;
        };
        self.unlink_slot(idx, prev, next);
        let old_head = self.head;
        if let Some(slot) = self.slots[idx].as_mut() {
            slot.prev = None;
            slot.next = old_head;
        }
        if let Some(h) = old_head
            && let Some(hs) = self.slots[h].as_mut()
        {
            hs.prev = Some(idx);
        }
        self.head = Some(idx);
        if self.tail.is_none() {
            self.tail = Some(idx);
        }
    }

    fn peek(&self, key: &K) -> Option<&V> {
        let idx = *self.map.get(key)?;
        self.slots[idx].as_ref().map(|s| &s.val)
    }

    fn get_ref(&mut self, key: &K) -> Option<&V> {
        let idx = *self.map.get(key)?;
        self.move_to_front(idx);
        self.slots[idx].as_ref().map(|s| &s.val)
    }

    #[cfg(test)]
    fn get(&mut self, key: &K) -> Option<V> {
        self.get_ref(key).cloned()
    }

    fn remove(&mut self, key: &K) -> Option<V> {
        let idx = self.map.remove(key)?;
        let slot = self.slots[idx].take()?;
        self.unlink_slot(idx, slot.prev, slot.next);
        self.free_slots.push(idx);
        Some(slot.val)
    }

    fn pop_lru(&mut self) -> Option<(K, V)> {
        let tail_idx = self.tail?;
        let slot = self.slots[tail_idx].take()?;
        self.map.remove(&slot.key);
        self.unlink_slot(tail_idx, slot.prev, slot.next);
        self.free_slots.push(tail_idx);
        Some((slot.key, slot.val))
    }

    fn insert(&mut self, key: K, val: V) {
        if let Some(&idx) = self.map.get(&key) {
            if let Some(slot) = self.slots[idx].as_mut() {
                slot.val = val;
            }
            self.move_to_front(idx);
            return;
        }
        if self.map.len() >= self.cap {
            let _ = self.pop_lru();
        }
        let old_head = self.head;
        let new_slot = Some(LruSlot {
            key: key.clone(),
            val,
            prev: None,
            next: old_head,
        });
        let idx = if let Some(free_idx) = self.free_slots.pop() {
            self.slots[free_idx] = new_slot;
            free_idx
        } else {
            let next_idx = self.slots.len();
            self.slots.push(new_slot);
            next_idx
        };
        if let Some(h) = old_head
            && let Some(hs) = self.slots[h].as_mut()
        {
            hs.prev = Some(idx);
        }
        self.head = Some(idx);
        if self.tail.is_none() {
            self.tail = Some(idx);
        }
        self.map.insert(key, idx);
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
        let expired = self.lru.peek(key)?.inserted_at.elapsed() > ttl;
        if expired {
            self.lru.remove(key);
            return None;
        }
        self.lru.get_ref(key).map(|entry| entry.vec.clone())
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
        let expired = self.lru.peek(key)?.inserted_at.elapsed() > ttl;
        if expired {
            self.lru.remove(key);
            return None;
        }
        self.lru.get_ref(key).map(|entry| entry.hits.clone())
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

#[derive(Debug, Clone, PartialEq, Eq)]
struct MaterialFingerprint {
    updated_at: i64,
    sha256: String,
    chunk_count: i64,
    max_chunk_rowid: i64,
}

struct MaterialScopeMeta {
    id: String,
    title: String,
    fingerprint: MaterialFingerprint,
}

fn load_scope_material_metas(
    conn: &Connection,
    eligible_ids: &[String],
) -> AppResult<Vec<MaterialScopeMeta>> {
    let mut metas = Vec::with_capacity(eligible_ids.len());
    for batch in eligible_ids.chunks(MATERIAL_BATCH_SIZE) {
        let placeholders = build_placeholders(batch.len());
        let sql = format!(
            "SELECT m.id, m.title, m.sha256, m.updated_at,
                    (SELECT COUNT(*) FROM chunk c WHERE c.material_id = m.id),
                    (SELECT COALESCE(MAX(c.rowid), 0) FROM chunk c WHERE c.material_id = m.id)
             FROM material m
             WHERE m.id IN ({placeholders})"
        );
        let bind: Vec<SqlValue> = batch.iter().cloned().map(SqlValue::Text).collect();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            Ok(MaterialScopeMeta {
                id: r.get(0)?,
                title: r.get(1)?,
                fingerprint: MaterialFingerprint {
                    sha256: r.get(2)?,
                    updated_at: r.get(3)?,
                    chunk_count: r.get(4)?,
                    max_chunk_rowid: r.get(5)?,
                },
            })
        })?;
        for r in rows {
            metas.push(r?);
        }
    }
    metas.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(metas)
}

fn compute_scope_fingerprints_hash_from_metas(
    metas: &[MaterialScopeMeta],
    has_vecs: bool,
) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update([u8::from(has_vecs)]);
    for m in metas {
        hasher.update(m.id.as_bytes());
        hasher.update([0u8]);
        hasher.update(m.title.as_bytes());
        hasher.update([0u8]);
        hasher.update(m.fingerprint.sha256.as_bytes());
        hasher.update([0u8]);
        hasher.update(m.fingerprint.updated_at.to_le_bytes());
        hasher.update(m.fingerprint.chunk_count.to_le_bytes());
        hasher.update(m.fingerprint.max_chunk_rowid.to_le_bytes());
    }
    hasher.finalize().into()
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
    approx_bytes: usize,
}

struct LexicalIndexCache {
    lru: O1LruCache<(String, String), Arc<MaterialLexicalIndex>>,
    total_bytes: usize,
}

impl Default for LexicalIndexCache {
    fn default() -> Self {
        Self {
            lru: O1LruCache::new(LEXICAL_INDEX_CACHE_CAP),
            total_bytes: 0,
        }
    }
}

impl LexicalIndexCache {
    fn get_if_fresh(
        &mut self,
        key: &(String, String),
        fp: &MaterialFingerprint,
    ) -> Option<Arc<MaterialLexicalIndex>> {
        let stale = &self.lru.peek(key)?.fingerprint != fp;
        if stale {
            if let Some(removed) = self.lru.remove(key) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.approx_bytes);
            }
            return None;
        }
        self.lru.get_ref(key).cloned()
    }

    fn insert(&mut self, key: (String, String), idx: Arc<MaterialLexicalIndex>) {
        if let Some(prev) = self.lru.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.approx_bytes);
        }
        while self.lru.len() >= LEXICAL_INDEX_CACHE_CAP
            || (self.total_bytes.saturating_add(idx.approx_bytes) > LEXICAL_INDEX_CACHE_MAX_BYTES
                && !self.lru.is_empty())
        {
            if let Some((_, evicted)) = self.lru.pop_lru() {
                self.total_bytes = self.total_bytes.saturating_sub(evicted.approx_bytes);
            } else {
                break;
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(idx.approx_bytes);
        self.lru.insert(key, idx);
    }
}

static LEXICAL_INDEX_CACHE: OnceLock<Mutex<LexicalIndexCache>> = OnceLock::new();

fn lexical_index_cache() -> &'static Mutex<LexicalIndexCache> {
    LEXICAL_INDEX_CACHE.get_or_init(|| Mutex::new(LexicalIndexCache::default()))
}

pub(crate) fn clear_rag_caches() {
    if let Ok(mut cache) = query_embed_cache().lock() {
        *cache = QueryEmbedCache::default();
    }
    if let Ok(mut cache) = hybrid_search_cache().lock() {
        *cache = HybridSearchCache::default();
    }
    if let Ok(mut cache) = lexical_index_cache().lock() {
        *cache = LexicalIndexCache::default();
    }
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

fn is_rerank_cjk_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{3400}'..='\u{4dbf}'
            | '\u{4e00}'..='\u{9fff}'
            | '\u{f900}'..='\u{faff}'
            | '\u{3040}'..='\u{30ff}'
            | '\u{ac00}'..='\u{d7af}'
    )
}

fn extract_rerank_lexical_units(text: &str) -> HashSet<String> {
    let lower = text.to_lowercase();
    let mut units = extract_ascii_words(&lower);
    let mut cjk_run: Vec<char> = Vec::new();
    let flush_cjk = |run: &mut Vec<char>, out: &mut HashSet<String>| {
        if run.len() == 1 {
            out.insert(run[0].to_string());
        } else if run.len() >= 2 {
            for &ch in run.iter() {
                out.insert(ch.to_string());
            }
            for pair in run.windows(2) {
                let mut bi = String::with_capacity(pair[0].len_utf8() + pair[1].len_utf8());
                bi.push(pair[0]);
                bi.push(pair[1]);
                out.insert(bi);
            }
        }
        run.clear();
    };

    for ch in lower.chars() {
        if is_rerank_cjk_char(ch) {
            cjk_run.push(ch);
        } else if !cjk_run.is_empty() {
            flush_cjk(&mut cjk_run, &mut units);
        }
    }
    if !cjk_run.is_empty() {
        flush_cjk(&mut cjk_run, &mut units);
    }
    units
}

fn compact_rerank_lower(text: &str) -> String {
    text.chars()
        .flat_map(|c| c.to_lowercase())
        .filter(|c| c.is_alphanumeric())
        .collect()
}

/// Deterministic pure-Rust lexical-overlap + exact-phrase scorer with 100% mathematical parity
/// to the former Python `ks_sidecar.rerank.lexical_fallback_scores`.
pub fn lexical_rerank_scores(query: &str, documents: &[String]) -> Vec<f64> {
    let trimmed_q = query.trim();
    if trimmed_q.is_empty() {
        return vec![0.0; documents.len()];
    }

    let q_lower = trimmed_q.to_lowercase();
    let q_compact = compact_rerank_lower(trimmed_q);
    let q_compact_chars = q_compact.chars().count();
    let q_units = extract_rerank_lexical_units(trimmed_q);

    let mut scores = Vec::with_capacity(documents.len());
    for doc in documents {
        if doc.trim().is_empty() {
            scores.push(0.0);
            continue;
        }
        let d_lower = doc.to_lowercase();
        let d_compact = compact_rerank_lower(doc);
        let d_units = extract_rerank_lexical_units(doc);

        let overlap = if q_units.is_empty() {
            0
        } else {
            q_units.intersection(&d_units).count()
        };
        let recall = if q_units.is_empty() {
            0.0
        } else {
            overlap as f64 / q_units.len() as f64
        };
        let union_len = q_units.union(&d_units).count();
        let jaccard = if union_len == 0 {
            0.0
        } else {
            overlap as f64 / union_len as f64
        };

        let exact_bonus = if d_lower.contains(&q_lower) {
            0.30
        } else if q_compact_chars >= 2 && d_compact.contains(&q_compact) {
            0.22
        } else {
            0.0
        };

        let raw_score = (0.55 * recall + 0.15 * jaccard + exact_bonus).clamp(0.0, 1.0);
        let rounded = (raw_score * 1_000_000.0).round() / 1_000_000.0;
        scores.push(rounded);
    }
    scores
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

/// Extracts contiguous CJK bigrams and isolated CJK unigrams using the exact same
/// non-CJK boundary rule (breaking on digits/ASCII letters) as `build_material_lexical_index_from_rows`.
fn collect_cjk_index_probes(compact_term: &str) -> (Vec<[char; 2]>, Vec<char>) {
    let mut bigrams = Vec::new();
    let mut solo_unigrams = Vec::new();
    let mut run: Vec<char> = Vec::new();
    let flush_run =
        |run: &mut Vec<char>, bigrams: &mut Vec<[char; 2]>, solo: &mut Vec<char>| {
            if run.len() >= 2 {
                for pair in run.windows(2) {
                    let bi = [pair[0], pair[1]];
                    if !bigrams.contains(&bi) {
                        bigrams.push(bi);
                    }
                }
            } else if let Some(&ch) = run.first()
                && !solo.contains(&ch)
            {
                solo.push(ch);
            }
            run.clear();
        };

    for ch in compact_term.chars() {
        if is_cjk_char(ch) {
            run.push(ch);
        } else {
            flush_run(&mut run, &mut bigrams, &mut solo_unigrams);
        }
    }
    flush_run(&mut run, &mut bigrams, &mut solo_unigrams);
    (bigrams, solo_unigrams)
}

fn recall_chunks_for_cjk_term(
    mat_idx: &MaterialLexicalIndex,
    term_lower: &str,
    out: &mut HashSet<usize>,
) {
    let compact = strip_whitespace_lower(term_lower);
    if compact.is_empty() {
        return;
    }
    let (bigrams, solo_unigrams) = collect_cjk_index_probes(&compact);
    if bigrams.is_empty() && solo_unigrams.is_empty() {
        return;
    }

    let mut smallest_list: Option<&[usize]> = None;
    for bi in &bigrams {
        let Some(list) = mat_idx.cjk_bigrams.get(bi) else {
            return;
        };
        if smallest_list.is_none_or(|cur| list.len() < cur.len()) {
            smallest_list = Some(list.as_slice());
        }
    }
    for ch in &solo_unigrams {
        let Some(list) = mat_idx.cjk_unigrams.get(ch) else {
            return;
        };
        if smallest_list.is_none_or(|cur| list.len() < cur.len()) {
            smallest_list = Some(list.as_slice());
        }
    }
    if let Some(list) = smallest_list {
        out.extend(list.iter().copied());
    }
}

fn fetch_raw_material_chunks(
    conn: &Connection,
    material_id: &str,
) -> AppResult<Vec<RawLexicalChunkRow>> {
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
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn build_material_lexical_index_from_rows(
    raw_rows: Vec<RawLexicalChunkRow>,
    fingerprint: MaterialFingerprint,
) -> MaterialLexicalIndex {
    let mut chunks = Vec::with_capacity(raw_rows.len());
    let mut cjk_bigrams: HashMap<[char; 2], Vec<usize>> = HashMap::new();
    let mut cjk_unigrams: HashMap<char, Vec<usize>> = HashMap::new();
    let mut ascii_words: HashMap<String, Vec<usize>> = HashMap::new();
    let mut approx_bytes: usize = std::mem::size_of::<MaterialLexicalIndex>();

    for (chunk_id, ord, text, title) in raw_rows {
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

        approx_bytes = approx_bytes.saturating_add(
            std::mem::size_of::<IndexedChunk>()
                + chunk_id.len()
                + lower_text.len()
                + lower_title.len()
                + compact_text.len()
                + compact_title.len()
                + word_set.len() * 32
                + (seen_uni.len() + seen_bi.len()) * 16,
        );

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

    MaterialLexicalIndex {
        fingerprint,
        chunks,
        cjk_bigrams,
        cjk_unigrams,
        ascii_words,
        approx_bytes,
    }
}

struct PendingLexicalBuild {
    material_id: String,
    fingerprint: MaterialFingerprint,
    raw_rows: Vec<RawLexicalChunkRow>,
}

struct StagedLexicalInputs {
    db_path: String,
    cached_indices: Vec<Arc<MaterialLexicalIndex>>,
    pending_builds: Vec<PendingLexicalBuild>,
}

fn stage_material_lexical_inputs(
    conn: &Connection,
    metas: &[MaterialScopeMeta],
) -> AppResult<StagedLexicalInputs> {
    if metas.is_empty() {
        return Ok(StagedLexicalInputs {
            db_path: String::new(),
            cached_indices: Vec::new(),
            pending_builds: Vec::new(),
        });
    }
    let db_path = db_main_file_path(conn);
    let mut cached_indices = Vec::with_capacity(metas.len());
    let mut missing: Vec<(&str, &MaterialFingerprint)> = Vec::new();

    if db_path.is_empty() {
        for m in metas {
            missing.push((m.id.as_str(), &m.fingerprint));
        }
    } else {
        let mut cache = lexical_index_cache()
            .lock()
            .map_err(|_| AppError::db("Lexical cache lock poisoned"))?;
        for m in metas {
            let key = (db_path.clone(), m.id.clone());
            if let Some(hit) = cache.get_if_fresh(&key, &m.fingerprint) {
                cached_indices.push(hit);
            } else {
                missing.push((m.id.as_str(), &m.fingerprint));
            }
        }
    }

    let mut pending_builds = Vec::with_capacity(missing.len());
    for (mid, fp) in missing {
        let raw_rows = fetch_raw_material_chunks(conn, mid)?;
        pending_builds.push(PendingLexicalBuild {
            material_id: mid.to_string(),
            fingerprint: fp.clone(),
            raw_rows,
        });
    }

    Ok(StagedLexicalInputs {
        db_path,
        cached_indices,
        pending_builds,
    })
}

fn finalize_material_lexical_indices(
    staged: StagedLexicalInputs,
) -> AppResult<Vec<Arc<MaterialLexicalIndex>>> {
    let mut out = staged.cached_indices;
    if staged.pending_builds.is_empty() {
        return Ok(out);
    }

    let mut built = Vec::with_capacity(staged.pending_builds.len());
    for item in staged.pending_builds {
        let idx = Arc::new(build_material_lexical_index_from_rows(
            item.raw_rows,
            item.fingerprint,
        ));
        built.push((item.material_id, idx));
    }

    if !staged.db_path.is_empty() {
        let mut cache = lexical_index_cache()
            .lock()
            .map_err(|_| AppError::db("Lexical cache lock poisoned"))?;
        for (mid, idx) in built {
            cache.insert((staged.db_path.clone(), mid), Arc::clone(&idx));
            out.push(idx);
        }
    } else {
        for (_, idx) in built {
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<String>,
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
           AND c.is_implicit != 2 AND m.parse_status = 'ready'",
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

/// The stride-2 scan usually spends all ten probes on the first 21 characters.
/// For longer questions keep two probes at either end (often a technical term)
/// and space the interior probes across the question. Repeated trigrams can leave
/// slots free, so keep the original scan as a fallback for distinct terms.
fn cjk_trigram_offsets(len: usize) -> impl Iterator<Item = usize> {
    let step = if len > 10 { 2 } else { 1 };
    let last = len - 3;
    let mut offsets = Vec::new();
    if last > step * (MAX_CJK_TRIGRAMS - 1) {
        offsets.reserve_exact(MAX_CJK_TRIGRAMS);
        offsets.push(0);
        let intervals = MAX_CJK_TRIGRAMS - 3;
        for i in 0..=intervals {
            offsets.push(step + i * (last - 2 * step) / intervals);
        }
        offsets.push(last);
    }
    offsets.into_iter().chain((0..=last).step_by(step))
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
            let mut added = 0usize;
            for i in cjk_trigram_offsets(chars.len()) {
                let tri: String = chars[i..i + 3].iter().collect();
                if !tokens.iter().any(|e| e == &tri) {
                    tokens.push(tri);
                    added += 1;
                    if added == MAX_CJK_TRIGRAMS {
                        break;
                    }
                }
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

fn long_term_matches_strings(
    term_lower: &str,
    lower_text: &str,
    lower_title: &str,
    compact_text: &str,
    compact_title: &str,
) -> bool {
    if lower_text.contains(term_lower) || lower_title.contains(term_lower) {
        return true;
    }
    if term_lower.chars().any(is_cjk_char) {
        let compact_term = strip_whitespace_lower(term_lower);
        !compact_term.is_empty()
            && (compact_text.contains(&compact_term) || compact_title.contains(&compact_term))
    } else {
        compact_text.contains(term_lower) || compact_title.contains(term_lower)
    }
}

fn long_term_matches_title(term_lower: &str, lower_title: &str, compact_title: &str) -> bool {
    if lower_title.contains(term_lower) {
        return true;
    }
    if term_lower.chars().any(is_cjk_char) {
        let compact_term = strip_whitespace_lower(term_lower);
        !compact_term.is_empty() && compact_title.contains(&compact_term)
    } else {
        compact_title.contains(term_lower)
    }
}

type RawFtsRow = (String, f64, String, i64, String);

struct StagedLexicalQuery {
    trimmed_query: String,
    terms: PartitionedQuery,
    fts_rows: Vec<RawFtsRow>,
    lexical_inputs: Option<StagedLexicalInputs>,
}

fn stage_lexical_search_db(
    conn: &Connection,
    query: &str,
    eligible_ids: &[String],
    metas: &[MaterialScopeMeta],
    candidate_k: usize,
) -> AppResult<Option<StagedLexicalQuery>> {
    let sanitized = sanitize_search_query(query);
    if eligible_ids.is_empty() || candidate_k == 0 || sanitized.is_empty() {
        return Ok(None);
    }

    let terms = partition_query_terms(&sanitized);
    stage_partitioned_lexical_query(conn, sanitized, terms, eligible_ids, metas, candidate_k)
}

fn stage_partitioned_lexical_query(
    conn: &Connection,
    sanitized: String,
    terms: PartitionedQuery,
    eligible_ids: &[String],
    metas: &[MaterialScopeMeta],
    candidate_k: usize,
) -> AppResult<Option<StagedLexicalQuery>> {
    if terms.long_fts_terms.is_empty() && terms.short_terms.is_empty() {
        return Ok(None);
    }

    let sql_limit = (candidate_k.saturating_mul(8)).max(250) as i64;
    let mut fts_rows: Vec<RawFtsRow> = Vec::new();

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
                fts_rows.push(r?);
            }
        }
    }

    let needs_cjk_spaced_recall = terms
        .long_raw_lower
        .iter()
        .any(|t| t.chars().any(is_cjk_char));

    let lexical_inputs = if !terms.short_terms.is_empty() || needs_cjk_spaced_recall {
        Some(stage_material_lexical_inputs(conn, metas)?)
    } else {
        None
    };

    Ok(Some(StagedLexicalQuery {
        trimmed_query: sanitized,
        terms,
        fts_rows,
        lexical_inputs,
    }))
}

fn evaluate_staged_lexical_query(
    staged: StagedLexicalQuery,
    candidate_k: usize,
) -> AppResult<Vec<LexicalHit>> {
    let StagedLexicalQuery {
        trimmed_query,
        terms,
        fts_rows,
        lexical_inputs,
    } = staged;

    let lower_query = trimmed_query.to_lowercase();
    let total_query_terms = (terms.long_raw_lower.len() + terms.short_lower.len()).max(1);
    let mut candidates: HashMap<String, LexicalCandidate> = HashMap::new();

    for (chunk_id, bm25_score, text, ord, sec_title) in fts_rows {
        let lower_text = text.to_lowercase();
        let lower_title = sec_title.to_lowercase();
        let compact_text = strip_whitespace_lower(&text);
        let compact_title = strip_whitespace_lower(&sec_title);

        let long_matches = terms
            .long_raw_lower
            .iter()
            .filter(|t| {
                long_term_matches_strings(
                    t.as_str(),
                    &lower_text,
                    &lower_title,
                    &compact_text,
                    &compact_title,
                )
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
            .filter(|t| long_term_matches_title(t.as_str(), &lower_title, &compact_title))
            .count()
            + terms
                .short_lower
                .iter()
                .filter(|t| short_term_matches_title(t.as_str(), &lower_title, &compact_title))
                .count();
        let exact_phrase = lower_text.contains(&lower_query) || lower_title.contains(&lower_query);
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

    let needs_cjk_spaced_recall = terms
        .long_raw_lower
        .iter()
        .any(|t| t.chars().any(is_cjk_char));

    if let Some(inputs) = lexical_inputs {
        let indices = finalize_material_lexical_indices(inputs)?;
        for mat_idx in indices {
            let mut matched_chunk_indices: HashSet<usize> = HashSet::new();

            for term_lower in &terms.short_lower {
                if is_ascii_alnum_word(term_lower) {
                    if let Some(list) = mat_idx.ascii_words.get(term_lower.as_str()) {
                        matched_chunk_indices.extend(list.iter().copied());
                    }
                } else if term_lower.chars().any(is_cjk_char) {
                    recall_chunks_for_cjk_term(&mat_idx, term_lower, &mut matched_chunk_indices);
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
                    if term_lower.chars().any(is_cjk_char) {
                        recall_chunks_for_cjk_term(
                            &mat_idx,
                            term_lower,
                            &mut matched_chunk_indices,
                        );
                    }
                }
            }

            for ci in matched_chunk_indices {
                let chk = &mat_idx.chunks[ci];
                let long_matches = terms
                    .long_raw_lower
                    .iter()
                    .filter(|t| {
                        long_term_matches_strings(
                            t.as_str(),
                            &chk.lower_text,
                            &chk.lower_title,
                            &chk.compact_text,
                            &chk.compact_title,
                        )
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
                        long_term_matches_title(
                            t.as_str(),
                            &chk.lower_title,
                            &chk.compact_title,
                        )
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
fn lexical_search_scored(
    conn: &Connection,
    query: &str,
    eligible_ids: &[String],
    candidate_k: usize,
) -> AppResult<Vec<LexicalHit>> {
    if eligible_ids.is_empty() || candidate_k == 0 {
        return Ok(Vec::new());
    }
    let metas = load_scope_material_metas(conn, eligible_ids)?;
    let Some(staged) = stage_lexical_search_db(conn, query, eligible_ids, &metas, candidate_k)?
    else {
        return Ok(Vec::new());
    };
    evaluate_staged_lexical_query(staged, candidate_k)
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

fn bound_context_segment(raw: &str, max_chars: usize, keep_tail: bool) -> String {
    let cleaned = clean_snippet_text(raw);
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || max_chars == 0 {
        return String::new();
    }
    let chars: Vec<(usize, char)> = trimmed.char_indices().collect();
    if chars.len() <= max_chars {
        return trimmed.to_string();
    }
    if keep_tail {
        let start_char = chars.len() - max_chars;
        let start_byte = chars[start_char].0;
        format!("…{}", trimmed[start_byte..].trim())
    } else {
        let end_byte = chars[max_chars].0;
        format!("{}…", trimmed[..end_byte].trim())
    }
}

fn build_context_window(
    prev_text: Option<&str>,
    center_text: &str,
    next_text: Option<&str>,
) -> Option<String> {
    let center = bound_context_segment(center_text, MAX_CENTER_CONTEXT_CHARS, false);
    if center.is_empty() {
        return None;
    }
    let mut parts: Vec<String> = Vec::with_capacity(3);
    if let Some(prev) = prev_text {
        let seg = bound_context_segment(prev, MAX_NEIGHBOR_CONTEXT_CHARS, true);
        if !seg.is_empty() {
            parts.push(seg);
        }
    }
    parts.push(center);
    if let Some(next) = next_text {
        let seg = bound_context_segment(next, MAX_NEIGHBOR_CONTEXT_CHARS, false);
        if !seg.is_empty() {
            parts.push(seg);
        }
    }
    let combined = parts.join("\n\n");
    if combined.chars().count() <= MAX_CONTEXT_WINDOW_CHARS {
        Some(combined)
    } else {
        Some(bound_context_segment(&combined, MAX_CONTEXT_WINDOW_CHARS, false))
    }
}

fn fetch_adjacent_section_chunks(
    conn: &Connection,
    targets: &[(String, i64)],
) -> AppResult<HashMap<(String, i64), String>> {
    let mut neighbors: HashMap<(String, i64), String> = HashMap::new();
    if targets.is_empty() {
        return Ok(neighbors);
    }
    let mut seen_targets: HashSet<(&str, i64)> = HashSet::with_capacity(targets.len());
    let mut stmt = conn.prepare(
        "SELECT ord, text
         FROM chunk
         WHERE section_id = ?1
           AND ord IN (?2, ?3)
         ORDER BY ord ASC",
    )?;
    for (section_id, ord) in targets {
        if !seen_targets.insert((section_id.as_str(), *ord)) {
            continue;
        }
        let prev_ord = ord.saturating_sub(1);
        let next_ord = ord.saturating_add(1);
        let rows = stmt.query_map(rusqlite::params![section_id, prev_ord, next_ord], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (n_ord, n_text) = row?;
            if n_ord != *ord {
                neighbors.insert((section_id.clone(), n_ord), n_text);
            }
        }
    }
    Ok(neighbors)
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

    let (eligible_ids, staged_lexical, has_vecs, hybrid_cache_key) = {
        let conn = state.db_read()?;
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
        let metas = load_scope_material_metas(&conn, &eligible_ids)?;
        let hybrid_key = if trimmed.len() <= MAX_CACHED_QUERY_BYTES {
            let db_path = db_main_file_path(&conn);
            let scope_db_id = if !db_path.is_empty() {
                db_path
            } else {
                format!("mem:{:p}", Arc::as_ptr(state))
            };
            let fp_hash = compute_scope_fingerprints_hash_from_metas(&metas, has_vecs);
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
        let staged = stage_lexical_search_db(&conn, &trimmed, &eligible_ids, &metas, candidate_k)?;
        (eligible_ids, staged, has_vecs, hybrid_key)
    };

    // Build any missing in-memory CJK/ASCII inverted indices and score lexical candidates outside state.db.lock().
    let fts_ranked = match staged_lexical {
        Some(staged) => evaluate_staged_lexical_query(staged, candidate_k)?,
        None => Vec::new(),
    };

    let mut degraded_without_vec = false;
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

        let query_emb_opt = if let Some(emb) = cached_emb {
            Some(emb)
        } else {
            match state
                .sidecar
                .embed(EmbedParams {
                    texts: vec![trimmed.clone()],
                    batch_size: Some(1),
                })
                .await
            {
                Ok(resp) => match resp
                    .embeddings
                    .into_iter()
                    .next()
                    .filter(|v| v.len() == EMBEDDING_DIM)
                {
                    Some(emb) => {
                        if let Some(key) = cache_key
                            && let Ok(mut cache) = query_embed_cache().lock()
                        {
                            cache.insert(key, emb.clone());
                        }
                        Some(emb)
                    }
                    None => {
                        log::warn!(
                            "Sidecar embed returned unexpected dimension (dim={}) during RAG search; degrading to lexical results",
                            resp.dim
                        );
                        degraded_without_vec = true;
                        None
                    }
                },
                Err(err) => {
                    log::warn!(
                        "Sidecar embed failed during RAG search ({}: {}); degrading to lexical results",
                        err.code,
                        err.message
                    );
                    degraded_without_vec = true;
                    None
                }
            }
        };

        if let Some(query_emb) = query_emb_opt {
            let conn = state.db_read()?;
            match vector_search_scored(&conn, &query_emb, &eligible_ids, candidate_k) {
                Ok(scored) => scored,
                Err(err) => {
                    log::warn!(
                        "Vector search failed during RAG search ({}: {}); degrading to lexical results",
                        err.code,
                        err.message
                    );
                    degraded_without_vec = true;
                    Vec::new()
                }
            }
        } else {
            Vec::new()
        }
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
        if !degraded_without_vec
            && let Some(key) = hybrid_cache_key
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

    let rerank_pool_len = (limit.saturating_mul(3))
        .clamp(12, RERANK_CANDIDATE_CAP)
        .max(limit)
        .min(ranked.len());
    ranked.truncate(rerank_pool_len);

    type RawHydratedChunk = (
        String,
        String,
        String,
        String,
        String,
        i32,
        i32,
        Option<String>,
        String,
        i64,
    );
    let mut hydrated_by_id: HashMap<String, RawHydratedChunk> = HashMap::with_capacity(ranked.len());
    {
        let conn = state.db_read()?;
        for batch in ranked.chunks(MATERIAL_BATCH_SIZE) {
            let placeholders = build_placeholders(batch.len());
            let sql = format!(
                "SELECT c.id, c.material_id, m.title, m.course_id, c.section_id, s.title,
                        c.page_start, c.page_end, c.bbox_json, c.text, c.ord
                 FROM chunk c
                 JOIN section s ON s.id = c.section_id
                 JOIN material m ON m.id = c.material_id
                 WHERE c.id IN ({placeholders}) AND m.deleted_at IS NULL"
            );
            let bind: Vec<SqlValue> = batch.iter().map(|(cid, _)| SqlValue::Text(cid.clone())).collect();
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(bind), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    (
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, i32>(6)?,
                        r.get::<_, i32>(7)?,
                        r.get::<_, Option<String>>(8)?,
                        r.get::<_, String>(9)?,
                        r.get::<_, i64>(10)?,
                    ),
                ))
            })?;
            for row in rows {
                let (cid, payload) = row?;
                hydrated_by_id.insert(cid, payload);
            }
        }
    }

    // Inline pure-Rust lexical reranking stage on top RRF candidates (zero Python RPC roundtrip).
    let rerank_count = ranked.len().min(RERANK_CANDIDATE_CAP);
    if rerank_count > 1 {
        let mut rerank_docs = Vec::with_capacity(rerank_count);
        let mut all_present = true;
        for (cid, _) in &ranked[..rerank_count] {
            if let Some((_, _, _, _, sec_title, _, _, _, text, _)) = hydrated_by_id.get(cid) {
                let combined = if sec_title.trim().is_empty() {
                    bound_context_segment(text, RERANK_DOC_MAX_CHARS, false)
                } else {
                    bound_context_segment(
                        &format!("{sec_title}\n{text}"),
                        RERANK_DOC_MAX_CHARS,
                        false,
                    )
                };
                rerank_docs.push(combined);
            } else {
                all_present = false;
                break;
            }
        }

        if all_present {
            let lex_scores = lexical_rerank_scores(&trimmed, &rerank_docs);
            if lex_scores.len() == rerank_count && lex_scores.iter().all(|s| s.is_finite()) {
                for ((_, rrf_score), lex_score) in
                    ranked[..rerank_count].iter_mut().zip(lex_scores.iter())
                {
                    let lex = lex_score.clamp(0.0, 1.0);
                    *rrf_score *= 1.0 + 0.15 * lex;
                }
                ranked[..rerank_count]
                    .sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            }
        }
    }

    ranked.truncate(limit);

    let neighbor_targets: Vec<(String, i64)> = ranked
        .iter()
        .filter_map(|(cid, _)| {
            hydrated_by_id
                .get(cid)
                .map(|(_, _, _, sec_id, _, _, _, _, _, ord)| (sec_id.clone(), *ord))
        })
        .collect();
    let adjacent_chunks = {
        let conn = state.db_read()?;
        fetch_adjacent_section_chunks(&conn, &neighbor_targets)?
    };

    let mut hits = Vec::with_capacity(ranked.len());
    for (chunk_id, score) in ranked {
        if let Some((
            mat_id,
            mat_title,
            cid,
            sec_id,
            sec_title,
            page_start,
            page_end,
            bbox_json,
            text,
            ord,
        )) = hydrated_by_id.remove(&chunk_id)
        {
            let prev_text = ord
                .checked_sub(1)
                .and_then(|p| adjacent_chunks.get(&(sec_id.clone(), p)))
                .map(String::as_str);
            let next_text = ord
                .checked_add(1)
                .and_then(|n| adjacent_chunks.get(&(sec_id.clone(), n)))
                .map(String::as_str);
            let context_window = build_context_window(prev_text, &text, next_text);
            hits.push(SearchHit {
                chunk_id,
                material_id: mat_id,
                material_title: mat_title,
                course_id: cid,
                section_id: sec_id,
                section_title: sec_title,
                page_start,
                page_end,
                bbox_json,
                snippet: build_snippet(&text, &trimmed, 200),
                context_window,
                score,
            });
        }
    }

    if !degraded_without_vec
        && let Some(key) = hybrid_cache_key
        && let Ok(mut hcache) = hybrid_search_cache().lock()
    {
        hcache.insert(key, hits.clone());
    }

    Ok(hits)
}

#[cfg(test)]
mod evaluation;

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
        DocTree, EmbedResponse, ParseParams, SidecarClient, SidecarInfo, SidecarProgress,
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

        fn embed(&self, params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>> {
            Box::pin(async move {
                let embeddings = params.texts.iter().map(|t| mock_vec_for_text(t)).collect();
                Ok(EmbedResponse {
                    embeddings,
                    dim: EMBEDDING_DIM,
                })
            })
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

        let http = crate::http_client();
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

        let http = crate::http_client();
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

        let http = crate::http_client();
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

        let http = crate::http_client();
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

        let http = crate::http_client();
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

        let http = crate::http_client();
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
            fn embed(&self, params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>> {
                self.embed_calls.fetch_add(1, Ordering::SeqCst);
                Box::pin(async move {
                    Ok(EmbedResponse {
                        embeddings: params.texts.iter().map(|t| mock_vec_for_text(t)).collect(),
                        dim: EMBEDDING_DIM,
                    })
                })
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
        let http = crate::http_client();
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

        let http = crate::http_client();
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

        let http = crate::http_client();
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

        // Verify QueryEmbedCache TTL expiration helper does NOT promote expired entry ahead of live LRU
        let mut qcache = QueryEmbedCache {
            lru: O1LruCache::new(2),
        };
        let qkey1 = (PathBuf::from("db"), 1usize, 0u64, EMBEDDING_DIM, "q1".to_string());
        let qkey2 = (PathBuf::from("db"), 1usize, 0u64, EMBEDDING_DIM, "q2".to_string());
        let qkey3 = (PathBuf::from("db"), 1usize, 0u64, EMBEDDING_DIM, "q3".to_string());
        qcache.insert(qkey1.clone(), vec![0.5; EMBEDDING_DIM]);
        qcache.insert(qkey2.clone(), vec![0.25; EMBEDDING_DIM]);
        assert!(qcache.get_with_ttl(&qkey1, Duration::from_secs(60)).is_some());
        std::thread::sleep(Duration::from_millis(5));
        // Expire qkey1 with ZERO ttl -> must remove qkey1 without making qkey2 the eviction victim
        assert!(qcache.get_with_ttl(&qkey1, Duration::ZERO).is_none());
        qcache.insert(qkey3.clone(), vec![0.75; EMBEDDING_DIM]);
        assert!(
            qcache.get_with_ttl(&qkey2, Duration::from_secs(60)).is_some(),
            "live entry qkey2 must not be evicted after expired qkey1 lookup"
        );
        assert!(qcache.get_with_ttl(&qkey3, Duration::from_secs(60)).is_some());
    }

    #[tokio::test]
    async fn sidecar_embed_failure_gracefully_degrades_to_lexical_without_caching_degraded_state() {
        use std::sync::atomic::{AtomicBool, Ordering};

        struct FlakyEmbedSidecar {
            fail_embed: AtomicBool,
        }

        impl SidecarClient for FlakyEmbedSidecar {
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
            fn embed(&self, params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>> {
                let should_fail = self.fail_embed.load(Ordering::SeqCst);
                Box::pin(async move {
                    if should_fail {
                        return Err(AppError::embed_failed("sidecar process temporarily crashed"));
                    }
                    Ok(EmbedResponse {
                        embeddings: params.texts.iter().map(|t| mock_vec_for_text(t)).collect(),
                        dim: EMBEDDING_DIM,
                    })
                })
            }
        }

        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let now = now_millis();
        let course = course_create(&conn, "Resilient RAG", None).unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m_deg', ?1, 'pdf', 'Notes', '/tmp/deg.pdf', 'sha-deg', 5, 'ready', ?2, ?2)",
            rusqlite::params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('s_deg', 'm_deg', NULL, 0, 1, 'Sec', 1, 5)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
             VALUES ('c_lex', 's_deg', 'm_deg', 0, '第 1 章 导 论：介绍 图 2 与 3 维 特征值分解', 1, 1, NULL, 16),
                    ('c_sem_only', 's_deg', 'm_deg', 1, 'pure semantic linear operator spectrum', 2, 2, NULL, 8)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk_vec (chunk_id, material_id, embedding) VALUES ('c_lex', 'm_deg', ?1), ('c_sem_only', 'm_deg', ?1)",
            [f32_slice_to_le_bytes(&mock_vec_for_text("特征值"))],
        )
        .unwrap();

        let sidecar = Arc::new(FlakyEmbedSidecar {
            fail_embed: AtomicBool::new(true),
        });
        let http = crate::http_client();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: sidecar.clone(),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
        });

        // 1. While sidecar.embed fails, rag_search degrades smoothly to lexical results instead of returning Err!
        //    Also verifies mixed CJK-digit spaced recall ("第1章", "图2", "3维", "第1章导论")!
        for mixed_q in ["第1章", "图2", "3维", "第1章导论"] {
            let hits = rag_search(&state, mixed_q.to_string(), None, None, None, Some(5))
                .await
                .unwrap();
            assert_eq!(
                hits.first().map(|h| h.chunk_id.as_str()),
                Some("c_lex"),
                "mixed CJK-digit query {mixed_q:?} failed to recall spaced chunk"
            );
        }

        let degraded_hits = rag_search(&state, "特征值".to_string(), None, None, None, Some(5))
            .await
            .unwrap();
        assert_eq!(degraded_hits.len(), 1);
        assert_eq!(degraded_hits[0].chunk_id, "c_lex");

        // 2. Once sidecar recovers, identical query is NOT stuck on cached degraded lexical-only hits!
        sidecar.fail_embed.store(false, Ordering::SeqCst);
        let recovered_hits = rag_search(&state, "特征值".to_string(), None, None, None, Some(5))
            .await
            .unwrap();
        assert!(
            recovered_hits.iter().any(|h| h.chunk_id == "c_sem_only"),
            "recovered search must execute vector branch instead of serving cached degraded hits: {:?}",
            recovered_hits
        );
    }

    #[tokio::test]
    async fn rag_search_uses_wal_read_pool_concurrently_while_writer_lock_is_held() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("rag_wal.db");
        let conn = crate::db::open_db(&db_path).unwrap();
        let now = now_millis();

        let course = course_create(&conn, "WAL Concurrent RAG", None).unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m_wal', ?1, 'pdf', 'WAL Guide', '/tmp/wal.pdf', 'sha-wal', 8, 'ready', ?2, ?2)",
            rusqlite::params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('s_wal', 'm_wal', NULL, 0, 1, 'Ch1 WAL', 1, 8)",
            [],
        )
        .unwrap();
        let chunk_text = "矩阵的特征值分解可以在 SQLite WAL 并发读连接池下高速检索";
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
             VALUES ('c_wal', 's_wal', 'm_wal', 0, ?1, 3, 3, NULL, 20)",
            [chunk_text],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk_vec (chunk_id, material_id, embedding) VALUES ('c_wal', 'm_wal', ?1)",
            [f32_slice_to_le_bytes(&mock_vec_for_text(chunk_text))],
        )
        .unwrap();

        let http = crate::http_client();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SearchTestSidecar),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.3.0".to_string(),
        });
        state.init_read_pool(&db_path).unwrap();

        // Hold the writer mutex on a separate OS thread while running full hybrid lexical + vector
        // RAG search concurrently. Because all 3 RAG DB phases use `state.db_read()`, this
        // completes without waiting on or deadlocking against the writer lock.
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let writer_state = Arc::clone(&state);
        let writer_thread = std::thread::spawn(move || {
            let _writer_guard = writer_state.db.lock().unwrap();
            locked_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        });
        locked_rx.recv().unwrap();

        let hits = rag_search(&state, "特征值".to_string(), None, None, None, Some(5))
            .await
            .unwrap();

        release_tx.send(()).unwrap();
        writer_thread.join().unwrap();

        assert!(!hits.is_empty());
        assert_eq!(hits[0].chunk_id, "c_wal");
        assert_eq!(hits[0].page_start, 3);
    }

    #[tokio::test]
    async fn rag_search_hydrates_adjacent_same_section_context_window_without_changing_snippet() {
        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let now = now_millis();

        let course = course_create(&conn, "Context Window Course", None).unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m_ctx', ?1, 'pdf', 'Real Analysis', '/tmp/ra.pdf', 'sha-ctx', 12, 'ready', ?2, ?2)",
            rusqlite::params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('sec_a', 'm_ctx', NULL, 0, 1, 'Compactness', 1, 6),
                    ('sec_b', 'm_ctx', NULL, 1, 1, 'Measure Theory', 7, 12)",
            [],
        )
        .unwrap();

        let prev_text = "Hypothesis setup: let K be a closed and bounded subset of R^n.";
        let center_text = "Heine-Borel theorem states that every open cover of K admits a finite subcover.";
        let next_text = "Proof sketch: bisect each coordinate interval inductively and apply Cantor intersection.";
        let other_sec_text = "Lebesgue outer measure is countably subadditive across all subsets.";

        for (cid, sec, ord, txt) in [
            ("c_prev", "sec_a", 0, prev_text),
            ("c_center", "sec_a", 1, center_text),
            ("c_next", "sec_a", 2, next_text),
            ("c_other_sec", "sec_b", 3, other_sec_text),
        ] {
            conn.execute(
                "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
                 VALUES (?1, ?2, 'm_ctx', ?3, ?4, 2, 2, NULL, 18)",
                rusqlite::params![cid, sec, ord, txt],
            )
            .unwrap();
        }

        let http = crate::http_client();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SearchTestSidecar),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.3.0".to_string(),
        });

        let hits = rag_search(&state, "Heine-Borel".to_string(), None, None, None, Some(5))
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].chunk_id, "c_center");
        // Original snippet remains strictly focused on the matched chunk
        assert_eq!(hits[0].snippet, center_text);
        // context_window expands to ord-1 and ord+1 inside the SAME section_id only
        let ctx = hits[0].context_window.as_deref().expect("context_window should be hydrated");
        assert!(ctx.contains("Hypothesis setup"), "missing prev neighbor: {ctx}");
        assert!(ctx.contains("Heine-Borel theorem"), "missing center chunk: {ctx}");
        assert!(ctx.contains("Proof sketch"), "missing next neighbor: {ctx}");
        assert!(!ctx.contains("Lebesgue outer measure"), "must not leak different section: {ctx}");
    }

    #[test]
    fn lexical_rerank_scores_matches_python_rerank_parity_across_cjk_ascii_and_edge_cases() {
        // 1. Direct port of `test_rerank_rpc_fallback_when_model_absent` from `test_rerank_and_ep.py`
        let docs = vec![
            "Cooking recipe for tomato soup.".to_string(),
            "矩阵的特征值分解与特征向量定理说明".to_string(),
            "Linear algebra eigenvalue decomposition theorem".to_string(),
        ];
        let scores = lexical_rerank_scores("特征值分解", &docs);
        assert_eq!(scores.len(), 3);
        assert!(scores.iter().all(|&s| (0.0..=1.0).contains(&s)));
        assert!(scores[1] > scores[0]);
        assert!(scores[1] > scores[2]);
        assert_eq!(scores[0], 0.0);
        assert_eq!(scores[2], 0.0);
        // 9/9 recall (0.55) + 9/30 jaccard (0.045) + 0.30 exact substring bonus = 0.895
        assert!((scores[1] - 0.895).abs() < 1e-6, "got {}", scores[1]);
        // Deterministic repeat
        assert_eq!(lexical_rerank_scores("特征值分解", &docs), scores);

        // 2. Empty query / blank documents / empty document slice
        assert_eq!(lexical_rerank_scores("   ", &docs), vec![0.0, 0.0, 0.0]);
        assert!(lexical_rerank_scores("eigenvalue", &[]).is_empty());
        assert_eq!(
            lexical_rerank_scores(
                "eigenvalue decomposition",
                &["".to_string(), "   ".to_string(), "Eigenvalue Decomposition".to_string()]
            ),
            vec![0.0, 0.0, 1.0]
        );

        // 3. Exact phrase bonus (0.30) > compact phrase bonus (0.22) > scattered overlap (0.0)
        let bonus_docs = vec![
            "Matrix eigenvalue: decomposition proof".to_string(), // same tokens + compact match "eigenvaluedecomposition" -> +0.22
            "Matrix eigenvalue decomposition proof".to_string(),  // same tokens + exact match "eigenvalue decomposition" -> +0.30
            "Decomposition of matrix proof via eigenvalue".to_string(), // same tokens scattered, neither exact nor compact -> +0.0
        ];
        let bonus_scores = lexical_rerank_scores("eigenvalue decomposition", &bonus_docs);
        assert!(
            bonus_scores[1] > bonus_scores[0],
            "exact bonus should beat compact bonus: {:?}",
            bonus_scores
        );
        assert!(
            bonus_scores[0] > bonus_scores[2],
            "compact bonus should beat scattered overlap: {:?}",
            bonus_scores
        );

        // 4. Single-char CJK query must check Unicode char length (< 2), never byte length (3 >= 2)
        let single_cjk = lexical_rerank_scores("树", &["二叉树与红黑树".to_string()]);
        assert!(single_cjk[0] > 0.30 && single_cjk[0] <= 1.0);
    }

    #[tokio::test]
    async fn rag_search_fuses_inline_lexical_rerank_without_sidecar_rerank_rpc() {
        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let now = now_millis();

        let course = course_create(&conn, "Inline Rerank Course", None).unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m_rr', ?1, 'pdf', 'ML Book', '/tmp/ml.pdf', 'sha-rr', 5, 'ready', ?2, ?2)",
            rusqlite::params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('sec_rr', 'm_rr', NULL, 0, 1, 'Optimization', 1, 5)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
             VALUES ('c_rr_1', 'sec_rr', 'm_rr', 0, 'gradient descent convergence proof overview', 1, 1, NULL, 10),
                    ('c_rr_2', 'sec_rr', 'm_rr', 1, 'general notes on step size and optimization bounds', 2, 2, NULL, 15)",
            [],
        )
        .unwrap();

        let http = crate::http_client();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SearchTestSidecar),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.4.0".to_string(),
        });

        let hits = rag_search(
            &state,
            "gradient descent convergence".to_string(),
            None,
            None,
            None,
            Some(5),
        )
        .await
        .unwrap();
        assert!(!hits.is_empty());
        assert_eq!(hits[0].chunk_id, "c_rr_1");
        if hits.len() > 1 {
            assert!(hits[0].score > hits[1].score);
        }
    }
}
