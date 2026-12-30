use super::*;
use std::collections::HashSet;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentSelector {
    pub course_ids: Vec<String>,
    pub material_id: Option<String>,
    pub material_revision: Option<String>,
    pub page: Option<i64>,
    pub plan_id: Option<String>,
    pub selection: Option<AgentSelection>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentSelection {
    pub text: String,
    pub rect: Option<AgentRect>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_:.".contains(c))
        && !id.contains("..")
}

fn denied() -> AppError {
    err("agent_scope_denied")
}

fn restrict(ids: &mut Vec<String>, owner: String) -> AppResult<()> {
    if ids.is_empty() {
        ids.push(owner);
    } else if ids.as_slice() != [owner] {
        return Err(denied());
    }
    Ok(())
}

pub(super) fn resolve(
    db: &Connection,
    selector: &AgentSelector,
    session: Option<&str>,
    generation: u64,
) -> AppResult<Value> {
    let mut ids = selector.course_ids.clone();
    let mut revision = None;
    let mut unique = HashSet::new();
    if ids.len() > 12
        || ids
            .iter()
            .any(|id| !valid_id(id) || !unique.insert(id.clone()))
        || selector
            .material_id
            .iter()
            .chain(selector.plan_id.iter())
            .any(|id| !valid_id(id))
    {
        return Err(denied());
    }
    if let Some(id) = &selector.material_id {
        let (owner,hash,pages)=db.query_row("SELECT course_id,sha256,page_count FROM material WHERE id=? AND deleted_at IS NULL",[id],
           |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?))).optional()?.ok_or_else(denied)?;
        restrict(&mut ids, owner)?;
        if selector
            .material_revision
            .as_ref()
            .is_some_and(|v| v != &hash)
            || selector.page.is_some_and(|p| p < 1 || p > pages)
        {
            return Err(err("proposal_stale"));
        }
        revision = Some(hash);
    } else if selector.page.is_some()
        || selector.selection.is_some()
        || selector.material_revision.is_some()
    {
        return Err(denied());
    }
    if let Some(id) = &selector.plan_id {
        let owner=db.query_row("SELECT course_id FROM study_plan WHERE id=? AND deleted_at IS NULL AND course_id IS NOT NULL",[id],|r| r.get(0)).optional()?.ok_or_else(denied)?;
        if let Some(mid) = &selector.material_id
            && db
                .prepare(
                    "SELECT 1 FROM plan_material WHERE plan_id=?1 AND NOT EXISTS(
                SELECT 1 FROM plan_material WHERE plan_id=?1 AND material_id=?2)",
                )?
                .exists(params![id, mid])?
        {
            return Err(denied());
        }
        restrict(&mut ids, owner)?;
    }
    if let Some(s) = session {
        if !valid_id(s) {
            return Err(denied());
        }
        let (kind, id, mat) = db
            .query_row(
                "SELECT scope_type,scope_id,material_id FROM tutor_session WHERE id=?",
                [s],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(denied)?;
        if mat.is_some() && mat != selector.material_id {
            return Err(denied());
        }
        match kind.as_str() {
            "global" => {}
            "course" => restrict(&mut ids, id.ok_or_else(denied)?)?,
            "material"
                if selector.material_id.is_some()
                    && id.as_ref().or(mat.as_ref()) == selector.material_id.as_ref() => {}
            "plan" if id.is_some() && id == selector.plan_id => {}
            _ => return Err(denied()),
        }
    }
    if ids.is_empty() {
        return Err(denied());
    }
    for id in &ids {
        if id==crate::db::RESEARCH_LIBRARY_COURSE_ID || !db.prepare("SELECT 1 FROM course WHERE id=? AND deleted_at IS NULL AND is_implicit IN (0,1)")?.exists([id])? {return Err(denied());}
    }
    let mut selection = Value::Null;
    if let Some(s) = &selector.selection {
        if s.text.trim().is_empty()
            || s.text.chars().count() > 4000
            || s.rect.as_ref().is_some_and(|r| {
                r.width <= 0.
                    || r.height <= 0.
                    || [r.x, r.y, r.width, r.height]
                        .iter()
                        .any(|v| !v.is_finite() || v.abs() > 100000.)
            })
        {
            return Err(denied());
        }
        selection = json!({"textHash":hash(&s.text),"rect":s.rect});
    }
    Ok(
        json!({"workspaceEpoch":epoch(db)?,"courseIds":ids,"materialId":selector.material_id,"materialRevision":revision,"page":selector.page,
        "selection":selection,"planId":selector.plan_id,"sessionId":session,"workspaceGeneration":generation}),
    )
}

