//! Publication shares the caller's Immediate transaction with its receipt.
//! Undo compares the touched objects, not a whole-workspace revision.
use super::*;
use sha2::{Digest, Sha256};

fn changed() -> AppError {
    AppError::new(
        "agent_plan_conflict",
        "计划、课件、日历或学习记录已变化，请重新预览。",
    )
}

fn check(ok: bool) -> AppResult<()> {
    if ok { Ok(()) } else { Err(changed()) }
}

fn new_id() -> String {
    Uuid::now_v7().to_string()
}

fn save_slot(
    tx: &Transaction<'_>,
    r: &Scheduled,
    material: &Option<String>,
    new: bool,
) -> AppResult<()> {
    let id = r.task_id.as_ref().ok_or_else(invalid)?;
    if r.legacy {
        remove_slot(tx, r)?;
    } else if new {
        let owner = r.plan_ids.first().ok_or_else(invalid)?;
        tx.execute("INSERT INTO rs_task_slot(task_id,occurrence_key,minutes,manual,start_minute,version,material_id)
                  VALUES(?,?,?,?,?,?,?)",params![id,r.occurrence_key,r.minutes,r.manual,r.start_minute,new_id(),material])?;
        tx.execute("INSERT INTO rs_task_link(occurrence_key,task_id,origin,source_id) VALUES(?,?,'daily',?)",
            params![r.occurrence_key,id,owner])?;
    } else {
        check(
            tx.execute(
                "UPDATE rs_task_slot SET minutes=?,manual=?,start_minute=?,version=?
             WHERE task_id=? AND occurrence_key=? AND completed_day IS NULL",
                params![
                    r.minutes,
                    r.manual,
                    r.start_minute,
                    new_id(),
                    id,
                    r.occurrence_key
                ],
            )? == 1,
        )?;
    }
    Ok(())
}

fn remove_slot(tx: &Transaction<'_>, r: &Scheduled) -> AppResult<()> {
    // rs_task_link is a child of (occurrence_key,task_id) with ON DELETE CASCADE.
    check(tx.execute("DELETE FROM rs_task_slot WHERE task_id=? AND occurrence_key=? AND completed_day IS NULL",
        params![r.task_id,r.occurrence_key])?==1)
}

fn change_date(tx: &Transaction<'_>, r: &Scheduled, now: i64) -> AppResult<()> {
    check(
        tx.execute(
            "UPDATE plan_daily_task SET scheduled_date=?,updated_at=?
               WHERE id=? AND plan_id=? AND course_id=? AND completed=0 AND deleted_at IS NULL",
            params![r.day, now, r.task_id, r.plan_ids.first(), r.course_id],
        )? == 1,
    )
}

// Compare canonical task views as well as slot fields not projected by the
// public listing. A row hidden by a material move cannot be a valid result.
fn verify(tx: &Transaction<'_>, plans: &[Plan], edits: &[Edit], inverse: bool) -> AppResult<()> {
    let all = crate::materials::plan_list(tx)?;
    let mut tasks = BTreeMap::new();
    for p in plans {
        let id = p.id.as_ref().ok_or_else(invalid)?;
        let actual = all.iter().find(|p| p.id == *id);
        if inverse && p.before.is_none() {
            check(actual.is_none())?;
            continue;
        }
        let saved = actual.ok_or_else(changed)?;
        let expected = if inverse {
            p.before.as_ref().ok_or_else(invalid)?
        } else {
            &p.title
        };
        check(saved.title == *expected && saved.course_id == p.course)?;
        if p.before.is_none() {
            check(saved.deadline.is_none() && saved.material_ids == p.material.as_slice())?;
        }
        let visible = scheduler::plan_daily_tasks_list(tx, id)?;
        if p.before.is_none() {
            let expected = edits.iter().filter(|e| e.row.plan_ids.contains(id)).count();
            check(visible.len() == expected && expected > 0)?;
        }
        for task in visible {
            tasks.insert(task.id.clone(), task);
        }
    }
    for edit in edits {
        let id = edit.row.task_id.as_ref().ok_or_else(invalid)?;
        if inverse && edit.before.is_none() {
            check(!tasks.contains_key(id) && tx.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM plan_daily_task WHERE id=?1 AND deleted_at IS NULL)
                AND NOT EXISTS(SELECT 1 FROM rs_task_slot WHERE task_id=?1)
                AND NOT EXISTS(SELECT 1 FROM rs_task_link WHERE task_id=?1)",[id],|r|r.get(0))?)?;
            continue;
        }
        let r = if inverse {
            edit.before.as_ref().ok_or_else(invalid)?
        } else {
            &edit.row
        };
        let t = tasks.get(id).ok_or_else(changed)?;
        check(
            !t.completed
                && t.scheduled_date == r.day
                && t.title == edit.title
                && Some(&t.plan_id) == r.plan_ids.first()
                && t.course_id.as_ref() == Some(&r.course_id)
                && t.kp_id == r.kp_id
                && t.stage == r.stage,
        )?;
        if r.legacy {
            check(t.minutes.is_none() && t.occurrence_key.is_none())?;
        } else {
            check(t.minutes==Some(r.minutes) && t.occurrence_key.as_ref()==Some(&r.occurrence_key)
                && tx.query_row("SELECT EXISTS(SELECT 1 FROM rs_task_slot
                    WHERE task_id=? AND start_minute IS ? AND manual=? AND material_id IS ? AND completed_day IS NULL)",
                    params![id,r.start_minute,r.manual,edit.material],|r|r.get(0))?)?;
            if edit.before.as_ref().is_none_or(|b| b.legacy) {
                check(tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM rs_task_link WHERE task_id=? AND occurrence_key=?
                    AND origin='daily' AND source_id=?)",
                    params![id, r.occurrence_key, t.plan_id],
                    |r| r.get(0),
                )?)?;
            }
        }
    }
    Ok(())
}

