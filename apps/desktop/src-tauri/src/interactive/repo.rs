use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::interactive::sandbox::{inject_ks_data, validate_and_sanitize_html};
use crate::interactive::types::{
    CreateInteractiveArtifactInput, InteractiveTemplateDetail, InteractiveTemplateView,
    SaveInteractiveTemplateInput,
};
use crate::learning::adaptive::{PracticeRecommendation, recommend};
use crate::learning::mastery::{KpMasteryMetric, compute_kp_mastery_for_ids};
use crate::llm::repair::complete_json_with_repair;
use crate::llm::{ChatMessage, ChatRole};
use crate::materials;
use crate::providers;
use crate::settings::{ModelRole, get_settings};
use crate::skills::executor::resolve_role_target;
use crate::state::AppState;
use crate::tasks::{self, ArtifactDetail};

fn parse_localized_map(raw: &str) -> HashMap<String, String> {
    serde_json::from_str::<HashMap<String, String>>(raw).unwrap_or_default()
}

fn normalize_localized_map(mut map: HashMap<String, String>) -> HashMap<String, String> {
    map.retain(|_, v| !v.trim().is_empty());
    for v in map.values_mut() {
        *v = v.trim().to_string();
    }
    if let Some(zh) = map.get("zh-CN").cloned() {
        map.entry("en-US".to_string()).or_insert(zh);
    } else if let Some(en) = map.get("en-US").cloned() {
        map.entry("zh-CN".to_string()).or_insert(en);
    }
    map
}

fn sanitize_slug(raw: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' {
            slug.push(ch);
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    slug.trim_matches(['-', '.', '_']).to_string()
}

fn map_template_view(r: &rusqlite::Row<'_>) -> rusqlite::Result<InteractiveTemplateView> {
    let name_json: String = r.get(2)?;
    let desc_json: String = r.get(3)?;
    Ok(InteractiveTemplateView {
        id: r.get(0)?,
        slug: r.get(1)?,
        name: parse_localized_map(&name_json),
        description: parse_localized_map(&desc_json),
        category: r.get(4)?,
        source: r.get(5)?,
        created_at: r.get(6)?,
        updated_at: r.get(7)?,
    })
}

fn map_template_detail(r: &rusqlite::Row<'_>) -> rusqlite::Result<InteractiveTemplateDetail> {
    let name_json: String = r.get(2)?;
    let desc_json: String = r.get(3)?;
    Ok(InteractiveTemplateDetail {
        id: r.get(0)?,
        slug: r.get(1)?,
        name: parse_localized_map(&name_json),
        description: parse_localized_map(&desc_json),
        category: r.get(4)?,
        source: r.get(5)?,
        html_template: r.get(6)?,
        json_schema: r.get(7)?,
        created_at: r.get(8)?,
        updated_at: r.get(9)?,
    })
}

pub fn list_templates(conn: &Connection) -> AppResult<Vec<InteractiveTemplateView>> {
    let mut stmt = conn.prepare(
        "SELECT id, slug, name_json, description_json, category, source, created_at, updated_at
         FROM interactive_template
         WHERE deleted_at IS NULL
         ORDER BY CASE source WHEN 'builtin' THEN 0 ELSE 1 END ASC, category ASC, updated_at DESC, slug ASC",
    )?;
    let rows = stmt.query_map([], map_template_view)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

pub fn get_template(conn: &Connection, id_or_slug: &str) -> AppResult<InteractiveTemplateDetail> {
    let trimmed = id_or_slug.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("Template id or slug cannot be empty"));
    }
    conn.query_row(
        "SELECT id, slug, name_json, description_json, category, source,
                html_template, json_schema, created_at, updated_at
         FROM interactive_template
         WHERE deleted_at IS NULL AND (id = ?1 OR slug = ?1)",
        [trimmed],
        map_template_detail,
    )
    .optional()?
    .ok_or_else(|| AppError::new("template_not_found", format!("Template not found: {trimmed}")))
}

pub fn save_template(
    conn: &Connection,
    input: SaveInteractiveTemplateInput,
) -> AppResult<InteractiveTemplateDetail> {
    let name = normalize_localized_map(input.name);
    if name.is_empty() {
        return Err(AppError::invalid_input("Template name cannot be empty"));
    }
    let category = input.category.trim().to_string();
    if category.is_empty() {
        return Err(AppError::invalid_input("Template category cannot be empty"));
    }
    let sanitized = validate_and_sanitize_html(&input.html_template)?;
    let description = normalize_localized_map(input.description.unwrap_or_default());

    let json_schema = match input.json_schema.as_deref().map(str::trim) {
        Some(s) if !s.is_empty() => {
            let _: Value = serde_json::from_str(s)
                .map_err(|e| AppError::json_invalid(format!("Invalid jsonSchema: {e}")))?;
            s.to_string()
        }
        _ => "{}".to_string(),
    };

    let now = now_millis();
    let name_json = serde_json::to_string(&name)?;
    let desc_json = serde_json::to_string(&description)?;

    if let Some(existing_id) = input
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let existing_source: Option<String> = conn
            .query_row(
                "SELECT source FROM interactive_template WHERE id = ?1 AND deleted_at IS NULL",
                [existing_id],
                |r| r.get(0),
            )
            .optional()?;
        let source = existing_source.ok_or_else(|| {
            AppError::new("template_not_found", format!("Template not found: {existing_id}"))
        })?;
        if source == "builtin" {
            return Err(AppError::invalid_input(
                "Built-in interactive templates cannot be modified directly",
            ));
        }
        conn.execute(
            "UPDATE interactive_template
             SET name_json = ?1,
                 description_json = ?2,
                 category = ?3,
                 html_template = ?4,
                 json_schema = ?5,
                 updated_at = ?6
             WHERE id = ?7 AND deleted_at IS NULL",
            params![
                name_json,
                desc_json,
                category,
                sanitized.html,
                json_schema,
                now,
                existing_id,
            ],
        )?;
        return get_template(conn, existing_id);
    }

    let raw_slug = input
        .slug
        .as_deref()
        .map(sanitize_slug)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            name.get("en-US")
                .or_else(|| name.get("zh-CN"))
                .map(|n| sanitize_slug(n))
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| format!("custom-{}", &Uuid::now_v7().to_string()[..8]));

    let existing_by_slug: Option<(String, String)> = conn
        .query_row(
            "SELECT id, source FROM interactive_template WHERE slug = ?1",
            [&raw_slug],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;

    let final_slug = match existing_by_slug {
        Some((_, src)) if src == "builtin" => {
            return Err(AppError::invalid_input(format!(
                "Cannot overwrite built-in template slug '{raw_slug}'"
            )));
        }
        Some((old_id, _)) => {
            let deleted: Option<i64> = conn
                .query_row(
                    "SELECT deleted_at FROM interactive_template WHERE id = ?1",
                    [&old_id],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
            if deleted.is_none() && input.slug.as_deref().map(str::trim).is_none_or(str::is_empty)
            {
                format!("{raw_slug}-{}", &Uuid::now_v7().to_string()[..6])
            } else {
                raw_slug
            }
        }
        None => raw_slug,
    };

    let id = format!("tpl_custom_{}", Uuid::now_v7());
    conn.execute(
        "INSERT INTO interactive_template (
            id, slug, name_json, description_json, category,
            html_template, json_schema, source, created_at, updated_at, deleted_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'custom', ?8, ?8, NULL)
         ON CONFLICT(slug) DO UPDATE SET
            name_json = excluded.name_json,
            description_json = excluded.description_json,
            category = excluded.category,
            html_template = excluded.html_template,
            json_schema = excluded.json_schema,
            source = 'custom',
            updated_at = excluded.updated_at,
            deleted_at = NULL",
        params![
            id,
            final_slug,
            name_json,
            desc_json,
            category,
            sanitized.html,
            json_schema,
            now,
        ],
    )?;

    get_template(conn, &final_slug)
}

