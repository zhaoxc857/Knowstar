use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rusqlite::{Connection, params, params_from_iter, types::Value as SqlValue};

use crate::error::{AppError, AppResult};
use crate::rag::chunker::estimate_tokens;
use crate::rag::search::{rag_search, rag_search_materials};
use crate::settings::ModelRole;
use crate::skills::loader::SkillStepDef;
use crate::skills::template::render_inline_template;
use crate::state::AppState;

use super::context::{expand_section_subtree, parse_model_role, resolve_role_target};
use super::sanitize::sanitize_source_chunk_for_prompt;
use super::types::{RetrievedChunk, ScopeContext, ScopeSectionItem};

fn map_retrieved_chunk_row(
    r: &rusqlite::Row<'_>,
    mat_ord_map: &HashMap<String, i64>,
) -> rusqlite::Result<RetrievedChunk> {
    let mid: String = r.get(1)?;
    Ok(RetrievedChunk {
        id: r.get(0)?,
        material_ord: *mat_ord_map.get(&mid).unwrap_or(&0),
        material_id: mid,
        material_title: r.get(2)?,
        section_id: r.get(3)?,
        section_title: r.get(4)?,
        page_start: r.get(5)?,
        page_end: r.get(6)?,
        ord: r.get(7)?,
        text: r.get(8)?,
    })
}

fn interleave_balanced_chunks(
    mut chunks: Vec<RetrievedChunk>,
    limit: Option<usize>,
) -> Vec<RetrievedChunk> {
    if chunks.len() <= 1 {
        return chunks;
    }
    let target_len = match limit {
        Some(0) => return chunks,
        Some(n) if chunks.len() <= n => return chunks,
        Some(n) => n,
        None => chunks.len(),
    };

    chunks.sort_by(|a, b| {
        a.material_ord
            .cmp(&b.material_ord)
            .then_with(|| a.ord.cmp(&b.ord))
            .then_with(|| a.id.cmp(&b.id))
    });

    // Group by material -> section (preserving first-seen order).
    let mut mat_order: Vec<String> = Vec::new();
    let mut mat_sec_order: HashMap<String, Vec<String>> = HashMap::new();
    let mut buckets: HashMap<(String, String), std::collections::VecDeque<RetrievedChunk>> =
        HashMap::new();

    for c in chunks {
        if !mat_sec_order.contains_key(&c.material_id) {
            mat_order.push(c.material_id.clone());
            mat_sec_order.insert(c.material_id.clone(), Vec::new());
        }
        let sec_list = mat_sec_order.get_mut(&c.material_id).unwrap();
        if !buckets.contains_key(&(c.material_id.clone(), c.section_id.clone())) {
            sec_list.push(c.section_id.clone());
        }
        buckets
            .entry((c.material_id.clone(), c.section_id.clone()))
            .or_default()
            .push_back(c);
    }

    let mut mat_sec_cursor: HashMap<String, usize> =
        mat_order.iter().map(|m| (m.clone(), 0usize)).collect();
    let mut selected = Vec::with_capacity(target_len);

    while selected.len() < target_len {
        let mut progressed = false;
        for mid in &mat_order {
            if selected.len() >= target_len {
                break;
            }
            let Some(secs) = mat_sec_order.get(mid) else {
                continue;
            };
            if secs.is_empty() {
                continue;
            }
            let start_idx = *mat_sec_cursor.get(mid).unwrap_or(&0);
            for offset in 0..secs.len() {
                let idx = (start_idx + offset) % secs.len();
                let key = (mid.clone(), secs[idx].clone());
                if let Some(q) = buckets.get_mut(&key)
                    && let Some(chunk) = q.pop_front()
                {
                    selected.push(chunk);
                    mat_sec_cursor.insert(mid.clone(), (idx + 1) % secs.len());
                    progressed = true;
                    break;
                }
            }
        }
        if !progressed {
            break;
        }
    }

    selected
}

