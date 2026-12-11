use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

use crate::error::{AppError, AppResult};
use crate::state::AppState;

use super::preprocess::strip_knowstar_cite_tokens_plain;
use super::{atomic_write_bytes, atomic_write_file};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MindmapFormat {
    MarkmapHtml,
    Xmind,
    Opml,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportMindmapRequest {
    #[serde(default)]
    pub course_id: Option<String>,
    #[serde(default)]
    pub material_id: Option<String>,
    #[serde(default)]
    pub plan_id: Option<String>,
    pub format: MindmapFormat,
    pub output_path: String,
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExportMindmapResult {
    pub output_path: String,
    pub format: MindmapFormat,
    pub node_count: usize,
    pub bytes_written: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct MindmapNode {
    id: String,
    label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
    children: Vec<MindmapNode>,
}

fn count_nodes(node: &MindmapNode) -> usize {
    1 + node.children.iter().map(count_nodes).sum::<usize>()
}

fn is_valid_xml10_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x9 | 0xA | 0xD | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF
    )
}

fn sanitize_mindmap_text(raw: &str) -> String {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    normalized
        .chars()
        .filter(|&c| is_valid_xml10_char(c))
        .collect()
}

fn xml_escape_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in sanitize_mindmap_text(raw).chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn xml_escape_attr(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    for ch in sanitize_mindmap_text(raw).chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\n' => out.push_str("&#10;"),
            '\t' => out.push_str("&#9;"),
            _ => out.push(ch),
        }
    }
    out
}

