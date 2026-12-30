use super::{assets, image_ref, input, png, repo, seed, uid};
use crate::db::open_db;
use crate::learning::{mistakes, practice, review};
use crate::quick_notes::agent::{apply, context, preview, undo};
use rusqlite::{Connection, TransactionBehavior};
use serde_json::{Value, json};
use tempfile::{TempDir, tempdir};

fn fixture() -> (TempDir, Connection, Value) {
    let dir = tempdir().unwrap();
    let db = open_db(&dir.path().join("notes.db")).unwrap();
    seed(&db, dir.path());
    let scope = json!({"courseIds":["c"], "materialId":"m", "materialRevision":"sha", "page":16,
        "sessionId":"session", "workspaceGeneration":1});
    (dir, db, scope)
}
fn write(db: &mut Connection, scope: &Value, draft: &Value) -> Value {
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let receipt = apply(&tx, scope, draft, 100).unwrap();
    tx.commit().unwrap();
    receipt
}
fn revert(db: &mut Connection, scope: &Value, receipt: &Value, commit: bool) -> Value {
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let result = undo(&tx, scope, receipt, 200, commit).unwrap();
    tx.commit().unwrap();
    result
}
fn patch(block: &Value, after: &str) -> Value {
    json!({"id":block["id"],"before":block["before"],"after":after})
}
fn edit(blocks: Value) -> Value {
    json!({"kind":"note","expectedRevision":1,"blocks":blocks})
}
fn count(db: &Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn partial_patch_repeated_text_preserves_refs_equations_and_png_with_revisioned_undo() {
    let (dir, mut db, scope) = fixture();
    let root = dir.path();
    let (quote, image) = (uid(), uid());
    let body = format!(
        "相同文本\r\n\r\n相同文本\r\n\r\n公式 $I=V/R$ [16](ks-note-ref:{quote}) ![截图](ks-note-ref:{image})\n$$\na + b\n$$\n\\begin{{align}}\n\\begin{{cases}}A\\end{{cases}}\nx=y\n\\end{{align}}"
    );
    let refs = json!([{"id":quote,"kind":"quote","pageStart":16,"quoteSnapshot":"电流"},image_ref(&image)]);
    let original = repo::save(&mut db, root, input(0, &body, refs)).unwrap();
    let file = root.join("materials/lecture.pdf");
    let bytes = std::fs::read(&file).unwrap();
    let blocks = &context(&db, &scope).unwrap()["blocks"];
    assert_eq!(blocks[0]["before"], "相同文本");
    assert_eq!(blocks[1]["before"], blocks[0]["before"]);
    assert_ne!(blocks[0]["id"], blocks[1]["id"]);
    assert!(
        blocks
            .as_array()
            .unwrap()
            .iter()
            .all(|b| b["before"] != "a + b" && b["before"] != "x=y")
    );
    let changes = db.total_changes();
    let a = patch(&blocks[0], "第一处");
    let b = patch(&blocks[1], "第二处");
    let full = preview(&db, &scope, &edit(json!([a, b])), 1).unwrap();
    assert_eq!(full["changes"].as_array().unwrap().len(), 2);
    let partial = preview(&db, &scope, &edit(json!([b])), 2).unwrap();
    assert_ne!(full["changes"], partial["changes"]);
    assert_eq!(db.total_changes(), changes);
    let receipt = write(&mut db, &scope, &partial);
    let saved = repo::get(&db, "m").unwrap().unwrap();
    assert_eq!(
        saved.body_markdown,
        body.replace("\r\n相同文本", "\r\n第二处")
    );
    assert_eq!(saved.meta.revision, 2);
    assert_eq!(
        serde_json::to_value(&saved.refs).unwrap(),
        serde_json::to_value(&original.refs).unwrap()
    );
    assert_eq!(
        revert(&mut db, &scope, &receipt, false)["conflicts"],
        json!([])
    );
    assert_eq!(repo::get(&db, "m").unwrap().unwrap().meta.revision, 2);
    assert_eq!(
        revert(&mut db, &scope, &receipt, true)["conflicts"],
        json!([])
    );
    let restored = repo::get(&db, "m").unwrap().unwrap();
    assert_eq!(restored.body_markdown, body);
    assert_eq!(restored.meta.revision, 3);
    assert_eq!(
        serde_json::to_value(&restored.refs).unwrap(),
        serde_json::to_value(&original.refs).unwrap()
    );
    assert_eq!(
        assets::read(&db, root, &original.meta.id, &image).unwrap(),
        png()
    );
    assert_eq!(std::fs::read(file).unwrap(), bytes);
}

#[test]
fn reject_untrusted_edits_stale_revisions_and_later_manual_changes() {
    let (dir, mut db, scope) = fixture();
    let root = dir.path();
    let page = uid();
    let body = format!("原文 $x$ [16](ks-note-ref:{page})");
    repo::save(
        &mut db,
        root,
        input(0, &body, json!([{"id":page,"kind":"page","pageStart":16}])),
    )
    .unwrap();
    let block = &context(&db, &scope).unwrap()["blocks"][0];
    let good = patch(block, &body.replace("原文", "新版"));
    let mut bad = good.clone();
    bad["before"] = json!("假冒原文");
    let mut forged = good.clone();
    forged["approved"] = json!(true);
    let before = db.total_changes();
    for blocks in [
        json!([]),
        json!([good, good]),
        json!([bad]),
        json!([forged]),
        json!([patch(block, &body.replace("$x$", "$y$"))]),
        json!([patch(block, "原文 $x$")]),
        json!([patch(block, &body.replace(&page, &uid()))]),
        json!([patch(block, &format!("{body} <script>1</script>"))]),
        json!([patch(block, &format!("{body} ![x](file:///etc/test)"))]),
    ] {
        assert!(
            preview(&db, &scope, &edit(blocks.clone()), 1).is_err(),
            "{blocks}"
        );
    }
    let draft = preview(&db, &scope, &edit(json!([good])), 1).unwrap();
    assert_eq!(db.total_changes(), before);
    let mut forged = draft.clone();
    forged["changes"][0]["after"] = json!("篡改");
    {
        let tx = db.transaction().unwrap();
        assert!(apply(&tx, &scope, &forged, 2).is_err());
        tx.rollback().unwrap();
    }
    let receipt = write(&mut db, &scope, &draft);
    let mut other = open_db(&root.join("notes.db")).unwrap();
    repo::save(&mut other, root, input(2, "其他窗口编辑", json!([]))).unwrap();
    let tx = db.transaction().unwrap();
    assert!(apply(&tx, &scope, &draft, 3).is_err());
    tx.rollback().unwrap();
    assert_ne!(
        revert(&mut db, &scope, &receipt, true)["conflicts"],
        json!([])
    );
    let note = repo::get(&db, "m").unwrap().unwrap();
    assert_eq!(note.body_markdown, "其他窗口编辑");
    assert_eq!(note.meta.revision, 3);
}

#[test]
fn add_note_uses_frozen_source_and_obeys_outer_rollback_and_trash() {
    let (_dir, mut db, scope) = fixture();
    let intent = json!({"kind":"addNote","text":"摘录 $x$"});
    assert_eq!(context(&db, &scope).unwrap()["revision"], 0);
    let draft = preview(&db, &scope, &intent, 1).unwrap();
    let tx = db.transaction().unwrap();
    apply(&tx, &scope, &draft, 2).unwrap();
    tx.rollback().unwrap();
    assert!(repo::get(&db, "m").unwrap().is_none());
    assert_eq!(
        count(&db, "SELECT count(*) FROM learning_quick_note_ref"),
        0
    );
    let receipt = write(&mut db, &scope, &draft);
    let note = repo::get(&db, "m").unwrap().unwrap();
    assert_eq!(note.refs[0].page_start, Some(16));
    assert!(note.body_markdown.contains(&note.refs[0].id));
    assert!(preview(&db, &scope, &intent, 3).is_err());
    assert_eq!(
        revert(&mut db, &scope, &receipt, true)["conflicts"],
        json!([])
    );
    let note = repo::get(&db, "m").unwrap().unwrap();
    assert!(note.meta.deleted_at.is_some());
    assert_eq!(note.meta.revision, 2);
    assert!(preview(&db, &scope, &intent, 4).is_err());
}

#[test]
fn notes_detect_material_replacement_out_of_range_page_and_research_scope() {
    let (dir, mut db, mut scope) = fixture();
    let intent = json!({"kind":"addNote","text":"lecture"});
    scope["page"] = json!(21);
    assert!(preview(&db, &scope, &intent, 1).is_err());
    scope["page"] = json!(16);
    scope["courseIds"] = json!(["__research_library__"]);
    assert!(preview(&db, &scope, &intent, 1).is_err());
    scope["courseIds"] = json!(["c"]);
    repo::save(&mut db, dir.path(), input(0, "原文", json!([]))).unwrap();
    let block = &context(&db, &scope).unwrap()["blocks"][0];
    let draft = preview(&db, &scope, &edit(json!([patch(block, "新版")])), 1).unwrap();
    db.execute("UPDATE material SET sha256='changed' WHERE id='m'", [])
        .unwrap();
    let tx = db.transaction().unwrap();
    assert!(apply(&tx, &scope, &draft, 2).is_err());
    tx.rollback().unwrap();
    scope["materialRevision"] = json!("changed");
    assert_eq!(context(&db, &scope).unwrap()["sourceStatus"], "changed");
    assert_eq!(repo::get(&db, "m").unwrap().unwrap().body_markdown, "原文");
}

fn practice_data(db: &Connection) {
    db.execute_batch(
        "INSERT INTO knowledge_point (id,course_id,material_id,title,created_at,updated_at)
        VALUES ('kp','c','m','K',1,1);
        INSERT INTO question(id,course_id,material_id,kind,stem,answer_key,created_at,updated_at)
        VALUES ('q','c','m','short_answer','题源','解答',1,1);
        INSERT INTO mistake(id,course_id,question_id,kp_id,stem,created_at,updated_at)
        VALUES ('wrong','c','q','kp','错题',1,1);",
    )
    .unwrap();
}

fn item(kind: &str) -> Value {
    json!({"kind":kind,"front":"求电压","back":"$U=IR$","mistakeId":"wrong"})
}

#[test]
fn scoped_variant_inherits_the_file_and_cannot_cross_plan_membership() {
    let (_dir, mut db, _) = fixture();
    practice_data(&db);
    db.execute_batch(
        "INSERT INTO study_plan(id,title,course_id,created_at,updated_at)
         VALUES ('p','P','c',1,1),('other','P','c',1,1);
         INSERT INTO plan_material(plan_id,material_id) VALUES('p','m'),('other','m2');",
    )
    .unwrap();
    let wrong = json!({"courseIds":["c"],"planId":"other"});
    let correct = json!({"courseIds":["c"],"planId":"p"});
    let course = json!({"courseIds":["c"]});
    for kind in ["practice", "flashcard"] {
        assert!(preview(&db, &wrong, &item(kind), 1).is_err());
        for scope in [&correct, &course] {
            let draft = preview(&db, scope, &item(kind), 1).unwrap();
            let receipt = write(&mut db, scope, &draft);
            if kind == "practice" {
                let variants = mistakes::mistake_get_scoped(&db, "wrong", Some("m")).unwrap();
                assert_eq!(variants.variant_question_ids.len(), 1);
                assert_eq!(variants.variant_question_ids[0], receipt["refs"][0]["id"]);
            } else {
                assert_eq!(
                    review::flashcards_list_scoped(&db, Some("c"), None, Some("m"))
                        .unwrap()
                        .len(),
                    1
                );
            }
            assert_eq!(
                revert(&mut db, scope, &receipt, true)["conflicts"],
                json!([])
            );
        }
    }
}

#[test]
fn reject_invalid_source_or_payload_without_business_writes() {
    let (_dir, db, scope) = fixture();
    practice_data(&db);
    db.execute_batch(
        "INSERT INTO course(id,title,created_at,updated_at) VALUES ('other','电路',1,1);
         INSERT INTO mistake(id,course_id,stem,created_at,updated_at)
         VALUES ('outside','other','其他课程',1,1);",
    )
    .unwrap();
    let course = json!({"courseIds":["c"]});
    let changes = db.total_changes();
    for value in [
        json!({"kind":"practice","front":"Q","back":"A","mistakeId":"outside"}),
        json!({"kind":"practice","front":"Q","back":"A","mistakeId":"missing"}),
        json!({"kind":"practice","front":"Q","back":"A","approved":true}),
        json!({"kind":"flashcard","front":"Q","back":"A","courseId":"other"}),
        json!({"kind":"flashcard","front":"<img src=x onerror=alert(1)>","back":"A"}),
        json!({"kind":"practice","front":"[test](javascript:alert(1))","back":"A"}),
        json!({"kind":"flashcard","front":"Q","back":"A","mistakeId":"../fake"}),
        json!({"kind":"flashcard","front":"Q","back":"A".repeat(16385)}),
    ] {
        assert!(preview(&db, &course, &value, 1).is_err(), "{value}");
    }
    for text in [
        "[P16](ks-note-ref:unknown)",
        "<script>alert(1)</script>",
        "![图](other.png)",
    ] {
        assert!(preview(&db, &scope, &json!({"kind":"addNote","text":text}), 1).is_err());
    }
    assert_eq!(db.total_changes(), changes);
}

#[test]
fn same_timestamp_edit_preserved_and_failed_flashcard_pair_does_not_leak() {
    let (_dir, mut db, _) = fixture();
    let course = json!({"courseIds":["c"]});
    let intent = json!({"kind":"flashcard","front":"Q","back":"A"});
    let draft = preview(&db, &course, &intent, 1).unwrap();
    db.execute_batch(
        "CREATE TEMP TRIGGER fail_review BEFORE INSERT ON review_card BEGIN
           SELECT RAISE(ABORT, 'storage interrupted');
         END;",
    )
    .unwrap();
    {
        let tx = db.transaction().unwrap();
        assert!(apply(&tx, &course, &draft, 100).is_err());
        tx.rollback().unwrap();
    }
    assert_eq!(count(&db, "SELECT count(*) FROM flashcard"), 0);
    db.execute_batch("DROP TRIGGER fail_review").unwrap();
    let receipt = write(&mut db, &course, &draft);
    let mut practice = intent;
    practice["kind"] = json!("practice");
    let q = preview(&db, &course, &practice, 1).unwrap();
    let other = write(&mut db, &course, &q);
    db.execute_batch(
        "UPDATE flashcard SET front='手动问题';
         UPDATE review_card SET front='手动问题';
         UPDATE question SET stem='手动题干';",
    )
    .unwrap();
    let changes = db.total_changes();
    for r in [&receipt, &other] {
        assert_ne!(revert(&mut db, &course, r, true)["conflicts"], json!([]));
    }
    assert_eq!(db.total_changes(), changes);
    assert_eq!(
        review::flashcards_list(&db, Some("c"), None).unwrap()[0].front,
        "手动问题"
    );
    assert_eq!(
        practice::questions_list(&db, Some("c"), None, None).unwrap()[0].stem,
        "手动题干"
    );
}

#[test]
fn real_mistake_variant_and_new_card_are_visible_without_learning_evidence() {
    let (_dir, mut db, scope) = fixture();
    practice_data(&db);
    let views = || practice::questions_list(&db, Some("c"), None, None).unwrap();
    let changes = db.total_changes();
    let practice = preview(&db, &scope, &item("practice"), 1).unwrap();
    let card = preview(&db, &scope, &item("flashcard"), 1).unwrap();
    assert_eq!(views().len(), 1);
    assert_eq!(db.total_changes(), changes);
    let a = write(&mut db, &scope, &practice);
    let b = write(&mut db, &scope, &card);
    let list = practice::questions_list(&db, Some("c"), None, None).unwrap();
    let q = list.iter().find(|q| q.id == a["refs"][0]["id"]).unwrap();
    assert_eq!(q.source, "variant");
    assert_eq!(q.answer_key, "$U=IR$");
    assert_eq!(q.kp_ids, ["kp"]);
    assert_eq!(
        mistakes::mistake_get(&db, "wrong")
            .unwrap()
            .variant_question_ids,
        std::slice::from_ref(&q.id)
    );
    let cards = review::flashcards_list_scoped(&db, Some("c"), None, Some("m")).unwrap();
    assert_eq!(cards[0].id, b["refs"][0]["id"]);
    assert_eq!(cards[0].front, "求电压");
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM flashcard_page WHERE page=16 AND source_hash='sha'"
        ),
        1
    );
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM review_card WHERE state='new' AND reps=0 AND last_review_at IS NULL"
        ),
        1
    );
    assert_eq!(
        count(
            &db,
            "SELECT (SELECT count(*) FROM attempt)+(SELECT count(*) FROM learning_evidence)+(SELECT count(*) FROM review_log)+(SELECT count(*) FROM rs_card_session)"
        ),
        0
    );
    for r in [&a, &b] {
        assert_eq!(revert(&mut db, &scope, r, true)["conflicts"], json!([]));
    }
    assert_eq!(
        practice::questions_list(&db, Some("c"), None, None)
            .unwrap()
            .len(),
        1
    );
    assert!(
        mistakes::mistake_get(&db, "wrong")
            .unwrap()
            .variant_question_ids
            .is_empty()
    );
    assert!(
        review::flashcards_list(&db, Some("c"), None)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM review_card WHERE deleted_at IS NULL"
        ),
        0
    );
}