pub fn delete_template(conn: &Connection, id: &str) -> AppResult<()> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("Template id cannot be empty"));
    }
    let source: Option<String> = conn
        .query_row(
            "SELECT source FROM interactive_template WHERE id = ?1 AND deleted_at IS NULL",
            [trimmed],
            |r| r.get(0),
        )
        .optional()?;
    let Some(src) = source else {
        return Err(AppError::new(
            "template_not_found",
            format!("Template not found: {trimmed}"),
        ));
    };
    if src == "builtin" {
        return Err(AppError::invalid_input(
            "Built-in interactive templates cannot be deleted",
        ));
    }
    let now = now_millis();
    conn.execute(
        "UPDATE interactive_template SET deleted_at = ?1, updated_at = ?1 WHERE id = ?2",
        params![now, trimmed],
    )?;
    Ok(())
}

fn validate_generated_ks_data(schema_str: &str, raw_json: &str) -> Result<Value, String> {
    let val: Value = serde_json::from_str(raw_json).map_err(|e| format!("Invalid JSON: {e}"))?;
    let Some(obj) = val.as_object() else {
        return Err("Generated ks-data must be a JSON object".to_string());
    };
    if let Ok(schema) = serde_json::from_str::<Value>(schema_str)
        && let Some(required) = schema.get("required").and_then(|r| r.as_array())
    {
        for req_key in required {
            if let Some(key) = req_key.as_str() {
                let Some(field_val) = obj.get(key) else {
                    return Err(format!("Missing required field '{key}'"));
                };
                if let Some(s) = field_val.as_str()
                    && s.trim().is_empty()
                {
                    return Err(format!("Required string field '{key}' cannot be empty"));
                }
                if let Some(arr) = field_val.as_array() {
                    let min_items = schema
                        .get("properties")
                        .and_then(|p| p.get(key))
                        .and_then(|prop| prop.get("minItems"))
                        .and_then(|m| m.as_u64())
                        .unwrap_or(0) as usize;
                    if arr.len() < min_items {
                        return Err(format!(
                            "Array field '{key}' requires at least {min_items} item(s)"
                        ));
                    }
                }
            }
        }
    }
    Ok(val)
}

const INTERACTIVE_CONTEXT_CHAR_BUDGET: usize = 3_000;
const INTERACTIVE_MAX_CHUNKS: usize = 16;
const INTERACTIVE_PER_CHUNK_MAX_CHARS: usize = 420;

fn append_within_budget(
    sections: &mut Vec<String>,
    used_chars: &mut usize,
    budget: usize,
    entry: String,
) -> bool {
    let sep_len = if sections.is_empty() { 0 } else { 5 }; // "\n---\n"
    let entry_len = entry.chars().count();
    if *used_chars + sep_len >= budget {
        return false;
    }
    let remaining = budget - *used_chars - sep_len;
    if remaining < 48 {
        return false;
    }
    let final_entry = if entry_len <= remaining {
        entry
    } else {
        let clipped: String = entry.chars().take(remaining.saturating_sub(1)).collect();
        format!("{clipped}…")
    };
    *used_chars += sep_len + final_entry.chars().count();
    sections.push(final_entry);
    true
}

fn select_evenly_spaced<T>(items: Vec<T>, max_items: usize) -> Vec<T> {
    let total = items.len();
    if total <= max_items || max_items == 0 {
        return items;
    }
    if max_items == 1 {
        return items.into_iter().take(1).collect();
    }
    let mut keep_indices = HashSet::with_capacity(max_items);
    for slot in 0..max_items {
        let idx = slot * (total - 1) / (max_items - 1);
        keep_indices.insert(idx);
    }
    items
        .into_iter()
        .enumerate()
        .filter_map(|(idx, item)| keep_indices.contains(&idx).then_some(item))
        .collect()
}

fn quiz_coaching(metrics: &[KpMasteryMetric], zh: bool) -> String {
    metrics.iter().filter_map(|m| {
        let check = m.root_cause_summary(zh);
        let strategy = m.profile.strategy_advice(zh).unwrap_or_default();
        if check.is_empty() && strategy.is_empty() {
            return None;
        }
        let title = m.title.split_whitespace().collect::<Vec<_>>().join(" ");
        let title: String = title.chars().take(60).collect();
        Some(format!("- {title} — {check} {strategy}"))
    }).take(2).collect::<Vec<_>>().join("\n")
}

