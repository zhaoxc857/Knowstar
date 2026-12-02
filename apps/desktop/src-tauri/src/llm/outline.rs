use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use reqwest::Client;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::llm::{ChatMessage, ChatRole, openai_compat};
use crate::materials::{ParseStatus, SectionNode, get_material};
use crate::providers;
use crate::rag::chunker::{ChunkRow, SectionRow};
use crate::secrets::SecretStore;
use crate::settings::{self, ModelRole};
use crate::sidecar::{DocBlock, DocSection, DocTree};
use crate::state::AppState;

const MAX_DIGEST_CHARS: usize = 12_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineEntry {
    pub title: String,
    pub level: i32,
    pub page_start: i32,
    pub page_end: i32,
}

#[derive(Debug, Deserialize)]
struct WireOutlineEnvelope {
    outline: Vec<WireOutlineItem>,
}

#[derive(Debug, Deserialize)]
struct WireOutlineItem {
    title: String,
    #[serde(default = "default_level")]
    level: i32,
    #[serde(alias = "page_start", alias = "pageStart", alias = "page")]
    page_start: i32,
    #[serde(alias = "page_end", alias = "pageEnd", default)]
    page_end: Option<i32>,
}

fn default_level() -> i32 {
    1
}

struct ResolvedOutlineModel {
    role: ModelRole,
    provider_id: String,
    model: String,
    base_url: String,
    api_key: String,
    json_mode: bool,
    target_lang: String,
}

fn is_generic_page_title(title: &str) -> bool {
    let trimmed = title.trim();
    if let Some(rest) = trimmed.strip_prefix("Page ").or_else(|| trimmed.strip_prefix("Slide ")) {
        return !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit());
    }
    if trimmed.starts_with('第') && trimmed.ends_with('页') && trimmed.chars().count() <= 8 {
        return true;
    }
    false
}

/// Heuristic check: auto-trigger LLM outline synthesis during import only when the parsed outline
/// lacks hierarchy (flat slide deck or many generic "Page N" entries) on multi-page documents.
pub fn should_auto_refine_outline(doctree: &DocTree) -> bool {
    if doctree.page_count < 4 || doctree.sections.is_empty() {
        return false;
    }
    let has_hierarchy = doctree.sections.iter().any(|s| !s.children.is_empty());
    if has_hierarchy {
        return false;
    }
    let total = doctree.sections.len();
    let generic = doctree
        .sections
        .iter()
        .filter(|s| is_generic_page_title(&s.title))
        .count();
    generic * 4 >= total || total >= 8
}

fn resolve_outline_model(
    conn: &Connection,
    secrets: &dyn SecretStore,
) -> AppResult<ResolvedOutlineModel> {
    let app_settings = settings::get_settings(conn)?;
    let target_lang = app_settings
        .output_lang
        .clone()
        .unwrap_or_else(|| app_settings.ui_lang.clone());

    for role in [ModelRole::Main, ModelRole::Reasoner] {
        if let Some(model_ref) = app_settings.roles.get(&role)
            && let Ok((base_url, api_key)) =
                providers::get_provider_credentials(conn, secrets, &model_ref.provider_id)
        {
            let json_mode = providers::get_model_caps(conn, &model_ref.provider_id, &model_ref.model)
                .ok()
                .flatten()
                .map(|c| c.json)
                .unwrap_or(false);
            return Ok(ResolvedOutlineModel {
                role,
                provider_id: model_ref.provider_id.clone(),
                model: model_ref.model.clone(),
                base_url,
                api_key,
                json_mode,
                target_lang,
            });
        }
    }

    Err(AppError::role_not_configured(ModelRole::Main.as_str()))
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let compact: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut iter = compact.chars();
    let prefix: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

fn build_page_digest(page_texts: &[(i32, String)], total_pages: i32) -> String {
    if page_texts.is_empty() {
        return String::new();
    }
    let per_page_budget = (MAX_DIGEST_CHARS / page_texts.len().max(1)).clamp(80, 280);
    let mut out = String::new();
    for (page, text) in page_texts {
        let snippet = truncate_chars(text, per_page_budget);
        if snippet.is_empty() {
            continue;
        }
        let line = format!("[p.{page}/{total_pages}] {snippet}\n");
        if out.len() + line.len() > MAX_DIGEST_CHARS + 512 {
            break;
        }
        out.push_str(&line);
    }
    out
}

fn strip_code_fences(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        let after_lang = rest
            .find('\n')
            .map(|idx| &rest[idx + 1..])
            .unwrap_or(rest);
        if let Some(end) = after_lang.rfind("```") {
            return after_lang[..end].trim();
        }
        return after_lang.trim();
    }
    trimmed
}