pub(super) fn epoch(db: &Connection) -> AppResult<String> {
    Ok(db.query_row(
        "SELECT value FROM kv WHERE key='workspace_agent.epoch'",
        [],
        |r| r.get(0),
    )?)
}

pub(super) fn recheck(
    db: &Connection,
    frozen: &Value,
    generation: u64,
    need_session: bool,
) -> AppResult<()> {
    // The lease protects in-flight work. Its counter resets after process
    // exit, so only a durable workspace epoch can guard stored approvals.
    if need_session && frozen["workspaceEpoch"] != epoch(db)? {
        return Err(err("workspace_changed"));
    }
    let selector = AgentSelector {
        course_ids: serde_json::from_value(frozen["courseIds"].clone()).map_err(|_| denied())?,
        material_id: frozen["materialId"].as_str().map(String::from),
        material_revision: frozen["materialRevision"].as_str().map(String::from),
        page: frozen["page"].as_i64(),
        plan_id: frozen["planId"].as_str().map(String::from),
        selection: None,
    };
    resolve(
        db,
        &selector,
        if need_session {
            Some(frozen["sessionId"].as_str().ok_or_else(denied)?)
        } else {
            None
        },
        generation,
    )?;
    Ok(())
}

fn pairs(db: &Connection, sql: &str, args: impl rusqlite::Params) -> AppResult<Vec<Value>> {
    Ok(db
        .prepare(sql)?
        .query_map(args, |r| {
            Ok(json!({"id":r.get::<_,String>(0)?,"title":r.get::<_,String>(1)?}))
        })?
        .collect::<Result<_, _>>()?)
}

