use super::*;
use rusqlite::types::Value;

fn scalar(conn: &Connection, sql: &str) -> i32 {
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

fn check_integrity(conn: &Connection) {
    assert_eq!(scalar(conn, "PRAGMA user_version"), LATEST_SCHEMA_VERSION);
    assert_eq!(scalar(conn, "PRAGMA foreign_keys"), 1);
    assert_eq!(
        scalar(conn, "SELECT count(*) FROM pragma_foreign_key_check"),
        0
    );
    assert_eq!(
        conn.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
    assert_eq!(
        scalar(
            conn,
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name GLOB 'rs_*'"
        ),
        21
    );
}

fn legacy_rows(conn: &Connection) -> Vec<Vec<Value>> {
    let mut rows = Vec::new();
    for name in [
        "course",
        "material",
        "section",
        "chunk",
        "artifact",
        "artifact_section",
        "learning_quick_note_ref",
        "question",
        "attempt",
        "mistake",
        "study_plan",
        "plan_material",
        "learning_quick_note",
    ] {
        let mut stmt = conn
            .prepare(&format!("SELECT * FROM {name} ORDER BY rowid"))
            .unwrap();
        let cols = stmt.column_count();
        let items = stmt
            .query_map([], |row| {
                (0..cols)
                    .map(|i| row.get(i))
                    .collect::<rusqlite::Result<Vec<Value>>>()
            })
            .unwrap();
        rows.extend(items.map(Result::unwrap));
    }
    rows
}

#[test]
fn preserve_history_trash_original_and_search_on_upgrade() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("old.sqlite");
    let file = temp.path().join("source.pdf");
    std::fs::write(&file, b"%PDF synthetic").unwrap();
    let conn = open_db_at_schema_version(&db, 18).unwrap();
    conn.execute_batch("
        INSERT INTO course(id,title,created_at,updated_at) VALUES ('c','Digital',1,2);
        INSERT INTO material(id,course_id,kind,title,file_path,sha256,parse_status,created_at,updated_at)
            VALUES ('m','c','pdf','Source','source.pdf','sha','ready',1,2);
        INSERT INTO section VALUES ('s','m',NULL,0,1,'First',1,2);
        INSERT INTO chunk(id,section_id,material_id,ord,text,page_start,page_end,token_count)
            VALUES ('k','s','m',0,'needle in legacy text',2,2,4);
        INSERT INTO study_plan(id,title,course_id,created_at,updated_at) VALUES ('p','Exam','c',1,2);
        INSERT INTO plan_material VALUES ('p','m',1);
        INSERT INTO artifact(id,course_id,material_id,skill_id,stage,output_type,title,content_md,out_lang,metadata_json,created_at,updated_at)
            VALUES ('a','c','m','review','review','md','Guide','[page 2](chunk:k)','en-US','{broken',3,4);
        INSERT INTO artifact_section VALUES ('a','s',0);
        INSERT INTO question(id,course_id,material_id,kind,stem,created_at,updated_at)
            VALUES ('q','c','m','tf','Test?',4,4);
        INSERT INTO attempt(id,question_id,answer_json,is_correct,created_at,updated_at) VALUES
            ('first','q','false',0,5,5),('second','q','true',1,9,9);
        INSERT INTO mistake(id,course_id,question_id,attempt_id,created_at,updated_at)
            VALUES ('err','c','q','first',6,6);
        INSERT INTO learning_quick_note VALUES ('n','m','Source','sha','c','Digital','Memo','old text',2,4,6,8);
        INSERT INTO learning_quick_note_ref(id,note_id,kind,source_material_id,source_sha256,page_start,page_end,chunk_id,created_at)
            VALUES ('ref','n','page','m','sha',2,2,'k',5);
    ").unwrap();
    let before = legacy_rows(&conn);
    drop(conn);
    for _ in 0..2 {
        let mut conn = open_db(&db).unwrap();
        run_migrations(&mut conn).unwrap();
        check_integrity(&conn);
        assert_eq!(legacy_rows(&conn), before);
        assert_eq!(scalar(&conn, "SELECT count(*) FROM rs_card_session"), 0);
        assert_eq!(
            scalar(
                &conn,
                "SELECT count(*) FROM chunk_fts WHERE chunk_fts MATCH 'needle'"
            ),
            1
        );
        assert_eq!(std::fs::read(&file).unwrap(), b"%PDF synthetic");
    }
}

#[test]
fn new_and_intermediate_databases_enforce_review_keys() {
    check_integrity(&open_memory().unwrap());
    for version in 18..=LATEST_SCHEMA_VERSION {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("middle.sqlite");
        drop(open_db_at_schema_version(&path, version).unwrap());
        let conn = open_db(&path).unwrap();
        check_integrity(&conn);
        conn.execute_batch("
          INSERT INTO course(id,title,created_at,updated_at) VALUES ('c','C',1,1);
          INSERT INTO material(id,course_id,kind,title,file_path,sha256,parse_status,created_at,updated_at)
            VALUES ('m','c','pdf','M','source.pdf','sha','ready',1,1);
          INSERT INTO rs_source VALUES ('m','old',NULL,'sha','1',2,0,1),('m','now','old','sha','2',2,1,2);
          INSERT INTO rs_page VALUES ('m','now',1,1,'ready','text',NULL,'d','[]','[]');
          INSERT INTO rs_image VALUES ('m','fig','sha','materials/img','image/png',123);
          INSERT INTO rs_page_image VALUES ('m','now',1,0,'fig','embedded'),('m','now',1,1,'fig','embedded');
        ").unwrap();
        conn.execute_batch("
          INSERT INTO rs_prepare_quote VALUES ('q','digest','cfg','quoted',1,2);
          INSERT INTO rs_prepare_item VALUES ('q',0,'m','now','outline',NULL,'[]',NULL,'pending',NULL);
          INSERT INTO rs_prepare_item VALUES ('q',1,'m','now','page',1,'[]',NULL,'pending',NULL);
        ").unwrap();
        for sql in [
            "UPDATE rs_prepare_quote SET state='wrong'",
            "UPDATE rs_prepare_quote SET expires_at=created_at",
            "UPDATE rs_prepare_item SET page=1 WHERE kind='outline'",
            "UPDATE rs_prepare_item SET page=NULL WHERE kind='page'",
            "UPDATE rs_prepare_item SET page=0 WHERE kind='page'",
            "UPDATE rs_prepare_item SET revision='missing'",
            "UPDATE rs_prepare_item SET state='bad'",
            "UPDATE rs_prepare_item SET plan_json='bad'",
            "UPDATE rs_prepare_item SET result_json='bad'",
            "UPDATE rs_prepare_item SET quote_id='missing'",
            "INSERT INTO rs_prepare_item VALUES ('q',2,'m','now','outline',NULL,'[]',NULL,'pending',NULL)",
            "INSERT INTO rs_prepare_item VALUES ('q',2,'m','now','page',1,'[]',NULL,'pending',NULL)",
            "UPDATE rs_source SET is_current=1 WHERE revision='old'",
            "UPDATE rs_page SET state='imaginary'",
            "INSERT INTO rs_chapter VALUES ('m','now','c','local','Ch',2,1,1)",
            "INSERT INTO rs_page_image VALUES ('m','old',1,0,'fig','embedded')",
            "INSERT INTO rs_page_image VALUES ('m','now',1,2,'missing','embedded')",
            "INSERT INTO rs_review_analysis VALUES ('k','m',0,'d','e','{}',2)",
        ] {
            assert_eq!(
                conn.execute(sql, []).unwrap_err().sqlite_error_code(),
                Some(rusqlite::ErrorCode::ConstraintViolation),
                "{sql}"
            );
        }
        assert_eq!(scalar(&conn, "SELECT count(*) FROM rs_source"), 2);
        conn.execute("DELETE FROM material WHERE id='m'", [])
            .unwrap();
        assert_eq!(scalar(&conn, "SELECT count(*) FROM rs_page_image"), 0);
        assert_eq!(scalar(&conn, "SELECT count(*) FROM rs_prepare_item"), 0);
        conn.execute(
            "INSERT INTO rs_bundle VALUES ('request','digest','c',1)",
            [],
        )
        .unwrap();
        assert_eq!(
            conn.execute("DELETE FROM course WHERE id='c'", [])
                .unwrap_err()
                .sqlite_error_code(),
            Some(rusqlite::ErrorCode::ConstraintViolation)
        );
        check_integrity(&conn);
    }
}

#[test]
fn migration_failure_rolls_back_only_the_interrupted_step() {
    let temp = tempfile::tempdir().unwrap();
    let mut conn = open_db_at_schema_version(&temp.path().join("abort.sqlite"), 18).unwrap();
    conn.execute_batch("CREATE TABLE rs_review_version(sentinel TEXT);")
        .unwrap();
    assert!(run_migrations(&mut conn).is_err());
    assert_eq!(scalar(&conn, "PRAGMA user_version"), 19);
    assert_eq!(
        scalar(
            &conn,
            "SELECT count(*) FROM sqlite_master WHERE name='rs_review_quote'"
        ),
        0
    );
    conn.execute_batch("DROP TABLE rs_review_version").unwrap();
    run_migrations(&mut conn).unwrap();
    check_integrity(&conn);
}

#[test]
fn reject_future_file_before_changing_journal_mode() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("newer.sqlite");
    let conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "user_version", LATEST_SCHEMA_VERSION + 1)
        .unwrap();
    drop(conn);
    let before = std::fs::read(&path).unwrap();
    assert!(open_db(&path).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn prepare_schema_installation_is_atomic() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("interrupted.sqlite");
    let mut conn = open_db_at_schema_version(&path, 20).unwrap();
    conn.execute_batch("CREATE TABLE rs_prepare_item(sentinel TEXT);")
        .unwrap();
    assert!(run_migrations(&mut conn).is_err());
    assert_eq!(scalar(&conn, "PRAGMA user_version"), 20);
    assert_eq!(
        scalar(
            &conn,
            "SELECT count(*) FROM sqlite_master WHERE name='rs_prepare_quote'"
        ),
        0
    );
    conn.execute_batch("DROP TABLE rs_prepare_item").unwrap();
    run_migrations(&mut conn).unwrap();
    check_integrity(&conn);
}

#[test]
fn evidence_upgrade_is_atomic_and_does_not_infer_legacy_sessions() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("interrupted.sqlite");
    let mut conn = open_db_at_schema_version(&path, 21).unwrap();
    conn.execute_batch("CREATE TABLE rs_card_event(sentinel TEXT);")
        .unwrap();
    assert!(run_migrations(&mut conn).is_err());
    assert_eq!(scalar(&conn, "PRAGMA user_version"), 21);
    assert_eq!(
        scalar(
            &conn,
            "SELECT count(*) FROM sqlite_master WHERE name='rs_guide_card'"
        ),
        0
    );
    conn.execute_batch("DROP TABLE rs_card_event;").unwrap();
    run_migrations(&mut conn).unwrap();
    check_integrity(&conn);
    assert_eq!(scalar(&conn, "SELECT count(*) FROM rs_card_session"), 0);
}

#[test]
fn evidence_enforces_active_sessions_events_and_claims_without_losing_answers() {
    let db = open_memory().unwrap();
    db.execute_batch("
        INSERT INTO course(id,title,created_at,updated_at) VALUES ('c','Digital',1,1);
        INSERT INTO artifact(id,course_id,skill_id,stage,output_type,title,content_md,out_lang,metadata_json,created_at,updated_at)
            VALUES ('a','c','review','review','md','Guide','Text','en-US','{}',3,4);
        INSERT INTO question(id,course_id,kind,stem,created_at,updated_at)
            VALUES ('q','c','short_answer','Test?',1,1),('r','c','short_answer','New?',1,1);
        INSERT INTO knowledge_point(id,course_id,title,created_at,updated_at) VALUES ('kp','c','Point',1,1);
        INSERT INTO rs_guide_card VALUES ('a','key','q','fp','selfTest');
        INSERT INTO rs_card_session VALUES ('s','q','a','key','future','[1]',10,0,'submitted',10,10);
        INSERT INTO rs_card_event(event_id,session_id,kind,payload_json,created_at)
            VALUES ('e1','s','submit','{}',10),('e2','s','reveal','{}',10);
        INSERT INTO rs_grade_item VALUES ('one','future','snapshot','{}','running',NULL,NULL,10),
            ('two','future','snapshot','{}','quoted',NULL,NULL,10);
        INSERT INTO rs_retest VALUES ('row','batch','c','kp','r',10,'reserved',NULL,NULL,NULL,10);
    ").unwrap();
    assert_eq!(scalar(&db, "SELECT count(*) FROM attempt"), 0);
    assert_eq!(
        scalar(&db, "SELECT seq FROM rs_card_event WHERE event_id='e2'"),
        2
    );
    for sql in [
        "INSERT INTO rs_card_session VALUES ('s2','q',NULL,NULL,NULL,NULL,NULL,0,'started',12,12)",
        "INSERT INTO rs_card_event(event_id,session_id,kind,payload_json,created_at) VALUES ('e1','s','read','{}',12)",
        "INSERT INTO rs_retest VALUES ('row2','another','c','kp','r',10,'started',NULL,NULL,NULL,11)",
        "UPDATE rs_grade_item SET state='running' WHERE quote_id='two'",
        "UPDATE rs_guide_card SET question_id='unknown'",
        "UPDATE rs_card_session SET answer_json='broken'",
        "UPDATE rs_card_event SET payload_json='broken'",
        "UPDATE rs_grade_item SET estimate_json='broken'",
        "UPDATE rs_retest SET request_json='broken'",
        "UPDATE rs_retest SET status='gone'",
    ] {
        assert!(db.execute_batch(sql).is_err(), "{sql}");
    }
    db.execute_batch("DELETE FROM artifact WHERE id='a';")
        .unwrap();
    assert_eq!(scalar(&db, "SELECT count(*) FROM rs_guide_card"), 0);
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) FROM rs_card_session WHERE answer_json='[1]' AND submitted_at=10"
        ),
        1
    );
    assert_eq!(scalar(&db, "SELECT count(*) FROM rs_card_event"), 2);
    check_integrity(&db);
}

