//! One confirmed input per request. No transport retry, repair loop or role failover.
use super::{
    card_events::{self, Verdict},
    grading,
    guide::{conflict, invalid},
    practice::question_get,
    review_api::*,
};
use crate::{
    db::now_millis,
    error::{AppError, AppResult},
    llm::{ChatMessage, TextCompletionRequest},
    providers::{self, ProviderKind},
    review_contract::REVIEW_QUOTE_TTL_MS,
    settings::{self, ModelRole},
    skills::{
        executor::{
            ResolvedRoleTarget, compute_prompt_token_budget, estimate_messages_tokens,
            resolve_role_target,
        },
        loader::get_skill_bundle,
        template::resolve_out_lang,
    },
    state::{AppState, WorkspaceLease},
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{collections::HashSet, sync::Arc};
use uuid::Uuid;
#[cfg(test)]
mod tests;

pub(super) fn digest(value: &impl Serialize) -> AppResult<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}
pub(super) fn stale() -> AppError {
    AppError::new("review_quote_stale", "")
}
pub(super) const UNCERTAIN: &str = "review_usage_uncertain";

impl ReviewUsage {
    pub(super) fn zero() -> Self {
        Self {
            prompt_tokens: 0,
            completion_tokens: 0,
            cost_cny: Some(0.),
            targets: vec![],
        }
    }
    fn add(&mut self, other: Self) {
        self.prompt_tokens += other.prompt_tokens;
        self.completion_tokens += other.completion_tokens;
        self.cost_cny = self.cost_cny.zip(other.cost_cny).map(|(a, b)| a + b);
        for t in other.targets {
            if !self.targets.contains(&t) {
                self.targets.push(t);
            }
        }
    }
}

/// The endpoint is only hashed. No credentials or source text in stored estimates.
pub(super) struct Prepared {
    target: ResolvedRoleTarget,
    messages: Vec<ChatMessage>,
    json_mode: bool,
    pub(super) usage: ReviewUsage,
    pub(super) rates: Option<[f64; 2]>,
    pub(super) digest: String,
}
impl Prepared {
    pub(super) fn new(
        state: &AppState,
        db: &Connection,
        role: ModelRole,
        messages: Vec<ChatMessage>,
        wanted: u32,
        version: &impl Serialize,
        now: i64,
    ) -> AppResult<Self> {
        let target = resolve_role_target(db, state.secrets.as_ref(), role)?;
        let caps = target
            .model_caps
            .get(&target.model)
            .cloned()
            .unwrap_or_else(|| providers::guess_model_caps(&target.model));
        let window = providers::effective_context_window(&caps, &target.model);
        let output = wanted.min(window / 2);
        let input = estimate_messages_tokens(&messages);
        if output < 384
            || input > compute_prompt_token_budget(window).min((window - output) as usize)
        {
            return Err(AppError::new("review_incomplete", ""));
        }
        let kind = target.config.kind;
        let price = |i, o| {
            providers::estimate_usage_cost_cny(Some(kind.as_str()), &target.model, i, o, now)
        };
        let rates = [price(1_000_000, 0), price(0, 1_000_000)];
        let rates = (kind == ProviderKind::Local || rates != [0., 0.]).then_some(rates);
        let usage = ReviewUsage {
            prompt_tokens: input as u64,
            completion_tokens: output.into(),
            cost_cny: rates.map(|r| (r[0] * input as f64 + r[1] * output as f64) / 1_000_000.),
            targets: vec![ReviewUsageTarget {
                provider_id: target.config.id.clone(),
                model_id: target.model.clone(),
            }],
        };
        let hash = digest(&(
            version,
            &messages,
            &usage,
            target.role,
            kind,
            &target.config.base_url,
            &caps,
            rates,
        ))?;
        Ok(Self {
            target,
            messages,
            json_mode: caps.json,
            usage,
            rates,
            digest: hash,
        })
    }