pub(super) fn context(db: &Connection, scope: &Value) -> AppResult<Value> {
    // Apply scope before any aggregation, ordering or limit. A plan with
    // explicit materials narrows the course, even if its files went missing.
    // Only backend-owned SQL fragments are composed; all IDs remain bound.
    const VISIBLE: &str = "
        WITH files AS (
            SELECT m.id,m.title,m.updated_at FROM material m
            WHERE m.course_id=?1 AND m.deleted_at IS NULL AND (?2 IS NULL OR m.id=?2)
              AND (NOT EXISTS(SELECT 1 FROM plan_material WHERE plan_id=?3)
                OR EXISTS(SELECT 1 FROM plan_material WHERE plan_id=?3 AND material_id=m.id))
        ), limited AS (
            SELECT ?2 IS NOT NULL OR EXISTS(SELECT 1 FROM plan_material WHERE plan_id=?3) AS yes
        ), topics AS (
            SELECT k.id,k.title FROM knowledge_point k
            WHERE k.course_id=?1 AND k.deleted_at IS NULL
              AND (k.material_id IN (SELECT id FROM files)
                OR (k.material_id IS NULL AND (NOT (SELECT yes FROM limited)
                  OR EXISTS(SELECT 1 FROM knowledge_point_chunk kc JOIN chunk ch ON ch.id=kc.chunk_id
                            WHERE kc.kp_id=k.id AND ch.material_id IN (SELECT id FROM files)))))
        ), questions AS (
            SELECT q.id,q.material_id FROM question q
            WHERE q.course_id=?1 AND q.deleted_at IS NULL
              AND (q.material_id IS NULL OR q.material_id IN (SELECT id FROM files))
              AND NOT EXISTS(SELECT 1 FROM rs_retest r WHERE r.question_id=q.id AND r.status='reserved')
        ), evidence AS (
            SELECT k.id,k.title,e.score FROM learning_evidence e JOIN topics k ON k.id=e.kp_id
            WHERE e.review_question_id IS NULL OR e.review_question_id IN (SELECT id FROM questions)
        ), plans AS (
            SELECT p.id FROM study_plan p
            WHERE p.course_id=?1 AND p.deleted_at IS NULL AND (?3 IS NULL OR p.id=?3)
              AND (?2 IS NULL OR EXISTS(SELECT 1 FROM plan_material WHERE plan_id=p.id AND material_id=?2)
                OR (NOT EXISTS(SELECT 1 FROM plan_material WHERE plan_id=p.id)
                  AND (p.id=?3 OR EXISTS(
                    SELECT 1 FROM plan_daily_task d LEFT JOIN rs_task_slot slot ON slot.task_id=d.id
                    WHERE d.plan_id=p.id AND d.deleted_at IS NULL AND (d.course_id IS NULL OR d.course_id=?1)
                      AND (slot.material_id=?2 OR (slot.material_id IS NULL AND d.kp_id IN (SELECT id FROM topics)))))))
        ), tasks AS (
            SELECT t.id,t.title,t.scheduled_date FROM plan_daily_task t
            JOIN plans p ON p.id=t.plan_id LEFT JOIN rs_task_slot s ON s.task_id=t.id
            WHERE t.deleted_at IS NULL AND t.completed=0 AND (t.course_id IS NULL OR t.course_id=?1)
              AND (t.kp_id IS NULL OR t.kp_id IN (SELECT id FROM topics))
              AND (s.material_id IS NULL OR s.material_id IN (SELECT id FROM files))
              AND (?2 IS NULL OR s.material_id=?2 OR t.kp_id IN (SELECT id FROM topics)
                   OR (s.material_id IS NULL AND t.kp_id IS NULL AND
                      (SELECT count(*) FROM plan_material WHERE plan_id=p.id)=1))
        ) ";
    let material = scope["materialId"].as_str();
    let plan = scope["planId"].as_str();
    let mut courses = vec![];
    let mut materials = vec![];
    let mut mistakes = vec![];
    let mut calendar = vec![];
    let mut note = Value::Null;
    let mut chapters = vec![];
    for id in scope["courseIds"].as_array().ok_or_else(denied)? {
        let id = id.as_str().ok_or_else(denied)?;
        let args = params![id, material, plan];
        let mut course = db
            .query_row(
                &format!(
                    "{VISIBLE}
                SELECT title, (SELECT count(*) FROM evidence), (SELECT count(*) FROM plans),
                       (SELECT count(*) FROM tasks)
                FROM course WHERE id=?1 AND deleted_at IS NULL AND is_implicit IN (0,1)
                  AND (?2 IS NULL OR EXISTS(SELECT 1 FROM files))
                  AND (?3 IS NULL OR EXISTS(SELECT 1 FROM plans))"
                ),
                args,
                |r| {
                    Ok(
                        json!({"id":id,"title":r.get::<_,String>(0)?,"evidence":r.get::<_,i64>(1)?,
                "plans":r.get::<_,i64>(2)?,"tasks":r.get::<_,i64>(3)?}),
                    )
                },
            )
            .optional()?
            .ok_or_else(denied)?;
        course["weakKps"] = Value::Array(
            db.prepare(&format!(
                "{VISIBLE}
             SELECT id,title,avg(score) FROM evidence GROUP BY id
             HAVING avg(score)<0.7 ORDER BY 3,id LIMIT 6"
            ))?
            .query_map(args, |r| {
                Ok(json!({"id":r.get::<_,String>(0)?,
                "title":r.get::<_,String>(1)?,"score":r.get::<_,f64>(2)?}))
            })?
            .collect::<Result<_, _>>()?,
        );
        courses.push(course);
        materials.extend(pairs(
            db,
            &format!(
                "{VISIBLE}
            SELECT id,title FROM files ORDER BY updated_at DESC,id LIMIT 30"
            ),
            args,
        )?);
        let source = crate::learning::mistakes::MISTAKE_MATERIAL_SQL;
        mistakes.extend(pairs(
            db,
            &format!(
                "{VISIBLE}
            SELECT m.id,substr(m.stem,1,240) FROM mistake m
            LEFT JOIN questions q_raw ON q_raw.id=m.question_id
            LEFT JOIN knowledge_point kp ON kp.id=m.kp_id
            WHERE m.course_id=?1 AND m.deleted_at IS NULL AND m.status='open'
              AND (m.question_id IS NULL OR q_raw.id IS NOT NULL)
              AND (m.kp_id IS NULL OR m.kp_id IN (SELECT id FROM topics))
              AND (({source}) IN (SELECT id FROM files)
                OR (({source}) IS NULL AND NOT (SELECT yes FROM limited)))
            ORDER BY m.updated_at DESC,m.id LIMIT 10"
            ),
            args,
        )?);
        calendar.extend(pairs(
            db,
            &format!(
                "{VISIBLE}
            SELECT id,scheduled_date||' '||title FROM tasks ORDER BY scheduled_date,id LIMIT 14"
            ),
            args,
        )?);
    }
    if let Some(id) = material {
        chapters = pairs(
            db,
            "SELECT id,title FROM section WHERE material_id=? ORDER BY ord LIMIT 30",
            [id],
        )?;
        note = match crate::quick_notes::agent::context(db, scope) {
            Ok(value) => value,
            // A note in the trash must neither be exposed nor block an
            // unrelated calendar or practice request for this material.
            Err(e) if e.code == "conflict" => {
                json!({"revision":0,"blocks":[],"sourceStatus":"missing"})
            }
            Err(e) => return Err(e),
        };
    }
    Ok(
        json!({"courses":courses,"materials":materials,"mistakes":mistakes,"calendar":calendar,
        "chapters":chapters,"note":note,"materialRevision":scope["materialRevision"]}),
    )
}