#[test]
fn evidence_projects_only_explicit_question_identity_after_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("evidence.sqlite");
    let mut db = open_db_at_schema_version(&path, 21).unwrap();
    db.execute_batch(r#"
        INSERT INTO course(id,title,created_at,updated_at) VALUES('c','Course',1,1);
        INSERT INTO knowledge_point(id,course_id,title,created_at,updated_at) VALUES('k','c','Topic',1,1);
        INSERT INTO learning_evidence(id,kp_id,source_kind,score,metadata_json,created_at) VALUES
          ('a','k','review',0.5,'{"questionId":"x","notes":"hidden"}',1),
          ('b','k','review',0.5,'bad-json',2),
          ('c','k','scaffolding',0.5,'{"questionId":null}',3),
          ('d','k','scaffolding',0.5,'{"questionId":42}',4),
          ('e','k','review',0.5,'{"questionId":" "}',5),
          ('f','k','scaffolding',0.5,'bad-json',6);
    "#).unwrap();
    run_migrations(&mut db).unwrap();
    drop(db);
    let db = open_db(&path).unwrap();
    let get = |id| {
        db.query_row(
            "SELECT review_question_id FROM learning_evidence WHERE id=?1",
            [id],
            |row| row.get::<_, Option<String>>(0),
        )
        .unwrap()
    };
    assert_eq!(get("a").as_deref(), Some("x"));
    assert_eq!(get("b"), None);
    assert_eq!(get("c"), None);
    for id in ["d", "e", "f"] {
        assert_eq!(get(id).as_deref(), Some(""));
    }
    db.execute(
        "UPDATE learning_evidence SET metadata_json='{}' WHERE id='a'",
        [],
    )
    .unwrap();
    assert_eq!(get("a"), None);
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) FROM learning_evidence WHERE metadata_json='bad-json'"
        ),
        2
    );
    check_integrity(&db);
}

