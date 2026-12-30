use super::change_mode;
use crate::error::AppResult;
use crate::home_summary::home_dashboard_summary_at;
use crate::learning::{
    guide::tests::fixture, home_today_tasks, plan_daily_tasks_list, review_due_cards,
};
use crate::learning::{plan_store, review_api::*};
use crate::review_contract::occurrence_key;
use chrono::{Local, TimeZone};
use rusqlite::Connection;
use rusqlite::params;

#[test]
fn paused_course_drops_only_automatic_reminders_and_keeps_review_access() -> AppResult<()> {
    let db = fixture()?;
    db.execute_batch(
        "INSERT INTO study_plan(id,course_id,title,created_at,updated_at) VALUES('p','c','P',1,1);
         INSERT INTO plan_material VALUES('p','m',0),('p','n',1);
         INSERT INTO plan_daily_task VALUES
            ('a','p','c','k','learn','A','2032-03-01',0,0,1,1,NULL),
            ('b','p','c','k','learn','B','2032-03-02',1,1,1,1,NULL),
            ('c','p','d','j','learn','C','2032-03-02',2,0,1,1,NULL);
         INSERT INTO review_card(id,course_id,front,back,due_at,created_at,updated_at)
            VALUES ('d0','d','D','A',2,1,1),('c0','c','C','A',2,2,2);
         INSERT INTO rs_course_policy(course_id,mode,version,updated_at) VALUES('c','free','v',1)",
    )?;
    let saved = db.total_changes();
    let home = home_dashboard_summary_at(&db, 2, None)?;
    assert_eq!(home.due_review_cards_count, 1);
    assert_eq!(serde_json::to_value(&home)?["firstDueCourseId"], "d");
    let mut ids: Vec<_> = home_today_tasks(&db, Some("2032-03-02"))?
        .into_iter()
        .map(|t| t.id)
        .collect();
    ids.sort();
    assert_eq!(ids, ["b", "c"]);
    assert_eq!(plan_daily_tasks_list(&db, "p")?.len(), 3);
    assert_eq!(review_due_cards(&db, Some("c"), None, None, None)?.len(), 1);
    assert_eq!(db.total_changes(), saved);
    db.execute("UPDATE rs_course_policy SET mode='goal'", [])?;
    let active = home_dashboard_summary_at(&db, 2, None)?;
    assert_eq!(active.due_review_cards_count, 2);
    assert_eq!(serde_json::to_value(&active)?["firstDueCourseId"], "c");
    assert_eq!(home_today_tasks(&db, Some("2032-03-02"))?.len(), 3);
    let before = home_dashboard_summary_at(&db, 1, None)?;
    assert_eq!(before.due_review_cards_count, 0);
    assert_eq!(
        serde_json::to_value(&before)?.get("firstDueCourseId"),
        Some(&serde_json::Value::Null)
    );
    Ok(())
}

#[test]
fn late_classroom_budget_edit_only_carries_automatic_work_to_tomorrow() -> AppResult<()> {
    let mut db = shared()?;
    let req = classroom(&db)?;
    let initial = change_mode(&mut db, req, at(1))?;
    let mut draft = initial.draft;
    draft.days[0].allocations[0].locked_minutes = Some(170);
    draft.days[1].allocations[0].locked_minutes = Some(20);
    let mut tomorrow = draft.days[0].clone();
    tomorrow.day = "2032-03-02".into();
    tomorrow.allocations[0].locked_minutes = Some(120);
    draft.days.insert(1, tomorrow);
    let late = Local
        .with_ymd_and_hms(2032, 3, 1, 23, 59, 0)
        .unwrap()
        .timestamp_millis();
    let staged = plan_store::preview(&db, &draft, late)?;
    let saved = plan_store::apply(
        &mut db,
        &ReviewPlanApplyReq {
            draft,
            digest: staged.digest.clone(),
        },
        late,
    )?;
    for s in [staged, saved] {
        assert!(s.conflicts.is_empty(), "{:?}", s.conflicts);
        assert_eq!(s.modes, initial.modes);
        assert!(
            s.tasks
                .iter()
                .filter(|r| r.day == "2032-03-01")
                .all(|r| r.completed || r.manual)
        );
        assert!(s.tasks.iter().any(|r| r.task_id.as_deref() == Some("pin")
            && r.day == "2032-03-01"
            && r.start_minute == Some(840)));
        assert!(
            s.tasks.iter().any(|r| r.task_id.as_deref() == Some("done")
                && r.day == "2032-03-01"
                && r.completed)
        );
        assert!(
            s.tasks
                .iter()
                .any(|r| r.kp_id.as_deref() == Some("k") && r.day == "2032-03-02")
        );
        assert!(
            s.tasks
                .iter()
                .any(|r| r.task_id.as_deref() == Some("future")
                    && r.day == "2032-03-04"
                    && !r.manual)
        );
    }
    Ok(())
}

