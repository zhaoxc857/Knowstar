use std::path::Path;
use std::sync::Once;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;

use crate::error::AppResult;

const MIGRATIONS: &[(i32, &str)] = &[
    (1, include_str!("../migrations/0001_init.sql")),
    (2, include_str!("../migrations/0002_m1.sql")),
    (3, include_str!("../migrations/0003_m2.sql")),
    (4, include_str!("../migrations/0004_m3.sql")),
    (5, include_str!("../migrations/0005_m4_tutor.sql")),
    (6, include_str!("../migrations/0006_m5_skills.sql")),
    (7, include_str!("../migrations/0007_community_skills.sql")),
    (8, include_str!("../migrations/0008_interactive_and_skills.sql")),
    (9, include_str!("../migrations/0009_research_hub.sql")),
];

static INIT_SQLITE_VEC: Once = Once::new();

pub fn ensure_sqlite_vec() {
    INIT_SQLITE_VEC.call_once(|| unsafe {
        type SqliteExtInit = unsafe extern "C" fn(
            *mut rusqlite::ffi::sqlite3,
            *mut *mut std::ffi::c_char,
            *const rusqlite::ffi::sqlite3_api_routines,
        ) -> std::ffi::c_int;
        let init_fn: SqliteExtInit =
            std::mem::transmute::<*const (), SqliteExtInit>(sqlite_vec::sqlite3_vec_init as *const ());
        rusqlite::ffi::sqlite3_auto_extension(Some(init_fn));
    });
}

pub fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn open_db(path: &Path) -> AppResult<Connection> {
    ensure_sqlite_vec();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut conn = Connection::open(path)?;
    run_migrations(&mut conn)?;
    Ok(conn)
}

pub fn open_memory() -> AppResult<Connection> {
    ensure_sqlite_vec();
    let mut conn = Connection::open_in_memory()?;
    run_migrations(&mut conn)?;
    Ok(conn)
}

