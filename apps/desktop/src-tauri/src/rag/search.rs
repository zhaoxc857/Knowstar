use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rusqlite::{Connection, params_from_iter, types::Value as SqlValue};
use serde::Serialize;

use crate::error::{AppError, AppResult};
use crate::materials::import::{EMBEDDING_DIM, f32_slice_to_le_bytes};
use crate::sidecar::EmbedParams;
use crate::state::AppState;

const RRF_K: f64 = 60.0;
const MATERIAL_BATCH_SIZE: usize = 200;
const MAX_LEXICAL_TERMS: usize = 40;
const MAX_EXACT_PHRASE_LIKE_BYTES: usize = 1024;
const MAX_SANITIZED_QUERY_BYTES: usize = 16 * 1024;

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
) -> AppResult<Vec<String>> {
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

fn escape_like_literal(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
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
                    .filter(|t| lower_text.contains(t.as_str()) || lower_title.contains(t.as_str()))
                    .count();
                let title_matches = terms
                    .long_raw_lower
                    .iter()
                    .chain(terms.short_lower.iter())
                    .filter(|t| lower_title.contains(t.as_str()) || compact_title.contains(t.as_str()))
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

    if !terms.short_terms.is_empty() {
        let mut sum_parts = Vec::with_capacity(terms.short_terms.len());
        let mut short_bind_patterns: Vec<String> = Vec::new();
        for term in &terms.short_terms {
            if term.is_ascii() {
                sum_parts.push(
                    "CASE WHEN LOWER(c.text) LIKE '%' || LOWER(?) || '%' ESCAPE '\\' OR LOWER(s.title) LIKE '%' || LOWER(?) || '%' ESCAPE '\\' THEN 1 ELSE 0 END"
                        .to_string(),
                );
                let esc = escape_like_literal(term);
                short_bind_patterns.push(esc.clone());
                short_bind_patterns.push(esc);
            } else {
                let mut variants = vec![term.clone()];
                let lower = term.to_lowercase();
                if lower != *term {
                    variants.push(lower);
                }
                let upper = term.to_uppercase();
                if upper != *term && !variants.contains(&upper) {
                    variants.push(upper);
                }
                let conds: Vec<&str> = variants
                    .iter()
                    .map(|_| "(LOWER(c.text) LIKE '%' || LOWER(?) || '%' ESCAPE '\\' OR LOWER(s.title) LIKE '%' || LOWER(?) || '%' ESCAPE '\\')")
                    .collect();
                sum_parts.push(format!("CASE WHEN ({}) THEN 1 ELSE 0 END", conds.join(" OR ")));
                for v in variants {
                    let esc = escape_like_literal(&v);
                    short_bind_patterns.push(esc.clone());
                    short_bind_patterns.push(esc);
                }
            }
        }
        let sum_expr = sum_parts.join(" + ");
        let escaped_query = escape_like_literal(trimmed);
        let use_sql_exact_phrase = escaped_query.len() <= MAX_EXACT_PHRASE_LIKE_BYTES;
        let exact_phrase_sql = if use_sql_exact_phrase {
            "CASE WHEN LOWER(c.text) LIKE '%' || LOWER(?) || '%' ESCAPE '\\' OR LOWER(s.title) LIKE '%' || LOWER(?) || '%' ESCAPE '\\' THEN 1 ELSE 0 END"
        } else {
            "0"
        };

        for batch in eligible_ids.chunks(MATERIAL_BATCH_SIZE) {
            let placeholders = build_placeholders(batch.len());
            let sql = format!(
                "SELECT id, match_count, exact_phrase, ord, text, sec_title
                 FROM (
                     SELECT c.id AS id,
                            ({sum_expr}) AS match_count,
                            {exact_phrase_sql} AS exact_phrase,
                            c.ord AS ord,
                            c.text AS text,
                            s.title AS sec_title
                     FROM chunk c
                     JOIN section s ON s.id = c.section_id
                     WHERE c.material_id IN ({placeholders})
                 )
                 WHERE match_count > 0
                 ORDER BY match_count DESC, exact_phrase DESC, ord ASC
                 LIMIT ?"
            );

            let extra = if use_sql_exact_phrase { 2 } else { 0 };
            let mut bind: Vec<SqlValue> =
                Vec::with_capacity(short_bind_patterns.len() + batch.len() + 1 + extra);
            for pat in &short_bind_patterns {
                bind.push(SqlValue::Text(pat.clone()));
            }
            if use_sql_exact_phrase {
                bind.push(SqlValue::Text(escaped_query.clone()));
                bind.push(SqlValue::Text(escaped_query.clone()));
            }
            for mid in batch {
                bind.push(SqlValue::Text(mid.clone()));
            }
            bind.push(SqlValue::Integer(sql_limit));

            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(bind), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                ))
            })?;

            for r in rows {
                let (chunk_id, match_count, exact_phrase_int, ord, text, sec_title) = r?;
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
                    .count();
                let short_matches = (match_count.max(0) as usize).max(
                    terms
                        .short_lower
                        .iter()
                        .filter(|t| lower_text.contains(t.as_str()) || lower_title.contains(t.as_str()))
                        .count(),
                );
                let title_matches = terms
                    .long_raw_lower
                    .iter()
                    .chain(terms.short_lower.iter())
                    .filter(|t| lower_title.contains(t.as_str()) || compact_title.contains(t.as_str()))
                    .count();
                let exact_phrase = exact_phrase_int != 0
                    || lower_text.contains(&lower_query)
                    || lower_title.contains(&lower_query);
                let compact_phrase = !terms.compact_query.is_empty()
                    && terms.compact_query.chars().count() >= 2
                    && (compact_text.contains(&terms.compact_query)
                        || compact_title.contains(&terms.compact_query));

                candidates
                    .entry(chunk_id)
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
                        ord,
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
                if lower_term.chars().count() >= 2
                    && let Some(pos) = lower_text.find(&lower_term)
                {
                    match_byte = Some(pos);
                    break;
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

    let (eligible_ids, fts_ranked, has_vecs) = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let eligible_ids = resolve_eligible_material_ids(
            &conn,
            course_id.as_deref(),
            material_id.as_deref(),
            plan_id.as_deref(),
        )?;
        if eligible_ids.is_empty() {
            return Ok(Vec::new());
        }
        let fts_ranked = lexical_search_scored(&conn, &trimmed, &eligible_ids, candidate_k)?;
        let has_vecs = has_any_chunk_vectors(&conn, &eligible_ids)?;
        (eligible_ids, fts_ranked, has_vecs)
    };

    let vec_ranked = if has_vecs {
        let resp = state
            .sidecar
            .embed(EmbedParams {
                texts: vec![trimmed.clone()],
                batch_size: Some(1),
            })
            .await?;

        let query_emb = resp
            .embeddings
            .into_iter()
            .next()
            .filter(|v| v.len() == EMBEDDING_DIM)
            .ok_or_else(|| {
                AppError::embed_failed(format!(
                    "Expected 1 embedding of dimension {EMBEDDING_DIM} for search query"
                ))
            })?;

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
        if has_strong_lexical && !in_lexical && (dist > vec_tail_cutoff || rank >= 5) {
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
}
