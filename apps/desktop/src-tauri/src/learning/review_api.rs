use crate::{error::AppResult, state::AppState};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

fn required_nullable<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    Option::deserialize(d)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewGuideStateReq {
    #[serde(deserialize_with = "required_nullable")]
    pub artifact_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub question_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewAttemptEventReq {
    pub question_id: String,
    #[serde(deserialize_with = "required_nullable")]
    pub artifact_id: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub card_key: Option<String>,
    pub session_id: String,
    pub event_id: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer_json: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GuideCardState {
    pub card_key: String,
    pub question_id: String,
    #[serde(deserialize_with = "required_nullable")]
    pub session_id: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub attempt_id: Option<String>,
    pub status: String,
    pub assisted: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub grade_uncertain: bool,
    #[serde(deserialize_with = "required_nullable")]
    pub score: Option<f64>,
    #[serde(deserialize_with = "required_nullable")]
    pub source: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub feedback: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub answer_json: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub rubric: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub answer_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explanation: Option<String>,
}

pub fn review_guide_state(
    state: &Arc<AppState>,
    req: ReviewGuideStateReq,
) -> AppResult<Vec<GuideCardState>> {
    let db = state.db_read()?;
    super::card_events::cards(&db, &req)
}
pub fn review_attempt_event(
    state: &Arc<AppState>,
    req: ReviewAttemptEventReq,
) -> AppResult<GuideCardState> {
    let mut db = state.db_write()?;
    let tx = db.transaction()?;
    let card = super::card_events::record(&tx, &req, crate::db::now_millis())?;
    tx.commit()?;
    Ok(card)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewGradeQuoteReq {
    pub attempt_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewGradeApplyReq {
    pub quote_id: String,
    pub attempt_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewUsageTarget {
    pub provider_id: String,
    pub model_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewUsage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    #[serde(deserialize_with = "required_nullable")]
    pub cost_cny: Option<f64>,
    pub targets: Vec<ReviewUsageTarget>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GradeQuote {
    #[serde(flatten)]
    pub usage: ReviewUsage,
    pub quote_id: String,
    pub attempt_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GradeItem {
    pub attempt_id: String,
    pub status: String,
    #[serde(deserialize_with = "required_nullable")]
    pub code: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub card: Option<GuideCardState>,
}

pub fn review_grade_quote(
    state: &Arc<AppState>,
    req: ReviewGradeQuoteReq,
) -> AppResult<GradeQuote> {
    super::batch_grade::quote(state, req)
}
pub async fn review_grade_apply(
    state: &Arc<AppState>,
    req: ReviewGradeApplyReq,
) -> AppResult<Vec<GradeItem>> {
    super::batch_grade::apply(state, req).await
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewStagesReq {
    pub course_id: String,
    pub kp_ids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StageView {
    pub kp_id: String,
    pub stage: String,
    #[serde(deserialize_with = "required_nullable")]
    pub source: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub attempt_id: Option<String>,
    pub evidence_ids: Vec<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub due_at: Option<i64>,
    pub needs_practice: bool,
    pub rule_version: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retest_batch_ids: Vec<String>,
}

pub fn review_stages(state: &Arc<AppState>, req: ReviewStagesReq) -> AppResult<Vec<StageView>> {
    let db = state.db_read()?;
    let tx = db.unchecked_transaction()?;
    let now = crate::db::now_millis();
    let mut stages = super::stages::list(&tx, &req, now)?;
    super::retest::add_unfinished(&tx, &req, &mut stages, now)?;
    tx.commit()?;
    Ok(stages)
}
#[cfg(test)]
#[test]
fn stages_wire_contract() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../../../src/lib/review-fixtures/cards.json")).unwrap();
    let rows: Vec<StageView> = serde_json::from_value(fixture["stages"].clone()).unwrap();
    assert_eq!(serde_json::to_value(rows).unwrap(), fixture["stages"]);
    let req = serde_json::json!({"courseId":"c","kpIds":[]});
    let parsed: ReviewStagesReq = serde_json::from_value(req.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), req);
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewRetestQuoteReq {
    pub course_id: String,
    pub kp_id: String,
    pub count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub difficulty: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub existing_only: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewRetestApplyReq {
    pub quote_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewRetestStartReq {
    pub batch_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RetestQuote {
    #[serde(flatten)]
    pub usage: ReviewUsage,
    pub quote_id: String,
    pub available: usize,
    pub missing: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RetestBatch {
    pub batch_id: String,
    pub ready: usize,
    pub missing: usize,
    #[serde(deserialize_with = "required_nullable")]
    pub code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RetestStart {
    pub question_ids: Vec<String>,
}

pub fn review_retest_quote(
    state: &Arc<AppState>,
    req: ReviewRetestQuoteReq,
) -> AppResult<RetestQuote> {
    super::retest::quote(state, req)
}
pub async fn review_retest_apply(
    state: &Arc<AppState>,
    req: ReviewRetestApplyReq,
) -> AppResult<RetestBatch> {
    super::retest::apply(state, req).await
}
pub fn review_retest_start(
    state: &Arc<AppState>,
    req: ReviewRetestStartReq,
) -> AppResult<RetestStart> {
    super::retest::start(state, req)
}

pub use super::budget::{Allocation, DayAllocation, DayInput};
pub use super::sprint::{Conflict, Omitted, Scheduled};

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewPlanStateReq {
    pub plan_ids: Vec<String>,
    pub course_ids: Vec<String>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewPlanApplyReq {
    pub draft: PlanDraft,
    pub digest: String,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewCourseModeReq {
    pub course_id: String,
    #[serde(deserialize_with = "required_nullable")]
    pub plan_id: Option<String>,
    pub mode: String,
    #[serde(deserialize_with = "required_nullable")]
    pub cursor: Option<Cursor>,
    pub version: String,
    #[serde(deserialize_with = "required_nullable")]
    pub goal: Option<CourseGoal>,
    pub days: Vec<DayInput>,
}

#[cfg(test)]
#[test]
fn course_mode_requires_explicit_nulls_and_rejects_unknown_fields() {
    let body = serde_json::json!({
        "courseId":"c", "planId":null, "mode":"free", "cursor":null,
        "version":"v", "goal":null, "days":[]
    });
    let req: ReviewCourseModeReq = serde_json::from_value(body.clone()).unwrap();
    assert_eq!(serde_json::to_value(req).unwrap(), body);
    for key in ["planId", "cursor", "goal"] {
        let mut missing = body.clone();
        missing.as_object_mut().unwrap().remove(key);
        assert!(
            serde_json::from_value::<ReviewCourseModeReq>(missing).is_err(),
            "{key}"
        );
    }
    let mut extra = body;
    extra["moves"] = serde_json::json!([]);
    assert!(serde_json::from_value::<ReviewCourseModeReq>(extra).is_err());
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanDraft {
    pub courses: Vec<CourseGoal>,
    pub days: Vec<DayInput>,
    pub moves: Vec<Move>,
    pub version: String,
    #[serde(default)]
    pub confirmed_legacy_task_ids: Vec<String>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CourseGoal {
    pub course_id: String,
    pub plan_id: String,
    pub goal: String,
    pub exam_day: String,
    pub focus_kp_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exam_minute: Option<i64>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Move {
    pub occurrence_key: String,
    pub day: String,
    #[serde(deserialize_with = "required_nullable")]
    pub start_minute: Option<i64>,
    pub minutes: i64,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CourseMode {
    pub course_id: String,
    pub mode: String,
    #[serde(deserialize_with = "required_nullable")]
    pub cursor: Option<Cursor>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Cursor {
    pub material_id: String,
    pub revision: String,
    #[serde(deserialize_with = "required_nullable")]
    pub chapter_id: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub page: Option<i64>,
}

impl Cursor {
    pub(crate) fn valid_shape(&self) -> bool {
        !self.material_id.trim().is_empty()
            && !self.revision.trim().is_empty()
            && match (&self.chapter_id, self.page) {
                (Some(chapter), None) => !chapter.trim().is_empty(),
                (None, Some(page)) => (1..=i64::from(i32::MAX)).contains(&page),
                _ => false,
            }
    }
}

#[cfg(test)]
#[test]
fn cursor_shape_requires_one_nonempty_position() {
    let mut cursor = Cursor {
        material_id: "m".into(),
        revision: "v".into(),
        ..Default::default()
    };
    assert!(!cursor.valid_shape());
    cursor.chapter_id = Some("ch".into());
    assert!(cursor.valid_shape());
    cursor.page = Some(1);
    assert!(!cursor.valid_shape());
    cursor.chapter_id = Some(" ".into());
    cursor.page = None;
    assert!(!cursor.valid_shape());
    cursor.chapter_id = None;
    for page in [0, -1, i64::from(i32::MAX) + 1] {
        cursor.page = Some(page);
        assert!(!cursor.valid_shape());
    }
    cursor.page = Some(i64::from(i32::MAX));
    assert!(cursor.valid_shape());
    assert!(
        !Cursor {
            revision: " ".into(),
            ..cursor.clone()
        }
        .valid_shape()
    );
    assert!(
        !Cursor {
            material_id: "".into(),
            ..cursor
        }
        .valid_shape()
    );
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanState {
    pub version: String,
    pub digest: String,
    pub draft: PlanDraft,
    pub modes: Vec<CourseMode>,
    pub tasks: Vec<Scheduled>,
    pub omitted: Vec<Omitted>,
    pub conflicts: Vec<Conflict>,
    #[serde(default)]
    pub day_allocations: Vec<DayAllocation>,
}

pub(crate) fn mastery_for_history(
    db: &rusqlite::Connection,
    course: &str,
    scope: &std::collections::BTreeMap<String, std::collections::BTreeMap<String, i64>>,
) -> AppResult<std::collections::BTreeMap<String, (i64, f64, String)>> {
    super::stages::for_history(db, course, scope, crate::db::now_millis())
}