    pub(super) async fn send(self, state: &AppState, lease: &WorkspaceLease) -> AppResult<String> {
        let target = self.target;
        let provider = state
            .llm
            .provider_for_review(&target.config, target.model_caps.clone());
        let request = TextCompletionRequest {
            model: target.model.clone(),
            messages: self.messages,
            json_mode: self.json_mode,
            temperature: None,
            max_tokens: Some(self.usage.completion_tokens as u32),
        };
        let cancel = lease.cancel_token();
        let uncertain = || AppError::new(UNCERTAIN, "");
        let (response, _) = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(uncertain()),
            res = state.llm.complete_text_with_failover(
                provider.as_ref(), None, request, cancel.child_token(),
            ) => res.map_err(|err| {
                if matches!(err.code, "auth" | "rate_limited")
                    || (err.code == "http" && err.message.starts_with("HTTP ")) {
                    AppError::new("review_incomplete", "")
                } else {
                    uncertain()
                }
            })?,
        };
        if let Some(usage) = response.usage {
            let db = state.db_write_in_generation(lease.generation())?;
            providers::record_usage(&db, &target.config.id, &target.model, target.role, &usage)
                .map_err(|_| uncertain())?;
        }
        Ok(response.content)
    }
}

struct Submission {
    q: super::QuestionView,
    sid: String,
    key: String,
    answer: String,
    digest: String,
}

