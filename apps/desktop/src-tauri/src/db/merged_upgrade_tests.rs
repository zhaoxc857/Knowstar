use super::*;

fn scalar(db: &Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |row| row.get(0)).unwrap()
}

// Use the SQL shipped on the figure branch, independently of the current chain.
pub(crate) fn figure_v19(path: &Path) -> Connection {
    let db = open_db_at_schema_version(path, 18).unwrap();
    db.execute_batch(include_str!("../../migrations/0019_figure_review.sql"))
        .unwrap();
    db.execute_batch(
        "PRAGMA user_version = 19;
         INSERT INTO course(id,title,created_at,updated_at) VALUES ('c','Logic',1,1);
         INSERT INTO flashcard(id,course_id,front,back,created_at,updated_at)
             VALUES ('f','c','Front','Back',1,1);
         INSERT INTO review_card(id,course_id,flashcard_id,front,back,reps,due_at,created_at,updated_at)
             VALUES ('r','c','f','Front','Back',1,42,1,1);
         INSERT INTO flashcard_page VALUES ('f','m','original',7);
         INSERT INTO figure_capture VALUES ('img','{}',x'89504E4700FF');
         INSERT INTO figure_card VALUES ('f','img','[]','A');
         INSERT INTO figure_attempt VALUES ('attempt','r',0,'A','independent',1);
         INSERT INTO review_log(id,card_id,rating,state_before,state_after,reviewed_at,
                                created_at,updated_at,elapsed_seconds)
             VALUES ('log','r',3,'new','review',1,1,1,31);",
    ).unwrap();
    db
}

pub(crate) fn assert_figure_history(db: &Connection) {
    assert_eq!(
        scalar(
            db,
            "SELECT count(*) FROM flashcard_page p
             JOIN figure_card f USING(flashcard_id)
             JOIN figure_capture i ON f.capture_id=i.id
             JOIN review_card c ON c.flashcard_id=p.flashcard_id
             JOIN figure_attempt a ON a.card_id=c.id
             JOIN review_log l ON l.card_id=c.id
             WHERE p.page=7 AND p.source_hash='original' AND f.answer='A'
               AND i.png=x'89504E4700FF' AND c.due_at=42 AND c.reps=1
               AND a.outcome='independent' AND a.response='A' AND l.elapsed_seconds=31"
        ),
        1
    );
}

fn assert_merged(db: &Connection) {
    assert_eq!(
        scalar(db, "PRAGMA user_version"),
        i64::from(LATEST_SCHEMA_VERSION)
    );
    assert_eq!(scalar(db, "PRAGMA foreign_keys"), 1);
    assert_eq!(
        scalar(db, "SELECT count(*) FROM pragma_foreign_key_check"),
        0
    );
    assert_eq!(
        scalar(
            db,
            "SELECT count(*) FROM pragma_integrity_check WHERE integrity_check <> 'ok'"
        ),
        0
    );
    assert_eq!(
        scalar(
            db,
            "SELECT count(*) FROM sqlite_schema WHERE type='table' AND name GLOB 'rs_*'"
        ),
        21
    );
    assert_eq!(
        scalar(
            db,
            "SELECT count(*) FROM pragma_table_info('review_log') WHERE name='elapsed_seconds'"
        ),
        1
    );
    db.prepare("SELECT png, mask_json, page, outcome FROM figure_card, figure_capture, flashcard_page, figure_attempt").unwrap();
    db.prepare("SELECT review_question_id FROM learning_evidence")
        .unwrap();
}

#[test]
fn figure_v19_preserves_images_attempts_and_timing_across_restarts() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("figures.sqlite");
    drop(figure_v19(&path));
    for _ in 0..2 {
        let db = open_db(&path).unwrap();
        assert_figure_history(&db);
        assert_merged(&db);
    }
    let db = open_db(&path).unwrap();
    db.execute("DELETE FROM flashcard WHERE id='f'", [])
        .unwrap();
    assert_eq!(scalar(&db, "SELECT count(*) FROM figure_capture"), 0);
}

