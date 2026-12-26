//! Conservative practice defaults. The caller supplies only the current scope.
//! Multiple retries on a single item never qualify a learner for a higher tier.
use super::mastery::{Guidance, KpMasteryMetric};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Goal {
    Foundation,
    Repair,
    IndependentStep,
    Recall,
    Consolidate,
    Transfer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct PracticeRecommendation {
    pub difficulty: &'static str,
    pub count: u32,
    goal: Goal,
}

impl PracticeRecommendation {
    // Keep these instructions usable even if the user set both numeric quotas
    // and difficulty. Never ask the model to override either constraint.
    pub fn guidance(&self, zh: bool) -> &'static str {
        match (self.goal, zh) {
            (Goal::Foundation, true) => {
                "首题仍考当前知识点，用一个关键步骤核对可能卡住的先修条件，再用变式检验。不要超出指定章节、增加题量或预设错因。"
            }
            (Goal::Foundation, false) => {
                "Use one step of the first on-topic item to check a possible prerequisite gap, then try a variant. Keep the requested scope and count. Do not assume a cause."
            }
            (Goal::Repair, true) => {
                "围绕易错条件设计变式，每题只改变一个关键条件。用新题核对纠正效果。选项和题干不要透露答案。"
            }
            (Goal::Repair, false) => {
                "Vary one critical condition at a time. Check the correction on a fresh item without giving away the answer."
            }
            (Goal::IndependentStep, true) => {
                "让学生独立确定第一步。只在解析中给出分步提示和判断依据。"
            }
            (Goal::IndependentStep, false) => {
                "Ask for the first step independently. Reserve hints and reasoning for the explanation."
            }
            (Goal::Recall, true) => {
                "先检查核心条件能否独立回忆，再换一个情境检验应用。避免重复原题。"
            }
            (Goal::Recall, false) => {
                "Check unaided recall of key conditions before applying them in a new setting. Avoid repeating past items."
            }
            (Goal::Consolidate, true) => {
                "从熟悉的方法开始，逐步改变已知条件，要求说明选用方法的依据。"
            }
            (Goal::Consolidate, false) => {
                "Start with a familiar method, then vary the givens and check why the method applies."
            }
            (Goal::Transfer, true) => {
                "换用陌生情境检验迁移，突出容易遗漏的边界条件。不要重复已掌握的例题。"
            }
            (Goal::Transfer, false) => {
                "Test transfer in an unfamiliar setting with a meaningful boundary condition. Avoid repeating mastered examples."
            }
        }
    }
}

