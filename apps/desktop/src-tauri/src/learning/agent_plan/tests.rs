use super::*;
use crate::learning::{
    guide::tests::fixture, home_today_tasks, plan_daily_task_update_status, plan_daily_tasks_list,
};
use chrono::{Local, TimeZone};
use rusqlite::{Connection, TransactionBehavior};
use serde_json::{Value, json};

fn now() -> i64 {
    Local
        .with_ymd_and_hms(2032, 2, 28, 9, 0, 0)
        .unwrap()
        .timestamp_millis()
}
fn scope() -> Value {
    json!({"courseIds":["c"],"sessionId":"s","materialId":null,"materialRevision":null,"page":null,"planId":null,"workspaceGeneration":1})
}
fn intent() -> Value {
    json!({"kind":"plan","title":"三日复习","startDay":"2032-02-28","minutes":[120,120,120]})
}
fn publish(db: &mut Connection, s: &Value, p: &Value) -> AppResult<Value> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let result = apply(&tx, s, p, now() + 1000)?;
    tx.commit()?;
    Ok(result)
}
fn reverse(db: &mut Connection, s: &Value, receipt: &Value, commit: bool) -> AppResult<Value> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let result = undo(&tx, s, receipt, now() + 2000, commit)?;
    tx.commit()?;
    Ok(result)
}

#[test]
fn read_only_three_days_ordinary_plan_native_views_and_reversible_receipt() -> AppResult<()> {
    let mut db = fixture()?;
    let mut s = scope();
    s["materialId"] = json!("m");
    let changed = db.total_changes();
    let p = preview(&db, &s, &intent(), now())?;
    assert_eq!(changed, db.total_changes());
    assert_eq!(p["conflicts"], json!([]));
    assert_eq!(p["days"][1]["day"], "2032-02-29");
    assert_eq!(p["days"][2]["day"], "2032-03-01");
    for day in p["days"].as_array().unwrap() {
        assert_eq!(day["minutes"], 120);
        assert_eq!(day["budget"], 120);
        assert_eq!(day["occupied"], 0);
    }
    assert!(crate::materials::plan_list(&db)?.is_empty());
    let receipt = publish(&mut db, &s, &p)?;
    let plans = crate::materials::plan_list(&db)?;
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0].material_ids, vec!["m"]);
    assert_eq!(plans[0].deadline, None);
    assert_eq!(receipt["refs"][0]["id"], plans[0].id);
    let tasks = plan_daily_tasks_list(&db, &plans[0].id)?;
    assert_eq!(tasks.len(), 3);
    for (i, task) in tasks.iter().enumerate() {
        assert_eq!(task.minutes, Some(120));
        assert!(matches!(task.kp_id.as_deref(), Some("k" | "l")));
        assert_eq!(p["changes"][i]["after"], task.title);
        assert_eq!(p["changes"][i]["day"], task.scheduled_date);
        assert_eq!(task.source_plan_ids, [plans[0].id.clone()]);
        assert!(!task.completed);
    }
    assert_eq!(home_today_tasks(&db, Some("2032-02-28"))?, tasks[..1]);
    assert_eq!(
        db.query_row(
            "SELECT (SELECT count(*) FROM rs_course_policy)+(SELECT count(*) FROM rs_day_budget)",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        0
    );
    assert!(publish(&mut db, &s, &p).is_err());
    let changed = db.total_changes();
    assert_eq!(
        reverse(&mut db, &s, &receipt, false)?["conflicts"],
        json!([])
    );
    assert_eq!(changed, db.total_changes());
    assert_eq!(
        reverse(&mut db, &s, &receipt, true)?["conflicts"],
        json!([])
    );
    assert!(crate::materials::plan_list(&db)?.is_empty());
    assert!(home_today_tasks(&db, Some("2032-03-01"))?.is_empty());
    assert_eq!(db.query_row("SELECT (SELECT count(*) FROM rs_task_slot)+(SELECT count(*) FROM rs_task_link)+(SELECT count(*) FROM plan_material)",[],|r|r.get::<_,i64>(0))?,0);
    Ok(())
}

