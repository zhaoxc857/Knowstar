use std::collections::{HashMap, HashSet, VecDeque};

use chrono::{DateTime, Duration, Local, NaiveDate, TimeZone};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::learning::mastery::{collect_scoped_kp_ids, compute_kp_mastery_for_ids};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlanDailyTaskView {
    pub id: String,
    pub plan_id: String,
    pub plan_title: Option<String>,
    pub course_id: Option<String>,
    pub kp_id: Option<String>,
    pub kp_title: Option<String>,
    pub stage: String,
    pub title: String,
    pub scheduled_date: String,
    pub ord: i64,
    pub completed: bool,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurrence_key: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_plan_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_day: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub completed_day_estimated: bool,
}

const SCHEDULER_BATCH_SIZE: usize = 200;

pub(super) fn local_date_from_millis(ms: i64) -> NaiveDate {
    DateTime::from_timestamp_millis(ms)
        .map(|dt| dt.with_timezone(&Local).date_naive())
        .unwrap_or_else(|| Local::now().date_naive())
}

#[cfg(test)]
fn local_ymd_from_millis(ms: i64) -> String {
    local_date_from_millis(ms).format("%Y-%m-%d").to_string()
}

#[cfg(test)]
fn add_days_ymd(base_ms: i64, offset_days: i64) -> String {
    let base = local_date_from_millis(base_ms);
    let target = base + Duration::days(offset_days);
    target.format("%Y-%m-%d").to_string()
}

fn local_end_of_day_millis(date: NaiveDate) -> i64 {
    if let Some(next_day) = date.succ_opt()
        && let Some(naive_midnight) = next_day.and_hms_opt(0, 0, 0)
        && let Some(local_midnight) = Local.from_local_datetime(&naive_midnight).earliest()
    {
        return local_midnight.timestamp_millis() - 1;
    }
    now_millis()
}

#[derive(Debug, Clone, Copy)]
struct FsrsDueInfo {
    earliest_due_at: i64,
    due_today_count: i64,
}

pub(super) struct KpPrereqGraph {
    pub(super) prereqs: HashMap<String, Vec<String>>,
    depths: HashMap<String, usize>,
}

pub(super) fn compute_kp_prereqs_and_depths(
    conn: &Connection,
    kp_ids: &[String],
) -> AppResult<KpPrereqGraph> {
    let kp_set: HashSet<String> = kp_ids.iter().cloned().collect();
    let mut prereqs: HashMap<String, Vec<String>> = HashMap::new();

    for batch in kp_ids.chunks(SCHEDULER_BATCH_SIZE) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let bind: Vec<SqlValue> = batch.iter().cloned().map(SqlValue::Text).collect();
        let sql = format!(
            "SELECT kp_id, prereq_kp_id
             FROM knowledge_point_prereq
             WHERE kp_id IN ({placeholders})"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (kp, pre) = row?;
            if kp != pre && kp_set.contains(&kp) && kp_set.contains(&pre) {
                prereqs.entry(kp).or_default().push(pre);
            }
        }
    }

    fn dfs(
        node: &str,
        prereqs: &HashMap<String, Vec<String>>,
        memo: &mut HashMap<String, usize>,
        visiting: &mut HashSet<String>,
    ) -> usize {
        if let Some(&d) = memo.get(node) {
            return d;
        }
        if !visiting.insert(node.to_string()) {
            return 0;
        }
        let max_pre = prereqs
            .get(node)
            .map(|list| {
                list.iter()
                    .map(|p| dfs(p, prereqs, memo, visiting) + 1)
                    .max()
                    .unwrap_or(0)
            })
            .unwrap_or(0);
        visiting.remove(node);
        memo.insert(node.to_string(), max_pre);
        max_pre
    }

    let mut memo = HashMap::new();
    let mut visiting = HashSet::new();
    for id in kp_ids {
        dfs(id, &prereqs, &mut memo, &mut visiting);
    }
    Ok(KpPrereqGraph {
        prereqs,
        depths: memo,
    })
}

fn query_kp_fsrs_due_info(
    conn: &Connection,
    kp_ids: &[String],
    end_of_today_ms: i64,
) -> AppResult<HashMap<String, FsrsDueInfo>> {
    if kp_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let mut out = HashMap::new();
    for batch in kp_ids.chunks(SCHEDULER_BATCH_SIZE) {
        let placeholders_shifted = (0..batch.len())
            .map(|idx| format!("?{}", idx + 2))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT COALESCE(rc.kp_id, fc.kp_id) AS effective_kp_id,
                    MIN(rc.due_at),
                    SUM(CASE WHEN rc.due_at <= ?1 THEN 1 ELSE 0 END)
             FROM review_card rc
             JOIN course c ON c.id = rc.course_id
             LEFT JOIN flashcard fc ON fc.id = rc.flashcard_id
             LEFT JOIN knowledge_point kp_raw ON kp_raw.id = COALESCE(rc.kp_id, fc.kp_id)
             LEFT JOIN material km ON km.id = kp_raw.material_id
             WHERE COALESCE(rc.kp_id, fc.kp_id) IN ({placeholders_shifted})
               AND rc.deleted_at IS NULL
               AND c.deleted_at IS NULL AND c.is_implicit <> 2
               AND (rc.flashcard_id IS NULL OR fc.deleted_at IS NULL)
               AND (kp_raw.id IS NULL OR (kp_raw.deleted_at IS NULL AND (kp_raw.material_id IS NULL OR km.deleted_at IS NULL)))
             GROUP BY COALESCE(rc.kp_id, fc.kp_id)"
        );
        let mut bind = Vec::with_capacity(batch.len() + 1);
        bind.push(SqlValue::Integer(end_of_today_ms));
        for id in batch {
            bind.push(SqlValue::Text(id.clone()));
        }
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<i64>>(2)?.unwrap_or(0),
            ))
        })?;
        for row in rows {
            let (kp_id, earliest_due_at, due_today_count) = row?;
            out.insert(
                kp_id,
                FsrsDueInfo {
                    earliest_due_at,
                    due_today_count,
                },
            );
        }
    }
    Ok(out)
}

struct DraftDailyItem {
    course_id: Option<String>,
    kp_id: Option<String>,
    stage: &'static str,
    title: String,
    day_offset: usize,
    is_fsrs_due: bool,
    fsrs_earliest_due_at: Option<i64>,
    kp_depth: usize,
    kp_order: usize,
}

fn stage_order_weight(stage: &str) -> usize {
    match stage {
        "preview" => 0,
        "learn" => 1,
        "practice" => 2,
        "mistakes" => 3,
        "review" => 4,
        _ => 2,
    }
}