#[test]
fn new_v18_and_each_review_release_converge_without_fabricating_figure_history() {
    assert_merged(&open_memory().unwrap());
    let root = tempfile::tempdir().unwrap();
    // Each generation stores at least one record in its own tables. Empty
    // tables alone would miss a destructive drop-and-recreate migration.
    let history = [
        (
            19,
            "INSERT INTO rs_bundle VALUES ('req','digest','c',1)",
            "SELECT count(*) FROM rs_bundle WHERE input_digest='digest'",
        ),
        (
            20,
            "INSERT INTO rs_review_quote VALUES ('req','quote','{}','[]',11,99)",
            "SELECT count(*) FROM rs_review_quote WHERE digest='quote' AND expires_at=99",
        ),
        (
            21,
            "INSERT INTO rs_prepare_quote VALUES ('req','prepare','config','finished',11,99)",
            "SELECT count(*) FROM rs_prepare_quote WHERE state='finished' AND config_digest='config'",
        ),
        (
            22,
            "INSERT INTO rs_grade_item VALUES ('req','attempt','digest','{}','done',NULL,'[42]',1)",
            "SELECT count(*) FROM rs_grade_item WHERE state='done' AND result_json='[42]'",
        ),
        (
            23,
            "INSERT INTO rs_day_budget VALUES ('2031-01-02',55,'{}','first',1)",
            "SELECT count(*) FROM rs_day_budget WHERE day='2031-01-02' AND total_minutes=55",
        ),
    ];
    for version in 18..=23 {
        let path = root.path().join(format!("v{version}.sqlite"));
        let old = open_db_at_schema_version(&path, version).unwrap();
        old.execute_batch(
            "INSERT INTO course(id,title,created_at,updated_at) VALUES ('c','Logic',1,1);
             INSERT INTO review_card(id,course_id,front,back,due_at,created_at,updated_at)
                 VALUES ('r','c','Front','Back',42,1,1);
             INSERT INTO review_log(id,card_id,rating,state_before,state_after,reviewed_at,created_at,updated_at)
                 VALUES ('l','r',3,'new','review',1,1,1);",
        ).unwrap();
        for (since, insert, _) in history {
            if version >= since {
                old.execute_batch(insert).unwrap();
            }
        }
        drop(old);
        for _ in 0..2 {
            let db = open_db(&path).unwrap();
            assert_merged(&db);
            for (since, _, query) in history {
                assert_eq!(
                    scalar(&db, query),
                    i64::from(version >= since),
                    "v{version}, {query}"
                );
            }
            assert_eq!(
                scalar(
                    &db,
                    "SELECT count(*) FROM review_log WHERE id='l' AND elapsed_seconds IS NULL"
                ),
                1
            );
            assert_eq!(scalar(&db, "SELECT count(*) FROM figure_attempt"), 0);
        }
    }
}

#[test]
fn figure_bridge_rolls_back_the_whole_branch_on_a_late_collision_and_can_retry() {
    let root = tempfile::tempdir().unwrap();
    let mut db = figure_v19(&root.path().join("interrupted.sqlite"));
    db.execute_batch(
        "CREATE TABLE rs_task_link(sentinel TEXT); INSERT INTO rs_task_link VALUES ('keep');",
    )
    .unwrap();
    assert!(run_migrations(&mut db).is_err());
    assert_eq!(scalar(&db, "PRAGMA user_version"), 19);
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) FROM rs_task_link WHERE sentinel='keep'"
        ),
        1
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) FROM sqlite_schema WHERE name IN ('rs_source','rs_review_run','rs_retest')"
        ),
        0
    );
    assert_figure_history(&db);
    db.execute_batch("DROP TABLE rs_task_link").unwrap();
    run_migrations(&mut db).unwrap();
    assert_merged(&db);
    assert_figure_history(&db);
}