#[test]
fn plan_upgrade_preserves_old_schedules_across_interruption() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plans.sqlite");
    let mut db = open_db_at_schema_version(&path, 22).unwrap();
    db.execute_batch("
        INSERT INTO course(id,title,created_at,updated_at) VALUES ('c','Digital',1,1);
        INSERT INTO study_plan(id,title,goal,deadline,course_id,created_at,updated_at)
            VALUES ('p','Exam','pass with confidence',44,'c',1,1);
        INSERT INTO plan_daily_task(id,plan_id,course_id,stage,title,scheduled_date,completed,created_at,updated_at)
            VALUES ('t','p','c','learn','Done','2031-01-02',1,1,1);
        CREATE TABLE rs_task_link(sentinel TEXT);
    ").unwrap();
    assert!(run_migrations(&mut db).is_err());
    assert_eq!(scalar(&db, "PRAGMA user_version"), 22);
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) FROM sqlite_master WHERE name='rs_course_policy'"
        ),
        0
    );
    db.execute_batch("DROP TABLE rs_task_link").unwrap();
    run_migrations(&mut db).unwrap();
    drop(db);
    let db = open_db(&path).unwrap();
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) FROM plan_daily_task t JOIN study_plan p ON p.id=t.plan_id
       WHERE t.id='t' AND t.completed=1 AND t.scheduled_date='2031-01-02'
          AND p.goal='pass with confidence' AND p.deadline=44"
        ),
        1
    );
    assert_eq!(scalar(&db, "SELECT count(*) FROM rs_task_slot"), 0);
    check_integrity(&db);
}

