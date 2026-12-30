pub mod annotations;
mod chapter_order;
pub(crate) use chapter_order::{generation_order, needs_chapter_title, sort_by_chapter};
pub mod bundle;
pub mod clipper;
pub mod import;
pub mod obsidian_sync;
pub(crate) mod review_pdf;
pub mod review_prepare;
pub(crate) mod review_source;
mod source_store;

use std::collections::{HashMap, HashSet};
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::{SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MaterialKind {
    Pdf,
    Pptx,
    Docx,
    Epub,
    Md,
    Txt,
    Ppt,
    Doc,
}

impl MaterialKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Pptx => "pptx",
            Self::Docx => "docx",
            Self::Epub => "epub",
            Self::Md => "md",
            Self::Txt => "txt",
            Self::Ppt => "ppt",
            Self::Doc => "doc",
        }
    }

    pub fn from_db(raw: &str) -> AppResult<Self> {
        match raw {
            "pdf" => Ok(Self::Pdf),
            "pptx" => Ok(Self::Pptx),
            "docx" => Ok(Self::Docx),
            "epub" => Ok(Self::Epub),
            "md" => Ok(Self::Md),
            "txt" => Ok(Self::Txt),
            "ppt" => Ok(Self::Ppt),
            "doc" => Ok(Self::Doc),
            other => Err(AppError::db(format!("Unknown material kind: {other}"))),
        }
    }

    pub fn from_extension(ext: &str) -> AppResult<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "pdf" => Ok(Self::Pdf),
            "pptx" => Ok(Self::Pptx),
            "docx" => Ok(Self::Docx),
            "epub" => Ok(Self::Epub),
            "md" | "markdown" => Ok(Self::Md),
            "txt" => Ok(Self::Txt),
            "ppt" => Ok(Self::Ppt),
            "doc" => Ok(Self::Doc),
            other => Err(AppError::unsupported_format(format!(
                "Unsupported file format: .{other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ParseStatus {
    Pending,
    Parsing,
    Ocr,
    Embedding,
    Ready,
    Failed,
}

impl ParseStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Parsing => "parsing",
            Self::Ocr => "ocr",
            Self::Embedding => "embedding",
            Self::Ready => "ready",
            Self::Failed => "failed",
        }
    }

    pub fn from_db(raw: &str) -> AppResult<Self> {
        match raw {
            "pending" => Ok(Self::Pending),
            "parsing" => Ok(Self::Parsing),
            "ocr" => Ok(Self::Ocr),
            "embedding" => Ok(Self::Embedding),
            "ready" => Ok(Self::Ready),
            "failed" => Ok(Self::Failed),
            other => Err(AppError::db(format!("Unknown parse status: {other}"))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Course {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub is_implicit: bool,
    pub material_count: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Material {
    pub id: String,
    pub course_id: String,
    pub kind: MaterialKind,
    pub title: String,
    pub file_path: String,
    pub sha256: String,
    pub page_count: i32,
    pub parse_status: ParseStatus,
    pub lang: Option<String>,
    pub vision_used: bool,
    pub vision_skipped_reason: Option<String>,
    pub warnings: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SectionNode {
    pub id: String,
    pub material_id: String,
    pub parent_id: Option<String>,
    pub ord: i64,
    pub level: i32,
    pub title: String,
    pub page_start: i32,
    pub page_end: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlideImage {
    pub page: i32,
    pub image_path: String,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaterialDetail {
    pub material: Material,
    pub sections: Vec<SectionNode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation_order: Option<Vec<usize>>,
    pub slide_images: Vec<SlideImage>,
    pub text_content: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase", rename_all_fields = "camelCase")]
pub enum ImportEvent {
    Progress {
        stage: String,
        done: u64,
        total: u64,
    },
    Deduplicated {
        material_id: String,
    },
    Warning {
        code: String,
        message: String,
    },
    Ready {
        material: Material,
    },
    Error {
        code: String,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StudyPlanInput {
    pub id: Option<String>,
    pub title: String,
    pub goal: Option<String>,
    pub deadline: Option<i64>,
    pub course_id: Option<String>,
    pub material_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StudyPlan {
    pub id: String,
    pub title: String,
    pub goal: Option<String>,
    pub deadline: Option<i64>,
    pub course_id: Option<String>,
    pub material_ids: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

fn map_course_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Course> {
    Ok(Course {
        id: row.get(0)?,
        title: row.get(1)?,
        description: row.get(2)?,
        is_implicit: row.get::<_, i64>(3)? != 0,
        material_count: row.get(4)?,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

pub(crate) fn get_course(conn: &Connection, id: &str) -> AppResult<Course> {
    let course: Option<Course> = conn
        .query_row(
            "SELECT c.id, c.title, c.description, c.is_implicit,
                    (SELECT COUNT(*) FROM material m WHERE m.course_id = c.id AND m.deleted_at IS NULL) AS material_count,
                    c.created_at, c.updated_at
             FROM course c
             WHERE c.id = ?1 AND c.deleted_at IS NULL AND c.is_implicit != 2",
            [id],
            map_course_row,
        )
        .optional()?;
    course.ok_or_else(|| AppError::course_not_found(id))
}

pub fn course_list(conn: &Connection, include_implicit: bool) -> AppResult<Vec<Course>> {
    let flag: i64 = if include_implicit { 1 } else { 0 };
    let mut stmt = conn.prepare(
        "SELECT c.id, c.title, c.description, c.is_implicit,
                (SELECT COUNT(*) FROM material m WHERE m.course_id = c.id AND m.deleted_at IS NULL) AS material_count,
                c.created_at, c.updated_at
         FROM course c
         WHERE c.deleted_at IS NULL
           AND c.is_implicit != 2
           AND (?1 = 1 OR c.is_implicit = 0)
         ORDER BY c.updated_at DESC, c.created_at DESC, c.id DESC",
    )?;
    let rows = stmt.query_map([flag], map_course_row)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

pub fn course_create(
    conn: &Connection,
    title: &str,
    description: Option<&str>,
) -> AppResult<Course> {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("Course title cannot be empty"));
    }
    let desc = description
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let id = Uuid::now_v7().to_string();
    let now = now_millis();

    conn.execute(
        "INSERT INTO course (id, title, description, is_implicit, created_at, updated_at)
         VALUES (?1, ?2, ?3, 0, ?4, ?4)",
        params![id, trimmed, desc, now],
    )?;

    get_course(conn, &id)
}

pub fn course_update(
    conn: &Connection,
    id: &str,
    title: &str,
    description: Option<&str>,
) -> AppResult<Course> {
    if id.trim() == crate::db::RESEARCH_LIBRARY_COURSE_ID {
        return Err(AppError::invalid_input(
            "Cannot modify system Research Library container",
        ));
    }
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("Course title cannot be empty"));
    }
    let desc = description
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let now = now_millis();

    let changed = conn.execute(
        "UPDATE course SET title = ?1, description = ?2, updated_at = ?3
         WHERE id = ?4 AND deleted_at IS NULL AND is_implicit != 2",
        params![trimmed, desc, now, id],
    )?;
    if changed == 0 {
        return Err(AppError::course_not_found(id));
    }

    get_course(conn, id)
}

pub fn course_delete(conn: &mut Connection, id: &str) -> AppResult<()> {
    if id.trim() == crate::db::RESEARCH_LIBRARY_COURSE_ID {
        return Err(AppError::invalid_input(
            "Cannot delete system Research Library container",
        ));
    }
    let _ = get_course(conn, id)?;
    let now = now_millis();
    let tx = conn.transaction()?;

    tx.execute(
        "DELETE FROM chunk_vec WHERE material_id IN (SELECT id FROM material WHERE course_id = ?1)",
        [id],
    )?;
    tx.execute(
        "DELETE FROM chunk WHERE material_id IN (SELECT id FROM material WHERE course_id = ?1)",
        [id],
    )?;
    tx.execute(
        "DELETE FROM plan_material WHERE material_id IN (SELECT id FROM material WHERE course_id = ?1)",
        [id],
    )?;
    tx.execute(
        "UPDATE study_plan SET course_id = NULL, updated_at = ?2 WHERE course_id = ?1 AND deleted_at IS NULL",
        params![id, now],
    )?;
    tx.execute(
        "UPDATE paper SET material_id = NULL, updated_at = ?2
         WHERE material_id IN (SELECT id FROM material WHERE course_id = ?1)
           AND deleted_at IS NULL",
        params![id, now],
    )?;
    tx.execute(
        "UPDATE material SET deleted_at = ?2, updated_at = ?2 WHERE course_id = ?1 AND deleted_at IS NULL",
        params![id, now],
    )?;
    tx.execute(
        "UPDATE course SET deleted_at = ?2, updated_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
        params![id, now],
    )?;

    let files = source_store::detach_deleted(&tx, None, Some(id))?;
    tx.commit()?;
    source_store::cleanup_deleted(conn, files);
    Ok(())
}

pub fn course_promote(
    conn: &Connection,
    course_id: &str,
    title: &str,
    description: Option<&str>,
) -> AppResult<Course> {
    if course_id.trim() == crate::db::RESEARCH_LIBRARY_COURSE_ID {
        return Err(AppError::invalid_input(
            "Cannot promote system Research Library container",
        ));
    }
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("Course title cannot be empty"));
    }
    let desc = description
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let now = now_millis();

    let changed = conn.execute(
        "UPDATE course SET is_implicit = 0, title = ?1, description = ?2, updated_at = ?3
         WHERE id = ?4 AND deleted_at IS NULL AND is_implicit != 2",
        params![trimmed, desc, now, course_id],
    )?;
    if changed == 0 {
        return Err(AppError::course_not_found(course_id));
    }

    get_course(conn, course_id)
}

pub(crate) fn row_to_material(row: &rusqlite::Row<'_>) -> rusqlite::Result<(Material, Option<String>)> {
    let id: String = row.get(0)?;
    let course_id: String = row.get(1)?;
    let kind_raw: String = row.get(2)?;
    let title: String = row.get(3)?;
    let file_path: String = row.get(4)?;
    let sha256: String = row.get(5)?;
    let page_count: i32 = row.get(6)?;
    let status_raw: String = row.get(7)?;
    let lang: Option<String> = row.get(8)?;
    let vision_used: i64 = row.get(9)?;
    let vision_skipped_reason: Option<String> = row.get(10)?;
    let warnings_json: String = row.get(11)?;
    let text_content: Option<String> = row.get(12)?;
    let created_at: i64 = row.get(13)?;
    let updated_at: i64 = row.get(14)?;

    let warnings: Vec<String> = serde_json::from_str(&warnings_json).unwrap_or_default();
    let kind = MaterialKind::from_db(&kind_raw).unwrap_or(MaterialKind::Txt);
    let parse_status = ParseStatus::from_db(&status_raw).unwrap_or(ParseStatus::Pending);

    Ok((
        Material {
            id,
            course_id,
            kind,
            title,
            file_path,
            sha256,
            page_count,
            parse_status,
            lang,
            vision_used: vision_used != 0,
            vision_skipped_reason,
            warnings,
            created_at,
            updated_at,
        },
        text_content,
    ))
}

fn row_to_material_summary(row: &rusqlite::Row<'_>) -> rusqlite::Result<Material> {
    let id: String = row.get(0)?;
    let course_id: String = row.get(1)?;
    let kind_raw: String = row.get(2)?;
    let title: String = row.get(3)?;
    let file_path: String = row.get(4)?;
    let sha256: String = row.get(5)?;
    let page_count: i32 = row.get(6)?;
    let status_raw: String = row.get(7)?;
    let lang: Option<String> = row.get(8)?;
    let vision_used: i64 = row.get(9)?;
    let vision_skipped_reason: Option<String> = row.get(10)?;
    let warnings_json: String = row.get(11)?;
    let created_at: i64 = row.get(12)?;
    let updated_at: i64 = row.get(13)?;

    let warnings: Vec<String> = serde_json::from_str(&warnings_json).unwrap_or_default();
    let kind = MaterialKind::from_db(&kind_raw).unwrap_or(MaterialKind::Txt);
    let parse_status = ParseStatus::from_db(&status_raw).unwrap_or(ParseStatus::Pending);

    Ok(Material {
        id,
        course_id,
        kind,
        title,
        file_path,
        sha256,
        page_count,
        parse_status,
        lang,
        vision_used: vision_used != 0,
        vision_skipped_reason,
        warnings,
        created_at,
        updated_at,
    })
}

pub(crate) fn get_material(conn: &Connection, id: &str) -> AppResult<(Material, Option<String>)> {
    let row: Option<(Material, Option<String>)> = conn
        .query_row(
            "SELECT m.id, m.course_id, m.kind, m.title, m.file_path, m.sha256, m.page_count,
                    m.parse_status, m.lang, m.vision_used, m.vision_skipped_reason, m.warnings_json,
                    m.text_content, m.created_at, m.updated_at
             FROM material m
             JOIN course c ON c.id = m.course_id
             WHERE m.id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL AND c.is_implicit != 2",
            [id],
            row_to_material,
        )
        .optional()?;
    row.ok_or_else(|| AppError::material_not_found(id))
}

const ACTIVE_MATERIAL_SUMMARY: &str =
    "SELECT m.id, m.course_id, m.kind, m.title, m.file_path, m.sha256, m.page_count,
            m.parse_status, m.lang, m.vision_used, m.vision_skipped_reason, m.warnings_json,
            m.created_at, m.updated_at
     FROM material m
     JOIN course c ON c.id = m.course_id
     WHERE m.deleted_at IS NULL AND c.deleted_at IS NULL AND c.is_implicit != 2";

pub fn material_list(
    conn: &Connection,
    course_id: Option<&str>,
    only_implicit: bool,
) -> AppResult<Vec<Material>> {
    let mut sql = String::from(ACTIVE_MATERIAL_SUMMARY);
    let mut bind: Vec<SqlValue> = Vec::new();
    let course_id = course_id.map(str::trim).filter(|s| !s.is_empty());
    if let Some(cid) = course_id {
        sql.push_str(" AND m.course_id = ?");
        bind.push(SqlValue::Text(cid.to_string()));
    }
    if only_implicit {
        sql.push_str(" AND c.is_implicit = 1");
    }
    let course_order = course_id.is_some() && !only_implicit;
    sql.push_str(if course_order {
        " ORDER BY m.created_at ASC, m.id ASC"
    } else {
        " ORDER BY m.created_at DESC, m.id DESC"
    });

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(bind), row_to_material_summary)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    if course_order {
        sort_by_chapter(&mut out, |m| &m.title);
    }
    Ok(out)
}

// The display name lives only in material.title. This marker distinguishes a
// manual rename from a title the parser or an external note may refresh.
fn manual_title_key(material_id: &str) -> String {
    format!("material.manual_title.{material_id}")
}

pub fn material_rename(
    conn: &mut Connection,
    material_id: &str,
    title: &str,
) -> AppResult<Material> {
    let id = material_id.trim();
    let title = title.trim();
    if id.is_empty() {
        return Err(AppError::invalid_input("Material ID cannot be empty"));
    }
    if title.is_empty()
        || title.chars().count() > 200
        || title
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Err(AppError::invalid_input(
            "Material title must be a single line of 1 to 200 characters",
        ));
    }

    let tx = conn.transaction()?;
    let mut material = tx
        .query_row(
            &format!("{ACTIVE_MATERIAL_SUMMARY} AND m.id = ?1"),
            [id],
            row_to_material_summary,
        )
        .optional()?
        .ok_or_else(|| AppError::material_not_found(id))?;
    if material.title == title {
        return Ok(material);
    }

    let now = now_millis();
    tx.execute(
        "UPDATE material SET title = ?1, updated_at = ?2 WHERE id = ?3",
        params![title, now, id],
    )?;
    tx.execute(
        "INSERT INTO kv (key, value, updated_at) VALUES (?1, 'true', ?2)
         ON CONFLICT(key) DO NOTHING",
        params![manual_title_key(id), now],
    )?;
    // Only a single-file container that still mirrors this document should
    // follow it. Never overwrite an independently named or shared course.
    tx.execute(
        "UPDATE course SET title = ?1, updated_at = ?2
         WHERE id = ?3 AND is_implicit = 1 AND title = ?4
           AND NOT EXISTS (SELECT 1 FROM material
                           WHERE course_id = ?3 AND id <> ?5 AND deleted_at IS NULL)",
        params![title, now, material.course_id, material.title, id],
    )?;
    tx.commit()?;
    material.title = title.to_owned();
    material.updated_at = now;
    Ok(material)
}

pub(crate) fn load_sections(conn: &Connection, id: &str) -> AppResult<Vec<SectionNode>> {
    let mut sec_stmt = conn.prepare(
        "SELECT id, material_id, parent_id, ord, level, title, page_start, page_end
         FROM section
         WHERE material_id = ?1
         ORDER BY ord ASC, page_start ASC, level ASC, id ASC",
    )?;
    let sec_rows = sec_stmt.query_map([id], |r| {
        Ok(SectionNode {
            id: r.get(0)?,
            material_id: r.get(1)?,
            parent_id: r.get(2)?,
            ord: r.get(3)?,
            level: r.get(4)?,
            title: r.get(5)?,
            page_start: r.get(6)?,
            page_end: r.get(7)?,
        })
    })?;
    Ok(sec_rows.collect::<Result<_, _>>()?)
}

pub fn material_get(conn: &Connection, id: &str) -> AppResult<MaterialDetail> {
    let (material, text_content) = get_material(conn, id)?;
    let sections = load_sections(conn, id)?;

    let mut slide_stmt = conn.prepare(
        "SELECT page, image_path, notes
         FROM material_slide
         WHERE material_id = ?1
         ORDER BY page ASC",
    )?;
    let slide_rows = slide_stmt.query_map([id], |r| {
        Ok(SlideImage {
            page: r.get(0)?,
            image_path: r.get(1)?,
            notes: r.get(2)?,
        })
    })?;
    let mut slide_images = Vec::new();
    for r in slide_rows {
        slide_images.push(r?);
    }

    Ok(MaterialDetail {
        material,
        generation_order: generation_order(&sections),
        sections,
        slide_images,
        text_content,
    })
}

// Never infer ownership from the name of a directory on another workspace.
fn managed_path(root: &Path, path: &Path) -> bool {
    let (Ok(root), Ok(path)) = (root.canonicalize(), path.canonicalize()) else {
        return false;
    };
    path != root && path.starts_with(root)
}

fn managed_slide(root: &Path, path: &Path) -> bool {
    let (Ok(root), Ok(path)) = (root.canonicalize(), path.canonicalize()) else { return false };
    path.starts_with(root) && path.parent().and_then(Path::file_name).is_some_and(|s| s == "slides")
}

// Mirrors tasks::repo::ARTIFACT_MATERIAL_VISIBLE for a live implicit course.
// A published guide can outlive its original file, even when a different
// material was the last one removed from this container.
fn has_published_review(conn: &Connection, course_id: &str) -> AppResult<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM artifact a
            JOIN rs_review_version v ON v.artifact_id=a.id AND v.task_id IS a.task_id
            LEFT JOIN material m ON m.id=a.material_id
            LEFT JOIN study_plan sp ON sp.id=a.plan_id
            WHERE a.course_id=?1 AND a.deleted_at IS NULL AND v.kind='general'
              AND a.stage='review' AND a.output_type='document' AND a.skill_id='ks.review.study-guide'
              AND (a.material_id IS NULL OR m.course_id=a.course_id)
              AND (a.plan_id IS NULL OR (sp.id IS NOT NULL AND sp.deleted_at IS NULL
                   AND (sp.course_id IS NULL OR sp.course_id=a.course_id)))
        )",
        [course_id],
        |r| r.get(0),
    )?)
}

pub fn material_delete(conn: &mut Connection, id: &str) -> AppResult<()> {
    let (mat, _) = get_material(conn, id)?;
    let now = now_millis();
    let tx = conn.transaction()?;

    let mut slide_paths: Vec<String> = Vec::new();
    {
        let mut stmt = tx.prepare("SELECT image_path FROM material_slide WHERE material_id = ?1")?;
        for r in stmt.query_map([id], |r| r.get::<_, String>(0))? {
            slide_paths.push(r?);
        }
    }
    let cache_slides_json: Option<String> = tx
        .query_row(
            "SELECT slides_json FROM material_cache WHERE sha256 = ?1",
            [&mat.sha256],
            |r| r.get(0),
        )
        .optional()?;
    let shared_file_refs: i64 = tx.query_row(
        "SELECT COUNT(*) FROM material WHERE file_path = ?1 AND id != ?2 AND deleted_at IS NULL",
        params![&mat.file_path, id],
        |r| r.get(0),
    )?;

    tx.execute("DELETE FROM chunk_vec WHERE material_id = ?1", [id])?;
    tx.execute("DELETE FROM chunk WHERE material_id = ?1", [id])?;
    tx.execute("DELETE FROM material_slide WHERE material_id = ?1", [id])?;
    tx.execute("DELETE FROM plan_material WHERE material_id = ?1", [id])?;
    tx.execute(
        "UPDATE paper SET material_id = NULL, updated_at = ?2 WHERE material_id = ?1 AND deleted_at IS NULL",
        params![id, now],
    )?;
    tx.execute(
        "UPDATE material SET deleted_at = ?2, updated_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
        params![id, now],
    )?;

    let is_implicit: Option<i64> = tx
        .query_row(
            "SELECT is_implicit FROM course WHERE id = ?1 AND deleted_at IS NULL",
            [&mat.course_id],
            |r| r.get(0),
        )
        .optional()?;
    if is_implicit == Some(1) {
        let remaining: i64 = tx.query_row(
            "SELECT COUNT(*) FROM material WHERE course_id = ?1 AND deleted_at IS NULL",
            [&mat.course_id],
            |r| r.get(0),
        )?;
        if remaining == 0 && !has_published_review(&tx, &mat.course_id)? {
            tx.execute(
                "UPDATE study_plan SET course_id = NULL, updated_at = ?2 WHERE course_id = ?1 AND deleted_at IS NULL",
                params![&mat.course_id, now],
            )?;
            tx.execute(
                "UPDATE course SET deleted_at = ?2, updated_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
                params![&mat.course_id, now],
            )?;
        }
    }

    let files = source_store::detach_deleted(&tx, Some(id), None)?;
    tx.commit()?;
    source_store::cleanup_deleted(conn, files);

    // Clean up managed material copy & unreferenced slide/image assets under `materials/` outside transaction.
    let file_path = Path::new(&mat.file_path);
    let Some(data_dir) = conn
        .path()
        .filter(|p| !p.is_empty())
        .and_then(|p| Path::new(p).parent())
    else {
        return Ok(());
    };
    let root = data_dir.join("materials");
    if shared_file_refs == 0 {
        if file_path.is_file() && file_path.parent() == Some(&root) && managed_path(&root, file_path) {
            let _ = std::fs::remove_file(file_path);
        }
        let cached_slides = cache_slides_json
            .as_deref()
            .and_then(|s| serde_json::from_str::<Vec<serde_json::Value>>(s).ok())
            .unwrap_or_default();
        let cached_paths: std::collections::HashSet<&str> = cached_slides
            .iter()
            .filter_map(|slide| slide["image_path"].as_str())
            .collect();
        for sp in &slide_paths {
            let p = Path::new(sp);
            if !cached_paths.contains(sp.as_str()) && managed_slide(&root, p) {
                if p.is_file() {
                    let _ = std::fs::remove_file(p);
                }
                if let Some(sdir) = p.parent().filter(|d| managed_path(&root, d)) {
                    let _ = std::fs::remove_dir(sdir);
                    if let Some(adir) = sdir.parent().filter(|d| managed_path(&root, d)) {
                        let _ = std::fs::remove_dir(adir);
                    }
                }
            }
        }
        let sibling_asset_dir = file_path.with_extension("");
        if sibling_asset_dir.is_dir() && managed_path(&root, &sibling_asset_dir) {
            let images_sub = sibling_asset_dir.join("images");
            if images_sub.is_dir() && managed_path(&root, &images_sub) {
                let _ = std::fs::remove_dir_all(&images_sub);
            }
            let slides_sub = sibling_asset_dir.join("slides");
            if slides_sub.is_dir() {
                let _ = std::fs::remove_dir(&slides_sub);
            }
            let _ = std::fs::remove_dir(&sibling_asset_dir);
        }
    }

    Ok(())
}

pub fn recover_interrupted_imports(conn: &Connection) -> AppResult<usize> {
    let mut stmt = conn.prepare(
        "SELECT id, warnings_json
         FROM material
         WHERE deleted_at IS NULL
           AND course_id IN (SELECT id FROM course WHERE is_implicit != 2 AND deleted_at IS NULL)
           AND parse_status IN ('pending', 'parsing', 'ocr', 'embedding')",
    )?;
    let stale: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;

    if stale.is_empty() {
        return Ok(0);
    }

    let now = now_millis();
    for (id, raw_warnings) in &stale {
        let mut warnings: Vec<String> = serde_json::from_str(raw_warnings).unwrap_or_default();
        if !warnings.iter().any(|w| w == "import_interrupted") {
            warnings.push("import_interrupted".to_string());
        }
        let warnings_json = serde_json::to_string(&warnings)?;
        conn.execute(
            "UPDATE material
             SET parse_status = 'failed', warnings_json = ?2, updated_at = ?3
             WHERE id = ?1 AND deleted_at IS NULL",
            params![id, warnings_json, now],
        )?;
    }

    Ok(stale.len())
}

fn update_course_id_batched(
    tx: &rusqlite::Transaction<'_>,
    table: &str,
    ids: &[String],
    target_course_id: &str,
    now: i64,
) -> AppResult<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let prefix = match table {
        "knowledge_point" => "UPDATE knowledge_point SET course_id = ?1, updated_at = ?2 WHERE deleted_at IS NULL AND id IN (",
        "artifact" => "UPDATE artifact SET course_id = ?1, updated_at = ?2 WHERE deleted_at IS NULL AND id IN (",
        "question" => "UPDATE question SET course_id = ?1, updated_at = ?2 WHERE deleted_at IS NULL AND id IN (",
        "mistake" => "UPDATE mistake SET course_id = ?1, updated_at = ?2 WHERE deleted_at IS NULL AND id IN (",
        "flashcard" => "UPDATE flashcard SET course_id = ?1, updated_at = ?2 WHERE deleted_at IS NULL AND id IN (",
        "review_card" => "UPDATE review_card SET course_id = ?1, updated_at = ?2 WHERE deleted_at IS NULL AND id IN (",
        "plan_daily_task" => "UPDATE plan_daily_task SET course_id = ?1, updated_at = ?2 WHERE completed = 0 AND deleted_at IS NULL AND id IN (",
        other => return Err(AppError::db(format!("Unsupported course migration table: {other}"))),
    };
    for batch in ids.chunks(400) {
        let placeholders: Vec<String> = (0..batch.len()).map(|i| format!("?{}", i + 3)).collect();
        let sql = format!("{prefix}{})", placeholders.join(", "));
        let mut bind: Vec<SqlValue> = Vec::with_capacity(batch.len() + 2);
        bind.push(SqlValue::Text(target_course_id.to_string()));
        bind.push(SqlValue::Integer(now));
        for id in batch {
            bind.push(SqlValue::Text(id.clone()));
        }
        tx.execute(&sql, params_from_iter(bind))?;
    }
    Ok(())
}

pub fn material_move_to_course(
    conn: &mut Connection,
    material_id: &str,
    target_course_id: &str,
) -> AppResult<Material> {
    let tx = conn.transaction()?;
    let result = move_in_tx(&tx, material_id, target_course_id)?;
    tx.commit()?;
    Ok(result)
}

// Read the original task and plan bindings while the material itself is
// already in the destination. Other source materials distinguish legacy
// plan-level rows from rows attributable to this particular material.
fn plan_tasks_for_move(
    tx: &rusqlite::Transaction<'_>,
    source_course_id: &str,
    material_id: &str,
    moved_kps: &HashSet<String>,
    retiring: bool,
) -> AppResult<Vec<String>> {
    let mut stmt = tx.prepare(
        "SELECT t.id, t.kp_id, s.material_id, t.completed, s.completed_day IS NOT NULL,
                EXISTS(SELECT 1 FROM plan_material WHERE plan_id=p.id),
                EXISTS(SELECT 1 FROM plan_material WHERE plan_id=p.id AND material_id=?2),
                EXISTS(SELECT 1 FROM plan_material pm JOIN material m ON m.id=pm.material_id
                       WHERE pm.plan_id=p.id AND m.course_id=?1 AND m.deleted_at IS NULL)
         FROM plan_daily_task t
         JOIN study_plan p ON p.id=t.plan_id AND p.deleted_at IS NULL
         LEFT JOIN rs_task_slot s ON s.task_id=t.id
         WHERE t.course_id=?1 AND t.deleted_at IS NULL",
    )?;
    let mut rows = stmt.query(params![source_course_id, material_id])?;
    let mut moving = Vec::new();
    let conflict = || AppError::new("review_move_conflict", "");
    while let Some(row) = rows.next()? {
        if row.get::<_, bool>(3)? || row.get::<_, bool>(4)? {
            // Scheduler visibility requires the historical course to remain live.
            if retiring {
                return Err(conflict());
            }
            continue;
        }
        let kp = row
            .get::<_, Option<String>>(1)?
            .map(|id| moved_kps.contains(&id));
        let slot = row
            .get::<_, Option<String>>(2)?
            .map(|id| id == material_id);
        let explicit = row.get::<_, bool>(5)?;
        let includes = row.get::<_, bool>(6)?;
        let other_source = row.get::<_, bool>(7)?;
        if matches!((kp, slot), (Some(a), Some(b)) if a != b) {
            return Err(conflict());
        }
        let exclusive = includes && !other_source;
        let should_move = slot.or(kp).unwrap_or(exclusive || retiring);
        if (should_move && explicit && !includes) || (!should_move && (exclusive || retiring)) {
            return Err(conflict());
        }
        if should_move {
            moving.push(row.get(0)?);
        }
    }
    Ok(moving)
}

// Check final plan bindings after the policy hook, explicit plan migration
// and any implicit course retirement. A slot can have extra source plans.
fn validate_moved_plan_scopes(
    tx: &rusqlite::Transaction<'_>,
    task_ids: &[String],
    material_id: &str,
    target_course_id: &str,
) -> AppResult<()> {
    if task_ids.is_empty() {
        return Ok(());
    }
    let outside: bool = tx.query_row(
        "WITH managed AS (
             SELECT t.id, t.plan_id FROM plan_daily_task t
             JOIN rs_task_slot s ON s.task_id=t.id
             WHERE t.id IN (SELECT value FROM json_each(?1))
         ), sources(plan_id) AS (
             SELECT plan_id FROM managed
             UNION
             SELECT l.source_id FROM managed t JOIN rs_task_link l ON l.task_id=t.id
         )
         SELECT EXISTS(
             SELECT 1 FROM sources x WHERE NOT EXISTS(
                 SELECT 1 FROM study_plan p LEFT JOIN course c ON c.id=p.course_id
                 WHERE p.id=x.plan_id AND p.deleted_at IS NULL
                   AND (p.course_id IS NULL OR (c.deleted_at IS NULL AND c.is_implicit<>2))
                   AND (EXISTS(SELECT 1 FROM plan_material WHERE plan_id=p.id AND material_id=?2)
                        OR (p.course_id=?3 AND NOT EXISTS(
                            SELECT 1 FROM plan_material WHERE plan_id=p.id)))
             )
         )",
        params![serde_json::to_string(task_ids)?, material_id, target_course_id],
        |r| r.get(0),
    )?;
    if outside {
        return Err(AppError::new("review_move_conflict", ""));
    }
    Ok(())
}

fn move_in_tx(
    tx: &rusqlite::Transaction<'_>,
    material_id: &str,
    target_course_id: &str,
) -> AppResult<Material> {
    let (mat, _) = get_material(tx, material_id)?;
    let _ = get_course(tx, target_course_id)?;
    let source_course_id = mat.course_id.clone();

    if source_course_id == target_course_id {
        return Ok(mat);
    }

    let now = now_millis();

    let src_implicit: Option<i64> = tx
        .query_row(
            "SELECT is_implicit FROM course WHERE id = ?1 AND deleted_at IS NULL",
            [&source_course_id],
            |r| r.get(0),
        )
        .optional()?;

    tx.execute(
        "UPDATE material SET course_id = ?1, updated_at = ?2 WHERE id = ?3 AND deleted_at IS NULL",
        params![target_course_id, now, material_id],
    )?;
    tx.execute(
        "UPDATE course SET updated_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
        params![target_course_id, now],
    )?;

    let remaining: i64 = tx.query_row(
        "SELECT COUNT(*) FROM material WHERE course_id = ?1 AND deleted_at IS NULL",
        [&source_course_id],
        |r| r.get(0),
    )?;
    let is_sole_implicit = src_implicit == Some(1) && remaining == 0;

    // 1. Sections belonging to the moved material.
    let moved_section_set: HashSet<String> = {
        let mut stmt = tx.prepare("SELECT id FROM section WHERE material_id = ?1")?;
        let rows = stmt.query_map([material_id], |r| r.get::<_, String>(0))?;
        rows.collect::<Result<HashSet<_>, _>>()?
    };

    // 2. Knowledge points belonging exclusively to the moved material (or sole implicit course).
    let mut moved_kp_ids: Vec<String> = Vec::new();
    let mut moved_kp_set: HashSet<String> = HashSet::new();
    {
        let mut stmt = tx.prepare(
            "SELECT id, material_id, section_id
             FROM knowledge_point
             WHERE deleted_at IS NULL
               AND (material_id = ?1 OR course_id = ?2)",
        )?;
        let rows = stmt.query_map(params![material_id, &source_course_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?;
        for row in rows {
            let (id, kp_mat_id, kp_sec_id) = row?;
            let should_move = kp_mat_id.as_deref() == Some(material_id)
                || (kp_mat_id.is_none()
                    && (is_sole_implicit
                        || kp_sec_id
                            .as_ref()
                            .is_some_and(|sid| moved_section_set.contains(sid))));
            if should_move && moved_kp_set.insert(id.clone()) {
                moved_kp_ids.push(id);
            }
        }
    }

    // 3. Artifacts belonging exclusively to the moved material (or its sections / sole implicit course).
    let mut moved_artifact_ids: Vec<String> = Vec::new();
    {
        let mut art_stmt = tx.prepare(
            "SELECT id, material_id
             FROM artifact
             WHERE deleted_at IS NULL
               AND (
                 (material_id = ?1 AND course_id IS NOT NULL)
                 OR (course_id = ?2 AND material_id IS NULL)
               )",
        )?;
        let mut sec_stmt = tx.prepare(
            "SELECT s.material_id
             FROM artifact_section ars
             JOIN section s ON s.id = ars.section_id
             WHERE ars.artifact_id = ?1",
        )?;
        let rows = art_stmt.query_map(params![material_id, &source_course_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })?;
        for row in rows {
            let (aid, a_mat_id) = row?;
            let should_move = if a_mat_id.as_deref() == Some(material_id) || is_sole_implicit {
                true
            } else {
                let sec_mats: Vec<String> = sec_stmt
                    .query_map([&aid], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                !sec_mats.is_empty() && sec_mats.iter().all(|m| m == material_id)
            };
            if should_move {
                moved_artifact_ids.push(aid);
            }
        }
    }

    // 4. Questions belonging exclusively to the moved material / moved KPs.
    let mut moved_question_ids: Vec<String> = Vec::new();
    let mut moved_question_set: HashSet<String> = HashSet::new();
    {
        let mut q_stmt = tx.prepare(
            "SELECT id, material_id, section_id
             FROM question
             WHERE deleted_at IS NULL
               AND (material_id = ?1 OR course_id = ?2)",
        )?;
        let mut qk_stmt = tx.prepare(
            "SELECT qk.kp_id, kp.course_id, kp.deleted_at
             FROM question_kp qk
             LEFT JOIN knowledge_point kp ON kp.id = qk.kp_id
             WHERE qk.question_id = ?1",
        )?;
        let rows = q_stmt.query_map(params![material_id, &source_course_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?;
        for row in rows {
            let (qid, q_mat_id, q_sec_id) = row?;
            let should_move = if q_mat_id.as_deref() == Some(material_id) {
                true
            } else if q_mat_id.is_none() {
                if is_sole_implicit
                    || q_sec_id
                        .as_ref()
                        .is_some_and(|sid| moved_section_set.contains(sid))
                {
                    true
                } else {
                    let mut has_moved_kp = false;
                    let mut has_staying_kp = false;
                    let qk_rows = qk_stmt.query_map([&qid], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, Option<String>>(1)?,
                            r.get::<_, Option<i64>>(2)?,
                        ))
                    })?;
                    for qk_row in qk_rows {
                        let (kid, kcid, kdel) = qk_row?;
                        if moved_kp_set.contains(&kid) {
                            has_moved_kp = true;
                        } else if kdel.is_none()
                            && kcid.as_deref() == Some(source_course_id.as_str())
                        {
                            has_staying_kp = true;
                        }
                    }
                    has_moved_kp && !has_staying_kp
                }
            } else {
                false
            };
            if should_move && moved_question_set.insert(qid.clone()) {
                moved_question_ids.push(qid);
            }
        }
    }

    // 5. Mistakes tied to moved questions, moved KPs (when question_id IS NULL), or sole implicit course.
    let mut moved_mistake_ids: Vec<String> = Vec::new();
    let mut moved_mistake_set: HashSet<String> = HashSet::new();
    {
        let mut stmt = tx.prepare(
            "SELECT id, question_id, kp_id
             FROM mistake
             WHERE deleted_at IS NULL AND course_id = ?1",
        )?;
        let rows = stmt.query_map([&source_course_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?;
        for row in rows {
            let (mid, qid_opt, kid_opt) = row?;
            let should_move = is_sole_implicit
                || qid_opt
                    .as_ref()
                    .is_some_and(|qid| moved_question_set.contains(qid))
                || (qid_opt.is_none()
                    && kid_opt
                        .as_ref()
                        .is_some_and(|kid| moved_kp_set.contains(kid)));
            if should_move && moved_mistake_set.insert(mid.clone()) {
                moved_mistake_ids.push(mid);
            }
        }
    }

    // 5b. Variant questions linked to moved mistakes via mistake_variant (without staying KPs in source course).
    if !moved_mistake_set.is_empty() {
        let mut mv_stmt = tx.prepare(
            "SELECT mv.mistake_id, q.id
             FROM mistake_variant mv
             JOIN question q ON q.id = mv.question_id
             WHERE q.deleted_at IS NULL
               AND q.course_id = ?1
               AND q.material_id IS NULL",
        )?;
        let mut qk_stmt = tx.prepare(
            "SELECT qk.kp_id, kp.course_id, kp.deleted_at
             FROM question_kp qk
             LEFT JOIN knowledge_point kp ON kp.id = qk.kp_id
             WHERE qk.question_id = ?1",
        )?;
        let rows = mv_stmt.query_map([&source_course_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (mistake_id, qid) = row?;
            if !moved_mistake_set.contains(&mistake_id) || moved_question_set.contains(&qid) {
                continue;
            }
            let mut has_staying_kp = false;
            let qk_rows = qk_stmt.query_map([&qid], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                ))
            })?;
            for qk_row in qk_rows {
                let (kid, kcid, kdel) = qk_row?;
                if !moved_kp_set.contains(&kid)
                    && kdel.is_none()
                    && kcid.as_deref() == Some(source_course_id.as_str())
                {
                    has_staying_kp = true;
                    break;
                }
            }
            if !has_staying_kp && moved_question_set.insert(qid.clone()) {
                moved_question_ids.push(qid);
            }
        }
    }

    // 6. Flashcards tied directly to the file, moved KPs, their source task, or a sole implicit course.
    let mut moved_flashcard_ids: Vec<String> = Vec::new();
    let mut moved_flashcard_set: HashSet<String> = HashSet::new();
    {
        let mut task_scope_cache: HashMap<String, bool> = HashMap::new();
        let mut fc_stmt = tx.prepare(
            "SELECT id, kp_id, source_task_id, material_id
             FROM flashcard
             WHERE deleted_at IS NULL AND course_id = ?1",
        )?;
        let mut task_stmt = tx.prepare(
            "SELECT scope_kind, scope_id
             FROM task
             WHERE id = ?1 AND deleted_at IS NULL",
        )?;
        let rows = fc_stmt.query_map([&source_course_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })?;
        for row in rows {
            let (fc_id, kp_opt, task_opt, direct_material) = row?;
            let should_move = if is_sole_implicit
                || direct_material.as_deref() == Some(material_id)
                || kp_opt.as_ref().is_some_and(|kid| moved_kp_set.contains(kid))
            {
                true
            } else if kp_opt.is_none()
                && let Some(tid) = task_opt.as_deref()
            {
                if let Some(&cached) = task_scope_cache.get(tid) {
                    cached
                } else {
                    let matched = task_stmt
                        .query_row([tid], |r| {
                            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                        })
                        .optional()?
                        .is_some_and(|(sk, sid)| {
                            (sk == "material" && sid == material_id)
                                || (sk == "section" && moved_section_set.contains(&sid))
                        });
                    task_scope_cache.insert(tid.to_string(), matched);
                    matched
                }
            } else {
                false
            };
            if should_move && moved_flashcard_set.insert(fc_id.clone()) {
                moved_flashcard_ids.push(fc_id);
            }
        }
    }

    // 7. Review cards tied to moved KPs, moved flashcards, or sole implicit course.
    let mut moved_review_card_ids: Vec<String> = Vec::new();
    {
        let mut stmt = tx.prepare(
            "SELECT id, flashcard_id, kp_id
             FROM review_card
             WHERE deleted_at IS NULL AND course_id = ?1",
        )?;
        let rows = stmt.query_map([&source_course_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?;
        for row in rows {
            let (rc_id, fc_opt, kp_opt) = row?;
            let should_move = is_sole_implicit
                || kp_opt.as_ref().is_some_and(|kid| moved_kp_set.contains(kid))
                || fc_opt
                    .as_ref()
                    .is_some_and(|fid| moved_flashcard_set.contains(fid));
            if should_move {
                moved_review_card_ids.push(rc_id);
            }
        }
    }

    let moved_plan_task_ids = plan_tasks_for_move(
        tx,
        &source_course_id,
        material_id,
        &moved_kp_set,
        is_sole_implicit,
    )?;

    update_course_id_batched(tx, "knowledge_point", &moved_kp_ids, target_course_id, now)?;
    update_course_id_batched(tx, "artifact", &moved_artifact_ids, target_course_id, now)?;
    update_course_id_batched(tx, "question", &moved_question_ids, target_course_id, now)?;
    update_course_id_batched(tx, "mistake", &moved_mistake_ids, target_course_id, now)?;
    update_course_id_batched(tx, "flashcard", &moved_flashcard_ids, target_course_id, now)?;
    update_course_id_batched(
        tx,
        "review_card",
        &moved_review_card_ids,
        target_course_id,
        now,
    )?;
    update_course_id_batched(
        tx,
        "plan_daily_task",
        &moved_plan_task_ids,
        target_course_id,
        now,
    )?;

    crate::review_contract::on_material_reassigned(
        tx,
        material_id,
        &source_course_id,
        target_course_id,
        &moved_kp_ids,
        &moved_question_ids,
    )?;

    crate::review_contract::reassign_plan_slots(
        tx,
        material_id,
        &source_course_id,
        target_course_id,
        &moved_plan_task_ids,
        now,
    )?;

    // Keep the plan binding aligned with its daily tasks only when this
    // material is the entire explicit scope of a source-course plan.
    tx.execute(
        "UPDATE study_plan SET course_id = ?1, updated_at = ?2
         WHERE course_id = ?3 AND deleted_at IS NULL
           AND id IN (SELECT plan_id FROM plan_material WHERE material_id = ?4)
           AND NOT EXISTS (
               SELECT 1 FROM plan_material
               WHERE plan_id = study_plan.id AND material_id <> ?4
           )",
        params![target_course_id, now, &source_course_id, material_id],
    )?;

    if is_sole_implicit {
        tx.execute(
            "UPDATE study_plan SET course_id = NULL, updated_at = ?2 WHERE course_id = ?1 AND deleted_at IS NULL",
            params![&source_course_id, now],
        )?;
        let now_iso = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        tx.execute(
            "UPDATE tutor_session SET scope_id = ?2, updated_at = ?3 WHERE scope_type = 'course' AND scope_id = ?1",
            params![&source_course_id, target_course_id, now_iso],
        )?;
        tx.execute(
            "UPDATE course SET deleted_at = ?2, updated_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
            params![&source_course_id, now],
        )?;
    }

    validate_moved_plan_scopes(tx, &moved_plan_task_ids, material_id, target_course_id)?;
    let (updated, _) = get_material(tx, material_id)?;
    Ok(updated)
}

pub fn resolve_material_file_path(
    conn: &Connection,
    data_dir: &Path,
    id: &str,
) -> AppResult<std::path::PathBuf> {
    let raw_file_path: Option<String> = conn
        .query_row(
            "SELECT m.file_path
             FROM material m
             JOIN course c ON c.id = m.course_id
             WHERE m.id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL AND c.is_implicit != 2",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    let raw_file_path = raw_file_path.ok_or_else(|| AppError::material_not_found(id))?;
    let path = Path::new(&raw_file_path);
    let canonical_path = std::fs::canonicalize(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            AppError::file_not_found(&raw_file_path)
        } else {
            AppError::from(e)
        }
    })?;
    let materials_root = data_dir.join("materials");
    let canonical_root = std::fs::canonicalize(&materials_root).map_err(|_| {
        AppError::invalid_input(format!(
            "Material path '{raw_file_path}' is outside the materials directory"
        ))
    })?;
    if !canonical_path.starts_with(&canonical_root) {
        return Err(AppError::invalid_input(format!(
            "Material path '{raw_file_path}' is outside the materials directory"
        )));
    }
    if !canonical_path.is_file() {
        return Err(AppError::file_not_found(&raw_file_path));
    }
    Ok(canonical_path)
}

pub fn material_read_bytes(conn: &Connection, data_dir: &Path, id: &str) -> AppResult<Vec<u8>> {
    let canonical_path = resolve_material_file_path(conn, data_dir, id)?;
    Ok(std::fs::read(&canonical_path)?)
}

/// Resolves and validates the confined material path under `state.db_read()`, immediately
/// releases the read guard, and reads disk bytes outside the pool borrow.
pub fn material_read_bytes_from_state(
    state: &crate::state::AppState,
    id: &str,
) -> AppResult<Vec<u8>> {
    let canonical_path = {
        let conn = state.db_read()?;
        resolve_material_file_path(&conn, &state.data_dir, id)?
    };
    Ok(std::fs::read(&canonical_path)?)
}

pub fn resolve_material_slide_path(
    conn: &Connection,
    data_dir: &Path,
    material_id: &str,
    page: i32,
) -> AppResult<std::path::PathBuf> {
    let mat_exists: bool = conn
        .query_row(
            "SELECT EXISTS(
                SELECT 1
                FROM material m
                JOIN course c ON c.id = m.course_id
                WHERE m.id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL
             )",
            [material_id],
            |r| r.get::<_, i64>(0),
        )
        .map(|v| v != 0)?;
    if !mat_exists {
        return Err(AppError::material_not_found(material_id));
    }
    let image_path: Option<String> = conn
        .query_row(
            "SELECT image_path FROM material_slide WHERE material_id = ?1 AND page = ?2",
            params![material_id, page],
            |r| r.get(0),
        )
        .optional()?;
    let image_path = image_path.ok_or_else(|| {
        AppError::file_not_found(&format!("slide image for {material_id} page {page}"))
    })?;

    let path = Path::new(&image_path);
    let canonical_path = std::fs::canonicalize(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            AppError::file_not_found(&image_path)
        } else {
            AppError::from(e)
        }
    })?;
    let materials_root = data_dir.join("materials");
    let canonical_root = std::fs::canonicalize(&materials_root).map_err(|_| {
        AppError::invalid_input(format!(
            "Slide image path '{image_path}' is outside the materials directory"
        ))
    })?;
    if !canonical_path.starts_with(&canonical_root) {
        return Err(AppError::invalid_input(format!(
            "Slide image path '{image_path}' is outside the materials directory"
        )));
    }
    if !canonical_path.is_file() {
        return Err(AppError::file_not_found(&image_path));
    }
    Ok(canonical_path)
}

fn encode_slide_image_data_uri(canonical_path: &Path) -> AppResult<String> {
    let bytes = std::fs::read(canonical_path)?;
    let ext = canonical_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    let mime = match ext.as_deref() {
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        _ => "image/png",
    };
    Ok(format!("data:{mime};base64,{}", STANDARD.encode(&bytes)))
}

pub fn material_read_slide_image(
    conn: &Connection,
    data_dir: &Path,
    material_id: &str,
    page: i32,
) -> AppResult<String> {
    let canonical_path = resolve_material_slide_path(conn, data_dir, material_id, page)?;
    encode_slide_image_data_uri(&canonical_path)
}

/// Resolves and validates the confined slide path under `state.db_read()`, immediately
/// releases the read guard, and reads/encodes slide bytes outside the pool borrow.
pub fn material_read_slide_image_from_state(
    state: &crate::state::AppState,
    material_id: &str,
    page: i32,
) -> AppResult<String> {
    let canonical_path = {
        let conn = state.db_read()?;
        resolve_material_slide_path(&conn, &state.data_dir, material_id, page)?
    };
    encode_slide_image_data_uri(&canonical_path)
}

fn load_plan_material_ids(conn: &Connection, plan_id: &str) -> AppResult<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT pm.material_id
         FROM plan_material pm
         JOIN material m ON m.id = pm.material_id
         JOIN course c ON c.id = m.course_id
         WHERE pm.plan_id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL AND c.is_implicit != 2
         ORDER BY pm.ord ASC",
    )?;
    let rows = stmt.query_map([plan_id], |r| r.get::<_, String>(0))?;
    let mut ids = Vec::new();
    for r in rows {
        ids.push(r?);
    }
    Ok(ids)
}

