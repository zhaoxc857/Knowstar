//! Hypotheses for a short diagnostic check. No inferred weakness is fed back
//! into another topic's evidence or used to change the existing mastery cap.
use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, params_from_iter};
use serde::{Deserialize, Serialize};

use super::{Guidance, KpMasteryMetric, SQLITE_IN_BATCH_SIZE, compute_raw_kp_mastery_for_ids};
use crate::error::AppResult;

#[cfg(test)]
mod tests;

const FANOUT: usize = 6;
const MAX_CAUSES: usize = 2;
type Links = HashMap<String, Vec<String>>;
type Metrics = HashMap<String, KpMasteryMetric>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RootCause {
    pub kp_id: String,
    pub title: String,
    pub depth: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    evidence: Evidence,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Evidence {
    RecentMisses { missed: u8, sampled: u8 },
    Unresolved { count: usize },
    HintDependence,
    DelayedRecall,
}

// A single recent error can motivate a check of the learner's foundations.
// The prerequisite itself needs corroboration. No score, deadline or number
// of retries on the same question is by itself evidence of a gap.
fn is_target(m: &KpMasteryMetric) -> bool {
    !m.untested()
        && !m.profile.prerequisite_recovered
        && (matches!(m.guidance, Guidance::Contrast { .. } | Guidance::Retry)
            || m.profile.distinct_open_items > 0
            || m.profile.frequent_hints()
            || m.profile.recall_risk())
}

fn evidence(m: &KpMasteryMetric) -> Option<Evidence> {
    if m.untested() || m.profile.prerequisite_recovered {
        None
    } else if let Guidance::Contrast { missed, sampled } = m.guidance {
        Some(Evidence::RecentMisses { missed, sampled })
    } else if m.profile.distinct_open_items >= 2 {
        Some(Evidence::Unresolved {
            count: m.profile.distinct_open_items,
        })
    } else if m.profile.frequent_hints() {
        Some(Evidence::HintDependence)
    } else if m.profile.recall_risk() {
        Some(Evidence::DelayedRecall)
    } else {
        None
    }
}

fn short_title(title: &str) -> String {
    title
        .trim()
        .chars()
        .take(48)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

pub(crate) fn root_cause_summary(causes: &[RootCause], zh: bool) -> String {
    if causes.is_empty() {
        return String::new();
    }
    let details = causes
        .iter()
        .take(MAX_CAUSES)
        .map(|cause| cause.describe(zh))
        .collect::<Vec<_>>()
        .join(if zh { "、" } else { ", " });
    if zh {
        format!("可能相关的先修知识有{details}。先用一道短题核对，再判断是否影响当前步骤。")
    } else {
        format!(
            "Possible prerequisite gaps include {details}. Check one with a short question before attributing the current difficulty."
        )
    }
}

impl RootCause {
    fn describe(&self, zh: bool) -> String {
        let title = short_title(&self.title);
        let topic = match self.via.as_deref().map(short_title) {
            Some(via) if zh => format!("「{via}」的先修知识「{title}」"),
            Some(via) => format!("{title} (via {via})"),
            None if zh => format!("「{title}」"),
            None => title,
        };
        let observation = match (&self.evidence, zh) {
            (Evidence::RecentMisses { missed, sampled }, true) => {
                format!("近14天最后{sampled}道不同题中，{missed}道仍未答对")
            }
            (Evidence::RecentMisses { missed, sampled }, false) => {
                format!("{missed} of the last {sampled} distinct items in 14 days still incorrect")
            }
            (Evidence::Unresolved { count }, true) => format!("{count}道不同错题尚未解决"),
            (Evidence::Unresolved { count }, false) => format!("{count} distinct unresolved items"),
            (Evidence::HintDependence, true) => "多次借助提示完成练习".into(),
            (Evidence::HintDependence, false) => "frequent use of hints".into(),
            (Evidence::DelayedRecall, true) => "间隔复习时多次未能回忆".into(),
            (Evidence::DelayedRecall, false) => "repeated lapses on spaced reviews".into(),
        };
        if zh {
            format!("{topic}（{observation}）")
        } else {
            format!("{topic} ({observation})")
        }
    }
}

impl KpMasteryMetric {
    pub(crate) fn root_cause_summary(&self, zh: bool) -> String {
        root_cause_summary(&self.root_causes, zh)
    }
}

/// The direct mastery gate needs all active edges. Only the additional
/// diagnostic hop is subject to a per-topic row limit.
pub(super) fn links(conn: &Connection, ids: &[String], bounded: bool) -> AppResult<Links> {
    let mut links = Links::new();
    for batch in ids.chunks(SQLITE_IN_BATCH_SIZE) {
        let placeholders = vec!["?"; batch.len()].join(",");
        let from = format!(
            "FROM knowledge_point_prereq edge
             JOIN knowledge_point topic ON topic.id = edge.kp_id
             JOIN knowledge_point p ON p.id = edge.prereq_kp_id AND p.course_id = topic.course_id
             LEFT JOIN material pm ON pm.id = p.material_id
             WHERE edge.kp_id IN ({placeholders}) AND edge.strength > 0
               AND p.id != topic.id AND p.deleted_at IS NULL
               AND (p.material_id IS NULL OR (pm.course_id = p.course_id AND pm.deleted_at IS NULL))"
        );
        let order = "edge.strength DESC, edge.prereq_kp_id";
        let sql = if bounded {
            format!("SELECT kp_id, prereq_kp_id FROM (
                        SELECT edge.kp_id, edge.prereq_kp_id,
                               row_number() OVER(PARTITION BY edge.kp_id ORDER BY {order}) AS position
                        {from}
                     ) WHERE position <= {FANOUT} ORDER BY kp_id, position")
        } else {
            format!("SELECT edge.kp_id, edge.prereq_kp_id {from} ORDER BY edge.kp_id, {order}")
        };
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query(params_from_iter(batch))?;
        while let Some(row) = rows.next()? {
            links.entry(row.get(0)?).or_default().push(row.get(1)?);
        }
    }
    Ok(links)
}

fn parents<'a>(links: &'a Links, id: &str) -> impl Iterator<Item = &'a String> {
    links.get(id).into_iter().flatten().take(FANOUT)
}

