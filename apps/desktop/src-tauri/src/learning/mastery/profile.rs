//! Rebuild the profile from durable study records. No cached conclusions to
//! invalidate on appeal, deletion, reclassification or workspace restore.
mod strategy;

use rusqlite::{Connection, params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

use super::{AttemptAccumulator, LearningEvidenceSource, SQLITE_IN_BATCH_SIZE};
use crate::error::AppResult;
use crate::learning::adaptive::{PracticeRecommendation, recommend};

const DAY: i64 = 86_400_000;
const OBSERVATION: i64 = 90 * DAY;
const RECOVERY_WINDOW: i64 = 14 * DAY;

/// Limit the graph response to the evidence shown in practice. All inputs are
/// already scoped and aggregated by the same batched reads as the graph.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PracticeInsight {
    priority: u8,
    guidance: super::Guidance,
    distinct_questions: usize,
    first_try_correct: usize,
    latest_correct: usize,
    recommendation: Option<PracticeRecommendation>,
    strategy: Option<strategy::FollowUp>,
}

impl From<&super::KpMasteryMetric> for PracticeInsight {
    fn from(metric: &super::KpMasteryMetric) -> Self {
        let profile = &metric.profile;
        Self {
            priority: metric.study_priority(),
            guidance: metric.guidance,
            distinct_questions: profile.distinct_questions + profile.coached.questions,
            first_try_correct: profile.first_try_correct + profile.coached.first_correct,
            latest_correct: profile.latest_correct + profile.coached.latest_correct,
            recommendation: recommend(std::slice::from_ref(metric)),
            strategy: profile.strategy.as_ref().map(Into::into),
        }
    }
}

// Preserve descriptive counts for the chart even when coaching disqualifies
// a result from the evidence used to recommend a harder exercise.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Coached {
    questions: usize,
    first_correct: usize,
    latest_correct: usize,
}

