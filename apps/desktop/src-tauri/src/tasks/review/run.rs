//! Review claim and execution journal.
use super::{
    cache, cards, local, ordered,
    manifest::{self, Resolver},
    personal, publish,
    quote::{self, Plan, SKILL, fingerprint},
};
use crate::{
    db::now_millis,
    error::{AppError, AppResult},
    review_contract::{ReviewDraft, ReviewLanguage, ReviewStart},
    secrets::SecretStore,
    state::{AppState, WorkspaceLease},
    tasks::{
        TaskEmitter, TaskEvent, TaskView,
        repo::{self, NewTaskStep},
        runner,
    },
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, sync::Arc};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub(in crate::tasks) const KIND: &str = "review_v1";
pub(in crate::tasks) const UNCERTAIN: &str =
    "Usage may have been charged. Confirm this attempt before retrying.";
pub(in crate::tasks) fn stale() -> AppError {
    AppError::new(
        "review_quote_stale",
        "Review inputs changed. Confirm a new estimate.",
    )
}

pub(in crate::tasks) fn guard_legacy(slug: &str) -> AppResult<()> {
    if matches!(slug, SKILL | "ks.review.cram-sheet") {
        return Err(stale());
    }
    Ok(())
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    sending: Option<String>,
    done: BTreeMap<String, Value>,
    #[serde(default)]
    usage_unknown: bool,
    // This flag belongs to the composition step, never to the model's reply.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    questions_skipped: bool,
}

impl Journal {
    fn decode(raw: Option<&str>) -> AppResult<Self> {
        Ok(raw
            .map(serde_json::from_str::<Self>)
            .transpose()
            .map_err(|_| stale())?
            .unwrap_or_default())
    }
    fn load(raw: Option<&str>) -> AppResult<Self> {
        let parsed = Self::decode(raw)?;
        if parsed.sending.is_some() {
            return Err(AppError::new("review_quote_stale", UNCERTAIN));
        }
        Ok(parsed)
    }
}

#[test]
fn omitted_questions_survive_resume_without_changing_legacy_checkpoints() {
    let legacy = r#"{"sending":null,"done":{},"usage_unknown":false}"#;
    let mut journal = Journal::load(Some(legacy)).unwrap();
    assert!(!journal.questions_skipped);
    assert_eq!(serde_json::to_string(&journal).unwrap(), legacy);
    journal.questions_skipped = true;
    let saved = serde_json::to_string(&journal).unwrap();
    assert!(Journal::load(Some(&saved)).unwrap().questions_skipped);
    journal.sending = Some("pending".into());
    let pending = serde_json::to_string(&journal).unwrap();
    assert!(has_unresolved_send(Some(&pending)));
    assert!(Journal::load(Some(&pending)).is_err());
}

pub(in crate::tasks) fn has_unresolved_send(output: Option<&str>) -> bool {
    Journal::decode(output).is_ok_and(|journal| journal.sending.is_some())
}

pub(in crate::tasks) fn guard_resume(db: &Connection, view: &TaskView) -> AppResult<()> {
    if view.kind != KIND {
        return Ok(());
    }
    if view.skill_id.as_deref() != Some(SKILL) {
        return Err(stale());
    }
    for step in repo::get_task_step_records(db, &view.id)? {
        Journal::load(step.output_json.as_deref())?;
        if step.view.error_code.as_deref() == Some("review_source_stale") {
            return Err(manifest::stale());
        }
    }
    Ok(())
}

pub(in crate::tasks) fn existing(
    db: &Connection,
    req: &ReviewStart,
) -> AppResult<Option<TaskView>> {
    let row=db.query_row(
        "SELECT task_id, request_id, quote_id, digest FROM rs_review_run WHERE request_id=?1 OR quote_id=?2 LIMIT 1",
        params![req.request_id,req.quote_id],
        |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?))).optional()?;
    let Some((id, request, quote, digest)) = row else {
        return Ok(None);
    };
    if req.request_id != request || req.quote_id != quote || req.digest != digest {
        return Err(AppError::new(
            "review_request_conflict",
            "Confirmation is already bound to another request",
        ));
    }
    repo::get_task_view(db, &id).map(Some)
}

fn revalidate(
    db: &Connection,
    secrets: &dyn SecretStore,
    snapshot: &str,
    digest: &str,
    resolve: Resolver,
    frozen: Option<cache::Hits>,
) -> AppResult<Plan> {
    #[derive(Deserialize)]
    struct Saved {
        draft: ReviewDraft,
        #[serde(rename = "writingDigest")]
        writing_digest: String,
    }
    let saved: Saved = serde_json::from_str(snapshot).map_err(|_| stale())?;
    let plan = quote::build_approved(
        db, secrets, &saved.draft, resolve, frozen, &saved.writing_digest,
    )
    .map_err(|e| match e.code {
        "review_source_stale" | "review_scope_invalid" | "review_incomplete" => manifest::stale(),
        _ => stale(),
    })?;
    if fingerprint(&plan.manifest)? != digest || serde_json::to_string(&plan.manifest)? != snapshot
    {
        return Err(stale());
    }
    Ok(plan)
}