#[test]
fn revisions_follow_original_indexes_and_budget_is_hard() -> AppResult<()> {
    let mut db = fixture()?;
    let mut request = intent();
    request["minutes"][1] = json!(90);
    request["focusKpIds"] = json!(["l"]);
    request["moves"] = json!([{"index":1,"day":"2032-03-01","minutes":90,"startMinute":570}]);
    let p = preview(&db, &scope(), &request, now())?;
    assert_eq!(p["days"][1]["minutes"], 0);
    assert_eq!(p["days"][2]["minutes"], 210);
    assert!(!p["conflicts"].as_array().unwrap().is_empty());
    assert!(publish(&mut db, &scope(), &p).is_err());
    request["moves"]
        .as_array_mut()
        .unwrap()
        .push(json!({"index":2,"day":"2032-03-01","minutes":30,"startMinute":660}));
    let p = preview(&db, &scope(), &request, now())?;
    assert_eq!(p["conflicts"], json!([]));
    assert_eq!(p["days"][2]["minutes"], 120);
    assert_eq!(p["changes"][1]["startMinute"], 570);
    let receipt = publish(&mut db, &scope(), &p)?;
    let tasks = plan_daily_tasks_list(&db, receipt["refs"][0]["id"].as_str().unwrap())?;
    assert_eq!(tasks[0].kp_id.as_deref(), Some("l"));
    assert_eq!(tasks[1].scheduled_date, "2032-03-01");
    assert_eq!(tasks[1].minutes, Some(90));
    Ok(())
}

#[test]
fn validation_rejects_unknown_scope_targets_dates_and_fields() -> AppResult<()> {
    let db = fixture()?;
    let changed = db.total_changes();
    for (key, bad) in [
        ("minutes", json!([])),
        ("minutes", json!([1.5])),
        ("minutes", json!([0])),
        ("minutes", json!([-1])),
        ("minutes", json!([1441])),
        ("startDay", json!("2033-02-29")),
        ("startDay", json!("2032-02-27")),
        ("title", json!("  ")),
        ("examDay", json!("2032-03-01")),
        ("approved", json!(true)),
        ("focusKpIds", json!(["j"])),
        ("focusKpIds", json!(["l", "l"])),
        ("focusKpIds", json!(["unknown"])),
        (
            "moves",
            json!([{"index":0,"day":"2032-02-28","minutes":15,"startMinute":1430}]),
        ),
        (
            "moves",
            json!([{"index":3,"day":"2032-02-28","minutes":15}]),
        ),
        (
            "moves",
            json!([{"index":0,"day":"2032-04-01","minutes":15}]),
        ),
        (
            "moves",
            json!([{"index":1,"day":"2032-03-01","minutes":10,"force":true}]),
        ),
        (
            "moves",
            json!([{"index":0,"day":"2032-02-28","minutes":15},{"index":0,"day":"2032-03-01","minutes":10}]),
        ),
    ] {
        let mut request = intent();
        request[key] = bad;
        assert!(
            preview(&db, &scope(), &request, now()).is_err(),
            "{request}"
        );
    }
    for (key, bad) in [
        ("courseIds", json!([])),
        ("courseIds", json!(["c", "c"])),
        ("courseIds", json!([crate::db::RESEARCH_LIBRARY_COURSE_ID])),
        ("materialId", json!("n")),
        ("planId", json!("deleted")),
    ] {
        let mut s = scope();
        s[key] = bad;
        assert!(preview(&db, &s, &intent(), now()).is_err());
    }
    let mut next_year = intent();
    next_year["startDay"] = json!("2032-12-31");
    assert_eq!(
        preview(&db, &scope(), &next_year, now())?["days"][1]["day"],
        "2033-01-01"
    );
    assert_eq!(changed, db.total_changes());
    Ok(())
}