impl Coached {
    fn is_empty(&self) -> bool {
        self.questions == 0 && self.latest_correct == 0
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LearningProfile {
    #[serde(default, skip_serializing_if = "Coached::is_empty")]
    coached: Coached,
    pub distinct_questions: usize,
    pub distinct_open_items: usize,
    pub first_try_correct: usize,
    pub latest_correct: usize,
    pub non_basic_correct: usize,
    corrected_on_retry: usize,
    pub last_practice_days: Option<i64>,
    guided_sessions: usize,
    with_hints: usize,
    independent_recovery: bool,
    // The prerequisite check is made before serializing the metric. The
    // downstream prompt receives only the remaining hypotheses.
    #[serde(skip)]
    pub(super) prerequisite_recovered: bool,
    #[serde(skip)]
    ignored_hints: usize,
    delayed_reviews: usize,
    delayed_lapses: usize,
    week_reviews: usize,
    week_lapses: usize,
    recurring_error: Option<(String, usize)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    strategy: Option<strategy::Observation>,
}

#[derive(Default)]
pub(super) struct ProfileBuilder {
    profile: LearningProfile,
    items: HashMap<i64, Item>,
    open_items: HashSet<(bool, i64)>,
    errors: HashMap<&'static str, HashSet<i64>>,
    last_hint: Option<i64>,
    last_setback: Option<i64>,
    recent_start: i64,
    independent: [Option<i64>; 2],
    timeline: Option<strategy::Timeline>,
}

type Key = (i64, i64);
pub(super) struct EvidenceContext {
    pub(super) valid: bool,
    pub(super) question: Option<i64>,
    pub(super) session: Option<i64>,
}

struct Item {
    first: (Key, bool),
    latest: (Key, bool),
    non_basic: bool,
    coached: bool,
    latest_coached: bool,
}

impl ProfileBuilder {
    fn practice(&mut self, now: i64, at: i64) {
        let age = now.saturating_sub(at) / DAY;
        let entry = self.profile.last_practice_days.get_or_insert(age);
        *entry = age.min(*entry);
    }

    pub(super) fn attempt(
        &mut self,
        now: i64,
        key: Key,
        question: i64,
        correct: bool,
        non_basic: bool,
    ) {
        if key.0 > now {
            return;
        }
        self.practice(now, key.0);
        self.recent_start = now.saturating_sub(RECOVERY_WINDOW);
        // Keep intervening failures even when a later retry was correct.
        if !correct {
            self.last_setback = self.last_setback.max(Some(key.0));
        }
        let result = (key, correct);
        let item = self.items.entry(question).or_insert(Item {
            first: result,
            latest: result,
            non_basic,
            coached: false,
            latest_coached: false,
        });
        if key < item.first.0 {
            item.first = result;
            item.coached = false;
        }
        if key > item.latest.0 {
            item.latest = result;
            item.latest_coached = false;
        }
    }

    pub(super) fn assisted(&mut self, key: Key, question: i64) {
        if let Some(item) = self.items.get_mut(&question) {
            if item.first.0 == key {
                item.coached = true;
            }
            if item.latest.0 == key {
                item.latest_coached = true;
            }
        }
    }

    fn independent_success(&mut self, at: i64) {
        if Some(at) > self.independent[0] {
            self.independent[1] = self.independent[0];
            self.independent[0] = Some(at);
        } else if Some(at) > self.independent[1] {
            self.independent[1] = Some(at);
        }
    }

    pub(super) fn exercise(
        &mut self,
        now: i64,
        source: LearningEvidenceSource,
        at: i64,
        hints: i64,
        score: f64,
    ) {
        if at > now || source == LearningEvidenceSource::Review {
            return;
        }
        self.practice(now, at);
        // No hint opportunity is recorded for ordinary submissions or reviews.
        if now.saturating_sub(at) > OBSERVATION || source != LearningEvidenceSource::Scaffolding {
            return;
        }
        self.profile.guided_sessions += 1;
        if hints > 0 {
            self.profile.with_hints += 1;
            self.last_hint = self.last_hint.max(Some(at));
        } else if score >= 0.6 {
            self.independent_success(at);
        }
    }

    pub(super) fn observe_context(
        &mut self,
        now: i64,
        source: LearningEvidenceSource,
        key: Key,
        hints: i64,
        context: EvidenceContext,
    ) {
        let at = key.0;
        if at > now {
            return;
        }
        if !context.valid {
            if hints > 0
                && source == LearningEvidenceSource::Scaffolding
                && now.saturating_sub(at) <= OBSERVATION
            {
                self.profile.ignored_hints += 1;
            }
            return;
        }
        if hints > 0 {
            self.last_setback = self.last_setback.max(Some(at));
            // A hint may predate the bounded timeline. Later coaching must not
            // retroactively invalidate a first answer that had already arrived.
            if let Some(item) = context.question.and_then(|q| self.items.get_mut(&q)) {
                item.coached |= at <= item.first.0.0;
                item.latest_coached |= at <= item.latest.0.0;
            }
        }
        if let Some(timeline) = &mut self.timeline
            && now.saturating_sub(at) <= OBSERVATION
        {
            timeline.tutor(key, source, hints, context);
        }
    }

    pub(super) fn mistake(
        &mut self,
        question: Option<i64>,
        row: i64,
        category: Option<&str>,
        updated_at: i64,
    ) {
        self.last_setback = self.last_setback.max(Some(updated_at));
        self.open_items
            .insert((question.is_some(), question.unwrap_or(row)));
        if let (Some(question), Some(kind)) = (
            question,
            category.and_then(crate::learning::mistakes::normalize_error_type),
        ) {
            self.errors.entry(kind).or_default().insert(question);
        }
    }

    pub(super) fn finish(mut self) -> LearningProfile {
        if let Some(timeline) = self.timeline.take() {
            self.profile.strategy = timeline.estimate(&self.items);
        }
        let mut fresh_correct = 0;
        for (_, item) in std::mem::take(&mut self.items) {
            // Require two distinct first tries, strictly after all adverse
            // events. Tied timestamps across tables do not establish order.
            let first_at = item.first.0.0;
            if item.first.1
                && !item.coached
                && first_at >= self.recent_start
                && self.last_setback.is_some_and(|at| first_at > at)
            {
                fresh_correct += 1;
            }
            if item.latest.1 && (item.coached || item.latest_coached) {
                self.profile.coached.latest_correct += 1;
            }
            if item.coached {
                self.profile.coached.questions += 1;
                self.profile.coached.first_correct += usize::from(item.first.1);
                continue;
            }
            self.profile.distinct_questions += 1;
            self.profile.first_try_correct += usize::from(item.first.1);
            if item.latest.1 && !item.latest_coached {
                self.profile.latest_correct += 1;
                self.profile.non_basic_correct += usize::from(item.non_basic);
                self.profile.corrected_on_retry += usize::from(!item.first.1);
                self.independent_success(item.latest.0.0);
            }
        }
        self.profile.prerequisite_recovered = fresh_correct >= 2;
        self.profile.independent_recovery =
            self.last_hint.is_some() && self.independent[1] > self.last_hint;
        self.profile.distinct_open_items = self.open_items.len();
        self.profile.recurring_error = self
            .errors
            .into_iter()
            .filter(|(_, ids)| ids.len() >= 2)
            .map(|(kind, ids)| (kind.to_string(), ids.len()))
            .max_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        self.profile
    }
}

// Every evidence row still enters the original mastery calculation exactly
// once. Both prerequisite recovery and strategy attribution use the same
// context checks. An event's explicit binding precedes mutable session state.
pub(super) fn evidence_query(placeholders: &str, now: i64) -> String {
    let start = now.saturating_sub(OBSERVATION);
    format!(
        "WITH events AS (
             SELECT le.kp_id, le.source_kind, le.score, le.difficulty_weight, le.hints_used,
                    le.created_at, le.rowid AS seq, k.course_id,
                    CASE WHEN le.hints_used>0 OR (le.created_at BETWEEN {start} AND {now}
                              AND le.source_kind IN ('scaffolding','teachback','transfer'))
                         THEN CASE WHEN json_valid(le.metadata_json) THEN le.metadata_json END END AS meta
             FROM learning_evidence le JOIN knowledge_point k ON k.id=le.kp_id
             WHERE le.kp_id IN ({placeholders})
         ), context AS (
             SELECT e.*, s.rowid AS session_seq, COALESCE(json_extract(e.meta,'$.questionId'),
                       CASE WHEN json_valid(s.state_json) THEN json_extract(s.state_json,'$.questionId') END,
                       ms.question_id) AS qid,
                    json_extract(e.meta,'$.sessionId') IS NULL OR (
                       s.id IS NOT NULL AND (s.kp_id IS NULL OR s.kp_id=e.kp_id)
                       AND (json_extract(e.meta,'$.questionId') IS NOT NULL OR
                           CASE WHEN json_valid(s.state_json) THEN json_type(s.state_json)='object' ELSE 0 END)
                       AND (s.material_id IS NULL OR EXISTS (
                           SELECT 1 FROM material WHERE id=s.material_id AND course_id=e.course_id AND deleted_at IS NULL))
                       AND (s.scope_type='global' OR (s.scope_type='course' AND s.scope_id=e.course_id)
                          OR (s.scope_type='kp' AND s.scope_id=e.kp_id)
                          OR (s.scope_type='material' AND s.material_id=s.scope_id)
                          OR (s.scope_type='mistake' AND ms.id=s.scope_id
                              AND (ms.kp_id=e.kp_id OR ms.question_id IS NOT NULL))
                          OR (s.scope_type='plan' AND EXISTS (
                              SELECT 1 FROM study_plan WHERE id=s.scope_id AND course_id=e.course_id AND deleted_at IS NULL))
                          OR (s.scope_type='artifact' AND EXISTS (
                              SELECT 1 FROM artifact WHERE id=s.scope_id AND course_id=e.course_id AND deleted_at IS NULL)))
                    ) AS scoped
             FROM events e
             LEFT JOIN tutor_session s ON s.id=json_extract(e.meta,'$.sessionId')
             LEFT JOIN mistake ms ON ms.id=s.mistake_id AND ms.course_id=e.course_id
                    AND (ms.kp_id IS NULL OR ms.kp_id=e.kp_id) AND ms.deleted_at IS NULL
         )
         SELECT e.kp_id,e.source_kind,e.score,e.difficulty_weight,e.hints_used,e.created_at,e.seq,
                coalesce(json_type(e.meta)='object' AND e.scoped
                         AND (e.qid IS NULL OR q.id IS NOT NULL),0), q.rowid, e.session_seq
         FROM context e
         LEFT JOIN question q ON q.id=e.qid AND q.course_id=e.course_id AND q.deleted_at IS NULL
           AND (q.material_id IS NULL OR EXISTS (
               SELECT 1 FROM material WHERE id=q.material_id AND course_id=q.course_id AND deleted_at IS NULL))
           AND EXISTS (SELECT 1 FROM question_kp WHERE kp_id=e.kp_id AND question_id=q.id)"
    )
}

// Separate aggregation avoids multiplying attempts by cards or inflating
// review counts when a knowledge point has several source passages.
pub(super) fn add_retention(
    conn: &Connection,
    ids: &[String],
    now: i64,
    stats: &mut HashMap<String, AttemptAccumulator>,
) -> AppResult<()> {
    for batch in ids.chunks(SQLITE_IN_BATCH_SIZE) {
        let placeholders = vec!["?"; batch.len()].join(",");
        let sql = format!(
            "SELECT COALESCE(rc.kp_id, fc.kp_id) AS topic,
                    count(*), sum(l.rating=1),
                    sum(l.elapsed_days>=7), sum(l.elapsed_days>=7 AND l.rating=1),
                    max(CASE WHEN l.rating=1 THEN l.reviewed_at END)
             FROM review_card rc
             JOIN course c ON c.id=rc.course_id AND c.deleted_at IS NULL AND c.is_implicit <> 2
             JOIN review_log l ON l.card_id=rc.id
             LEFT JOIN flashcard fc ON fc.id=rc.flashcard_id
             LEFT JOIN knowledge_point kp ON kp.id=fc.kp_id
             LEFT JOIN material m ON m.id=kp.material_id
             WHERE rc.deleted_at IS NULL AND rc.reps>0
               AND (rc.flashcard_id IS NULL OR (fc.id IS NOT NULL AND fc.deleted_at IS NULL))
               AND (kp.material_id IS NULL OR m.deleted_at IS NULL)
               AND l.elapsed_days>=1 AND l.reviewed_at BETWEEN ? AND ?
               AND COALESCE(rc.kp_id, fc.kp_id) IN ({placeholders})
             GROUP BY topic"
        );
        let args = [
            SqlValue::Integer(now.saturating_sub(OBSERVATION)),
            SqlValue::Integer(now),
        ]
        .into_iter()
        .chain(batch.iter().cloned().map(SqlValue::Text));
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query(params_from_iter(args))?;
        while let Some(row) = rows.next()? {
            let history = &mut stats.entry(row.get(0)?).or_default().history;
            history.last_setback = history.last_setback.max(row.get(5)?);
            let profile = &mut history.profile;
            profile.delayed_reviews = row.get::<_, i64>(1)? as usize;
            profile.delayed_lapses = row.get::<_, i64>(2)? as usize;
            profile.week_reviews = row.get::<_, i64>(3)? as usize;
            profile.week_lapses = row.get::<_, i64>(4)? as usize;
        }
    }
    strategy::populate(conn, ids, now, stats)
}

impl LearningProfile {
    /// Optional observation from subsequent, distinct first attempts on this topic.
    pub(crate) fn strategy_advice(&self, zh: bool) -> Option<String> {
        self.strategy.as_ref()?.advice(zh)
    }