fn order_day_items_interleaved(items: Vec<DraftDailyItem>) -> Vec<DraftDailyItem> {
    let mut fsrs_due: Vec<DraftDailyItem> = Vec::new();
    let mut practice_mistakes: Vec<DraftDailyItem> = Vec::new();
    let mut acquisition: Vec<DraftDailyItem> = Vec::new();
    let mut spaced_review: Vec<DraftDailyItem> = Vec::new();

    for item in items {
        if item.is_fsrs_due {
            fsrs_due.push(item);
        } else {
            match item.stage {
                "practice" | "mistakes" => practice_mistakes.push(item),
                "preview" | "learn" => acquisition.push(item),
                _ => spaced_review.push(item),
            }
        }
    }

    fsrs_due.sort_by(|a, b| {
        a.fsrs_earliest_due_at
            .unwrap_or(i64::MAX)
            .cmp(&b.fsrs_earliest_due_at.unwrap_or(i64::MAX))
            .then_with(|| a.kp_depth.cmp(&b.kp_depth))
            .then_with(|| a.kp_order.cmp(&b.kp_order))
    });
    practice_mistakes.sort_by(|a, b| {
        a.kp_depth
            .cmp(&b.kp_depth)
            .then_with(|| a.kp_order.cmp(&b.kp_order))
            .then_with(|| stage_order_weight(a.stage).cmp(&stage_order_weight(b.stage)))
    });
    acquisition.sort_by(|a, b| {
        a.kp_depth
            .cmp(&b.kp_depth)
            .then_with(|| a.kp_order.cmp(&b.kp_order))
            .then_with(|| stage_order_weight(a.stage).cmp(&stage_order_weight(b.stage)))
    });
    spaced_review.sort_by(|a, b| {
        a.kp_depth
            .cmp(&b.kp_depth)
            .then_with(|| a.kp_order.cmp(&b.kp_order))
    });

    let mut pending_acq_by_kp: HashMap<String, usize> = HashMap::new();
    for item in &acquisition {
        if let Some(ref kid) = item.kp_id {
            *pending_acq_by_kp.entry(kid.clone()).or_insert(0) += 1;
        }
    }
    let mut pending_prac_by_kp: HashMap<String, usize> = HashMap::new();
    for item in &practice_mistakes {
        if let Some(ref kid) = item.kp_id {
            *pending_prac_by_kp.entry(kid.clone()).or_insert(0) += 1;
        }
    }

    let mut prac_q: VecDeque<DraftDailyItem> = practice_mistakes.into();
    let mut acq_q: VecDeque<DraftDailyItem> = acquisition.into();
    let mut rev_q: VecDeque<DraftDailyItem> = spaced_review.into();

    let mut out = Vec::with_capacity(fsrs_due.len() + prac_q.len() + acq_q.len() + rev_q.len());
    // 1. Prioritize overdue / due-today FSRS review cards at the front of the day's queue.
    out.extend(fsrs_due);

    // 2. Round-robin interleave practice/mistakes, new acquisition (preview/learn), and spaced reviews
    //    while preserving intra-KP ordering (preview -> learn -> practice -> mistakes -> review).
    while !prac_q.is_empty() || !acq_q.is_empty() || !rev_q.is_empty() {
        let mut progressed = false;

        if let Some(pos) = prac_q.iter().position(|it| {
            let acq_done = it
                .kp_id
                .as_ref()
                .map(|k| pending_acq_by_kp.get(k).copied().unwrap_or(0) == 0)
                .unwrap_or(true);
            if !acq_done {
                return false;
            }
            if it.stage == "mistakes"
                && let Some(ref kid) = it.kp_id
            {
                let has_pending_practice = prac_q
                    .iter()
                    .any(|o| o.stage == "practice" && o.kp_id.as_deref() == Some(kid.as_str()));
                return !has_pending_practice;
            }
            true
        }) {
            let item = prac_q.remove(pos).unwrap();
            if let Some(ref kid) = item.kp_id
                && let Some(cnt) = pending_prac_by_kp.get_mut(kid)
            {
                *cnt = cnt.saturating_sub(1);
            }
            out.push(item);
            progressed = true;
        }

        if let Some(item) = acq_q.pop_front() {
            if let Some(ref kid) = item.kp_id
                && let Some(cnt) = pending_acq_by_kp.get_mut(kid)
            {
                *cnt = cnt.saturating_sub(1);
            }
            out.push(item);
            progressed = true;
        }

        if let Some(pos) = rev_q.iter().position(|it| {
            it.kp_id
                .as_ref()
                .map(|k| {
                    pending_acq_by_kp.get(k).copied().unwrap_or(0) == 0
                        && pending_prac_by_kp.get(k).copied().unwrap_or(0) == 0
                })
                .unwrap_or(true)
        }) {
            let item = rev_q.remove(pos).unwrap();
            out.push(item);
            progressed = true;
        }

        if !progressed {
            if let Some(item) = acq_q.pop_front() {
                if let Some(ref kid) = item.kp_id
                    && let Some(cnt) = pending_acq_by_kp.get_mut(kid)
                {
                    *cnt = cnt.saturating_sub(1);
                }
                out.push(item);
            } else if let Some(item) = prac_q.pop_front() {
                if let Some(ref kid) = item.kp_id
                    && let Some(cnt) = pending_prac_by_kp.get_mut(kid)
                {
                    *cnt = cnt.saturating_sub(1);
                }
                out.push(item);
            } else if let Some(item) = rev_q.pop_front() {
                out.push(item);
            }
        }
    }

    out
}

pub(super) fn resolve_schedule_is_zh(conn: &Connection, locale: Option<&str>) -> AppResult<bool> {
    if let Some(raw) = locale.map(str::trim).filter(|s| !s.is_empty()) {
        let lower = raw.to_ascii_lowercase();
        if lower.starts_with("zh") {
            return Ok(true);
        }
        if lower.starts_with("en") {
            return Ok(false);
        }
        return Err(AppError::invalid_input(format!(
            "Unsupported locale for schedule generation: {raw}"
        )));
    }
    let app_settings = crate::settings::get_settings(conn)?;
    Ok(app_settings.ui_lang.to_ascii_lowercase().starts_with("zh"))
}

pub(super) fn localized_stage_prefix(stage: &str, is_zh: bool) -> &'static str {
    if is_zh {
        match stage {
            "preview" => "预习：",
            "learn" => "正式学习：",
            "practice" => "课后练习：",
            "mistakes" => "错题集：",
            "review" => "复习：",
            _ => "学习：",
        }
    } else {
        match stage {
            "preview" => "Preview: ",
            "learn" => "Learn: ",
            "practice" => "Practice: ",
            "mistakes" => "Mistakes: ",
            "review" => "Review: ",
            _ => "Study: ",
        }
    }
}

fn strip_known_stage_prefix(title: &str) -> &str {
    const PREFIXES: &[&str] = &[
        "Preview: ",
        "Learn: ",
        "Practice: ",
        "Mistakes: ",
        "Review: ",
        "Study: ",
        "预习：",
        "正式学习：",
        "课后练习：",
        "错题集：",
        "复习：",
        "学习：",
        "预习:",
        "正式学习:",
        "课后练习:",
        "错题集:",
        "复习:",
        "学习:",
    ];
    let trimmed = title.trim();
    for prefix in PREFIXES {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return rest.trim();
        }
    }
    trimmed
}

fn interleave_kps_by_course<'a>(
    sorted_kps: Vec<&'a crate::learning::mastery::KpMasteryMetric>,
    depths: &HashMap<String, usize>,
    kp_course_map: &HashMap<String, String>,
    fallback_course_id: Option<&str>,
) -> Vec<&'a crate::learning::mastery::KpMasteryMetric> {
    if sorted_kps.len() <= 1 {
        return sorted_kps;
    }

    let mut interleaved = Vec::with_capacity(sorted_kps.len());
    let mut bucket_start = 0usize;

    while bucket_start < sorted_kps.len() {
        let first = sorted_kps[bucket_start];
        let bucket_depth = depths.get(&first.kp_id).copied().unwrap_or(0);
        let bucket_tier = first.schedule_tier();

        let mut bucket_end = bucket_start + 1;
        while bucket_end < sorted_kps.len() {
            let item = sorted_kps[bucket_end];
            let d = depths.get(&item.kp_id).copied().unwrap_or(0);
            if d != bucket_depth
                || item.schedule_tier() != bucket_tier
                || item.study_priority() != first.study_priority()
            {
                break;
            }
            bucket_end += 1;
        }

        let bucket = &sorted_kps[bucket_start..bucket_end];
        if bucket.len() <= 1 {
            interleaved.extend_from_slice(bucket);
        } else {
            let mut course_order: Vec<&str> = Vec::new();
            let mut per_course: HashMap<
                &str,
                VecDeque<&'a crate::learning::mastery::KpMasteryMetric>,
            > = HashMap::new();
            for &kp in bucket {
                let cid = kp_course_map
                    .get(&kp.kp_id)
                    .map(String::as_str)
                    .or(fallback_course_id)
                    .unwrap_or("");
                if !per_course.contains_key(cid) {
                    course_order.push(cid);
                }
                per_course.entry(cid).or_default().push_back(kp);
            }

            if course_order.len() <= 1 {
                interleaved.extend_from_slice(bucket);
            } else {
                let mut remaining = bucket.len();
                while remaining > 0 {
                    for &cid in &course_order {
                        if let Some(queue) = per_course.get_mut(cid)
                            && let Some(kp) = queue.pop_front()
                        {
                            interleaved.push(kp);
                            remaining -= 1;
                        }
                    }
                }
            }
        }

        bucket_start = bucket_end;
    }

    interleaved
}