#[test]
fn budget_edit_respects_current_lesson_and_requires_reselection_after_revision() -> AppResult<()> {
    let mut db = shared()?;
    let req = classroom(&db)?;
    let initial = change_mode(&mut db, req, at(1))?;
    let mut draft = initial.draft.clone();
    draft.days[0].allocations[0].locked_minutes = Some(170);
    draft.days[1].allocations[0].locked_minutes = Some(20);
    let preview = plan_store::preview(&db, &draft, at(1))?;
    assert_eq!(preview.modes, initial.modes);
    assert!(preview.conflicts.is_empty());
    assert_eq!(stage(&preview, "next").as_deref(), Some("preview"));
    assert_eq!(stage(&preview, "later"), None);
    let changed = plan_store::apply(
        &mut db,
        &ReviewPlanApplyReq {
            draft,
            digest: preview.digest,
        },
        at(1),
    )?;
    assert_eq!(changed.modes, initial.modes);
    assert_eq!(stage(&changed, "next").as_deref(), Some("preview"));
    db.execute("UPDATE rs_source SET is_current=0", [])?;
    let draft = current(&db)?.draft;
    let before = db.total_changes();
    let stale = plan_store::preview(&db, &draft, at(1))?;
    assert_eq!(stale.conflicts[0].reason, "staleCursor");
    let rejected = plan_store::apply(
        &mut db,
        &ReviewPlanApplyReq {
            draft,
            digest: stale.digest,
        },
        at(1),
    )?;
    assert_eq!(rejected.conflicts[0].reason, "staleCursor");
    assert_eq!(before, db.total_changes());
    Ok(())
}

#[test]
fn resume_replaces_yesterdays_auto_suggestions_with_new_evidence() -> AppResult<()> {
    let mut db = shared()?;
    db.execute("INSERT INTO rs_day_budget SELECT '2032-03-02', total_minutes,allocations_json,version,updated_at FROM rs_day_budget WHERE day='2032-03-01'",[])?;
    shield(&db)?;
    let mut req = classroom(&db)?;
    let initial = change_mode(&mut db, req.clone(), at(1))?;
    for kp in ["k", "l"] {
        assert!(initial.tasks.iter().any(|r| r.kp_id.as_deref() == Some(kp)
            && r.day == "2032-03-01"
            && r.stage == "learn"));
    }
    pause(&mut db)?;
    answered(&db)?;
    req.version = plan_store::state(
        &db,
        &ReviewPlanStateReq {
            course_ids: vec!["c".into()],
            plan_ids: vec![],
        },
        at(2),
    )?
    .version;
    let resumed = change_mode(&mut db, req, at(2))?;
    assert!(resumed.conflicts.is_empty(), "{:?}", resumed.conflicts);
    assert_eq!(stage(&resumed, "k"), None);
    assert_eq!(stage(&resumed, "l").as_deref(), Some("practice"));
    assert!(
        home_today_tasks(&db, Some("2032-03-02"))?
            .iter()
            .all(|r| !matches!(r.kp_id.as_deref(), Some("k" | "l")) || r.stage != "learn")
    );
    assert!(
        resumed
            .tasks
            .iter()
            .any(|r| r.task_id.as_deref() == Some("pin") && r.day == "2032-03-01")
    );
    Ok(())
}