type PlanRow = (
    String,
    String,
    Option<String>,
    Option<i64>,
    Option<String>,
    i64,
    i64,
);

fn get_plan(conn: &Connection, id: &str) -> AppResult<StudyPlan> {
    let row: Option<PlanRow> = conn
        .query_row(
            "SELECT id, title, goal, deadline, course_id, created_at, updated_at
             FROM study_plan
             WHERE id = ?1 AND deleted_at IS NULL
           AND NOT EXISTS (SELECT 1 FROM course c WHERE c.id = study_plan.course_id AND c.is_implicit = 2)",
            [id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .optional()?;

    let (id, title, goal, deadline, course_id, created_at, updated_at) =
        row.ok_or_else(|| AppError::plan_not_found(id))?;
    let material_ids = load_plan_material_ids(conn, &id)?;
    Ok(StudyPlan {
        id,
        title,
        goal,
        deadline,
        course_id,
        material_ids,
        created_at,
        updated_at,
    })
}

pub fn plan_list(conn: &Connection) -> AppResult<Vec<StudyPlan>> {
    let mut stmt = conn.prepare(
        "SELECT id, title, goal, deadline, course_id, created_at, updated_at
         FROM study_plan
         WHERE deleted_at IS NULL
           AND NOT EXISTS (SELECT 1 FROM course c WHERE c.id = study_plan.course_id AND c.is_implicit = 2)
         ORDER BY updated_at DESC, created_at DESC, id DESC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, Option<i64>>(3)?,
            r.get::<_, Option<String>>(4)?,
            r.get::<_, i64>(5)?,
            r.get::<_, i64>(6)?,
        ))
    })?;

    let mut out = Vec::new();
    for row in rows {
        let (id, title, goal, deadline, course_id, created_at, updated_at) = row?;
        let material_ids = load_plan_material_ids(conn, &id)?;
        out.push(StudyPlan {
            id,
            title,
            goal,
            deadline,
            course_id,
            material_ids,
            created_at,
            updated_at,
        });
    }
    Ok(out)
}

