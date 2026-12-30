use super::*;
use crate::learning::{guide::tests::fixture, scheduler::*};
use crate::review_contract::occurrence_key;
use chrono::{Local, TimeZone};
use rusqlite::params;

fn at(day: u32) -> i64 {
    Local
        .with_ymd_and_hms(2032, 3, day, 9, 0, 0)
        .unwrap()
        .timestamp_millis()
}
fn scope() -> ReviewPlanStateReq {
    ReviewPlanStateReq {
        plan_ids: vec!["p".into()],
        course_ids: vec![],
    }
}
fn database() -> AppResult<Connection> {
    let db = fixture()?;
    db.execute_batch("INSERT INTO study_plan(id,course_id,title,goal,created_at,updated_at) VALUES ('p','c','P','Original',1,1),('daily','c','D',NULL,1,1);
      INSERT INTO plan_material VALUES('p','m',0),('daily','m',0);
      DELETE FROM knowledge_point WHERE id='l';")?;
    Ok(db)
}
fn draft(db: &Connection) -> AppResult<PlanDraft> {
    let s = state(db, &scope(), at(1))?;
    Ok(PlanDraft {
        version: s.version,
        courses: vec![CourseGoal {
            course_id: "c".into(),
            plan_id: "p".into(),
            goal: "pass".into(),
            exam_day: "2032-03-05".into(),
            ..Default::default()
        }],
        days: vec![DayInput {
            day: "2032-03-01".into(),
            total_minutes: 60,
            allocations: vec![Allocation {
                course_id: "c".into(),
                ..Default::default()
            }],
        }],
        ..Default::default()
    })
}
fn publish(db: &mut Connection, draft: PlanDraft) -> AppResult<PlanState> {
    let digest = preview(db, &draft, at(1))?.digest;
    apply(db, &ReviewPlanApplyReq { draft, digest }, at(1))
}
fn seed_shared(db: &Connection) -> AppResult<String> {
    db.execute_batch("INSERT INTO question(id,course_id,material_id,kind,stem,answer_key,created_at,updated_at)
       VALUES('one','c','m','tf','A','true',1,1),('two','c','m','tf','B','true',1,1),('three','c','m','tf','C','true',1,1);
       INSERT INTO question_kp(question_id,kp_id) VALUES('one','k'),('two','k'),('three','k');")?;
    db.execute("INSERT INTO rs_retest(id,batch_id,course_id,kp_id,question_id,due_at,status,quote_id,updated_at)
     VALUES('r1','batch','c','k','one',?1,'done','q',1),('r2','batch','c','k','two',?2,'started','q',1),
     ('r3','future','c','k','three',?3,'reserved','q2',1)",params![at(1),at(1)-100,at(4)])?;
    let k = occurrence_key("c", "retest", "batch", &at(1).to_string());
    for (key, id, day) in [
        (&k, "now", "2032-03-01"),
        (
            &occurrence_key("c", "retest", "future", &at(4).to_string()),
            "next",
            "2032-03-04",
        ),
    ] {
        db.execute("INSERT INTO plan_daily_task VALUES(?1,'daily','c','k','review','Shared',?2,0,0,1,1,NULL)",params![id,day])?;
        db.execute("INSERT INTO rs_task_slot(task_id,occurrence_key,minutes,manual,version,material_id) VALUES(?,?,20,0,'v','m')",params![id,key])?;
        db.execute(
            "INSERT INTO rs_task_link VALUES(?,?,'daily','daily')",
            params![key, id],
        )?;
    }
    Ok(k)
}

#[test]
fn publication_rechecks_the_remaining_window_without_expiring_every_minute() -> AppResult<()> {
    let mut db = database()?;
    let d = draft(&db)?;
    let mut d = publish(&mut db, d)?.draft;
    d.courses[0].exam_day = "2032-03-01".into();
    d.courses[0].exam_minute = Some(561);
    let before = db.total_changes();
    let first = preview(&db, &d, at(1))?;
    assert_eq!(first.tasks.len(), 1);
    assert_eq!(first.tasks[0].minutes, 20);
    let last_start = at(1) + 60_000;
    assert_eq!(preview(&db, &d, last_start)?.digest, first.digest);

    // A fraction of a minute later the twenty-minute activity no longer fits.
    let late = preview(&db, &d, last_start + 1)?;
    assert!(late.tasks.is_empty());
    assert_eq!(late.omitted[0].reason, "deadline");
    let req = ReviewPlanApplyReq {
        draft: d,
        digest: first.digest,
    };
    assert_eq!(
        apply(&mut db, &req, at(1) + 120_000).unwrap_err().code,
        "review_request_conflict"
    );
    assert_eq!(db.total_changes(), before);
    let saved = apply(&mut db, &req, last_start)?;
    assert_eq!(saved.tasks.len(), 1);
    assert_eq!(saved.tasks[0].minutes, 20);
    Ok(())
}

#[test]
fn publication_rejects_an_exam_already_underway() -> AppResult<()> {
    let mut db = database()?;
    let d = draft(&db)?;
    let mut d = publish(&mut db, d)?.draft;
    d.courses[0].exam_day = "2032-03-01".into();
    d.courses[0].exam_minute = Some(545);
    let before = db.total_changes();
    let earlier = preview(&db, &d, at(1))?;
    let req = ReviewPlanApplyReq {
        draft: d,
        digest: earlier.digest,
    };
    for minute in [5, 6] {
        let now = at(1) + minute * 60_000;
        assert_eq!(
            preview(&db, &req.draft, now).unwrap_err().code,
            "review_scope_invalid"
        );
        assert_eq!(
            apply(&mut db, &req, now).unwrap_err().code,
            "review_scope_invalid"
        );
    }
    assert!(earlier.tasks.is_empty());
    assert_eq!(earlier.omitted[0].reason, "deadline");
    assert_eq!(db.total_changes(), before);
    Ok(())
}

#[test]
fn late_publication_can_join_a_shared_task_without_moving_the_next_round() -> AppResult<()> {
    let mut db = database()?;
    let key = seed_shared(&db)?;
    let late = at(1) + (14 * 60 + 59) * 60_000;
    let d = draft(&db)?;
    let previewed = preview(&db, &d, late)?;
    assert!(previewed.conflicts.is_empty());
    assert_eq!(previewed.tasks.len(), 1);
    assert_eq!(previewed.tasks[0].occurrence_key, key);
    assert_eq!(previewed.tasks[0].plan_ids, ["daily", "p"]);
    assert_eq!(
        previewed.day_allocations[0].allocations[0].scheduled_minutes,
        20
    );
    apply(
        &mut db,
        &ReviewPlanApplyReq {
            draft: d,
            digest: previewed.digest,
        },
        late,
    )?;
    assert_eq!(home_today_tasks(&db, Some("2032-03-01"))?.len(), 1);

    // The next round already has a date in the daily plan. Opening a new
    // budget on its release day must not pull it forward.
    db.execute(
        "UPDATE plan_daily_task SET scheduled_date='2032-03-05' WHERE id='next'",
        [],
    )?;
    let mut d = draft(&db)?;
    d.courses[0].plan_id = "daily".into();
    for day in ["2032-03-04", "2032-03-05"] {
        d.days.push(DayInput {
            day: day.into(),
            ..d.days[0].clone()
        });
    }
    let planned = preview(&db, &d, late)?;
    assert!(planned.conflicts.is_empty());
    let next = planned
        .tasks
        .iter()
        .find(|r| r.task_id.as_deref() == Some("next"))
        .unwrap();
    assert_eq!(next.day, "2032-03-05");
    assert!(!next.manual);
    apply(
        &mut db,
        &ReviewPlanApplyReq {
            draft: d,
            digest: planned.digest,
        },
        late,
    )?;
    assert_eq!(
        db.query_row(
            "SELECT scheduled_date FROM plan_daily_task WHERE id='next' AND deleted_at IS NULL",
            [],
            |r| r.get::<_, String>(0)
        )?,
        "2032-03-05"
    );
    Ok(())
}

#[test]
fn preview_is_read_only_and_atomic_publication_rechecks_stale_digests() -> AppResult<()> {
    let mut db = database()?;
    let d = draft(&db)?;
    let changes = db.total_changes();
    let s = preview(&db, &d, at(1))?;
    assert_eq!(db.total_changes(), changes);
    assert_eq!(s.tasks.len(), 1);
    assert_eq!(s, preview(&db, &d, at(1))?);
    db.execute_batch("CREATE TEMP TRIGGER fail_slot BEFORE INSERT ON rs_task_slot BEGIN SELECT RAISE(ABORT,'test'); END;")?;
    assert!(publish(&mut db, d.clone()).is_err());
    assert!(state(&db, &scope(), at(1))?.draft.courses.is_empty());
    db.execute_batch("DROP TRIGGER fail_slot")?;
    let saved = publish(&mut db, d.clone())?;
    assert_ne!(saved.version, s.version);
    assert_eq!(saved.tasks.len(), 1);
    assert_eq!(saved.draft.courses, d.courses);
    assert_eq!(saved.draft.days, d.days);
    assert_eq!(state(&db, &scope(), at(1))?.tasks, saved.tasks);
    assert_eq!(
        apply(
            &mut db,
            &ReviewPlanApplyReq {
                draft: d,
                digest: s.digest
            },
            at(1)
        )
        .unwrap_err()
        .code,
        "review_request_conflict"
    );
    assert!(plan_generate_schedule(&mut db, "p").is_err());
    assert_eq!(
        db.query_row("SELECT goal FROM study_plan WHERE id='p'", [], |r| r
            .get::<_, String>(0))?,
        "Original"
    );
    Ok(())
}

#[test]
fn two_sources_one_charge_completion_and_undo_leave_future_round_intact() -> AppResult<()> {
    let mut db = database()?;
    let key = seed_shared(&db)?;
    let d = draft(&db)?;
    let s = preview(&db, &d, at(1))?;
    let current = s.tasks.iter().find(|t| t.occurrence_key == key).unwrap();
    assert_eq!(current.plan_ids, ["daily", "p"]);
    assert_eq!(s.day_allocations[0].allocations[0].scheduled_minutes, 20);
    publish(&mut db, d)?;
    assert_eq!(home_today_tasks(&db, Some("2032-03-01"))?.len(), 1);
    let p = plan_daily_tasks_list(&db, "p")?;
    assert_eq!(p.len(), 1);
    let mut edit = draft(&db)?;
    edit.moves.push(Move {
        occurrence_key: key.clone(),
        day: "2032-03-01".into(),
        start_minute: Some(660),
        minutes: 25,
    });
    let staged = preview(&db, &edit, at(1))?;
    assert_eq!(
        staged
            .tasks
            .iter()
            .find(|t| t.occurrence_key == key)
            .unwrap()
            .start_minute,
        Some(660)
    );
    let first = plan_daily_task_update_status(&db, &p[0].id, true)?;
    assert_eq!(
        plan_daily_task_update_status(&db, &p[0].id, true)?.updated_at,
        first.updated_at
    );
    assert_eq!(
        apply(
            &mut db,
            &ReviewPlanApplyReq {
                draft: edit,
                digest: staged.digest
            },
            at(1)
        )
        .unwrap_err()
        .code,
        "review_request_conflict"
    );
    let daily = plan_daily_tasks_list(&db, "daily")?;
    assert_eq!(daily.len(), 2);
    assert!(daily[0].completed && !daily[1].completed);
    plan_daily_task_update_status(&db, "now", false)?;
    assert!(!plan_daily_tasks_list(&db, "p")?[0].completed);
    assert_eq!(
        db.query_row("SELECT count(*) FROM attempt", [], |r| r.get::<_, i64>(0))?,
        0
    );
    Ok(())
}

#[test]
fn conflicts_never_publish_and_legacy_requires_individual_confirmation() -> AppResult<()> {
    let mut db = database()?;
    let mut d = draft(&db)?;
    d.days[0].total_minutes = 45;
    d.days[0].allocations[0].locked_minutes = Some(60);
    let response = publish(&mut db, d)?;
    assert_eq!(response.conflicts[0].shortfall_minutes, 15);
    assert_eq!(
        db.query_row("SELECT count(*) FROM rs_day_budget", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    db.execute_batch("INSERT INTO plan_daily_task VALUES('old','p','c','k','learn','Old','2032-03-01',0,0,1,1,NULL),
       ('untouched','p','c','k','learn','Old','2032-03-01',1,0,1,1,NULL)")?;
    let original = state(&db, &scope(), at(1))?;
    assert_eq!(original.tasks.iter().filter(|t| t.legacy).count(), 2);
    let mut d = draft(&db)?;
    d.confirmed_legacy_task_ids = vec!["old".into()];
    publish(&mut db, d)?;
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM rs_task_slot WHERE task_id='old'",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM rs_task_slot WHERE task_id='untouched'",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        0
    );
    Ok(())
}

#[test]
fn final_real_grade_completes_both_sources_and_survives_reopening() -> AppResult<()> {
    use crate::learning::card_events::{record, tests::event};
    let mut db = database()?;
    seed_shared(&db)?;
    let d = draft(&db)?;
    publish(&mut db, d)?;
    let tx = db.transaction()?;
    let mut submit = event("two", "finished", "submit");
    submit.answer_json = Some(r#""true""#.into());
    record(&tx, &submit, at(1))?;
    tx.commit()?;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plan.db");
    db.execute("VACUUM INTO ?", [path.to_str().unwrap()])?;
    drop(db);
    let db = crate::db::open_db(&path)?;
    let home = home_today_tasks(&db, Some("2032-03-01"))?;
    assert_eq!(home.len(), 1);
    assert_eq!(home[0].source_plan_ids, ["daily", "p"]);
    assert!(home[0].completed);
    assert_eq!(home[0].completed_day.as_deref(), Some("2032-03-01"));
    let daily = plan_daily_tasks_list(&db, "daily")?;
    assert!(daily[0].completed && !daily[1].completed);
    assert!(plan_daily_tasks_list(&db, "p")?[0].completed);
    Ok(())
}

#[test]
fn move_both_sources_then_overlap_and_freeze_other_course() -> AppResult<()> {
    let mut db = database()?;
    let key = seed_shared(&db)?;
    db.execute_batch("INSERT INTO plan_material VALUES ('p','n',1);
        INSERT INTO plan_daily_task VALUES ('frozen','p','d','j','learn','Frozen','2032-03-02',2,0,1,1,NULL);
        INSERT INTO rs_task_slot(task_id,occurrence_key,minutes,manual,start_minute,version) VALUES ('frozen','frozen-key',30,1,600,'old')")?;
    db.execute(
        "INSERT INTO rs_day_budget VALUES('2032-03-02',60,?,'v',1)",
        [r#"{"d":{"minutes":35,"requestedMinutes":null,"lockedMinutes":35,"planIds":["p"]}}"#],
    )?;
    let mut d = draft(&db)?;
    let mut day = d.days[0].clone();
    day.day = "2032-03-02".into();
    d.days.push(day.clone());
    d.moves.push(Move {
        day: day.day,
        minutes: 25,
        occurrence_key: key.clone(),
        start_minute: Some(620),
    });
    let rejected = publish(&mut db, d.clone())?;
    let overlap = rejected
        .conflicts
        .iter()
        .find(|c| c.reason == "overlap")
        .unwrap();
    assert_eq!(overlap.shortfall_minutes, 10);
    assert_eq!(
        plan_daily_tasks_list(&db, "daily")?[0].scheduled_date,
        "2032-03-01"
    );
    d.moves[0].start_minute = Some(630);
    let applied = publish(&mut db, d)?;
    assert!(applied.conflicts.is_empty());
    let rows = applied
        .tasks
        .iter()
        .filter(|r| r.occurrence_key == key)
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 1);
    let moved = rows[0];
    assert_eq!(
        (&moved.day[..], moved.minutes, moved.start_minute),
        ("2032-03-02", 25, Some(630))
    );
    assert_eq!(moved.plan_ids, ["daily", "p"]);
    let frozen = &applied.day_allocations[1].allocations[1];
    assert!(frozen.frozen);
    assert_eq!(frozen.minutes, 35);
    assert_eq!(
        plan_daily_tasks_list(&db, "daily")?[0].scheduled_date,
        "2032-03-02"
    );
    let untouched: String = db.query_row(
        "SELECT version FROM rs_task_slot WHERE task_id='frozen'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(untouched, "old");
    Ok(())
}

#[test]
fn modified_plan_or_material_scope_invalidates_digest_before_any_write() -> AppResult<()> {
    for sql in [
        "UPDATE study_plan SET updated_at=4 WHERE id='p'",
        "DELETE FROM plan_material WHERE plan_id='p'",
        "UPDATE knowledge_point SET importance=5 WHERE id='k'",
    ] {
        let mut db = database()?;
        let draft = draft(&db)?;
        let digest = preview(&db, &draft, at(1))?.digest;
        db.execute(sql, [])?;
        let before = db.total_changes();
        assert_eq!(
            apply(&mut db, &ReviewPlanApplyReq { draft, digest }, at(1))
                .unwrap_err()
                .code,
            "review_request_conflict"
        );
        assert_eq!(db.total_changes(), before);
    }
    Ok(())
}

#[test]
fn review_card_visibility_respects_explicit_material_and_task_links_before_topics() -> AppResult<()>
{
    let mut db = database()?;
    db.execute_batch("INSERT INTO material(id,course_id,kind,title,file_path,sha256,parse_status,created_at,updated_at)
        VALUES('foreign','c','pdf','Foreign','foreign','fo','ready',1,1);
      INSERT INTO task(id,kind,scope_kind,scope_id,status,created_at,updated_at)
        VALUES('source','skill','material','foreign','completed',1,1),
              ('section-source','skill','section','s','completed',1,1);
      INSERT INTO flashcard(id,course_id,kp_id,material_id,source_task_id,front,back,created_at,updated_at)
        VALUES('other','c','k','foreign',NULL,'Front','Back',1,1),
              ('other-task','c','k',NULL,'source','Front','Back',1,1),
              ('selected','c','k','m',NULL,'Front','Back',1,1),
              ('standalone','c',NULL,'m',NULL,'Front','Back',1,1),
              ('section','c',NULL,NULL,'section-source','Front','Back',1,1);
      INSERT INTO review_card(id,course_id,flashcard_id,front,back,due_at,created_at,updated_at)
        SELECT id,course_id,id,front,back,1,1,1 FROM flashcard")?;
    let d = draft(&db)?;
    let result = publish(&mut db, d)?;
    let actual: BTreeSet<_> = result
        .tasks
        .iter()
        .map(|r| r.occurrence_key.clone())
        .collect();
    assert_eq!(
        actual,
        ["selected", "standalone", "section"]
            .into_iter()
            .map(|id| occurrence_key("c", "card", id, "1"))
            .collect()
    );
    let count: i64 = db.query_row(
        "SELECT count(*) FROM rs_task_slot WHERE material_id='m'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(count, 3);
    db.execute("UPDATE review_card SET due_at=2 WHERE id='selected'", [])?;
    let d = draft(&db)?;
    let next = preview(&db, &d, at(1))?;
    assert!(
        next.tasks
            .iter()
            .any(|r| r.occurrence_key == occurrence_key("c", "card", "selected", "2"))
    );
    Ok(())
}

#[test]
fn invalid_manual_cycles_and_premature_retests_are_conflicts_without_writes() -> AppResult<()> {
    let mut db = database()?;
    db.execute_batch("INSERT INTO knowledge_point(id,course_id,material_id,section_id,title,created_at,updated_at)
       VALUES('b','c','m','s','B',1,1),('v','c','m','s','V',1,1);
       INSERT INTO knowledge_point_prereq(kp_id,prereq_kp_id) VALUES('k','b'),('b','k'),('v','k')")?;
    let mut d = draft(&db)?;
    d.days[0].total_minutes = 20;
    d.days.push(DayInput {
        day: "2032-03-02".into(),
        total_minutes: 40,
        ..Default::default()
    });
    d.moves.push(Move {
        occurrence_key: occurrence_key("c", "learn", "k", "0"),
        day: d.days[0].day.clone(),
        minutes: 20,
        start_minute: None,
    });
    let before = db.total_changes();
    let plan = publish(&mut db, d)?;
    assert_eq!(plan.tasks.len(), 1);
    assert_eq!(plan.omitted.len(), 2);
    assert_eq!(plan.conflicts[0].reason, "manual");
    assert_eq!(db.total_changes(), before);
    let mut db = database()?;
    let key = seed_shared(&db)?;
    let mut early = draft(&db)?;
    early.moves.push(Move {
        occurrence_key: key,
        day: early.days[0].day.clone(),
        minutes: 20,
        start_minute: Some(539),
    });
    assert_eq!(publish(&mut db, early)?.conflicts[0].reason, "manual");
    db.execute("UPDATE rs_task_slot SET manual=1 WHERE task_id='next'", [])?;
    db.execute(
        "UPDATE plan_daily_task SET scheduled_date='2032-03-01' WHERE id='next'",
        [],
    )?;
    let d = draft(&db)?;
    let before = db.total_changes();
    let plan = publish(&mut db, d)?;
    assert_eq!(plan.conflicts[0].reason, "manual");
    assert_eq!(
        plan.conflicts[0].occurrence_keys,
        [occurrence_key("c", "retest", "future", &at(4).to_string())]
    );
    assert_eq!(db.total_changes(), before);
    Ok(())
}

#[test]
fn deleted_or_retired_courses_cannot_reserve_the_calendar_forever() -> AppResult<()> {
    for deleted in [true, false] {
        let mut db = database()?;
        db.execute_batch("INSERT INTO course(id,title,is_implicit,created_at,updated_at) VALUES('keep','Frozen',0,1,1);
          INSERT INTO study_plan(id,course_id,title,created_at,updated_at) VALUES('day-d','d','D',1,1),('day-keep','keep','K',1,1)")?;
        let mut d = draft(&db)?;
        d.days[0].total_minutes = 90;
        let allocations = r#"{"d":{"minutes":45,"lockedMinutes":45,"requestedMinutes":null,"planIds":["day-d"]},"keep":{"minutes":25,"lockedMinutes":25,"requestedMinutes":null,"planIds":["day-keep"]}}"#;
        for day in ["2032-02-01", "2032-03-01"] {
            db.execute(
                "INSERT INTO rs_day_budget VALUES(?,90,?,'v',1)",
                params![day, allocations],
            )?;
        }
        d.version = state(&db, &scope(), at(1))?.version;
        assert!(publish(&mut db, d)?.conflicts.is_empty());
        if deleted {
            crate::materials::course_delete(&mut db, "d")?;
        } else {
            db.execute("UPDATE course SET is_implicit=2 WHERE id='d'", [])?;
        }
        let changes = db.total_changes();
        let saved = state(&db, &scope(), at(1))?;
        assert_eq!(saved.day_allocations[0].allocations.len(), 2);
        assert_eq!(saved.day_allocations[0].unallocated_minutes, 45);
        let mut d = saved.draft;
        d.days[0].total_minutes = 45;
        let result = preview(&db, &d, at(1))?;
        assert_eq!(db.total_changes(), changes);
        assert!(result.conflicts.is_empty());
        let frozen = &result.day_allocations[0].allocations[1];
        assert_eq!(
            (frozen.course_id.as_str(), frozen.minutes, frozen.frozen),
            ("keep", 25, true)
        );
        let saved = publish(&mut db, d)?;
        assert!(saved.conflicts.is_empty());
        assert_eq!(saved.day_allocations[0].unallocated_minutes, 0);
        let history: String = db.query_row(
            "SELECT allocations_json FROM rs_day_budget WHERE day='2032-02-01'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(history, allocations);
    }
    Ok(())
}

#[test]
fn existing_shared_activity_cannot_be_omitted_from_a_reduced_budget() -> AppResult<()> {
    shared_activity_budget(true)
}
#[test]
fn adding_a_new_source_cannot_omit_the_other_sources_minutes() -> AppResult<()> {
    shared_activity_budget(false)
}

fn shared_activity_budget(already_shared: bool) -> AppResult<()> {
    let mut db = database()?;
    let key = seed_shared(&db)?;
    let valid = draft(&db)?;
    if already_shared {
        let saved = publish(&mut db, valid)?;
        assert!(saved.conflicts.is_empty());
    }
    let mut d = draft(&db)?;
    d.days[0].total_minutes = 10;
    let before = db.total_changes();
    let plan = publish(&mut db, d.clone())?;
    assert_eq!(plan.conflicts.len(), 1, "already shared: {already_shared}");
    assert_eq!(plan.conflicts[0].shortfall_minutes, 10);
    assert_eq!(
        plan.conflicts[0].occurrence_keys.as_slice(),
        std::slice::from_ref(&key)
    );
    assert_eq!(db.total_changes(), before);
    assert_eq!(
        plan_daily_tasks_list(&db, "p")?.len(),
        usize::from(already_shared)
    );
    assert_eq!(plan_daily_tasks_list(&db, "daily")?.len(), 2);
    d.days[0].total_minutes = 60;
    let result = preview(&db, &d, at(1))?;
    assert_eq!(
        result.day_allocations[0].allocations[0].committed_minutes,
        0
    );
    assert_eq!(
        result.day_allocations[0].allocations[0].scheduled_minutes,
        20
    );
    assert_eq!(result.day_allocations[0].unallocated_minutes, 40);
    assert!(!result.tasks[0].manual);
    let saved = publish(&mut db, d)?;
    assert!(saved.conflicts.is_empty());
    assert!(saved.draft.moves.is_empty());
    let manual: i64 = db.query_row(
        "SELECT sum(manual) FROM rs_task_slot WHERE occurrence_key=?",
        [&key],
        |r| r.get(0),
    )?;
    assert_eq!(manual, 0);
    let mut d = saved.draft;
    d.days.push(DayInput {
        day: "2032-03-02".into(),
        total_minutes: 30,
        ..Default::default()
    });
    d.moves.push(Move {
        occurrence_key: key,
        minutes: 25,
        start_minute: None,
        day: "2032-03-02".into(),
    });
    let moved = publish(&mut db, d)?;
    assert!(moved.conflicts.is_empty());
    for id in ["daily", "p"] {
        assert_eq!(
            plan_daily_tasks_list(&db, id)?[0].scheduled_date,
            "2032-03-02"
        );
    }
    Ok(())
}

#[test]
fn shared_previous_card_round_is_automatic_after_due_date_changes() -> AppResult<()> {
    let mut db = database()?;
    db.execute_batch(
        "INSERT INTO flashcard(id,course_id,kp_id,material_id,front,back,created_at,updated_at)
        VALUES('selected','c','k','m','Front','Back',1,1);
      INSERT INTO review_card(id,course_id,flashcard_id,front,back,due_at,created_at,updated_at)
        SELECT id,course_id,id,front,back,1,1,1 FROM flashcard",
    )?;
    for id in ["p", "daily"] {
        let mut d = draft(&db)?;
        d.courses[0].plan_id = id.into();
        assert!(publish(&mut db, d)?.conflicts.is_empty());
    }
    db.execute("UPDATE review_card SET due_at=2 WHERE id='selected'", [])?;
    let d = draft(&db)?;
    let saved = publish(&mut db, d)?;
    assert!(saved.conflicts.is_empty());
    assert_eq!(saved.tasks.len(), 2);
    assert!(saved.tasks.iter().all(|r| !r.manual));
    assert!(saved.draft.moves.is_empty());
    assert_eq!(
        saved.day_allocations[0].allocations[0].scheduled_minutes,
        40
    );
    assert_eq!(
        db.query_row("SELECT sum(manual) FROM rs_task_slot", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    Ok(())
}

#[test]
fn a_foreign_plans_manual_row_consumes_time_but_is_not_a_draft_move() -> AppResult<()> {
    let mut db = database()?;
    let mut d = draft(&db)?;
    d.moves.push(Move {
        occurrence_key: occurrence_key("c", "learn", "k", "0"),
        day: d.days[0].day.clone(),
        minutes: 20,
        start_minute: None,
    });
    assert!(publish(&mut db, d)?.conflicts.is_empty());
    db.execute_batch("INSERT INTO material(id,course_id,kind,title,file_path,sha256,parse_status,created_at,updated_at)
        VALUES('other','c','pdf','Other','other','o','ready',1,1);
        UPDATE plan_material SET material_id='other' WHERE plan_id='daily'")?;
    let mut d = draft(&db)?;
    d.courses[0].plan_id = "daily".into();
    let saved = publish(&mut db, d)?;
    assert!(saved.conflicts.is_empty());
    assert!(saved.draft.moves.is_empty());
    let result = preview(&db, &saved.draft, at(1))?;
    assert_eq!(
        result.day_allocations[0].allocations[0].committed_minutes,
        20
    );
    assert!(result.conflicts.is_empty());
    Ok(())
}

fn change_plan(db: &mut Connection, course: &str, material: &str) -> AppResult<()> {
    crate::materials::plan_upsert(
        db,
        crate::materials::StudyPlanInput {
            id: Some("p".into()),
            title: "Edited".into(),
            goal: None,
            deadline: None,
            course_id: Some(course.into()),
            material_ids: vec![material.into()],
        },
    )?;
    Ok(())
}

fn other_course(db: &Connection) -> AppResult<PlanDraft> {
    let mut d = draft(db)?;
    d.courses[0].course_id = "d".into();
    d.courses[0].plan_id = "other-plan".into();
    d.days[0].total_minutes = 20;
    d.days[0].allocations[0].course_id = "d".into();
    Ok(d)
}

fn seed_plans() -> AppResult<Connection> {
    let mut db = database()?;
    db.execute_batch("INSERT INTO study_plan(id,course_id,title,created_at,updated_at) VALUES ('other-plan','d','Other',1,1);
        INSERT INTO plan_material VALUES('other-plan','n',0)")?;
    let mut d = draft(&db)?;
    d.days[0].allocations[0].locked_minutes = Some(60);
    let saved = publish(&mut db, d)?;
    assert!(saved.conflicts.is_empty());
    Ok(db)
}

#[test]
fn replacing_all_materials_does_not_leave_the_old_subject_in_the_draft() -> AppResult<()> {
    for primary in ["c", "d"] {
        let mut db = seed_plans()?;
        change_plan(&mut db, primary, "n")?;
        let current = state(&db, &scope(), at(1))?;
        assert!(current.draft.courses.is_empty());
        assert!(current.modes.is_empty());
        assert!(current.draft.days.is_empty());
        assert!(current.tasks.is_empty());
        assert!(home_today_tasks(&db, Some("2032-03-01"))?.is_empty());
        let mut d = other_course(&db)?;
        d.courses[0].plan_id = "p".into();
        let saved = publish(&mut db, d)?;
        assert!(saved.conflicts.is_empty());
        assert_eq!(saved.day_allocations[0].allocations.len(), 1);
        assert_eq!(saved.tasks[0].kp_id.as_deref(), Some("j"));
        assert!(preview(&db, &saved.draft, at(1))?.conflicts.is_empty());
    }
    Ok(())
}

#[test]
fn deleted_plans_release_unused_capacity_and_keep_only_actual_progress() -> AppResult<()> {
    for done in [false, true] {
        let mut db = seed_plans()?;
        if done {
            let key = occurrence_key("c", "learn", "k", "0");
            scheduler::sync_completion(&db, Some(&key), None, true, at(1))?;
        }
        crate::materials::plan_delete(&mut db, "p")?;
        let mut d = other_course(&db)?;
        if done {
            d.days[0].total_minutes = 40;
        }
        let result = preview(&db, &d, at(1))?;
        assert!(result.conflicts.is_empty());
        assert_eq!(result.tasks.len(), 1);
        assert_eq!(result.day_allocations[0].unallocated_minutes, 0);
        assert_eq!(
            result.day_allocations[0].allocations.len(),
            1 + usize::from(done)
        );
        if done {
            let c = &result.day_allocations[0].allocations[0];
            assert_eq!((c.frozen, c.minutes, c.committed_minutes), (true, 20, 20));
        }
        let saved = publish(&mut db, d)?;
        assert!(saved.conflicts.is_empty());
        assert_eq!(saved.day_allocations, result.day_allocations);
        assert_eq!(saved.tasks.len(), 1);
        if done {
            let mut d = draft(&db)?;
            d.courses[0].plan_id = "daily".into();
            d.days[0].allocations[0].locked_minutes = Some(20);
            d.days[0].total_minutes = 40;
            let now = preview(&db, &d, at(1))?;
            assert_eq!(now.day_allocations[0].allocations[0].committed_minutes, 20);
            assert!(now.tasks.is_empty());
            assert!(now.conflicts.is_empty());
        }
    }
    Ok(())
}

#[test]
fn same_course_outside_scope_manual_is_rejected_without_moving_the_old_row() -> AppResult<()> {
    for done in [false, true] {
        let mut db = database()?;
        let mut d = draft(&db)?;
        let key = occurrence_key("c", "learn", "k", "0");
        let stale_move = Move {
            occurrence_key: key.clone(),
            minutes: 20,
            day: d.days[0].day.clone(),
            start_minute: None,
        };
        d.moves.push(stale_move.clone());
        assert!(publish(&mut db, d)?.conflicts.is_empty());
        let old = plan_daily_tasks_list(&db, "p")?.remove(0);
        if done {
            scheduler::sync_completion(&db, Some(&key), None, true, at(1))?;
        }
        db.execute_batch("INSERT INTO material(id,course_id,kind,title,file_path,sha256,parse_status,created_at,updated_at)
            VALUES('new','c','pdf','New','new','new','ready',1,1)")?;
        change_plan(&mut db, "c", "new")?;
        let state = state(&db, &scope(), at(1))?;
        let mut d = state.draft;
        assert!(d.moves.is_empty());
        d.moves.clear();
        let result = preview(&db, &d, at(1))?;
        assert!(result.conflicts.is_empty());
        assert_eq!(
            result.day_allocations[0].allocations[0].committed_minutes,
            if done { 20 } else { 0 }
        );
        assert_eq!(state.tasks.len(), usize::from(done));
        assert_eq!(
            home_today_tasks(&db, Some("2032-03-01"))?.len(),
            usize::from(done)
        );
        assert_eq!(plan_daily_tasks_list(&db, "p")?.len(), usize::from(done));
        if !done {
            assert_eq!(
                plan_daily_task_update_status(&db, &old.id, true)
                    .unwrap_err()
                    .code,
                "plan_task_not_found"
            );
        }
        let mut stale = d.clone();
        stale.moves.push(Move {
            minutes: 35,
            ..stale_move
        });
        let changes = db.total_changes();
        assert_eq!(
            preview(&db, &stale, at(1)).unwrap_err().code,
            "review_scope_invalid"
        );
        let req = ReviewPlanApplyReq {
            draft: stale,
            digest: result.digest,
        };
        assert_eq!(
            apply(&mut db, &req, at(1)).unwrap_err().code,
            "review_scope_invalid"
        );
        assert_eq!(db.total_changes(), changes);
        let saved = publish(&mut db, d)?;
        assert!(saved.conflicts.is_empty());
        assert_eq!(saved.tasks.len(), 1 + usize::from(done));
        assert!(
            saved
                .tasks
                .iter()
                .any(|t| t.occurrence_key == occurrence_key("c", "material", "new", "0"))
        );
        let original:(i64,bool)=db.query_row(
             "SELECT s.minutes,t.completed FROM rs_task_slot s JOIN plan_daily_task t ON t.id=s.task_id
              WHERE t.id=? AND t.deleted_at IS NULL",
             [old.id],|r|Ok((r.get(0)?,r.get(1)?)))?;
        assert_eq!(original, (20, done));
    }
    Ok(())
}

#[test]
fn deleting_one_shared_source_keeps_the_other_and_charges_completion_once() -> AppResult<()> {
    let mut db = database()?;
    let key = seed_shared(&db)?;
    db.execute_batch("INSERT INTO study_plan(id,course_id,title,created_at,updated_at) VALUES ('other-plan','d','Other',1,1);
        INSERT INTO plan_material VALUES('other-plan','n',0)")?;
    let first = draft(&db)?;
    let saved = publish(&mut db, first)?;
    assert!(saved.conflicts.is_empty());
    assert!(
        saved
            .tasks
            .iter()
            .any(|t| t.occurrence_key == key && t.plan_ids == ["daily", "p"])
    );
    scheduler::sync_completion(&db, Some(&key), None, true, at(1))?;
    crate::materials::plan_delete(&mut db, "p")?;
    let c = state(
        &db,
        &ReviewPlanStateReq {
            course_ids: vec!["c".into()],
            plan_ids: vec![],
        },
        at(1),
    )?;
    let row = c.tasks.iter().find(|t| t.occurrence_key == key).unwrap();
    assert_eq!(row.plan_ids, ["daily"]);
    assert!(row.completed);
    assert!(state(&db, &scope(), at(1))?.tasks.is_empty());
    let mut d = other_course(&db)?;
    d.days[0].total_minutes = 40;
    let saved = publish(&mut db, d)?;
    assert!(saved.conflicts.is_empty());
    let frozen = &saved.day_allocations[0].allocations[0];
    assert_eq!(
        (
            frozen.minutes,
            frozen.scheduled_minutes,
            frozen.committed_minutes
        ),
        (20, 20, 20)
    );
    assert_eq!(saved.day_allocations[0].unallocated_minutes, 0);
    Ok(())
}

#[test]
fn a_pinned_learning_activity_keeps_prerequisites_after_a_card_takes_priority() -> AppResult<()> {
    let mut db = database()?;
    db.execute_batch("INSERT INTO knowledge_point(id,course_id,material_id,section_id,title,created_at,updated_at)
       VALUES('b','c','m','s','B',1,1);
       INSERT INTO knowledge_point_prereq(kp_id,prereq_kp_id) VALUES('k','b')")?;
    let mut d = draft(&db)?;
    d.days[0].total_minutes = 20;
    let mut next = d.days[0].clone();
    next.day = "2032-03-02".into();
    let key = occurrence_key("c", "learn", "k", "0");
    d.moves.push(Move {
        occurrence_key: key.clone(),
        day: next.day.clone(),
        minutes: 20,
        start_minute: None,
    });
    d.days.push(next);
    let saved = publish(&mut db, d)?;
    assert!(saved.conflicts.is_empty());
    assert_eq!(saved.tasks.len(), 2);
    assert_eq!(saved.tasks[0].kp_id.as_deref(), Some("b"));
    assert_eq!(saved.tasks[1].occurrence_key, key);
    assert!(saved.tasks[1].manual);
    db.execute_batch(
        "INSERT INTO flashcard(id,course_id,kp_id,material_id,front,back,created_at,updated_at)
        VALUES('selected','c','k','m','Front','Back',1,1);
      INSERT INTO review_card(id,course_id,flashcard_id,front,back,due_at,created_at,updated_at)
        SELECT id,course_id,id,front,back,1,1,1 FROM flashcard",
    )?;
    let mut d = state(&db, &scope(), at(1))?.draft;
    assert!(preview(&db, &d, at(1))?.conflicts.is_empty());
    d.days[0].total_minutes = 0;
    let before = db.total_changes();
    let rejected = publish(&mut db, d)?;
    assert_eq!(rejected.conflicts.len(), 1);
    assert_eq!(rejected.conflicts[0].occurrence_keys, [key]);
    assert_eq!(rejected.conflicts[0].reason, "manual");
    assert_eq!(db.total_changes(), before);
    assert_eq!(state(&db, &scope(), at(1))?.tasks, saved.tasks);
    Ok(())
}

fn next_day_card(db: &Connection) -> AppResult<PlanDraft> {
    db.execute_batch(
        "INSERT INTO flashcard(id,course_id,kp_id,material_id,front,back,created_at,updated_at)
        VALUES('selected','c','k','m','Front','Back',1,1)",
    )?;
    db.execute(
        "INSERT INTO review_card(id,course_id,flashcard_id,front,back,due_at,created_at,updated_at)
        SELECT id,course_id,id,front,back,?,1,1 FROM flashcard",
        [at(2)],
    )?;
    let mut d = draft(db)?;
    d.days[0].day = "2032-03-02".into();
    d.courses[0].exam_day = d.days[0].day.clone();
    d.courses[0].exam_minute = Some(480);
    Ok(d)
}

#[test]
fn an_automatic_card_due_after_the_exam_is_omitted() -> AppResult<()> {
    let db = database()?;
    let mut d = next_day_card(&db)?;
    let result = preview(&db, &d, at(1))?;
    assert!(result.tasks.is_empty());
    assert_eq!(result.omitted.len(), 1);
    assert_eq!(result.omitted[0].reason, "deadline");
    assert!(result.conflicts.is_empty());
    d.courses[0].exam_minute = Some(560);
    let result = preview(&db, &d, at(1))?;
    assert_eq!(result.tasks.len(), 1);
    assert!(result.omitted.is_empty());
    Ok(())
}

#[test]
fn an_untimed_move_cannot_put_a_card_after_the_exam() -> AppResult<()> {
    let mut db = database()?;
    let mut d = next_day_card(&db)?;
    let key = occurrence_key("c", "card", "selected", &at(2).to_string());
    d.moves.push(Move {
        day: d.days[0].day.clone(),
        minutes: 20,
        occurrence_key: key.clone(),
        start_minute: None,
    });
    let before = db.total_changes();
    let result = publish(&mut db, d)?;
    assert_eq!(result.conflicts.len(), 1);
    assert_eq!(result.conflicts[0].occurrence_keys, [key]);
    assert_eq!(db.total_changes(), before);
    Ok(())
}

#[test]
fn a_shared_card_cannot_run_after_the_selected_courses_exam() -> AppResult<()> {
    let mut db = database()?;
    let mut d = next_day_card(&db)?;
    let mut first = d.clone();
    first.courses[0].plan_id = "daily".into();
    first.courses[0].exam_minute = Some(580);
    let saved = publish(&mut db, first)?;
    assert!(saved.conflicts.is_empty());
    assert_eq!(saved.tasks.len(), 1);
    assert!(!saved.tasks[0].manual);
    d.version = saved.version.clone();
    let before = db.total_changes();
    let rejected = publish(&mut db, d)?;
    assert_eq!(rejected.conflicts.len(), 1);
    assert_eq!(
        rejected.conflicts[0].occurrence_keys,
        [saved.tasks[0].occurrence_key.clone()]
    );
    assert_eq!(db.total_changes(), before);
    assert_eq!(plan_daily_tasks_list(&db, "daily")?.len(), 1);
    assert!(plan_daily_tasks_list(&db, "p")?.is_empty());
    Ok(())
}

#[test]
fn earlier_budget_sources_are_checked_even_when_the_course_owner_changed() -> AppResult<()> {
    for done in [false, true] {
        let mut db = seed_plans()?;
        if done {
            let key = occurrence_key("c", "learn", "k", "0");
            scheduler::sync_completion(&db, Some(&key), None, true, at(1))?;
        }
        let mut second = draft(&db)?;
        second.days[0].day = "2032-03-02".into();
        second.courses[0].plan_id = "daily".into();
        assert!(publish(&mut db, second)?.conflicts.is_empty());
        change_plan(&mut db, "d", "n")?;
        crate::materials::plan_delete(&mut db, "daily")?;
        let mut d = other_course(&db)?;
        if done {
            d.days[0].total_minutes = 40;
        }
        let result = preview(&db, &d, at(1))?;
        assert!(result.conflicts.is_empty());
        assert_eq!(
            result.day_allocations[0].allocations.len(),
            1 + usize::from(done)
        );
        assert_eq!(result.day_allocations[0].unallocated_minutes, 0);
        if done {
            let c = &result.day_allocations[0].allocations[0];
            assert_eq!(
                (c.minutes, c.committed_minutes, c.scheduled_minutes),
                (20, 20, 20)
            );
        }
        let saved = publish(&mut db, d)?;
        assert_eq!(saved.day_allocations, result.day_allocations);
    }
    Ok(())
}

#[test]
fn moving_one_material_out_of_a_whole_course_plan_cannot_refund_completed_minutes() -> AppResult<()>
{
    let mut db = database()?;
    db.execute_batch("DELETE FROM plan_material WHERE plan_id='p';
        INSERT INTO material(id,course_id,kind,title,file_path,sha256,parse_status,created_at,updated_at)
        VALUES('x','c','pdf','Other','x','x','ready',1,1)")?;
    let first = draft(&db)?;
    let saved = publish(&mut db, first)?;
    assert!(saved.conflicts.is_empty());
    let key = occurrence_key("c", "learn", "k", "0");
    scheduler::sync_completion(&db, Some(&key), None, true, at(1))?;
    let id = plan_daily_tasks_list(&db, "p")?
        .into_iter()
        .find(|r| r.completed)
        .unwrap()
        .id;
    crate::materials::material_move_to_course(&mut db, "m", "d")?;
    let current = state(&db, &scope(), at(1))?;
    assert!(current.tasks.iter().all(|t| t.occurrence_key != key));
    let mut d = draft(&db)?;
    d.days[0].total_minutes = 20;
    let result = preview(&db, &d, at(1))?;
    assert!(result.conflicts.is_empty());
    assert_eq!(
        result.day_allocations[0].allocations[0].committed_minutes,
        20
    );
    assert!(result.tasks.is_empty());
    let saved = publish(&mut db, d)?;
    assert_eq!(result.day_allocations, saved.day_allocations);
    assert!(saved.tasks.is_empty());
    assert!(db.query_row(
        "SELECT completed=1 AND course_id='c' AND deleted_at IS NULL FROM plan_daily_task WHERE id=?",
        [id],|r|r.get::<_,bool>(0)
    )?);
    Ok(())
}

fn shared_calendar() -> AppResult<Connection> {
    let db = database()?;
    db.execute_batch("INSERT INTO study_plan(id,course_id,title,created_at,updated_at) VALUES ('other-plan','d','Other',1,1);
        INSERT INTO plan_material VALUES('other-plan','n',0)")?;
    Ok(db)
}

fn card_on_first_day(db: &Connection, course: &str, minute: i64) -> AppResult<String> {
    let due = at(1) + (minute - 540) * 60_000;
    db.execute("INSERT INTO flashcard(id,course_id,kp_id,material_id,front,back,created_at,updated_at)
        SELECT course_id,course_id,id,material_id,'Front','Back',1,1 FROM knowledge_point WHERE course_id=?1",
        [course])?;
    db.execute(
        "INSERT INTO review_card(id,course_id,flashcard_id,front,back,due_at,created_at,updated_at)
        SELECT id,course_id,id,front,back,?2,1,1 FROM flashcard WHERE course_id=?1",
        params![course, due],
    )?;
    Ok(occurrence_key(course, "card", course, &due.to_string()))
}

fn check_shared_conflict(db: &mut Connection, d: PlanDraft, keys: [String; 2]) -> AppResult<()> {
    let changes = db.total_changes();
    let proposed = preview(db, &d, at(1))?;
    let result = apply(
        db,
        &ReviewPlanApplyReq {
            draft: d,
            digest: proposed.digest,
        },
        at(1),
    )?;
    assert_eq!(proposed.conflicts, result.conflicts);
    assert_eq!(result.conflicts.len(), 1);
    let clash = &result.conflicts[0];
    assert_eq!(clash.reason, "overlap");
    assert_eq!(clash.day, "2032-03-01");
    assert_eq!(clash.shortfall_minutes, 20);
    assert_eq!(clash.occurrence_keys, keys);
    assert_eq!(db.total_changes(), changes);
    Ok(())
}

#[test]
fn late_due_card_cannot_use_another_courses_last_twenty_minutes() -> AppResult<()> {
    for pin in [true, false] {
        let mut db = shared_calendar()?;
        let c = if pin {
            occurrence_key("c", "learn", "k", "0")
        } else {
            card_on_first_day(&db, "c", 1420)?
        };
        let other = card_on_first_day(&db, "d", 1420)?;
        let mut first = draft(&db)?;
        let mut second = other_course(&db)?;
        first.days[0].total_minutes = 40;
        first.days[0]
            .allocations
            .append(&mut second.days[0].allocations);
        first.courses.extend(second.courses);
        if pin {
            first.moves.push(Move {
                day: first.days[0].day.clone(),
                minutes: 20,
                occurrence_key: c.clone(),
                start_minute: Some(1420),
            });
        }
        check_shared_conflict(&mut db, first.clone(), [c, other])?;
        if pin {
            first.moves[0].start_minute = Some(1400);
            let saved = publish(&mut db, first)?;
            assert!(saved.conflicts.is_empty());
            assert_eq!(saved.tasks.len(), 2);
        }
    }
    Ok(())
}

#[test]
fn frozen_card_keeps_its_due_time_and_exam_deadline() -> AppResult<()> {
    let mut db = shared_calendar()?;
    let c = card_on_first_day(&db, "c", 580)?;
    let mut first = draft(&db)?;
    first.courses[0].exam_day = first.days[0].day.clone();
    first.courses[0].exam_minute = Some(600);
    first.days[0].total_minutes = 20;
    let saved = publish(&mut db, first)?;
    assert!(saved.conflicts.is_empty());
    assert_eq!(saved.tasks.len(), 1);
    let mut second = other_course(&db)?;
    second.days[0].total_minutes = 40;
    let other = occurrence_key("d", "learn", "j", "0");
    second.moves.push(Move {
        day: second.days[0].day.clone(),
        minutes: 20,
        occurrence_key: other.clone(),
        start_minute: Some(580),
    });
    check_shared_conflict(&mut db, second.clone(), [c, other])?;
    second.moves[0].start_minute = Some(600);
    assert!(publish(&mut db, second)?.conflicts.is_empty());
    Ok(())
}

#[test]
fn invalid_days_exam_bounds_and_foreign_moves_are_rejected() -> AppResult<()> {
    let db = database()?;
    let mut d = draft(&db)?;
    d.days[0].day = "2032-02-30".into();
    assert!(preview(&db, &d, at(1)).is_err());
    d.days[0].day = "2032-03-01".into();
    d.courses[0].exam_day = "2032-03-01".into();
    d.courses[0].exam_minute = Some(600);
    d.moves.push(Move {
        occurrence_key: occurrence_key("c", "learn", "k", "0"),
        day: "2032-03-01".into(),
        start_minute: Some(590),
        minutes: 20,
    });
    assert!(preview(&db, &d, at(1)).is_err());
    d.moves[0].start_minute = None;
    d.moves[0].occurrence_key = "foreign".into();
    assert!(preview(&db, &d, at(1)).is_err());
    Ok(())
}
