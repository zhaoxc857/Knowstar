use super::*;
use crate::db::{now_millis, open_memory};

const CREATED: i64 = 1_700_000_000_000;

fn fixture() -> AppResult<Connection> {
    let db = open_memory()?;
    db.execute_batch("
        UPDATE study_settings SET enabled=1,started_at=1600000000000;
        INSERT INTO course(id,title,created_at,updated_at,is_implicit)
            VALUES ('c','Course',1,1,0),('solo','Standalone',1,1,1),('other','Archive',1,1,2);
        INSERT INTO material(id,course_id,kind,title,file_path,sha256,parse_status,created_at,updated_at)
            VALUES ('m','c','pdf','Lecture','lecture.pdf','file','ready',1,1);
        INSERT INTO question(id,course_id,material_id,kind,stem,created_at,updated_at)
            VALUES ('q','c','m','tf','Question',1,1),('archived','other',NULL,'tf','Other',1,1);
        INSERT INTO attempt(id,question_id,answer_json,is_correct,created_at,updated_at) VALUES
            ('a','q','true',1,1700000000000,1700000000000),('b','q','false',0,1700000000001,1700000000001),
            ('bad','q','false',0,0,0),('not-study','archived','false',0,1700000000002,1700000000002);
        INSERT INTO review_card(id,course_id,front,back,due_at,created_at,updated_at)
            VALUES('card','solo','Front','Back',1,1,1);
        INSERT INTO review_log(id,card_id,rating,state_before,state_after,reviewed_at,created_at,updated_at)
            VALUES ('r','card',3,'new','review',1700000000001,1700000000001,1700000000001);
    ")?;
    Ok(db)
}

fn count(db: &Connection) -> i64 {
    db.query_row(
        "SELECT COUNT(*) FROM study_event WHERE deleted_at IS NULL",
        [],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn persisted_review_practice_and_task_status_produce_only_their_real_occurrences() -> AppResult<()>
{
    use crate::learning::review_api::{ReviewAttemptEventReq, review_attempt_event};
    use crate::learning::{plan_daily_task_update_status, review_submit_rating};
    let dir = tempfile::tempdir().unwrap();
    let state = crate::backup::tests::make_file_backed_state(dir.path());
    {
        let mut db = state.db_write()?;
        db.execute_batch("INSERT INTO course(id,title,created_at,updated_at) VALUES('c','Course',1,1);
          INSERT INTO question(id,course_id,kind,stem,created_at,updated_at)
            VALUES('q','c','short_answer','What?',1,1);
          INSERT INTO review_card(id,course_id,front,back,due_at,created_at,updated_at)
            VALUES('card','c','One','Two',1,1,1);
          INSERT INTO study_plan(id,title,course_id,created_at,updated_at) VALUES('p','Plan','c',1,1);
          INSERT INTO plan_daily_task(id,plan_id,course_id,stage,title,scheduled_date,created_at,updated_at)
            VALUES('t','p','c','learn','Task','2023-11-14',1,1);")?;
        assert!(review_submit_rating(&mut db, "card", 5).is_err());
        assert_eq!(count(&db), 0);
        let rating = review_submit_rating(&mut db, "card", 3)?;
        db.query_row(
            "SELECT 1 FROM study_event WHERE kind='review' AND occurrence_id=?1",
            [rating.log_id],
            |_| Ok(()),
        )?;
        plan_daily_task_update_status(&db, "t", true)?;
        plan_daily_task_update_status(&db, "t", true)?;
        assert_eq!(count(&db), 2);
        plan_daily_task_update_status(&db, "t", false)?;
        assert_eq!(count(&db), 1);
        plan_daily_task_update_status(&db, "t", true)?;
        assert_eq!(count(&db), 2);
    }
    let mut req = ReviewAttemptEventReq {
        question_id: "q".into(),
        session_id: "s".into(),
        event_id: "e".into(),
        kind: "submit".into(),
        artifact_id: None,
        card_key: None,
        answer_json: Some(r#"{"text":"Answer"}"#.to_owned()),
        score: None,
    };
    let submission = review_attempt_event(&state, req.clone())?;
    assert_eq!(submission.status, "submitted");
    for _ in 0..3 {
        review_attempt_event(&state, req.clone())?;
    }
    req.event_id = "grade".into();
    req.kind = "selfGrade".into();
    req.answer_json = None;
    req.score = Some(1.);
    let result = review_attempt_event(&state, req)?;
    assert_eq!(result.status, "graded");
    let db = state.db_read()?;
    db.query_row(
        "SELECT 1 FROM study_event WHERE kind='practice' AND occurrence_id=?1",
        [result.attempt_id],
        |_| Ok(()),
    )?;
    assert_eq!(count(&db), 3);
    Ok(())
}

#[test]
fn real_submissions_dedupe_while_retries_differentiate_and_rollback_is_atomic() -> AppResult<()> {
    let db = fixture()?;
    for id in ["missing", "bad", "not-study", "a", "a", "a"] {
        attempt(&db, id);
    }
    assert_eq!(count(&db), 1);
    db.query_row("SELECT 1 FROM study_event WHERE kind='practice' AND entity_id='q' AND occurrence_id='a'
        AND course_id='c' AND course_title='Course' AND material_id='m' AND happened_at=1700000000000
        AND source='human_activity'",[], |_|Ok(()))?;
    let tx = db.unchecked_transaction()?;
    attempt(&tx, "b");
    assert_eq!(count(&tx), 2);
    tx.rollback()?;
    attempt(&db, "b");
    rating(&db, "r");
    rating(&db, "r");
    assert_eq!(count(&db), 3);
    db.query_row(
        "SELECT 1 FROM study_event WHERE kind='review' AND course_id IS NULL AND entity_id='card'",
        [],
        |_| Ok(()),
    )?;
    Ok(())
}

#[test]
fn import_respects_pre_migration_cutoff_tombstones_and_half_open_clears() -> AppResult<()> {
    let db = fixture()?;
    assert_eq!(import_history(&db)?, 0);
    db.execute_batch(
        "UPDATE study_settings SET started_at=1700000000002;
        INSERT INTO study_exclusion(start_ms,end_ms,course_id) VALUES
        (1700000000000,1700000000001,'c'), (1700000000001,1700000000002,'');",
    )?;
    assert_eq!(import_history(&db)?, 1);
    db.query_row(
        "SELECT 1 FROM study_event WHERE source='historical_import' AND occurrence_id='b'",
        [],
        |_| Ok(()),
    )?;
    assert_eq!(import_history(&db)?, 0);
    db.execute("UPDATE study_event SET deleted_at=?", [now_millis()])?;
    assert_eq!(import_history(&db)?, 0);
    assert_eq!(count(&db), 0);
    Ok(())
}

#[test]
fn completed_tutor_turn_requires_both_visible_messages_and_ignores_failure() -> AppResult<()> {
    let db = fixture()?;
    db.execute_batch(
        "
        INSERT INTO tutor_session(id,scope_type,scope_id,material_id,title,created_at,updated_at)
            VALUES ('s','material','m','m','Tutor','1','1');
        INSERT INTO tutor_message(id,session_id,role,content,visibility,finish_reason,created_at)
            VALUES ('u','s','user','question','visible',NULL,'1'),
            ('e','s','user','question','visible','failed','1'),
            ('a','s','assistant','answer','visible',NULL,'1'),
            ('tool','s','assistant','call','internal',NULL,'1'),
            ('empty','s','assistant','','visible',NULL,'1');
    ",
    )?;
    for (u, a) in [
        ("u", "empty"),
        ("u", "tool"),
        ("e", "a"),
        ("missing", "a"),
        ("u", "u"),
    ] {
        tutor(&db, u, a, None);
    }
    assert_eq!(count(&db), 0);
    tutor(&db, "u", "a", None);
    tutor(&db, "u", "a", None);
    assert_eq!(count(&db), 1);
    db.query_row(
        "SELECT 1 FROM study_event WHERE kind='tutor' AND entity_id='s' AND course_id='c'
        AND material_id='m' AND occurrence_id='u'",
        [],
        |_| Ok(()),
    )?;
    Ok(())
}

#[test]
fn mirrored_plan_undo_survives_disabling_capture_then_recompletion_is_new() -> AppResult<()> {
    let db = fixture()?;
    db.execute_batch("INSERT INTO study_plan(id,course_id,title,created_at,updated_at) VALUES ('p','c','Plan',1,1);
        INSERT INTO plan_daily_task(id,plan_id,course_id,stage,title,scheduled_date,completed,created_at,updated_at)
            VALUES ('t1','p','c','review','Review','2023-11-14',1,1,1700000000000),
              ('t2','p','c','review','Review','2023-11-14',1,1,1700000000000);
        INSERT INTO rs_task_slot(task_id,occurrence_key,minutes,manual,version)
            VALUES('t1','shared',15,1,'a'),('t2','shared',15,1,'b');")?;
    task(&db, "t1", true, CREATED);
    task(&db, "t2", true, CREATED);
    assert_eq!(count(&db), 1);
    db.execute_batch(
        "UPDATE study_settings SET enabled=0; UPDATE plan_daily_task SET completed=0;",
    )?;
    task(&db, "t2", false, CREATED + 1);
    attempt(&db, "b");
    rating(&db, "r");
    assert_eq!(count(&db), 0);
    db.execute_batch("UPDATE study_settings SET enabled=1; UPDATE plan_daily_task SET completed=1,updated_at=1700000000002;")?;
    task(&db, "t2", true, CREATED + 2);
    assert_eq!(count(&db), 1);
    // An undo and a genuinely new completion may fit within one clock tick.
    db.execute("UPDATE plan_daily_task SET completed=0", [])?;
    task(&db, "t1", false, CREATED + 2);
    db.execute("UPDATE plan_daily_task SET completed=1", [])?;
    task(&db, "t1", true, CREATED + 2);
    assert_eq!(count(&db), 1);
    db.query_row("SELECT 1 FROM study_event WHERE kind='task' AND deleted_at IS NULL AND happened_at=1700000000002",[],|_|Ok(()))?;
    Ok(())
}

#[test]
fn note_autosaves_count_one_edit_session_and_skip_invalid_references() -> AppResult<()> {
    let db = fixture()?;
    db.execute_batch("INSERT INTO learning_quick_note(id,material_id,material_title_snapshot,material_sha256,course_id,
      course_title_snapshot,title,body_markdown,revision,created_at,updated_at)
      VALUES('n','m','Lecture','file','c','Course','Note','Body',1,1700000000000,1700000000000)")?;
    for id in ["not-a-uuid", ""] {
        note(&db, "n", id);
    }
    let edit = uuid::Uuid::new_v4().to_string();
    note(&db, "unknown", &edit);
    assert_eq!(count(&db), 0);
    note(&db, "n", &edit);
    db.execute(
        "UPDATE learning_quick_note SET revision=2,updated_at=updated_at+1",
        [],
    )?;
    note(&db, "n", &edit);
    assert_eq!(count(&db), 1);
    note(&db, "n", &uuid::Uuid::new_v4().to_string());
    assert_eq!(count(&db), 2);
    Ok(())
}