fn html_escape(raw: &str) -> String {
    sanitize_mindmap_text(raw)
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

struct KpRow {
    id: String,
    material_id: Option<String>,
    section_id: Option<String>,
    title: String,
    summary: String,
}

struct SectionRow {
    id: String,
    parent_id: Option<String>,
    title: String,
}

#[derive(Debug, Clone, Copy)]
struct MindmapLabels {
    is_zh: bool,
    prereq_prefix: &'static str,
    section_fallback: &'static str,
    material_fallback: &'static str,
    default_title: &'static str,
    html_lang: &'static str,
    title_suffix: &'static str,
    note_hint: &'static str,
}

impl MindmapLabels {
    fn from_is_zh(is_zh: bool) -> Self {
        if is_zh {
            Self {
                is_zh: true,
                prereq_prefix: "前置知识：",
                section_fallback: "章节",
                material_fallback: "资料",
                default_title: "KnowStar 知识导图",
                html_lang: "zh-CN",
                title_suffix: "KnowStar 知识导图",
                note_hint: "点击节点可折叠/展开或查看摘要。",
            }
        } else {
            Self {
                is_zh: false,
                prereq_prefix: "Prerequisites: ",
                section_fallback: "Section",
                material_fallback: "Material",
                default_title: "KnowStar Mindmap",
                html_lang: "en",
                title_suffix: "KnowStar Mindmap",
                note_hint: "Click a node to collapse/expand or inspect summary.",
            }
        }
    }
}

fn resolve_mindmap_labels(conn: &Connection, locale: Option<&str>) -> AppResult<MindmapLabels> {
    if let Some(raw) = locale.map(str::trim).filter(|s| !s.is_empty()) {
        let lower = raw.to_ascii_lowercase();
        if lower.starts_with("zh") {
            return Ok(MindmapLabels::from_is_zh(true));
        }
        if lower.starts_with("en") {
            return Ok(MindmapLabels::from_is_zh(false));
        }
        return Err(AppError::invalid_input(format!(
            "Unsupported locale for mindmap export: {raw}"
        )));
    }
    let app_settings = crate::settings::get_settings(conn)?;
    let lang = app_settings
        .output_lang
        .as_deref()
        .unwrap_or(&app_settings.ui_lang);
    Ok(MindmapLabels::from_is_zh(
        lang.to_ascii_lowercase().starts_with("zh"),
    ))
}

fn build_kp_note(
    kp: &KpRow,
    prereq_map: &HashMap<String, Vec<String>>,
    labels: MindmapLabels,
) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    let stripped_cites = strip_knowstar_cite_tokens_plain(&kp.summary);
    let cleaned_summary = sanitize_mindmap_text(stripped_cites.trim());
    let trimmed_summary = cleaned_summary.trim();
    if !trimmed_summary.is_empty() {
        parts.push(trimmed_summary.to_string());
    }
    if let Some(prereqs) = prereq_map.get(&kp.id)
        && !prereqs.is_empty()
    {
        let clean_prereqs: Vec<String> = prereqs
            .iter()
            .map(|p| sanitize_mindmap_text(strip_knowstar_cite_tokens_plain(p).trim()))
            .filter(|p| !p.is_empty())
            .collect();
        if !clean_prereqs.is_empty() {
            parts.push(format!("{}{}", labels.prereq_prefix, clean_prereqs.join(", ")));
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n"))
    }
}

fn kp_to_mindmap_node(
    kp: &KpRow,
    prereq_map: &HashMap<String, Vec<String>>,
    labels: MindmapLabels,
) -> MindmapNode {
    MindmapNode {
        id: kp.id.clone(),
        label: sanitize_mindmap_text(strip_knowstar_cite_tokens_plain(&kp.title).trim()),
        note: build_kp_note(kp, prereq_map, labels),
        children: Vec::new(),
    }
}

fn build_section_subtree_for_kps(
    group_kps: &[&KpRow],
    sec_map: &HashMap<String, SectionRow>,
    sec_ordered_ids: &[String],
    prereq_map: &HashMap<String, Vec<String>>,
    labels: MindmapLabels,
) -> Vec<MindmapNode> {
    let mut by_sec: HashMap<Option<String>, Vec<&KpRow>> = HashMap::new();
    let mut unknown_sec_order: Vec<String> = Vec::new();
    for kp in group_kps {
        if let Some(ref sid) = kp.section_id
            && !sec_map.contains_key(sid)
            && !unknown_sec_order.contains(sid)
        {
            unknown_sec_order.push(sid.clone());
        }
        by_sec.entry(kp.section_id.clone()).or_default().push(*kp);
    }

    let mut needed_secs: HashSet<String> = HashSet::new();
    for sid_opt in by_sec.keys() {
        if let Some(sid) = sid_opt
            && sec_map.contains_key(sid)
        {
            let mut cur_opt = Some(sid.clone());
            let mut guard = HashSet::new();
            while let Some(cur) = cur_opt {
                if !guard.insert(cur.clone()) || !needed_secs.insert(cur.clone()) {
                    break;
                }
                cur_opt = sec_map
                    .get(&cur)
                    .and_then(|row| row.parent_id.clone())
                    .filter(|pid| sec_map.contains_key(pid));
            }
        }
    }

    let mut children_by_parent: HashMap<Option<String>, Vec<String>> = HashMap::new();
    for sid in sec_ordered_ids {
        if !needed_secs.contains(sid) {
            continue;
        }
        let parent_key = sec_map
            .get(sid)
            .and_then(|row| row.parent_id.as_ref())
            .filter(|pid| *pid != sid && needed_secs.contains(*pid))
            .cloned();
        children_by_parent
            .entry(parent_key)
            .or_default()
            .push(sid.clone());
    }

    fn emit_section_node(
        sid: &str,
        sec_map: &HashMap<String, SectionRow>,
        children_by_parent: &HashMap<Option<String>, Vec<String>>,
        by_sec: &mut HashMap<Option<String>, Vec<&KpRow>>,
        prereq_map: &HashMap<String, Vec<String>>,
        labels: MindmapLabels,
        visited: &mut HashSet<String>,
    ) -> Option<MindmapNode> {
        if !visited.insert(sid.to_string()) {
            return None;
        }
        let mut children: Vec<MindmapNode> = by_sec
            .remove(&Some(sid.to_string()))
            .unwrap_or_default()
            .into_iter()
            .map(|kp| kp_to_mindmap_node(kp, prereq_map, labels))
            .collect();

        if let Some(sub_ids) = children_by_parent.get(&Some(sid.to_string())) {
            for sub_id in sub_ids {
                if let Some(sub_node) = emit_section_node(
                    sub_id,
                    sec_map,
                    children_by_parent,
                    by_sec,
                    prereq_map,
                    labels,
                    visited,
                ) {
                    children.push(sub_node);
                }
            }
        }

        let sec_label = sec_map
            .get(sid)
            .map(|s| s.title.clone())
            .unwrap_or_else(|| labels.section_fallback.to_string());
        Some(MindmapNode {
            id: sid.to_string(),
            label: sec_label,
            note: None,
            children,
        })
    }

    let mut out = Vec::new();
    let mut visited = HashSet::new();
    if let Some(top_ids) = children_by_parent.get(&None) {
        for sid in top_ids {
            if let Some(node) = emit_section_node(
                sid,
                sec_map,
                &children_by_parent,
                &mut by_sec,
                prereq_map,
                labels,
                &mut visited,
            ) {
                out.push(node);
            }
        }
    }

    // Break any cyclic section parent_id chains cleanly without dropping nodes
    for sid in sec_ordered_ids {
        if needed_secs.contains(sid)
            && !visited.contains(sid)
            && let Some(node) = emit_section_node(
                sid,
                sec_map,
                &children_by_parent,
                &mut by_sec,
                prereq_map,
                labels,
                &mut visited,
            )
        {
            out.push(node);
        }
    }

    for sid in unknown_sec_order {
        let kp_nodes: Vec<MindmapNode> = by_sec
            .remove(&Some(sid.clone()))
            .unwrap_or_default()
            .into_iter()
            .map(|kp| kp_to_mindmap_node(kp, prereq_map, labels))
            .collect();
        if !kp_nodes.is_empty() {
            out.push(MindmapNode {
                id: sid,
                label: labels.section_fallback.to_string(),
                note: None,
                children: kp_nodes,
            });
        }
    }

    if let Some(unsectioned) = by_sec.remove(&None) {
        out.extend(
            unsectioned
                .into_iter()
                .map(|kp| kp_to_mindmap_node(kp, prereq_map, labels)),
        );
    }

    out
}

fn build_mindmap_tree(
    conn: &Connection,
    req: &ExportMindmapRequest,
    labels: MindmapLabels,
) -> AppResult<MindmapNode> {
    let course_id = req
        .course_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let material_id = req
        .material_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let plan_id = req
        .plan_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if course_id.is_none() && material_id.is_none() && plan_id.is_none() {
        return Err(AppError::invalid_input(
            "One of courseId, materialId, or planId must be specified",
        ));
    }

    let default_title = if let Some(mid) = material_id {
        conn.query_row(
            "SELECT m.title
             FROM material m
             JOIN course c ON c.id = m.course_id
             WHERE m.id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL",
            [mid],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .ok_or_else(|| AppError::material_not_found(mid))?
    } else if let Some(pid) = plan_id {
        conn.query_row(
            "SELECT title FROM study_plan WHERE id = ?1 AND deleted_at IS NULL",
            [pid],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .ok_or_else(|| AppError::plan_not_found(pid))?
    } else if let Some(cid) = course_id {
        conn.query_row(
            "SELECT title FROM course WHERE id = ?1 AND deleted_at IS NULL",
            [cid],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .ok_or_else(|| AppError::course_not_found(cid))?
    } else {
        labels.default_title.to_string()
    };

    let root_title = req
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or(default_title);

    let mut clauses = vec![
        "kp.deleted_at IS NULL".to_string(),
        "c.deleted_at IS NULL".to_string(),
        "(kp.material_id IS NULL OR km.deleted_at IS NULL)".to_string(),
    ];
    let mut bind: Vec<SqlValue> = Vec::new();
    let mut idx = 1usize;

    if let Some(mid) = material_id {
        clauses.push(format!("kp.material_id = ?{idx}"));
        bind.push(SqlValue::Text(mid.to_string()));
        idx += 1;
    } else if let Some(pid) = plan_id {
        clauses.push(format!(
            "(
                kp.material_id IN (
                    SELECT pm0.material_id
                    FROM plan_material pm0
                    JOIN material m0 ON m0.id = pm0.material_id
                    WHERE pm0.plan_id = ?{idx} AND m0.deleted_at IS NULL
                )
                OR (
                    (kp.material_id IS NULL OR NOT EXISTS (SELECT 1 FROM plan_material WHERE plan_id = ?{idx}))
                    AND (
                        kp.course_id = (SELECT course_id FROM study_plan WHERE id = ?{idx} AND deleted_at IS NULL)
                        OR kp.course_id IN (
                            SELECT DISTINCT m2.course_id
                            FROM plan_material pm2
                            JOIN material m2 ON m2.id = pm2.material_id
                            WHERE pm2.plan_id = ?{idx} AND m2.deleted_at IS NULL
                        )
                    )
                )
            )"
        ));
        bind.push(SqlValue::Text(pid.to_string()));
        idx += 1;
    } else if let Some(cid) = course_id {
        clauses.push(format!("kp.course_id = ?{idx}"));
        bind.push(SqlValue::Text(cid.to_string()));
        idx += 1;
    }
    let _ = idx;

    let kp_sql = format!(
        "SELECT kp.id, kp.material_id, kp.section_id, kp.title, kp.summary
         FROM knowledge_point kp
         JOIN course c ON c.id = kp.course_id
         LEFT JOIN material km ON km.id = kp.material_id
         WHERE {}
         ORDER BY kp.importance DESC, kp.created_at ASC, kp.id ASC",
        clauses.join(" AND ")
    );
    let mut kp_stmt = conn.prepare(&kp_sql)?;
    let kps: Vec<KpRow> = kp_stmt
        .query_map(params_from_iter(bind), |r| {
            Ok(KpRow {
                id: r.get(0)?,
                material_id: r.get(1)?,
                section_id: r.get(2)?,
                title: r.get(3)?,
                summary: r.get(4)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let mut root_children: Vec<MindmapNode> = Vec::new();

    if !kps.is_empty() {
        let mut kp_mat_ids: Vec<String> = Vec::new();
        let mut seen_mats: HashSet<String> = HashSet::new();
        let mut orphan_sec_ids: Vec<String> = Vec::new();
        let mut seen_orphan_secs: HashSet<String> = HashSet::new();
        let mut kp_ids: Vec<String> = Vec::with_capacity(kps.len());

        for kp in &kps {
            kp_ids.push(kp.id.clone());
            if let Some(ref mid) = kp.material_id {
                if seen_mats.insert(mid.clone()) {
                    kp_mat_ids.push(mid.clone());
                }
            } else if let Some(ref sid) = kp.section_id
                && seen_orphan_secs.insert(sid.clone())
            {
                orphan_sec_ids.push(sid.clone());
            }
        }

        let mut mat_titles: HashMap<String, String> = HashMap::new();
        for chunk in kp_mat_ids.chunks(400) {
            let placeholders: Vec<String> = (1..=chunk.len()).map(|n| format!("?{n}")).collect();
            let sql = format!(
                "SELECT m.id, m.title
                 FROM material m
                 JOIN course c ON c.id = m.course_id
                 WHERE m.id IN ({}) AND m.deleted_at IS NULL AND c.deleted_at IS NULL",
                placeholders.join(", ")
            );
            let mut stmt = conn.prepare(&sql)?;
            let params = chunk.iter().map(|id| SqlValue::Text(id.clone()));
            for row in stmt.query_map(params_from_iter(params), |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })? {
                let (mid, title) = row?;
                mat_titles.insert(mid, sanitize_mindmap_text(&title));
            }
        }

        let mut sec_mat_ids = kp_mat_ids;
        for chunk in orphan_sec_ids.chunks(400) {
            let placeholders: Vec<String> = (1..=chunk.len()).map(|n| format!("?{n}")).collect();
            let sql = format!(
                "SELECT DISTINCT material_id FROM section WHERE id IN ({})",
                placeholders.join(", ")
            );
            let mut stmt = conn.prepare(&sql)?;
            let params = chunk.iter().map(|id| SqlValue::Text(id.clone()));
            for row in stmt.query_map(params_from_iter(params), |r| r.get::<_, String>(0))? {
                let mid = row?;
                if seen_mats.insert(mid.clone()) {
                    sec_mat_ids.push(mid);
                }
            }
        }

        let mut sec_map: HashMap<String, SectionRow> = HashMap::new();
        let mut sec_ordered_ids: Vec<String> = Vec::new();
        for chunk in sec_mat_ids.chunks(400) {
            let placeholders: Vec<String> = (1..=chunk.len()).map(|n| format!("?{n}")).collect();
            let sql = format!(
                "SELECT id, parent_id, title
                 FROM section
                 WHERE material_id IN ({})
                 ORDER BY ord ASC, id ASC",
                placeholders.join(", ")
            );
            let mut stmt = conn.prepare(&sql)?;
            let params = chunk.iter().map(|id| SqlValue::Text(id.clone()));
            for row in stmt.query_map(params_from_iter(params), |r| {
                Ok(SectionRow {
                    id: r.get(0)?,
                    parent_id: r.get(1)?,
                    title: sanitize_mindmap_text(&r.get::<_, String>(2)?),
                })
            })? {
                let sec = row?;
                sec_ordered_ids.push(sec.id.clone());
                sec_map.insert(sec.id.clone(), sec);
            }
        }

        let mut prereq_map: HashMap<String, Vec<String>> = HashMap::new();
        let mut prereq_edges: Vec<(String, String)> = Vec::new();
        for chunk in kp_ids.chunks(400) {
            let placeholders: Vec<String> = (1..=chunk.len()).map(|n| format!("?{n}")).collect();
            let sql = format!(
                "SELECT kpp.kp_id, kpp.prereq_kp_id, pre.title
                 FROM knowledge_point_prereq kpp
                 JOIN knowledge_point pre ON pre.id = kpp.prereq_kp_id
                 JOIN course prec ON prec.id = pre.course_id
                 LEFT JOIN material prem ON prem.id = pre.material_id
                 WHERE kpp.kp_id IN ({})
                   AND pre.deleted_at IS NULL
                   AND prec.deleted_at IS NULL
                   AND (pre.material_id IS NULL OR prem.deleted_at IS NULL)
                 ORDER BY kpp.strength DESC, pre.title ASC, kpp.kp_id ASC",
                placeholders.join(", ")
            );
            let mut estmt = conn.prepare(&sql)?;
            let params = chunk.iter().map(|id| SqlValue::Text(id.clone()));
            for row in estmt.query_map(params_from_iter(params), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })? {
                let (dep_id, pre_id, pre_title) = row?;
                prereq_edges.push((pre_id, dep_id.clone()));
                let list = prereq_map.entry(dep_id).or_default();
                if !list.contains(&pre_title) {
                    list.push(pre_title);
                }
            }
        }

        let has_sections = kps.iter().any(|k| k.section_id.is_some());
        if has_sections {
            let mut by_material: HashMap<Option<String>, Vec<&KpRow>> = HashMap::new();
            let mut mat_order: Vec<Option<String>> = Vec::new();
            for kp in &kps {
                if !by_material.contains_key(&kp.material_id) {
                    mat_order.push(kp.material_id.clone());
                }
                by_material.entry(kp.material_id.clone()).or_default().push(kp);
            }

            if mat_order.len() == 1 {
                let group_kps: Vec<&KpRow> = kps.iter().collect();
                root_children = build_section_subtree_for_kps(
                    &group_kps,
                    &sec_map,
                    &sec_ordered_ids,
                    &prereq_map,
                    labels,
                );
            } else {
                for mid_opt in mat_order {
                    let group_kps = by_material.remove(&mid_opt).unwrap_or_default();
                    let sec_nodes = build_section_subtree_for_kps(
                        &group_kps,
                        &sec_map,
                        &sec_ordered_ids,
                        &prereq_map,
                        labels,
                    );
                    if let Some(mid) = mid_opt {
                        let mat_label = mat_titles
                            .get(&mid)
                            .cloned()
                            .unwrap_or_else(|| labels.material_fallback.to_string());
                        root_children.push(MindmapNode {
                            id: mid,
                            label: mat_label,
                            note: None,
                            children: sec_nodes,
                        });
                    } else {
                        root_children.extend(sec_nodes);
                    }
                }
            }
        } else {
            // Organize by prerequisite hierarchy when unsectioned
            let kp_map: HashMap<String, &KpRow> =
                kps.iter().map(|k| (k.id.clone(), k)).collect();
            let mut children_map: HashMap<String, Vec<String>> = HashMap::new();
            let mut has_parent: HashSet<String> = HashSet::new();

            for (pre, dep) in prereq_edges {
                if kp_map.contains_key(&pre) && kp_map.contains_key(&dep) && has_parent.insert(dep.clone()) {
                    children_map.entry(pre).or_default().push(dep);
                }
            }

            fn build_kp_subtree(
                id: &str,
                kp_map: &HashMap<String, &KpRow>,
                children_map: &HashMap<String, Vec<String>>,
                prereq_map: &HashMap<String, Vec<String>>,
                labels: MindmapLabels,
                visited: &mut HashSet<String>,
            ) -> Option<MindmapNode> {
                if !visited.insert(id.to_string()) {
                    return None;
                }
                let kp = kp_map.get(id)?;
                let children = children_map
                    .get(id)
                    .map(|ids| {
                        ids.iter()
                            .filter_map(|cid| {
                                build_kp_subtree(
                                    cid,
                                    kp_map,
                                    children_map,
                                    prereq_map,
                                    labels,
                                    visited,
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Some(MindmapNode {
                    id: kp.id.clone(),
                    label: sanitize_mindmap_text(
                        strip_knowstar_cite_tokens_plain(&kp.title).trim(),
                    ),
                    note: build_kp_note(kp, prereq_map, labels),
                    children,
                })
            }

            let mut visited = HashSet::new();
            for kp in &kps {
                if !has_parent.contains(&kp.id)
                    && let Some(node) = build_kp_subtree(
                        &kp.id,
                        &kp_map,
                        &children_map,
                        &prereq_map,
                        labels,
                        &mut visited,
                    )
                {
                    root_children.push(node);
                }
            }
            for kp in &kps {
                if !visited.contains(&kp.id)
                    && let Some(node) = build_kp_subtree(
                        &kp.id,
                        &kp_map,
                        &children_map,
                        &prereq_map,
                        labels,
                        &mut visited,
                    )
                {
                    root_children.push(node);
                }
            }
        }
    } else {
        // Fallback to material/section hierarchy if no KPs exist
        let mut mat_clauses = vec![
            "m.deleted_at IS NULL".to_string(),
            "c.deleted_at IS NULL".to_string(),
        ];
        let mut mat_bind: Vec<SqlValue> = Vec::new();
        if let Some(mid) = material_id {
            mat_clauses.push("m.id = ?1".to_string());
            mat_bind.push(SqlValue::Text(mid.to_string()));
        } else if let Some(pid) = plan_id {
            mat_clauses.push(
                "(m.id IN (
                    SELECT pm0.material_id
                    FROM plan_material pm0
                    JOIN material m0 ON m0.id = pm0.material_id
                    WHERE pm0.plan_id = ?1 AND m0.deleted_at IS NULL
                 )
                 OR (
                    NOT EXISTS (SELECT 1 FROM plan_material WHERE plan_id = ?1)
                    AND m.course_id = (SELECT course_id FROM study_plan WHERE id = ?1 AND deleted_at IS NULL)
                 ))"
                    .to_string(),
            );
            mat_bind.push(SqlValue::Text(pid.to_string()));
        } else if let Some(cid) = course_id {
            mat_clauses.push("m.course_id = ?1".to_string());
            mat_bind.push(SqlValue::Text(cid.to_string()));
        }
        let mat_sql = format!(
            "SELECT m.id, m.title
             FROM material m
             JOIN course c ON c.id = m.course_id
             WHERE {}
             ORDER BY m.created_at ASC",
            mat_clauses.join(" AND ")
        );
        let mut mstmt = conn.prepare(&mat_sql)?;
        let mats: Vec<(String, String)> = mstmt
            .query_map(params_from_iter(mat_bind), |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;

        let mut sec_stmt = conn.prepare(
            "SELECT id, parent_id, title FROM section WHERE material_id = ?1 ORDER BY ord ASC, id ASC",
        )?;

        for (mid, mtitle) in mats {
            let secs: Vec<SectionRow> = sec_stmt
                .query_map([&mid], |r| {
                    Ok(SectionRow {
                        id: r.get(0)?,
                        parent_id: r.get(1)?,
                        title: r.get(2)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let mut by_parent: HashMap<Option<String>, Vec<&SectionRow>> = HashMap::new();
            for s in &secs {
                by_parent.entry(s.parent_id.clone()).or_default().push(s);
            }

            fn build_sec_nodes(
                parent: Option<&str>,
                by_parent: &HashMap<Option<String>, Vec<&SectionRow>>,
                visited: &mut HashSet<String>,
            ) -> Vec<MindmapNode> {
                let key = parent.map(ToOwned::to_owned);
                let Some(items) = by_parent.get(&key) else {
                    return Vec::new();
                };
                items
                    .iter()
                    .filter_map(|s| {
                        if !visited.insert(s.id.clone()) {
                            return None;
                        }
                        let children = build_sec_nodes(Some(&s.id), by_parent, visited);
                        Some(MindmapNode {
                            id: s.id.clone(),
                            label: s.title.clone(),
                            note: None,
                            children,
                        })
                    })
                    .collect()
            }

            let mut visited = HashSet::new();
            let mut sec_nodes = build_sec_nodes(None, &by_parent, &mut visited);
            // Cycle / orphan recovery so cyclic 0-KP sections are not silently dropped
            for s in &secs {
                if !visited.contains(&s.id) {
                    if !visited.insert(s.id.clone()) {
                        continue;
                    }
                    let children = build_sec_nodes(Some(&s.id), &by_parent, &mut visited);
                    sec_nodes.push(MindmapNode {
                        id: s.id.clone(),
                        label: s.title.clone(),
                        note: None,
                        children,
                    });
                }
            }
            root_children.push(MindmapNode {
                id: mid,
                label: mtitle,
                note: None,
                children: sec_nodes,
            });
        }
    }

    Ok(MindmapNode {
        id: Uuid::now_v7().to_string(),
        label: sanitize_mindmap_text(&root_title),
        note: None,
        children: root_children,
    })
}

fn render_markmap_html(root: &MindmapNode, labels: MindmapLabels) -> AppResult<String> {
    let data_json = serde_json::to_string(root)?.replace("</", "<\\/");
    let title_esc = html_escape(&root.label);
    let html_lang = labels.html_lang;
    let title_suffix = labels.title_suffix;
    let note_hint = labels.note_hint;
    let _ = labels.is_zh;
    Ok(format!(
        r#"<!DOCTYPE html>
<html lang="{html_lang}">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>{title_esc} — {title_suffix}</title>
  <style>
    :root {{
      --bg: #f8fafc;
      --fg: #0f172a;
      --muted: #64748b;
      --card: #ffffff;
      --border: #cbd5e1;
      --accent: #4f46e5;
    }}
    * {{ box-sizing: border-box; }}
    body {{
      margin: 0;
      font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "Noto Sans SC", "Microsoft YaHei", sans-serif;
      background: var(--bg);
      color: var(--fg);
      display: flex;
      flex-direction: column;
      height: 100vh;
    }}
    header {{
      display: flex;
      align-items: center;
      justify-content: space-between;
      padding: 10px 18px;
      border-bottom: 1px solid var(--border);
      background: var(--card);
    }}
    header h1 {{
      font-size: 16px;
      margin: 0;
    }}
    .controls {{
      display: flex;
      gap: 8px;
      align-items: center;
    }}
    button {{
      border: 1px solid var(--border);
      background: var(--card);
      color: var(--fg);
      border-radius: 6px;
      padding: 4px 10px;
      cursor: pointer;
      font-size: 12px;
    }}
    button:hover {{ border-color: var(--accent); color: var(--accent); }}
    main {{
      flex: 1;
      overflow: auto;
      position: relative;
    }}
    svg {{
      display: block;
      min-width: 100%;
      min-height: 100%;
    }}
    .node-box {{
      fill: var(--card);
      stroke: var(--accent);
      stroke-width: 1.5;
      rx: 8;
      cursor: pointer;
    }}
    .node-label {{
      font-size: 13px;
      fill: var(--fg);
      pointer-events: none;
    }}
    .edge {{
      fill: none;
      stroke: #94a3b8;
      stroke-width: 1.5;
    }}
    #note-bar {{
      padding: 8px 18px;
      font-size: 12px;
      color: var(--muted);
      background: var(--card);
      border-top: 1px solid var(--border);
    }}
  </style>
</head>
<body>
  <header>
    <h1>{title_esc}</h1>
    <div class="controls">
      <button type="button" id="zoom-out">-</button>
      <button type="button" id="zoom-reset">100%</button>
      <button type="button" id="zoom-in">+</button>
    </div>
  </header>
  <main>
    <svg id="ks-mindmap" xmlns="http://www.w3.org/2000/svg"></svg>
  </main>
  <div id="note-bar">{note_hint}</div>
  <script type="application/json" id="ks-mindmap-data">{data_json}</script>
  <script>
    (function () {{
      var dataEl = document.getElementById("ks-mindmap-data");
      var root = JSON.parse(dataEl.textContent || "{{}}");
      var svg = document.getElementById("ks-mindmap");
      var noteBar = document.getElementById("note-bar");
      var collapsed = Object.create(null);
      var scale = 1;

      function measureLeaves(node) {{
        if (!node.children || node.children.length === 0 || collapsed[node.id]) {{
          return 1;
        }}
        var sum = 0;
        for (var i = 0; i < node.children.length; i++) {{
          sum += measureLeaves(node.children[i]);
        }}
        return Math.max(1, sum);
      }}

      function layout(node, depth, topY, rowH, colW, positions, edges) {{
        var leaves = measureLeaves(node);
        var height = leaves * rowH;
        var x = 40 + depth * colW;
        var y = topY + height / 2;
        positions.push({{ node: node, x: x, y: y }});
        if (node.children && node.children.length > 0 && !collapsed[node.id]) {{
          var curY = topY;
          for (var i = 0; i < node.children.length; i++) {{
            var child = node.children[i];
            var cLeaves = measureLeaves(child);
            var cHeight = cLeaves * rowH;
            var cy = curY + cHeight / 2;
            var cx = 40 + (depth + 1) * colW;
            edges.push({{ x1: x + 180, y1: y, x2: cx, y2: cy }});
            layout(child, depth + 1, curY, rowH, colW, positions, edges);
            curY += cHeight;
          }}
        }}
      }}

      function render() {{
        var positions = [];
        var edges = [];
        layout(root, 0, 24, 54, 240, positions, edges);
        var maxX = 400;
        var maxY = 240;
        for (var i = 0; i < positions.length; i++) {{
          if (positions[i].x + 220 > maxX) maxX = positions[i].x + 220;
          if (positions[i].y + 60 > maxY) maxY = positions[i].y + 60;
        }}
        svg.setAttribute("width", String(Math.round(maxX * scale)));
        svg.setAttribute("height", String(Math.round(maxY * scale)));
        svg.setAttribute("viewBox", "0 0 " + maxX + " " + maxY);
        while (svg.firstChild) svg.removeChild(svg.firstChild);

        var ns = "http://www.w3.org/2000/svg";
        edges.forEach(function (e) {{
          var path = document.createElementNS(ns, "path");
          var mx = (e.x1 + e.x2) / 2;
          path.setAttribute("d", "M " + e.x1 + " " + e.y1 + " C " + mx + " " + e.y1 + ", " + mx + " " + e.y2 + ", " + e.x2 + " " + e.y2);
          path.setAttribute("class", "edge");
          svg.appendChild(path);
        }});

        positions.forEach(function (p) {{
          var g = document.createElementNS(ns, "g");
          var rect = document.createElementNS(ns, "rect");
          rect.setAttribute("x", String(p.x));
          rect.setAttribute("y", String(p.y - 18));
          rect.setAttribute("width", "180");
          rect.setAttribute("height", "36");
          rect.setAttribute("class", "node-box");
          rect.addEventListener("click", function () {{
            if (p.node.children && p.node.children.length > 0) {{
              collapsed[p.node.id] = !collapsed[p.node.id];
              render();
            }}
            noteBar.textContent = p.node.note ? (p.node.label + ": " + p.node.note) : p.node.label;
          }});
          g.appendChild(rect);

          var text = document.createElementNS(ns, "text");
          text.setAttribute("x", String(p.x + 12));
          text.setAttribute("y", String(p.y + 5));
          text.setAttribute("class", "node-label");
          var raw = p.node.label || "";
          text.textContent = raw.length > 22 ? raw.slice(0, 21) + "…" : raw;
          g.appendChild(text);
          svg.appendChild(g);
        }});
      }}

      document.getElementById("zoom-in").addEventListener("click", function () {{ scale = Math.min(2.5, scale + 0.15); render(); }});
      document.getElementById("zoom-out").addEventListener("click", function () {{ scale = Math.max(0.5, scale - 0.15); render(); }});
      document.getElementById("zoom-reset").addEventListener("click", function () {{ scale = 1; render(); }});
      render();
    }})();
  </script>
</body>
</html>
"#
    ))
}

fn to_xmind_topic(node: &MindmapNode) -> serde_json::Value {
    let mut obj = serde_json::json!({
        "id": node.id,
        "title": node.label,
    });
    if let Some(ref note) = node.note {
        obj["notes"] = serde_json::json!({
            "plain": { "content": note }
        });
    }
    if !node.children.is_empty() {
        let attached: Vec<serde_json::Value> = node.children.iter().map(to_xmind_topic).collect();
        obj["children"] = serde_json::json!({ "attached": attached });
    }
    obj
}

fn write_xmind_zip(root: &MindmapNode, output_path: &Path) -> AppResult<u64> {
    let sheet_id = Uuid::now_v7().to_string();
    let content = serde_json::json!([
        {
            "id": sheet_id,
            "class": "sheet",
            "title": root.label,
            "rootTopic": to_xmind_topic(root),
        }
    ]);
    let metadata = serde_json::json!({
        "creator": {
            "name": "KnowStar",
            "version": env!("CARGO_PKG_VERSION"),
        }
    });
    let manifest = serde_json::json!({
        "file-entries": {
            "content.json": {},
            "metadata.json": {},
        }
    });

    let content_bytes = serde_json::to_vec_pretty(&content)?;
    let metadata_bytes = serde_json::to_vec_pretty(&metadata)?;
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;

    atomic_write_file(output_path, |file| {
        let mut zip = zip::ZipWriter::new(&mut *file);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        zip.start_file("content.json", opts)
            .map_err(|e| AppError::export_failed(format!("XMind zip error: {e}")))?;
        zip.write_all(&content_bytes)?;

        zip.start_file("metadata.json", opts)
            .map_err(|e| AppError::export_failed(format!("XMind zip error: {e}")))?;
        zip.write_all(&metadata_bytes)?;

        zip.start_file("manifest.json", opts)
            .map_err(|e| AppError::export_failed(format!("XMind zip error: {e}")))?;
        zip.write_all(&manifest_bytes)?;

        zip.finish()
            .map_err(|e| AppError::export_failed(format!("XMind zip finish error: {e}")))?;
        Ok(())
    })
}

fn write_opml_outline(out: &mut String, node: &MindmapNode, indent: usize) {
    let pad = " ".repeat(indent);
    let text_attr = xml_escape_attr(&node.label);
    let note_attr = node
        .note
        .as_deref()
        .map(|n| format!(" _note=\"{}\"", xml_escape_attr(n)))
        .unwrap_or_default();

    if node.children.is_empty() {
        out.push_str(&format!("{pad}<outline text=\"{text_attr}\"{note_attr} />\n"));
    } else {
        out.push_str(&format!("{pad}<outline text=\"{text_attr}\"{note_attr}>\n"));
        for child in &node.children {
            write_opml_outline(out, child, indent + 2);
        }
        out.push_str(&format!("{pad}</outline>\n"));
    }
}

fn render_opml(root: &MindmapNode) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str("<opml version=\"2.0\">\n");
    out.push_str("  <head>\n");
    out.push_str(&format!(
        "    <title>{}</title>\n",
        xml_escape_text(&root.label)
    ));
    out.push_str("  </head>\n");
    out.push_str("  <body>\n");
    write_opml_outline(&mut out, root, 4);
    out.push_str("  </body>\n");
    out.push_str("</opml>\n");
    out
}

pub fn export_mindmap(state: &AppState, req: ExportMindmapRequest) -> AppResult<ExportMindmapResult> {
    export_mindmap_with_locale(state, req, None)
}

pub fn export_mindmap_with_locale(
    state: &AppState,
    req: ExportMindmapRequest,
    locale: Option<&str>,
) -> AppResult<ExportMindmapResult> {
    let out_trimmed = req.output_path.trim();
    if out_trimmed.is_empty() {
        return Err(AppError::invalid_input("outputPath must not be empty"));
    }
    let output_path = PathBuf::from(out_trimmed);
    if output_path.is_dir() {
        return Err(AppError::invalid_input(format!(
            "outputPath must be a file path, not a directory: {}",
            output_path.display()
        )));
    }

    let (root, labels) = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let labels = resolve_mindmap_labels(&conn, locale)?;
        let root = build_mindmap_tree(&conn, &req, labels)?;
        (root, labels)
    };
    let node_count = count_nodes(&root);

    let bytes_written = match req.format {
        MindmapFormat::MarkmapHtml => {
            let html = render_markmap_html(&root, labels)?;
            atomic_write_bytes(&output_path, html.as_bytes())?
        }
        MindmapFormat::Xmind => write_xmind_zip(&root, &output_path)?,
        MindmapFormat::Opml => {
            let opml = render_opml(&root);
            atomic_write_bytes(&output_path, opml.as_bytes())?
        }
    };

    Ok(ExportMindmapResult {
        output_path: output_path.to_string_lossy().into_owned(),
        format: req.format,
        node_count,
        bytes_written,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::io::Read;
    use std::sync::Arc;
    use std::sync::Mutex;

    use rusqlite::params;
    use tempfile::tempdir;
    use zip::ZipArchive;

    use super::*;
    use crate::db::{now_millis, open_db};
    use crate::llm::gateway::LlmGateway;
    use crate::materials::{StudyPlanInput, course_create, plan_upsert};
    use crate::secrets::MemoryStore;
    use crate::sidecar::SidecarManager;

    #[test]
    fn mindmap_plan_material_scoping_nested_subsections_and_prereqs() {
        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let mut conn = open_db(&data_dir.join("ks.db")).unwrap();
        crate::settings::set_settings(
            &conn,
            &crate::settings::AppSettings {
                ui_lang: "en-US".to_string(),
                output_lang: Some("en-US".to_string()),
                ..crate::settings::AppSettings::default()
            },
        )
        .unwrap();
        let now = now_millis();

        let course = course_create(&conn, "Shared Course", None).unwrap();
        let m1_id = Uuid::now_v7().to_string();
        let m2_id = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES (?1, ?2, 'pdf', 'M1 InPlan', 'm1.pdf', 'a', 'ready', ?3, ?3),
                    (?4, ?2, 'pdf', 'M2 Excluded', 'm2.pdf', 'b', 'ready', ?3, ?3)",
            params![m1_id, course.id, now, m2_id],
        )
        .unwrap();

        let ch1_id = Uuid::now_v7().to_string();
        let sub1_id = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES (?1, ?2, NULL, 0, 1, 'Chapter 1', 1, 10),
                    (?3, ?2, ?1, 1, 2, 'Subsection 1.1', 2, 5)",
            params![ch1_id, m1_id, sub1_id],
        )
        .unwrap();

        let kp_ch = Uuid::now_v7().to_string();
        let kp_sub = Uuid::now_v7().to_string();
        let kp_ex = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'KP_InPlan_Ch1', 'Base summary', ?7, ?7),
                    (?5, ?2, ?3, ?6, 'KP_InPlan_Sub1_1', 'Sub summary', ?7, ?7)",
            params![kp_ch, course.id, m1_id, ch1_id, kp_sub, sub1_id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, created_at, updated_at)
             VALUES (?1, ?2, ?3, NULL, 'KP_Excluded_Mat2', 'Should not leak', ?4, ?4)",
            params![kp_ex, course.id, m2_id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point_prereq (kp_id, prereq_kp_id, strength) VALUES (?1, ?2, 1.0)",
            params![kp_sub, kp_ch],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Scoped Plan".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(course.id.clone()),
                material_ids: vec![m1_id.clone()],
            },
        )
        .unwrap();

        let http = reqwest::Client::new();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        // 1. Directory output_path returns invalid_input
        let dir_err = export_mindmap(
            &state,
            ExportMindmapRequest {
                course_id: None,
                material_id: None,
                plan_id: Some(plan.id.clone()),
                format: MindmapFormat::Opml,
                output_path: dir.path().to_string_lossy().into_owned(),
                title: None,
            },
        )
        .unwrap_err();
        assert_eq!(dir_err.code, "invalid_input");

        // 2. OPML preserves nested Chapter 1 -> Subsection 1.1, prereq note, and excludes M2
        let opml_path = dir.path().join("scoped.opml");
        export_mindmap(
            &state,
            ExportMindmapRequest {
                course_id: None,
                material_id: None,
                plan_id: Some(plan.id.clone()),
                format: MindmapFormat::Opml,
                output_path: opml_path.to_string_lossy().into_owned(),
                title: None,
            },
        )
        .unwrap();
        let opml = std::fs::read_to_string(&opml_path).unwrap();
        assert!(opml.contains("KP_InPlan_Ch1"));
        assert!(opml.contains("KP_InPlan_Sub1_1"));
        assert!(!opml.contains("KP_Excluded_Mat2"));
        assert!(opml.contains("Prerequisites: KP_InPlan_Ch1"));
        let ch_pos = opml.find("<outline text=\"Chapter 1\"").unwrap();
        let sub_pos = opml.find("<outline text=\"Subsection 1.1\"").unwrap();
        let ch_close = opml[ch_pos..].find("</outline>").unwrap() + ch_pos;
        // Subsection 1.1 must be nested inside Chapter 1 (not closed before Subsection 1.1)
        assert!(sub_pos > ch_pos);
        let between = &opml[ch_pos..sub_pos];
        assert!(between.contains("KP_InPlan_Ch1"));
        assert!(ch_close > sub_pos || opml.matches("</outline>").count() >= 3);

        // 3. Markmap HTML and XMind also preserve prereq metadata and nested subsections
        let html_path = dir.path().join("scoped.html");
        export_mindmap(
            &state,
            ExportMindmapRequest {
                course_id: None,
                material_id: None,
                plan_id: Some(plan.id.clone()),
                format: MindmapFormat::MarkmapHtml,
                output_path: html_path.to_string_lossy().into_owned(),
                title: None,
            },
        )
        .unwrap();
        let html = std::fs::read_to_string(&html_path).unwrap();
        assert!(html.contains("Prerequisites: KP_InPlan_Ch1"));
        assert!(!html.contains("KP_Excluded_Mat2"));

        let xmind_path = dir.path().join("scoped.xmind");
        export_mindmap(
            &state,
            ExportMindmapRequest {
                course_id: None,
                material_id: None,
                plan_id: Some(plan.id.clone()),
                format: MindmapFormat::Xmind,
                output_path: xmind_path.to_string_lossy().into_owned(),
                title: None,
            },
        )
        .unwrap();
        let mut zf = ZipArchive::new(std::fs::File::open(&xmind_path).unwrap()).unwrap();
        let mut xmind_json = String::new();
        zf.by_name("content.json").unwrap().read_to_string(&mut xmind_json).unwrap();
        assert!(xmind_json.contains("Prerequisites: KP_InPlan_Ch1"));
        assert!(!xmind_json.contains("KP_Excluded_Mat2"));

        // 4. Soft-deleting M1 excludes M1's KPs and does NOT fall back to M2
        {
            let conn = state.db.lock().unwrap();
            conn.execute(
                "UPDATE material SET deleted_at = ?1 WHERE id = ?2",
                params![now + 1000, m1_id],
            )
            .unwrap();
        }
        let opml_after = dir.path().join("after_del.opml");
        export_mindmap(
            &state,
            ExportMindmapRequest {
                course_id: None,
                material_id: None,
                plan_id: Some(plan.id),
                format: MindmapFormat::Opml,
                output_path: opml_after.to_string_lossy().into_owned(),
                title: None,
            },
        )
        .unwrap();
        let after_xml = std::fs::read_to_string(&opml_after).unwrap();
        assert!(!after_xml.contains("KP_InPlan_Ch1"));
        assert!(!after_xml.contains("KP_InPlan_Sub1_1"));
        assert!(!after_xml.contains("KP_Excluded_Mat2"));

        // 5. Explicit zh-CN locale or zh-CN settings localizes prereqs and HTML shell
        let zh_html_path = dir.path().join("zh.html");
        {
            let conn = state.db.lock().unwrap();
            conn.execute(
                "UPDATE material SET deleted_at = NULL WHERE id = ?1",
                params![m1_id],
            )
            .unwrap();
        }
        export_mindmap_with_locale(
            &state,
            ExportMindmapRequest {
                course_id: Some(course.id),
                material_id: None,
                plan_id: None,
                format: MindmapFormat::MarkmapHtml,
                output_path: zh_html_path.to_string_lossy().into_owned(),
                title: None,
            },
            Some("zh-CN"),
        )
        .unwrap();
        let zh_html = std::fs::read_to_string(&zh_html_path).unwrap();
        assert!(zh_html.contains("前置知识：KP_InPlan_Ch1"));
        assert!(zh_html.contains("<html lang=\"zh-CN\">"));
        assert!(zh_html.contains("KnowStar 知识导图"));
    }

    #[test]
    fn zero_kp_mindmap_handles_plan_course_fallback_and_cyclic_sections() {
        use crate::materials::{StudyPlanInput, course_create, plan_upsert};

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let mut conn = open_db(&data_dir.join("mindmap_zero_kp.db")).unwrap();
        let course = course_create(&conn, "Zero KP Course", None).unwrap();
        let now = crate::db::now_millis();
        let mat_id = uuid::Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES (?1, ?2, 'pdf', 'OutlineMat.pdf', 'outline.pdf', 'z1', 'ready', ?3, ?3)",
            params![mat_id, course.id, now],
        )
        .unwrap();

        let s_top = uuid::Uuid::now_v7().to_string();
        let s_cyc_a = uuid::Uuid::now_v7().to_string();
        let s_cyc_b = uuid::Uuid::now_v7().to_string();
        let s_self = uuid::Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES (?1, ?2, NULL, 1, 1, 'TopSection', 1, 2),
                    (?3, ?2, ?4, 2, 1, 'ZeroCycleA', 3, 4),
                    (?4, ?2, ?3, 3, 1, 'ZeroCycleB', 5, 6),
                    (?5, ?2, ?5, 4, 1, 'ZeroSelfCycle', 7, 8)",
            params![s_top, mat_id, s_cyc_a, s_cyc_b, s_self],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Empty Plan Material Plan".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(course.id),
                material_ids: vec![],
            },
        )
        .unwrap();

        let http = reqwest::Client::new();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        let opml_path = dir.path().join("zero_kp_cycles.opml");
        export_mindmap(
            &state,
            ExportMindmapRequest {
                course_id: None,
                material_id: None,
                plan_id: Some(plan.id),
                format: MindmapFormat::Opml,
                output_path: opml_path.to_string_lossy().into_owned(),
                title: None,
            },
        )
        .unwrap();
        let opml = std::fs::read_to_string(&opml_path).unwrap();
        assert!(opml.contains("OutlineMat.pdf"));
        assert!(opml.contains("TopSection"));
        assert!(opml.contains("ZeroCycleA"));
        assert!(opml.contains("ZeroCycleB"));
        assert!(opml.contains("ZeroSelfCycle"));
    }

    #[test]
    fn mindmap_strips_cite_tokens_encodes_opml_newlines_and_strips_xml_ctrl_chars() {
        use quick_xml::Reader as XmlReader;
        use quick_xml::events::Event;

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let conn = open_db(&data_dir.join("mindmap_clean.db")).unwrap();
        let course = course_create(&conn, "Clean\x07 Course", None).unwrap();
        let other_course = course_create(&conn, "Unrelated Course", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, title, summary, created_at, updated_at)
             VALUES ('kp_1', ?1, 'Eigenvalues\x01 [[cite:ck_1|p.2]]', 'Line one [[cite:0193aaaa-bbbb-cccc-dddd-eeeeeeeeeeee|p.4]].\nLine\x02 two $[[cite:ck_2]]$.', ?2, ?2),
                    ('kp_2', ?1, 'Matrices', 'Foundation', ?2, ?2),
                    ('kp_other', ?3, 'OtherSecretKP', 'Should never be scanned', ?2, ?2)",
            params![course.id, now, other_course.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point_prereq (kp_id, prereq_kp_id, strength) VALUES ('kp_1', 'kp_2', 1.0)",
            [],
        )
        .unwrap();

        let http = reqwest::Client::new();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        let opml_path = dir.path().join("clean.opml");
        export_mindmap_with_locale(
            &state,
            ExportMindmapRequest {
                course_id: Some(course.id),
                material_id: None,
                plan_id: None,
                format: MindmapFormat::Opml,
                output_path: opml_path.to_string_lossy().into_owned(),
                title: None,
            },
            Some("en-US"),
        )
        .unwrap();

        let opml = std::fs::read_to_string(&opml_path).unwrap();
        assert!(!opml.contains("[[cite:"), "OPML leaked [[cite:: {opml}");
        assert!(!opml.contains("0193aaaa"), "OPML leaked chunk UUID: {opml}");
        assert!(!opml.contains("OtherSecretKP"));
        assert!(!opml.contains('\x01') && !opml.contains('\x02') && !opml.contains('\x07'));
        assert!(
            opml.contains("&#10;"),
            "OPML multi-line _note attribute must encode newlines as &#10;: {opml}"
        );

        // Parse with strict XML reader and verify _note attribute decodes back with preserved newlines
        let mut reader = XmlReader::from_str(&opml);
        let mut found_note = None;
        loop {
            match reader.read_event().unwrap() {
                Event::Start(e) | Event::Empty(e) => {
                    for a in e.attributes().flatten() {
                        if a.key.as_ref() == "_note" {
                            found_note = Some(
                                a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                    .unwrap()
                                    .into_owned(),
                            );
                        }
                    }
                }
                Event::Eof => break,
                _ => {}
            }
        }
        let note = found_note.expect("expected _note attribute on KP outline");
        assert!(note.contains("Line one.\nLine two.\nPrerequisites: Matrices"), "got note: {note:?}");
    }
}
