use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};

// ============================================================================
// Enums
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CharterStatus {
    Draft,
    Locked,
}

impl CharterStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Locked => "locked",
        }
    }

    pub fn from_db(raw: &str) -> AppResult<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "draft" => Ok(Self::Draft),
            "locked" => Ok(Self::Locked),
            other => Err(AppError::db(format!("Unknown charter status: {other}"))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreeningStage {
    Candidate,
    TaIn,
    TaOut,
    FtIn,
    FtOut,
}

impl ScreeningStage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Candidate => "candidate",
            Self::TaIn => "ta_in",
            Self::TaOut => "ta_out",
            Self::FtIn => "ft_in",
            Self::FtOut => "ft_out",
        }
    }

    pub fn from_db(raw: &str) -> AppResult<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "candidate" => Ok(Self::Candidate),
            "ta_in" => Ok(Self::TaIn),
            "ta_out" => Ok(Self::TaOut),
            "ft_in" => Ok(Self::FtIn),
            "ft_out" => Ok(Self::FtOut),
            other => Err(AppError::db(format!("Unknown screening stage: {other}"))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResultFactStatus {
    Observed,
    Null,
    Pending,
}

impl ResultFactStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Observed => "observed",
            Self::Null => "null",
            Self::Pending => "pending",
        }
    }

    pub fn from_db(raw: &str) -> AppResult<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "observed" => Ok(Self::Observed),
            "null" => Ok(Self::Null),
            "pending" => Ok(Self::Pending),
            other => Err(AppError::db(format!("Unknown result_fact status: {other}"))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManuscriptSectionStatus {
    Outline,
    Draft,
    Audited,
    Locked,
}

impl ManuscriptSectionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Outline => "outline",
            Self::Draft => "draft",
            Self::Audited => "audited",
            Self::Locked => "locked",
        }
    }

    pub fn from_db(raw: &str) -> AppResult<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "outline" => Ok(Self::Outline),
            "draft" => Ok(Self::Draft),
            "audited" => Ok(Self::Audited),
            "locked" => Ok(Self::Locked),
            other => Err(AppError::db(format!(
                "Unknown manuscript_section status: {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimAuditStatus {
    Unverified,
    Supported,
    Overclaimed,
    Unsupported,
    Contradicted,
}

impl ClaimAuditStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unverified => "unverified",
            Self::Supported => "supported",
            Self::Overclaimed => "overclaimed",
            Self::Unsupported => "unsupported",
            Self::Contradicted => "contradicted",
        }
    }

    pub fn from_db(raw: &str) -> AppResult<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "unverified" => Ok(Self::Unverified),
            "supported" => Ok(Self::Supported),
            "overclaimed" => Ok(Self::Overclaimed),
            "unsupported" => Ok(Self::Unsupported),
            "contradicted" => Ok(Self::Contradicted),
            other => Err(AppError::db(format!(
                "Unknown claim_audit status: {other}"
            ))),
        }
    }
}