pub fn plan_upsert(conn: &mut Connection, input: StudyPlanInput) -> AppResult<StudyPlan> {
    let title = input.title.trim().to_string();
    if title.is_empty() {
        return Err(AppError::invalid_input("Study plan title cannot be empty"));
    }
    let goal = input
        .goal
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let course_id = input
        .course_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    if let Some(ref cid) = course_id {
        if cid == crate::db::RESEARCH_LIBRARY_COURSE_ID {
            return Err(AppError::invalid_input(
                "Cannot create study plans for system Research Library container",
            ));
        }
        let raw_implicit: Option<i64> = conn
            .query_row(
                "SELECT is_implicit FROM course WHERE id = ?1 AND deleted_at IS NULL",
                [cid],
                |r| r.get(0),
            )
            .optional()?;
        match raw_implicit {
            None => return Err(AppError::course_not_found(cid)),
            Some(2) => {
                return Err(AppError::invalid_input(
                    "Cannot create study plans for system Research Library container",
                ));
            }
            Some(_) => {}
        }
    }

    let mut seen = HashSet::new();
    let mut deduped_materials = Vec::with_capacity(input.material_ids.len());
    for mid in input.material_ids {
        let trimmed = mid.trim().to_string();
        if trimmed.is_empty() || !seen.insert(trimmed.clone()) {
            continue;
        }
        get_material(conn, &trimmed)?;
        deduped_materials.push(trimmed);
    }

    let now = now_millis();
    let existing_id = input
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let tx = conn.transaction()?;

    let plan_id = match existing_id {
        Some(id) => {
            let changed = tx.execute(
                "UPDATE study_plan SET title = ?1, goal = ?2, deadline = ?3, course_id = ?4, updated_at = ?5
                 WHERE id = ?6 AND deleted_at IS NULL",
                params![title, goal, input.deadline, course_id, now, id],
            )?;
            if changed == 0 {
                return Err(AppError::plan_not_found(&id));
            }
            id
        }
        None => {
            let id = Uuid::now_v7().to_string();
            tx.execute(
                "INSERT INTO study_plan (id, title, goal, deadline, course_id, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                params![id, title, goal, input.deadline, course_id, now],
            )?;
            id
        }
    };

    tx.execute("DELETE FROM plan_material WHERE plan_id = ?1", [&plan_id])?;
    for (ord, mid) in deduped_materials.iter().enumerate() {
        tx.execute(
            "INSERT INTO plan_material (plan_id, material_id, ord) VALUES (?1, ?2, ?3)",
            params![plan_id, mid, ord as i64],
        )?;
    }

    tx.commit()?;
    get_plan(conn, &plan_id)
}

