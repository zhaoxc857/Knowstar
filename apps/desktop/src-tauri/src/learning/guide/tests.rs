use super::*;
pub(crate) fn fixture() -> AppResult<Connection> {
    let db = crate::db::open_memory()?;
    db.execute_batch("
 INSERT INTO course(id,title,is_implicit,created_at,updated_at) VALUES('c','A',0,1,1),('d','B',0,1,1);
 INSERT INTO material(id,course_id,kind,title,file_path,sha256,parse_status,created_at,updated_at)
 VALUES ('m','c','pdf','M','a','a','ready',1,1),('n','d','pdf','N','b','b','ready',1,1);
 INSERT INTO section VALUES('s','m',NULL,0,1,'A',1,1),('t','m',NULL,1,1,'B',2,2),('u','n',NULL,0,1,'C',1,1);
 INSERT INTO knowledge_point(id,course_id,material_id,section_id,title,created_at,updated_at)
 VALUES('k','c','m','s','K',1,1),('l','c','m','t','L',1,1),('j','d','n','u','K',1,1);
 INSERT INTO artifact(id,course_id,skill_id,stage,output_type,title,content_md,out_lang,created_at,updated_at)
 SELECT column1,column2,'test','study','guide','test','test','zh-CN',1,1 FROM (VALUES('a','c'),('b','c'),('z','c'),('other','d'));")?;
    Ok(db)
}
pub(crate) fn seed(key: &str) -> GuideCardSeed {
    GuideCardSeed {
        card_key: key.into(),
        material_id: Some("m".into()),
        section_id: Some("s".into()),
        kp_ids: vec!["k".into()],
        kind: "short_answer".into(),
        difficulty: "basic".into(),
        stem: key.into(),
        options: vec![],
        answer_key: "42".into(),
        rubric: Some("point".into()),
        explanation: None,
        purpose: "selfTest".into(),
    }
}
#[test]
fn reuse_only_verified_same_question_and_move_fingerprint() -> AppResult<()> {
    let mut db = fixture()?;
    let tx = db.transaction()?;
    let mut s = seed("one");
    let a = bind_questions(&tx, "a", "c", &[s.clone()])?;
    assert_eq!(a.len(), 1);
    tx.execute("INSERT INTO attempt(id,question_id,answer_json,is_correct,created_at,updated_at) VALUES('old',?,'{}',0,1,1)",[&a[0].question_id])?;
    s.explanation = Some("new".into());
    assert_eq!(
        a[0].question_id,
        bind_questions(&tx, "b", "c", &[s.clone()])?[0].question_id
    );
    s.answer_key = "43".into();
    assert_ne!(
        a[0].question_id,
        bind_questions(&tx, "z", "c", &[s])?[0].question_id
    );
    let mut other = seed("one");
    other.material_id = Some("n".into());
    other.section_id = Some("u".into());
    other.kp_ids = vec!["j".into()];
    assert_ne!(
        a[0].question_id,
        bind_questions(&tx, "other", "d", &[other])?[0].question_id
    );
    let before: String = tx.query_row(
        "SELECT fingerprint FROM rs_guide_card WHERE artifact_id='a'",
        [],
        |r| r.get(0),
    )?;
    tx.execute_batch("UPDATE material SET course_id='d' WHERE id='m';UPDATE knowledge_point SET course_id='d';UPDATE question SET course_id='d';")?;
    refresh_moved_fingerprints(&tx, "m", "d")?;
    assert_ne!(
        before,
        tx.query_row(
            "SELECT fingerprint FROM rs_guide_card WHERE artifact_id='a'",
            [],
            |r| r.get::<_, String>(0)
        )?
    );
    assert_eq!(
        tx.query_row(
            "SELECT count(*) FROM attempt WHERE id='old' AND is_correct=0",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        1
    );
    Ok(())
}
#[test]
fn authorization_checks_entire_question_kp_and_chunk_scope() -> AppResult<()> {
    let db = fixture()?;
    db.execute_batch("
 INSERT INTO question(id,course_id,kind,material_id,section_id,stem,created_at,updated_at) SELECT column1,'c','short_answer','m',column2,column1,1,1 FROM (VALUES ('a','s'),('b','s'),('x',NULL),('y','s'));
 INSERT INTO question_kp(question_id,kp_id) VALUES ('a','k'),('b','l'),('y','j');
 INSERT INTO chunk(id,material_id,section_id,ord,text,page_start,page_end,token_count) VALUES ('text','m','t',1,'text',2,2,1);
 INSERT INTO attempt(id,question_id,answer_json,is_correct,created_at,updated_at) SELECT id,id,'{}',0,1,1 FROM question;")?;
    let ids = |sections: &[String]| -> AppResult<Vec<String>> {
        Ok(attempts_for_sections(&db, "c", sections)?
            .into_iter()
            .map(|a| a.attempt_id)
            .collect())
    };
    assert!(ids(&[])?.is_empty());
    assert_eq!(ids(&["s".into()])?, ["a"]);
    db.execute(
        "INSERT INTO knowledge_point_chunk(kp_id,chunk_id) VALUES ('k','text')",
        [],
    )?;
    assert!(ids(&["s".into()])?.is_empty());
    assert_eq!(ids(&["t".into(), "s".into(), "u".into()])?, ["a", "b"]);
    db.execute("UPDATE material SET deleted_at=2 WHERE id='m'", [])?;
    assert!(ids(&["s".into(), "t".into()])?.is_empty());
    Ok(())
}
#[test]
fn full_batch_and_reservations_are_atomic() -> AppResult<()> {
    let mut db = fixture()?;
    let tx = db.transaction()?;
    let seeds = (0..201)
        .map(|i| seed(&format!("item{i}")))
        .collect::<Vec<_>>();
    let a = bind_questions(&tx, "a", "c", &seeds)?;
    assert_eq!(a.len(), 201);
    let b = bind_questions(&tx, "b", "c", &seeds)?;
    assert!(
        a.iter()
            .zip(&b)
            .all(|(a, b)| a.question_id == b.question_id)
    );
    let mut hidden = seed("hidden");
    hidden.purpose = "retest".into();
    let mut invalid = seed("bad");
    invalid.kp_ids = vec!["j".into()];
    assert!(bind_questions(&tx, "z", "c", &[hidden.clone(), invalid]).is_err());
    assert!(bind_questions(&tx, "z", "c", &[hidden.clone(), seed("hidden")]).is_err());
    assert_eq!(
        tx.query_row("SELECT count(*) FROM rs_retest", [], |r| r.get::<_, i64>(0))?,
        0
    );
    bind_questions(&tx, "z", "c", &[hidden])?;
    assert_eq!(
        tx.query_row(
            "SELECT count(*) FROM rs_retest WHERE status='reserved'",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        1
    );
    assert!(bind_questions(&tx, "a", "c", &[seed("hidden")]).is_err());
    tx.rollback()?;
    assert_eq!(
        db.query_row("SELECT count(*) FROM question", [], |r| r.get::<_, i64>(0))?,
        0
    );
    Ok(())
}
#[test]
fn reject_inconsistent_material_provenance_even_in_one_course() -> AppResult<()> {
    let db = fixture()?;
    db.execute_batch("INSERT INTO material(id,course_id,kind,title,file_path,sha256,parse_status,created_at,updated_at)
 VALUES('other','c','pdf','O','o','o','ready',1,1);
 INSERT INTO question(id,course_id,kind,material_id,section_id,stem,created_at,updated_at)
 VALUES('q','c','short_answer','other','s','test',1,1);
 INSERT INTO question_kp(question_id,kp_id) VALUES ('q','k');
 INSERT INTO attempt(id,question_id,answer_json,is_correct,created_at,updated_at) VALUES('a','q','{}',0,1,1);")?;
    let allowed = || attempts_for_sections(&db, "c", &["s".into()]);
    assert!(allowed()?.is_empty());
    db.execute_batch("UPDATE question SET material_id='m';UPDATE knowledge_point SET material_id='other' WHERE id='k'")?;
    assert!(allowed()?.is_empty());
    db.execute_batch("UPDATE knowledge_point SET material_id='m' WHERE id='k';
 INSERT INTO chunk(id,material_id,section_id,ord,text,page_start,page_end,token_count) VALUES('bad','n','s',0,'bad',1,1,1);
 INSERT INTO knowledge_point_chunk(kp_id,chunk_id) VALUES('k','bad');")?;
    assert!(allowed()?.is_empty());
    db.execute_batch("UPDATE chunk SET material_id='other'")?;
    assert!(allowed()?.is_empty());
    assert!(db.execute("UPDATE chunk SET section_id=NULL", []).is_err());
    Ok(())
}
#[test]
fn move_through_kp_section_and_reject_corrupt_options() -> AppResult<()> {
    let mut db = fixture()?;
    let tx = db.transaction()?;
    let mut s = seed("one");
    s.section_id = None;
    s.material_id = None;
    tx.execute(
        "UPDATE knowledge_point SET material_id=NULL WHERE id='k'",
        [],
    )?;
    bind_questions(&tx, "a", "c", &[s.clone()])?;
    tx.execute_batch("UPDATE material SET course_id='d' WHERE id='m';UPDATE knowledge_point SET course_id='d';UPDATE question SET course_id='d'")?;
    refresh_moved_fingerprints(&tx, "m", "d")?;
    assert_eq!(
        tx.query_row("SELECT fingerprint FROM rs_guide_card", [], |r| r
            .get::<_, String>(0))?,
        s.fingerprint("d")?
    );
    tx.execute("UPDATE question SET options_json='broken'", [])?;
    assert!(refresh_moved_fingerprints(&tx, "m", "d").is_err());
    Ok(())
}