// ============================================================================
// Typed Blackboard Structs (6 Tables)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ResearchCharter {
    pub project_id: String,
    pub rq: Option<String>,
    pub sub_questions: Vec<String>,
    pub scope_in: Option<String>,
    pub scope_out: Option<String>,
    pub screening_criteria: serde_json::Value,
    pub hypotheses: serde_json::Value,
    pub protocol: serde_json::Value,
    pub target_venue: String,
    pub status: CharterStatus,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResearchCharterUpsertInput {
    pub project_id: String,
    #[serde(default)]
    pub rq: Option<String>,
    #[serde(default)]
    pub sub_questions: Option<Vec<String>>,
    #[serde(default)]
    pub scope_in: Option<String>,
    #[serde(default)]
    pub scope_out: Option<String>,
    #[serde(default)]
    pub screening_criteria: Option<serde_json::Value>,
    #[serde(default)]
    pub hypotheses: Option<serde_json::Value>,
    #[serde(default)]
    pub protocol: Option<serde_json::Value>,
    #[serde(default)]
    pub target_venue: Option<String>,
    #[serde(default)]
    pub status: Option<CharterStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResearchScreening {
    pub id: String,
    pub project_id: String,
    pub paper_id: Option<String>,
    pub external_id: Option<String>,
    pub title: String,
    pub authors: Vec<String>,
    pub year: Option<i32>,
    pub venue: Option<String>,
    pub query_provenance: Option<String>,
    pub stage: ScreeningStage,
    pub reason: Option<String>,
    pub decided_by: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResearchScreeningUpsertInput {
    #[serde(default)]
    pub id: Option<String>,
    pub project_id: String,
    #[serde(default)]
    pub paper_id: Option<String>,
    #[serde(default)]
    pub external_id: Option<String>,
    pub title: String,
    #[serde(default)]
    pub authors: Option<Vec<String>>,
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(default)]
    pub venue: Option<String>,
    #[serde(default)]
    pub query_provenance: Option<String>,
    #[serde(default)]
    pub stage: Option<ScreeningStage>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub decided_by: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreeningDecisionItem {
    pub screening_id: String,
    pub stage: ScreeningStage,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub decided_by: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PaperEvidence {
    pub id: String,
    pub project_id: String,
    pub paper_id: String,
    pub problem: Option<String>,
    pub method: Option<String>,
    pub assumptions: Option<String>,
    pub datasets: Option<String>,
    pub baselines: Option<String>,
    pub metrics: serde_json::Value,
    pub limitations: Option<String>,
    pub risk_of_bias: Option<String>,
    pub verified_by_human: bool,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaperEvidenceUpsertInput {
    #[serde(default)]
    pub id: Option<String>,
    pub project_id: String,
    pub paper_id: String,
    #[serde(default)]
    pub problem: Option<String>,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub assumptions: Option<String>,
    #[serde(default)]
    pub datasets: Option<String>,
    #[serde(default)]
    pub baselines: Option<String>,
    #[serde(default)]
    pub metrics: Option<serde_json::Value>,
    #[serde(default)]
    pub limitations: Option<String>,
    #[serde(default)]
    pub risk_of_bias: Option<String>,
    #[serde(default)]
    pub verified_by_human: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResultFact {
    pub id: String,
    pub project_id: String,
    pub fact_code: String,
    pub metric: String,
    pub value: String,
    pub uncertainty: Option<String>,
    pub unit: Option<String>,
    pub condition: Option<String>,
    pub source_file: Option<String>,
    pub locator: Option<String>,
    pub sha256: Option<String>,
    pub status: ResultFactStatus,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultFactUpsertInput {
    #[serde(default)]
    pub id: Option<String>,
    pub project_id: String,
    #[serde(default)]
    pub fact_code: Option<String>,
    pub metric: String,
    pub value: String,
    #[serde(default)]
    pub uncertainty: Option<String>,
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub condition: Option<String>,
    #[serde(default)]
    pub source_file: Option<String>,
    #[serde(default)]
    pub locator: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub status: Option<ResultFactStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResultFactImportReport {
    pub project_id: String,
    pub source_file: String,
    pub sha256: String,
    pub imported_count: usize,
    pub facts: Vec<ResultFact>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ManuscriptSection {
    pub id: String,
    pub project_id: String,
    pub parent_id: Option<String>,
    pub ord: i64,
    pub slug: String,
    pub title: String,
    pub outline: serde_json::Value,
    pub draft_md: String,
    pub glossary: BTreeMap<String, String>,
    pub version: i64,
    pub status: ManuscriptSectionStatus,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManuscriptSectionUpsertInput {
    #[serde(default)]
    pub id: Option<String>,
    pub project_id: String,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub ord: Option<i64>,
    pub slug: String,
    pub title: String,
    #[serde(default)]
    pub outline: Option<serde_json::Value>,
    #[serde(default)]
    pub draft_md: Option<String>,
    #[serde(default)]
    pub glossary: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub status: Option<ManuscriptSectionStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ClaimAudit {
    pub id: String,
    pub project_id: String,
    pub section_id: Option<String>,
    pub claim_code: String,
    pub claim_text: String,
    pub claim_hash: String,
    pub evidence_links: serde_json::Value,
    pub audit_status: ClaimAuditStatus,
    pub auditor_note: Option<String>,
    pub review_items: serde_json::Value,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimAuditUpsertInput {
    #[serde(default)]
    pub id: Option<String>,
    pub project_id: String,
    #[serde(default)]
    pub section_id: Option<String>,
    pub claim_code: String,
    pub claim_text: String,
    #[serde(default)]
    pub claim_hash: Option<String>,
    #[serde(default)]
    pub evidence_links: Option<serde_json::Value>,
    #[serde(default)]
    pub audit_status: Option<ClaimAuditStatus>,
    #[serde(default)]
    pub auditor_note: Option<String>,
    #[serde(default)]
    pub review_items: Option<serde_json::Value>,
}

// ============================================================================
// Internal Helpers
// ============================================================================

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn ensure_project_exists(conn: &Connection, project_id: &str) -> AppResult<()> {
    let trimmed = project_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("projectId cannot be empty"));
    }
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM research_project WHERE id = ?1 AND deleted_at IS NULL)",
            [trimmed],
            |r| r.get::<_, i64>(0),
        )
        .map(|v| v != 0)?;
    if !exists {
        return Err(AppError::research_project_not_found(trimmed));
    }
    Ok(())
}

fn opt_trimmed(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn parse_fact_code_num(code: &str) -> Option<u32> {
    let trimmed = code.trim();
    let rest = trimmed.strip_prefix('N').or_else(|| trimmed.strip_prefix('n'))?;
    if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
        rest.parse::<u32>().ok()
    } else {
        None
    }
}

fn next_fact_code_number(conn: &Connection, project_id: &str) -> AppResult<u32> {
    let mut stmt = conn.prepare("SELECT fact_code FROM result_fact WHERE project_id = ?1")?;
    let rows = stmt.query_map([project_id], |r| r.get::<_, String>(0))?;
    let mut max_num = 0u32;
    for row in rows {
        let code = row?;
        if let Some(num) = parse_fact_code_num(&code)
            && num > max_num
        {
            max_num = num;
        }
    }
    Ok(max_num + 1)
}

// ============================================================================
// Table 1: research_charter CRUD
// ============================================================================

pub fn get_charter(conn: &Connection, project_id: &str) -> AppResult<Option<ResearchCharter>> {
    let trimmed = project_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("projectId cannot be empty"));
    }
    let row = conn
        .query_row(
            "SELECT project_id, rq, sub_questions_json, scope_in, scope_out,
                    screening_criteria_json, hypotheses_json, protocol_json,
                    target_venue, status, updated_at
             FROM research_charter
             WHERE project_id = ?1",
            [trimmed],
            |r| {
                let sub_q_raw: String = r.get(2)?;
                let criteria_raw: String = r.get(5)?;
                let hyp_raw: String = r.get(6)?;
                let proto_raw: String = r.get(7)?;
                let status_raw: String = r.get(9)?;
                let status = CharterStatus::from_db(&status_raw).map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(
                        9,
                        rusqlite::types::Type::Text,
                        Box::new(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            e.message,
                        )),
                    )
                })?;
                Ok(ResearchCharter {
                    project_id: r.get(0)?,
                    rq: r.get(1)?,
                    sub_questions: serde_json::from_str(&sub_q_raw).unwrap_or_default(),
                    scope_in: r.get(3)?,
                    scope_out: r.get(4)?,
                    screening_criteria: serde_json::from_str(&criteria_raw)
                        .unwrap_or_else(|_| serde_json::json!({})),
                    hypotheses: serde_json::from_str(&hyp_raw)
                        .unwrap_or_else(|_| serde_json::json!([])),
                    protocol: serde_json::from_str(&proto_raw)
                        .unwrap_or_else(|_| serde_json::json!({})),
                    target_venue: r.get(8)?,
                    status,
                    updated_at: r.get(10)?,
                })
            },
        )
        .optional()?;
    Ok(row)
}

pub fn upsert_charter(
    conn: &Connection,
    input: ResearchCharterUpsertInput,
) -> AppResult<ResearchCharter> {
    let project_id = input.project_id.trim().to_string();
    ensure_project_exists(conn, &project_id)?;

    let existing = get_charter(conn, &project_id)?;
    let now = now_millis();

    let rq = input.rq.or_else(|| existing.as_ref().and_then(|c| c.rq.clone()));
    let sub_questions = input
        .sub_questions
        .or_else(|| existing.as_ref().map(|c| c.sub_questions.clone()))
        .unwrap_or_default();
    let scope_in = input
        .scope_in
        .or_else(|| existing.as_ref().and_then(|c| c.scope_in.clone()));
    let scope_out = input
        .scope_out
        .or_else(|| existing.as_ref().and_then(|c| c.scope_out.clone()));
    let screening_criteria = input
        .screening_criteria
        .or_else(|| existing.as_ref().map(|c| c.screening_criteria.clone()))
        .unwrap_or_else(|| serde_json::json!({}));
    let hypotheses = input
        .hypotheses
        .or_else(|| existing.as_ref().map(|c| c.hypotheses.clone()))
        .unwrap_or_else(|| serde_json::json!([]));
    let protocol = input
        .protocol
        .or_else(|| existing.as_ref().map(|c| c.protocol.clone()))
        .unwrap_or_else(|| serde_json::json!({}));
    let target_venue = opt_trimmed(input.target_venue.as_deref())
        .or_else(|| existing.as_ref().map(|c| c.target_venue.clone()))
        .unwrap_or_else(|| "neurips".to_string())
        .to_ascii_lowercase();
    let status = input
        .status
        .or_else(|| existing.as_ref().map(|c| c.status))
        .unwrap_or(CharterStatus::Draft);

    let sub_q_json = serde_json::to_string(&sub_questions)?;
    let criteria_json = serde_json::to_string(&screening_criteria)?;
    let hyp_json = serde_json::to_string(&hypotheses)?;
    let proto_json = serde_json::to_string(&protocol)?;

    conn.execute(
        "INSERT INTO research_charter (
            project_id, rq, sub_questions_json, scope_in, scope_out,
            screening_criteria_json, hypotheses_json, protocol_json,
            target_venue, status, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT(project_id) DO UPDATE SET
            rq = excluded.rq,
            sub_questions_json = excluded.sub_questions_json,
            scope_in = excluded.scope_in,
            scope_out = excluded.scope_out,
            screening_criteria_json = excluded.screening_criteria_json,
            hypotheses_json = excluded.hypotheses_json,
            protocol_json = excluded.protocol_json,
            target_venue = excluded.target_venue,
            status = excluded.status,
            updated_at = excluded.updated_at",
        params![
            &project_id,
            &rq,
            &sub_q_json,
            &scope_in,
            &scope_out,
            &criteria_json,
            &hyp_json,
            &proto_json,
            &target_venue,
            status.as_str(),
            now
        ],
    )?;

    Ok(ResearchCharter {
        project_id,
        rq,
        sub_questions,
        scope_in,
        scope_out,
        screening_criteria,
        hypotheses,
        protocol,
        target_venue,
        status,
        updated_at: now,
    })
}

// ============================================================================
// Table 2: research_screening CRUD
// ============================================================================

fn map_screening_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ResearchScreening> {
    let authors_raw: String = row.get(5)?;
    let stage_raw: String = row.get(9)?;
    let stage = ScreeningStage::from_db(&stage_raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(
            9,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                e.message,
            )),
        )
    })?;
    Ok(ResearchScreening {
        id: row.get(0)?,
        project_id: row.get(1)?,
        paper_id: row.get(2)?,
        external_id: row.get(3)?,
        title: row.get(4)?,
        authors: serde_json::from_str(&authors_raw).unwrap_or_default(),
        year: row.get(6)?,
        venue: row.get(7)?,
        query_provenance: row.get(8)?,
        stage,
        reason: row.get(10)?,
        decided_by: row.get(11)?,
        created_at: row.get(12)?,
        updated_at: row.get(13)?,
    })
}

fn get_screening_by_id(conn: &Connection, id: &str) -> AppResult<Option<ResearchScreening>> {
    let row = conn
        .query_row(
            "SELECT id, project_id, paper_id, external_id, title, authors_json,
                    year, venue, query_provenance, stage, reason, decided_by,
                    created_at, updated_at
             FROM research_screening
             WHERE id = ?1",
            [id],
            map_screening_row,
        )
        .optional()?;
    Ok(row)
}

pub fn upsert_screening(
    conn: &Connection,
    input: ResearchScreeningUpsertInput,
) -> AppResult<ResearchScreening> {
    let project_id = input.project_id.trim().to_string();
    ensure_project_exists(conn, &project_id)?;

    let title = input.title.trim().to_string();
    if title.is_empty() {
        return Err(AppError::invalid_input("Screening title cannot be empty"));
    }

    let now = now_millis();
    let id = opt_trimmed(input.id.as_deref()).unwrap_or_else(|| Uuid::now_v7().to_string());
    let authors = input.authors.unwrap_or_default();
    let authors_json = serde_json::to_string(&authors)?;
    let stage = input.stage.unwrap_or(ScreeningStage::Candidate);
    let decided_by =
        opt_trimmed(input.decided_by.as_deref()).unwrap_or_else(|| "agent".to_string());

    conn.execute(
        "INSERT INTO research_screening (
            id, project_id, paper_id, external_id, title, authors_json,
            year, venue, query_provenance, stage, reason, decided_by,
            created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)
         ON CONFLICT(id) DO UPDATE SET
            paper_id = excluded.paper_id,
            external_id = excluded.external_id,
            title = excluded.title,
            authors_json = excluded.authors_json,
            year = excluded.year,
            venue = excluded.venue,
            query_provenance = excluded.query_provenance,
            stage = excluded.stage,
            reason = excluded.reason,
            decided_by = excluded.decided_by,
            updated_at = excluded.updated_at",
        params![
            &id,
            &project_id,
            opt_trimmed(input.paper_id.as_deref()),
            opt_trimmed(input.external_id.as_deref()),
            &title,
            &authors_json,
            input.year,
            opt_trimmed(input.venue.as_deref()),
            opt_trimmed(input.query_provenance.as_deref()),
            stage.as_str(),
            opt_trimmed(input.reason.as_deref()),
            &decided_by,
            now
        ],
    )?;

    get_screening_by_id(conn, &id)?
        .ok_or_else(|| AppError::db(format!("Failed to load upserted research_screening '{id}'")))
}

