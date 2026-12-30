//! Cache only validated, page-local evidence. Revision-specific anchors always
//! come from the current selection. A run reads its own frozen hits on replay.
use super::{
    quote::{Page, Plan, Slice, fingerprint},
    run::stale,
};
use crate::{
    db::now_millis,
    error::AppResult,
    review_contract::SourceUnit,
    skills::executor::review::{Evidence, ExpectedSlice, check_analysis},
};
use rusqlite::{Connection, OptionalExtension, Statement, Transaction, params};
use serde::Deserialize;
use serde_json::json;

pub(super) type Hits = Vec<Vec<Evidence>>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    digest: String,
    slices: Vec<Evidence>,
}

pub(super) fn key(
    material_id: &str,
    page: i32,
    page_digest: &str,
    engine_digest: &str,
) -> AppResult<String> {
    // Earlier multi-page prompts could attribute another page's text to
    // a valid local quote. Never reuse them when narrowing a selection.
    fingerprint(&("facts-v4", material_id, page, page_digest, engine_digest))
}

fn digest(key: &str, text: &str, slices: &[Evidence]) -> AppResult<String> {
    fingerprint(&(key, text, slices))
}

const LOOKUP: &str = "SELECT facts_json FROM rs_review_analysis
    WHERE cache_key=?1 AND material_id=?2 AND page=?3 AND page_digest=?4 AND engine_digest=?5";

fn load(
    lookup: &mut Statement<'_>,
    key: &str,
    page: &SourceUnit,
    engine: &str,
) -> AppResult<Option<Entry>> {
    let entry = lookup
        .query_row(
            params![key, page.material_id, page.page, page.page_digest, engine],
            |row| {
                Ok(row
                    .get_ref(0)?
                    .as_str()
                    .ok()
                    .and_then(|s| serde_json::from_str::<Entry>(s).ok()))
            },
        )
        .optional()?
        .flatten();
    if let Some(entry) = entry
        && entry.digest == digest(key, &page.text, &entry.slices)?
    {
        return Ok(Some(entry));
    }
    Ok(None)
}

// Use the same exact slice coverage and extract checks as for a fresh response.
// Slice identifiers themselves are positional, and cannot cross runs.
fn verify(slices: &[Evidence], expected: &[ExpectedSlice<'_>]) -> bool {
    if slices.is_empty() || slices.len() != expected.len() {
        return false;
    }
    let units = slices
        .iter()
        .zip(expected)
        .map(|(s, slice)| {
            json!({
                "sliceId": slice.id,
                "facts": s.facts,
                "nonContentReason": s.non_content_reason
            })
        })
        .collect::<Vec<_>>();
    check_analysis(json!({"units":units}), expected).is_ok()
}

pub(super) fn lookup(
    db: &Connection,
    units: &[SourceUnit],
    pages: &[Page],
    slices: &[Slice],
    engine: &str,
    force: bool,
    frozen: Option<Hits>,
) -> AppResult<(Hits, Vec<String>)> {
    let mut expected = vec![Vec::new(); units.len()];
    for slice in slices {
        expected[slice.unit].push(slice.expected(units));
    }
    let mut lookup = if force || frozen.is_some() {
        None
    } else {
        Some(db.prepare(LOOKUP)?)
    };
    let mut hits = frozen.unwrap_or_else(|| (0..units.len()).map(|_| Vec::new()).collect());
    if hits.len() != units.len() {
        return Err(stale());
    }
    let mut reused = Vec::new();
    for (i, (u, page)) in units.iter().zip(pages).enumerate() {
        if force || expected[i].is_empty() {
            if !hits[i].is_empty() {
                return Err(stale());
            }
            continue;
        }
        let Some(lookup) = &mut lookup else {
            if !hits[i].is_empty() {
                if !verify(&hits[i], &expected[i]) {
                    return Err(stale());
                }
                reused.push(digest(&page.key, &u.text, &hits[i])?);
            }
            continue;
        };
        if let Some(entry) = load(lookup, &page.key, u, engine)?
            && verify(&entry.slices, &expected[i])
        {
            reused.push(entry.digest);
            hits[i] = entry.slices;
        }
    }
    Ok((hits, reused))
}

pub(super) fn save(
    tx: &Transaction<'_>,
    plan: &Plan,
    i: usize,
    evidence: &[Evidence],
) -> AppResult<()> {
    let page = &plan.pages[i];
    let key = &plan.manifest.pages[i].key;
    // A cold run can finish after another run published a refreshed page.
    // Check inside this checkpoint transaction and only fill missing or
    // damaged entries. A forced refresh replaces them at publication.
    if !plan.manifest.draft.force_reanalysis
        && let Some(entry) = load(
            &mut tx.prepare(LOOKUP)?,
            key,
            page,
            &plan.manifest.engine_digest,
        )?
    {
        let expected = plan
            .manifest
            .analysis
            .iter()
            .flat_map(|batch| &batch.slices)
            .filter(|slice| slice.unit == i)
            .map(|slice| slice.expected(&plan.pages))
            .collect::<Vec<_>>();
        if verify(&entry.slices, &expected) {
            return Ok(());
        }
    }
    let payload = json!({"digest":digest(key,&page.text,evidence)?,"slices":evidence});
    tx.execute("INSERT INTO rs_review_analysis(cache_key,material_id,page,page_digest,engine_digest,facts_json,updated_at)
        VALUES(?1,?2,?3,?4,?5,?6,?7)
        ON CONFLICT(cache_key) DO UPDATE SET material_id=excluded.material_id,page=excluded.page,
            page_digest=excluded.page_digest,engine_digest=excluded.engine_digest,
            facts_json=excluded.facts_json,updated_at=excluded.updated_at",
        params![key,page.material_id,page.page,page.page_digest,plan.manifest.engine_digest,payload.to_string(),now_millis()])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b7_isolate_legacy_mixed_cache() {
        for version in ["facts-v2", "facts-v3"] {
            let old = fingerprint(&(version, "a", 48, "v", "engine")).unwrap();
            assert_ne!(key("a", 48, "v", "engine").unwrap(), old);
        }
    }

    #[test]
    fn b7_cache_identity() {
        let k = key("a", 48, "v", "engine").unwrap();
        assert_ne!(k, key("a", 48, "changed", "engine").unwrap());
        assert_ne!(k, key("b", 48, "v", "engine").unwrap());
        assert_ne!(k, key("a", 47, "v", "engine").unwrap());
        assert_ne!(k, key("a", 48, "v", "new-engine").unwrap());
    }
}