fn extract_json_slice(raw: &str) -> &str {
    let cleaned = strip_code_fences(raw);
    if cleaned.starts_with('{') || cleaned.starts_with('[') {
        return cleaned;
    }
    if let (Some(start), Some(end)) = (cleaned.find('{'), cleaned.rfind('}'))
        && start < end
    {
        return &cleaned[start..=end];
    }
    if let (Some(start), Some(end)) = (cleaned.find('['), cleaned.rfind(']'))
        && start < end
    {
        return &cleaned[start..=end];
    }
    cleaned
}

pub(crate) fn parse_outline_json(raw: &str, total_pages: i32) -> AppResult<Vec<OutlineEntry>> {
    let total = total_pages.max(1);
    let json_slice = extract_json_slice(raw);

    let items: Vec<WireOutlineItem> =
        if let Ok(env) = serde_json::from_str::<WireOutlineEnvelope>(json_slice) {
            env.outline
        } else if let Ok(arr) = serde_json::from_str::<Vec<WireOutlineItem>>(json_slice) {
            arr
        } else {
            return Err(AppError::http("Failed to parse LLM outline JSON response"));
        };

    let mut cleaned: Vec<OutlineEntry> = Vec::new();
    for item in items {
        let title = item.title.split_whitespace().collect::<Vec<_>>().join(" ");
        if title.is_empty() || is_generic_page_title(&title) {
            continue;
        }
        let level = item.level.clamp(1, 3);
        let page_start = item.page_start.clamp(1, total);
        let page_end = item.page_end.unwrap_or(page_start).clamp(page_start, total);
        if cleaned.last().is_some_and(|prev| {
            prev.title == title && prev.level == level && prev.page_start == page_start
        }) {
            continue;
        }
        cleaned.push(OutlineEntry {
            title,
            level,
            page_start,
            page_end,
        });
    }

    if cleaned.is_empty() {
        return Err(AppError::http("LLM outline response contained no usable entries"));
    }

    cleaned.sort_by_key(|e| (e.page_start, e.level));
    // Ensure top-level root exists before deeper items.
    if cleaned[0].level > 1 {
        cleaned[0].level = 1;
    }
    Ok(cleaned)
}

