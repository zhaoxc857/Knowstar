use rusqlite::Connection;
use serde::Serialize;

use crate::db::now_millis;
use crate::error::AppResult;
use crate::learning::review::ACTIVE_CARD_MATERIAL_SQL;
use crate::materials::{Material, MaterialKind, ParseStatus};
use crate::tasks::ArtifactSummary;

pub const DEFAULT_RECENT_LIMIT: usize = 20;
const MAX_RECENT_LIMIT: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeRecentPaper {
    pub id: String,
    pub material_id: Option<String>,
    pub title: String,
    pub year: Option<i32>,
    pub venue: Option<String>,
    pub read_status: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeDashboardSummary {
    pub courses_count: i64,
    pub materials_count: i64,
    pub plans_count: i64,
    pub artifacts_count: i64,
    pub papers_count: i64,
    pub research_projects_count: i64,
    pub active_tasks_count: i64,
    pub due_review_cards_count: i64,
    pub recent_materials: Vec<Material>,
    pub recent_artifacts: Vec<ArtifactSummary>,
    pub recent_papers: Vec<HomeRecentPaper>,
}

pub fn home_dashboard_summary(
    conn: &Connection,
    recent_limit: Option<usize>,
) -> AppResult<HomeDashboardSummary> {
    home_dashboard_summary_at(conn, now_millis(), recent_limit)
}

pub fn home_dashboard_summary_at(
    conn: &Connection,
    now_ms: i64,
    recent_limit: Option<usize>,
) -> AppResult<HomeDashboardSummary> {
    let cap = recent_limit
        .unwrap_or(DEFAULT_RECENT_LIMIT)
        .min(MAX_RECENT_LIMIT) as i64;

    let (
        courses_count,
        materials_count,
        plans_count,
        artifacts_count,
        papers_count,
        research_projects_count,
        active_tasks_count,
        due_review_cards_count,
    ): (i64, i64, i64, i64, i64, i64, i64, i64) = conn.query_row(
        &format!("SELECT
            (SELECT COUNT(*)
             FROM course c
             WHERE c.deleted_at IS NULL AND c.is_implicit = 0),
            (SELECT COUNT(*)
             FROM material m
             JOIN course c ON c.id = m.course_id
             WHERE m.deleted_at IS NULL
               AND c.deleted_at IS NULL
               AND c.is_implicit != 2),
            (SELECT COUNT(*)
             FROM study_plan sp
             WHERE sp.deleted_at IS NULL),
            (SELECT COUNT(*)
             FROM artifact a
             LEFT JOIN course c ON c.id = a.course_id
             LEFT JOIN material m ON m.id = a.material_id
             LEFT JOIN course mc ON mc.id = m.course_id
             LEFT JOIN study_plan sp ON sp.id = a.plan_id
             LEFT JOIN course sc ON sc.id = sp.course_id
             WHERE a.deleted_at IS NULL
               AND (a.course_id IS NULL OR c.deleted_at IS NULL)
               AND (a.material_id IS NULL OR (m.deleted_at IS NULL AND mc.deleted_at IS NULL))
               AND (a.plan_id IS NULL OR (sp.deleted_at IS NULL AND (sp.course_id IS NULL OR sc.deleted_at IS NULL)))),
            (SELECT COUNT(*)
             FROM paper p
             WHERE p.deleted_at IS NULL),
            (SELECT COUNT(*)
             FROM research_project rp
             WHERE rp.deleted_at IS NULL),
            (SELECT COUNT(*)
             FROM task t
             WHERE t.deleted_at IS NULL
               AND t.status IN ('running', 'paused', 'queued', 'awaiting_approval')),
            (SELECT COUNT(*)
             FROM review_card rc
             JOIN course c ON c.id = rc.course_id
             LEFT JOIN flashcard fc ON fc.id = rc.flashcard_id
             LEFT JOIN knowledge_point kp_raw ON kp_raw.id = COALESCE(rc.kp_id, fc.kp_id)
             LEFT JOIN material km ON km.id = kp_raw.material_id
             WHERE rc.deleted_at IS NULL
               AND c.deleted_at IS NULL
               AND (rc.flashcard_id IS NULL OR fc.deleted_at IS NULL)
               AND {ACTIVE_CARD_MATERIAL_SQL}
               AND (kp_raw.id IS NULL OR kp_raw.material_id IS NULL OR km.deleted_at IS NULL)
               AND rc.due_at <= ?1)"),
        [now_ms],
        |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
            ))
        },
    )?;

    let recent_materials = if cap > 0 {
        load_recent_materials(conn, cap)?
    } else {
        Vec::new()
    };
    let recent_artifacts = if cap > 0 {
        load_recent_artifacts(conn, cap)?
    } else {
        Vec::new()
    };
    let recent_papers = if cap > 0 {
        load_recent_papers(conn, cap)?
    } else {
        Vec::new()
    };

    Ok(HomeDashboardSummary {
        courses_count,
        materials_count,
        plans_count,
        artifacts_count,
        papers_count,
        research_projects_count,
        active_tasks_count,
        due_review_cards_count,
        recent_materials,
        recent_artifacts,
        recent_papers,
    })
}