fn steps(plan: &Plan) -> Vec<NewTaskStep> {
    let en = plan.manifest.draft.out_lang == ReviewLanguage::EnUs;
    let mut steps = Vec::new();
    let mut add = |step_key: String, title: String, kind: &str| {
        steps.push(NewTaskStep {
            id: Uuid::now_v7().to_string(),
            step_key,
            title,
            ord: steps.len() as i64,
            step_kind: kind.to_owned(),
            input_json: "{}".into(),
        });
    };
    if plan.manifest.append().is_none() {
        for i in 0..plan.manifest.analysis.len() {
            let name = if en {
                "Read source pages"
            } else {
                "提取页面证据"
            };
            add(
                format!("analysis-{i}"),
                format!("{name} {}", i + 1),
                "analysis",
            );
        }
        add(
            "overview".into(),
            if en {
                "Organize topics"
            } else {
                "合并知识点"
            }
            .into(),
            "overview",
        );
        add(
            "compose".into(),
            if en {
                "Write study guide"
            } else {
                "撰写讲义"
            }
            .into(),
            "compose",
        );
        if plan.manifest.retest.is_some() {
            add(
                "retest".into(),
                if en {
                    "Prepare retests"
                } else {
                    "准备复测题"
                }
                .into(),
                "retest",
            );
        }
        add(
            "publish".into(),
            if en {
                "Save study guide"
            } else {
                "保存讲义"
            }
            .into(),
            "publish",
        );
    }
    for batch in &plan.history.batches {
        let name = personal::kind_name(batch.kind);
        add(name.into(), batch.label.into(), name);
    }
    if !plan.history.batches.is_empty() {
        add(
            "publish-personal".into(),
            if en {
                "Save personal supplement"
            } else {
                "保存个人补充"
            }
            .into(),
            "publish-personal",
        );
    }
    steps
}