async fn synthesize_outline_from_pages(
    http: &Client,
    db: &Mutex<Connection>,
    secrets: &dyn SecretStore,
    doc_title: &str,
    total_pages: i32,
    page_texts: &[(i32, String)],
) -> AppResult<Vec<OutlineEntry>> {
    let target = {
        let conn = db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        resolve_outline_model(&conn, secrets)?
    };

    let digest = build_page_digest(page_texts, total_pages);
    if digest.trim().is_empty() {
        return Err(AppError::invalid_input("Material has no indexed text for outline generation"));
    }

    let is_zh = target.target_lang.to_ascii_lowercase().starts_with("zh");
    let system_prompt = if is_zh {
        "你是专业的高校课程学习资料结构分析助手。请根据给定的逐页内容摘要，提炼一份清晰、精炼、按知识结构分层的核心学习大纲。\
要求：\
1. 只提炼关键知识点、章节主题、核心定理、重要方法与典型应用，绝不使用“Page 2”“第3页”等无意义标题，也不要把冗长例题计算或过渡页单独列为标题。\
2. 使用层级结构：level=1 表示主要章节/核心主题（通常 3~8 个），level=2 表示其下的核心概念、定理或方法，必要时可用 level=3。\
3. 每一条必须给出准确的 pageStart 和 pageEnd（1 到总页数之间的整数，且 pageStart <= pageEnd），按页码升序排列。\
4. 标题简洁清晰（建议 4~24 字），专业术语可保留英文（如 Monte Carlo）。\
5. 严格只输出合法 JSON 对象，格式：{\"outline\":[{\"title\":\"...\",\"level\":1,\"pageStart\":1,\"pageEnd\":4}]}，不要输出任何额外说明。"
    } else {
        "You are an expert study-material structure analyst. Given page-by-page excerpts of slides or a textbook, distill a concise, hierarchical key-content study outline.\
Rules:\
1. Focus on key topics, theorems, concepts, and methods—never use generic labels like 'Page 2' or list boilerplate/transition slides.\
2. Use clean hierarchy: level=1 for major themes/chapters (typically 3-8 items), level=2 for core concepts/theorems/methods, and level=3 only if needed.\
3. Every entry must include accurate integer pageStart and pageEnd (1 <= pageStart <= pageEnd <= totalPages), ordered by ascending pageStart.\
4. Keep titles concise and clear.\
5. Return strictly valid JSON only: {\"outline\":[{\"title\":\"...\",\"level\":1,\"pageStart\":1,\"pageEnd\":4}]} with no extra prose."
    };

    let user_prompt = format!(
        "Document title: {doc_title}\nTotal pages: {total_pages}\n\nPage excerpts:\n{digest}"
    );

    let messages = vec![
        ChatMessage {
            role: ChatRole::System,
            content: system_prompt.to_string(),
        },
        ChatMessage {
            role: ChatRole::User,
            content: user_prompt,
        },
    ];

    let (raw, usage) = openai_compat::complete_text(
        http,
        &target.base_url,
        &target.api_key,
        &target.model,
        &messages,
        target.json_mode,
    )
    .await?;

    if let Some(ref u) = usage
        && let Ok(conn) = db.lock()
        && let Err(err) = providers::record_usage(
            &conn,
            &target.provider_id,
            &target.model,
            target.role,
            u,
        )
    {
        log::warn!("Failed to record outline LLM usage: {err}");
    }

    parse_outline_json(&raw, total_pages)
}

fn collect_all_blocks_by_page(sections: &[DocSection], by_page: &mut BTreeMap<i32, Vec<DocBlock>>) {
    for sec in sections {
        for blk in &sec.blocks {
            by_page.entry(blk.page.max(1)).or_default().push(blk.clone());
        }
        collect_all_blocks_by_page(&sec.children, by_page);
    }
}

fn pick_best_entry_index(entries: &[OutlineEntry], page: i32) -> usize {
    let mut best_idx: Option<usize> = None;
    let mut best_key: Option<(i32, i32, usize)> = None;
    for (idx, e) in entries.iter().enumerate() {
        if page >= e.page_start && page <= e.page_end {
            // Prefer deepest level, then tightest page span, then earliest entry.
            let span = e.page_end - e.page_start;
            let key = (e.level, -span, usize::MAX - idx);
            if best_key.is_none_or(|bk| key > bk) {
                best_key = Some(key);
                best_idx = Some(idx);
            }
        }
    }
    if let Some(idx) = best_idx {
        return idx;
    }
    // Nearest preceding entry, or first entry.
    entries
        .iter()
        .enumerate()
        .rev()
        .find(|(_, e)| e.page_start <= page)
        .map(|(i, _)| i)
        .unwrap_or(0)
}