pub fn plan_delete(conn: &mut Connection, id: &str) -> AppResult<()> {
    let now = now_millis();
    let tx = conn.transaction()?;
    let changed = tx.execute(
        "UPDATE study_plan SET deleted_at = ?2, updated_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
        params![id, now],
    )?;
    if changed == 0 {
        return Err(AppError::plan_not_found(id));
    }
    tx.execute("DELETE FROM plan_material WHERE plan_id = ?1", [id])?;
    tx.commit()?;
    Ok(())
}

const MAX_SCAN_DEPTH: usize = 4;
const MAX_SCAN_FILES: usize = 200;

fn natural_sort_key(s: &str) -> Vec<(bool, u64, String)> {
    let mut parts = Vec::new();
    let mut chars = s.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_ascii_digit() {
            let mut num = String::new();
            while let Some(&d) = chars.peek() {
                if d.is_ascii_digit() {
                    num.push(d);
                    chars.next();
                } else {
                    break;
                }
            }
            let parsed = num.parse::<u64>().unwrap_or(u64::MAX);
            parts.push((true, parsed, num));
        } else {
            let mut txt = String::new();
            while let Some(&ch) = chars.peek() {
                if !ch.is_ascii_digit() {
                    txt.extend(ch.to_lowercase());
                    chars.next();
                } else {
                    break;
                }
            }
            parts.push((false, 0, txt));
        }
    }
    parts
}

