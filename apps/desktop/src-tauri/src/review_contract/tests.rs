use super::*;
use serde_json::{Value, json};
macro_rules! fixture {
    ($name:literal) => {
        serde_json::from_str::<Value>(include_str!(concat!(
            "../../../src/lib/review-fixtures/",
            $name,
            ".json"
        )))
        .unwrap()
    };
}
fn valid_draft(v: Value) -> bool {
    let Ok(req) = serde_json::from_value::<ReviewDraft>(v) else {
        return false;
    };
    let sources = fixture!("source");
    let mut readable = false;
    req.validate().is_ok()
        && req.scope_kind == ReviewScopeKind::Course
        && req.scope_id == "digital"
        && req.parts.iter().all(|part| {
            let range = &part.range;
            sources.as_array().unwrap().iter().any(|s| {
                s["materialId"] == range.material_id
                    && s["revision"] == range.revision
                    && i64::from(range.end_page) <= s["pageCount"].as_i64().unwrap()
                    && {
                        readable |= s["pages"].as_array().unwrap()
                            [(range.start_page - 1) as usize..range.end_page as usize]
                            .iter()
                            .any(|page| {
                                matches!(page["state"].as_str(), Some("ready" | "partial"))
                            });
                        true
                    }
            })
        })
        && readable
}
#[test]
fn shared_draft_rejects_invalid_or_unavailable_ranges() {
    let original = fixture!("draft");
    assert!(valid_draft(original.clone()));
    let draft: ReviewDraft = serde_json::from_value(original.clone()).unwrap();
    assert_eq!(serde_json::to_value(draft).unwrap(), original);
    for edit in fixture!("invalid").as_array().unwrap() {
        let mut v = original.clone();
        let path = edit["path"].as_str().unwrap();
        if edit["remove"] == true {
            v.as_object_mut().unwrap().remove(path);
        } else {
            *v.pointer_mut(&format!("/{}", path.replace('.', "/")))
                .unwrap() = edit["value"].clone();
        }
        assert!(!valid_draft(v), "{path}");
    }
    let mut v = original;
    v["history"] = json!(true);
    assert!(!valid_draft(v));
}
#[test]
fn quote_must_bind_targets_and_preserve_unknown_prices() {
    let mut v = fixture!("quote");
    let q: ReviewQuote = serde_json::from_value(v.clone()).unwrap();
    q.validate().unwrap();
    assert_eq!(serde_json::to_value(&q).unwrap(), v);
    let mut invalid = q.clone();
    invalid.max_retest_count = 1;
    assert!(invalid.validate().is_err());
    // A retest charge is invalid without a visible preparation limit.
    invalid = q.clone();
    invalid.lines[0].kind = QuoteKind::Retest;
    invalid.targets[0].kind = QuoteKind::Retest;
    assert!(invalid.validate().is_err());
    let mut invalid = q.clone();
    invalid.lines[1].prompt_tokens = 0;
    invalid.lines[1].completion_tokens = 0;
    invalid.targets.remove(1);
    assert!(invalid.validate().is_err());
    v["targets"] = json!([]);
    assert!(
        serde_json::from_value::<ReviewQuote>(v)
            .unwrap()
            .validate()
            .is_err()
    );
}
#[test]
fn deep_quotes_preserve_separate_prices_for_distinct_writing_models() {
    let mut q: ReviewQuote = serde_json::from_value(fixture!("quote")).unwrap();
    let mut verifier = q.targets[1].clone();
    verifier.model_id = "verifier".into();
    q.targets.push(verifier);
    assert!(q.validate().is_err(), "a combined line hides the known fee");
    let mut unknown = q.lines[1].clone();
    unknown.cost_cny = None;
    q.lines.push(unknown.clone());
    q.validate().unwrap();
    q.lines.push(unknown);
    assert!(q.validate().is_err(), "extra charged lines have no target");
}

