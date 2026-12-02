pub mod import;

use std::collections::HashSet;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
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
             WHERE c.id = ?1 AND c.deleted_at IS NULL",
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
         WHERE id = ?4 AND deleted_at IS NULL",
        params![trimmed, desc, now, id],
    )?;
    if changed == 0 {
        return Err(AppError::course_not_found(id));
    }

    get_course(conn, id)
}

pub fn course_delete(conn: &mut Connection, id: &str) -> AppResult<()> {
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
        "UPDATE material SET deleted_at = ?2, updated_at = ?2 WHERE course_id = ?1 AND deleted_at IS NULL",
        params![id, now],
    )?;
    tx.execute(
        "UPDATE course SET deleted_at = ?2, updated_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
        params![id, now],
    )?;

    tx.commit()?;
    Ok(())
}

pub fn course_promote(
    conn: &Connection,
    course_id: &str,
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
    let now = now_millis();

    let changed = conn.execute(
        "UPDATE course SET is_implicit = 0, title = ?1, description = ?2, updated_at = ?3
         WHERE id = ?4 AND deleted_at IS NULL",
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

pub(crate) fn get_material(conn: &Connection, id: &str) -> AppResult<(Material, Option<String>)> {
    let row: Option<(Material, Option<String>)> = conn
        .query_row(
            "SELECT m.id, m.course_id, m.kind, m.title, m.file_path, m.sha256, m.page_count,
                    m.parse_status, m.lang, m.vision_used, m.vision_skipped_reason, m.warnings_json,
                    m.text_content, m.created_at, m.updated_at
             FROM material m
             JOIN course c ON c.id = m.course_id
             WHERE m.id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL",
            [id],
            row_to_material,
        )
        .optional()?;
    row.ok_or_else(|| AppError::material_not_found(id))
}

pub fn material_list(
    conn: &Connection,
    course_id: Option<&str>,
    only_implicit: bool,
) -> AppResult<Vec<Material>> {
    let mut sql = String::from(
        "SELECT m.id, m.course_id, m.kind, m.title, m.file_path, m.sha256, m.page_count,
                m.parse_status, m.lang, m.vision_used, m.vision_skipped_reason, m.warnings_json,
                m.text_content, m.created_at, m.updated_at
         FROM material m
         JOIN course c ON c.id = m.course_id
         WHERE m.deleted_at IS NULL AND c.deleted_at IS NULL",
    );
    let mut bind: Vec<SqlValue> = Vec::new();
    if let Some(cid) = course_id.map(str::trim).filter(|s| !s.is_empty()) {
        sql.push_str(" AND m.course_id = ?");
        bind.push(SqlValue::Text(cid.to_string()));
    }
    if only_implicit {
        sql.push_str(" AND c.is_implicit = 1");
    }
    sql.push_str(" ORDER BY m.created_at DESC, m.id DESC");

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(bind), row_to_material)?;
    let mut out = Vec::new();
    for row in rows {
        let (mat, _) = row?;
        out.push(mat);
    }
    Ok(out)
}

pub fn material_get(conn: &Connection, id: &str) -> AppResult<MaterialDetail> {
    let (material, text_content) = get_material(conn, id)?;

    let mut sec_stmt = conn.prepare(
        "SELECT id, material_id, parent_id, ord, level, title, page_start, page_end
         FROM section
         WHERE material_id = ?1
         ORDER BY ord ASC",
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
    let mut sections = Vec::new();
    for r in sec_rows {
        sections.push(r?);
    }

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
        sections,
        slide_images,
        text_content,
    })
}