    pub(super) fn frequent_hints(&self) -> bool {
        // A stale or unrelated session cannot establish a prerequisite gap.
        let sessions = self.guided_sessions.saturating_sub(self.ignored_hints);
        let with_hints = self.with_hints.saturating_sub(self.ignored_hints);
        sessions >= 3 && with_hints * 3 >= sessions * 2
    }

    pub(crate) fn hint_dependent(&self) -> bool {
        self.guided_sessions >= 3
            && self.with_hints * 3 >= self.guided_sessions * 2
            && !self.independent_recovery
    }

    pub(crate) fn recall_risk(&self) -> bool {
        let repeated = |total, missed| total >= 3 && missed >= 2 && missed * 2 >= total;
        repeated(self.week_reviews, self.week_lapses)
            || repeated(self.delayed_reviews, self.delayed_lapses)
    }

    /// Short, bounded observations only. Never present a proxy as a diagnosis.
    pub(crate) fn summary(&self, zh: bool) -> String {
        let mut facts = Vec::new();
        if let Some(observation) = self.strategy_advice(zh) {
            facts.push(observation);
        }
        if let Some((kind, n)) = &self.recurring_error {
            let label = match kind.as_str() {
                "concept_unclear" => "概念辨析",
                "misread_question" => "审题",
                "calculation_error" => "计算",
                "method_unknown" => "解法选择",
                _ => "知识缺口",
            };
            facts.push(if zh {
                format!("{n} 道待解决题标注为{label}问题，先核实这一环节。")
            } else {
                format!("{n} unresolved items tagged {kind}. Verify that step.")
            });
        }
        if self.hint_dependent() {
            let (n, total) = (self.with_hints, self.guided_sessions);
            facts.push(if zh {
                format!("近 90 天 {total} 次引导练习中 {n} 次用了提示，先留一步独立尝试。")
            } else {
                format!(
                    "Hints used in {n}/{total} guided exercises in 90 days. Allow an unaided step."
                )
            });
        }
        if self.recall_risk() {
            let (days, n, total) =
                if self.week_reviews >= 3 && self.week_lapses * 2 >= self.week_reviews {
                    (7, self.week_lapses, self.week_reviews)
                } else {
                    (1, self.delayed_lapses, self.delayed_reviews)
                };
            facts.push(if zh {format!("近 90 天间隔至少 {days} 天的 {total} 次复习中有 {n} 次忘记，先闭卷回忆。")}
                else {format!("Forgot {n}/{total} reviews after at least {days} day(s) in 90 days. Start with recall.")});
        }
        let (total, first, fixed) = (
            self.distinct_questions,
            self.first_try_correct,
            self.corrected_on_retry,
        );
        if total >= 3 {
            facts.push(if zh {format!("累计 {total} 道不同题，首答正确 {first} 道，重做转对 {fixed} 道。")}
                else {format!("{total} distinct items, {first} first-try successes, {fixed} corrected on retry.")});
        }
        facts.into_iter().take(2).collect::<Vec<_>>().join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_memory;
    use crate::learning::mastery::compute_kp_mastery_for_ids;
    use crate::materials::course_create;
    use rusqlite::params;

    #[test]
    fn first_attempts_and_recovery_are_order_independent() {
        let now = 500 * DAY;
        let mut history = ProfileBuilder::default();
        for at in [
            now - 91 * DAY,
            now - 10 * DAY,
            now - 5 * DAY,
            now - DAY,
            now + 1,
        ] {
            history.exercise(now, LearningEvidenceSource::Scaffolding, at, 3, 1.0);
        }
        history.exercise(now, LearningEvidenceSource::Teachback, now, 0, 1.0);
        history.exercise(now, LearningEvidenceSource::Review, now, 0, 1.0);
        assert_eq!(history.profile.guided_sessions, 3);
        assert!(history.profile.hint_dependent());
        // Latest corrected answer first, then an older failure and two retries.
        history.attempt(now, (now, 9), 1, true, true);
        history.attempt(now, (now - 300 * DAY, 2), 1, false, true);
        history.attempt(now, (now, 6), 1, true, true);
        history.attempt(now, (now, 8), 1, false, true);
        history.attempt(now, (now - 100 * DAY, 5), 3, true, false);
        history.attempt(now, (now + 1, 10), 4, true, true);
        history.attempt(now, (now - 1, 11), 2, true, false);
        let profile = history.finish();
        assert_eq!(profile.distinct_questions, 3);
        assert_eq!(profile.first_try_correct, 2);
        assert_eq!(profile.latest_correct, 3);
        assert_eq!(profile.non_basic_correct, 1);
        assert_eq!(profile.last_practice_days, Some(0));
        assert_eq!(profile.corrected_on_retry, 1);
        assert!(!profile.hint_dependent());
        assert!(profile.summary(true).contains("重做转对 1 道"));
    }

    #[test]
    fn delayed_recall_tracks_interval_and_excludes_cramming_future_and_deleted_cards() {
        let conn = open_memory().unwrap();
        let now = 300 * DAY;
        let c = course_create(&conn, "Algebra", None).unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, title, summary, created_at, updated_at)
             VALUES ('kp',?1,'Recall','',1,1), ('other',?1,'Elsewhere','',1,1)",
            [&c.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO review_card (id, course_id, kp_id, front, back, state, reps, stability, due_at, created_at, updated_at)
             VALUES ('a',?1,'kp','private front','secret','review',8,90,?2,1,1)",
            params![c.id,now+DAY]).unwrap();
        for (i, (days, rating, age)) in [
            (7.0, 1, 1),
            (14.0, 1, 15),
            (7.0, 3, 30),
            (1.0, 3, 40),
            (1.5, 3, 43),
            (1.2, 4, 46),
            (0.5, 1, 50),
            (7.0, 1, 95),
            (10.0, 1, -1),
        ]
        .iter()
        .enumerate()
        {
            conn.execute(
                "INSERT INTO review_log (id,card_id,rating,elapsed_days,state_before,state_after,reviewed_at,created_at,updated_at)
                 VALUES (?1,'a',?2,?3,'review','review',?4,?4,?4)",
                params![i.to_string(),rating,days,now-age*DAY]).unwrap();
        }
        let read =
            || compute_kp_mastery_for_ids(&conn, &["kp".into(), "other".into()], now).unwrap();
        let m = read();
        let p = &m["kp"].profile;
        assert_eq!((p.delayed_lapses, p.delayed_reviews), (2, 6));
        assert_eq!((p.week_lapses, p.week_reviews), (2, 3));
        assert!(p.recall_risk());
        assert!(p.summary(true).contains("至少 7 天"));
        assert_eq!(m["kp"].tier, "mastered");
        assert_eq!(m["kp"].schedule_tier(), "learning");
        assert_eq!(m["other"].profile, LearningProfile::default());
        let serialized = serde_json::to_string(p).unwrap();
        assert!(!serialized.contains("secret") && !serialized.contains("private front"));
        conn.execute("UPDATE review_card SET deleted_at=?1", [now])
            .unwrap();
        assert_eq!(read()["kp"].profile, LearningProfile::default());
    }

