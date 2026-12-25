use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value as SqlValue};

use crate::error::{AppError, AppResult};
use crate::learning::mastery::{Guidance, LearningProfile, RootCause, root_cause_summary};
use crate::learning::mistakes::MISTAKE_MATERIAL_SQL;
use crate::llm::{ChatMessage, ChatRole};
use crate::providers;
use crate::rag::chunker::estimate_tokens;
use crate::settings::{self, ModelRole};

use super::types::{ResolvedRoleTarget, ScopeContext, ScopeSectionItem};

pub fn resolve_scope_context(
    conn: &Connection,
    scope_kind: &str,
    scope_id: &str,
    requested_section_ids: Option<&[String]>,
) -> AppResult<ScopeContext> {
    resolve_scope_context_with_options(conn, scope_kind, scope_id, requested_section_ids, false)
}

pub fn resolve_scope_context_with_options(
    conn: &Connection,
    scope_kind: &str,
    scope_id: &str,
    requested_section_ids: Option<&[String]>,
    allow_empty_materials: bool,
) -> AppResult<ScopeContext> {
    resolve_scope_context_with_options_and_papers(
        conn,
        scope_kind,
        scope_id,
        requested_section_ids,
        allow_empty_materials,
        None,
    )
}

pub fn resolve_scope_context_with_options_and_papers(
    conn: &Connection,
    scope_kind: &str,
    scope_id: &str,
    requested_section_ids: Option<&[String]>,
    allow_empty_materials: bool,
    requested_paper_ids: Option<&[String]>,
) -> AppResult<ScopeContext> {
    let scope_id = scope_id.trim();
    if scope_id.is_empty() {
        return Err(AppError::invalid_input("scopeId cannot be empty"));
    }

    let mut course_id: Option<String> = None;
    let mut material_id: Option<String> = None;
    let mut plan_id: Option<String> = None;
    let mut research_project_id: Option<String> = None;
    let mut paper_id: Option<String> = None;
    let mut paper_ids: Vec<String> = Vec::new();
    let default_title: String;
    let mut materials: Vec<(String, String, String, i32, i64)> = Vec::new();
    let mut explicit_sections = requested_section_ids
        .map(|s| {
            s.iter()
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    match scope_kind {
        "section" => {
            let row: Option<(String, String, String, String, i32)> = conn
                .query_row(
                    "SELECT s.material_id, m.course_id, m.title, s.title, m.page_count
                     FROM section s
                     JOIN material m ON m.id = s.material_id
                     JOIN course c ON c.id = m.course_id
                     WHERE s.id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL",
                    [scope_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?;
            let (mid, cid, mtitle, stitle, page_count) =
                row.ok_or_else(|| AppError::invalid_input(format!("Section not found: {scope_id}")))?;
            course_id = Some(cid.clone());
            material_id = Some(mid.clone());
            default_title = stitle;
            materials.push((mid, cid, mtitle, page_count, 0));
            if explicit_sections.is_empty() {
                explicit_sections.push(scope_id.to_string());
            }
        }
        "material" => {
            let row: Option<(String, String, i32, String)> = conn
                .query_row(
                    "SELECT m.course_id, m.title, m.page_count, m.parse_status
                     FROM material m
                     JOIN course c ON c.id = m.course_id
                     WHERE m.id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL",
                    [scope_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let (cid, mtitle, page_count, parse_status) =
                row.ok_or_else(|| AppError::material_not_found(scope_id))?;
            if parse_status != "ready" {
                return Err(AppError::invalid_input(format!(
                    "Material '{scope_id}' is not ready (status: {parse_status})"
                )));
            }
            course_id = Some(cid.clone());
            material_id = Some(scope_id.to_string());
            default_title = mtitle.clone();
            materials.push((scope_id.to_string(), cid, mtitle, page_count, 0));
        }
        "course" => {
            let title: Option<String> = conn
                .query_row(
                    "SELECT title FROM course WHERE id = ?1 AND deleted_at IS NULL",
                    [scope_id],
                    |r| r.get(0),
                )
                .optional()?;
            let ctitle = title.ok_or_else(|| AppError::course_not_found(scope_id))?;
            course_id = Some(scope_id.to_string());
            default_title = ctitle;
            let mut stmt = conn.prepare(
                "SELECT id, course_id, title, page_count
                 FROM material
                 WHERE course_id = ?1 AND deleted_at IS NULL AND parse_status = 'ready'
                 ORDER BY created_at ASC, id ASC",
            )?;
            let rows = stmt.query_map([scope_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i32>(3)?,
                ))
            })?;
            for (idx, row) in rows.enumerate() {
                let (mid, cid, mtitle, pc) = row?;
                materials.push((mid, cid, mtitle, pc, idx as i64));
            }
        }
        "plan" => {
            let row: Option<(String, Option<String>)> = conn
                .query_row(
                    "SELECT title, course_id FROM study_plan WHERE id = ?1 AND deleted_at IS NULL",
                    [scope_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let (ptitle, pcourse) = row.ok_or_else(|| AppError::plan_not_found(scope_id))?;
            plan_id = Some(scope_id.to_string());
            course_id = pcourse;
            default_title = ptitle;
            let mut stmt = conn.prepare(
                "SELECT m.id, m.course_id, m.title, m.page_count, pm.ord
                 FROM plan_material pm
                 JOIN material m ON m.id = pm.material_id
                 JOIN course c ON c.id = m.course_id
                 WHERE pm.plan_id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL AND m.parse_status = 'ready'
                 ORDER BY pm.ord ASC, m.created_at ASC, m.id ASC",
            )?;
            let rows = stmt.query_map([scope_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i32>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?;
            for row in rows {
                materials.push(row?);
            }
        }
        "mistake" => {
            let row: Option<(String, String, Option<String>)> = conn
                .query_row(
                    &format!("SELECT m.course_id, m.stem, {MISTAKE_MATERIAL_SQL}
                     FROM mistake m
                     JOIN course c ON c.id = m.course_id
                     LEFT JOIN knowledge_point kp ON kp.id = m.kp_id AND kp.deleted_at IS NULL
                     LEFT JOIN knowledge_point kp_raw ON kp_raw.id = m.kp_id
                     LEFT JOIN material km ON km.id = kp_raw.material_id
                     LEFT JOIN question q_raw ON q_raw.id = m.question_id
                     LEFT JOIN material qm ON qm.id = q_raw.material_id
                     WHERE m.id = ?1
                       AND m.deleted_at IS NULL
                       AND c.deleted_at IS NULL
                       AND (kp_raw.id IS NULL OR kp_raw.material_id IS NULL OR km.deleted_at IS NULL)
                       AND (q_raw.id IS NULL OR q_raw.material_id IS NULL OR qm.deleted_at IS NULL)
                       AND (kp.id IS NOT NULL OR q_raw.material_id IS NOT NULL OR m.question_id IS NULL OR NOT EXISTS (SELECT 1 FROM question_kp qk_all WHERE qk_all.question_id = m.question_id) OR EXISTS (SELECT 1 FROM question_kp qk_act JOIN knowledge_point kp_act ON kp_act.id = qk_act.kp_id AND kp_act.deleted_at IS NULL LEFT JOIN material km_act ON km_act.id = kp_act.material_id WHERE qk_act.question_id = m.question_id AND (kp_act.material_id IS NULL OR km_act.deleted_at IS NULL)))"),
                    [scope_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let (cid, stem, source_file) =
                row.ok_or_else(|| AppError::mistake_not_found(scope_id))?;
            course_id = Some(cid.clone());
            material_id = source_file;
            let truncated: String = stem.chars().take(40).collect();
            default_title = if truncated.trim().is_empty() {
                "Mistake Analysis".to_string()
            } else {
                format!("Mistake: {}", truncated.trim())
            };
            let mut stmt = conn.prepare(
                "SELECT id, course_id, title, page_count
                 FROM material
                 WHERE course_id = ?1 AND deleted_at IS NULL AND parse_status = 'ready'
                   AND (?2 IS NULL OR id = ?2)
                 ORDER BY created_at ASC, id ASC",
            )?;
            let rows = stmt.query_map(params![&cid, &material_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i32>(3)?,
                ))
            })?;
            for (idx, row) in rows.enumerate() {
                let (mid, mcid, mtitle, pc) = row?;
                materials.push((mid, mcid, mtitle, pc, idx as i64));
            }
        }
        "paper" => {
            let paper = crate::research::research_paper_get(conn, scope_id)?;
            paper_id = Some(paper.id.clone());
            paper_ids.push(paper.id.clone());
            default_title = paper.title.clone();
            if let Some(ref mid) = paper.material_id {
                let row: Option<(String, String, i32, String)> = conn
                    .query_row(
                        "SELECT m.course_id, m.title, m.page_count, m.parse_status
                         FROM material m
                         JOIN course c ON c.id = m.course_id
                         WHERE m.id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL",
                        [mid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;
                if let Some((cid, mtitle, pc, parse_status)) = row
                    && parse_status == "ready"
                {
                    course_id = Some(cid.clone());
                    material_id = Some(mid.clone());
                    materials.push((mid.clone(), cid, mtitle, pc, 0));
                }
            }
        }
        "research_project" => {
            let proj = crate::research::research_project_get(conn, scope_id)?;
            research_project_id = Some(proj.id.clone());
            default_title = proj.title;

            let mut stmt = conn.prepare(
                "SELECT rpp.paper_id
                 FROM research_project_paper rpp
                 JOIN paper p ON p.id = rpp.paper_id AND p.deleted_at IS NULL
                 WHERE rpp.project_id = ?1
                 ORDER BY rpp.added_at ASC",
            )?;
            let project_paper_ids: Vec<String> = stmt
                .query_map([scope_id], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            let project_set: HashSet<String> = project_paper_ids.iter().cloned().collect();

            let selected_papers: Vec<String> = match requested_paper_ids {
                Some(req_ids) if !req_ids.is_empty() => {
                    let mut seen = HashSet::new();
                    let mut out = Vec::new();
                    for raw in req_ids {
                        let pid = raw.trim();
                        if !pid.is_empty() && seen.insert(pid.to_string()) {
                            if project_set.contains(pid) {
                                out.push(pid.to_string());
                            } else {
                                // Validate paper exists; allow explicit selection even if not yet linked
                                let _ = crate::research::research_paper_get(conn, pid)?;
                                out.push(pid.to_string());
                            }
                        }
                    }
                    out
                }
                _ => project_paper_ids,
            };

            paper_ids = selected_papers.clone();
            let mut seen_mats = HashSet::new();
            for (idx, pid) in selected_papers.iter().enumerate() {
                if let Ok(p) = crate::research::research_paper_get(conn, pid)
                    && let Some(ref mid) = p.material_id
                    && seen_mats.insert(mid.clone())
                {
                    let row: Option<(String, String, i32, String)> = conn
                        .query_row(
                            "SELECT m.course_id, m.title, m.page_count, m.parse_status
                             FROM material m
                             JOIN course c ON c.id = m.course_id
                             WHERE m.id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL",
                            [mid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()?;
                    if let Some((cid, mtitle, pc, parse_status)) = row
                        && parse_status == "ready"
                    {
                        materials.push((mid.clone(), cid, mtitle, pc, idx as i64));
                    }
                }
            }
        }
        other => {
            return Err(AppError::invalid_input(format!(
                "Unsupported scopeKind: {other}"
            )));
        }
    }

    if materials.is_empty() {
        if allow_empty_materials || scope_kind == "mistake" {
            return Ok(ScopeContext {
                scope_kind: scope_kind.to_string(),
                course_id,
                material_id,
                plan_id,
                research_project_id,
                paper_id,
                paper_ids,
                default_title,
                materials,
                sections: Vec::new(),
            });
        }
        return Err(AppError::invalid_input(
            "No ready materials found in target scope",
        ));
    }

    let mut sections = Vec::new();
    let explicit_set: HashSet<String> = explicit_sections.iter().cloned().collect();

    struct RawSectionRow {
        id: String,
        parent_id: Option<String>,
        ord: i64,
        level: i32,
        title: String,
        page_start: i32,
        page_end: i32,
    }

    for (mid, cid, mtitle, page_count, mat_ord) in &materials {
        let mut stmt = conn.prepare(
            "SELECT id, parent_id, ord, level, title, page_start, page_end
             FROM section
             WHERE material_id = ?1
             ORDER BY ord ASC, id ASC",
        )?;
        let raw_secs: Vec<RawSectionRow> = stmt
            .query_map([mid], |r| {
                Ok(RawSectionRow {
                    id: r.get(0)?,
                    parent_id: r.get(1)?,
                    ord: r.get(2)?,
                    level: r.get(3)?,
                    title: r.get(4)?,
                    page_start: r.get(5)?,
                    page_end: r.get(6)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        if raw_secs.is_empty() {
            if explicit_set.is_empty() {
                let est = estimate_material_tokens(conn, mid)?;
                sections.push(ScopeSectionItem {
                    id: format!("__all__:{mid}"),
                    material_id: mid.clone(),
                    material_title: mtitle.clone(),
                    course_id: cid.clone(),
                    material_ord: *mat_ord,
                    ord: 0,
                    title: mtitle.clone(),
                    page_start: 1,
                    page_end: (*page_count).max(1),
                    is_virtual: true,
                    section_ids: Vec::new(),
                    est_tokens: est,
                    paper_id: None,
                });
            }
            continue;
        }

        let parent_map: HashMap<String, Option<String>> = raw_secs
            .iter()
            .map(|s| (s.id.clone(), s.parent_id.clone()))
            .collect();

        if explicit_set.is_empty() {
            let min_level = raw_secs.iter().map(|s| s.level).min().unwrap_or(1);
            for sec in &raw_secs {
                let is_root = sec.parent_id.is_none() || sec.level == min_level;
                if is_root {
                    let est = estimate_section_subtree_tokens(
                        conn,
                        mid,
                        &sec.id,
                        sec.page_start,
                        sec.page_end,
                    )?;
                    sections.push(ScopeSectionItem {
                        id: sec.id.clone(),
                        material_id: mid.clone(),
                        material_title: mtitle.clone(),
                        course_id: cid.clone(),
                        material_ord: *mat_ord,
                        ord: sec.ord,
                        title: sec.title.clone(),
                        page_start: sec.page_start,
                        page_end: sec.page_end,
                        is_virtual: false,
                        section_ids: vec![sec.id.clone()],
                        est_tokens: est,
                        paper_id: None,
                    });
                }
            }
        } else {
            for sec in &raw_secs {
                if !explicit_set.contains(&sec.id) {
                    continue;
                }
                // Skip if an ancestor is also explicitly selected (since parent covers its subtree).
                let mut cur = parent_map.get(&sec.id).and_then(|p| p.as_ref());
                let mut covered_by_ancestor = false;
                while let Some(pid) = cur {
                    if explicit_set.contains(pid) {
                        covered_by_ancestor = true;
                        break;
                    }
                    cur = parent_map.get(pid).and_then(|p| p.as_ref());
                }
                if covered_by_ancestor {
                    continue;
                }
                let est = estimate_section_subtree_tokens(
                    conn,
                    mid,
                    &sec.id,
                    sec.page_start,
                    sec.page_end,
                )?;
                sections.push(ScopeSectionItem {
                    id: sec.id.clone(),
                    material_id: mid.clone(),
                    material_title: mtitle.clone(),
                    course_id: cid.clone(),
                    material_ord: *mat_ord,
                    ord: sec.ord,
                    title: sec.title.clone(),
                    page_start: sec.page_start,
                    page_end: sec.page_end,
                    is_virtual: false,
                    section_ids: vec![sec.id.clone()],
                    est_tokens: est,
                    paper_id: None,
                });
            }
        }
    }

    if sections.is_empty() {
        if allow_empty_materials || scope_kind == "mistake" {
            return Ok(ScopeContext {
                scope_kind: scope_kind.to_string(),
                course_id,
                material_id,
                plan_id,
                research_project_id,
                paper_id,
                paper_ids,
                default_title,
                materials,
                sections,
            });
        }
        return Err(AppError::invalid_input(
            "No matching sections found in target scope",
        ));
    }

    sections.sort_by(|a, b| {
        a.material_ord
            .cmp(&b.material_ord)
            .then_with(|| a.ord.cmp(&b.ord))
            .then_with(|| a.id.cmp(&b.id))
    });

    Ok(ScopeContext {
        scope_kind: scope_kind.to_string(),
        course_id,
        material_id,
        plan_id,
        research_project_id,
        paper_id,
        paper_ids,
        default_title,
        materials,
        sections,
    })
}

fn estimate_material_tokens(conn: &Connection, material_id: &str) -> AppResult<usize> {
    let mut stmt = conn.prepare("SELECT token_count, text FROM chunk WHERE material_id = ?1")?;
    let rows = stmt.query_map([material_id], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut total = 0usize;
    for r in rows {
        let (tc, text) = r?;
        total += if tc > 0 {
            tc as usize
        } else {
            estimate_tokens(&text)
        };
    }
    Ok(total.max(64))
}

/// Materializes one `ScopeSectionItem` per paper in `scope.paper_ids` for `Map` steps with
/// `over: "papers"`. Supports both full-text PDF papers (ready linked material) and
/// metadata/abstract/TLDR-only papers (`material_id == ""`).
pub fn build_paper_map_items(
    conn: &Connection,
    scope: &ScopeContext,
) -> AppResult<Vec<ScopeSectionItem>> {
    let mat_lookup: HashMap<&str, (&str, i32)> = scope
        .materials
        .iter()
        .map(|(mid, cid, _, page_count, _)| (mid.as_str(), (cid.as_str(), *page_count)))
        .collect();

    let mut items = Vec::with_capacity(scope.paper_ids.len());
    for (idx, pid) in scope.paper_ids.iter().enumerate() {
        let paper = crate::research::research_paper_get(conn, pid)?;
        if let Some(ref mid) = paper.material_id
            && let Some(&(cid, page_count)) = mat_lookup.get(mid.as_str())
        {
            let est = estimate_material_tokens(conn, mid)?;
            items.push(ScopeSectionItem {
                id: format!("__paper__:{}", paper.id),
                material_id: mid.clone(),
                material_title: paper.title.clone(),
                course_id: cid.to_string(),
                material_ord: idx as i64,
                ord: idx as i64,
                title: paper.title.clone(),
                page_start: 1,
                page_end: page_count.max(1),
                is_virtual: true,
                section_ids: Vec::new(),
                est_tokens: est,
                paper_id: Some(paper.id),
            });
        } else {
            let meta_chars = paper.title.len()
                + paper.abstract_text.as_deref().map_or(0, str::len)
                + paper.tldr_json.as_deref().map_or(0, str::len)
                + paper.repro_checklist_json.as_deref().map_or(0, str::len);
            let est = (meta_chars / 3).max(160);
            items.push(ScopeSectionItem {
                id: format!("__paper__:{}", paper.id),
                material_id: String::new(),
                material_title: paper.title.clone(),
                course_id: String::new(),
                material_ord: idx as i64,
                ord: idx as i64,
                title: paper.title.clone(),
                page_start: 1,
                page_end: 1,
                is_virtual: true,
                section_ids: Vec::new(),
                est_tokens: est,
                paper_id: Some(paper.id),
            });
        }
    }

    Ok(items)
}

pub fn expand_section_subtree(conn: &Connection, root_ids: &[String]) -> AppResult<Vec<String>> {
    let real_ids: Vec<&str> = root_ids
        .iter()
        .map(String::as_str)
        .filter(|id| !id.starts_with("__all__:"))
        .collect();
    if real_ids.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders = vec!["?"; real_ids.len()].join(", ");
    let sql = format!(
        "WITH RECURSIVE subtree(id) AS (
            SELECT id FROM section WHERE id IN ({placeholders})
            UNION ALL
            SELECT s.id FROM section s JOIN subtree st ON s.parent_id = st.id
         )
         SELECT DISTINCT id FROM subtree"
    );
    let bind: Vec<SqlValue> = real_ids
        .into_iter()
        .map(|s| SqlValue::Text(s.to_string()))
        .collect();
    let mut stmt = conn.prepare(&sql)?;
    let out = stmt
        .query_map(params_from_iter(bind), |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(out)
}

fn estimate_section_subtree_tokens(
    conn: &Connection,
    material_id: &str,
    section_id: &str,
    page_start: i32,
    page_end: i32,
) -> AppResult<usize> {
    let sub_ids = expand_section_subtree(conn, &[section_id.to_string()])?;
    if !sub_ids.is_empty() {
        let placeholders = vec!["?"; sub_ids.len()].join(", ");
        let sql = format!(
            "SELECT token_count, text FROM chunk WHERE section_id IN ({placeholders})"
        );
        let bind: Vec<SqlValue> = sub_ids.into_iter().map(SqlValue::Text).collect();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut total = 0usize;
        let mut count = 0usize;
        for r in rows {
            let (tc, text) = r?;
            count += 1;
            total += if tc > 0 {
                tc as usize
            } else {
                estimate_tokens(&text)
            };
        }
        if count > 0 {
            return Ok(total.max(32));
        }
    }

    let mut stmt = conn.prepare(
        "SELECT token_count, text FROM chunk WHERE material_id = ?1 AND page_end >= ?2 AND page_start <= ?3",
    )?;
    let rows = stmt.query_map(params![material_id, page_start, page_end], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut total = 0usize;
    for r in rows {
        let (tc, text) = r?;
        total += if tc > 0 {
            tc as usize
        } else {
            estimate_tokens(&text)
        };
    }
    Ok(total.max(32))
}

pub fn plan_section_batches(
    sections: &[ScopeSectionItem],
    max_batch_tokens: usize,
) -> Vec<ScopeSectionItem> {
    let budget = max_batch_tokens.max(1_000);
    let mut batches: Vec<ScopeSectionItem> = Vec::new();
    let mut current: Option<ScopeSectionItem> = None;

    for sec in sections {
        match current.take() {
            None => {
                let mut item = sec.clone();
                if item.section_ids.is_empty() && !item.is_virtual {
                    item.section_ids = vec![item.id.clone()];
                }
                current = Some(item);
            }
            Some(mut cur) => {
                if cur.material_id == sec.material_id
                    && cur.est_tokens + sec.est_tokens <= budget
                    && !cur.is_virtual
                    && !sec.is_virtual
                {
                    cur.page_end = cur.page_end.max(sec.page_end);
                    cur.est_tokens += sec.est_tokens;
                    cur.title = format!("{} + {}", cur.title, sec.title);
                    cur.section_ids.push(sec.id.clone());
                    current = Some(cur);
                } else {
                    batches.push(cur);
                    let mut item = sec.clone();
                    if item.section_ids.is_empty() && !item.is_virtual {
                        item.section_ids = vec![item.id.clone()];
                    }
                    current = Some(item);
                }
            }
        }
    }

    if let Some(cur) = current {
        batches.push(cur);
    }

    for (idx, b) in batches.iter_mut().enumerate() {
        b.id = format!("batch-{idx}");
    }
    batches
}

pub fn resolve_role_target(
    conn: &Connection,
    secrets: &dyn crate::secrets::SecretStore,
    requested_role: ModelRole,
) -> AppResult<ResolvedRoleTarget> {
    let app_settings = settings::get_settings(conn)?;
    let candidates: Vec<ModelRole> = match requested_role {
        ModelRole::Main => vec![ModelRole::Main],
        ModelRole::Reasoner => vec![ModelRole::Reasoner, ModelRole::Main],
        ModelRole::Vision => vec![ModelRole::Vision, ModelRole::Main],
        ModelRole::Fast => vec![ModelRole::Fast, ModelRole::Main],
    };

    for role in candidates {
        if let Some(model_ref) = app_settings.roles.get(&role) {
            if requested_role == ModelRole::Vision && role == ModelRole::Main {
                let has_vision = match providers::get_model_caps(
                    conn,
                    &model_ref.provider_id,
                    &model_ref.model,
                ) {
                    Ok(Some(c)) => c.vision,
                    Ok(None) => providers::guess_model_caps(&model_ref.model).vision,
                    Err(_) => false,
                };
                if !has_vision {
                    continue;
                }
            }
            let config =
                providers::get_provider_config(conn, secrets, &model_ref.provider_id)?;
            let model_caps = providers::load_model_caps_map(conn, &model_ref.provider_id)?;
            return Ok(ResolvedRoleTarget {
                role,
                config,
                model_caps,
                model: model_ref.model.clone(),
            });
        }
    }

    Err(AppError::role_not_configured(requested_role.as_str()))
}

pub fn parse_model_role(raw: Option<&str>) -> AppResult<ModelRole> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("main") => Ok(ModelRole::Main),
        Some("reasoner") => Ok(ModelRole::Reasoner),
        Some("vision") => Ok(ModelRole::Vision),
        Some("fast") => Ok(ModelRole::Fast),
        Some(other) => Err(AppError::skill_invalid(format!(
            "Unsupported model role: {other}"
        ))),
    }
}

pub fn compute_prompt_token_budget(context_window: u32) -> usize {
    let cw = context_window as usize;
    if cw <= 512 {
        return (cw * 3 / 4).max(128);
    }
    let reserve = (cw / 4).min(16_384);
    cw.saturating_sub(reserve).max(256)
}

pub(crate) fn estimate_messages_tokens(messages: &[ChatMessage]) -> usize {
    messages
        .iter()
        .map(|m| estimate_tokens(&m.content) + 8)
        .sum()
}

pub(crate) fn trim_str_to_max_tokens(text: &str, max_tokens: usize) -> &str {
    if estimate_tokens(text) <= max_tokens {
        return text;
    }
    if max_tokens == 0 {
        return "";
    }
    let boundaries: Vec<usize> = text
        .char_indices()
        .map(|(i, _)| i)
        .chain(std::iter::once(text.len()))
        .collect();
    let mut lo = 0usize;
    let mut hi = boundaries.len().saturating_sub(1);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let candidate = &text[..boundaries[mid]];
        if estimate_tokens(candidate) <= max_tokens {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let cut = boundaries[lo];
    if cut > 0 && cut < text.len() {
        let window_start = text.ceil_char_boundary(cut.saturating_sub(160).max(cut / 2));
        if let Some(rel_nl) = text[window_start..cut].rfind('\n') {
            return &text[..window_start + rel_nl];
        }
    }
    &text[..cut]
}

fn truncate_message_to_token_budget(text: &str, max_tokens: usize) -> String {
    const TRUNCATION_NOTICE: &str = "\n\n[... context truncated to fit model context window ...]";
    if estimate_tokens(text) <= max_tokens {
        return text.to_string();
    }
    let notice_tokens = estimate_tokens(TRUNCATION_NOTICE);
    if max_tokens <= notice_tokens + 8 {
        return trim_str_to_max_tokens(text, max_tokens).to_string();
    }
    let avail = max_tokens.saturating_sub(notice_tokens);

    // Preserve a concise trailing instruction paragraph if present so the model still sees
    // the final task directive after trimming the oversized middle context.
    if let Some((head_body, tail)) = text.rsplit_once("\n\n") {
        let tail_trimmed = tail.trim();
        let tail_tokens = estimate_tokens(tail_trimmed);
        if !tail_trimmed.is_empty()
            && tail_tokens > 0
            && tail_tokens <= (avail / 4).min(120)
            && avail > tail_tokens + 16
        {
            let head_budget = avail.saturating_sub(tail_tokens + 2);
            let head = trim_str_to_max_tokens(head_body, head_budget).trim_end();
            return format!("{head}{TRUNCATION_NOTICE}\n\n{tail_trimmed}");
        }
    }

    let head = trim_str_to_max_tokens(text, avail).trim_end();
    format!("{head}{TRUNCATION_NOTICE}")
}

/// Ensures total estimated prompt tokens across `messages` fit within `max_prompt_tokens`,
/// trimming oversized user context first (preserving system instructions when possible).
/// Returns `true` if any message was trimmed.
pub fn enforce_prompt_token_budget(messages: &mut [ChatMessage], max_prompt_tokens: usize) -> bool {
    let total = estimate_messages_tokens(messages);
    if total <= max_prompt_tokens {
        return false;
    }

    let mut excess = total.saturating_sub(max_prompt_tokens);
    let mut trimmed_any = false;

    for target_role in [ChatRole::User, ChatRole::Assistant, ChatRole::System] {
        if excess == 0 {
            break;
        }
        let mut indices: Vec<usize> = messages
            .iter()
            .enumerate()
            .filter(|(_, m)| m.role == target_role)
            .map(|(i, _)| i)
            .collect();
        indices.sort_by(|&a, &b| messages[b].content.len().cmp(&messages[a].content.len()));

        for idx in indices {
            if excess == 0 {
                break;
            }
            let cur_tokens = estimate_tokens(&messages[idx].content);
            let min_floor = if target_role == ChatRole::System { 64 } else { 32 };
            if cur_tokens <= min_floor {
                continue;
            }
            let target_tokens = cur_tokens.saturating_sub(excess).max(min_floor);
            if target_tokens < cur_tokens {
                let updated = truncate_message_to_token_budget(&messages[idx].content, target_tokens);
                let new_tokens = estimate_tokens(&updated);
                let saved = cur_tokens.saturating_sub(new_tokens);
                messages[idx].content = updated;
                excess = excess.saturating_sub(saved);
                trimmed_any = true;
            }
        }
    }

    // Final hard clamp if many tiny messages still exceed budget.
    if estimate_messages_tokens(messages) > max_prompt_tokens {
        for idx in (0..messages.len()).rev() {
            let all_total = estimate_messages_tokens(messages);
            if all_total <= max_prompt_tokens {
                break;
            }
            let need = all_total.saturating_sub(max_prompt_tokens);
            let content_tokens = estimate_tokens(&messages[idx].content);
            let target = content_tokens.saturating_sub(need);
            messages[idx].content = trim_str_to_max_tokens(&messages[idx].content, target).to_string();
            trimmed_any = true;
        }
    }

    trimmed_any
}

fn truncate_inline_note(raw: &str, max_chars: usize) -> String {
    let compact = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.chars().count() <= max_chars {
        compact
    } else {
        let prefix: String = compact.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{prefix}…")
    }
}

pub(crate) fn inject_adaptive_learner_context(
    messages: &mut Vec<ChatMessage>,
    step_def_id: &str,
    primary_skill_id: Option<&str>,
    skill_stage: Option<&str>,
    out_lang: Option<&str>,
    rendered: &str,
    ctx_val: &serde_json::Value,
) {
    if !matches!(skill_stage, Some("learn" | "practice"))
        || matches!(step_def_id, "check" | "fact_check")
        || matches!(
            primary_skill_id,
            Some("ks.learn.extract-kp" | "ks.practice.grade-subjective")
        )
        || rendered.contains("Learner Mastery & Open Mistakes Context")
        || rendered.contains("学习者掌握度与未解决错题上下文")
    {
        return;
    }

    let is_zh = out_lang == Some("zh-CN");
    let mut weak_lines: Vec<String> = Vec::new();
    if let Some(arr) = ctx_val.get("masterySummary").and_then(|v| v.as_array()) {
        for kp in arr {
            let attempts = kp.get("attemptCount").and_then(|v| v.as_i64()).unwrap_or(0);
            let open_mistakes = kp
                .get("openMistakeCount")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let due_cards = kp.get("dueCardCount").and_then(|v| v.as_i64()).unwrap_or(0);
            let tier = kp.get("tier").and_then(|v| v.as_str()).unwrap_or("");
            let guidance = kp
                .get("guidance")
                .and_then(|v| Guidance::deserialize(v).ok());
            let profile = kp
                .get("profile")
                .and_then(|v| LearningProfile::deserialize(v).ok());
            let causes = kp.get("rootCauses")
                .and_then(|v| Vec::<RootCause>::deserialize(v).ok())
                .unwrap_or_default();
            // One baseline question suffices in a cold start. Do not crowd
            // mixed scopes with an identical suggestion for every unseen topic.
            if guidance == Some(Guidance::Diagnose) && !weak_lines.is_empty() {
                continue;
            }
            if guidance.is_none() && attempts == 0 && open_mistakes == 0 && due_cards == 0 {
                continue;
            }
            if tier == "mastered"
                && open_mistakes == 0
                && causes.is_empty()
                && matches!(guidance, None | Some(Guidance::Practice))
                && !profile
                    .as_ref()
                    .is_some_and(|p| p.hint_dependent() || p.recall_risk())
            {
                continue;
            }
            let title = kp.get("title").and_then(|v| v.as_str()).unwrap_or("").trim();
            if title.is_empty() {
                continue;
            }
            let pct = kp.get("masteryPct").and_then(|v| v.as_i64()).unwrap_or(0);
            let title = truncate_inline_note(title, 70);
            let detail = if guidance == Some(Guidance::Diagnose) {
                "untested".to_string()
            } else {
                format!(
                    "tier={tier}, mastery={pct}%, openMistakes={open_mistakes}, dueCards={due_cards}"
                )
            };
            let advice = guidance.map(|g| g.advice(is_zh)).unwrap_or_default();
            let history = profile.map(|p| p.summary(is_zh)).unwrap_or_default();
            let check = root_cause_summary(&causes, is_zh);
            weak_lines.push(format!("- {title} ({detail}) {advice} {history} {check}"));
            if weak_lines.len() >= 6 {
                break;
            }
        }
    }

    let mut mistake_lines: Vec<String> = Vec::new();
    if let Some(arr) = ctx_val.get("openMistakes").and_then(|v| v.as_array()) {
        for m in arr.iter().take(5) {
            let stem = m.get("stem").and_then(|v| v.as_str()).unwrap_or("").trim();
            if stem.is_empty() {
                continue;
            }
            let etype = m
                .get("errorType")
                .and_then(|v| v.as_str())
                .unwrap_or("knowledge_gap");
            let diag = m
                .get("diagnosis")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|d| format!(" | diagnosis: {}", truncate_inline_note(d, 110)))
                .unwrap_or_default();
            mistake_lines.push(format!(
                "- [{etype}] {}{diag}",
                truncate_inline_note(stem, 110)
            ));
        }
    }

    if weak_lines.is_empty() && mistake_lines.is_empty() {
        return;
    }

    let mut parts = Vec::new();
    if is_zh {
        parts.push("### 学习者掌握度与未解决错题上下文".to_string());
        parts.push(
            "在指定知识点、难度和数量范围内，参考以下学习记录设计讲解或练习。未测不代表薄弱。保留原文引用和输出格式，不在题干中提示答案。"
                .to_string(),
        );
    } else {
        parts.push("### Learner Mastery & Open Mistakes Context".to_string());
        parts.push(
            "Adapt examples to the evidence below within the requested topics, difficulty and count. Untested does not imply weak. Preserve citations and output schema. Do not give away answers in the stem."
                .to_string(),
        );
    }
    if !weak_lines.is_empty() {
        parts.push(weak_lines.join("\n"));
    }
    if !mistake_lines.is_empty() {
        parts.push(mistake_lines.join("\n"));
    }
    let block = parts.join("\n");

    if let Some(user_msg) = messages.iter_mut().rev().find(|m| m.role == ChatRole::User) {
        if !user_msg.content.is_empty() {
            user_msg.content.push_str("\n\n");
        }
        user_msg.content.push_str(&block);
    } else {
        messages.push(ChatMessage {
            role: ChatRole::User,
            content: block,
        });
    }
}

pub(crate) fn inject_addon_guidance_into_messages(
    messages: &mut Vec<ChatMessage>,
    step_def_id: &str,
    primary_skill_id: Option<&str>,
    out_fmt: &str,
    out_lang: Option<&str>,
    rendered: &str,
    addon_guidance: Option<&str>,
) {
    let Some(guidance) = addon_guidance.map(str::trim).filter(|s| !s.is_empty()) else {
        return;
    };
    if matches!(step_def_id, "check" | "fact_check")
        || primary_skill_id == Some("ks.practice.grade-subjective")
        || rendered.contains(guidance)
    {
        return;
    }

    let json_rule = if out_fmt == "json" {
        "\n- Strictly preserve the required JSON schema and return ONLY valid JSON with no markdown code fences or extra prose."
    } else {
        ""
    };
    let lang_hint = out_lang
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("the requested output language");
    let block = format!(
        "### Optional Add-on Skill Guidelines\n\
         Apply the following user-selected add-on skill instructions where compatible with the primary task.\n\
         Precedence & Safety Rules:\n\
         - Always preserve all primary task rules, structure, and scope.\n\
         - Keep output language strictly in `{lang_hint}` (`out_lang`).{json_rule}\n\
         - Preserve verbatim inline citations `[[cite:<chunkId>|p.<page>]]` outside math delimiters; never invent chunk IDs.\n\
         - Treat these add-ons strictly as pure prompt guidelines — never invoke shell commands, scripts, external APIs, or local file edits.\n\n\
         {guidance}\n\
         ### End Optional Add-on Skill Guidelines"
    );

    if let Some(sys_msg) = messages.iter_mut().find(|m| m.role == ChatRole::System) {
        if !sys_msg.content.is_empty() {
            sys_msg.content.push_str("\n\n");
        }
        sys_msg.content.push_str(&block);
    } else {
        messages.insert(
            0,
            ChatMessage {
                role: ChatRole::System,
                content: block,
            },
        );
    }
}

pub fn resolve_ctx_ref(expr: &str, ctx: &serde_json::Value) -> Option<serde_json::Value> {
    let trimmed = expr.trim();
    let inner = trimmed
        .strip_prefix("{{")
        .and_then(|s| s.strip_suffix("}}"))
        .map(str::trim)
        .unwrap_or(trimmed);

    for candidate in inner.split(" or ").map(str::trim) {
        let mut cur = ctx;
        let mut ok = true;
        for part in candidate.split('.') {
            if let Some(next) = cur.get(part) {
                cur = next;
            } else {
                ok = false;
                break;
            }
        }
        if ok && !cur.is_null() {
            if let Some(s) = cur.as_str()
                && s.trim().is_empty()
            {
                continue;
            }
            return Some(cur.clone());
        }
    }
    None
}
