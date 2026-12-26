//! Short-term coaching signals, deliberately separate from the long-term graph score.
//! Fold existing batched reads in memory. No learner answers or card text are retained.
use serde::{Deserialize, Serialize};

use super::KpMasteryMetric;

const WINDOW_MS: i64 = 14 * 86_400_000;
const DISTINCT_ITEMS: usize = 3;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub(crate) enum Guidance {
    Diagnose,
    Contrast { missed: u8, sampled: u8 },
    FadeHints { hints: i64 },
    Repair,
    Retry,
    Recall,
    Verify,
    Practice,
}

struct Outcome {
    key: (i64, i64),
    question: i64,
    correct: bool,
}

#[derive(Default)]
pub(super) struct RecentWork {
    // Newest first. SQLite rowid breaks timestamp ties within each source.
    attempts: Vec<Outcome>,
    last_activity: Option<i64>,
    latest_exercise: Option<((i64, i64), i64)>,
}

impl RecentWork {
    fn observe(&mut self, now: i64, at: i64) -> bool {
        if at > now {
            return false;
        }
        self.last_activity = self.last_activity.max(Some(at));
        now.saturating_sub(at) <= WINDOW_MS
    }

    pub(super) fn attempt(&mut self, now: i64, key: (i64, i64), question: i64, correct: bool) {
        if !self.observe(now, key.0) {
            return;
        }
        // A retry replaces the previous result for this item, even if rows
        // arrive out of order. Repeating one item cannot establish a pattern.
        if let Some(i) = self.attempts.iter().position(|a| a.question == question) {
            if self.attempts[i].key >= key {
                return;
            }
            self.attempts.remove(i);
        }
        let i = self.attempts.partition_point(|a| a.key > key);
        if i < DISTINCT_ITEMS {
            self.attempts.insert(
                i,
                Outcome {
                    key,
                    question,
                    correct,
                },
            );
            self.attempts.truncate(DISTINCT_ITEMS);
        }
    }

    pub(super) fn exercise(&mut self, now: i64, key: (i64, i64), hints: i64) {
        if self.observe(now, key.0) && self.latest_exercise.is_none_or(|(old, _)| key > old) {
            self.latest_exercise = Some((key, hints));
        }
    }

    pub(super) fn decide(&self, now: i64, open: i64, reviewed: i64, due: i64) -> Guidance {
        let last = self.attempts.first();
        let newer_exercise = self
            .latest_exercise
            .filter(|((at, _), _)| last.is_none_or(|attempt| *at > attempt.key.0));
        if newer_exercise.is_none() && last.is_some_and(|a| !a.correct) {
            let missed = self.attempts.iter().filter(|a| !a.correct).count();
            if missed >= 2 {
                return Guidance::Contrast {
                    missed: missed as u8,
                    sampled: self.attempts.len() as u8,
                };
            }
            return if open > 0 {
                Guidance::Repair
            } else {
                Guidance::Retry
            };
        }
        if let Some((_, hints)) = newer_exercise
            && hints > 0
        {
            return Guidance::FadeHints { hints };
        }
        if open > 0 {
            return Guidance::Repair;
        }
        if self.last_activity.is_none() && reviewed == 0 {
            return Guidance::Diagnose;
        }
        if due > 0 {
            return Guidance::Recall;
        }
        if self
            .last_activity
            .is_some_and(|at| now.saturating_sub(at) > WINDOW_MS)
            && reviewed == 0
        {
            return Guidance::Verify;
        }
        if last.is_some_and(|a| a.correct) && self.attempts.iter().any(|a| !a.correct) {
            return Guidance::Verify;
        }
        Guidance::Practice
    }
}

