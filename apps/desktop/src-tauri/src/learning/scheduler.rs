use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, Utc};
use rusqlite::{Connection, OptionalExtension, params};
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
}

fn utc_ymd_from_millis(ms: i64) -> String {
    let dt = DateTime::<Utc>::from_timestamp_millis(ms).unwrap_or_else(Utc::now);
    dt.format("%Y-%m-%d").to_string()
}

fn add_days_ymd(base_ms: i64, offset_days: i64) -> String {
    let base = DateTime::<Utc>::from_timestamp_millis(base_ms)
        .unwrap_or_else(Utc::now)
        .date_naive();
    let target = base + Duration::days(offset_days);
    target.format("%Y-%m-%d").to_string()
}

fn compute_kp_depths(conn: &Connection, kp_ids: &[String]) -> AppResult<HashMap<String, usize>> {
    let kp_set: HashSet<String> = kp_ids.iter().cloned().collect();
    let mut prereqs: HashMap<String, Vec<String>> = HashMap::new();

    let mut stmt = conn.prepare("SELECT kp_id, prereq_kp_id FROM knowledge_point_prereq")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    for row in rows {
        let (kp, pre) = row?;
        if kp_set.contains(&kp) && kp_set.contains(&pre) {
            prereqs.entry(kp).or_default().push(pre);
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
    Ok(memo)
}

struct DraftDailyItem {
    course_id: Option<String>,
    kp_id: Option<String>,
    stage: &'static str,
    title: String,
    stage_weight: usize,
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

fn resolve_schedule_is_zh(conn: &Connection, locale: Option<&str>) -> AppResult<bool> {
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

fn localized_stage_prefix(stage: &str, is_zh: bool) -> &'static str {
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
    let today_days = now.div_euclid(86_400_000);
    let end_days = deadline_ms
        .map(|ms| ms.div_euclid(86_400_000))
        .unwrap_or(today_days + 6);
    // If deadline is already past/today, compress into 1 day (today); otherwise up to 90 days.
    let total_days = (end_days - today_days + 1).clamp(1, 90) as usize;

    let kp_ids = collect_scoped_kp_ids(conn, plan_course_id.as_deref(), None, Some(trimmed))?;
    let mut drafts: Vec<DraftDailyItem> = Vec::new();

    if !kp_ids.is_empty() {
        let metrics = compute_kp_mastery_for_ids(conn, &kp_ids, now)?;
        let depths = compute_kp_depths(conn, &kp_ids)?;

        let mut kp_course_map: HashMap<String, String> = HashMap::new();
        {
            let mut stmt = conn.prepare(
                "SELECT id, course_id FROM knowledge_point WHERE deleted_at IS NULL",
            )?;
            for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            {
                let (kid, cid) = row?;
                kp_course_map.insert(kid, cid);
            }
        }

        let mut sorted_kps: Vec<&crate::learning::mastery::KpMasteryMetric> =
            metrics.values().collect();
        sorted_kps.sort_by(|a, b| {
            let da = depths.get(&a.kp_id).copied().unwrap_or(0);
            let db = depths.get(&b.kp_id).copied().unwrap_or(0);
            da.cmp(&db)
                .then_with(|| {
                    a.mastery_score
                        .partial_cmp(&b.mastery_score)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| b.importance.cmp(&a.importance))
                .then_with(|| a.title.cmp(&b.title))
        });

        for kp in sorted_kps {
            let cid = kp_course_map
                .get(&kp.kp_id)
                .cloned()
                .or_else(|| plan_course_id.clone());

            let stages: Vec<&'static str> = match kp.tier.as_str() {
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

            for stage in stages {
                let stage_prefix = localized_stage_prefix(stage, is_zh);
                drafts.push(DraftDailyItem {
                    course_id: cid.clone(),
                    kp_id: Some(kp.kp_id.clone()),
                    stage,
                    title: format!("{stage_prefix}{}", kp.title),
                    stage_weight: stage_order_weight(stage),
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

        for (cid, label) in targets {
            for stage in ["preview", "learn", "practice", "mistakes", "review"] {
                let stage_prefix = localized_stage_prefix(stage, is_zh);
                drafts.push(DraftDailyItem {
                    course_id: cid.clone(),
                    kp_id: None,
                    stage,
                    title: format!("{stage_prefix}{label}"),
                    stage_weight: stage_order_weight(stage),
                });
            }
        }
    }

    // Sort monotonically by stage progression within KP order so preview/learn land earlier and review lands later
    let mut indexed_drafts: Vec<(usize, DraftDailyItem)> = drafts.into_iter().enumerate().collect();
    indexed_drafts.sort_by(|(ia, a), (ib, b)| {
        a.stage_weight.cmp(&b.stage_weight).then_with(|| ia.cmp(ib))
    });

    let mut day_counts: HashMap<usize, i64> = HashMap::new();

    let tx = conn.transaction()?;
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
            "SELECT kp_id, stage, title
             FROM plan_daily_task
             WHERE plan_id = ?1 AND completed = 1 AND deleted_at IS NULL",
        )?;
        let rows = stmt.query_map([trimmed], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (kp_id_opt, stage, title) = row?;
            if let Some(kid) = kp_id_opt {
                completed_kp_stages.insert((kid, stage));
            } else {
                completed_title_stages
                    .insert((strip_known_stage_prefix(&title).to_string(), stage));
            }
        }
    }

    let remaining_drafts: Vec<DraftDailyItem> = indexed_drafts
        .into_iter()
        .map(|(_, item)| item)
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

    let total_items = remaining_drafts.len().max(1);
    for (idx, item) in remaining_drafts.into_iter().enumerate() {
        let day_offset = ((idx * total_days) / total_items).min(total_days - 1);
        let scheduled_date = add_days_ymd(now, day_offset as i64);
        let ord_entry = day_counts.entry(day_offset).or_insert(0);
        let ord = *ord_entry;
        *ord_entry += 1;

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
                ord,
                now,
            ],
        )?;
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

    let mut stmt = conn.prepare(
        "SELECT t.id, t.plan_id, sp.title, t.course_id, t.kp_id, kp.title,
                t.stage, t.title, t.scheduled_date, t.ord, t.completed,
                t.created_at, t.updated_at
         FROM plan_daily_task t
         JOIN study_plan sp ON sp.id = t.plan_id
         LEFT JOIN course sc ON sc.id = sp.course_id
         LEFT JOIN course c ON c.id = t.course_id
         LEFT JOIN knowledge_point kp ON kp.id = t.kp_id AND kp.deleted_at IS NULL
         LEFT JOIN knowledge_point kp_raw ON kp_raw.id = t.kp_id
         LEFT JOIN material km ON km.id = kp_raw.material_id
         WHERE t.plan_id = ?1
           AND t.deleted_at IS NULL
           AND sp.deleted_at IS NULL
           AND (sp.course_id IS NULL OR sc.deleted_at IS NULL)
           AND (t.course_id IS NULL OR c.deleted_at IS NULL)
           AND (kp_raw.id IS NULL OR (kp_raw.deleted_at IS NULL AND (kp_raw.material_id IS NULL OR km.deleted_at IS NULL)))
         ORDER BY t.scheduled_date ASC, t.ord ASC, t.created_at ASC",
    )?;

    let rows = stmt.query_map([trimmed], |r| {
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
        })
    })?;

    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

pub fn plan_daily_task_update_status(
    conn: &Connection,
    task_id: &str,
    completed: bool,
) -> AppResult<PlanDailyTaskView> {
    let trimmed = task_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("taskId cannot be empty"));
    }

    let now = now_millis();
    let changed = conn.execute(
        "UPDATE plan_daily_task
         SET completed = ?1, updated_at = ?2
         WHERE id = ?3
           AND deleted_at IS NULL
           AND EXISTS (
               SELECT 1
               FROM plan_daily_task t
               JOIN study_plan sp ON sp.id = t.plan_id
               LEFT JOIN course sc ON sc.id = sp.course_id
               LEFT JOIN course c ON c.id = t.course_id
               LEFT JOIN knowledge_point kp_raw ON kp_raw.id = t.kp_id
               LEFT JOIN material km ON km.id = kp_raw.material_id
               WHERE t.id = plan_daily_task.id
                 AND t.deleted_at IS NULL
                 AND sp.deleted_at IS NULL
                 AND (sp.course_id IS NULL OR sc.deleted_at IS NULL)
                 AND (t.course_id IS NULL OR c.deleted_at IS NULL)
                 AND (kp_raw.id IS NULL OR (kp_raw.deleted_at IS NULL AND (kp_raw.material_id IS NULL OR km.deleted_at IS NULL)))
           )",
        params![i64::from(completed), now, trimmed],
    )?;
    if changed == 0 {
        return Err(AppError::plan_task_not_found(trimmed));
    }

    let row: Option<PlanDailyTaskView> = conn
        .query_row(
            "SELECT t.id, t.plan_id, sp.title, t.course_id, t.kp_id, kp.title,
                    t.stage, t.title, t.scheduled_date, t.ord, t.completed,
                    t.created_at, t.updated_at
             FROM plan_daily_task t
             JOIN study_plan sp ON sp.id = t.plan_id
             LEFT JOIN course sc ON sc.id = sp.course_id
             LEFT JOIN course c ON c.id = t.course_id
             LEFT JOIN knowledge_point kp ON kp.id = t.kp_id AND kp.deleted_at IS NULL
             LEFT JOIN knowledge_point kp_raw ON kp_raw.id = t.kp_id
             LEFT JOIN material km ON km.id = kp_raw.material_id
             WHERE t.id = ?1
               AND t.deleted_at IS NULL
               AND sp.deleted_at IS NULL
               AND (sp.course_id IS NULL OR sc.deleted_at IS NULL)
               AND (t.course_id IS NULL OR c.deleted_at IS NULL)
               AND (kp_raw.id IS NULL OR (kp_raw.deleted_at IS NULL AND (kp_raw.material_id IS NULL OR km.deleted_at IS NULL)))",
            [trimmed],
            |r| {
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
                })
            },
        )
        .optional()?;

    row.ok_or_else(|| AppError::plan_task_not_found(trimmed))
}