pub fn plan_generate_schedule(
    conn: &mut Connection,
    plan_id: &str,
) -> AppResult<Vec<PlanDailyTaskView>> {
    plan_generate_schedule_with_locale(conn, plan_id, None)
}

pub fn plan_generate_schedule_with_locale(
    conn: &mut Connection,
    plan_id: &str,
    locale: Option<&str>,
) -> AppResult<Vec<PlanDailyTaskView>> {
    let trimmed = plan_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("planId cannot be empty"));
    }
    let is_zh = resolve_schedule_is_zh(conn, locale)?;

    let plan_row: Option<(String, Option<i64>, Option<String>)> = conn
        .query_row(
            "SELECT title, deadline, course_id
             FROM study_plan
             WHERE id = ?1 AND deleted_at IS NULL",
            [trimmed],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let (plan_title, deadline_ms, plan_course_id) =
        plan_row.ok_or_else(|| AppError::plan_not_found(trimmed))?;

    let now = now_millis();
    let today_date = Local::now().date_naive();
    let today_ymd = today_date.format("%Y-%m-%d").to_string();
    let end_of_today_ms = local_end_of_day_millis(today_date);
    let end_date = deadline_ms
        .map(local_date_from_millis)
        .unwrap_or_else(|| today_date + Duration::days(6));
    // If deadline is already past/today, compress into 1 day (today); otherwise up to 90 days.
    let total_days = ((end_date - today_date).num_days() + 1).clamp(1, 90) as usize;
    let last_day = total_days - 1;

    let kp_ids = collect_scoped_kp_ids(conn, plan_course_id.as_deref(), None, Some(trimmed))?;
    let mut drafts: Vec<DraftDailyItem> = Vec::new();
    let is_kp_mode = !kp_ids.is_empty();

    if is_kp_mode {
        let metrics = compute_kp_mastery_for_ids(conn, &kp_ids, now)?;
        let KpPrereqGraph {
            prereqs: prereq_map,
            depths,
        } = compute_kp_prereqs_and_depths(conn, &kp_ids)?;
        let fsrs_due_map = query_kp_fsrs_due_info(conn, &kp_ids, end_of_today_ms)?;

        let kp_course_map: HashMap<String, String> = metrics
            .values()
            .map(|m| (m.kp_id.clone(), m.course_id.clone()))
            .collect();

        let mut sorted_kps: Vec<&crate::learning::mastery::KpMasteryMetric> =
            metrics.values().collect();
        sorted_kps.sort_by(|a, b| {
            let da = depths.get(&a.kp_id).copied().unwrap_or(0);
            let db = depths.get(&b.kp_id).copied().unwrap_or(0);
            da.cmp(&db)
                .then_with(|| a.study_priority().cmp(&b.study_priority()))
                .then_with(|| {
                    a.mastery_score
                        .partial_cmp(&b.mastery_score)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| b.importance.cmp(&a.importance))
                .then_with(|| a.title.cmp(&b.title))
                .then_with(|| a.kp_id.cmp(&b.kp_id))
        });
        let sorted_kps = interleave_kps_by_course(
            sorted_kps,
            &depths,
            &kp_course_map,
            plan_course_id.as_deref(),
        );

        let active_kp_total = sorted_kps
            .iter()
            .filter(|kp| kp.schedule_tier() != "mastered")
            .count()
            .max(1);
        let intro_span = if total_days <= 1 {
            0
        } else if total_days == 2 {
            1
        } else {
            (total_days - 2).max(1)
        };
        let review_gap = (total_days / 3).clamp(1, 3);

        let mut kp_ready_day: HashMap<String, usize> = HashMap::new();
        let mut active_idx = 0usize;
        let mut deferred_mastered_idx = 0usize;

        for (kp_order, kp) in sorted_kps.into_iter().enumerate() {
            let cid = kp_course_map
                .get(&kp.kp_id)
                .cloned()
                .or_else(|| plan_course_id.clone());
            let depth = depths.get(&kp.kp_id).copied().unwrap_or(0);
            let fsrs_info = fsrs_due_map.get(&kp.kp_id).copied();

            let prereq_min_day = prereq_map
                .get(&kp.kp_id)
                .and_then(|pres| pres.iter().filter_map(|p| kp_ready_day.get(p).copied()).max())
                .map(|pre_day| {
                    if total_days > 1 {
                        (pre_day + 1).min(last_day)
                    } else {
                        0
                    }
                })
                .unwrap_or(0);

            let stages: Vec<&'static str> = match kp.schedule_tier() {
                "weak" => {
                    let mut s = vec!["preview", "learn", "practice"];
                    if kp.open_mistake_count > 0 {
                        s.push("mistakes");
                    }
                    s.push("review");
                    s
                }
                "learning" => {
                    let mut s = vec!["practice"];
                    if kp.open_mistake_count > 0 {
                        s.push("mistakes");
                    }
                    s.push("review");
                    s
                }
                _ => vec!["review"],
            };

            let (start_day, learn_day, practice_day, mistakes_day, last_active_day) =
                match kp.schedule_tier() {
                    "weak" => {
                        let base = if intro_span == 0 {
                            0
                        } else {
                            (active_idx * intro_span) / active_kp_total
                        };
                        active_idx += 1;
                        let start = base.max(prereq_min_day).min(last_day);
                        let learn = start;
                        let prac = (learn + usize::from(total_days > 1)).min(last_day);
                        let mis = (prac + usize::from(total_days >= 5)).min(last_day);
                        kp_ready_day.insert(kp.kp_id.clone(), learn);
                        (start, learn, prac, mis, if kp.open_mistake_count > 0 { mis } else { prac })
                    }
                    "learning" => {
                        let base = if intro_span == 0 {
                            0
                        } else {
                            (active_idx * intro_span) / active_kp_total
                        };
                        active_idx += 1;
                        let prac = base.max(prereq_min_day).min(last_day);
                        let mis = (prac + usize::from(total_days >= 4)).min(last_day);
                        // Already past initial acquisition, so dependents aren't blocked by learning KPs.
                        kp_ready_day.insert(kp.kp_id.clone(), 0);
                        (prac, prac, prac, mis, if kp.open_mistake_count > 0 { mis } else { prac })
                    }
                    _ => {
                        kp_ready_day.insert(kp.kp_id.clone(), 0);
                        (0, 0, 0, 0, 0)
                    }
                };

            for stage in stages {
                let stage_prefix = localized_stage_prefix(stage, is_zh);
                let (day_offset, is_fsrs_due, fsrs_earliest_due_at) = match stage {
                    "preview" => (start_day, false, None),
                    "learn" => (learn_day, false, None),
                    "practice" => (practice_day, false, None),
                    "mistakes" => (mistakes_day, false, None),
                    "review" => {
                        if let Some(info) = fsrs_info {
                            if info.due_today_count > 0 {
                                // Overdue or due-today FSRS review cards are pinned immediately to Day 0.
                                (0, true, Some(info.earliest_due_at))
                            } else {
                                let due_days =
                                    (local_date_from_millis(info.earliest_due_at) - today_date)
                                        .num_days();
                                if due_days >= 0 && (due_days as usize) < total_days {
                                    (due_days as usize, true, Some(info.earliest_due_at))
                                } else if kp.schedule_tier() == "mastered" {
                                    let d = if total_days <= 1 {
                                        0
                                    } else {
                                        let half = total_days / 2;
                                        let span = (total_days - half).max(1);
                                        let offset = half + (deferred_mastered_idx % span);
                                        deferred_mastered_idx += 1;
                                        offset.min(last_day)
                                    };
                                    (d, false, Some(info.earliest_due_at))
                                } else {
                                    ((last_active_day + review_gap).min(last_day), false, Some(info.earliest_due_at))
                                }
                            }
                        } else if kp.schedule_tier() == "mastered" {
                            let d = if total_days <= 1 {
                                0
                            } else {
                                let half = total_days / 2;
                                let span = (total_days - half).max(1);
                                let offset = half + (deferred_mastered_idx % span);
                                deferred_mastered_idx += 1;
                                offset.min(last_day)
                            };
                            (d, false, None)
                        } else {
                            ((last_active_day + review_gap).min(last_day), false, None)
                        }
                    }
                    _ => (practice_day, false, None),
                };

                drafts.push(DraftDailyItem {
                    course_id: cid.clone(),
                    kp_id: Some(kp.kp_id.clone()),
                    stage,
                    title: format!("{stage_prefix}{}", kp.title),
                    day_offset,
                    is_fsrs_due,
                    fsrs_earliest_due_at,
                    kp_depth: depth,
                    kp_order,
                });
            }
        }
    } else {
        // Fallback when KPs haven't been extracted yet: schedule 5 stages over linked materials or plan title.
        let mut stmt = conn.prepare(
            "SELECT m.id, m.course_id, m.title
             FROM plan_material pm
             JOIN material m ON m.id = pm.material_id
             WHERE pm.plan_id = ?1 AND m.deleted_at IS NULL
             ORDER BY pm.ord ASC, m.created_at ASC",
        )?;
        let mats: Vec<(String, String, String)> = stmt
            .query_map([trimmed], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;

        let has_explicit_plan_materials: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM plan_material WHERE plan_id = ?1)",
                [trimmed],
                |r| r.get::<_, i64>(0),
            )
            .map(|v| v != 0)?;

        let targets: Vec<(Option<String>, String)> = if !mats.is_empty() {
            mats.into_iter()
                .map(|(_, cid, title)| (Some(cid), title))
                .collect()
        } else if plan_course_id.is_some() && !has_explicit_plan_materials {
            vec![(plan_course_id.clone(), plan_title.clone())]
        } else {
            Vec::new()
        };

        for (target_idx, (cid, label)) in targets.into_iter().enumerate() {
            for stage in ["preview", "learn", "practice", "mistakes", "review"] {
                let stage_prefix = localized_stage_prefix(stage, is_zh);
                drafts.push(DraftDailyItem {
                    course_id: cid.clone(),
                    kp_id: None,
                    stage,
                    title: format!("{stage_prefix}{label}"),
                    day_offset: 0,
                    is_fsrs_due: false,
                    fsrs_earliest_due_at: None,
                    kp_depth: 0,
                    kp_order: target_idx,
                });
            }
        }
    }

    let tx = conn.transaction()?;
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM rs_course_policy p WHERE p.owner_plan_id=?1
           OR p.course_id=(SELECT course_id FROM study_plan WHERE id=?1)
           OR p.course_id IN (SELECT m.course_id FROM plan_material pm
                              JOIN material m ON m.id=pm.material_id WHERE pm.plan_id=?1 AND m.deleted_at IS NULL)
           OR p.course_id IN (SELECT course_id FROM plan_daily_task WHERE plan_id=?1 AND deleted_at IS NULL))
         OR EXISTS(SELECT 1 FROM rs_task_slot s JOIN plan_daily_task t ON t.id=s.task_id
                   WHERE t.plan_id=?1 AND t.deleted_at IS NULL)",[trimmed],|r|r.get::<_,bool>(0))?{
        return Err(super::guide::conflict());
    }
    tx.execute(
        "UPDATE plan_daily_task
         SET deleted_at = ?1, updated_at = ?1
         WHERE plan_id = ?2 AND completed = 0 AND deleted_at IS NULL",
        params![now, trimmed],
    )?;

    let mut completed_kp_stages: HashSet<(String, String)> = HashSet::new();
    let mut completed_title_stages: HashSet<(String, String)> = HashSet::new();
    {
        let mut stmt = tx.prepare(
            "SELECT kp_id, stage, title, scheduled_date
             FROM plan_daily_task
             WHERE plan_id = ?1 AND completed = 1 AND deleted_at IS NULL",
        )?;
        let rows = stmt.query_map([trimmed], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        for row in rows {
            let (kp_id_opt, stage, title, sched_date) = row?;
            let is_one_shot = matches!(stage.as_str(), "preview" | "learn");
            if !is_one_shot && sched_date.as_str() < today_ymd.as_str() {
                continue;
            }
            if let Some(kid) = kp_id_opt {
                completed_kp_stages.insert((kid, stage));
            } else {
                completed_title_stages
                    .insert((strip_known_stage_prefix(&title).to_string(), stage));
            }
        }
    }

    let remaining_drafts: Vec<DraftDailyItem> = drafts
        .into_iter()
        .filter(|item| {
            if let Some(ref kid) = item.kp_id {
                !completed_kp_stages.contains(&(kid.clone(), item.stage.to_string()))
            } else {
                !completed_title_stages.contains(&(
                    strip_known_stage_prefix(&item.title).to_string(),
                    item.stage.to_string(),
                ))
            }
        })
        .collect();

    let mut by_day: Vec<Vec<DraftDailyItem>> = (0..total_days).map(|_| Vec::new()).collect();
    if is_kp_mode {
        for item in remaining_drafts {
            let d = item.day_offset.min(last_day);
            by_day[d].push(item);
        }
    } else {
        let mut fallback = remaining_drafts;
        fallback.sort_by(|a, b| {
            stage_order_weight(a.stage)
                .cmp(&stage_order_weight(b.stage))
                .then_with(|| a.kp_order.cmp(&b.kp_order))
        });
        let total_items = fallback.len().max(1);
        for (idx, item) in fallback.into_iter().enumerate() {
            let d = ((idx * total_days) / total_items).min(last_day);
            by_day[d].push(item);
        }
    }

    for (day_offset, day_items) in by_day.into_iter().enumerate() {
        if day_items.is_empty() {
            continue;
        }
        let ordered = if is_kp_mode {
            order_day_items_interleaved(day_items)
        } else {
            day_items
        };
        let scheduled_date = (today_date + Duration::days(day_offset as i64))
            .format("%Y-%m-%d")
            .to_string();
        for (ord_idx, item) in ordered.into_iter().enumerate() {
            let task_id = Uuid::now_v7().to_string();
            tx.execute(
                "INSERT INTO plan_daily_task (
                    id, plan_id, course_id, kp_id, stage, title,
                    scheduled_date, ord, completed, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9, ?9)",
                params![
                    &task_id,
                    trimmed,
                    &item.course_id,
                    &item.kp_id,
                    item.stage,
                    &item.title,
                    &scheduled_date,
                    ord_idx as i64,
                    now,
                ],
            )?;
        }
    }

    tx.commit()?;
    plan_daily_tasks_list(conn, trimmed)
}