pub fn list_screening(
    conn: &Connection,
    project_id: &str,
    stage: Option<ScreeningStage>,
) -> AppResult<Vec<ResearchScreening>> {
    let trimmed = project_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("projectId cannot be empty"));
    }

    let mut out = Vec::new();
    if let Some(st) = stage {
        let mut stmt = conn.prepare(
            "SELECT id, project_id, paper_id, external_id, title, authors_json,
                    year, venue, query_provenance, stage, reason, decided_by,
                    created_at, updated_at
             FROM research_screening
             WHERE project_id = ?1 AND stage = ?2
             ORDER BY updated_at DESC, id ASC",
        )?;
        let rows = stmt.query_map(params![trimmed, st.as_str()], map_screening_row)?;
        for r in rows {
            out.push(r?);
        }
    } else {
        let mut stmt = conn.prepare(
            "SELECT id, project_id, paper_id, external_id, title, authors_json,
                    year, venue, query_provenance, stage, reason, decided_by,
                    created_at, updated_at
             FROM research_screening
             WHERE project_id = ?1
             ORDER BY updated_at DESC, id ASC",
        )?;
        let rows = stmt.query_map([trimmed], map_screening_row)?;
        for r in rows {
            out.push(r?);
        }
    }
    Ok(out)
}

pub fn batch_decide_screening(
    conn: &mut Connection,
    project_id: &str,
    decisions: &[ScreeningDecisionItem],
) -> AppResult<Vec<ResearchScreening>> {
    let pid = project_id.trim();
    ensure_project_exists(conn, pid)?;
    if decisions.is_empty() {
        return Ok(Vec::new());
    }

    let now = now_millis();
    let tx = conn.transaction()?;
    let mut updated_ids = Vec::with_capacity(decisions.len());

    for item in decisions {
        let sid = item.screening_id.trim();
        if sid.is_empty() {
            return Err(AppError::invalid_input("screeningId cannot be empty"));
        }
        let decided_by =
            opt_trimmed(item.decided_by.as_deref()).unwrap_or_else(|| "human".to_string());
        let changed = tx.execute(
            "UPDATE research_screening
             SET stage = ?1,
                 reason = COALESCE(?2, reason),
                 decided_by = ?3,
                 updated_at = ?4
             WHERE id = ?5 AND project_id = ?6",
            params![
                item.stage.as_str(),
                opt_trimmed(item.reason.as_deref()),
                decided_by,
                now,
                sid,
                pid
            ],
        )?;
        if changed == 0 {
            return Err(AppError::invalid_input(format!(
                "Screening record '{sid}' not found in project '{pid}'"
            )));
        }
        updated_ids.push(sid.to_string());
    }
    tx.commit()?;

    let mut out = Vec::with_capacity(updated_ids.len());
    for sid in updated_ids {
        if let Some(rec) = get_screening_by_id(conn, &sid)? {
            out.push(rec);
        }
    }
    Ok(out)
}

// ============================================================================
// Table 3: paper_evidence CRUD
// ============================================================================

fn map_paper_evidence_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PaperEvidence> {
    let metrics_raw: String = row.get(8)?;
    let verified_int: i64 = row.get(11)?;
    Ok(PaperEvidence {
        id: row.get(0)?,
        project_id: row.get(1)?,
        paper_id: row.get(2)?,
        problem: row.get(3)?,
        method: row.get(4)?,
        assumptions: row.get(5)?,
        datasets: row.get(6)?,
        baselines: row.get(7)?,
        metrics: serde_json::from_str(&metrics_raw).unwrap_or_else(|_| serde_json::json!([])),
        limitations: row.get(9)?,
        risk_of_bias: row.get(10)?,
        verified_by_human: verified_int != 0,
        updated_at: row.get(12)?,
    })
}

pub fn upsert_paper_evidence(
    conn: &Connection,
    input: PaperEvidenceUpsertInput,
) -> AppResult<PaperEvidence> {
    let project_id = input.project_id.trim().to_string();
    let paper_id = input.paper_id.trim().to_string();
    ensure_project_exists(conn, &project_id)?;
    if paper_id.is_empty() {
        return Err(AppError::invalid_input("paperId cannot be empty"));
    }

    let now = now_millis();
    let id = opt_trimmed(input.id.as_deref()).unwrap_or_else(|| Uuid::now_v7().to_string());
    let metrics = input.metrics.unwrap_or_else(|| serde_json::json!([]));
    let metrics_json = serde_json::to_string(&metrics)?;
    let verified = i64::from(input.verified_by_human.unwrap_or(false));

    conn.execute(
        "INSERT INTO paper_evidence (
            id, project_id, paper_id, problem, method, assumptions, datasets,
            baselines, metrics_json, limitations, risk_of_bias, verified_by_human, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
         ON CONFLICT(project_id, paper_id) DO UPDATE SET
            problem = excluded.problem,
            method = excluded.method,
            assumptions = excluded.assumptions,
            datasets = excluded.datasets,
            baselines = excluded.baselines,
            metrics_json = excluded.metrics_json,
            limitations = excluded.limitations,
            risk_of_bias = excluded.risk_of_bias,
            verified_by_human = excluded.verified_by_human,
            updated_at = excluded.updated_at",
        params![
            &id,
            &project_id,
            &paper_id,
            opt_trimmed(input.problem.as_deref()),
            opt_trimmed(input.method.as_deref()),
            opt_trimmed(input.assumptions.as_deref()),
            opt_trimmed(input.datasets.as_deref()),
            opt_trimmed(input.baselines.as_deref()),
            &metrics_json,
            opt_trimmed(input.limitations.as_deref()),
            opt_trimmed(input.risk_of_bias.as_deref()),
            verified,
            now
        ],
    )?;

    conn.query_row(
        "SELECT id, project_id, paper_id, problem, method, assumptions, datasets,
                baselines, metrics_json, limitations, risk_of_bias, verified_by_human, updated_at
         FROM paper_evidence
         WHERE project_id = ?1 AND paper_id = ?2",
        params![&project_id, &paper_id],
        map_paper_evidence_row,
    )
    .map_err(Into::into)
}

pub fn list_paper_evidence(conn: &Connection, project_id: &str) -> AppResult<Vec<PaperEvidence>> {
    let trimmed = project_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("projectId cannot be empty"));
    }
    let mut stmt = conn.prepare(
        "SELECT id, project_id, paper_id, problem, method, assumptions, datasets,
                baselines, metrics_json, limitations, risk_of_bias, verified_by_human, updated_at
         FROM paper_evidence
         WHERE project_id = ?1
         ORDER BY updated_at DESC, paper_id ASC",
    )?;
    let rows = stmt.query_map([trimmed], map_paper_evidence_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

// ============================================================================
// Table 4: result_fact CRUD
// ============================================================================

fn map_result_fact_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ResultFact> {
    let status_raw: String = row.get(11)?;
    let status = ResultFactStatus::from_db(&status_raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(
            11,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                e.message,
            )),
        )
    })?;
    Ok(ResultFact {
        id: row.get(0)?,
        project_id: row.get(1)?,
        fact_code: row.get(2)?,
        metric: row.get(3)?,
        value: row.get(4)?,
        uncertainty: row.get(5)?,
        unit: row.get(6)?,
        condition: row.get(7)?,
        source_file: row.get(8)?,
        locator: row.get(9)?,
        sha256: row.get(10)?,
        status,
        created_at: row.get(12)?,
        updated_at: row.get(13)?,
    })
}

pub fn upsert_result_fact(
    conn: &Connection,
    input: ResultFactUpsertInput,
) -> AppResult<ResultFact> {
    let project_id = input.project_id.trim().to_string();
    ensure_project_exists(conn, &project_id)?;

    let metric = input.metric.trim().to_string();
    if metric.is_empty() {
        return Err(AppError::invalid_input("result_fact metric cannot be empty"));
    }

    let fact_code = match opt_trimmed(input.fact_code.as_deref()) {
        Some(code) => code,
        None => format!("N{:03}", next_fact_code_number(conn, &project_id)?),
    };

    let status = input.status.unwrap_or(ResultFactStatus::Observed);
    let value = input.value.trim().to_string();
    let now = now_millis();
    let id = opt_trimmed(input.id.as_deref()).unwrap_or_else(|| Uuid::now_v7().to_string());

    conn.execute(
        "INSERT INTO result_fact (
            id, project_id, fact_code, metric, value, uncertainty, unit,
            condition, source_file, locator, sha256, status, created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)
         ON CONFLICT(project_id, fact_code) DO UPDATE SET
            metric = excluded.metric,
            value = excluded.value,
            uncertainty = excluded.uncertainty,
            unit = excluded.unit,
            condition = excluded.condition,
            source_file = excluded.source_file,
            locator = excluded.locator,
            sha256 = excluded.sha256,
            status = excluded.status,
            updated_at = excluded.updated_at",
        params![
            &id,
            &project_id,
            &fact_code,
            &metric,
            &value,
            opt_trimmed(input.uncertainty.as_deref()),
            opt_trimmed(input.unit.as_deref()),
            opt_trimmed(input.condition.as_deref()),
            opt_trimmed(input.source_file.as_deref()),
            opt_trimmed(input.locator.as_deref()),
            opt_trimmed(input.sha256.as_deref()),
            status.as_str(),
            now
        ],
    )?;

    conn.query_row(
        "SELECT id, project_id, fact_code, metric, value, uncertainty, unit,
                condition, source_file, locator, sha256, status, created_at, updated_at
         FROM result_fact
         WHERE project_id = ?1 AND fact_code = ?2",
        params![&project_id, &fact_code],
        map_result_fact_row,
    )
    .map_err(Into::into)
}