pub(super) fn select_balanced_chunks(chunks: Vec<RetrievedChunk>, top_k: usize) -> Vec<RetrievedChunk> {
    if top_k == 0 || chunks.len() <= top_k {
        return chunks;
    }

    let mut selected = interleave_balanced_chunks(chunks, Some(top_k));
    selected.sort_by(|a, b| {
        a.material_ord
            .cmp(&b.material_ord)
            .then_with(|| a.ord.cmp(&b.ord))
            .then_with(|| a.id.cmp(&b.id))
    });
    selected
}

fn expand_neighbors_batched(
    conn: &Connection,
    chunks: &mut Vec<RetrievedChunk>,
    mat_ord_map: &HashMap<String, i64>,
) -> AppResult<()> {
    if chunks.is_empty() {
        return Ok(());
    }
    let mut seen: HashSet<String> = chunks.iter().map(|c| c.id.clone()).collect();
    let mut ords_by_mat: HashMap<String, HashSet<i64>> = HashMap::new();
    for c in chunks.iter() {
        let entry = ords_by_mat.entry(c.material_id.clone()).or_default();
        if c.ord > 0 {
            entry.insert(c.ord - 1);
        }
        entry.insert(c.ord + 1);
    }

    for (mid, ords_set) in ords_by_mat {
        if ords_set.is_empty() {
            continue;
        }
        let ords: Vec<i64> = ords_set.into_iter().collect();
        for batch in ords.chunks(200) {
            let placeholders = vec!["?"; batch.len()].join(", ");
            let sql = format!(
                "SELECT c.id, c.material_id, m.title, c.section_id, s.title,
                        c.page_start, c.page_end, c.ord, c.text
                 FROM chunk c
                 JOIN section s ON s.id = c.section_id
                 JOIN material m ON m.id = c.material_id
                 WHERE c.material_id = ? AND c.ord IN ({placeholders}) AND m.deleted_at IS NULL"
            );
            let mut bind: Vec<SqlValue> = Vec::with_capacity(1 + batch.len());
            bind.push(SqlValue::Text(mid.clone()));
            for &ord in batch {
                bind.push(SqlValue::Integer(ord));
            }
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(bind), |r| {
                map_retrieved_chunk_row(r, mat_ord_map)
            })?;
            for r in rows {
                let nc = r?;
                if seen.insert(nc.id.clone()) {
                    chunks.push(nc);
                }
            }
        }
    }
    Ok(())
}