pub(in crate::tasks) fn claim_with(
    db: &mut Connection,
    secrets: &dyn SecretStore,
    req: &ReviewStart,
    resolve: Resolver,
) -> AppResult<(TaskView, bool)> {
    req.validate()?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if let Some(task) = existing(&tx, req)? {
        return Ok((task, false));
    }
    let (snapshot, digest, lines): (String, String, String) = tx
        .query_row(
            "SELECT manifest_json,digest,lines_json FROM rs_review_quote WHERE id=?1",
            [&req.quote_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or_else(stale)?;
    let plan = revalidate(&tx, secrets, &snapshot, &digest, resolve, None)?;
    let m = &plan.manifest;
    if digest != req.digest || serde_json::to_string(&m.lines)? != lines {
        return Err(stale());
    }
    let id = Uuid::now_v7().to_string();
    let cost: Option<f64> = m.lines.iter().map(|l| l.cost_cny).sum();
    let title = m
        .draft
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(if m.draft.out_lang == ReviewLanguage::EnUs {
            "Study guide"
        } else {
            "复习讲义"
        });
    let mut work = steps(&plan);
    if work.is_empty() {
        return Err(personal::denied());
    }
    if m.append().is_none() {
        work[m.analysis.len()].input_json = plan.frozen_hits()?;
    }
    let task = repo::create_task_with_steps_in_tx(
        &tx,
        &id,
        KIND,
        Some(SKILL),
        manifest::scope_kind(&m.draft),
        &m.draft.scope_id,
        title,
        "{}",
        m.lines.iter().map(|l| l.prompt_tokens as i64).sum(),
        m.lines.iter().map(|l| l.completion_tokens as i64).sum(),
        cost.unwrap_or_default(),
        &work,
        None,
    )?;
    if cost.is_none() {
        tx.execute("UPDATE task SET estimated_cost_cny=NULL WHERE id=?1", [&id])?;
    }
    let now = now_millis();
    tx.execute("INSERT INTO rs_review_run (task_id,request_id,quote_id,digest,manifest_json,created_at) VALUES(?1,?2,?3,?4,?5,?6)",
        params![id,req.request_id,req.quote_id,digest,snapshot,now])?;
    if tx.execute(
        "DELETE FROM rs_review_quote WHERE id=?1 AND digest=?2 AND expires_at>?3",
        params![req.quote_id, req.digest, now],
    )? != 1
    {
        return Err(stale());
    }
    tx.commit()?;
    Ok((task, true))
}

pub(super) fn claim(
    db: &mut Connection,
    secrets: &dyn SecretStore,
    req: &ReviewStart,
) -> AppResult<(TaskView, bool)> {
    claim_with(
        db,
        secrets,
        req,
        crate::materials::review_source::resolve_sources,
    )
}

pub(super) fn start(
    state: Arc<AppState>,
    req: ReviewStart,
    emit: TaskEmitter,
) -> AppResult<TaskView> {
    let generation = state.restore_preflight_generation()?;
    let lease = state.begin_review_lease(generation)?;
    let (task, claimed) = {
        let mut db = state.db_write_in_generation(generation)?;
        claim(&mut db, state.secrets.as_ref(), &req)?
    };
    if !claimed {
        return Ok(task);
    }
    let id = task.id.clone();
    let cancel = runner::register_resume_token(&state, &id)?;
    emit(TaskEvent::Started { task: task.clone() });
    tokio::spawn(async move {
        let _ = runner::execute_task_loop(&state, &id, cancel, &lease, emit).await;
        runner::unregister_task_token(&state, &id);
    });
    Ok(task)
}

use crate::{
    llm::{ChatMessage, TextCompletionRequest, repair::extract_json_str},
    providers,
    skills::executor::{
        estimate_messages_tokens,
        review::{self, Evidence, invalid},
    },
    tasks::{TaskStatus, TaskStepStatus, repo::TaskStepRecord},
};

// A single-use permission, never serialized. The original send marker stays
// durable until a verified response is committed, even across another crash.
pub(in crate::tasks) struct Retry {
    step_id: String,
    attempts: i64,
    hash: String,
}

pub(super) fn retry_uncertain(
    state: Arc<AppState>,
    id: String,
    step_id: String,
    attempts: i64,
    emit: TaskEmitter,
) -> AppResult<TaskView> {
    let generation = state.restore_preflight_generation()?;
    let lease = state.begin_review_lease(generation)?;
    let cancel = runner::register_resume_token(&state, &id)?;
    let claim = state
        .db_write_in_generation(generation)
        .and_then(|mut db| claim_retry(&mut db, state.secrets.as_ref(), &id, &step_id, attempts));
    let (task, permission) = match claim {
        Ok(v) => v,
        Err(e) => {
            runner::unregister_task_token(&state, &id);
            return Err(e);
        }
    };
    emit(TaskEvent::Started { task: task.clone() });
    tokio::spawn(async move {
        let _ =
            runner::execute_with_review_retry(&state, &id, cancel, &lease, emit, Some(permission))
                .await;
        runner::unregister_task_token(&state, &id);
    });
    Ok(task)
}

fn load_plan(
    db: &Connection,
    secrets: &dyn SecretStore,
    view: &TaskView,
    resolve: Resolver,
) -> AppResult<(Plan, Vec<TaskStepRecord>)> {
    if view.kind != KIND || view.skill_id.as_deref() != Some(SKILL) {
        return Err(stale());
    }
    let (snapshot, digest): (String, String) = db
        .query_row(
            "SELECT manifest_json,digest FROM rs_review_run WHERE task_id=?1",
            [&view.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or_else(stale)?;
    let actual = repo::get_task_step_records(db, &view.id)?;
    let frozen = actual
        .iter()
        .find(|s| s.view.step_key == "overview")
        .map(|s| serde_json::from_str(&s.input_json))
        .transpose()
        .map_err(|_| stale())?;
    let mut plan = revalidate(db, secrets, &snapshot, &digest, resolve, frozen)?;
    if view.scope_kind != manifest::scope_kind(&plan.manifest.draft)
        || view.scope_id != plan.manifest.draft.scope_id
        || view.total_steps != actual.len() as i64
        || !steps(&plan)
            .iter()
            .map(|s| (&s.step_key, &s.step_kind, s.ord))
            .eq(actual
                .iter()
                .map(|s| (&s.view.step_key, &s.view.step_kind, s.view.ord)))
    {
        return Err(stale());
    }
    if let Some(base) = &view.artifact_id {
        if plan.base.is_some() || plan.history.batches.is_empty() {
            return Err(stale());
        }
        let pos = plan.manifest.publish_ord();
        let checked = publish::load_base(db, &plan, base)?;
        if actual[..=pos].iter().any(|s|s.view.status!=TaskStepStatus::Completed)
            || actual[pos].input_json!=serde_json::to_string(&checked.digest)?
            || !db.query_row("SELECT EXISTS(SELECT 1 FROM rs_review_version WHERE artifact_id=?1 AND task_id=?2 AND digest=?3)",
                params![base,view.id,digest],|r|r.get::<_,bool>(0))? {return Err(stale())}
        plan.base = Some(checked);
    } else if actual
        .iter()
        .any(|s| s.view.step_key == "publish" && s.view.status == TaskStepStatus::Completed)
    {
        return Err(stale());
    }
    Ok((plan, actual))
}

fn claim_retry(
    db: &mut Connection,
    secrets: &dyn SecretStore,
    id: &str,
    sid: &str,
    attempts: i64,
) -> AppResult<(TaskView, Retry)> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let view = repo::get_task_view(&tx, id)?;
    if !matches!(
        view.status,
        TaskStatus::Failed | TaskStatus::Cancelled | TaskStatus::Paused
    ) || view.error_code.as_deref() != Some("review_quote_stale")
        || attempts <= 0
    {
        return Err(stale());
    }
    let (mut plan, records) = load_plan(
        &tx,
        secrets,
        &view,
        crate::materials::review_source::resolve_sources,
    )?;
    let pos = records
        .iter()
        .position(|s| s.view.id == sid)
        .ok_or_else(stale)?;
    let mut journals = Vec::new();
    for (i, record) in records.iter().enumerate() {
        let step = &record.view;
        let journal = Journal::decode(record.output_json.as_deref())?;
        if i == pos {
            if step.attempts != attempts
                || !matches!(step.status, TaskStepStatus::Failed | TaskStepStatus::Paused)
                || journal.sending.is_none()
                || view.completed_steps != step.ord
            {
                return Err(stale());
            }
        } else if journal.sending.is_some()
            || (i < pos && step.status != TaskStepStatus::Completed)
            || (i > pos
                && (step.status != TaskStepStatus::Pending
                    || !journal.done.is_empty()
                    || step.attempts != 0))
        {
            return Err(stale());
        }
        journals.push(journal);
    }
    let hash = verified_pending(&mut plan, &mut journals, pos)?;
    let permission = Retry {
        step_id: sid.into(),
        attempts: attempts.checked_add(1).ok_or_else(stale)?,
        hash,
    };
    let now = now_millis();
    if tx.execute(
        "UPDATE task_step SET status='running',attempts=attempts+1,error_code=NULL,
         error_message=NULL,finished_at=NULL,updated_at=?4
         WHERE task_id=?1 AND id=?2 AND attempts=?3 AND status IN ('failed','paused')",
        params![id, sid, attempts, now],
    )? != 1
        || tx.execute(
            "UPDATE task SET status='running',current_step_id=?2,error_code=NULL,
           error_message=NULL,finished_at=NULL,updated_at=?3 WHERE id=?1 AND deleted_at IS NULL
           AND status IN ('failed','paused','cancelled') AND kind='review_v1'",
            params![id, sid, now],
        )? != 1
    {
        return Err(stale());
    }
    let task = repo::get_task_view(&tx, id)?;
    tx.commit()?;
    Ok((task, permission))
}

fn request_key(limit: &quote::Limit, messages: &[ChatMessage], verify: bool) -> AppResult<String> {
    if estimate_messages_tokens(messages) > limit.prompt {
        return Err(stale());
    }
    fingerprint(&(verify, messages, limit.output))
}

// Rebuild the exact paid request before accepting a retry. A damaged journal
// must never turn a previously completed subrequest into a fresh send.
fn verified_pending(plan: &mut Plan, journals: &mut [Journal], pos: usize) -> AppResult<String> {
    let mut take = |ord: usize,
                    limit: &quote::Limit,
                    messages: Vec<ChatMessage>,
                    verify: bool|
     -> AppResult<Result<Value, String>> {
        let hash = request_key(limit, &messages, verify)?;
        let journal = &mut journals[ord];
        if let Some(done) = journal.done.remove(&hash) {
            return Ok(Ok(done));
        }
        if ord == pos && journal.sending.as_ref() == Some(&hash) && journal.done.is_empty() {
            return Ok(Err(hash));
        }
        Err(stale())
    };
    if let Some(base) = &plan.base {
        let start = if plan.manifest.append().is_some() {
            0
        } else {
            plan.manifest.publish_ord() + 1
        };
        for (offset, batch) in plan.history.batches.iter().enumerate() {
            match take(start + offset, &batch.limit, batch.messages(base), false)? {
                Ok(value) => {
                    batch.render(&value)?;
                }
                Err(hash) => return Ok(hash),
            }
        }
        return Err(stale());
    }
    let mut pages = std::mem::take(&mut plan.hits);
    for (i, batch) in plan.manifest.analysis.iter().enumerate() {
        let messages = quote::analysis_messages(&batch.slices, &plan.pages);
        let value = match take(i, &batch.limit, messages, false)? {
            Ok(v) => v,
            Err(hash) => return Ok(hash),
        };
        let expected = batch
            .slices
            .iter()
            .map(|s| s.expected(&plan.pages))
            .collect::<Vec<_>>();
        for (s, e) in batch
            .slices
            .iter()
            .zip(review::check_analysis(value, &expected)?)
        {
            pages[s.unit].push(e);
        }
    }
    let i = plan.manifest.analysis.len();
    let facts = compose::summaries(&pages, &plan.local_pages)?;
    let groups = if plan.writing.writer != quote::Writer::Regroup {
        ordered_groups(plan, &facts)?
    } else {
        let mut outline = Outline::default();
        let limit = &plan.manifest.overview;
        for batch in batches(&facts, limit, quote::overview_messages)? {
            let messages = quote::overview_messages(&serde_json::to_value(batch)?);
            let value = match take(i, limit, messages, false)? {
                Ok(v) => v,
                Err(hash) => return Ok(hash),
            };
            outline.accept(batch, &value)?;
        }
        outline.styled(&plan.styles)?
    };
    let parts = split_groups(&groups, plan)?;
    let mut deck = cards::Deck::default();
    let limit = &plan.manifest.compose;
    let messages = |v: &Value| quote::compose_messages(&plan.writing, v);
    for batch in compose_batches(&parts, plan)? {
        let wire = serde_json::to_value(batch)?;
        let value = match take(i + 1, limit, messages(&wire), false)? {
            Ok(v) => v,
            Err(hash) => return Ok(hash),
        };
        let blocks = deck.compose(plan, batch, &value)?;
        if let Some(v) = &plan.manifest.verify {
            let messages = quote::verify_messages(&wire, &serde_json::to_value(blocks)?);
            match take(i + 1, v, messages, true)? {
                Ok(result) if result == serde_json::json!({"ok":true}) => {}
                Ok(_) => return Err(stale()),
                Err(hash) => return Ok(hash),
            }
        }
    }
    if let Some(limit) = &plan.manifest.retest {
        for trial in deck.trials(plan, &groups) {
            match take(i + 2, limit, trial.messages.clone(), false)? {
                Ok(value) => deck.accept(trial, &value)?,
                Err(hash) => return Ok(hash),
            }
        }
    }
    Err(stale())
}

pub(in crate::tasks) struct Worker<'a> {
    pub resolve: Resolver,
    pub retry: Option<Retry>,
    pub state: &'a Arc<AppState>,
    pub id: &'a str,
    pub cancel: &'a CancellationToken,
    pub lease: &'a WorkspaceLease,
    pub emit: &'a TaskEmitter,
}

struct Step {
    permit: Option<String>,
    record: TaskStepRecord,
    journal: Journal,
}

impl Step {
    fn completed(&self) -> bool {
        self.record.view.status == TaskStepStatus::Completed
    }
    fn write(&self, db: &Connection) -> AppResult<()> {
        let changed = db.execute(
            "UPDATE task_step SET output_json=?1,updated_at=?2 WHERE id=?3 AND status='running'",
            params![
                serde_json::to_string(&self.journal)?,
                now_millis(),
                self.record.view.id
            ],
        )?;
        if changed != 1 {
            return Err(stale());
        }
        Ok(())
    }
}

impl Worker<'_> {
    fn check(&self) -> AppResult<()> {
        if self.cancel.is_cancelled() || self.lease.is_cancelled() {
            return Err(AppError::cancelled("Review cancelled"));
        }
        Ok(())
    }

    fn running(&self, db: &Connection) -> AppResult<TaskView> {
        self.check()?;
        let view = repo::get_task_view(db, self.id)?;
        if view.status != TaskStatus::Running || view.kind != KIND {
            return Err(AppError::cancelled("Task no longer running"));
        }
        Ok(view)
    }

    fn load(&self) -> AppResult<Plan> {
        let db = self.state.db_write_in_generation(self.lease.generation())?;
        let view = self.running(&db)?;
        if self.retry.is_none() {
            guard_resume(&db, &view)?;
        }
        let (plan, _) = load_plan(&db, self.state.secrets.as_ref(), &view, self.resolve)?;
        Ok(plan)
    }

    fn begin(&self, ord: usize) -> AppResult<Step> {
        let (step, view) = {
            let db = self.state.db_write_in_generation(self.lease.generation())?;
            let view = self.running(&db)?;
            let record = repo::get_task_step_records(&db, self.id)?
                .into_iter()
                .nth(ord)
                .ok_or_else(stale)?;
            let mut journal = Journal::decode(record.output_json.as_deref())?;
            let permit = journal.sending.take();
            if let Some(hash) = &permit {
                let retry = self.retry.as_ref().ok_or_else(stale)?;
                if record.view.status != TaskStepStatus::Running
                    || record.view.id != retry.step_id
                    || record.view.attempts != retry.attempts
                    || hash != &retry.hash
                {
                    return Err(stale());
                }
            } else if record.view.status == TaskStepStatus::Pending {
                repo::checkpoint_step_running(&db, self.id, &record.view.id)?;
            } else if record.view.status != TaskStepStatus::Completed {
                return Err(stale());
            }
            (
                Step {
                    record,
                    journal,
                    permit,
                },
                view,
            )
        };
        if !step.completed() {
            let s = &step.record.view;
            (self.emit)(TaskEvent::StepStarted {
                task_id: self.id.into(),
                step_id: s.id.clone(),
                step_key: s.step_key.clone(),
                title: s.title.clone(),
                completed_steps: view.completed_steps,
                total_steps: view.total_steps,
            });
        }
        Ok(step)
    }

    // The durable send marker is cleared only by a validated result. Even a timeout,
    // parse failure or interrupted commit may have consumed the paid request.
    async fn request(
        &self,
        plan: &Plan,
        step: &mut Step,
        limit: &quote::Limit,
        messages: Vec<ChatMessage>,
        verify: bool,
    ) -> AppResult<(String, Value)> {
        self.request_with_schema(plan, step, limit, messages, verify, None).await
    }

    async fn request_with_schema(
        &self,
        plan: &Plan,
        step: &mut Step,
        limit: &quote::Limit,
        messages: Vec<ChatMessage>,
        verify: bool,
        schema: Option<Value>,
    ) -> AppResult<(String, Value)> {
        self.check()?;
        let hash = request_key(limit, &messages, verify)?;
        if let Some(value) = step.journal.done.get(&hash) {
            return Ok((hash, value.clone()));
        }
        if step.completed()
            || step.journal.sending.is_some()
            || step.permit.take().is_some_and(|p| p != hash)
        {
            return Err(stale());
        }
        let (target, engine) = if verify {
            (
                plan.reasoner.as_ref().ok_or_else(stale)?,
                plan.manifest.verifier.as_ref().ok_or_else(stale)?,
            )
        } else {
            (&plan.main, &plan.manifest.engine)
        };
        let request = TextCompletionRequest {
            model: target.model.clone(),
            messages,
            json_mode: engine.caps.json,
            // Greedy decoding can reproduce the same runaway sequence even
            // after an explicitly confirmed retry of a long course.
            temperature: schema.as_ref().map(|_| 0.12),
            max_tokens: Some(limit.output),
        };
        let checked_config = {
            let mut db = self.state.db_write_in_generation(self.lease.generation())?;
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            self.running(&tx)?;
            manifest::check_sources(&tx, plan, self.resolve)?;
            if step.record.view.step_kind == "retest" {
                cards::check(&tx, plan)?;
            }
            if plan.base.is_some() {
                personal::check(&tx, plan)?;
            }
            // A provider can change under the same ID between batches. Check the
            // live route and API key in memory only. For ChatGPT this checks
            // consent; the adapter renews tokens after the DB guard is released.
            let config = if let Some(model) = &plan.manifest.draft.model_override {
                let live = providers::get_provider_config(
                    &tx,
                    self.state.secrets.as_ref(),
                    &model.provider_id,
                )
                .map_err(|_| stale())?;
                if live.id != target.config.id
                    || live.kind != target.config.kind
                    || live.base_url != target.config.base_url
                    || live.api_key != target.config.api_key
                    || model.model != target.model
                    || providers::get_model_caps(&tx, &model.provider_id, &model.model)
                        .map_err(|_| stale())?
                        .as_ref()
                        != Some(&engine.caps)
                {
                    return Err(stale());
                }
                Some(live)
            } else {
                None
            };
            self.check()?;
            // The previous reply may have crossed a tariff boundary. Only
            // authorize this next target at its confirmed input/output rates.
            if !plan
                .manifest
                .price_matches(&step.record.view.step_kind, engine)
            {
                return Err(stale());
            }
            step.journal.sending = Some(hash.clone());
            step.write(&tx)?;
            tx.commit()?;
            config
        };
        let provider = self.state.llm.provider_for_review_schema(
            checked_config.as_ref().unwrap_or(&target.config),
            target.model_caps.clone(),
            schema,
        );
        let shutdown = self.lease.cancel_token();
        let reply = tokio::select! {
            biased;
            _ = shutdown.cancelled() => return Err(AppError::cancelled("Workspace changed")),
            reply = self.state.llm.complete_text_with_failover(
                provider.as_ref(), None, request, self.cancel.clone()
            ) => reply,
        };
        let (response, _) = match reply {
            Ok(value) => value,
            Err(error) if error.code == "cancelled" => return Err(error),
            // A failed connection has not carried the POST. Retain completed batches
            // and allow manual resume. Unknown outcomes still need confirmation.
            Err(error) if error.code == "chatgpt_unreachable"
                && target.config.kind == crate::providers::ProviderKind::Chatgpt =>
            {
                self.check()?;
                let db = self.state.db_write_in_generation(self.lease.generation())?;
                self.running(&db)?;
                step.journal.sending = None;
                step.write(&db)?;
                return Err(error.for_review());
            }
            Err(_) => return Err(AppError::new("review_quote_stale", UNCERTAIN)),
        };
        if let Some(usage) = response.usage {
            let mut db = self.state.db_write_in_generation(self.lease.generation())?;
            let tx = db.transaction()?;
            let sid = &step.record.view.id;
            let prompt = i64::try_from(usage.prompt_tokens).map_err(|_| invalid())?;
            let completion = i64::try_from(usage.completion_tokens).map_err(|_| invalid())?;
            providers::record_usage_for_task(
                &tx,
                &target.config.id,
                &target.model,
                target.role,
                &usage,
                Some(self.id),
                Some(sid),
            )?;
            tx.execute("UPDATE task_step SET prompt_tokens=prompt_tokens+?1, completion_tokens=completion_tokens+?2 WHERE id=?3",
                params![prompt,completion,sid])?;
            tx.execute("UPDATE task SET actual_prompt_tokens=actual_prompt_tokens+?1,actual_completion_tokens=actual_completion_tokens+?2,
                actual_cost_cny=COALESCE((SELECT SUM(estimated_cny) FROM llm_usage WHERE task_id=?3),0) WHERE id=?3",
                params![prompt,completion,self.id])?;
            tx.commit()?;
        } else {
            step.journal.usage_unknown = true;
        }
        self.check()?;
        let raw = response.content.trim();
        let data = extract_json_str(raw);
        if raw.starts_with(['{', '[']) && data != raw {
            return Err(invalid());
        }
        Ok((hash, serde_json::from_str(data).map_err(|_| invalid())?))
    }

    fn commit_verified<T>(
        &self,
        plan: &Plan,
        step: &Step,
        write: impl FnOnce(&rusqlite::Transaction<'_>) -> AppResult<T>,
    ) -> AppResult<T> {
        let mut db = self.state.db_write_in_generation(self.lease.generation())?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        self.running(&tx)?;
        let check = manifest::check_sources(&tx, plan, self.resolve).and_then(|()| {
            if matches!(step.record.view.step_kind.as_str(), "publish" | "retest") {
                cards::check(&tx, plan)?;
            }
            if plan.base.is_some() {
                personal::check(&tx, plan)?
            }
            Ok(())
        });
        if let Err(error) = check {
            // A verified reply has already been accounted for. Discard its
            // content, keeping earlier results and a durable stop on replay.
            tx.execute(
                "UPDATE task_step SET error_code=?1, updated_at=?2,
                    output_json=json_set(output_json,'$.sending',NULL,'$.usage_unknown',json(?3))
                 WHERE id=?4 AND task_id=?5 AND status='running'",
                params![
                    error.code,
                    now_millis(),
                    step.journal.usage_unknown.to_string(),
                    step.record.view.id,
                    self.id
                ],
            )?;
            tx.commit()?;
            return Err(error);
        }
        let result = write(&tx)?;
        self.check()?;
        tx.commit()?;
        Ok(result)
    }

    fn save_result(
        &self,
        plan: &Plan,
        step: &mut Step,
        hash: String,
        data: Value,
    ) -> AppResult<()> {
        if step.journal.done.contains_key(&hash) {
            return Ok(());
        }
        if step.journal.sending.as_ref() != Some(&hash) {
            return Err(stale());
        }
        step.journal.done.insert(hash, data);
        step.journal.sending = None;
        self.commit_verified(plan, step, |tx| {
            step.write(tx)?;
            if plan.writing.writer != quote::Writer::Regroup && step.record.view.step_kind == "compose"
                && let Some((title, fraction)) = ordered::batch_progress(
                    plan.manifest.compose.calls, step.journal.done.len(),
                    plan.manifest.draft.out_lang == ReviewLanguage::EnUs, plan.manifest.verify.is_some(),
                )
            {
                tx.execute("UPDATE task_step SET title=?1 WHERE id=?2 AND status='running'",
                    params![title,step.record.view.id])?;
                tx.execute("UPDATE task SET progress_pct=100.0*(completed_steps+?1)/total_steps,
                    updated_at=?2 WHERE id=?3 AND status='running' AND total_steps>0",
                    params![fraction,now_millis(),self.id])?;
            }
            Ok(())
        })
    }

    fn finish(
        &self,
        plan: &Plan,
        step: &Step,
        write: impl FnOnce(&rusqlite::Transaction<'_>) -> AppResult<()>,
    ) -> AppResult<()> {
        if step.completed() {
            return Ok(());
        }
        let s = &step.record.view;
        let (completed_steps, total_steps) = self.commit_verified(plan, step, |tx| {
            write(tx)?;
            repo::checkpoint_step_completed_in_tx(
                tx,
                self.id,
                &s.id,
                &serde_json::to_string(&step.journal)?,
                0,
                0,
                0.,
            )
        })?;
        (self.emit)(TaskEvent::StepCompleted {
            task_id: self.id.into(),
            step_id: s.id.clone(),
            step_key: s.step_key.clone(),
            completed_steps,
            total_steps,
        });
        Ok(())
    }

    #[cfg(test)]
    pub(in crate::tasks) async fn analyze_selected(&self) -> AppResult<()> {
        let mut plan = self.load()?;
        self.analyze(&mut plan).await.map(|_| ())
    }

    async fn analyze(&self, plan: &mut Plan) -> AppResult<Vec<Vec<Evidence>>> {
        let mut pages = std::mem::take(&mut plan.hits);
        for (ord, batch) in plan.manifest.analysis.iter().enumerate() {
            let mut step = self.begin(ord)?;
            let messages = quote::analysis_messages(&batch.slices, &plan.pages);
            let result = self
                .request(plan, &mut step, &batch.limit, messages, false)
                .await
                .and_then(|(hash, value)| {
                    let expected = batch
                        .slices
                        .iter()
                        .map(|s| s.expected(&plan.pages))
                        .collect::<Vec<_>>();
                    let mut complete = Vec::new();
                    let checked = review::check_analysis(value.clone(), &expected)?;
                    for (pos, (s, e)) in batch.slices.iter().zip(checked).enumerate() {
                        if pages[s.unit].len() != s.part {
                            return Err(manifest::incomplete());
                        }
                        pages[s.unit].push(e);
                        let next = batch.slices.get(pos + 1).or_else(|| {
                            plan.manifest
                                .analysis
                                .get(ord + 1)
                                .and_then(|b| b.slices.first())
                        });
                        if next.is_none_or(|t| s.unit != t.unit) {
                            complete.push(s.unit)
                        }
                    }
                    step.journal.done.insert(hash, value);
                    step.journal.sending = None;
                    self.finish(plan, &step, |tx| {
                        if !plan.manifest.draft.force_reanalysis {
                            for i in complete {
                                cache::save(tx, plan, i, &pages[i])?;
                            }
                        }
                        Ok(())
                    })
                });
            self.result(&step, result)?;
        }
        Ok(pages)
    }

    fn result<T>(&self, step: &Step, result: AppResult<T>) -> AppResult<T> {
        let result = result.map_err(AppError::for_review);
        if let Err(error) = &result
            && error.code != "cancelled"
            && !step.completed()
        {
            let s = &step.record.view;
            {
                let mut db = self.state.db_write_in_generation(self.lease.generation())?;
                self.running(&db)?;
                // Review calls persist usage at receipt, before validating the payload.
                repo::checkpoint_step_failed(
                    &mut db, self.id, &s.id, error.code, &error.message, (0, 0, 0.0),
                )?;
            }
            (self.emit)(TaskEvent::StepFailed {
                task_id: self.id.into(),
                step_id: s.id.clone(),
                step_key: s.step_key.clone(),
                code: error.code.into(),
                message: error.message.clone(),
            });
        }
        result
    }
}

use crate::skills::executor::review::compose::{self, Block, Group, Outline, Summary};

// Probe forward first so each pass does not serialize half the remaining
// course to find a batch that holds just a few pages.
fn fitting_prefix(len: usize, mut fits: impl FnMut(usize) -> AppResult<bool>) -> AppResult<usize> {
    let mut lo = 0;
    let mut hi = 1.min(len);
    while hi < len && fits(hi)? {
        lo = hi;
        hi = (2 * hi).min(len);
    }
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        if fits(mid)? {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    Ok(lo)
}

// Re-measure the actual serialized wire messages, since JSON escaping and
// per-group overhead do not scale linearly with the number of input facts.
pub(super) fn batches<'a, T: Serialize>(
    mut items: &'a [T],
    limit: &quote::Limit,
    build: impl Fn(&Value) -> Vec<ChatMessage>,
) -> AppResult<Vec<&'a [T]>> {
    let mut batches = Vec::new();
    while !items.is_empty() {
        if batches.len() >= limit.calls {
            return Err(stale());
        }
        let count = fitting_prefix(items.len(), |count| {
            Ok(
                estimate_messages_tokens(&build(&serde_json::to_value(&items[..count])?))
                    <= limit.prompt,
            )
        })?;
        if count == 0 {
            return Err(stale());
        }
        batches.push(&items[..count]);
        items = &items[count..];
    }
    Ok(batches)
}

fn ordered_groups(plan: &Plan, facts: &[Summary]) -> AppResult<Vec<Group>> {
    ordered::groups(facts, &plan.pages, &plan.styles, plan.manifest.draft.out_lang == ReviewLanguage::EnUs)
}

fn compose_batches<'a>(parts: &'a [Group], plan: &Plan) -> AppResult<Vec<&'a [Group]>> {
    let limit = &plan.manifest.compose;
    if plan.writing.writer != quote::Writer::Regroup {
        return ordered::batches(parts, &plan.pages, &plan.writing, limit);
    }
    batches(parts, limit, |v| quote::compose_messages(&plan.writing, v))
}