#[test]
fn publication_rejects_forged_duplicate_or_uncovered_references() {
    let v = fixture!("artifact");
    let m: ReviewMeta = serde_json::from_value(v.clone()).unwrap();
    m.validate().unwrap();
    for rev in ["old", "a1"] {
        let mut invalid = m.clone();
        let mut extra = invalid.parts[0].clone();
        extra.range.revision = rev.to_owned();
        invalid.parts.push(extra);
        assert!(invalid.validate().is_err());
    }
    assert_eq!(serde_json::to_value(m).unwrap(), v);
    for (path, value) in [
        ("/refs/0/page", json!(11)),
        ("/refs/0/revision", json!("x")),
        ("/refs/0/key", json!("beta-14")),
        ("/coverage/0/page", json!(9)),
        ("/refs/0/state", json!("hidden")),
    ] {
        let mut bad = v.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(
            !serde_json::from_value::<ReviewMeta>(bad).is_ok_and(|meta| meta.validate().is_ok()),
            "{path}"
        );
    }
}

#[test]
fn mixed_styles_cover_the_same_pages_and_preserve_force() {
    let mut input = fixture!("mixed");
    for (a, b) in [("primer", "exam"), ("cram", "layered")] {
        input["parts"][0]["style"] = json!(a);
        input["parts"][1]["style"] = json!(b);
        assert!(valid_draft(input.clone()));
        let draft: ReviewDraft = serde_json::from_value(input.clone()).unwrap();
        assert!(draft.force_reanalysis);
        assert_eq!(serde_json::to_value(draft).unwrap(), input);
    }
}

#[test]
fn mixed_drafts_support_preparation_but_append_cannot_regenerate() {
    let mut req: ReviewDraft = serde_json::from_value(fixture!("mixed")).unwrap();
    req.validate().unwrap();
    req.prepare_retests = true;
    req.validate().unwrap();
    req.personal = Some(PersonalScope {
        base_artifact_id: Some("original".into()),
        selections: vec![PersonalSelection {
            record_type: ReviewRecordType::Notes,
            ranges: vec![req.parts[0].range.clone()],
        }],
    });
    assert_eq!(req.validate().unwrap_err().code, "review_history_denied");
    req.prepare_retests = false;
    assert!(req.validate().is_err());
    req.force_reanalysis = false;
    req.validate().unwrap();
    let req: ReviewDraft = serde_json::from_value(fixture!("draft")).unwrap();
    req.validate().unwrap();
}

#[test]
fn typed_history_grants_are_bounded_by_selected_pages_and_revisions() {
    let input = fixture!("personal");
    let v = &input["draft"];
    assert!(valid_draft(v.clone()));
    let draft: ReviewDraft = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(&serde_json::to_value(draft).unwrap(), v);
    let q: ReviewQuote = serde_json::from_value(input["quote"].clone()).unwrap();
    q.validate().unwrap();
    assert_eq!(serde_json::to_value(q).unwrap(), input["quote"]);
    for (path, replacement) in [
        ("/personal/selections/0/ranges/0/startPage", json!(7)),
        ("/personal/selections/0/ranges/0/revision", json!("old")),
        (
            "/personal/selections/1/ranges/0/materialId",
            json!("foreign"),
        ),
        ("/personal/selections/1/ranges", json!([])),
        ("/personal/selections/0/recordType", json!("everything")),
        ("/personal/baseArtifactId", json!(" ")),
    ] {
        let mut bad = v.clone();
        *bad.pointer_mut(path).unwrap() = replacement;
        assert!(!valid_draft(bad), "{path}");
    }
    let mut bad = v.clone();
    bad["personal"]
        .as_object_mut()
        .unwrap()
        .remove("baseArtifactId");
    assert!(!valid_draft(bad));
    // L's unique domain DTOs must round-trip these same files before registration.
    let cards = fixture!("cards");
    let grades = fixture!("grades");
    let retest = fixture!("retest");
    assert!(cards["cards"][0]["answerKey"].is_null());
    assert_eq!(
        cards["submitted"]["attemptId"],
        grades["items"][0]["attemptId"]
    );
    assert_eq!(grades["quote"]["attemptIds"], json!(["a3", "a7"]));
    assert_eq!(retest["start"]["questionIds"].as_array().unwrap().len(), 3);
}

#[test]
fn history_may_cross_styles_but_never_an_unselected_page() {
    let mut draft: ReviewDraft =
        serde_json::from_value(fixture!("personal")["draft"].clone()).unwrap();
    let mut other = draft.parts[0].clone();
    draft.parts[0].range.end_page = 8;
    other.range.start_page = 9;
    other.style = ReviewStyle::Exam;
    draft.parts.push(other);
    draft.validate().unwrap();
    draft.parts.last_mut().unwrap().range.start_page = 10;
    assert_eq!(draft.validate().unwrap_err().code, "review_history_denied");
}

