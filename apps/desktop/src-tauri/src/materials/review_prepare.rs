//! Opt-in preparation. Quotes contain only identities, budgets and hashes.
//! Only a confirmed run's local receipt may hold validated, unpublished results.
//! The same builders reconstruct the actual inputs from a current immutable source.
mod local_outline;
use super::{review_pdf::Pdf, source_store};
#[cfg(not(test))]
use crate::db::now_millis;
use crate::{
    error::{AppError, AppResult},
    llm::{ChatMessage, outline, vision_bridge},
    parsers::source_manifest::SourceFigure,
    providers::{self, ProviderKind},
    review_contract::REVIEW_QUOTE_TTL_MS,
    sidecar::ReviewRender,
    skills::executor::{ResolvedRoleTarget, compute_prompt_token_budget, estimate_messages_tokens},
    state::AppState,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;
#[cfg(test)]
use tests::now_millis;

const PRICE_VERSION: &str = "providers-cny-v1";
const PROMPT_VERSION: &str = "review-prepare-v1";

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrepareReq {
    pub items: Vec<PrepareItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_override: Option<crate::settings::ModelRef>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrepareItem {
    pub material_id: String,
    pub revision: String,
    pub outline: bool,
    pub pages: Vec<i32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub detail_pages: Vec<i32>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrepareQuote {
    pub quote_id: String,
    pub digest: String,
    pub lines: Vec<PrepareLine>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrepareLine {
    pub material_id: String,
    pub kind: String,
    pub page: Option<i32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub detail: bool,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cost_cny: Option<f64>,
    pub targets: Vec<PrepareTarget>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrepareTarget {
    pub provider_id: String,
    pub model_id: String,
}

fn invalid() -> AppError {
    AppError::new("review_scope_invalid", "Invalid preparation target")
}
fn unavailable() -> AppError {
    AppError::new(
        "review_prepare_unavailable",
        "Preparation model or input unavailable",
    )
}
fn no_image() -> AppError {
    AppError::new("review_image_unavailable", "No verified image for page")
}
fn stale() -> AppError {
    AppError::new("review_source_stale", "Source changed")
}

fn hash(value: &impl Serialize) -> AppResult<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}

fn normalize(req: PrepareReq) -> AppResult<PrepareReq> {
    let mut items = Vec::<PrepareItem>::new();
    for mut item in req.items {
        item.pages.sort_unstable();
        item.detail_pages.sort_unstable();
        if item.material_id.trim().is_empty()
            || item.revision.trim().is_empty()
            || (!item.outline && item.pages.is_empty())
            || item.pages.iter().any(|p| *p < 1)
            || item.detail_pages.windows(2).any(|w| w[0] == w[1])
            || item
                .detail_pages
                .iter()
                .any(|page| item.pages.binary_search(page).is_err())
        {
            return Err(invalid());
        }
        match items.iter_mut().find(|i| i.material_id == item.material_id) {
            Some(old) if old.revision != item.revision => return Err(stale()),
            Some(old) => {
                old.outline |= item.outline;
                old.pages.extend(item.pages);
                old.detail_pages.extend(item.detail_pages);
            }
            None => items.push(item),
        }
    }
    if items.is_empty() {
        return Err(invalid());
    }
    for i in &mut items {
        i.pages.sort_unstable();
        i.pages.dedup();
        i.detail_pages.sort_unstable();
        i.detail_pages.dedup();
    }
    Ok(PrepareReq {
        items,
        model_override: req.model_override,
    })
}

struct Engine {
    target: ResolvedRoleTarget,
    language: String,
    config_digest: String,
    model_digest: String,
    prompt_budget: usize,
    local_outline: bool,
    completion: u32,
}

impl Engine {
    fn resolve(
        db: &Connection,
        state: &AppState,
        is_page: bool,
        model_override: Option<&crate::settings::ModelRef>,
        now: i64,
        price: &str,
    ) -> AppResult<Self> {
        let secrets = state.secrets.as_ref();
        let (target, language) = if is_page {
            (
                vision_bridge::review_vision_target(db, secrets).ok_or_else(unavailable)?,
                String::new(),
            )
        } else {
            outline::review_outline_target(db, secrets, model_override)
                .map_err(|_| unavailable())?
        };
        let caps = target
            .model_caps
            .get(&target.model)
            .cloned()
            .unwrap_or_else(|| providers::guess_model_caps(&target.model));
        let native_text = !is_page
            && crate::llm::openai_compat::ollama::endpoint(
                target.config.kind,
                &target.config.base_url,
            )
            .is_some();
        let local_outline =
            native_text && target.model_caps.get(&target.model).is_some_and(|c| c.json);
        let window = if native_text {
            crate::llm::openai_compat::ollama::review_window(&caps, &target.model)
        } else {
            providers::effective_context_window(&caps, &target.model)
        };
        let completion = 4096.min(window / 2);
        if completion < 512 {
            return Err(unavailable());
        }
        let prompt_budget = compute_prompt_token_budget(window).min((window - completion) as usize);
        let config = &target.config;
        let unit_price = |a, b| {
            providers::estimate_usage_cost_cny(Some(config.kind.as_str()), &target.model, a, b, now)
        };
        let model_digest = hash(&(
            target.role,
            &config.id,
            config.kind,
            &config.base_url,
            &target.model,
            caps,
            window,
            &language,
        ))?;
        // Price changes expire consent, but do not invalidate paid model output.
        let config_digest = hash(&(
            &model_digest,
            price,
            unit_price(1_000_000, 0),
            unit_price(0, 1_000_000),
        ))?;
        Ok(Self {
            target,
            language,
            config_digest,
            model_digest,
            prompt_budget,
            local_outline,
            completion,
        })
    }
}

// Images are verified outside SQLite and reloaded before a confirmed send.
struct Input {
    messages: Vec<ChatMessage>,
    figure: Option<SourceFigure>,
    pdf: Option<Pdf>,
    saved: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Call {
    provider_id: String,
    model: String,
    prompt_version: &'static str,
    page_bounds: [i32; 2],
    image_ids: Vec<String>,
    input_digest: String,
    prompt_tokens: u64,
    completion_tokens: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    reused_digest: Option<String>,
    #[serde(skip)]
    input: Input,
}

impl Call {
    fn build(
        engine: &Engine,
        bounds: [i32; 2],
        messages: Vec<ChatMessage>,
        image: Option<(String, SourceFigure)>,
        pdf: Option<Pdf>,
    ) -> AppResult<Self> {
        let mut prompt = estimate_messages_tokens(&messages);
        if image.is_some() || pdf.is_some() {
            // A detailed PDF still uses one completion. Reserve its overview
            // and all four regions before presenting the quote.
            let views = pdf.as_ref().map_or(1, |p| p.mode.image_count());
            prompt += views
                * match engine.target.config.kind {
                    ProviderKind::Gemini => 3072,
                    // Account for high-resolution PDF views on the subscription
                    // path. This is a budgeting estimate, not metered usage.
                    ProviderKind::Chatgpt if pdf.is_some() => 2304,
                    _ => 2048,
                };
        }
        if prompt > engine.prompt_budget {
            return Err(unavailable());
        }
        let image_ids = image.iter().map(|(id, _)| id.clone()).collect();
        let figure = image.map(|(_, fig)| fig);
        let input_digest = if let Some(input) = &pdf {
            hash(&(&messages, input.identity(bounds[0])))?
        } else {
            hash(&(
                &messages,
                figure
                    .as_ref()
                    .map(|f| (&f.sha256, &f.mime, &f.role, f.byte_len)),
            ))?
        };
        Ok(Self {
            provider_id: engine.target.config.id.clone(),
            model: engine.target.model.clone(),
            prompt_version: PROMPT_VERSION,
            page_bounds: bounds,
            image_ids,
            input_digest,
            prompt_tokens: prompt as u64,
            completion_tokens: engine.completion,
            reused_digest: None,
            input: Input {
                messages,
                figure,
                pdf,
                saved: None,
            },
        })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Plan {
    material_id: String,
    revision: String,
    course_id: String,
    page: Option<i32>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    detail: bool,
    // Old quotes and vision calls have no per-run text model selection.
    #[serde(skip_serializing_if = "Option::is_none")]
    model_override: Option<crate::settings::ModelRef>,
    config_digest: String,
    retry_digest: String,
    // Already bound by both digests. Keep separately to distinguish a tariff
    // transition from a change of provider, model or prompt settings.
    #[serde(skip)]
    model_digest: String,
    calls: Vec<Call>,
}

impl Plan {
    fn kind(&self) -> &'static str {
        if self.page.is_some() {
            "page"
        } else {
            "outline"
        }
    }
    fn line(&self, engine: &Engine, now: i64) -> PrepareLine {
        let pending = self.calls.iter().filter(|c| c.input.saved.is_none());
        let prompt_tokens = pending.clone().map(|c| c.prompt_tokens).sum();
        let completion_tokens = pending.map(|c| u64::from(c.completion_tokens)).sum();
        let target = &engine.target;
        let kind = target.config.kind;
        let price = providers::estimate_usage_cost_cny(
            Some(kind.as_str()),
            &target.model,
            prompt_tokens,
            completion_tokens,
            now,
        );
        let reused = completion_tokens == 0;
        let known = reused || price > 0.0 || kind == ProviderKind::Local;
        PrepareLine {
            material_id: self.material_id.clone(),
            kind: self.kind().into(),
            page: self.page,
            detail: self.detail,
            prompt_tokens,
            completion_tokens,
            cost_cny: known.then_some(price),
            targets: if reused {
                Vec::new()
            } else {
                vec![PrepareTarget {
                    provider_id: target.config.id.clone(),
                    model_id: target.model.clone(),
                }]
            },
        }
    }
}

// A checkpoint belongs to one position of one target. Never serialize model
// output in a quote. Keep only its digest in Call until the next confirmation.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint {
    digest: String,
    text: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    // Decode entries independently. A malformed child must not invalidate
    // unrelated, paid work in the same page or outline.
    calls: Vec<serde_json::Value>,
    saved: Vec<serde_json::Value>,
    resume: String,
}

impl Plan {
    fn resume_key(
        &self,
        quote: &str,
        ord: i64,
        base: &str,
        raw: &str,
        revision: &str,
    ) -> AppResult<String> {
        hash(&(quote, ord, base, raw, revision, &self.retry_digest))
    }

    fn checkpoint(&self, quote: &str, ord: i64, idx: usize, text: String) -> AppResult<Checkpoint> {
        let digest = hash(&(quote, ord, idx, &self.retry_digest, &text))?;
        Ok(Checkpoint { digest, text })
    }

    fn journal(&self, quote: &str, ord: i64) -> AppResult<Journal> {
        let mut calls = Vec::new();
        let mut saved = Vec::new();
        for (idx, call) in self.calls.iter().enumerate() {
            let previous = call
                .input
                .saved
                .as_ref()
                .map(|text| self.checkpoint(quote, ord, idx, text.clone()))
                .transpose()?;
            let status = if previous.is_some() {
                "done"
            } else {
                "pending"
            };
            calls.push(status.into());
            saved.push(serde_json::to_value(previous)?);
        }
        let resume = self.resume_key(
            quote,
            ord,
            &self.revision,
            &serde_json::to_string(self)?,
            &self.revision,
        )?;
        Ok(Journal {
            calls,
            saved,
            resume,
        })
    }

    fn resume_failed(&mut self, db: &Connection) -> AppResult<()> {
        // Only the latest confirmed attempt can supply a retry. Never skip
        // past a success to reuse a previous failure for a new recognition.
        let mut stmt = db.prepare_cached(
            "SELECT i.quote_id,i.ord,i.revision,i.plan_json,i.state,i.result_json
             FROM rs_prepare_item i JOIN rs_prepare_quote q USING(quote_id)
             WHERE i.material_id=?1 AND i.page IS ?2 AND i.kind=?3 AND q.state='finished'
             ORDER BY i.rowid DESC LIMIT 1",
        )?;
        let mut rows = stmt.query(params![self.material_id, self.page, self.kind()])?;
        let Some(row) = rows.next()? else {
            return Ok(());
        };
        if row.get::<_, String>(4)? != "failed" {
            return Ok(());
        }
        let Some(raw) = row.get::<_, Option<String>>(5)? else {
            return Ok(());
        };
        let Ok(saved) = serde_json::from_str::<Journal>(&raw) else {
            return Ok(());
        };
        let quote: String = row.get(0)?;
        let ord: i64 = row.get(1)?;
        let key = self.resume_key(
            &quote,
            ord,
            &row.get::<_, String>(2)?,
            &row.get::<_, String>(3)?,
            &self.revision,
        )?;
        if saved.resume != key
            || saved.calls.len() != self.calls.len()
            || saved.saved.len() != self.calls.len()
        {
            return Ok(());
        }
        for (idx, prior) in saved.saved.into_iter().enumerate() {
            let Ok(prior) = serde_json::from_value::<Checkpoint>(prior) else {
                continue;
            };
            if saved.calls[idx] != "done"
                || hash(&(&quote, ord, idx, &self.retry_digest, &prior.text))? != prior.digest
            {
                continue;
            }
            let call = &mut self.calls[idx];
            if Output::default()
                .accept(self.page, call.page_bounds, &prior.text)
                .is_ok()
            {
                call.reused_digest = Some(prior.digest);
                call.input.saved = Some(prior.text);
            }
        }
        Ok(())
    }
}

fn source(db: &Connection, id: &str, rev: &str) -> AppResult<(String, i32)> {
    db.query_row("SELECT m.course_id,s.page_count FROM rs_source s
        JOIN material m ON m.id=s.material_id JOIN course c ON c.id=m.course_id
        WHERE s.material_id=?1 AND s.revision=?2 AND s.is_current=1 AND s.page_count>0
        AND m.deleted_at IS NULL AND m.parse_status='ready' AND c.deleted_at IS NULL AND c.is_implicit<>2",
        params![id,rev],|r|Ok((r.get(0)?,r.get(1)?))).optional()?.ok_or_else(stale)
}

fn page_calls(
    db: &Connection,
    item: &PrepareItem,
    page: i32,
    engine: &Engine,
) -> AppResult<Vec<Call>> {
    let args = params![item.material_id, item.revision, page];
    let visible = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM rs_page WHERE material_id=?1
        AND revision=?2 AND page=?3 AND state<>'hidden')",
        args,
        |r| r.get::<_, bool>(0),
    )?;
    if !visible {
        return Err(invalid());
    }
    let mut stmt=db.prepare_cached("SELECT p.image_id,p.ord,p.role,i.sha256,i.rel_path,i.mime,i.byte_len
        FROM rs_page_image p JOIN rs_image i ON i.material_id=p.material_id AND i.image_id=p.image_id
        WHERE p.material_id=?1 AND p.revision=?2 AND p.page=?3 ORDER BY p.ord")?;
    let mut images = stmt
        .query_map(args, |r| {
            Ok((
                r.get::<_, String>(0)?,
                SourceFigure {
                    ord: r.get::<_, u32>(1)? as usize,
                    role: r.get(2)?,
                    sha256: r.get(3)?,
                    file: r.get(4)?,
                    mime: r.get(5)?,
                    byte_len: r.get::<_, u32>(6)?.into(),
                },
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let full = images.iter().any(|(_, f)| f.role == "page_render");
    let detail = item.detail_pages.binary_search(&page).is_ok();
    if full && !detail {
        images.retain(|(_, f)| f.role == "page_render");
    } else if let Some(mut pdf) = Pdf::lookup(db, &item.material_id, &item.revision)? {
        // PDF pages have no hidden slides. Do not guess the page from a
        // heading, a printed slide number, or the order of embedded rasters.
        let physical: bool = db.query_row(
            "SELECT reader_page IS page FROM rs_page WHERE material_id=?1 AND revision=?2 AND page=?3",
            args, |r| r.get(0)
        )?;
        if !physical {
            return Err(no_image());
        }
        let prompt = if detail {
            pdf.mode = ReviewRender::Detail;
            vision_bridge::detail_vision_prompt(page)
        } else {
            vision_bridge::review_vision_prompt(page, true)
        };
        return Ok(vec![Call::build(
            engine,
            [page, page],
            vec![ChatMessage::user(prompt)],
            None,
            Some(pdf),
        )?]);
    }
    if images.is_empty() || detail {
        return Err(no_image());
    }
    let prompt = vision_bridge::review_vision_prompt(page, full);
    images
        .into_iter()
        .map(|image| {
            Call::build(
                engine,
                [page, page],
                vec![ChatMessage::user(prompt.clone())],
                Some(image),
                None,
            )
        })
        .collect()
}

fn outline_calls(
    db: &Connection,
    item: &PrepareItem,
    count: i32,
    engine: &Engine,
) -> AppResult<Vec<Call>> {
    let mut stmt=db.prepare_cached("SELECT p.page,p.state,p.local_text,COALESCE((SELECT group_concat(title,' ')
        FROM (SELECT title FROM rs_chapter c WHERE c.material_id=p.material_id AND c.revision=p.revision
        AND c.origin='local' AND c.start_page=p.page ORDER BY c.ord,c.id)), '')
        FROM rs_page p WHERE p.material_id=?1 AND p.revision=?2 ORDER BY p.page")?;
    let mut rows = stmt.query(params![item.material_id, item.revision])?;
    let mut calls = Vec::new();
    let mut batch = Vec::<(i32, String)>::new();
    let mut seen = 0;
    let mut has_text = false;
    let build = if engine.local_outline {
        local_outline::messages
    } else {
        outline::review_outline_messages
    };
    // Extracted equations and tables tokenize more densely than normal prose.
    let limit = if engine.local_outline {
        engine.prompt_budget * 2 / 3
    } else {
        engine.prompt_budget
    };
    let flush = |batch: &mut Vec<(i32, String)>, calls: &mut Vec<Call>| -> AppResult<()> {
        if let (Some(first), Some(last)) = (batch.first(), batch.last()) {
            let messages = build(&engine.language, batch)?;
            calls.push(Call::build(
                engine,
                [first.0, last.0],
                messages,
                None,
                None,
            )?);
            batch.clear();
        }
        Ok(())
    };
    while let Some(row) = rows.next()? {
        let page = row.get::<_, i32>(0)?;
        seen += 1;
        if page != seen || page > count {
            return Err(stale());
        }
        if row.get::<_, String>(1)? == "hidden" {
            flush(&mut batch, &mut calls)?;
            continue;
        }
        let title = row.get::<_, String>(3)?;
        let raw = row.get::<_, String>(2)?;
        let excerpt = if engine.local_outline {
            local_outline::excerpt(&title, &raw)
        } else {
            outline::review_page_excerpt(&title, &raw)
        };
        has_text |= !excerpt.trim().is_empty();
        batch.push((page, excerpt));
        let trial = build(&engine.language, &batch)?;
        // Also bound the worst case of one output chapter for every input page.
        if batch.len() > 1
            && (batch.len() * 80 > engine.completion as usize
                || estimate_messages_tokens(&trial) > limit)
        {
            let last = batch.pop().unwrap();
            flush(&mut batch, &mut calls)?;
            batch.push(last);
        }
    }
    if seen != count || !has_text {
        return Err(unavailable());
    }
    flush(&mut batch, &mut calls)?;
    Ok(calls)
}

struct QuotePlan {
    plans: Vec<Plan>,
    lines: Vec<PrepareLine>,
    digest: String,
    config_digest: String,
}

fn blocked(mut err: AppError, file: usize, page: Option<i32>) -> AppError {
    if matches!(
        err.code,
        "review_image_unavailable" | "review_prepare_unavailable" | "review_scope_invalid"
    ) {
        err.message = format!("prepare:{file}:{}", page.unwrap_or(0));
    }
    err
}

fn build(
    db: &Connection,
    state: &AppState,
    req: &PrepareReq,
    generation: u64,
    now: i64,
    version: &str,
) -> AppResult<QuotePlan> {
    let mut plans = Vec::new();
    let mut lines = Vec::new();
    let mut text = None;
    let mut vision = None;
    for (index, item) in req.items.iter().enumerate() {
        let (course_id, count) = source(db, &item.material_id, &item.revision)?;
        for page in item
            .outline
            .then_some(None)
            .into_iter()
            .chain(item.pages.iter().copied().map(Some))
        {
            let locate = |e| blocked(e, index + 1, page);
            let (slot, model_override) = if page.is_some() {
                (&mut vision, None)
            } else {
                (&mut text, req.model_override.as_ref())
            };
            if slot.is_none() {
                *slot = Some(
                    Engine::resolve(db, state, page.is_some(), model_override, now, version)
                        .map_err(locate)?,
                );
            }
            let engine = slot.as_ref().unwrap();
            let calls = match page {
                None => outline_calls(db, item, count, engine),
                Some(p) if p > count => Err(invalid()),
                Some(p) => page_calls(db, item, p, engine),
            }
            .map_err(locate)?;
            let source_key = db.query_row(
                "SELECT s.source_sha,s.parser_version,m.sha256,p.page_digest
                 FROM rs_source s JOIN material m ON m.id=s.material_id
                 LEFT JOIN rs_page p ON p.material_id=s.material_id AND p.revision=s.revision AND p.page=?3
                 WHERE s.material_id=?1 AND s.revision=?2",
                params![item.material_id,item.revision,page],
                |row| Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                )),
            )?;
            // Calls already bind exact input bytes, order, prompts and budgets.
            // Exclude mutable tariffs and sibling pages from this identity.
            let retry_digest = hash(&(
                generation,
                &state.data_dir,
                &course_id,
                &item.material_id,
                page,
                source_key,
                &engine.model_digest,
                &calls,
            ))?;
            let mut plan = Plan {
                material_id: item.material_id.clone(),
                revision: item.revision.clone(),
                course_id: course_id.clone(),
                page,
                detail: page.is_some_and(|p| item.detail_pages.binary_search(&p).is_ok()),
                model_override: model_override.cloned(),
                config_digest: engine.config_digest.clone(),
                retry_digest,
                model_digest: engine.model_digest.clone(),
                calls,
            };
            plan.resume_failed(db)?;
            lines.push(plan.line(engine, now));
            plans.push(plan);
        }
    }
    let config_digest = hash(&(
        generation,
        &state.data_dir,
        version,
        plans.iter().map(|p| &p.config_digest).collect::<Vec<_>>(),
    ))?;
    let digest = hash(&(&config_digest, &plans))?;
    Ok(QuotePlan {
        plans,
        lines,
        digest,
        config_digest,
    })
}

fn verify_images(state: &AppState, plans: &[Plan]) -> AppResult<()> {
    // Each normalized file contributes one contiguous group of targets.
    for (index, group) in plans
        .chunk_by(|a, b| a.material_id == b.material_id)
        .enumerate()
    {
        let mut checked_pdf = false;
        for plan in group {
            if !checked_pdf && let Some(pdf) = plan.calls.iter().find_map(|c| c.input.pdf.as_ref())
            {
                pdf.verify(&state.data_dir)
                    .map_err(|_| blocked(no_image(), index + 1, plan.page))?;
                checked_pdf = true;
            }
            for f in plan.calls.iter().filter_map(|c| c.input.figure.as_ref()) {
                source_store::checked_image(&state.data_dir, f)
                    .map_err(|_| blocked(no_image(), index + 1, plan.page))?;
            }
        }
    }
    Ok(())
}

pub fn prepare_estimate(state: &Arc<AppState>, req: PrepareReq) -> AppResult<PrepareQuote> {
    estimate_with_price_version(state, req, PRICE_VERSION)
}

fn estimate_with_price_version(
    state: &Arc<AppState>,
    req: PrepareReq,
    price: &str,
) -> AppResult<PrepareQuote> {
    let req = normalize(req)?;
    let generation = state.restore_preflight_generation()?;
    let now = now_millis();
    let quote = {
        let db = state.db_read()?;
        let tx = db.unchecked_transaction()?;
        let quote = build(&tx, state, &req, generation, now, price)?;
        tx.commit()?;
        quote
    };
    verify_images(state, &quote.plans)?;
    let quote_id = uuid::Uuid::now_v7().to_string();
    let mut db = state.db_write_in_generation(generation)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "INSERT INTO rs_prepare_quote(quote_id,digest,config_digest,state,created_at,expires_at)
        VALUES(?1,?2,?3,'quoted',?4,?5)",
        params![
            quote_id,
            quote.digest,
            quote.config_digest,
            now,
            now + REVIEW_QUOTE_TTL_MS
        ],
    )?;
    for (ord, p) in quote.plans.iter().enumerate() {
        if source(&tx, &p.material_id, &p.revision)?.0 != p.course_id {
            return Err(stale());
        }
        reject_busy(&tx, &p.material_id)?;
        tx.execute("INSERT INTO rs_prepare_item(quote_id,ord,material_id,revision,kind,page,plan_json,state)
            VALUES(?1,?2,?3,?4,?5,?6,?7,'pending')",params![quote_id,ord as i64,p.material_id,p.revision,p.kind(),p.page,serde_json::to_string(p)?])?;
    }
    tx.commit()?;
    Ok(PrepareQuote {
        quote_id,
        digest: quote.digest,
        lines: quote.lines,
    })
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplyReq {
    pub quote_id: String,
    pub digest: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplyResult {
    pub items: Vec<ApplyItem>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplyItem {
    pub material_id: String,
    pub kind: String,
    pub page: Option<i32>,
    pub status: String,
    pub code: Option<String>,
}

fn requote() -> AppError {
    AppError::new("review_quote_stale", "Re-estimate selected items")
}
fn running() -> AppError {
    AppError::new("review_prepare_running", "Preparation already in progress")
}
fn subscription_issue(code: &str) -> bool {
    matches!(code, "chatgpt_unreachable" | "chatgpt_limit" | "chatgpt_permission"
        | "chatgpt_reconnect" | "chatgpt_model" | "chatgpt_busy")
}

fn interrupted() -> AppError {
    AppError::new(
        "review_prepare_interrupted",
        "Check usage before estimating again",
    )
}
fn bad_response() -> AppError {
    AppError::new("review_prepare_invalid", "Invalid model response")
}

fn reject_busy(db: &Connection, id: &str) -> AppResult<()> {
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM rs_prepare_quote q JOIN rs_prepare_item i USING(quote_id)
        WHERE q.state='running' AND i.material_id=?1)",
        [id],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(running());
    }
    Ok(())
}

fn receipt(db: &Connection, req: &ApplyReq) -> AppResult<ApplyResult> {
    let mut stmt = db.prepare_cached(
        "SELECT material_id,kind,page,state,code FROM rs_prepare_item
        WHERE quote_id=?1 ORDER BY ord",
    )?;
    let items = stmt
        .query_map([&req.quote_id], |r| {
            Ok(ApplyItem {
                material_id: r.get(0)?,
                kind: r.get(1)?,
                page: r.get(2)?,
                status: r.get(3)?,
                code: r.get(4)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if items.is_empty()
        || items
            .iter()
            .any(|i| !matches!(i.status.as_str(), "done" | "failed" | "skipped"))
    {
        return Err(requote());
    }
    Ok(ApplyResult { items })
}

fn quote_state(db: &Connection, req: &ApplyReq) -> AppResult<String> {
    db.query_row(
        "SELECT CASE WHEN state='quoted' AND expires_at<=?3 THEN 'expired' ELSE state END
        FROM rs_prepare_quote WHERE quote_id=?1 AND digest=?2",
        params![req.quote_id, req.digest, now_millis()],
        |r| r.get(0),
    )
    .optional()?
    .ok_or_else(requote)
}

enum Claim {
    Finished(ApplyResult),
    Run(Vec<Plan>),
}

fn reconstruct(
    db: &Connection,
    state: &AppState,
    req: &ApplyReq,
    generation: u64,
) -> AppResult<QuotePlan> {
    let mut stmt = db.prepare(
        "SELECT ord,material_id,revision,kind,page,plan_json,state,result_json IS NULL,
            CASE WHEN kind='outline' THEN json_extract(plan_json,'$.modelOverride') END,
            CASE WHEN json_extract(plan_json,'$.detail')=1 THEN page END
        FROM rs_prepare_item WHERE quote_id=?1 ORDER BY ord",
    )?;
    let mut rows = stmt.query([&req.quote_id])?;
    let mut items = Vec::new();
    let mut saved = Vec::new();
    let mut model_override = None;
    while let Some(r) = rows.next()? {
        if r.get::<_, i64>(0)? != items.len() as i64
            || r.get::<_, String>(6)? != "pending"
            || !r.get::<_, bool>(7)?
        {
            return Err(requote());
        }
        if let Some(raw) = r.get::<_, Option<String>>(8)? {
            model_override = Some(serde_json::from_str(&raw)?);
        }
        items.push(PrepareItem {
            material_id: r.get(1)?,
            revision: r.get(2)?,
            outline: r.get::<_, String>(3)? == "outline",
            pages: r.get::<_, Option<i32>>(4)?.into_iter().collect(),
            detail_pages: r.get::<_, Option<i32>>(9)?.into_iter().collect(),
        });
        saved.push(r.get::<_, String>(5)?);
    }
    let selection = normalize(PrepareReq {
        items,
        model_override,
    })?;
    let current = build(
        db,
        state,
        &selection,
        generation,
        now_millis(),
        PRICE_VERSION,
    )?;
    if current.digest != req.digest || current.plans.len() != saved.len() {
        return Err(requote());
    }
    for (p, raw) in current.plans.iter().zip(saved) {
        if serde_json::to_string(p)? != raw {
            return Err(requote());
        }
    }
    Ok(current)
}

fn claim(state: &AppState, req: &ApplyReq, generation: u64) -> AppResult<Claim> {
    let quote = {
        let db = state.db_read()?;
        let tx = db.unchecked_transaction()?;
        match quote_state(&tx, req)?.as_str() {
            "finished" => return Ok(Claim::Finished(receipt(&tx, req)?)),
            "running" => return Err(running()),
            "quoted" => {}
            _ => return Err(requote()),
        }
        let quote = reconstruct(&tx, state, req, generation).map_err(|_| requote())?;
        tx.commit()?;
        quote
    };
    verify_images(state, &quote.plans).map_err(|_| requote())?;
    let mut db = state.db_write_in_generation(generation)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    match quote_state(&tx, req)?.as_str() {
        "finished" => return Ok(Claim::Finished(receipt(&tx, req)?)),
        "running" => return Err(running()),
        "quoted" => {}
        _ => return Err(requote()),
    }
    // A file check may be slow. Recheck ownership, bytes' identities, prices
    // and every reserved input after the check, before granting any send.
    let current = reconstruct(&tx, state, req, generation).map_err(|_| requote())?;
    for p in &current.plans {
        reject_busy(&tx, &p.material_id)?;
    }
    if tx.execute(
        "UPDATE rs_prepare_quote SET state='running'
       WHERE quote_id=?1 AND digest=?2 AND config_digest=?3 AND state='quoted' AND expires_at>?4",
        params![
            req.quote_id,
            req.digest,
            current.config_digest,
            now_millis()
        ],
    )? != 1
    {
        return Err(requote());
    }
    // Other outstanding consents for these inputs cannot serve as silent
    // retries after an uncertain response, even if no new source is published.
    tx.execute("UPDATE rs_prepare_quote SET state='expired' WHERE state='quoted'
      AND quote_id IN (SELECT alt.quote_id FROM rs_prepare_item alt JOIN rs_prepare_item own
         ON alt.material_id=own.material_id AND alt.revision=own.revision AND ifnull(alt.page,0)=ifnull(own.page,0)
         WHERE own.quote_id=?1)",[&req.quote_id])?;
    for (ord, plan) in current.plans.iter().enumerate() {
        let journal = plan.journal(&req.quote_id, ord as i64)?;
        tx.execute(
            "UPDATE rs_prepare_item SET result_json=?3 WHERE quote_id=?1 AND ord=?2",
            params![req.quote_id, ord as i64, serde_json::to_string(&journal)?],
        )?;
    }
    tx.commit()?;
    Ok(Claim::Run(current.plans))
}

// A savepoint is safe both in startup autocommit mode and inside restore's
// outer transaction. Preserve committed targets, per-call receipts and usage.
pub(crate) fn recover_interrupted(conn: &Connection) -> AppResult<usize> {
    conn.execute_batch("SAVEPOINT review_prepare_recovery")?;
    let result = (|| -> AppResult<usize> {
        conn.execute("UPDATE rs_prepare_item SET state='failed',code='review_prepare_interrupted',
            result_json=json_set(COALESCE(result_json,'{}'),'$.calls',
                json((SELECT json_group_array(CASE WHEN value IN ('running','pending') THEN 'failed' ELSE value END ORDER BY key)
                FROM json_each(rs_prepare_item.result_json,'$.calls'))))
            WHERE state IN ('pending','running') AND quote_id IN
                (SELECT quote_id FROM rs_prepare_quote WHERE state='running')",[])?;
        let count = conn.execute(
            "UPDATE rs_prepare_quote SET state='finished' WHERE state='running'",
            [],
        )?;
        conn.execute_batch("RELEASE review_prepare_recovery")?;
        Ok(count)
    })();
    if result.is_err() {
        conn.execute_batch("ROLLBACK TO review_prepare_recovery; RELEASE review_prepare_recovery")?;
    }
    result
}

struct Run<'a> {
    state: &'a AppState,
    lease: &'a crate::state::WorkspaceLease,
    req: &'a ApplyReq,
}

#[derive(Default)]
struct Output {
    outline: Vec<outline::OutlineEntry>,
    recognition: Vec<String>,
}

impl Output {
    /// Re-validate the same shape at the network and local receipt boundaries.
    /// Keep only the actual recognition or the accepted outline fields.
    fn accept(&mut self, page: Option<i32>, bounds: [i32; 2], raw: &str) -> AppResult<String> {
        let text = raw.trim();
        if text.is_empty() {
            return Err(bad_response());
        }
        if page.is_some() {
            if !source_store::has_transcription(text) {
                return Err(bad_response());
            }
            self.recognition.push(text.to_owned());
            return Ok(text.to_owned());
        }
        let entries = outline::review_parse_outline(text, bounds)?;
        let rows: Vec<_> = entries
            .iter()
            .map(|e| {
                serde_json::json!({
                    "title":e.title,"pageStart":e.page_start,"pageEnd":e.page_end,"level":e.level
                })
            })
            .collect();
        self.outline.extend(entries);
        Ok(serde_json::json!({"outline":rows}).to_string())
    }
}

impl Run<'_> {
    fn transaction<T>(
        &self,
        op: impl FnOnce(&rusqlite::Transaction<'_>) -> AppResult<T>,
    ) -> AppResult<T> {
        let mut db = self.state.db_write_in_generation(self.lease.generation())?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if quote_state(&tx, self.req)? != "running" {
            return Err(interrupted());
        }
        let value = op(&tx)?;
        tx.commit()?;
        Ok(value)
    }

    fn check(&self, db: &Connection, plan: &Plan) -> AppResult<Engine> {
        if self.lease.is_cancelled() {
            return Err(interrupted());
        }
        if source(db, &plan.material_id, &plan.revision)?.0 != plan.course_id {
            return Err(stale());
        }
        let engine = Engine::resolve(
            db,
            self.state,
            plan.page.is_some(),
            plan.model_override.as_ref(),
            now_millis(),
            PRICE_VERSION,
        )
        .map_err(|_| requote())?;
        if engine.model_digest != plan.model_digest {
            return Err(requote());
        }
        if engine.config_digest != plan.config_digest {
            // Stop this authorization immediately. The existing model outputs
            // remain eligible for a separately priced and confirmed retry.
            return Err(AppError::new(
                "prepare_tariff_changed",
                "Re-estimate remaining calls",
            ));
        }
        Ok(engine)
    }

    fn start(&self, plan: &Plan, ord: i64, idx: usize) -> AppResult<Engine> {
        self.transaction(|tx| {

            let engine = self.check(tx, plan)?;
            let path=format!("$.calls[{idx}]");
            let expected = if plan.calls[..idx].iter().all(|c| c.input.saved.is_some()) {
                "pending"
            } else {
                "running"
            };
            if tx.execute("UPDATE rs_prepare_item SET state='running',result_json=json_set(result_json,?3,'running')
                WHERE quote_id=?1 AND ord=?2 AND state=?4 AND json_extract(result_json,?3)='pending'
                AND plan_json=?5 AND material_id=?6 AND revision=?7",
                params![self.req.quote_id,ord,path,expected,serde_json::to_string(plan)?,plan.material_id,plan.revision])? != 1 {
                return Err(interrupted());
            }
            Ok(engine)
        })
    }

    async fn target(&self, plan: &Plan, ord: i64) -> AppResult<Output> {
        let mut output = Output::default();
        for (idx, c) in plan.calls.iter().enumerate() {
            if let Some(saved) = &c.input.saved {
                output.accept(plan.page, c.page_bounds, saved)?;
                continue;
            }
            let image = if let Some(pdf) = &c.input.pdf {
                let images = pdf.views(self.state, c.page_bounds[0]).await?;
                Some(vision_bridge::review_vision_request(
                    &c.model,
                    &c.input.messages[0].content,
                    "image/png",
                    &images,
                    c.completion_tokens,
                ))
            } else if let Some(f) = &c.input.figure {
                let bytes =
                    source_store::checked_image(&self.state.data_dir, f).map_err(|_| no_image())?;
                Some(vision_bridge::review_vision_request(
                    &c.model,
                    &c.input.messages[0].content,
                    &f.mime,
                    &[bytes],
                    c.completion_tokens,
                ))
            } else {
                None
            };
            let engine = self.start(plan, ord, idx)?;
            let target = &engine.target;
            let provider = self.state.llm.provider_for_review_schema(
                &target.config,
                target.model_caps.clone(),
                engine
                    .local_outline
                    .then(|| local_outline::schema(c.page_bounds)),
            );
            let cancel = self.lease.cancel_token();
            let response = if let Some(request) = image {
                provider.complete_multimodal(request, cancel).await
            } else {
                provider
                    .complete_text(
                        crate::llm::TextCompletionRequest {
                            model: c.model.clone(),
                            messages: c.input.messages.clone(),
                            json_mode: target
                                .model_caps
                                .get(&c.model)
                                .is_some_and(|caps| caps.json),
                            temperature: engine.local_outline.then_some(0.0),
                            max_tokens: Some(c.completion_tokens),
                        },
                        cancel,
                    )
                    .await
            };
            // Record reported cost even for invalid, stale or unusable responses.
            // No retries, fallback targets, or repair calls are permitted.
            if let Ok(response) = &response
                && let Some(usage) = &response.usage
            {
                let db = self.state.db_write_in_generation(self.lease.generation())?;
                providers::record_usage(&db, &target.config.id, &target.model, target.role, usage)?;
            }
            let result = response
                .map_err(|e| {
                    match e.code {
                        "budget_exceeded" => unavailable(),
                        code if subscription_issue(code) => e.for_review(),
                        _ => interrupted(),
                    }
                })
                .and_then(|response| {
                    let text = if engine.local_outline {
                        local_outline::aligned_ranges(
                            &response.content,
                            c.page_bounds,
                            &c.input.messages,
                        )?
                    } else {
                        response.content
                    };
                    output.accept(plan.page, c.page_bounds, &text)
                })
                .and_then(|text| plan.checkpoint(&self.req.quote_id, ord, idx, text));
            self.transaction(|tx| {
                let status = if result.is_ok() { "done" } else { "failed" };
                let saved = serde_json::to_string(&result.as_ref().ok())?;
                if tx.execute("UPDATE rs_prepare_item SET result_json=json_set(result_json,?3,?4,?5,json(?6))
                  WHERE quote_id=?1 AND ord=?2 AND state='running' AND json_extract(result_json,?3)='running'",
                    params![self.req.quote_id,ord,format!("$.calls[{idx}]"),status,format!("$.saved[{idx}]"),saved])? != 1 {
                    return Err(interrupted());
                }
                Ok(())
            })?;
            result?;
        }
        Ok(output)
    }

    fn publish(
        &self,
        offset: usize,
        group: &[Plan],
        mut outputs: Vec<AppResult<Output>>,
    ) -> AppResult<()> {
        self.transaction(|tx| {
            for (plan, result) in group.iter().zip(outputs.iter_mut()) {
                if result.is_ok() && let Err(err) = self.check(tx, plan) {
                    *result = Err(err);
                }
            }
            let first = &group[0];
            let id = &first.material_id;
            let revision = outputs.iter().any(Result::is_ok)
                .then(|| super::review_source::fork_revision(tx, id, &first.revision))
                .transpose()?;
            for (index, (plan, result)) in group.iter().zip(outputs).enumerate() {
                let (status, code) = match result {
                    Err(error) => {
                        let (status, code) = match error.code {
                            "prepare_tariff_changed" => ("failed", "review_quote_stale"),
                            "review_source_stale" | "review_quote_stale" => ("skipped", error.code),
                            "review_prepare_invalid" | "review_image_unavailable"
                            | "review_prepare_unavailable" => ("failed", error.code),
                            code if subscription_issue(code) => ("failed", error.code),
                            _ => ("failed", "review_prepare_interrupted"),
                        };
                        (status, Some(code))
                    }
                    Ok(output) => {
                        let new = revision.as_deref().ok_or_else(interrupted)?;
                        if let Some(page) = plan.page {
                            let text = output.recognition.join("\n\n");
                            let rendered = plan.calls.iter().any(|call| call.input.pdf.is_some());
                            source_store::recognize_page(tx, id, new, page, &text, rendered)?;
                        } else {
                            replace_outline(tx, id, new, output.outline)?;
                        }
                        ("done", None)
                    }
                };
                let ord = (offset + index) as i64;
                // Only this transaction may carry an unchanged failed target
                // forward to the revision published for a successful sibling.
                let resume = if status == "failed" {
                    Some(plan.resume_key(
                        &self.req.quote_id, ord, &plan.revision, &serde_json::to_string(plan)?,
                        revision.as_deref().unwrap_or(&plan.revision),
                    )?)
                } else {
                    None
                };
                let changed = tx.execute(
                    "UPDATE rs_prepare_item SET state=?3,code=?4,
                     result_json=json_set(result_json,'$.resume',?5,
                      '$.saved',json(CASE WHEN ?3='failed' THEN json_extract(result_json,'$.saved') END),
                      '$.calls',json((SELECT json_group_array(
                      CASE WHEN value='running' THEN 'failed' WHEN value='pending' THEN 'skipped' ELSE value END ORDER BY key)
                      FROM json_each(rs_prepare_item.result_json,'$.calls'))))
                     WHERE quote_id=?1 AND ord=?2 AND state IN ('pending','running')",
                    params![self.req.quote_id, ord, status, code, resume],
                )?;
                if changed != 1 {
                    return Err(interrupted());
                }
                if status == "done" {
                    tx.execute("UPDATE rs_prepare_item SET result_json=json_remove(result_json,'$.saved','$.resume')
                         WHERE material_id=?1 AND page IS ?2 AND state='failed'
                         AND json_type(result_json,'$.saved')='array'",params![id,plan.page])?;
                }
            }
            Ok(())
        })
    }

    fn finish(&self) -> AppResult<ApplyResult> {
        self.transaction(|tx| {
            let result = receipt(tx, self.req)?;
            tx.execute(
                "UPDATE rs_prepare_quote SET state='finished' WHERE quote_id=?1",
                [&self.req.quote_id],
            )?;
            Ok(result)
        })
    }
}

fn replace_outline(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    revision: &str,
    outline: Vec<outline::OutlineEntry>,
) -> AppResult<()> {
    tx.execute(
        "DELETE FROM rs_chapter WHERE material_id=?1 AND revision=?2 AND origin='ai'",
        params![id, revision],
    )?;
    let next = tx.query_row(
        "SELECT COALESCE(MAX(ord)+1,0) FROM rs_chapter WHERE material_id=?1 AND revision=?2",
        params![id, revision],
        |r| r.get::<_, i64>(0),
    )?;
    for (n, entry) in outline.into_iter().enumerate() {
        tx.execute(
            "INSERT INTO rs_chapter(material_id,revision,id,origin,title,start_page,end_page,ord)
             VALUES(?1,?2,?3,'ai',?4,?5,?6,?7)",
            params![
                id,
                revision,
                uuid::Uuid::now_v7().to_string(),
                entry.title,
                entry.page_start,
                entry.page_end,
                next + n as i64
            ],
        )?;
    }
    Ok(())
}

pub async fn prepare_apply(state: &Arc<AppState>, req: ApplyReq) -> AppResult<ApplyResult> {
    let lease = state.begin_workspace_lease()?;
    let plans = match claim(state, &req, lease.generation())? {
        Claim::Finished(result) => return Ok(result),
        Claim::Run(plans) => plans,
    };
    let run = Run {
        state,
        lease: &lease,
        req: &req,
    };
    let mut offset = 0;
    for group in plans.chunk_by(|a, b| a.material_id == b.material_id) {
        let mut outputs = Vec::new();
        for (index, plan) in group.iter().enumerate() {
            outputs.push(run.target(plan, (offset + index) as i64).await);
        }
        if run.publish(offset, group, outputs).is_err() {
            // Publication rolled back. Close just this material's receipts,
            // leaving all earlier commits intact and later materials independent.
            let failed = group.iter().map(|_| Err(interrupted())).collect();
            run.publish(offset, group, failed)?;
        }
        offset += group.len();
    }
    run.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        db::open_memory,
        llm::{ModelCaps, gateway::LlmGateway},
        providers::{ProviderInput, ProviderKind},
        secrets::MemoryStore,
        settings::{AppSettings, ModelRef, ModelRole, set_settings},
        sidecar::SidecarManager,
    };
    use serde_json::{Value, json};
    use std::{path::Path, sync::Mutex};
    use wiremock::MockServer;

    use std::sync::atomic::{AtomicI64, Ordering};

    tokio::task_local! { static QUOTE_CLOCK: Arc<AtomicI64>; }

    pub(super) fn now_millis() -> i64 {
        QUOTE_CLOCK
            .try_with(|clock| clock.load(Ordering::SeqCst))
            .unwrap_or_else(|_| crate::db::now_millis())
    }

    fn setup(dir: &Path, url: &str) -> Arc<AppState> {
        let http = crate::http_client();
        let state = Arc::new(AppState {
            db: Mutex::new(open_memory().unwrap()),
            secrets: Arc::new(MemoryStore::new()),
            llm: Arc::new(LlmGateway::new(http.clone())),
            http,
            streams: Default::default(),
            tasks: Default::default(),
            import_locks: Default::default(),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir: dir.to_owned(),
            resource_dir: None,
            app_version: "test".into(),
        });
        let db = state.db.lock().unwrap();
        let provider = providers::upsert_provider(
            &db,
            state.secrets.as_ref(),
            ProviderInput {
                id: None,
                kind: ProviderKind::OpenaiCompatible,
                name: "Test".into(),
                base_url: url.into(),
                api_key: Some("test-key-private".into()),
            },
        )
        .unwrap();
        providers::set_model_caps(
            &db,
            &provider.id,
            "unknown-vision",
            &ModelCaps {
                vision: true,
                json: true,
                reasoning: false,
                tools: false,
                context_window: Some(16000),
            },
        )
        .unwrap();
        set_settings(
            &db,
            &AppSettings {
                roles: [(
                    ModelRole::Main,
                    ModelRef {
                        provider_id: provider.id,
                        model: "unknown-vision".into(),
                    },
                )]
                .into(),
                ..Default::default()
            },
        )
        .unwrap();
        db.execute("INSERT INTO course(id,title,is_implicit,created_at,updated_at) VALUES('c','Course',0,0,0)",[]).unwrap();
        for id in ["alpha", "beta", "gamma", "delta"] {
            db.execute("INSERT INTO material(id,course_id,kind,title,file_path,sha256,page_count,parse_status,created_at,updated_at) VALUES(?1,'c','pdf',?1,?1,?1,48,'ready',1,1)",[id]).unwrap();
            db.execute(
                "INSERT INTO rs_source VALUES(?1,'v',NULL,'sha','v1',48,1,1)",
                [id],
            )
            .unwrap();
            db.execute(
                "INSERT INTO rs_chapter VALUES(?1,'v','l','local','Local',1,48,0)",
                [id],
            )
            .unwrap();
            for n in 1..=48 {
                let text = format!("{id}-sentinel-{n}");
                db.execute(
                    "INSERT INTO rs_page VALUES(?1,'v',?2,?2,'ready',?3,NULL,?3,'[]','[]')",
                    params![id, n, text],
                )
                .unwrap();
            }
        }
        db.execute(
            "UPDATE rs_page SET state='hidden',reader_page=NULL WHERE page=3",
            [],
        )
        .unwrap();
        let run = uuid::Uuid::now_v7();
        for (id, page, total, role) in [
            ("alpha", 48, 1, "page_render"),
            ("beta", 2, 1, "embedded"),
            ("beta", 4, 33, "embedded"),
            ("gamma", 1, 1, "embedded"),
        ] {
            let path = dir.join(format!("materials/{run}/figures/{role}"));
            std::fs::create_dir_all(path).unwrap();
            for ord in 0..total {
                let mut output = std::io::Cursor::new(Vec::new());
                image::RgbImage::from_pixel(2, 2, image::Rgb([ord, page, 5]))
                    .write_to(&mut output, image::ImageFormat::Png)
                    .unwrap();
                let bytes = output.into_inner();
                let sha = format!("{:x}", sha2::Sha256::digest(&bytes));
                let rel = format!("materials/{run}/figures/{role}/{sha}.png");
                std::fs::write(dir.join(&rel), &bytes).unwrap();
                let img = format!("{id}-{page}-{ord}");
                db.execute(
                    "INSERT INTO rs_image VALUES(?1,?2,?3,?4,'image/png',?5)",
                    params![id, img, sha, rel, bytes.len() as i64],
                )
                .unwrap();
                db.execute(
                    "INSERT INTO rs_page_image VALUES(?1,'v',?2,?3,?4,?5)",
                    params![id, page, ord, img, role],
                )
                .unwrap();
            }
        }
        drop(db);
        state
    }

    #[tokio::test]
    async fn managed_pdf_uses_one_whole_page_instead_of_slide_artwork_including_legacy_pages() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let state = setup(dir.path(), &server.uri());
        let owned = dir
            .path()
            .join("materials")
            .join(format!("{}.pdf", uuid::Uuid::now_v7()));
        let bytes = b"%PDF-1.5 trusted original for estimate only";
        std::fs::write(&owned, bytes).unwrap();
        let digest = format!("{:x}", Sha256::digest(bytes));
        {
            let conn = state.db_write().unwrap();
            conn.execute(
                "UPDATE material SET sha256=?1,file_path=?2 WHERE id='beta'",
                params![digest, owned.to_string_lossy()],
            )
            .unwrap();
            conn.execute(
                "UPDATE rs_source SET source_sha=?1 WHERE material_id='beta'",
                [&digest],
            )
            .unwrap();
            conn.execute(
                "UPDATE rs_page SET state='partial' WHERE material_id='beta' AND page IN (2,4,5)",
                [],
            )
            .unwrap();
        }
        let req = |pages: Vec<i32>| PrepareReq {
            items: vec![PrepareItem {
                material_id: "beta".into(),
                revision: "v".into(),
                outline: false,
                pages,
                detail_pages: vec![],
            }],
            model_override: None,
        };
        let quote = prepare_estimate(&state, req(vec![4, 2])).unwrap();
        let rows = plans(&state, &quote);
        for row in &rows {
            assert_eq!(row["calls"].as_array().unwrap().len(), 1);
            assert!(row["calls"][0]["imageIds"].as_array().unwrap().is_empty());
            assert!(!row.to_string().contains(&*owned.to_string_lossy()));
        }
        assert_ne!(
            rows[0]["calls"][0]["inputDigest"],
            rows[1]["calls"][0]["inputDigest"]
        );
        assert_eq!(
            prepare_estimate(&state, req(vec![5])).unwrap().lines.len(),
            1
        );
        assert!(prepare_estimate(&state, req(vec![3])).is_err());
        std::fs::write(&owned, b"%PDF-tampered").unwrap();
        assert!(prepare_estimate(&state, req(vec![4])).is_err());
        let apply = ApplyReq {
            quote_id: quote.quote_id,
            digest: quote.digest,
        };
        assert!(prepare_apply(&state, apply).await.is_err());
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[test]
    fn binary_row_width_is_checked_without_overwriting_either_transcription() {
        let dir = tempfile::tempdir().unwrap();
        let state = setup(dir.path(), "http://example.invalid");
        let mut db = state.db_write().unwrap();
        let tx = db.transaction().unwrap();
        let original = "Shift register\nx 10000000\n(x 00000000 )\n00001111";
        tx.execute(
            "UPDATE rs_page SET local_text=?1,warnings_json='[\"image_mask\"]'
             WHERE material_id='beta' AND revision='v' AND page=1",
            [original],
        )
        .unwrap();
        for (text, expected, mismatch) in [
            ("x1000000\n(x0000000)\n00001111", "partial", true),
            ("$X10000000$\n(x00000000)\n0000 1111", "ready", false),
            ("x100000000\n00001111", "partial", true),
            ("x10000000\n00001111\n0000111", "ready", false),
            ("x10000000\nClock = 0000111 Hz", "ready", false),
            ("[unclear]\n00001111", "partial", false),
        ] {
            source_store::recognize_page(&tx, "beta", "v", 1, text, true).unwrap();
            let (state, local, recognized, json): (String, String, String, String) = tx
                .query_row(
                    "SELECT state,local_text,recognition_text,warnings_json FROM rs_page
                 WHERE material_id='beta' AND revision='v' AND page=1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .unwrap();
            assert_eq!(state, expected, "{text}");
            assert_eq!(local, original);
            assert_eq!(recognized, text);
            let warnings: Vec<String> = serde_json::from_str(&json).unwrap();
            assert_eq!(warnings.first().unwrap(), "image_mask");
            assert_eq!(warnings.contains(&"bit_width_mismatch".into()), mismatch);
        }
    }

    #[test]
    fn a_recognition_with_gaps_is_not_a_fully_recognized_page() {
        let dir = tempfile::tempdir().unwrap();
        let state = setup(dir.path(), "http://example.invalid");
        let mut db = state.db_write().unwrap();
        let tx = db.transaction().unwrap();
        for (page, text, expected) in [
            (1, "A → B, [unclear] → C", "partial"),
            (2, "A → B, D → C", "ready"),
        ] {
            source_store::recognize_page(&tx, "beta", "v", page, text, true).unwrap();
            let actual: String = tx
                .query_row(
                    "SELECT state FROM rs_page WHERE material_id='beta' AND page=?1",
                    [page],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(actual, expected);
        }
    }

    fn request() -> PrepareReq {
        serde_json::from_value(json!({"items":[
           {"materialId":"alpha","revision":"v","outline":true,"pages":[]},
           {"materialId":"beta","revision":"v","outline":false,"pages":[4,2,4]},
           {"materialId":"alpha","revision":"v","outline":true,"pages":[]}
        ]}))
        .unwrap()
    }

    fn plans(state: &AppState, quote: &PrepareQuote) -> Vec<Value> {
        state
            .db_read()
            .unwrap()
            .prepare("SELECT plan_json FROM rs_prepare_item WHERE quote_id=?1 ORDER BY ord")
            .unwrap()
            .query_map([&quote.quote_id], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|s| serde_json::from_str(&s.unwrap()).unwrap())
            .collect()
    }

    fn contract<T: serde::de::DeserializeOwned + serde::Serialize>(key: &str) {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../src/lib/review-fixtures/prepare.json"
        ))
        .unwrap();
        let mut v = fixture[key].clone();
        let req = serde_json::from_value::<T>(v.clone()).unwrap();
        assert_eq!(serde_json::to_value(req).unwrap(), v);
        v["secret"] = true.into();
        assert!(serde_json::from_value::<T>(v.clone()).is_err());
        v.as_object_mut().unwrap().remove("secret");
        if let Some(list) = if key == "quote" {
            v.get_mut("lines")
        } else {
            v.get_mut("items")
        } {
            list[0]["apiKey"] = "private".into();
            assert!(serde_json::from_value::<T>(v).is_err());
        }
    }

    #[test]
    fn quote_contract() {
        contract::<PrepareReq>("request");
        contract::<PrepareQuote>("quote");
    }

    #[tokio::test]
    async fn quote_covers_all_selected_images_without_sending() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let state = setup(dir.path(), &server.uri());
        let quote = prepare_estimate(&state, request()).unwrap();
        assert_eq!(
            quote
                .lines
                .iter()
                .map(|l| (l.material_id.as_str(), l.kind.as_str(), l.page))
                .collect::<Vec<_>>(),
            [
                ("alpha", "outline", None),
                ("beta", "page", Some(2)),
                ("beta", "page", Some(4))
            ]
        );
        assert!(quote.lines.iter().all(|l| l.cost_cny.is_none()
            && l.targets.len() == 1
            && l.completion_tokens > 0
            && l.prompt_tokens > 0));
        let rows = plans(&state, &quote);
        let calls = rows[2]["calls"].as_array().unwrap();
        assert_eq!(calls.len(), 33);
        assert_eq!(calls[32]["imageIds"], json!(["beta-4-32"]));
        for c in calls {
            for field in [
                "providerId",
                "model",
                "promptVersion",
                "pageBounds",
                "inputDigest",
                "promptTokens",
                "completionTokens",
            ] {
                assert!(!c[field].is_null());
            }
            assert_eq!(c["pageBounds"], json!([4, 4]));
        }
        let serialized = serde_json::to_string(&rows).unwrap();
        for sensitive in [
            "sentinel",
            "private",
            "127.0.0.1",
            "materials/",
            "gamma",
            "delta",
        ] {
            assert!(!serialized.contains(sensitive));
        }
        assert_eq!(
            state
                .db_read()
                .unwrap()
                .query_row("SELECT COUNT(*) FROM rs_source", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            4
        );
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[test]
    fn long_outline_includes_last_page_without_hidden_or_adjacent_content() {
        let dir = tempfile::tempdir().unwrap();
        let state = setup(dir.path(), "http://127.0.0.1:1");
        state
            .db_write()
            .unwrap()
            .execute(
                "UPDATE rs_page SET local_text=local_text||?1 WHERE material_id='alpha'",
                ["讲".repeat(1200)],
            )
            .unwrap();
        let mut req = request();
        req.items[0].pages = vec![48];
        let quote = prepare_estimate(&state, req).unwrap();
        let rows = plans(&state, &quote);
        let calls = rows[0]["calls"].as_array().unwrap();
        assert!(calls.len() > 1);
        assert_eq!(calls.last().unwrap()["pageBounds"][1], 48);
        assert_eq!(rows[1]["calls"][0]["imageIds"], json!(["alpha-48-0"]));
        let before = quote.digest;
        state
            .db_write()
            .unwrap()
            .execute(
                "UPDATE rs_page SET local_text='forbidden' WHERE page=3 OR material_id='beta'",
                [],
            )
            .unwrap();
        let mut req = request();
        req.items[0].pages = vec![48];
        assert_eq!(before, prepare_estimate(&state, req).unwrap().digest);
    }

    #[test]
    fn quote_rejects_missing_hidden_and_conflicting_targets_and_rolls_back() {
        let dir = tempfile::tempdir().unwrap();
        let state = setup(dir.path(), "http://127.0.0.1:1");
        for page in [0, 1, 3, 49] {
            let mut req = request();
            req.items[1].pages = vec![page];
            assert!(prepare_estimate(&state, req).is_err());
        }
        let mut req = request();
        req.items[2].revision = "other".into();
        assert_eq!(
            prepare_estimate(&state, req).unwrap_err().code,
            "review_source_stale"
        );
        state.db_write().unwrap().execute_batch("CREATE TRIGGER fail BEFORE INSERT ON rs_prepare_item WHEN NEW.ord=2 BEGIN SELECT RAISE(ABORT,'stop'); END;").unwrap();
        assert!(prepare_estimate(&state, request()).is_err());
        assert_eq!(
            state
                .db_read()
                .unwrap()
                .query_row("SELECT COUNT(*) FROM rs_prepare_quote", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn price_configuration_and_revision_are_bound() {
        let dir = tempfile::tempdir().unwrap();
        let state = setup(dir.path(), "http://127.0.0.1:1");
        let original = prepare_estimate(&state, request()).unwrap();
        let diff =
            estimate_with_price_version(&state, request(), "different-price-version").unwrap();
        assert_ne!(original.digest, diff.digest);
        state
            .db_write()
            .unwrap()
            .execute("UPDATE provider SET kind='deepseek'", [])
            .unwrap();
        let priced = prepare_estimate(&state, request()).unwrap();
        assert_ne!(original.digest, priced.digest);
        assert!(
            priced
                .lines
                .iter()
                .all(|l| l.cost_cny.is_some_and(|x| x > 0.0))
        );
        {
            let mut db = state.db_write().unwrap();
            let tx = db.transaction().unwrap();
            let rev = super::super::review_source::fork_revision(&tx, "alpha", "v").unwrap();
            tx.commit().unwrap();
            drop(db);
            let mut req = request();
            for i in &mut req.items {
                if i.material_id == "alpha" {
                    i.revision = rev.clone();
                }
            }
            assert_ne!(priced.digest, prepare_estimate(&state, req).unwrap().digest);
        }
    }

    #[test]
    fn apply_contract() {
        contract::<ApplyReq>("apply");
        contract::<ApplyResult>("result");
    }

    fn confirmed(state: &Arc<AppState>, req: PrepareReq) -> ApplyReq {
        let quote = prepare_estimate(state, req).unwrap();
        ApplyReq {
            quote_id: quote.quote_id,
            digest: quote.digest,
        }
    }
    fn just_pages(id: &str, pages: Vec<i32>) -> PrepareReq {
        PrepareReq {
            model_override: None,
            items: vec![PrepareItem {
                material_id: id.into(),
                revision: "v".into(),
                outline: false,
                pages,
                detail_pages: vec![],
            }],
        }
    }
    fn count(state: &AppState, sql: &str) -> i64 {
        state
            .db_read()
            .unwrap()
            .query_row(sql, [], |r| r.get(0))
            .unwrap()
    }
    use wiremock::{Mock, Request, ResponseTemplate, matchers::method};
    fn reply(req: &Request) -> ResponseTemplate {
        let data: Value = serde_json::from_slice(&req.body).unwrap();
        let messages = data["messages"].as_array().unwrap();
        let content = &messages.last().unwrap()["content"];
        let text = if let Some(raw) = content.as_str() {
            let body: Value = serde_json::from_str(raw).unwrap();
            let pages = body["pages"].as_array().unwrap();
            json!({"outline":[{"title":"Generated","pageStart":pages[0][0],"pageEnd":pages.last().unwrap()[0]}]}).to_string()
        } else {
            "recognized".into()
        };
        ResponseTemplate::new(200).set_body_json(json!({
            "choices":[{"message":{"content":text}}],
            "usage":{"prompt_tokens":54,"completion_tokens":8}
        }))
    }

    fn selected_outline(state: &AppState, url: &str) -> PrepareReq {
        let db = state.db_write().unwrap();
        let provider = providers::upsert_provider(
            &db,
            state.secrets.as_ref(),
            ProviderInput {
                id: None,
                kind: ProviderKind::OpenaiCompatible,
                name: "Outline".into(),
                base_url: url.into(),
                api_key: Some("test-outline-private".into()),
            },
        )
        .unwrap();
        providers::set_model_caps(
            &db,
            &provider.id,
            "outline-text",
            &providers::guess_model_caps("outline-text"),
        )
        .unwrap();
        serde_json::from_value(json!({
            "items":[{"materialId":"alpha","revision":"v","outline":true,"pages":[48]}],
            "modelOverride":{"providerId":provider.id,"model":"outline-text"}
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn selected_outline_model_is_quoted_and_sent_only_for_text() {
        let vision = MockServer::start().await;
        let text = MockServer::start().await;
        for (server, model, calls) in [
            (&text, "outline-text", 2u64),
            (&vision, "unknown-vision", 1),
        ] {
            Mock::given(method("POST"))
                .and(wiremock::matchers::body_partial_json(
                    json!({"model":model}),
                ))
                .respond_with(reply)
                .expect(calls)
                .mount(server)
                .await;
        }
        let dir = tempfile::tempdir().unwrap();
        let state = setup(dir.path(), &vision.uri());
        let req = selected_outline(&state, &text.uri());
        let selected = req.model_override.clone().unwrap();
        let settings = || crate::settings::get_settings(&state.db_read().unwrap()).unwrap();
        let original = settings();
        let mut default_req = just_pages("alpha", vec![48]);
        default_req.items[0].outline = true;
        let default = prepare_estimate(&state, default_req).unwrap();
        assert_eq!(default.lines[0].targets[0].model_id, "unknown-vision");
        let quote = prepare_estimate(&state, req).unwrap();
        assert_ne!(quote.digest, default.digest);
        let target = &quote.lines[0].targets[0];
        assert_eq!(target.provider_id, selected.provider_id);
        assert_eq!(target.model_id, selected.model);
        assert_eq!(quote.lines[1].targets[0].model_id, "unknown-vision");
        let rows = plans(&state, &quote);
        assert_eq!(rows[0]["modelOverride"], json!(selected));
        assert_eq!(rows[1], plans(&state, &default)[1]);
        assert!(text.received_requests().await.unwrap().is_empty());
        assert!(vision.received_requests().await.unwrap().is_empty());
        let result = prepare_apply(
            &state,
            ApplyReq {
                quote_id: quote.quote_id,
                digest: quote.digest,
            },
        )
        .await
        .unwrap();
        assert!(result.items.iter().all(|item| item.status == "done"));
        assert_eq!(settings(), original);
        assert_eq!(
            count(
                &state,
                "SELECT COUNT(*) FROM llm_usage WHERE model='outline-text' AND role='fast'"
            ),
            2
        );
    }

    #[tokio::test]
    async fn removed_outline_model_cannot_fall_back_or_block_vision_only_quotes() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let state = setup(dir.path(), &server.uri());
        let req = selected_outline(&state, &server.uri());
        let selected = req.model_override.clone();
        let apply = confirmed(&state, req);
        state
            .db_write()
            .unwrap()
            .execute(
                "DELETE FROM provider_model WHERE model_id='outline-text'",
                [],
            )
            .unwrap();
        assert_eq!(
            prepare_apply(&state, apply).await.unwrap_err().code,
            "review_quote_stale"
        );
        let mut req = just_pages("alpha", vec![48]);
        req.model_override = selected;
        let quote = prepare_estimate(&state, req).unwrap();
        assert_eq!(quote.lines[0].targets[0].model_id, "unknown-vision");
        assert!(plans(&state, &quote)[0].get("modelOverride").is_none());
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn stale_or_tampered_quote_never_sends() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let state = setup(dir.path(), &server.uri());
        for sql in [
            "UPDATE rs_prepare_quote SET created_at=1,expires_at=2",
            "UPDATE rs_prepare_item SET plan_json='{}' WHERE page=4",
            "UPDATE rs_page SET local_text='changed' WHERE material_id='alpha' AND page=1",
        ] {
            let req = confirmed(&state, request());
            state.db_write().unwrap().execute(sql, []).unwrap();
            assert_eq!(
                prepare_apply(&state, req).await.unwrap_err().code,
                "review_quote_stale"
            );
        }
        let req = confirmed(&state, request());
        state
            .db_write()
            .unwrap()
            .execute("UPDATE provider SET base_url=base_url||'/different'", [])
            .unwrap();
        assert_eq!(
            prepare_apply(&state, req).await.unwrap_err().code,
            "review_quote_stale"
        );
        let req = confirmed(&state, request());
        let path: String = state
            .db_read()
            .unwrap()
            .query_row(
                "SELECT rel_path FROM rs_image WHERE image_id='beta-4-32'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        std::fs::write(dir.path().join(path), b"damaged").unwrap();
        assert_eq!(
            prepare_apply(&state, req).await.unwrap_err().code,
            "review_quote_stale"
        );
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn publish_successes_once_keep_manual_annotations_and_block_stale_source() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let state = setup(dir.path(), &server.uri());
        state.db_write().unwrap().execute_batch("
            INSERT INTO rs_chapter VALUES('alpha','v','m','manual','Manual',4,7,1),('alpha','v','a','ai','Old',1,1,2);
            INSERT INTO material_annotation(id,material_id,page,kind,note_text,created_at,updated_at)
            VALUES('n','alpha',1,'note','keep',1,1);").unwrap();
        let mut targets = request();
        targets.items.extend(just_pages("gamma", vec![1]).items);
        let apply = confirmed(&state, targets);
        let competing = confirmed(&state, request());
        let other = state.clone();
        Mock::given(method("POST"))
            .respond_with(move |req: &Request| {
                let sent = String::from_utf8_lossy(&req.body);
                if sent.contains("Physical page 4,") {
                    return ResponseTemplate::new(503);
                }
                if sent.contains("Physical page 2,") {
                    let mut db = other.db_write().unwrap();
                    let tx = db.transaction().unwrap();
                    super::super::review_source::fork_revision(&tx, "gamma", "v").unwrap();
                    tx.commit().unwrap();
                }
                reply(req)
            })
            .mount(&server)
            .await;
        let (a, b, c) = tokio::join!(
            prepare_apply(&state, apply.clone()),
            prepare_apply(&state, apply.clone()),
            prepare_apply(&state, competing)
        );
        assert_eq!(b.unwrap_err().code, "review_prepare_running");
        assert!(matches!(
            c.unwrap_err().code,
            "review_prepare_running" | "review_quote_stale"
        ));
        let result = a.unwrap();
        assert_eq!(
            result
                .items
                .iter()
                .map(|i| i.status.as_str())
                .collect::<Vec<_>>(),
            ["done", "done", "failed", "skipped"]
        );
        assert_eq!(
            result.items[2].code.as_deref(),
            Some("review_prepare_interrupted")
        );
        assert_eq!(result.items[3].code.as_deref(), Some("review_source_stale"));
        assert_eq!(prepare_apply(&state, apply).await.unwrap(), result);
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 4);
        for r in requests {
            let raw = String::from_utf8_lossy(&r.body);
            for key in [
                "beta-sentinel",
                "gamma",
                "delta",
                "alpha-sentinel-3\"",
                "Physical page 1,",
            ] {
                assert!(!raw.contains(key));
            }
        }
        assert_eq!(count(&state, "SELECT count(*) FROM llm_usage"), 3);
        assert_eq!(
            count(
                &state,
                "SELECT count(*) FROM rs_chapter WHERE material_id='alpha' AND revision<>'v' AND title IN ('Manual','Generated','Local')"
            ),
            4
        );
        assert_eq!(
            count(
                &state,
                "SELECT count(*) FROM material_annotation WHERE note_text='keep'"
            ),
            1
        );
        assert_eq!(
            count(
                &state,
                "SELECT count(*) FROM rs_page WHERE material_id='alpha' AND revision<>'v' AND page_digest=local_text"
            ),
            48
        );
        assert_eq!(
            count(
                &state,
                "SELECT count(*) FROM rs_page WHERE material_id='beta' AND revision<>'v' AND page_digest=local_text AND recognition_text IS NULL"
            ),
            47
        );
        assert_eq!(
            count(
                &state,
                "SELECT count(*) FROM rs_page WHERE recognition_text='recognized' AND material_id='beta' AND page=2 AND local_text='beta-sentinel-2'"
            ),
            1
        );
        assert_eq!(
            count(
                &state,
                "SELECT count(*) FROM rs_page_image WHERE revision='v' AND material_id='beta'"
            ),
            34
        );
        assert_eq!(
            count(
                &state,
                "SELECT count(*) FROM rs_prepare_item WHERE page=4 AND state='failed' AND json_extract(result_json,'$.calls[0]')='failed'"
            ),
            1
        );
    }

    #[tokio::test]
    async fn covers_33_images_and_publishes_both_pages_together() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(reply)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let state = setup(dir.path(), &server.uri());
        let apply = confirmed(&state, just_pages("beta", vec![4, 2, 4]));
        let result = prepare_apply(&state, apply.clone()).await.unwrap();
        assert!(
            result
                .items
                .iter()
                .all(|r| r.status == "done" && r.code.is_none())
        );
        assert_eq!(prepare_apply(&state, apply).await.unwrap(), result);
        assert_eq!(server.received_requests().await.unwrap().len(), 34);
        assert_eq!(count(&state, "SELECT COUNT(*) FROM llm_usage"), 34);
        assert_eq!(
            count(
                &state,
                "SELECT COUNT(*) FROM rs_source WHERE material_id='beta'"
            ),
            2
        );
        assert_eq!(
            count(
                &state,
                "SELECT COUNT(*) FROM rs_page WHERE revision<>'v' AND recognition_text IS NOT NULL"
            ),
            2
        );
        assert_eq!(
            count(
                &state,
                "SELECT COUNT(*) FROM rs_prepare_item WHERE json_extract(result_json,'$.calls[32]')='done'"
            ),
            1
        );
    }

    #[tokio::test]
    async fn four_weak_outlines_choose_two_and_page_48_only() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(reply)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let state = setup(dir.path(), &server.uri());
        let mut req = request();
        req.items[0].pages = vec![48];
        req.items[1].pages.clear();
        req.items[1].outline = true;
        let apply = confirmed(&state, req);
        let result = prepare_apply(&state, apply).await.unwrap();
        assert!(result.items.iter().all(|r| r.status == "done"));
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 5);
        assert_eq!(requests.iter().filter(|r|String::from_utf8_lossy(&r.body).contains("Physical page 48, full page")).count(),1);
        assert_eq!(
            count(
                &state,
                "SELECT COUNT(*) FROM rs_source WHERE material_id IN ('gamma','delta')"
            ),
            2
        );
        assert_eq!(
            count(
                &state,
                "SELECT COUNT(*) FROM rs_page WHERE page_digest<>local_text"
            ),
            1
        );
        assert_eq!(
            count(
                &state,
                "SELECT COUNT(*) FROM rs_page WHERE page=48 AND material_id='alpha' AND recognition_text='recognized'"
            ),
            1
        );
    }

    #[tokio::test]
    async fn tariff_changes_while_images_are_in_flight() {
        reprice_after_first_response(4, 33).await;
    }

    #[tokio::test]
    async fn tariff_changes_after_last_send_before_publication() {
        reprice_after_first_response(2, 1).await;
    }

    async fn reprice_after_first_response(page: i32, calls: u64) {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let state = setup(dir.path(), &server.uri());
        state
            .db_write()
            .unwrap()
            .execute("UPDATE provider SET kind='deepseek'", [])
            .unwrap();
        // Thursday 08:59:59.999 -> 09:00 Beijing. Only the tariff changes.
        let clock = Arc::new(AtomicI64::new(3_599_999));
        let next = clock.clone();
        Mock::given(method("POST"))
            .respond_with(move |req: &Request| {
                next.store(3_600_000, Ordering::SeqCst);
                reply(req)
            })
            .mount(&server)
            .await;
        QUOTE_CLOCK
            .scope(clock, async {
                let target = || just_pages("beta", vec![page]);
                let first = prepare_estimate(&state, target()).unwrap();
                let old = &first.lines[0];
                let apply = ApplyReq {
                    quote_id: first.quote_id,
                    digest: first.digest,
                };
                let receipt = prepare_apply(&state, apply.clone()).await.unwrap();
                assert_eq!(receipt.items[0].code.as_deref(), Some("review_quote_stale"));
                assert_eq!(receipt.items[0].status, "failed");
                assert_eq!(prepare_apply(&state, apply).await.unwrap(), receipt);
                assert_eq!(server.received_requests().await.unwrap().len(), 1);
                assert_eq!(count(&state, "SELECT COUNT(*) FROM llm_usage"), 1);
                assert_eq!(
                    count(
                        &state,
                        "SELECT COUNT(*) FROM rs_page WHERE recognition_text IS NOT NULL"
                    ),
                    0
                );
                let retry = prepare_estimate(&state, target()).unwrap();
                let updated = &retry.lines[0];
                assert_eq!(
                    updated.completion_tokens,
                    old.completion_tokens / calls * (calls - 1)
                );
                assert_eq!(
                    updated.prompt_tokens,
                    old.prompt_tokens / calls * (calls - 1)
                );
                assert_eq!(updated.targets.is_empty(), calls == 1);
                let expected = old.cost_cny.unwrap() * 2.0 * (calls - 1) as f64 / calls as f64;
                assert!((updated.cost_cny.unwrap() - expected).abs() < 1e-8);
                assert_eq!(server.received_requests().await.unwrap().len(), 1);
                let result = prepare_apply(
                    &state,
                    ApplyReq {
                        quote_id: retry.quote_id,
                        digest: retry.digest,
                    },
                )
                .await
                .unwrap();
                assert_eq!(result.items[0].status, "done");
                let sent = server.received_requests().await.unwrap();
                assert_eq!(sent.len(), calls as usize);
                assert!(sent[1..].iter().all(|r| r.body != sent[0].body));
                assert_eq!(
                    count(&state, "SELECT COUNT(*) FROM llm_usage"),
                    calls as i64
                );
                assert_eq!(
                    count(
                        &state,
                        "SELECT COUNT(*) FROM rs_page WHERE recognition_text IS NOT NULL"
                    ),
                    1
                );
            })
            .await;
    }

    #[tokio::test]
    async fn stale_after_send_cannot_publish_or_send_more() {
        for config in [true, false] {
            let server = MockServer::start().await;
            let dir = tempfile::tempdir().unwrap();
            let state = setup(dir.path(), &server.uri());
            let apply = confirmed(&state, just_pages("beta", vec![2, 4]));
            let other = state.clone();
            Mock::given(method("POST"))
                .respond_with(move |req: &Request| {
                    let mut db = other.db_write().unwrap();
                    if config {
                        db.execute("UPDATE provider SET base_url=base_url||'/changed'", [])
                            .unwrap();
                    } else {
                        let tx = db.transaction().unwrap();
                        super::super::review_source::fork_revision(&tx, "beta", "v").unwrap();
                        tx.commit().unwrap();
                    }
                    reply(req)
                })
                .mount(&server)
                .await;
            let result = prepare_apply(&state, apply).await.unwrap();
            assert!(result.items.iter().all(|i| i.status == "skipped"));
            if config {
                // Restoring a previous endpoint must not revive discarded work.
                state
                    .db_write()
                    .unwrap()
                    .execute("UPDATE provider SET base_url=?1", [server.uri()])
                    .unwrap();
            }
            let next = prepare_estimate(&state, retry_pages(&state, "beta", vec![2])).unwrap();
            assert!(next.lines[0].completion_tokens > 0);
            let expected = if config {
                "review_quote_stale"
            } else {
                "review_source_stale"
            };
            assert!(
                result
                    .items
                    .iter()
                    .all(|i| i.code.as_deref() == Some(expected))
            );
            assert_eq!(server.received_requests().await.unwrap().len(), 1);
            assert_eq!(count(&state, "SELECT COUNT(*) FROM llm_usage"), 1);
            assert_eq!(
                count(
                    &state,
                    "SELECT COUNT(*) FROM rs_page WHERE recognition_text IS NOT NULL"
                ),
                0
            );
        }
    }

    #[test]
    fn strict_outline_requires_complete_exact_physical_bounds() {
        for bad in [
            json!([{"title":"out","pageStart":1,"pageEnd":4}]),
            json!([{"title":"gap","pageStart":2,"pageEnd":2},{"title":"gap","pageStart":4,"pageEnd":4}]),
            json!([{"title":"level","level":0,"pageStart":2,"pageEnd":4}]),
            json!([{"title":"blank","pageStart":2}]),
            json!([{"title":" ","pageStart":2,"pageEnd":4}]),
            json!([{"title":"past","pageStart":2,"pageEnd":5}]),
        ] {
            assert!(
                outline::review_parse_outline(&json!({"outline":bad}).to_string(), [2, 4]).is_err()
            );
        }
    }

    #[tokio::test]
    async fn interrupted_recovery_nested_transaction_preserves_finished_results_and_usage() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let state = setup(dir.path(), &server.uri());
        let apply = confirmed(&state, request());
        let pending = confirmed(&state, just_pages("gamma", vec![1]));
        {
            let mut db = state.db_write().unwrap();
            db.execute(
                "UPDATE rs_prepare_quote SET state='running' WHERE quote_id=?1",
                [&apply.quote_id],
            )
            .unwrap();
            db.execute(r#"UPDATE rs_prepare_item SET state='done',result_json='{"calls":["done"]}' WHERE quote_id=?1 AND ord=0"#,[&apply.quote_id]).unwrap();
            db.execute(r#"UPDATE rs_prepare_item SET state='running',result_json='{"calls":["done","running","pending"]}' WHERE quote_id=?1 AND ord=2"#,[&apply.quote_id]).unwrap();
            let tx = db.transaction().unwrap();
            assert_eq!(recover_interrupted(&tx).unwrap(), 1);
            tx.rollback().unwrap();
            db.execute_batch("CREATE TRIGGER fail BEFORE UPDATE OF state ON rs_prepare_quote BEGIN SELECT RAISE(ABORT,'abort');END;").unwrap();
            assert!(recover_interrupted(&db).is_err());
            assert_eq!(
                db.query_row(
                    "SELECT COUNT(*) FROM rs_prepare_item WHERE state='failed'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
                0
            );
            db.execute_batch("DROP TRIGGER fail").unwrap();
            assert_eq!(recover_interrupted(&db).unwrap(), 1);
            assert_eq!(recover_interrupted(&db).unwrap(), 0);
            let calls:String=db.query_row("SELECT json_extract(result_json,'$.calls') FROM rs_prepare_item WHERE quote_id=?1 AND ord=2",[&apply.quote_id],|r|r.get(0)).unwrap();
            assert_eq!(calls, r#"["done","failed","failed"]"#);
            let status: String = db
                .query_row(
                    "SELECT state FROM rs_prepare_quote WHERE quote_id=?1",
                    [pending.quote_id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(status, "quoted");
        }
        let result = prepare_apply(&state, apply.clone()).await.unwrap();
        assert_eq!(result.items[0].status, "done");
        assert!(result.items[1..].iter().all(
            |i| i.status == "failed" && i.code.as_deref() == Some("review_prepare_interrupted")
        ));
        assert_eq!(prepare_apply(&state, apply).await.unwrap(), result);
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn malformed_outline_and_publish_abort_keep_usage_and_do_not_replay() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(|req: &Request| {
                if String::from_utf8_lossy(&req.body).contains("alpha-sentinel") {
                    return ResponseTemplate::new(200).set_body_json(json!({
                        "choices":[{"message":{"content":"{\"outline\":[]}"}}],
                        "usage":{"prompt_tokens":33,"completion_tokens":12}
                    }));
                }
                reply(req)
            })
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let state = setup(dir.path(), &server.uri());
        state.db_write().unwrap().execute_batch("CREATE TRIGGER abort_beta BEFORE INSERT ON rs_source WHEN NEW.material_id='beta' BEGIN SELECT RAISE(ABORT,'publish abort');END;").unwrap();
        let mut req = request();
        req.items[1].pages = vec![2];
        req.items.extend(just_pages("gamma", vec![1]).items);
        let apply = confirmed(&state, req);
        let receipt = prepare_apply(&state, apply.clone()).await.unwrap();
        assert_eq!(
            receipt.items[0].code.as_deref(),
            Some("review_prepare_invalid")
        );
        assert_eq!(
            receipt.items[1].code.as_deref(),
            Some("review_prepare_interrupted")
        );
        assert_eq!(receipt.items[2].status, "done");
        assert_eq!(prepare_apply(&state, apply).await.unwrap(), receipt);
        assert_eq!(count(&state, "SELECT count(*) FROM llm_usage"), 3);
        assert_eq!(
            count(
                &state,
                "SELECT count(*) FROM rs_source WHERE revision<>'v' AND material_id<>'gamma'"
            ),
            0
        );
        assert_eq!(server.received_requests().await.unwrap().len(), 3);
        let quote = prepare_estimate(&state, just_pages("beta", vec![2])).unwrap();
        assert_eq!(
            serde_json::to_value(&quote).unwrap()["lines"],
            json!([{
                "materialId":"beta", "kind":"page", "page":2,
                "promptTokens":0, "completionTokens":0, "costCny":0.0, "targets":[]
            }])
        );
        let retry = ApplyReq {
            quote_id: quote.quote_id,
            digest: quote.digest,
        };
        assert_eq!(server.received_requests().await.unwrap().len(), 3);
        state
            .db_write()
            .unwrap()
            .execute_batch("DROP TRIGGER abort_beta")
            .unwrap();
        assert_eq!(
            prepare_apply(&state, retry).await.unwrap().items[0].status,
            "done"
        );
        assert_eq!(server.received_requests().await.unwrap().len(), 3);
        assert_eq!(count(&state, "SELECT count(*) FROM llm_usage"), 3);
    }

    #[test]
    fn blocked_quote_identifies_only_normalized_file_and_page() {
        let dir = tempfile::tempdir().unwrap();
        let state = setup(dir.path(), "http://127.0.0.1:1");
        for (page, code) in [
            (1, "review_image_unavailable"),
            (3, "review_scope_invalid"),
            (49, "review_scope_invalid"),
        ] {
            let mut req = request();
            req.items.swap(1, 2);
            req.items[2].pages = vec![page];
            let err = prepare_estimate(&state, req).unwrap_err();
            assert_eq!(err.code, code);
            assert_eq!(err.message, format!("prepare:2:{page}"));
        }
        let path: String = state
            .db_read()
            .unwrap()
            .query_row(
                "SELECT rel_path FROM rs_image WHERE image_id='beta-4-32'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        std::fs::write(dir.path().join(path), b"damaged").unwrap();
        let err = prepare_estimate(&state, request()).unwrap_err();
        assert_eq!(err.code, "review_image_unavailable");
        assert_eq!(err.message, "prepare:2:4");
        set_settings(&state.db_write().unwrap(), &AppSettings::default()).unwrap();
        let err = prepare_estimate(&state, request()).unwrap_err();
        assert_eq!(err.code, "review_prepare_unavailable");
        assert_eq!(err.message, "prepare:1:0");
        let err = prepare_estimate(&state, just_pages("alpha", vec![48])).unwrap_err();
        assert_eq!(err.message, "prepare:1:48");
        assert_eq!(count(&state, "SELECT COUNT(*) FROM rs_prepare_quote"), 0);
    }

    fn retry_pages(state: &AppState, id: &str, pages: Vec<i32>) -> PrepareReq {
        let mut req = just_pages(id, pages);
        req.items[0].revision = state
            .db_read()
            .unwrap()
            .query_row(
                "SELECT revision FROM rs_source WHERE material_id=?1 AND is_current=1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        req
    }

    async fn fail_once(server: &MockServer, number: usize) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = AtomicUsize::new(0);
        Mock::given(method("POST"))
            .respond_with(move |req: &Request| {
                if calls.fetch_add(1, Ordering::Relaxed) + 1 == number {
                    ResponseTemplate::new(503)
                } else {
                    reply(req)
                }
            })
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn retry_quotes_only_two_missing_images_after_sibling_publish() {
        let server = MockServer::start().await;
        fail_once(&server, 33).await; // Page 2 and 31 images of page 4 complete first.
        let dir = tempfile::tempdir().unwrap();
        let state = setup(dir.path(), &server.uri());
        state
            .db_write()
            .unwrap()
            .execute("UPDATE provider SET kind='deepseek'", [])
            .unwrap();
        let original = prepare_estimate(&state, just_pages("beta", vec![2, 4])).unwrap();
        let first = prepare_apply(
            &state,
            ApplyReq {
                quote_id: original.quote_id,
                digest: original.digest,
            },
        )
        .await
        .unwrap();
        assert_eq!(first.items[0].status, "done");
        assert_eq!(first.items[1].status, "failed");
        assert_eq!(
            count(
                &state,
                "SELECT COUNT(*) FROM rs_page WHERE material_id='beta' AND page=4 AND recognition_text IS NOT NULL"
            ),
            0
        );
        let req = || retry_pages(&state, "beta", vec![4]);
        let quote = prepare_estimate(&state, req()).unwrap();
        let quoted = &quote.lines[0];
        assert_eq!(
            quoted.completion_tokens * 33,
            original.lines[1].completion_tokens * 2
        );
        assert_eq!(
            quoted.prompt_tokens * 33,
            original.lines[1].prompt_tokens * 2
        );
        assert!(quoted.cost_cny.is_some_and(|price| price > 0.0
            && (price * 33.0 - original.lines[1].cost_cny.unwrap() * 2.0).abs() < 1e-7));
        assert_eq!(quoted.targets.len(), 1);
        assert!(
            !serde_json::to_string(&plans(&state, &quote))
                .unwrap()
                .contains("recognized")
        );
        let repriced = estimate_with_price_version(&state, req(), "revised").unwrap();
        assert_ne!(repriced.digest, quote.digest);
        assert_eq!(
            repriced.lines[0].completion_tokens,
            quoted.completion_tokens
        );
        assert_eq!(server.received_requests().await.unwrap().len(), 33);
        let retry = ApplyReq {
            quote_id: quote.quote_id,
            digest: quote.digest,
        };
        let result = prepare_apply(&state, retry.clone()).await.unwrap();
        assert_eq!(result.items[0].status, "done");
        assert_eq!(prepare_apply(&state, retry).await.unwrap(), result);
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 35);
        assert_eq!(requests[32].body, requests[33].body);
        assert_ne!(requests[33].body, requests[34].body);
        assert_eq!(count(&state, "SELECT COUNT(*) FROM llm_usage"), 34);
        let text:String=state.db_read().unwrap().query_row(
            "SELECT recognition_text FROM rs_page WHERE material_id='beta' AND page=4 AND recognition_text IS NOT NULL",[],|r|r.get(0)).unwrap();
        assert_eq!(text, vec!["recognized"; 33].join("\n\n"));
        let fresh = prepare_estimate(&state, req()).unwrap();
        assert_eq!(
            fresh.lines[0].completion_tokens,
            original.lines[1].completion_tokens
        );
    }

    #[tokio::test]
    async fn retry_only_missing_outline_shard_after_temporary_failure() {
        let server = MockServer::start().await;
        fail_once(&server, 2).await;
        let dir = tempfile::tempdir().unwrap();
        let state = setup(dir.path(), &server.uri());
        let outline = || {
            let mut req = retry_pages(&state, "alpha", vec![]);
            req.items[0].outline = true;
            req
        };
        let first = confirmed(&state, outline());
        assert_eq!(
            prepare_apply(&state, first).await.unwrap().items[0].status,
            "failed"
        );
        assert_eq!(
            count(&state, "SELECT COUNT(*) FROM rs_chapter WHERE origin='ai'"),
            0
        );
        let quote = prepare_estimate(&state, outline()).unwrap();
        let rows = plans(&state, &quote);
        assert_eq!(
            quote.lines[0].completion_tokens,
            rows[0]["calls"][1]["completionTokens"].as_u64().unwrap()
        );
        assert!(!serde_json::to_string(&rows).unwrap().contains("Generated"));
        let result = prepare_apply(
            &state,
            ApplyReq {
                quote_id: quote.quote_id,
                digest: quote.digest,
            },
        )
        .await
        .unwrap();
        assert_eq!(result.items[0].status, "done");
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[1].body, requests[2].body);
        assert_eq!(
            count(
                &state,
                "SELECT COUNT(*) FROM rs_chapter WHERE origin='ai' AND title='Generated'"
            ),
            2
        );
        assert_eq!(
            prepare_estimate(&state, outline()).unwrap().lines[0].completion_tokens,
            quote.lines[0].completion_tokens * 2
        );
    }

    #[tokio::test]
    async fn retry_after_interruption_checks_origin_content_and_integrity_before_sending() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let state = setup(dir.path(), &server.uri());
        let other = state.clone();
        let n = std::sync::atomic::AtomicUsize::new(0);
        Mock::given(method("POST"))
            .respond_with(move |req: &Request| {
                if n.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 2 {
                    assert_eq!(recover_interrupted(&other.db_write().unwrap()).unwrap(), 1);
                    return ResponseTemplate::new(503);
                }
                reply(req)
            })
            .mount(&server)
            .await;
        let page = || just_pages("beta", vec![4]);
        let first = prepare_estimate(&state, page()).unwrap();
        let full = first.lines[0].completion_tokens;
        let apply = ApplyReq {
            quote_id: first.quote_id,
            digest: first.digest,
        };
        assert!(prepare_apply(&state, apply.clone()).await.is_err());
        assert_eq!(
            prepare_apply(&state, apply).await.unwrap().items[0]
                .code
                .as_deref(),
            Some("review_prepare_interrupted")
        );
        assert_eq!(server.received_requests().await.unwrap().len(), 3);
        let quote = prepare_estimate(&state, page()).unwrap();
        assert_eq!(quote.lines[0].completion_tokens * 33, full * 31);
        for sql in [
            "UPDATE provider SET base_url=base_url||'/new'",
            "UPDATE rs_source SET source_sha='different'",
            "UPDATE rs_page SET page_digest='different' WHERE page=4",
            "INSERT INTO course(id,title,is_implicit,created_at,updated_at) VALUES('other','Other',0,0,0);UPDATE material SET course_id='other'",
            "UPDATE rs_prepare_item SET plan_json=json_set(plan_json,'$.calls[0].inputDigest','damaged') WHERE state='failed'",
        ] {
            let generation = state.restore_preflight_generation().unwrap();
            let mut db = state.db_write().unwrap();
            let tx = db.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            let changed = build(
                &tx,
                &state,
                &page(),
                generation,
                now_millis(),
                PRICE_VERSION,
            )
            .unwrap();
            assert_eq!(changed.lines[0].completion_tokens, full, "{sql}");
            tx.rollback().unwrap();
        }
        // An unreadable entry cannot erase a different paid, valid position.
        state.db_write().unwrap().execute("UPDATE rs_prepare_item SET result_json=json_set(result_json,'$.saved[0].text',404) WHERE state='failed'",[]).unwrap();
        let err = prepare_apply(
            &state,
            ApplyReq {
                quote_id: quote.quote_id,
                digest: quote.digest,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "review_quote_stale");
        assert_eq!(server.received_requests().await.unwrap().len(), 3);
        let damaged = prepare_estimate(&state, page()).unwrap();
        assert_eq!(damaged.lines[0].completion_tokens * 33, full * 32);
        state.db_write().unwrap().execute("UPDATE rs_prepare_item SET result_json=json_set(result_json,'$.saved[0].text','corruption') WHERE state='failed'",[]).unwrap();
        let repaired = prepare_estimate(&state, page()).unwrap();
        assert_eq!(repaired.lines[0].completion_tokens * 33, full * 32);
        let done = prepare_apply(
            &state,
            ApplyReq {
                quote_id: repaired.quote_id,
                digest: repaired.digest,
            },
        )
        .await
        .unwrap();
        assert_eq!(done.items[0].status, "done");
        assert_eq!(server.received_requests().await.unwrap().len(), 35);
        assert_eq!(
            count(
                &state,
                "SELECT COUNT(*) FROM rs_page WHERE recognition_text LIKE '%corruption%'"
            ),
            0
        );
    }
}