// This snapshot only depends on the work being assessed. In particular, it
// remains verifiable after a price boundary, provider edit or secret removal.
fn submission(db: &Connection, id: &str) -> AppResult<Submission> {
    let (sid, qid, key, answer, version) = db
        .query_row(
            "SELECT s.id,s.question_id,coalesce(s.card_key,s.question_id),s.answer_json,
         json_array(s.submitted_at,s.status,a.updated_at,a.score,a.feedback,a.is_correct,a.grading_mode,a.rubric_breakdown_json,
         (SELECT max(seq) FROM rs_card_event WHERE session_id=s.id AND kind='grade'))
         FROM rs_card_session s LEFT JOIN attempt a ON a.id=s.attempt_id
         WHERE s.attempt_id=? AND ((s.status='submitted' AND a.id IS NULL) OR
         (s.status='graded' AND a.deleted_at IS NULL AND a.question_id=s.question_id
         AND a.answer_json=s.answer_json AND a.created_at=s.submitted_at))",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(invalid)?;
    let q = question_get(db, &qid)?;
    if grading::is_objective_kind(&q.kind) {
        return Err(invalid());
    }
    let digest = digest(&("grade-v1", &sid, id, &q, &answer, version))?;
    Ok(Submission {
        q,
        sid,
        key,
        answer,
        digest,
    })
}

struct GradePlan {
    prepared: Prepared,
    receipt: Receipt,
}

// Retain both hashes across the await. The transport hash binds the claim to
// the original quotation. Only the submission hash is recomputed on receipt.
struct Receipt {
    transport: String,
    submission: String,
}

fn input(state: &AppState, db: &Connection, id: &str, now: i64) -> AppResult<GradePlan> {
    let work = submission(db, id)?;
    let q = &work.q;
    let bundle = get_skill_bundle(db, "ks.practice.grade-subjective")?;
    let lang = resolve_out_lang(None, &settings::get_settings(db)?)?;
    let evidence = json!({
        "question":{"kind":q.kind,"stem":q.stem,"answer_key":q.answer_key,"rubric":q.rubric},
        "user_answer":grading::extract_answer_strings(&work.answer).join("\n"),
        "source_context":grading::load_question_source_context(db,q)
    });
    let messages = grading::grade_messages(&bundle, &lang, &evidence)?;
    let prepared = Prepared::new(
        state,
        db,
        ModelRole::Reasoner,
        messages,
        2048,
        &work.digest,
        now,
    )?;
    Ok(GradePlan {
        receipt: Receipt {
            transport: prepared.digest.clone(),
            submission: work.digest,
        },
        prepared,
    })
}

fn validate(ids: &[String]) -> AppResult<()> {
    if ids.is_empty()
        || ids.iter().any(|id| id.trim().is_empty())
        || ids.iter().collect::<HashSet<_>>().len() != ids.len()
    {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn quote(state: &Arc<AppState>, req: ReviewGradeQuoteReq) -> AppResult<GradeQuote> {
    validate(&req.attempt_ids)?;
    let mut db = state.db_write()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // A claim expires competing quotes made before it. Reject new ones until
    // the outcome is known, even if a different answer would be sent first.
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM rs_grade_item
         WHERE state='running' AND attempt_id IN (SELECT value FROM json_each(?)))",
        [serde_json::to_string(&req.attempt_ids)?],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(conflict());
    }
    let now = now_millis();
    let mut usage = ReviewUsage::zero();
    let quote_id = Uuid::now_v7().to_string();
    for id in &req.attempt_ids {
        let p = input(state, &tx, id, now)?.prepared;
        let estimate = json!({"usage":p.usage,"rates":p.rates,"expiresAt":now+REVIEW_QUOTE_TTL_MS});
        tx.execute(
            "INSERT INTO rs_grade_item(quote_id,attempt_id,input_digest,estimate_json,state,updated_at)
             VALUES(?,?,?,?,'quoted',?)",
            params![quote_id, id, p.digest, estimate.to_string(), now],
        )?;
        usage.add(p.usage);
    }
    tx.commit()?;
    Ok(GradeQuote {
        quote_id,
        attempt_ids: req.attempt_ids,
        usage,
    })
}

fn issue(id: &str, status: &str, code: &str) -> GradeItem {
    GradeItem {
        attempt_id: id.to_owned(),
        status: status.to_owned(),
        code: Some(code.to_owned()),
        card: None,
    }
}
enum Claim {
    Send(GradePlan),
    Saved(GradeItem),
}

fn claim(
    state: &AppState,
    tx: &Transaction<'_>,
    quote: &str,
    id: &str,
    now: i64,
) -> AppResult<Claim> {
    let (status, hash, expires, code, result) = tx.query_row(
        "SELECT state,input_digest,json_extract(estimate_json,'$.expiresAt'),code,result_json
         FROM rs_grade_item WHERE quote_id=? AND attempt_id=?",
        params![quote, id],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
            ))
        },
    )?;
    if let Some(saved) = result {
        return Ok(Claim::Saved(serde_json::from_str(&saved)?));
    }
    if status != "quoted" {
        let kind = if matches!(status.as_str(), "unknown" | "failed") {
            "failed"
        } else {
            "skipped"
        };
        let fallback = if status == "expired" {
            stale().code
        } else {
            "review_request_conflict"
        };
        return Ok(Claim::Saved(issue(
            id,
            kind,
            code.as_deref().unwrap_or(fallback),
        )));
    }
    let plan = input(state, tx, id, now);
    let busy = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM rs_grade_item WHERE state='running' AND attempt_id=?)",
        [id],
        |r| r.get::<_, bool>(0),
    )?;
    let Some(plan) = plan
        .ok()
        .filter(|p| expires > now && !busy && p.prepared.digest == hash)
    else {
        let code = if busy {
            "review_request_conflict"
        } else {
            "review_quote_stale"
        };
        let item = issue(id, "skipped", code);
        tx.execute(
            "UPDATE rs_grade_item SET state='skipped',code=?,result_json=?,updated_at=?
         WHERE quote_id=? AND attempt_id=? AND state='quoted'",
            params![code, serde_json::to_string(&item)?, now, quote, id],
        )?;
        return Ok(Claim::Saved(item));
    };
    if tx.execute(
        "UPDATE rs_grade_item SET state='running',updated_at=?
         WHERE quote_id=? AND attempt_id=? AND state='quoted' AND input_digest=?",
        params![now, quote, id, hash],
    )? != 1
    {
        return Err(conflict());
    }
    tx.execute(
        "UPDATE rs_grade_item SET state='expired',updated_at=?
         WHERE attempt_id=? AND state='quoted'",
        params![now, id],
    )?;
    Ok(Claim::Send(plan))
}

