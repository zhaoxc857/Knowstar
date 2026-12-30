use super::*;
use crate::learning::review::{rate_card, review_due_cards};
use std::io::Cursor;

fn seed(db: &Connection) {
    db.execute_batch(
        "INSERT INTO course(id,title,created_at,updated_at) VALUES ('c','Logic',1,1);
         INSERT INTO material(id,course_id,kind,title,file_path,sha256,page_count,parse_status,created_at,updated_at)
         VALUES('m','c','pdf','Logic','a.pdf','sha',10,'ready',1,1);"
    ).unwrap();
}
fn fixture() -> Connection {
    let db = crate::db::open_memory().unwrap();
    seed(&db);
    db
}
fn input() -> FigureCardInput {
    serde_json::from_value(serde_json::json!({
        "materialId":"m","source":{"page":8,"sourceHash":"sha"},
        "crop":{"x":0.1,"y":0.1,"width":0.8,"height":0.7},
        "masks":[{"x":0.2,"y":0.3,"width":0.4,"height":0.1},
            {"x":0.1,"y":0.5,"width":0.5,"height":0.1}],
        "answers":["AB",""],"pngBase64":""
    }))
    .unwrap()
}
fn png(w: u32) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(w, 40)
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    crate::quick_notes::decode_upload(&STANDARD.encode(out.into_inner())).unwrap()
}
fn count(db: &Connection, table: &str) -> i64 {
    db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

#[test]
fn upgrade_and_resave_preserve_targets_and_history() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    let old = crate::db::open_db_at_schema_version(&path, 18).unwrap();
    seed(&old);
    old.execute_batch("INSERT INTO review_card(id,course_id,front,back,due_at,created_at,updated_at) VALUES('legacy','c','A','B',1,1,1);").unwrap();
    drop(old);
    let mut db = crate::db::open_db(&path).unwrap();
    crate::db::run_migrations(&mut db).unwrap();
    let ids = create_cards(&mut db, input(), png(50)).unwrap();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    assert_eq!(count(&db, "figure_capture"), 1);
    assert_eq!(create_cards(&mut db, input(), png(50)).unwrap(), ids);
    let other = create_cards(&mut db, input(), png(55)).unwrap();
    assert_ne!(ids[0], other[0]);
    assert_eq!(links(&db, "m", "sha").unwrap().len(), 4);
    let cards = crate::learning::flashcards_list(&db, Some("c"), None).unwrap();
    assert_eq!(cards.len(), 4);
    assert!(cards.iter().all(|card| card.visual));
    assert!(links(&db, "m", "stale").unwrap().is_empty());
    let old_result = rate_card(&mut db, "legacy", 2, Some(41), None).unwrap();
    assert_eq!(old_result.card.mean_seconds, Some(41.0));
    assert!(!old_result.card.visual);
    assert_eq!(count(&db, "review_card"), 5);
}

#[test]
fn no_independent_credit_for_reveal_replay_missing_or_ambiguous_keys() {
    let mut db = fixture();
    let ids = create_cards(&mut db, input(), png(50)).unwrap();
    let id = &ids[0];
    assert!(rate_card(&mut db, id, 3, None, None).is_err());
    let first = reveal(&mut db, id, 0, "", false).unwrap();
    let replay = reveal(&mut db, id, 0, "AB", false).unwrap();
    assert_eq!(replay.attempt_id, first.attempt_id);
    assert_eq!(replay.outcome, "assisted");
    assert_eq!(
        prompt(&db, id).unwrap().previous.unwrap().outcome,
        "assisted"
    );
    assert_eq!(
        reveal(&mut db, &ids[1], 0, "yes", false).unwrap().outcome,
        "ungraded"
    );
    assert_eq!(count(&db, "review_log"), 0);
    assert!(rate_card(&mut db, &ids[1], 4, None, Some(&first.attempt_id)).is_err());
    let result = rate_card(&mut db, id, 3, Some(25), Some(&first.attempt_id)).unwrap();
    assert!(result.card.visual);
    assert!(rate_card(&mut db, id, 3, None, Some(&first.attempt_id)).is_err());
    assert!(reveal(&mut db, id, 0, "AB", false).is_err());
    assert_eq!(prompt(&db, id).unwrap().independent_count, 0);
    let check = reveal(&mut db, id, 1, " AB ", false).unwrap();
    assert_eq!(check.outcome, "independent");
    let rated = rate_card(&mut db, id, 4, Some(15), Some(&check.attempt_id)).unwrap();
    assert_eq!(rated.card.mean_seconds, Some(20.0));
    assert_eq!(prompt(&db, id).unwrap().independent_count, 1);
    assert_eq!(
        reveal(&mut db, id, 2, "A B", false).unwrap().outcome,
        "ungraded"
    );
    assert_eq!(count(&db, "mistake"), 0);
    assert_eq!(count(&db, "attempt"), 0);
}

