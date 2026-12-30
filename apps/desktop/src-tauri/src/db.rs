use std::path::Path;
use std::sync::Once;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;

use crate::error::{AppError, AppResult};

const MERGED_REVIEW_VERSION: i32 = 24;
pub const LATEST_SCHEMA_VERSION: i32 = 26;
const REVIEW_EVIDENCE_SQL: &str = include_str!("../migrations/0022_review_evidence.sql");
pub const RESEARCH_LIBRARY_COURSE_ID: &str = "__research_library__";

#[cfg(test)]
pub fn ensure_research_library_course(conn: &Connection) -> AppResult<()> {
    let now = now_millis();
    conn.execute(
        "INSERT INTO course (id, title, description, is_implicit, created_at, updated_at, deleted_at)
         VALUES (?1, 'Research Library', 'System container for Research Hub paper PDFs', 2, ?2, ?2, NULL)
         ON CONFLICT(id) DO UPDATE SET
            deleted_at = NULL,
            is_implicit = 2,
            updated_at = excluded.updated_at",
        rusqlite::params![RESEARCH_LIBRARY_COURSE_ID, now],
    )?;
    Ok(())
}

struct Migration {
    version: i32,
    sql: &'static str,
    disable_foreign_keys: bool,
}

const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        sql: include_str!("../migrations/0001_init.sql"),
        disable_foreign_keys: false,
    },
    Migration {
        version: 2,
        sql: include_str!("../migrations/0002_m1.sql"),
        disable_foreign_keys: false,
    },
    Migration {
        version: 3,
        sql: include_str!("../migrations/0003_m2.sql"),
        disable_foreign_keys: false,
    },
    Migration {
        version: 4,
        sql: include_str!("../migrations/0004_m3.sql"),
        disable_foreign_keys: false,
    },
    Migration {
        version: 5,
        sql: include_str!("../migrations/0005_m4_tutor.sql"),
        disable_foreign_keys: false,
    },
    Migration {
        version: 6,
        sql: include_str!("../migrations/0006_m5_skills.sql"),
        disable_foreign_keys: false,
    },
    Migration {
        version: 7,
        sql: include_str!("../migrations/0007_community_skills.sql"),
        disable_foreign_keys: false,
    },
    Migration {
        version: 8,
        sql: include_str!("../migrations/0008_interactive_and_skills.sql"),
        disable_foreign_keys: false,
    },
    Migration {
        version: 9,
        sql: include_str!("../migrations/0009_research_hub.sql"),
        disable_foreign_keys: false,
    },
    Migration {
        version: 10,
        sql: include_str!("../migrations/0010_agent_runtime_and_mastery.sql"),
        disable_foreign_keys: true,
    },
    Migration {
        version: 11,
        sql: include_str!("../migrations/0011_research_workbench.sql"),
        disable_foreign_keys: false,
    },
    Migration {
        version: 12,
        sql: include_str!("../migrations/0012_agent_memory_and_research_lifecycle.sql"),
        disable_foreign_keys: false,
    },
    Migration {
        version: 13,
        sql: include_str!("../migrations/0013_material_annotations.sql"),
        disable_foreign_keys: false,
    },
    Migration {
        version: 14,
        sql: include_str!("../migrations/0014_memory_vec.sql"),
        disable_foreign_keys: false,
    },
    Migration {
        version: 15,
        sql: include_str!("../migrations/0015_usage_cost_snapshot.sql"),
        disable_foreign_keys: false,
    },
    Migration {
        version: 16,
        sql: include_str!("../migrations/0016_tutor_write_receipts.sql"),
        disable_foreign_keys: false,
    },
    Migration {
        version: 17,
        sql: include_str!("../migrations/0017_flashcard_material.sql"),
        disable_foreign_keys: false,
    },
    Migration {
        version: 18,
        sql: include_str!("../migrations/0018_quick_notes.sql"),
        disable_foreign_keys: false,
    },
    Migration {
        version: 19,
        sql: include_str!("../migrations/0019_review_sources.sql"),
        disable_foreign_keys: false,
    },
    Migration {
        version: 20,
        sql: include_str!("../migrations/0020_review_runs.sql"),
        disable_foreign_keys: false,
    },
    Migration {
        version: 21,
        sql: include_str!("../migrations/0021_review_prepare.sql"),
        disable_foreign_keys: false,
    },
    Migration {
        version: 22,
        sql: REVIEW_EVIDENCE_SQL,
        disable_foreign_keys: false,
    },
    Migration {
        version: 23,
        sql: include_str!("../migrations/0023_review_plans.sql"),
        disable_foreign_keys: false,
    },
    // This SQL already shipped as v19 on the figure branch. Keep that file
    // intact so a fresh install and either upgrade have identical constraints.
    Migration {
        version: MERGED_REVIEW_VERSION,
        sql: include_str!("../migrations/0019_figure_review.sql"),
        disable_foreign_keys: false,
    },
    Migration {
        version: 25,
        sql: include_str!("../migrations/0025_workspace_agent.sql"),
        disable_foreign_keys: false,
    },
    Migration {
        version: 26,
        sql: include_str!("../migrations/0026_learning_activity.sql"),
        disable_foreign_keys: false,
    },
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