fn is_supported_material_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if name.starts_with('.') || name.starts_with("~$") {
        return false;
    }
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    MaterialKind::from_extension(ext).is_ok()
}

fn sort_import_paths(paths: &mut [std::path::PathBuf]) {
    paths.sort_by_cached_key(|p| {
        natural_sort_key(&p.file_name().unwrap_or_default().to_string_lossy())
    });
    sort_by_chapter(paths, |p| {
        p.file_name().and_then(|s| s.to_str()).unwrap_or_default()
    });
}

fn collect_materials_from_dir(
    dir: &Path,
    depth: usize,
    out: &mut Vec<std::path::PathBuf>,
) -> AppResult<()> {
    if depth > MAX_SCAN_DEPTH || out.len() >= MAX_SCAN_FILES {
        return Ok(());
    }
    let entries = std::fs::read_dir(dir)
        .map_err(|e| AppError::unknown(format!("Failed to read directory '{}': {e}", dir.display())))?;

    let mut files: Vec<std::path::PathBuf> = Vec::new();
    let mut subdirs: Vec<std::path::PathBuf> = Vec::new();

    for entry_res in entries {
        let Ok(entry) = entry_res else {
            continue;
        };
        let p = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&p) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        if meta.is_dir() {
            subdirs.push(p);
        } else if meta.is_file() && is_supported_material_file(&p) {
            files.push(p);
        }
    }

    sort_import_paths(&mut files);
    for f in files {
        if out.len() >= MAX_SCAN_FILES {
            return Ok(());
        }
        out.push(f);
    }

    sort_import_paths(&mut subdirs);
    for sub in subdirs {
        if out.len() >= MAX_SCAN_FILES {
            return Ok(());
        }
        collect_materials_from_dir(&sub, depth + 1, out)?;
    }

    Ok(())
}