#[test]
fn invalid_batch_rolls_back_and_stale_source_never_reschedules() {
    let mut db = fixture();
    let mut broken = input();
    broken.masks[1].height = 0.9;
    assert!(create_cards(&mut db, broken, png(50)).is_err());
    for table in [
        "review_card",
        "figure_capture",
        "flashcard_page",
        "flashcard",
    ] {
        assert_eq!(count(&db, table), 0);
    }
    let ids = create_cards(&mut db, input(), png(50)).unwrap();
    let attempt = reveal(&mut db, &ids[0], 0, "AB", true).unwrap();
    assert_eq!(attempt.outcome, "assisted");
    db.execute("UPDATE material SET sha256='replaced'", [])
        .unwrap();
    assert!(prompt(&db, &ids[0]).is_err());
    assert!(rate_card(&mut db, &ids[0], 3, None, Some(&attempt.attempt_id)).is_err());
    assert!(create_cards(&mut db, input(), png(50)).is_err());
    db.execute("UPDATE material SET sha256='sha'", []).unwrap();
    db.execute("UPDATE figure_capture SET png=X'0012'", [])
        .unwrap();
    assert!(reveal(&mut db, &ids[1], 0, "x", false).is_err());
    assert_eq!(count(&db, "review_log"), 0);
}

#[test]
fn explicit_sprint_window_can_read_five_hundred_overdue_cards() {
    let db = fixture();
    db.execute_batch(
        "WITH RECURSIVE nums(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM nums WHERE n<500)
      INSERT INTO review_card(id,course_id,front,back,due_at,created_at,updated_at)
      SELECT 'rc'||n,'c','A','B',1,1,1 FROM nums",
    )
    .unwrap();
    assert_eq!(
        review_due_cards(&db, None, None, None, None).unwrap().len(),
        50
    );
    assert_eq!(
        review_due_cards(&db, None, None, Some(1000), None)
            .unwrap()
            .len(),
        500
    );
}

#[test]
fn only_explicit_pages_and_traceable_unresolved_mistakes_link_back() {
    use crate::learning::review::{CreateFlashcardInput, create_flashcard_at};
    let mut db = fixture();
    let card = CreateFlashcardInput {
        course_id: None,
        material_id: Some("m".into()),
        kp_id: None,
        plan_id: None,
        tags: None,
        front: "Rule?".into(),
        back: "Wrap around".into(),
    };
    create_flashcard_at(&mut db, card.clone(), None).unwrap();
    assert!(
        create_flashcard_at(
            &mut db,
            card.clone(),
            Some(CardPageSource {
                page: 11,
                source_hash: "sha".into(),
            })
        )
        .is_err()
    );
    assert_eq!(count(&db, "review_card"), 1);
    assert!(links(&db, "m", "sha").unwrap().is_empty());
    create_flashcard_at(&mut db, card, Some(input().source)).unwrap();
    db.execute_batch(
        "INSERT INTO section(id,material_id,ord,level,title,page_start,page_end) VALUES ('s','m',0,0,'Logic',1,10);
         INSERT INTO chunk(id,section_id,material_id,ord,text,page_start,page_end,token_count)
            VALUES ('slice','s','m',0,'group',7,8,1);
         INSERT INTO knowledge_point(id,course_id,material_id,title,created_at,updated_at)
            VALUES ('k','c','m','Adjacency',1,1);
         INSERT INTO knowledge_point_chunk(kp_id,chunk_id) VALUES ('k','slice');
         INSERT INTO mistake(id,course_id,kp_id,stem,notes,created_at,updated_at)
            VALUES ('wrong','c','k','Can I group these?','reread',1,1),
                   ('other','c',NULL,'unrelated','',1,1);"
    ).unwrap();
    let results = links(&db, "m", "sha").unwrap();
    assert_eq!(results.len(), 2);
    let text = results.iter().find(|v| v.kind == "card").unwrap();
    assert_eq!(
        (text.page, text.end, text.detail.as_str()),
        (8, 8, "Wrap around")
    );
    let mistake = results.iter().find(|v| v.kind == "mistake").unwrap();
    assert_eq!(
        (mistake.page, mistake.end, mistake.id.as_str()),
        (7, 8, "wrong")
    );
    db.execute("UPDATE mistake SET status='resolved'", [])
        .unwrap();
    assert_eq!(links(&db, "m", "sha").unwrap().len(), 1);
    db.execute("UPDATE material SET deleted_at=20", []).unwrap();
    assert!(links(&db, "m", "sha").unwrap().is_empty());
}