pub fn run_migrations(conn: &mut Connection) -> AppResult<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 5000;",
    )?;

    let current_version: i32 = conn.query_row("PRAGMA user_version;", [], |row| row.get(0))?;

    for &(version, sql) in MIGRATIONS {
        if current_version < version {
            let tx = conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", version)?;
            tx.commit()?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrations_are_idempotent_and_create_schema() {
        let mut conn = open_memory().expect("open_memory should succeed");

        let version: i32 = conn
            .query_row("PRAGMA user_version;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 9);

        let fk: i32 = conn
            .query_row("PRAGMA foreign_keys;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(fk, 1);

        for table in [
            "kv",
            "provider",
            "provider_model",
            "llm_usage",
            "course",
            "material",
            "material_slide",
            "material_cache",
            "section",
            "chunk",
            "chunk_fts",
            "chunk_vec",
            "study_plan",
            "plan_material",
            "knowledge_point",
            "knowledge_point_chunk",
            "knowledge_point_prereq",
            "skill",
            "task",
            "task_step",
            "artifact",
            "artifact_section",
            "question",
            "question_kp",
            "attempt",
            "mistake",
            "mistake_variant",
            "flashcard",
            "review_card",
            "review_log",
            "plan_daily_task",
            "tutor_session",
            "tutor_message",
            "interactive_template",
            "research_project",
            "paper",
            "research_project_paper",
            "paper_citation_edge",
            "paper_note",
        ] {
            let exists: i32 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(exists, 1, "missing table {table}");
        }

        let vec_ver: String = conn
            .query_row("SELECT vec_version()", [], |r| r.get(0))
            .expect("sqlite-vec extension should be loaded");
        assert!(vec_ver.starts_with('v'), "unexpected vec_version: {vec_ver}");

        // Running migrations again must be a no-op without error
        run_migrations(&mut conn).expect("re-running migrations should be idempotent");
        let version_after: i32 = conn
            .query_row("PRAGMA user_version;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version_after, 9);

        // Verify llm_usage M2 columns exist
        for col in ["task_id", "task_step_id"] {
            let has_col: i32 = conn
                .query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('llm_usage') WHERE name = ?1",
                    [col],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(has_col, 1, "missing llm_usage.{col}");
        }

        // Verify skill M5 columns exist
        for col in ["prompt_templates_json", "skill_md"] {
            let has_col: i32 = conn
                .query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('skill') WHERE name = ?1",
                    [col],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(has_col, 1, "missing skill.{col}");
        }

        // Verify tutor_message M5-B column exists
        let has_auto_skills_col: i32 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('tutor_message') WHERE name = 'auto_selected_skills_json'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            has_auto_skills_col, 1,
            "missing tutor_message.auto_selected_skills_json"
        );
    }

    #[test]
    fn fts_triggers_and_vec0_metadata_work() {
        let conn = open_memory().unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO course (id, title, is_implicit, created_at, updated_at) VALUES ('c1', 'Math', 0, ?1, ?1)",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m1', 'c1', 'pdf', 'LinAlg', '/tmp/a.pdf', 'abc', 10, 'ready', ?1, ?1)",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('s1', 'm1', NULL, 0, 1, 'Eigenvalues', 1, 5)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
             VALUES ('ch1', 's1', 'm1', 0, '矩阵特征值与特征向量分解定理', 2, 2, NULL, 16)",
            [],
        )
        .unwrap();

        let fts_hits: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM chunk_fts WHERE chunk_fts MATCH '\"特征值\"'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(fts_hits, 1);

        // Update chunk text -> trigger updates FTS index
        conn.execute(
            "UPDATE chunk SET text = '线性代数奇异值分解' WHERE id = 'ch1'",
            [],
        )
        .unwrap();
        let old_hits: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM chunk_fts WHERE chunk_fts MATCH '\"特征值\"'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(old_hits, 0);
        let new_hits: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM chunk_fts WHERE chunk_fts MATCH '\"奇异值\"'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(new_hits, 1);

        // Insert vector into chunk_vec with material_id metadata & cosine metric
        let mut emb = vec![0.0_f32; 1024];
        emb[0] = 1.0;
        let bytes: Vec<u8> = emb.iter().flat_map(|v| v.to_le_bytes()).collect();
        conn.execute(
            "INSERT INTO chunk_vec (chunk_id, material_id, embedding) VALUES ('ch1', 'm1', ?1)",
            [&bytes],
        )
        .unwrap();

        let (hit_id, dist): (String, f64) = conn
            .query_row(
                "SELECT chunk_id, distance FROM chunk_vec WHERE embedding MATCH ?1 AND k = 5 AND material_id IN ('m1') ORDER BY distance ASC",
                [&bytes],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(hit_id, "ch1");
        assert!(dist < 1e-6);

        // Delete chunk -> FTS trigger clears index
        conn.execute("DELETE FROM chunk WHERE id = 'ch1'", [])
            .unwrap();
        let after_delete: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM chunk_fts WHERE chunk_fts MATCH '\"奇异值\"'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(after_delete, 0);
    }

    #[test]
    fn upgrade_populated_v5_db_to_v6_preserves_rows_and_populates_m5_defaults() {
        ensure_sqlite_vec();
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;",
        )
        .unwrap();

        for &(version, sql) in &MIGRATIONS[..5] {
            let tx = conn.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", version).unwrap();
            tx.commit().unwrap();
        }
        let ver_v5: i32 = conn
            .query_row("PRAGMA user_version;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ver_v5, 5);

        let now = now_millis();
        conn.execute(
            "INSERT INTO skill (
                id, slug, version, source, stage, scope_json,
                name_json, description_json, definition_yaml, enabled,
                created_at, updated_at
             ) VALUES (
                'row_v5_1', 'custom.v5-legacy', '1.0.0', 'custom', 'learn', '[\"course\"]',
                '{\"zh-CN\":\"旧技能\",\"en-US\":\"Legacy Skill\"}',
                '{\"zh-CN\":\"描述\",\"en-US\":\"Desc\"}',
                'id: custom.v5-legacy\nversion: 1.0.0\n', 1, ?1, ?1
             )",
            [now],
        )
        .unwrap();

        run_migrations(&mut conn).expect("upgrading v5 -> v9 should succeed");
        let ver_v9: i32 = conn
            .query_row("PRAGMA user_version;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ver_v9, 9);

        let (slug, pt_json, skill_md, attribution_json): (
            String,
            String,
            Option<String>,
            Option<String>,
        ) = conn
            .query_row(
                "SELECT slug, prompt_templates_json, skill_md, attribution_json FROM skill WHERE id = 'row_v5_1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(slug, "custom.v5-legacy");
        assert_eq!(pt_json, "{}");
        assert!(skill_md.is_none());
        assert!(attribution_json.is_none());
    }

    #[test]
    fn upgrade_v8_to_v9_creates_research_hub_tables() {
        ensure_sqlite_vec();
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;",
        )
        .unwrap();

        for &(version, sql) in &MIGRATIONS[..8] {
            let tx = conn.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", version).unwrap();
            tx.commit().unwrap();
        }
        let ver_v8: i32 = conn
            .query_row("PRAGMA user_version;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ver_v8, 8);

        run_migrations(&mut conn).expect("upgrading v8 -> v9 should succeed");
        let ver_v9: i32 = conn
            .query_row("PRAGMA user_version;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ver_v9, 9);

        for table in [
            "research_project",
            "paper",
            "research_project_paper",
            "paper_citation_edge",
            "paper_note",
        ] {
            let exists: i32 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(exists, 1, "missing upgraded table {table}");
        }
    }
}