fn load_recent_materials(conn: &Connection, limit: i64) -> AppResult<Vec<Material>> {
    let mut stmt = conn.prepare(
        "SELECT m.id, m.course_id, m.kind, m.title, m.file_path, m.sha256, m.page_count,
                m.parse_status, m.lang, m.vision_used, m.vision_skipped_reason, m.warnings_json,
                m.created_at, m.updated_at
         FROM material m
         JOIN course c ON c.id = m.course_id
         WHERE m.deleted_at IS NULL
           AND c.deleted_at IS NULL
           AND c.is_implicit != 2
         ORDER BY m.updated_at DESC, m.created_at DESC, m.id DESC
         LIMIT ?1",
    )?;
    let rows = stmt.query_map([limit], |row| {
        let kind_raw: String = row.get(2)?;
        let status_raw: String = row.get(7)?;
        let vision_used_i: i64 = row.get(9)?;
        let warnings_json: String = row.get(11)?;
        let warnings: Vec<String> = serde_json::from_str(&warnings_json).unwrap_or_default();
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            kind_raw,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, i32>(6)?,
            status_raw,
            row.get::<_, Option<String>>(8)?,
            vision_used_i != 0,
            row.get::<_, Option<String>>(10)?,
            warnings,
            row.get::<_, i64>(12)?,
            row.get::<_, i64>(13)?,
        ))
    })?;

    let mut out = Vec::new();
    for row in rows {
        let (
            id,
            course_id,
            kind_raw,
            title,
            file_path,
            sha256,
            page_count,
            status_raw,
            lang,
            vision_used,
            vision_skipped_reason,
            warnings,
            created_at,
            updated_at,
        ) = row?;
        out.push(Material {
            id,
            course_id,
            kind: MaterialKind::from_db(&kind_raw)?,
            title,
            file_path,
            sha256,
            page_count,
            parse_status: ParseStatus::from_db(&status_raw)?,
            lang,
            vision_used,
            vision_skipped_reason,
            warnings,
            created_at,
            updated_at,
        });
    }
    Ok(out)
}