fn move_fixture() -> rusqlite::Connection {
    let db = crate::db::open_memory().unwrap();
    db.execute_batch(r#"
        INSERT INTO course(id,title,created_at,updated_at) VALUES('a','A',1,1),('b','B',1,1);
        INSERT INTO material(id,course_id,kind,title,file_path,sha256,parse_status,created_at,updated_at)
            VALUES('m','a','pdf','M','m','m','ready',1,1),('other','a','pdf','Other','o','o','ready',1,1);
        INSERT INTO knowledge_point(id,course_id,title,material_id,created_at,updated_at)
            VALUES('k','a','K','m',1,1),('other','a','Other','other',1,1);
        INSERT INTO question(id,course_id,kind,difficulty,stem,answer_key,material_id,created_at,updated_at)
            VALUES('q','a','short_answer','basic','test','answer','m',1,1),
                  ('r','a','tf','basic','hidden','1','m',1,1);
        INSERT INTO question_kp(question_id,kp_id) VALUES ('q','k'),('r','k');
        INSERT INTO artifact(id,course_id,material_id,skill_id,stage,output_type,title,content_md,out_lang,created_at,updated_at)
            VALUES('doc','a','m','test','study','guide','test','test','zh-CN',1,1);
        INSERT INTO rs_guide_card VALUES('doc','test','q','before','selfTest');
        INSERT INTO rs_card_session VALUES('s','q','doc','test','attempt','{}',10,0,'submitted',10,10);
        INSERT INTO rs_grade_item VALUES('grade','attempt','x','{}','quoted',NULL,NULL,1),
            ('other','else','y','{}','quoted',NULL,NULL,1);
        INSERT INTO rs_retest VALUES('t','t','a','k',NULL,NULL,'quoted','t',NULL,NULL,1),
             ('h','h','a','k','r',NULL,'reserved','receipt','digest','{"courseId":"a","kpId":"k"}',1),
             ('other','other','a','other',NULL,NULL,'quoted','other',NULL,NULL,1);
        INSERT INTO rs_review_quote VALUES('old','d','{"draft":{"parts":[{"range":{"materialId":"m"}}]}}','[]',1,2),
            ('kept','d','{"draft":{"parts":[{"range":{"materialId":"other"}}]}}','[]',1,2);
        INSERT INTO rs_source VALUES('m','v',NULL,'s','p',1,1,1);
        INSERT INTO rs_prepare_quote VALUES('old','d','c','quoted',1,2),('other','d','c','quoted',1,2);
        INSERT INTO rs_prepare_item VALUES('old',0,'m','v','outline',NULL,'{}',NULL,'pending',NULL);
    "#).unwrap();
    db
}

fn move_for_test(db: &mut rusqlite::Connection) -> AppResult<()> {
    let tx = db.transaction()?;
    tx.execute_batch("
        UPDATE material SET course_id='b' WHERE id='m';
        UPDATE knowledge_point SET course_id='b' WHERE id='k';
        UPDATE question SET course_id='b' WHERE material_id='m';
        UPDATE artifact SET course_id='b' WHERE material_id='m';")?;
    on_material_reassigned(&tx, "m", "a", "b", &["k".into()], &["q".into(), "r".into()])?;
    tx.commit()?;
    Ok(())
}

#[test]
fn reassignment_keeps_claimed_retests_within_their_plan_or_rolls_back() {
    for (status, explicit, allowed) in [
        ("reserved", false, false),
        ("started", false, false),
        ("reserved", true, true),
        ("done", false, true),
    ] {
        let mut db = move_fixture();
        db.execute_batch(
            "INSERT INTO study_plan(id,title,course_id,created_at,updated_at)
             VALUES('p','plan','a',1,1);",
        )
        .unwrap();
        db.execute(
            "UPDATE rs_retest SET status=?1,request_json=json_set(request_json,'$.planId','p')
             WHERE id='h'",
            [status],
        )
        .unwrap();
        if explicit {
            db.execute("INSERT INTO plan_material VALUES('p','m',0)", []).unwrap();
        }
        let moved = crate::materials::material_move_to_course(&mut db, "m", "b");
        if allowed {
            moved.unwrap();
        } else {
            assert_eq!(moved.unwrap_err().code, "review_move_conflict");
        }
        let consistent: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM rs_retest t
                    JOIN question q ON q.id=t.question_id JOIN knowledge_point k ON k.id=t.kp_id
                    JOIN material m ON m.id=k.material_id
                    WHERE t.id='h' AND t.status=?1 AND t.request_json->>'$.planId'='p'
                    AND t.course_id=?2 AND t.request_json->>'$.courseId'=?2
                    AND q.course_id=?2 AND k.course_id=?2 AND m.course_id=?2)
                 AND (SELECT course_id FROM study_plan WHERE id='p')=?3
                 AND (SELECT count(*) FROM rs_review_quote)=?4",
                rusqlite::params![
                    status,
                    if allowed { "b" } else { "a" },
                    if explicit { "b" } else { "a" },
                    if allowed { 1 } else { 2 },
                ],
                |row| row.get(0),
            )
            .unwrap();
        assert!(consistent, "{status}, explicit={explicit}");
    }
}

