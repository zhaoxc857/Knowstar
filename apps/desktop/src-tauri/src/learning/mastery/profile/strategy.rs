//! Observational follow-up only. An intervention's own score, hints and card
//! ratings are never success labels. No changes to grades, mastery or scheduling.
use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::{Connection, params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};

use super::{
    AttemptAccumulator, DAY, EvidenceContext, Item, Key, LearningEvidenceSource, OBSERVATION,
    SQLITE_IN_BATCH_SIZE,
};
use crate::error::AppResult;

#[cfg(test)]
mod tests;

const MAX_EVENTS: usize = 128;
const MIN_SAMPLES: usize = 4;
const QUIET: i64 = DAY / 2;
const FOLLOW_UP: i64 = 7 * DAY;
const RECENT: i64 = 14 * DAY;

#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Method {
    Practice,
    Guided,
    Hints,
    Teachback,
    Transfer,
    Review,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Level {
    Basic,
    Intermediate,
    Challenge,
}

/// Keep timestamps local. The flag identifies which counts are shown to the learner.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Observation {
    method: Method,
    level: Level,
    correct: usize,
    total: usize,
    #[serde(default)]
    recent_only: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FollowUp {
    method: Method,
    level: Level,
    correct: usize,
    total: usize,
    window_days: i64,
}

impl From<&Observation> for FollowUp {
    fn from(observation: &Observation) -> Self {
        Self {
            method: observation.method,
            level: observation.level,
            correct: observation.correct,
            total: observation.total,
            window_days: observation.window_days(),
        }
    }
}

impl Observation {
    fn window_days(&self) -> i64 {
        if self.recent_only {
            RECENT / DAY
        } else {
            OBSERVATION / DAY
        }
    }

    /// Input is ordered by the time of the first answer, never by the time
    /// its mark was revised. Each method and difficulty has its own timeline.
    fn current(method: Method, level: Level, samples: &[(i64, bool)], now: i64) -> Option<Self> {
        let cutoff = now.saturating_sub(RECENT);
        let recent = &samples[samples.partition_point(|(at, _)| *at < cutoff)..];
        // One new result cannot refresh a stale history or establish a change.
        let [.., (_, prior), (_, last)] = recent else {
            return None;
        };
        let tally = |rows: &[(i64, bool)], recent_only| Self {
            method,
            level,
            correct: rows.iter().filter(|(_, correct)| *correct).count(),
            total: rows.len(),
            recent_only,
        };
        let short = tally(recent, true);
        let recent_majority = short.correct * 2 > short.total;
        let tied = short.correct * 2 == short.total;
        // The shorter window may replace the old direction only if it passes
        // the same sample and support checks on its own.
        let candidate = if short.support().is_some() {
            short
        } else {
            tally(samples, false)
        };
        let positive = candidate.correct * 2 > candidate.total;
        if (!tied && recent_majority != positive) || (prior == last && *last != positive) {
            return None;
        }
        Some(candidate)
    }

    // Rank by the Wilson lower bound of the observed majority. Abstain when
    // its 95% interval straddles 50%. This is a guard against small samples,
    // not a test of causation or a pass mark for the learner.
    fn support(&self) -> Option<f64> {
        if !(MIN_SAMPLES..=MAX_EVENTS).contains(&self.total) || self.correct > self.total {
            return None;
        }
        let n = self.total as f64;
        let p = self.correct.max(self.total - self.correct) as f64 / n;
        let z = 1.96;
        let lower = (p + z * z / (2.0 * n) - z * ((p * (1.0 - p) + z * z / (4.0 * n)) / n).sqrt())
            / (1.0 + z * z / n);
        (lower > 0.5).then_some(lower)
    }