impl Guidance {
    pub(crate) fn advice(self, zh: bool) -> String {
        match (self, zh) {
            (Self::Diagnose, true) => "尚无作答证据，先用一道短题了解起点，避免断言薄弱。".into(),
            (Self::Diagnose, false) => "Untested. Check the starting point with one short question. Do not infer weakness.".into(),
            (Self::Contrast { missed, sampled }, true) => format!("近14天最近{sampled}道不同题中，{missed}道最后一次未答对。用一对条件不同的例子辨析，再给一道变式验证。"),
            (Self::Contrast { missed, sampled }, false) => format!("Latest answers incorrect on {missed} of the last {sampled} distinct items in 14 days. Contrast two cases differing in one condition, then check with a variant."),
            (Self::FadeHints { hints }, true) => format!("最近一次练习用了{hints}次提示。先让学生独立完成第一步，卡住时逐级提示。"),
            (Self::FadeHints { hints }, false) => format!("Last exercise used {hints} hints. Ask for the first step unaided, then offer one hint at a time if stuck."),
            (Self::Repair, true) => "还有未解决的错题。先定位出错步骤，再用同考点的新题验证。".into(),
            (Self::Repair, false) => "Unresolved mistake. Locate the failed step and verify it on a fresh item.".into(),
            (Self::Retry, true) => "最近一题未答对。用一道同考点短题复核，暂不推断固定错因。".into(),
            (Self::Retry, false) => "Latest item missed. Check with one similar item before inferring a recurring error.".into(),
            (Self::Recall, true) => "有到期复习卡。先请学生回忆关键条件，再核对原文。".into(),
            (Self::Recall, false) => "Review due. Ask for recall of the key condition before checking the source.".into(),
            (Self::Verify, true) => "用新情境检验能否独立迁移，依据本次表现调整难度。".into(),
            (Self::Verify, false) => "Check independent transfer in a new setting before changing difficulty.".into(),
            (Self::Practice, true) => "请学生说明关键一步的依据。".into(),
            (Self::Practice, false) => "Ask the learner to justify the key step.".into(),
        }
    }
}

impl KpMasteryMetric {
    pub(crate) fn untested(&self) -> bool {
        self.guidance == Guidance::Diagnose
    }

    pub(crate) fn mastery_label(&self) -> String {
        if self.untested() {
            "untested".into()
        } else {
            format!("{}% ({})", self.mastery_pct, self.tier)
        }
    }

    pub(crate) fn needs_attention(&self) -> bool {
        !self.untested()
            && (self.tier == "weak"
                || self.open_mistake_count > 0
                || self.profile.hint_dependent()
                || self.profile.recall_risk()
                || matches!(
                    self.guidance,
                    Guidance::Contrast { .. } | Guidance::FadeHints { .. } | Guidance::Retry
                ))
    }

    // A fresh mistake can need practice while the long-term score is still high.
    pub(crate) fn schedule_tier(&self) -> &str {
        if self.tier == "mastered" && self.needs_attention() {
            "learning"
        } else {
            &self.tier
        }
    }

