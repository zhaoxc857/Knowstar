use rusqlite::Connection;
use serde::Serialize;

use crate::db::now_millis;
use crate::error::AppResult;
use crate::learning::review::{ACTIVE_CARD_MATERIAL_SQL, scoped_card_material_match_sql};
use crate::materials::{Material, MaterialKind, ParseStatus};
use crate::tasks::ArtifactSummary;
use crate::tasks::repo::{LEARNING_ARTIFACT, LEARNING_TASK};

mod study_focus;
pub use study_focus::StudyFocus;

pub const DEFAULT_RECENT_LIMIT: usize = 20;
const MAX_RECENT_LIMIT: usize = 100;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeDashboardSummary {
    pub courses_count: i64,
    pub materials_count: i64,
    pub plans_count: i64,
    pub artifacts_count: i64,
    pub active_tasks_count: i64,
    pub due_review_cards_count: i64,
    pub first_due_course_id: Option<String>,
    pub first_due_standalone: bool,
    pub first_due_material_id: Option<String>,
    pub study_focus: Option<StudyFocus>,
    pub recent_materials: Vec<Material>,
    pub recent_artifacts: Vec<ArtifactSummary>,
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

    let source_matches = scoped_card_material_match_sql();
    let (
        courses_count,
        materials_count,
        plans_count,
        artifacts_count,
        active_tasks_count,
        due_review_cards_count,
        first_due_course_id,
        first_due_standalone,
        first_due_material_id,
    ) = conn.query_row(
        &format!("WITH due AS (
            SELECT rc.course_id,rc.due_at,rc.id,c.is_implicit
             FROM review_card rc
             JOIN course c ON c.id = rc.course_id
             LEFT JOIN flashcard fc ON fc.id = rc.flashcard_id
             LEFT JOIN knowledge_point kp_raw ON kp_raw.id = COALESCE(rc.kp_id, fc.kp_id)
             LEFT JOIN material km ON km.id = kp_raw.material_id
             WHERE rc.deleted_at IS NULL
               AND c.deleted_at IS NULL
               AND c.is_implicit != 2 AND (rc.flashcard_id IS NULL OR fc.deleted_at IS NULL)
               AND {ACTIVE_CARD_MATERIAL_SQL}
               AND (kp_raw.id IS NULL OR kp_raw.material_id IS NULL OR km.deleted_at IS NULL)
               AND rc.due_at <= ?1
               AND NOT EXISTS (SELECT 1 FROM rs_course_policy p WHERE p.course_id=rc.course_id AND p.mode='free')
        ), first_due AS (
            SELECT id,course_id,is_implicit FROM due ORDER BY due_at,id LIMIT 1
        ) SELECT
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
             LEFT JOIN course c ON c.id = sp.course_id
             WHERE sp.deleted_at IS NULL AND COALESCE(c.is_implicit, 0) != 2),
            (SELECT COUNT(*)
             FROM artifact a
             LEFT JOIN course c ON c.id = a.course_id
             LEFT JOIN material m ON m.id = a.material_id
             LEFT JOIN course mc ON mc.id = m.course_id
             LEFT JOIN study_plan sp ON sp.id = a.plan_id
             LEFT JOIN course sc ON sc.id = sp.course_id
             WHERE a.deleted_at IS NULL AND {LEARNING_ARTIFACT}
               AND (a.course_id IS NULL OR c.deleted_at IS NULL)
               AND (a.material_id IS NULL OR (m.deleted_at IS NULL AND mc.deleted_at IS NULL))
               AND (a.plan_id IS NULL OR (sp.deleted_at IS NULL AND (sp.course_id IS NULL OR sc.deleted_at IS NULL)))),
            (SELECT COUNT(*)
             FROM task t
             WHERE t.deleted_at IS NULL
               AND {LEARNING_TASK}
               AND t.status IN ('running', 'paused', 'queued', 'awaiting_approval')),
            (SELECT COUNT(*) FROM due),
            (SELECT course_id FROM first_due),
            EXISTS (SELECT 1 FROM first_due WHERE is_implicit=1),
            (SELECT m.id FROM first_due fd
             JOIN review_card rc ON rc.id=fd.id
             JOIN course c ON c.id=fd.course_id
             LEFT JOIN flashcard fc ON fc.id=rc.flashcard_id
             LEFT JOIN knowledge_point kp_raw ON kp_raw.id=COALESCE(rc.kp_id,fc.kp_id)
             LEFT JOIN task src ON src.id=fc.source_task_id
             JOIN material m ON {source_matches}
             WHERE fd.is_implicit=1)"),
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
                r.get(8)?,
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

    Ok(HomeDashboardSummary {
        courses_count,
        materials_count,
        plans_count,
        artifacts_count,
        active_tasks_count,
        due_review_cards_count,
        first_due_course_id,
        first_due_standalone,
        first_due_material_id,
        study_focus: study_focus::choose(conn, now_ms)?,
        recent_materials,
        recent_artifacts,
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
        &format!("SELECT a.id, a.course_id, a.material_id, a.plan_id, a.task_id, a.skill_id, a.stage, a.output_type,
                a.title, a.out_lang, a.detail_tier, a.created_at, a.updated_at
         FROM artifact a
         LEFT JOIN course c ON c.id = a.course_id
         LEFT JOIN material m ON m.id = a.material_id
         LEFT JOIN course mc ON mc.id = m.course_id
         LEFT JOIN study_plan sp ON sp.id = a.plan_id
         LEFT JOIN course sc ON sc.id = sp.course_id
         WHERE a.deleted_at IS NULL AND {LEARNING_ARTIFACT}
           AND (a.course_id IS NULL OR c.deleted_at IS NULL)
           AND (a.material_id IS NULL OR (m.deleted_at IS NULL AND mc.deleted_at IS NULL))
           AND (a.plan_id IS NULL OR (sp.deleted_at IS NULL AND (sp.course_id IS NULL OR sc.deleted_at IS NULL)))
         ORDER BY a.updated_at DESC, a.created_at DESC, a.id DESC
         LIMIT ?1"),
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

#[cfg(test)]
mod tests {
    use rusqlite::params;

    use super::*;
    use crate::db::open_memory;

    #[test]
    fn single_file_navigation_resolves_only_a_card_in_the_scoped_queue() -> AppResult<()> {
        use crate::learning::review::review_due_cards_scoped;

        let db = open_memory()?;
        db.execute_batch(
            "INSERT INTO course(id,title,is_implicit,created_at,updated_at) VALUES ('single','One',1,1,1);
             INSERT INTO material(id,course_id,kind,title,file_path,sha256,parse_status,created_at,updated_at) VALUES
              ('a','single','pdf','Other','a.pdf','a','ready',1,1),
              ('b','single','pdf','Source','b.pdf','b','ready',1,1);
             INSERT INTO section VALUES ('section','b',NULL,1,1,'Section',1,1);
             INSERT INTO knowledge_point(id,course_id,material_id,title,created_at,updated_at) VALUES
              ('ka','single','a','Other',1,1), ('kb','single','b','Source',1,1);
             INSERT INTO task(id,kind,scope_kind,scope_id,status,created_at,updated_at) VALUES
              ('document','skill','material','b','completed',1,1),
              ('part','skill','section','section','completed',1,1);
             INSERT INTO flashcard(id,course_id,material_id,kp_id,source_task_id,front,back,created_at,updated_at)
             VALUES ('file','single','b','ka',NULL,'File','A',1,1),
                    ('task','single',NULL,'ka','document','Task','A',2,2),
                    ('section','single',NULL,NULL,'part','Section','A',3,3),
                    ('topic','single',NULL,'kb',NULL,'Topic','A',4,4);
             INSERT INTO review_card(id,course_id,flashcard_id,front,back,due_at,created_at,updated_at)
               SELECT id,course_id,id,front,back,created_at,created_at,updated_at FROM flashcard;
             INSERT INTO review_card(id,course_id,front,back,due_at,created_at,updated_at)
               VALUES ('legacy','single','Unassigned','A',5,5,5);"
        )?;
        for (id, expected) in [
            ("file", Some("b")),
            ("task", Some("b")),
            ("section", Some("b")),
            ("topic", Some("b")),
            ("legacy", None),
        ] {
            let home = home_dashboard_summary_at(&db, 5, Some(0))?;
            let cid = home.first_due_course_id.as_deref();
            assert_eq!(cid, Some("single"));
            assert_eq!(home.first_due_material_id.as_deref(), expected, "{id}");
            assert_eq!(serde_json::to_value(&home)?["firstDueStandalone"], true);
            let queue = review_due_cards_scoped(
                &db,
                cid,
                None,
                home.first_due_material_id.as_deref(),
                Some(1),
                None,
            )?;
            assert_eq!(queue[0].id, id);
            assert!(review_due_cards_scoped(&db, cid, None, Some("a"), None, None)?.is_empty());
            db.execute("UPDATE review_card SET deleted_at = 9 WHERE id=?", [id])?;
        }
        Ok(())
    }

    #[test]
    fn unassigned_single_file_card_uses_course_scope_even_with_one_active_material() {
        let conn = open_memory().unwrap();
        conn.execute_batch("INSERT INTO course(id,title,is_implicit,created_at,updated_at) VALUES
            ('single','One',1,1,1),('course','Other',0,1,1);
            INSERT INTO material(id,course_id,kind,title,file_path,sha256,parse_status,created_at,updated_at,deleted_at) VALUES
            ('a','single','pdf','Deleted','a.pdf','a','ready',1,1,2),
            ('b','single','pdf','Single','b.pdf','b','ready',1,1,NULL),
            ('c','course','pdf','Other','c.pdf','c','ready',1,1,NULL);
            INSERT INTO review_card(id,course_id,front,back,due_at,created_at,updated_at) VALUES
            ('01','single','one','A',2,1,1),('02','course','two','B',2,1,1);").unwrap();
        let get =
            || serde_json::to_value(home_dashboard_summary_at(&conn, 2, Some(0)).unwrap()).unwrap();
        let single = get();
        assert_eq!(single["firstDueCourseId"], "single");
        assert_eq!(
            single.get("firstDueMaterialId"),
            Some(&serde_json::Value::Null)
        );
        assert_eq!(single["firstDueStandalone"], true);
        let legacy = crate::learning::review::review_due_cards_scoped(
            &conn,
            Some("single"),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(legacy[0].id, "01");
        assert!(
            crate::learning::review::review_due_cards_scoped(
                &conn,
                Some("single"),
                None,
                Some("b"),
                None,
                None
            )
            .unwrap()
            .is_empty()
        );
        conn.execute("INSERT INTO rs_course_policy(course_id,mode,version,updated_at) VALUES('single','free','v',1)",[]).unwrap();
        let other = get();
        assert_eq!(other["firstDueCourseId"], "course");
        assert_eq!(other["firstDueStandalone"], false);
        assert_eq!(
            other.get("firstDueMaterialId"),
            Some(&serde_json::Value::Null)
        );
        conn.execute("UPDATE review_card SET deleted_at=3", [])
            .unwrap();
        let empty = get();
        assert!(empty["firstDueCourseId"].is_null() && empty["firstDueMaterialId"].is_null());
        assert_eq!(empty["firstDueStandalone"], false);
    }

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
        assert_eq!(
            home_dashboard_summary_at(&conn, 1, Some(0))
                .unwrap()
                .due_review_cards_count,
            2
        );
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
            (
                "m_in_del_course",
                "c_deleted",
                "Orphan Material",
                now + 40,
                None,
            ),
            (
                "m_research",
                "__research_library__",
                "Paper PDF",
                now + 50,
                None,
            ),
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
            (
                "a1",
                Some("c_active"),
                Some("m1"),
                Some("p1"),
                "Guide 1",
                now + 10,
                None,
            ),
            (
                "a_del",
                Some("c_active"),
                None,
                None,
                "Deleted Guide",
                now + 20,
                Some(now),
            ),
            (
                "a_del_mat",
                Some("c_active"),
                Some("m_del"),
                None,
                "Stale Mat Guide",
                now + 30,
                None,
            ),
            (
                "a_del_plan",
                Some("c_active"),
                None,
                Some("p_del"),
                "Stale Plan Guide",
                now + 40,
                None,
            ),
        ] {
            conn.execute(
                "INSERT INTO artifact (id, course_id, material_id, plan_id, skill_id, stage, output_type, title, content_md, out_lang, created_at, updated_at, deleted_at)
                 VALUES (?1, ?2, ?3, ?4, 'ks.learn.guide', 'learn', 'guide', ?5, '# hi', 'en-US', ?6, ?6, ?7)",
                params![id, cid, mid, pid, title, updated_at, deleted_at],
            )
            .unwrap();
        }

        // An upgrade can leave project artifacts without an attached course or file.
        conn.execute(
            "INSERT INTO artifact (id, skill_id, stage, output_type, title, content_md, out_lang, created_at, updated_at)
             VALUES ('archive', 'ks.research.notes', 'research', 'guide', 'Legacy', 'text', 'en-US', ?1, ?1)",
            [now],
        ).unwrap();
        conn.execute(
            "INSERT INTO task (id, kind, scope_kind, scope_id, status, created_at, updated_at)
             VALUES ('legacy', 'skill', 'paper', 'legacy', 'running', ?1, ?1)",
            [now],
        )
        .unwrap();
        let legacy = crate::db::RESEARCH_LIBRARY_COURSE_ID;
        assert!(crate::materials::get_course(&conn, legacy).is_err());
        assert!(crate::materials::get_material(&conn, "m_research").is_err());
        assert!(
            crate::materials::material_list(&conn, Some(legacy), false)
                .unwrap()
                .is_empty()
        );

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
            ("rc_archived", "__research_library__", now - 1000, None),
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

        // Recent limit = 1 caps recent lists without affecting aggregate counts
        let capped = home_dashboard_summary_at(&conn, now, Some(1)).unwrap();
        assert_eq!(capped.materials_count, 2);
        assert_eq!(capped.recent_materials.len(), 1);
        assert_eq!(capped.recent_materials[0].id, "m2");
    }
}