pub fn list_result_facts(conn: &Connection, project_id: &str) -> AppResult<Vec<ResultFact>> {
    let trimmed = project_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("projectId cannot be empty"));
    }
    let mut stmt = conn.prepare(
        "SELECT id, project_id, fact_code, metric, value, uncertainty, unit,
                condition, source_file, locator, sha256, status, created_at, updated_at
         FROM result_fact
         WHERE project_id = ?1
         ORDER BY fact_code ASC, id ASC",
    )?;
    let rows = stmt.query_map([trimmed], map_result_fact_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

// ============================================================================
// Table 5: manuscript_section CRUD
// ============================================================================

fn map_manuscript_section_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ManuscriptSection> {
    let outline_raw: String = row.get(6)?;
    let glossary_raw: String = row.get(8)?;
    let status_raw: String = row.get(10)?;
    let status = ManuscriptSectionStatus::from_db(&status_raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(
            10,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                e.message,
            )),
        )
    })?;
    Ok(ManuscriptSection {
        id: row.get(0)?,
        project_id: row.get(1)?,
        parent_id: row.get(2)?,
        ord: row.get(3)?,
        slug: row.get(4)?,
        title: row.get(5)?,
        outline: serde_json::from_str(&outline_raw).unwrap_or_else(|_| serde_json::json!([])),
        draft_md: row.get(7)?,
        glossary: serde_json::from_str(&glossary_raw).unwrap_or_default(),
        version: row.get(9)?,
        status,
        updated_at: row.get(11)?,
    })
}

pub fn upsert_manuscript_section(
    conn: &Connection,
    input: ManuscriptSectionUpsertInput,
) -> AppResult<ManuscriptSection> {
    let project_id = input.project_id.trim().to_string();
    ensure_project_exists(conn, &project_id)?;

    let slug = input.slug.trim().to_string();
    let title = input.title.trim().to_string();
    if slug.is_empty() || title.is_empty() {
        return Err(AppError::invalid_input(
            "manuscript_section slug and title cannot be empty",
        ));
    }

    let now = now_millis();
    let id = opt_trimmed(input.id.as_deref()).unwrap_or_else(|| Uuid::now_v7().to_string());
    let existing: Option<(i64, String, String, String, String)> = conn
        .query_row(
            "SELECT version, outline_json, draft_md, glossary_json, status
             FROM manuscript_section
             WHERE id = ?1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;

    let outline_json = match input.outline {
        Some(v) => serde_json::to_string(&v)?,
        None => existing
            .as_ref()
            .map(|e| e.1.clone())
            .unwrap_or_else(|| "[]".to_string()),
    };
    let draft_md = input
        .draft_md
        .or_else(|| existing.as_ref().map(|e| e.2.clone()))
        .unwrap_or_default();
    let glossary_json = match input.glossary {
        Some(g) => serde_json::to_string(&g)?,
        None => existing
            .as_ref()
            .map(|e| e.3.clone())
            .unwrap_or_else(|| "{}".to_string()),
    };
    let status = match input.status {
        Some(s) => s,
        None => existing
            .as_ref()
            .and_then(|e| ManuscriptSectionStatus::from_db(&e.4).ok())
            .unwrap_or(ManuscriptSectionStatus::Outline),
    };
    let version = match existing {
        Some((prev_ver, ref prev_outline, ref prev_draft, _, _)) => {
            if prev_draft != &draft_md || prev_outline != &outline_json {
                prev_ver + 1
            } else {
                prev_ver
            }
        }
        None => 1,
    };
    let ord = input.ord.unwrap_or(0);

    conn.execute(
        "INSERT INTO manuscript_section (
            id, project_id, parent_id, ord, slug, title,
            outline_json, draft_md, glossary_json, version, status, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT(id) DO UPDATE SET
            parent_id = excluded.parent_id,
            ord = excluded.ord,
            slug = excluded.slug,
            title = excluded.title,
            outline_json = excluded.outline_json,
            draft_md = excluded.draft_md,
            glossary_json = excluded.glossary_json,
            version = excluded.version,
            status = excluded.status,
            updated_at = excluded.updated_at",
        params![
            &id,
            &project_id,
            opt_trimmed(input.parent_id.as_deref()),
            ord,
            &slug,
            &title,
            &outline_json,
            &draft_md,
            &glossary_json,
            version,
            status.as_str(),
            now
        ],
    )?;

    conn.query_row(
        "SELECT id, project_id, parent_id, ord, slug, title,
                outline_json, draft_md, glossary_json, version, status, updated_at
         FROM manuscript_section
         WHERE id = ?1",
        [&id],
        map_manuscript_section_row,
    )
    .map_err(Into::into)
}

pub fn list_manuscript_sections(
    conn: &Connection,
    project_id: &str,
) -> AppResult<Vec<ManuscriptSection>> {
    let trimmed = project_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("projectId cannot be empty"));
    }
    let mut stmt = conn.prepare(
        "SELECT id, project_id, parent_id, ord, slug, title,
                outline_json, draft_md, glossary_json, version, status, updated_at
         FROM manuscript_section
         WHERE project_id = ?1
         ORDER BY ord ASC, id ASC",
    )?;
    let rows = stmt.query_map([trimmed], map_manuscript_section_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

// ============================================================================
// Table 6: claim_audit CRUD
// ============================================================================

fn map_claim_audit_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ClaimAudit> {
    let links_raw: String = row.get(6)?;
    let status_raw: String = row.get(7)?;
    let review_raw: String = row.get(9)?;
    let audit_status = ClaimAuditStatus::from_db(&status_raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(
            7,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                e.message,
            )),
        )
    })?;
    Ok(ClaimAudit {
        id: row.get(0)?,
        project_id: row.get(1)?,
        section_id: row.get(2)?,
        claim_code: row.get(3)?,
        claim_text: row.get(4)?,
        claim_hash: row.get(5)?,
        evidence_links: serde_json::from_str(&links_raw).unwrap_or_else(|_| serde_json::json!([])),
        audit_status,
        auditor_note: row.get(8)?,
        review_items: serde_json::from_str(&review_raw).unwrap_or_else(|_| serde_json::json!([])),
        updated_at: row.get(10)?,
    })
}

pub fn upsert_claim_audit(
    conn: &Connection,
    input: ClaimAuditUpsertInput,
) -> AppResult<ClaimAudit> {
    let project_id = input.project_id.trim().to_string();
    ensure_project_exists(conn, &project_id)?;

    let claim_code = input.claim_code.trim().to_string();
    let claim_text = input.claim_text.trim().to_string();
    if claim_code.is_empty() || claim_text.is_empty() {
        return Err(AppError::invalid_input(
            "claim_audit claimCode and claimText cannot be empty",
        ));
    }

    let claim_hash = opt_trimmed(input.claim_hash.as_deref())
        .unwrap_or_else(|| sha256_hex(claim_text.as_bytes()));
    let evidence_links = input
        .evidence_links
        .unwrap_or_else(|| serde_json::json!([]));
    let evidence_links_json = serde_json::to_string(&evidence_links)?;
    let review_items = input.review_items.unwrap_or_else(|| serde_json::json!([]));
    let review_items_json = serde_json::to_string(&review_items)?;
    let audit_status = input.audit_status.unwrap_or(ClaimAuditStatus::Unverified);
    let now = now_millis();
    let id = opt_trimmed(input.id.as_deref()).unwrap_or_else(|| Uuid::now_v7().to_string());

    conn.execute(
        "INSERT INTO claim_audit (
            id, project_id, section_id, claim_code, claim_text, claim_hash,
            evidence_links_json, audit_status, auditor_note, review_items_json, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT(id) DO UPDATE SET
            section_id = excluded.section_id,
            claim_code = excluded.claim_code,
            claim_text = excluded.claim_text,
            claim_hash = excluded.claim_hash,
            evidence_links_json = excluded.evidence_links_json,
            audit_status = excluded.audit_status,
            auditor_note = excluded.auditor_note,
            review_items_json = excluded.review_items_json,
            updated_at = excluded.updated_at",
        params![
            &id,
            &project_id,
            opt_trimmed(input.section_id.as_deref()),
            &claim_code,
            &claim_text,
            &claim_hash,
            &evidence_links_json,
            audit_status.as_str(),
            opt_trimmed(input.auditor_note.as_deref()),
            &review_items_json,
            now
        ],
    )?;

    conn.query_row(
        "SELECT id, project_id, section_id, claim_code, claim_text, claim_hash,
                evidence_links_json, audit_status, auditor_note, review_items_json, updated_at
         FROM claim_audit
         WHERE id = ?1",
        [&id],
        map_claim_audit_row,
    )
    .map_err(Into::into)
}