pub fn plan_daily_tasks_list(
    conn: &Connection,
    plan_id: &str,
) -> AppResult<Vec<PlanDailyTaskView>> {
    let trimmed = plan_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("planId cannot be empty"));
    }

    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM study_plan WHERE id = ?1 AND deleted_at IS NULL)",
            [trimmed],
            |r| r.get::<_, i64>(0),
        )
        .map(|v| v != 0)?;
    if !exists {
        return Err(AppError::plan_not_found(trimmed));
    }

    let sql = format!(
        "{PLAN_DAILY_TASK_SELECT_PREFIX}
           AND t.plan_id = ?1
         ORDER BY t.scheduled_date ASC, t.ord ASC, t.created_at ASC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([trimmed], map_plan_daily_task_row)?;

    let mut visible = rows.collect::<Result<Vec<_>, _>>()?;
    add_sources(conn, &mut visible)?;
    Ok(visible)
}

pub(super) const PLAN_DAILY_TASK_SELECT_PREFIX: &str =
    "SELECT t.id, t.plan_id, sp.title, t.course_id, t.kp_id, kp.title,
            t.stage, t.title, t.scheduled_date, t.ord, t.completed,
            t.created_at, t.updated_at, sl.minutes, sl.manual, sl.occurrence_key,
            sl.completed_day, sl.completed_day_estimated, sl.start_minute, sl.material_id,
            EXISTS(SELECT 1 FROM rs_day_budget b, json_each(b.allocations_json) a
                   WHERE b.day=t.scheduled_date AND a.key=t.course_id
                     AND json_extract(a.value,'$.lockedMinutes') IS NOT NULL),
            coalesce(sm.course_id<>t.course_id,0) AS moved_history
     FROM plan_daily_task t
     JOIN study_plan sp ON sp.id = t.plan_id
     LEFT JOIN course sc ON sc.id = sp.course_id
     LEFT JOIN course c ON c.id = t.course_id
     LEFT JOIN knowledge_point kp ON kp.id = t.kp_id AND kp.deleted_at IS NULL
     LEFT JOIN knowledge_point kp_raw ON kp_raw.id = t.kp_id
     LEFT JOIN material km ON km.id = kp_raw.material_id
     LEFT JOIN rs_task_slot sl ON sl.task_id=t.id
     LEFT JOIN material sm ON sm.id=sl.material_id
     LEFT JOIN course destination ON destination.id=sm.course_id
     WHERE t.deleted_at IS NULL
       AND (sl.material_id IS NULL OR (
            sm.deleted_at IS NULL AND destination.deleted_at IS NULL AND destination.is_implicit<>2
            AND (sm.course_id=t.course_id OR (
                t.completed=1 AND sl.completed_day IS NOT NULL
                AND (t.kp_id IS NULL OR kp_raw.course_id=sm.course_id)
                AND (sp.course_id=sm.course_id OR EXISTS(
                    SELECT 1 FROM plan_material pm WHERE pm.plan_id=sp.id AND pm.material_id=sm.id
                ))
            ))
       ))
       AND sp.deleted_at IS NULL
       AND (sp.course_id IS NULL OR sc.deleted_at IS NULL AND sc.is_implicit <> 2)
       AND (t.completed=1 OR sl.task_id IS NULL OR (
           sp.course_id=t.course_id AND NOT EXISTS(SELECT 1 FROM plan_material WHERE plan_id=sp.id)
           OR EXISTS(SELECT 1 FROM plan_material pm JOIN material m ON m.id=pm.material_id
                     WHERE pm.plan_id=sp.id AND m.deleted_at IS NULL AND m.course_id=t.course_id
                       AND m.id=coalesce(sl.material_id,kp_raw.material_id,m.id))
       ))
       AND (t.course_id IS NULL OR c.deleted_at IS NULL AND c.is_implicit <> 2)
       AND (kp_raw.id IS NULL OR (kp_raw.deleted_at IS NULL AND (kp_raw.material_id IS NULL OR km.deleted_at IS NULL)))";