#[test]
fn reassignment_protects_other_scopes_and_keeps_reserved_questions_hidden() {
    let mut db = move_fixture();
    move_for_test(&mut db).unwrap();
    let checks = [
        "SELECT 1 FROM rs_retest WHERE id='h' AND course_id='b' AND status='reserved'",
        "SELECT 1 FROM rs_retest WHERE id='h' AND request_json->>'$.courseId'='b' AND request_json->>'$.kpId'='k' AND quote_id='receipt'",
        "SELECT 1 FROM rs_retest WHERE id='t' AND status='expired'",
        "SELECT 1 FROM rs_grade_item WHERE quote_id='grade' AND state='expired'",
        "SELECT 1 FROM rs_prepare_quote WHERE quote_id='old' AND state='expired'",
        "SELECT 1 FROM rs_guide_card WHERE question_id='q' AND fingerprint<>'before'",
        "SELECT 1 FROM rs_card_session WHERE question_id='q' AND answer_json='{}' AND submitted_at=10",
        "SELECT 1 FROM rs_retest WHERE id='other' AND status='quoted' AND course_id='a'",
        "SELECT 1 FROM rs_grade_item WHERE quote_id='other' AND state='quoted'",
        "SELECT 1 FROM rs_prepare_quote WHERE quote_id='other' AND state='quoted'",
        "SELECT count(*)=1 AND min(id)='kept' FROM rs_review_quote",
    ];
    for sql in checks {
        assert_eq!(db.query_row(sql, [], |row| row.get::<_, i64>(0)).ok(), Some(1), "{sql}");
    }
}

#[test]
fn reassignment_rejects_charges_in_flight_and_mixed_evidence_atomically() {
    for conflict in [
        "UPDATE rs_grade_item SET state='running' WHERE quote_id='grade'",
        "UPDATE rs_retest SET status='generating' WHERE id='t'",
        "UPDATE rs_prepare_quote SET state='running' WHERE quote_id='old'",
        "INSERT INTO question_kp(question_id,kp_id) VALUES('q','other')",
        "UPDATE knowledge_point SET course_id='b' WHERE id='other';
         INSERT INTO question_kp(question_id,kp_id) VALUES('r','other')",
        "INSERT INTO rs_retest VALUES('shared','h','a','other',NULL,NULL,'generating','split',NULL,NULL,1)",
        "INSERT INTO task(id,kind,scope_kind,scope_id,title,status,created_at,updated_at)
          VALUES('task','review_v1','course','a','Guide','running',1,1);
         INSERT INTO rs_review_run SELECT 'task','req','old','d',manifest_json,1 FROM rs_review_quote WHERE id='old'",
    ] {
        let mut db = move_fixture();
        db.execute_batch(conflict).unwrap();
        let error = move_for_test(&mut db).expect_err(conflict);
        assert_eq!(error.code, "review_move_conflict", "{conflict}");
        let owner: String = db.query_row("SELECT course_id FROM material WHERE id='m'", [], |r| r.get(0)).unwrap();
        assert_eq!(owner, "a");
        assert_eq!(db.query_row("SELECT count(*) FROM rs_review_quote", [], |r| r.get::<_, i64>(0)).unwrap(), 2);
    }
}