fn retrieve_kp_scoped_chunks(
    conn: &Connection,
    scope: &ScopeContext,
    kp_ids: &[String],
    top_k: usize,
    include_neighbors: bool,
) -> AppResult<Vec<RetrievedChunk>> {
    if kp_ids.is_empty() || scope.materials.is_empty() {
        return Ok(Vec::new());
    }
    let roots: Vec<_> = scope
        .sections
        .iter()
        .filter(|s| !s.is_virtual)
        .flat_map(|s| s.section_ids.iter().cloned())
        .collect();
    let allowed: HashSet<_> = expand_section_subtree(conn, &roots)?.into_iter().collect();
    let virtual_materials: HashSet<_> = scope
        .sections
        .iter()
        .filter(|s| s.is_virtual)
        .map(|s| s.material_id.as_str())
        .collect();
    let in_scope = |c: &RetrievedChunk| {
        scope.sections.is_empty()
            || allowed.contains(&c.section_id)
            || virtual_materials.contains(c.material_id.as_str())
    };
    let mat_ord_map: HashMap<String, i64> = scope
        .materials
        .iter()
        .map(|(mid, _, _, _, ord)| (mid.clone(), *ord))
        .collect();
    let mat_ids: Vec<String> = scope.materials.iter().map(|m| m.0.clone()).collect();
    let kp_placeholders = vec!["?"; kp_ids.len()].join(", ");
    let mat_placeholders = vec!["?"; mat_ids.len()].join(", ");

    let sql = format!(
        "SELECT c.id, c.material_id, m.title, c.section_id, s.title,
                c.page_start, c.page_end, c.ord, c.text, kpc.kp_id
         FROM knowledge_point_chunk kpc
         JOIN chunk c ON c.id = kpc.chunk_id
         JOIN section s ON s.id = c.section_id
         JOIN material m ON m.id = c.material_id
         WHERE kpc.kp_id IN ({kp_placeholders})
           AND c.material_id IN ({mat_placeholders})
           AND m.deleted_at IS NULL
         ORDER BY kpc.relevance DESC, c.ord ASC"
    );
    let mut bind: Vec<SqlValue> = Vec::with_capacity(kp_ids.len() + mat_ids.len());
    for kid in kp_ids {
        bind.push(SqlValue::Text(kid.clone()));
    }
    for mid in &mat_ids {
        bind.push(SqlValue::Text(mid.clone()));
    }

    let mut chunks: Vec<RetrievedChunk> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut covered_kps: HashSet<String> = HashSet::new();
    {
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            let chunk = map_retrieved_chunk_row(r, &mat_ord_map)?;
            let kp_id: String = r.get(9)?;
            Ok((chunk, kp_id))
        })?;
        for r in rows {
            let (chunk, kp_id) = r?;
            if !in_scope(&chunk) {
                continue;
            }
            covered_kps.insert(kp_id);
            if seen_ids.insert(chunk.id.clone()) {
                chunks.push(chunk);
            }
        }
    }

    // Fallback to knowledge_point.section_id chunks for KPs without knowledge_point_chunk rows.
    let missing_kps: Vec<String> = kp_ids
        .iter()
        .filter(|id| !covered_kps.contains(id.as_str()))
        .cloned()
        .collect();
    if !missing_kps.is_empty() {
        let m_kp_ph = vec!["?"; missing_kps.len()].join(", ");
        let sec_sql = format!(
            "SELECT c.id, c.material_id, m.title, c.section_id, s.title,
                    c.page_start, c.page_end, c.ord, c.text
             FROM knowledge_point kp
             JOIN chunk c ON c.section_id = kp.section_id
             JOIN section s ON s.id = c.section_id
             JOIN material m ON m.id = c.material_id
             WHERE kp.id IN ({m_kp_ph})
               AND kp.deleted_at IS NULL
               AND c.material_id IN ({mat_placeholders})
               AND m.deleted_at IS NULL
             ORDER BY c.ord ASC"
        );
        let mut sec_bind: Vec<SqlValue> = Vec::with_capacity(missing_kps.len() + mat_ids.len());
        for kid in &missing_kps {
            sec_bind.push(SqlValue::Text(kid.clone()));
        }
        for mid in &mat_ids {
            sec_bind.push(SqlValue::Text(mid.clone()));
        }
        let mut stmt = conn.prepare(&sec_sql)?;
        let rows = stmt.query_map(params_from_iter(sec_bind), |r| {
            map_retrieved_chunk_row(r, &mat_ord_map)
        })?;
        for r in rows {
            let chunk = r?;
            if in_scope(&chunk) && seen_ids.insert(chunk.id.clone()) {
                chunks.push(chunk);
            }
        }
    }

    if include_neighbors && !chunks.is_empty() && (top_k == 0 || chunks.len() < top_k) {
        let sources: HashSet<_> = chunks.iter().map(|c| c.section_id.clone()).collect();
        expand_neighbors_batched(conn, &mut chunks, &mat_ord_map)?;
        chunks.retain(|c| sources.contains(&c.section_id));
    }

    if top_k > 0 && chunks.len() > top_k {
        chunks = select_balanced_chunks(chunks, top_k);
    }

    Ok(chunks)
}

pub(super) fn select_balanced_paper_chunks(mut chunks: Vec<RetrievedChunk>, top_k: usize) -> Vec<RetrievedChunk> {
    if top_k == 0 || chunks.len() <= top_k {
        return chunks;
    }

    let distinct_sections: HashSet<&str> = chunks.iter().map(|c| c.section_id.as_str()).collect();
    if distinct_sections.len() >= 2 {
        return select_balanced_chunks(chunks, top_k);
    }

    // Flat single-section PDF: stride-sample evenly from start to end so intro, methods,
    // experiments, and limitations/conclusion are all represented.
    chunks.sort_by(|a, b| {
        a.material_ord
            .cmp(&b.material_ord)
            .then_with(|| a.ord.cmp(&b.ord))
            .then_with(|| a.id.cmp(&b.id))
    });
    if top_k == 1 {
        return vec![chunks.remove(0)];
    }
    let total = chunks.len();
    let mut picked_indices = Vec::with_capacity(top_k);
    let mut used = HashSet::with_capacity(top_k);
    for slot in 0..top_k {
        let idx = (slot * (total - 1)) / (top_k - 1);
        if used.insert(idx) {
            picked_indices.push(idx);
        }
    }
    picked_indices.sort_unstable();
    picked_indices.into_iter().map(|i| chunks[i].clone()).collect()
}