fn split_groups(groups: &[Group], plan: &Plan) -> AppResult<Vec<Group>> {
    if plan.writing.writer != quote::Writer::Regroup {
        return Ok(groups.to_vec());
    }
    let mut stack = groups.iter().rev().cloned().collect::<Vec<_>>();
    let mut parts = Vec::new();
    while let Some(mut g) = stack.pop() {
        let wire = serde_json::to_value([&g])?;
        if estimate_messages_tokens(&quote::compose_messages(&plan.writing, &wire))
            <= plan.manifest.compose.prompt
        {
            parts.push(g);
        } else if g.facts.len() > 1 {
            let facts = g.facts.split_off(g.facts.len() / 2);
            stack.push(Group { facts, ..g.clone() });
            stack.push(g);
        } else {
            return Err(stale());
        }
    }
    let limit = &plan.manifest.compose;
    let build = |v: &Value| quote::compose_messages(&plan.writing, v);
    // A direct request can reuse every page and still need chapter packing.
    let draft = &plan.manifest.draft;
    let direct = draft.direct_source == Some(true)
        && !draft.force_reanalysis
        && plan.manifest.append().is_none();
    if !direct || batches(&parts, limit, build).is_ok() {
        return Ok(parts);
    }
    // Whole chapters can each use just over half a prompt, requiring
    // more calls than approved. In that case only, fill leftover space
    // with a prefix of the next chapter, keeping each source fact intact.
    // The caller still checks both the prompt and call caps before sending.
    let mut packed = Vec::<Group>::new();
    let mut start = 0;
    for mut group in parts {
        let facts = std::mem::take(&mut group.facts);
        let mut remaining = facts.as_slice();
        while !remaining.is_empty() {
            let count = fitting_prefix(remaining.len(), |count| {
                group.facts = remaining[..count].to_vec();
                let current = packed[start..].iter().chain([&group]).collect::<Vec<_>>();
                Ok(
                    estimate_messages_tokens(&build(&serde_json::to_value(current)?))
                        <= limit.prompt,
                )
            })?;
            if count > 0 {
                group.facts = remaining[..count].to_vec();
                packed.push(group.clone());
                remaining = &remaining[count..];
            }
            if !remaining.is_empty() {
                if start == packed.len() {
                    return Err(stale());
                }
                start = packed.len();
            }
        }
    }
    Ok(packed)
}

