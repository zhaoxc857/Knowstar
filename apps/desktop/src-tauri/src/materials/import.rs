use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::db::now_millis;
use crate::parsers::source_manifest::SourceManifest;
use super::source_store;
use crate::error::{AppError, AppResult};
use crate::materials::{
    ImportEvent, Material, MaterialKind, ParseStatus, SlideImage, get_course, get_material,
    manual_title_key, row_to_material,
};
use crate::rag::chunker::{self, ChunkRow, SectionRow};
use crate::sidecar::{DocSection, DocTree, EmbedParams, ParseParams, SidecarProgress};
use crate::state::AppState;

const EMBED_BATCH_SIZE: usize = 12;
pub const EMBEDDING_DIM: usize = 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedSlide {
    page: i32,
    image_path: String,
    notes: Option<String>,
}

fn compute_sha256_blocking(path: &Path) -> AppResult<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(hex)
}

async fn source_sha256(path: &Path) -> AppResult<String> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || compute_sha256_blocking(&path))
        .await
        .map_err(|e| AppError::unknown(format!("Hash task panicked: {e}")))?
}

fn check_source_sha(actual: &str, expected: &str) -> AppResult<()> {
    if actual != expected {
        return Err(AppError::new(
            "review_source_stale",
            "The file changed during import. Select the file again.",
        ));
    }
    Ok(())
}

async fn copy_verified_source(src: &Path, dest: &Path, expected: &str) -> AppResult<()> {
    let (src, dest, expected) = (src.to_owned(), dest.to_owned(), expected.to_owned());
    tokio::task::spawn_blocking(move || {
        let mut input = std::fs::File::open(src)?;
        let mut output = std::fs::File::create_new(&dest)?;
        let copied = std::io::copy(&mut input, &mut output);
        drop(output);
        let result = copied
            .map_err(AppError::from)
            .and_then(|_| compute_sha256_blocking(&dest))
            .and_then(|actual| check_source_sha(&actual, &expected));
        if result.is_err() {
            remove_import_files(Some(&dest), None);
        }
        result
    })
    .await
    .map_err(|e| AppError::unknown(format!("Copy task panicked: {e}")))?
}

pub(crate) fn f32_slice_to_le_bytes(vec: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(vec.len() * 4);
    for &val in vec {
        out.extend_from_slice(&val.to_le_bytes());
    }
    out
}

fn find_active_duplicate(
    conn: &Connection,
    course_id: Option<&str>,
    sha256: &str,
) -> AppResult<Option<Material>> {
    let row: Option<(Material, Option<String>)> = match course_id {
        Some(cid) => conn
            .query_row(
                "SELECT m.id, m.course_id, m.kind, m.title, m.file_path, m.sha256, m.page_count,
                        m.parse_status, m.lang, m.vision_used, m.vision_skipped_reason, m.warnings_json,
                        m.text_content, m.created_at, m.updated_at
                 FROM material m
                 JOIN course c ON c.id = m.course_id
                 WHERE m.course_id = ?1 AND m.sha256 = ?2
                   AND m.deleted_at IS NULL AND c.deleted_at IS NULL AND m.parse_status = 'ready'
                 LIMIT 1",
                params![cid, sha256],
                row_to_material,
            )
            .optional()?,
        None => conn
            .query_row(
                "SELECT m.id, m.course_id, m.kind, m.title, m.file_path, m.sha256, m.page_count,
                        m.parse_status, m.lang, m.vision_used, m.vision_skipped_reason, m.warnings_json,
                        m.text_content, m.created_at, m.updated_at
                 FROM material m
                 JOIN course c ON c.id = m.course_id
                 WHERE c.is_implicit = 1 AND m.sha256 = ?1
                   AND m.deleted_at IS NULL AND c.deleted_at IS NULL AND m.parse_status = 'ready'
                 LIMIT 1",
                [sha256],
                row_to_material,
            )
            .optional()?,
    };
    Ok(row.map(|(m, _)| m))
}

fn find_incomplete_duplicate(
    conn: &Connection,
    course_id: Option<&str>,
    sha256: &str,
) -> AppResult<Option<Material>> {
    let row: Option<(Material, Option<String>)> = match course_id {
        Some(cid) => conn
            .query_row(
                "SELECT m.id, m.course_id, m.kind, m.title, m.file_path, m.sha256, m.page_count,
                        m.parse_status, m.lang, m.vision_used, m.vision_skipped_reason, m.warnings_json,
                        m.text_content, m.created_at, m.updated_at
                 FROM material m
                 JOIN course c ON c.id = m.course_id
                 WHERE m.course_id = ?1 AND m.sha256 = ?2
                   AND m.deleted_at IS NULL AND c.deleted_at IS NULL AND m.parse_status = 'failed'
                 ORDER BY m.updated_at DESC
                 LIMIT 1",
                params![cid, sha256],
                row_to_material,
            )
            .optional()?,
        None => conn
            .query_row(
                "SELECT m.id, m.course_id, m.kind, m.title, m.file_path, m.sha256, m.page_count,
                        m.parse_status, m.lang, m.vision_used, m.vision_skipped_reason, m.warnings_json,
                        m.text_content, m.created_at, m.updated_at
                 FROM material m
                 JOIN course c ON c.id = m.course_id
                 WHERE c.is_implicit = 1 AND m.sha256 = ?1
                   AND m.deleted_at IS NULL AND c.deleted_at IS NULL AND m.parse_status = 'failed'
                 ORDER BY m.updated_at DESC
                 LIMIT 1",
                [sha256],
                row_to_material,
            )
            .optional()?,
    };
    Ok(row.map(|(m, _)| m))
}

async fn acquire_import_lock(
    state: &AppState,
    key: &str,
) -> AppResult<tokio::sync::OwnedMutexGuard<()>> {
    let mutex = {
        let mut map = state
            .import_locks
            .lock()
            .map_err(|_| AppError::unknown("Import lock map poisoned"))?;
        map.retain(|_, weak| weak.strong_count() > 0);
        if let Some(existing) = map.get(key).and_then(std::sync::Weak::upgrade) {
            existing
        } else {
            let fresh = Arc::new(tokio::sync::Mutex::new(()));
            map.insert(key.to_string(), Arc::downgrade(&fresh));
            fresh
        }
    };
    Ok(mutex.lock_owned().await)
}

struct OldSectionSnapshot {
    id: String,
    title: String,
    page_start: i32,
    page_end: i32,
}

struct OldChunkSnapshot {
    id: String,
    section_id: String,
    ord: i64,
    text: String,
    page_start: i32,
    page_end: i32,
}

fn snapshot_old_material_rows(
    conn: &Connection,
    material_id: &str,
) -> AppResult<(Vec<OldSectionSnapshot>, Vec<OldChunkSnapshot>)> {
    let mut old_sections = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT id, title, page_start, page_end FROM section WHERE material_id = ?1 ORDER BY ord ASC",
        )?;
        let rows = stmt.query_map([material_id], |r| {
            Ok(OldSectionSnapshot {
                id: r.get(0)?,
                title: r.get(1)?,
                page_start: r.get(2)?,
                page_end: r.get(3)?,
            })
        })?;
        for r in rows {
            old_sections.push(r?);
        }
    }

    let mut old_chunks = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT id, section_id, ord, text, page_start, page_end FROM chunk WHERE material_id = ?1 ORDER BY ord ASC",
        )?;
        let rows = stmt.query_map([material_id], |r| {
            Ok(OldChunkSnapshot {
                id: r.get(0)?,
                section_id: r.get(1)?,
                ord: r.get(2)?,
                text: r.get(3)?,
                page_start: r.get(4)?,
                page_end: r.get(5)?,
            })
        })?;
        for r in rows {
            old_chunks.push(r?);
        }
    }

    Ok((old_sections, old_chunks))
}

fn normalize_match_text(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn sorted_char_bigrams(norm: &str) -> Vec<(char, char)> {
    let chars: Vec<char> = norm.chars().collect();
    if chars.len() < 2 {
        return chars.into_iter().map(|c| (c, '\0')).collect();
    }
    let mut bigrams: Vec<(char, char)> = chars.windows(2).map(|w| (w[0], w[1])).collect();
    bigrams.sort_unstable();
    bigrams.dedup();
    bigrams
}

fn sorted_intersection_len(a: &[(char, char)], b: &[(char, char)]) -> usize {
    let (mut i, mut j, mut hits) = (0usize, 0usize, 0usize);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                hits += 1;
                i += 1;
                j += 1;
            }
        }
    }
    hits
}

fn make_chunk_snippet(text: &str, max_chars: usize) -> String {
    let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = clean.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn best_new_section_for_old<'a>(
    old: &OldSectionSnapshot,
    new_sections: &'a [SectionRow],
) -> Option<&'a SectionRow> {
    let old_title_norm = old.title.trim().to_ascii_lowercase();
    let old_ps = old.page_start.max(1);
    let old_pe = old.page_end.max(old_ps);
    let old_mid = (old_ps + old_pe) / 2;

    new_sections
        .iter()
        .enumerate()
        .max_by_key(|(idx, ns)| {
            let new_ps = ns.page_start.max(1);
            let new_pe = ns.page_end.max(new_ps);
            let overlap = (old_pe.min(new_pe) - old_ps.max(new_ps) + 1).max(0);
            let title_exact =
                !old_title_norm.is_empty() && ns.title.trim().to_ascii_lowercase() == old_title_norm;
            let mid_inside = old_mid >= new_ps && old_mid <= new_pe;
            let new_mid = (new_ps + new_pe) / 2;
            let mid_dist = (old_mid - new_mid).abs();
            let span = new_pe - new_ps;
            (
                i32::from(title_exact && overlap > 0),
                overlap,
                i32::from(mid_inside),
                i32::from(title_exact),
                ns.level,
                -span,
                -mid_dist,
                -(*idx as i64),
            )
        })
        .map(|(_, ns)| ns)
}

fn rewrite_cite_tokens(raw: &str, chunk_id_map: &HashMap<String, String>) -> Option<String> {
    if !raw.contains("cite:") || chunk_id_map.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(raw.len());
    let mut changed = false;
    let mut idx = 0usize;
    let bytes = raw.as_bytes();

    while idx < bytes.len() {
        let rest = &raw[idx..];
        let matched = if rest.starts_with("[[cite:") {
            Some((true, 7usize, "]]"))
        } else if rest.starts_with("[cite:") && (idx == 0 || bytes[idx - 1] != b'[') {
            Some((false, 6usize, "]"))
        } else {
            None
        };

        if let Some((double, prefix_len, close_pat)) = matched
            && let Some(end_rel) = rest[prefix_len..].find(close_pat)
        {
            let inner = &rest[prefix_len..prefix_len + end_rel];
            if !inner.contains('\n')
                && !inner.contains('\r')
                && !inner.contains('[')
                && !inner.contains(']')
            {
                let (id_part, label_part) = match inner.split_once('|') {
                    Some((id, lbl)) => (id.trim(), Some(lbl)),
                    None => (inner.trim(), None),
                };
                if let Some(new_id) = chunk_id_map.get(id_part)
                    && new_id != id_part
                {
                    out.push_str(if double { "[[cite:" } else { "[cite:" });
                    out.push_str(new_id);
                    if let Some(lbl) = label_part {
                        out.push('|');
                        out.push_str(lbl);
                    }
                    out.push_str(close_pat);
                    changed = true;
                    idx += prefix_len + end_rel + close_pat.len();
                    continue;
                }
            }
        }

        let ch = rest.chars().next().unwrap();
        out.push(ch);
        idx += ch.len_utf8();
    }

    if changed { Some(out) } else { None }
}

struct MaterialRemapPlan {
    sec_pairs: Vec<(String, String)>,
    chunk_pairs: Vec<(String, String)>,
    chunk_id_map: HashMap<String, String>,
}

/// Computes `old_sections -> new_sections` and `old_chunks -> new_chunks` similarity mappings
/// entirely in memory (outside SQLite write transactions), pre-pruning candidates by page
/// neighborhood (`+-2` pages) and mapped section before falling back to full scan when needed.
fn compute_material_remap_plan(
    old_sections: &[OldSectionSnapshot],
    old_chunks: &[OldChunkSnapshot],
    new_sections: &[SectionRow],
    new_chunks: &[ChunkRow],
) -> MaterialRemapPlan {
    let mut sec_map: HashMap<String, String> = HashMap::with_capacity(old_sections.len());
    let mut sec_pairs: Vec<(String, String)> = Vec::with_capacity(old_sections.len());
    if !new_sections.is_empty() {
        for old_sec in old_sections {
            if let Some(target_sec) = best_new_section_for_old(old_sec, new_sections) {
                sec_map.insert(old_sec.id.clone(), target_sec.id.clone());
                sec_pairs.push((old_sec.id.clone(), target_sec.id.clone()));
            }
        }
    }

    if old_chunks.is_empty() || new_chunks.is_empty() {
        return MaterialRemapPlan {
            sec_pairs,
            chunk_pairs: Vec::new(),
            chunk_id_map: HashMap::new(),
        };
    }

    let new_norms: Vec<String> = new_chunks
        .iter()
        .map(|c| normalize_match_text(&c.text))
        .collect();
    let new_bigrams: Vec<Vec<(char, char)>> = new_norms
        .iter()
        .map(|n| sorted_char_bigrams(n))
        .collect();

    let mut by_page: HashMap<i32, Vec<usize>> = HashMap::new();
    let mut by_sec: HashMap<&str, Vec<usize>> = HashMap::new();
    for (idx, nc) in new_chunks.iter().enumerate() {
        by_sec.entry(nc.section_id.as_str()).or_default().push(idx);
        let ps = nc.page_start.max(1);
        let pe = nc.page_end.max(ps).min(ps.saturating_add(64));
        for p in ps..=pe {
            by_page.entry(p).or_default().push(idx);
        }
    }

    type ChunkMatchRank = (i64, i64, i64, i64, i64, i64);
    let score_pair = |old_chk: &OldChunkSnapshot,
                      old_norm: &str,
                      old_bg: &[(char, char)],
                      idx: usize|
     -> (ChunkMatchRank, i64) {
        let nc = &new_chunks[idx];
        let old_ps = old_chk.page_start.max(1);
        let old_pe = old_chk.page_end.max(old_ps);
        let new_ps = nc.page_start.max(1);
        let new_pe = nc.page_end.max(new_ps);
        let page_overlap = i64::from((old_pe.min(new_pe) - old_ps.max(new_ps) + 1).max(0));
        let page_dist = if page_overlap > 0 {
            0
        } else {
            i64::from((old_ps - new_pe).abs().min((new_ps - old_pe).abs()))
        };
        let exact = i64::from(!old_norm.is_empty() && old_norm == new_norms[idx]);
        let text_sim = if exact == 1 {
            2000
        } else if old_bg.is_empty() || new_bigrams[idx].is_empty() {
            0
        } else {
            let common = sorted_intersection_len(old_bg, &new_bigrams[idx]);
            let min_len = old_bg.len().min(new_bigrams[idx].len()).max(1);
            let sum_len = (old_bg.len() + new_bigrams[idx].len()).max(1);
            let containment = (common * 1000) / min_len;
            let dice = (common * 2000) / sum_len;
            ((containment + dice) / 2) as i64
        };
        let sec_bonus = i64::from(sec_map.get(&old_chk.section_id) == Some(&nc.section_id));
        let combined_score =
            text_sim + if page_overlap > 0 { 150 } else { -page_dist * 40 } + sec_bonus * 50;
        (
            (
                exact,
                combined_score,
                page_overlap,
                -page_dist,
                -(old_chk.ord - nc.ord).abs(),
                -(idx as i64),
            ),
            text_sim,
        )
    };

    let mut chunk_pairs = Vec::with_capacity(old_chunks.len());
    let mut chunk_id_map = HashMap::with_capacity(old_chunks.len());
    let mut candidate_indices: Vec<usize> = Vec::new();
    let mut seen_cand: HashSet<usize> = HashSet::new();

    for old_chk in old_chunks {
        let old_norm = normalize_match_text(&old_chk.text);
        let old_bg = sorted_char_bigrams(&old_norm);
        let old_ps = old_chk.page_start.max(1);
        let old_pe = old_chk.page_end.max(old_ps).min(old_ps.saturating_add(64));

        candidate_indices.clear();
        seen_cand.clear();
        for p in (old_ps - 2).max(1)..=old_pe.saturating_add(2) {
            if let Some(list) = by_page.get(&p) {
                for &idx in list {
                    if seen_cand.insert(idx) {
                        candidate_indices.push(idx);
                    }
                }
            }
        }
        if let Some(mapped_sec) = sec_map.get(&old_chk.section_id)
            && let Some(list) = by_sec.get(mapped_sec.as_str())
        {
            for &idx in list {
                if seen_cand.insert(idx) {
                    candidate_indices.push(idx);
                }
            }
        }

        let mut best_choice: Option<(usize, ChunkMatchRank, i64)> = None;
        for &idx in &candidate_indices {
            let (key, text_sim) = score_pair(old_chk, &old_norm, &old_bg, idx);
            if best_choice.is_none_or(|(_, cur_k, _)| key > cur_k) {
                best_choice = Some((idx, key, text_sim));
            }
        }

        // Fall back to remaining chunks only when neighborhood/section pruning found no strong text match.
        let needs_full_fallback = match best_choice {
            None => true,
            Some((_, key, text_sim)) => key.0 == 0 && text_sim < 200 && candidate_indices.len() < new_chunks.len(),
        };
        if needs_full_fallback {
            for idx in 0..new_chunks.len() {
                if seen_cand.contains(&idx) {
                    continue;
                }
                let (key, text_sim) = score_pair(old_chk, &old_norm, &old_bg, idx);
                if best_choice.is_none_or(|(_, cur_k, _)| key > cur_k) {
                    best_choice = Some((idx, key, text_sim));
                }
            }
        }

        if let Some((best_idx, _, _)) = best_choice {
            let target_id = new_chunks[best_idx].id.clone();
            chunk_pairs.push((old_chk.id.clone(), target_id.clone()));
            chunk_id_map.insert(old_chk.id.clone(), target_id);
        }
    }

    MaterialRemapPlan {
        sec_pairs,
        chunk_pairs,
        chunk_id_map,
    }
}

