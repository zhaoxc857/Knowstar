//! Versioned review data shared by import, generation, export and IPC.
use crate::error::{AppError, AppResult};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub const REVIEW_QUOTE_TTL_MS: i64 = 15 * 60 * 1000;
/// Per-course values inside rs_day_budget.allocations_json. The map's keys
/// identify the courses, including those frozen outside the current preview.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoredAllocation {
    pub minutes: i64,
    pub locked_minutes: Option<i64>,
    pub requested_minutes: Option<i64>,
    pub plan_ids: Vec<String>,
}

/// Encode opaque IDs without delimiter collisions. The day is deliberately not
/// part of the identity so a manual reschedule still completes all sources.
pub fn occurrence_key(course: &str, kind: &str, activity: &str, round: &str) -> String {
    serde_json::json!(["v1", course, kind, activity, round]).to_string()
}

const JS_MAX: u64 = (1 << 53) - 1;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SourceRange {
    pub material_id: String,
    pub revision: String,
    pub start_page: i32,
    pub end_page: i32,
}
#[derive(Clone, Debug)]
pub struct SourceUnit {
    pub material_id: String,
    pub revision: String,
    pub page: i32,
    pub reader_page: Option<i32>,
    pub page_digest: String,
    pub state: String,
    pub text: String,
    pub chunk_ids: Vec<String>,
    pub image_ids: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStyle {
    Layered,
    Primer,
    Cram,
    Exam,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ReviewScopeKind {
    Course,
    Material,
    Plan,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ReviewDetail {
    Brief,
    Standard,
    Deep,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ReviewLanguage {
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en-US")]
    EnUs,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ReviewRecordType {
    Mistakes,
    Notes,
    Mastery,
    Attempts,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum QuoteKind {
    Analysis,
    Compose,
    Overview,
    PersonalMistakes,
    PersonalNotes,
    PersonalMastery,
    PersonalAttempts,
    Retest,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ReviewKind {
    General,
    Personal,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ReviewRefState {
    Ready,
    Partial,
    Unreadable,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ReviewCoverageState {
    Complete,
    Partial,
    Unreadable,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewPart {
    pub range: SourceRange,
    pub style: ReviewStyle,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PersonalSelection {
    pub record_type: ReviewRecordType,
    pub ranges: Vec<SourceRange>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PersonalScope {
    #[serde(deserialize_with = "nullable")]
    pub base_artifact_id: Option<String>,
    pub selections: Vec<PersonalSelection>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewDraft {
    pub scope_kind: ReviewScopeKind,
    pub scope_id: String,
    pub parts: Vec<ReviewPart>,
    pub out_lang: ReviewLanguage,
    pub detail: ReviewDetail,
    #[serde(deserialize_with = "nullable")]
    pub title: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub custom_prompt: Option<String>,
    pub addon_skill_ids: Vec<String>,
    pub force_reanalysis: bool,
    #[serde(deserialize_with = "nullable")]
    pub personal: Option<PersonalScope>,
    pub prepare_retests: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_override: Option<crate::settings::ModelRef>,
    /// Use imported text for uncached pages. Legacy quotes keep their original pipeline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_source: Option<bool>,
}

/// Resolve a one-off selection against the live catalog without changing role defaults.
pub(crate) fn resolve_review_model(
    conn: &rusqlite::Connection,
    secrets: &dyn crate::secrets::SecretStore,
    role: crate::settings::ModelRole,
    model: &crate::settings::ModelRef,
) -> AppResult<crate::skills::executor::ResolvedRoleTarget> {
    if model.provider_id.trim().is_empty() || model.model.trim().is_empty() {
        return Err(AppError::invalid_input("请选择可用的模型"));
    }
    let model_caps = crate::providers::load_model_caps_map(conn, &model.provider_id)?;
    if !model_caps.contains_key(&model.model) {
        return Err(AppError::invalid_input("所选模型已不可用，请重新选择"));
    }
    let config = crate::providers::get_provider_config(conn, secrets, &model.provider_id)?;
    Ok(crate::skills::executor::ResolvedRoleTarget {
        role,
        config,
        model_caps,
        model: model.model.clone(),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuoteLine {
    pub kind: QuoteKind,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    #[serde(deserialize_with = "nullable")]
    pub cost_cny: Option<f64>,
    pub reused_units: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewTarget {
    pub kind: QuoteKind,
    pub provider_id: String,
    pub model_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewQuote {
    pub quote_id: String,
    pub digest: String,
    pub lines: Vec<QuoteLine>,
    pub warnings: Vec<String>,
    pub max_retest_count: u32,
    pub targets: Vec<ReviewTarget>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewStart {
    pub quote_id: String,
    pub digest: String,
    pub request_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewRef {
    pub key: String,
    pub material_id: String,
    pub material_title: String,
    pub revision: String,
    pub page: i32,
    #[serde(deserialize_with = "nullable")]
    pub chunk_id: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub image_id: Option<String>,
    pub state: ReviewRefState,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewCoverage {
    pub material_id: String,
    pub page: i32,
    pub state: ReviewCoverageState,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewMeta {
    pub version: u8,
    pub digest: String,
    pub kind: ReviewKind,
    pub base_artifact_id: Option<String>,
    pub parts: Vec<ReviewPart>,
    pub refs: Vec<ReviewRef>,
    pub coverage: Vec<ReviewCoverage>,
}

// A nullable field is still a required part of the versioned wire shape.
fn nullable<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    Option::<T>::deserialize(d)
}

fn blank(s: &str) -> bool {
    s.trim().is_empty()
}
fn invalid_output() -> AppError {
    AppError::new("review_output_invalid", "Invalid review response")
}

impl SourceRange {
    // A chapter can span adjacent styles. Never bridge gaps or revisions.
    fn covered_by(&self, ordered: &[&SourceRange]) -> bool {
        if !self.valid() {
            return false;
        }
        let mut next = self.start_page;
        for range in ordered {
            if range.start_page > next {
                break;
            }
            if range.end_page < next
                || range.material_id != self.material_id
                || range.revision != self.revision
            {
                continue;
            }
            if range.end_page >= self.end_page {
                return true;
            }
            next = range.end_page + 1;
        }
        false
    }

    pub fn valid(&self) -> bool {
        !blank(&self.material_id)
            && !blank(&self.revision)
            && self.start_page >= 1
            && self.start_page <= self.end_page
    }
}

impl ReviewDraft {
    /// Check structural invariants before looking up scope membership and current revisions.
    pub fn validate(&self) -> AppResult<()> {
        let mut addons = HashSet::new();
        if blank(&self.scope_id)
            || self.parts.is_empty()
            || self.addon_skill_ids.len() > 4
            || self
                .addon_skill_ids
                .iter()
                .any(|id| blank(id) || !addons.insert(id.trim()))
            || self.parts.iter().any(|p| {
                !p.range.valid()
                    || (self.scope_kind == ReviewScopeKind::Material
                        && p.range.material_id != self.scope_id)
            })
        {
            return Err(AppError::new(
                "review_scope_invalid",
                "Invalid review selection",
            ));
        }
        if let Some(scope) = &self.personal {
            let cannot_append = scope
                .base_artifact_id
                .as_deref()
                .is_some_and(|id| blank(id) || self.force_reanalysis || self.prepare_retests);
            let mut ordered: Vec<_> = self.parts.iter().map(|p| &p.range).collect();
            ordered.sort_unstable_by_key(|r| r.start_page);
            if cannot_append
                || scope.selections.is_empty()
                || scope.selections.iter().any(|s| {
                    s.ranges.is_empty() || s.ranges.iter().any(|r| !r.covered_by(&ordered))
                })
            {
                return Err(AppError::new(
                    "review_history_denied",
                    "Invalid personal selection",
                ));
            }
        }
        Ok(())
    }
}

impl ReviewStart {
    pub fn validate(&self) -> AppResult<()> {
        if blank(&self.quote_id) || blank(&self.digest) || blank(&self.request_id) {
            return Err(AppError::new(
                "review_quote_stale",
                "Invalid review confirmation",
            ));
        }
        Ok(())
    }
}

impl ReviewQuote {
    pub fn validate(&self) -> AppResult<()> {
        let mut seen = HashSet::new();
        if blank(&self.quote_id)
            || blank(&self.digest)
            || (self.max_retest_count > 0) != self.lines.iter().any(|l| l.kind == QuoteKind::Retest)
            || self.warnings.iter().any(|s| blank(s))
            || self.lines.is_empty()
            || self.targets.iter().any(|t| {
                blank(&t.provider_id)
                    || blank(&t.model_id)
                    || !seen.insert((t.kind, &t.provider_id, &t.model_id))
                    || self
                        .lines
                        .iter()
                        .filter(|l| {
                            l.kind == t.kind && (l.prompt_tokens > 0 || l.completion_tokens > 0)
                        })
                        .count()
                        != self
                            .targets
                            .iter()
                            .filter(|other| other.kind == t.kind)
                            .count()
            })
            || self.lines.iter().any(|l| {
                (l.prompt_tokens == 0
                    && l.completion_tokens == 0
                    && l.cost_cny.is_some_and(|c| c > 0.0))
                    || l.prompt_tokens > JS_MAX
                    || l.completion_tokens > JS_MAX
                    || l.reused_units > JS_MAX
                    || l.cost_cny
                        .is_some_and(|x| !(0.0..=JS_MAX as f64).contains(&x))
                    || ((l.prompt_tokens > 0 || l.completion_tokens > 0)
                        && !self.targets.iter().any(|t| t.kind == l.kind))
            })
        {
            return Err(invalid_output());
        }
        Ok(())
    }
}

impl ReviewMeta {
    /// Validate local joins. The publisher additionally verifies images, hidden pages
    /// and exact coverage against its immutable source manifest.
    pub fn validate(&self) -> AppResult<()> {
        if self.version != 1
            || blank(&self.digest)
            || self.parts.is_empty()
            || self.coverage.is_empty()
            || (self.kind == ReviewKind::Personal) != self.base_artifact_id.is_some()
            || self.base_artifact_id.as_deref().is_some_and(blank)
            || self.parts.iter().any(|p| !p.range.valid())
        {
            return Err(invalid_output());
        }
        let mut ranges: Vec<_> = self.parts.iter().map(|p| &p.range).collect();
        ranges.sort_unstable_by_key(|r| (&r.material_id, r.start_page));
        if ranges.windows(2).any(|pair| {
            let (a, b) = (pair[0], pair[1]);
            a.material_id == b.material_id
                && (a.revision != b.revision || a.end_page >= b.start_page)
        }) {
            return Err(invalid_output());
        }
        let contains = |id: &str, page: i32, revision: Option<&str>| {
            self.parts.iter().any(|part| {
                let r = &part.range;
                r.material_id == id
                    && revision.is_none_or(|v| v == r.revision)
                    && (r.start_page..=r.end_page).contains(&page)
            })
        };
        let mut covered = HashMap::new();
        for c in &self.coverage {
            if !contains(&c.material_id, c.page, None)
                || covered.insert((&c.material_id, c.page), c.state).is_some()
            {
                return Err(invalid_output());
            }
        }
        let mut keys = HashSet::new();
        for r in &self.refs {
            let state = match r.state {
                ReviewRefState::Ready => ReviewCoverageState::Complete,
                ReviewRefState::Partial => ReviewCoverageState::Partial,
                ReviewRefState::Unreadable => ReviewCoverageState::Unreadable,
            };
            if blank(&r.key)
                || !keys.insert(&r.key)
                || blank(&r.material_title)
                || r.material_title.contains(['/', '\\'])
                || r.image_id.as_deref().is_some_and(blank)
                || r.chunk_id.as_deref().is_some_and(blank)
                || !contains(&r.material_id, r.page, Some(&r.revision))
                || covered.get(&(&r.material_id, r.page)) != Some(&state)
            {
                return Err(invalid_output());
            }
        }
        Ok(())
    }
}
/// Runs inside the existing move transaction before the source course is
/// retired. Explicit IDs include section-only and implicit-course records
/// that cannot be distinguished from existing destination rows after a move.
pub(crate) fn on_material_reassigned(
    tx: &rusqlite::Transaction<'_>,
    material_id: &str,
    old_course_id: &str,
    new_course_id: &str,
    moved_kps: &[String],
    moved_questions: &[String],
) -> AppResult<()> {
    use rusqlite::params;
    if old_course_id == new_course_id {
        return Ok(());
    }
    let conflict = || AppError::new("review_move_conflict", "");
    let questions = serde_json::to_string(moved_questions)?;
    let kps = serde_json::to_string(moved_kps)?;

    // Check actual source ownership after the domain move. Do not touch
    // shared legacy questions which stayed behind, split a retest batch,
    // or strand claimed questions outside the plan required by Topic::load.
    let inconsistent: bool = tx.query_row(
        "WITH moved_q AS (SELECT value AS id FROM json_each(?1)),
              moved_k AS (SELECT value AS id FROM json_each(?2)),
              affected AS (
                SELECT id,batch_id,course_id,kp_id,question_id FROM rs_retest
                WHERE kp_id IN moved_k OR question_id IN moved_q
              )
         SELECT EXISTS(
            SELECT 1 FROM question_kp x JOIN knowledge_point k ON k.id=x.kp_id
            WHERE x.question_id IN moved_q AND k.deleted_at IS NULL
              AND (k.id NOT IN moved_k OR k.course_id<>?4)
         ) OR EXISTS(
            SELECT 1 FROM question_kp x JOIN question q ON q.id=x.question_id
            WHERE x.kp_id IN moved_k AND q.deleted_at IS NULL AND q.course_id<>?4 AND (
                EXISTS(SELECT 1 FROM rs_card_session s WHERE s.question_id=q.id)
                OR EXISTS(SELECT 1 FROM rs_guide_card g WHERE g.question_id=q.id))
         ) OR EXISTS(
            SELECT 1 FROM affected WHERE course_id<>?3 OR kp_id NOT IN moved_k
              OR (question_id IS NOT NULL AND question_id NOT IN moved_q)
         ) OR EXISTS(
            SELECT 1 FROM rs_retest WHERE batch_id IN (SELECT batch_id FROM affected)
              AND (status='generating' OR id NOT IN (SELECT id FROM affected))
         ) OR EXISTS(
            SELECT 1 FROM rs_retest t JOIN affected a ON t.id=a.id
            JOIN knowledge_point k ON k.id=t.kp_id
            WHERE t.status IN ('reserved','started') AND t.quote_id IS NOT NULL
              AND t.request_json->>'$.planId' IS NOT NULL
              AND NOT EXISTS(
                SELECT 1 FROM study_plan p
                WHERE p.id=t.request_json->>'$.planId' AND p.deleted_at IS NULL AND (
                   EXISTS(SELECT 1 FROM plan_material WHERE plan_id=p.id AND material_id=k.material_id)
                   OR (p.course_id=?4 AND NOT EXISTS(SELECT 1 FROM plan_material WHERE plan_id=p.id))))
         ) OR EXISTS(
            SELECT 1 FROM knowledge_point_chunk x JOIN chunk c ON x.chunk_id=c.id
            WHERE x.kp_id IN moved_k AND c.material_id<>?5
         )",
        params![questions, kps, old_course_id, new_course_id, material_id],
        |r| r.get(0),
    )?;
    if inconsistent {
        return Err(conflict());
    }

    // A quote is authorized as one unit. Invalidate the whole unused quote
    // when any target moved, retaining accepted receipts and historical rows.
    let in_flight: bool = tx.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM rs_prepare_quote q JOIN rs_prepare_item i USING(quote_id)
            WHERE q.state='running' AND i.material_id=?1
         ) OR EXISTS(
            SELECT 1 FROM rs_grade_item g JOIN rs_card_session s USING(attempt_id)
            WHERE g.state='running' AND s.question_id IN (SELECT value FROM json_each(?2))
         ) OR EXISTS(
            SELECT 1 FROM rs_review_run r JOIN task t ON t.id=r.task_id,
              json_each(CASE WHEN json_valid(r.manifest_json) THEN r.manifest_json END,'$.draft.parts') p
            WHERE t.status IN ('queued','pending','running') AND p.value->>'$.range.materialId'=?1
         )",
        params![material_id, questions],
        |r| r.get(0),
    )?;
    if in_flight {
        return Err(conflict());
    }
    tx.execute(
        "UPDATE rs_prepare_quote SET state='expired' WHERE state='quoted' AND quote_id IN
            (SELECT quote_id FROM rs_prepare_item WHERE material_id=?1)",
        [material_id],
    )?;
    tx.execute(
        "DELETE FROM rs_review_quote WHERE EXISTS(
            SELECT 1 FROM json_each(CASE WHEN json_valid(manifest_json) THEN manifest_json END,'$.draft.parts') p
            WHERE p.value->>'$.range.materialId'=?1)",
        [material_id],
    )?;
    tx.execute(
        "UPDATE rs_grade_item SET state='expired',code='review_quote_stale'
         WHERE state='quoted' AND quote_id IN (
            SELECT g.quote_id FROM rs_grade_item g JOIN rs_card_session s USING(attempt_id)
            WHERE s.question_id IN (SELECT value FROM json_each(?1)))",
        [&questions],
    )?;
    tx.execute(
        // Keep consumed batches replayable after a move. Preserve the original
        // digest and expire unused authorizations instead of re-pricing them.
        "UPDATE rs_retest SET course_id=?1,
            request_json=CASE WHEN request_json->>'$.courseId'=?2
                THEN json_replace(request_json, '$.courseId', ?1) ELSE request_json END,
            status=CASE WHEN status='quoted' THEN 'expired' ELSE status END
         WHERE course_id=?2 AND kp_id IN (SELECT value FROM json_each(?3))",
        params![new_course_id, old_course_id, kps],
    )?;
    crate::learning::guide::refresh_moved_fingerprints(tx, material_id, new_course_id)
        .map_err(|_| conflict())?;
    Ok(())
}

fn move_conflict() -> AppError {
    AppError::new("review_move_conflict", "")
}

#[derive(Default)]
struct MovedDay {
    minutes: i64,
    plans: std::collections::BTreeSet<String>,
}

/// Called after A updates pending task owners, before retiring an implicit
/// course. A split changes only the movable part of the original allocation.
/// Every source of an occurrence must agree and follow it in this transaction.
pub(crate) fn reassign_plan_slots(
    tx: &rusqlite::Transaction<'_>,
    material: &str,
    old: &str,
    new: &str,
    tasks: &[String],
    now: i64,
) -> AppResult<()> {
    use rusqlite::params;
    if old == new {
        return Ok(());
    }
    let ids = serde_json::to_string(tasks)?;
    let mut days: HashMap<String, MovedDay> = HashMap::new();
    let mut query = tx.prepare(
        "SELECT s.occurrence_key, t.scheduled_date, s.minutes, t.plan_id, t.completed,
                t.course_id, s.material_id, s.manual, s.start_minute, s.task_id
           FROM rs_task_slot s JOIN plan_daily_task t ON t.id=s.task_id
          WHERE t.id IN (SELECT value FROM json_each(?1)) AND t.deleted_at IS NULL",
    )?;
    let mut rows = query.query([&ids])?;
    let mut seen = HashMap::new();
    let mut updates = Vec::new();
    while let Some(row) = rows.next()? {
        let key: String = row.get(0)?;
        let [version, course, kind, activity, round]: [String; 5] =
            serde_json::from_str(&key).map_err(|_| move_conflict())?;
        if version != "v1"
            || course != old
            || row.get::<_, bool>(4)?
            || row.get::<_, Option<String>>(5)?.as_deref() != Some(new)
            || row
                .get::<_, Option<String>>(6)?
                .is_some_and(|id| id != material)
        {
            return Err(move_conflict());
        }
        let day: String = row.get(1)?;
        let minutes: i64 = row.get(2)?;
        let group = days.entry(day.clone()).or_default();
        group.plans.insert(row.get(3)?);
        let detail = (
            day,
            minutes,
            row.get::<_, bool>(7)?,
            row.get::<_, Option<i64>>(8)?,
        );
        if let Some(first) = seen.insert(key.clone(), detail.clone()) {
            if first != detail {
                return Err(move_conflict());
            }
        } else {
            let next = occurrence_key(new, &kind, &activity, &round);
            let split:bool=tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM rs_task_slot s JOIN plan_daily_task t ON t.id=s.task_id
                  WHERE s.occurrence_key IN (?1,?2) AND t.deleted_at IS NULL
                    AND t.id NOT IN (SELECT value FROM json_each(?3)))",
                params![key,next,ids],|r|r.get(0))?;
            if split {
                return Err(move_conflict());
            }
            group.minutes += minutes;
        }
        updates.push((
            row.get::<_, String>(9)?,
            occurrence_key(new, &kind, &activity, &round),
        ));
    }
    let whole:bool=tx.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM material WHERE course_id=?1 AND deleted_at IS NULL)
            AND NOT EXISTS(SELECT 1 FROM plan_daily_task WHERE course_id=?1 AND completed=0 AND deleted_at IS NULL)
            AND NOT EXISTS(SELECT 1 FROM knowledge_point WHERE course_id=?1 AND material_id IS NULL AND deleted_at IS NULL)",
        [old],|r|r.get(0))?;
    let version = format!("move:{now}:{material}");
    let policy: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM rs_course_policy WHERE course_id=?)",
        [old],
        |r| r.get(0),
    )?;
    if policy && whole {
        // A destination policy is independent user input. Do not pick a winner.
        if tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM rs_course_policy WHERE course_id=?)",
            [new],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(move_conflict());
        }
        tx.execute(
            "UPDATE study_plan SET course_id=?1,updated_at=?2 WHERE course_id=?3
               AND id=(SELECT owner_plan_id FROM rs_course_policy WHERE course_id=?3)
               AND deleted_at IS NULL AND NOT EXISTS(SELECT 1 FROM plan_material WHERE plan_id=study_plan.id)",
            params![new,now,old])?;
        tx.execute(
            "UPDATE rs_course_policy SET course_id=?1,version=?2,updated_at=?3 WHERE course_id=?4",
            params![new, version, now, old],
        )?;
    } else if policy {
        let loses_scope: bool=tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM rs_course_policy p WHERE course_id=?1 AND (
               cursor_json->>'$.materialId'=?2 OR EXISTS(
                  SELECT 1 FROM json_each(p.focus_kp_ids_json) x JOIN knowledge_point k ON k.id=x.value
                  WHERE k.material_id=?2)
               OR (EXISTS(SELECT 1 FROM plan_material WHERE plan_id=p.owner_plan_id AND material_id=?2)
                   AND NOT EXISTS(SELECT 1 FROM plan_material pm JOIN material m ON pm.material_id=m.id
                        WHERE pm.plan_id=p.owner_plan_id AND m.deleted_at IS NULL AND m.course_id=?1))))",
            params![old,material], |r|r.get(0))?;
        if loses_scope {
            return Err(move_conflict());
        }
    }
    if whole || !days.is_empty() {
        move_allocations(tx, old, new, &mut days, whole, &version, now)?;
    }
    for (task, key) in updates {
        tx.execute(
            "UPDATE rs_task_slot SET occurrence_key=?1,version=?2 WHERE task_id=?3",
            params![key, version, task],
        )?;
    }
    Ok(())
}

fn move_allocations(
    tx: &rusqlite::Transaction<'_>,
    old: &str,
    new: &str,
    days: &mut HashMap<String, MovedDay>,
    whole: bool,
    version: &str,
    now: i64,
) -> AppResult<()> {
    use rusqlite::params;
    use std::collections::BTreeMap;
    let mut stmt = tx.prepare(
        "SELECT day,allocations_json,total_minutes FROM rs_day_budget b
           WHERE EXISTS(SELECT 1 FROM json_each(b.allocations_json) WHERE key=?1)",
    )?;
    let rows = stmt
        .query_map([old], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (day, json, total) in rows {
        let moved = days.remove(&day).unwrap_or_default();
        if !whole && moved.minutes == 0 {
            continue;
        }
        let used:i64=tx.query_row(
            "SELECT coalesce(sum(minutes),0) FROM (
                SELECT max(s.minutes) AS minutes FROM rs_task_slot s JOIN plan_daily_task t ON s.task_id=t.id
                 WHERE t.course_id=?1 AND t.completed=1 AND t.deleted_at IS NULL
                   AND coalesce(s.completed_day,t.scheduled_date)=?2 GROUP BY s.occurrence_key)",
            params![old,day],|r|r.get(0))?;
        let mut values: BTreeMap<String, StoredAllocation> =
            serde_json::from_str(&json).map_err(|_| move_conflict())?;
        let mut source = values.remove(old).ok_or_else(move_conflict)?;
        let mut target = values.remove(new).unwrap_or_default();
        if !(0..=total).contains(&source.minutes)
            || !(0..=total).contains(&target.minutes)
            || moved.minutes + used > source.minutes
            || source.minutes + target.minutes > total
        {
            return Err(move_conflict());
        }
        if whole && used == 0 && target == StoredAllocation::default() {
            target = source;
        } else {
            // An entire course also owns capacity not yet filled by tasks.
            // Completed work remains booked against its historical course.
            let transfer = if whole { source.minutes - used } else { moved.minutes };
            if transfer == 0 && (!whole || used != 0) {
                continue;
            }
            // A partial move cannot silently edit the student's explicit
            // amounts. Let them resolve those constraints in the schedule.
            if [&source, &target]
                .iter()
                .any(|a| a.locked_minutes.is_some() || a.requested_minutes.is_some())
            {
                return Err(move_conflict());
            }
            source.minutes -= transfer;
            target.minutes += transfer;
            if whole {
                target.plan_ids.extend(source.plan_ids.iter().cloned());
            }
            if source.minutes > 0 || !whole {
                values.insert(old.to_owned(), source);
            }
        }
        target.plan_ids.extend(moved.plans);
        target.plan_ids.sort();
        target.plan_ids.dedup();
        values.insert(new.to_owned(), target);
        tx.execute(
            "UPDATE rs_day_budget SET allocations_json=?1,version=?2,updated_at=?3 WHERE day=?4",
            params![serde_json::to_string(&values)?, version, now, day],
        )?;
    }
    if !days.is_empty() {
        return Err(move_conflict());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