#[test]
fn unrecognized_or_incomplete_layouts_are_rejected_before_writing() {
    let root = tempfile::tempdir().unwrap();
    for (i, (version, damage)) in [
        (17, "DROP TABLE kv"),
        (17, "PRAGMA foreign_keys=OFF;
              INSERT INTO flashcard(id,course_id,front,back,created_at,updated_at)
                  VALUES ('f','missing','front','back',1,1)"),
        (18, "PRAGMA user_version = -1"),
        (18, "PRAGMA user_version = 0"),
        (18, "PRAGMA user_version = 19"),
        (18, "DROP TABLE learning_quick_note_attachment"),
        (19, "DROP TABLE rs_image"),
        (19, "ALTER TABLE rs_source RENAME COLUMN revision TO wrong"),
        (19, "CREATE TABLE figure_attempt(sentinel TEXT)"),
        (19, "DROP INDEX rs_source_current; CREATE INDEX rs_source_current ON rs_source(material_id)"),
        (21, "DROP TABLE rs_prepare_item"),
        (21, "DROP INDEX rs_prepare_one_target"),
        (22, "DROP INDEX rs_one_grade"),
        (
            22,
            "ALTER TABLE learning_evidence DROP COLUMN review_question_id;
             ALTER TABLE learning_evidence ADD COLUMN review_question_id TEXT",
        ),
        (23, "DROP TABLE rs_task_link"),
        (
            LATEST_SCHEMA_VERSION,
            "ALTER TABLE learning_evidence DROP COLUMN review_question_id",
        ),
        (LATEST_SCHEMA_VERSION, "DROP TRIGGER figure_capture_collect"),
    ]
    .into_iter()
    .enumerate()
    {
        let path = root.path().join(format!("damaged{i}.sqlite"));
        let old = open_db_at_schema_version(&path, version).unwrap();
        old.execute_batch(damage).unwrap();
        old.execute_batch("PRAGMA journal_mode=DELETE;").unwrap();
        drop(old);
        let before = std::fs::read(&path).unwrap();
        assert!(
            open_db(&path).is_err(),
            "accepted damaged v{version} after {damage}"
        );
        assert!(
            std::fs::read(&path).unwrap() == before,
            "modified damaged v{version}"
        );
    }
}

#[test]
fn early_v22_and_its_v23_upgrade_gain_the_live_question_binding_without_rewriting_evidence() {
    let root = tempfile::tempdir().unwrap();
    for version in [22, 23] {
        let path = root.path().join(format!("early{version}.sqlite"));
        let mut db = open_db_at_schema_version(&path, version).unwrap();
        // The first v22 release predated this generated column. Upgrading that
        // file directly to v23 also skipped the amended v22 ALTER TABLE.
        db.execute_batch(r#"
            ALTER TABLE learning_evidence DROP COLUMN review_question_id;
            INSERT INTO course(id,title,created_at,updated_at) VALUES('c','Logic',1,1);
            INSERT INTO knowledge_point(id,course_id,title,created_at,updated_at) VALUES('k','c','K',1,1);
            INSERT INTO learning_evidence(id,kp_id,source_kind,score,metadata_json,created_at)
                VALUES ('e','k','review',1,'{"questionId":"original","notes":"keep"}',1);
        "#).unwrap();
        if version == 22 {
            db.execute_batch("CREATE TABLE rs_task_link(sentinel TEXT);")
                .unwrap();
            assert!(run_migrations(&mut db).is_err());
            assert_eq!(scalar(&db, "PRAGMA user_version"), 22);
            assert!(
                db.prepare("SELECT review_question_id FROM learning_evidence")
                    .is_err()
            );
            db.execute_batch("DROP TABLE rs_task_link").unwrap();
        }
        run_migrations(&mut db).unwrap();
        drop(db);
        let db = open_db(&path).unwrap();
        assert_merged(&db);
        assert_eq!(
            scalar(
                &db,
                r#"SELECT count(*) FROM learning_evidence
            WHERE review_question_id='original' AND metadata_json='{"questionId":"original","notes":"keep"}'"#
            ),
            1
        );
        db.execute_batch(
            r#"UPDATE learning_evidence SET metadata_json='{"questionId":"changed"}'"#,
        )
        .unwrap();
        assert_eq!(
            scalar(
                &db,
                "SELECT count(*) FROM learning_evidence WHERE review_question_id='changed'"
            ),
            1
        );
    }
}

#[test]
fn both_complete_branches_do_not_repeat_the_figure_alter_table() {
    let root = tempfile::tempdir().unwrap();
    let mut db = figure_v19(&root.path().join("both.sqlite"));
    db.execute_batch(include_str!("../../migrations/0019_review_sources.sql"))
        .unwrap();
    db.execute_batch("INSERT INTO rs_bundle VALUES ('req','before','c',1)")
        .unwrap();
    run_migrations(&mut db).unwrap();
    assert_merged(&db);
    assert_figure_history(&db);
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) FROM rs_bundle WHERE input_digest='before'"
        ),
        1
    );
}

#[test]
fn figure_v19_does_not_mask_broken_history_or_a_partial_installation() {
    let root = tempfile::tempdir().unwrap();
    for (i, damage) in [
        "DROP TRIGGER figure_capture_collect",
        "ALTER TABLE review_log DROP COLUMN elapsed_seconds",
        "ALTER TABLE review_log DROP COLUMN elapsed_seconds;
         ALTER TABLE review_log ADD COLUMN elapsed_seconds TEXT",
        "ALTER TABLE figure_card RENAME COLUMN mask_json TO wrong",
        "PRAGMA foreign_keys=OFF; UPDATE figure_card SET capture_id='missing';",
    ]
    .into_iter()
    .enumerate()
    {
        let mut db = figure_v19(&root.path().join(format!("partial{i}.sqlite")));
        db.execute_batch(damage).unwrap();
        assert!(run_migrations(&mut db).is_err(), "accepted {damage}");
        assert_eq!(scalar(&db, "PRAGMA user_version"), 19);
        assert_eq!(scalar(&db, "SELECT count(*) FROM figure_capture"), 1);
    }
}