pub fn home_today_tasks(
    conn: &Connection,
    date_ymd: Option<&str>,
) -> AppResult<Vec<PlanDailyTaskView>> {
    let today = date_ymd
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| utc_ymd_from_millis(now_millis()));

    let mut stmt = conn.prepare(
        "SELECT t.id, t.plan_id, sp.title, t.course_id, t.kp_id, kp.title,
                t.stage, t.title, t.scheduled_date, t.ord, t.completed,
                t.created_at, t.updated_at
         FROM plan_daily_task t
         JOIN study_plan sp ON sp.id = t.plan_id
         LEFT JOIN course sc ON sc.id = sp.course_id
         LEFT JOIN course c ON c.id = t.course_id
         LEFT JOIN knowledge_point kp ON kp.id = t.kp_id AND kp.deleted_at IS NULL
         LEFT JOIN knowledge_point kp_raw ON kp_raw.id = t.kp_id
         LEFT JOIN material km ON km.id = kp_raw.material_id
         WHERE t.deleted_at IS NULL
           AND sp.deleted_at IS NULL
           AND (sp.course_id IS NULL OR sc.deleted_at IS NULL)
           AND (t.course_id IS NULL OR c.deleted_at IS NULL)
           AND (kp_raw.id IS NULL OR (kp_raw.deleted_at IS NULL AND (kp_raw.material_id IS NULL OR km.deleted_at IS NULL)))
           AND (t.scheduled_date = ?1 OR (t.scheduled_date < ?1 AND t.completed = 0))
         ORDER BY t.completed ASC, t.scheduled_date ASC, t.ord ASC, t.created_at ASC",
    )?;

    let rows = stmt.query_map([&today], |r| {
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
        })
    })?;

    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::db::open_db;
    use crate::materials::{StudyPlanInput, course_create, course_delete, material_delete, plan_delete, plan_upsert};

    #[test]
    fn plan_daily_task_update_status_rejects_hidden_tasks_without_mutating_db() {
        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("sched_vis.db")).unwrap();
        let now = now_millis();
        let today = utc_ymd_from_millis(now);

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
}