    pub(super) fn advice(&self, zh: bool) -> Option<String> {
        self.support()?;
        let (method, en) = match self.method {
            Method::Practice => ("常规新题练习", "fresh-item practice"),
            Method::Guided => ("无提示引导练习", "guided practice without hints"),
            Method::Hints => ("分步提示", "stepwise hints"),
            Method::Teachback => ("用自己的话复述", "teach-back"),
            Method::Transfer => ("迁移练习", "transfer practice"),
            Method::Review => ("间隔复习", "spaced review"),
        };
        let (level, difficulty) = match self.level {
            Level::Basic => ("基础", "basic"),
            Level::Intermediate => ("进阶", "intermediate"),
            Level::Challenge => ("挑战", "challenge"),
        };
        let (right, total) = (self.correct, self.total);
        let days = self.window_days();
        let (action, next) = match (right * 2 > total, self.method) {
            (true, Method::Hints) => (
                "先独立作答，卡住时再逐级提示，最后撤掉提示换题验证",
                "Start unaided, offer incremental hints only if stuck, then test a new item unaided",
            ),
            (true, Method::Teachback) => (
                "可再试用自己的话讲清关键条件，再独立完成变式题",
                "Try explaining the key condition in your own words, then solve a new variant",
            ),
            (true, Method::Review) => (
                "可先闭卷回忆关键条件，核对后用新题验证",
                "Recall the key condition from memory, check it, then try a fresh item",
            ),
            (true, _) => (
                "可再试此法并换题验证",
                "Try it again and verify on a new item",
            ),
            (false, Method::Hints | Method::Guided | Method::Review) => (
                "可换种方法，先让学习者讲清适用条件，再换题验证",
                "Try a different approach. Ask for a teach-back of the conditions before a new item",
            ),
            (false, _) => (
                "可换种方法，对比两个只差一个条件的例子，再独立做一道新题",
                "Try a different approach. Contrast two examples differing in one condition before a new item",
            ),
        };
        Some(if zh {
            format!(
                "近{days}天，{method}后间隔12小时至7天，{level}新题首答正确{right}/{total}。仅为观察，{action}。"
            )
        } else {
            format!(
                "Over the last {days} days, {right}/{total} first answers to new {difficulty} items were correct 12h–7d after {en}. Observational only. {next}."
            )
        })
    }
}

struct Event {
    at: i64,
    method: Option<Method>,
    question: Option<i64>,
    session: Option<i64>,
    result: Option<(Level, bool)>,
}

/// Table-local rowids may collide. The source breaks ties deterministically
/// for retention only, never to infer which simultaneous event caused another.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Source {
    Attempt,
    Review,
    Tutor,
}

pub(super) struct Timeline {
    now: i64,
    events: BTreeMap<(i64, Source, i64), Event>,
}

impl Timeline {
    fn insert(&mut self, source: Source, rowid: i64, event: Event) {
        let key = (event.at, source, rowid);
        if self.events.len() == MAX_EVENTS {
            if self
                .events
                .first_key_value()
                .is_some_and(|(oldest, _)| &key <= oldest)
            {
                return;
            }
            self.events.pop_first();
        }
        self.events.insert(key, event);
    }

    pub(super) fn tutor(
        &mut self,
        (at, seq): Key,
        source: LearningEvidenceSource,
        hints: i64,
        context: EvidenceContext,
    ) {
        let method = match source {
            LearningEvidenceSource::Scaffolding if hints > 0 => Method::Hints,
            LearningEvidenceSource::Scaffolding => Method::Guided,
            LearningEvidenceSource::Teachback => Method::Teachback,
            LearningEvidenceSource::Transfer => Method::Transfer,
            // The attempt and review tables are authoritative for these.
            LearningEvidenceSource::Attempt | LearningEvidenceSource::Review => return,
        };
        self.insert(
            Source::Tutor,
            seq,
            Event {
                at,
                method: Some(method),
                question: context.question,
                session: context.session,
                result: None,
            },
        );
    }

    pub(super) fn estimate(self, items: &HashMap<i64, Item>) -> Option<Observation> {
        let mut events: Vec<_> = self.events.into_values().collect();
        for event in &mut events {
            if event.result.is_some()
                && event
                    .question
                    .and_then(|id| items.get(&id))
                    .is_some_and(|item| item.coached)
            {
                event.result = None;
            }
        }
        estimate_at(&events, self.now)
    }
}