pub(crate) fn apply_outline_to_doctree(doctree: &mut DocTree, entries: &[OutlineEntry]) {
    if entries.is_empty() {
        return;
    }

    let mut by_page: BTreeMap<i32, Vec<DocBlock>> = BTreeMap::new();
    collect_all_blocks_by_page(&doctree.sections, &mut by_page);

    let mut buckets: Vec<Vec<DocBlock>> = vec![Vec::new(); entries.len()];
    for (page, blocks) in by_page {
        let target_idx = pick_best_entry_index(entries, page);
        buckets[target_idx].extend(blocks);
    }

    // Build nested DocSection tree from flat (level, entry, blocks) entries.
    let mut roots: Vec<DocSection> = Vec::new();
    // Stack of (level, path of indices into roots -> children...)
    let mut stack: Vec<(i32, Vec<usize>)> = Vec::new();

    for (idx, entry) in entries.iter().enumerate() {
        let node = DocSection {
            title: entry.title.clone(),
            level: entry.level,
            page_start: entry.page_start,
            page_end: entry.page_end,
            blocks: std::mem::take(&mut buckets[idx]),
            children: Vec::new(),
        };

        while stack.last().is_some_and(|(lvl, _)| *lvl >= entry.level) {
            stack.pop();
        }

        if let Some((_, parent_path)) = stack.last() {
            let mut cur = &mut roots[parent_path[0]];
            for &child_idx in &parent_path[1..] {
                cur = &mut cur.children[child_idx];
            }
            let new_idx = cur.children.len();
            cur.children.push(node);
            let mut next_path = parent_path.clone();
            next_path.push(new_idx);
            stack.push((entry.level, next_path));
        } else {
            let new_idx = roots.len();
            roots.push(node);
            stack.push((entry.level, vec![new_idx]));
        }
    }

    if !roots.is_empty() {
        doctree.sections = roots;
    }
}

/// Best-effort LLM outline refinement during import. Returns true if the doctree outline was updated.
pub async fn try_enrich_doctree_outline(
    http: &Client,
    db: &Mutex<Connection>,
    secrets: &dyn SecretStore,
    doctree: &mut DocTree,
) -> bool {
    if !should_auto_refine_outline(doctree) {
        return false;
    }

    let mut by_page: BTreeMap<i32, Vec<DocBlock>> = BTreeMap::new();
    collect_all_blocks_by_page(&doctree.sections, &mut by_page);

    let page_texts: Vec<(i32, String)> = by_page
        .into_iter()
        .map(|(pg, blks)| {
            let joined = blks
                .into_iter()
                .filter_map(|b| b.text)
                .collect::<Vec<_>>()
                .join(" ");
            (pg, joined)
        })
        .filter(|(_, txt)| !txt.trim().is_empty())
        .collect();

    if page_texts.is_empty() {
        return false;
    }

    match synthesize_outline_from_pages(
        http,
        db,
        secrets,
        &doctree.title,
        doctree.page_count.max(1),
        &page_texts,
    )
    .await
    {
        Ok(entries) => {
            apply_outline_to_doctree(doctree, &entries);
            true
        }
        Err(err) => {
            log::debug!("Skipping auto LLM outline enrichment: {err}");
            false
        }
    }
}

fn build_section_rows(material_id: &str, entries: &[OutlineEntry]) -> Vec<SectionRow> {
    let mut rows: Vec<SectionRow> = Vec::with_capacity(entries.len());
    let mut stack: Vec<(i32, String)> = Vec::new();

    for (ord, entry) in entries.iter().enumerate() {
        while stack.last().is_some_and(|(lvl, _)| *lvl >= entry.level) {
            stack.pop();
        }
        let parent_id = stack.last().map(|(_, id)| id.clone());
        let id = Uuid::now_v7().to_string();
        rows.push(SectionRow {
            id: id.clone(),
            material_id: material_id.to_string(),
            parent_id,
            ord: ord as i64,
            level: entry.level,
            title: entry.title.clone(),
            page_start: entry.page_start,
            page_end: entry.page_end,
        });
        stack.push((entry.level, id));
    }
    rows
}