/// Expands a mixed list of file paths and directories into naturally-sorted,
/// deduplicated supported learning material paths (up to depth 4 and 200 files).
pub fn material_scan_paths(paths: &[String]) -> AppResult<Vec<String>> {
    let mut results: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for raw in paths {
        if results.len() >= MAX_SCAN_FILES {
            break;
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let p = Path::new(trimmed);
        let Ok(meta) = std::fs::metadata(p) else {
            // Preserve non-existent file paths so material_import can surface file_not_found cleanly
            if seen.insert(trimmed.to_string()) {
                results.push(trimmed.to_string());
            }
            continue;
        };
        if meta.is_dir() {
            let mut found = Vec::new();
            collect_materials_from_dir(p, 0, &mut found)?;
            for item in found {
                if results.len() >= MAX_SCAN_FILES {
                    break;
                }
                let s = item.to_string_lossy().to_string();
                if seen.insert(s.clone()) {
                    results.push(s);
                }
            }
        } else if meta.is_file() && seen.insert(trimmed.to_string()) {
            results.push(trimmed.to_string());
        }
    }

    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_memory;
    use tempfile::tempdir;

    fn standalone_review(db: &Connection) {
        db.execute_batch(
            "INSERT INTO course(id,title,is_implicit,created_at,updated_at)
               VALUES('solo','Single file',1,1,1);
             INSERT INTO material(id,course_id,kind,title,file_path,sha256,page_count,parse_status,created_at,updated_at)
               VALUES('file','solo','pdf','Notes','notes.pdf','abc',1,'ready',1,1);
             INSERT INTO task(id,kind,scope_kind,scope_id,status,created_at,updated_at)
               VALUES('t','review_v1','material','file','completed',1,1);
             INSERT INTO artifact(id,course_id,material_id,task_id,skill_id,stage,output_type,title,content_md,out_lang,created_at,updated_at)
               VALUES('guide','solo','file','t','ks.review.study-guide','review','document','Guide','Published notes','en-US',1,1);
             INSERT INTO rs_review_version(artifact_id,task_id,kind,digest,source_json,created_at)
               VALUES('guide','t','general','digest','{}',1);",
        )
        .unwrap();
    }

    #[test]
    fn standalone_delete_keeps_published_text_but_removes_source_and_image() {
        use crate::tasks::{artifact_get, artifacts_list};
        use review_source::{ImageReq, image_get};
        use sha2::{Digest, Sha256};

        let dir = tempdir().unwrap();
        let root = dir.path();
        let mut db = crate::db::open_db(&root.join("knowstar.db")).unwrap();
        standalone_review(&db);
        let png = root.join("source.png");
        image::RgbImage::new(2, 2).save(&png).unwrap();
        let bytes = std::fs::read(&png).unwrap();
        let sha = format!("{:x}", Sha256::digest(&bytes));
        let rel = format!("materials/{}/figures/embedded/{sha}.png", Uuid::now_v7());
        std::fs::create_dir_all(root.join(&rel).parent().unwrap()).unwrap();
        std::fs::write(root.join(&rel), &bytes).unwrap();
        db.execute(
            "INSERT INTO rs_image VALUES('file','img',?1,?2,'image/png',?3)",
            params![sha, rel, bytes.len() as i64],
        )
        .unwrap();
        db.execute_batch(
            "INSERT INTO rs_source VALUES('file','v1',NULL,'abc','version',1,1,1);
             INSERT INTO rs_page VALUES('file','v1',1,1,'ready','source',NULL,'d','[]','[]');
             INSERT INTO rs_page_image VALUES('file','v1',1,0,'img','embedded');",
        )
        .unwrap();
        let image = || ImageReq {
            material_id: "file".into(),
            revision: "v1".into(),
            image_id: "img".into(),
        };
        image_get(&db, root, image()).unwrap();
        let guide = artifact_get(&db, "guide").unwrap();
        assert_eq!(guide.content_md, "Published notes");

        material_delete(&mut db, "file").unwrap();
        assert!(get_material(&db, "file").is_err());
        assert!(!root.join(rel).exists());
        assert_eq!(
            image_get(&db, root, image()).unwrap_err().code,
            "review_image_unavailable"
        );
        assert_eq!(artifact_get(&db, "guide").unwrap(), guide);
        assert_eq!(
            artifacts_list(&db, Some("solo"), None, None, Some("review")).unwrap(),
            vec![guide.summary]
        );
        course_delete(&mut db, "solo").unwrap();
        assert!(artifact_get(&db, "guide").is_err());
    }

    #[test]
    fn standalone_delete_last_file_preserves_review_bound_to_an_earlier_file() {
        let mut db = open_memory().unwrap();
        standalone_review(&db);
        db.execute_batch(
            "INSERT INTO material(id,course_id,kind,title,file_path,sha256,parse_status,created_at,updated_at)
               VALUES('last','solo','pdf','Last','last.pdf','xyz','ready',1,1);",
        )
        .unwrap();
        material_delete(&mut db, "file").unwrap();
        material_delete(&mut db, "last").unwrap();
        let guide = crate::tasks::artifact_get(&db, "guide").unwrap();
        assert_eq!(guide.summary.material_id.as_deref(), Some("file"));
    }

    #[test]
    fn standalone_delete_cleans_up_without_a_visible_review_version() {
        for invalid in [
            "DELETE FROM artifact",
            "DELETE FROM rs_review_version",
            "UPDATE artifact SET deleted_at=2",
            "UPDATE artifact SET stage='research'",
            "UPDATE artifact SET skill_id='ks.research.old'",
            "UPDATE rs_review_version SET task_id=NULL",
            "INSERT INTO course(id,title,is_implicit,created_at,updated_at) VALUES('other','Other',0,1,1);
             INSERT INTO material(id,course_id,kind,title,file_path,sha256,parse_status,created_at,updated_at)
               VALUES('elsewhere','other','pdf','Other','other.pdf','def','ready',1,1);
             UPDATE artifact SET material_id='elsewhere'",
        ] {
            let mut db = open_memory().unwrap();
            standalone_review(&db);
            db.execute_batch(invalid).unwrap();
            material_delete(&mut db, "file").unwrap();
            assert!(get_course(&db, "solo").is_err(), "{invalid}");
        }
    }

    #[test]
    fn import_event_serializes_with_camel_case_fields() {
        let ev = ImportEvent::Deduplicated {
            material_id: "m-123".to_string(),
        };
        let json: serde_json::Value = serde_json::to_value(ev).unwrap();
        assert_eq!(json["type"], "deduplicated");
        assert_eq!(json["materialId"], "m-123");

        let prog = ImportEvent::Progress {
            stage: "ocr".to_string(),
            done: 2,
            total: 5,
        };
        let pjson: serde_json::Value = serde_json::to_value(prog).unwrap();
        assert_eq!(pjson["type"], "progress");
        assert_eq!(pjson["stage"], "ocr");
        assert_eq!(pjson["done"], 2);
        assert_eq!(pjson["total"], 5);
    }

    #[test]
    fn course_promote_move_delete_and_plan_crud() {
        let mut conn = open_memory().unwrap();
        let dir = tempdir().unwrap();
        let m_id = Uuid::now_v7().to_string();
        let pdf_path = dir.path().join("materials").join("notes.pdf");
        std::fs::create_dir_all(pdf_path.parent().unwrap()).unwrap();
        std::fs::write(&pdf_path, b"%PDF-1.4 fake").unwrap();
        let slide_path = dir
            .path()
            .join("materials")
            .join(&m_id)
            .join("slides")
            .join("slide_1.png");
        std::fs::create_dir_all(slide_path.parent().unwrap()).unwrap();
        std::fs::write(&slide_path, b"\x89PNG\r\n\x1a\n").unwrap();

        let now = now_millis();
        let c_imp_id = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO course (id, title, is_implicit, created_at, updated_at) VALUES (?1, 'Temp', 1, ?2, ?2)",
            params![c_imp_id, now],
        )
        .unwrap();

        let target = course_create(&conn, "Linear Algebra", Some("MATH 201")).unwrap();
        assert!(!target.is_implicit);
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES (?1, ?2, 'pdf', 'notes', ?3, 'deadbeef', 1, 'ready', ?4, ?4)",
            params![m_id, c_imp_id, pdf_path.to_string_lossy().as_ref(), now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO material_slide (material_id, page, image_path, notes) VALUES (?1, 1, ?2, 'Slide note')",
            params![m_id, slide_path.to_string_lossy().as_ref()],
        )
        .unwrap();

        // Implicit course hidden by default
        assert_eq!(course_list(&conn, false).unwrap().len(), 1);
        assert_eq!(course_list(&conn, true).unwrap().len(), 2);
        assert_eq!(material_list(&conn, None, true).unwrap().len(), 1);

        // Read bytes & slide image
        assert_eq!(material_read_bytes(&conn, dir.path(), &m_id).unwrap(), b"%PDF-1.4 fake");
        let data_uri = material_read_slide_image(&conn, dir.path(), &m_id, 1).unwrap();
        assert!(data_uri.starts_with("data:image/png;base64,"));

        // Move material out of implicit course -> auto soft-deletes empty implicit course
        let moved = material_move_to_course(&mut conn, &m_id, &target.id).unwrap();
        assert_eq!(moved.course_id, target.id);
        assert_eq!(course_list(&conn, true).unwrap().len(), 1);
        assert_eq!(material_list(&conn, None, true).unwrap().len(), 0);

        // Study plan CRUD
        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Midterm Prep".to_string(),
                goal: Some("Finish chapters 1-3".to_string()),
                deadline: Some(now + 86_400_000),
                course_id: Some(target.id.clone()),
                material_ids: vec![m_id.clone(), m_id.clone()],
            },
        )
        .unwrap();
        assert_eq!(plan.material_ids, vec![m_id.clone()]);
        assert_eq!(plan_list(&conn).unwrap().len(), 1);

        let updated_plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: Some(plan.id.clone()),
                title: "Final Prep".to_string(),
                goal: None,
                deadline: None,
                course_id: None,
                material_ids: vec![m_id.clone()],
            },
        )
        .unwrap();
        assert_eq!(updated_plan.title, "Final Prep");

        plan_delete(&mut conn, &plan.id).unwrap();
        assert!(plan_list(&conn).unwrap().is_empty());

        // Promote a new implicit course
        let c_imp2 = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO course (id, title, is_implicit, created_at, updated_at) VALUES (?1, 'Draft', 1, ?2, ?2)",
            params![c_imp2, now],
        )
        .unwrap();
        let promoted = course_promote(&conn, &c_imp2, "Algorithms", None).unwrap();
        assert!(!promoted.is_implicit);
        assert_eq!(promoted.title, "Algorithms");

        // Delete target course cascades chunk cleanup + soft-delete
        course_delete(&mut conn, &target.id).unwrap();
        assert_eq!(
            material_get(&conn, &m_id).unwrap_err().code,
            "material_not_found"
        );
    }

    #[test]
    fn slide_image_rejects_paths_outside_materials_dir() {
        let conn = open_memory().unwrap();
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("materials")).unwrap();

        let outside = dir.path().join("outside_secret.txt");
        std::fs::write(&outside, b"secret-bytes").unwrap();
        let traversal = dir
            .path()
            .join("materials")
            .join("..")
            .join("outside_secret.txt");

        let course = course_create(&conn, "Security", None).unwrap();
        let now = now_millis();
        let m_id = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES (?1, ?2, 'pptx', 'Slides', '/tmp/s.pptx', 'sha-sec', 2, 'ready', ?3, ?3)",
            params![m_id, course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO material_slide (material_id, page, image_path, notes) VALUES (?1, 1, ?2, NULL)",
            params![m_id, outside.to_string_lossy().as_ref()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO material_slide (material_id, page, image_path, notes) VALUES (?1, 2, ?2, NULL)",
            params![m_id, traversal.to_string_lossy().as_ref()],
        )
        .unwrap();

        let err1 = material_read_slide_image(&conn, dir.path(), &m_id, 1).unwrap_err();
        assert_eq!(err1.code, "invalid_input");
        let err2 = material_read_slide_image(&conn, dir.path(), &m_id, 2).unwrap_err();
        assert_eq!(err2.code, "invalid_input");
    }

    #[test]
    fn material_rename_targets_one_id_and_keeps_files_and_search_hits() {
        let mut conn = open_memory().unwrap();
        let dir = tempdir().unwrap();
        let file = dir.path().join("original.pdf");
        std::fs::write(&file, b"source bytes").unwrap();
        let course = course_create(&conn, "Notes", None).unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('a', ?1, 'pdf', 'Notes', ?2, 'a-sha', 'ready', 1, 1),
                    ('b', ?1, 'pdf', '笔记', 'other.pdf', 'b-sha', 'ready', 2, 2)",
            params![course.id, file.to_string_lossy()],
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO section (id, material_id, ord, level, title, page_start, page_end)
             VALUES ('section', 'a', 1, 1, 'Chapter', 1, 1);
             INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, token_count)
             VALUES ('chunk', 'section', 'a', 1, 'eigenvalue', 1, 1, 1);",
        )
        .unwrap();
        let mut expected = material_get(&conn, "a").unwrap();
        let other = material_get(&conn, "b").unwrap();
        let renamed = material_rename(&mut conn, "a", "  笔记  ").unwrap();
        expected.material.title = "笔记".into();
        expected.material.updated_at = renamed.updated_at;
        assert_eq!(renamed, expected.material);
        assert_eq!(material_get(&conn, "a").unwrap(), expected);
        assert_eq!(material_get(&conn, "b").unwrap(), other);
        assert_eq!(get_course(&conn, &course.id).unwrap().title, "Notes");
        assert_eq!(std::fs::read(file).unwrap(), b"source bytes");
        let hit: String = conn
            .query_row(
                "SELECT c.id FROM chunk_fts JOIN chunk c ON c.rowid = chunk_fts.rowid
                 WHERE chunk_fts MATCH 'eigenvalue' AND c.material_id = 'a'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(hit, "chunk");
    }

    #[test]
    fn material_rename_validates_title_and_only_syncs_a_mirrored_single_file_course() {
        let mut conn = open_memory().unwrap();
        conn.execute_batch(
            "INSERT INTO course (id, title, is_implicit, created_at, updated_at)
             VALUES ('c', 'File', 1, 1, 1);
             INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('a', 'c', 'pdf', 'File', 'a.pdf', 'a-sha', 'ready', 1, 1);",
        )
        .unwrap();
        for title in ["  \n", "a\nb", "a\0b", "a\u{2028}b", &"字".repeat(201)] {
            assert_eq!(
                material_rename(&mut conn, "a", title).unwrap_err().code,
                "invalid_input"
            );
        }
        assert_eq!(material_get(&conn, "a").unwrap().material.title, "File");
        let title = "字".repeat(200);
        material_rename(&mut conn, "a", &title).unwrap();
        assert_eq!(get_course(&conn, "c").unwrap().title, title);
        course_update(&conn, "c", "Separate", None).unwrap();
        material_rename(&mut conn, "a", "New").unwrap();
        assert_eq!(get_course(&conn, "c").unwrap().title, "Separate");

        course_update(&conn, "c", "New", None).unwrap();
        conn.execute_batch(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('b', 'c', 'pdf', 'Other', 'b.pdf', 'b-sha', 'ready', 2, 2);",
        )
        .unwrap();
        material_rename(&mut conn, "a", "Shared").unwrap();
        assert_eq!(get_course(&conn, "c").unwrap().title, "New");
        conn.execute("UPDATE material SET deleted_at = 3 WHERE id = 'a'", [])
            .unwrap();
        assert_eq!(
            material_rename(&mut conn, "a", "Hidden").unwrap_err().code,
            "material_not_found"
        );
        conn.execute("UPDATE course SET deleted_at = 3 WHERE id = 'c'", [])
            .unwrap();
        for id in ["b", "missing"] {
            assert_eq!(
                material_rename(&mut conn, id, "Hidden").unwrap_err().code,
                "material_not_found"
            );
        }
    }

    #[test]
    fn material_list_treats_empty_course_id_as_unfiltered() {
        let conn = open_memory().unwrap();
        let course = course_create(&conn, "Physics", None).unwrap();
        let now = now_millis();
        let m_id = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES (?1, ?2, 'pdf', 'Optics', '/tmp/o.pdf', 'sha-opt', 1, 'ready', ?3, ?3)",
            params![m_id, course.id, now],
        )
        .unwrap();

        let all = material_list(&conn, None, false).unwrap();
        let empty = material_list(&conn, Some(""), false).unwrap();
        let spaces = material_list(&conn, Some("   "), false).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(empty, all);
        assert_eq!(spaces, all);
    }

    #[test]
    fn course_delete_clears_study_plan_course_id_and_allows_plan_upsert() {
        let mut conn = open_memory().unwrap();
        let c1 = course_create(&conn, "Course To Delete", None).unwrap();
        let now = now_millis();
        let m_id = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES (?1, ?2, 'pdf', 'Lecture 1', '/tmp/l1.pdf', 'sha-del-plan', 1, 'ready', ?3, ?3)",
            params![m_id, c1.id, now],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Linked Plan".to_string(),
                goal: Some("Review".to_string()),
                deadline: None,
                course_id: Some(c1.id.clone()),
                material_ids: vec![m_id],
            },
        )
        .unwrap();
        assert_eq!(plan.course_id.as_deref(), Some(c1.id.as_str()));
        assert_eq!(plan.material_ids.len(), 1);

        course_delete(&mut conn, &c1.id).unwrap();

        let plans = plan_list(&conn).unwrap();
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].course_id, None);
        assert!(plans[0].material_ids.is_empty());

        let updated = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: Some(plan.id),
                title: "Linked Plan Updated".to_string(),
                goal: None,
                deadline: None,
                course_id: plans[0].course_id.clone(),
                material_ids: vec![],
            },
        )
        .unwrap();
        assert_eq!(updated.title, "Linked Plan Updated");
        assert_eq!(updated.course_id, None);
    }

    #[test]
    fn material_read_bytes_enforces_canonical_materials_root_confinement() {
        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let now = now_millis();

        let mat_dir = dir.path().join("materials");
        std::fs::create_dir_all(&mat_dir).unwrap();
        let inside_file = mat_dir.join("valid.pdf");
        std::fs::write(&inside_file, b"%PDF-1.4 valid").unwrap();

        let outside_file = dir.path().join("outside_secret.txt");
        std::fs::write(&outside_file, b"TOP_SECRET_OUTSIDE").unwrap();

        let subdir = mat_dir.join("subdir");
        std::fs::create_dir_all(&subdir).unwrap();

        let course = course_create(&conn, "Security", None).unwrap();
        let m_inside = Uuid::now_v7().to_string();
        let m_outside = Uuid::now_v7().to_string();
        let m_missing = Uuid::now_v7().to_string();
        let m_dir = Uuid::now_v7().to_string();

        for (id, file_path, sha) in [
            (&m_inside, inside_file.to_string_lossy().to_string(), "sha-in"),
            (&m_outside, outside_file.to_string_lossy().to_string(), "sha-out"),
            (
                &m_missing,
                mat_dir.join("missing.pdf").to_string_lossy().to_string(),
                "sha-miss",
            ),
            (&m_dir, subdir.to_string_lossy().to_string(), "sha-dir"),
        ] {
            conn.execute(
                "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
                 VALUES (?1, ?2, 'pdf', 'Test', ?3, ?4, 1, 'ready', ?5, ?5)",
                params![id, course.id, file_path, sha, now],
            )
            .unwrap();
        }

        assert_eq!(
            material_read_bytes(&conn, dir.path(), &m_inside).unwrap(),
            b"%PDF-1.4 valid"
        );

        let err_out = material_read_bytes(&conn, dir.path(), &m_outside).unwrap_err();
        assert_eq!(err_out.code, "invalid_input");

        let err_miss = material_read_bytes(&conn, dir.path(), &m_missing).unwrap_err();
        assert_eq!(err_miss.code, "file_not_found");

        let err_dir = material_read_bytes(&conn, dir.path(), &m_dir).unwrap_err();
        assert_eq!(err_dir.code, "file_not_found");
    }

    #[test]
    fn move_standalone_material_to_course_migrates_all_learning_data() {
        let mut conn = open_memory().unwrap();
        let now = now_millis();
        let now_iso = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);

        let c_impl = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO course (id, title, is_implicit, created_at, updated_at) VALUES (?1, 'Standalone', 1, ?2, ?2)",
            params![&c_impl, now],
        )
        .unwrap();
        let target = course_create(&conn, "Target Course", Some("Explicit")).unwrap();

        let m_sf = Uuid::now_v7().to_string();
        let sec_sf = Uuid::now_v7().to_string();
        let ch_sf = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES (?1, ?2, 'pdf', 'Standalone.pdf', '/tmp/sf.pdf', 'sha-sf', 5, 'ready', ?3, ?3)",
            params![&m_sf, &c_impl, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES (?1, ?2, NULL, 0, 1, 'Intro', 1, 5)",
            params![&sec_sf, &m_sf],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, token_count)
             VALUES (?1, ?2, ?3, 0, 'Standalone chunk text', 1, 2, 10)",
            params![&ch_sf, &sec_sf, &m_sf],
        )
        .unwrap();

        let kp_sf = Uuid::now_v7().to_string();
        let kp_deleted = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, difficulty, importance, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'Eigenvalues', 'Summary', 2, 3, ?5, ?5)",
            params![&kp_sf, &c_impl, &m_sf, &sec_sf, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, difficulty, importance, created_at, updated_at, deleted_at)
             VALUES (?1, ?2, ?3, ?4, 'Deleted KP', 'Deleted', 1, 1, ?5, ?5, ?5)",
            params![&kp_deleted, &c_impl, &m_sf, &sec_sf, now],
        )
        .unwrap();

        let art_sf = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO artifact (id, course_id, material_id, skill_id, stage, output_type, title, content_md, out_lang, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'ks.learn.guide', 'learn', 'markdown', 'Guide', 'Body', 'en-US', ?4, ?4)",
            params![&art_sf, &c_impl, &m_sf, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifact_section (artifact_id, section_id, ord) VALUES (?1, ?2, 0)",
            params![&art_sf, &sec_sf],
        )
        .unwrap();

        let q_sf = Uuid::now_v7().to_string();
        let q_manual = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO question (id, course_id, material_id, section_id, source, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'ai', 'short_answer', 'basic', 'Define eigenvalue', '[]', 'Av=lv', ?5, ?5)",
            params![&q_sf, &c_impl, &m_sf, &sec_sf, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id, weight) VALUES (?1, ?2, 1.0)",
            params![&q_sf, &kp_sf],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, material_id, section_id, source, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES (?1, ?2, NULL, NULL, 'manual', 'short_answer', 'basic', 'Manual photo Q', '[]', 'Ans', ?3, ?3)",
            params![&q_manual, &c_impl, now],
        )
        .unwrap();

        let mistake_sf = Uuid::now_v7().to_string();
        let mistake_no_q = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO mistake (id, course_id, question_id, kp_id, status, error_type, stem, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'open', 'knowledge_gap', 'Define eigenvalue', ?5, ?5)",
            params![&mistake_sf, &c_impl, &q_sf, &kp_sf, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mistake (id, course_id, question_id, kp_id, status, error_type, stem, created_at, updated_at)
             VALUES (?1, ?2, NULL, ?3, 'open', 'knowledge_gap', 'No question mistake', ?4, ?4)",
            params![&mistake_no_q, &c_impl, &kp_sf, now],
        )
        .unwrap();

        let fc_sf = Uuid::now_v7().to_string();
        let rc_sf = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO flashcard (id, course_id, kp_id, front, back, tags_json, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'Front', 'Back', '[]', ?4, ?4)",
            params![&fc_sf, &c_impl, &kp_sf, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO review_card (id, course_id, flashcard_id, kp_id, front, back, state, due_at, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'Front', 'Back', 'new', ?5, ?5, ?5)",
            params![&rc_sf, &c_impl, &fc_sf, &kp_sf, now],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Standalone Plan".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(c_impl.clone()),
                material_ids: vec![m_sf.clone()],
            },
        )
        .unwrap();
        let pdt_sf = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO plan_daily_task (id, plan_id, course_id, kp_id, stage, title, scheduled_date, ord, completed, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'learn', 'Learn Eigenvalues', '2026-12-04', 0, 0, ?5, ?5)",
            params![&pdt_sf, &plan.id, &c_impl, &kp_sf, now],
        )
        .unwrap();

        let tutor_sess_id = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO tutor_session (id, title, scope_type, scope_id, created_at, updated_at)
             VALUES (?1, 'Implicit Course Tutor', 'course', ?2, ?3, ?3)",
            params![&tutor_sess_id, &c_impl, &now_iso],
        )
        .unwrap();

        // Execute move from implicit standalone course to explicit target course
        let moved = material_move_to_course(&mut conn, &m_sf, &target.id).unwrap();
        assert_eq!(moved.course_id, target.id);

        // Verify implicit course was soft-deleted
        let c_impl_del: Option<i64> = conn
            .query_row("SELECT deleted_at FROM course WHERE id = ?1", [&c_impl], |r| r.get(0))
            .unwrap();
        assert!(c_impl_del.is_some());

        // Soft-deleted KP must NOT be resurrected or migrated
        let kp_del_after: (String, Option<i64>) = conn
            .query_row(
                "SELECT course_id, deleted_at FROM knowledge_point WHERE id = ?1",
                [&kp_deleted],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(kp_del_after.0, c_impl);
        assert!(kp_del_after.1.is_some());

        // Verify 100% visibility across all read/detail endpoints
        let kps_mat = crate::tasks::knowledge_points_list(&conn, None, Some(&m_sf)).unwrap();
        assert_eq!(kps_mat.len(), 1);
        assert_eq!(kps_mat[0].course_id, target.id);
        let kps_course = crate::tasks::knowledge_points_list(&conn, Some(&target.id), None).unwrap();
        assert_eq!(kps_course.len(), 1);

        let arts = crate::tasks::artifacts_list(&conn, Some(&target.id), Some(&m_sf), None, None).unwrap();
        assert_eq!(arts.len(), 1);
        let art_detail = crate::tasks::artifact_get(&conn, &art_sf).unwrap();
        assert_eq!(art_detail.summary.course_id.as_deref(), Some(target.id.as_str()));

        let qs = crate::learning::questions_list_filtered(
            &conn,
            &crate::learning::QuestionListFilter {
                course_id: Some(target.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(qs.len(), 2);
        let q_detail = crate::learning::question_get(&conn, &q_sf).unwrap();
        assert_eq!(q_detail.course_id, target.id);

        let mistakes = crate::learning::mistakes_list(
            &conn,
            &crate::learning::MistakeListFilter {
                course_id: Some(target.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(mistakes.len(), 2);
        let m_detail = crate::learning::mistake_get(&conn, &mistake_sf).unwrap();
        assert_eq!(m_detail.course_id, target.id);

        let fcs = crate::learning::flashcards_list(&conn, Some(&target.id), None).unwrap();
        assert_eq!(fcs.len(), 1);
        assert_eq!(fcs[0].id, fc_sf);

        let due = crate::learning::review_due_cards(&conn, Some(&target.id), None, None, Some(true)).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].id, rc_sf);

        let graph = crate::learning::knowledge_graph_get(&conn, &target.id).unwrap();
        assert_eq!(graph.nodes.len(), 1);
        assert_eq!(graph.nodes[0].id, kp_sf);

        let prereq = crate::learning::preview_prereq_check(&conn, Some(&target.id), Some(&m_sf), None, None).unwrap();
        assert_eq!(prereq.target_kp_count, 1);

        let tasks = crate::learning::plan_daily_tasks_list(&conn, &plan.id).unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].course_id.as_deref(), Some(target.id.as_str()));

        let tutor_sessions = crate::tutor::tutor_session_list(&conn, Some("course"), Some(&target.id)).unwrap();
        assert_eq!(tutor_sessions.len(), 1);
        assert_eq!(tutor_sessions[0].id, tutor_sess_id);
    }

    #[test]
    fn move_explicit_course_material_preserves_shared_and_survives_source_delete() {
        let mut conn = open_memory().unwrap();
        let now = now_millis();

        let c1 = course_create(&conn, "Course 1", None).unwrap();
        let c2 = course_create(&conn, "Course 2", None).unwrap();

        let m1 = Uuid::now_v7().to_string();
        let m2 = Uuid::now_v7().to_string();
        let sec1 = Uuid::now_v7().to_string();
        let sec2 = Uuid::now_v7().to_string();
        for (mid, sid, title, sha) in [(&m1, &sec1, "M1.pdf", "s1"), (&m2, &sec2, "M2.pdf", "s2")] {
            conn.execute(
                "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
                 VALUES (?1, ?2, 'pdf', ?3, '/tmp/m.pdf', ?4, 3, 'ready', ?5, ?5)",
                params![mid, &c1.id, title, sha, now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
                 VALUES (?1, ?2, NULL, 0, 1, 'Sec', 1, 3)",
                params![sid, mid],
            )
            .unwrap();
        }

        let kp1 = Uuid::now_v7().to_string();
        let kp2 = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, difficulty, importance, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'KP1', 'S1', 2, 2, ?5, ?5)",
            params![&kp1, &c1.id, &m1, &sec1, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, difficulty, importance, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'KP2', 'S2', 2, 2, ?5, ?5)",
            params![&kp2, &c1.id, &m2, &sec2, now],
        )
        .unwrap();

        // Artifacts: M1 direct, M1 section-only (material_id NULL), M2 direct
        let art_m1 = Uuid::now_v7().to_string();
        let art_m1_sec = Uuid::now_v7().to_string();
        let art_m2 = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO artifact (id, course_id, material_id, skill_id, stage, output_type, title, content_md, out_lang, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'ks.learn.guide', 'learn', 'markdown', 'Art M1', 'B1', 'en-US', ?4, ?4)",
            params![&art_m1, &c1.id, &m1, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifact (id, course_id, material_id, skill_id, stage, output_type, title, content_md, out_lang, created_at, updated_at)
             VALUES (?1, ?2, NULL, 'ks.learn.guide', 'learn', 'markdown', 'Art M1 Sec', 'B1s', 'en-US', ?3, ?3)",
            params![&art_m1_sec, &c1.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifact_section (artifact_id, section_id, ord) VALUES (?1, ?2, 0)",
            params![&art_m1_sec, &sec1],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifact (id, course_id, material_id, skill_id, stage, output_type, title, content_md, out_lang, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'ks.learn.guide', 'learn', 'markdown', 'Art M2', 'B2', 'en-US', ?4, ?4)",
            params![&art_m2, &c1.id, &m2, now],
        )
        .unwrap();

        // Questions: Q_m1 (material_id=M1), Q_kp1 (material_id NULL, kp1 only), Q_shared (material_id NULL, kp1+kp2), Q_m2 (material_id=M2)
        let q_m1 = Uuid::now_v7().to_string();
        let q_kp1 = Uuid::now_v7().to_string();
        let q_shared = Uuid::now_v7().to_string();
        let q_m2 = Uuid::now_v7().to_string();
        for (qid, mid_opt, stem) in [
            (&q_m1, Some(m1.as_str()), "Q M1"),
            (&q_kp1, None, "Q KP1 only"),
            (&q_shared, None, "Q Shared"),
            (&q_m2, Some(m2.as_str()), "Q M2"),
        ] {
            conn.execute(
                "INSERT INTO question (id, course_id, material_id, source, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 'ai', 'short_answer', 'basic', ?4, '[]', 'Ans', ?5, ?5)",
                params![qid, &c1.id, mid_opt, stem, now],
            )
            .unwrap();
        }
        conn.execute("INSERT INTO question_kp (question_id, kp_id) VALUES (?1, ?2)", params![&q_m1, &kp1]).unwrap();
        conn.execute("INSERT INTO question_kp (question_id, kp_id) VALUES (?1, ?2)", params![&q_kp1, &kp1]).unwrap();
        conn.execute("INSERT INTO question_kp (question_id, kp_id) VALUES (?1, ?2)", params![&q_shared, &kp1]).unwrap();
        conn.execute("INSERT INTO question_kp (question_id, kp_id) VALUES (?1, ?2)", params![&q_shared, &kp2]).unwrap();
        conn.execute("INSERT INTO question_kp (question_id, kp_id) VALUES (?1, ?2)", params![&q_m2, &kp2]).unwrap();

        // Mistakes + variant
        let ms_m1 = Uuid::now_v7().to_string();
        let ms_shared = Uuid::now_v7().to_string();
        let q_var1 = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO mistake (id, course_id, question_id, kp_id, status, error_type, stem, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'open', 'knowledge_gap', 'Q M1', ?5, ?5)",
            params![&ms_m1, &c1.id, &q_m1, &kp1, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mistake (id, course_id, question_id, kp_id, status, error_type, stem, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'open', 'knowledge_gap', 'Q Shared', ?5, ?5)",
            params![&ms_shared, &c1.id, &q_shared, &kp1, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, material_id, source, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES (?1, ?2, NULL, 'variant', 'short_answer', 'basic', 'Variant for M1', '[]', 'Ans', ?3, ?3)",
            params![&q_var1, &c1.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mistake_variant (mistake_id, question_id, created_at) VALUES (?1, ?2, ?3)",
            params![&ms_m1, &q_var1, now],
        )
        .unwrap();

        // Task-scoped no-KP flashcard for M1 + KP-linked flashcards + review cards
        let task_m1 = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO task (id, kind, skill_id, scope_kind, scope_id, title, status, created_at, updated_at)
             VALUES (?1, 'skill', 'ks.review.flashcards', 'material', ?2, 'FC task', 'completed', ?3, ?3)",
            params![&task_m1, &m1, now],
        )
        .unwrap();
        let fc_m1 = Uuid::now_v7().to_string();
        let fc_m1_task = Uuid::now_v7().to_string();
        let fc_m2 = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO flashcard (id, course_id, kp_id, front, back, tags_json, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'F1', 'B1', '[]', ?4, ?4)",
            params![&fc_m1, &c1.id, &kp1, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO flashcard (id, course_id, kp_id, front, back, tags_json, source_task_id, created_at, updated_at)
             VALUES (?1, ?2, NULL, 'F1t', 'B1t', '[]', ?3, ?4, ?4)",
            params![&fc_m1_task, &c1.id, &task_m1, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO flashcard (id, course_id, kp_id, front, back, tags_json, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'F2', 'B2', '[]', ?4, ?4)",
            params![&fc_m2, &c1.id, &kp2, now],
        )
        .unwrap();

        let rc_m1 = Uuid::now_v7().to_string();
        let rc_m1_task = Uuid::now_v7().to_string();
        let rc_m2 = Uuid::now_v7().to_string();
        for (rc_id, fc_id, kp_opt, front) in [
            (&rc_m1, &fc_m1, Some(kp1.as_str()), "F1"),
            (&rc_m1_task, &fc_m1_task, None, "F1t"),
            (&rc_m2, &fc_m2, Some(kp2.as_str()), "F2"),
        ] {
            conn.execute(
                "INSERT INTO review_card (id, course_id, flashcard_id, kp_id, front, back, state, due_at, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'Back', 'new', ?6, ?6, ?6)",
                params![rc_id, &c1.id, fc_id, kp_opt, front, now],
            )
            .unwrap();
        }

        // Plan daily tasks for M1 and M2
        let plan_both = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Both Plan".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(c1.id.clone()),
                material_ids: vec![m1.clone(), m2.clone()],
            },
        )
        .unwrap();
        let pdt1 = Uuid::now_v7().to_string();
        let pdt2 = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO plan_daily_task (id, plan_id, course_id, kp_id, stage, title, scheduled_date, ord, completed, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'learn', 'Task 1', '2026-12-04', 0, 0, ?5, ?5)",
            params![&pdt1, &plan_both.id, &c1.id, &kp1, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO plan_daily_task (id, plan_id, course_id, kp_id, stage, title, scheduled_date, ord, completed, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'learn', 'Task 2', '2026-12-04', 1, 0, ?5, ?5)",
            params![&pdt2, &plan_both.id, &c1.id, &kp2, now],
        )
        .unwrap();

        // Same-course move is a safe no-op
        let noop = material_move_to_course(&mut conn, &m1, &c1.id).unwrap();
        assert_eq!(noop.course_id, c1.id);

        // Move M1 from C1 -> C2
        let moved = material_move_to_course(&mut conn, &m1, &c2.id).unwrap();
        assert_eq!(moved.course_id, c2.id);

        // Verify C2 has M1's exclusive entities, while C1 retains M2 + shared entities
        assert_eq!(crate::tasks::knowledge_points_list(&conn, Some(&c2.id), None).unwrap().len(), 1);
        assert_eq!(crate::tasks::knowledge_points_list(&conn, Some(&c1.id), None).unwrap().len(), 1);

        assert_eq!(crate::tasks::artifacts_list(&conn, Some(&c2.id), None, None, None).unwrap().len(), 2);
        assert_eq!(crate::tasks::artifacts_list(&conn, Some(&c1.id), None, None, None).unwrap().len(), 1);

        let c2_qs = crate::learning::questions_list_filtered(
            &conn,
            &crate::learning::QuestionListFilter {
                course_id: Some(c2.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(c2_qs.len(), 3); // q_m1, q_kp1, q_var1
        let c1_qs = crate::learning::questions_list_filtered(
            &conn,
            &crate::learning::QuestionListFilter {
                course_id: Some(c1.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(c1_qs.len(), 2); // q_shared, q_m2

        let c2_ms = crate::learning::mistakes_list(
            &conn,
            &crate::learning::MistakeListFilter {
                course_id: Some(c2.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(c2_ms.len(), 1);
        assert_eq!(c2_ms[0].id, ms_m1);
        let c1_ms = crate::learning::mistakes_list(
            &conn,
            &crate::learning::MistakeListFilter {
                course_id: Some(c1.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(c1_ms.len(), 1);
        assert_eq!(c1_ms[0].id, ms_shared);

        assert_eq!(crate::learning::flashcards_list(&conn, Some(&c2.id), None).unwrap().len(), 2);
        assert_eq!(crate::learning::flashcards_list(&conn, Some(&c1.id), None).unwrap().len(), 1);
        assert_eq!(crate::learning::review_due_cards(&conn, Some(&c2.id), None, None, Some(true)).unwrap().len(), 2);
        assert_eq!(crate::learning::review_due_cards(&conn, Some(&c1.id), None, None, Some(true)).unwrap().len(), 1);

        // Now delete C1 and verify M1's entities in C2 survive 100%
        course_delete(&mut conn, &c1.id).unwrap();

        assert_eq!(crate::tasks::knowledge_points_list(&conn, None, Some(&m1)).unwrap().len(), 1);
        assert_eq!(crate::tasks::artifacts_list(&conn, Some(&c2.id), None, None, None).unwrap().len(), 2);
        assert!(crate::tasks::artifact_get(&conn, &art_m1).is_ok());
        assert!(crate::tasks::artifact_get(&conn, &art_m1_sec).is_ok());
        assert_eq!(
            crate::learning::questions_list_filtered(
                &conn,
                &crate::learning::QuestionListFilter {
                    course_id: Some(c2.id.clone()),
                    ..Default::default()
                },
            )
            .unwrap()
            .len(),
            3
        );
        assert!(crate::learning::question_get(&conn, &q_m1).is_ok());
        assert!(crate::learning::question_get(&conn, &q_kp1).is_ok());
        assert!(crate::learning::question_get(&conn, &q_var1).is_ok());
        assert_eq!(
            crate::learning::mistakes_list(
                &conn,
                &crate::learning::MistakeListFilter {
                    course_id: Some(c2.id.clone()),
                    ..Default::default()
                },
            )
            .unwrap()
            .len(),
            1
        );
        assert!(crate::learning::mistake_get(&conn, &ms_m1).is_ok());
        assert_eq!(crate::learning::flashcards_list(&conn, Some(&c2.id), None).unwrap().len(), 2);
        assert_eq!(crate::learning::review_due_cards(&conn, Some(&c2.id), None, None, Some(true)).unwrap().len(), 2);
        assert_eq!(crate::learning::knowledge_graph_get(&conn, &c2.id).unwrap().nodes.len(), 1);
        assert_eq!(
            crate::learning::preview_prereq_check(&conn, Some(&c2.id), Some(&m1), None, None)
                .unwrap()
                .target_kp_count,
            1
        );
        // Only pdt1 survives on plan_both (pdt2 was in C1 and linked to M2)
        let surviving_tasks = crate::learning::plan_daily_tasks_list(&conn, &plan_both.id).unwrap();
        assert_eq!(surviving_tasks.len(), 1);
        assert_eq!(surviving_tasks[0].id, pdt1);
        assert_eq!(surviving_tasks[0].course_id.as_deref(), Some(c2.id.as_str()));
    }

    #[test]
    fn move_material_with_empty_kps_and_sections_succeeds() {
        let mut conn = open_memory().unwrap();
        let now = now_millis();
        let c1 = course_create(&conn, "C1", None).unwrap();
        let c2 = course_create(&conn, "C2", None).unwrap();
        let m_empty = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES (?1, ?2, 'txt', 'Empty.txt', '/tmp/e.txt', 'sha-e', 1, 'ready', ?3, ?3)",
            params![&m_empty, &c1.id, now],
        )
        .unwrap();

        let moved = material_move_to_course(&mut conn, &m_empty, &c2.id).unwrap();
        assert_eq!(moved.course_id, c2.id);
    }

    #[test]
    fn research_library_container_is_hidden_from_course_list_and_protected() {
        let mut conn = open_memory().unwrap();
        crate::db::ensure_research_library_course(&conn).unwrap();
        let now = now_millis();
        let real_course = course_create(&conn, "Linear Algebra", None).unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('mat_res_1', ?1, 'pdf', 'Paper.pdf', 'paper.pdf', 'sha_r1', 'ready', ?2, ?2),
                    ('mat_course_1', ?3, 'pdf', 'Notes.pdf', 'notes.pdf', 'sha_c1', 'ready', ?2, ?2)",
            params![
                crate::db::RESEARCH_LIBRARY_COURSE_ID,
                now,
                real_course.id
            ],
        )
        .unwrap();

        let explicit_courses = course_list(&conn, false).unwrap();
        assert_eq!(explicit_courses.len(), 1);
        assert_eq!(explicit_courses[0].id, real_course.id);
        let all_courses = course_list(&conn, true).unwrap();
        assert_eq!(all_courses.len(), 1);
        assert_eq!(all_courses[0].id, real_course.id);

        // Unfiltered material_list(None, false) and standalone material_list(None, true) must exclude __research_library__
        let unfiltered_mats = material_list(&conn, None, false).unwrap();
        assert_eq!(unfiltered_mats.len(), 1);
        assert_eq!(unfiltered_mats[0].id, "mat_course_1");
        assert!(material_list(&conn, None, true).unwrap().is_empty());

        let upd_err = course_update(
            &conn,
            crate::db::RESEARCH_LIBRARY_COURSE_ID,
            "Renamed",
            None,
        )
        .unwrap_err();
        assert_eq!(upd_err.code, "invalid_input");

        let del_err =
            course_delete(&mut conn, crate::db::RESEARCH_LIBRARY_COURSE_ID).unwrap_err();
        assert_eq!(del_err.code, "invalid_input");

        let prom_err = course_promote(
            &conn,
            crate::db::RESEARCH_LIBRARY_COURSE_ID,
            "Hijacked",
            None,
        )
        .unwrap_err();
        assert_eq!(prom_err.code, "invalid_input");

        let move_in_err = material_move_to_course(
            &mut conn,
            "mat_course_1",
            crate::db::RESEARCH_LIBRARY_COURSE_ID,
        )
        .unwrap_err();
        assert_eq!(move_in_err.code, "course_not_found");

        let move_out_err =
            material_move_to_course(&mut conn, "mat_res_1", &real_course.id).unwrap_err();
        assert_eq!(move_out_err.code, "material_not_found");

        let plan_course_err = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Illegal Research Plan".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(crate::db::RESEARCH_LIBRARY_COURSE_ID.to_string()),
                material_ids: vec![],
            },
        )
        .unwrap_err();
        assert_eq!(plan_course_err.code, "invalid_input");

        let plan_mat_err = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Illegal Research Material Plan".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(real_course.id),
                material_ids: vec!["mat_res_1".to_string()],
            },
        )
        .unwrap_err();
        assert_eq!(plan_mat_err.code, "material_not_found");
    }

    #[test]
    fn material_read_from_state_releases_lock_and_delete_cleans_managed_files() {
        use std::sync::{Arc, Mutex};
        use crate::llm::gateway::LlmGateway;
        use crate::secrets::MemoryStore;
        use crate::sidecar::SidecarManager;
        use crate::state::AppState;

        let dir = tempdir().unwrap();
        let materials_dir = dir.path().join("materials");
        let slides_dir = materials_dir.join("m_clean").join("slides");
        std::fs::create_dir_all(&slides_dir).unwrap();
        let pdf_file = materials_dir.join("m_clean.pdf");
        let slide_file = slides_dir.join("slide_1.png");
        std::fs::write(&pdf_file, b"%PDF-1.4 state read").unwrap();
        std::fs::write(&slide_file, b"\x89PNG\r\n\x1a\n").unwrap();

        let conn = crate::db::open_db(&dir.path().join("knowstar.db")).unwrap();
        let now = now_millis();
        let course = course_create(&conn, "State Read Course", None).unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, text_content, created_at, updated_at)
             VALUES ('m_clean', ?1, 'pdf', 'CleanDoc', ?2, 'sha-clean', 1, 'ready', 'huge body omitted from material_list', ?3, ?3)",
            params![course.id, pdf_file.to_string_lossy().as_ref(), now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO material_slide (material_id, page, image_path, notes) VALUES ('m_clean', 1, ?1, NULL)",
            [slide_file.to_string_lossy().as_ref()],
        )
        .unwrap();

        let http = crate::http_client();
        let state = AppState {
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
        };

        assert_eq!(
            material_read_bytes_from_state(&state, "m_clean").unwrap(),
            b"%PDF-1.4 state read"
        );
        let uri = material_read_slide_image_from_state(&state, "m_clean", 1).unwrap();
        assert!(uri.starts_with("data:image/png;base64,"));

        {
            let mut conn = state.db.lock().unwrap();
            let listed = material_list(&conn, Some(&course.id), false).unwrap();
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].id, "m_clean");
            material_delete(&mut conn, "m_clean").unwrap();
        }
        assert!(!pdf_file.exists(), "managed material file copy must be removed on material_delete");
        assert!(!slide_file.exists(), "unreferenced slide image must be removed on material_delete");
    }

    #[test]
    fn chapter_order_applies_to_folder_import_before_generation() {
        let dir = tempdir().unwrap();
        for name in ["第十章.pdf", "第三章.pdf", "第二章.pdf"] {
            std::fs::write(dir.path().join(name), b"pdf").unwrap();
        }
        let files = material_scan_paths(&[dir.path().to_string_lossy().to_string()]).unwrap();
        assert!(files[0].ends_with("第二章.pdf"));
        assert!(files[1].ends_with("第三章.pdf"));
        assert!(files[2].ends_with("第十章.pdf"));
    }

    #[test]
    fn material_scan_paths_expands_directories_in_natural_order_and_skips_lock_files() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("Lecture 10.pptx"), b"p10").unwrap();
        std::fs::write(root.join("Lecture 2.pptx"), b"p2").unwrap();
        std::fs::write(root.join("Lecture 1.pdf"), b"p1").unwrap();
        std::fs::write(root.join("~$Lecture 2.pptx"), b"lock").unwrap();
        std::fs::write(root.join("ignore.zip"), b"zip").unwrap();
        let sub = root.join("Week2");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("notes.md"), b"# notes").unwrap();
        let hidden = root.join(".hidden");
        std::fs::create_dir_all(&hidden).unwrap();
        std::fs::write(hidden.join("secret.pdf"), b"hidden").unwrap();

        let scanned = material_scan_paths(&[root.to_string_lossy().to_string()]).unwrap();
        let names: Vec<String> = scanned
            .iter()
            .map(|p| {
                Path::new(p)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .to_string()
            })
            .collect();
        assert_eq!(
            names,
            vec!["Lecture 1.pdf", "Lecture 2.pptx", "Lecture 10.pptx", "notes.md"]
        );
    }
}