/// Reuse direct prerequisites and profiles already fetched for mastery. A
/// whole-course query needs no extra reads. For partial scopes, fetch at most
/// one additional batch of edges and one batch of previously unseen profiles.
pub(super) fn attach(
    conn: &Connection,
    metrics: &mut Metrics,
    links_by_id: &mut Links,
    external: &mut Metrics,
    now_ms: i64,
) -> AppResult<()> {
    let mut targets: Vec<_> = metrics
        .values()
        .filter(|m| is_target(m) && links_by_id.contains_key(&m.kp_id))
        .map(|m| m.kp_id.clone())
        .collect();
    if targets.is_empty() {
        return Ok(());
    }
    targets.sort_unstable();
    let mut seen = HashSet::new();
    let missing: Vec<_> = targets
        .iter()
        .flat_map(|id| parents(links_by_id, id))
        .filter(|id| external.contains_key(*id) && seen.insert((*id).clone()))
        .take(SQLITE_IN_BATCH_SIZE)
        .cloned()
        .collect();
    if !missing.is_empty() {
        let extra = links(conn, &missing, true)?;
        seen.clear();
        let needed: Vec<_> = missing
            .iter()
            .flat_map(|id| parents(&extra, id))
            .filter(|id| {
                !metrics.contains_key(*id)
                    && !external.contains_key(*id)
                    && seen.insert((*id).clone())
            })
            .take(SQLITE_IN_BATCH_SIZE)
            .cloned()
            .collect();
        external.extend(compute_raw_kp_mastery_for_ids(conn, &needed, now_ms, None)?);
        links_by_id.extend(extra);
    }

    // Breadth first keeps the closest path through a diamond. Strength and
    // stable IDs break ties. Mark the target visited to suppress cyclic paths.
    for target in targets {
        let causes = trace(&target, links_by_id, metrics, external);
        if let Some(metric) = metrics.get_mut(&target) {
            metric.root_causes = causes;
        }
    }
    Ok(())
}

fn trace(
    target: &str,
    links_by_id: &Links,
    metrics: &Metrics,
    external: &Metrics,
) -> Vec<RootCause> {
    let get = |id: &String| metrics.get(id).or_else(|| external.get(id));
    let mut visited = HashSet::from([target]);
    let first = parents(links_by_id, target).map(|id| (id, None));
    let second = parents(links_by_id, target)
        .filter_map(get)
        .flat_map(|via| parents(links_by_id, &via.kp_id).map(move |id| (id, Some(via))));
    first
        .chain(second)
        .filter_map(|(id, via)| {
            if !visited.insert(id.as_str()) {
                return None;
            }
            let m = get(id)?;
            let evidence = evidence(m)?;
            Some(RootCause {
                kp_id: id.clone(),
                title: short_title(&m.title),
                depth: if via.is_some() { 2 } else { 1 },
                via: via.map(|m| short_title(&m.title)),
                evidence,
            })
        })
        .take(MAX_CAUSES)
        .collect()
}