#[test]
fn learning_contract_matches_domain_types_and_requires_redactions() {
    use crate::learning::review_api::*;
    fn round_trip<T: serde::de::DeserializeOwned + serde::Serialize>(input: &Value) {
        let parsed: T = serde_json::from_value(input.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), *input);
    }

    let cards = fixture!("cards");
    round_trip::<ReviewGuideStateReq>(&cards["request"]);
    round_trip::<ReviewAttemptEventReq>(&cards["event"]);
    round_trip::<Vec<GuideCardState>>(&cards["cards"]);
    round_trip::<GuideCardState>(&cards["submitted"]);
    round_trip::<Vec<StageView>>(&cards["stages"]);
    for key in ["answerKey", "answerJson", "rubric", "attemptId", "score", "source"] {
        let mut missing = cards["cards"][0].clone();
        missing.as_object_mut().unwrap().remove(key);
        assert!(serde_json::from_value::<GuideCardState>(missing).is_err(), "{key}");
    }
    let mut event = cards["event"].clone();
    event["answerKey"] = json!("forged");
    assert!(serde_json::from_value::<ReviewAttemptEventReq>(event).is_err());
    let grades = fixture!("grades");
    round_trip::<GradeQuote>(&grades["quote"]);
    round_trip::<Vec<GradeItem>>(&grades["items"]);
    let retest = fixture!("retest");
    round_trip::<ReviewRetestQuoteReq>(&retest["request"]);
    round_trip::<RetestQuote>(&retest["quote"]);
    round_trip::<RetestBatch>(&retest["batch"]);
    round_trip::<RetestStart>(&retest["start"]);
    let mut leaking = retest["batch"].clone();
    leaking["questionIds"] = retest["start"]["questionIds"].clone();
    assert!(serde_json::from_value::<RetestBatch>(leaking).is_err());
}

#[test]
fn schedule_sample_balances_fixed_and_requested_minutes() {
    let plan = fixture!("plan");
    let key = super::occurrence_key("digital", "practice", "logic", "1");
    assert_eq!(plan["tasks"][0]["occurrenceKey"], key);
    assert_ne!(
        super::occurrence_key("a:b", "card", "c", "1"),
        super::occurrence_key("a", "card", "b:c", "1")
    );
    let val = json!({"minutes":60,"lockedMinutes":60,"requestedMinutes":null,"planIds":["term"]});
    let stored: super::StoredAllocation = serde_json::from_value(val.clone()).unwrap();
    assert_eq!(serde_json::to_value(stored).unwrap(), val);
    let day = &plan["draft"]["days"][0];
    let amounts: Vec<_> = day["allocations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            item["lockedMinutes"]
                .as_i64()
                .or_else(|| item["requestedMinutes"].as_i64())
                .unwrap()
        })
        .collect();
    assert_eq!(amounts, [150, 150, 60]);
    assert_eq!(amounts.iter().sum::<i64>(), day["totalMinutes"]);
    assert_eq!(
        plan["tasks"][0]["occurrenceKey"],
        plan["draft"]["moves"][0]["occurrenceKey"]
    );
    assert_eq!(plan["tasks"][0]["planIds"], json!(["daily", "term"]));
}