pub fn retrieve_chunks_sync(
    conn: &Connection,
    scope: &ScopeContext,
    item: Option<&ScopeSectionItem>,
    top_k: usize,
    include_neighbors: bool,
) -> AppResult<Vec<RetrievedChunk>> {
    let mat_ord_map: HashMap<String, i64> = scope
        .materials
        .iter()
        .map(|(mid, _, _, _, ord)| (mid.clone(), *ord))
        .collect();

    let mut chunks: Vec<RetrievedChunk> = Vec::new();

    if let Some(sec_item) = item {
        // Metadata-only paper item has no linked ready PDF material -> return empty cleanly.
        if sec_item.material_id.trim().is_empty() {
            return Ok(Vec::new());
        }
        if !sec_item.is_virtual && !sec_item.section_ids.is_empty() {
            let sub_ids = expand_section_subtree(conn, &sec_item.section_ids)?;
            if !sub_ids.is_empty() {
                let placeholders = vec!["?"; sub_ids.len()].join(", ");
                let sql = format!(
                    "SELECT c.id, c.material_id, m.title, c.section_id, s.title,
                            c.page_start, c.page_end, c.ord, c.text
                     FROM chunk c
                     JOIN section s ON s.id = c.section_id
                     JOIN material m ON m.id = c.material_id
                     WHERE c.section_id IN ({placeholders})
                       AND m.deleted_at IS NULL
                     ORDER BY c.ord ASC"
                );
                let bind: Vec<SqlValue> = sub_ids.into_iter().map(SqlValue::Text).collect();
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(params_from_iter(bind), |r| {
                    map_retrieved_chunk_row(r, &mat_ord_map)
                })?;
                for r in rows {
                    chunks.push(r?);
                }
            }
        }

        if chunks.is_empty() {
            let mut stmt = conn.prepare(
                "SELECT c.id, c.material_id, m.title, c.section_id, s.title,
                        c.page_start, c.page_end, c.ord, c.text
                 FROM chunk c
                 JOIN section s ON s.id = c.section_id
                 JOIN material m ON m.id = c.material_id
                 WHERE c.material_id = ?1
                   AND m.deleted_at IS NULL
                   AND c.page_end >= ?2
                   AND c.page_start <= ?3
                 ORDER BY c.ord ASC",
            )?;
            let rows = stmt.query_map(
                params![sec_item.material_id, sec_item.page_start, sec_item.page_end],
                |r| map_retrieved_chunk_row(r, &mat_ord_map),
            )?;
            for r in rows {
                chunks.push(r?);
            }
        }

        if include_neighbors && !chunks.is_empty() {
            expand_neighbors_batched(conn, &mut chunks, &mat_ord_map)?;
        }

        chunks.sort_by(|a, b| {
            a.material_ord
                .cmp(&b.material_ord)
                .then_with(|| a.ord.cmp(&b.ord))
                .then_with(|| a.id.cmp(&b.id))
        });
        if top_k > 0 && chunks.len() > top_k {
            if sec_item.paper_id.is_some() {
                chunks = select_balanced_paper_chunks(chunks, top_k);
            } else {
                chunks.truncate(top_k);
            }
        }
        return Ok(chunks);
    }

    if scope.materials.is_empty() {
        return Ok(Vec::new());
    }

    // Honor scope.sections (e.g., scope_kind = "section" or explicit sectionIds).
    let explicit_sec_ids: Vec<String> = scope
        .sections
        .iter()
        .filter(|s| !s.is_virtual)
        .flat_map(|s| s.section_ids.iter().cloned())
        .collect();

    let mut allowed_sub_set: Option<HashSet<String>> = None;
    if !explicit_sec_ids.is_empty() {
        let sub_ids = expand_section_subtree(conn, &explicit_sec_ids)?;
        if !sub_ids.is_empty() {
            allowed_sub_set = Some(sub_ids.iter().cloned().collect());
            let mat_ids: Vec<String> = scope.materials.iter().map(|m| m.0.clone()).collect();
            let sec_ph = vec!["?"; sub_ids.len()].join(", ");
            let mat_ph = vec!["?"; mat_ids.len()].join(", ");
            let sql = format!(
                "SELECT c.id, c.material_id, m.title, c.section_id, s.title,
                        c.page_start, c.page_end, c.ord, c.text
                 FROM chunk c
                 JOIN section s ON s.id = c.section_id
                 JOIN material m ON m.id = c.material_id
                 WHERE c.section_id IN ({sec_ph})
                   AND c.material_id IN ({mat_ph})
                   AND m.deleted_at IS NULL
                 ORDER BY c.ord ASC"
            );
            let mut bind: Vec<SqlValue> = Vec::with_capacity(sub_ids.len() + mat_ids.len());
            for sid in sub_ids {
                bind.push(SqlValue::Text(sid));
            }
            for mid in mat_ids {
                bind.push(SqlValue::Text(mid));
            }
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(bind), |r| {
                map_retrieved_chunk_row(r, &mat_ord_map)
            })?;
            for r in rows {
                chunks.push(r?);
            }
        }
    }

    if chunks.is_empty() && allowed_sub_set.is_none() {
        let mat_ids: Vec<String> = scope.materials.iter().map(|m| m.0.clone()).collect();
        let placeholders = vec!["?"; mat_ids.len()].join(", ");
        let sql = format!(
            "SELECT c.id, c.material_id, m.title, c.section_id, s.title,
                    c.page_start, c.page_end, c.ord, c.text
             FROM chunk c
             JOIN section s ON s.id = c.section_id
             JOIN material m ON m.id = c.material_id
             WHERE c.material_id IN ({placeholders})
               AND m.deleted_at IS NULL
             ORDER BY c.ord ASC"
        );
        let bind: Vec<SqlValue> = mat_ids.into_iter().map(SqlValue::Text).collect();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            map_retrieved_chunk_row(r, &mat_ord_map)
        })?;
        for r in rows {
            chunks.push(r?);
        }
    }

    if include_neighbors && !chunks.is_empty() && (top_k == 0 || chunks.len() < top_k) {
        expand_neighbors_batched(conn, &mut chunks, &mat_ord_map)?;
        if let Some(ref allowed_secs) = allowed_sub_set {
            chunks.retain(|c| allowed_secs.contains(&c.section_id));
        }
    }

    if top_k > 0 && chunks.len() > top_k {
        chunks = select_balanced_chunks(chunks, top_k);
    } else {
        chunks.sort_by(|a, b| {
            a.material_ord
                .cmp(&b.material_ord)
                .then_with(|| a.ord.cmp(&b.ord))
                .then_with(|| a.id.cmp(&b.id))
        });
    }
    Ok(chunks)
}