// Hash IDs, lifecycle state and versions, never answers or note contents.
// The predicate for a new plan includes *every* task under it. For changes
// to old plans it only tracks the edited rows and their dependencies.
fn guard(db: &Connection, plans: &[Plan], edits: &[Edit]) -> AppResult<String> {
    let ids=json!({
        "plans":plans.iter().filter_map(|p|p.id.as_ref()).collect::<Vec<_>>(),
        "created":plans.iter().filter(|p|p.before.is_none()).filter_map(|p|p.id.as_ref()).collect::<Vec<_>>(),
        "tasks":edits.iter().filter_map(|e|e.row.task_id.as_ref()).collect::<Vec<_>>(),
        "keys":edits.iter().map(|e|&e.row.occurrence_key).collect::<Vec<_>>(),
        "points":edits.iter().filter_map(|e|e.row.kp_id.as_ref()).collect::<Vec<_>>(),
        "materials":edits.iter().filter_map(|e|e.material.as_ref()).collect::<Vec<_>>(),
        "courses":edits.iter().map(|e|&e.row.course_id).collect::<BTreeSet<_>>(),
    }).to_string();
    let mut hash = Sha256::new();
    for query in [
        "SELECT json_array(id,title,goal,deadline,course_id,updated_at,deleted_at) FROM study_plan WHERE id IN (SELECT value FROM json_each(?1,'$.plans')) ORDER BY id",
        "SELECT json_array(plan_id,material_id,ord) FROM plan_material WHERE plan_id IN (SELECT value FROM json_each(?1,'$.plans')) ORDER BY plan_id,material_id",
        "SELECT json_array(id,plan_id,course_id,kp_id,stage,title,scheduled_date,ord,completed,updated_at,deleted_at)
         FROM plan_daily_task WHERE id IN (SELECT value FROM json_each(?1,'$.tasks')) OR plan_id IN (SELECT value FROM json_each(?1,'$.created')) ORDER BY id",
        "SELECT json_array(task_id,occurrence_key,minutes,manual,start_minute,version,completed_day,completed_day_estimated,material_id) FROM rs_task_slot
         WHERE occurrence_key IN (SELECT value FROM json_each(?1,'$.keys')) OR task_id IN (SELECT value FROM json_each(?1,'$.tasks')) ORDER BY task_id",
        "SELECT json_array(occurrence_key,task_id,origin,source_id) FROM rs_task_link WHERE occurrence_key IN (SELECT value FROM json_each(?1,'$.keys'))
          OR source_id IN (SELECT value FROM json_each(?1,'$.created')) ORDER BY occurrence_key,task_id,origin,source_id",
        "SELECT json_array(id,course_id,material_id,updated_at,deleted_at) FROM knowledge_point WHERE id IN (SELECT value FROM json_each(?1,'$.points')) ORDER BY id",
        "SELECT json_array(id,course_id,updated_at,deleted_at) FROM material WHERE id IN (SELECT value FROM json_each(?1,'$.materials')) ORDER BY id",
        "SELECT json_array(id,deleted_at,is_implicit) FROM course WHERE id IN (SELECT value FROM json_each(?1,'$.courses')) ORDER BY id",
        "SELECT json_array(course_id,mode,owner_plan_id,version) FROM rs_course_policy WHERE owner_plan_id IN (SELECT value FROM json_each(?1,'$.plans'))
          OR course_id IN (SELECT value FROM json_each(?1,'$.courses')) ORDER BY course_id",
        "SELECT json_array(b.day,a.key,a.value) FROM rs_day_budget b,json_each(b.allocations_json) a
          WHERE EXISTS(SELECT 1 FROM json_each(a.value,'$.planIds') p WHERE p.value IN (SELECT value FROM json_each(?1,'$.plans'))) ORDER BY b.day,a.key",
        "SELECT json_array(id,kp_id,created_at,score) FROM learning_evidence WHERE kp_id IN (SELECT value FROM json_each(?1,'$.points')) ORDER BY id",
        "SELECT json_array(id,updated_at,deleted_at) FROM attempt WHERE question_id IN
           (SELECT question_id FROM question_kp WHERE kp_id IN (SELECT value FROM json_each(?1,'$.points'))) ORDER BY id",
        "SELECT json_array(id,plan_id,updated_at,deleted_at) FROM artifact WHERE plan_id IN (SELECT value FROM json_each(?1,'$.created')) ORDER BY id",
        "SELECT json_array(id) FROM task WHERE scope_kind='plan' AND scope_id IN (SELECT value FROM json_each(?1,'$.created')) ORDER BY id",
        "SELECT json_array(id) FROM tutor_session WHERE scope_type='plan' AND scope_id IN (SELECT value FROM json_each(?1,'$.created')) ORDER BY id",
    ]{
        hash.update([0]);
        let mut statement=db.prepare(query)?;
        let mut rows=statement.query([&ids])?;
        while let Some(row)=rows.next()? {hash.update(row.get::<_,String>(0)?.as_bytes());}
    }
    Ok(format!("{:x}", hash.finalize()))
}