fn schedule_move_fixture(whole: bool) -> rusqlite::Connection {
    let db = move_fixture();
    db.execute_batch(r#"
        INSERT INTO study_plan(id,title,course_id,created_at,updated_at)
          VALUES ('p','daily','a',1,1),('p2','sprint','a',1,1);
        INSERT INTO plan_material VALUES('p','m',0),('p2','m',0);
        INSERT INTO rs_course_policy VALUES ('a','goal',NULL,'p','pass','2031-01-06','snap',1,'[]',660);
        INSERT INTO plan_daily_task(id,plan_id,course_id,kp_id,stage,title,scheduled_date,created_at,updated_at)
          VALUES ('t','p','a','k','learn','one','2031-01-02',1,1),
                 ('u','p2','a','k','learn','two','2031-01-02',1,1);
        INSERT INTO rs_task_slot SELECT id,'["v1","a","learn","k","0"]',20,1,600,NULL,'snap','m',0
           FROM plan_daily_task;
        INSERT INTO rs_task_link SELECT occurrence_key,task_id,'daily',plan_id
           FROM rs_task_slot JOIN plan_daily_task ON task_id=id;
        INSERT INTO rs_day_budget VALUES('2031-01-02',80,
          '{"a":{"minutes":60,"lockedMinutes":null,"requestedMinutes":null,"planIds":["p","p2"]},
            "third":{"minutes":20,"lockedMinutes":20,"requestedMinutes":null,"planIds":["english"]}}','snap',1);
    "#).unwrap();
    if whole {
        db.execute_batch("UPDATE material SET deleted_at=1 WHERE id='other';
          UPDATE rs_day_budget SET allocations_json=json_set(allocations_json,'$.a.lockedMinutes',60)").unwrap();
    } else {
        db.execute_batch("INSERT INTO plan_material VALUES('p','other',1),('p2','other',1)")
            .unwrap();
    }
    db
}

fn shift_slots(db: &mut rusqlite::Connection) -> AppResult<()> {
    let tx = db.transaction()?;
    tx.execute_batch(
        "UPDATE material SET course_id='b' WHERE id='m';
       UPDATE knowledge_point SET course_id='b' WHERE id='k';
       UPDATE plan_daily_task SET course_id='b' WHERE id IN ('t','u')",
    )?;
    reassign_plan_slots(&tx, "m", "a", "b", &["t".into(), "u".into()], 55)?;
    tx.commit()?;
    Ok(())
}

#[test]
fn moving_scheduled_sources_shifts_only_distinct_pending_minutes() {
    for whole in [false, true] {
        let mut db = schedule_move_fixture(whole);
        shift_slots(&mut db).unwrap();
        let allocations: String = db.query_row("SELECT allocations_json FROM rs_day_budget WHERE total_minutes=80 AND version<>'snap'", [], |r|r.get(0)).unwrap();
        let amounts: HashMap<String, StoredAllocation> =
            serde_json::from_str(&allocations).unwrap();
        assert_eq!(amounts["third"].locked_minutes, Some(20));
        assert_eq!(amounts["b"].minutes, if whole { 60 } else { 20 });
        assert_eq!(amounts["b"].locked_minutes, whole.then_some(60));
        assert_eq!(amounts.get("a").map(|a| a.minutes), (!whole).then_some(40));
        assert_eq!(
            db.query_row(
                "SELECT course_id FROM rs_course_policy WHERE exam_minute=660",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            if whole { "b" } else { "a" }
        );
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM rs_task_link JOIN rs_task_slot USING(task_id,occurrence_key)
            WHERE occurrence_key=? AND manual=1 AND start_minute=600",
                [occurrence_key("b", "learn", "k", "0")],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            2
        );
    }
}

#[test]
fn moving_a_fixed_share_or_splitting_an_activity_rolls_back() {
    for inject in [
        "UPDATE rs_day_budget SET allocations_json=json_set(allocations_json,'$.a.lockedMinutes',60)",
        "UPDATE rs_task_slot SET minutes=30 WHERE task_id='u'",
        "UPDATE rs_task_slot SET occurrence_key='unproven'",
        "UPDATE rs_day_budget SET allocations_json='{}'",
        "UPDATE rs_course_policy SET focus_kp_ids_json=json_array('k')",
        "UPDATE rs_course_policy SET cursor_json=json_object('materialId','m')",
        "INSERT INTO plan_daily_task SELECT 'extra',plan_id,course_id,kp_id,stage,title,scheduled_date,ord,completed,created_at,updated_at,deleted_at FROM plan_daily_task WHERE id='t';
         INSERT INTO rs_task_slot SELECT 'extra',occurrence_key,minutes,manual,start_minute,completed_day,version,material_id,0 FROM rs_task_slot WHERE task_id='t'",
    ] {
        let mut db=schedule_move_fixture(false);
        db.execute_batch(inject).unwrap();
        assert_eq!(shift_slots(&mut db).unwrap_err().code,"review_move_conflict","{inject}");
        assert_eq!(db.query_row("SELECT course_id FROM material WHERE id='m'",[],|r|r.get::<_,String>(0)).unwrap(),"a");
        assert_eq!(db.query_row("SELECT version FROM rs_day_budget",[],|r|r.get::<_,String>(0)).unwrap(),"snap");
    }
}

#[test]
fn moving_an_entire_course_combines_unused_automatic_minutes_and_sources() {
    let mut db = schedule_move_fixture(true);
    db.execute_batch(r#"
        UPDATE rs_day_budget SET total_minutes=120,
          allocations_json=json_set(allocations_json,'$.a.lockedMinutes',NULL,
            '$.b',json('{"minutes":40,"planIds":["week"]}'));
        INSERT INTO rs_day_budget SELECT '2031-01-03',total_minutes,allocations_json,version,updated_at
          FROM rs_day_budget;
    "#).unwrap();
    shift_slots(&mut db).unwrap();
    let mut stmt = db.prepare("SELECT allocations_json FROM rs_day_budget ORDER BY day").unwrap();
    let days = stmt.query_map([], |row| row.get::<_, String>(0)).unwrap()
        .collect::<rusqlite::Result<Vec<_>>>().unwrap();
    assert_eq!(days.len(), 2);
    for day in days {
        let amounts: HashMap<String, StoredAllocation> = serde_json::from_str(&day).unwrap();
        assert_eq!(amounts["b"].minutes, 100);
        assert_eq!(amounts["b"].plan_ids, ["p", "p2", "week"]);
        assert_eq!(amounts["third"].locked_minutes, Some(20));
        assert!(!amounts.contains_key("a"));
    }
}

#[test]
fn schedule_contract_uses_the_shared_draft_and_validates_confirmation_fields() {
    use crate::learning::review_api::{PlanDraft, PlanState, ReviewPlanApplyReq, ReviewPlanStateReq};

    let mut plan = fixture!("plan");
    let scope = json!({"planIds":["term"], "courseIds":["digital"]});
    let read: ReviewPlanStateReq = serde_json::from_value(scope.clone()).unwrap();
    assert_eq!(serde_json::to_value(read).unwrap(), scope);
    let request = json!({"draft": plan["draft"], "digest": plan["digest"]});
    let apply: ReviewPlanApplyReq = serde_json::from_value(request.clone()).unwrap();
    assert_eq!(serde_json::to_value(apply).unwrap(), request);
    let state: PlanState = serde_json::from_value(plan.clone()).unwrap();
    // Only fields defined as optional and equal to their defaults can be elided.
    let wire = serde_json::to_value(&state).unwrap();
    for field in ["legacy", "taskId", "completedDay", "completedDayEstimated"] {
        if wire["tasks"][0].get(field).is_none() {
            plan["tasks"][0].as_object_mut().unwrap().remove(field);
        }
    }
    assert_eq!(wire, plan);
    assert_eq!(serde_json::from_value::<PlanState>(wire).unwrap(), state);

    for field in ["lockedMinutes", "requestedMinutes"] {
        let mut bad = plan["draft"].clone();
        bad["days"][0]["allocations"][0].as_object_mut().unwrap().remove(field);
        assert!(serde_json::from_value::<PlanDraft>(bad).is_err());
    }
    let mut bad = plan["draft"].clone();
    bad["moves"][0].as_object_mut().unwrap().remove("startMinute");
    assert!(serde_json::from_value::<PlanDraft>(bad).is_err());
    assert!(serde_json::from_value::<ReviewPlanApplyReq>(json!({"draft":plan["draft"]})).is_err());
    assert!(serde_json::from_value::<ReviewPlanStateReq>(json!({"planIds":[]})).is_err());
    let _ = (
        crate::commands::review_plan_state,
        crate::commands::review_plan_preview,
        crate::commands::review_plan_apply,
    );
}


#[test]
fn shared_course_mode_contract_requires_explicit_optional_fields() {
    use crate::learning::review_api::ReviewCourseModeReq;

    let _ = crate::commands::review_course_mode;
    for v in fixture!("mode").as_object().unwrap().values() {
        let input: ReviewCourseModeReq = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(&serde_json::to_value(input).unwrap(), v);
        for name in ["courseId", "planId", "mode", "cursor", "version", "goal", "days"] {
            let mut bad = v.clone();
            bad.as_object_mut().unwrap().remove(name);
            assert!(serde_json::from_value::<ReviewCourseModeReq>(bad).is_err());
        }
    }
    let mut bad = fixture!("mode")["page"].clone();
    bad["cursor"].as_object_mut().unwrap().remove("chapterId");
    assert!(serde_json::from_value::<ReviewCourseModeReq>(bad).is_err());
}