#[test]
fn later_attempt_or_rating_blocks_undo_and_stale_mistake_blocks_apply() {
    let (_dir, mut db, mut scope) = fixture();
    practice_data(&db);
    let practice = preview(&db, &scope, &item("practice"), 1).unwrap();
    let card = preview(&db, &scope, &item("flashcard"), 1).unwrap();
    let a = write(&mut db, &scope, &practice);
    let b = write(&mut db, &scope, &card);
    let review_id: String = db
        .query_row("SELECT id FROM review_card", [], |r| r.get(0))
        .unwrap();
    review::review_submit_rating(&mut db, &review_id, 3).unwrap();
    db.execute(
        "INSERT INTO attempt(id,question_id,answer_json,is_correct,created_at,updated_at)
         VALUES ('a',?1,'{}',0,3,3)",
        [a["refs"][0]["id"].as_str().unwrap()],
    )
    .unwrap();
    for r in [&a, &b] {
        assert_ne!(revert(&mut db, &scope, r, true)["conflicts"], json!([]));
    }
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM review_card WHERE deleted_at IS NULL"
        ),
        1
    );
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM question WHERE deleted_at IS NULL"
        ),
        2
    );
    scope["materialId"] = json!("m2");
    scope["page"] = json!(1);
    assert!(preview(&db, &scope, &item("practice"), 1).is_err());
    scope["materialId"] = json!("m");
    scope["page"] = json!(16);
    db.execute(
        "UPDATE mistake SET updated_at=42, stem='后续操作' WHERE id='wrong'",
        [],
    )
    .unwrap();
    let tx = db.transaction().unwrap();
    assert!(apply(&tx, &scope, &practice, 4).is_err());
    tx.rollback().unwrap();
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM question WHERE deleted_at IS NULL"
        ),
        2
    );
}