pub(crate) struct ReviewSchema {
    figures: bool,
    pub(crate) sources: bool,
    missing_question_binding: bool,
}

// Two releases share user_version 19. Never infer the branch from a missing
// table alone, or treat a partially installed branch as a blank database.
// Backup validation also needs this distinction before reading rs_image.
pub(crate) fn review_schema(conn: &Connection, version: i32) -> AppResult<ReviewSchema> {
    let (figures, sources, elapsed, binding): (i32, i32, Option<bool>, Option<i32>) = conn.query_row(
        "SELECT
            (SELECT count(*) FROM main.sqlite_schema WHERE
               (type='table' AND name IN ('flashcard_page','figure_capture','figure_card','figure_attempt'))
               OR (type='index' AND name='flashcard_page_lookup' AND tbl_name='flashcard_page')
               OR (type='trigger' AND name='figure_capture_collect' AND tbl_name='figure_card')),
            (SELECT count(*) FROM main.sqlite_schema WHERE
               (type='table' AND name IN ('rs_bundle','rs_source','rs_page','rs_image','rs_page_image','rs_chapter'))
               OR (type='index' AND name='rs_source_current' AND tbl_name='rs_source')
               OR (type='index' AND name='rs_image_occurrence' AND tbl_name='rs_page_image')),
            (SELECT type='INTEGER' AND hidden=0 FROM pragma_table_xinfo('review_log','main') WHERE name='elapsed_seconds'),
            (SELECT hidden FROM pragma_table_xinfo('learning_evidence','main') WHERE name='review_question_id')",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    // Figures have four tables, an index, a trigger and a timing column.
    // Sources have six tables and two indexes. Both can already coexist.
    match (figures, elapsed, sources) {
        (0, None, 0) if version == 18 => {}
        (6, Some(true), 0) if version == 19 => {}
        (0, None, 8) if (19..MERGED_REVIEW_VERSION).contains(&version) => {}
        (6, Some(true), 8) if version >= 19 => {}
        _ => {
            return Err(AppError::db(format!(
                "Incomplete or unknown review schema v{version}"
            )));
        }
    }
    // The original v22 omitted the final generated column. A direct update
    // from that build to v23 did not revisit v22 either. table_info would
    // hide virtual generated columns, which table_xinfo identifies with 2.
    let missing_question_binding = match (version, binding) {
        (..=21, None) | (22.., Some(2)) => false,
        (22 | 23, None) => true,
        _ => return Err(AppError::db("Invalid learning evidence question binding")),
    };

    // Preparing these statements checks the expected columns without reading
    // image blobs or joining rows. Also check the migrations the file claims.
    conn.prepare(
        "SELECT kv.key, kv.value, kv.updated_at, flashcard.material_id, review_card.reps, review_log.card_id,
                learning_evidence.metadata_json, tutor_message.target_page, learning_quick_note.revision,
                learning_quick_note_ref.note_id, learning_quick_note_attachment.sha256
         FROM main.kv, main.flashcard, main.review_card, main.review_log, main.learning_evidence,
              main.tutor_message, main.learning_quick_note, main.learning_quick_note_ref,
              main.learning_quick_note_attachment",
    )?;
    if figures != 0 {
        conn.prepare(
            "SELECT p.flashcard_id, p.material_id, p.source_hash, p.page, i.id, i.crop_json, i.png,
                    f.flashcard_id, f.capture_id, f.mask_json, f.answer, a.id, a.card_id, a.rep,
                    a.response, a.outcome, a.created_at, l.elapsed_seconds
             FROM main.flashcard_page p, main.figure_capture i, main.figure_card f,
                  main.figure_attempt a, main.review_log l",
        )?;
    }
    if sources != 0 {
        // These indexes enforce a single current source, quote target, live
        // session, active grading claim or reserved retest respectively.
        if conn
            .prepare(
                "WITH required(since, tbl, idx, is_partial) AS (VALUES
                (19, 'rs_source', 'rs_source_current', 1),
                (21, 'rs_prepare_item', 'rs_prepare_one_target', 0),
                (22, 'rs_card_session', 'rs_one_live_session', 1),
                (22, 'rs_grade_item', 'rs_one_grade', 1),
                (22, 'rs_retest', 'rs_one_reserved', 1))
             SELECT 1 FROM required r WHERE r.since <= ?1 AND NOT EXISTS (
                SELECT 1 FROM pragma_index_list(r.tbl, 'main') i
                WHERE i.name=r.idx AND i.[unique]=1 AND i.partial=r.is_partial
             )",
            )?
            .exists([version])?
        {
            return Err(AppError::db("Missing review uniqueness constraint"));
        }
        conn.prepare(
            "SELECT b.request_id, b.input_digest, s.material_id, s.revision, s.is_current, p.page,
                    p.reader_page, p.local_text, i.image_id, i.rel_path, i.sha256, i.byte_len, i.mime,
                    o.image_id, o.role, c.id, c.start_page, c.end_page
             FROM main.rs_bundle b, main.rs_source s, main.rs_page p, main.rs_image i,
                  main.rs_page_image o, main.rs_chapter c",
        )?;
    }
    if version >= 20 {
        conn.prepare(
            "SELECT q.expires_at, r.request_id, a.cache_key, v.artifact_id
             FROM main.rs_review_quote q, main.rs_review_run r, main.rs_review_analysis a, main.rs_review_version v",
        )?;
    }
    if version >= 21 {
        conn.prepare(
            "SELECT q.state, i.plan_json FROM main.rs_prepare_quote q, main.rs_prepare_item i",
        )?;
    }
    if version >= 22 {
        conn.prepare(
            "SELECT g.card_key, s.attempt_id, e.event_id, i.input_digest, r.batch_id
             FROM main.rs_guide_card g, main.rs_card_session s, main.rs_card_event e,
                  main.rs_grade_item i, main.rs_retest r",
        )?;
    }
    if version >= 23 {
        conn.prepare(
            "SELECT p.exam_minute, b.allocations_json, s.completed_day_estimated, l.occurrence_key
             FROM main.rs_course_policy p, main.rs_day_budget b, main.rs_task_slot s, main.rs_task_link l",
        )?;
    }
    if version >= 25 {
        conn.prepare("SELECT r.attempt_id,r.input_digest,r.scope,r.payload,r.reserved_tokens,
            a.delta,a.operation,n.kind,g.session_id,g.task_id
            FROM main.wa_run r,main.wa_receipt a,main.wa_notification n,main.wa_guide g")?;
    }
    if version >= 26 {
        conn.prepare(
            "SELECT p.workspace_id,p.avatar,s.timezone,c.start_ms,r.generation,r.active_at,
                    g.start_ms,g.request_id,e.occurrence_id,m.digest,x.end_ms
             FROM main.local_profile p,main.study_settings s,main.study_coverage c,
                  main.study_session r,main.study_segment g,main.study_event e,
                  main.study_manual_request m,main.study_exclusion x",
        )?;
    }
    Ok(ReviewSchema {
        figures: figures != 0,
        sources: sources != 0,
        missing_question_binding,
    })
}

pub fn run_migrations(conn: &mut Connection) -> AppResult<()> {
    let mut current_version: i32 = conn.query_row("PRAGMA user_version;", [], |row| row.get(0))?;
    if current_version > LATEST_SCHEMA_VERSION {
        return Err(AppError::db(format!(
            "Database schema {current_version} requires a newer version of KnowStar"
        )));
    }
    if current_version < 0
        || (current_version == 0
            && conn
                .prepare("SELECT 1 FROM main.sqlite_schema")?
                .exists([])?)
    {
        return Err(AppError::db("Unrecognized database schema"));
    }
    let review = if current_version >= 18 {
        Some(review_schema(conn, current_version)?)
    } else {
        if current_version > 0 {
            conn.prepare("SELECT key, value, updated_at FROM main.kv")?;
        }
        None
    };
    if (1..MERGED_REVIEW_VERSION).contains(&current_version)
        && conn.prepare("PRAGMA main.foreign_key_check")?.exists([])?
    {
        return Err(AppError::db("Broken foreign keys before review migration"));
    }
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA temp_store = MEMORY;
         PRAGMA cache_size = -32000;
         PRAGMA mmap_size = 268435456;
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 5000;",
    )?;

    if let Some(schema) = review
        && current_version < MERGED_REVIEW_VERSION
        && (schema.figures || schema.missing_question_binding)
    {
        // Complete divergent histories in one transaction. A failure must
        // leave the originating build able to reopen its original database.
        let applied = if schema.sources { current_version } else { 18 };
        let tx = conn.transaction()?;
        if schema.missing_question_binding {
            // Reuse only the final ALTER from the immutable migration. Running
            // all of v22 again would recreate the populated evidence tables.
            let start = REVIEW_EVIDENCE_SQL
                .find("ALTER TABLE learning_evidence ADD COLUMN review_question_id")
                .ok_or_else(|| AppError::db("Missing v22 question binding migration"))?;
            tx.execute(&REVIEW_EVIDENCE_SQL[start..], [])?;
        }
        let through = if schema.figures {
            MERGED_REVIEW_VERSION - 1
        } else {
            MERGED_REVIEW_VERSION
        };
        for migration in MIGRATIONS
            .iter()
            .filter(|m| m.version > applied && m.version <= through)
        {
            tx.execute_batch(migration.sql)?;
        }
        review_schema(&tx, MERGED_REVIEW_VERSION)?;
        tx.pragma_update(None, "user_version", MERGED_REVIEW_VERSION)?;
        tx.commit()?;
        current_version = MERGED_REVIEW_VERSION;
    }

    for migration in MIGRATIONS {
        if current_version < migration.version {
            if migration.disable_foreign_keys {
                conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
                let res: AppResult<()> = (|| {
                    let tx = conn.transaction()?;
                    tx.execute_batch(migration.sql)?;
                    let fk_violations: Vec<(String, i64, String, i64)> = {
                        let mut stmt = tx.prepare("PRAGMA foreign_key_check;")?;
                        let rows = stmt.query_map([], |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, i64>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, i64>(3)?,
                            ))
                        })?;
                        rows.collect::<Result<Vec<_>, _>>()?
                    };
                    if !fk_violations.is_empty() {
                        return Err(AppError::db(format!(
                            "Foreign key check failed during migration v{}: {:?}",
                            migration.version, fk_violations
                        )));
                    }
                    tx.pragma_update(None, "user_version", migration.version)?;
                    tx.commit()?;
                    Ok(())
                })();
                let reenable_res = conn.execute_batch("PRAGMA foreign_keys = ON;");
                res?;
                reenable_res?;
            } else {
                let tx = conn.transaction()?;
                tx.execute_batch(migration.sql)?;
                if migration.version == 26 {
                    let zone = iana_time_zone::get_timezone()
                        .ok()
                        .and_then(|name| name.parse::<chrono_tz::Tz>().ok())
                        .unwrap_or(chrono_tz::UTC);
                    tx.execute("UPDATE study_settings SET timezone=?1", [zone.name()])?;
                }
                tx.pragma_update(None, "user_version", migration.version)?;
                tx.commit()?;
            }
        }
    }

    Ok(())
}