pub(crate) fn apply(
    tx: &Transaction<'_>,
    scope: &Value,
    preview: &Value,
    now: i64,
) -> AppResult<Value> {
    let fresh = compute(tx, scope, &preview["intent"], now)?;
    check(fresh == *preview && fresh["conflicts"] == json!([]))?;
    let mut plans: Vec<Plan> = serde_json::from_value(fresh["plans"].clone())?;
    let mut edits: Vec<Edit> = serde_json::from_value(fresh["edits"].clone())?;
    let mut refs = Vec::new();
    for p in &mut plans {
        if let Some(id) = &p.id {
            if p.before.as_ref() != Some(&p.title) {
                check(tx.execute("UPDATE study_plan SET title=?,updated_at=? WHERE id=? AND deleted_at IS NULL AND title=?",
                     params![p.title,now,id,p.before])?==1)?;
            }
        } else {
            let id = new_id();
            tx.execute("INSERT INTO study_plan(id,title,course_id,created_at,updated_at) VALUES(?1,?2,?3,?4,?4)",
                params![id,p.title,p.course,now])?;
            if let Some(mid) = &p.material {
                tx.execute(
                    "INSERT INTO plan_material(plan_id,material_id,ord) VALUES(?,?,0)",
                    params![id, mid],
                )?;
            }
            p.id = Some(id);
        }
        refs.push(json!({"type":"plan","id":p.id}));
    }
    for edit in &mut edits {
        let r = &mut edit.row;
        if edit.before.is_some() {
            change_date(tx, r, now)?;
        } else {
            let owner = plans
                .iter()
                .find(|p| p.before.is_some() || p.course.as_ref() == Some(&r.course_id))
                .and_then(|p| p.id.as_ref())
                .ok_or_else(invalid)?;
            let id = new_id();
            r.plan_ids = vec![owner.clone()];
            r.occurrence_key = occurrence_key(&r.course_id, "ordinary", owner, &id);
            tx.execute("INSERT INTO plan_daily_task(id,plan_id,course_id,kp_id,stage,title,scheduled_date,ord,completed,created_at,updated_at)
                VALUES(?1,?2,?3,?4,?5,?6,?7,
                      (SELECT coalesce(max(ord)+1,0) FROM plan_daily_task WHERE plan_id=?2 AND scheduled_date=?7 AND deleted_at IS NULL),
                      0,?8,?8)",params![id,owner,r.course_id,r.kp_id,r.stage,edit.title,r.day,now])?;
            r.task_id = Some(id);
        }
        save_slot(
            tx,
            r,
            &edit.material,
            edit.before.as_ref().is_none_or(|b| b.legacy),
        )?;
        refs.push(json!({"type":"planTask","id":r.task_id}));
    }
    verify(tx, &plans, &edits, false)?;
    let revision = guard(tx, &plans, &edits)?;
    Ok(json!({"refs":refs,"plans":plans,"edits":edits,"revision":revision,"scope":digest(scope)?}))
}

pub(crate) fn undo(
    tx: &Transaction<'_>,
    scope: &Value,
    receipt: &Value,
    now: i64,
    commit: bool,
) -> AppResult<Value> {
    check(receipt["scope"] == digest(scope)?)?;
    let plans: Vec<Plan> = serde_json::from_value(receipt["plans"].clone())?;
    let edits: Vec<Edit> = serde_json::from_value(receipt["edits"].clone())?;
    let mut conflicts = Vec::new();
    let mut changes = Vec::new();
    let stale = guard(tx, &plans, &edits)? != receipt["revision"].as_str().ok_or_else(invalid)?;
    if stale {
        conflicts
            .push("计划、任务、关联资料或学习记录已变化，请查看当前内容并手动处理。".to_owned());
    }
    let existing = existing(tx)?;
    let live = existing
        .iter()
        .filter_map(|a| a.row.task_id.as_ref().map(|id| (id, a)))
        .collect::<BTreeMap<_, _>>();
    for p in &plans {
        if p.before.as_ref() == Some(&p.title) {
            continue;
        }
        let title = tx
            .query_row(
                "SELECT title FROM study_plan WHERE id=? AND deleted_at IS NULL",
                [&p.id],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        changes.push(json!({"type":"plan","id":p.id,"before":title,"after":p.before.as_deref().unwrap_or("移除本次新增计划")}));
    }
    let mut restored = BTreeMap::<&str, Vec<&Scheduled>>::new();
    for e in &edits {
        let id = e.row.task_id.as_ref().ok_or_else(invalid)?;
        let current = live.get(id).map(|item| describe(&item.row, &item.title));
        let (after, row) = if let Some(before) = &e.before {
            restored.entry(&before.day).or_default().push(before);
            (e.title.as_str(), before)
        } else {
            ("移除本次新增任务", &e.row)
        };
        changes.push(task_change(id, current, after, row));
    }
    if !stale && !restored.is_empty() {
        let exclude = edits
            .iter()
            .map(|e| e.row.occurrence_key.as_str())
            .collect();
        let booked = calendar(&existing, &exclude);
        let budgets = plan_store::budgets(tx, &plan_store::plan_subjects(tx)?)?;
        for (day, rows) in restored {
            let occupied = booked.get(day).map(Vec::as_slice).unwrap_or_default();
            let (_, issues) = check_day(tx, day, 1440, budgets.get(day), occupied, &rows, now)?;
            conflicts.extend(issues);
        }
    }
    if commit && conflicts.is_empty() {
        for e in &edits {
            if let Some(before) = &e.before {
                change_date(tx, before, now)?;
                save_slot(tx, before, &e.material, false)?;
            } else {
                check(
                    tx.execute(
                        "UPDATE plan_daily_task SET deleted_at=?1,updated_at=?1
                    WHERE id=?2 AND plan_id=?3 AND completed=0 AND deleted_at IS NULL",
                        params![now, e.row.task_id, e.row.plan_ids.first()],
                    )? == 1,
                )?;
                remove_slot(tx, &e.row)?;
            }
        }
        for p in &plans {
            if let Some(title) = &p.before {
                if title != &p.title {
                    check(tx.execute("UPDATE study_plan SET title=?,updated_at=? WHERE id=? AND title=? AND deleted_at IS NULL",
                        params![title,now,p.id,p.title])?==1)?;
                }
            } else {
                check(tx.execute("UPDATE study_plan SET deleted_at=?1,updated_at=?1 WHERE id=?2 AND deleted_at IS NULL",
                    params![now,p.id])?==1)?;
                tx.execute("DELETE FROM plan_material WHERE plan_id=?", [&p.id])?;
            }
        }
        verify(tx, &plans, &edits, true)?;
    }
    Ok(json!({"changes":changes,"refs":receipt["refs"],"conflicts":conflicts}))
}