pub fn list_claim_audits(
    conn: &Connection,
    project_id: &str,
    section_id: Option<&str>,
) -> AppResult<Vec<ClaimAudit>> {
    let trimmed = project_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("projectId cannot be empty"));
    }

    let mut out = Vec::new();
    if let Some(sec) = opt_trimmed(section_id) {
        let mut stmt = conn.prepare(
            "SELECT id, project_id, section_id, claim_code, claim_text, claim_hash,
                    evidence_links_json, audit_status, auditor_note, review_items_json, updated_at
             FROM claim_audit
             WHERE project_id = ?1 AND section_id = ?2
             ORDER BY claim_code ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![trimmed, &sec], map_claim_audit_row)?;
        for r in rows {
            out.push(r?);
        }
    } else {
        let mut stmt = conn.prepare(
            "SELECT id, project_id, section_id, claim_code, claim_text, claim_hash,
                    evidence_links_json, audit_status, auditor_note, review_items_json, updated_at
             FROM claim_audit
             WHERE project_id = ?1
             ORDER BY claim_code ASC, id ASC",
        )?;
        let rows = stmt.query_map([trimmed], map_claim_audit_row)?;
        for r in rows {
            out.push(r?);
        }
    }
    Ok(out)
}

// ============================================================================
// Deterministic CSV / JSON `result_fact` Importer (Zero LLM)
// ============================================================================

#[derive(Debug, Clone)]
struct ParsedFactRow {
    fact_code: Option<String>,
    metric: String,
    value: String,
    uncertainty: Option<String>,
    unit: Option<String>,
    condition: Option<String>,
    locator: String,
    status: ResultFactStatus,
}

fn parse_status_label(raw: Option<&str>) -> Option<ResultFactStatus> {
    let s = raw?.trim().to_ascii_lowercase();
    match s.as_str() {
        "observed" | "ok" | "measured" | "final" | "verified" => Some(ResultFactStatus::Observed),
        "null" | "none" | "na" | "n/a" | "nan" | "missing" => Some(ResultFactStatus::Null),
        "pending" | "tbd" | "todo" | "running" | "queued" => Some(ResultFactStatus::Pending),
        _ => None,
    }
}

/// Split inline uncertainty & trailing `%` unit deterministically from a raw value string.
/// Examples:
/// - `"94.2 ± 0.3%"` -> `("94.2", Some("±0.3"), Some("%"), Observed)`
/// - `"88.5 +/- 1.2"` -> `("88.5", Some("±1.2"), None, Observed)`
/// - `"TBD"` -> `("TBD", None, None, Pending)`
/// - `""` / `"null"` / `"N/A"` -> `("null", None, None, Null)`
fn normalize_value_cell(
    raw_value: &str,
    explicit_uncertainty: Option<String>,
    explicit_unit: Option<String>,
    explicit_status: Option<ResultFactStatus>,
) -> (String, Option<String>, Option<String>, ResultFactStatus) {
    let trimmed = raw_value.trim();
    let lower = trimmed.to_ascii_lowercase();

    if trimmed.is_empty() || matches!(lower.as_str(), "null" | "none" | "na" | "n/a" | "nan" | "-")
    {
        let status = explicit_status.unwrap_or(ResultFactStatus::Null);
        let val = if trimmed.is_empty() {
            "null".to_string()
        } else {
            trimmed.to_string()
        };
        return (val, explicit_uncertainty, explicit_unit, status);
    }

    if matches!(lower.as_str(), "pending" | "tbd" | "todo" | "?") {
        let status = explicit_status.unwrap_or(ResultFactStatus::Pending);
        return (trimmed.to_string(), explicit_uncertainty, explicit_unit, status);
    }

    let mut unit = explicit_unit;
    let mut uncertainty = explicit_uncertainty;
    let mut body = trimmed.to_string();

    // Extract inline uncertainty (`±` or `+/-`)
    let split_pair = body
        .split_once('±')
        .map(|(l, r)| (l.trim().to_string(), r.trim().to_string()))
        .or_else(|| {
            body.split_once("+/-")
                .map(|(l, r)| (l.trim().to_string(), r.trim().to_string()))
        });
    if let Some((left, right)) = split_pair {
        let mut val_part = left;
        let mut unc_part = right;
        if val_part.ends_with('%') {
            val_part = val_part.trim_end_matches('%').trim().to_string();
            if unit.is_none() {
                unit = Some("%".to_string());
            }
        }
        if unc_part.ends_with('%') {
            unc_part = unc_part.trim_end_matches('%').trim().to_string();
            if unit.is_none() {
                unit = Some("%".to_string());
            }
        }
        if uncertainty.is_none() && !unc_part.is_empty() {
            uncertainty = Some(format!("±{unc_part}"));
        }
        body = val_part;
    } else if body.ends_with('%') {
        body = body.trim_end_matches('%').trim().to_string();
        if unit.is_none() {
            unit = Some("%".to_string());
        }
    }

    let status = explicit_status.unwrap_or(ResultFactStatus::Observed);
    (body, uncertainty, unit, status)
}

fn format_uncertainty_field(raw: Option<&str>, kind_hint: Option<&str>) -> Option<String> {
    let trimmed = opt_trimmed(raw)?;
    if trimmed.starts_with('±')
        || trimmed.starts_with("+/-")
        || trimmed.starts_with('[')
        || trimmed.starts_with('(')
    {
        return Some(trimmed);
    }
    match kind_hint {
        Some("ci" | "ci95" | "95ci") => Some(format!("CI {trimmed}")),
        _ => Some(format!("±{trimmed}")),
    }
}