fn other_course(db: &Connection) -> AppResult<()> {
    db.execute_batch(r#"INSERT INTO study_plan(id,course_id,title,created_at,updated_at) VALUES('external','d','P',1,1);
        INSERT INTO plan_daily_task VALUES('locked','external','d','j','review','Other','2032-02-29',0,0,1,1,NULL),
           ('done','external','d','j','practice','Completed','2032-02-28',0,1,1,1,NULL);
        INSERT INTO rs_task_slot(task_id,occurrence_key,minutes,manual,start_minute,completed_day,version)
            VALUES ('locked','ext',30,1,600,NULL,'1'),('done','hist',15,0,NULL,'2032-02-28','1');
        INSERT INTO rs_day_budget VALUES('2032-02-29',100,
            '{"d":{"minutes":40,"lockedMinutes":40,"requestedMinutes":null,"planIds":["external"]}}','b1',1);"#)?;
    Ok(())
}

#[test]
fn unused_sprint_days_can_host_agent_plans_but_explicit_zero_is_binding() -> AppResult<()> {
    let mut db = fixture()?;
    other_course(&db)?;
    db.execute_batch(
        r#"INSERT INTO study_plan(id,course_id,title,created_at,updated_at)
        VALUES ('sprint','c','Existing sprint',1,1);
        UPDATE rs_day_budget SET allocations_json = json_set(allocations_json, '$.c',
            json('{"minutes":0,"lockedMinutes":null,"requestedMinutes":null,"planIds":["sprint"]}'))
        WHERE day='2032-02-29';"#,
    )?;
    let stored = "SELECT allocations_json FROM rs_day_budget WHERE day='2032-02-29'";
    let original: String = db.query_row(stored, [], |r| r.get(0))?;
    let p = preview(&db, &scope(), &intent(), now())?;
    assert_eq!(p["conflicts"], json!([]));
    // 100 total, 40 reserved by the other course even though only 30 are in use.
    assert_eq!(
        p["days"][1],
        json!({"day":"2032-02-29","budget":100,"occupied":30,"minutes":60})
    );
    let receipt = publish(&mut db, &scope(), &p)?;
    reverse(&mut db, &scope(), &receipt, true)?;
    assert_eq!(
        db.query_row(stored, [], |r| r.get::<_, String>(0))?,
        original
    );

    for field in ["lockedMinutes", "requestedMinutes"] {
        db.execute(
            "UPDATE rs_day_budget SET allocations_json=json_set(?1,?2,0) WHERE day='2032-02-29'",
            params![original, format!("$.c.{field}")],
        )?;
        let blocked = preview(&db, &scope(), &intent(), now())?;
        assert!(
            !blocked["conflicts"].as_array().unwrap().is_empty(),
            "{field}"
        );
        assert!(publish(&mut db, &scope(), &blocked).is_err());
    }
    Ok(())
}

#[test]
fn shared_budget_pins_completed_time_and_other_courses_survive() -> AppResult<()> {
    let mut db = fixture()?;
    other_course(&db)?;
    let original = plan_daily_tasks_list(&db, "external")?;
    let mut request = intent();
    request["moves"] = json!([{"index":1,"day":"2032-02-29","minutes":50,"startMinute":610}]);
    let blocked = preview(&db, &scope(), &request, now())?;
    assert!(blocked["conflicts"].to_string().contains("时段重叠"));
    assert!(publish(&mut db, &scope(), &blocked).is_err());
    request["moves"][0]["startMinute"] = json!(630);
    request["moves"][0]["minutes"] = json!(65);
    let blocked = preview(&db, &scope(), &request, now())?;
    assert!(!blocked["conflicts"].as_array().unwrap().is_empty());
    assert!(publish(&mut db, &scope(), &blocked).is_err());
    let p = preview(&db, &scope(), &intent(), now())?;
    assert_eq!(p["days"][0]["occupied"], 15);
    assert_eq!(p["days"][0]["minutes"], 105);
    assert_eq!(
        p["days"][1],
        json!({"day":"2032-02-29","occupied":30,"minutes":60,"budget":100})
    );
    let receipt = publish(&mut db, &scope(), &p)?;
    db.execute("UPDATE course SET title='Different' WHERE id='d'", [])?;
    assert_eq!(
        reverse(&mut db, &scope(), &receipt, true)?["conflicts"],
        json!([])
    );
    assert_eq!(original, plan_daily_tasks_list(&db, "external")?);
    assert_eq!(
        db.query_row("SELECT version FROM rs_day_budget", [], |r| r
            .get::<_, String>(0))?,
        "b1"
    );
    Ok(())
}

#[test]
fn transaction_rechecks_calendar_and_readback_and_can_roll_back_receipt() -> AppResult<()> {
    let mut db = fixture()?;
    let mut old = preview(&db, &scope(), &intent(), now())?;
    db.execute("UPDATE course SET title='Changed' WHERE id='c'", [])?;
    assert!(publish(&mut db, &scope(), &old).is_err());
    old = preview(&db, &scope(), &intent(), now())?;
    db.execute(
        "INSERT INTO rs_day_budget VALUES('2032-02-28',100,'{}','b',1)",
        [],
    )?;
    assert!(publish(&mut db, &scope(), &old).is_err());
    let p = preview(&db, &scope(), &intent(), now())?;
    let mut bad = p.clone();
    bad["edits"][0]["row"]["minutes"] = json!(61);
    assert!(publish(&mut db, &scope(), &bad).is_err());
    for trigger in [
        "CREATE TRIGGER fail AFTER INSERT ON rs_task_slot WHEN (SELECT count(*) FROM rs_task_slot)=2 BEGIN SELECT RAISE(ABORT,'simulated failure'); END;",
        "CREATE TRIGGER fail AFTER INSERT ON rs_task_slot BEGIN UPDATE rs_task_slot SET minutes=1 WHERE task_id=new.task_id; END;",
    ] {
        db.execute_batch(trigger)?;
        assert!(publish(&mut db, &scope(), &p).is_err());
        db.execute_batch("DROP TRIGGER fail;")?;
        assert!(crate::materials::plan_list(&db)?.is_empty());
        assert!(home_today_tasks(&db, Some("2032-03-01"))?.is_empty());
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let _receipt = apply(&tx, &scope(), &p, now() + 1000)?;
    assert_eq!(crate::materials::plan_list(&tx)?.len(), 1);
    tx.rollback()?;
    assert!(crate::materials::plan_list(&db)?.is_empty());
    Ok(())
}

#[test]
fn completed_changed_dependent_and_attempted_tasks_have_read_only_undo_conflict() -> AppResult<()> {
    for mutation in [
        "complete",
        "UPDATE study_plan SET title='Manual change'",
        "UPDATE rs_task_slot SET minutes=1",
        "INSERT INTO learning_evidence(id,kp_id,source_kind,score,created_at) VALUES('e','k','teachback',1,3)",
        "INSERT INTO question(id,course_id,kind,stem,answer_key,created_at,updated_at) VALUES('q','c','tf','Test','true',1,1);
         INSERT INTO question_kp(question_id,kp_id) VALUES('q','k');
         INSERT INTO attempt(id,question_id,answer_json,is_correct,created_at,updated_at) VALUES('a','q','{}',1,1,1)",
        "INSERT INTO plan_material SELECT id,'m',0 FROM study_plan",
        "INSERT INTO plan_daily_task SELECT 'later',id,'c','k','learn','Extra','2032-03-01',2,0,1,1,NULL FROM study_plan",
        "UPDATE artifact SET plan_id=(SELECT id FROM study_plan LIMIT 1) WHERE id='a'",
    ]{
        let mut db=fixture()?;
        let p=preview(&db,&scope(),&intent(),now())?;
        let receipt=publish(&mut db,&scope(),&p)?;
        if mutation=="complete"{
            plan_daily_task_update_status(&db,receipt["refs"][1]["id"].as_str().unwrap(),true)?;
        }else{
            db.execute_batch(mutation)?;
        }
        let changed=db.total_changes();
        let blocked=reverse(&mut db,&scope(),&receipt,true)?;
        assert!(!blocked["conflicts"].as_array().unwrap().is_empty(),"{mutation}");
        assert!(!blocked["changes"].as_array().unwrap().is_empty());
        assert_eq!(db.total_changes(),changed);
    }
    Ok(())
}

fn existing_scope(db: &Connection) -> AppResult<Value> {
    db.execute_batch("INSERT INTO study_plan(id,course_id,title,goal,created_at,updated_at) VALUES('old','c','原名','原目标',1,1);
        INSERT INTO plan_material VALUES('old','m',0);
        INSERT INTO plan_daily_task VALUES('legacy','old','c','k','learn','Before','2032-02-28',0,0,1,1,NULL),
            ('slot','old','c','l','review','Timed','2032-02-29',1,0,1,1,NULL),
            ('pin','old','c','k','practice','Locked','2032-03-01',0,0,1,1,NULL);
        INSERT INTO rs_task_slot(task_id,occurrence_key,minutes,manual,start_minute,version,material_id)
           VALUES ('slot','existing',35,0,NULL,'v1','m'),('pin','pinned',30,1,720,'v1','m');
        INSERT INTO rs_task_link VALUES('existing','slot','daily','old'),('pinned','pin','daily','old');")?;
    let mut s = scope();
    s["planId"] = json!("old");
    Ok(s)
}

#[test]
fn existing_plan_preserves_locks_and_reverses_only_its_changed_fields() -> AppResult<()> {
    let mut db = fixture()?;
    let s = existing_scope(&db)?;
    let mut request = intent();
    request["moves"] = json!([{"index":2,"day":"2032-02-29","minutes":10}]);
    let blocked = preview(&db, &s, &request, now())?;
    assert!(blocked["conflicts"].to_string().contains("锁定"));
    assert!(publish(&mut db, &s, &blocked).is_err());
    request["moves"] = json!([{"index":0,"day":"2032-03-01","minutes":45,"startMinute":480},
                            {"index":1,"day":"2032-03-01","minutes":35,"startMinute":540}]);
    let p = preview(&db, &s, &request, now())?;
    assert_eq!(p["conflicts"], json!([]));
    assert!(
        p["changes"][0]["before"]
            .as_str()
            .unwrap()
            .contains("2032-02-28")
    );
    assert_eq!(p["days"][2]["occupied"], 30);
    let receipt = publish(&mut db, &s, &p)?;
    let tasks = plan_daily_tasks_list(&db, "old")?;
    assert!(tasks.iter().all(|t| t.scheduled_date == "2032-03-01"));
    let t = tasks.iter().find(|t| t.id == "legacy").unwrap();
    assert_eq!(t.minutes, Some(45));
    assert_eq!(t.plan_title.as_deref(), Some("三日复习"));
    assert!(t.occurrence_key.is_some());
    let reversed = reverse(&mut db, &s, &receipt, true)?;
    assert_eq!(reversed["conflicts"], json!([]));
    let tasks = plan_daily_tasks_list(&db, "old")?;
    assert_eq!(tasks.len(), 3);
    assert_eq!(tasks[0].scheduled_date, "2032-02-28");
    assert_eq!(tasks[0].minutes, None);
    assert_eq!(tasks[0].occurrence_key, None);
    assert_eq!(tasks[1].scheduled_date, "2032-02-29");
    assert_eq!(tasks[1].minutes, Some(35));
    assert_eq!(tasks[1].locked, Some(false));
    assert_eq!(tasks[2].locked, Some(true));
    let plans = crate::materials::plan_list(&db)?;
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0].title, "原名");
    assert_eq!(plans[0].goal.as_deref(), Some("原目标"));
    assert_eq!(plans[0].material_ids, ["m"]);
    Ok(())
}

#[test]
fn inverse_reschedule_detects_later_calendar_collision() -> AppResult<()> {
    let mut db = fixture()?;
    let s = existing_scope(&db)?;
    db.execute(
        "UPDATE rs_task_slot SET start_minute=600 WHERE task_id='slot'",
        [],
    )?;
    let mut request = intent();
    request["moves"] = json!([{"index":1,"day":"2032-03-01","minutes":40}]);
    let p = preview(&db, &s, &request, now())?;
    let receipt = publish(&mut db, &s, &p)?;
    other_course(&db)?;
    let changed = db.total_changes();
    let inverse = reverse(&mut db, &s, &receipt, true)?;
    assert!(inverse["conflicts"].to_string().contains("时段重叠"));
    assert_eq!(changed, db.total_changes());
    Ok(())
}

#[test]
fn multiple_courses_use_independent_real_plans_with_one_budget_and_real_mistake() -> AppResult<()> {
    let mut db = fixture()?;
    db.execute(
        "INSERT INTO mistake(id,course_id,kp_id,created_at,updated_at) VALUES('err','c','l',1,1)",
        [],
    )?;
    let mut s = scope();
    s["courseIds"] = json!(["c", "d"]);
    let p = preview(&db, &s, &intent(), now())?;
    assert_eq!(p["conflicts"], json!([]));
    let receipt = publish(&mut db, &s, &p)?;
    let plans = crate::materials::plan_list(&db)?;
    assert_eq!(plans.len(), 2);
    let today = home_today_tasks(&db, Some("2032-02-28"))?;
    assert_eq!(today.len(), 2);
    assert!(today.iter().all(|t| t.minutes == Some(60)));
    assert!(
        today
            .iter()
            .any(|t| t.kp_id.as_deref() == Some("l") && t.stage == "mistakes")
    );
    assert!(today.iter().any(|t| t.kp_id.as_deref() == Some("j")));
    assert_eq!(
        reverse(&mut db, &s, &receipt, true)?["conflicts"],
        json!([])
    );
    assert!(crate::materials::plan_list(&db)?.is_empty());
    Ok(())
}

#[test]
fn unscoped_calendar_rows_and_same_course_pins_do_not_leave_phantom_time() -> AppResult<()> {
    let db = fixture()?;
    db.execute_batch("INSERT INTO study_plan(id,title,course_id,created_at,updated_at) VALUES('solo','Legacy',NULL,1,1),('p','P','c',1,1);
        INSERT INTO plan_daily_task VALUES('unscoped','solo',NULL,NULL,'learn','General','2032-02-29',0,0,1,1,NULL),
          ('other','p','c','l','learn','Same course','2032-02-28',0,0,1,1,NULL);
        INSERT INTO rs_task_slot(task_id,occurrence_key,minutes,manual,start_minute,version)
          VALUES('other','appointment',30,1,1380,'1');")?;
    let p = preview(&db, &scope(), &intent(), now())?;
    assert_eq!(p["days"][1]["occupied"], 20);
    assert_eq!(p["days"][1]["minutes"], 100);
    // 22:00 remaining minutes are split into 60 and 30. The proposed 90
    // minutes of study must fit one contiguous interval.
    let late = Local
        .with_ymd_and_hms(2032, 2, 28, 22, 0, 0)
        .unwrap()
        .timestamp_millis();
    let late_preview = preview(&db, &scope(), &intent(), late)?;
    assert!(!late_preview["conflicts"].as_array().unwrap().is_empty());
    Ok(())
}

#[test]
fn free_mode_and_expired_slots_block_without_overwriting_the_policy() -> AppResult<()> {
    let mut db = fixture()?;
    db.execute_batch("INSERT INTO rs_course_policy(course_id,mode,version,updated_at) VALUES('c','free','held',1);")?;
    let p = preview(&db, &scope(), &intent(), now())?;
    assert!(!p["conflicts"].as_array().unwrap().is_empty());
    assert!(publish(&mut db, &scope(), &p).is_err());
    db.execute("DELETE FROM rs_course_policy WHERE course_id='c'", [])?;
    let mut request = intent();
    request["moves"] = json!([{"index":0,"day":"2032-02-28","minutes":20,"startMinute":541}]);
    let p = preview(&db, &scope(), &request, now())?;
    assert_eq!(p["conflicts"], json!([]));
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    assert!(apply(&tx, &scope(), &p, now() + 61_000).is_err());
    assert!(crate::materials::plan_list(&tx)?.is_empty());
    Ok(())
}