fn apply_material_remap_plan_tx(
    tx: &rusqlite::Transaction<'_>,
    plan: &MaterialRemapPlan,
    new_sections: &[SectionRow],
    new_chunks: &[ChunkRow],
) -> AppResult<()> {
    for (old_sec_id, target_sec_id) in &plan.sec_pairs {
        tx.execute(
            "UPDATE knowledge_point SET section_id = ?1 WHERE section_id = ?2",
            params![target_sec_id, old_sec_id],
        )?;
        tx.execute(
            "UPDATE question SET section_id = ?1 WHERE section_id = ?2",
            params![target_sec_id, old_sec_id],
        )?;
        tx.execute(
            "INSERT INTO artifact_section (artifact_id, section_id, ord)
             SELECT artifact_id, ?1, ord FROM artifact_section WHERE section_id = ?2
             ON CONFLICT(artifact_id, section_id) DO UPDATE SET ord = MIN(artifact_section.ord, excluded.ord)",
            params![target_sec_id, old_sec_id],
        )?;
    }

    if plan.chunk_id_map.is_empty() {
        return Ok(());
    }

    for (old_chk_id, target_chk_id) in &plan.chunk_pairs {
        tx.execute(
            "INSERT INTO knowledge_point_chunk (kp_id, chunk_id, relevance)
             SELECT kp_id, ?1, relevance FROM knowledge_point_chunk WHERE chunk_id = ?2
             ON CONFLICT(kp_id, chunk_id) DO UPDATE SET relevance = MAX(knowledge_point_chunk.relevance, excluded.relevance)",
            params![target_chk_id, old_chk_id],
        )?;
    }

    let chunk_id_map = &plan.chunk_id_map;
    let sec_title_by_id: HashMap<&str, &str> = new_sections
        .iter()
        .map(|s| (s.id.as_str(), s.title.as_str()))
        .collect();
    let new_chunk_by_id: HashMap<&str, &ChunkRow> =
        new_chunks.iter().map(|c| (c.id.as_str(), c)).collect();

    // 1. artifact.content_md
    {
        let mut stmt =
            tx.prepare("SELECT id, content_md FROM artifact WHERE content_md LIKE '%cite:%'")?;
        let rows: Vec<(String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        for (art_id, content_md) in rows {
            if let Some(updated) = rewrite_cite_tokens(&content_md, chunk_id_map) {
                tx.execute(
                    "UPDATE artifact SET content_md = ?1 WHERE id = ?2",
                    params![updated, art_id],
                )?;
            }
        }
    }

    // 2. tutor_message.content & citations_json
    {
        let mut stmt = tx.prepare(
            "SELECT id, content, citations_json FROM tutor_message
             WHERE content LIKE '%cite:%' OR citations_json IS NOT NULL",
        )?;
        let rows: Vec<(String, String, Option<String>)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        for (msg_id, content, citations_json) in rows {
            let new_content = rewrite_cite_tokens(&content, chunk_id_map);
            let mut new_citations_json: Option<String> = None;
            if let Some(ref raw_json) = citations_json
                && !raw_json.trim().is_empty()
                && let Ok(mut items) = serde_json::from_str::<Vec<serde_json::Value>>(raw_json)
            {
                let mut json_changed = false;
                for item in &mut items {
                    if let Some(obj) = item.as_object_mut()
                        && let Some(old_cid) = obj
                            .get("chunkId")
                            .and_then(|v| v.as_str())
                            .map(ToOwned::to_owned)
                        && let Some(new_cid) = chunk_id_map.get(&old_cid)
                        && let Some(nc) = new_chunk_by_id.get(new_cid.as_str())
                    {
                        obj.insert(
                            "chunkId".to_string(),
                            serde_json::Value::String(nc.id.clone()),
                        );
                        obj.insert(
                            "sectionId".to_string(),
                            serde_json::Value::String(nc.section_id.clone()),
                        );
                        if let Some(sec_title) = sec_title_by_id.get(nc.section_id.as_str()) {
                            obj.insert(
                                "sectionTitle".to_string(),
                                serde_json::Value::String((*sec_title).to_string()),
                            );
                        }
                        obj.insert("pageStart".to_string(), serde_json::json!(nc.page_start));
                        obj.insert("pageEnd".to_string(), serde_json::json!(nc.page_end));
                        obj.insert(
                            "bboxJson".to_string(),
                            match &nc.bbox_json {
                                Some(b) => serde_json::Value::String(b.clone()),
                                None => serde_json::Value::Null,
                            },
                        );
                        obj.insert(
                            "snippet".to_string(),
                            serde_json::Value::String(make_chunk_snippet(&nc.text, 240)),
                        );
                        json_changed = true;
                    }
                }
                if json_changed {
                    new_citations_json = serde_json::to_string(&items).ok();
                }
            }
            if new_content.is_some() || new_citations_json.is_some() {
                tx.execute(
                    "UPDATE tutor_message SET content = ?1, citations_json = ?2 WHERE id = ?3",
                    params![
                        new_content.unwrap_or(content),
                        new_citations_json.or(citations_json),
                        msg_id
                    ],
                )?;
            }
        }
    }

    // 3. flashcard.front / back
    {
        let mut stmt = tx.prepare(
            "SELECT id, front, back FROM flashcard WHERE front LIKE '%cite:%' OR back LIKE '%cite:%'",
        )?;
        let rows: Vec<(String, String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        for (fc_id, front, back) in rows {
            let new_front = rewrite_cite_tokens(&front, chunk_id_map);
            let new_back = rewrite_cite_tokens(&back, chunk_id_map);
            if new_front.is_some() || new_back.is_some() {
                tx.execute(
                    "UPDATE flashcard SET front = ?1, back = ?2 WHERE id = ?3",
                    params![new_front.unwrap_or(front), new_back.unwrap_or(back), fc_id],
                )?;
            }
        }
    }

    // 4. review_card.front / back
    {
        let mut stmt = tx.prepare(
            "SELECT id, front, back FROM review_card WHERE front LIKE '%cite:%' OR back LIKE '%cite:%'",
        )?;
        let rows: Vec<(String, String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        for (rc_id, front, back) in rows {
            let new_front = rewrite_cite_tokens(&front, chunk_id_map);
            let new_back = rewrite_cite_tokens(&back, chunk_id_map);
            if new_front.is_some() || new_back.is_some() {
                tx.execute(
                    "UPDATE review_card SET front = ?1, back = ?2 WHERE id = ?3",
                    params![new_front.unwrap_or(front), new_back.unwrap_or(back), rc_id],
                )?;
            }
        }
    }

    // 5. question.stem / explanation
    {
        let mut stmt = tx.prepare(
            "SELECT id, stem, explanation FROM question WHERE stem LIKE '%cite:%' OR explanation LIKE '%cite:%'",
        )?;
        let rows: Vec<(String, String, Option<String>)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        for (q_id, stem, explanation) in rows {
            let new_stem = rewrite_cite_tokens(&stem, chunk_id_map);
            let new_expl = explanation
                .as_deref()
                .and_then(|e| rewrite_cite_tokens(e, chunk_id_map));
            if new_stem.is_some() || new_expl.is_some() {
                tx.execute(
                    "UPDATE question SET stem = ?1, explanation = ?2 WHERE id = ?3",
                    params![new_stem.unwrap_or(stem), new_expl.or(explanation), q_id],
                )?;
            }
        }
    }

    // 6. mistake (stem, error_reason, diagnosis, notes, flawed_rule, invariant_rule)
    {
        type MistakeRow = (
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        );
        let mut stmt = tx.prepare(
            "SELECT id, stem, error_reason, diagnosis, notes, flawed_rule, invariant_rule
             FROM mistake
             WHERE stem LIKE '%cite:%'
                OR error_reason LIKE '%cite:%'
                OR diagnosis LIKE '%cite:%'
                OR notes LIKE '%cite:%'
                OR flawed_rule LIKE '%cite:%'
                OR invariant_rule LIKE '%cite:%'",
        )?;
        let rows: Vec<MistakeRow> = stmt
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for (m_id, stem, reason, diag, notes, flawed, invariant) in rows {
            let new_stem = rewrite_cite_tokens(&stem, chunk_id_map);
            let new_reason = reason
                .as_deref()
                .and_then(|s| rewrite_cite_tokens(s, chunk_id_map));
            let new_diag = diag
                .as_deref()
                .and_then(|s| rewrite_cite_tokens(s, chunk_id_map));
            let new_notes = notes
                .as_deref()
                .and_then(|s| rewrite_cite_tokens(s, chunk_id_map));
            let new_flawed = flawed
                .as_deref()
                .and_then(|s| rewrite_cite_tokens(s, chunk_id_map));
            let new_invariant = invariant
                .as_deref()
                .and_then(|s| rewrite_cite_tokens(s, chunk_id_map));
            if new_stem.is_some()
                || new_reason.is_some()
                || new_diag.is_some()
                || new_notes.is_some()
                || new_flawed.is_some()
                || new_invariant.is_some()
            {
                tx.execute(
                    "UPDATE mistake
                     SET stem = ?1, error_reason = ?2, diagnosis = ?3,
                         notes = ?4, flawed_rule = ?5, invariant_rule = ?6
                     WHERE id = ?7",
                    params![
                        new_stem.unwrap_or(stem),
                        new_reason.or(reason),
                        new_diag.or(diag),
                        new_notes.or(notes),
                        new_flawed.or(flawed),
                        new_invariant.or(invariant),
                        m_id
                    ],
                )?;
            }
        }
    }
    Ok(())
}

// Bind the cache tuple to one committed, purely local root. The provenance
// marker is private to material_cache and never copied into Material.
fn cache_marker(meta: impl Serialize, blob: &[u8], rev: &str) -> AppResult<String> {
    let digest = Sha256::new().chain_update(serde_json::to_vec(&meta)?)
        .chain_update(blob).chain_update(rev).finalize();
    Ok(format!("local-v2:{rev}:{digest:x}"))
}

struct CachedMaterialRecord {
    source: Option<SourceManifest>,
    kind: String,
    page_count: i32,
    lang: Option<String>,
    vision_used: bool,
    vision_skipped_reason: Option<String>,
    warnings_json: String,
    text_content: Option<String>,
    sections: Vec<SectionRow>,
    chunks: Vec<ChunkRow>,
    embeddings_blob: Vec<u8>,
    slides: Vec<CachedSlide>,
}

fn load_material_cache(conn: &Connection, sha256: &str) -> AppResult<Option<CachedMaterialRecord>> {
    type CacheTuple = (
        String,
        i32,
        Option<String>,
        i64,
        Option<String>,
        String,
        Option<String>,
        String,
        String,
        Vec<u8>,
        String,
    );
    let row: Option<CacheTuple> = conn
        .query_row(
            "SELECT kind, page_count, lang, vision_used, vision_skipped_reason, warnings_json,
                    text_content, sections_json, chunks_json, embeddings_blob, slides_json
             FROM material_cache
             WHERE sha256 = ?1",
            [sha256],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    r.get(10)?,
                ))
            },
        )
        .optional()?;

    let Some((
        kind,
        page_count,
        lang,
        vision_used,
        vision_skipped_reason,
        warnings_json,
        text_content,
        sections_json,
        chunks_json,
        embeddings_blob,
        slides_json,
    )) = row
    else {
        return Ok(None);
    };

    let Some(marker) = vision_skipped_reason.filter(|s| s.starts_with("local-v2:")) else {
        return Ok(None);
    };
    let rev = marker.split(':').nth(1).unwrap_or_default();
    let sections: Vec<SectionRow> = serde_json::from_str(&sections_json)?;
    let chunks: Vec<ChunkRow> = serde_json::from_str(&chunks_json)?;
    let slides: Vec<CachedSlide> = serde_json::from_str(&slides_json)?;
    let source = if matches!(kind.as_str(), "pdf" | "pptx" | "ppt") {
        Some(source_store::load_root(conn, sha256, rev, &sections, &chunks)?)
    } else {
        None
    };
    let expected = cache_marker((sha256, &kind, page_count, &lang, &warnings_json,
        &text_content, &sections_json, &chunks_json, &slides_json, &source), &embeddings_blob, rev)?;
    if vision_used != 0 || marker != expected {
        return Ok(None);
    }

    // Ensure embedding blob matches chunk count * 1024 * 4 bytes and slide files still exist
    let expected_blob_len = chunks.len() * EMBEDDING_DIM * 4;
    if embeddings_blob.len() != expected_blob_len {
        return Ok(None);
    }
    if slides
        .iter()
        .any(|s| !s.image_path.is_empty() && !Path::new(&s.image_path).is_file())
    {
        return Ok(None);
    }

    Ok(Some(CachedMaterialRecord {
        source,
        kind,
        page_count,
        lang,
        vision_used: false,
        vision_skipped_reason: None,
        warnings_json,
        text_content,
        sections,
        chunks,
        embeddings_blob,
        slides,
    }))
}

fn collect_slides_from_section(sec: &DocSection, map: &mut HashMap<i32, SlideImage>) {
    for block in &sec.blocks {
        let page = block.page.max(1);
        if let Some(ref slide_img) = block.slide_image_path
            && !slide_img.trim().is_empty()
        {
            let entry = map.entry(page).or_insert_with(|| SlideImage {
                page,
                image_path: slide_img.clone(),
                notes: None,
            });
            if entry.image_path.is_empty() {
                entry.image_path = slide_img.clone();
            }
        }
        if block.block_type == "notes"
            && let Some(ref note_txt) = block.text
        {
            let trimmed = note_txt.trim();
            if !trimmed.is_empty() {
                let entry = map.entry(page).or_insert_with(|| SlideImage {
                    page,
                    image_path: String::new(),
                    notes: None,
                });
                match entry.notes {
                    Some(ref mut existing) => {
                        existing.push('\n');
                        existing.push_str(trimmed);
                    }
                    None => entry.notes = Some(trimmed.to_string()),
                }
            }
        }
    }
    for child in &sec.children {
        collect_slides_from_section(child, map);
    }
}

fn collect_slides(doctree: &DocTree) -> Vec<SlideImage> {
    let mut by_page: HashMap<i32, SlideImage> = HashMap::new();
    for sec in &doctree.sections {
        collect_slides_from_section(sec, &mut by_page);
    }
    let mut slides: Vec<SlideImage> = by_page
        .into_values()
        .filter(|s| !s.image_path.trim().is_empty())
        .collect();
    slides.sort_by_key(|s| s.page);
    slides
}

fn append_section_text(sec: &DocSection, out: &mut String) {
    if !sec.title.trim().is_empty() {
        let hashes = "#".repeat(sec.level.clamp(1, 6) as usize);
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        let _ = write!(out, "{hashes} {}", sec.title.trim());
    }
    for block in &sec.blocks {
        if let Some(ref txt) = block.text {
            let trimmed = txt.trim();
            if !trimmed.is_empty() {
                if !out.is_empty() {
                    out.push_str("\n\n");
                }
                out.push_str(trimmed);
            }
        }
    }
    for child in &sec.children {
        append_section_text(child, out);
    }
}

fn build_text_content(doctree: &DocTree) -> Option<String> {
    let mut out = String::new();
    for sec in &doctree.sections {
        append_section_text(sec, &mut out);
    }
    if out.trim().is_empty() {
        None
    } else {
        Some(out)
    }
}

fn remove_import_files(dest_file: Option<&Path>, asset_dir: Option<&Path>) {
    if let Some(file) = dest_file
        && file.exists()
    {
        let _ = std::fs::remove_file(file);
    }
    if let Some(dir) = asset_dir
        && dir.exists()
    {
        let _ = std::fs::remove_dir_all(dir);
    }
}

struct SupersededFiles {
    file_path: String,
    slide_paths: Vec<String>,
}

fn remove_superseded_files(old: &SupersededFiles, new_dest_file: &Path) {
    let Some(root) = new_dest_file.parent() else { return };
    let old_file = Path::new(&old.file_path);
    if old_file.parent() == Some(root) && old_file != new_dest_file && super::managed_path(root, old_file) {
        let _ = std::fs::remove_file(old_file);
    }
    for slide_path in &old.slide_paths {
        let p = Path::new(slide_path);
        if !super::managed_slide(root, p) {
            continue;
        }
        if p.exists() {
            let _ = std::fs::remove_file(p);
        }
        if let Some(slides_dir) = p.parent().filter(|d| super::managed_path(root, d)) {
            let _ = std::fs::remove_dir(slides_dir);
            if let Some(asset_dir) = slides_dir.parent().filter(|d| super::managed_path(root, d)) {
                let _ = std::fs::remove_dir(asset_dir);
            }
        }
    }
    let old_asset_dir = old_file.with_extension("");
    let new_asset_dir = new_dest_file.with_extension("");
    if old_file.parent() == new_dest_file.parent()
        && old_asset_dir != new_asset_dir
        && old_asset_dir.is_dir()
        && super::managed_path(root, &old_asset_dir)
    {
        // Older revisions may still own figures inside this directory.
        let _ = std::fs::remove_dir(&old_asset_dir);
    }
}

/// PowerPoint exports commonly put a slide counter in the PDF title field.
/// A real title such as "Slide 1: Logic" must still win over the filename.
fn is_slide_counter(title: &str) -> bool {
    let normalized = title.trim().to_ascii_lowercase();
    ["幻灯片", "投影片", "幻燈片", "slide"].iter().any(|prefix| {
        normalized.strip_prefix(prefix).is_some_and(|suffix| {
            let number = suffix.trim();
            !number.is_empty() && number.chars().all(|c| c.is_ascii_digit() || ('０'..='９').contains(&c))
        })
    })
}

fn normalize_doctree_run_id_titles(doctree: &mut DocTree, run_id: &str, file_stem: &str) {
    if doctree.title.trim().is_empty() || doctree.title.trim() == run_id || is_slide_counter(&doctree.title) {
        doctree.title = file_stem.to_string();
    }
    fn normalize_sections(sections: &mut [DocSection], run_id: &str, file_stem: &str) {
        for sec in sections {
            if sec.title.trim().is_empty() || sec.title.trim() == run_id {
                sec.title = file_stem.to_string();
            }
            normalize_sections(&mut sec.children, run_id, file_stem);
        }
    }
    normalize_sections(&mut doctree.sections, run_id, file_stem);
}

fn cleanup_failed_import(
    conn: &mut Connection,
    material_id: Option<&str>,
    created_implicit_course_id: Option<&str>,
    dest_file: Option<&Path>,
    asset_dir: Option<&Path>,
) {
    let now = now_millis();
    let mut keep_dest_file_for_reindex = false;
    if let Some(mid) = material_id {
        if created_implicit_course_id.is_some() {
            let _ = conn.execute(
                "UPDATE material SET parse_status = 'failed', deleted_at = ?2, updated_at = ?2 WHERE id = ?1",
                params![mid, now],
            );
        } else if let Ok(changed) = conn.execute(
            "UPDATE material SET parse_status = 'failed', updated_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
            params![mid, now],
        ) {
            keep_dest_file_for_reindex = changed > 0;
        }
    }
    if let Some(cid) = created_implicit_course_id {
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM material WHERE course_id = ?1 AND deleted_at IS NULL",
                [cid],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if count == 0 {
            let _ = conn.execute(
                "UPDATE course SET deleted_at = ?2, updated_at = ?2 WHERE id = ?1 AND is_implicit = 1",
                params![cid, now],
            );
        }
    }
    if keep_dest_file_for_reindex {
        remove_import_files(None, asset_dir);
    } else {
        remove_import_files(dest_file, asset_dir);
    }
}

struct CacheHydrationParams<'a> {
    material_id: &'a str,
    existing_material: Option<&'a Material>,
    requested_course_id: Option<&'a str>,
    title: &'a str,
    dest_file_path: &'a Path,
    sha256: &'a str,
    cache: CachedMaterialRecord,
    slides_dir: &'a Path,
}