pub fn material_delete(conn: &mut Connection, id: &str) -> AppResult<()> {
    let (mat, _) = get_material(conn, id)?;
    let now = now_millis();
    let tx = conn.transaction()?;

    tx.execute("DELETE FROM chunk_vec WHERE material_id = ?1", [id])?;
    tx.execute("DELETE FROM chunk WHERE material_id = ?1", [id])?;
    tx.execute("DELETE FROM plan_material WHERE material_id = ?1", [id])?;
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
        if remaining == 0 {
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

    tx.commit()?;
    Ok(())
}

pub fn recover_interrupted_imports(conn: &Connection) -> AppResult<usize> {
    let mut stmt = conn.prepare(
        "SELECT id, warnings_json
         FROM material
         WHERE deleted_at IS NULL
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

pub fn material_move_to_course(
    conn: &mut Connection,
    material_id: &str,
    target_course_id: &str,
) -> AppResult<Material> {
    let (mat, _) = get_material(conn, material_id)?;
    let _ = get_course(conn, target_course_id)?;
    let source_course_id = mat.course_id.clone();

    if source_course_id == target_course_id {
        return Ok(mat);
    }

    let now = now_millis();
    let tx = conn.transaction()?;

    tx.execute(
        "UPDATE material SET course_id = ?1, updated_at = ?2 WHERE id = ?3 AND deleted_at IS NULL",
        params![target_course_id, now, material_id],
    )?;
    tx.execute(
        "UPDATE course SET updated_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
        params![target_course_id, now],
    )?;

    let src_implicit: Option<i64> = tx
        .query_row(
            "SELECT is_implicit FROM course WHERE id = ?1 AND deleted_at IS NULL",
            [&source_course_id],
            |r| r.get(0),
        )
        .optional()?;
    if src_implicit == Some(1) {
        let remaining: i64 = tx.query_row(
            "SELECT COUNT(*) FROM material WHERE course_id = ?1 AND deleted_at IS NULL",
            [&source_course_id],
            |r| r.get(0),
        )?;
        if remaining == 0 {
            tx.execute(
                "UPDATE study_plan SET course_id = NULL, updated_at = ?2 WHERE course_id = ?1 AND deleted_at IS NULL",
                params![&source_course_id, now],
            )?;
            tx.execute(
                "UPDATE course SET deleted_at = ?2, updated_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
                params![&source_course_id, now],
            )?;
        }
    }

    tx.commit()?;

    let (updated, _) = get_material(conn, material_id)?;
    Ok(updated)
}

pub fn material_read_bytes(conn: &Connection, data_dir: &Path, id: &str) -> AppResult<Vec<u8>> {
    let (mat, _) = get_material(conn, id)?;
    let path = Path::new(&mat.file_path);
    let canonical_path = std::fs::canonicalize(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            AppError::file_not_found(&mat.file_path)
        } else {
            AppError::from(e)
        }
    })?;
    let materials_root = data_dir.join("materials");
    let canonical_root = std::fs::canonicalize(&materials_root).map_err(|_| {
        AppError::invalid_input(format!(
            "Material path '{}' is outside the materials directory",
            mat.file_path
        ))
    })?;
    if !canonical_path.starts_with(&canonical_root) {
        return Err(AppError::invalid_input(format!(
            "Material path '{}' is outside the materials directory",
            mat.file_path
        )));
    }
    if !canonical_path.is_file() {
        return Err(AppError::file_not_found(&mat.file_path));
    }
    Ok(std::fs::read(&canonical_path)?)
}

pub fn material_read_slide_image(
    conn: &Connection,
    data_dir: &Path,
    material_id: &str,
    page: i32,
) -> AppResult<String> {
    let _ = get_material(conn, material_id)?;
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

    let bytes = std::fs::read(&canonical_path)?;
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

fn load_plan_material_ids(conn: &Connection, plan_id: &str) -> AppResult<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT pm.material_id
         FROM plan_material pm
         JOIN material m ON m.id = pm.material_id
         JOIN course c ON c.id = m.course_id
         WHERE pm.plan_id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL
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
             WHERE id = ?1 AND deleted_at IS NULL",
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
        let _ = get_course(conn, cid)?;
    }

    let mut seen = HashSet::new();
    let mut deduped_materials = Vec::with_capacity(input.material_ids.len());
    for mid in input.material_ids {
        let trimmed = mid.trim().to_string();
        if trimmed.is_empty() || !seen.insert(trimmed.clone()) {
            continue;
        }
        let _ = get_material(conn, &trimmed)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_memory;
    use tempfile::tempdir;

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
}