    /// Apply only inside the same prerequisite depth in the scheduler.
    pub(crate) fn study_priority(&self) -> u8 {
        match self.guidance {
            Guidance::Contrast { .. } => 0,
            Guidance::Repair | Guidance::FadeHints { .. } | Guidance::Retry => 1,
            Guidance::Recall => 2,
            _ if self.profile.recall_risk() || self.profile.hint_dependent() => 2,
            _ if self.needs_attention() => 3,
            Guidance::Diagnose => 5,
            _ if self.tier == "mastered" => 6,
            _ => 4,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{now_millis, open_memory};
    use crate::learning::mastery::build_mastery_summary_sorted;
    use crate::learning::scheduler::plan_generate_schedule;
    use crate::materials::{StudyPlanInput, course_create, plan_upsert};
    use rusqlite::params;

    #[test]
    fn repeated_attempts_count_once_and_success_replaces_an_older_failure() {
        let now = WINDOW_MS * 2;
        let mut recent = RecentWork::default();
        assert_eq!(recent.decide(now, 0, 0, 0), Guidance::Diagnose);
        assert_eq!(recent.decide(now, 0, 1, 1), Guidance::Recall);
        assert_eq!(recent.decide(now, 1, 0, 0), Guidance::Repair);
        for seq in 1..=5 {
            recent.attempt(now, (now - 8, seq), 99, false);
        }
        assert_eq!(recent.decide(now, 0, 0, 0), Guidance::Retry);
        recent.attempt(now, (now - 2, 6), 23, false);
        recent.attempt(now, (now - 7, 5), 11, true);
        recent.attempt(now, (now - 1, 7), 45, false);
        recent.attempt(now, (now - 9, 10), 11, false);
        assert_eq!(
            recent.decide(now, 0, 0, 0),
            Guidance::Contrast {
                missed: 2,
                sampled: 3
            }
        );
        recent.attempt(now, (now - 1, 8), 45, true);
        assert_eq!(recent.decide(now, 0, 0, 0), Guidance::Verify);
        // No stale or future failure can replace a newer corrected answer.
        recent.attempt(now, (now - 1, 1), 45, false);
        recent.attempt(now, (now + 1, 9), 12, false);
        assert_eq!(recent.decide(now, 0, 0, 0), Guidance::Verify);
    }

    #[test]
    fn independent_evidence_supersedes_hints_and_old_misses_expire() {
        let now = WINDOW_MS + 50;
        let mut recent = RecentWork::default();
        recent.attempt(now, (49, 1), 1, false);
        recent.attempt(now, (48, 2), 2, false);
        assert_eq!(recent.decide(now, 0, 0, 0), Guidance::Verify);
        recent.exercise(now, (50, 3), 3);
        assert_eq!(
            recent.decide(now, 0, 0, 0),
            Guidance::FadeHints { hints: 3 }
        );
        recent.exercise(now, (now - 5, 4), 0);
        recent.exercise(now, (now - 7, 1), 4);
        assert_eq!(recent.decide(now, 0, 0, 0), Guidance::Practice);
        recent.exercise(now, (now - 2, 5), 1);
        recent.attempt(now, (now, 6), 2, true);
        assert_eq!(recent.decide(now, 0, 0, 0), Guidance::Practice);
    }

    #[test]
    fn evidence_changes_scope_order_and_daily_schedule_without_rewriting_scores() {
        let mut conn = open_memory().unwrap();
        let now = now_millis();
        let course = course_create(&conn, "Signals", None).unwrap();
        let other = course_create(&conn, "Elsewhere", None).unwrap();
        conn.execute(
            "INSERT INTO knowledge_point(id,course_id,title,summary,importance,created_at,updated_at)
             VALUES ('new',?1,'A','',5,?3,?3), ('guided',?1,'B','',3,?3,?3),
                    ('recurring',?1,'C','',1,?3,?3), ('other',?2,'D','',5,?3,?3)",
            params![course.id, other.id, now],
        ).unwrap();
        conn.execute(
            "INSERT INTO learning_evidence(id,kp_id,source_kind,score,difficulty_weight,hints_used,metadata_json,created_at)
             VALUES ('hint','guided','scaffolding',1.0,1.0,3,'{}',?1)", [now],
        ).unwrap();
        for (id, kp) in [
            ("one", "recurring"),
            ("two", "recurring"),
            ("three", "other"),
        ] {
            conn.execute(
                "INSERT INTO question(id,course_id,kind,difficulty,stem,options_json,answer_key,created_at,updated_at)
                 VALUES (?1,?2,'short_answer','basic','Prompt','[]','secret-answer',?3,?3)",
                params![id, if kp == "other" { &other.id } else { &course.id }, now],
            ).unwrap();
            conn.execute(
                "INSERT INTO question_kp(question_id,kp_id) VALUES (?1,?2)",
                [id, kp],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO attempt(id,question_id,answer_json,is_correct,score,max_score,created_at,updated_at)
                 VALUES (?1,?1,'private-attempt',0,0,1,?2,?2)", params![id, now],
            ).unwrap();
        }
        let summary = build_mastery_summary_sorted(&conn, Some(&course.id), None, None).unwrap();
        assert_eq!(summary.len(), 3);
        assert_eq!(
            summary[0].guidance,
            Guidance::Contrast {
                missed: 2,
                sampled: 2
            }
        );
        assert_eq!(summary[1].guidance, Guidance::FadeHints { hints: 3 });
        assert_eq!(summary[2].mastery_label(), "untested");
        assert!(!summary[2].needs_attention());
        assert_eq!(summary[0].mastery_score, summary[2].mastery_score);
        let serialized = serde_json::to_string(&summary).unwrap();
        assert!(!serialized.contains("private-attempt") && !serialized.contains("secret-answer"));
        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Exam".into(),
                goal: None,
                deadline: Some(now + 10 * 86_400_000),
                course_id: Some(course.id.clone()),
                material_ids: vec![],
            },
        )
        .unwrap();
        let tasks = plan_generate_schedule(&mut conn, &plan.id).unwrap();
        let first_date = |id: &str| {
            tasks
                .iter()
                .filter(|t| t.kp_id.as_deref() == Some(id))
                .map(|t| &t.scheduled_date)
                .min()
                .unwrap()
        };
        assert!(first_date("recurring") < first_date("new"));
        assert!(first_date("guided") < first_date("new"));

        // Changing the verdict on appeal takes effect on the next read.
        conn.execute("UPDATE attempt SET is_correct=1,score=1 WHERE id='two'", [])
            .unwrap();
        let revised = build_mastery_summary_sorted(&conn, Some(&course.id), None, None).unwrap();
        assert_eq!(
            revised
                .iter()
                .find(|m| m.kp_id == "recurring")
                .unwrap()
                .guidance,
            Guidance::Verify
        );
        conn.execute("UPDATE question SET deleted_at=?1 WHERE id='one'", [now])
            .unwrap();
        let revised = build_mastery_summary_sorted(&conn, Some(&course.id), None, None).unwrap();
        let item = revised.iter().find(|m| m.kp_id == "recurring").unwrap();
        assert_eq!(item.attempt_count, 1);
        assert_eq!(item.guidance, Guidance::Practice);
    }
}