fn hydrate_from_cache(
    conn: &mut Connection,
    req: CacheHydrationParams<'_>,
) -> AppResult<Material> {
    let now = now_millis();
    let cache = req.cache;

    let mut copied_slides = Vec::with_capacity(cache.slides.len());
    if !cache.slides.is_empty() {
        std::fs::create_dir_all(req.slides_dir)?;
        for slide in &cache.slides {
            let src = Path::new(&slide.image_path);
            let file_name = src
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("slide.png");
            let dest = req.slides_dir.join(file_name);
            std::fs::copy(src, &dest)?;
            copied_slides.push(SlideImage {
                page: slide.page,
                image_path: dest.to_string_lossy().into_owned(),
                notes: slide.notes.clone(),
            });
        }
    }

    let target_material_id_preview = req
        .existing_material
        .map(|m| m.id.clone())
        .unwrap_or_else(|| req.material_id.to_string());

    let mut sec_id_map: HashMap<String, String> = HashMap::with_capacity(cache.sections.len());
    for sec in &cache.sections {
        sec_id_map.insert(sec.id.clone(), Uuid::now_v7().to_string());
    }

    let mut prepared_sections: Vec<SectionRow> = Vec::with_capacity(cache.sections.len());
    for sec in &cache.sections {
        let new_sec_id = sec_id_map
            .get(&sec.id)
            .cloned()
            .unwrap_or_else(|| Uuid::now_v7().to_string());
        let new_parent_id = sec
            .parent_id
            .as_ref()
            .and_then(|pid| sec_id_map.get(pid).cloned());
        prepared_sections.push(SectionRow {
            id: new_sec_id,
            material_id: target_material_id_preview.clone(),
            parent_id: new_parent_id,
            ord: sec.ord,
            level: sec.level,
            title: sec.title.clone(),
            page_start: sec.page_start,
            page_end: sec.page_end,
        });
    }

    let mut prepared_chunks: Vec<ChunkRow> = Vec::with_capacity(cache.chunks.len());
    for chunk in &cache.chunks {
        let new_chunk_id = Uuid::now_v7().to_string();
        let new_sec_id = sec_id_map
            .get(&chunk.section_id)
            .cloned()
            .unwrap_or_else(|| chunk.section_id.clone());
        prepared_chunks.push(ChunkRow {
            id: new_chunk_id,
            section_id: new_sec_id,
            material_id: target_material_id_preview.clone(),
            ord: chunk.ord,
            text: chunk.text.clone(),
            page_start: chunk.page_start,
            page_end: chunk.page_end,
            bbox_json: chunk.bbox_json.clone(),
            token_count: chunk.token_count,
        });
    }

    // Precompute old -> new section/chunk similarity mappings BEFORE starting the SQLite write transaction.
    let precomputed_remap = if let Some(existing) = req.existing_material {
        let (old_sections, old_chunks) = snapshot_old_material_rows(conn, &existing.id)?;
        let plan = compute_material_remap_plan(
            &old_sections,
            &old_chunks,
            &prepared_sections,
            &prepared_chunks,
        );
        Some((old_sections, old_chunks, plan))
    } else {
        None
    };

    let tx = conn.transaction()?;

    let (target_material_id, target_course_id, old_files) = match req.existing_material {
        Some(existing) => {
            let active_state: Option<(Option<i64>, Option<i64>)> = tx
                .query_row(
                    "SELECT m.deleted_at, c.deleted_at
                     FROM material m
                     JOIN course c ON c.id = m.course_id
                     WHERE m.id = ?1",
                    [&existing.id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            match active_state {
                Some((None, None)) => {}
                _ => return Err(AppError::material_not_found(&existing.id)),
            }

            let mut old_slide_paths = Vec::new();
            {
                let mut stmt = tx.prepare(
                    "SELECT image_path FROM material_slide WHERE material_id = ?1",
                )?;
                let rows = stmt.query_map([&existing.id], |r| r.get::<_, String>(0))?;
                for r in rows {
                    old_slide_paths.push(r?);
                }
            }
            tx.execute("DELETE FROM chunk_vec WHERE material_id = ?1", [&existing.id])?;
            tx.execute(
                "DELETE FROM material_slide WHERE material_id = ?1",
                [&existing.id],
            )?;
            tx.execute(
                "UPDATE material
                 SET title = CASE WHEN EXISTS (SELECT 1 FROM kv WHERE key = ?11) THEN title ELSE ?1 END,
                     file_path = ?2, page_count = ?3, parse_status = 'ready',
                     lang = ?4, vision_used = ?5, vision_skipped_reason = ?6, warnings_json = ?7,
                     text_content = ?8, updated_at = ?9
                 WHERE id = ?10",
                params![
                    req.title,
                    req.dest_file_path.to_string_lossy().as_ref(),
                    cache.page_count,
                    cache.lang,
                    if cache.vision_used { 1i64 } else { 0i64 },
                    cache.vision_skipped_reason,
                    cache.warnings_json,
                    cache.text_content,
                    now,
                    existing.id,
                    manual_title_key(&existing.id),
                ],
            )?;
            (
                existing.id.clone(),
                existing.course_id.clone(),
                Some(SupersededFiles {
                    file_path: existing.file_path.clone(),
                    slide_paths: old_slide_paths,
                }),
            )
        }
        None => {
            let target_cid = match req.requested_course_id {
                Some(cid) => cid.to_string(),
                None => {
                    let cid = Uuid::now_v7().to_string();
                    tx.execute(
                        "INSERT INTO course (id, title, is_implicit, created_at, updated_at) VALUES (?1, ?2, 1, ?3, ?3)",
                        params![cid, req.title, now],
                    )?;
                    cid
                }
            };
            tx.execute(
                "INSERT INTO material (
                    id, course_id, kind, title, file_path, sha256, page_count, parse_status,
                    lang, vision_used, vision_skipped_reason, warnings_json, text_content, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'ready', ?8, ?9, ?10, ?11, ?12, ?13, ?13)",
                params![
                    req.material_id,
                    target_cid,
                    cache.kind,
                    req.title,
                    req.dest_file_path.to_string_lossy().as_ref(),
                    req.sha256,
                    cache.page_count,
                    cache.lang,
                    if cache.vision_used { 1i64 } else { 0i64 },
                    cache.vision_skipped_reason,
                    cache.warnings_json,
                    cache.text_content,
                    now,
                ],
            )?;
            (req.material_id.to_string(), target_cid, None)
        }
    };

    for sec in &prepared_sections {
        tx.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                sec.id,
                target_material_id,
                sec.parent_id,
                sec.ord,
                sec.level,
                sec.title,
                sec.page_start,
                sec.page_end,
            ],
        )?;
    }

    for slide in &copied_slides {
        tx.execute(
            "INSERT INTO material_slide (material_id, page, image_path, notes)
             VALUES (?1, ?2, ?3, ?4)",
            params![target_material_id, slide.page, slide.image_path, slide.notes],
        )?;
    }

    let stride = EMBEDDING_DIM * 4;
    for (idx, chunk) in prepared_chunks.iter().enumerate() {
        tx.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                chunk.id,
                chunk.section_id,
                target_material_id,
                chunk.ord,
                chunk.text,
                chunk.page_start,
                chunk.page_end,
                chunk.bbox_json,
                chunk.token_count,
            ],
        )?;

        let start = idx * stride;
        let end = start + stride;
        let emb_bytes = &cache.embeddings_blob[start..end];
        tx.execute(
            "INSERT INTO chunk_vec (chunk_id, material_id, embedding) VALUES (?1, ?2, ?3)",
            params![chunk.id, target_material_id, emb_bytes],
        )?;
    }

    if let Some((old_sections, old_chunks, remap_plan)) = precomputed_remap {
        apply_material_remap_plan_tx(&tx, &remap_plan, &prepared_sections, &prepared_chunks)?;
        for old_chk in &old_chunks {
            tx.execute("DELETE FROM chunk WHERE id = ?1", [&old_chk.id])?;
        }
        for old_sec in &old_sections {
            tx.execute("DELETE FROM section WHERE id = ?1", [&old_sec.id])?;
        }
    }

    tx.execute(
        "UPDATE course SET updated_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
        params![target_course_id, now],
    )?;

    if let Some(source) = &cache.source {
        source_store::publish_local(&tx, &target_material_id, req.sha256, source)?;
    }
    let (mat, _) = get_material(&tx, &target_material_id)?;
    tx.commit()?;

    if let Some(old_files) = old_files {
        remove_superseded_files(&old_files, req.dest_file_path);
    }

    Ok(mat)
}

pub async fn import_material<F>(
    state: &Arc<AppState>,
    path: String,
    course_id: Option<String>,
    enable_vision: Option<bool>,
    on_event: F,
) -> AppResult<Material>
where
    F: Fn(ImportEvent) + Send + Sync + 'static,
{
    let emit = Arc::new(on_event);
    let res = import_material_inner(
        state,
        path,
        course_id,
        enable_vision,
        None,
        None,
        None,
        Arc::clone(&emit),
    )
    .await;
    if let Err(ref err) = res {
        emit(ImportEvent::Error {
            code: err.code.to_string(),
            message: err.message.clone(),
        });
    }
    res
}

pub async fn reindex_material<F>(
    state: &Arc<AppState>,
    material_id: String,
    enable_vision: Option<bool>,
    on_event: F,
) -> AppResult<Material>
where
    F: Fn(ImportEvent) + Send + Sync + 'static,
{
    reparse_existing(state, material_id, enable_vision, None, on_event).await
}

/// Older imports may have searchable text but no physical pages for review.
/// Do not replace their sections, vectors, file or existing source versions.
pub async fn repair_review_source(
    state: &Arc<AppState>,
    id: String,
    sha256: String,
) -> AppResult<()> {
    reparse_existing(state, id, Some(false), Some(sha256), |_| {}).await?;
    Ok(())
}

async fn reparse_existing<F>(
    state: &Arc<AppState>,
    material_id: String,
    enable_vision: Option<bool>,
    repair_sha: Option<String>,
    on_event: F,
) -> AppResult<Material>
where
    F: Fn(ImportEvent) + Send + Sync + 'static,
{
    let emit = Arc::new(on_event);
    let (existing, path) = {
        let conn = state.db_read()?;
        let (mat, _) = get_material(&conn, &material_id)?;
        let path = super::resolve_material_file_path(&conn, &state.data_dir, &material_id)?;
        (mat, path.to_string_lossy().into_owned())
    };
    let course_id = Some(existing.course_id.clone());
    let res = import_material_inner(
        state,
        path,
        course_id,
        enable_vision,
        Some(existing.id),
        None,
        repair_sha,
        Arc::clone(&emit),
    )
    .await;
    if let Err(ref err) = res {
        emit(ImportEvent::Error {
            code: err.code.to_string(),
            message: err.message.clone(),
        });
    }
    res
}

pub(crate) async fn replace_material_from_external_path<F>(
    state: &Arc<AppState>,
    material_id: String,
    new_source_path: String,
    title_override: Option<String>,
    enable_vision: Option<bool>,
    on_event: F,
) -> AppResult<Material>
where
    F: Fn(ImportEvent) + Send + Sync + 'static,
{
    let emit = Arc::new(on_event);
    let existing = {
        let conn = state.db_read()?;
        let (mat, _) = get_material(&conn, &material_id)?;
        mat
    };
    let course_id = Some(existing.course_id.clone());
    let res = import_material_inner(
        state,
        new_source_path.clone(),
        course_id,
        enable_vision,
        Some(existing.id),
        Some((new_source_path, title_override)),
        None,
        Arc::clone(&emit),
    )
    .await;
    if let Err(ref err) = res {
        emit(ImportEvent::Error {
            code: err.code.to_string(),
            message: err.message.clone(),
        });
    }
    res
}

fn import_scope_lock_prefix(conn: &Connection, cid: &str) -> AppResult<String> {
    let raw_implicit: Option<i64> = conn
        .query_row(
            "SELECT is_implicit FROM course WHERE id = ?1 AND deleted_at IS NULL",
            [cid],
            |r| r.get(0),
        )
        .optional()?;
    match raw_implicit {
        None | Some(2) => Err(AppError::course_not_found(cid)),
        Some(1) => Ok("implicit".to_string()),
        Some(_) => Ok(format!("course:{cid}")),
    }
}

#[allow(clippy::too_many_arguments)]
async fn import_material_inner<F>(
    state: &Arc<AppState>,
    path: String,
    course_id: Option<String>,
    enable_vision: Option<bool>,
    force_existing_id: Option<String>,
    external_source_override: Option<(String, Option<String>)>,
    repair_sha: Option<String>,
    emit: Arc<F>,
) -> AppResult<Material>
where
    F: Fn(ImportEvent) + Send + Sync + 'static,
{
    let lease = Arc::new(state.begin_workspace_lease()?);
    let generation = lease.generation();

    lease
        .scope(async {
            import_material_leased(
                state,
                &lease,
                generation,
                path,
                course_id,
                enable_vision,
                force_existing_id,
                external_source_override,
                repair_sha,
                emit,
            )
            .await
        })
        .await
}