/// On-demand LLM outline regeneration for an already-indexed material (fast: reuses stored chunks).
pub async fn regenerate_material_outline(
    state: &Arc<AppState>,
    material_id: String,
) -> AppResult<Vec<SectionNode>> {
    let (mat, page_texts) = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let (mat, _) = get_material(&conn, &material_id)?;
        if mat.parse_status != ParseStatus::Ready {
            return Err(AppError::invalid_input(
                "Material must finish indexing before generating an AI outline",
            ));
        }

        let mut stmt = conn.prepare(
            "SELECT page_start, text FROM chunk WHERE material_id = ?1 ORDER BY page_start ASC, ord ASC",
        )?;
        let rows = stmt.query_map([&material_id], |r| {
            Ok((r.get::<_, i32>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut by_page: BTreeMap<i32, Vec<String>> = BTreeMap::new();
        for row in rows {
            let (pg, text) = row?;
            by_page.entry(pg.max(1)).or_default().push(text);
        }
        let page_texts: Vec<(i32, String)> = by_page
            .into_iter()
            .map(|(pg, parts)| (pg, parts.join(" ")))
            .collect();
        (mat, page_texts)
    };

    let total_pages = mat.page_count.max(1);
    let entries = synthesize_outline_from_pages(
        &state.http,
        &state.db,
        state.secrets.as_ref(),
        &mat.title,
        total_pages,
        &page_texts,
    )
    .await?;

    let section_rows = build_section_rows(&material_id, &entries);

    let nodes = {
        let mut conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let now = now_millis();
        let tx = conn.transaction()?;

        // Temporarily drop FK check or insert new sections first, remap chunks, then delete old sections.
        let mut old_section_ids: Vec<String> = Vec::new();
        {
            let mut stmt = tx.prepare("SELECT id FROM section WHERE material_id = ?1")?;
            let rows = stmt.query_map([&material_id], |r| r.get::<_, String>(0))?;
            for r in rows {
                old_section_ids.push(r?);
            }
        }

        for sec in &section_rows {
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

        let mut chunk_pages: Vec<(String, i32)> = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT id, page_start FROM chunk WHERE material_id = ?1 ORDER BY ord ASC",
            )?;
            let rows = stmt.query_map([&material_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i32>(1)?))
            })?;
            for r in rows {
                chunk_pages.push(r?);
            }
        }

        for (chunk_id, pg) in &chunk_pages {
            let target_idx = pick_best_entry_index(&entries, (*pg).max(1));
            let target_sec_id = &section_rows[target_idx].id;
            tx.execute(
                "UPDATE chunk SET section_id = ?1 WHERE id = ?2",
                params![target_sec_id, chunk_id],
            )?;
        }

        for old_id in &old_section_ids {
            tx.execute("DELETE FROM section WHERE id = ?1", [old_id])?;
        }

        tx.execute(
            "UPDATE material SET updated_at = ?2 WHERE id = ?1",
            params![&material_id, now],
        )?;

        // Keep material_cache synchronized if an entry exists for this SHA-256.
        let cached_exists: Option<String> = tx
            .query_row(
                "SELECT sha256 FROM material_cache WHERE sha256 = ?1",
                [&mat.sha256],
                |r| r.get(0),
            )
            .optional()?;
        if cached_exists.is_some() {
            let mut c_stmt = tx.prepare(
                "SELECT id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count
                 FROM chunk
                 WHERE material_id = ?1
                 ORDER BY ord ASC",
            )?;
            let updated_chunks: Vec<ChunkRow> = c_stmt
                .query_map([&material_id], |r| {
                    Ok(ChunkRow {
                        id: r.get(0)?,
                        section_id: r.get(1)?,
                        material_id: r.get(2)?,
                        ord: r.get(3)?,
                        text: r.get(4)?,
                        page_start: r.get(5)?,
                        page_end: r.get(6)?,
                        bbox_json: r.get(7)?,
                        token_count: r.get(8)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            drop(c_stmt);

            let sections_json = serde_json::to_string(&section_rows)?;
            let chunks_json = serde_json::to_string(&updated_chunks)?;
            tx.execute(
                "UPDATE material_cache SET sections_json = ?2, chunks_json = ?3, updated_at = ?4 WHERE sha256 = ?1",
                params![&mat.sha256, sections_json, chunks_json, now],
            )?;
        }

        tx.commit()?;

        section_rows
            .into_iter()
            .map(|s| SectionNode {
                id: s.id,
                material_id: s.material_id,
                parent_id: s.parent_id,
                ord: s.ord,
                level: s.level,
                title: s.title,
                page_start: s.page_start,
                page_end: s.page_end,
            })
            .collect::<Vec<_>>()
    };

    Ok(nodes)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use tempfile::tempdir;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::db::open_memory;
    use crate::llm::ModelCaps;
    use crate::materials::{course_create, material_get};
    use crate::providers::{
        ProviderInput, ProviderKind, get_usage_summary, set_model_caps, upsert_provider,
    };
    use crate::secrets::MemoryStore;
    use crate::settings::{AppSettings, ModelRef, set_settings};
    use crate::sidecar::SidecarManager;

    #[test]
    fn parse_outline_json_handles_fenced_json_and_clamps_bounds() {
        let raw = r#"```json
{
  "outline": [
    {"title": "Page 2", "level": 1, "pageStart": 2, "pageEnd": 2},
    {"title": "1. 大数定律", "level": 1, "pageStart": 1, "pageEnd": 17},
    {"title": "依概率收敛", "level": 2, "pageStart": 5, "pageEnd": 6},
    {"title": "中心极限定理", "level": 1, "pageStart": 23, "pageEnd": 999}
  ]
}
```"#;
        let entries = parse_outline_json(raw, 46).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].title, "1. 大数定律");
        assert_eq!(entries[1].title, "依概率收敛");
        assert_eq!(entries[1].level, 2);
        assert_eq!(entries[2].page_end, 46);
    }

    #[test]
    fn apply_outline_to_doctree_preserves_every_page_block() {
        let mut doctree = DocTree {
            title: "Chapter 5".to_string(),
            kind: "pdf".to_string(),
            lang: Some("zh".to_string()),
            page_count: 6,
            sections: (1..=6)
                .map(|p| DocSection {
                    title: format!("Page {p}"),
                    level: 1,
                    page_start: p,
                    page_end: p,
                    blocks: vec![DocBlock {
                        block_type: "text".to_string(),
                        text: Some(format!("Content on page {p}")),
                        page: p,
                        bbox: None,
                        source: Some("native".to_string()),
                        image_path: None,
                        slide_image_path: None,
                    }],
                    children: Vec::new(),
                })
                .collect(),
            warnings: Vec::new(),
        };

        assert!(should_auto_refine_outline(&doctree));

        let entries = vec![
            OutlineEntry {
                title: "大数定律".to_string(),
                level: 1,
                page_start: 1,
                page_end: 4,
            },
            OutlineEntry {
                title: "依概率收敛".to_string(),
                level: 2,
                page_start: 3,
                page_end: 4,
            },
            OutlineEntry {
                title: "中心极限定理".to_string(),
                level: 1,
                page_start: 5,
                page_end: 6,
            },
        ];

        apply_outline_to_doctree(&mut doctree, &entries);
        assert_eq!(doctree.sections.len(), 2);
        assert_eq!(doctree.sections[0].title, "大数定律");
        assert_eq!(doctree.sections[0].children.len(), 1);
        assert_eq!(doctree.sections[0].children[0].title, "依概率收敛");

        let mut all_pages: Vec<i32> = Vec::new();
        let mut by_page = BTreeMap::new();
        collect_all_blocks_by_page(&doctree.sections, &mut by_page);
        for (p, blks) in by_page {
            assert_eq!(blks.len(), 1);
            all_pages.push(p);
        }
        assert_eq!(all_pages, vec![1, 2, 3, 4, 5, 6]);
    }

    #[tokio::test]
    async fn regenerate_material_outline_replaces_sections_remaps_chunks_and_records_usage() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{
                    "message": {
                        "content": "{\"outline\":[{\"title\":\"1. 大数定律\",\"level\":1,\"pageStart\":1,\"pageEnd\":4},{\"title\":\"切比雪夫不等式\",\"level\":2,\"pageStart\":3,\"pageEnd\":4},{\"title\":\"2. 中心极限定理\",\"level\":1,\"pageStart\":5,\"pageEnd\":6}]}"
                    }
                }],
                "usage": { "prompt_tokens": 250, "completion_tokens": 90 }
            })))
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let secrets = Arc::new(MemoryStore::new());
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets,
            http: Client::new(),
            streams: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir: dir.path().to_path_buf(),
            app_version: "0.1.0".to_string(),
        });

        let mat_id = "mat-outline-test".to_string();
        {
            let conn = state.db.lock().unwrap();
            let prov = upsert_provider(
                &conn,
                state.secrets.as_ref(),
                ProviderInput {
                    id: None,
                    name: "DeepSeek".to_string(),
                    kind: ProviderKind::Deepseek,
                    base_url: server.uri(),
                    api_key: Some("sk-outline".to_string()),
                },
            )
            .unwrap();
            set_model_caps(
                &conn,
                &prov.id,
                "deepseek-chat",
                &ModelCaps {
                    vision: false,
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
                    model: "deepseek-chat".to_string(),
                },
            );
            set_settings(
                &conn,
                &AppSettings {
                    ui_lang: "zh-CN".to_string(),
                    roles,
                    ..AppSettings::default()
                },
            )
            .unwrap();

            let course = course_create(&conn, "概率论", None).unwrap();
            let now = now_millis();
            conn.execute(
                "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, warnings_json, created_at, updated_at)
                 VALUES (?1, ?2, 'pdf', '第五章', '/tmp/ch5.pdf', 'sha-ch5', 6, 'ready', '[]', ?3, ?3)",
                params![&mat_id, &course.id, now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
                 VALUES ('old-s1', ?1, NULL, 0, 1, 'Page 1', 1, 6)",
                [&mat_id],
            )
            .unwrap();
            for p in 1..=6 {
                conn.execute(
                    "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, token_count)
                     VALUES (?1, 'old-s1', ?2, ?3, ?4, ?5, ?5, 20)",
                    params![format!("c{p}"), &mat_id, p, format!("Page {p} probability notes"), p],
                )
                .unwrap();
            }
        }

        let sections = regenerate_material_outline(&state, mat_id.clone())
            .await
            .unwrap();
        assert_eq!(sections.len(), 3);
        assert_eq!(sections[0].title, "1. 大数定律");
        assert_eq!(sections[1].title, "切比雪夫不等式");
        assert_eq!(sections[1].parent_id.as_deref(), Some(sections[0].id.as_str()));
        assert_eq!(sections[2].title, "2. 中心极限定理");

        let conn = state.db.lock().unwrap();
        let detail = material_get(&conn, &mat_id).unwrap();
        assert_eq!(detail.sections.len(), 3);

        // Chunk on page 3 should now point to "切比雪夫不等式" (deepest matching section).
        let c3_sec: String = conn
            .query_row("SELECT section_id FROM chunk WHERE id = 'c3'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(c3_sec, sections[1].id);

        // Usage recorded
        let usage = get_usage_summary(&conn, Some(0)).unwrap();
        assert_eq!(usage.total_requests, 1);
        assert_eq!(usage.total_prompt_tokens, 250);
        assert_eq!(usage.total_completion_tokens, 90);
    }
}
