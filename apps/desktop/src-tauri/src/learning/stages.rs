//! Rebuild stage evidence from the original submissions in one read snapshot.
//! Grading edits change a verdict, never the submission clock.
use super::guide::invalid;
use super::mastery::{collect_scoped_kp_ids, stage_observations};
use super::review_api::{ReviewStagesReq, StageView};
use crate::error::AppResult;
use rusqlite::Connection;
use std::collections::{BTreeMap, HashSet};

struct StageRules {
    pass: f64,
    gap_ms: i64,
}

const V1: StageRules = StageRules {
    pass: 0.8,
    gap_ms: 72 * 60 * 60 * 1000,
};

pub(super) enum Activity {
    Read,
    Help,
    // A pending, deleted or legacy submission consumes the first try only.
    Seen,
    Grade {
        id: String,
        source: &'static str,
        correct: bool,
        score: f64,
        assisted: bool,
    },
}

pub(super) struct Observation {
    pub at: i64,
    pub seq: i64,
    pub question: String,
    pub fingerprint: String,
    pub kind: String,
    pub activity: Activity,
}

fn derive_stage(rows: &[Observation], now: i64, rules: &StageRules) -> StageView {
    let mut view = StageView {
        kp_id: String::new(),
        stage: "unseen".into(),
        source: None,
        attempt_id: None,
        evidence_ids: Vec::new(),
        due_at: None,
        needs_practice: false,
        rule_version: "v1".into(),
        retest_batch_ids: Vec::new(),
    };
    let mut seen = HashSet::new();
    let mut fingerprints = HashSet::new();
    let mut seen_kinds = HashSet::new();
    let mut incomplete_kinds = HashSet::new();
    let mut anchor: Option<(&str, &str)> = None;
    let mut ordered: Vec<_> = rows.iter().filter(|r| r.at <= now).collect();
    ordered.sort_by_key(|r| (r.at, r.seq));
    for row in ordered {
        if !matches!(row.activity, Activity::Seen) && view.stage == "unseen" {
            view.stage = "read".into();
        }
        if matches!(row.activity, Activity::Read) {
            continue;
        }
        // Record both identities even if either one has already been seen.
        let new_question = seen.insert(&row.question);
        // Kind is part of a fingerprint. Without a fingerprint on either side
        // we can only prove novelty across kinds, never by question ID alone.
        let new_kind = seen_kinds.insert(&row.kind);
        let new_variant = if row.fingerprint.starts_with("unknown:") {
            incomplete_kinds.insert(&row.kind);
            new_kind
        } else {
            fingerprints.insert(&row.fingerprint) && !incomplete_kinds.contains(&row.kind)
        };
        let Activity::Grade {
            id,
            source,
            correct,
            score,
            assisted,
        } = &row.activity
        else {
            continue;
        };
        if !correct || (*source != "objective" && *score < rules.pass) {
            view.needs_practice = true;
            continue;
        }
        let independent = new_question && new_variant && !assisted;
        let stage = match anchor {
            None if !independent => "assisted",
            None => {
                anchor = Some((id, &row.kind));
                view.due_at = Some(row.at.saturating_add(rules.gap_ms));
                "independent"
            }
            Some(_) if !independent => continue,
            Some((prior, _)) if view.due_at.is_some_and(|due| row.at >= due) => {
                view.evidence_ids = vec![prior.to_owned()];
                anchor = Some((id, &row.kind));
                view.due_at = Some(row.at.saturating_add(rules.gap_ms));
                "retained"
            }
            Some((prior, kind)) if view.stage == "independent" && row.kind != kind => {
                view.evidence_ids = vec![prior.to_owned()];
                "transfer"
            }
            Some(_) => {
                view.needs_practice = false;
                continue;
            }
        };
        if matches!(stage, "independent" | "assisted") {
            view.evidence_ids.clear();
        }
        view.stage = stage.into();
        view.source = Some((*source).into());
        view.attempt_id = Some(id.clone());
        view.evidence_ids.push(id.clone());
        view.needs_practice = false;
    }
    view
}

fn read(db: &Connection, req: &ReviewStagesReq, now: i64) -> AppResult<Vec<StageView>> {
    let mut allowed: HashSet<_> = collect_scoped_kp_ids(db, Some(&req.course_id), None, None)?
        .into_iter()
        .collect();
    if let Some(mid) = &req.material_id {
        let scoped: HashSet<_> = collect_scoped_kp_ids(db, None, Some(mid), None)?
            .into_iter()
            .collect();
        allowed.retain(|id| scoped.contains(id));
    }
    if let Some(pid) = &req.plan_id {
        if !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM study_plan WHERE id=? AND deleted_at IS NULL)",
            [pid],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(invalid());
        }
        let scoped: HashSet<_> = collect_scoped_kp_ids(db, None, None, Some(pid))?
            .into_iter()
            .collect();
        allowed.retain(|id| scoped.contains(id));
    }
    if req.kp_ids.iter().any(|id| !allowed.contains(id)) {
        return Err(invalid());
    }
    let grouped = stage_observations(db, req, now)?;
    Ok(req
        .kp_ids
        .iter()
        .filter(|id| allowed.remove(*id))
        .map(|id| {
            let mut view = derive_stage(
                grouped.get(id).map(Vec::as_slice).unwrap_or_default(),
                now,
                &V1,
            );
            view.kp_id = id.clone();
            view
        })
        .collect())
}