impl Worker<'_> {
    async fn organize(
        &self,
        plan: &Plan,
        step: &mut Step,
        facts: &[Summary],
    ) -> AppResult<Vec<Group>> {
        if plan.writing.writer != quote::Writer::Regroup {
            let groups = ordered_groups(plan, facts)?;
            self.finish(plan, step, |_| Ok(()))?;
            return Ok(groups);
        }
        let limit = &plan.manifest.overview;
        let mut outline = Outline::default();
        for batch in batches(facts, limit, quote::overview_messages)? {
            let messages = quote::overview_messages(&serde_json::to_value(batch)?);
            let (hash, value) = self.request(plan, step, limit, messages, false).await?;
            outline.accept(batch, &value)?;
            self.save_result(plan, step, hash, value)?;
        }
        self.finish(plan, step, |_| Ok(()))?;
        outline.styled(&plan.styles)
    }

    async fn compose(
        &self,
        plan: &Plan,
        step: &mut Step,
        groups: &[Group],
    ) -> AppResult<(Vec<Block>, cards::Deck)> {
        let mut deck = cards::Deck::default();
        let parts = split_groups(groups, plan)?;
        let limit = &plan.manifest.compose;
        let messages = |data: &Value| quote::compose_messages(&plan.writing, data);
        let mut all = Vec::new();
        for (index, batch) in compose_batches(&parts, plan)?.into_iter().enumerate() {
            let wire = serde_json::to_value(batch)?;
            let schema = (plan.writing.writer == quote::Writer::Constrained).then(|| local::schema_for(batch));
            let (hash, mut value) = self
                .request_with_schema(plan, step, limit, messages(&wire), false, schema)
                .await?;
            // Never sanitize a corrupt checkpoint. Only screen optional questions
            // on a fresh subscription reply, before the strict validation and save.
            if plan.writing.writer == quote::Writer::Subscription
                && step.journal.sending.as_ref() == Some(&hash)
            {
                step.journal.questions_skipped |=
                    cards::filter_optional_questions(plan, batch, &mut value);
            }
            deck.shortage |= step.journal.questions_skipped;
            let blocks = deck.compose(plan, batch, &value)?;
            self.save_result(plan, step, hash, value)?;
            if let Some(verify) = &plan.manifest.verify {
                if index >= verify.calls {
                    return Err(stale());
                }
                let messages = quote::verify_messages(&wire, &serde_json::to_value(&blocks)?);
                let (hash, value) = self.request(plan, step, verify, messages, true).await?;
                if value != serde_json::json!({"ok":true}) {
                    return Err(invalid());
                }
                self.save_result(plan, step, hash, value)?;
            }
            all.extend(blocks);
        }
        self.finish(plan, step, |_| Ok(()))?;
        Ok((all, deck))
    }

    async fn general(&self, plan: &mut Plan) -> AppResult<()> {
        let evidence = self.analyze(plan).await?;
        if evidence
            .iter()
            .zip(&plan.pages)
            .any(|(e, p)| e.is_empty() == manifest::readable(p))
        {
            return Err(manifest::incomplete());
        }
        let ord = plan.manifest.analysis.len();
        let mut step = self.begin(ord)?;
        let result = async {
            let facts = compose::summaries(&evidence, &plan.local_pages)?;
            self.organize(plan, &mut step, &facts).await
        }
        .await;
        let groups = self.result(&step, result)?;
        let mut step = self.begin(ord + 1)?;
        let result = self.compose(plan, &mut step, &groups).await;
        let (blocks, mut deck) = self.result(&step, result)?;
        if let Some(limit) = &plan.manifest.retest {
            let mut step = self.begin(ord + 2)?;
            let result = async {
                for trial in deck.trials(plan, &groups) {
                    let (hash, value) = self
                        .request(plan, &mut step, limit, trial.messages.clone(), false)
                        .await?;
                    deck.accept(trial, &value)?;
                    self.save_result(plan, &mut step, hash, value)?;
                }
                self.finish(plan, &step, |_| Ok(()))
            }
            .await;
            self.result(&step, result)?;
        }
        let step = self.begin(plan.manifest.publish_ord())?;
        let mut published = None;
        let result = self.finish(plan, &step, |tx| {
            let aid = publish::save(tx, self.id, plan, &groups, &blocks, &deck)?;
            // A forced refresh is staged in the existing analysis journals.
            // Only replace previous facts if the entire new version commits.
            if plan.manifest.draft.force_reanalysis {
                for (i, facts) in evidence.iter().enumerate() {
                    if !facts.is_empty() {
                        cache::save(tx, plan, i, facts)?;
                    }
                }
            }
            if plan.history.batches.is_empty() {
                repo::finalize_task_completed(tx, self.id, Some(&aid))?;
            } else {
                let base = publish::load_base(tx, plan, &aid)?;
                tx.execute(
                    "UPDATE task SET artifact_id=?2 WHERE id=?1",
                    params![self.id, aid],
                )?;
                tx.execute(
                    "UPDATE task_step SET input_json=?2 WHERE id=?1",
                    params![step.record.view.id, serde_json::to_string(&base.digest)?],
                )?;
                published = Some(base);
            }
            Ok(())
        });
        self.result(&step, result)?;
        plan.base = published;
        Ok(())
    }

    async fn execute(&self) -> AppResult<TaskView> {
        let mut plan = self.load()?;
        if plan.base.is_none() {
            self.general(&mut plan).await?;
        }
        if let Some(base) = &plan.base {
            let mut ord = if plan.manifest.append().is_some() {
                0
            } else {
                plan.manifest.publish_ord() + 1
            };
            let mut body = String::new();
            for batch in &plan.history.batches {
                let mut step = self.begin(ord)?;
                let result = async {
                    let (hash, value) = self
                        .request(&plan, &mut step, &batch.limit, batch.messages(base), false)
                        .await?;
                    body.push_str(&batch.render(&value)?);
                    self.save_result(&plan, &mut step, hash, value)?;
                    self.finish(&plan, &step, |_| Ok(()))
                }
                .await;
                self.result(&step, result)?;
                ord += 1;
            }
            let step = self.begin(ord)?;
            let result = self.finish(&plan, &step, |tx| {
                let aid = publish::save_personal(tx, self.id, &plan, &body)?;
                repo::finalize_task_completed(tx, self.id, Some(&aid))?;
                Ok(())
            });
            self.result(&step, result)?;
        }
        let db = self.state.db_write_in_generation(self.lease.generation())?;
        repo::get_task_view(&db, self.id)
    }
}

pub(in crate::tasks) async fn execute(
    state: &Arc<AppState>,
    id: &str,
    cancel: &CancellationToken,
    lease: &WorkspaceLease,
    emit: &TaskEmitter,
    retry: Option<Retry>,
) -> AppResult<TaskView> {
    let worker = Worker {
        resolve: crate::materials::review_source::resolve_sources,
        retry,
        state,
        id,
        cancel,
        lease,
        emit,
    };
    let result = worker.execute().await;
    // Preserve a specific step error, but a durable send without a verified
    // result always requires a new confirmation at task level.
    result.map_err(|err| {
        if let Ok(db) = state.db_write_in_generation(lease.generation())
            && let Ok(view) = repo::get_task_view(&db, id)
            && let Err(blocked) = guard_resume(&db, &view)
        {
            return blocked.for_review();
        }
        err.for_review()
    })
}