#[allow(clippy::too_many_arguments)]
async fn import_material_leased<F>(
    state: &Arc<AppState>,
    lease: &Arc<crate::state::WorkspaceLease>,
    generation: u64,
    path: String,
    course_id: Option<String>,
    _enable_vision: Option<bool>,
    force_existing_id: Option<String>,
    external_source_override: Option<(String, Option<String>)>,
    repair_sha: Option<String>,
    emit: Arc<F>,
) -> AppResult<Material>
where
    F: Fn(ImportEvent) + Send + Sync + 'static,
{
    let requested_course_id = course_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let begin_stage = |stage: &str| {
        emit(ImportEvent::Progress {
            stage: stage.to_owned(),
            done: 0,
            // No measured work units yet. The UI shows an indeterminate bar.
            total: 0,
        });
    };
    begin_stage("hashing");
    let (lock_key, locked_sha) = if let Some(ref existing_id) = force_existing_id {
        let conn = state.db_read()?;
        let (mat, _) = get_material(&conn, existing_id)?;
        let scope_key = import_scope_lock_prefix(&conn, &mat.course_id)?;
        (format!("{scope_key}:existing:{}", mat.id), None)
    } else {
        let src_path_pre = PathBuf::from(path.trim());
        if !src_path_pre.is_file() {
            return Err(AppError::file_not_found(&path));
        }
        let ext_pre = src_path_pre
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let _ = MaterialKind::from_extension(&ext_pre)?;

        let scope_key = if let Some(ref cid) = requested_course_id {
            let conn = state.db_read()?;
            import_scope_lock_prefix(&conn, cid)?
        } else {
            "implicit".to_string()
        };

        let pre_sha256 = source_sha256(&src_path_pre).await?;
        (format!("{scope_key}:{pre_sha256}"), Some(pre_sha256))
    };

    let _import_guard = acquire_import_lock(state, &lock_key).await?;
    if lease.is_cancelled() {
        return Err(AppError::cancelled("Workspace restore in progress"));
    }

    let mut base_revision = None;
    let force_existing = if let Some(ref existing_id) = force_existing_id {
        let conn = state.db_read()?;
        let (mat, _) = get_material(&conn, existing_id)?;
        base_revision = source_store::current(&conn, existing_id)?;
        if let Some(expected) = &repair_sha {
            check_source_sha(&mat.sha256, expected)?;
            if mat.parse_status != ParseStatus::Ready
                || !matches!(mat.kind, MaterialKind::Pdf | MaterialKind::Ppt | MaterialKind::Pptx)
                || base_revision.is_some()
            {
                return Err(AppError::new("review_source_stale", "Expected an unindexed source"));
            }
            super::resolve_material_file_path(&conn, &state.data_dir, existing_id)?;
        }
        Some(mat)
    } else {
        None
    };

    let effective_path = if let Some((ref override_path, _)) = external_source_override {
        override_path.as_str()
    } else {
        force_existing
            .as_ref()
            .map(|m| m.file_path.as_str())
            .unwrap_or(path.as_str())
    };
    let src_path = PathBuf::from(effective_path.trim());
    if !src_path.is_file() {
        return Err(AppError::file_not_found(effective_path));
    }

    let ext = src_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let kind = MaterialKind::from_extension(&ext)?;

    let file_stem = external_source_override
        .as_ref()
        .and_then(|(_, title_opt)| title_opt.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            force_existing
                .as_ref()
                .map(|m| m.title.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| {
            src_path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Untitled")
                .to_string()
        });

    if let Some(ref cid) = requested_course_id {
        let conn = state.db_read()?;
        let _ = get_course(&conn, cid)?;
    }

    let sha256 = match locked_sha {
        Some(sha) => sha,
        None => source_sha256(&src_path).await?,
    };
    if let Some(expected) = &repair_sha {
        check_source_sha(&sha256, expected)?;
    }

    let mut upgrading_existing: Option<Material> = force_existing;

    // 1. Check active duplicate in target scope (skip when explicitly re-indexing an existing material)
    if upgrading_existing.is_none() {
        let existing_opt = {
            let conn = state.db_read()?;
            find_active_duplicate(&conn, requested_course_id.as_deref(), &sha256)?
        };
        if let Some(mut existing) = existing_opt {
            // The duplicate path returns without copying. Verify the input
            // still matches the lock before touching even the display title.
            check_source_sha(&source_sha256(&src_path).await?, &sha256)?;
            // Re-selecting an older import supplies the original filename again.
            // The duplicate lookup already verified both the course and content hash.
            if is_slide_counter(&existing.title) && !is_slide_counter(&file_stem) {
                let conn = state.db_write_in_generation(generation)?;
                conn.execute(
                    "UPDATE material SET title = ?1, updated_at = ?2
                     WHERE id = ?3 AND title = ?4 AND deleted_at IS NULL
                       AND NOT EXISTS (SELECT 1 FROM kv WHERE key = ?5)",
                    params![file_stem, now_millis(), existing.id, existing.title, manual_title_key(&existing.id)],
                )?;
                existing = get_material(&conn, &existing.id)?.0;
            }
            emit(ImportEvent::Deduplicated {
                material_id: existing.id.clone(),
            });
            emit(ImportEvent::Ready {
                material: existing.clone(),
            });
            return Ok(existing);
        } else {
            // Repair an incomplete/failed duplicate in-place instead of leaving a broken row behind.
            let stale_opt = {
                let conn = state.db_read()?;
                find_incomplete_duplicate(&conn, requested_course_id.as_deref(), &sha256)?
            };
            if let Some(stale) = stale_opt {
                base_revision = source_store::current(&*state.db_read()?, &stale.id)?;
                upgrading_existing = Some(stale);
            }
        }
    }

    // 2. Check material_cache by sha256
    // A text-only run must not inherit cached OCR or vectors, or overwrite
    // another course's complete cache with an incomplete embedding blob.
    let lexical_only = state.sidecar.lexical_only();
    // Both full reindex and review-only repair target an existing material.
    let cached = if !lexical_only && upgrading_existing.is_none() {
        let conn = state.db_read()?;
        load_material_cache(&conn, &sha256).ok().flatten().filter(|c| c.kind == kind.as_str())
    } else {
        None
    };

    // Both hydration and a fresh parse must consume exactly the bytes used
    // for the lock and cache key. Never retry an input conflict as a cache miss.
    let run_id = Uuid::now_v7().to_string();
    let materials_dir = state.data_dir.join("materials");
    let asset_dir = materials_dir.join(&run_id);
    let slides_out_dir = asset_dir.join("slides");
    let dest_file = materials_dir.join(format!("{run_id}.{ext}"));
    std::fs::create_dir_all(&materials_dir)?;
    copy_verified_source(&src_path, &dest_file, &sha256).await?;

    if let Some(mut cached) = cached {
        begin_stage("saving");
        let hydrate_res: AppResult<Material> = (|| {
            if let Some(source) = &mut cached.source {
                source_store::store_images(&state.data_dir, &run_id, source, None)?;
            }
            let mut conn = state.db_write_in_generation(generation)?;
            hydrate_from_cache(
                &mut conn,
                CacheHydrationParams {
                    material_id: &run_id,
                    existing_material: None,
                    requested_course_id: requested_course_id.as_deref(),
                    title: &file_stem,
                    dest_file_path: &dest_file,
                    sha256: &sha256,
                    cache: cached,
                    slides_dir: &slides_out_dir,
                },
            )
        })();

        if let Ok(mat) = hydrate_res {
            emit(ImportEvent::Deduplicated { material_id: mat.id.clone() });
            emit(ImportEvent::Ready { material: mat.clone() });
            return Ok(mat);
        }
        remove_import_files(None, Some(&asset_dir));
        if let Err(err) = state.db_write_in_generation(generation) {
            remove_import_files(Some(&dest_file), None);
            return Err(err);
        }
    }

    // 3. A missing or inconsistent local cache requires a fresh parse.
    let target_material_id = upgrading_existing
        .as_ref()
        .map(|m| m.id.clone())
        .unwrap_or_else(|| run_id.clone());
    let is_slides_kind = matches!(kind, MaterialKind::Pptx | MaterialKind::Ppt);
    let managed = is_slides_kind || kind == MaterialKind::Pdf;
    let staging = asset_dir.join(".review-staging");

    let init_res: AppResult<(String, Option<String>)> = (|| {
        if managed {
            std::fs::create_dir(&asset_dir)?;
            std::fs::create_dir(&staging)?;
        }
        if is_slides_kind {
            std::fs::create_dir_all(&slides_out_dir)?;
        }
        if let Some(ref existing) = upgrading_existing {
            return Ok((existing.course_id.clone(), None));
        }

        let mut conn = state.db_write_in_generation(generation)?;
        let now = now_millis();
        let tx = conn.transaction()?;
        let (cid, implicit_cid) = match requested_course_id {
            Some(cid) => (cid, None),
            None => {
                let cid = Uuid::now_v7().to_string();
                tx.execute(
                    "INSERT INTO course (id, title, is_implicit, created_at, updated_at) VALUES (?1, ?2, 1, ?3, ?3)",
                    params![cid, file_stem, now],
                )?;
                (cid.clone(), Some(cid))
            }
        };

        tx.execute(
            "INSERT INTO material (
                id, course_id, kind, title, file_path, sha256, page_count, parse_status,
                warnings_json, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, 'parsing', '[]', ?7, ?7)",
            params![
                target_material_id,
                cid,
                kind.as_str(),
                file_stem,
                dest_file.to_string_lossy().as_ref(),
                sha256,
                now
            ],
        )?;
        tx.commit()?;
        Ok((cid, implicit_cid))
    })();

    let (target_course_id, created_implicit_course_id) = match init_res {
        Ok(ids) => ids,
        Err(err) => {
            remove_import_files(Some(&dest_file), Some(&asset_dir));
            return Err(err);
        }
    };
    let db_mat_id_for_cleanup = if upgrading_existing.is_none() {
        Some(target_material_id.as_str())
    } else {
        None
    };

    begin_stage("parse");

    let (prog_tx, mut prog_rx) = mpsc::unbounded_channel::<SidecarProgress>();
    let emit_prog = Arc::clone(&emit);
    let state_prog = Arc::clone(state);
    let mat_id_prog = if upgrading_existing.is_none() {
        Some(target_material_id.clone())
    } else {
        None
    };

    let prog_task = tokio::spawn(async move {
        let mut switched_to_ocr = false;
        let mut last_parse = None;
        while let Some(prog) = prog_rx.recv().await {
            // Keep page counts exact at both ends. On text-heavy books the
            // parser can produce hundreds of updates per second.
            if prog.stage == "parse" {
                let now = std::time::Instant::now();
                if prog.total > 32 && prog.done > 0 && prog.done < prog.total
                    && last_parse.is_some_and(|at| now.duration_since(at).as_millis() < 80)
                {
                    continue;
                }
                last_parse = Some(now);
            }
            if prog.stage == "ocr" && !switched_to_ocr {
                switched_to_ocr = true;
                if let Some(ref mid) = mat_id_prog
                    && let Ok(conn) = state_prog.db_write_in_generation(generation)
                {
                    let _ = conn.execute(
                        "UPDATE material SET parse_status = 'ocr', updated_at = ?2 WHERE id = ?1",
                        params![mid, now_millis()],
                    );
                }
            }
            emit_prog(ImportEvent::Progress {
                stage: prog.stage,
                done: prog.done,
                total: prog.total,
            });
        }
    });

    let ocr_staging_temp = if kind == MaterialKind::Pdf && !lexical_only {
        tempfile::tempdir().ok()
    } else {
        None
    };

    let parse_params = ParseParams {
        path: dest_file.to_string_lossy().into_owned(),
        kind: Some(kind.as_str().to_string()),
        ocr: Some(if lexical_only { "off" } else { "auto" }.to_string()),
        // A repair extracts physical pages, leaving the reader's slide previews alone.
        render_slides: Some(is_slides_kind && repair_sha.is_none()),
        slides_out_dir: if is_slides_kind {
            Some(slides_out_dir.to_string_lossy().into_owned())
        } else {
            None
        },
        images_out_dir: managed.then(|| staging.to_string_lossy().into_owned()),
        ocr_staging_dir: ocr_staging_temp
            .as_ref()
            .map(|d| d.path().to_string_lossy().into_owned()),
        title_hint: Some(file_stem.clone()),
    };

    let parse_res: AppResult<crate::sidecar::ParseResponse> = if kind == MaterialKind::Pdf {
        state
            .sidecar
            .parse_with_pending_ocr(parse_params, Some(prog_tx))
            .await
    } else {
        let pp = parse_params;
        let ptx = prog_tx;
        tokio::task::spawn_blocking(move || {
            crate::parsers::parse_non_pdf_document(&pp, |stage, done, total| {
                let _ = ptx.send(SidecarProgress {
                    id: 0,
                    stage: stage.to_string(),
                    done,
                    total,
                });
            })
            .map(|doctree| crate::sidecar::ParseResponse {
                doctree,
                pending_ocr_pages: Vec::new(),
            })
        })
        .await
        .map_err(|e| AppError::parse_failed(format!("Non-PDF parser worker failed: {e}")))?
    };
    let _ = prog_task.await;

    let parse_res = if managed && parse_res.is_ok() {
        // Validating original figures decodes each bitmap. Do not tie up
        // an async runtime worker while reading and verifying a large deck.
        // Retain the workspace lease even if the caller goes away.
        begin_stage("images");
        let worker = Arc::clone(lease);
        let data_dir = state.data_dir.clone();
        let run_id = run_id.clone();
        let asset_dir = asset_dir.clone();
        let is_pdf = kind == MaterialKind::Pdf;
        let replacing = base_revision.is_some();
        tokio::task::spawn_blocking(move || worker.scope_sync(|| {
            let mut parsed = parse_res?;
            let mut source = None;
            if is_pdf && !staging.join("source-v1.json").try_exists()? {
                if replacing {
                    return Err(AppError::new("sidecar_version_mismatch", "Missing source manifest"));
                }
                parsed.doctree.warnings.push("sidecar_version_mismatch".into());
            } else {
                let mut manifest = crate::sidecar::read_source_manifest(&staging)?;
                if manifest.pages.iter().filter(|p| p.reader_page.is_some()).count() != parsed.doctree.page_count as usize {
                    return Err(AppError::parse_failed("Inconsistent source page count"));
                }
                source_store::store_images(&data_dir, &run_id, &mut manifest, Some(&staging))?;
                source = Some(manifest);
            }
            std::fs::remove_dir_all(&staging)?;
            // A text-only PDF owns no persistent assets.
            if !is_slides_kind {
                let _ = std::fs::remove_dir(&asset_dir);
            }
            Ok((parsed, source))
        }))
        .await
        .unwrap_or_else(|e| Err(AppError::parse_failed(format!("Source validation worker failed: {e}"))))
    } else {
        parse_res.map(|parsed| (parsed, None))
    };

    let (mut doctree, pending_ocr_pages, mut source) = match parse_res {
        Ok((mut parsed, source)) => {
            normalize_doctree_run_id_titles(&mut parsed.doctree, &run_id, &file_stem);
            (parsed.doctree, parsed.pending_ocr_pages, source)
        }
        Err(err) => {
            if let Ok(mut conn) = state.db_write_in_generation(generation) {
                cleanup_failed_import(
                    &mut conn,
                    db_mat_id_for_cleanup,
                    created_implicit_course_id.as_deref(),
                    Some(&dest_file),
                    Some(&asset_dir),
                );
            } else {
                remove_import_files(Some(&dest_file), Some(&asset_dir));
            }
            return Err(err);
        }
    };

    if lease.is_cancelled() {
        if let Ok(mut conn) = state.db_write_in_generation(generation) {
            cleanup_failed_import(
                &mut conn,
                db_mat_id_for_cleanup,
                created_implicit_course_id.as_deref(),
                Some(&dest_file),
                Some(&asset_dir),
            );
        } else {
            remove_import_files(Some(&dest_file), Some(&asset_dir));
        }
        return Err(AppError::cancelled("Workspace restore in progress"));
    }

    if !lexical_only && !pending_ocr_pages.is_empty() {
        if upgrading_existing.is_none()
            && let Ok(conn) = state.db_write_in_generation(generation)
        {
            let _ = conn.execute(
                "UPDATE material SET parse_status = 'ocr', updated_at = ?2 WHERE id = ?1",
                params![target_material_id, now_millis()],
            );
        }
        let ocr_total = pending_ocr_pages.len() as u64;
        emit(ImportEvent::Progress {
            stage: "ocr".to_string(),
            done: 0,
            total: ocr_total,
        });
        let mut recognized_pages = Vec::with_capacity(pending_ocr_pages.len());
        let mut ocr_unavailable_logged = false;
        for (idx, pending) in pending_ocr_pages.into_iter().enumerate() {
            let img_path = PathBuf::from(&pending.image_path);
            let page = source.as_mut().and_then(|m| m.pages.iter_mut()
                .find(|p| p.reader_page == Some(pending.page as i32)));
            match crate::ocr::recognize_import_page(state, &img_path, pending.page, false)
                .await
            {
                Ok(ocr_out) => {
                    if let Some(p) = page {
                        if pending.replace_native_garbled {
                            p.text.clear();
                        }
                        if !p.text.is_empty() && !ocr_out.text.is_empty() {
                            p.text.push_str("\n\n");
                        }
                        p.text.push_str(&ocr_out.text);
                    }
                    recognized_pages.push((pending, ocr_out));
                }
                Err(_) => {
                    if let Some(p) = page {
                        p.warnings.push("ocr_unavailable".into());
                    }
                    doctree.warnings.push(format!("ocr_unavailable:{}", pending.page));
                    if !ocr_unavailable_logged {
                        log::warn!("Host OCR skipped scanned PDF page {}", pending.page);
                        doctree
                            .warnings
                            .push("ocr_unavailable_skipped_scanned_pages".to_string());
                        ocr_unavailable_logged = true;
                    }
                }
            }
            emit(ImportEvent::Progress {
                stage: "ocr".to_string(),
                done: (idx + 1) as u64,
                total: ocr_total,
            });
        }
        if !recognized_pages.is_empty()
            && let Ok(mut dt_val) = serde_json::to_value(&doctree)
        {
            crate::ocr::inject_pdf_ocr_pages(&mut dt_val, &recognized_pages);
            if let Ok(updated_dt) = serde_json::from_value::<DocTree>(dt_val) {
                doctree = updated_dt;
            }
        }
    }
    drop(ocr_staging_temp);

    if repair_sha.is_some() {
        // Only the new figures and the rs_* rows belong to this repair.
        // Reuse the reader's section and chunk IDs when linking the pages.
        let result = (|| {
            let mut conn = state.db_write_in_generation(generation)?;
            let tx = conn.transaction()?;
            source_store::verify_base(&tx, &target_material_id, &target_course_id, &None)?;
            let (mat, _) = get_material(&tx, &target_material_id)?;
            check_source_sha(&mat.sha256, &sha256)?;
            let manifest = source.as_ref().filter(|_| {
                mat.parse_status == ParseStatus::Ready && mat.kind == kind
                    && mat.page_count > 0 && mat.page_count == doctree.page_count
            }).ok_or_else(|| AppError::new("review_index_mismatch", "Page mapping changed"))?;
            source_store::publish_local(&tx, &target_material_id, &sha256, manifest)?;
            tx.commit()?;
            Ok(mat)
        })();
        if result.is_ok() {
            remove_import_files(Some(&dest_file), Some(&slides_out_dir));
            let _ = std::fs::remove_dir(&asset_dir);
        } else {
            remove_import_files(Some(&dest_file), Some(&asset_dir));
        }
        return result;
    }

    let warnings = doctree.warnings.clone();

    // Structural chunking
    begin_stage("chunking");
    let (sections, chunks) = chunker::chunk_doctree_default(&target_material_id, &doctree);

    // Embedding
    if !lexical_only && upgrading_existing.is_none()
        && let Ok(conn) = state.db_write_in_generation(generation)
    {
        let _ = conn.execute(
            "UPDATE material SET parse_status = 'embedding', updated_at = ?2 WHERE id = ?1",
            params![target_material_id, now_millis()],
        );
    }

    let to_embed = if lexical_only { &[][..] } else { chunks.as_slice() };
    let total_chunks = to_embed.len() as u64;
    if !lexical_only {
        emit(ImportEvent::Progress {
            stage: "embedding".to_string(),
            done: 0,
            total: total_chunks,
        });
    }

    let mut all_embeddings: Vec<Vec<f32>> = Vec::with_capacity(to_embed.len());
    for batch in to_embed.chunks(EMBED_BATCH_SIZE) {
        if lease.is_cancelled() {
            if let Ok(mut conn) = state.db_write_in_generation(generation) {
                cleanup_failed_import(
                    &mut conn,
                    db_mat_id_for_cleanup,
                    created_implicit_course_id.as_deref(),
                    Some(&dest_file),
                    Some(&asset_dir),
                );
            } else {
                remove_import_files(Some(&dest_file), Some(&asset_dir));
            }
            return Err(AppError::cancelled("Workspace restore in progress"));
        }
        let texts: Vec<String> = batch.iter().map(|c| c.text.clone()).collect();
        let embed_res = state
            .sidecar
            .embed(EmbedParams {
                texts,
                batch_size: Some(EMBED_BATCH_SIZE),
            })
            .await;

        let resp = match embed_res {
            Ok(r) => r,
            Err(err) => {
                if let Ok(mut conn) = state.db_write_in_generation(generation) {
                    cleanup_failed_import(
                        &mut conn,
                        db_mat_id_for_cleanup,
                        created_implicit_course_id.as_deref(),
                        Some(&dest_file),
                        Some(&asset_dir),
                    );
                } else {
                    remove_import_files(Some(&dest_file), Some(&asset_dir));
                }
                return Err(err);
            }
        };

        if resp.embeddings.len() != batch.len()
            || resp.embeddings.iter().any(|v| v.len() != EMBEDDING_DIM)
        {
            let err = AppError::embed_failed(format!(
                "Sidecar returned {} embeddings (dim={}), expected {} embeddings of dim={EMBEDDING_DIM}",
                resp.embeddings.len(),
                resp.dim,
                batch.len()
            ));
            if let Ok(mut conn) = state.db_write_in_generation(generation) {
                cleanup_failed_import(
                    &mut conn,
                    db_mat_id_for_cleanup,
                    created_implicit_course_id.as_deref(),
                    Some(&dest_file),
                    Some(&asset_dir),
                );
            } else {
                remove_import_files(Some(&dest_file), Some(&asset_dir));
            }
            return Err(err);
        }

        all_embeddings.extend(resp.embeddings);
        emit(ImportEvent::Progress {
            stage: "embedding".to_string(),
            done: all_embeddings.len() as u64,
            total: total_chunks,
        });
    }

    begin_stage("saving");
    let slides = collect_slides(&doctree);
    let text_content = build_text_content(&doctree);
    let page_count = doctree.page_count.max(1);
    let final_title = if doctree.title.trim().is_empty() || is_slide_counter(&doctree.title) {
        file_stem.clone()
    } else {
        doctree.title.trim().to_string()
    };

    let mut embeddings_blob = Vec::with_capacity(all_embeddings.len() * EMBEDDING_DIM * 4);
    for emb in &all_embeddings {
        embeddings_blob.extend_from_slice(&f32_slice_to_le_bytes(emb));
    }

    let cached_slides: Vec<CachedSlide> = slides
        .iter()
        .map(|s| CachedSlide {
            page: s.page,
            image_path: s.image_path.clone(),
            notes: s.notes.clone(),
        })
        .collect();

    // Precompute old -> new section/chunk similarity mappings OUTSIDE state.db.lock() and BEFORE opening the SQLite write transaction.
    let precomputed_remap = if upgrading_existing.is_some() {
        let (old_sections, old_chunks) = {
            let conn = state.db_read()?;
            snapshot_old_material_rows(&conn, &target_material_id)?
        };
        let plan = compute_material_remap_plan(&old_sections, &old_chunks, &sections, &chunks);
        Some((old_sections, old_chunks, plan))
    } else {
        None
    };

    let persist_res: AppResult<(Material, Option<SupersededFiles>)> = (|| {
        let warnings_json = serde_json::to_string(&warnings)?;
        let sections_json = serde_json::to_string(&sections)?;
        let chunks_json = serde_json::to_string(&chunks)?;
        let slides_json = serde_json::to_string(&cached_slides)?;

        let mut conn = state.db_write_in_generation(generation)?;
        let now = now_millis();
        let tx = conn.transaction()?;

        source_store::verify_base(&tx, &target_material_id, &target_course_id, &base_revision)?;

        let old_files = if let Some(ref existing) = upgrading_existing {
            let mut old_slide_paths = Vec::new();
            {
                let mut stmt = tx.prepare(
                    "SELECT image_path FROM material_slide WHERE material_id = ?1",
                )?;
                let rows = stmt.query_map([&target_material_id], |r| r.get::<_, String>(0))?;
                for r in rows {
                    old_slide_paths.push(r?);
                }
            }
            tx.execute(
                "DELETE FROM chunk_vec WHERE material_id = ?1",
                [&target_material_id],
            )?;
            tx.execute(
                "DELETE FROM material_slide WHERE material_id = ?1",
                [&target_material_id],
            )?;
            Some(SupersededFiles {
                file_path: existing.file_path.clone(),
                slide_paths: old_slide_paths,
            })
        } else {
            None
        };

        for sec in &sections {
            tx.execute(
                "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    sec.id,
                    sec.material_id,
                    sec.parent_id,
                    sec.ord,
                    sec.level,
                    sec.title,
                    sec.page_start,
                    sec.page_end,
                ],
            )?;
        }

        for slide in &slides {
            tx.execute(
                "INSERT INTO material_slide (material_id, page, image_path, notes)
                 VALUES (?1, ?2, ?3, ?4)",
                params![target_material_id, slide.page, slide.image_path, slide.notes],
            )?;
        }

        for (index, chunk) in chunks.iter().enumerate() {
            tx.execute(
                "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    chunk.id,
                    chunk.section_id,
                    chunk.material_id,
                    chunk.ord,
                    chunk.text,
                    chunk.page_start,
                    chunk.page_end,
                    chunk.bbox_json,
                    chunk.token_count,
                ],
            )?;
            if !lexical_only {
                let emb_bytes = f32_slice_to_le_bytes(&all_embeddings[index]);
                tx.execute(
                    "INSERT INTO chunk_vec (chunk_id, material_id, embedding) VALUES (?1, ?2, ?3)",
                    params![chunk.id, target_material_id, emb_bytes],
                )?;
            }
        }

        if let Some((old_sections, old_chunks, remap_plan)) = precomputed_remap {
            apply_material_remap_plan_tx(&tx, &remap_plan, &sections, &chunks)?;
            for old_chk in &old_chunks {
                tx.execute("DELETE FROM chunk WHERE id = ?1", [&old_chk.id])?;
            }
            for old_sec in &old_sections {
                tx.execute("DELETE FROM section WHERE id = ?1", [&old_sec.id])?;
            }
        }

        // Parsing can outlive a rename. Consult the live marker inside this
        // transaction, never a title captured before the sidecar started.
        tx.execute(
            "UPDATE material
             SET title = CASE WHEN EXISTS (SELECT 1 FROM kv WHERE key = ?13) THEN title ELSE ?1 END,
                 file_path = ?2, sha256 = ?3, page_count = ?4, parse_status = ?5, lang = ?6,
                 vision_used = ?7, vision_skipped_reason = ?8, warnings_json = ?9,
                 text_content = ?10, updated_at = ?11
             WHERE id = ?12",
            params![
                final_title,
                dest_file.to_string_lossy().as_ref(),
                sha256,
                page_count,
                ParseStatus::Ready.as_str(),
                doctree.lang,
                0i64,
                None::<String>,
                warnings_json,
                text_content,
                now,
                target_material_id,
                manual_title_key(&target_material_id),
            ],
        )?;

        tx.execute(
            "UPDATE course SET updated_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
            params![target_course_id, now],
        )?;

        let rev = if let Some(source) = &source {
            source_store::publish_local(&tx, &target_material_id, &sha256, source)?
        } else {
            String::new()
        };
        if !lexical_only {
            let marker = cache_marker((&sha256, kind.as_str(), page_count, &doctree.lang, &warnings_json,
                &text_content, &sections_json, &chunks_json, &slides_json, &source), &embeddings_blob, &rev)?;

            tx.execute(
                "INSERT INTO material_cache (
                    sha256, kind, page_count, lang, vision_used, vision_skipped_reason, warnings_json,
                    text_content, sections_json, chunks_json, embeddings_blob, slides_json, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)
                 ON CONFLICT(sha256) DO UPDATE SET
                    kind = excluded.kind,
                    page_count = excluded.page_count,
                    lang = excluded.lang,
                    vision_used = excluded.vision_used,
                    vision_skipped_reason = excluded.vision_skipped_reason,
                    warnings_json = excluded.warnings_json,
                    text_content = excluded.text_content,
                    sections_json = excluded.sections_json,
                    chunks_json = excluded.chunks_json,
                    embeddings_blob = excluded.embeddings_blob,
                    slides_json = excluded.slides_json,
                    updated_at = excluded.updated_at",
                params![
                    sha256,
                    kind.as_str(),
                    page_count,
                    doctree.lang,
                    0i64,
                    marker,
                    warnings_json,
                    text_content,
                    sections_json,
                    chunks_json,
                    embeddings_blob,
                    slides_json,
                    now,
                ],
            )?;
        }

        let (mat, _) = get_material(&tx, &target_material_id)?;
        tx.commit()?;
        Ok((mat, old_files))
    })();

    let (material, old_files_opt) = match persist_res {
        Ok(res) => res,
        Err(err) => {
            if let Ok(mut conn) = state.db_write_in_generation(generation) {
                cleanup_failed_import(
                    &mut conn,
                    db_mat_id_for_cleanup,
                    created_implicit_course_id.as_deref(),
                    Some(&dest_file),
                    Some(&asset_dir),
                );
            } else {
                remove_import_files(Some(&dest_file), Some(&asset_dir));
            }
            return Err(err);
        }
    };

    if let Some(old_files) = old_files_opt {
        remove_superseded_files(&old_files, &dest_file);
    }

    emit(ImportEvent::Ready {
        material: material.clone(),
    });
    Ok(material)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    use futures_util::future::BoxFuture;
    use tempfile::tempdir;
    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::db::open_memory;
    use crate::materials::{
        course_create, course_list, material_delete, material_get, material_rename,
    };
    use crate::secrets::MemoryStore;
    use crate::sidecar::{
        DocBlock, DocSection, DocTree, EmbedResponse, SidecarClient, SidecarInfo,
    };

    fn mock_manifest(root: Option<&str>, count: i32, color: u8) {
        let Some(root) = root.map(Path::new) else {
            return;
        };
        std::fs::create_dir_all(root.join("figures")).unwrap();
        let figure = root.join("figures/test.png");
        image::RgbImage::from_pixel(5, 5, image::Rgb([color, 2, 3]))
            .save(figure)
            .unwrap();
        let pages:Vec<_>=(1..=count).map(|page|{
            let mut row=serde_json::json!({"page":page, "readerPage":page, "text":format!("Local {page}"),
                "hidden":false,"warnings":[],"figures":[]});
            if page==count && count>1 {
                row["figures"]=serde_json::json!([{"ord":0,"file":"figures/test.png","role":"embedded","mime":"image/png"}]);
                if count==5 {
                    row["text"]="".into();
                }
            }
            row
        }).collect();
        std::fs::write(
            root.join("source-v1.json"),
            serde_json::json!({"version":1,"pages":pages}).to_string(),
        )
        .unwrap();
    }

    struct MockSidecar {
        parse_calls: AtomicUsize,
        embed_calls: AtomicUsize,
        lexical_only: bool,
        legacy_error: bool,
    }

    impl MockSidecar {
        fn new(legacy_error: bool) -> Self {
            Self {
                parse_calls: AtomicUsize::new(0),
                embed_calls: AtomicUsize::new(0),
                lexical_only: false,
                legacy_error,
            }
        }
    }

    impl SidecarClient for MockSidecar {
        fn lexical_only(&self) -> bool { self.lexical_only }

        fn ping(&self) -> BoxFuture<'_, AppResult<SidecarInfo>> {
            Box::pin(async {
                Ok(SidecarInfo {
                    version: "0.1.0".to_string(),
                    python: "3.12.0".to_string(),
                    ..Default::default()
                })
            })
        }

        fn parse(
            &self,
            _params: ParseParams,
            progress_tx: Option<mpsc::UnboundedSender<SidecarProgress>>,
        ) -> BoxFuture<'_, AppResult<DocTree>> {
            if self.lexical_only {
                assert_eq!(_params.ocr.as_deref(), Some("off"));
            }
            let color = self.parse_calls.fetch_add(1, Ordering::SeqCst) as u8;
            let count=if _params.title_hint.as_deref()==Some("history") {4} else {3};
            mock_manifest(_params.images_out_dir.as_deref(),count,color);
            let legacy = self.legacy_error;
            Box::pin(async move {
                if legacy {
                    return Err(AppError::legacy_format_needs_libreoffice(
                        "LibreOffice is required to convert legacy .ppt/.doc",
                    ));
                }
                if let Some(tx) = progress_tx {
                    let _ = tx.send(SidecarProgress {
                        id: 1,
                        stage: "ocr".to_string(),
                        done: 1,
                        total: 1,
                    });
                }
                Ok(DocTree {
                    title: if _params.title_hint.as_deref() == Some("N4_组合逻辑电路_P2") {
                        "幻灯片 0".to_string()
                    } else if count == 4 {
                        "history".to_string()
                    } else {
                        "Eigenvalues Lecture".to_string()
                    },
                    kind: "pdf".to_string(),
                    lang: Some("en".to_string()),
                    page_count: count,
                    warnings: vec![],
                    sections: vec![DocSection {
                        title: "Intro".to_string(),
                        level: 1,
                        page_start: 1,
                        page_end: 3,
                        children: vec![],
                        blocks: vec![DocBlock {
                            block_type: "text".to_string(),
                            text: Some("Eigenvalues and eigenvectors satisfy Av = lambda v.".to_string()),
                            page: 2,
                            bbox: Some([0.0, 0.0, 100.0, 50.0]),
                            source: Some("native".to_string()),
                            image_path: None,
                            slide_image_path: None,
                        }],
                    }],
                })
            })
        }

        fn embed(&self, params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>> {
            self.embed_calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                let embeddings = params
                    .texts
                    .iter()
                    .map(|_| {
                        let mut v = vec![0.0_f32; EMBEDDING_DIM];
                        v[0] = 1.0;
                        v
                    })
                    .collect();
                Ok(EmbedResponse {
                    embeddings,
                    dim: EMBEDDING_DIM,
                })
            })
        }
    }

    fn make_test_state(data_dir: &Path, sidecar: Arc<dyn SidecarClient>) -> Arc<AppState> {
        let http = crate::http_client();
        Arc::new(AppState {
            db: Mutex::new(open_memory().unwrap()),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(crate::llm::gateway::LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
            tasks: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar,
            data_dir: data_dir.to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
        })
    }

    #[tokio::test]
    async fn import_ignores_slide_placeholder_and_repairs_existing_unedited_duplicates() {
        let dir = tempdir().unwrap();
        let pdf = dir.path().join("N4_组合逻辑电路_P2.pdf");
        std::fs::write(&pdf, b"%PDF-1.4 slide placeholder").unwrap();
        let mock = Arc::new(MockSidecar::new(false));
        let state = make_test_state(dir.path(), Arc::clone(&mock) as Arc<dyn SidecarClient>);
        let path = pdf.to_string_lossy().into_owned();
        let cid = course_create(&state.db.lock().unwrap(), "Logic", None).unwrap().id;
        let import = || import_material(&state, path.clone(), Some(cid.clone()), Some(false), |_| {});
        let original = import().await.unwrap();
        assert_eq!(original.title, "N4_组合逻辑电路_P2");
        state.db.lock().unwrap().execute(
            "UPDATE material SET title = '幻灯片 0' WHERE id = ?1", [&original.id],
        ).unwrap();
        let repaired = import().await.unwrap();
        assert_eq!(repaired.title, "N4_组合逻辑电路_P2");
        assert_eq!(repaired.id, original.id);
        material_rename(&mut state.db.lock().unwrap(), &original.id, "幻灯片 1").unwrap();
        assert_eq!(import().await.unwrap().title, "幻灯片 1");
        assert_eq!(mock.parse_calls.load(Ordering::SeqCst), 1);
    }

    fn page_snapshot(state: &AppState, id: &str, page: i32) -> (String, String, Option<String>) {
        state
            .db_read()
            .unwrap()
            .query_row(
                "SELECT s.revision,p.page_digest,i.rel_path FROM rs_source s
            JOIN rs_page p USING(material_id,revision)
            LEFT JOIN rs_page_image pi USING(material_id,revision,page)
            LEFT JOIN rs_image i USING(material_id,image_id)
            WHERE s.material_id=?1 AND s.is_current=1 AND p.page=?2",
                params![id, page],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap()
    }

    #[tokio::test]
    async fn review_repair_links_existing_pptx_sections_without_replacing_reader_data() {
        let dir = tempdir().unwrap();
        let pptx = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../sidecar/tests/fixtures/sample.pptx");
        let mock = Arc::new(MockSidecar::new(false));
        let state = make_test_state(dir.path(), mock.clone());
        let mat = import_material(&state, pptx.to_string_lossy().into_owned(), None, None, |_| {})
            .await.unwrap();
        let before = {
            let db = state.db.lock().unwrap();
            db.execute("DELETE FROM rs_source WHERE material_id=?1", [&mat.id]).unwrap();
            db.execute("UPDATE section SET title='Saved' WHERE material_id=?1", [&mat.id]).unwrap();
            db.execute("INSERT INTO material_annotation(id,material_id,page,kind,note_text,created_at,updated_at)
                VALUES('note',?1,1,'note','keep',0,0)", [&mat.id]).unwrap();
            material_get(&db, &mat.id).unwrap()
        };
        let embeddings = mock.embed_calls.load(Ordering::SeqCst);
        let repair = || repair_review_source(&state, mat.id.clone(), mat.sha256.clone());
        repair().await.unwrap();
        assert_eq!(repair().await.unwrap_err().code, "review_source_stale");
        assert_eq!(mock.embed_calls.load(Ordering::SeqCst), embeddings);
        let db = state.db_read().unwrap();
        assert_eq!(material_get(&db, &mat.id).unwrap(), before);
        assert!(Path::new(&mat.file_path).is_file());
        assert!(before.slide_images.iter().all(|s| Path::new(&s.image_path).is_file()));
        assert!(db.query_row("SELECT EXISTS (SELECT 1 FROM rs_chapter c JOIN section s USING(material_id,id)
            JOIN material_annotation a USING(material_id) WHERE c.title='Saved' AND a.note_text='keep')",
            [], |r| r.get::<_, bool>(0)).unwrap());
    }

    #[tokio::test]
    async fn review_repair_rejects_changed_file_incompatible_pages_and_partial_writes() {
        let dir = tempdir().unwrap();
        let pdf = dir.path().join("unit.pdf");
        std::fs::write(&pdf, b"unit").unwrap();
        let state = make_test_state(dir.path(), Arc::new(MockSidecar::new(false)));
        let mat = import_material(&state, pdf.to_string_lossy().into_owned(), None, None, |_| {})
            .await.unwrap();
        let repair = || repair_review_source(&state, mat.id.clone(), mat.sha256.clone());
        let file_count = || std::fs::read_dir(dir.path().join("materials")).unwrap().count();
        let before = file_count();
        state.db.lock().unwrap().execute_batch("DELETE FROM rs_source; UPDATE material SET page_count=8;").unwrap();
        assert_eq!(repair().await.unwrap_err().code, "review_index_mismatch");
        state.db.lock().unwrap().execute_batch("UPDATE material SET page_count=3;
            CREATE TRIGGER fail_publish BEFORE INSERT ON rs_page WHEN NEW.page=2
            BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
        assert!(repair().await.is_err());
        assert!(source_store::current(&state.db_read().unwrap(), &mat.id).unwrap().is_none());
        assert_eq!(file_count(), before);
        state.db.lock().unwrap().execute_batch("DROP TRIGGER fail_publish").unwrap();
        std::fs::write(&mat.file_path, b"changed").unwrap();
        assert_eq!(repair().await.unwrap_err().code, "review_source_stale");
        std::fs::write(&mat.file_path, b"unit").unwrap();
        repair().await.unwrap();
        assert!(dir.path().join(page_snapshot(&state, &mat.id, 3).2.unwrap()).is_file());
    }

    #[tokio::test]
    async fn historical_images_survive_reindex_and_partial_writes_roll_back() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.pdf");
        std::fs::write(&path, b"history").unwrap();
        let mock = Arc::new(MockSidecar::new(false));
        let state = make_test_state(dir.path(), mock.clone());
        let mat = import_material(
            &state,
            path.to_string_lossy().into_owned(),
            None,
            None,
            |_| {},
        )
        .await
        .unwrap();
        let old3 = page_snapshot(&state, &mat.id, 3);
        let old4 = page_snapshot(&state, &mat.id, 4);
        let original = dir.path().join(old4.2.as_ref().unwrap());
        let bytes = std::fs::read(&original).unwrap();
        let old_paths = std::fs::read_dir(dir.path().join("materials"))
            .unwrap()
            .count();
        {
            let db = state.db.lock().unwrap();
            db.execute("INSERT INTO material_annotation(id,material_id,page,kind,note_text,created_at,updated_at)
                VALUES('note',?1,4,'note','keep',0,0)",[&mat.id]).unwrap();
            db.execute("INSERT INTO artifact(id,course_id,material_id,skill_id,stage,output_type,title,content_md,out_lang,created_at,updated_at)
                VALUES('old',?1,?2,'ks.learn.lecture-notes','learn','document','Notes','old','en-US',0,0)",params![mat.course_id,mat.id]).unwrap();
            db.execute("INSERT INTO artifact_section SELECT 'old',id,ord FROM section WHERE material_id=?1",[&mat.id]).unwrap();
            db.execute(
                "INSERT INTO rs_chapter VALUES(?1,?2,'manual','manual','Saved',1,3,90)",
                params![mat.id, old3.0],
            )
            .unwrap();
            db.execute_batch("CREATE TRIGGER fail_publish BEFORE INSERT ON rs_page WHEN NEW.page=4 BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
        }
        assert!(
            reindex_material(&state, mat.id.clone(), None, |_| {})
                .await
                .is_err()
        );
        assert_eq!(old4, page_snapshot(&state, &mat.id, 4));
        assert_eq!(
            old_paths,
            std::fs::read_dir(dir.path().join("materials"))
                .unwrap()
                .count()
        );
        {
            let db = state.db_read().unwrap();
            assert_eq!(db.query_row("SELECT count(*) FROM material_annotation a JOIN section s USING(material_id)
                JOIN artifact_section x ON x.section_id=s.id WHERE a.note_text='keep' AND x.artifact_id='old'",[],|r|r.get::<_,i64>(0)).unwrap(),1);
        }
        state
            .db
            .lock()
            .unwrap()
            .execute_batch("DROP TRIGGER fail_publish")
            .unwrap();
        reindex_material(&state, mat.id.clone(), None, |_| {})
            .await
            .unwrap();
        let new4 = page_snapshot(&state, &mat.id, 4);
        assert_ne!(old4.0, new4.0);
        assert_ne!(old4.1, new4.1);
        assert_eq!(old3.1, page_snapshot(&state, &mat.id, 3).1);
        assert_eq!(bytes, std::fs::read(original).unwrap());
        let db = state.db_read().unwrap();
        let saved: i64 = db
            .query_row(
                "SELECT count(*) FROM rs_chapter WHERE material_id=?1 AND origin='manual'",
                [&mat.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(saved, 2);
    }

    #[tokio::test]
    async fn reindex_conflict_keeps_new_revision_and_corrupt_cache_is_reparsed() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("course.pdf");
        std::fs::write(&path, b"course").unwrap();
        let path = path.to_string_lossy().into_owned();
        let mock = Arc::new(MockSidecar::new(false));
        let state = make_test_state(dir.path(), mock.clone());
        let mat = import_material(&state, path.clone(), None, None, |_| {})
            .await
            .unwrap();
        let before = page_snapshot(&state, &mat.id, 3);
        let other = state.clone();
        let err = reindex_material(&state,mat.id.clone(),None,move |event| {
            if matches!(event,ImportEvent::Progress { stage,done:0,.. } if stage=="parse") {
                other.db.lock().unwrap().execute_batch("UPDATE rs_source SET is_current=0;
                    INSERT INTO rs_source SELECT material_id,'edit',revision,source_sha,parser_version,page_count,1,1 FROM rs_source;
                    INSERT INTO rs_page SELECT material_id,'edit',page,reader_page,state,local_text,NULL,page_digest,chunk_ids_json,warnings_json FROM rs_page;").unwrap();
            }
        }).await.unwrap_err();
        assert_eq!(err.code, "review_source_stale");
        assert_eq!(page_snapshot(&state, &mat.id, 3).0, "edit");
        std::fs::write(dir.path().join(before.2.unwrap()), b"broken").unwrap();
        let target = course_create(&state.db.lock().unwrap(), "second", None).unwrap();
        let imported = import_material(&state, path, Some(target.id), None, |_| {})
            .await
            .unwrap();
        assert_eq!(mock.parse_calls.load(Ordering::SeqCst), 3);
        assert!(
            dir.path()
                .join(page_snapshot(&state, &imported.id, 3).2.unwrap())
                .is_file()
        );
    }

    #[tokio::test]
    async fn earlier_math_layout_is_readable_but_not_a_cache_hit_for_a_new_course() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("signals.pdf");
        std::fs::write(&path, b"signals").unwrap();
        let path = path.to_string_lossy().into_owned();
        let mock = Arc::new(MockSidecar::new(false));
        let state = make_test_state(dir.path(), mock.clone());
        *state.db.lock().unwrap() = crate::db::open_db(&dir.path().join("cache.db")).unwrap();
        let first = import_material(&state, path.clone(), None, None, |_| {}).await.unwrap();
        let old = page_snapshot(&state, &first.id, 3);
        let target = {
            let db = state.db.lock().unwrap();
            db.execute("UPDATE rs_source SET parser_version='physical-v1.1' WHERE material_id=?1", [&first.id]).unwrap();
            course_create(&db, "Second", None).unwrap()
        };
        let next = import_material(&state, path, Some(target.id), None, |_| {}).await.unwrap();
        assert_eq!(mock.parse_calls.load(Ordering::SeqCst), 2);
        assert_eq!(page_snapshot(&state, &first.id, 3), old);
        assert_ne!(page_snapshot(&state, &next.id, 3).0, old.0);
        let db = state.db.lock().unwrap();
        let current:String=db.query_row("SELECT parser_version FROM rs_source WHERE is_current=1 AND material_id=?1", [&next.id], |row|row.get(0)).unwrap();
        assert_ne!(current, "physical-v1.1");
    }

    #[tokio::test]
    async fn copies_only_local_pages_and_independent_images_between_courses() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("algebra.pdf");
        std::fs::write(&path, b"algebra").unwrap();
        let mock = Arc::new(MockSidecar::new(false));
        let state = make_test_state(dir.path(), mock.clone());
        *state.db.lock().unwrap() = crate::db::open_db(&dir.path().join("db.sqlite")).unwrap();
        let first = import_material(
            &state,
            path.to_string_lossy().into_owned(),
            None,
            None,
            |_| {},
        )
        .await
        .unwrap();
        let old = page_snapshot(&state, &first.id, 3);
        let original = dir.path().join(old.2.unwrap());
        let bytes = std::fs::read(&original).unwrap();
        let target = {
            let db = state.db.lock().unwrap();
            db.execute_batch("UPDATE rs_source SET is_current=0;
                INSERT INTO rs_source SELECT material_id,'ai-edit',revision,source_sha,parser_version,page_count,1,1 FROM rs_source;
                INSERT INTO rs_page SELECT material_id,'ai-edit',page,reader_page,state,local_text,'ai sentinel',page_digest,chunk_ids_json,warnings_json FROM rs_page;").unwrap();
            course_create(&db, "Second", None).unwrap()
        };
        let second = import_material(
            &state,
            path.to_string_lossy().into_owned(),
            Some(target.id.clone()),
            None,
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(mock.parse_calls.load(Ordering::SeqCst), 1);
        let copy = page_snapshot(&state, &second.id, 3);
        let new_path = dir.path().join(copy.2.unwrap());
        assert_ne!(new_path, original);
        assert_eq!(copy.1, old.1);
        let mut db = state.db.lock().unwrap();
        material_delete(&mut db, &first.id).unwrap();
        assert!(!original.exists());
        assert_eq!(bytes, std::fs::read(&new_path).unwrap());
        let n:i64=db.query_row("SELECT count(*) FROM rs_page WHERE material_id=?1 AND recognition_text IS NULL AND local_text LIKE 'Local %'",[&second.id],|r|r.get(0)).unwrap();
        assert_eq!(n, 3);
        crate::materials::course_delete(&mut db, &target.id).unwrap();
        assert!(!new_path.exists());
    }

    #[tokio::test]
    async fn replaced_source_while_waiting_for_hash_lock_is_rejected() {
        let dir = tempdir().unwrap();
        let src = dir.path().join("notes.pdf");
        std::fs::write(&src, b"%PDF-A").unwrap();
        let mock = Arc::new(MockSidecar::new(false));
        let state = make_test_state(dir.path(), mock.clone());
        let key = format!("implicit:{}", compute_sha256_blocking(&src).unwrap());
        let guard = acquire_import_lock(&state, &key).await.unwrap();
        let owner = state.clone();
        let path = src.to_string_lossy().into_owned();
        let importing = tokio::spawn(async move {
            import_material(&owner, path, None, None, |_| {}).await
        });
        // Wait until the import has committed to A's lock, then replace it with B.
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while state.import_locks.lock().unwrap()[&key].strong_count() < 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        std::fs::write(&src, b"%PDF-B").unwrap();
        drop(guard);
        let err = importing.await.unwrap().unwrap_err();
        assert_eq!(err.code, "review_source_stale");
        assert_eq!(mock.parse_calls.load(Ordering::SeqCst), 0);
        assert!(course_list(&state.db.lock().unwrap(), true).unwrap().is_empty());
    }

    async fn replace_during_cache_lookup(hit: bool) {
        use rusqlite::ffi;
        use std::ffi::{CStr, c_char, c_void};

        // A real SQLite read boundary makes the hash-to-copy race deterministic.
        thread_local! {
            static REPLACE: std::cell::Cell<Option<PathBuf>> = const { std::cell::Cell::new(None) };
        }
        unsafe extern "C" fn replace(
            _: *mut c_void,
            action: i32,
            table: *const c_char,
            _: *const c_char,
            _: *const c_char,
            _: *const c_char,
        ) -> i32 {
            if action == ffi::SQLITE_READ && !table.is_null()
                // SAFETY: SQLite supplies a NUL-terminated name for the duration of this call.
                && unsafe { CStr::from_ptr(table) }.to_bytes() == b"material_cache"
                && let Some(path) = REPLACE.take()
                && std::fs::write(path, b"%PDF-B").is_err()
            {
                return ffi::SQLITE_DENY;
            }
            ffi::SQLITE_OK
        }

        let dir = tempdir().unwrap();
        let src = dir.path().join("notes.pdf");
        std::fs::write(&src, b"%PDF-A").unwrap();
        let path = src.to_string_lossy().into_owned();
        let sha = compute_sha256_blocking(&src).unwrap();
        let mock = Arc::new(MockSidecar::new(false));
        let state = make_test_state(dir.path(), mock.clone());
        let root = dir.path().join("materials");
        std::fs::create_dir_all(&root).unwrap();
        if hit {
            let cid = course_create(&state.db.lock().unwrap(), "First", None).unwrap().id;
            import_material(&state, path.clone(), Some(cid), None, |_| {}).await.unwrap();
        }
        let files = || std::fs::read_dir(&root).unwrap()
            .map(|f| f.unwrap().file_name()).collect::<HashSet<_>>();
        let before = files();
        {
            let db = state.db.lock().unwrap();
            assert_eq!(load_material_cache(&db, &sha).unwrap().is_some(), hit);
            REPLACE.set(Some(src.clone()));
            // SAFETY: The guard prevents concurrent use. No borrowed userdata
            // escapes, and the one-shot callback only changes this test's input.
            let rc = unsafe {
                ffi::sqlite3_set_authorizer(db.handle(), Some(replace), std::ptr::null_mut())
            };
            assert_eq!(rc, ffi::SQLITE_OK);
        }
        let result = import_material(&state, path, None, None, |_| {}).await;
        assert_eq!(std::fs::read(&src).unwrap(), b"%PDF-B");
        assert_eq!(result.unwrap_err().code, "review_source_stale");
        assert_eq!(files(), before);
        assert_eq!(mock.parse_calls.load(Ordering::SeqCst), usize::from(hit));
        let db = state.db.lock().unwrap();
        for table in ["course", "material", "material_cache", "rs_source", "rs_image"] {
            let count: i64 = db
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(count, i64::from(hit), "{table}");
        }
        assert_eq!(load_material_cache(&db, &sha).unwrap().is_some(), hit);
    }

    #[tokio::test]
    async fn replaced_source_after_hash_rejects_cache_hit() {
        replace_during_cache_lookup(true).await;
    }

    #[tokio::test]
    async fn replaced_source_after_hash_rejects_cache_miss() {
        replace_during_cache_lookup(false).await;
    }

    #[tokio::test]
    async fn lexical_only_import_keeps_search_and_pages_without_local_models_or_cached_vectors() {
        let dir = tempdir().unwrap();
        let pdf = dir.path().join("algebra.pdf");
        std::fs::write(&pdf, b"%PDF-1.4 lexical index sample").unwrap();
        let mut client = MockSidecar::new(false);
        client.lexical_only = true;
        let mock = Arc::new(client);
        let state = make_test_state(dir.path(), Arc::clone(&mock) as Arc<dyn SidecarClient>);
        let material = import_material(&state, pdf.to_string_lossy().into_owned(),
            None, Some(false), |_| {}).await.unwrap();
        assert_eq!(material.parse_status, ParseStatus::Ready);
        assert_eq!(material.page_count, 3);
        let hits = crate::rag::search::rag_search(&state, "eigenvectors".to_string(),
            None, Some(material.id.clone()), None, Some(3)).await.unwrap();
        assert!(hits.iter().any(|h| h.snippet.contains("eigenvectors")));
        assert_eq!(mock.embed_calls.load(Ordering::SeqCst), 0);
        let db = state.db.lock().unwrap();
        let count = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(count("SELECT count(*) FROM chunk_vec"), 0);
        assert_eq!(count("SELECT count(*) FROM material_cache"), 0);
        assert_eq!(count("SELECT count(*) FROM rs_page"), 3);
    }

    #[tokio::test]
    async fn import_sha256_dedup_and_material_cache_skip_sidecar() {
        let dir = tempdir().unwrap();
        let src_pdf = dir.path().join("algebra.pdf");
        std::fs::write(&src_pdf, b"%PDF-1.4 sample content for sha256").unwrap();

        let mock = Arc::new(MockSidecar::new(false));
        let state = make_test_state(dir.path(), Arc::clone(&mock) as Arc<dyn SidecarClient>);

        let events1 = Arc::new(Mutex::new(Vec::<ImportEvent>::new()));
        let mat1 = import_material(
            &state,
            src_pdf.to_string_lossy().into_owned(),
            None,
            Some(false),
            {
                let ev = Arc::clone(&events1);
                move |e| ev.lock().unwrap().push(e)
            },
        )
        .await
        .unwrap();

        assert_eq!(mock.parse_calls.load(Ordering::SeqCst), 1);
        assert_eq!(mock.embed_calls.load(Ordering::SeqCst), 1);
        assert_eq!(mat1.parse_status, ParseStatus::Ready);
        assert!(Path::new(&mat1.file_path).is_file());

        // Single-file mode created an implicit course
        {
            let conn = state.db.lock().unwrap();
            let implicit_courses = course_list(&conn, true).unwrap();
            assert_eq!(implicit_courses.len(), 1);
            assert!(implicit_courses[0].is_implicit);
        }

        // Re-import in single-file mode -> deduplicated without sidecar or extra course
        let events2 = Arc::new(Mutex::new(Vec::<ImportEvent>::new()));
        let mat2 = import_material(
            &state,
            src_pdf.to_string_lossy().into_owned(),
            None,
            Some(false),
            {
                let ev = Arc::clone(&events2);
                move |e| ev.lock().unwrap().push(e)
            },
        )
        .await
        .unwrap();
        assert_eq!(mat2.id, mat1.id);
        assert_eq!(mock.parse_calls.load(Ordering::SeqCst), 1);
        assert_eq!(mock.embed_calls.load(Ordering::SeqCst), 1);
        assert!(events2
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, ImportEvent::Deduplicated { .. })));

        // Import into a new explicit course -> hits material_cache, zero sidecar calls
        let course2 = {
            let conn = state.db.lock().unwrap();
            course_create(&conn, "Course 2", None).unwrap()
        };
        let events3 = Arc::new(Mutex::new(Vec::<ImportEvent>::new()));
        let mat3 = import_material(
            &state,
            src_pdf.to_string_lossy().into_owned(),
            Some(course2.id.clone()),
            Some(false),
            {
                let ev = Arc::clone(&events3);
                move |e| ev.lock().unwrap().push(e)
            },
        )
        .await
        .unwrap();
        assert_ne!(mat3.id, mat1.id);
        assert_eq!(mat3.course_id, course2.id);
        assert_eq!(mock.parse_calls.load(Ordering::SeqCst), 1);
        assert_eq!(mock.embed_calls.load(Ordering::SeqCst), 1);
        assert!(events3
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, ImportEvent::Deduplicated { .. })));

        // Delete mat1 and verify chunk_vec is cleaned up
        {
            let mut conn = state.db.lock().unwrap();
            let detail = material_get(&conn, &mat3.id).unwrap();
            assert_eq!(detail.sections.len(), 1);
            material_delete(&mut conn, &mat1.id).unwrap();
            let remaining_vec: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM chunk_vec WHERE material_id = ?1",
                    [&mat1.id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(remaining_vec, 0);
        }
    }

    #[tokio::test]
    async fn import_surfaces_legacy_libreoffice_error_and_cleans_up_implicit_course() {
        let dir = tempdir().unwrap();
        let src_ppt = dir.path().join("legacy_deck.ppt");
        std::fs::write(&src_ppt, b"legacy ppt bytes").unwrap();

        let prev_disable = std::env::var("KS_DISABLE_SOFFICE").ok();
        // SAFETY: test-local override disabling local LibreOffice so missing-soffice path is deterministic.
        unsafe {
            std::env::set_var("KS_DISABLE_SOFFICE", "1");
        }

        let mock = Arc::new(MockSidecar::new(true));
        let state = make_test_state(dir.path(), mock);

        let events = Arc::new(Mutex::new(Vec::<ImportEvent>::new()));
        let err = import_material(
            &state,
            src_ppt.to_string_lossy().into_owned(),
            None,
            Some(false),
            {
                let ev = Arc::clone(&events);
                move |e| ev.lock().unwrap().push(e)
            },
        )
        .await
        .unwrap_err();

        unsafe {
            match prev_disable {
                Some(v) => std::env::set_var("KS_DISABLE_SOFFICE", v),
                None => std::env::remove_var("KS_DISABLE_SOFFICE"),
            }
        }

        assert_eq!(err.code, "legacy_format_needs_libreoffice");
        assert!(events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, ImportEvent::Error { code, .. } if code == "legacy_format_needs_libreoffice")));

        let conn = state.db.lock().unwrap();
        assert!(course_list(&conn, true).unwrap().is_empty());
    }

    #[tokio::test]
    async fn import_validates_missing_file_and_unsupported_format() {
        let dir = tempdir().unwrap();
        let mock = Arc::new(MockSidecar::new(false));
        let state = make_test_state(dir.path(), mock);

        let missing_err = import_material(
            &state,
            dir.path().join("nope.pdf").to_string_lossy().into_owned(),
            None,
            Some(false),
            |_| {},
        )
        .await
        .unwrap_err();
        assert_eq!(missing_err.code, "file_not_found");

        let bad_ext = dir.path().join("archive.zip");
        std::fs::write(&bad_ext, b"PK").unwrap();
        let fmt_err = import_material(
            &state,
            bad_ext.to_string_lossy().into_owned(),
            None,
            Some(false),
            |_| {},
        )
        .await
        .unwrap_err();
        assert_eq!(fmt_err.code, "unsupported_format");
    }

    struct ConfigurableMockSidecar {
        parse_calls: AtomicUsize,
        image_path: Option<PathBuf>,
        slide_path: Option<PathBuf>,
        fail_parse: bool,
        fail_embed: bool,
    }

    impl SidecarClient for ConfigurableMockSidecar {
        fn ping(&self) -> BoxFuture<'_, AppResult<SidecarInfo>> {
            Box::pin(async {
                Ok(SidecarInfo {
                    version: "0.1.0".to_string(),
                    python: "3.12.0".to_string(),
                    ..Default::default()
                })
            })
        }

        fn parse(
            &self,
            params: ParseParams,
            _progress_tx: Option<mpsc::UnboundedSender<SidecarProgress>>,
        ) -> BoxFuture<'_, AppResult<DocTree>> {
            self.parse_calls.fetch_add(1, Ordering::SeqCst);
            let fail = self.fail_parse;
            let img = self.image_path.clone();
            let slide_src = self.slide_path.clone();
            Box::pin(async move {
                if fail {
                    return Err(AppError::parse_failed("simulated parse failure"));
                }
                let mut blocks = vec![DocBlock {
                    block_type: "text".to_string(),
                    text: Some("Base lecture text.".to_string()),
                    page: 1,
                    bbox: None,
                    source: Some("native".to_string()),
                    image_path: None,
                    slide_image_path: None,
                }];
                if let Some(p) = img {
                    blocks.push(DocBlock {
                        block_type: "image".to_string(),
                        text: Some("OCR partial".to_string()),
                        page: 1,
                        bbox: None,
                        source: Some("ocr".to_string()),
                        image_path: Some(p.to_string_lossy().into_owned()),
                        slide_image_path: None,
                    });
                }
                if let Some(src_slide) = slide_src {
                    let slides_dir = PathBuf::from(params.slides_out_dir.unwrap());
                    std::fs::create_dir_all(&slides_dir).unwrap();
                    let dest_slide = slides_dir.join("slide_1.png");
                    std::fs::copy(&src_slide, &dest_slide).unwrap();
                    blocks.push(DocBlock {
                        block_type: "text".to_string(),
                        text: Some("Slide 1 text".to_string()),
                        page: 1,
                        bbox: None,
                        source: Some("native".to_string()),
                        image_path: None,
                        slide_image_path: Some(dest_slide.to_string_lossy().into_owned()),
                    });
                }
                Ok(DocTree {
                    title: "Lecture".to_string(),
                    kind: "pdf".to_string(),
                    lang: Some("en".to_string()),
                    page_count: 1,
                    warnings: vec![],
                    sections: vec![DocSection {
                        title: "Sec 1".to_string(),
                        level: 1,
                        page_start: 1,
                        page_end: 1,
                        children: vec![],
                        blocks,
                    }],
                })
            })
        }

        fn parse_with_pending_ocr(
            &self,
            params: ParseParams,
            progress: Option<mpsc::UnboundedSender<SidecarProgress>>,
        ) -> BoxFuture<'_, AppResult<crate::sidecar::ParseResponse>> {
            Box::pin(async move {
                let scanned = params.title_hint.as_deref() == Some("doc_with_img");
                let staged = params.ocr_staging_dir.clone();
                mock_manifest(params.images_out_dir.as_deref(),if scanned {5} else {1},0);
                let mut doctree = self.parse(params, progress).await?;
                let mut pending_ocr_pages = Vec::new();
                if scanned {
                    doctree.page_count = 5;
                    doctree.sections[0].title = "Page 1".into();
                    for page in 2..=5 {
                        doctree.sections.push(DocSection {
                            title: format!("Page {page}"),
                            level: 1,
                            page_start: page,
                            page_end: page,
                            children: vec![],
                            blocks: vec![],
                        });
                    }
                    pending_ocr_pages.push(crate::ocr::PendingOcrPage {
                        page: 5,
                        image_path: Path::new(&staged.unwrap()).join("missing.png").to_string_lossy().into_owned(),
                        page_width_pt: 100.0,
                        page_height_pt: 100.0,
                        pix_width: 100,
                        pix_height: 100,
                        replace_native_garbled: false,
                    });
                }
                Ok(crate::sidecar::ParseResponse { doctree, pending_ocr_pages })
            })
        }

        fn embed(&self, params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>> {
            let fail = self.fail_embed;
            Box::pin(async move {
                if fail {
                    return Err(AppError::embed_failed("simulated embed failure"));
                }
                let embeddings = params
                    .texts
                    .iter()
                    .map(|t| {
                        let mut v = vec![0.0_f32; EMBEDDING_DIM];
                        if t.contains("Vision diagram insights") {
                            v[0] = 1.0;
                        } else {
                            v[1] = 1.0;
                        }
                        v
                    })
                    .collect();
                Ok(EmbedResponse {
                    embeddings,
                    dim: EMBEDDING_DIM,
                })
            })
        }
    }

    #[tokio::test]
    async fn local_import_never_calls_provider() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        use crate::llm::ModelCaps;
        use crate::materials::material_list;
        use crate::providers::{ProviderInput, ProviderKind, set_model_caps, upsert_provider};
        use crate::rag::search::rag_search;
        use crate::settings::{AppSettings, ModelRef, ModelRole, set_settings};

        let dir = tempdir().unwrap();
        let img = dir.path().join("fig.png");
        std::fs::write(&img, b"\x89PNG\r\n\x1a\nfake").unwrap();

        let pdf1 = dir.path().join("doc_with_img.pdf");
        std::fs::write(&pdf1, b"%PDF-1.4 with image 1").unwrap();
        let pdf2 = dir.path().join("doc_with_img_2.pdf");
        std::fs::write(&pdf2, b"%PDF-1.4 with image 2").unwrap();
        let pdf_no_img = dir.path().join("doc_no_img.pdf");
        std::fs::write(&pdf_no_img, b"%PDF-1.4 zero images").unwrap();

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{ "message": { "content": "Vision diagram insights" } }],
                "usage": { "prompt_tokens": 12, "completion_tokens": 6 }
            })))
            .mount(&server)
            .await;

        let mock = Arc::new(ConfigurableMockSidecar {
            parse_calls: AtomicUsize::new(0),
            image_path: Some(img.clone()),
            slide_path: None,
            fail_parse: false,
            fail_embed: false,
        });
        let state = make_test_state(dir.path(), Arc::clone(&mock) as Arc<dyn SidecarClient>);

        {
            let conn = state.db.lock().unwrap();
            let prov = upsert_provider(
                &conn,
                state.secrets.as_ref(),
                ProviderInput {
                    id: None,
                    name: "OpenAI".to_string(),
                    kind: ProviderKind::OpenaiCompatible,
                    base_url: server.uri(),
                    api_key: Some("sk-vis".to_string()),
                },
            )
            .unwrap();
            set_model_caps(
                &conn,
                &prov.id,
                "gpt-4o",
                &ModelCaps {
                    vision: true,
                    json: true,
                    tools: false,
                    reasoning: false,
                    context_window: None,
                },
            )
            .unwrap();
            let mut roles = HashMap::new();
            roles.insert(
                ModelRole::Main,
                ModelRef {
                    provider_id: prov.id,
                    model: "gpt-4o".to_string(),
                },
            );
            set_settings(
                &conn,
                &AppSettings {
                    roles,
                    ..AppSettings::default()
                },
            )
            .unwrap();
        }

        // 1. Import into implicit scope with enable_vision = false
        let mat1 = import_material(
            &state,
            pdf1.to_string_lossy().into_owned(),
            None,
            Some(false),
            |_| {},
        )
        .await
        .unwrap();
        assert!(!mat1.vision_used);
        assert!(server.received_requests().await.unwrap().is_empty());
        assert!(mat1.warnings.iter().any(|w| w == "ocr_unavailable:5"));
        {
            let db=state.db_read().unwrap();
            let status:String=db.query_row("SELECT p.state FROM rs_page p JOIN rs_page_image i USING(material_id,revision,page)
                WHERE p.material_id=?1 AND p.page=5 AND p.local_text='' AND p.warnings_json LIKE '%ocr_unavailable%'",[&mat1.id],|r|r.get(0)).unwrap();
            assert_eq!(status,"partial");
        }

        // 2. Re-import into same scope with enable_vision = true -> reuse existing local data
        let mat1_up = import_material(
            &state,
            pdf1.to_string_lossy().into_owned(),
            None,
            Some(true),
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(mat1_up.id, mat1.id);
        assert!(!mat1_up.vision_used);
        assert_eq!(mock.parse_calls.load(Ordering::SeqCst), 1);
        for vision in [None, Some(false), Some(true)] {
            let reparsed = reindex_material(&state, mat1.id.clone(), vision, |_| {}).await.unwrap();
            assert!(!reparsed.vision_used);
            let duplicate = import_material(&state, pdf1.to_string_lossy().into_owned(), None, vision, |_| {}).await.unwrap();
            assert_eq!(duplicate.id, mat1.id);
            assert_eq!(duplicate.updated_at, reparsed.updated_at);
            assert!(server.received_requests().await.unwrap().is_empty());
        }
        assert_eq!(mat1_up.vision_skipped_reason, None);
        {
            let conn = state.db.lock().unwrap();
            assert_eq!(material_list(&conn, None, false).unwrap().len(), 1);
            let chunk_count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM chunk WHERE material_id = ?1",
                    [&mat1.id],
                    |r| r.get(0),
                )
                .unwrap();
            let vec_count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM chunk_vec WHERE material_id = ?1",
                    [&mat1.id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(chunk_count, vec_count);
        }
        let hits = rag_search(
            &state,
            "Base lecture text".to_string(),
            None,
            Some(mat1.id.clone()),
            None,
            Some(5),
        )
        .await
        .unwrap();
        assert!(!hits.is_empty());
        assert!(hits[0].snippet.contains("Base lecture text"));

        // 3. Import pdf2 into Course B with enable_vision = false, then Course C with enable_vision = true -> reuse the local cache
        let (c_b, c_c) = {
            let conn = state.db.lock().unwrap();
            (
                course_create(&conn, "Course B", None).unwrap(),
                course_create(&conn, "Course C", None).unwrap(),
            )
        };
        let mat_b = import_material(
            &state,
            pdf2.to_string_lossy().into_owned(),
            Some(c_b.id.clone()),
            Some(false),
            |_| {},
        )
        .await
        .unwrap();
        assert!(!mat_b.vision_used);

        let mat_c = import_material(
            &state,
            pdf2.to_string_lossy().into_owned(),
            Some(c_c.id.clone()),
            Some(true),
            |_| {},
        )
        .await
        .unwrap();
        assert_ne!(mat_c.id, mat_b.id);
        assert!(!mat_c.vision_used);
        assert!(server.received_requests().await.unwrap().is_empty());
        assert_eq!(mat_c.vision_skipped_reason, None);

        // 4. 0-image PDF with enable_vision = true still deduplicates on re-import
        let mock_no_img = Arc::new(ConfigurableMockSidecar {
            parse_calls: AtomicUsize::new(0),
            image_path: None,
            slide_path: None,
            fail_parse: false,
            fail_embed: false,
        });
        let state_no_img = make_test_state(
            dir.path(),
            Arc::clone(&mock_no_img) as Arc<dyn SidecarClient>,
        );
        let m_no1 = import_material(
            &state_no_img,
            pdf_no_img.to_string_lossy().into_owned(),
            None,
            Some(true),
            |_| {},
        )
        .await
        .unwrap();
        assert!(!m_no1.vision_used);
        assert_eq!(m_no1.vision_skipped_reason, None);
        assert_eq!(mock_no_img.parse_calls.load(Ordering::SeqCst), 1);

        let m_no2 = import_material(
            &state_no_img,
            pdf_no_img.to_string_lossy().into_owned(),
            None,
            Some(true),
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(m_no2.id, m_no1.id);
        assert_eq!(mock_no_img.parse_calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn collect_slides_preserves_notes_appearing_before_slide_image_path() {
        let doctree = DocTree {
            title: "Slides".to_string(),
            kind: "pptx".to_string(),
            lang: Some("en".to_string()),
            page_count: 2,
            warnings: vec![],
            sections: vec![DocSection {
                title: "Deck".to_string(),
                level: 1,
                page_start: 1,
                page_end: 2,
                children: vec![],
                blocks: vec![
                    DocBlock {
                        block_type: "notes".to_string(),
                        text: Some("Speaker note".to_string()),
                        page: 1,
                        bbox: None,
                        source: None,
                        image_path: None,
                        slide_image_path: None,
                    },
                    DocBlock {
                        block_type: "text".to_string(),
                        text: Some("Slide body".to_string()),
                        page: 1,
                        bbox: None,
                        source: None,
                        image_path: None,
                        slide_image_path: Some("slide_1.png".to_string()),
                    },
                    DocBlock {
                        block_type: "notes".to_string(),
                        text: Some("Orphan note without slide image".to_string()),
                        page: 2,
                        bbox: None,
                        source: None,
                        image_path: None,
                        slide_image_path: None,
                    },
                ],
            }],
        };

        let slides = collect_slides(&doctree);
        assert_eq!(slides.len(), 1);
        assert_eq!(slides[0].page, 1);
        assert_eq!(slides[0].image_path, "slide_1.png");
        assert_eq!(slides[0].notes.as_deref(), Some("Speaker note"));
    }

    #[tokio::test]
    async fn failed_import_cleans_up_disk_files_and_cache_hit_uses_single_uuid() {
        let dir = tempdir().unwrap();
        let pdf_fail = dir.path().join("fail_parse.pdf");
        std::fs::write(&pdf_fail, b"%PDF-1.4 fail").unwrap();

        let mock_fail = Arc::new(ConfigurableMockSidecar {
            parse_calls: AtomicUsize::new(0),
            image_path: None,
            slide_path: None,
            fail_parse: true,
            fail_embed: false,
        });
        let state_fail = make_test_state(dir.path(), mock_fail);

        let err = import_material(
            &state_fail,
            pdf_fail.to_string_lossy().into_owned(),
            None,
            Some(false),
            |_| {},
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "parse_failed");

        let materials_dir = dir.path().join("materials");
        let entries_after_fail: usize = std::fs::read_dir(&materials_dir).unwrap().count();
        assert_eq!(entries_after_fail, 0);
        {
            let conn = state_fail.db.lock().unwrap();
            assert!(course_list(&conn, true).unwrap().is_empty());
        }

        // Cache hydration failure with broken slide.image_path rolls back implicit course
        {
            let mut conn = state_fail.db.lock().unwrap();
            let dest_tmp = materials_dir.join("broken.pdf");
            std::fs::write(&dest_tmp, b"tmp").unwrap();
            let cache_err = hydrate_from_cache(
                &mut conn,
                CacheHydrationParams {
                    material_id: "broken-mat",
                    existing_material: None,
                    requested_course_id: None,
                    title: "Broken",
                    dest_file_path: &dest_tmp,
                    sha256: "sha-broken",
                    cache: CachedMaterialRecord {
                        source: None,
                        kind: "pptx".to_string(),
                        page_count: 1,
                        lang: None,
                        vision_used: false,
                        vision_skipped_reason: None,
                        warnings_json: "[]".to_string(),
                        text_content: None,
                        sections: vec![],
                        chunks: vec![],
                        embeddings_blob: vec![],
                        slides: vec![CachedSlide {
                            page: 1,
                            image_path: dir.path().join("missing_slide.png").to_string_lossy().into_owned(),
                            notes: None,
                        }],
                    },
                    slides_dir: &materials_dir.join("broken-mat").join("slides"),
                },
            )
            .unwrap_err();
            assert!(matches!(cache_err.code, "io" | "unknown" | "file_not_found") || !cache_err.message.is_empty());
            assert!(course_list(&conn, true).unwrap().is_empty());
            let _ = std::fs::remove_file(&dest_tmp);
            let _ = std::fs::remove_dir_all(materials_dir.join("broken-mat"));
        }

        // Successful cache hit uses a single unified UUID across material.id, file_path, and slide image_path
        let pptx_fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../sidecar/tests/fixtures/sample.pptx");
        let pptx_ok = dir.path().join("deck.pptx");
        std::fs::copy(&pptx_fixture, &pptx_ok).unwrap();

        let dir_ok = tempdir().unwrap();
        let mock_ok = Arc::new(ConfigurableMockSidecar {
            parse_calls: AtomicUsize::new(0),
            image_path: None,
            slide_path: None,
            fail_parse: false,
            fail_embed: false,
        });
        let state_ok = make_test_state(dir_ok.path(), Arc::clone(&mock_ok) as Arc<dyn SidecarClient>);

        let m1 = import_material(
            &state_ok,
            pptx_ok.to_string_lossy().into_owned(),
            None,
            Some(false),
            |_| {},
        )
        .await
        .unwrap();
        // Pure-Rust PPTX parser runs without spawning or calling the Python sidecar
        assert_eq!(mock_ok.parse_calls.load(Ordering::SeqCst), 0);

        let c2 = {
            let conn = state_ok.db.lock().unwrap();
            course_create(&conn, "Course 2", None).unwrap()
        };
        let m2 = import_material(
            &state_ok,
            pptx_ok.to_string_lossy().into_owned(),
            Some(c2.id),
            Some(false),
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(mock_ok.parse_calls.load(Ordering::SeqCst), 0);
        assert_ne!(m2.id, m1.id);
        assert!(m2.file_path.contains(&m2.id), "file_path={} id={}", m2.file_path, m2.id);

        let conn = state_ok.db.lock().unwrap();
        let detail = material_get(&conn, &m2.id).unwrap();
        assert!(!detail.slide_images.is_empty());
        assert!(
            detail.slide_images[0].image_path.contains(&m2.id),
            "slide_path={} id={}",
            detail.slide_images[0].image_path,
            m2.id
        );
    }

    #[tokio::test]
    async fn local_reindexes_preserve_kp_chunks_sections_artifacts_and_citations() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        use crate::llm::ModelCaps;
        use crate::providers::{ProviderInput, ProviderKind, set_model_caps, upsert_provider};
        use crate::settings::{AppSettings, ModelRef, ModelRole, set_settings};
        use crate::tasks::artifact_get;
        use crate::tutor::repo::tutor_session_get;

        let dir = tempdir().unwrap();
        let img = dir.path().join("diagram.png");
        std::fs::write(&img, b"\x89PNG\r\n\x1a\nfake").unwrap();

        let pdf = dir.path().join("linear.pdf");
        std::fs::write(&pdf, b"%PDF-1.4 linear algebra").unwrap();

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{ "message": { "content": "Vision diagram insights" } }],
                "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
            })))
            .mount(&server)
            .await;

        let mock = Arc::new(ConfigurableMockSidecar {
            parse_calls: AtomicUsize::new(0),
            image_path: Some(img),
            slide_path: None,
            fail_parse: false,
            fail_embed: false,
        });
        let state = make_test_state(dir.path(), Arc::clone(&mock) as Arc<dyn SidecarClient>);

        {
            let conn = state.db.lock().unwrap();
            let prov = upsert_provider(
                &conn,
                state.secrets.as_ref(),
                ProviderInput {
                    id: None,
                    name: "OpenAI".to_string(),
                    kind: ProviderKind::OpenaiCompatible,
                    base_url: server.uri(),
                    api_key: Some("sk-vis".to_string()),
                },
            )
            .unwrap();
            set_model_caps(
                &conn,
                &prov.id,
                "gpt-4o",
                &ModelCaps {
                    vision: true,
                    json: true,
                    tools: false,
                    reasoning: false,
                    context_window: None,
                },
            )
            .unwrap();
            let mut roles = HashMap::new();
            roles.insert(
                ModelRole::Main,
                ModelRef {
                    provider_id: prov.id,
                    model: "gpt-4o".to_string(),
                },
            );
            set_settings(
                &conn,
                &AppSettings {
                    roles,
                    ..AppSettings::default()
                },
            )
            .unwrap();
        }

        // 1. Initial import without vision
        let mat = import_material(
            &state,
            pdf.to_string_lossy().into_owned(),
            None,
            Some(false),
            |_| {},
        )
        .await
        .unwrap();

        let (old_sec_id, old_chunk_id) = {
            let conn = state.db.lock().unwrap();
            let sec_id: String = conn
                .query_row(
                    "SELECT id FROM section WHERE material_id = ?1 LIMIT 1",
                    [&mat.id],
                    |r| r.get(0),
                )
                .unwrap();
            let chunk_id: String = conn
                .query_row(
                    "SELECT id FROM chunk WHERE material_id = ?1 LIMIT 1",
                    [&mat.id],
                    |r| r.get(0),
                )
                .unwrap();

            let now = now_millis();
            conn.execute(
                "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, created_at, updated_at)
                 VALUES ('kp-rx', ?1, ?2, ?3, 'Eigenvalues', 'Av = lv', ?4, ?4)",
                params![&mat.course_id, &mat.id, &sec_id, now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO knowledge_point_chunk (kp_id, chunk_id, relevance)
                 VALUES ('kp-rx', ?1, 0.9)",
                [&chunk_id],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO question (id, course_id, material_id, section_id, source, kind, difficulty, stem, options_json, answer_key, explanation, created_at, updated_at)
                 VALUES ('q-rx', ?1, ?2, ?3, 'ai', 'tf', 'basic', 'True?', '[\"T\",\"F\"]', 'T', ?4, ?5, ?5)",
                params![&mat.course_id, &mat.id, &sec_id, format!("See [[cite:{chunk_id}|p.1]]"), now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO artifact (id, course_id, material_id, skill_id, stage, output_type, title, content_md, out_lang, created_at, updated_at)
                 VALUES ('art-rx', ?1, ?2, 'ks.learn.lecture-notes', 'learn', 'document', 'Notes', ?3, 'en-US', ?4, ?4)",
                params![&mat.course_id, &mat.id, format!("Key claim [[cite:{chunk_id}|p.1]]."), now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO artifact_section (artifact_id, section_id, ord) VALUES ('art-rx', ?1, 0)",
                [&sec_id],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO flashcard (id, course_id, kp_id, front, back, tags_json, created_at, updated_at)
                 VALUES ('fc-rx', ?1, 'kp-rx', 'Front', ?2, '[]', ?3, ?3)",
                params![&mat.course_id, format!("Back [[cite:{chunk_id}|p.1]]"), now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO tutor_session (id, title, scope_type, scope_id, material_id, created_at, updated_at)
                 VALUES ('ts-rx', 'Tutor', 'material', ?1, ?1, '2026-12-04T00:00:00Z', '2026-12-04T00:00:00Z')",
                [&mat.id],
            )
            .unwrap();
            let cjson = serde_json::json!([{
                "chunkId": chunk_id,
                "materialId": mat.id,
                "materialTitle": mat.title,
                "sectionId": sec_id,
                "sectionTitle": "Sec 1",
                "pageStart": 1,
                "pageEnd": 1,
                "bboxJson": null,
                "snippet": "Base lecture text."
            }])
            .to_string();
            conn.execute(
                "INSERT INTO tutor_message (id, session_id, role, content, citations_json, created_at)
                 VALUES ('tm-rx', 'ts-rx', 'assistant', ?1, ?2, '2026-12-04T00:00:01Z')",
                params![format!("Explained in [[cite:{chunk_id}|p.1]]."), cjson],
            )
            .unwrap();

            (sec_id, chunk_id)
        };

        // A display rename alone must leave all references intact. A later
        // rename during reindex also wins over the in-flight parser result.
        {
            let mut conn = state.db.lock().unwrap();
            material_rename(&mut conn, &mat.id, "My lecture").unwrap();
            let original = artifact_get(&conn, "art-rx").unwrap();
            assert!(original.citations.contains_key(&old_chunk_id));
            assert_eq!(original.section_ids, vec![old_sec_id.clone()]);
        }
        let refresh_state = Arc::clone(&state);
        let id = mat.id.clone();
        let refreshed = reindex_material(&state, mat.id.clone(), Some(false), move |event| {
            if matches!(event, ImportEvent::Progress { stage, done: 0, .. } if stage == "parse") {
                let mut conn = refresh_state.db.lock().unwrap();
                material_rename(&mut conn, &id, "During reindex").unwrap();
            }
        })
        .await
        .unwrap();
        assert_eq!(refreshed.title, "During reindex");

        let (rx_sec_id, rx_chunk_id) = {
            let conn = state.db.lock().unwrap();
            let new_sec: String = conn
                .query_row(
                    "SELECT id FROM section WHERE material_id = ?1 LIMIT 1",
                    [&mat.id],
                    |r| r.get(0),
                )
                .unwrap();
            let new_chk: String = conn
                .query_row(
                    "SELECT id FROM chunk WHERE material_id = ?1 LIMIT 1",
                    [&mat.id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_ne!(new_sec, old_sec_id);
            assert_ne!(new_chk, old_chunk_id);

            let kp_sec: Option<String> = conn
                .query_row("SELECT section_id FROM knowledge_point WHERE id = 'kp-rx'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(kp_sec.as_deref(), Some(new_sec.as_str()));

            let kp_chk: String = conn
                .query_row("SELECT chunk_id FROM knowledge_point_chunk WHERE kp_id = 'kp-rx'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(kp_chk, new_chk);

            let q_sec: Option<String> = conn
                .query_row("SELECT section_id FROM question WHERE id = 'q-rx'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(q_sec.as_deref(), Some(new_sec.as_str()));

            let art = artifact_get(&conn, "art-rx").unwrap();
            assert_eq!(art.section_ids, vec![new_sec.clone()]);
            assert!(art.citations.contains_key(&new_chk), "artifact citations={:?}", art.citations);
            assert!(art.content_md.contains(&format!("[[cite:{new_chk}|p.1]]")));

            let fc_back: String = conn
                .query_row("SELECT back FROM flashcard WHERE id = 'fc-rx'", [], |r| r.get(0))
                .unwrap();
            assert!(fc_back.contains(&format!("[[cite:{new_chk}|p.1]]")));

            let sess = tutor_session_get(&conn, "ts-rx").unwrap();
            assert!(sess.messages[0].content.contains(&format!("[[cite:{new_chk}|p.1]]")));
            assert_eq!(sess.messages[0].citations.len(), 1);
            assert_eq!(sess.messages[0].citations[0].chunk_id, new_chk);
            assert_eq!(sess.messages[0].citations[0].section_id, new_sec);

            (new_sec, new_chk)
        };

        // Legacy flags cannot trigger paid upgrades, even on explicit reindex.
        let upgraded = reindex_material(&state, mat.id.clone(), Some(true), |_| {}).await.unwrap();
        assert!(server.received_requests().await.unwrap().is_empty());
        assert_eq!(upgraded.id, mat.id);
        assert_eq!(upgraded.title, "During reindex");
        assert!(!upgraded.vision_used);

        {
            let conn = state.db.lock().unwrap();
            let vis_sec: String = conn
                .query_row(
                    "SELECT id FROM section WHERE material_id = ?1 LIMIT 1",
                    [&mat.id],
                    |r| r.get(0),
                )
                .unwrap();
            let vis_chk: String = conn
                .query_row(
                    "SELECT id FROM chunk WHERE material_id = ?1 LIMIT 1",
                    [&mat.id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_ne!(vis_sec, rx_sec_id);
            assert_ne!(vis_chk, rx_chunk_id);

            let kp_chk: String = conn
                .query_row("SELECT chunk_id FROM knowledge_point_chunk WHERE kp_id = 'kp-rx'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(kp_chk, vis_chk);

            let art = artifact_get(&conn, "art-rx").unwrap();
            assert_eq!(art.section_ids, vec![vis_sec]);
            assert!(art.citations.contains_key(&vis_chk));
            assert!(art.content_md.contains(&format!("[[cite:{vis_chk}|p.1]]")));
        }
    }

    #[tokio::test]
    async fn reusing_local_duplicate_preserves_kp_chunks_sections_and_citations() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        use crate::llm::ModelCaps;
        use crate::providers::{ProviderInput, ProviderKind, set_model_caps, upsert_provider};
        use crate::settings::{AppSettings, ModelRef, ModelRole, set_settings};
        use crate::tasks::artifact_get;

        let dir = tempdir().unwrap();
        let img = dir.path().join("fig.png");
        std::fs::write(&img, b"\x89PNG\r\n\x1a\nfake").unwrap();
        let pdf = dir.path().join("cached_upgrade.pdf");
        std::fs::write(&pdf, b"%PDF-1.4 cached upgrade test").unwrap();

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{ "message": { "content": "Vision diagram insights" } }],
                "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
            })))
            .mount(&server)
            .await;

        let mock = Arc::new(ConfigurableMockSidecar {
            parse_calls: AtomicUsize::new(0),
            image_path: Some(img),
            slide_path: None,
            fail_parse: false,
            fail_embed: false,
        });
        let state = make_test_state(dir.path(), Arc::clone(&mock) as Arc<dyn SidecarClient>);

        {
            let conn = state.db.lock().unwrap();
            let prov = upsert_provider(
                &conn,
                state.secrets.as_ref(),
                ProviderInput {
                    id: None,
                    name: "OpenAI".to_string(),
                    kind: ProviderKind::OpenaiCompatible,
                    base_url: server.uri(),
                    api_key: Some("sk-vis".to_string()),
                },
            )
            .unwrap();
            set_model_caps(
                &conn,
                &prov.id,
                "gpt-4o",
                &ModelCaps {
                    vision: true,
                    json: true,
                    tools: false,
                    reasoning: false,
                    context_window: None,
                },
            )
            .unwrap();
            let mut roles = HashMap::new();
            roles.insert(
                ModelRole::Main,
                ModelRef {
                    provider_id: prov.id,
                    model: "gpt-4o".to_string(),
                },
            );
            set_settings(
                &conn,
                &AppSettings {
                    roles,
                    ..AppSettings::default()
                },
            )
            .unwrap();
        }

        let (c1, c2) = {
            let conn = state.db.lock().unwrap();
            (
                course_create(&conn, "Course 1", None).unwrap(),
                course_create(&conn, "Course 2", None).unwrap(),
            )
        };

        // Import into C1 with vision=false, attach KP/question/artifact
        let m1 = import_material(
            &state,
            pdf.to_string_lossy().into_owned(),
            Some(c1.id.clone()),
            Some(false),
            |_| {},
        )
        .await
        .unwrap();
        let (old_sec_id, old_chunk_id) = {
            let conn = state.db.lock().unwrap();
            let sec_id: String = conn
                .query_row("SELECT id FROM section WHERE material_id = ?1 LIMIT 1", [&m1.id], |r| r.get(0))
                .unwrap();
            let chunk_id: String = conn
                .query_row("SELECT id FROM chunk WHERE material_id = ?1 LIMIT 1", [&m1.id], |r| r.get(0))
                .unwrap();
            let now = now_millis();
            conn.execute(
                "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, created_at, updated_at)
                 VALUES ('kp-ch', ?1, ?2, ?3, 'KP', 'Sum', ?4, ?4)",
                params![&c1.id, &m1.id, &sec_id, now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO knowledge_point_chunk (kp_id, chunk_id, relevance) VALUES ('kp-ch', ?1, 1.0)",
                [&chunk_id],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO artifact (id, course_id, material_id, skill_id, stage, output_type, title, content_md, out_lang, created_at, updated_at)
                 VALUES ('art-ch', ?1, ?2, 'ks.learn.lecture-notes', 'learn', 'document', 'Doc', ?3, 'en-US', ?4, ?4)",
                params![&c1.id, &m1.id, format!("Claim [[cite:{chunk_id}|p.1]]."), now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO artifact_section (artifact_id, section_id, ord) VALUES ('art-ch', ?1, 0)",
                [&sec_id],
            )
            .unwrap();
            (sec_id, chunk_id)
        };

        // Import into C2 with vision=true -> reuse only the local parse
        let _m2 = import_material(
            &state,
            pdf.to_string_lossy().into_owned(),
            Some(c2.id.clone()),
            Some(true),
            |_| {},
        )
        .await
        .unwrap();
        let parse_calls_before = mock.parse_calls.load(Ordering::SeqCst);

        // Re-import into C1 with vision=true -> same id, manual title, sections and citations
        {
            let mut conn = state.db.lock().unwrap();
            material_rename(&mut conn, &m1.id, "My cached copy").unwrap();
        }
        let m1_up = import_material(
            &state,
            pdf.to_string_lossy().into_owned(),
            Some(c1.id.clone()),
            Some(true),
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(m1_up.id, m1.id);
        assert_eq!(m1_up.title, "My cached copy");
        assert!(!m1_up.vision_used);
        assert!(server.received_requests().await.unwrap().is_empty());
        assert_eq!(mock.parse_calls.load(Ordering::SeqCst), parse_calls_before);

        let conn = state.db.lock().unwrap();
        let new_sec: String = conn
            .query_row("SELECT id FROM section WHERE material_id = ?1 LIMIT 1", [&m1.id], |r| r.get(0))
            .unwrap();
        let new_chk: String = conn
            .query_row("SELECT id FROM chunk WHERE material_id = ?1 LIMIT 1", [&m1.id], |r| r.get(0))
            .unwrap();
        assert_eq!(new_sec, old_sec_id);
        assert_eq!(new_chk, old_chunk_id);

        let kp_chk: String = conn
            .query_row("SELECT chunk_id FROM knowledge_point_chunk WHERE kp_id = 'kp-ch'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kp_chk, new_chk);
        let art = artifact_get(&conn, "art-ch").unwrap();
        assert_eq!(art.section_ids, vec![new_sec]);
        assert!(art.citations.contains_key(&new_chk));
    }

    struct StagedRaceSidecar {
        parse_calls: AtomicUsize,
        embed_calls: AtomicUsize,
        fail_first_parse: bool,
        first_started: Arc<tokio::sync::Notify>,
        allow_first_finish: Arc<tokio::sync::Notify>,
    }

    impl SidecarClient for StagedRaceSidecar {
        fn ping(&self) -> BoxFuture<'_, AppResult<SidecarInfo>> {
            Box::pin(async {
                Ok(SidecarInfo {
                    version: "0.1.0".to_string(),
                    python: "3.12.0".to_string(),
                    ..Default::default()
                })
            })
        }

        fn parse(
            &self,
            _params: ParseParams,
            _progress_tx: Option<mpsc::UnboundedSender<SidecarProgress>>,
        ) -> BoxFuture<'_, AppResult<DocTree>> {
            let call_idx = self.parse_calls.fetch_add(1, Ordering::SeqCst);
            let fail_first = self.fail_first_parse;
            let first_started = Arc::clone(&self.first_started);
            let allow_first_finish = Arc::clone(&self.allow_first_finish);
            Box::pin(async move {
                if call_idx == 0 {
                    first_started.notify_one();
                    allow_first_finish.notified().await;
                    if fail_first {
                        return Err(AppError::parse_failed("first import failed"));
                    }
                }
                Ok(DocTree {
                    title: "Concurrent Doc".to_string(),
                    kind: "pdf".to_string(),
                    lang: Some("en".to_string()),
                    page_count: 1,
                    warnings: vec![],
                    sections: vec![DocSection {
                        title: "Intro".to_string(),
                        level: 1,
                        page_start: 1,
                        page_end: 1,
                        children: vec![],
                        blocks: vec![DocBlock {
                            block_type: "text".to_string(),
                            text: Some("Concurrent test content.".to_string()),
                            page: 1,
                            bbox: None,
                            source: Some("native".to_string()),
                            image_path: None,
                            slide_image_path: None,
                        }],
                    }],
                })
            })
        }

        fn embed(&self, params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>> {
            self.embed_calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                let embeddings = params
                    .texts
                    .iter()
                    .map(|_| {
                        let mut v = vec![0.0_f32; EMBEDDING_DIM];
                        v[0] = 1.0;
                        v
                    })
                    .collect();
                Ok(EmbedResponse {
                    embeddings,
                    dim: EMBEDDING_DIM,
                })
            })
        }
    }

    #[tokio::test]
    async fn concurrent_standalone_import_failure_and_success_do_not_poison_material() {
        use crate::materials::material_list;

        let dir = tempdir().unwrap();
        let pdf = dir.path().join("race_standalone.pdf");
        std::fs::write(&pdf, b"%PDF-1.4 race standalone").unwrap();

        let first_started = Arc::new(tokio::sync::Notify::new());
        let allow_first_finish = Arc::new(tokio::sync::Notify::new());
        let sidecar = Arc::new(StagedRaceSidecar {
            parse_calls: AtomicUsize::new(0),
            embed_calls: AtomicUsize::new(0),
            fail_first_parse: true,
            first_started: Arc::clone(&first_started),
            allow_first_finish: Arc::clone(&allow_first_finish),
        });
        let state = make_test_state(dir.path(), Arc::clone(&sidecar) as Arc<dyn SidecarClient>);

        let s1 = Arc::clone(&state);
        let p1 = pdf.to_string_lossy().into_owned();
        let t1 = tokio::spawn(async move { import_material(&s1, p1, None, Some(false), |_| {}).await });

        first_started.notified().await;

        let s2 = Arc::clone(&state);
        let p2 = pdf.to_string_lossy().into_owned();
        let t2 = tokio::spawn(async move { import_material(&s2, p2, None, Some(false), |_| {}).await });

        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        allow_first_finish.notify_one();

        let r1 = t1.await.unwrap();
        let r2 = t2.await.unwrap();

        assert_eq!(r1.unwrap_err().code, "parse_failed");
        let mat2 = r2.expect("second concurrent standalone import must succeed cleanly");
        assert_eq!(mat2.parse_status, ParseStatus::Ready);

        let conn = state.db.lock().unwrap();
        let listed = material_list(&conn, None, false).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, mat2.id);

        let soft_deleted_ready: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM material WHERE parse_status = 'ready' AND deleted_at IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(soft_deleted_ready, 0);
    }

    #[tokio::test]
    async fn concurrent_explicit_course_imports_deduplicate_without_duplicate_parse() {
        use crate::materials::material_list;

        let dir = tempdir().unwrap();
        let pdf = dir.path().join("race_course.pdf");
        std::fs::write(&pdf, b"%PDF-1.4 race course").unwrap();

        let first_started = Arc::new(tokio::sync::Notify::new());
        let allow_first_finish = Arc::new(tokio::sync::Notify::new());
        let sidecar = Arc::new(StagedRaceSidecar {
            parse_calls: AtomicUsize::new(0),
            embed_calls: AtomicUsize::new(0),
            fail_first_parse: false,
            first_started: Arc::clone(&first_started),
            allow_first_finish: Arc::clone(&allow_first_finish),
        });
        let state = make_test_state(dir.path(), Arc::clone(&sidecar) as Arc<dyn SidecarClient>);
        let course = {
            let conn = state.db.lock().unwrap();
            course_create(&conn, "Race Course", None).unwrap()
        };

        let s1 = Arc::clone(&state);
        let p1 = pdf.to_string_lossy().into_owned();
        let c1 = course.id.clone();
        let t1 = tokio::spawn(async move {
            import_material(&s1, p1, Some(c1), Some(false), |_| {}).await
        });

        first_started.notified().await;

        let s2 = Arc::clone(&state);
        let p2 = pdf.to_string_lossy().into_owned();
        let c2 = course.id.clone();
        let t2 = tokio::spawn(async move {
            import_material(&s2, p2, Some(c2), Some(false), |_| {}).await
        });

        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        allow_first_finish.notify_one();

        let m1 = t1.await.unwrap().unwrap();
        let m2 = t2.await.unwrap().unwrap();
        assert_eq!(m1.id, m2.id);
        assert_eq!(sidecar.parse_calls.load(Ordering::SeqCst), 1);
        assert_eq!(sidecar.embed_calls.load(Ordering::SeqCst), 1);

        let conn = state.db.lock().unwrap();
        let listed = material_list(&conn, Some(&course.id), false).unwrap();
        assert_eq!(listed.len(), 1);
    }

    #[tokio::test]
    async fn failed_explicit_course_import_preserves_dest_file_for_reindex_and_remaps_all_citations() {
        use std::sync::atomic::AtomicBool;

        struct RecoverableSidecar {
            fail_parse: AtomicBool,
        }

        impl SidecarClient for RecoverableSidecar {
            fn ping(&self) -> BoxFuture<'_, AppResult<SidecarInfo>> {
                Box::pin(async {
                    Ok(SidecarInfo {
                        version: "0.1.0".to_string(),
                        python: "3.12.0".to_string(),
                        ..Default::default()
                    })
                })
            }
            fn parse(
                &self,
                params: ParseParams,
                _progress_tx: Option<mpsc::UnboundedSender<SidecarProgress>>,
            ) -> BoxFuture<'_, AppResult<DocTree>> {
                let fail = self.fail_parse.load(Ordering::SeqCst);
                let images_dir = params.images_out_dir.clone();
                let slides_dir = params.slides_out_dir.clone();
                Box::pin(async move {
                    // Non-PPTX PDF must NOT pass slides_out_dir
                    assert!(slides_dir.is_none());
                    if let Some(ref idir) = images_dir {
                        let _ = std::fs::write(Path::new(idir).join("fig1.png"), b"\x89PNG\r\n\x1a\n");
                    }
                    if fail {
                        return Err(AppError::parse_failed("temporary parse crash"));
                    }
                    Ok(DocTree {
                        title: "Recoverable Paper".to_string(),
                        kind: "pdf".to_string(),
                        lang: Some("en".to_string()),
                        page_count: 2,
                        warnings: vec![],
                        sections: vec![DocSection {
                            title: "Methods".to_string(),
                            level: 1,
                            page_start: 1,
                            page_end: 2,
                            children: vec![],
                            blocks: vec![DocBlock {
                                block_type: "text".to_string(),
                                text: Some("Spectral attention theorem and proof details.".to_string()),
                                page: 1,
                                bbox: None,
                                source: Some("native".to_string()),
                                image_path: None,
                                slide_image_path: None,
                            }],
                        }],
                    })
                })
            }
            fn embed(&self, params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>> {
                Box::pin(async move {
                    let embeddings = params
                        .texts
                        .iter()
                        .map(|_| {
                            let mut v = vec![0.0_f32; EMBEDDING_DIM];
                            v[0] = 1.0;
                            v
                        })
                        .collect();
                    Ok(EmbedResponse {
                        embeddings,
                        dim: EMBEDDING_DIM,
                    })
                })
            }
        }

        let dir = tempdir().unwrap();
        let src_pdf = dir.path().join("external_upload.pdf");
        std::fs::write(&src_pdf, b"%PDF-1.4 recoverable explicit import").unwrap();

        let sidecar = Arc::new(RecoverableSidecar {
            fail_parse: AtomicBool::new(true),
        });
        let state = make_test_state(dir.path(), Arc::clone(&sidecar) as Arc<dyn SidecarClient>);
        let course = {
            let conn = state.db.lock().unwrap();
            crate::db::ensure_research_library_course(&conn).unwrap();
            assert!(import_scope_lock_prefix(&conn, crate::db::RESEARCH_LIBRARY_COURSE_ID).is_err());
            course_create(&conn, "Explicit Course", None).unwrap()
        };

        // 1. Explicit course import fails -> failed DB row is kept AND dest_file stays on disk!
        let err = import_material(
            &state,
            src_pdf.to_string_lossy().into_owned(),
            Some(course.id.clone()),
            Some(true),
            |_| {},
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "parse_failed");
        // Even if the user deletes the original external upload, reindex must succeed from preserved dest_file!
        std::fs::remove_file(&src_pdf).unwrap();

        let failed_mat = {
            let conn = state.db.lock().unwrap();
            let mats = crate::materials::material_list(&conn, Some(&course.id), false).unwrap();
            assert_eq!(mats.len(), 1);
            assert_eq!(mats[0].parse_status, ParseStatus::Failed);
            assert!(Path::new(&mats[0].file_path).is_file());
            mats[0].clone()
        };

        // 2. Reindex recovers the failed material -> ready, and cleans up temp images/ directory!
        sidecar.fail_parse.store(false, Ordering::SeqCst);
        let recovered = reindex_material(&state, failed_mat.id.clone(), Some(true), |_| {})
            .await
            .unwrap();
        assert_eq!(recovered.id, failed_mat.id);
        assert_eq!(recovered.parse_status, ParseStatus::Ready);

        // Verify no leftover temp `images/` or empty `slides/` subdirectories exist under data_dir/materials
        for entry in std::fs::read_dir(dir.path().join("materials")).unwrap() {
            let p = entry.unwrap().path();
            assert!(
                !p.is_dir(),
                "non-PPTX import must clean up temp asset dir (images/slides): {:?}",
                p
            );
        }

        // 3. Seed review_card, mistake, and research blackboard rows referencing old chunk ID, then reindex
        let old_chk: String = {
            let conn = state.db.lock().unwrap();
            let cid: String = conn
                .query_row(
                    "SELECT id FROM chunk WHERE material_id = ?1 LIMIT 1",
                    [&recovered.id],
                    |r| r.get(0),
                )
                .unwrap();
            let now = now_millis();
            conn.execute(
                "INSERT INTO review_card (id, course_id, front, back, state, reps, lapses, stability, difficulty, due_at, created_at, updated_at)
                 VALUES ('rc_cite', ?1, 'Front', ?2, 'new', 0, 0, 0.0, 0.0, ?3, ?3, ?3)",
                params![course.id, format!("See [[cite:{cid}|p.1]]"), now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO mistake (id, course_id, status, error_type, stem, flawed_rule, invariant_rule, created_at, updated_at)
                 VALUES ('mis_cite', ?1, 'open', 'knowledge_gap', ?2, ?3, ?4, ?5, ?5)",
                params![
                    course.id,
                    format!("Stem [[cite:{cid}|p.1]]"),
                    format!("Flaw [[cite:{cid}]]"),
                    format!("Rule [[cite:{cid}]]"),
                    now
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO research_project (id, title, created_at, updated_at) VALUES ('rp_1', 'Proj', ?1, ?1)",
                [now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO paper (id, material_id, title, created_at, updated_at) VALUES ('pp_1', ?1, 'Paper', ?2, ?2)",
                params![recovered.id, now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO paper_note (id, paper_id, page_number, quote_text, content_md, created_at, updated_at)
                 VALUES ('pn_1', 'pp_1', 1, ?1, ?2, ?3, ?3)",
                params![format!("Quote [[cite:{cid}]]"), format!("Body [[cite:{cid}|p.1]]"), now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO manuscript_section (id, project_id, ord, slug, title, draft_md, updated_at)
                 VALUES ('ms_1', 'rp_1', 0, 'intro', 'Intro', ?1, ?2)",
                params![format!("Draft [[cite:{cid}|p.1]]"), now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO paper_evidence (id, project_id, paper_id, method, metrics_json, updated_at)
                 VALUES ('pe_1', 'rp_1', 'pp_1', ?1, ?2, ?3)",
                params![
                    format!("Method [[cite:{cid}]]"),
                    serde_json::json!([{"metric": "acc", "source": format!("[[cite:{cid}]]")}]).to_string(),
                    now
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO claim_audit (id, project_id, section_id, claim_code, claim_text, claim_hash, evidence_links_json, auditor_note, updated_at)
                 VALUES ('ca_1', 'rp_1', 'ms_1', 'C01', ?1, 'h1', ?2, ?3, ?4)",
                params![
                    format!("Claim [[cite:{cid}]]"),
                    serde_json::json!([format!("chunk:{cid}")]).to_string(),
                    format!("Note [[cite:{cid}]]"),
                    now
                ],
            )
            .unwrap();
            cid
        };

        let _ = reindex_material(&state, recovered.id.clone(), Some(false), |_| {})
            .await
            .unwrap();

        let conn = state.db.lock().unwrap();
        let new_chk: String = conn
            .query_row(
                "SELECT id FROM chunk WHERE material_id = ?1 LIMIT 1",
                [&recovered.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_ne!(new_chk, old_chk);

        let rc_back: String = conn
            .query_row("SELECT back FROM review_card WHERE id = 'rc_cite'", [], |r| r.get(0))
            .unwrap();
        assert!(rc_back.contains(&format!("[[cite:{new_chk}|p.1]]")));

        let (m_stem, m_flaw, m_inv): (String, String, String) = conn
            .query_row(
                "SELECT stem, flawed_rule, invariant_rule FROM mistake WHERE id = 'mis_cite'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert!(m_stem.contains(&new_chk) && m_flaw.contains(&new_chk) && m_inv.contains(&new_chk));

        // Reindexing course materials must leave archived project records untouched.
        let pn_body: String = conn
            .query_row("SELECT content_md FROM paper_note WHERE id = 'pn_1'", [], |r| r.get(0))
            .unwrap();
        assert!(pn_body.contains(&format!("[[cite:{old_chk}|p.1]]")));

        let ms_draft: String = conn
            .query_row("SELECT draft_md FROM manuscript_section WHERE id = 'ms_1'", [], |r| r.get(0))
            .unwrap();
        assert!(ms_draft.contains(&format!("[[cite:{old_chk}|p.1]]")));

        let (pe_meth, pe_metrics): (String, String) = conn
            .query_row("SELECT method, metrics_json FROM paper_evidence WHERE id = 'pe_1'", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert!(pe_meth.contains(&old_chk) && pe_metrics.contains(&old_chk));

        let (ca_claim, ca_links, ca_note): (String, String, String) = conn
            .query_row(
                "SELECT claim_text, evidence_links_json, auditor_note FROM claim_audit WHERE id = 'ca_1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert!(ca_claim.contains(&old_chk));
        assert!(ca_links.contains(&format!("chunk:{old_chk}")));
        assert!(ca_note.contains(&old_chk));
    }
}