fn estimate_at(events: &[Event], now: i64) -> Option<Observation> {
    let mut samples: BTreeMap<_, Vec<_>> = BTreeMap::new();
    let mut seen_sessions = HashSet::new();
    let mut coached = HashSet::new();
    let mut rest = events;
    while let Some(first) = rest.first() {
        // Collapse a burst into one episode. The *next* episode must start
        // with one clean first answer. Never search ahead for a later success.
        let Some(i) = rest.windows(2).position(|w| w[1].at - w[0].at >= QUIET) else {
            break;
        };
        let (episode, later) = rest.split_at(i + 1);
        rest = later;
        let outcome = &later[0];
        let mut methods = HashSet::new();
        let mut repeated_session = false;
        let mut fresh_practice = false;
        let mut cramming = false;
        for event in episode {
            match event.method {
                Some(Method::Practice) => {
                    fresh_practice |= event.result.is_some()
                        && event.question.is_some_and(|id| !coached.contains(&id));
                }
                Some(method) => {
                    methods.insert(method);
                    coached.extend(event.question);
                    if let Some(id) = event.session {
                        repeated_session |= seen_sessions.contains(&id);
                    }
                }
                None => cramming = true,
            }
        }
        seen_sessions.extend(episode.iter().filter_map(|e| e.session));
        let Some((level, correct)) = outcome.result else {
            continue;
        };
        if repeated_session
            || outcome.question.is_some_and(|id| coached.contains(&id))
            || (cramming && !methods.contains(&Method::Review))
            || outcome.at - first.at > FOLLOW_UP
            || later.get(1).is_some_and(|next| next.at == outcome.at)
            || (events.len() == MAX_EVENTS && first.at == events[0].at)
        {
            continue;
        }
        // A tutor session can include regular attempts. When several explicit
        // interventions overlap, do not ascribe the same answer to any of them.
        let method = match methods.len() {
            0 if fresh_practice => Method::Practice,
            1 => methods.into_iter().next()?,
            _ => continue,
        };
        samples
            .entry((method, level))
            .or_default()
            .push((outcome.at, correct));
    }
    samples
        .into_iter()
        .filter_map(|((method, level), answers)| Observation::current(method, level, &answers, now))
        .filter_map(|tally| {
            tally
                .support()
                .map(|support| (tally.correct * 2 > tally.total, support, tally))
        })
        .max_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)))
        .map(|(_, _, observation)| observation)
}

/// Only fetch timelines for topics that could meet the support floor. Reuse
/// the lifetime first-attempt keys already computed by the mastery batch so
/// retries on older questions cannot become new by crossing the window.
pub(super) fn populate(
    conn: &Connection,
    ids: &[String],
    now: i64,
    stats: &mut HashMap<String, AttemptAccumulator>,
) -> AppResult<()> {
    let start = now.saturating_sub(OBSERVATION);
    let topics: Vec<_> = ids
        .iter()
        .filter(|id| {
            stats.get(*id).is_some_and(|acc| {
                acc.history
                    .items
                    .values()
                    .filter(|item| item.first.0.0 >= start)
                    .take(MIN_SAMPLES)
                    .count()
                    == MIN_SAMPLES
            })
        })
        .collect();
    for batch in topics.chunks(SQLITE_IN_BATCH_SIZE) {
        let keys = (3..batch.len() + 3)
            .map(|idx| format!("?{idx}"))
            .collect::<Vec<_>>()
            .join(",");
        let sql = event_query(&keys);
        let args = [SqlValue::Integer(start), SqlValue::Integer(now)]
            .into_iter()
            .chain(batch.iter().map(|id| SqlValue::Text((*id).clone())));
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query(params_from_iter(args))?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let at: i64 = row.get(1)?;
            let seq: i64 = row.get(2)?;
            let kind: String = row.get(3)?;
            let question: Option<i64> = row.get(4)?;
            let (source, method) = match kind.as_str() {
                "attempt" => (Source::Attempt, Some(Method::Practice)),
                "review" => (Source::Review, Some(Method::Review)),
                _ => (Source::Review, None),
            };
            let Some(acc) = stats.get_mut(&id) else {
                continue;
            };
            let result = if let (Some(Method::Practice), Some(qid)) = (method, question) {
                let level = match row.get::<_, String>(5)?.as_str() {
                    "basic" => Level::Basic,
                    "intermediate" => Level::Intermediate,
                    _ => Level::Challenge,
                };
                acc.history
                    .items
                    .get(&qid)
                    .filter(|item| item.first.0 == (at, seq))
                    .map(|item| (level, item.first.1))
            } else {
                None
            };
            // Merge valid tutor records later from the mastery evidence query.
            let timeline = acc.history.timeline.get_or_insert_with(|| Timeline {
                now,
                events: BTreeMap::new(),
            });
            timeline.insert(
                source,
                seq,
                Event {
                    at,
                    method,
                    question,
                    session: None,
                    result,
                },
            );
        }
    }
    Ok(())
}