#[cfg(test)]
pub(crate) fn open_db_at_schema_version(path: &Path, max_version: i32) -> AppResult<Connection> {
    ensure_sqlite_vec();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut conn = Connection::open(path)?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA temp_store = MEMORY;
         PRAGMA cache_size = -32000;
         PRAGMA mmap_size = 268435456;
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 5000;",
    )?;

    let current_version: i32 = conn.query_row("PRAGMA user_version;", [], |row| row.get(0))?;
    for migration in MIGRATIONS.iter().filter(|m| m.version <= max_version) {
        if current_version < migration.version {
            if migration.disable_foreign_keys {
                conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
                let tx = conn.transaction()?;
                tx.execute_batch(migration.sql)?;
                tx.pragma_update(None, "user_version", migration.version)?;
                tx.commit()?;
                conn.execute_batch("PRAGMA foreign_keys = ON;")?;
            } else {
                let tx = conn.transaction()?;
                tx.execute_batch(migration.sql)?;
                tx.pragma_update(None, "user_version", migration.version)?;
                tx.commit()?;
            }
        }
    }
    Ok(conn)
}

#[cfg(test)]
mod review_upgrade_tests;

#[cfg(test)]
pub(crate) mod merged_upgrade_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn study_migration_preserves_v24_and_v25() {
        for version in [24, 25] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("isolated.db");
            let source = open_db_at_schema_version(&path, version).unwrap();
            source
                .execute(
                    "INSERT INTO course(id,title,created_at,updated_at) VALUES ('a','A',0,0)",
                    [],
                )
                .unwrap();
            if version == 25 {
                source
                    .execute(
                        "INSERT INTO wa_notification(day,kind,created_at) VALUES ('n','notice',1)",
                        [],
                    )
                    .unwrap();
            }
            drop(source);
            for _ in 0..2 {
                let conn = open_db(&path).unwrap();
                assert_eq!(
                    conn.query_row("SELECT count(*) FROM study_settings", [], |r| r
                        .get::<_, i64>(0))
                        .unwrap(),
                    1
                );
                assert_eq!(
                    conn.query_row("SELECT count(*) FROM course WHERE id='a'", [], |r| r
                        .get::<_, i64>(0))
                        .unwrap(),
                    1
                );
                assert_eq!(
                    conn.query_row("SELECT count(*) FROM wa_notification", [], |r| r
                        .get::<_, i64>(0))
                        .unwrap(),
                    i64::from(version == 25)
                );
            }
        }
    }

    #[test]
    fn upgrade_v16_preserves_legacy_flashcards_without_guessing_a_material() {
        ensure_sqlite_vec();
        let mut conn = Connection::open_in_memory().unwrap();
        for migration in &MIGRATIONS[..16] {
            conn.pragma_update(None, "foreign_keys", !migration.disable_foreign_keys).unwrap();
            conn.execute_batch(migration.sql).unwrap();
            conn.pragma_update(None, "user_version", migration.version).unwrap();
        }
        conn.execute_batch(
            "INSERT INTO course (id, title, created_at, updated_at) VALUES ('c', 'Old', 1, 1);
             INSERT INTO flashcard (id, course_id, front, back, created_at, updated_at)
                 VALUES ('f', 'c', 'Legacy', 'Answer', 1, 1);
             INSERT INTO review_card (id, course_id, flashcard_id, front, back, due_at, created_at, updated_at)
                 VALUES ('r', 'c', 'f', 'Legacy', 'Answer', 10, 1, 1);",
        ).unwrap();

        run_migrations(&mut conn).unwrap();
        run_migrations(&mut conn).unwrap();
        let card: (String, Option<String>, i64) = conn.query_row(
            "SELECT f.front, f.material_id, r.due_at FROM flashcard f
             JOIN review_card r ON r.flashcard_id = f.id WHERE f.id = 'f'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).unwrap();
        assert_eq!(card, ("Legacy".to_string(), None, 10));
        assert!(conn.execute("UPDATE flashcard SET material_id = 'missing'", []).is_err());
    }

    #[test]
    fn migrations_are_idempotent_and_create_schema() {
        assert_eq!(
            MIGRATIONS.last().map(|m| m.version),
            Some(LATEST_SCHEMA_VERSION)
        );
        let mut conn = open_memory().expect("open_memory should succeed");

        let version: i32 = conn
            .query_row("PRAGMA user_version;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, LATEST_SCHEMA_VERSION);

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
            "learning_evidence",
            "research_charter",
            "research_screening",
            "paper_evidence",
            "result_fact",
            "manuscript_section",
            "claim_audit",
            "agent_memories",
            "research_dataset_spec",
            "research_experiment_plan",
            "material_annotation",
            "memory_vec",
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
        assert_eq!(version_after, LATEST_SCHEMA_VERSION);

        // Verify research_charter.epistemic_mode and R4 hot composite indexes exist
        let has_epistemic_col: i32 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('research_charter') WHERE name = 'epistemic_mode'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(has_epistemic_col, 1, "missing research_charter.epistemic_mode");

        for idx_name in [
            "idx_agent_memories_scope",
            "idx_research_dataset_spec_project",
            "idx_research_experiment_plan_project",
            "idx_chunk_material_ord",
            "idx_artifact_course_active_created",
            "idx_artifact_material_active_created",
            "idx_rpp_project_role",
            "idx_material_annotation_mat_page",
        ] {
            let has_idx: i32 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name=?1",
                    [idx_name],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(has_idx, 1, "missing index {idx_name}");
        }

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

        for migration in &MIGRATIONS[..5] {
            let tx = conn.transaction().unwrap();
            tx.execute_batch(migration.sql).unwrap();
            tx.pragma_update(None, "user_version", migration.version).unwrap();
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

        run_migrations(&mut conn).expect("upgrading v5 -> latest should succeed");
        let ver_latest: i32 = conn
            .query_row("PRAGMA user_version;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ver_latest, LATEST_SCHEMA_VERSION);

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

        for migration in &MIGRATIONS[..8] {
            let tx = conn.transaction().unwrap();
            tx.execute_batch(migration.sql).unwrap();
            tx.pragma_update(None, "user_version", migration.version).unwrap();
            tx.commit().unwrap();
        }
        let ver_v8: i32 = conn
            .query_row("PRAGMA user_version;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ver_v8, 8);

        run_migrations(&mut conn).expect("upgrading v8 -> latest should succeed");
        let ver_latest: i32 = conn
            .query_row("PRAGMA user_version;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ver_latest, LATEST_SCHEMA_VERSION);

        for table in [
            "research_project",
            "paper",
            "research_project_paper",
            "paper_citation_edge",
            "paper_note",
            "learning_evidence",
            "research_charter",
            "research_screening",
            "paper_evidence",
            "result_fact",
            "manuscript_section",
            "claim_audit",
            "agent_memories",
            "research_dataset_spec",
            "research_experiment_plan",
            "material_annotation",
            "memory_vec",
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

    #[test]
    fn upgrade_populated_v9_db_to_v11_preserves_all_rows_and_fk_integrity() {
        ensure_sqlite_vec();
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;",
        )
        .unwrap();

        for migration in &MIGRATIONS[..9] {
            let tx = conn.transaction().unwrap();
            tx.execute_batch(migration.sql).unwrap();
            tx.pragma_update(None, "user_version", migration.version).unwrap();
            tx.commit().unwrap();
        }
        let ver_v9: i32 = conn
            .query_row("PRAGMA user_version;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ver_v9, 9);

        let now = now_millis();
        // Populate existing v9 rows across task, task_step, artifact, tutor_session,
        // tutor_message, course, knowledge_point, mistake, and research_project.
        conn.execute(
            "INSERT INTO course (id, title, is_implicit, created_at, updated_at)
             VALUES ('c_v9', 'Algorithms', 0, ?1, ?1)",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, title, summary, created_at, updated_at)
             VALUES ('kp_v9', 'c_v9', 'Dynamic Programming', 'DP fundamentals', ?1, ?1)",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task (
                id, kind, skill_id, scope_kind, scope_id, title, status, params_json,
                total_steps, completed_steps, created_at, updated_at
             ) VALUES (
                't_v9', 'skill', 'ks.learn.guide', 'course', 'c_v9', 'Existing Task', 'completed', '{}',
                1, 1, ?1, ?1
             )",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_step (
                id, task_id, step_key, ord, title, step_kind, status, input_json, output_json,
                created_at, updated_at
             ) VALUES (
                'ts_v9', 't_v9', 'draft', 0, 'Draft', 'llm', 'completed', '{}', '{\"text\":\"ok\"}',
                ?1, ?1
             )",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifact (
                id, course_id, task_id, skill_id, stage, output_type, title, content_md,
                out_lang, created_at, updated_at
             ) VALUES (
                'art_v9', 'c_v9', 't_v9', 'ks.learn.guide', 'learn', 'guide', 'Guide', '# Hi',
                'en-US', ?1, ?1
             )",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tutor_session (id, title, scope_type, scope_id, created_at, updated_at)
             VALUES ('sess_v9', 'Existing Tutor', 'course', 'c_v9', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tutor_message (
                id, session_id, role, content, token_in, token_out, created_at, auto_selected_skills_json
             ) VALUES (
                'msg_v9', 'sess_v9', 'assistant', 'Hello student', 10, 20, '2026-01-01T00:00:01Z', '[\"ks.learn.guide\"]'
             )",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mistake (id, course_id, kp_id, status, error_type, stem, created_at, updated_at)
             VALUES ('m_v9', 'c_v9', 'kp_v9', 'open', 'knowledge_gap', 'What is O(n)?', ?1, ?1)",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO research_project (id, title, status, created_at, updated_at)
             VALUES ('rp_v9', 'LLM Reasoning Survey', 'active', ?1, ?1)",
            [now],
        )
        .unwrap();

        // Confirm v9 rejects `awaiting_approval` and `tool` BEFORE upgrade
        assert!(
            conn.execute(
                "INSERT INTO task (id, kind, scope_kind, scope_id, status, created_at, updated_at)
                 VALUES ('t_bad', 'skill', 'course', 'c_v9', 'awaiting_approval', ?1, ?1)",
                [now]
            )
            .is_err()
        );
        assert!(
            conn.execute(
                "INSERT INTO tutor_message (id, session_id, role, content, created_at)
                 VALUES ('msg_bad', 'sess_v9', 'tool', '{}', '2026-01-01T00:00:02Z')",
                []
            )
            .is_err()
        );

        // Upgrade v9 -> latest
        run_migrations(&mut conn).expect("upgrading populated v9 -> latest should succeed");

        let ver_after: i32 = conn
            .query_row("PRAGMA user_version;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ver_after, LATEST_SCHEMA_VERSION);

        let fk_on: i32 = conn
            .query_row("PRAGMA foreign_keys;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(fk_on, 1, "PRAGMA foreign_keys must remain ON after migration");

        let fk_errors: i64 = conn
            .prepare("PRAGMA foreign_key_check;")
            .unwrap()
            .query_map([], |_| Ok(1i64))
            .unwrap()
            .count() as i64;
        assert_eq!(fk_errors, 0, "foreign_key_check must pass with 0 violations");

        // Verify ZERO data loss and preserved foreign keys (NOT cascade-deleted / NOT nulled)
        let step_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM task_step WHERE id = 'ts_v9' AND task_id = 't_v9'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(step_count, 1, "existing task_step row must not be cascade-deleted");

        let art_task_id: Option<String> = conn
            .query_row("SELECT task_id FROM artifact WHERE id = 'art_v9'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(art_task_id.as_deref(), Some("t_v9"), "artifact.task_id must not be nulled");

        let (agent_id, state_json): (String, String) = conn
            .query_row("SELECT agent_id, state_json FROM tutor_session WHERE id = 'sess_v9'", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!(agent_id, "general_tutor");
        assert_eq!(state_json, "{}");

        let (msg_content, auto_skills, visibility): (String, Option<String>, String) = conn
            .query_row(
                "SELECT content, auto_selected_skills_json, visibility FROM tutor_message WHERE id = 'msg_v9'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(msg_content, "Hello student");
        assert_eq!(auto_skills.as_deref(), Some("[\"ks.learn.guide\"]"));
        assert_eq!(visibility, "visible");

        // Verify new v10 constraints accept `awaiting_approval` and `tool`
        conn.execute(
            "INSERT INTO task (id, kind, scope_kind, scope_id, status, created_at, updated_at)
             VALUES ('t_wait', 'skill', 'course', 'c_v9', 'awaiting_approval', ?1, ?1)",
            [now],
        )
        .expect("task.status='awaiting_approval' should be accepted in v10+");

        conn.execute(
            "INSERT INTO tutor_message (id, session_id, role, content, tool_calls_json, tool_call_id, visibility, created_at)
             VALUES ('msg_tool', 'sess_v9', 'tool', '{\"ok\":true}', NULL, 'call_1', 'internal', '2026-01-01T00:00:02Z')",
            [],
        )
        .expect("tutor_message.role='tool' and visibility='internal' should be accepted in v10+");

        // Verify new v10 mistake columns and learning_evidence FK work
        conn.execute(
            "UPDATE mistake SET flawed_rule = 'forgot base case', invariant_rule = 'check n=0', verified_by_attempt_id = 'att_1' WHERE id = 'm_v9'",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO learning_evidence (id, kp_id, source_kind, score, difficulty_weight, hints_used, confidence, metadata_json, created_at)
             VALUES ('ev_1', 'kp_v9', 'teachback', 0.9, 1.2, 0, 5, '{}', ?1)",
            [now],
        )
        .unwrap();

        // Verify v11 ON DELETE CASCADE from research_project
        conn.execute(
            "INSERT INTO research_charter (project_id, rq, target_venue, status, updated_at)
             VALUES ('rp_v9', 'How does CoT scale?', 'acl', 'draft', ?1)",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO result_fact (id, project_id, fact_code, metric, value, status, created_at, updated_at)
             VALUES ('rf_1', 'rp_v9', 'N001', 'accuracy', '94.2', 'observed', ?1, ?1)",
            [now],
        )
        .unwrap();
        conn.execute("DELETE FROM research_project WHERE id = 'rp_v9'", [])
            .unwrap();
        let charter_left: i64 = conn
            .query_row("SELECT COUNT(*) FROM research_charter WHERE project_id = 'rp_v9'", [], |r| r.get(0))
            .unwrap();
        let facts_left: i64 = conn
            .query_row("SELECT COUNT(*) FROM result_fact WHERE project_id = 'rp_v9'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(charter_left, 0);
        assert_eq!(facts_left, 0);

        // Re-running migrations again is a clean no-op
        run_migrations(&mut conn).unwrap();
    }

    #[test]
    fn upgrade_v12_to_v13_creates_material_annotation_with_checks_and_cascade() {
        ensure_sqlite_vec();
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;",
        )
        .unwrap();

        for migration in &MIGRATIONS[..12] {
            if migration.disable_foreign_keys {
                conn.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
            }
            let tx = conn.transaction().unwrap();
            tx.execute_batch(migration.sql).unwrap();
            tx.pragma_update(None, "user_version", migration.version).unwrap();
            tx.commit().unwrap();
            if migration.disable_foreign_keys {
                conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
            }
        }
        let ver_v12: i32 = conn
            .query_row("PRAGMA user_version;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ver_v12, 12);

        let now = now_millis();
        conn.execute(
            "INSERT INTO course (id, title, is_implicit, created_at, updated_at)
             VALUES ('c_v12', 'Physics', 0, ?1, ?1)",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m_v12', 'c_v12', 'pdf', 'Quantum', '/tmp/q.pdf', 'hash12', 20, 'ready', ?1, ?1)",
            [now],
        )
        .unwrap();

        run_migrations(&mut conn).expect("v12 -> latest upgrade should succeed");
        let ver_after: i32 = conn
            .query_row("PRAGMA user_version;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ver_after, LATEST_SCHEMA_VERSION);

        // Idempotent re-run
        run_migrations(&mut conn).expect("re-running latest migration should be idempotent");

        // Reject invalid kind via CHECK constraint
        assert!(
            conn.execute(
                "INSERT INTO material_annotation (id, material_id, page, kind, created_at, updated_at)
                 VALUES ('a_bad', 'm_v12', 1, 'invalid_kind', ?1, ?1)",
                [now],
            )
            .is_err()
        );

        // Valid insert with defaults
        conn.execute(
            "INSERT INTO material_annotation (id, material_id, page, kind, quote_text, note_text, rects_json, created_at, updated_at)
             VALUES ('a_1', 'm_v12', 3, 'highlight', 'Wave function', 'Core concept', '[{\"x\":0.1,\"y\":0.2,\"width\":0.3,\"height\":0.04}]', ?1, ?1)",
            [now],
        )
        .unwrap();

        let color: String = conn
            .query_row("SELECT color FROM material_annotation WHERE id = 'a_1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(color, "amber");

        // ON DELETE CASCADE from material
        conn.execute("DELETE FROM material WHERE id = 'm_v12'", []).unwrap();
        let remaining: i64 = conn
            .query_row("SELECT COUNT(*) FROM material_annotation WHERE material_id = 'm_v12'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(remaining, 0);
    }

    #[test]
    fn upgrade_v13_to_latest_creates_memory_vec_and_is_idempotent() {
        ensure_sqlite_vec();
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;",
        )
        .unwrap();

        for migration in &MIGRATIONS[..13] {
            if migration.disable_foreign_keys {
                conn.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
            }
            let tx = conn.transaction().unwrap();
            tx.execute_batch(migration.sql).unwrap();
            tx.pragma_update(None, "user_version", migration.version).unwrap();
            tx.commit().unwrap();
            if migration.disable_foreign_keys {
                conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
            }
        }
        let ver_v13: i32 = conn
            .query_row("PRAGMA user_version;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ver_v13, 13);

        let now = now_millis();
        conn.execute(
            "INSERT INTO agent_memories (
                id, scope_kind, scope_id, category, memory_key, content,
                confidence, pinned, access_count, created_at, updated_at
             ) VALUES (
                'mem_v13', 'course', 'c_1', 'finding', 'k1', 'Eigenvalues determine stability',
                0.9, 0, 0, ?1, ?1
             )",
            [now],
        )
        .unwrap();

        run_migrations(&mut conn).expect("v13 -> latest upgrade should succeed");
        let ver_after: i32 = conn
            .query_row("PRAGMA user_version;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ver_after, LATEST_SCHEMA_VERSION);
        conn.prepare("SELECT provider_kind, estimated_cny FROM llm_usage")
            .expect("usage cost snapshots should be available after upgrading");
        conn.prepare("SELECT session_id, action_key, result_json FROM tutor_write_receipt")
            .expect("retries should have a receipt table after upgrading");

        // Idempotent re-run must succeed cleanly
        run_migrations(&mut conn).expect("re-running latest migration should be idempotent");

        // Verify memory_vec supports 1024-dim cosine KNN filtered by scope_kind & scope_id
        let mut emb1 = vec![0.0_f32; 1024];
        emb1[0] = 1.0;
        let bytes1: Vec<u8> = emb1.iter().flat_map(|v| v.to_le_bytes()).collect();
        let mut emb2 = vec![0.0_f32; 1024];
        emb2[1] = 1.0;
        let bytes2: Vec<u8> = emb2.iter().flat_map(|v| v.to_le_bytes()).collect();

        conn.execute(
            "INSERT INTO memory_vec (memory_id, scope_kind, scope_id, embedding) VALUES ('mem_v13', 'course', 'c_1', ?1)",
            [&bytes1],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO memory_vec (memory_id, scope_kind, scope_id, embedding) VALUES ('mem_other', 'course', 'c_2', ?1)",
            [&bytes1],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO memory_vec (memory_id, scope_kind, scope_id, embedding) VALUES ('mem_far', 'course', 'c_1', ?1)",
            [&bytes2],
        )
        .unwrap();

        let (hit_id, dist): (String, f64) = conn
            .query_row(
                "SELECT memory_id, distance
                 FROM memory_vec
                 WHERE embedding MATCH ?1 AND k = 5 AND scope_kind = 'course' AND scope_id = 'c_1'
                 ORDER BY distance ASC",
                [&bytes1],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(hit_id, "mem_v13");
        assert!(dist < 1e-6);

        // Delete removes cleanly from vec0
        conn.execute("DELETE FROM memory_vec WHERE memory_id = 'mem_v13'", [])
            .unwrap();
        let left: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM memory_vec WHERE memory_id = 'mem_v13'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(left, 0);
    }
}