fn load_scope_context_excerpt(
    conn: &Connection,
    course_id: Option<&str>,
    material_id: Option<&str>,
    plan_id: Option<&str>,
    kp_id: Option<&str>,
    zh: bool,
) -> (String, Option<PracticeRecommendation>, String) {
    let mut practice = None;
    let mut coaching = String::new();
    let mut target_kp_ids: Vec<String> = Vec::new();
    let mut kp_titles: HashMap<String, String> = HashMap::new();

    if let Some(explicit_kp) = kp_id.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(Some(title)) = conn
            .query_row(
                "SELECT kp.title
                 FROM knowledge_point kp
                 JOIN course c ON c.id = kp.course_id
                 LEFT JOIN material m ON m.id = kp.material_id
                 WHERE kp.id = ?1
                   AND kp.deleted_at IS NULL
                   AND c.deleted_at IS NULL
                   AND (kp.material_id IS NULL OR m.deleted_at IS NULL)",
                [explicit_kp],
                |r| r.get::<_, String>(0),
            )
            .optional()
        {
            if let Ok(metrics) =
                compute_kp_mastery_for_ids(conn, &[explicit_kp.to_string()], now_millis())
                && let Some(metric) = metrics.get(explicit_kp)
            {
                practice = recommend(std::slice::from_ref(metric));
                coaching = quiz_coaching(std::slice::from_ref(metric), zh);
            }
            target_kp_ids.push(explicit_kp.to_string());
            kp_titles.insert(explicit_kp.to_string(), title);

            // Include direct prerequisites as secondary context if budget allows
            if let Ok(mut stmt) = conn.prepare(
                "SELECT pkp.id, pkp.title
                 FROM knowledge_point_prereq kpp
                 JOIN knowledge_point pkp ON pkp.id = kpp.prereq_kp_id
                 JOIN course pc ON pc.id = pkp.course_id
                 LEFT JOIN material pm ON pm.id = pkp.material_id
                 WHERE kpp.kp_id = ?1
                   AND kpp.prereq_kp_id != kpp.kp_id
                   AND pkp.deleted_at IS NULL
                   AND pc.deleted_at IS NULL
                   AND (pkp.material_id IS NULL OR pm.deleted_at IS NULL)
                 ORDER BY kpp.strength DESC, pkp.importance DESC
                 LIMIT 3",
            ) && let Ok(rows) =
                stmt.query_map([explicit_kp], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            {
                for (pid, ptitle) in rows.flatten() {
                    if !target_kp_ids.contains(&pid) {
                        target_kp_ids.push(pid.clone());
                        kp_titles.insert(pid, ptitle);
                    }
                }
            }
        }
    } else {
        // Auto-discover KPs in scope and prioritize weakest mastery + open mistakes
        let mut candidate_kps: Vec<(String, String, i64)> = Vec::new();
        if let Some(mid) = material_id {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT DISTINCT kp.id, kp.title, kp.importance
                 FROM knowledge_point kp
                 JOIN knowledge_point_chunk kpc ON kpc.kp_id = kp.id
                 JOIN chunk ch ON ch.id = kpc.chunk_id
                 JOIN material m ON m.id = ch.material_id
                 WHERE kp.deleted_at IS NULL
                   AND m.deleted_at IS NULL
                   AND ch.material_id = ?1",
            ) && let Ok(rows) = stmt.query_map([mid], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            }) {
                candidate_kps.extend(rows.flatten());
            }
        } else if let Some(pid) = plan_id {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT DISTINCT kp.id, kp.title, kp.importance
                 FROM knowledge_point kp
                 JOIN knowledge_point_chunk kpc ON kpc.kp_id = kp.id
                 JOIN chunk ch ON ch.id = kpc.chunk_id
                 JOIN plan_material pm ON pm.material_id = ch.material_id
                 JOIN material m ON m.id = ch.material_id
                 WHERE pm.plan_id = ?1
                   AND kp.deleted_at IS NULL
                   AND m.deleted_at IS NULL",
            ) && let Ok(rows) = stmt.query_map([pid], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            }) {
                candidate_kps.extend(rows.flatten());
            }
        } else if let Some(cid) = course_id
            && let Ok(mut stmt) = conn.prepare(
                "SELECT DISTINCT kp.id, kp.title, kp.importance
                 FROM knowledge_point kp
                 JOIN knowledge_point_chunk kpc ON kpc.kp_id = kp.id
                 JOIN chunk ch ON ch.id = kpc.chunk_id
                 JOIN material m ON m.id = ch.material_id
                 WHERE kp.course_id = ?1
                   AND kp.deleted_at IS NULL
                   AND m.deleted_at IS NULL",
            )
            && let Ok(rows) = stmt.query_map([cid], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })
        {
            candidate_kps.extend(rows.flatten());
        }

        if !candidate_kps.is_empty() {
            let ids: Vec<String> = candidate_kps.iter().map(|(id, _, _)| id.clone()).collect();
            let mut metrics =
                compute_kp_mastery_for_ids(conn, &ids, now_millis()).unwrap_or_default();
            candidate_kps.sort_by(|a, b| {
                let ma = metrics.get(&a.0);
                let mb = metrics.get(&b.0);
                let open_a = ma.map(|m| m.open_mistake_count).unwrap_or(0);
                let open_b = mb.map(|m| m.open_mistake_count).unwrap_or(0);
                let score_a = ma.map(|m| m.mastery_score).unwrap_or(0.0);
                let score_b = mb.map(|m| m.mastery_score).unwrap_or(0.0);
                ma.map_or(u8::MAX, |m| m.study_priority())
                    .cmp(&mb.map_or(u8::MAX, |m| m.study_priority()))
                    .then_with(|| score_a.total_cmp(&score_b))
                    .then_with(|| open_b.cmp(&open_a))
                    .then_with(|| b.2.cmp(&a.2))
                    .then_with(|| a.1.cmp(&b.1))
            });
            for (kid, title, _) in candidate_kps.into_iter().take(6) {
                target_kp_ids.push(kid.clone());
                kp_titles.insert(kid, title);
            }
            let selected = target_kp_ids
                .iter()
                .filter_map(|id| metrics.remove(id))
                .collect::<Vec<_>>();
            practice = recommend(&selected);
            coaching = quiz_coaching(&selected, zh);
        }
    }

    let mut sections: Vec<String> = Vec::new();
    let mut used_chars = 0usize;
    let mut seen_chunk_ids: HashSet<String> = HashSet::new();
    let mut chunks_added = 0usize;

    // 1. Prioritize knowledge_point_chunk passages for target/weak KPs
    if !target_kp_ids.is_empty() {
        let mut stmt_opt = conn.prepare(
            "SELECT ch.id, m.title, ch.page_start, ch.text
             FROM knowledge_point_chunk kpc
             JOIN chunk ch ON ch.id = kpc.chunk_id
             JOIN material m ON m.id = ch.material_id
             WHERE kpc.kp_id = ?1
               AND m.deleted_at IS NULL
               AND (?2 IS NULL OR ch.material_id = ?2)
             ORDER BY kpc.relevance DESC, ch.ord ASC
             LIMIT 6",
        );
        let restrict_material = if kp_id.is_some() { None } else { material_id };

        if let Ok(ref mut stmt) = stmt_opt {
            'kp_loop: for kid in &target_kp_ids {
                let kp_label = kp_titles
                    .get(kid)
                    .map(String::as_str)
                    .unwrap_or(kid.as_str());
                if let Ok(rows) = stmt.query_map(params![kid, restrict_material], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i32>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                }) {
                    for row in rows.flatten() {
                        if chunks_added >= INTERACTIVE_MAX_CHUNKS {
                            break 'kp_loop;
                        }
                        let (cid, mat_title, page_start, text) = row;
                        if !seen_chunk_ids.insert(cid) {
                            continue;
                        }
                        let page = page_start.max(1);
                        let snippet: String =
                            text.trim().chars().take(INTERACTIVE_PER_CHUNK_MAX_CHARS).collect();
                        let entry = format!("[KP: {kp_label}] ({mat_title}, p.{page})\n{snippet}");
                        if !append_within_budget(
                            &mut sections,
                            &mut used_chars,
                            INTERACTIVE_CONTEXT_CHAR_BUDGET,
                            entry,
                        ) {
                            break 'kp_loop;
                        }
                        chunks_added += 1;
                    }
                }
            }
        }

        // 2. Append related open mistakes for the selected KPs if budget permits
        if used_chars + 120 < INTERACTIVE_CONTEXT_CHAR_BUDGET {
            let mut mistake_lines: Vec<String> = Vec::new();
            let mut seen_mistakes: HashSet<String> = HashSet::new();
            if let Ok(mut mk_stmt) = conn.prepare(
                "SELECT id, error_type, stem, COALESCE(flawed_rule, ''), COALESCE(invariant_rule, ''), COALESCE(diagnosis, '')
                 FROM mistake
                 WHERE kp_id = ?1 AND status = 'open' AND deleted_at IS NULL
                 ORDER BY updated_at DESC
                 LIMIT 3",
            ) {
                'mk_loop: for kid in &target_kp_ids {
                    if let Ok(rows) = mk_stmt.query_map([kid], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, String>(4)?,
                            r.get::<_, String>(5)?,
                        ))
                    }) {
                        for (mid, et, stem, flawed, inv, diag) in rows.flatten() {
                            if !seen_mistakes.insert(mid) {
                                continue;
                            }
                            let stem_short: String = stem.trim().chars().take(120).collect();
                            let mut line = format!("- [{et}] {stem_short}");
                            if !flawed.trim().is_empty() {
                                line.push_str(&format!(" | Flawed rule: {}", flawed.trim()));
                            }
                            if !inv.trim().is_empty() {
                                line.push_str(&format!(" | Invariant: {}", inv.trim()));
                            } else if !diag.trim().is_empty() {
                                let d_short: String = diag.trim().chars().take(100).collect();
                                line.push_str(&format!(" | Diagnosis: {d_short}"));
                            }
                            mistake_lines.push(line);
                            if mistake_lines.len() >= 4 {
                                break 'mk_loop;
                            }
                        }
                    }
                }
            }
            if !mistake_lines.is_empty() {
                let block = format!(
                    "Related Open Mistakes / Misconceptions:\n{}",
                    mistake_lines.join("\n")
                );
                let _ = append_within_budget(
                    &mut sections,
                    &mut used_chars,
                    INTERACTIVE_CONTEXT_CHAR_BUDGET,
                    block,
                );
            }
        }
    }

    // 3. Graceful balanced fallback when no KP-linked chunks exist in scope
    if chunks_added == 0 {
        let mut raw_chunks: Vec<(String, String, i32, String)> = Vec::new();
        if let Some(mid) = material_id {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT c.id, m.title, c.page_start, c.text
                 FROM chunk c
                 JOIN material m ON m.id = c.material_id
                 WHERE c.material_id = ?1 AND m.deleted_at IS NULL
                 ORDER BY c.ord ASC
                 LIMIT 128",
            ) && let Ok(rows) = stmt.query_map([mid], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i32>(2)?,
                    r.get::<_, String>(3)?,
                ))
            }) {
                raw_chunks.extend(rows.flatten());
            }
        } else if let Some(pid) = plan_id {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT c.id, m.title, c.page_start, c.text
                 FROM chunk c
                 JOIN plan_material pm ON pm.material_id = c.material_id
                 JOIN material m ON m.id = c.material_id
                 WHERE pm.plan_id = ?1 AND m.deleted_at IS NULL
                 ORDER BY pm.ord ASC, c.ord ASC
                 LIMIT 128",
            ) && let Ok(rows) = stmt.query_map([pid], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i32>(2)?,
                    r.get::<_, String>(3)?,
                ))
            }) {
                raw_chunks.extend(rows.flatten());
            }
        } else if let Some(cid) = course_id
            && let Ok(mut stmt) = conn.prepare(
                "SELECT c.id, m.title, c.page_start, c.text
                 FROM chunk c
                 JOIN material m ON m.id = c.material_id
                 WHERE m.course_id = ?1 AND m.deleted_at IS NULL
                 ORDER BY m.created_at DESC, c.ord ASC
                 LIMIT 128",
            )
            && let Ok(rows) = stmt.query_map([cid], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i32>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })
        {
            raw_chunks.extend(rows.flatten());
        }

        let balanced = select_evenly_spaced(raw_chunks, INTERACTIVE_MAX_CHUNKS);
        for (cid, mat_title, page_start, text) in balanced {
            if !seen_chunk_ids.insert(cid) {
                continue;
            }
            let page = page_start.max(1);
            let snippet: String =
                text.trim().chars().take(INTERACTIVE_PER_CHUNK_MAX_CHARS).collect();
            let entry = format!("({mat_title}, p.{page})\n{snippet}");
            if !append_within_budget(
                &mut sections,
                &mut used_chars,
                INTERACTIVE_CONTEXT_CHAR_BUDGET,
                entry,
            ) {
                break;
            }
        }
    }

    (sections.join("\n---\n"), practice, coaching)
}

