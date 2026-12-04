use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::skills::executor::ScopeContext;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScopedKpContext {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub prereq_titles: Vec<String>,
    pub past_attempts: i64,
    pub past_accuracy: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrereqContextSummary {
    pub knowledge_points: Vec<ScopedKpContext>,
    pub prereq_summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PrereqItem {
    pub kp_id: String,
    pub kp_title: String,
    pub required_by_kp_ids: Vec<String>,
    pub required_by_titles: Vec<String>,
    pub status: String,
    pub past_attempts: i64,
    pub past_accuracy: Option<f64>,
    pub chunk_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PrereqCheckReport {
    pub course_id: String,
    pub overall_status: String,
    pub target_kp_count: usize,
    pub mastered_count: usize,
    pub needs_review_count: usize,
    pub untested_count: usize,
    pub items: Vec<PrereqItem>,
}

fn kp_attempt_stats(conn: &Connection, kp_id: &str) -> AppResult<(i64, Option<f64>)> {
    let (count, avg_score): (i64, Option<f64>) = conn.query_row(
        "SELECT COUNT(a.id), AVG(CASE WHEN a.max_score > 0 THEN a.score / a.max_score ELSE a.score END)
         FROM attempt a
         JOIN question q ON q.id = a.question_id
         JOIN course c ON c.id = q.course_id
         LEFT JOIN material qm ON qm.id = q.material_id
         JOIN question_kp qk ON qk.question_id = q.id
         WHERE qk.kp_id = ?1
           AND a.deleted_at IS NULL
           AND q.deleted_at IS NULL
           AND c.deleted_at IS NULL
           AND (q.material_id IS NULL OR qm.deleted_at IS NULL)",
        [kp_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if count == 0 {
        Ok((0, None))
    } else {
        Ok((count, avg_score.map(|v| v.clamp(0.0, 1.0))))
    }
}

fn status_from_stats(attempts: i64, accuracy: Option<f64>) -> &'static str {
    if attempts == 0 {
        "untested"
    } else if accuracy.unwrap_or(0.0) >= 0.75 {
        "mastered"
    } else {
        "needs_review"
    }
}

pub fn build_prereq_context(
    conn: &Connection,
    scope: &ScopeContext,
) -> AppResult<PrereqContextSummary> {
    let material_ids: Vec<String> = scope.materials.iter().map(|m| m.0.clone()).collect();
    if material_ids.is_empty() && scope.course_id.is_none() {
        return Ok(PrereqContextSummary {
            knowledge_points: Vec::new(),
            prereq_summary: String::new(),
        });
    }

    let mut raw_kps: Vec<(String, String, String)> = Vec::new();
    if !material_ids.is_empty() {
        let placeholders = vec!["?"; material_ids.len()].join(", ");
        let sql = format!(
            "SELECT kp.id, kp.title, kp.summary
             FROM knowledge_point kp
             JOIN course c ON c.id = kp.course_id
             LEFT JOIN material km ON km.id = kp.material_id
             WHERE kp.deleted_at IS NULL
               AND c.deleted_at IS NULL
               AND (kp.material_id IS NULL OR km.deleted_at IS NULL)
               AND (kp.material_id IN ({placeholders})
                    OR (kp.material_id IS NULL AND kp.course_id = ?))
             ORDER BY kp.importance DESC, kp.created_at ASC
             LIMIT 60"
        );
        let mut bind: Vec<SqlValue> = material_ids.into_iter().map(SqlValue::Text).collect();
        bind.push(SqlValue::Text(
            scope.course_id.clone().unwrap_or_default(),
        ));
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
        for r in rows {
            raw_kps.push(r?);
        }
    } else if let Some(ref cid) = scope.course_id {
        let mut stmt = conn.prepare(
            "SELECT kp.id, kp.title, kp.summary
             FROM knowledge_point kp
             JOIN course c ON c.id = kp.course_id
             LEFT JOIN material km ON km.id = kp.material_id
             WHERE kp.course_id = ?1
               AND kp.deleted_at IS NULL
               AND c.deleted_at IS NULL
               AND (kp.material_id IS NULL OR km.deleted_at IS NULL)
             ORDER BY kp.importance DESC, kp.created_at ASC
             LIMIT 60",
        )?;
        let rows = stmt.query_map([cid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        for r in rows {
            raw_kps.push(r?);
        }
    }

    let mut out = Vec::with_capacity(raw_kps.len());
    let mut summary_lines = Vec::new();

    for (kp_id, title, summary) in raw_kps {
        let mut p_stmt = conn.prepare(
            "SELECT p.title
             FROM knowledge_point_prereq kpp
             JOIN knowledge_point p ON p.id = kpp.prereq_kp_id
             JOIN course pc ON pc.id = p.course_id
             LEFT JOIN material pm ON pm.id = p.material_id
             WHERE kpp.kp_id = ?1
               AND p.deleted_at IS NULL
               AND pc.deleted_at IS NULL
               AND (p.material_id IS NULL OR pm.deleted_at IS NULL)
             ORDER BY kpp.strength DESC, p.title ASC",
        )?;
        let prereq_titles: Vec<String> = p_stmt
            .query_map([&kp_id], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;

        let (past_attempts, past_accuracy) = kp_attempt_stats(conn, &kp_id)?;
        let status = status_from_stats(past_attempts, past_accuracy);
        if !prereq_titles.is_empty() || past_attempts > 0 {
            let acc_str = past_accuracy
                .map(|a| format!("{:.0}%", a * 100.0))
                .unwrap_or_else(|| "N/A".to_string());
            summary_lines.push(format!(
                "- {} [status={}, attempts={}, accuracy={}, prereqs={}]",
                title,
                status,
                past_attempts,
                acc_str,
                if prereq_titles.is_empty() {
                    "none".to_string()
                } else {
                    prereq_titles.join(", ")
                }
            ));
        }

        out.push(ScopedKpContext {
            id: kp_id,
            title,
            summary,
            prereq_titles,
            past_attempts,
            past_accuracy,
        });
    }

    Ok(PrereqContextSummary {
        knowledge_points: out,
        prereq_summary: summary_lines.join("\n"),
    })
}

pub fn preview_prereq_check(
    conn: &Connection,
    course_id: Option<&str>,
    material_id: Option<&str>,
    plan_id: Option<&str>,
    section_ids: Option<&[String]>,
) -> AppResult<PrereqCheckReport> {
    let mut resolved_course_id = course_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let mat_filter = material_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let plan_filter = plan_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    if resolved_course_id.is_none() && mat_filter.is_none() && plan_filter.is_none() {
        return Err(AppError::invalid_input(
            "courseId, materialId, or planId is required for preview_prereq_check",
        ));
    }

    if let Some(ref cid) = resolved_course_id {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM course WHERE id = ?1 AND deleted_at IS NULL)",
            [cid],
            |r| r.get(0),
        )?;
        if !exists {
            return Err(AppError::course_not_found(cid));
        }
    }
    if let Some(ref mid) = mat_filter {
        let cid: Option<String> = conn
            .query_row(
                "SELECT m.course_id
                 FROM material m
                 JOIN course c ON c.id = m.course_id
                 WHERE m.id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL",
                [mid],
                |r| r.get(0),
            )
            .optional()?;
        let cid = cid.ok_or_else(|| AppError::material_not_found(mid))?;
        if resolved_course_id.is_none() {
            resolved_course_id = Some(cid);
        }
    }
    if let Some(ref pid) = plan_filter {
        let row: Option<(Option<String>,)> = conn
            .query_row(
                "SELECT course_id FROM study_plan WHERE id = ?1 AND deleted_at IS NULL",
                [pid],
                |r| Ok((r.get(0)?,)),
            )
            .optional()?;
        let (pcid,) = row.ok_or_else(|| AppError::plan_not_found(pid))?;
        if resolved_course_id.is_none() {
            resolved_course_id = pcid;
        }
    }

    let mut target_kps: Vec<(String, String)> = Vec::new();
    let sec_filter: Vec<String> = section_ids
        .unwrap_or(&[])
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    if let Some(ref pid) = plan_filter {
        let mut conds = vec![
            "kp.deleted_at IS NULL".to_string(),
            "c.deleted_at IS NULL".to_string(),
            "(kp.material_id IS NULL OR km.deleted_at IS NULL)".to_string(),
            "(kp.material_id IN (
                SELECT pm0.material_id
                FROM plan_material pm0
                JOIN material m0 ON m0.id = pm0.material_id
                WHERE pm0.plan_id = ? AND m0.deleted_at IS NULL
              )
              OR (
                (kp.material_id IS NULL OR NOT EXISTS (SELECT 1 FROM plan_material WHERE plan_id = ?))
                AND (
                  kp.course_id = ?
                  OR kp.course_id IN (
                    SELECT DISTINCT m2.course_id
                    FROM plan_material pm2
                    JOIN material m2 ON m2.id = pm2.material_id
                    WHERE pm2.plan_id = ? AND m2.deleted_at IS NULL
                  )
                )
              ))"
                .to_string(),
        ];
        let mut bind: Vec<SqlValue> = vec![
            SqlValue::Text(pid.clone()),
            SqlValue::Text(pid.clone()),
            SqlValue::Text(resolved_course_id.as_deref().unwrap_or("").to_string()),
            SqlValue::Text(pid.clone()),
        ];
        if let Some(ref mid) = mat_filter {
            conds.push("kp.material_id = ?".to_string());
            bind.push(SqlValue::Text(mid.clone()));
        }
        if !sec_filter.is_empty() {
            let ph = vec!["?"; sec_filter.len()].join(", ");
            conds.push(format!("kp.section_id IN ({ph})"));
            for s in sec_filter {
                bind.push(SqlValue::Text(s));
            }
        }
        let sql = format!(
            "SELECT DISTINCT kp.id, kp.title
             FROM knowledge_point kp
             JOIN course c ON c.id = kp.course_id
             LEFT JOIN material km ON km.id = kp.material_id
             WHERE {}
             ORDER BY kp.importance DESC, kp.created_at ASC",
            conds.join(" AND ")
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| Ok((r.get(0)?, r.get(1)?)))?;
        for r in rows {
            target_kps.push(r?);
        }
    } else {
        let mut conds = vec![
            "kp.deleted_at IS NULL".to_string(),
            "c.deleted_at IS NULL".to_string(),
            "(kp.material_id IS NULL OR km.deleted_at IS NULL)".to_string(),
        ];
        let mut bind: Vec<SqlValue> = Vec::new();
        if let Some(ref cid) = resolved_course_id {
            conds.push("kp.course_id = ?".to_string());
            bind.push(SqlValue::Text(cid.clone()));
        }
        if let Some(ref mid) = mat_filter {
            conds.push("kp.material_id = ?".to_string());
            bind.push(SqlValue::Text(mid.clone()));
        }
        if !sec_filter.is_empty() {
            let ph = vec!["?"; sec_filter.len()].join(", ");
            conds.push(format!("kp.section_id IN ({ph})"));
            for s in sec_filter {
                bind.push(SqlValue::Text(s));
            }
        }
        let sql = format!(
            "SELECT kp.id, kp.title
             FROM knowledge_point kp
             JOIN course c ON c.id = kp.course_id
             LEFT JOIN material km ON km.id = kp.material_id
             WHERE {}
             ORDER BY kp.importance DESC, kp.created_at ASC",
            conds.join(" AND ")
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| Ok((r.get(0)?, r.get(1)?)))?;
        for r in rows {
            target_kps.push(r?);
        }
    }

    let report_course_id = resolved_course_id.unwrap_or_default();
    if target_kps.is_empty() {
        return Ok(PrereqCheckReport {
            course_id: report_course_id,
            overall_status: "no_kp_data".to_string(),
            target_kp_count: 0,
            mastered_count: 0,
            needs_review_count: 0,
            untested_count: 0,
            items: Vec::new(),
        });
    }

    // Collect explicit prerequisite KPs required by target KPs.
    let mut prereq_required_by: HashMap<String, (String, Vec<String>, Vec<String>)> =
        HashMap::new();
    let mut ordered_prereq_ids: Vec<String> = Vec::new();
    let mut seen_prereq: HashSet<String> = HashSet::new();

    for (target_id, target_title) in &target_kps {
        let mut stmt = conn.prepare(
            "SELECT p.id, p.title
             FROM knowledge_point_prereq kpp
             JOIN knowledge_point p ON p.id = kpp.prereq_kp_id
             JOIN course pc ON pc.id = p.course_id
             LEFT JOIN material pm ON pm.id = p.material_id
             WHERE kpp.kp_id = ?1
               AND p.deleted_at IS NULL
               AND pc.deleted_at IS NULL
               AND (p.material_id IS NULL OR pm.deleted_at IS NULL)
             ORDER BY kpp.strength DESC, p.title ASC",
        )?;
        let rows = stmt.query_map([target_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (pid, ptitle) = row?;
            if seen_prereq.insert(pid.clone()) {
                ordered_prereq_ids.push(pid.clone());
            }
            let entry = prereq_required_by
                .entry(pid)
                .or_insert_with(|| (ptitle, Vec::new(), Vec::new()));
            if !entry.1.contains(target_id) {
                entry.1.push(target_id.clone());
                entry.2.push(target_title.clone());
            }
        }
    }

    // If no explicit prerequisite edges exist yet, evaluate the in-scope KPs directly so
    // readiness tracking still provides actionable diagnostics.
    let eval_ids: Vec<(String, String, Vec<String>, Vec<String>)> = if ordered_prereq_ids.is_empty()
    {
        target_kps
            .iter()
            .map(|(id, title)| (id.clone(), title.clone(), Vec::new(), Vec::new()))
            .collect()
    } else {
        ordered_prereq_ids
            .into_iter()
            .filter_map(|pid| {
                prereq_required_by
                    .remove(&pid)
                    .map(|(ptitle, req_ids, req_titles)| (pid, ptitle, req_ids, req_titles))
            })
            .collect()
    };

    let mut items = Vec::with_capacity(eval_ids.len());
    let mut mastered_count = 0usize;
    let mut needs_review_count = 0usize;
    let mut untested_count = 0usize;

    for (kp_id, kp_title, req_ids, req_titles) in eval_ids {
        let (past_attempts, past_accuracy) = kp_attempt_stats(conn, &kp_id)?;
        let status = status_from_stats(past_attempts, past_accuracy).to_string();
        match status.as_str() {
            "mastered" => mastered_count += 1,
            "needs_review" => needs_review_count += 1,
            _ => untested_count += 1,
        }

        let mut c_stmt = conn.prepare(
            "SELECT kpc.chunk_id
             FROM knowledge_point_chunk kpc
             JOIN chunk c ON c.id = kpc.chunk_id
             JOIN material cm ON cm.id = c.material_id
             JOIN course cmc ON cmc.id = cm.course_id
             WHERE kpc.kp_id = ?1 AND cm.deleted_at IS NULL AND cmc.deleted_at IS NULL
             ORDER BY kpc.relevance DESC",
        )?;
        let chunk_ids: Vec<String> = c_stmt
            .query_map([&kp_id], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;

        items.push(PrereqItem {
            kp_id,
            kp_title,
            required_by_kp_ids: req_ids,
            required_by_titles: req_titles,
            status,
            past_attempts,
            past_accuracy,
            chunk_ids,
        });
    }

    let overall_status = if items.is_empty() {
        "no_kp_data"
    } else if needs_review_count > 0 {
        "needs_review"
    } else if untested_count > 0 {
        "untested"
    } else {
        "ready"
    }
    .to_string();

    Ok(PrereqCheckReport {
        course_id: report_course_id,
        overall_status,
        target_kp_count: target_kps.len(),
        mastered_count,
        needs_review_count,
        untested_count,
        items,
    })
}

#[cfg(test)]
mod tests {
    use rusqlite::params;
    use tempfile::tempdir;

    use super::*;
    use crate::db::{now_millis, open_db};
    use crate::materials::{StudyPlanInput, course_create, plan_upsert};

    #[test]
    fn preview_prereq_check_filters_sections_in_plan_scope_and_validates_all_ids() {
        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("preview_scope.db")).unwrap();
        let now = now_millis();

        let course = course_create(&conn, "Preview Scope Course", None).unwrap();
        let mat_id = "mat_prev_1".to_string();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES (?1, ?2, 'pdf', 'Notes', '/tmp/notes.pdf', ?3, 10, 'ready', ?4, ?4)",
            params![mat_id, course.id, "b".repeat(64), now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, title, ord, level, page_start, page_end)
             VALUES ('sec_1', ?1, 'Ch1', 0, 1, 1, 5),
                    ('sec_2', ?1, 'Ch2', 1, 1, 6, 10)",
            params![mat_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, importance, created_at, updated_at)
             VALUES ('kp_s1', ?1, ?2, 'sec_1', 'KP Section 1', 'Summary 1', 3, ?3, ?3),
                    ('kp_s2', ?1, ?2, 'sec_2', 'KP Section 2', 'Summary 2', 2, ?3, ?3)",
            params![course.id, mat_id, now],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Plan Scope".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(course.id.clone()),
                material_ids: vec![mat_id.clone()],
            },
        )
        .unwrap();

        let sec1_only = vec!["sec_1".to_string()];
        let rep_sec1 =
            preview_prereq_check(&conn, None, None, Some(&plan.id), Some(&sec1_only)).unwrap();
        assert_eq!(rep_sec1.target_kp_count, 1);
        assert_eq!(rep_sec1.items.len(), 1);
        assert_eq!(rep_sec1.items[0].kp_id, "kp_s1");

        let sec2_padded = vec!["  sec_2  ".to_string()];
        let rep_sec2 =
            preview_prereq_check(&conn, None, None, Some(&plan.id), Some(&sec2_padded)).unwrap();
        assert_eq!(rep_sec2.target_kp_count, 1);
        assert_eq!(rep_sec2.items.len(), 1);
        assert_eq!(rep_sec2.items[0].kp_id, "kp_s2");

        let empty_secs: Vec<String> = Vec::new();
        let rep_all =
            preview_prereq_check(&conn, None, None, Some(&plan.id), Some(&empty_secs)).unwrap();
        assert_eq!(rep_all.target_kp_count, 2);

        let bad_plan_err =
            preview_prereq_check(&conn, Some(&course.id), None, Some("nonexistent-plan"), None)
                .unwrap_err();
        assert_eq!(bad_plan_err.code, "plan_not_found");

        let bad_mat_err =
            preview_prereq_check(&conn, Some(&course.id), Some("nonexistent-mat"), None, None)
                .unwrap_err();
        assert_eq!(bad_mat_err.code, "material_not_found");
    }

    #[test]
    fn preview_prereq_check_and_context_exclude_soft_deleted_material_kps_and_prereqs() {
        use crate::materials::material_delete;
        use crate::skills::executor::{resolve_scope_context, resolve_scope_context_with_options};

        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("preview_mat_del.db")).unwrap();
        let now = now_millis();

        let c1 = course_create(&conn, "Preview Mat Del C1", None).unwrap();
        let c_only = course_create(&conn, "Preview Only Mat Del", None).unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('pm1_del', ?1, 'pdf', 'PM1.pdf', 'pm1.pdf', 'a', 'ready', ?3, ?3),
                    ('pm2_act', ?1, 'pdf', 'PM2.pdf', 'pm2.pdf', 'b', 'ready', ?3, ?3),
                    ('pm_only_del', ?2, 'pdf', 'Only.pdf', 'only.pdf', 'c', 'ready', ?3, ?3)",
            params![c1.id, c_only.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, importance, created_at, updated_at)
             VALUES ('kp_pm1_del', ?1, 'pm1_del', 'KP_PM1_DEL', 'S1', 5, ?3, ?3),
                    ('kp_pm2_act', ?1, 'pm2_act', 'KP_PM2_ACT', 'S2', 4, ?3, ?3),
                    ('kp_pnull', ?1, NULL, 'KP_PNULL', 'S3', 3, ?3, ?3),
                    ('kp_only_del', ?2, 'pm_only_del', 'KP_ONLY_DEL', 'S4', 5, ?3, ?3)",
            params![c1.id, c_only.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point_prereq (kp_id, prereq_kp_id, strength)
             VALUES ('kp_pm2_act', 'kp_pm1_del', 1.0),
                    ('kp_pm2_act', 'kp_pnull', 0.8)",
            [],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Preview Plan".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(c1.id.clone()),
                material_ids: vec!["pm1_del".to_string(), "pm2_act".to_string()],
            },
        )
        .unwrap();

        material_delete(&mut conn, "pm1_del").unwrap();
        material_delete(&mut conn, "pm_only_del").unwrap();

        let rep_course = preview_prereq_check(&conn, Some(&c1.id), None, None, None).unwrap();
        let rep_course_ids: Vec<&str> = rep_course.items.iter().map(|i| i.kp_id.as_str()).collect();
        assert!(!rep_course_ids.contains(&"kp_pm1_del"));
        assert!(rep_course_ids.contains(&"kp_pnull"));

        let rep_plan = preview_prereq_check(&conn, None, None, Some(&plan.id), None).unwrap();
        let rep_plan_ids: Vec<&str> = rep_plan.items.iter().map(|i| i.kp_id.as_str()).collect();
        assert!(!rep_plan_ids.contains(&"kp_pm1_del"));
        assert!(rep_plan_ids.contains(&"kp_pnull"));

        let rep_only = preview_prereq_check(&conn, Some(&c_only.id), None, None, None).unwrap();
        assert_eq!(rep_only.target_kp_count, 0);
        assert!(rep_only.items.is_empty());

        let scope_c1 = resolve_scope_context(&conn, "course", &c1.id, None).unwrap();
        let ctx_c1 = build_prereq_context(&conn, &scope_c1).unwrap();
        let ctx_c1_ids: Vec<&str> = ctx_c1
            .knowledge_points
            .iter()
            .map(|k| k.id.as_str())
            .collect();
        assert!(!ctx_c1_ids.contains(&"kp_pm1_del"));
        assert!(ctx_c1_ids.contains(&"kp_pm2_act"));
        assert!(ctx_c1_ids.contains(&"kp_pnull"));
        let kp2_ctx = ctx_c1
            .knowledge_points
            .iter()
            .find(|k| k.id == "kp_pm2_act")
            .unwrap();
        assert!(!kp2_ctx.prereq_titles.iter().any(|t| t == "KP_PM1_DEL"));
        assert!(kp2_ctx.prereq_titles.iter().any(|t| t == "KP_PNULL"));

        let scope_only =
            resolve_scope_context_with_options(&conn, "course", &c_only.id, None, true).unwrap();
        let ctx_only = build_prereq_context(&conn, &scope_only).unwrap();
        assert!(ctx_only.knowledge_points.is_empty());
    }

    #[test]
    fn preview_prereq_check_and_context_exclude_attempts_from_soft_deleted_material() {
        use crate::materials::material_delete;
        use crate::skills::executor::resolve_scope_context;

        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("preview_del_att.db")).unwrap();
        let now = now_millis();

        let course = course_create(&conn, "Preview Del Att Course", None).unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('pm1_del', ?1, 'pdf', 'PM1.pdf', 'pm1.pdf', 'a', 'ready', ?2, ?2),
                    ('pm2_act', ?1, 'pdf', 'PM2.pdf', 'pm2.pdf', 'b', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, importance, created_at, updated_at)
             VALUES ('kp_pm2_act', ?1, 'pm2_act', 'KP_PM2_ACT', 'S2', 4, ?2, ?2),
                    ('kp_pnull', ?1, NULL, 'KP_PNULL', 'S3', 3, ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, material_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q_del_mat', ?1, 'pm1_del', 'mcq', 'basic', 'Q Del', '[]', 'A', ?2, ?2),
                    ('q_act_mat', ?1, 'pm2_act', 'mcq', 'basic', 'Q Act', '[]', 'A', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id, weight)
             VALUES ('q_del_mat', 'kp_pm2_act', 1.0),
                    ('q_del_mat', 'kp_pnull', 1.0),
                    ('q_act_mat', 'kp_pm2_act', 1.0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO attempt (id, question_id, answer_json, is_correct, score, max_score, feedback, grading_mode, created_at, updated_at)
             VALUES ('att_del', 'q_del_mat', '\"B\"', 0, 0.0, 1.0, 'Wrong', 'objective', ?1, ?1),
                    ('att_act', 'q_act_mat', '\"A\"', 1, 1.0, 1.0, 'Correct', 'objective', ?1, ?1)",
            params![now],
        )
        .unwrap();

        material_delete(&mut conn, "pm1_del").unwrap();

        let rep = preview_prereq_check(&conn, Some(&course.id), None, None, None).unwrap();
        let item_null = rep.items.iter().find(|i| i.kp_id == "kp_pnull").unwrap();
        assert_eq!(item_null.past_attempts, 0);
        assert_eq!(item_null.past_accuracy, None);
        assert_eq!(item_null.status, "untested");

        let item_m2 = rep.items.iter().find(|i| i.kp_id == "kp_pm2_act").unwrap();
        assert_eq!(item_m2.past_attempts, 1);
        assert_eq!(item_m2.past_accuracy, Some(1.0));
        assert_eq!(item_m2.status, "mastered");

        let scope = resolve_scope_context(&conn, "course", &course.id, None).unwrap();
        let ctx = build_prereq_context(&conn, &scope).unwrap();
        let ctx_null = ctx.knowledge_points.iter().find(|k| k.id == "kp_pnull").unwrap();
        assert_eq!(ctx_null.past_attempts, 0);
        assert_eq!(ctx_null.past_accuracy, None);
        let ctx_m2 = ctx.knowledge_points.iter().find(|k| k.id == "kp_pm2_act").unwrap();
        assert_eq!(ctx_m2.past_attempts, 1);
        assert_eq!(ctx_m2.past_accuracy, Some(1.0));
    }
}