/// Missing evidence preserves each entry point's previous defaults. A focused
/// repair takes priority, but upgrading a mixed set requires evidence for every
/// selected topic. Counts are workload limits, not estimates of learning gain.
pub(crate) fn recommend(metrics: &[KpMasteryMetric]) -> Option<PracticeRecommendation> {
    use Goal::*;

    if metrics.is_empty() {
        return None;
    }
    let tested = || metrics.iter().filter(|m| !m.untested());
    // One missed diagnostic still gets the usual coaching suggestion. Changing
    // the workload needs corroboration, not just another retry on that item.
    let goal = if let Some(target) = tested().find(|m| {
        matches!(m.guidance, Guidance::Contrast { .. }) || m.profile.distinct_open_items >= 2
    }) {
        if target.root_causes.is_empty() {
            Repair
        } else {
            Foundation
        }
    } else if tested()
        .any(|m| m.profile.hint_dependent() || matches!(m.guidance, Guidance::FadeHints { .. }))
    {
        IndependentStep
    } else if tested().any(|m| {
        m.profile.recall_risk()
            || m.profile.last_practice_days.is_some_and(|d| d > 14)
            || matches!(m.guidance, Guidance::Recall | Guidance::Verify)
    }) {
        Recall
    } else {
        let ready = metrics.iter().all(|m| {
            let p = &m.profile;
            matches!(m.guidance, Guidance::Practice)
                && !m.needs_attention()
                && m.mastery_score >= 0.65
                && p.last_practice_days.is_some_and(|d| (0..=14).contains(&d))
                && p.distinct_questions >= 3
                && p.first_try_correct * 3 >= p.distinct_questions * 2
                && p.latest_correct * 3 >= p.distinct_questions * 2
        });
        if !ready {
            return None;
        }
        if metrics.iter().all(|m| {
            let p = &m.profile;
            m.tier == "mastered"
                && p.distinct_questions >= 4
                && p.non_basic_correct >= 2
                && p.first_try_correct * 5 >= p.distinct_questions * 4
                && p.latest_correct * 5 >= p.distinct_questions * 4
        }) {
            Transfer
        } else {
            Consolidate
        }
    };
    let (difficulty, count) = match goal {
        Foundation | Repair | IndependentStep => ("basic", 3),
        Recall => ("basic", 4),
        Consolidate => ("intermediate", 6),
        Transfer => ("challenge", 4),
    };
    Some(PracticeRecommendation {
        difficulty,
        count,
        goal,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_memory;
    use crate::learning::{mastery::LearningProfile, practice::apply_practice_plan};
    use crate::tasks::RunSkillRequest;
    use serde_json::json;

    fn sample() -> KpMasteryMetric {
        KpMasteryMetric {
            kp_id: "topic".into(),
            course_id: "course".into(),
            section_ids: Default::default(),
            root_causes: Vec::new(),
            title: String::new(),
            summary: String::new(),
            difficulty: 2,
            importance: 3,
            mastery_score: 0.0,
            mastery_pct: 0,
            tier: "weak".into(),
            attempt_count: 0,
            accuracy: None,
            open_mistake_count: 0,
            due_card_count: 0,
            chunk_ids: vec![],
            profile: LearningProfile::default(),
            guidance: Guidance::Diagnose,
        }
    }

    #[test]
    fn promotion_requires_distinct_recent_independent_answers_across_selected_topics() {
        let mut m = sample();
        assert_eq!(recommend(&[]), None);
        assert_eq!(recommend(std::slice::from_ref(&m)), None);
        m.guidance = Guidance::Practice;
        m.mastery_score = 0.95;
        m.tier = "mastered".into();
        m.attempt_count = 20;
        m.profile.last_practice_days = Some(0);
        m.profile.distinct_questions = 1;
        m.profile.first_try_correct = 1;
        m.profile.latest_correct = 1;
        let plan = |m: &KpMasteryMetric| {
            recommend(std::slice::from_ref(m)).map(|p| (p.difficulty, p.count))
        };
        assert_eq!(plan(&m), None);
        m.profile.distinct_questions = 4;
        m.profile.latest_correct = 4;
        assert_eq!(plan(&m), None, "only one first-try success");
        m.profile.first_try_correct = 4;
        assert_eq!(plan(&m), Some(("intermediate", 6)));
        m.profile.non_basic_correct = 2;
        assert_eq!(plan(&m), Some(("challenge", 4)));
        assert_eq!(recommend(&[m.clone(), sample()]), None);
        for guidance in [Guidance::Retry, Guidance::Repair] {
            m.guidance = guidance;
            assert_eq!(plan(&m), None);
        }
        m.guidance = Guidance::Practice;
        m.open_mistake_count = 1;
        assert_eq!(plan(&m), None);
        m.open_mistake_count = 0;
        m.profile.last_practice_days = Some(30);
        assert_eq!(plan(&m), Some(("basic", 4)));
        m.guidance = Guidance::FadeHints { hints: 2 };
        assert_eq!(plan(&m), Some(("basic", 3)));
    }

    #[test]
    fn explicit_controls_are_independent_and_cold_start_defaults_survive() {
        let conn = open_memory().unwrap();
        let mut m = sample();
        m.guidance = Guidance::Repair;
        m.open_mistake_count = 1;
        m.profile.distinct_open_items = 1;
        assert_eq!(recommend(std::slice::from_ref(&m)), None);
        m.open_mistake_count = 2;
        assert_eq!(recommend(std::slice::from_ref(&m)), None);
        m.profile.distinct_open_items = 2;
        assert_eq!(recommend(std::slice::from_ref(&m)).unwrap().count, 3);
        m.guidance = Guidance::Contrast {
            missed: 2,
            sampled: 3,
        };
        let repair = recommend(&[m]);
        let resolve = |detail: Option<&str>, extra, plan| {
            let req = RunSkillRequest {
                skill_id: "ks.practice.generate".into(),
                scope_kind: "course".into(),
                scope_id: "course".into(),
                section_ids: None,
                detail: detail.map(str::to_owned),
                out_lang: None,
                custom_prompt: None,
                title: None,
            };
            let mut ctx = serde_json::Map::new();
            apply_practice_plan(&conn, &req, &extra, "en-US", plan, &mut ctx).unwrap();
            let targets = ctx.get("adaptivePracticeTargets");
            let auto_tier = plan.is_some() && matches!(detail, None | Some("auto"));
            let auto_count = plan.is_some() && extra["count"].as_u64().is_none();
            assert_eq!(targets.is_some(), auto_tier || auto_count);
            assert_eq!(
                targets.and_then(|t| t.get("difficulty")),
                auto_tier.then_some(&ctx["difficulty"])
            );
            assert_eq!(
                targets.and_then(|t| t.get("count")),
                auto_count.then_some(&ctx["count"])
            );
            assert_eq!(ctx.contains_key("practiceGuidance"), plan.is_some());
            json!([ctx["difficulty"], ctx["count"]])
        };
        assert_eq!(resolve(None, json!({}), None), json!(["intermediate", 5]));
        assert_eq!(
            resolve(
                None,
                json!({"practiceMatrix":{"profile":"stem_engineering","types":[]}}),
                None
            ),
            json!(["basic", 5])
        );
        assert_eq!(
            resolve(Some("auto"), json!({"count":9}), repair),
            json!(["basic", 9])
        );
        assert_eq!(
            resolve(Some("challenge"), json!({"count":"auto"}), repair),
            json!(["challenge", 3])
        );
        for (alias, tier) in [
            ("brief", "basic"),
            ("standard", "intermediate"),
            ("deep", "challenge"),
        ] {
            assert_eq!(
                resolve(Some(alias), json!({"count":5}), repair),
                json!([tier, 5])
            );
        }
    }
}
