use super::{Course, course_create, get_course, move_in_tx};
use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Deserialize;
use sha2::{Digest, Sha256};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BundleReq {
    pub request_id: String,
    pub title: String,
    pub material_ids: Vec<String>,
}

pub fn bundle_create(conn: &mut Connection, req: BundleReq) -> AppResult<Course> {
    let title = req.title.trim();
    let mut ids = req.material_ids;
    ids.sort();
    ids.dedup();
    if title.is_empty()
        || req.request_id.trim().is_empty()
        || ids.is_empty()
        || ids.iter().any(|id| id.trim().is_empty())
    {
        return Err(AppError::invalid_input(
            "Course, request and materials are required",
        ));
    }
    let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&(title, &ids))?));
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let existing: Option<(String, String)> = tx
        .query_row(
            "SELECT input_digest,course_id FROM rs_bundle WHERE request_id=?1",
            [&req.request_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((original, course_id)) = existing {
        if original != digest {
            return Err(AppError::new(
                "review_request_conflict",
                "Request was already used with different inputs",
            ));
        }
        return get_course(&tx, &course_id);
    }
    for id in &ids {
        let eligible: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM material m JOIN course c ON c.id=m.course_id
             WHERE m.id=?1 AND m.parse_status='ready' AND m.deleted_at IS NULL
             AND c.deleted_at IS NULL AND c.is_implicit=1 AND c.id<>?2)",
            params![id, crate::db::RESEARCH_LIBRARY_COURSE_ID],
            |r| r.get(0),
        )?;
        if !eligible {
            return Err(AppError::new(
                "review_scope_invalid",
                "Expected a ready standalone material",
            ));
        }
    }
    let course = course_create(&tx, title, None)?;
    for id in &ids {
        move_in_tx(&tx, id, &course.id)?;
    }
    tx.execute(
        "INSERT INTO rs_bundle(request_id,input_digest,course_id,created_at) VALUES(?1,?2,?3,?4)",
        params![req.request_id, digest, course.id, now_millis()],
    )?;
    let result = get_course(&tx, &course.id)?;
    tx.commit()?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{open_db, open_memory};
    use crate::materials::{StudyPlanInput, course_list, get_material, plan_upsert};
    use crate::review_contract::{StoredAllocation, occurrence_key};
    use std::collections::BTreeMap;

    fn seed(db: &mut Connection) {
        crate::db::ensure_research_library_course(db).unwrap();
        db.execute_batch("
            INSERT INTO course(id,title,is_implicit,created_at,updated_at)
            VALUES('c1','First',1,1,1),('c2','Second',1,1,1),('c3','Explicit',0,1,1);
            INSERT INTO material(id,course_id,kind,title,file_path,sha256,page_count,parse_status,created_at,updated_at)
            VALUES ('m1','c1','pdf','One','1.pdf','aaa',1,'ready',1,1),
                   ('m2','c2','pdf','Two','2.pdf','bbb',1,'ready',1,1),
                   ('m3','c3','pdf','Same','3.pdf','aaa',1,'ready',1,1),
                   ('mr','__research_library__','pdf','Research','4.pdf','ccc',1,'ready',1,1);
            INSERT INTO question(id,course_id,material_id,source,kind,difficulty,stem,options_json,answer_key,created_at,updated_at)
            VALUES ('q1','c1','m1','manual','short_answer','basic','Q','[]','A',1,1);
        ").unwrap();
        let plan = plan_upsert(
            db,
            StudyPlanInput {
                id: None,
                title: "Plan".into(),
                goal: None,
                deadline: None,
                course_id: Some("c1".into()),
                material_ids: vec!["m1".into()],
            },
        )
        .unwrap();
        db.execute("INSERT INTO plan_daily_task(id,plan_id,course_id,stage,title,scheduled_date,ord,completed,created_at,updated_at)
            VALUES('t1',?1,'c1','learn','Learn','2026-12-01',0,0,1,1)",[plan.id]).unwrap();
    }

    fn req(key: &str, ids: &[&str]) -> BundleReq {
        BundleReq {
            request_id: key.into(),
            title: "  Course  ".into(),
            material_ids: ids.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn records(db: &Connection) -> i64 {
        db.query_row("SELECT count(*) FROM rs_bundle", [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn rollback_replay_and_conflict() {
        let mut db = open_memory().unwrap();
        seed(&mut db);
        db.execute_batch("CREATE TRIGGER fail_second BEFORE UPDATE OF course_id ON material WHEN OLD.id='m2' BEGIN SELECT RAISE(ABORT,'inject'); END;").unwrap();
        assert!(bundle_create(&mut db, req("k", &["m1", "m2"])).is_err());
        assert_eq!(records(&db), 0);
        assert_eq!(course_list(&db, true).unwrap().len(), 3);
        assert_eq!(get_material(&db, "m1").unwrap().0.course_id, "c1");
        assert_eq!(get_material(&db, "m2").unwrap().0.course_id, "c2");
        for table in ["question", "plan_daily_task", "study_plan"] {
            assert_eq!(
                db.query_row(&format!("SELECT course_id FROM {table}"), [], |r| r
                    .get::<_, String>(0))
                    .unwrap(),
                "c1"
            );
        }
        db.execute_batch("DROP TRIGGER fail_second").unwrap();
        let course = bundle_create(&mut db, req("k", &["m2", "m1", "m2"])).unwrap();
        assert_eq!(course.title, "Course");
        assert_eq!(course.material_count, 2);
        let mut retry = req("k", &["m1", "m2"]);
        retry.title = "Course".into();
        assert_eq!(bundle_create(&mut db, retry).unwrap().id, course.id);
        assert_eq!(
            bundle_create(&mut db, req("k", &["m1"])).unwrap_err().code,
            "review_request_conflict"
        );
        assert_eq!(get_material(&db, "m3").unwrap().0.course_id, "c3");
        db.execute("UPDATE course SET deleted_at=2 WHERE id=?1", [course.id])
            .unwrap();
        assert!(bundle_create(&mut db, req("k", &["m1", "m2"])).is_err());
        assert_eq!(records(&db), 1);
    }

    #[test]
    fn rejects_ineligible_or_empty_sets_before_moving() {
        let mut db = open_memory().unwrap();
        seed(&mut db);
        assert!(bundle_create(&mut db, req("bad", &[])).is_err());
        for other in ["m3", "mr", "missing"] {
            assert!(bundle_create(&mut db, req("bad", &["m1", other])).is_err());
        }
        for sql in [
            "UPDATE material SET parse_status='failed' WHERE id='m2'",
            "UPDATE material SET parse_status='ready',deleted_at=1 WHERE id='m2'",
            "UPDATE material SET deleted_at=NULL WHERE id='m2';UPDATE course SET deleted_at=1 WHERE id='c2'",
        ] {
            db.execute_batch(sql).unwrap();
            assert!(bundle_create(&mut db, req("bad", &["m1", "m2"])).is_err());
        }
        assert_eq!(get_material(&db, "m1").unwrap().0.course_id, "c1");
        assert_eq!(get_material(&db, "m3").unwrap().0.course_id, "c3");
        assert_eq!(records(&db), 0);
    }

    #[test]
    fn concurrent_requests_have_a_single_winner() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("bundle.db");
        let mut db = open_db(&path).unwrap();
        seed(&mut db);
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let handles = ["first", "second"].map(|key| {
            let barrier = barrier.clone();
            let mut db = open_db(&path).unwrap();
            std::thread::spawn(move || {
                barrier.wait();
                bundle_create(&mut db, req(key, &["m1", "m2"])).is_ok()
            })
        });
        let wins = handles.map(|h| h.join().unwrap());
        assert_eq!(wins.into_iter().filter(|ok| *ok).count(), 1);
        assert_eq!(records(&db), 1);
    }

    fn review_fixture(bundle: bool) -> Connection {
        let mut db = open_memory().unwrap();
        seed(&mut db);
        if !bundle {
            db.execute("UPDATE course SET is_implicit=0 WHERE id='c1'", [])
                .unwrap();
        }
        db.execute_batch(r#"
            INSERT INTO knowledge_point(id,course_id,title,material_id,created_at,updated_at)
            VALUES('k1','c1','One','m1',1,1),('k2','c2','Two','m2',1,1),('k3','c3','Other','m3',1,1);
            INSERT INTO question_kp(question_id,kp_id) VALUES('q1','k1');
            INSERT INTO rs_retest VALUES
                ('r1','b1','c1','k1','q1',NULL,'reserved',NULL,NULL,NULL,1),
                ('r2','b2','c2','k2',NULL,NULL,'quoted','two',NULL,NULL,1),
                ('r3','b3','c3','k3',NULL,NULL,'quoted','other',NULL,NULL,1);
            INSERT INTO rs_review_quote VALUES
                ('one','d','{"draft":{"parts":[{"range":{"materialId":"m1"}}]}}','[]',1,2),
                ('other','d','{"draft":{"parts":[{"range":{"materialId":"m3"}}]}}','[]',1,2);
            INSERT INTO rs_source VALUES('m1','v',NULL,'aaa','p',1,1,1),('m3','v',NULL,'aaa','p',1,1,1);
            INSERT INTO rs_prepare_quote VALUES('one','d','c','quoted',1,2),('other','d','c','quoted',1,2);
            INSERT INTO rs_prepare_item VALUES
                ('one',0,'m1','v','outline',NULL,'{}',NULL,'pending',NULL),
                ('other',0,'m3','v','outline',NULL,'{}',NULL,'pending',NULL);
            INSERT INTO study_plan(id,course_id,title,created_at,updated_at) VALUES('mixed','c1','Mixed',1,1);
            INSERT INTO plan_material(plan_id,material_id,ord) VALUES('mixed','m1',0),('mixed','m3',1);
        "#).unwrap();
        db
    }

    fn reassign(db: &mut Connection, bundle: bool) -> AppResult<String> {
        if bundle {
            Ok(bundle_create(db, req("move", &["m1", "m2"]))?.id)
        } else {
            Ok(crate::materials::material_move_to_course(db, "m1", "c3")?.course_id)
        }
    }

    fn assert_owner(db: &Connection, course: &str) {
        for sql in [
            "SELECT course_id FROM material WHERE id='m1'",
            "SELECT course_id FROM knowledge_point WHERE id='k1'",
            "SELECT course_id FROM question WHERE id='q1'",
            "SELECT course_id FROM rs_retest WHERE id='r1' AND status='reserved'",
            "SELECT course_id FROM plan_daily_task WHERE id='t1'",
            "SELECT course_id FROM study_plan WHERE id=(SELECT plan_id FROM plan_daily_task WHERE id='t1')",
        ] {
            let id: Option<String> = db.query_row(sql, [], |r| r.get(0)).unwrap();
            assert_eq!(id.as_deref(), Some(course), "{sql}");
        }
    }

    #[test]
    fn reassign_moves_exclusive_plan_and_reservations_without_invalidating_other_quotes() {
        for bundle in [false, true] {
            let mut db = review_fixture(bundle);
            let target = reassign(&mut db, bundle).unwrap();
            assert_owner(&db, &target);
            let mixed: Option<String> = db
                .query_row(
                    "SELECT course_id FROM study_plan WHERE id='mixed'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(mixed.as_deref(), (!bundle).then_some("c1"));
            let (course, state): (String, String) = db
                .query_row(
                    "SELECT course_id,status FROM rs_retest WHERE id='r2'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert_eq!(
                (course.as_str(), state.as_str()),
                if bundle {
                    (target.as_str(), "expired")
                } else {
                    ("c2", "quoted")
                }
            );
            for sql in [
                "SELECT count(*)=1 AND min(id)='other' FROM rs_review_quote",
                "SELECT state='expired' FROM rs_prepare_quote WHERE quote_id='one'",
                "SELECT state='quoted' FROM rs_prepare_quote WHERE quote_id='other'",
                "SELECT course_id='c3' AND status='quoted' FROM rs_retest WHERE id='r3'",
            ] {
                assert!(
                    db.query_row(sql, [], |r| r.get::<_, bool>(0)).unwrap(),
                    "{sql}"
                );
            }
        }
    }

    fn assert_rolled_back(db: &Connection) {
        assert_owner(db, "c1");
        assert_eq!(get_material(db, "m2").unwrap().0.course_id, "c2");
        assert_eq!(course_list(db, true).unwrap().len(), 3);
        assert_eq!(records(db), 0);
        for sql in [
            "SELECT count(*) FROM rs_review_quote",
            "SELECT count(*) FROM rs_prepare_quote WHERE state='quoted'",
        ] {
            assert_eq!(
                db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap(),
                2,
                "{sql}"
            );
        }
    }

    #[test]
    fn reassign_rejects_mixed_batches_cross_course_evidence_and_active_generation() {
        for bundle in [false, true] {
            for conflict in [
                "UPDATE rs_retest SET batch_id='b1' WHERE id='r2'",
                "INSERT INTO question_kp(question_id,kp_id) VALUES('q1','k2')",
                "UPDATE rs_prepare_quote SET state='running' WHERE quote_id='one'",
            ] {
                let mut db = review_fixture(bundle);
                db.execute_batch(conflict).unwrap();
                assert_eq!(
                    reassign(&mut db, bundle).unwrap_err().code,
                    "review_move_conflict",
                    "{conflict}"
                );
                assert_owner(&db, "c1");
                assert_eq!(records(&db), 0);
                assert_eq!(course_list(&db, true).unwrap().len(), 3);
            }
        }
    }

    #[test]
    fn reassign_rolls_back_whole_operation_on_review_write_failure() {
        for bundle in [false, true] {
            let mut db = review_fixture(bundle);
            let last = if bundle { "r2" } else { "r1" };
            db.execute_batch(&format!(
                "CREATE TRIGGER fail_review BEFORE UPDATE OF course_id ON rs_retest
                WHEN OLD.id='{last}' BEGIN SELECT RAISE(ABORT,'injected review update'); END;"
            ))
            .unwrap();
            assert!(reassign(&mut db, bundle).is_err());
            assert_rolled_back(&db);
        }
    }

    #[test]
    fn move_keeps_completed_source_history_untouched() {
        let mut db = review_fixture(false);
        db.execute_batch("UPDATE plan_daily_task SET completed=1,kp_id='k1' WHERE id='t1';
            INSERT INTO rs_task_slot(task_id,occurrence_key,minutes,manual,completed_day,version,material_id)
            VALUES ('t1','finished',15,0,'2026-12-02','old','m1');").unwrap();
        reassign(&mut db, false).unwrap();
        let (plan, course, updated): (String, String, i64) = db
            .query_row(
                "SELECT plan_id,course_id,updated_at FROM plan_daily_task WHERE id='t1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!((course.as_str(), updated), ("c1", 1));
        let tasks = crate::learning::plan_daily_tasks_list(&db, &plan).unwrap();
        assert_eq!(tasks.len(), 1);
        assert!(tasks[0].completed);
    }

    #[test]
    fn move_rejects_retiring_course_with_completed_history_even_on_last_bundle_item() {
        for bundle in [false, true] {
            let mut db = review_fixture(true);
            let old = if bundle { "c2" } else { "c1" };
            db.execute("INSERT INTO plan_daily_task(id,plan_id,course_id,stage,title,scheduled_date,ord,completed,created_at,updated_at)
                VALUES('done','mixed',?1,'learn','Done','2026-12-01',0,1,1,1)",[old]).unwrap();
            assert_eq!(
                reassign(&mut db, bundle).unwrap_err().code,
                "review_move_conflict"
            );
            assert_rolled_back(&db);
            assert_eq!(
                crate::learning::plan_daily_tasks_list(&db, "mixed")
                    .unwrap()
                    .len(),
                1
            );
        }
    }

    #[test]
    fn move_uses_material_slots_for_mixed_scope_and_leaves_ambiguous_legacy_rows() {
        let mut db = review_fixture(false);
        db.execute_batch("UPDATE material SET course_id='c1' WHERE id='m3';
            UPDATE knowledge_point SET course_id='c1' WHERE id='k3';
            INSERT INTO plan_daily_task(id,plan_id,course_id,stage,title,scheduled_date,ord,completed,created_at,updated_at)
            VALUES('move','mixed','c1','learn','Same','2026-12-01',0,0,1,1),
                  ('stay','mixed','c1','learn','Same','2026-12-01',1,0,1,1),
                  ('old','mixed','c1','learn','Same','2026-12-01',2,0,1,1);
            INSERT INTO rs_task_slot(task_id,occurrence_key,minutes,manual,start_minute,version,material_id)
            VALUES ('move','[\"v1\",\"c1\",\"material\",\"m1\",\"0\"]',15,1,30,'old','m1'),
                   ('stay','[\"v1\",\"c1\",\"material\",\"m3\",\"0\"]',15,0,NULL,'old','m3');").unwrap();
        db.execute_batch(
            r#"INSERT INTO rs_day_budget(day,total_minutes,allocations_json,version,updated_at)
            VALUES('2026-12-01',45,'{"c1":{"minutes":45,"planIds":["mixed"]}}','old',1)"#,
        )
        .unwrap();
        reassign(&mut db, false).unwrap();
        assert_owner(&db, "c3");
        let shares = allocations(&db);
        assert_eq!((shares["c1"].minutes, shares["c3"].minutes), (30, 15));
        assert_eq!(
            key(&db, "move"),
            occurrence_key("c3", "material", "m1", "0")
        );
        assert_eq!(
            key(&db, "stay"),
            occurrence_key("c1", "material", "m3", "0")
        );
        for (id, course) in [("move", "c3"), ("stay", "c1"), ("old", "c1")] {
            let actual: String = db
                .query_row(
                    "SELECT course_id FROM plan_daily_task WHERE id=?1",
                    [id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(actual, course, "{id}");
        }
        assert!(
            db.query_row(
                "SELECT course_id='c1' FROM study_plan WHERE id='mixed'",
                [],
                |r| r.get::<_, bool>(0)
            )
            .unwrap()
        );
    }

    #[test]
    fn move_rejects_disagreement_between_task_material_and_kp_or_plan() {
        for bundle in [false, true] {
            for setup in [
                "UPDATE plan_daily_task SET kp_id='k1' WHERE id='t1'",
                "", // Slot says m3, the entire plan explicitly names m1.
                "UPDATE plan_daily_task SET kp_id='k3' WHERE id='t1'; UPDATE rs_task_slot SET material_id='m1'",
                "UPDATE rs_task_slot SET material_id='m1'; UPDATE plan_material SET material_id='m2' WHERE plan_id<>'mixed'",
            ] {
                let mut db = review_fixture(bundle);
                db.execute_batch("INSERT INTO rs_task_slot(task_id,occurrence_key,minutes,manual,version,material_id)
                    VALUES('t1','x',10,0,'old','m3');").unwrap();
                db.execute_batch(setup).unwrap();
                assert_eq!(
                    reassign(&mut db, bundle).unwrap_err().code,
                    "review_move_conflict",
                    "{setup}"
                );
                assert_rolled_back(&db);
            }
        }
    }

    fn scheduled_fixture(bundle: bool) -> Connection {
        let db = review_fixture(bundle);
        db.execute_batch(r#"
            INSERT INTO study_plan(id,course_id,title,created_at,updated_at) VALUES('second','c2','Second',1,1);
            INSERT INTO plan_material(plan_id,material_id,ord) VALUES('second','m2',0);
            UPDATE plan_daily_task SET kp_id='k1' WHERE id='t1';
            INSERT INTO plan_daily_task(id,plan_id,course_id,kp_id,stage,title,scheduled_date,ord,completed,created_at,updated_at)
            VALUES ('shared','mixed','c1','k1','learn','Same activity','2026-12-01',0,0,1,1),
                   ('t2','second','c2','k2','learn','Next','2026-12-01',0,0,1,1);
            INSERT INTO rs_task_slot(task_id,occurrence_key,minutes,manual,start_minute,version,material_id)
            VALUES ('t1','["v1","c1","learn","k1","0"]',20,1,600,'old','m1'),
                   ('shared','["v1","c1","learn","k1","0"]',20,1,600,'old','m1'),
                   ('t2','["v1","c2","learn","k2","0"]',10,0,NULL,'old','m2');
            INSERT INTO rs_task_link(occurrence_key,task_id,origin,source_id)
            SELECT s.occurrence_key,t.id,CASE t.id WHEN 'shared' THEN 'sprint' ELSE 'daily' END,t.plan_id
              FROM rs_task_slot s JOIN plan_daily_task t ON t.id=s.task_id;
            INSERT INTO rs_course_policy(course_id,mode,owner_plan_id,goal,version,updated_at)
            SELECT 'c1','goal',plan_id,'pass','old',1 FROM plan_daily_task WHERE id='t1';
            INSERT INTO rs_day_budget(day,total_minutes,allocations_json,version,updated_at)
            SELECT '2026-12-01',40,json_object(
                'c1',json_object('minutes',20,'planIds',json_array(plan_id,'mixed')),
                'c2',json_object('minutes',10,'planIds',json_array('second'))),'old',1
              FROM plan_daily_task WHERE id='t1';
        "#).unwrap();
        db
    }

    fn allocations(db: &Connection) -> BTreeMap<String, StoredAllocation> {
        let json: String = db
            .query_row(
                "SELECT allocations_json FROM rs_day_budget WHERE day='2026-12-01'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        serde_json::from_str(&json).unwrap()
    }

    fn key(db: &Connection, task: &str) -> String {
        db.query_row(
            "SELECT occurrence_key FROM rs_task_slot WHERE task_id=?1",
            [task],
            |r| r.get(0),
        )
        .unwrap()
    }

    #[test]
    fn move_shifts_policy_and_counts_two_shared_sources_once() {
        for bundle in [false, true] {
            let mut db = scheduled_fixture(bundle);
            let target = reassign(&mut db, bundle).unwrap();
            assert_owner(&db, &target);
            let first = occurrence_key(&target, "learn", "k1", "0");
            assert_eq!(key(&db, "t1"), first);
            assert_eq!(key(&db, "shared"), first);
            assert_eq!(
                key(&db, "t2"),
                occurrence_key(if bundle { &target } else { "c2" }, "learn", "k2", "0")
            );
            let count: i64 = db.query_row(
                "SELECT count(*) FROM rs_task_link JOIN rs_task_slot USING(occurrence_key,task_id)
                 WHERE occurrence_key=?1 AND manual=1 AND start_minute=600 AND version<>'old'",
                [first],
                |r| r.get(0),
            ).unwrap();
            assert_eq!(count, 2);
            let owner: String = db
                .query_row(
                    "SELECT course_id FROM rs_course_policy WHERE goal='pass' AND version<>'old'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(owner, target);
            let shares = allocations(&db);
            assert!(!shares.contains_key("c1"));
            assert_eq!(shares[&target].minutes, if bundle { 30 } else { 20 });
            assert_eq!(shares[&target].plan_ids.len(), if bundle { 3 } else { 2 });
            assert_eq!(shares.get("c2").map(|s| s.minutes), (!bundle).then_some(10));
            if bundle {
                assert_eq!(reassign(&mut db, true).unwrap(), target);
                assert_eq!(allocations(&db), shares);
            }
        }
    }

    #[test]
    fn move_preserves_course_wide_owner_plan_without_explicit_materials() {
        for bundle in [false, true] {
            let mut db = scheduled_fixture(bundle);
            db.execute(
                "DELETE FROM plan_material WHERE plan_id=(SELECT owner_plan_id FROM rs_course_policy)",
                [],
            ).unwrap();
            let target = reassign(&mut db, bundle).unwrap();
            assert_owner(&db, &target);
        }
    }

    fn assert_scope_conflict(mut db: Connection, bundle: bool) {
        let before = allocations(&db);
        assert_eq!(
            reassign(&mut db, bundle).unwrap_err().code,
            "review_move_conflict"
        );
        assert_rolled_back(&db);
        assert_eq!(allocations(&db), before);
        assert_eq!(key(&db, "t1"), occurrence_key("c1", "learn", "k1", "0"));
        assert_eq!(key(&db, "shared"), key(&db, "t1"));
        assert!(
            db.query_row(
                "SELECT course_id='c1' AND version='old' FROM rs_course_policy",
                [],
                |r| r.get::<_, bool>(0)
            )
            .unwrap()
        );
    }

    #[test]
    fn partial_move_cannot_strand_managed_work_outside_course_wide_owner() {
        let db = scheduled_fixture(false);
        db.execute_batch(
            "UPDATE material SET course_id='c1' WHERE id='m3';
             UPDATE knowledge_point SET course_id='c1' WHERE id='k3';
             DELETE FROM plan_material WHERE plan_id=(SELECT owner_plan_id FROM rs_course_policy);",
        )
        .unwrap();
        assert_scope_conflict(db, false);
    }

    #[test]
    fn move_checks_non_owner_scope_even_without_task_links() {
        for bundle in [false, true] {
            let db = scheduled_fixture(bundle);
            db.execute_batch(
                "DELETE FROM plan_material WHERE plan_id='mixed';
                 DELETE FROM rs_task_link WHERE task_id='shared';",
            )
            .unwrap();
            assert_scope_conflict(db, bundle);
        }
    }

    #[test]
    fn move_checks_every_linked_plan_in_addition_to_task_plan() {
        for bundle in [false, true] {
            let db = scheduled_fixture(bundle);
            db.execute_batch(
                "INSERT INTO study_plan(id,course_id,title,created_at,updated_at)
                 VALUES('extra','c1','Additional source',1,1);
                 INSERT INTO rs_task_link(occurrence_key,task_id,origin,source_id)
                 SELECT occurrence_key,task_id,'sprint','extra' FROM rs_task_slot WHERE task_id='t1';",
            ).unwrap();
            assert_scope_conflict(db, bundle);
        }
    }

    #[test]
    fn move_rolls_back_policy_and_budget_on_shared_conflict_or_final_slot_write_failure() {
        for bundle in [false, true] {
            for conflict in [false, true] {
                let mut db = scheduled_fixture(bundle);
                let before = allocations(&db);
                if conflict {
                    db.execute(
                        "UPDATE rs_task_slot SET minutes=10 WHERE task_id='shared'",
                        [],
                    )
                    .unwrap();
                    assert_eq!(
                        reassign(&mut db, bundle).unwrap_err().code,
                        "review_move_conflict"
                    );
                } else {
                    let last = if bundle { "t2" } else { "t1" };
                    db.execute_batch(&format!("CREATE TRIGGER slot_failure BEFORE UPDATE OF occurrence_key ON rs_task_slot
                         WHEN OLD.task_id='{last}' BEGIN SELECT RAISE(ABORT,'slot update failed'); END;")).unwrap();
                    assert!(reassign(&mut db, bundle).is_err());
                }
                assert_rolled_back(&db);
                assert_eq!(allocations(&db), before);
                assert_eq!(key(&db, "t1"), occurrence_key("c1", "learn", "k1", "0"));
                assert!(
                    db.query_row(
                        "SELECT course_id='c1' AND version='old' FROM rs_course_policy",
                        [],
                        |r| r.get::<_, bool>(0)
                    )
                    .unwrap()
                );
            }
        }
    }

    #[test]
    fn move_merges_spare_automatic_minutes_when_both_source_courses_retire() {
        let mut db = scheduled_fixture(true);
        db.execute(
            "UPDATE rs_day_budget SET allocations_json=json_set(allocations_json,'$.c2.minutes',20)",
            [],
        ).unwrap();
        let target = reassign(&mut db, true).unwrap();
        let shares = allocations(&db);
        assert_eq!(shares[&target].minutes, 40, "{shares:?}");
        assert_eq!(shares.len(), 1);
    }
}