#[test]
fn plan_keys_and_minute_limits_guard_shared_occurrences() {
    let db = open_memory().unwrap();
    db.execute_batch("
        INSERT INTO course(id,title,created_at,updated_at) VALUES ('c','Digital',1,1);
        INSERT INTO study_plan(id,title,course_id,created_at,updated_at) VALUES ('p','Exam','c',1,1);
        INSERT INTO plan_daily_task(id,plan_id,course_id,stage,title,scheduled_date,created_at,updated_at)
            VALUES ('t','p','c','learn','New','2031-01-02',1,1);
        INSERT INTO rs_course_policy VALUES ('c','goal',NULL,'p','pass','2031-01-04','v1',1,'[]',NULL);
        INSERT INTO rs_day_budget VALUES ('2031-01-02',360,'{}','v1',1);
        INSERT INTO rs_task_slot VALUES ('t','same',20,1,1420,NULL,'v1',NULL,0);
        INSERT INTO rs_task_link VALUES ('same','t','sprint','p'),('same','t','daily','p');
    ").unwrap();
    for sql in [
        "INSERT INTO rs_day_budget SELECT * FROM rs_day_budget",
        "UPDATE rs_day_budget SET total_minutes=-1",
        "UPDATE rs_day_budget SET total_minutes=1441",
        "UPDATE rs_day_budget SET day='2031-02-29'",
        "UPDATE rs_day_budget SET allocations_json='bad'",
        "UPDATE rs_course_policy SET cursor_json='bad'",
        "UPDATE rs_day_budget SET allocations_json='[]'",
        "UPDATE rs_course_policy SET exam_minute=1441",
        "UPDATE rs_course_policy SET focus_kp_ids_json='null'",
        "UPDATE rs_task_slot SET completed_day_estimated=1",
        "UPDATE rs_course_policy SET mode='other'",
        "UPDATE rs_course_policy SET goal='unchecked'",
        "UPDATE rs_task_slot SET minutes=0",
        "UPDATE rs_task_slot SET start_minute=1421",
        "UPDATE rs_task_slot SET completed_day='2026-12-32'",
        "UPDATE rs_task_link SET origin='other'",
        "INSERT INTO rs_task_link SELECT * FROM rs_task_link",
        "INSERT INTO rs_task_link VALUES ('different','t','daily','p')",
    ] {
        assert!(db.execute_batch(sql).is_err(), "{sql}");
    }
    assert_eq!(scalar(&db, "SELECT count(*) FROM rs_task_link"), 2);
    db.execute_batch("DELETE FROM plan_daily_task WHERE id='t'")
        .unwrap();
    for table in ["rs_task_link", "rs_task_slot"] {
        assert_eq!(scalar(&db, &format!("SELECT count(*) FROM {table}")), 0);
    }
    check_integrity(&db);
}