    #[test]
    fn tagged_errors_require_independent_items_and_disappear_on_resolution() {
        let conn = open_memory().unwrap();
        let c = course_create(&conn, "Signals", None).unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id,course_id,title,summary,created_at,updated_at)
             VALUES ('kp',?1,'Signals','',1,1)",
            [&c.id],
        )
        .unwrap();
        for qid in ["a", "b", "c"] {
            conn.execute("INSERT INTO question (id,course_id,kind,difficulty,stem,options_json,answer_key,created_at,updated_at)
                          VALUES (?1,?2,'short_answer','basic','x','[]','secret',1,1)",params![qid,c.id]).unwrap();
            conn.execute(
                "INSERT INTO question_kp(question_id,kp_id) VALUES (?1,'kp')",
                [qid],
            )
            .unwrap();
        }
        conn.execute("INSERT INTO mistake (id,course_id,question_id,kp_id,error_type,diagnosis,stem,created_at,updated_at)
                      VALUES ('a1',?1,'a','kp','calculation_error','private explanation','q',1,1),
                             ('a2',?1,'a','kp','calculation_error','another','q',1,1),
                             ('b',?1,'b',NULL,'calculation_error','classified','q',1,1),
                             ('c',?1,'c',NULL,'calculation_error',NULL,'q',1,1)",[&c.id]).unwrap();
        let read = || {
            compute_kp_mastery_for_ids(&conn, &["kp".into()], 5)
                .unwrap()
                .remove("kp")
                .unwrap()
        };
        let m = read();
        assert_eq!(m.open_mistake_count, 4);
        assert_eq!(m.profile.distinct_open_items, 3);
        assert!(m.profile.summary(true).contains("2 道待解决题标注为计算"));
        assert!(!m.profile.summary(false).contains("private"));
        conn.execute("UPDATE mistake SET status='resolved' WHERE id='b'", [])
            .unwrap();
        assert!(read().profile.recurring_error.is_none());
    }
}