pub async fn execute_retrieve_step(
    state: &Arc<AppState>,
    scope: &ScopeContext,
    step: &SkillStepDef,
    item: Option<&ScopeSectionItem>,
    env: &minijinja::Environment<'_>,
    ctx_val: &serde_json::Value,
) -> AppResult<serde_json::Value> {
    let top_k = step
        .with
        .get("top_k")
        .and_then(|v| v.as_u64())
        .unwrap_or(24) as usize;
    let include_neighbors = step
        .with
        .get("include_neighbors")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let query_opt = match step.with.get("query").and_then(|v| v.as_str()) {
        Some(raw) => {
            let rendered = render_inline_template(env, raw, ctx_val)?;
            let trimmed = rendered.trim().to_string();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        }
        None => None,
    };

    let kp_ids: Vec<String> = ctx_val
        .get("kpIds")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();

    let has_kp_priority = item.is_none() && query_opt.is_none() && !kp_ids.is_empty();
    let mut chunks = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        if has_kp_priority {
            let mut kp_chunks =
                retrieve_kp_scoped_chunks(&conn, scope, &kp_ids, top_k, include_neighbors)?;
            // A focused practice set should never be padded with passages
            // from unrelated chapters just to fill the retrieval budget.
            let focused_practice =
                ctx_val.get("skillId").and_then(|s| s.as_str()) == Some("ks.practice.generate");
            if !focused_practice && (top_k == 0 || kp_chunks.len() < top_k) {
                let backfill =
                    retrieve_chunks_sync(&conn, scope, None, top_k, include_neighbors)?;
                let mut seen: HashSet<String> = kp_chunks.iter().map(|c| c.id.clone()).collect();
                for c in backfill {
                    if seen.insert(c.id.clone()) {
                        kp_chunks.push(c);
                        if top_k > 0 && kp_chunks.len() >= top_k {
                            break;
                        }
                    }
                }
            }
            kp_chunks
        } else {
            retrieve_chunks_sync(&conn, scope, item, top_k, include_neighbors)?
        }
    };

    let mut has_rag_hits = false;
    let item_has_empty_material = item.is_some_and(|i| i.material_id.trim().is_empty());
    if let Some(query) = query_opt
        && !scope.materials.is_empty()
        && !item_has_empty_material
    {
        let (allowed_section_ids, virtual_page_bounds): (
            Option<HashSet<String>>,
            Option<(i32, i32)>,
        ) = {
            let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
            if let Some(sec_item) = item {
                if !sec_item.is_virtual && !sec_item.section_ids.is_empty() {
                    let expanded = expand_section_subtree(&conn, &sec_item.section_ids)?;
                    if expanded.is_empty() {
                        (None, Some((sec_item.page_start, sec_item.page_end)))
                    } else {
                        (Some(expanded.into_iter().collect()), None)
                    }
                } else {
                    (None, Some((sec_item.page_start, sec_item.page_end)))
                }
            } else {
                let explicit_sec_ids: Vec<String> = scope
                    .sections
                    .iter()
                    .filter(|s| !s.is_virtual)
                    .flat_map(|s| s.section_ids.iter().cloned())
                    .collect();
                if explicit_sec_ids.is_empty() {
                    (None, None)
                } else {
                    let expanded = expand_section_subtree(&conn, &explicit_sec_ids)?;
                    if expanded.is_empty() {
                        (None, None)
                    } else {
                        (Some(expanded.into_iter().collect()), None)
                    }
                }
            }
        };

        let rag_fetch_limit = if allowed_section_ids.is_some() || virtual_page_bounds.is_some() {
            (top_k.max(8).saturating_mul(3) as u32).clamp(12, 50)
        } else {
            (top_k.max(1) as u32).clamp(1, 50)
        };

        let search_res = if scope.scope_kind == "research_project" {
            let scoped_mat_ids: Vec<String> = if let Some(sec_item) = item {
                vec![sec_item.material_id.clone()]
            } else {
                scope.materials.iter().map(|m| m.0.clone()).collect()
            };
            rag_search_materials(
                state,
                query,
                None,
                None,
                None,
                Some(scoped_mat_ids),
                Some(rag_fetch_limit),
            )
            .await
        } else {
            let mat_filter = item
                .map(|i| i.material_id.clone())
                .or_else(|| scope.material_id.clone());
            let plan_filter = if mat_filter.is_none() {
                scope.plan_id.clone()
            } else {
                None
            };
            let course_filter = if mat_filter.is_none() && plan_filter.is_none() {
                scope.course_id.clone()
            } else {
                None
            };

            rag_search(
                state,
                query,
                course_filter,
                mat_filter,
                plan_filter,
                Some(rag_fetch_limit),
            )
            .await
        };

        if let Ok(hits) = search_res
            && !hits.is_empty()
        {
            let mut hit_seen = HashSet::new();
            let hit_ids: Vec<String> = hits
                .into_iter()
                .map(|h| h.chunk_id)
                .filter(|id| hit_seen.insert(id.clone()))
                .collect();
            let allowed_mat_ids: Vec<String> = if let Some(sec_item) = item {
                vec![sec_item.material_id.clone()]
            } else {
                scope.materials.iter().map(|m| m.0.clone()).collect()
            };
            if !hit_ids.is_empty() && !allowed_mat_ids.is_empty() {
                let mat_ord_map: HashMap<String, i64> = scope
                    .materials
                    .iter()
                    .map(|(mid, _, _, _, ord)| (mid.clone(), *ord))
                    .collect();
                let mut rag_by_id: HashMap<String, RetrievedChunk> = HashMap::new();
                {
                    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
                    let placeholders = vec!["?"; hit_ids.len()].join(", ");
                    let mat_ph = vec!["?"; allowed_mat_ids.len()].join(", ");
                    let sql = format!(
                        "SELECT c.id, c.material_id, m.title, c.section_id, s.title,
                                c.page_start, c.page_end, c.ord, c.text
                         FROM chunk c
                         JOIN section s ON s.id = c.section_id
                         JOIN material m ON m.id = c.material_id
                         WHERE c.id IN ({placeholders})
                           AND c.material_id IN ({mat_ph})
                           AND m.deleted_at IS NULL"
                    );
                    let mut bind: Vec<SqlValue> =
                        Vec::with_capacity(hit_ids.len() + allowed_mat_ids.len());
                    for hid in &hit_ids {
                        bind.push(SqlValue::Text(hid.clone()));
                    }
                    for mid in allowed_mat_ids {
                        bind.push(SqlValue::Text(mid));
                    }
                    let mut stmt = conn.prepare(&sql)?;
                    let rows = stmt.query_map(params_from_iter(bind), |r| {
                        let mid: String = r.get(1)?;
                        Ok(RetrievedChunk {
                            id: r.get(0)?,
                            material_ord: *mat_ord_map.get(&mid).unwrap_or(&0),
                            material_id: mid,
                            material_title: r.get(2)?,
                            section_id: r.get(3)?,
                            section_title: r.get(4)?,
                            page_start: r.get(5)?,
                            page_end: r.get(6)?,
                            ord: r.get(7)?,
                            text: r.get(8)?,
                        })
                    })?;
                    for r in rows {
                        let chunk = r?;
                        let in_sec = allowed_section_ids
                            .as_ref()
                            .is_none_or(|set| set.contains(&chunk.section_id));
                        let in_pages = virtual_page_bounds
                            .is_none_or(|(ps, pe)| chunk.page_end >= ps && chunk.page_start <= pe);
                        if in_sec && in_pages {
                            rag_by_id.insert(chunk.id.clone(), chunk);
                        }
                    }
                }
                let mut rag_chunks: Vec<RetrievedChunk> = hit_ids
                    .iter()
                    .filter_map(|id| rag_by_id.remove(id))
                    .collect();
                if !rag_chunks.is_empty() {
                    has_rag_hits = true;
                    if top_k > 0 && rag_chunks.len() > top_k {
                        rag_chunks.truncate(top_k);
                    }
                    let direct_ids: HashSet<String> =
                        rag_chunks.iter().map(|c| c.id.clone()).collect();

                    if include_neighbors && (top_k == 0 || rag_chunks.len() < top_k) {
                        let mut expanded = rag_chunks.clone();
                        {
                            let conn =
                                state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
                            expand_neighbors_batched(&conn, &mut expanded, &mat_ord_map)?;
                        }
                        let mut neighbor_only: Vec<RetrievedChunk> = expanded
                            .into_iter()
                            .filter(|c| {
                                !direct_ids.contains(&c.id)
                                    && allowed_section_ids
                                        .as_ref()
                                        .is_none_or(|set| set.contains(&c.section_id))
                                    && virtual_page_bounds
                                        .is_none_or(|(ps, pe)| c.page_end >= ps && c.page_start <= pe)
                            })
                            .collect();
                        neighbor_only.sort_by(|a, b| {
                            a.material_ord
                                .cmp(&b.material_ord)
                                .then_with(|| a.ord.cmp(&b.ord))
                                .then_with(|| a.id.cmp(&b.id))
                        });
                        if top_k > 0 {
                            let rem = top_k.saturating_sub(rag_chunks.len());
                            neighbor_only.truncate(rem);
                        }
                        rag_chunks.extend(neighbor_only);
                    }

                    let rag_seen: HashSet<String> =
                        rag_chunks.iter().map(|c| c.id.clone()).collect();
                    let mut backfill: Vec<RetrievedChunk> = chunks
                        .into_iter()
                        .filter(|c| !rag_seen.contains(&c.id))
                        .collect();
                    if top_k == 0 {
                        if item.is_none() && !has_kp_priority && backfill.len() > 1 {
                            backfill = interleave_balanced_chunks(backfill, None);
                        }
                        rag_chunks.extend(backfill);
                    } else if rag_chunks.len() < top_k {
                        let remaining = top_k - rag_chunks.len();
                        if backfill.len() > remaining {
                            if item.is_none() && !has_kp_priority {
                                backfill = interleave_balanced_chunks(backfill, Some(remaining));
                            } else {
                                backfill.sort_by(|a, b| {
                                    a.material_ord
                                        .cmp(&b.material_ord)
                                        .then_with(|| a.ord.cmp(&b.ord))
                                        .then_with(|| a.id.cmp(&b.id))
                                });
                                backfill.truncate(remaining);
                            }
                        }
                        rag_chunks.extend(backfill);
                    }
                    // Keep RAG relevance priority (`[direct_hits..., neighbors..., backfill...]`)
                    // until AFTER token-budget trimming, then sort into reading order!
                    chunks = rag_chunks;
                }
            }
        }
    }

    // Apply model context-window token budgeting when configured (always keep >= 1 chunk).
    let role_str = step
        .with
        .get("role")
        .and_then(|v| v.as_str())
        .or_else(|| ctx_val.get("role").and_then(|v| v.as_str()));
    let role_req = parse_model_role(role_str).unwrap_or(ModelRole::Main);
    let model_cw = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        resolve_role_target(&conn, state.secrets.as_ref(), role_req)
            .ok()
            .and_then(|t| {
                let provider = state.llm.provider_for(&t.config, t.model_caps.clone());
                provider.capabilities(&t.model).context_window
            })
    };
    let token_budget = step
        .with
        .get("max_context_tokens")
        .and_then(|v| v.as_u64())
        .map(|v| v as usize)
        .or_else(|| model_cw.map(|w| ((w as f64) * 0.55) as usize))
        .map(|b| b.clamp(1_500, 48_000));

    if item.is_none() && !has_kp_priority && !has_rag_hits && chunks.len() > 1 {
        chunks = interleave_balanced_chunks(chunks, None);
    }

    let mut kept_chunks: Vec<RetrievedChunk> = Vec::with_capacity(chunks.len());
    let mut acc_tokens = 0usize;

    for mut chunk in chunks {
        chunk.text = sanitize_source_chunk_for_prompt(&chunk.text);
        if chunk.text.is_empty() {
            continue;
        }
        let line = format!("[chunk:{}|p.{}] {}", chunk.id, chunk.page_start, chunk.text);
        let line_tokens = estimate_tokens(&line);
        if let Some(budget) = token_budget
            && !kept_chunks.is_empty()
            && acc_tokens + line_tokens > budget
        {
            break;
        }
        acc_tokens += line_tokens;
        kept_chunks.push(chunk);
    }

    kept_chunks.sort_by(|a, b| {
        a.material_ord
            .cmp(&b.material_ord)
            .then_with(|| a.ord.cmp(&b.ord))
            .then_with(|| a.id.cmp(&b.id))
    });

    let formatted_context = kept_chunks
        .iter()
        .map(|chunk| format!("[chunk:{}|p.{}] {}", chunk.id, chunk.page_start, chunk.text))
        .collect::<Vec<_>>()
        .join("\n\n");
    let chunks = kept_chunks;

    let section_ids: Vec<String> = {
        let mut seen = HashSet::new();
        chunks
            .iter()
            .filter_map(|c| {
                if seen.insert(c.section_id.clone()) {
                    Some(c.section_id.clone())
                } else {
                    None
                }
            })
            .collect()
    };

    Ok(serde_json::json!({
        "chunks": chunks,
        "formattedContext": formatted_context,
        "sectionIds": section_ids,
    }))
}