#[test]
fn mode_request_projects_days_to_the_effective_owner() -> AppResult<()> {
    let mut db = fixture()?;
    add_plan(&db)?;
    db.execute("INSERT INTO study_plan(id,course_id,title,created_at,updated_at) VALUES('daily','c','daily',1,1)",[])?;
    pause(&mut db)?;
    let first = set_budget(&mut db, Some(60))?;
    let mut draft = first.draft;
    draft.days[0].day = "2032-03-02".into();
    draft.courses[0].plan_id = "daily".into();
    let preview = plan_store::preview(&db, &draft, at(1))?;
    let saved = plan_store::apply(
        &mut db,
        &ReviewPlanApplyReq {
            draft,
            digest: preview.digest,
        },
        at(1),
    )?;
    assert_eq!(saved.draft.days.len(), 2);
    let state = current(&db)?;
    assert_eq!(state.draft.days, &saved.draft.days[1..]);
    assert_eq!(state.day_allocations, &saved.day_allocations[1..]);
    let mut req = ReviewCourseModeReq {
        version: state.version,
        course_id: "c".into(),
        plan_id: Some("daily".into()),
        mode: "goal".into(),
        goal: Some(state.draft.courses[0].clone()),
        days: saved.draft.days,
        ..Default::default()
    };
    let before = db.total_changes();
    assert_eq!(
        change_mode(&mut db, req.clone(), at(1)).unwrap_err().code,
        "review_scope_invalid"
    );
    assert_eq!(db.total_changes(), before);
    req.days = state.draft.days;
    let result = change_mode(&mut db, req, at(1))?;
    assert!(result.conflicts.is_empty());
    assert_eq!(result.draft.days.len(), 1);
    assert!(!result.tasks.is_empty());
    assert!(result.tasks.iter().all(|t| t.day == "2032-03-02"));
    Ok(())
}

#[test]
fn skipping_a_committed_day_cannot_bypass_the_exam_deadline() -> AppResult<()> {
    let mut db = shared()?;
    db.execute(
        "UPDATE plan_daily_task SET scheduled_date='2032-03-04' WHERE id='pin'",
        [],
    )?;
    db.execute("UPDATE rs_day_budget SET total_minutes=60,allocations_json=json_set(allocations_json,'$.c.minutes',60) WHERE day='2032-03-04'",[])?;
    let mut g = goal();
    g.exam_day = "2032-03-01".into();
    let mut req = ReviewCourseModeReq {
        mode: "goal".into(),
        goal: Some(g),
        cursor: None,
        days: current(&db)?.draft.days,
        ..classroom(&db)?
    };
    assert_eq!(req.days.len(), 2);
    let complete = req.days.clone();
    req.days.pop();
    let before = db.total_changes();
    assert_eq!(
        change_mode(&mut db, req.clone(), at(1)).unwrap_err().code,
        "review_scope_invalid"
    );
    for days in [vec![], complete] {
        req.days = days;
        let state = change_mode(&mut db, req.clone(), at(1))?;
        assert!(
            state.conflicts.iter().any(|c| c.reason == "manual"
                && c.day == "2032-03-04"
                && c.shortfall_minutes == 20)
        );
        assert_eq!(state.modes[0].mode, "free");
    }
    assert_eq!(before, db.total_changes());
    Ok(())
}

#[test]
fn resume_respects_remaining_minutes_before_todays_exam() -> AppResult<()> {
    let mut db = fixture()?;
    add_plan(&db)?;
    pause(&mut db)?;
    let initial = set_budget(&mut db, Some(60))?;
    let mut g = goal();
    g.exam_day = "2032-03-01".into();
    g.exam_minute = Some(545);
    let mut req = ReviewCourseModeReq {
        mode: "goal".into(),
        course_id: "c".into(),
        plan_id: Some("p".into()),
        goal: Some(g),
        version: initial.version.clone(),
        ..Default::default()
    };
    let before = db.total_changes();
    let state = change_mode(&mut db, req.clone(), at(1))?;
    assert_eq!(state.modes[0].mode, "free");
    assert_eq!(state.conflicts[0].reason, "locked");
    assert_eq!(state.conflicts[0].shortfall_minutes, 15);
    assert_eq!(db.total_changes(), before);
    req.goal.as_mut().unwrap().exam_minute = Some(560);
    let state = change_mode(&mut db, req, at(1))?;
    assert!(state.conflicts.is_empty());
    assert_eq!(state.tasks.len(), 1);
    assert_eq!(state.tasks[0].minutes, 20);
    Ok(())
}
#[test]
fn a_short_existing_retest_uses_its_actual_minutes_when_no_budget_exists() -> AppResult<()> {
    let mut db = shared()?;
    db.execute_batch(
        "DELETE FROM rs_day_budget;UPDATE rs_task_slot SET minutes=5 WHERE task_id='future';",
    )?;
    let req = classroom(&db)?;
    let before = db.total_changes();
    let state = change_mode(&mut db, req, at(1))?;
    assert_eq!(state.conflicts[0].reason, "locked");
    assert_eq!(state.conflicts[0].shortfall_minutes, 5);
    assert_eq!(db.total_changes(), before);
    Ok(())
}