fn finish(
    receipt: &Receipt,
    tx: &Transaction<'_>,
    quote: &str,
    id: &str,
    reply: AppResult<String>,
) -> AppResult<GradeItem> {
    let now = now_millis();
    let hash = tx
        .query_row(
            "SELECT input_digest FROM rs_grade_item
         WHERE quote_id=? AND attempt_id=? AND state='running'",
            params![quote, id],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .ok_or_else(conflict)?;
    if hash != receipt.transport {
        return Err(conflict());
    }
    let checked = reply
        .and_then(|text| {
            grading::parse_grade_result(text.trim())
                .map_err(|_| AppError::new("review_output_invalid", ""))
        })
        .and_then(|v| {
            let current = submission(tx, id).map_err(|_| conflict())?;
            if current.digest != receipt.submission {
                return Err(conflict());
            }
            Ok((v, current))
        });
    let item = match checked {
        Err(e) => issue(id, "failed", e.code),
        Ok((v, c)) => {
            let rubric = serde_json::to_string(&v.rubric_breakdown)?;
            card_events::grade(
                tx,
                &c.q,
                &c.sid,
                Verdict {
                    correct: v.is_correct,
                    score: v.score,
                    feedback: &v.feedback,
                    mode: "rubric",
                    rubric: &rubric,
                },
                now,
            )?;
            let mut card = card_events::snapshot(tx, &c.q, &c.key, Some(&c.sid))?;
            // The successful receipt below and the grade commit together.
            // The snapshot query still sees this claim as running.
            card.grade_uncertain = false;
            GradeItem {
                attempt_id: id.into(),
                status: "done".into(),
                code: None,
                card: Some(card),
            }
        }
    };
    let status = if item.code.as_deref() == Some(UNCERTAIN) {
        "unknown"
    } else {
        item.status.as_str()
    };
    if tx.execute(
        "UPDATE rs_grade_item SET state=?,code=?,result_json=?,updated_at=?
         WHERE quote_id=? AND attempt_id=? AND state='running'",
        params![
            status,
            item.code,
            serde_json::to_string(&item)?,
            now,
            quote,
            id
        ],
    )? != 1
    {
        return Err(conflict());
    }
    Ok(item)
}

pub(super) async fn apply(
    state: &Arc<AppState>,
    req: ReviewGradeApplyReq,
) -> AppResult<Vec<GradeItem>> {
    validate(&req.attempt_ids)?;
    let lease = state.begin_workspace_lease()?;
    let quote = &req.quote_id;
    {
        let db = state.db_read()?;
        let mut stmt = db.prepare("SELECT attempt_id,state FROM rs_grade_item WHERE quote_id=?")?;
        let rows = stmt
            .query_map([quote], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<Result<std::collections::HashMap<_, _>, _>>()?;
        if rows.len() != req.attempt_ids.len()
            || req.attempt_ids.iter().any(|id| !rows.contains_key(id))
        {
            return Err(conflict());
        }
        if rows.values().any(|s| s == "running") {
            return Ok(req
                .attempt_ids
                .iter()
                .map(|id| issue(id, "skipped", "review_request_conflict"))
                .collect());
        }
    }
    let mut items = Vec::new();
    for id in &req.attempt_ids {
        let job = {
            let mut db = state.db_write_in_generation(lease.generation())?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let c = claim(state, &tx, quote, id, now_millis())?;
            tx.commit()?;
            c
        };
        let item = match job {
            Claim::Saved(item) => item,
            Claim::Send(plan) => {
                let reply = plan.prepared.send(state, &lease).await;
                let mut db = state.db_write_in_generation(lease.generation())?;
                let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                let item = finish(&plan.receipt, &tx, quote, id, reply)?;
                tx.commit()?;
                item
            }
        };
        items.push(item);
    }
    Ok(items)
}
