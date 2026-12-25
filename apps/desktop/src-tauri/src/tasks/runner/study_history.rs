//! One ranked snapshot per task. The overview and each mapped unit draw from
//! the same history, with prompt limits applied after selecting the unit.
use std::collections::HashSet;

use rusqlite::Connection;
use serde_json::{Map, Value};

use super::PersistedTaskParams;
use crate::error::{AppError, AppResult};
use crate::learning::adaptive::{PracticeRecommendation, recommend};
use crate::learning::mastery::{
    KpMasteryMetric, build_mastery_summary_sorted, collect_scoped_kp_ids,
};
use crate::learning::mistakes::{MistakeListFilter, MistakeView, mistakes_list};
use crate::learning::preview::{PrereqContextSummary, prereq_context_from_metrics};
use crate::skills::executor::{ScopeContext, ScopeSectionItem, expand_section_subtree};

pub(super) struct StudyHistory {
    material_id: Option<String>,
    metrics: Vec<KpMasteryMetric>,
    mistakes: Vec<MistakeView>,
    topics: Vec<String>,
    restricted: bool,
    targeted_practice: bool,
}

impl StudyHistory {
    pub(super) fn practice_recommendation(&self) -> Option<PracticeRecommendation> {
        recommend(&self.metrics)
    }

    pub(super) fn load(
        conn: &Connection,
        scope: &ScopeContext,
        task: &PersistedTaskParams,
    ) -> AppResult<Self> {
        let topics: Vec<_> = task
            .extra_params
            .get("kpIds")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        let selected = task.request.scope_kind == "section"
            || task
                .request
                .section_ids
                .iter()
                .flatten()
                .any(|id| !id.trim().is_empty());
        let mut metrics = build_mastery_summary_sorted(
            conn,
            scope.course_id.as_deref(),
            scope.material_id.as_deref(),
            scope.plan_id.as_deref(),
        )?;

        if !topics.is_empty() {
            let ids: HashSet<_> = topics.iter().map(String::as_str).collect();
            metrics.retain(|m| ids.contains(m.kp_id.as_str()));
        }
        if selected && !metrics.is_empty() {
            // Use only resolved roots. A selected parent covers its descendants,
            // and an explicit list can replace the request's default section.
            let roots: Vec<_> = scope
                .sections
                .iter()
                .flat_map(|item| item.section_ids.iter().cloned())
                .collect();
            let sections: HashSet<_> = expand_section_subtree(conn, &roots)?.into_iter().collect();
            metrics.retain(|m| !m.section_ids.is_disjoint(&sections));
        }
        for m in &mut metrics {
            if m.untested() {
                m.tier = "untested".into();
            }
        }
        let mistakes = mistakes_list(
            conn,
            &MistakeListFilter {
                course_id: if scope.scope_kind == "plan" {
                    None
                } else {
                    scope.course_id.clone()
                },
                material_id: scope.material_id.clone(),
                plan_id: scope.plan_id.clone(),
                status: Some("open".into()),
                ..Default::default()
            },
        )?;
        Ok(Self {
            material_id: scope.material_id.clone(),
            restricted: selected || !topics.is_empty(),
            targeted_practice: task.request.skill_id == "ks.practice.generate"
                && task
                    .extra_params
                    .get("kpIds")
                    .and_then(Value::as_array)
                    .is_some_and(|ids| !ids.is_empty()),
            metrics,
            topics,
            mistakes,
        })
    }

    pub(super) fn needs_unit_filter(&self, scope: &ScopeContext) -> bool {
        // A single virtual unit has no section boundary. Empty learning
        // histories also need no additional reads for individual map items.
        match scope.sections.as_slice() {
            [] => false,
            [only] if only.is_virtual => false,
            _ => !self.metrics.is_empty() || !self.mistakes.is_empty(),
        }
    }

    pub(super) fn attach(
        &self,
        conn: &Connection,
        ctx: &mut Map<String, Value>,
        item: Option<&ScopeSectionItem>,
    ) -> AppResult<PrereqContextSummary> {
        if item.is_none()
            && self.targeted_practice
            && (self.topics.is_empty() || self.metrics.is_empty())
        {
            return Err(AppError::invalid_input(
                "No selected knowledge point is available in this practice scope. Select topics from the current course, materials or sections.",
            ));
        }
        let local: Vec<KpMasteryMetric>;
        let metrics = if let Some(item) = item {
            local = if item.is_virtual || item.section_ids.is_empty() {
                // Materials without a section tree use one virtual unit each.
                let ids: HashSet<_> =
                    collect_scoped_kp_ids(conn, None, Some(&item.material_id), None)?
                        .into_iter()
                        .collect();
                self.metrics
                    .iter()
                    .filter(|m| ids.contains(&m.kp_id))
                    .cloned()
                    .collect()
            } else {
                // A batch ID is synthetic. Its section_ids carry all merged roots.
                let sections: HashSet<_> = expand_section_subtree(conn, &item.section_ids)?
                    .into_iter()
                    .collect();
                self.metrics
                    .iter()
                    .filter(|m| !m.section_ids.is_disjoint(&sections))
                    .cloned()
                    .collect()
            };
            &local
        } else {
            &self.metrics
        };
        let eligible: HashSet<_> = metrics.iter().map(|m| m.kp_id.as_str()).collect();
        if !self.topics.is_empty() {
            // Retrieval reads kpIds directly, before the template sees the summary.
            let ids: Vec<_> = self
                .topics
                .iter()
                .filter(|id| eligible.contains(id.as_str()))
                .collect();
            ctx.insert("kpIds".into(), serde_json::to_value(ids)?);
        }
        let restricted = self.restricted || item.is_some();
        let open: Vec<_> = self
            .mistakes
            .iter()
            .filter(|m| {
                !restricted
                    || m.kp_id
                        .iter()
                        .chain(&m.kp_ids)
                        .any(|id| eligible.contains(id.as_str()))
            })
            .take(20)
            .collect();
        ctx.insert("openMistakes".into(), serde_json::to_value(open)?);
        ctx.insert("masterySummary".into(), serde_json::to_value(metrics)?);
        Ok(
            prereq_context_from_metrics(conn, metrics, self.material_id.as_deref()).unwrap_or_else(|_| PrereqContextSummary {
                knowledge_points: vec![],
                prereq_summary: String::new(),
            }),
        )
    }
}