#[test]
fn late_resume_carries_new_work_to_tomorrow_without_moving_existing_slots() -> AppResult<()> {
    let mut db = shared()?;
    db.execute("INSERT INTO rs_day_budget SELECT '2032-03-02', total_minutes,allocations_json,version,updated_at FROM rs_day_budget WHERE day='2032-03-01'",[])?;
    shield(&db)?;
    let req = classroom(&db)?;
    let late = Local
        .with_ymd_and_hms(2032, 3, 1, 23, 59, 0)
        .unwrap()
        .timestamp_millis();
    let state = change_mode(&mut db, req, late)?;
    assert!(state.conflicts.is_empty(), "{:?}", state.conflicts);
    assert!(
        state
            .tasks
            .iter()
            .any(|r| r.day == "2032-03-02" && r.kp_id.as_deref() == Some("k"))
    );
    assert!(
        state
            .tasks
            .iter()
            .filter(|r| r.day == "2032-03-01")
            .all(|r| r.completed || r.manual)
    );
    Ok(())
}

fn shared() -> AppResult<Connection> {
    let db = fixture()?;
    add_plan(&db)?;
    db.execute_batch("INSERT INTO rs_source VALUES ('m','rev',NULL,'sha','v',5,1,1);
      INSERT INTO rs_page(material_id,revision,page,reader_page,state,local_text,page_digest,chunk_ids_json,warnings_json)
       SELECT 'm','rev',column1,column2,column3,'','digest','[]','[]'
       FROM (VALUES (1,1,'ready'),(2,NULL,'hidden'),(3,2,'partial'),(4,3,'ready'),(5,4,'ready'));
      INSERT INTO rs_chapter VALUES('m','rev','first','local','K',1,2,0), ('m','rev','current','local','L',3,3,1),
        ('m','rev','next','local','N',4,4,2),('m','rev','later','local','Z',5,5,3);
      INSERT INTO section VALUES ('sn','m',NULL,2,1,'N',3,3),('sz','m',NULL,3,1,'Z',4,4);
      INSERT INTO knowledge_point(id,course_id,material_id,section_id,title,created_at,updated_at)
        VALUES('next','c','m','sn','N',1,1),('later','c','m','sz','Z',1,1),
          ('pin','c','m','sz','Pin',1,1),('done','c','m','sz','Done',1,1),('future','c','m','sz','Future',1,1);
      INSERT INTO rs_course_policy(course_id,mode,owner_plan_id,goal,exam_day,version,updated_at)
        VALUES('c','free','p','pass','2032-03-05','v',1),('d','goal','p','pass','2032-03-05','x',1);
      INSERT INTO plan_daily_task VALUES
        ('pin','p','c','pin','learn','Pin','2032-03-01',0,0,1,1,NULL),
        ('done','p','c','done','learn','Done','2032-03-01',1,1,1,1,NULL),
        ('english','p','d','j','learn','English','2032-03-01',2,0,1,1,NULL),
        ('future','p','c','future','review','Future','2032-03-04',3,0,1,1,NULL);
      INSERT INTO question(id,course_id,material_id,kind,stem,answer_key,created_at,updated_at) VALUES
        ('a','c','m','tf','K','true',1,1),('b','c','m','tf','L','true',1,1),('f','c','m','tf','F','true',1,1);
      INSERT INTO question_kp(question_id,kp_id) VALUES('a','k'),('b','l'),('f','future');
      INSERT INTO review_card(id,course_id,front,back,due_at,created_at,updated_at)
         VALUES('card','c','D','A',2,1,1);")?;
    db.execute("INSERT INTO rs_retest(id,batch_id,course_id,kp_id,question_id,due_at,status,quote_id,updated_at)
      VALUES('r','batch','c','future','f',?,'reserved','q',1)",[at(4)])?;
    for (id, key, start, completed) in [
        (
            "pin",
            occurrence_key("c", "learn", "pin", "0"),
            Some(840),
            None,
        ),
        (
            "done",
            occurrence_key("c", "learn", "done", "0"),
            None,
            Some("2032-03-01"),
        ),
        (
            "english",
            occurrence_key("d", "learn", "j", "0"),
            Some(1080),
            None,
        ),
        (
            "future",
            occurrence_key("c", "retest", "batch", &at(4).to_string()),
            None,
            None,
        ),
    ] {
        db.execute("INSERT INTO rs_task_slot(task_id,occurrence_key,minutes,manual,start_minute,completed_day,version,material_id)
          VALUES(?1,?2,20,?3,?4,?5,'v',CASE ?1 WHEN 'english' THEN 'n' ELSE 'm' END)",
            params![id,key,start.is_some(),start,completed])?;
    }
    for (day, c, d) in [("2032-03-01", 180, 20), ("2032-03-04", 20, 0)] {
        let map = serde_json::json!({"c":{"minutes":c,"lockedMinutes":null,"requestedMinutes":null,"planIds":["p"]},
            "d":{"minutes":d,"lockedMinutes":d,"requestedMinutes":null,"planIds":["p"]}});
        db.execute(
            "INSERT INTO rs_day_budget VALUES(?,?,?,'v',1)",
            params![day, c + d, map.to_string()],
        )?;
    }
    Ok(db)
}
fn classroom(db: &Connection) -> AppResult<ReviewCourseModeReq> {
    Ok(ReviewCourseModeReq {
        mode: "classroom".into(),
        version: current(db)?.version,
        course_id: "c".into(),
        plan_id: Some("p".into()),
        cursor: Some(Cursor {
            material_id: "m".into(),
            revision: "rev".into(),
            chapter_id: Some("current".into()),
            page: None,
        }),
        ..Default::default()
    })
}

fn shield(db: &Connection) -> AppResult<()> {
    db.execute_batch("CREATE TEMP TRIGGER no_task BEFORE UPDATE ON plan_daily_task
        WHEN OLD.id IN ('english','pin','done','future') BEGIN SELECT RAISE(ABORT,'touched protected task'); END;
      CREATE TEMP TRIGGER no_slot BEFORE UPDATE ON rs_task_slot
        WHEN OLD.task_id IN ('english','pin','done','future') BEGIN SELECT RAISE(ABORT,'touched protected slot'); END;
      CREATE TEMP TRIGGER no_budget BEFORE UPDATE ON rs_day_budget BEGIN SELECT RAISE(ABORT,'changed budget'); END;
      CREATE TEMP TRIGGER no_policy BEFORE UPDATE ON rs_course_policy WHEN OLD.course_id='d'
        BEGIN SELECT RAISE(ABORT,'changed English'); END;")?;
    Ok(())
}
fn answered(db: &Connection) -> AppResult<()> {
    db.execute_batch("INSERT INTO rs_card_session VALUES('k','a',NULL,NULL,'k','{}',3,0,'graded',3,3),
        ('l','b',NULL,NULL,'l','{}',3,1,'graded',3,3);
        INSERT INTO rs_card_event(event_id,session_id,kind,payload_json,created_at) VALUES
        ('a1','k','submit','{}',3),('a2','k','grade','{}',3),
        ('b0','l','hint','{}',3),('b1','l','submit','{}',3),('b2','l','grade','{}',3);
        INSERT INTO attempt(id,question_id,answer_json,is_correct,score,grading_mode,created_at,updated_at)
        VALUES('k','a','{}',1,1,'objective',3,3),('l','b','{}',1,1,'objective',3,3);")?;
    Ok(())
}
fn stage(s: &PlanState, kp: &str) -> Option<String> {
    s.tasks
        .iter()
        .find(|t| t.kp_id.as_deref() == Some(kp))
        .map(|t| t.stage.clone())
}

#[test]
fn classroom_resume_recomputes_evidence_and_protects_other_work() -> AppResult<()> {
    let mut db = shared()?;
    shield(&db)?;
    let req = classroom(&db)?;
    let initial = change_mode(&mut db, req.clone(), at(1))?;
    assert!(initial.conflicts.is_empty(), "{:?}", initial.conflicts);
    assert_eq!(initial.modes[0].cursor, req.cursor);
    assert_eq!(initial.modes[0].mode, "classroom");
    assert_eq!(stage(&initial, "k").as_deref(), Some("learn"));
    assert_eq!(stage(&initial, "l").as_deref(), Some("learn"));
    assert_eq!(stage(&initial, "next").as_deref(), Some("preview"));
    assert_eq!(stage(&initial, "later"), None);
    assert!(
        initial
            .tasks
            .iter()
            .any(|r| r.stage == "preview" && r.minutes == 10)
    );
    assert!(
        initial
            .tasks
            .iter()
            .any(|r| r.occurrence_key == occurrence_key("c", "card", "card", "2"))
    );
    let paused = pause(&mut db)?;
    assert_eq!(paused.modes[0].cursor, req.cursor);
    assert_eq!(paused.tasks, initial.tasks);
    let mut page = classroom(&db)?;
    page.cursor.as_mut().unwrap().chapter_id = None;
    page.cursor.as_mut().unwrap().page = Some(3);
    answered(&db)?;
    let changes = db.total_changes();
    assert_eq!(
        change_mode(&mut db, page.clone(), at(1)).unwrap_err().code,
        "review_request_conflict"
    );
    assert_eq!(changes, db.total_changes());
    page.version = current(&db)?.version;
    let resumed = change_mode(&mut db, page, at(1))?;
    assert!(resumed.conflicts.is_empty());
    assert_eq!(resumed.modes[0].cursor.as_ref().unwrap().page, Some(3));
    assert_eq!(stage(&resumed, "k"), None);
    assert_eq!(stage(&resumed, "l").as_deref(), Some("practice"));
    assert_eq!(stage(&resumed, "next").as_deref(), Some("preview"));
    assert_eq!(stage(&resumed, "later"), None);
    assert!(
        resumed
            .tasks
            .iter()
            .any(|t| t.task_id.as_deref() == Some("future") && t.day == "2032-03-04")
    );
    let mut goal = goal();
    goal.goal = "highScore".into();
    let back = change_mode(
        &mut db,
        ReviewCourseModeReq {
            mode: "goal".into(),
            goal: Some(goal.clone()),
            cursor: None,
            version: resumed.version,
            days: resumed.draft.days,
            ..req
        },
        at(1),
    )?;
    assert!(back.conflicts.is_empty());
    assert_eq!(back.modes[0].mode, "goal");
    assert_eq!(back.draft.courses, [goal]);
    assert_eq!(stage(&back, "later").as_deref(), Some("learn"));
    assert_eq!(current(&db)?, back);
    Ok(())
}

#[test]
fn stale_revision_and_invalid_pages_leave_preferences_and_tasks_untouched() -> AppResult<()> {
    let mut db = shared()?;
    db.execute("UPDATE rs_page SET state='unreadable' WHERE page=4", [])?;
    let base = classroom(&db)?;
    let saved = db.total_changes();
    for (revision, chapter, page) in [
        ("obsolete", Some("current"), None),
        ("rev", Some("missing"), None),
        ("rev", Some("next"), None),
        ("rev", None, Some(2)),
        ("rev", None, Some(4)),
        ("rev", None, Some(6)),
    ] {
        let req = ReviewCourseModeReq {
            cursor: Some(Cursor {
                material_id: "m".into(),
                revision: revision.into(),
                chapter_id: chapter.map(str::to_owned),
                page,
            }),
            ..base.clone()
        };
        let result = change_mode(&mut db, req, at(1))?;
        assert_eq!(result.conflicts[0].reason, "staleCursor");
        assert_eq!(result.version, base.version);
        assert_eq!(result.modes[0].mode, "free");
    }
    let mut foreign = base;
    foreign.cursor.as_mut().unwrap().material_id = "n".into();
    assert_eq!(
        change_mode(&mut db, foreign, at(1)).unwrap_err().code,
        "review_scope_invalid"
    );
    assert_eq!(saved, db.total_changes());
    Ok(())
}

#[test]
fn time_cannot_be_stolen_or_double_booked_by_switching_modes() -> AppResult<()> {
    let mut db = shared()?;
    let mut req = classroom(&db)?;
    req.days = current(&db)?.draft.days;
    let saved = db.total_changes();
    for n in 0..3 {
        let mut bad = req.clone();
        let d = &mut bad.days[0];
        match n {
            0 => d.total_minutes += 1,
            1 => d.allocations[0].course_id = "d".into(),
            _ => d.allocations[0].locked_minutes = Some(190),
        }
        assert_eq!(
            change_mode(&mut db, bad, at(1)).unwrap_err().code,
            "review_scope_invalid"
        );
    }
    assert_eq!(saved, db.total_changes());
    db.execute(
        "UPDATE rs_task_slot SET start_minute=1080 WHERE task_id='pin'",
        [],
    )?;
    let req = classroom(&db)?;
    let saved = db.total_changes();
    let overlap = change_mode(&mut db, req.clone(), at(1))?;
    assert!(
        overlap
            .conflicts
            .iter()
            .any(|c| c.reason == "overlap" && c.shortfall_minutes == 20)
    );
    assert_eq!(overlap.version, req.version);
    assert_eq!(saved, db.total_changes());
    db.execute("DELETE FROM rs_day_budget", [])?;
    let req = classroom(&db)?;
    let saved = db.total_changes();
    let empty = change_mode(&mut db, req, at(1))?;
    assert_eq!(empty.conflicts[0].reason, "locked");
    assert_eq!(empty.modes[0].mode, "free");
    assert_eq!(saved, db.total_changes());
    Ok(())
}

fn at(day: u32) -> i64 {
    Local
        .with_ymd_and_hms(2032, 3, day, 9, 0, 0)
        .unwrap()
        .timestamp_millis()
}
fn current(db: &Connection) -> AppResult<PlanState> {
    plan_store::state(
        db,
        &ReviewPlanStateReq {
            course_ids: vec!["c".into()],
            plan_ids: vec![],
        },
        at(1),
    )
}
fn pause(db: &mut Connection) -> AppResult<PlanState> {
    let version = current(db)?.version;
    change_mode(
        db,
        ReviewCourseModeReq {
            course_id: "c".into(),
            version,
            mode: "free".into(),
            ..Default::default()
        },
        at(1),
    )
}
fn goal() -> CourseGoal {
    CourseGoal {
        course_id: "c".into(),
        plan_id: "p".into(),
        goal: "pass".into(),
        exam_day: "2032-03-05".into(),
        ..Default::default()
    }
}
fn add_plan(db: &Connection) -> AppResult<()> {
    db.execute_batch(
        "INSERT INTO study_plan(id,course_id,title,created_at,updated_at) VALUES('p','c','P',1,1);
      INSERT INTO plan_material VALUES('p','m',0),('p','n',1);",
    )?;
    Ok(())
}
fn set_budget(db: &mut Connection, minutes: Option<i64>) -> AppResult<PlanState> {
    let draft = PlanDraft {
        version: current(db)?.version,
        courses: vec![goal()],
        days: vec![DayInput {
            day: "2032-03-01".into(),
            total_minutes: 60,
            allocations: vec![Allocation {
                course_id: "c".into(),
                locked_minutes: minutes,
                requested_minutes: None,
            }],
        }],
        ..Default::default()
    };
    let state = plan_store::preview(db, &draft, at(1))?;
    assert!(state.conflicts.is_empty());
    assert_eq!(state.modes[0].mode, "free");
    assert_eq!(state.tasks, current(db)?.tasks);
    plan_store::apply(
        db,
        &ReviewPlanApplyReq {
            digest: state.digest,
            draft,
        },
        at(1),
    )
}

#[test]
fn free_without_plan_stays_paused_through_budget_registration_and_owner_deletion() -> AppResult<()>
{
    let mut db = fixture()?;
    let original = current(&db)?;
    let paused = pause(&mut db)?;
    assert_ne!(paused.version, original.version);
    assert_eq!(paused.modes[0].mode, "free");
    assert!(paused.tasks.is_empty());
    let saved = db.total_changes();
    for req in [
        ReviewCourseModeReq {
            course_id: "c".into(),
            mode: "free".into(),
            version: original.version,
            ..Default::default()
        },
        ReviewCourseModeReq {
            course_id: "c".into(),
            mode: "free".into(),
            version: paused.version.clone(),
            goal: Some(goal()),
            ..Default::default()
        },
        ReviewCourseModeReq {
            course_id: "absent".into(),
            mode: "free".into(),
            version: paused.version,
            ..Default::default()
        },
    ] {
        assert!(change_mode(&mut db, req, at(1)).is_err());
    }
    assert_eq!(saved, db.total_changes());
    add_plan(&db)?;
    let initial = set_budget(&mut db, None)?;
    assert!(initial.tasks.is_empty());
    assert_eq!(initial.draft.courses, [goal()]);
    assert_eq!(initial.day_allocations[0].allocations[0].minutes, 40);
    let revised = set_budget(&mut db, Some(60))?;
    assert_eq!(revised.modes[0].mode, "free");
    assert!(revised.tasks.is_empty());
    assert_eq!(revised.day_allocations[0].allocations[0].minutes, 60);
    assert!(crate::learning::plan_generate_schedule(&mut db, "p").is_err());
    db.execute("UPDATE study_plan SET deleted_at=2", [])?;
    let orphan = current(&db)?;
    assert_eq!(orphan.modes[0].mode, "free");
    assert!(orphan.draft.courses.is_empty() && orphan.draft.days.is_empty());
    Ok(())
}

#[test]
fn paused_policy_is_not_an_instruction_to_replace_existing_tasks() -> AppResult<()> {
    let mut db = fixture()?;
    add_plan(&db)?;
    db.execute_batch("INSERT INTO rs_course_policy(course_id,mode,owner_plan_id,goal,exam_day,version,updated_at)
        VALUES('c','free','p','pass','2032-03-05','v',1);
        INSERT INTO plan_daily_task VALUES ('a','p','c','k','learn','Keep','2032-03-01',0,0,1,1,NULL);
        INSERT INTO rs_task_slot(task_id,occurrence_key,minutes,manual,version,material_id)
        VALUES('a','[\"v1\",\"c\",\"learn\",\"k\",\"0\"]',20,0,'v','m');")?;
    let before = current(&db)?;
    let saved = set_budget(&mut db, Some(60))?;
    assert_eq!(saved.tasks, before.tasks);
    assert_eq!(saved.modes, before.modes);
    assert_eq!(
        db.query_row(
            "SELECT version FROM rs_task_slot WHERE task_id='a'",
            [],
            |r| r.get::<_, String>(0)
        )?,
        "v"
    );
    Ok(())
}

fn restricted() -> AppResult<Connection> {
    let db = shared()?;
    db.execute_batch(
        "DELETE FROM review_card;
        DELETE FROM plan_daily_task WHERE id IN ('pin','future');
        DELETE FROM rs_retest;
        DELETE FROM rs_day_budget;
        UPDATE knowledge_point SET deleted_at=2 WHERE id NOT IN ('next','done','j');",
    )?;
    Ok(db)
}

#[test]
fn no_usable_time_reports_real_shortfall_without_resuming() -> AppResult<()> {
    let mut db = restricted()?;
    for (minutes, shortfall) in [(0, 10), (20, 10), (24, 6)] {
        if minutes > 0 {
            let map = serde_json::json!({"c":{"minutes":minutes,"lockedMinutes":minutes,"requestedMinutes":null,"planIds":["p"]}});
            db.execute(
                "INSERT OR REPLACE INTO rs_day_budget VALUES('2032-03-01',60,?,'v',1)",
                [map.to_string()],
            )?;
        }
        let req = classroom(&db)?;
        let changes = db.total_changes();
        let state = change_mode(&mut db, req, at(1))?;
        assert_eq!(state.conflicts[0].reason, "locked");
        assert_eq!(state.conflicts[0].shortfall_minutes, shortfall);
        assert_eq!(state.modes[0].mode, "free");
        assert_eq!(db.total_changes(), changes);
    }
    db.execute_batch(
        "DELETE FROM rs_day_budget;UPDATE knowledge_point SET deleted_at=2 WHERE id='next'",
    )?;
    let req = classroom(&db)?;
    let saved = db.total_changes();
    let state = change_mode(&mut db, req, at(1))?;
    assert_eq!(state.conflicts[0].shortfall_minutes, 0);
    assert_eq!(saved, db.total_changes());
    Ok(())
}
#[test]
fn earlier_exam_time_and_shortened_date_cannot_displace_protected_tasks() -> AppResult<()> {
    let mut db = shared()?;
    let req = ReviewCourseModeReq {
        mode: "goal".into(),
        cursor: None,
        ..classroom(&db)?
    };
    let mut g = goal();
    g.exam_day = "2032-03-01".into();
    g.exam_minute = Some(540);
    let changes = db.total_changes();
    let bad = ReviewCourseModeReq {
        goal: Some(g.clone()),
        ..req.clone()
    };
    assert_eq!(
        change_mode(&mut db, bad, at(1)).unwrap_err().code,
        "review_scope_invalid"
    );
    g.exam_minute = Some(850);
    let shorter = change_mode(
        &mut db,
        ReviewCourseModeReq {
            goal: Some(g),
            ..req
        },
        at(1),
    )?;
    assert_eq!(shorter.modes[0].mode, "free");
    assert!(
        shorter
            .conflicts
            .iter()
            .any(|c| c.reason == "manual" && c.shortfall_minutes == 10)
    );
    assert_eq!(db.total_changes(), changes);
    Ok(())
}