pub(super) fn map_plan_daily_task_row(
    r: &rusqlite::Row<'_>,
) -> rusqlite::Result<PlanDailyTaskView> {
    Ok(PlanDailyTaskView {
        id: r.get(0)?,
        plan_id: r.get(1)?,
        plan_title: r.get(2)?,
        course_id: r.get(3)?,
        kp_id: r.get(4)?,
        kp_title: r.get(5)?,
        stage: r.get(6)?,
        title: r.get(7)?,
        scheduled_date: r.get(8)?,
        ord: r.get(9)?,
        completed: r.get::<_, i64>(10)? != 0,
        created_at: r.get(11)?,
        updated_at: r.get(12)?,
        minutes: r.get(13)?,
        locked: match r.get::<_, Option<bool>>(14)? {
            Some(m) => Some(m || r.get::<_, bool>(20)?),
            None => None,
        },
        occurrence_key: r.get(15)?,
        source_plan_ids: Vec::new(),
        completed_day: r.get(16)?,
        completed_day_estimated: r.get::<_, Option<bool>>(17)?.unwrap_or(false),
    })
}

fn add_sources(conn: &Connection, rows: &mut [PlanDailyTaskView]) -> AppResult<()> {
    let keys: HashSet<_> = rows
        .iter()
        .filter_map(|r| r.occurrence_key.as_deref())
        .collect();
    if keys.is_empty() {
        return Ok(());
    }
    let mut stmt=conn.prepare(&format!(
        "SELECT occurrence_key,plan_id FROM ({PLAN_DAILY_TASK_SELECT_PREFIX}
         AND sl.occurrence_key IN (SELECT value FROM json_each(?))) GROUP BY occurrence_key,plan_id ORDER BY plan_id"
    ))?;
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    let mut cursor = stmt.query([serde_json::to_string(&keys)?])?;
    while let Some(r) = cursor.next()? {
        map.entry(r.get(0)?).or_default().push(r.get(1)?);
    }
    for row in rows {
        if let Some(ids) = row.occurrence_key.as_ref().and_then(|k| map.get(k)) {
            row.source_plan_ids = ids.clone();
        }
    }
    Ok(())
}