pub(super) fn list(db: &Connection, req: &ReviewStagesReq, now: i64) -> AppResult<Vec<StageView>> {
    if req.kp_ids.is_empty() {
        return Ok(Vec::new());
    }
    if !db.is_autocommit() {
        return read(db, req, now);
    }
    let tx = db.unchecked_transaction()?;
    let result = read(&tx, req, now)?;
    tx.commit()?;
    Ok(result)
}

// Personal history gets a closed list of (point, question, from) grants.
// Do not call catalog() or profile::evidence_query here. Both can load
// unrelated data. A missing variant fingerprint cannot prove a new variant.
pub(super) fn for_history(
    db: &Connection,
    course: &str,
    scope: &BTreeMap<String, BTreeMap<String, i64>>,
    now: i64,
) -> AppResult<BTreeMap<String, (i64, f64, String)>> {
    #[derive(Default)]
    struct History {
        observations: Vec<Observation>,
        changed_at: i64,
        recent: Option<((i64, i64), f64)>,
    }

    let mut grouped: BTreeMap<String, History> = BTreeMap::new();
    if scope.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut stmt = db.prepare(
        "WITH allowed AS MATERIALIZED (
           SELECT p.key AS kp_id, g.key AS question_id, g.value AS earliest, q.kind,
                  coalesce((SELECT nullif(min(fingerprint),'') FROM rs_guide_card
                            WHERE question_id=g.key HAVING min(fingerprint)=max(fingerprint)),
                           'unknown:' || q.kind) AS fingerprint
           FROM json_each(?1) p JOIN json_each(p.value) g
           JOIN course c ON c.id=?2 AND c.deleted_at IS NULL AND c.is_implicit<>2
           JOIN knowledge_point k ON k.id=p.key AND k.course_id=c.id AND k.deleted_at IS NULL
           JOIN question q ON q.id=g.key AND q.course_id=c.id AND q.deleted_at IS NULL
           JOIN question_kp l ON l.kp_id=k.id AND l.question_id=q.id
           WHERE (k.material_id IS NULL OR EXISTS (SELECT 1 FROM material
               WHERE id=k.material_id AND course_id=c.id AND deleted_at IS NULL))
             AND (q.material_id IS NULL OR EXISTS (SELECT 1 FROM material
               WHERE id=q.material_id AND course_id=c.id AND deleted_at IS NULL))
             AND NOT EXISTS (SELECT 1 FROM rs_retest WHERE question_id=q.id AND status='reserved')
         )
         SELECT q.kp_id, q.question_id, q.fingerprint, e.created_at, e.seq, e.kind,
                -- NULL represents legacy point-level help. An empty binding is invalid.
                s.assisted OR EXISTS (
                    SELECT 1 FROM learning_evidence t WHERE t.kp_id=q.kp_id
                      AND (t.review_question_id IS NULL OR
                           (t.review_question_id<>'' AND t.review_question_id=q.question_id))
                      AND t.created_at BETWEEN q.earliest AND e.created_at AND t.hints_used>0),
                a.id, a.grading_mode, a.is_correct, a.score, a.max_score, q.kind, a.updated_at
         FROM allowed q JOIN rs_card_session s ON s.question_id=q.question_id
         JOIN rs_card_event e ON e.session_id=s.id AND e.kind IN ('read','hint','reveal','submit')
             AND e.created_at BETWEEN q.earliest AND ?3
         LEFT JOIN attempt a ON e.kind='submit' AND a.id=s.attempt_id AND a.question_id=q.question_id
             AND a.deleted_at IS NULL AND a.created_at=s.submitted_at AND e.created_at=s.submitted_at
             AND a.updated_at BETWEEN a.created_at AND ?3 AND s.status='graded'
             AND EXISTS (SELECT 1 FROM rs_card_event g
                 WHERE g.session_id=s.id AND g.kind='grade' AND g.seq>e.seq)
         UNION ALL
         -- A legacy attempt consumes the first try but supplies no score.
         SELECT q.kp_id, q.question_id, q.fingerprint, min(a.created_at), 0, 'legacy', 0,
                NULL, NULL, NULL, NULL, NULL, q.kind, NULL
         FROM allowed q JOIN attempt a ON a.question_id=q.question_id
         WHERE a.created_at BETWEEN q.earliest AND ?3
           AND NOT EXISTS (SELECT 1 FROM rs_card_session s JOIN rs_card_event e
               ON e.session_id=s.id AND e.kind='submit'
               WHERE s.attempt_id=a.id AND s.question_id=q.question_id)
         GROUP BY q.kp_id, q.question_id",
    )?;
    let mut rows = stmt.query(rusqlite::params![
        serde_json::to_string(scope)?,
        course,
        now
    ])?;
    while let Some(row) = rows.next()? {
        let history = grouped.entry(row.get(0)?).or_default();
        let kind: String = row.get(12)?;
        let activity = super::mastery::stage_activity(row, &kind)?;
        let at = row.get(3)?;
        let seq = row.get(4)?;
        if let Activity::Grade { score, .. } = &activity {
            history.changed_at = history.changed_at.max(row.get(13)?);
            if history.recent.is_none_or(|(prior, _)| (at, seq) > prior) {
                history.recent = Some(((at, seq), *score));
            }
        }
        history.observations.push(Observation {
            at,
            seq,
            question: row.get(1)?,
            fingerprint: row.get(2)?,
            kind,
            activity,
        });
    }
    Ok(grouped
        .into_iter()
        .filter_map(|(kp, history)| {
            let (_, score) = history.recent?;
            let stage = derive_stage(&history.observations, now, &V1).stage;
            Some((kp, (history.changed_at, score, stage)))
        })
        .collect())
}

#[cfg(test)]
mod tests;