fn parse_delimited_records(text: &str, delimiter: char) -> AppResult<Vec<Vec<String>>> {
    let clean = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut current_row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let chars: Vec<char> = clean.chars().collect();
    let mut i = 0usize;

    while i < chars.len() {
        let ch = chars[i];
        if in_quotes {
            if ch == '"' {
                if i + 1 < chars.len() && chars[i + 1] == '"' {
                    field.push('"');
                    i += 2;
                    continue;
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else if ch == '"' && field.trim().is_empty() {
            field.clear();
            in_quotes = true;
        } else if ch == delimiter {
            current_row.push(field.trim().to_string());
            field.clear();
        } else if ch == '\r' {
            if i + 1 < chars.len() && chars[i + 1] == '\n' {
                i += 1;
            }
            current_row.push(field.trim().to_string());
            field.clear();
            if current_row.iter().any(|c| !c.is_empty()) {
                rows.push(std::mem::take(&mut current_row));
            } else {
                current_row.clear();
            }
        } else if ch == '\n' {
            current_row.push(field.trim().to_string());
            field.clear();
            if current_row.iter().any(|c| !c.is_empty()) {
                rows.push(std::mem::take(&mut current_row));
            } else {
                current_row.clear();
            }
        } else {
            field.push(ch);
        }
        i += 1;
    }

    if in_quotes {
        return Err(AppError::parse_failed("Unterminated quoted field in CSV"));
    }
    if !field.is_empty() || !current_row.is_empty() {
        current_row.push(field.trim().to_string());
        if current_row.iter().any(|c| !c.is_empty()) {
            rows.push(current_row);
        }
    }

    Ok(rows)
}

fn is_condition_column(col_lower: &str) -> bool {
    matches!(
        col_lower,
        "condition"
            | "model"
            | "method"
            | "system"
            | "dataset"
            | "benchmark"
            | "split"
            | "task"
            | "experiment"
            | "config"
            | "variant"
            | "seed"
            | "run"
            | "setting"
            | "group"
    )
}

fn strip_uncertainty_suffix(col_lower: &str) -> Option<(&str, &'static str)> {
    for (suffix, hint) in [
        ("_uncertainty", "std"),
        ("_std", "std"),
        ("_stdev", "std"),
        ("_se", "std"),
        ("_err", "std"),
        ("_ci95", "ci95"),
        ("_ci", "ci"),
    ] {
        if let Some(base) = col_lower.strip_suffix(suffix)
            && !base.is_empty()
        {
            return Some((base, hint));
        }
    }
    None
}

fn parse_csv_fact_rows(csv_bytes: &[u8]) -> AppResult<Vec<ParsedFactRow>> {
    let text = std::str::from_utf8(csv_bytes)
        .map_err(|e| AppError::parse_failed(format!("CSV is not valid UTF-8: {e}")))?;
    let first_line = text.lines().next().unwrap_or("");
    let delimiter = if first_line.contains('\t') && !first_line.contains(',') {
        '\t'
    } else {
        ','
    };
    let records = parse_delimited_records(text, delimiter)?;
    if records.len() < 2 {
        return Err(AppError::parse_failed(
            "CSV must include a header row and at least one data row",
        ));
    }

    let headers: Vec<String> = records[0].iter().map(|h| h.trim().to_string()).collect();
    let lower_headers: Vec<String> = headers.iter().map(|h| h.to_ascii_lowercase()).collect();

    let find_col = |names: &[&str]| -> Option<usize> {
        lower_headers
            .iter()
            .position(|h| names.iter().any(|n| h == n))
    };

    let mut parsed = Vec::new();

    // Mode 1: Long/tidy schema (has both `metric` and `value` columns)
    if let (Some(metric_idx), Some(value_idx)) = (
        find_col(&["metric", "metric_name", "name"]),
        find_col(&["value", "score", "mean", "val"]),
    ) {
        let code_idx = find_col(&["fact_code", "code", "fact_id"]);
        let unc_col = find_col(&["uncertainty", "std", "stdev", "se", "err", "ci", "ci95"])
            .map(|idx| (idx, lower_headers[idx].as_str()));
        let unit_idx = find_col(&["unit", "units"]);
        let status_idx = find_col(&["status", "state"]);
        let cond_indices: Vec<usize> = lower_headers
            .iter()
            .enumerate()
            .filter_map(|(idx, h)| {
                if idx != metric_idx && idx != value_idx && is_condition_column(h) {
                    Some(idx)
                } else {
                    None
                }
            })
            .collect();

        for (row_offset, row) in records.iter().skip(1).enumerate() {
            let get_cell = |idx: usize| -> &str { row.get(idx).map(String::as_str).unwrap_or("") };
            let metric = get_cell(metric_idx).trim().to_string();
            if metric.is_empty() {
                continue;
            }
            let raw_val = get_cell(value_idx);
            let explicit_code = code_idx.and_then(|i| opt_trimmed(Some(get_cell(i))));
            let explicit_unc =
                unc_col.and_then(|(i, hint)| format_uncertainty_field(Some(get_cell(i)), Some(hint)));
            let explicit_unit = unit_idx.and_then(|i| opt_trimmed(Some(get_cell(i))));
            let explicit_status = status_idx.and_then(|i| parse_status_label(Some(get_cell(i))));

            let condition = if cond_indices.len() == 1 && lower_headers[cond_indices[0]] == "condition" {
                opt_trimmed(Some(get_cell(cond_indices[0])))
            } else {
                let parts: Vec<String> = cond_indices
                    .iter()
                    .filter_map(|&idx| {
                        let v = get_cell(idx).trim();
                        if v.is_empty() {
                            None
                        } else if lower_headers[idx] == "condition" {
                            Some(v.to_string())
                        } else {
                            Some(format!("{}={}", headers[idx], v))
                        }
                    })
                    .collect();
                if parts.is_empty() {
                    None
                } else {
                    Some(parts.join("; "))
                }
            };

            let (value, uncertainty, unit, status) =
                normalize_value_cell(raw_val, explicit_unc, explicit_unit, explicit_status);
            parsed.push(ParsedFactRow {
                fact_code: explicit_code,
                metric,
                value,
                uncertainty,
                unit,
                condition,
                locator: format!("row:{}", row_offset + 1),
                status,
            });
        }
        return Ok(parsed);
    }

    // Mode 2: Wide benchmark table (e.g., model, dataset, accuracy, accuracy_std, f1)
    let mut unc_map: HashMap<String, (usize, &'static str)> = HashMap::new();
    let mut unc_indices: HashMap<usize, bool> = HashMap::new();
    for (idx, h) in lower_headers.iter().enumerate() {
        if let Some((base, hint)) = strip_uncertainty_suffix(h) {
            unc_map.insert(base.to_string(), (idx, hint));
            unc_indices.insert(idx, true);
        }
    }

    let status_idx = find_col(&["status", "state"]);
    let unit_idx = find_col(&["unit", "units"]);
    let mut cond_indices = Vec::new();
    let mut metric_indices = Vec::new();
    for (idx, h) in lower_headers.iter().enumerate() {
        if Some(idx) == status_idx || Some(idx) == unit_idx || unc_indices.contains_key(&idx) {
            continue;
        }
        if is_condition_column(h) {
            cond_indices.push(idx);
        } else if !h.is_empty() {
            metric_indices.push(idx);
        }
    }

    if metric_indices.is_empty() {
        return Err(AppError::parse_failed(
            "CSV contains no recognizable metric columns",
        ));
    }

    for (row_offset, row) in records.iter().skip(1).enumerate() {
        let get_cell = |idx: usize| -> &str { row.get(idx).map(String::as_str).unwrap_or("") };
        let cond_parts: Vec<String> = cond_indices
            .iter()
            .filter_map(|&idx| {
                let v = get_cell(idx).trim();
                if v.is_empty() {
                    None
                } else {
                    Some(format!("{}={}", headers[idx], v))
                }
            })
            .collect();
        let condition = if cond_parts.is_empty() {
            None
        } else {
            Some(cond_parts.join("; "))
        };
        let explicit_status = status_idx.and_then(|i| parse_status_label(Some(get_cell(i))));
        let explicit_unit = unit_idx.and_then(|i| opt_trimmed(Some(get_cell(i))));

        for &m_idx in &metric_indices {
            let metric_header = &headers[m_idx];
            let metric_lower = &lower_headers[m_idx];
            let raw_val = get_cell(m_idx);
            let explicit_unc = unc_map.get(metric_lower).and_then(|&(u_idx, hint)| {
                format_uncertainty_field(Some(get_cell(u_idx)), Some(hint))
            });
            let (value, uncertainty, unit, status) = normalize_value_cell(
                raw_val,
                explicit_unc,
                explicit_unit.clone(),
                explicit_status,
            );
            parsed.push(ParsedFactRow {
                fact_code: None,
                metric: metric_header.clone(),
                value,
                uncertainty,
                unit,
                condition: condition.clone(),
                locator: format!("row:{},col:{}", row_offset + 1, metric_header),
                status,
            });
        }
    }

    Ok(parsed)
}

fn json_scalar_to_string(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::Null => None,
        serde_json::Value::Bool(b) => Some(b.to_string()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::String(s) => Some(s.clone()),
        _ => None,
    }
}

fn parse_fact_object(
    obj: &serde_json::Map<String, serde_json::Value>,
    fallback_metric: Option<&str>,
    fallback_condition: Option<&str>,
    locator: String,
) -> Option<ParsedFactRow> {
    let metric = obj
        .get("metric")
        .or_else(|| obj.get("name"))
        .and_then(json_scalar_to_string)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| fallback_metric.map(ToOwned::to_owned))?;

    let val_entry = obj
        .get("value")
        .or_else(|| obj.get("score"))
        .or_else(|| obj.get("mean"));

    let raw_value = match val_entry {
        Some(serde_json::Value::Null) | None => "null".to_string(),
        Some(other) => json_scalar_to_string(other).unwrap_or_else(|| other.to_string()),
    };

    let explicit_code = obj
        .get("factCode")
        .or_else(|| obj.get("fact_code"))
        .or_else(|| obj.get("code"))
        .and_then(json_scalar_to_string)
        .and_then(|s| opt_trimmed(Some(&s)));

    let explicit_unc = [
        ("uncertainty", "std"),
        ("std", "std"),
        ("stdev", "std"),
        ("se", "std"),
        ("err", "std"),
        ("ci95", "ci95"),
        ("ci", "ci"),
    ]
    .iter()
    .find_map(|(k, hint)| {
        obj.get(*k)
            .and_then(json_scalar_to_string)
            .and_then(|s| format_uncertainty_field(Some(&s), Some(hint)))
    });

    let explicit_unit = obj
        .get("unit")
        .or_else(|| obj.get("units"))
        .and_then(json_scalar_to_string)
        .and_then(|s| opt_trimmed(Some(&s)));

    let explicit_status = obj
        .get("status")
        .or_else(|| obj.get("state"))
        .and_then(json_scalar_to_string)
        .and_then(|s| parse_status_label(Some(&s)))
        .or(if matches!(val_entry, Some(serde_json::Value::Null)) {
            Some(ResultFactStatus::Null)
        } else {
            None
        });

    let condition = obj
        .get("condition")
        .and_then(json_scalar_to_string)
        .and_then(|s| opt_trimmed(Some(&s)))
        .or_else(|| {
            let mut parts = Vec::new();
            for key in ["model", "method", "dataset", "benchmark", "split", "setting"] {
                if let Some(val) = obj
                    .get(key)
                    .and_then(json_scalar_to_string)
                    .and_then(|s| opt_trimmed(Some(&s)))
                {
                    parts.push(format!("{key}={val}"));
                }
            }
            if parts.is_empty() {
                fallback_condition.map(ToOwned::to_owned)
            } else {
                Some(parts.join("; "))
            }
        });

    let (value, uncertainty, unit, status) =
        normalize_value_cell(&raw_value, explicit_unc, explicit_unit, explicit_status);

    Some(ParsedFactRow {
        fact_code: explicit_code,
        metric,
        value,
        uncertainty,
        unit,
        condition,
        locator,
        status,
    })
}

fn collect_json_object_facts(
    obj: &serde_json::Map<String, serde_json::Value>,
    path_parts: &mut Vec<String>,
    out: &mut Vec<ParsedFactRow>,
) {
    let mut keys: Vec<&String> = obj.keys().collect();
    keys.sort();

    for key in keys {
        let val = &obj[key];
        path_parts.push(key.clone());
        let locator = format!("$.{}", path_parts.join("."));
        let parent_condition = if path_parts.len() > 1 {
            Some(path_parts[..path_parts.len() - 1].join("/"))
        } else {
            None
        };

        match val {
            serde_json::Value::Object(sub) => {
                if sub.contains_key("value")
                    || sub.contains_key("score")
                    || sub.contains_key("mean")
                {
                    if let Some(row) = parse_fact_object(
                        sub,
                        Some(key.as_str()),
                        parent_condition.as_deref(),
                        locator,
                    ) {
                        out.push(row);
                    }
                } else {
                    collect_json_object_facts(sub, path_parts, out);
                }
            }
            serde_json::Value::Array(arr) => {
                for (idx, item) in arr.iter().enumerate() {
                    let elem_loc = format!("{locator}[{idx}]");
                    if let Some(item_obj) = item.as_object()
                        && let Some(row) = parse_fact_object(
                            item_obj,
                            Some(key.as_str()),
                            parent_condition.as_deref(),
                            elem_loc,
                        )
                    {
                        out.push(row);
                    }
                }
            }
            serde_json::Value::Null => {
                out.push(ParsedFactRow {
                    fact_code: None,
                    metric: key.clone(),
                    value: "null".to_string(),
                    uncertainty: None,
                    unit: None,
                    condition: parent_condition,
                    locator,
                    status: ResultFactStatus::Null,
                });
            }
            serde_json::Value::Number(n) => {
                out.push(ParsedFactRow {
                    fact_code: None,
                    metric: key.clone(),
                    value: n.to_string(),
                    uncertainty: None,
                    unit: None,
                    condition: parent_condition,
                    locator,
                    status: ResultFactStatus::Observed,
                });
            }
            serde_json::Value::String(s) => {
                let (value, uncertainty, unit, status) =
                    normalize_value_cell(s, None, None, None);
                out.push(ParsedFactRow {
                    fact_code: None,
                    metric: key.clone(),
                    value,
                    uncertainty,
                    unit,
                    condition: parent_condition,
                    locator,
                    status,
                });
            }
            serde_json::Value::Bool(b) => {
                out.push(ParsedFactRow {
                    fact_code: None,
                    metric: key.clone(),
                    value: b.to_string(),
                    uncertainty: None,
                    unit: None,
                    condition: parent_condition,
                    locator,
                    status: ResultFactStatus::Observed,
                });
            }
        }
        path_parts.pop();
    }
}

fn parse_json_fact_rows(json_bytes: &[u8]) -> AppResult<Vec<ParsedFactRow>> {
    let root: serde_json::Value = serde_json::from_slice(json_bytes)
        .map_err(|e| AppError::json_invalid(format!("Invalid result facts JSON: {e}")))?;

    let mut out = Vec::new();
    match &root {
        serde_json::Value::Array(arr) => {
            for (idx, item) in arr.iter().enumerate() {
                if let Some(obj) = item.as_object()
                    && let Some(row) = parse_fact_object(obj, None, None, format!("$[{idx}]"))
                {
                    out.push(row);
                }
            }
        }
        serde_json::Value::Object(map) => {
            // Check canonical array wrappers first (`facts`, `results`, `metrics`)
            let wrapper = ["facts", "results", "metrics"]
                .iter()
                .find_map(|k| map.get(*k).and_then(|v| v.as_array()).map(|a| (*k, a)));
            if let Some((wrapper_key, arr)) = wrapper {
                for (idx, item) in arr.iter().enumerate() {
                    if let Some(obj) = item.as_object()
                        && let Some(row) =
                            parse_fact_object(obj, None, None, format!("$.{wrapper_key}[{idx}]"))
                    {
                        out.push(row);
                    }
                }
            } else {
                let mut path_parts = Vec::new();
                collect_json_object_facts(map, &mut path_parts, &mut out);
            }
        }
        _ => {
            return Err(AppError::parse_failed(
                "Result facts JSON root must be an object or array",
            ));
        }
    }

    if out.is_empty() {
        return Err(AppError::parse_failed(
            "No result facts found in JSON payload",
        ));
    }
    Ok(out)
}

fn persist_parsed_facts(
    conn: &mut Connection,
    project_id: &str,
    source_file: &str,
    sha256: String,
    rows: Vec<ParsedFactRow>,
) -> AppResult<ResultFactImportReport> {
    let pid = project_id.trim().to_string();
    ensure_project_exists(conn, &pid)?;
    let src = source_file.trim().to_string();

    // Load existing `(source_file, locator) -> fact_code` and max N### for deterministic idempotency
    let mut existing_by_locator: HashMap<(String, String), String> = HashMap::new();
    let mut max_num = 0u32;
    {
        let mut stmt = conn.prepare(
            "SELECT fact_code, source_file, locator FROM result_fact WHERE project_id = ?1",
        )?;
        let qrows = stmt.query_map([&pid], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?;
        for r in qrows {
            let (code, sf, loc) = r?;
            if let Some(n) = parse_fact_code_num(&code)
                && n > max_num
            {
                max_num = n;
            }
            if let (Some(sf_s), Some(loc_s)) = (sf, loc) {
                existing_by_locator.insert((sf_s, loc_s), code);
            }
        }
    }

    let now = now_millis();
    let tx = conn.transaction()?;
    let mut assigned_codes = Vec::with_capacity(rows.len());

    for row in rows {
        let code = if let Some(explicit) = row.fact_code {
            if let Some(n) = parse_fact_code_num(&explicit)
                && n > max_num
            {
                max_num = n;
            }
            explicit
        } else if let Some(existing) = existing_by_locator.get(&(src.clone(), row.locator.clone()))
        {
            existing.clone()
        } else {
            max_num += 1;
            format!("N{max_num:03}")
        };

        let id = Uuid::now_v7().to_string();
        tx.execute(
            "INSERT INTO result_fact (
                id, project_id, fact_code, metric, value, uncertainty, unit,
                condition, source_file, locator, sha256, status, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)
             ON CONFLICT(project_id, fact_code) DO UPDATE SET
                metric = excluded.metric,
                value = excluded.value,
                uncertainty = excluded.uncertainty,
                unit = excluded.unit,
                condition = excluded.condition,
                source_file = excluded.source_file,
                locator = excluded.locator,
                sha256 = excluded.sha256,
                status = excluded.status,
                updated_at = excluded.updated_at",
            params![
                &id,
                &pid,
                &code,
                &row.metric,
                &row.value,
                &row.uncertainty,
                &row.unit,
                &row.condition,
                &src,
                &row.locator,
                &sha256,
                row.status.as_str(),
                now
            ],
        )?;
        assigned_codes.push(code);
    }
    tx.commit()?;

    let mut facts = Vec::with_capacity(assigned_codes.len());
    for code in assigned_codes {
        let fact = conn.query_row(
            "SELECT id, project_id, fact_code, metric, value, uncertainty, unit,
                    condition, source_file, locator, sha256, status, created_at, updated_at
             FROM result_fact
             WHERE project_id = ?1 AND fact_code = ?2",
            params![&pid, &code],
            map_result_fact_row,
        )?;
        facts.push(fact);
    }

    Ok(ResultFactImportReport {
        project_id: pid,
        source_file: src,
        sha256,
        imported_count: facts.len(),
        facts,
    })
}

pub fn import_result_facts_from_csv(
    conn: &mut Connection,
    project_id: &str,
    source_file: &str,
    csv_bytes: &[u8],
) -> AppResult<ResultFactImportReport> {
    let digest = sha256_hex(csv_bytes);
    let rows = parse_csv_fact_rows(csv_bytes)?;
    persist_parsed_facts(conn, project_id, source_file, digest, rows)
}

pub fn import_result_facts_from_json(
    conn: &mut Connection,
    project_id: &str,
    source_file: &str,
    json_bytes: &[u8],
) -> AppResult<ResultFactImportReport> {
    let digest = sha256_hex(json_bytes);
    let rows = parse_json_fact_rows(json_bytes)?;
    persist_parsed_facts(conn, project_id, source_file, digest, rows)
}

pub fn import_result_facts_from_file(
    conn: &mut Connection,
    project_id: &str,
    path: &Path,
) -> AppResult<ResultFactImportReport> {
    if !path.exists() {
        return Err(AppError::file_not_found(&path.display().to_string()));
    }
    let bytes = std::fs::read(path)?;
    let source_file = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| path.display().to_string());

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());

    match ext.as_deref() {
        Some("json") => import_result_facts_from_json(conn, project_id, &source_file, &bytes),
        Some("csv" | "tsv") => import_result_facts_from_csv(conn, project_id, &source_file, &bytes),
        _ => {
            let first_non_ws = bytes
                .iter()
                .copied()
                .find(|b| !b.is_ascii_whitespace());
            if matches!(first_non_ws, Some(b'{' | b'[')) {
                import_result_facts_from_json(conn, project_id, &source_file, &bytes)
            } else {
                import_result_facts_from_csv(conn, project_id, &source_file, &bytes)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_memory;
    use crate::research::library::{research_paper_create, research_project_upsert};
    use crate::research::types::{PaperCreateInput, ResearchProjectInput};
    use tempfile::tempdir;

    fn seed_project_and_paper(conn: &Connection) -> (String, String) {
        let proj = research_project_upsert(
            conn,
            ResearchProjectInput {
                title: "Benchmark Study".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        let paper = research_paper_create(
            conn,
            PaperCreateInput {
                project_id: Some(proj.id.clone()),
                title: "Attention Is All You Need".to_string(),
                authors: Some(vec!["Ashish Vaswani".to_string()]),
                year: Some(2017),
                ..Default::default()
            },
        )
        .unwrap();
        (proj.id, paper.id)
    }

    #[test]
    fn crud_roundtrip_for_all_six_blackboard_tables() {
        let mut conn = open_memory().unwrap();
        let (project_id, paper_id) = seed_project_and_paper(&conn);

        // 1. Charter
        assert!(get_charter(&conn, &project_id).unwrap().is_none());
        let charter = upsert_charter(
            &conn,
            ResearchCharterUpsertInput {
                project_id: project_id.clone(),
                rq: Some("Does retrieval improve factual accuracy?".to_string()),
                sub_questions: Some(vec!["SQ1: Latency impact?".to_string()]),
                scope_in: Some("CS / NLP".to_string()),
                scope_out: Some("Non-English".to_string()),
                target_venue: Some("ACL".to_string()),
                status: Some(CharterStatus::Locked),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(charter.target_venue, "acl");
        assert_eq!(charter.status, CharterStatus::Locked);
        assert_eq!(
            get_charter(&conn, &project_id).unwrap().unwrap().rq.as_deref(),
            Some("Does retrieval improve factual accuracy?")
        );

        // 2. Screening + batch decide
        let s1 = upsert_screening(
            &conn,
            ResearchScreeningUpsertInput {
                project_id: project_id.clone(),
                paper_id: Some(paper_id.clone()),
                title: "Attention Is All You Need".to_string(),
                authors: Some(vec!["Vaswani".to_string()]),
                year: Some(2017),
                ..Default::default()
            },
        )
        .unwrap();
        let s2 = upsert_screening(
            &conn,
            ResearchScreeningUpsertInput {
                project_id: project_id.clone(),
                external_id: Some("arxiv:2401.00001".to_string()),
                title: "Unrelated Paper".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(list_screening(&conn, &project_id, None).unwrap().len(), 2);

        let decided = batch_decide_screening(
            &mut conn,
            &project_id,
            &[
                ScreeningDecisionItem {
                    screening_id: s1.id.clone(),
                    stage: ScreeningStage::FtIn,
                    reason: Some("Core transformer baseline".to_string()),
                    decided_by: Some("human".to_string()),
                },
                ScreeningDecisionItem {
                    screening_id: s2.id.clone(),
                    stage: ScreeningStage::TaOut,
                    reason: Some("Out of scope".to_string()),
                    decided_by: Some("human".to_string()),
                },
            ],
        )
        .unwrap();
        assert_eq!(decided.len(), 2);
        assert_eq!(
            list_screening(&conn, &project_id, Some(ScreeningStage::FtIn))
                .unwrap()
                .len(),
            1
        );

        // 3. Paper Evidence (unique per project + paper)
        let ev1 = upsert_paper_evidence(
            &conn,
            PaperEvidenceUpsertInput {
                project_id: project_id.clone(),
                paper_id: paper_id.clone(),
                problem: Some("Sequence transduction".to_string()),
                method: Some("Self-attention".to_string()),
                metrics: Some(serde_json::json!([{"name": "BLEU", "value": 28.4}])),
                verified_by_human: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
        let ev2 = upsert_paper_evidence(
            &conn,
            PaperEvidenceUpsertInput {
                project_id: project_id.clone(),
                paper_id: paper_id.clone(),
                problem: Some("Sequence transduction".to_string()),
                method: Some("Multi-head self-attention".to_string()),
                verified_by_human: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(ev1.id, ev2.id);
        assert!(ev2.verified_by_human);
        assert_eq!(list_paper_evidence(&conn, &project_id).unwrap().len(), 1);

        // 4. Result Fact
        let rf = upsert_result_fact(
            &conn,
            ResultFactUpsertInput {
                project_id: project_id.clone(),
                metric: "Accuracy".to_string(),
                value: "94.2".to_string(),
                uncertainty: Some("±0.3".to_string()),
                unit: Some("%".to_string()),
                condition: Some("Ours".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(rf.fact_code, "N001");
        assert_eq!(list_result_facts(&conn, &project_id).unwrap().len(), 1);

        // 5. Manuscript Section (version increments on draft change)
        let mut glossary = BTreeMap::new();
        glossary.insert("RAG".to_string(), "Retrieval-Augmented Generation".to_string());
        let sec_v1 = upsert_manuscript_section(
            &conn,
            ManuscriptSectionUpsertInput {
                project_id: project_id.clone(),
                ord: Some(1),
                slug: "results".to_string(),
                title: "Results".to_string(),
                draft_md: Some("Initial draft".to_string()),
                glossary: Some(glossary),
                status: Some(ManuscriptSectionStatus::Draft),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(sec_v1.version, 1);

        let sec_v2 = upsert_manuscript_section(
            &conn,
            ManuscriptSectionUpsertInput {
                id: Some(sec_v1.id.clone()),
                project_id: project_id.clone(),
                ord: Some(1),
                slug: "results".to_string(),
                title: "Results".to_string(),
                draft_md: Some("Updated draft with {{fact:N001}}".to_string()),
                status: Some(ManuscriptSectionStatus::Audited),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(sec_v2.version, 2);
        assert_eq!(sec_v2.glossary.get("RAG").map(String::as_str), Some("Retrieval-Augmented Generation"));
        assert_eq!(list_manuscript_sections(&conn, &project_id).unwrap().len(), 1);

        // 6. Claim Audit
        let claim = upsert_claim_audit(
            &conn,
            ClaimAuditUpsertInput {
                project_id: project_id.clone(),
                section_id: Some(sec_v2.id.clone()),
                claim_code: "C001".to_string(),
                claim_text: "Our method achieves 94.2% accuracy.".to_string(),
                evidence_links: Some(serde_json::json!(["N001"])),
                audit_status: Some(ClaimAuditStatus::Supported),
                auditor_note: Some("Verified against N001".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(claim.claim_hash.len(), 64);
        assert_eq!(
            list_claim_audits(&conn, &project_id, Some(&sec_v2.id))
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn csv_and_json_result_fact_importers_are_deterministic_with_sha256() {
        let mut conn = open_memory().unwrap();
        let (project_id, _) = seed_project_and_paper(&conn);

        // Tidy CSV with inline uncertainty, separate std, pending, and null statuses
        let csv_data = b"metric,value,std,unit,condition,status\n\
accuracy,\"94.2 \xC2\xB1 0.3\",,%,Ours,observed\n\
f1,91.5,0.4,%,Ours,observed\n\
ablation_acc,TBD,,,No-RAG,pending\n\
latency_ms,null,,,Baseline,\n";
        let expected_csv_sha = sha256_hex(csv_data);

        let r1 = import_result_facts_from_csv(&mut conn, &project_id, "eval.csv", csv_data).unwrap();
        assert_eq!(r1.sha256, expected_csv_sha);
        assert_eq!(r1.imported_count, 4);
        assert_eq!(r1.facts[0].fact_code, "N001");
        assert_eq!(r1.facts[0].value, "94.2");
        assert_eq!(r1.facts[0].uncertainty.as_deref(), Some("±0.3"));
        assert_eq!(r1.facts[0].unit.as_deref(), Some("%"));
        assert_eq!(r1.facts[0].status, ResultFactStatus::Observed);

        assert_eq!(r1.facts[1].fact_code, "N002");
        assert_eq!(r1.facts[1].uncertainty.as_deref(), Some("±0.4"));

        assert_eq!(r1.facts[2].fact_code, "N003");
        assert_eq!(r1.facts[2].status, ResultFactStatus::Pending);

        assert_eq!(r1.facts[3].fact_code, "N004");
        assert_eq!(r1.facts[3].status, ResultFactStatus::Null);

        // Re-importing the same CSV reuses N001..N004 stably without duplicating!
        let r1_again =
            import_result_facts_from_csv(&mut conn, &project_id, "eval.csv", csv_data).unwrap();
        assert_eq!(r1_again.facts[0].fact_code, "N001");
        assert_eq!(r1_again.facts[3].fact_code, "N004");
        assert_eq!(list_result_facts(&conn, &project_id).unwrap().len(), 4);

        // JSON file import (nested + structured objects) continues numbering at N005..
        let dir = tempdir().unwrap();
        let json_path = dir.path().join("metrics.json");
        let json_payload = br#"{
          "results": [
            {"metric": "bleu", "value": 34.6, "ci": "[34.1, 35.1]", "condition": "WMT14"},
            {"metric": "perplexity", "value": null, "condition": "OOD"}
          ]
        }"#;
        std::fs::write(&json_path, json_payload).unwrap();

        let r2 = import_result_facts_from_file(&mut conn, &project_id, &json_path).unwrap();
        assert_eq!(r2.source_file, "metrics.json");
        assert_eq!(r2.sha256, sha256_hex(json_payload));
        assert_eq!(r2.imported_count, 2);
        assert_eq!(r2.facts[0].fact_code, "N005");
        assert_eq!(r2.facts[0].metric, "bleu");
        assert_eq!(r2.facts[0].value, "34.6");
        assert_eq!(r2.facts[0].uncertainty.as_deref(), Some("[34.1, 35.1]"));
        assert_eq!(r2.facts[1].fact_code, "N006");
        assert_eq!(r2.facts[1].status, ResultFactStatus::Null);

        // Wide CSV table with paired `_std` column
        let wide_csv = b"model,dataset,acc,acc_std\nOurs,GSM8K,88.4%,0.5\n";
        let r3 = import_result_facts_from_csv(&mut conn, &project_id, "wide.csv", wide_csv).unwrap();
        assert_eq!(r3.imported_count, 1);
        assert_eq!(r3.facts[0].fact_code, "N007");
        assert_eq!(r3.facts[0].metric, "acc");
        assert_eq!(r3.facts[0].value, "88.4");
        assert_eq!(r3.facts[0].uncertainty.as_deref(), Some("±0.5"));
        assert_eq!(r3.facts[0].unit.as_deref(), Some("%"));
        assert_eq!(
            r3.facts[0].condition.as_deref(),
            Some("model=Ours; dataset=GSM8K")
        );
    }
}