pub(super) fn sync_completion(
    conn: &Connection,
    key: Option<&str>,
    id: Option<&str>,
    completed: bool,
    now: i64,
) -> AppResult<()> {
    let date = completed.then(|| local_date_from_millis(now).to_string());
    let sql = format!(
        "{PLAN_DAILY_TASK_SELECT_PREFIX}
       AND ((?1 IS NOT NULL AND sl.occurrence_key=?1) OR (?1 IS NULL AND t.id=?2))
       AND t.completed<>?3"
    );
    let ids = conn
        .prepare(&sql)?
        .query_map(params![key, id, completed], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, bool>("moved_history")?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    // A moved material's completed record belongs to its historical
    // course. Undo would create a pending task outside that course.
    if ids.iter().any(|(_, moved)| *moved) {
        return Err(super::guide::conflict());
    }
    for (task, _) in &ids {
        conn.execute(
            "UPDATE plan_daily_task SET completed=?,updated_at=? WHERE id=?",
            params![completed, now, task],
        )?;
        conn.execute("UPDATE rs_task_slot SET completed_day=?,completed_day_estimated=0,version=? WHERE task_id=?",
           params![date,Uuid::new_v4().to_string(),task])?;
    }
    if let Some((task, _)) = ids.first() {
        crate::learning_activity::events::task(conn, task, completed, now);
    }
    Ok(())
}

pub fn plan_daily_task_update_status(
    conn: &Connection,
    task_id: &str,
    completed: bool,
) -> AppResult<PlanDailyTaskView> {
    let id = task_id.trim();
    if id.is_empty() {
        return Err(AppError::invalid_input("taskId cannot be empty"));
    }
    let tx = conn.unchecked_transaction()?;
    let sql = format!("{PLAN_DAILY_TASK_SELECT_PREFIX} AND t.id=?1");
    let before = tx
        .query_row(&sql, [id], map_plan_daily_task_row)
        .optional()?
        .ok_or_else(|| AppError::plan_task_not_found(id))?;
    sync_completion(
        &tx,
        before.occurrence_key.as_deref(),
        Some(id),
        completed,
        now_millis(),
    )?;
    let mut row = tx.query_row(&sql, [id], map_plan_daily_task_row)?;
    add_sources(&tx, std::slice::from_mut(&mut row))?;
    tx.commit()?;
    Ok(row)
}

pub fn home_today_tasks(
    conn: &Connection,
    date_ymd: Option<&str>,
) -> AppResult<Vec<PlanDailyTaskView>> {
    let today = date_ymd
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| Local::now().date_naive().format("%Y-%m-%d").to_string());

    let sql = format!(
        "{PLAN_DAILY_TASK_SELECT_PREFIX}
           AND (t.scheduled_date = ?1 OR (t.scheduled_date < ?1 AND t.completed = 0))
           AND (t.completed=1 OR NOT EXISTS (
                SELECT 1 FROM rs_course_policy p WHERE p.course_id=t.course_id AND p.mode='free'))
         ORDER BY t.completed ASC, t.scheduled_date ASC, t.ord ASC, t.created_at ASC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([&today], map_plan_daily_task_row)?;

    let mut visible = rows.collect::<Result<Vec<_>, _>>()?;
    let mut seen = HashSet::new();
    visible.retain(|r| {
        r.occurrence_key
            .as_ref()
            .is_none_or(|key| seen.insert(key.clone()))
    });
    add_sources(conn, &mut visible)?;
    Ok(visible)
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::db::open_db;
    use crate::materials::{StudyPlanInput, course_create, course_delete, material_delete, plan_delete, plan_upsert};

    #[test]
    fn completed_history_is_read_only_across_a_valid_material_move() -> AppResult<()> {
        let db = crate::learning::guide::tests::fixture()?;
        db.execute_batch("INSERT INTO study_plan(id,course_id,title,created_at,updated_at) VALUES('p','d','P',1,1);
            INSERT INTO plan_material VALUES('p','m',0);
            INSERT INTO plan_daily_task VALUES('done','p','c','k','learn','Done','2032-03-01',0,1,1,1,NULL),
              ('undone','p','c','k','learn','Not done','2032-03-01',1,0,1,1,NULL);
            INSERT INTO rs_task_slot(task_id,occurrence_key,minutes,manual,completed_day,version,material_id)
                 VALUES('done','done-key',20,0,'2032-03-01','old','m'),('undone','undone-key',20,0,NULL,'old','m');
            UPDATE material SET course_id='d' WHERE id='m';
            UPDATE knowledge_point SET course_id='d' WHERE material_id='m';")?;
        let rows = plan_daily_tasks_list(&db, "p")?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "done");
        assert!(plan_daily_task_update_status(&db, "done", false).is_err());
        assert!(plan_daily_task_update_status(&db, "undone", true).is_err());
        assert!(plan_daily_tasks_list(&db, "p")?[0].completed);
        db.execute("UPDATE study_plan SET course_id=NULL WHERE id='p'", [])?;
        for (hide, restore) in [
            (
                "UPDATE course SET is_implicit=2 WHERE id='d'",
                "UPDATE course SET is_implicit=0 WHERE id='d'",
            ),
            (
                "UPDATE course SET deleted_at=2 WHERE id='c'",
                "UPDATE course SET deleted_at=NULL WHERE id='c'",
            ),
            (
                "UPDATE material SET deleted_at=2 WHERE id='m'",
                "UPDATE material SET deleted_at=NULL WHERE id='m'",
            ),
        ] {
            db.execute(hide, [])?;
            assert!(plan_daily_tasks_list(&db, "p")?.is_empty(), "{hide}");
            db.execute(restore, [])?;
        }
        Ok(())
    }

    #[test]
    fn plan_daily_task_update_status_rejects_hidden_tasks_without_mutating_db() {
        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("sched_vis.db")).unwrap();
        let now = now_millis();
        let today = local_ymd_from_millis(now);

        let c1 = course_create(&conn, "Course 1", None).unwrap();
        let c2 = course_create(&conn, "Course 2", None).unwrap();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('m_del', ?1, 'pdf', 'MDel.pdf', 'mdel.pdf', 'a', 'ready', ?3, ?3),
                    ('m_act', ?1, 'pdf', 'MAct.pdf', 'mact.pdf', 'b', 'ready', ?3, ?3),
                    ('m_c2', ?2, 'pdf', 'MC2.pdf', 'mc2.pdf', 'c', 'ready', ?3, ?3)",
            params![c1.id, c2.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at, deleted_at)
             VALUES ('kp_m_del', ?1, 'm_del', 'KP MDel', 'S', ?3, ?3, NULL),
                    ('kp_soft_del', ?1, 'm_act', 'KP SoftDel', 'S', ?3, ?3, ?3),
                    ('kp_act', ?1, 'm_act', 'KP Act', 'S', ?3, ?3, NULL),
                    ('kp_c2', ?2, 'm_c2', 'KP C2', 'S', ?3, ?3, NULL)",
            params![c1.id, c2.id, now],
        )
        .unwrap();

        let p1 = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Plan 1".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(c1.id.clone()),
                material_ids: vec!["m_del".to_string(), "m_act".to_string()],
            },
        )
        .unwrap();
        let p_del = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Plan Del".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(c1.id.clone()),
                material_ids: vec!["m_act".to_string()],
            },
        )
        .unwrap();
        let p_c2 = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Plan C2".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(c2.id.clone()),
                material_ids: vec!["m_c2".to_string()],
            },
        )
        .unwrap();

        let init_updated_at = now - 10_000;
        conn.execute(
            "INSERT INTO plan_daily_task (id, plan_id, course_id, kp_id, stage, title, scheduled_date, ord, completed, created_at, updated_at)
             VALUES ('t_mat_del', ?1, ?4, 'kp_m_del', 'learn', 'Task Mat Del', ?7, 0, 0, ?6, ?6),
                    ('t_kp_soft', ?1, ?4, 'kp_soft_del', 'learn', 'Task KP Soft', ?7, 1, 0, ?6, ?6),
                    ('t_act', ?1, ?4, 'kp_act', 'learn', 'Task Act', ?7, 2, 0, ?6, ?6),
                    ('t_plan_del', ?2, ?4, 'kp_act', 'learn', 'Task Plan Del', ?7, 0, 0, ?6, ?6),
                    ('t_course_del', ?3, ?5, 'kp_c2', 'learn', 'Task Course Del', ?7, 0, 0, ?6, ?6)",
            params![p1.id, p_del.id, p_c2.id, c1.id, c2.id, init_updated_at, today],
        )
        .unwrap();

        material_delete(&mut conn, "m_del").unwrap();
        plan_delete(&mut conn, &p_del.id).unwrap();
        course_delete(&mut conn, &c2.id).unwrap();

        for hidden_id in ["t_mat_del", "t_kp_soft", "t_plan_del", "t_course_del"] {
            let err = plan_daily_task_update_status(&conn, hidden_id, true).unwrap_err();
            assert_eq!(err.code, "plan_task_not_found", "expected error for {hidden_id}");
            let (completed, updated_at): (i64, i64) = conn
                .query_row(
                    "SELECT completed, updated_at FROM plan_daily_task WHERE id = ?1",
                    [hidden_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert_eq!(completed, 0, "{hidden_id} must not mutate completed on error");
            assert_eq!(updated_at, init_updated_at, "{hidden_id} must not mutate updated_at on error");
        }

        let ok_task = plan_daily_task_update_status(&conn, "t_act", true).unwrap();
        assert!(ok_task.completed);
    }

    #[test]
    fn plan_generate_schedule_localizes_prefixes_and_dedups_fallback_across_locale_switch() {
        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("sched_i18n.db")).unwrap();
        let now = now_millis();

        let course = course_create(&conn, "Linear Algebra", None).unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('m_i18n', ?1, 'pdf', 'Matrices.pdf', 'mat.pdf', 'sha-i18n', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Week 1".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(course.id),
                material_ids: vec!["m_i18n".to_string()],
            },
        )
        .unwrap();

        let zh_tasks =
            plan_generate_schedule_with_locale(&mut conn, &plan.id, Some("zh-CN")).unwrap();
        assert_eq!(zh_tasks.len(), 5);
        assert!(zh_tasks.iter().any(|t| t.title == "预习：Matrices.pdf"));
        assert!(zh_tasks.iter().any(|t| t.title == "正式学习：Matrices.pdf"));

        let preview_id = zh_tasks
            .iter()
            .find(|t| t.stage == "preview")
            .unwrap()
            .id
            .clone();
        plan_daily_task_update_status(&conn, &preview_id, true).unwrap();

        // Regenerating in en-US preserves completed fallback task without duplicating preview!
        let en_tasks =
            plan_generate_schedule_with_locale(&mut conn, &plan.id, Some("en-US")).unwrap();
        assert_eq!(en_tasks.iter().filter(|t| t.stage == "preview").count(), 1);
        assert!(en_tasks.iter().any(|t| t.title == "Learn: Matrices.pdf"));

        let bad = plan_generate_schedule_with_locale(&mut conn, &plan.id, Some("fr-FR")).unwrap_err();
        assert_eq!(bad.code, "invalid_input");
    }

    #[test]
    fn scheduler_prioritizes_due_fsrs_cards_and_interleaves_stages_with_prereq_order() {
        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("sched_fsrs_interleave.db")).unwrap();
        let now = now_millis();
        let day_ms = 86_400_000_i64;
        let today = add_days_ymd(now, 0);
        let day2 = add_days_ymd(now, 2);

        let course = course_create(&conn, "Algorithms", None).unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, title, summary, difficulty, importance, created_at, updated_at)
             VALUES ('kp_base', ?1, 'Recursion', 'Base prereq', 2, 5, ?2, ?2),
                    ('kp_dep', ?1, 'Dynamic Programming', 'Depends on Recursion', 4, 5, ?2, ?2),
                    ('kp_due_fc', ?1, 'Binary Search', 'Mastered KP with overdue card via flashcard.kp_id', 2, 4, ?2, ?2),
                    ('kp_due_day2', ?1, 'Hash Tables', 'Mastered KP with card due on day 2', 2, 4, ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point_prereq (kp_id, prereq_kp_id, strength)
             VALUES ('kp_dep', 'kp_base', 1.0)",
            [],
        )
        .unwrap();

        // Make kp_due_fc and kp_due_day2 mastered via fresh challenge attempts.
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q_bs', ?1, 'short_answer', 'challenge', 'BS proof', '[]', 'A', ?2, ?2),
                    ('q_ht', ?1, 'short_answer', 'challenge', 'HT proof', '[]', 'A', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id)
             VALUES ('q_bs', 'kp_due_fc'), ('q_ht', 'kp_due_day2')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO attempt (id, question_id, answer_json, is_correct, score, max_score, created_at, updated_at)
             VALUES ('a_bs', 'q_bs', '\"A\"', 1, 1.0, 1.0, ?1, ?1),
                    ('a_ht', 'q_ht', '\"A\"', 1, 1.0, 1.0, ?1, ?1)",
            params![now],
        )
        .unwrap();

        // Seed overdue FSRS card linked ONLY through flashcard.kp_id (review_card.kp_id IS NULL)
        // plus an upcoming FSRS card due on day +2.
        conn.execute(
            "INSERT INTO flashcard (id, course_id, kp_id, front, back, tags_json, created_at, updated_at)
             VALUES ('fc_bs', ?1, 'kp_due_fc', 'BS complexity?', 'O(log n)', '[]', ?2, ?2),
                    ('fc_ht', ?1, 'kp_due_day2', 'Hash lookup?', 'O(1) avg', '[]', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO review_card (id, course_id, flashcard_id, kp_id, front, back, state, reps, lapses, stability, difficulty, due_at, created_at, updated_at)
             VALUES ('rc_bs_overdue', ?1, 'fc_bs', NULL, 'BS complexity?', 'O(log n)', 'review', 3, 0, 12.0, 4.0, ?2, ?3, ?3),
                    ('rc_ht_day2', ?1, 'fc_ht', 'kp_due_day2', 'Hash lookup?', 'O(1) avg', 'review', 2, 0, 10.0, 4.5, ?4, ?3, ?3)",
            params![course.id, now - 2 * day_ms, now, now + 2 * day_ms],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Algo 6-Day Plan".to_string(),
                goal: Some("Ace algorithms".to_string()),
                deadline: Some(now + 5 * day_ms),
                course_id: Some(course.id),
                material_ids: vec![],
            },
        )
        .unwrap();

        let tasks = plan_generate_schedule_with_locale(&mut conn, &plan.id, Some("en-US")).unwrap();
        assert!(!tasks.is_empty());

        // 1. Overdue FSRS review (linked via flashcard.kp_id) MUST land on Day 0 at the front (ord == 0),
        //    NOT pushed to the end of the plan!
        let due_fc_review = tasks
            .iter()
            .find(|t| t.kp_id.as_deref() == Some("kp_due_fc") && t.stage == "review")
            .expect("expected review task for kp_due_fc");
        assert_eq!(due_fc_review.scheduled_date, today);
        assert_eq!(due_fc_review.ord, 0);

        // 2. Upcoming FSRS card due on day +2 lands on day +2.
        let due_day2_review = tasks
            .iter()
            .find(|t| t.kp_id.as_deref() == Some("kp_due_day2") && t.stage == "review")
            .expect("expected review task for kp_due_day2");
        assert_eq!(due_day2_review.scheduled_date, day2);

        // 3. Day 0 interleaves due review with new acquisition (not massed preview-only).
        let day0_stages: HashSet<&str> = tasks
            .iter()
            .filter(|t| t.scheduled_date == today)
            .map(|t| t.stage.as_str())
            .collect();
        assert!(day0_stages.contains("review"));
        assert!(day0_stages.contains("preview") || day0_stages.contains("learn"));

        // 4. Prerequisite topological depth respected: kp_base learn happens strictly before kp_dep learn.
        let base_learn = tasks
            .iter()
            .find(|t| t.kp_id.as_deref() == Some("kp_base") && t.stage == "learn")
            .unwrap();
        let dep_learn = tasks
            .iter()
            .find(|t| t.kp_id.as_deref() == Some("kp_dep") && t.stage == "learn")
            .unwrap();
        assert!(
            base_learn.scheduled_date < dep_learn.scheduled_date,
            "prereq kp_base ({}) must be learned before dependent kp_dep ({})",
            base_learn.scheduled_date,
            dep_learn.scheduled_date
        );

        // 5. Anti-massing check: kp_base practice happens before kp_dep preview/learn finishes
        //    (so stages are interleaved across the schedule rather than all preview -> all learn -> all practice -> all review).
        let base_practice = tasks
            .iter()
            .find(|t| t.kp_id.as_deref() == Some("kp_base") && t.stage == "practice")
            .unwrap();
        assert!(
            base_practice.scheduled_date <= dep_learn.scheduled_date,
            "practice on kp_base ({}) should interleave with or precede kp_dep learn ({})",
            base_practice.scheduled_date,
            dep_learn.scheduled_date
        );
    }

    #[test]
    fn course_rotation_keeps_retry_priority_and_practices_recent_slips() {
        let conn = crate::db::open_memory().unwrap();
        let now = now_millis();
        let c1 = course_create(&conn, "Signals", None).unwrap();
        let c2 = course_create(&conn, "Algebra", None).unwrap();
        conn.execute(
            "INSERT INTO knowledge_point(id, course_id, title, summary, created_at, updated_at)
             VALUES ('a',?1,'A','',?3,?3),('b',?1,'B','',?3,?3),('c',?2,'C','',?3,?3)",
            params![c1.id, c2.id, now],
        )
        .unwrap();
        let ids = ["a".to_owned(), "b".to_owned(), "c".to_owned()];
        let mut metrics = compute_kp_mastery_for_ids(&conn, &ids, now).unwrap();
        for id in ["a", "b"] {
            metrics.get_mut(id).unwrap().guidance = crate::learning::mastery::Guidance::Retry;
        }
        let ordered = ids.iter().map(|id| &metrics[id]).collect::<Vec<_>>();
        let course_map = metrics
            .iter()
            .map(|(id, m)| (id.clone(), m.course_id.clone()))
            .collect();
        let result = interleave_kps_by_course(ordered, &HashMap::new(), &course_map, None);
        assert_eq!(
            result.iter().map(|m| &m.kp_id).collect::<Vec<_>>(),
            ids.iter().collect::<Vec<_>>()
        );
        let recent = metrics.get_mut("a").unwrap();
        recent.tier = "mastered".into();
        assert_eq!(recent.schedule_tier(), "learning");
        assert_eq!(recent.tier, "mastered");
    }

    #[test]
    fn scheduler_interleaves_multi_course_kps_onto_day_zero() {
        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("sched_multi_course.db")).unwrap();
        let now = now_millis();
        let day_ms = 86_400_000_i64;
        let today = add_days_ymd(now, 0);

        let c1 = course_create(&conn, "Calculus", None).unwrap();
        let c2 = course_create(&conn, "Algorithms", None).unwrap();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('m_calc', ?1, 'pdf', 'Calc.pdf', 'calc.pdf', 'h1', 'ready', ?3, ?3),
                    ('m_algo', ?2, 'pdf', 'Algo.pdf', 'algo.pdf', 'h2', 'ready', ?3, ?3)",
            params![c1.id, c2.id, now],
        )
        .unwrap();

        // Both courses have equal weak mastery & equal importance, with c2 titles alphabetically
        // earlier than c1 titles (which previously starved c1 from Day 0).
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, difficulty, importance, created_at, updated_at)
             VALUES ('kp_c1_a', ?1, 'm_calc', 'Mean Value Theorem', 'MVT', 2, 3, ?3, ?3),
                    ('kp_c1_b', ?1, 'm_calc', 'Taylor Polynomials', 'Taylor', 2, 3, ?3, ?3),
                    ('kp_c2_a', ?2, 'm_algo', 'Dijkstra Shortest Path', 'Dijkstra', 2, 3, ?3, ?3),
                    ('kp_c2_b', ?2, 'm_algo', 'Dynamic Programming', 'DP', 2, 3, ?3, ?3)",
            params![c1.id, c2.id, now],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Finals Cross-Course Plan".to_string(),
                goal: Some("Master Calculus and Algorithms".to_string()),
                deadline: Some(now + 3 * day_ms),
                course_id: Some(c1.id.clone()),
                material_ids: vec!["m_calc".to_string(), "m_algo".to_string()],
            },
        )
        .unwrap();

        let tasks = plan_generate_schedule_with_locale(&mut conn, &plan.id, Some("en-US")).unwrap();
        assert!(!tasks.is_empty());

        let today_tasks = home_today_tasks(&conn, None).unwrap();
        assert!(
            today_tasks
                .iter()
                .all(|t| t.scheduled_date == today),
            "expected all home_today_tasks on today ({today})"
        );
        assert!(
            today_tasks
                .iter()
                .any(|t| t.course_id.as_deref() == Some(c1.id.as_str())),
            "expected course c1 ({}) on Day 0 in home_today_tasks, got: {:?}",
            c1.id,
            today_tasks
                .iter()
                .map(|t| (&t.course_id, &t.title, &t.scheduled_date))
                .collect::<Vec<_>>()
        );
        assert!(
            today_tasks
                .iter()
                .any(|t| t.course_id.as_deref() == Some(c2.id.as_str())),
            "expected course c2 ({}) on Day 0 in home_today_tasks, got: {:?}",
            c2.id,
            today_tasks
                .iter()
                .map(|t| (&t.course_id, &t.title, &t.scheduled_date))
                .collect::<Vec<_>>()
        );

        // Intra-course priority order preserved: each course's first KP precedes its second KP.
        let c1_first_learn = tasks
            .iter()
            .find(|t| t.kp_id.as_deref() == Some("kp_c1_a") && t.stage == "learn")
            .unwrap();
        let c1_second_learn = tasks
            .iter()
            .find(|t| t.kp_id.as_deref() == Some("kp_c1_b") && t.stage == "learn")
            .unwrap();
        assert!(c1_first_learn.scheduled_date <= c1_second_learn.scheduled_date);

        let c2_first_learn = tasks
            .iter()
            .find(|t| t.kp_id.as_deref() == Some("kp_c2_a") && t.stage == "learn")
            .unwrap();
        let c2_second_learn = tasks
            .iter()
            .find(|t| t.kp_id.as_deref() == Some("kp_c2_b") && t.stage == "learn")
            .unwrap();
        assert!(c2_first_learn.scheduled_date <= c2_second_learn.scheduled_date);
    }

    #[test]
    fn schedule_regeneration_reschedules_recurring_stages_after_past_completion_while_deduping_one_shot() {
        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("sched_recurring.db")).unwrap();
        let now = now_millis();
        let day_ms = 86_400_000_i64;
        let today = Local::now().date_naive().format("%Y-%m-%d").to_string();
        let past_date = (Local::now().date_naive() - Duration::days(3))
            .format("%Y-%m-%d")
            .to_string();

        let course = course_create(&conn, "Recurring Schedule Course", None).unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, title, summary, difficulty, importance, created_at, updated_at)
             VALUES ('kp_rec', ?1, 'Fourier Series', 'Periodic expansion', 3, 5, ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        // Open mistake + overdue FSRS review card on kp_rec
        conn.execute(
            "INSERT INTO mistake (id, course_id, kp_id, status, error_type, stem, created_at, updated_at)
             VALUES ('mis_rec', ?1, 'kp_rec', 'open', 'knowledge_gap', 'Missed convergence check', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO review_card (id, course_id, kp_id, front, back, state, reps, lapses, stability, difficulty, due_at, created_at, updated_at)
             VALUES ('rc_rec_due', ?1, 'kp_rec', 'Dirichlet conditions?', 'Piecewise monotone', 'review', 2, 0, 5.0, 5.0, ?2, ?3, ?3)",
            params![course.id, now - day_ms, now - 4 * day_ms],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Fourier Plan".to_string(),
                goal: None,
                deadline: Some(now + 4 * day_ms),
                course_id: Some(course.id.clone()),
                material_ids: vec![],
            },
        )
        .unwrap();

        // Seed past completed tasks across all 5 stages from 3 days ago
        for (idx, stage) in ["preview", "learn", "practice", "mistakes", "review"]
            .into_iter()
            .enumerate()
        {
            conn.execute(
                "INSERT INTO plan_daily_task (id, plan_id, course_id, kp_id, stage, title, scheduled_date, ord, completed, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 'kp_rec', ?4, ?5, ?6, ?7, 1, ?8, ?8)",
                params![
                    format!("past_{stage}"),
                    plan.id,
                    course.id,
                    stage,
                    format!("{stage}: Fourier Series"),
                    past_date,
                    idx as i64,
                    now - 3 * day_ms,
                ],
            )
            .unwrap();
        }

        let tasks =
            plan_generate_schedule_with_locale(&mut conn, &plan.id, Some("en-US")).unwrap();
        let future_or_today_uncompleted: Vec<&PlanDailyTaskView> =
            tasks.iter().filter(|t| !t.completed).collect();

        // One-shot preview & learn MUST remain permanently deduplicated
        assert!(
            !future_or_today_uncompleted
                .iter()
                .any(|t| t.stage == "preview" || t.stage == "learn"),
            "one-shot stages must not be duplicated after past completion: {:?}",
            future_or_today_uncompleted
        );

        // Recurring review (due FSRS card), practice, and mistakes (open mistake) MUST be rescheduled!
        let new_review = future_or_today_uncompleted
            .iter()
            .find(|t| t.stage == "review")
            .expect("due FSRS review must be rescheduled despite past completed review");
        assert_eq!(new_review.scheduled_date, today);
        assert!(
            future_or_today_uncompleted.iter().any(|t| t.stage == "practice"),
            "practice must be rescheduled after past completion"
        );
        assert!(
            future_or_today_uncompleted.iter().any(|t| t.stage == "mistakes"),
            "open mistakes stage must be rescheduled after past completion"
        );
    }
}
