use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value as SqlValue};
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::export::{ExportFormat, ExportResult};
use crate::materials::{self, ParseStatus};
use crate::research::types::{
    PaperCreateInput, PaperListFilter, PaperListResponse, PaperNoteKind, PaperNoteUpsertInput,
    PaperNoteView, PaperReadStatus, PaperUpdateInput, PaperView, ProjectPaperRole,
    ResearchProjectInput, ResearchProjectStatus, ResearchProjectView, S2ApiKeyStatus,
};
use crate::secrets::SecretStore;

pub use crate::db::{RESEARCH_LIBRARY_COURSE_ID, ensure_research_library_course};
pub const S2_API_KEY_SECRET_NAME: &str = "research.semantic_scholar.api_key";

pub fn normalize_opt_str(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

pub fn normalize_doi(raw: Option<&str>) -> Option<String> {
    let mut s = raw?.trim().to_string();
    if s.is_empty() {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    for prefix in [
        "https://doi.org/",
        "http://doi.org/",
        "https://dx.doi.org/",
        "http://dx.doi.org/",
        "doi:",
    ] {
        if lower.starts_with(prefix) {
            s = s[prefix.len()..].trim().to_string();
            break;
        }
    }
    let cleaned = s.trim().to_ascii_lowercase();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

pub fn normalize_arxiv_id(raw: Option<&str>) -> Option<String> {
    let mut s = raw?.trim().to_string();
    if s.is_empty() {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    for prefix in [
        "https://arxiv.org/abs/",
        "http://arxiv.org/abs/",
        "https://arxiv.org/pdf/",
        "http://arxiv.org/pdf/",
        "arxiv:",
    ] {
        if lower.starts_with(prefix) {
            s = s[prefix.len()..].trim().to_string();
            break;
        }
    }
    if s.to_ascii_lowercase().ends_with(".pdf") {
        s.truncate(s.len() - 4);
    }
    // Strip trailing query or fragment
    if let Some((before, _)) = s.split_once('?') {
        s = before.to_string();
    }
    if let Some((before, _)) = s.split_once('#') {
        s = before.to_string();
    }
    // Lowercase before stripping version suffix like v1/V2
    s = s.trim().to_ascii_lowercase();
    if let Some(v_pos) = s.rfind('v') {
        let suffix = &s[v_pos + 1..];
        if !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit()) {
            let prefix = &s[..v_pos];
            if prefix.contains('.') || prefix.contains('/') {
                s = prefix.to_string();
            }
        }
    }
    let cleaned = s.trim().to_string();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

pub fn extract_arxiv_id_from_url(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("https://arxiv.org/abs/")
        || lower.starts_with("http://arxiv.org/abs/")
        || lower.starts_with("https://arxiv.org/pdf/")
        || lower.starts_with("http://arxiv.org/pdf/")
        || lower.starts_with("arxiv:")
    {
        normalize_arxiv_id(Some(trimmed))
    } else {
        None
    }
}

fn clean_string_list(items: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for item in items {
        let trimmed = item.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    }
    out
}

fn clean_authors_list(items: Vec<String>) -> Vec<String> {
    items
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn research_project_get(conn: &Connection, id: &str) -> AppResult<ResearchProjectView> {
    let row: Option<ResearchProjectView> = conn
        .query_row(
            "SELECT rp.id, rp.title, rp.description, rp.field, rp.tags_json, rp.status,
                    (SELECT COUNT(*)
                     FROM research_project_paper rpp
                     JOIN paper p ON p.id = rpp.paper_id AND p.deleted_at IS NULL
                     WHERE rpp.project_id = rp.id) AS paper_count,
                    (SELECT COUNT(*)
                     FROM research_project_paper rpp
                     JOIN paper p ON p.id = rpp.paper_id AND p.deleted_at IS NULL
                     WHERE rpp.project_id = rp.id AND p.read_status = 'finished') AS finished_count,
                    rp.created_at, rp.updated_at
             FROM research_project rp
             WHERE rp.id = ?1 AND rp.deleted_at IS NULL",
            [id],
            |r| {
                let tags_json: String = r.get(4)?;
                let status_raw: String = r.get(5)?;
                Ok(ResearchProjectView {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    description: r.get(2)?,
                    field: r.get(3)?,
                    tags: serde_json::from_str(&tags_json).unwrap_or_default(),
                    status: ResearchProjectStatus::from_db(&status_raw)
                        .unwrap_or(ResearchProjectStatus::Active),
                    paper_count: r.get(6)?,
                    finished_count: r.get(7)?,
                    created_at: r.get(8)?,
                    updated_at: r.get(9)?,
                })
            },
        )
        .optional()?;
    row.ok_or_else(|| AppError::research_project_not_found(id))
}

pub fn research_project_list(conn: &Connection) -> AppResult<Vec<ResearchProjectView>> {
    let mut stmt = conn.prepare(
        "SELECT rp.id, rp.title, rp.description, rp.field, rp.tags_json, rp.status,
                (SELECT COUNT(*)
                 FROM research_project_paper rpp
                 JOIN paper p ON p.id = rpp.paper_id AND p.deleted_at IS NULL
                 WHERE rpp.project_id = rp.id) AS paper_count,
                (SELECT COUNT(*)
                 FROM research_project_paper rpp
                 JOIN paper p ON p.id = rpp.paper_id AND p.deleted_at IS NULL
                 WHERE rpp.project_id = rp.id AND p.read_status = 'finished') AS finished_count,
                rp.created_at, rp.updated_at
         FROM research_project rp
         WHERE rp.deleted_at IS NULL
         ORDER BY rp.updated_at DESC, rp.created_at DESC, rp.id DESC",
    )?;
    let rows = stmt.query_map([], |r| {
        let tags_json: String = r.get(4)?;
        let status_raw: String = r.get(5)?;
        Ok(ResearchProjectView {
            id: r.get(0)?,
            title: r.get(1)?,
            description: r.get(2)?,
            field: r.get(3)?,
            tags: serde_json::from_str(&tags_json).unwrap_or_default(),
            status: ResearchProjectStatus::from_db(&status_raw)
                .unwrap_or(ResearchProjectStatus::Active),
            paper_count: r.get(6)?,
            finished_count: r.get(7)?,
            created_at: r.get(8)?,
            updated_at: r.get(9)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn research_project_upsert(
    conn: &Connection,
    input: ResearchProjectInput,
) -> AppResult<ResearchProjectView> {
    let title = input.title.trim();
    if title.is_empty() {
        return Err(AppError::invalid_input(
            "Research project title cannot be empty",
        ));
    }
    let description = normalize_opt_str(input.description.as_deref());
    let field = normalize_opt_str(input.field.as_deref());
    let status = input.status.unwrap_or(ResearchProjectStatus::Active);
    let tags = clean_string_list(input.tags.unwrap_or_default());
    let tags_json = serde_json::to_string(&tags)?;
    let now = now_millis();

    if let Some(id) = normalize_opt_str(input.id.as_deref()) {
        let changed = conn.execute(
            "UPDATE research_project
             SET title = ?1, description = ?2, field = ?3, tags_json = ?4, status = ?5, updated_at = ?6
             WHERE id = ?7 AND deleted_at IS NULL",
            params![
                title,
                description,
                field,
                tags_json,
                status.as_str(),
                now,
                id
            ],
        )?;
        if changed == 0 {
            return Err(AppError::research_project_not_found(&id));
        }
        research_project_get(conn, &id)
    } else {
        let id = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO research_project (id, title, description, field, tags_json, status, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            params![
                id,
                title,
                description,
                field,
                tags_json,
                status.as_str(),
                now
            ],
        )?;
        research_project_get(conn, &id)
    }
}

pub fn research_project_delete(conn: &mut Connection, id: &str) -> AppResult<()> {
    let _ = research_project_get(conn, id)?;
    let now = now_millis();
    let tx = conn.transaction()?;
    tx.execute(
        "DELETE FROM research_project_paper WHERE project_id = ?1",
        [id],
    )?;
    tx.execute(
        "UPDATE research_project SET deleted_at = ?2, updated_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
        params![id, now],
    )?;
    tx.commit()?;
    Ok(())
}

pub fn research_project_add_paper(
    conn: &Connection,
    project_id: &str,
    paper_id: &str,
    role: Option<&str>,
) -> AppResult<()> {
    let _ = research_project_get(conn, project_id)?;
    let _ = research_paper_get(conn, paper_id)?;
    let role_enum = match role.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => ProjectPaperRole::from_db(raw).ok_or_else(|| {
            AppError::invalid_input(format!("Invalid project paper role: {raw}"))
        })?,
        None => ProjectPaperRole::Related,
    };
    let now = now_millis();
    conn.execute(
        "INSERT INTO research_project_paper (project_id, paper_id, role, added_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(project_id, paper_id) DO UPDATE SET role = excluded.role",
        params![project_id, paper_id, role_enum.as_str(), now],
    )?;
    conn.execute(
        "UPDATE research_project SET updated_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
        params![project_id, now],
    )?;
    Ok(())
}

pub fn research_project_remove_paper(
    conn: &Connection,
    project_id: &str,
    paper_id: &str,
) -> AppResult<()> {
    let _ = research_project_get(conn, project_id)?;
    conn.execute(
        "DELETE FROM research_project_paper WHERE project_id = ?1 AND paper_id = ?2",
        params![project_id, paper_id],
    )?;
    let now = now_millis();
    conn.execute(
        "UPDATE research_project SET updated_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
        params![project_id, now],
    )?;
    Ok(())
}

fn load_paper_projects(
    conn: &Connection,
    paper_id: &str,
) -> AppResult<(Vec<String>, BTreeMap<String, ProjectPaperRole>)> {
    let mut stmt = conn.prepare(
        "SELECT rpp.project_id, rpp.role
         FROM research_project_paper rpp
         JOIN research_project rp ON rp.id = rpp.project_id
         WHERE rpp.paper_id = ?1 AND rp.deleted_at IS NULL
         ORDER BY rpp.added_at ASC",
    )?;
    let rows = stmt.query_map([paper_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut ids = Vec::new();
    let mut roles = BTreeMap::new();
    for r in rows {
        let (pid, role_raw) = r?;
        let role = ProjectPaperRole::from_db(&role_raw).unwrap_or(ProjectPaperRole::Related);
        ids.push(pid.clone());
        roles.insert(pid, role);
    }
    Ok((ids, roles))
}

const PAPER_SELECT_COLS: &str = "
    p.id,
    CASE WHEN m.id IS NOT NULL THEN p.material_id ELSE NULL END AS material_id,
    m.parse_status,
    p.title,
    p.authors_json,
    p.abstract_text,
    p.year,
    p.venue,
    p.doi,
    p.arxiv_id,
    p.openalex_id,
    p.s2_id,
    p.url,
    p.pdf_url,
    p.is_open_access,
    p.citation_count,
    p.reference_count,
    p.bibtex_raw,
    p.read_status,
    p.rating,
    p.tags_json,
    p.tldr_json,
    p.repro_checklist_json,
    p.source_provider,
    (SELECT COUNT(*) FROM paper_note pn WHERE pn.paper_id = p.id AND pn.deleted_at IS NULL) AS note_count,
    p.created_at,
    p.updated_at
";

fn map_paper_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PaperView> {
    let parse_status_raw: Option<String> = row.get(2)?;
    let material_parse_status = parse_status_raw
        .as_deref()
        .and_then(|s| ParseStatus::from_db(s).ok());
    let authors_json: String = row.get(4)?;
    let read_status_raw: String = row.get(18)?;
    let tags_json: String = row.get(20)?;
    Ok(PaperView {
        id: row.get(0)?,
        material_id: row.get(1)?,
        material_parse_status,
        title: row.get(3)?,
        authors: serde_json::from_str(&authors_json).unwrap_or_default(),
        abstract_text: row.get(5)?,
        year: row.get(6)?,
        venue: row.get(7)?,
        doi: row.get(8)?,
        arxiv_id: row.get(9)?,
        openalex_id: row.get(10)?,
        s2_id: row.get(11)?,
        url: row.get(12)?,
        pdf_url: row.get(13)?,
        is_open_access: row.get::<_, i64>(14)? != 0,
        citation_count: row.get(15)?,
        reference_count: row.get(16)?,
        bibtex_raw: row.get(17)?,
        read_status: PaperReadStatus::from_db(&read_status_raw)
            .unwrap_or(PaperReadStatus::Unread),
        rating: row.get(19)?,
        tags: serde_json::from_str(&tags_json).unwrap_or_default(),
        tldr_json: row.get(21)?,
        repro_checklist_json: row.get(22)?,
        source_provider: row.get(23)?,
        project_ids: Vec::new(),
        project_roles: BTreeMap::new(),
        note_count: row.get(24)?,
        created_at: row.get(25)?,
        updated_at: row.get(26)?,
    })
}

fn hydrate_paper_projects(conn: &Connection, papers: &mut [PaperView]) -> AppResult<()> {
    if papers.is_empty() {
        return Ok(());
    }
    let mut unique_ids: Vec<String> = papers.iter().map(|p| p.id.clone()).collect();
    unique_ids.sort_unstable();
    unique_ids.dedup();

    let mut by_paper: HashMap<String, (Vec<String>, BTreeMap<String, ProjectPaperRole>)> =
        HashMap::with_capacity(unique_ids.len());
    for batch in unique_ids.chunks(200) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let bind: Vec<SqlValue> = batch.iter().cloned().map(SqlValue::Text).collect();
        let sql = format!(
            "SELECT rpp.paper_id, rpp.project_id, rpp.role
             FROM research_project_paper rpp
             JOIN research_project rp ON rp.id = rpp.project_id
             WHERE rp.deleted_at IS NULL AND rpp.paper_id IN ({placeholders})
             ORDER BY rpp.added_at ASC, rpp.project_id ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for r in rows {
            let (paper_id, project_id, role_raw) = r?;
            let role = ProjectPaperRole::from_db(&role_raw).unwrap_or(ProjectPaperRole::Related);
            let entry = by_paper
                .entry(paper_id)
                .or_insert_with(|| (Vec::new(), BTreeMap::new()));
            entry.0.push(project_id.clone());
            entry.1.insert(project_id, role);
        }
    }

    for p in papers {
        if let Some((ids, roles)) = by_paper.get(&p.id) {
            p.project_ids = ids.clone();
            p.project_roles = roles.clone();
        } else {
            p.project_ids.clear();
            p.project_roles.clear();
        }
    }
    Ok(())
}

pub(crate) fn load_papers_by_ids(
    conn: &Connection,
    paper_ids: &[String],
) -> AppResult<HashMap<String, PaperView>> {
    let mut unique_ids: Vec<String> = paper_ids
        .iter()
        .filter(|s| !s.is_empty())
        .cloned()
        .collect();
    unique_ids.sort_unstable();
    unique_ids.dedup();
    if unique_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let mut fetched = Vec::with_capacity(unique_ids.len());
    for batch in unique_ids.chunks(200) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let bind: Vec<SqlValue> = batch.iter().cloned().map(SqlValue::Text).collect();
        let sql = format!(
            "SELECT {PAPER_SELECT_COLS}
             FROM paper p
             LEFT JOIN material m ON m.id = p.material_id AND m.deleted_at IS NULL
             WHERE p.deleted_at IS NULL AND p.id IN ({placeholders})"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), map_paper_row)?;
        for r in rows {
            fetched.push(r?);
        }
    }

    hydrate_paper_projects(conn, &mut fetched)?;
    Ok(fetched.into_iter().map(|p| (p.id.clone(), p)).collect())
}

pub(crate) fn load_notes_by_paper_ids(
    conn: &Connection,
    paper_ids: &[String],
) -> AppResult<HashMap<String, Vec<PaperNoteView>>> {
    let mut unique_ids: Vec<String> = paper_ids
        .iter()
        .filter(|s| !s.is_empty())
        .cloned()
        .collect();
    unique_ids.sort_unstable();
    unique_ids.dedup();
    if unique_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let mut out: HashMap<String, Vec<PaperNoteView>> = HashMap::new();
    for batch in unique_ids.chunks(200) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let bind: Vec<SqlValue> = batch.iter().cloned().map(SqlValue::Text).collect();
        let sql = format!(
            "SELECT id, paper_id, page_number, quote_text, content_md, note_kind, created_at, updated_at
             FROM paper_note
             WHERE deleted_at IS NULL AND paper_id IN ({placeholders})
             ORDER BY page_number ASC, created_at ASC, id ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            let kind_raw: String = r.get(5)?;
            Ok(PaperNoteView {
                id: r.get(0)?,
                paper_id: r.get(1)?,
                page_number: r.get(2)?,
                quote_text: r.get(3)?,
                content_md: r.get(4)?,
                note_kind: PaperNoteKind::from_db(&kind_raw).unwrap_or(PaperNoteKind::Insight),
                created_at: r.get(6)?,
                updated_at: r.get(7)?,
            })
        })?;
        for r in rows {
            let note = r?;
            out.entry(note.paper_id.clone()).or_default().push(note);
        }
    }
    Ok(out)
}

#[derive(Debug, Default)]
pub(crate) struct LocalPaperLookupIndex {
    by_doi: HashMap<String, String>,
    by_arxiv: HashMap<String, String>,
    by_title_year: HashMap<(String, i32), String>,
}

impl LocalPaperLookupIndex {
    pub(crate) fn load(conn: &Connection) -> AppResult<Self> {
        let mut stmt = conn.prepare(
            "SELECT id, doi, arxiv_id, title, year
             FROM paper
             WHERE deleted_at IS NULL
             ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<i32>>(4)?,
            ))
        })?;

        let mut idx = Self::default();
        for row in rows {
            let (id, doi, arxiv_id, title, year) = row?;
            if let Some(raw_doi) = doi.as_deref() {
                let raw_lower = raw_doi.trim().to_lowercase();
                if !raw_lower.is_empty() {
                    idx.by_doi.entry(raw_lower).or_insert_with(|| id.clone());
                }
                if let Some(norm_doi) = normalize_doi(Some(raw_doi)) {
                    idx.by_doi.entry(norm_doi).or_insert_with(|| id.clone());
                }
            }
            if let Some(raw_arxiv) = arxiv_id.as_deref() {
                let raw_lower = raw_arxiv.trim().to_lowercase();
                if !raw_lower.is_empty() {
                    idx.by_arxiv.entry(raw_lower).or_insert_with(|| id.clone());
                }
                if let Some(norm_arxiv) = normalize_arxiv_id(Some(raw_arxiv)) {
                    idx.by_arxiv.entry(norm_arxiv).or_insert_with(|| id.clone());
                }
            }
            let norm_title = title.trim();
            if !norm_title.is_empty()
                && let Some(y) = year
            {
                idx.by_title_year
                    .entry((norm_title.to_lowercase(), y))
                    .or_insert_with(|| id.clone());
            }
        }
        Ok(idx)
    }

    pub(crate) fn find(
        &self,
        doi: Option<&str>,
        arxiv_id: Option<&str>,
        title: Option<&str>,
        year: Option<i32>,
    ) -> Option<String> {
        if let Some(norm_doi) = normalize_doi(doi)
            && let Some(id) = self.by_doi.get(&norm_doi)
        {
            return Some(id.clone());
        }
        if let Some(norm_arxiv) = normalize_arxiv_id(arxiv_id)
            && let Some(id) = self.by_arxiv.get(&norm_arxiv)
        {
            return Some(id.clone());
        }
        if let Some(norm_title) = title.map(str::trim).filter(|s| !s.is_empty())
            && let Some(y) = year
            && let Some(id) = self.by_title_year.get(&(norm_title.to_lowercase(), y))
        {
            return Some(id.clone());
        }
        None
    }
}

pub fn research_paper_get(conn: &Connection, id: &str) -> AppResult<PaperView> {
    let sql = format!(
        "SELECT {PAPER_SELECT_COLS}
         FROM paper p
         LEFT JOIN material m ON m.id = p.material_id AND m.deleted_at IS NULL
         WHERE p.id = ?1 AND p.deleted_at IS NULL"
    );
    let mut paper = conn
        .query_row(&sql, [id], map_paper_row)
        .optional()?
        .ok_or_else(|| AppError::paper_not_found(id))?;
    let (ids, roles) = load_paper_projects(conn, &paper.id)?;
    paper.project_ids = ids;
    paper.project_roles = roles;
    Ok(paper)
}

pub fn research_paper_get_by_material(
    conn: &Connection,
    material_id: &str,
) -> AppResult<Option<PaperView>> {
    let trimmed = material_id.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let sql = format!(
        "SELECT {PAPER_SELECT_COLS}
         FROM paper p
         LEFT JOIN material m ON m.id = p.material_id AND m.deleted_at IS NULL
         WHERE p.material_id = ?1 AND p.deleted_at IS NULL AND m.id IS NOT NULL
         ORDER BY p.updated_at DESC
         LIMIT 1"
    );
    let mut paper = conn.query_row(&sql, [trimmed], map_paper_row).optional()?;
    if let Some(ref mut p) = paper {
        let (ids, roles) = load_paper_projects(conn, &p.id)?;
        p.project_ids = ids;
        p.project_roles = roles;
    }
    Ok(paper)
}

pub fn research_paper_list(
    conn: &Connection,
    filter: Option<PaperListFilter>,
) -> AppResult<PaperListResponse> {
    let filter = filter.unwrap_or_default();
    let mut where_clauses = vec!["p.deleted_at IS NULL".to_string()];
    let mut bind: Vec<SqlValue> = Vec::new();

    if let Some(pid) = normalize_opt_str(filter.project_id.as_deref()) {
        where_clauses.push(
            "EXISTS (
                SELECT 1 FROM research_project_paper rpp
                JOIN research_project rp ON rp.id = rpp.project_id
                WHERE rpp.paper_id = p.id AND rpp.project_id = ? AND rp.deleted_at IS NULL
            )"
            .to_string(),
        );
        bind.push(SqlValue::Text(pid));
    }
    if let Some(rs) = filter.read_status {
        where_clauses.push("p.read_status = ?".to_string());
        bind.push(SqlValue::Text(rs.as_str().to_string()));
    }
    if let Some(tag) = normalize_opt_str(filter.tag.as_deref()) {
        where_clauses.push(
            "EXISTS (SELECT 1 FROM json_each(p.tags_json) WHERE lower(trim(value)) = lower(?))"
                .to_string(),
        );
        bind.push(SqlValue::Text(tag));
    }
    if let Some(has_pdf) = filter.has_pdf {
        if has_pdf {
            where_clauses.push("m.id IS NOT NULL".to_string());
        } else {
            where_clauses.push("m.id IS NULL".to_string());
        }
    }
    if let Some(search) = normalize_opt_str(filter.search.as_deref()) {
        let pat = format!("%{}%", search.to_lowercase());
        where_clauses.push(
            "(lower(p.title) LIKE ?
              OR lower(p.authors_json) LIKE ?
              OR lower(COALESCE(p.abstract_text, '')) LIKE ?
              OR lower(COALESCE(p.venue, '')) LIKE ?
              OR lower(COALESCE(p.doi, '')) LIKE ?
              OR lower(COALESCE(p.arxiv_id, '')) LIKE ?)"
                .to_string(),
        );
        for _ in 0..6 {
            bind.push(SqlValue::Text(pat.clone()));
        }
    }

    let where_sql = where_clauses.join(" AND ");
    let count_sql = format!(
        "SELECT COUNT(*)
         FROM paper p
         LEFT JOIN material m ON m.id = p.material_id AND m.deleted_at IS NULL
         WHERE {where_sql}"
    );
    let total: i64 = conn.query_row(&count_sql, params_from_iter(bind.clone()), |r| r.get(0))?;

    let limit = filter.limit.unwrap_or(100).clamp(1, 500);
    let offset = filter.offset.unwrap_or(0).max(0);
    let list_sql = format!(
        "SELECT {PAPER_SELECT_COLS}
         FROM paper p
         LEFT JOIN material m ON m.id = p.material_id AND m.deleted_at IS NULL
         WHERE {where_sql}
         ORDER BY p.created_at DESC, p.id DESC
         LIMIT ? OFFSET ?"
    );
    bind.push(SqlValue::Integer(limit));
    bind.push(SqlValue::Integer(offset));

    let mut stmt = conn.prepare(&list_sql)?;
    let rows = stmt.query_map(params_from_iter(bind), map_paper_row)?;
    let mut items = Vec::new();
    for r in rows {
        items.push(r?);
    }
    hydrate_paper_projects(conn, &mut items)?;
    Ok(PaperListResponse { items, total })
}

pub(crate) fn list_papers_unbounded(
    conn: &Connection,
    project_id: Option<&str>,
) -> AppResult<Vec<PaperView>> {
    let mut where_clauses = vec!["p.deleted_at IS NULL".to_string()];
    let mut bind: Vec<SqlValue> = Vec::new();

    if let Some(pid) = normalize_opt_str(project_id) {
        where_clauses.push(
            "EXISTS (
                SELECT 1 FROM research_project_paper rpp
                JOIN research_project rp ON rp.id = rpp.project_id
                WHERE rpp.paper_id = p.id AND rpp.project_id = ? AND rp.deleted_at IS NULL
            )"
            .to_string(),
        );
        bind.push(SqlValue::Text(pid));
    }

    let where_sql = where_clauses.join(" AND ");
    let list_sql = format!(
        "SELECT {PAPER_SELECT_COLS}
         FROM paper p
         LEFT JOIN material m ON m.id = p.material_id AND m.deleted_at IS NULL
         WHERE {where_sql}
         ORDER BY p.created_at DESC, p.id DESC"
    );
    let mut stmt = conn.prepare(&list_sql)?;
    let rows = stmt.query_map(params_from_iter(bind), map_paper_row)?;
    let mut items = Vec::new();
    for r in rows {
        items.push(r?);
    }
    hydrate_paper_projects(conn, &mut items)?;
    Ok(items)
}

pub fn find_existing_paper_id(
    conn: &Connection,
    doi: Option<&str>,
    arxiv_id: Option<&str>,
    title: Option<&str>,
    year: Option<i32>,
) -> AppResult<Option<String>> {
    if let Some(norm_doi) = normalize_doi(doi) {
        let hit: Option<String> = conn
            .query_row(
                "SELECT id FROM paper WHERE deleted_at IS NULL AND lower(trim(doi)) = ?1 LIMIT 1",
                [norm_doi],
                |r| r.get(0),
            )
            .optional()?;
        if hit.is_some() {
            return Ok(hit);
        }
    }
    if let Some(norm_arxiv) = normalize_arxiv_id(arxiv_id) {
        let hit: Option<String> = conn
            .query_row(
                "SELECT id FROM paper WHERE deleted_at IS NULL AND lower(trim(arxiv_id)) = ?1 LIMIT 1",
                [norm_arxiv],
                |r| r.get(0),
            )
            .optional()?;
        if hit.is_some() {
            return Ok(hit);
        }
    }
    if let Some(norm_title) = title.map(str::trim).filter(|s| !s.is_empty()) {
        let title_lower = norm_title.to_lowercase();
        let hit: Option<String> = match year {
            Some(y) => conn
                .query_row(
                    "SELECT id FROM paper WHERE deleted_at IS NULL AND lower(trim(title)) = ?1 AND year = ?2 LIMIT 1",
                    params![title_lower, y],
                    |r| r.get(0),
                )
                .optional()?,
            None => None,
        };
        if hit.is_some() {
            return Ok(hit);
        }
    }
    Ok(None)
}

pub fn create_or_dedup_paper(
    conn: &Connection,
    input: PaperCreateInput,
) -> AppResult<(PaperView, bool)> {
    let title = input.title.trim();
    if title.is_empty() {
        return Err(AppError::invalid_input("Paper title cannot be empty"));
    }

    let doi = normalize_doi(input.doi.as_deref());
    let arxiv_id = normalize_arxiv_id(input.arxiv_id.as_deref());
    let openalex_id = normalize_opt_str(input.openalex_id.as_deref());
    let s2_id = normalize_opt_str(input.s2_id.as_deref());
    let abstract_text = normalize_opt_str(input.abstract_text.as_deref());
    let venue = normalize_opt_str(input.venue.as_deref());
    let url = normalize_opt_str(input.url.as_deref());
    let pdf_url = normalize_opt_str(input.pdf_url.as_deref());
    let bibtex_raw = normalize_opt_str(input.bibtex_raw.as_deref());
    let source_provider = normalize_opt_str(input.source_provider.as_deref());
    let authors = clean_authors_list(input.authors.unwrap_or_default());
    let tags = clean_string_list(input.tags.unwrap_or_default());
    let is_open_access = input.is_open_access.unwrap_or(pdf_url.is_some());
    let citation_count = input.citation_count.unwrap_or(0).max(0);
    let reference_count = input.reference_count.unwrap_or(0).max(0);
    let now = now_millis();

    if let Some(ref pid) = normalize_opt_str(input.project_id.as_deref()) {
        let _ = research_project_get(conn, pid)?;
    }

    if let Some(existing_id) = find_existing_paper_id(
        conn,
        doi.as_deref(),
        arxiv_id.as_deref(),
        Some(title),
        input.year,
    )? {
        let existing = research_paper_get(conn, &existing_id)?;
        let merged_authors = if existing.authors.is_empty() {
            authors
        } else {
            existing.authors.clone()
        };
        let merged_abstract = existing.abstract_text.clone().or(abstract_text);
        let merged_year = existing.year.or(input.year);
        let merged_venue = existing.venue.clone().or(venue);
        let merged_doi = existing.doi.clone().or(doi);
        let merged_arxiv = existing.arxiv_id.clone().or(arxiv_id);
        let merged_oa_id = existing.openalex_id.clone().or(openalex_id);
        let merged_s2_id = existing.s2_id.clone().or(s2_id);
        let merged_url = existing.url.clone().or(url);
        let merged_pdf_url = existing.pdf_url.clone().or(pdf_url);
        let merged_oa = existing.is_open_access || is_open_access;
        let merged_cit = existing.citation_count.max(citation_count);
        let merged_ref = existing.reference_count.max(reference_count);
        let merged_bib = existing.bibtex_raw.clone().or(bibtex_raw);
        let mut merged_tags = existing.tags.clone();
        for t in tags {
            if !merged_tags.contains(&t) {
                merged_tags.push(t);
            }
        }

        conn.execute(
            "UPDATE paper SET
                authors_json = ?1,
                abstract_text = ?2,
                year = ?3,
                venue = ?4,
                doi = ?5,
                arxiv_id = ?6,
                openalex_id = ?7,
                s2_id = ?8,
                url = ?9,
                pdf_url = ?10,
                is_open_access = ?11,
                citation_count = ?12,
                reference_count = ?13,
                bibtex_raw = ?14,
                tags_json = ?15,
                updated_at = ?16
             WHERE id = ?17",
            params![
                serde_json::to_string(&merged_authors)?,
                merged_abstract,
                merged_year,
                merged_venue,
                merged_doi,
                merged_arxiv,
                merged_oa_id,
                merged_s2_id,
                merged_url,
                merged_pdf_url,
                i64::from(merged_oa),
                merged_cit,
                merged_ref,
                merged_bib,
                serde_json::to_string(&merged_tags)?,
                now,
                existing_id
            ],
        )?;

        if let Some(pid) = normalize_opt_str(input.project_id.as_deref()) {
            let role = input.role.unwrap_or(ProjectPaperRole::Related);
            research_project_add_paper(conn, &pid, &existing_id, Some(role.as_str()))?;
        }
        return Ok((research_paper_get(conn, &existing_id)?, true));
    }

    let id = Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO paper (
            id, material_id, title, authors_json, abstract_text, year, venue,
            doi, arxiv_id, openalex_id, s2_id, url, pdf_url, is_open_access,
            citation_count, reference_count, bibtex_raw, read_status, rating,
            tags_json, tldr_json, repro_checklist_json, source_provider,
            created_at, updated_at, deleted_at
         ) VALUES (
            ?1, NULL, ?2, ?3, ?4, ?5, ?6,
            ?7, ?8, ?9, ?10, ?11, ?12, ?13,
            ?14, ?15, ?16, 'unread', 0,
            ?17, NULL, NULL, ?18,
            ?19, ?19, NULL
         )",
        params![
            id,
            title,
            serde_json::to_string(&authors)?,
            abstract_text,
            input.year,
            venue,
            doi,
            arxiv_id,
            openalex_id,
            s2_id,
            url,
            pdf_url,
            i64::from(is_open_access),
            citation_count,
            reference_count,
            bibtex_raw,
            serde_json::to_string(&tags)?,
            source_provider,
            now
        ],
    )?;

    if let Some(pid) = normalize_opt_str(input.project_id.as_deref()) {
        let role = input.role.unwrap_or(ProjectPaperRole::Related);
        research_project_add_paper(conn, &pid, &id, Some(role.as_str()))?;
    }

    Ok((research_paper_get(conn, &id)?, false))
}

pub fn research_paper_create(conn: &Connection, input: PaperCreateInput) -> AppResult<PaperView> {
    let (paper, _) = create_or_dedup_paper(conn, input)?;
    Ok(paper)
}

pub fn research_paper_update(conn: &Connection, input: PaperUpdateInput) -> AppResult<PaperView> {
    let existing = research_paper_get(conn, &input.id)?;
    let title = match input.title {
        Some(ref t) => {
            let trimmed = t.trim();
            if trimmed.is_empty() {
                return Err(AppError::invalid_input("Paper title cannot be empty"));
            }
            trimmed.to_string()
        }
        None => existing.title,
    };
    let authors = input
        .authors
        .map(clean_authors_list)
        .unwrap_or(existing.authors);
    let abstract_text = if input.abstract_text.is_some() {
        normalize_opt_str(input.abstract_text.as_deref())
    } else {
        existing.abstract_text
    };
    let year = input.year.or(existing.year);
    let venue = if input.venue.is_some() {
        normalize_opt_str(input.venue.as_deref())
    } else {
        existing.venue
    };
    let read_status = input.read_status.unwrap_or(existing.read_status);
    let rating = match input.rating {
        Some(r) => {
            if !(0..=5).contains(&r) {
                return Err(AppError::invalid_input(
                    "Paper rating must be between 0 and 5",
                ));
            }
            r
        }
        None => existing.rating,
    };
    let tags = input.tags.map(clean_string_list).unwrap_or(existing.tags);
    let tldr_json = if input.tldr_json.is_some() {
        normalize_opt_str(input.tldr_json.as_deref())
    } else {
        existing.tldr_json
    };
    let repro_checklist_json = if input.repro_checklist_json.is_some() {
        normalize_opt_str(input.repro_checklist_json.as_deref())
    } else {
        existing.repro_checklist_json
    };
    let now = now_millis();

    conn.execute(
        "UPDATE paper SET
            title = ?1,
            authors_json = ?2,
            abstract_text = ?3,
            year = ?4,
            venue = ?5,
            read_status = ?6,
            rating = ?7,
            tags_json = ?8,
            tldr_json = ?9,
            repro_checklist_json = ?10,
            updated_at = ?11
         WHERE id = ?12 AND deleted_at IS NULL",
        params![
            title,
            serde_json::to_string(&authors)?,
            abstract_text,
            year,
            venue,
            read_status.as_str(),
            rating,
            serde_json::to_string(&tags)?,
            tldr_json,
            repro_checklist_json,
            now,
            input.id
        ],
    )?;

    research_paper_get(conn, &input.id)
}

pub fn research_paper_delete(conn: &mut Connection, id: &str) -> AppResult<()> {
    let existing = research_paper_get(conn, id)?;
    let now = now_millis();

    let tx = conn.transaction()?;
    tx.execute(
        "UPDATE paper SET deleted_at = ?2, updated_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
        params![id, now],
    )?;
    tx.execute(
        "UPDATE paper_note SET deleted_at = ?2, updated_at = ?2 WHERE paper_id = ?1 AND deleted_at IS NULL",
        params![id, now],
    )?;
    tx.execute(
        "DELETE FROM research_project_paper WHERE paper_id = ?1",
        [id],
    )?;
    tx.execute(
        "DELETE FROM paper_citation_edge WHERE source_paper_id = ?1",
        [id],
    )?;
    tx.execute(
        "UPDATE paper_citation_edge SET target_paper_id = NULL WHERE target_paper_id = ?1",
        [id],
    )?;
    tx.commit()?;

    if let Some(ref mid) = existing.material_id {
        let should_delete_mat: bool = conn
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM material m
                    WHERE m.id = ?1 AND m.course_id = ?2 AND m.deleted_at IS NULL
                 ) AND NOT EXISTS(
                    SELECT 1 FROM paper p
                    WHERE p.material_id = ?1 AND p.deleted_at IS NULL
                 )",
                params![mid, RESEARCH_LIBRARY_COURSE_ID],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if should_delete_mat {
            let _ = materials::material_delete(conn, mid);
        }
    }

    Ok(())
}

pub fn research_paper_link_material(
    conn: &Connection,
    paper_id: &str,
    material_id: &str,
) -> AppResult<PaperView> {
    let _ = research_paper_get(conn, paper_id)?;
    let (mat, _) = materials::get_material(conn, material_id)?;
    let now = now_millis();
    conn.execute(
        "UPDATE paper SET material_id = ?1, updated_at = ?2 WHERE id = ?3 AND deleted_at IS NULL",
        params![mat.id, now, paper_id],
    )?;
    research_paper_get(conn, paper_id)
}

pub fn research_note_list(
    conn: &Connection,
    paper_id: &str,
    note_kind: Option<&str>,
) -> AppResult<Vec<PaperNoteView>> {
    let _ = research_paper_get(conn, paper_id)?;
    let mut sql = String::from(
        "SELECT id, paper_id, page_number, quote_text, content_md, note_kind, created_at, updated_at
         FROM paper_note
         WHERE paper_id = ?1 AND deleted_at IS NULL",
    );
    let mut bind: Vec<SqlValue> = vec![SqlValue::Text(paper_id.to_string())];
    if let Some(nk_raw) = note_kind.map(str::trim).filter(|s| !s.is_empty()) {
        let nk = PaperNoteKind::from_db(nk_raw)
            .ok_or_else(|| AppError::invalid_input(format!("Invalid paper note kind: {nk_raw}")))?;
        sql.push_str(" AND note_kind = ?");
        bind.push(SqlValue::Text(nk.as_str().to_string()));
    }
    sql.push_str(" ORDER BY page_number ASC, created_at ASC, id ASC");

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(bind), |r| {
        let kind_raw: String = r.get(5)?;
        Ok(PaperNoteView {
            id: r.get(0)?,
            paper_id: r.get(1)?,
            page_number: r.get(2)?,
            quote_text: r.get(3)?,
            content_md: r.get(4)?,
            note_kind: PaperNoteKind::from_db(&kind_raw).unwrap_or(PaperNoteKind::Insight),
            created_at: r.get(6)?,
            updated_at: r.get(7)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

fn research_note_get(conn: &Connection, id: &str) -> AppResult<PaperNoteView> {
    let row: Option<PaperNoteView> = conn
        .query_row(
            "SELECT id, paper_id, page_number, quote_text, content_md, note_kind, created_at, updated_at
             FROM paper_note
             WHERE id = ?1 AND deleted_at IS NULL",
            [id],
            |r| {
                let kind_raw: String = r.get(5)?;
                Ok(PaperNoteView {
                    id: r.get(0)?,
                    paper_id: r.get(1)?,
                    page_number: r.get(2)?,
                    quote_text: r.get(3)?,
                    content_md: r.get(4)?,
                    note_kind: PaperNoteKind::from_db(&kind_raw)
                        .unwrap_or(PaperNoteKind::Insight),
                    created_at: r.get(6)?,
                    updated_at: r.get(7)?,
                })
            },
        )
        .optional()?;
    row.ok_or_else(|| AppError::paper_note_not_found(id))
}

pub fn research_note_upsert(
    conn: &Connection,
    input: PaperNoteUpsertInput,
) -> AppResult<PaperNoteView> {
    let _ = research_paper_get(conn, &input.paper_id)?;
    let content_md = input.content_md.trim();
    if content_md.is_empty() {
        return Err(AppError::invalid_input("Paper note content cannot be empty"));
    }
    let page_number = input.page_number.unwrap_or(1).max(1);
    let quote_text = normalize_opt_str(input.quote_text.as_deref());
    let note_kind = input.note_kind.unwrap_or(PaperNoteKind::Insight);
    let now = now_millis();

    if let Some(id) = normalize_opt_str(input.id.as_deref()) {
        let changed = conn.execute(
            "UPDATE paper_note
             SET page_number = ?1, quote_text = ?2, content_md = ?3, note_kind = ?4, updated_at = ?5
             WHERE id = ?6 AND paper_id = ?7 AND deleted_at IS NULL",
            params![
                page_number,
                quote_text,
                content_md,
                note_kind.as_str(),
                now,
                id,
                input.paper_id
            ],
        )?;
        if changed == 0 {
            return Err(AppError::paper_note_not_found(&id));
        }
        research_note_get(conn, &id)
    } else {
        let id = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO paper_note (
                id, paper_id, page_number, quote_text, content_md, note_kind, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            params![
                id,
                input.paper_id,
                page_number,
                quote_text,
                content_md,
                note_kind.as_str(),
                now
            ],
        )?;
        research_note_get(conn, &id)
    }
}

pub fn research_note_delete(conn: &Connection, id: &str) -> AppResult<()> {
    let now = now_millis();
    let changed = conn.execute(
        "UPDATE paper_note SET deleted_at = ?2, updated_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
        params![id, now],
    )?;
    if changed == 0 {
        return Err(AppError::paper_note_not_found(id));
    }
    Ok(())
}

pub fn research_note_export_md(
    conn: &Connection,
    paper_id: &str,
    output_path: &str,
) -> AppResult<ExportResult> {
    let out_trimmed = output_path.trim();
    if out_trimmed.is_empty() {
        return Err(AppError::invalid_input("outputPath must not be empty"));
    }
    let path = PathBuf::from(out_trimmed);
    if path.is_dir() {
        return Err(AppError::invalid_input(format!(
            "outputPath must be a file path, got directory: {}",
            path.display()
        )));
    }

    let paper = research_paper_get(conn, paper_id)?;
    let notes = research_note_list(conn, paper_id, None)?;

    let mut md = format!("# {} — Research Notes\n\n", paper.title);
    if !paper.authors.is_empty() {
        md.push_str(&format!("- **Authors**: {}\n", paper.authors.join(", ")));
    }
    if let Some(year) = paper.year {
        md.push_str(&format!("- **Year**: {year}\n"));
    }
    if let Some(ref venue) = paper.venue {
        md.push_str(&format!("- **Venue**: {venue}\n"));
    }
    if let Some(ref doi) = paper.doi {
        md.push_str(&format!("- **DOI**: {doi}\n"));
    }
    md.push('\n');

    if notes.is_empty() {
        md.push_str("_No page notes recorded yet._\n");
    } else {
        for note in &notes {
            md.push_str(&format!(
                "## p.{} [{}]\n\n",
                note.page_number,
                note.note_kind.as_str()
            ));
            if let Some(ref q) = note.quote_text {
                for line in q.lines() {
                    md.push_str(&format!("> {line}\n"));
                }
                md.push('\n');
            }
            md.push_str(note.content_md.trim());
            md.push_str("\n\n");
        }
    }

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = md.as_bytes();
    std::fs::write(&path, bytes)?;

    Ok(ExportResult {
        output_path: path.to_string_lossy().to_string(),
        format: ExportFormat::Markdown,
        bytes_written: bytes.len() as u64,
        artifact_count: notes.len(),
        missing_citations: 0,
        warnings: Vec::new(),
    })
}

pub fn research_s2_key_status(secrets: &dyn SecretStore) -> AppResult<S2ApiKeyStatus> {
    let has_key = secrets
        .get(S2_API_KEY_SECRET_NAME)?
        .is_some_and(|v| !v.trim().is_empty());
    Ok(S2ApiKeyStatus { has_key })
}

pub fn research_s2_key_set(
    secrets: &dyn SecretStore,
    api_key: Option<String>,
) -> AppResult<S2ApiKeyStatus> {
    match api_key.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(key) => {
            secrets.set(S2_API_KEY_SECRET_NAME, key)?;
            Ok(S2ApiKeyStatus { has_key: true })
        }
        None => {
            secrets.delete(S2_API_KEY_SECRET_NAME)?;
            Ok(S2ApiKeyStatus { has_key: false })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_memory;

    #[test]
    fn extract_arxiv_id_from_url_ignores_non_arxiv_and_listing_urls() {
        assert_eq!(
            extract_arxiv_id_from_url(Some("https://arxiv.org/abs/1706.03762v7")).as_deref(),
            Some("1706.03762")
        );
        assert_eq!(
            extract_arxiv_id_from_url(Some("http://arxiv.org/pdf/2104.09864.pdf")).as_deref(),
            Some("2104.09864")
        );
        assert_eq!(
            extract_arxiv_id_from_url(Some("arXiv:2305.10601V2")).as_deref(),
            Some("2305.10601")
        );
        assert_eq!(
            extract_arxiv_id_from_url(Some("https://ieeexplore.ieee.org/document/9999999")),
            None
        );
        assert_eq!(
            extract_arxiv_id_from_url(Some("https://arxiv.org/list/cs.CL/recent")),
            None
        );
        assert_eq!(
            extract_arxiv_id_from_url(Some("https://arxiv.org/abs/")),
            None
        );
    }

    #[test]
    fn research_paper_list_pagination_is_stable_across_in_place_updates() {
        let conn = open_memory().unwrap();
        let mut created_ids = Vec::new();
        for idx in 1..=25 {
            let p = research_paper_create(
                &conn,
                PaperCreateInput {
                    title: format!("Paged Stability Paper {idx:02}"),
                    year: Some(2024),
                    ..Default::default()
                },
            )
            .unwrap();
            // Space out created_at monotonically so page order is strictly deterministic.
            conn.execute(
                "UPDATE paper SET created_at = ?1, updated_at = ?1 WHERE id = ?2",
                params![1_700_000_000_000_i64 + idx * 1000, p.id],
            )
            .unwrap();
            created_ids.push(p.id);
        }

        let page1_before = research_paper_list(
            &conn,
            Some(PaperListFilter {
                limit: Some(20),
                offset: Some(0),
                ..Default::default()
            }),
        )
        .unwrap();
        let page2_before = research_paper_list(
            &conn,
            Some(PaperListFilter {
                limit: Some(20),
                offset: Some(20),
                ..Default::default()
            }),
        )
        .unwrap();
        assert_eq!(page1_before.total, 25);
        assert_eq!(page1_before.items.len(), 20);
        assert_eq!(page2_before.items.len(), 5);
        let page1_ids_before: Vec<String> =
            page1_before.items.iter().map(|p| p.id.clone()).collect();
        let page2_ids_before: Vec<String> =
            page2_before.items.iter().map(|p| p.id.clone()).collect();

        // Mutate a paper on Page 2 (changes updated_at to current wall-clock time).
        let target_id = page2_ids_before[2].clone();
        let updated = research_paper_update(
            &conn,
            PaperUpdateInput {
                id: target_id.clone(),
                read_status: Some(PaperReadStatus::Reading),
                rating: Some(5),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(updated.read_status, PaperReadStatus::Reading);
        assert_eq!(updated.rating, 5);

        let page1_after = research_paper_list(
            &conn,
            Some(PaperListFilter {
                limit: Some(20),
                offset: Some(0),
                ..Default::default()
            }),
        )
        .unwrap();
        let page2_after = research_paper_list(
            &conn,
            Some(PaperListFilter {
                limit: Some(20),
                offset: Some(20),
                ..Default::default()
            }),
        )
        .unwrap();
        let page1_ids_after: Vec<String> = page1_after.items.iter().map(|p| p.id.clone()).collect();
        let page2_ids_after: Vec<String> = page2_after.items.iter().map(|p| p.id.clone()).collect();

        assert_eq!(
            page1_ids_after, page1_ids_before,
            "mutating a Page 2 paper must not shift Page 1 items"
        );
        assert_eq!(
            page2_ids_after, page2_ids_before,
            "mutating a Page 2 paper must keep it in place on Page 2"
        );
        assert_eq!(page2_after.items[2].id, target_id);
        assert_eq!(page2_after.items[2].rating, 5);
        assert_eq!(page2_after.items[2].read_status, PaperReadStatus::Reading);
    }

    #[test]
    fn list_papers_unbounded_returns_all_project_and_library_papers_past_500_cap() {
        let conn = open_memory().unwrap();
        let proj = research_project_upsert(
            &conn,
            ResearchProjectInput {
                title: "Large Corpus Project".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        let now = now_millis();
        for idx in 1..=525 {
            let pid = format!("paper_unbounded_{idx:04}");
            conn.execute(
                "INSERT INTO paper (id, title, authors_json, year, created_at, updated_at)
                 VALUES (?1, ?2, '[\"Author\"]', 2024, ?3, ?3)",
                params![pid, format!("Unbounded Paper {idx}"), now + idx],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO research_project_paper (project_id, paper_id, role, added_at)
                 VALUES (?1, ?2, 'related', ?3)",
                params![&proj.id, pid, now + idx],
            )
            .unwrap();
        }

        let capped = research_paper_list(
            &conn,
            Some(PaperListFilter {
                project_id: Some(proj.id.clone()),
                limit: Some(1_000),
                ..Default::default()
            }),
        )
        .unwrap();
        assert_eq!(capped.items.len(), 500);
        assert_eq!(capped.total, 525);

        let all_proj = list_papers_unbounded(&conn, Some(&proj.id)).unwrap();
        assert_eq!(all_proj.len(), 525);
        let all_lib = list_papers_unbounded(&conn, None).unwrap();
        assert_eq!(all_lib.len(), 525);
    }

    #[test]
    fn batched_lookup_index_and_chunked_paper_note_loaders_scale_past_200_batch_boundary() {
        let conn = open_memory().unwrap();
        let proj = research_project_upsert(
            &conn,
            ResearchProjectInput {
                title: "Chunked Batch Hydration".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        let now = now_millis();
        let mut ids = Vec::with_capacity(435);
        for idx in 1..=435 {
            let pid = format!("p_batch_{idx:04}");
            let doi = format!("10.1000/batch.{idx}");
            let arxiv = format!("2401.{idx:05}");
            conn.execute(
                "INSERT INTO paper (id, title, authors_json, year, doi, arxiv_id, created_at, updated_at)
                 VALUES (?1, ?2, '[\"Ada\"]', 2025, ?3, ?4, ?5, ?5)",
                params![pid, format!("Batch Paper {idx}"), doi, arxiv, now + idx],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO research_project_paper (project_id, paper_id, role, added_at)
                 VALUES (?1, ?2, 'core', ?3)",
                params![&proj.id, pid, now + idx],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO paper_note (id, paper_id, page_number, content_md, note_kind, created_at, updated_at)
                 VALUES (?1, ?2, 1, ?3, 'insight', ?4, ?4)",
                params![format!("note_{idx:04}"), pid, format!("Note {idx}"), now + idx],
            )
            .unwrap();
            ids.push(pid);
        }

        let papers_map = load_papers_by_ids(&conn, &ids).unwrap();
        assert_eq!(papers_map.len(), 435);
        assert_eq!(papers_map["p_batch_0435"].project_ids, vec![proj.id]);

        let notes_map = load_notes_by_paper_ids(&conn, &ids).unwrap();
        assert_eq!(notes_map.len(), 435);
        assert_eq!(notes_map["p_batch_0201"][0].content_md, "Note 201");

        let lookup = LocalPaperLookupIndex::load(&conn).unwrap();
        assert_eq!(
            lookup
                .find(Some("https://doi.org/10.1000/BATCH.435"), None, None, None)
                .as_deref(),
            Some("p_batch_0435")
        );
        assert_eq!(
            lookup
                .find(None, Some("arXiv:2401.00205v2"), None, None)
                .as_deref(),
            Some("p_batch_0205")
        );
        assert_eq!(
            lookup
                .find(None, None, Some("  batch paper 399 "), Some(2025))
                .as_deref(),
            Some("p_batch_0399")
        );
        assert_eq!(lookup.find(None, None, Some("Batch Paper 399"), None), None);
    }
}

