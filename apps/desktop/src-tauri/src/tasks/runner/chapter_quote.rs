//! One-use approval for chapter generation. Never accept a page-review quote
//! here or persist a prompt, document body or credential in the quote table.
use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::review_contract::REVIEW_QUOTE_TTL_MS;
use crate::skills::executor::resolve_scope_context_with_options;
use crate::tasks::{CostEstimate, RunSkillRequest};
use rusqlite::{Connection, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

fn stale() -> AppError {
    AppError::new("review_quote_stale", "Confirm a fresh chapter estimate.")
}

fn fingerprint(
    conn: &Connection,
    req: &RunSkillRequest,
    options: &Value,
    estimate: &CostEstimate,
) -> AppResult<String> {
    let settings = crate::settings::get_settings(conn)?;
    let mut models = BTreeMap::new();
    for (role, binding) in &settings.roles {
        let endpoint = conn.query_row(
            "SELECT kind, base_url, updated_at FROM provider WHERE id=?1",
            [&binding.provider_id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)),
        )?;
        models.insert(role.as_str(), (binding, endpoint));
    }
    let scope = resolve_scope_context_with_options(
        conn, &req.scope_kind, &req.scope_id, req.section_ids.as_deref(), true,
    )?;
    let mut sources = Vec::new();
    let mut lookup = conn.prepare("SELECT sha256, updated_at FROM material WHERE id=?1")?;
    for (id, ..) in &scope.materials {
        sources.push(lookup.query_row([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?);
    }
    let binding = (
        "chapter-v1", req, options, estimate, models, settings.output_lang, settings.ui_lang,
        scope.materials, scope.sections, sources,
    );
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(&binding)?)))
}

pub(crate) fn issue(
    conn: &Connection,
    req: &RunSkillRequest,
    options: &Value,
    estimate: &mut CostEstimate,
) -> AppResult<()> {
    let digest = fingerprint(conn, req, options, estimate)?;
    let now = now_millis();
    let id = format!("chapter-{}", uuid::Uuid::now_v7());
    conn.execute("DELETE FROM rs_review_quote WHERE expires_at <= ?1", [now])?;
    conn.execute(
        "INSERT INTO rs_review_quote(id,digest,manifest_json,lines_json,created_at,expires_at)
         VALUES(?1,?2,'{\"kind\":\"chapter\"}','[]',?3,?4)",
        params![id, digest, now, now + REVIEW_QUOTE_TTL_MS],
    )?;
    estimate.chapter_quote_id = Some(id);
    Ok(())
}

pub(super) fn consume(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    req: &RunSkillRequest,
    options: &Value,
    estimate: &CostEstimate,
) -> AppResult<()> {
    let digest = fingerprint(tx, req, options, estimate)?;
    if !id.starts_with("chapter-") || tx.execute(
        "DELETE FROM rs_review_quote
         WHERE id=?1 AND digest=?2 AND expires_at>?3 AND manifest_json='{\"kind\":\"chapter\"}'",
        params![id, digest, now_millis()],
    )? != 1 {
        return Err(stale());
    }
    Ok(())
}