fn load_recent_artifacts(conn: &Connection, limit: i64) -> AppResult<Vec<ArtifactSummary>> {
    let mut stmt = conn.prepare(
        "SELECT a.id, a.course_id, a.material_id, a.plan_id, a.task_id, a.skill_id, a.stage, a.output_type,
                a.title, a.out_lang, a.detail_tier, a.created_at, a.updated_at
         FROM artifact a
         LEFT JOIN course c ON c.id = a.course_id
         LEFT JOIN material m ON m.id = a.material_id
         LEFT JOIN course mc ON mc.id = m.course_id
         LEFT JOIN study_plan sp ON sp.id = a.plan_id
         LEFT JOIN course sc ON sc.id = sp.course_id
         WHERE a.deleted_at IS NULL
           AND (a.course_id IS NULL OR c.deleted_at IS NULL)
           AND (a.material_id IS NULL OR (m.deleted_at IS NULL AND mc.deleted_at IS NULL))
           AND (a.plan_id IS NULL OR (sp.deleted_at IS NULL AND (sp.course_id IS NULL OR sc.deleted_at IS NULL)))
         ORDER BY a.updated_at DESC, a.created_at DESC, a.id DESC
         LIMIT ?1",
    )?;
    let rows = stmt.query_map([limit], |row| {
        Ok(ArtifactSummary {
            id: row.get(0)?,
            course_id: row.get(1)?,
            material_id: row.get(2)?,
            plan_id: row.get(3)?,
            task_id: row.get(4)?,
            skill_id: row.get(5)?,
            stage: row.get(6)?,
            output_type: row.get(7)?,
            title: row.get(8)?,
            out_lang: row.get(9)?,
            detail_tier: row.get(10)?,
            created_at: row.get(11)?,
            updated_at: row.get(12)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn load_recent_papers(conn: &Connection, limit: i64) -> AppResult<Vec<HomeRecentPaper>> {
    let mut stmt = conn.prepare(
        "SELECT p.id, p.material_id, p.title, p.year, p.venue, p.read_status, p.updated_at
         FROM paper p
         WHERE p.deleted_at IS NULL
         ORDER BY p.updated_at DESC, p.created_at DESC, p.id DESC
         LIMIT ?1",
    )?;
    let rows = stmt.query_map([limit], |row| {
        Ok(HomeRecentPaper {
            id: row.get(0)?,
            material_id: row.get(1)?,
            title: row.get(2)?,
            year: row.get(3)?,
            venue: row.get(4)?,
            read_status: row.get(5)?,
            updated_at: row.get(6)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use rusqlite::params;

    use super::*;
    use crate::db::open_memory;

    #[test]
    fn home_due_count_matches_review_queue_after_material_deletion() {
        use crate::learning::review_due_cards;
        use crate::materials::material_delete;

        let mut conn = open_memory().unwrap();
        conn.execute_batch(
            "INSERT INTO course (id, title, created_at, updated_at) VALUES ('c', 'Notes', 1, 1);
             INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
                 VALUES ('a', 'c', 'pdf', 'A', 'a.pdf', 'sha_a', 'ready', 1, 1);
             INSERT INTO flashcard (id, course_id, material_id, front, back, created_at, updated_at)
                 VALUES ('direct', 'c', 'a', 'A', 'Answer', 1, 1),
                        ('legacy', 'c', NULL, 'B', 'Answer', 1, 1);
             INSERT INTO review_card (id, course_id, flashcard_id, front, back, due_at, created_at, updated_at)
                 SELECT id, course_id, id, front, back, 1, 1, 1 FROM flashcard;",
        )
        .unwrap();
        assert_eq!(home_dashboard_summary_at(&conn, 1, Some(0)).unwrap().due_review_cards_count, 2);
        material_delete(&mut conn, "a").unwrap();
        let due = review_due_cards(&conn, None, None, None, None).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].id, "legacy");
        let summary = home_dashboard_summary_at(&conn, 1, Some(0)).unwrap();
        assert_eq!(summary.due_review_cards_count, 1);
    }

    #[test]
    fn home_dashboard_summary_counts_accurately_and_excludes_soft_deleted_rows() {
        let conn = open_memory().unwrap();
        let now: i64 = 1_700_000_000_000;

        // Courses: 1 active explicit, 1 soft-deleted explicit, 1 standalone implicit (=1), 1 hidden research (=2)
        conn.execute(
            "INSERT INTO course (id, title, is_implicit, created_at, updated_at, deleted_at)
             VALUES ('c_active', 'Linear Algebra', 0, ?1, ?1, NULL)",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO course (id, title, is_implicit, created_at, updated_at, deleted_at)
             VALUES ('c_deleted', 'Old Course', 0, ?1, ?1, ?1)",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO course (id, title, is_implicit, created_at, updated_at, deleted_at)
             VALUES ('c_standalone', 'Single File', 1, ?1, ?1, NULL)",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO course (id, title, is_implicit, created_at, updated_at, deleted_at)
             VALUES ('__research_library__', 'Research Container', 2, ?1, ?1, NULL)",
            [now],
        )
        .unwrap();

        // Materials:
        // - m1 (c_active, active) -> counted
        // - m2 (c_standalone, active) -> counted
        // - m_del (c_active, soft-deleted) -> excluded
        // - m_in_del_course (c_deleted, not deleted itself) -> excluded (parent course deleted)
        // - m_research (__research_library__, is_implicit=2) -> excluded (matches material_list)
        for (id, cid, title, updated_at, deleted_at) in [
            ("m1", "c_active", "Chapter 1", now + 10, None),
            ("m2", "c_standalone", "Quick Clip", now + 20, None),
            ("m_del", "c_active", "Deleted Material", now + 30, Some(now)),
            ("m_in_del_course", "c_deleted", "Orphan Material", now + 40, None),
            ("m_research", "__research_library__", "Paper PDF", now + 50, None),
        ] {
            conn.execute(
                "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at, deleted_at)
                 VALUES (?1, ?2, 'pdf', ?3, '/tmp/x.pdf', ?1, 10, 'ready', ?4, ?4, ?5)",
                params![id, cid, title, updated_at, deleted_at],
            )
            .unwrap();
        }

        // Plans: 1 active, 1 soft-deleted
        conn.execute(
            "INSERT INTO study_plan (id, title, course_id, created_at, updated_at, deleted_at)
             VALUES ('p1', 'Midterm Plan', 'c_active', ?1, ?1, NULL)",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO study_plan (id, title, course_id, created_at, updated_at, deleted_at)
             VALUES ('p_del', 'Deleted Plan', 'c_active', ?1, ?1, ?1)",
            [now],
        )
        .unwrap();

        // Artifacts:
        // - a1 (active, c_active, m1) -> counted
        // - a_del (soft-deleted) -> excluded
        // - a_del_mat (references soft-deleted m_del) -> excluded
        // - a_del_plan (references soft-deleted p_del) -> excluded
        for (id, cid, mid, pid, title, updated_at, deleted_at) in [
            ("a1", Some("c_active"), Some("m1"), Some("p1"), "Guide 1", now + 10, None),
            ("a_del", Some("c_active"), None, None, "Deleted Guide", now + 20, Some(now)),
            ("a_del_mat", Some("c_active"), Some("m_del"), None, "Stale Mat Guide", now + 30, None),
            ("a_del_plan", Some("c_active"), None, Some("p_del"), "Stale Plan Guide", now + 40, None),
        ] {
            conn.execute(
                "INSERT INTO artifact (id, course_id, material_id, plan_id, skill_id, stage, output_type, title, content_md, out_lang, created_at, updated_at, deleted_at)
                 VALUES (?1, ?2, ?3, ?4, 'ks.learn.guide', 'learn', 'guide', ?5, '# hi', 'en-US', ?6, ?6, ?7)",
                params![id, cid, mid, pid, title, updated_at, deleted_at],
            )
            .unwrap();
        }

        // Papers: 2 active, 1 soft-deleted
        for (id, title, year, updated_at, deleted_at) in [
            ("pap1", "Attention Is All You Need", 2017, now + 5, None),
            ("pap2", "DeepSeek-R1", 2025, now + 15, None),
            ("pap_del", "Removed Paper", 2020, now + 25, Some(now)),
        ] {
            conn.execute(
                "INSERT INTO paper (id, title, year, read_status, created_at, updated_at, deleted_at)
                 VALUES (?1, ?2, ?3, 'unread', ?4, ?4, ?5)",
                params![id, title, year, updated_at, deleted_at],
            )
            .unwrap();
        }

        // Research projects: 1 active, 1 soft-deleted
        conn.execute(
            "INSERT INTO research_project (id, title, status, created_at, updated_at, deleted_at)
             VALUES ('rp1', 'LLM Efficiency', 'active', ?1, ?1, NULL)",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO research_project (id, title, status, created_at, updated_at, deleted_at)
             VALUES ('rp_del', 'Archived Deleted', 'active', ?1, ?1, ?1)",
            [now],
        )
        .unwrap();

        // Tasks: running, paused, queued, awaiting_approval -> 4 active;
        // completed, failed, cancelled, deleted running -> excluded
        for (id, status, deleted_at) in [
            ("t_run", "running", None),
            ("t_pause", "paused", None),
            ("t_queue", "queued", None),
            ("t_wait", "awaiting_approval", None),
            ("t_done", "completed", None),
            ("t_fail", "failed", None),
            ("t_cancel", "cancelled", None),
            ("t_del_run", "running", Some(now)),
        ] {
            conn.execute(
                "INSERT INTO task (id, kind, scope_kind, scope_id, status, created_at, updated_at, deleted_at)
                 VALUES (?1, 'skill', 'course', 'c_active', ?2, ?3, ?3, ?4)",
                params![id, status, now, deleted_at],
            )
            .unwrap();
        }

        // Review cards:
        // - rc_due (c_active, due <= now) -> counted
        // - rc_future (c_active, due > now) -> excluded
        // - rc_deleted (c_active, deleted_at set) -> excluded
        // - rc_del_course (c_deleted, due <= now) -> excluded
        for (id, cid, due_at, deleted_at) in [
            ("rc_due", "c_active", now - 1000, None),
            ("rc_future", "c_active", now + 60_000, None),
            ("rc_deleted", "c_active", now - 1000, Some(now)),
            ("rc_del_course", "c_deleted", now - 1000, None),
        ] {
            conn.execute(
                "INSERT INTO review_card (id, course_id, front, back, due_at, created_at, updated_at, deleted_at)
                 VALUES (?1, ?2, 'Q', 'A', ?3, ?4, ?4, ?5)",
                params![id, cid, due_at, now, deleted_at],
            )
            .unwrap();
        }

        let summary = home_dashboard_summary_at(&conn, now, Some(10)).unwrap();
        assert_eq!(summary.courses_count, 1);
        assert_eq!(summary.materials_count, 2);
        assert_eq!(summary.plans_count, 1);
        assert_eq!(summary.artifacts_count, 1);
        assert_eq!(summary.papers_count, 2);
        assert_eq!(summary.research_projects_count, 1);
        assert_eq!(summary.active_tasks_count, 4);
        assert_eq!(summary.due_review_cards_count, 1);

        // Recent items are ordered by updated_at DESC and exclude soft-deleted rows
        let mat_ids: Vec<&str> = summary
            .recent_materials
            .iter()
            .map(|m| m.id.as_str())
            .collect();
        assert_eq!(mat_ids, vec!["m2", "m1"]);

        let art_ids: Vec<&str> = summary
            .recent_artifacts
            .iter()
            .map(|a| a.id.as_str())
            .collect();
        assert_eq!(art_ids, vec!["a1"]);

        let paper_ids: Vec<&str> = summary
            .recent_papers
            .iter()
            .map(|p| p.id.as_str())
            .collect();
        assert_eq!(paper_ids, vec!["pap2", "pap1"]);

        // Recent limit = 1 caps recent lists without affecting aggregate counts
        let capped = home_dashboard_summary_at(&conn, now, Some(1)).unwrap();
        assert_eq!(capped.materials_count, 2);
        assert_eq!(capped.recent_materials.len(), 1);
        assert_eq!(capped.recent_materials[0].id, "m2");
        assert_eq!(capped.recent_papers.len(), 1);
        assert_eq!(capped.recent_papers[0].id, "pap2");
    }
}