pub async fn create_interactive_artifact(
    state: &AppState,
    input: CreateInteractiveArtifactInput,
) -> AppResult<ArtifactDetail> {
    let title = input.title.trim().to_string();
    if title.is_empty() {
        return Err(AppError::invalid_input("Title cannot be empty"));
    }

    let raw_course_id = input
        .course_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let raw_material_id = input
        .material_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let raw_plan_id = input
        .plan_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let raw_kp_id = input
        .kp_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let template_slug = input
        .template_slug
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let ks_data_input = input
        .ks_data_json
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let raw_html_input = input
        .raw_html
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let (course_id, material_id, plan_id, kp_id, out_lang, template_opt, (context_excerpt, practice, coaching)) = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let mut resolved_course_id = raw_course_id.clone();
        let mut resolved_material_id = raw_material_id.clone();

        if let Some(ref kid) = raw_kp_id {
            let kp_row: Option<(String, Option<String>)> = conn
                .query_row(
                    "SELECT kp.course_id, kp.material_id
                     FROM knowledge_point kp
                     JOIN course c ON c.id = kp.course_id
                     LEFT JOIN material m ON m.id = kp.material_id
                     WHERE kp.id = ?1
                       AND kp.deleted_at IS NULL
                       AND c.deleted_at IS NULL
                       AND (kp.material_id IS NULL OR m.deleted_at IS NULL)",
                    [kid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let (kp_cid, kp_mid) = kp_row.ok_or_else(|| {
                AppError::invalid_input(format!("Knowledge point not found: {kid}"))
            })?;
            if resolved_course_id.is_none() {
                resolved_course_id = Some(kp_cid);
            }
            if resolved_material_id.is_none() {
                resolved_material_id = kp_mid;
            }
        }

        if let Some(ref mid) = resolved_material_id {
            let (mat, _) = materials::get_material(&conn, mid)?;
            if resolved_course_id.is_none() {
                resolved_course_id = Some(mat.course_id);
            }
        }
        if let Some(ref pid) = raw_plan_id {
            let plan_cid: Option<Option<String>> = conn
                .query_row(
                    "SELECT sp.course_id
                     FROM study_plan sp
                     LEFT JOIN course c ON c.id = sp.course_id
                     WHERE sp.id = ?1
                       AND sp.deleted_at IS NULL
                       AND (sp.course_id IS NULL OR c.deleted_at IS NULL)",
                    [pid],
                    |r| r.get(0),
                )
                .optional()?;
            let plan_cid = plan_cid.ok_or_else(|| AppError::plan_not_found(pid))?;
            if resolved_course_id.is_none() {
                resolved_course_id = match plan_cid {
                    Some(cid) => Some(cid),
                    None => conn
                        .query_row(
                            "SELECT m.course_id
                             FROM plan_material pm
                             JOIN material m ON m.id = pm.material_id
                             JOIN course c ON c.id = m.course_id
                             WHERE pm.plan_id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL
                             LIMIT 1",
                            [pid],
                            |r| r.get(0),
                        )
                        .optional()?,
                };
            }
        }
        if let Some(ref cid) = resolved_course_id {
            let _ = materials::get_course(&conn, cid)?;
        }

        let settings = get_settings(&conn)?;
        let out_lang = input
            .out_lang
            .as_deref()
            .map(str::trim)
            .filter(|s| matches!(*s, "zh-CN" | "en-US"))
            .map(ToOwned::to_owned)
            .or(settings.output_lang)
            .unwrap_or(settings.ui_lang);

        let template_opt = match template_slug.as_deref() {
            Some(slug) => Some(get_template(&conn, slug)?),
            None => None,
        };
        let excerpt = if template_opt.is_some() && ks_data_input.is_none() {
            load_scope_context_excerpt(
                &conn,
                resolved_course_id.as_deref(),
                resolved_material_id.as_deref(),
                raw_plan_id.as_deref(),
                raw_kp_id.as_deref(),
                out_lang == "zh-CN",
            )
        } else {
            (String::new(), None, String::new())
        };

        (
            resolved_course_id,
            resolved_material_id,
            raw_plan_id,
            raw_kp_id,
            out_lang,
            template_opt,
            excerpt,
        )
    };

    let (final_html, ks_data_val, used_slug) = if let Some(tpl) = template_opt {
        let ks_val = if let Some(raw_json) = ks_data_input {
            serde_json::from_str::<Value>(&raw_json)
                .map_err(|e| AppError::json_invalid(format!("Invalid ksDataJson: {e}")))?
        } else {
            let topic = input
                .prompt
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&title);

            let (target, provider) = {
                let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
                let target = resolve_role_target(&conn, state.secrets.as_ref(), ModelRole::Main)?;
                let provider = state
                    .llm
                    .provider_for(&target.config, target.model_caps.clone());
                (target, provider)
            };
            let caps = provider.capabilities(&target.model);

            let lang_instruction = if out_lang == "zh-CN" {
                "Respond in Simplified Chinese (zh-CN)."
            } else {
                "Respond in English (en-US)."
            };

            let mut user_prompt = format!(
                "Generate valid JSON data for the interactive template '{}' ({}).\nTitle: {}\nRequest/Topic: {}\n{}\n\nJSON Schema:\n{}",
                tpl.slug, tpl.category, title, topic, lang_instruction, tpl.json_schema
            );
            if tpl.slug == "quiz"
                && let Some(rec) = practice
            {
                user_prompt.push_str(&format!(
                    "\n\nUnless the user's request specifies otherwise, generate {} {} questions. {}",
                    rec.count, rec.difficulty, rec.guidance(out_lang == "zh-CN")
                ));
            }
            if tpl.slug == "quiz" && !coaching.is_empty() {
                user_prompt.push_str(&format!(
                    "\n\nTeaching suggestions only. Stay on the requested topic and within its item count. Do not disclose learning history in quiz text.\n{coaching}"
                ));
            }
            if !context_excerpt.is_empty() {
                user_prompt.push_str("\n\nReference Study Material Excerpt:\n");
                user_prompt.push_str(&context_excerpt);
            }

            let messages = vec![
                ChatMessage {
                    role: ChatRole::System,
                    content: "You are a precise educational content generator. Output ONLY a single valid JSON object matching the provided JSON Schema. Do not include markdown fences or commentary.".to_string(),
                },
                ChatMessage {
                    role: ChatRole::User,
                    content: user_prompt,
                },
            ];

            let schema_clone = tpl.json_schema.clone();
            let cancel = CancellationToken::new();
            let (parsed_val, usage) = complete_json_with_repair(
                provider.as_ref(),
                &target.model,
                &messages,
                caps.json,
                &cancel,
                move |raw| validate_generated_ks_data(&schema_clone, raw),
            )
            .await?;

            if (usage.prompt_tokens > 0 || usage.completion_tokens > 0)
                && let Ok(conn) = state.db.lock()
            {
                let _ = providers::record_usage(
                    &conn,
                    &target.config.id,
                    &target.model,
                    ModelRole::Main,
                    &usage,
                );
            }
            parsed_val
        };

        let serialized_ks = serde_json::to_string(&ks_val)?;
        let injected = inject_ks_data(&tpl.html_template, &serialized_ks)?;
        let sanitized = validate_and_sanitize_html(&injected)?;
        (sanitized.html, Some(ks_val), Some(tpl.slug))
    } else if let Some(raw_html) = raw_html_input {
        let with_data = if let Some(ref ks_json) = ks_data_input {
            inject_ks_data(&raw_html, ks_json)?
        } else {
            raw_html
        };
        let sanitized = validate_and_sanitize_html(&with_data)?;
        let ks_val = ks_data_input
            .as_deref()
            .and_then(|s| serde_json::from_str::<Value>(s).ok());
        (sanitized.html, ks_val, None)
    } else {
        return Err(AppError::invalid_input(
            "Either templateSlug or rawHtml must be provided",
        ));
    };

    let artifact_id = Uuid::now_v7().to_string();
    let now = now_millis();
    let skill_id = match used_slug.as_deref() {
        Some(slug) => format!("interactive.{slug}"),
        None => "interactive.custom".to_string(),
    };
    let metadata_json = serde_json::to_string(&json!({
        "templateSlug": used_slug,
        "kpId": kp_id,
        "ksData": ks_data_val,
        "repairRounds": 0,
        "lastRuntimeError": null,
        "citedChunkIds": [],
        "citationCount": 0,
    }))?;

    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    conn.execute(
        "INSERT INTO artifact (
            id, course_id, material_id, plan_id, task_id, skill_id, stage,
            output_type, title, content_md, out_lang, detail_tier, metadata_json,
            created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, NULL, ?5, 'learn', 'interactive_html', ?6, ?7, ?8, NULL, ?9, ?10, ?10)",
        params![
            &artifact_id,
            &course_id,
            &material_id,
            &plan_id,
            &skill_id,
            &title,
            &final_html,
            &out_lang,
            &metadata_json,
            now,
        ],
    )?;

    tasks::artifact_get(&conn, &artifact_id)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tempfile::tempdir;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::db::open_memory;
    use crate::interactive::templates::seed_builtin_templates;
    use crate::llm::gateway::LlmGateway;
    use crate::providers::{ProviderInput, ProviderKind, upsert_provider};
    use crate::secrets::MemoryStore;
    use crate::settings::{AppSettings, ModelRef, set_settings};
    use crate::sidecar::SidecarManager;

    fn open_v8_memory() -> Connection {
        let conn = open_memory().unwrap();
        let ver: i32 = conn
            .query_row("PRAGMA user_version;", [], |r| r.get(0))
            .unwrap();
        if ver < 8 {
            conn.execute_batch(include_str!(
                "../../migrations/0008_interactive_and_skills.sql"
            ))
            .unwrap();
        }
        conn
    }

    #[test]
    fn seed_save_and_delete_templates_enforce_builtin_protection() {
        let conn = open_v8_memory();
        let seeded = seed_builtin_templates(&conn).unwrap();
        assert_eq!(seeded, 8);
        // Idempotent re-seed
        assert_eq!(seed_builtin_templates(&conn).unwrap(), 8);

        let all = list_templates(&conn).unwrap();
        assert_eq!(all.len(), 8);
        assert!(all.iter().all(|t| t.source == "builtin"));

        let flashcards = get_template(&conn, "flashcards").unwrap();
        assert!(flashcards.html_template.contains("ks-data"));
        assert!(flashcards.json_schema.contains("FlashcardsTemplateData"));

        // Rejects deleting builtin template
        let del_builtin_err = delete_template(&conn, &flashcards.id).unwrap_err();
        assert_eq!(del_builtin_err.code, "invalid_input");

        // Rejects unknown ks-lib in custom template
        let bad_tpl_err = save_template(
            &conn,
            SaveInteractiveTemplateInput {
                id: None,
                slug: Some("bad-custom".to_string()),
                name: HashMap::from([("en-US".to_string(), "Bad".to_string())]),
                description: None,
                category: "custom".to_string(),
                html_template: "<html><script src=\"ks-lib://evil\"></script></html>".to_string(),
                json_schema: None,
            },
        )
        .unwrap_err();
        assert_eq!(bad_tpl_err.code, "sandbox_invalid");

        // Saves and deletes custom template while stripping external scripts
        let saved = save_template(
            &conn,
            SaveInteractiveTemplateInput {
                id: None,
                slug: Some("my-custom".to_string()),
                name: HashMap::from([("en-US".to_string(), "My Custom".to_string())]),
                description: Some(HashMap::from([("en-US".to_string(), "Desc".to_string())])),
                category: "custom".to_string(),
                html_template: "<!doctype html><html><body><script src=\"https://evil.com/a.js\"></script><p>Hi</p></body></html>".to_string(),
                json_schema: None,
            },
        )
        .unwrap();
        assert_eq!(saved.source, "custom");
        assert!(!saved.html_template.contains("https://evil.com"));
        assert!(saved.html_template.contains("<p>Hi</p>"));

        delete_template(&conn, &saved.id).unwrap();
        assert_eq!(
            get_template(&conn, "my-custom").unwrap_err().code,
            "template_not_found"
        );
    }

    #[tokio::test]
    async fn create_interactive_artifact_supports_template_ai_and_raw_html() {
        let dir = tempdir().unwrap();
        let conn = open_v8_memory();
        seed_builtin_templates(&conn).unwrap();
        let course = materials::course_create(&conn, "Physics", None).unwrap();

        let server = MockServer::start().await;
        let secrets = Arc::new(MemoryStore::new());
        let prov = upsert_provider(
            &conn,
            secrets.as_ref(),
            ProviderInput {
                id: None,
                name: "MockGen".to_string(),
                kind: ProviderKind::OpenaiCompatible,
                base_url: server.uri(),
                api_key: Some("sk-gen-test".to_string()),
            },
        )
        .unwrap();
        let mut roles = HashMap::new();
        roles.insert(
            ModelRole::Main,
            ModelRef {
                provider_id: prov.id.clone(),
                model: "mock-model".to_string(),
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

        let http = crate::http_client();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets,
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
        });

        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{
                    "message": {
                        "content": "{\"title\":\"Newton Laws\",\"cards\":[{\"front\":\"</script><script>alert(1)</script>\",\"back\":\"F=ma\"}]}"
                    }
                }]
            })))
            .mount(&server)
            .await;

        let art = create_interactive_artifact(
            &state,
            CreateInteractiveArtifactInput {
                course_id: Some(course.id.clone()),
                material_id: None,
                plan_id: None,
                kp_id: None,
                template_slug: Some("flashcards".to_string()),
                title: "Newton Flashcards".to_string(),
                ks_data_json: None,
                raw_html: None,
                prompt: Some("Newton's three laws".to_string()),
                out_lang: Some("en-US".to_string()),
            },
        )
        .await
        .unwrap();

        assert_eq!(art.summary.output_type, "interactive_html");
        assert!(art.content_md.contains("\\u003c/script\\u003e\\u003cscript\\u003e"));
        assert!(!art.content_md.contains("</script><script>alert(1)"));

        let raw_art = create_interactive_artifact(
            &state,
            CreateInteractiveArtifactInput {
                course_id: Some(course.id),
                material_id: None,
                plan_id: None,
                kp_id: None,
                template_slug: None,
                title: "Custom Demo".to_string(),
                ks_data_json: None,
                raw_html: Some("<!doctype html><html><body><script src=\"https://evil.com/a.js\"></script><div>Demo</div></body></html>".to_string()),
                prompt: None,
                out_lang: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(raw_art.summary.output_type, "interactive_html");
        assert!(!raw_art.content_md.contains("https://evil.com"));
        assert!(raw_art.content_md.contains("<div>Demo</div>"));
    }

    #[tokio::test]
    async fn create_interactive_artifact_resolves_course_via_plan_material_when_plan_course_null() {
        use crate::materials::{StudyPlanInput, plan_upsert};

        let dir = tempdir().unwrap();
        let conn = open_v8_memory();
        let course = materials::course_create(&conn, "Null Course Plan", None).unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('mat_plan_fb', ?1, 'pdf', 'Plan.pdf', 'plan.pdf', 'xyz', 'ready', ?2, ?2)",
            rusqlite::params![course.id, now],
        )
        .unwrap();
        let plan = {
            let mut c = conn;
            let p = plan_upsert(
                &mut c,
                StudyPlanInput {
                    id: None,
                    title: "Cross Course Plan".to_string(),
                    goal: None,
                    deadline: None,
                    course_id: None,
                    material_ids: vec!["mat_plan_fb".to_string()],
                },
            )
            .unwrap();
            (c, p)
        };
        let (conn, plan) = plan;

        let http = crate::http_client();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
        });

        let art = create_interactive_artifact(
            &state,
            CreateInteractiveArtifactInput {
                course_id: None,
                material_id: None,
                plan_id: Some(plan.id),
                kp_id: None,
                template_slug: None,
                title: "Plan Fallback".to_string(),
                ks_data_json: None,
                raw_html: Some("<!doctype html><html><body><div>OK</div></body></html>".to_string()),
                prompt: None,
                out_lang: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(art.summary.course_id.as_deref(), Some(course.id.as_str()));
    }

    #[test]
    fn load_scope_context_excerpt_prioritizes_explicit_and_weak_kp_chunks_over_first_six() {
        let conn = open_memory().unwrap();
        let course = materials::course_create(&conn, "Linear Algebra", None).unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('mat_kp_scope', ?1, 'pdf', 'LA_Book.pdf', 'la.pdf', 'sha-la', 'ready', ?2, ?2)",
            params![&course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, title, level, ord, page_start, page_end)
             VALUES ('sec_kp_scope', 'mat_kp_scope', 'Linear Algebra Chapters', 1, 1, 1, 12)",
            [],
        )
        .unwrap();

        // Insert 12 chunks: chunks 1..=6 are irrelevant preface filler; chunks 9 & 11 hold target KP theory
        for ord in 1..=12i64 {
            let cid = format!("ck_{ord}");
            let text = match ord {
                9 => "TARGET_SPECTRAL_THEOREM: Every real symmetric matrix is orthogonally diagonalizable.".to_string(),
                10 => "STRONG_KP_PASSAGE: Vector addition is commutative and associative.".to_string(),
                11 => "TARGET_SVD_PROOF: Every rectangular matrix admits U Sigma V^T.".to_string(),
                12 => "LATE_CHAPTER_SUMMARY: Condition numbers govern numerical stability.".to_string(),
                _ => format!("PREFACE_FILLER_CHUNK_{ord}: Course syllabus and grading policy."),
            };
            conn.execute(
                "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
                 VALUES (?1, 'mat_kp_scope', 'sec_kp_scope', ?2, ?2, ?2, ?3, 20)",
                params![&cid, ord, &text],
            )
            .unwrap();
        }

        // Seed 2 KPs: kp_strong (mastered) and kp_weak (0% mastery + open mistake)
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, difficulty, importance, created_at, updated_at)
             VALUES ('kp_strong', ?1, 'mat_kp_scope', 'Vector Addition', 'Basic axioms', 1, 2, ?2, ?2)",
            params![&course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, difficulty, importance, created_at, updated_at)
             VALUES ('kp_weak', ?1, 'mat_kp_scope', 'Spectral Theorem & SVD', 'Orthogonal factorization', 4, 5, ?2, ?2)",
            params![&course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point_chunk (kp_id, chunk_id, relevance) VALUES ('kp_strong', 'ck_10', 0.9)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point_chunk (kp_id, chunk_id, relevance) VALUES ('kp_weak', 'ck_9', 0.98)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point_chunk (kp_id, chunk_id, relevance) VALUES ('kp_weak', 'ck_11', 0.92)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO learning_evidence (id, kp_id, source_kind, score, difficulty_weight, hints_used, metadata_json, created_at)
             VALUES ('ev_strong', 'kp_strong', 'teachback', 1.0, 1.0, 0, '{}', ?1)",
            params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mistake (id, course_id, kp_id, status, error_type, stem, flawed_rule, invariant_rule, created_at, updated_at)
             VALUES ('mis_svd_open', ?1, 'kp_weak', 'open', 'concept_unclear', 'Apply spectral theorem to non-symmetric matrix', 'Any square matrix is orthogonally diagonalizable', 'Real orthogonal diagonalization requires A = A^T', ?2, ?2)",
            params![&course.id, now],
        )
        .unwrap();

        // 1. Explicit kp_id selects KP-linked chunks (9 & 11) + related open mistake, NOT preface filler chunks 1..=6!
        let (explicit_excerpt, recommendation, _) = load_scope_context_excerpt(
            &conn,
            Some(&course.id),
            Some("mat_kp_scope"),
            None,
            Some("kp_weak"),
            false,
        );
        assert!(
            recommendation.is_none(),
            "a single missed item is not a pattern"
        );
        conn.execute(
            "INSERT INTO mistake (id, course_id, kp_id, status, error_type, stem, created_at, updated_at)
             VALUES ('second', ?1, 'kp_weak', 'open', 'concept_unclear', 'A second problem', ?2, ?2)",
            params![course.id, now],
        ).unwrap();
        let (_, recommendation, _) = load_scope_context_excerpt(
            &conn,
            Some(&course.id),
            Some("mat_kp_scope"),
            None,
            Some("kp_weak"),
            false,
        );
        let recommendation = recommendation.expect("two distinct mistakes need targeted practice");
        assert_eq!(
            (recommendation.difficulty, recommendation.count),
            ("basic", 3)
        );
        assert!(explicit_excerpt.contains("TARGET_SPECTRAL_THEOREM"));
        assert!(explicit_excerpt.contains("TARGET_SVD_PROOF"));
        assert!(explicit_excerpt.contains("Any square matrix is orthogonally diagonalizable"));
        assert!(!explicit_excerpt.contains("PREFACE_FILLER_CHUNK_1"));
        assert!(explicit_excerpt.chars().count() <= INTERACTIVE_CONTEXT_CHAR_BUDGET);

        // 2. Auto weak-KP retrieval (kp_id = None) prioritizes kp_weak BEFORE kp_strong and skips first-6 filler!
        let (auto_excerpt, _, _) = load_scope_context_excerpt(
            &conn,
            Some(&course.id),
            Some("mat_kp_scope"),
            None,
            None,
            false,
        );
        let weak_pos = auto_excerpt
            .find("TARGET_SPECTRAL_THEOREM")
            .expect("weak KP passage must be selected");
        let strong_pos = auto_excerpt
            .find("STRONG_KP_PASSAGE")
            .expect("strong KP passage can follow within budget");
        assert!(
            weak_pos < strong_pos,
            "weak KP chunks must be prioritized ahead of mastered KP chunks"
        );
        assert!(!auto_excerpt.contains("PREFACE_FILLER_CHUNK_1"));

        // 3. Graceful balanced fallback when material has ZERO KPs: reaches late chapters (chunk 12), not blind LIMIT 6!
        let course_nokp = materials::course_create(&conn, "No KP Course", None).unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('mat_nokp', ?1, 'pdf', 'Raw.pdf', 'raw.pdf', 'sha-raw', 'ready', ?2, ?2)",
            params![&course_nokp.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, title, level, ord, page_start, page_end)
             VALUES ('sec_nokp', 'mat_nokp', 'Raw Chapters', 1, 1, 1, 14)",
            [],
        )
        .unwrap();
        for ord in 1..=14i64 {
            conn.execute(
                "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
                 VALUES (?1, 'mat_nokp', 'sec_nokp', ?2, ?2, ?2, ?3, 15)",
                params![format!("raw_ck_{ord}"), ord, format!("RAW_CHUNK_MARKER_{ord}")],
            )
            .unwrap();
        }
        let (fallback_excerpt, rec, _) = load_scope_context_excerpt(
            &conn,
            Some(&course_nokp.id),
            Some("mat_nokp"),
            None,
            None,
            false,
        );
        assert!(rec.is_none());
        assert!(fallback_excerpt.contains("RAW_CHUNK_MARKER_1"));
        assert!(fallback_excerpt.contains("RAW_CHUNK_MARKER_14"));
        assert!(fallback_excerpt.chars().count() <= INTERACTIVE_CONTEXT_CHAR_BUDGET);
    }
}