fn event_query(keys: &str) -> String {
    format!(
        r#"
        WITH topics AS (
            SELECT k.id AS topic, k.course_id FROM knowledge_point k
            JOIN course c ON c.id=k.course_id AND c.deleted_at IS NULL AND c.is_implicit <> 2
            LEFT JOIN material m ON m.id=k.material_id
            WHERE k.id IN ({keys}) AND k.deleted_at IS NULL
              AND (k.material_id IS NULL OR (m.course_id=k.course_id AND m.deleted_at IS NULL))
        ), events(topic, at, seq, kind, question, level) AS (
            SELECT t.topic, a.created_at, a.rowid, 'attempt', q.rowid, q.difficulty
            FROM topics t JOIN question_kp link ON link.kp_id=t.topic
            JOIN question q ON q.id=link.question_id AND q.course_id=t.course_id
            JOIN attempt a ON a.question_id=q.id
            LEFT JOIN material m ON m.id=q.material_id
            WHERE a.created_at BETWEEN ?1 AND ?2 AND a.deleted_at IS NULL AND q.deleted_at IS NULL
              AND (q.material_id IS NULL OR (m.course_id=t.course_id AND m.deleted_at IS NULL))
              AND t.topic=(
                SELECT qk.kp_id FROM question_kp qk
                JOIN knowledge_point k ON k.id=qk.kp_id AND k.course_id=t.course_id
                LEFT JOIN material km ON km.id=k.material_id
                WHERE qk.question_id=q.id AND k.deleted_at IS NULL
                  AND (k.material_id IS NULL OR (km.course_id=t.course_id AND km.deleted_at IS NULL))
                ORDER BY qk.weight DESC, k.created_at, k.id LIMIT 1
              )
            UNION ALL
            SELECT t.topic, l.reviewed_at, l.rowid,
                   CASE WHEN l.elapsed_days>=1 THEN 'review' ELSE 'cram' END, NULL, NULL
            FROM review_card r JOIN review_log l ON l.card_id=r.id
            LEFT JOIN flashcard f ON f.id=r.flashcard_id
            JOIN topics t ON t.topic=COALESCE(r.kp_id,f.kp_id) AND t.course_id=r.course_id
            WHERE r.deleted_at IS NULL AND r.reps>0 AND l.reviewed_at BETWEEN ?1 AND ?2
              AND (r.flashcard_id IS NULL OR (f.course_id=t.course_id AND f.deleted_at IS NULL
                   AND (f.kp_id IS NULL OR f.kp_id=t.topic)))
        ), ranked AS (
            SELECT *, row_number() OVER (PARTITION BY topic ORDER BY at DESC, (kind!='attempt') DESC, seq DESC) AS rn
            FROM events
        )
        SELECT topic, at, seq, kind, question, level FROM ranked WHERE rn<={MAX_EVENTS}
    "#
    )
}
