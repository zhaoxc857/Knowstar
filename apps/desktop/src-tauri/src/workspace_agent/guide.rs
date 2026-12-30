//! Link an existing approved review task. No model calls, task creation or
//! quote consumption are permitted through this adapter.
use crate::{
    db::{RESEARCH_LIBRARY_COURSE_ID, now_millis},
    error::{AppError, AppResult},
    review_contract::{ReviewDraft, ReviewScopeKind},
    state::AppState,
    tasks::{RunSkillRequest, TaskStatus, TaskView, repo},
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Deserialize;
use sha2::{Digest, Sha256};

const SKILL: &str = "ks.review.study-guide";

fn denied() -> AppError {
    AppError::new("tool_access_denied", "")
}

fn require(check: bool) -> AppResult<()> {
    if check { Ok(()) } else { Err(denied()) }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    course_id: String,
    draft: ReviewDraft,
}

#[derive(Deserialize)]
struct Chapter {
    request: RunSkillRequest,
}

struct Session {
    kind: String,
    id: Option<String>,
    material: Option<String>,
}

fn session(db: &Connection, id: &str) -> AppResult<Session> {
    db.query_row("SELECT scope_type,scope_id,material_id FROM tutor_session WHERE id=? AND scope_type IN ('global','course','material','plan')",
        [id],|r|Ok(Session{kind:r.get(0)?,id:r.get(1)?,material:r.get(2)?})).optional()?.ok_or_else(denied)
}

// Use only persisted task identity, never caller-provided course IDs, titles
// or artifact IDs. Recheck on every read in case a file changed courses.
fn authorized(db: &Connection, s: &Session, id: &str) -> AppResult<TaskView> {
    let record = repo::get_task_record(db, id).map_err(|e| {
        if e.code == "task_not_found" {
            denied()
        } else {
            e
        }
    })?;
    let mut task = record.view;
    require(task.skill_id.as_deref() == Some(SKILL))?;
    let scope = task.scope_id.as_str();
    let material = task.scope_kind == "material";
    let course:String=match task.scope_kind.as_str(){
        "material"=>db.query_row("SELECT course_id FROM material WHERE id=? AND deleted_at IS NULL",[scope],|r|r.get(0)).optional()?.ok_or_else(denied)?,
        "course"=>scope.to_owned(),
        "plan"=>db.query_row("SELECT course_id FROM study_plan WHERE id=? AND course_id IS NOT NULL AND deleted_at IS NULL",[scope],|r|r.get(0)).optional()?.ok_or_else(denied)?,
        _=>return Err(denied()),
    };
    require(course!=RESEARCH_LIBRARY_COURSE_ID && db.prepare("SELECT 1 FROM course WHERE id=? AND is_implicit IN(0,1) AND deleted_at IS NULL")?.exists([&course])?)?;
    require(s.material.as_deref().is_none_or(|m| material && m == scope))?;
    require(match s.kind.as_str() {
        "global" => true,
        "course" => s.id.as_deref() == Some(course.as_str()),
        "material" => material && s.id.as_ref().or(s.material.as_ref()) == Some(&task.scope_id),
        "plan" => task.scope_kind == "plan" && s.id.as_deref() == Some(scope),
        _ => false,
    })?;
    let mut source=db.prepare("SELECT 1 FROM material m WHERE id=?1 AND course_id=?2 AND deleted_at IS NULL
        AND (?3<>'material' OR m.id=?4)
        AND (?3<>'plan' OR EXISTS(SELECT 1 FROM plan_material WHERE plan_id=?4 AND material_id=m.id))")?;
    match task.kind.as_str() {
        "review_v1" => {
            let (raw, hash): (String, String) = db
                .query_row(
                    "SELECT manifest_json,digest FROM rs_review_run WHERE task_id=?",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
                .ok_or_else(denied)?;
            require(format!("{:x}", Sha256::digest(raw.as_bytes())) == hash)?;
            let manifest: Manifest = serde_json::from_str(&raw).map_err(|_| denied())?;
            let draft = manifest.draft;
            draft.validate().map_err(|_| denied())?;
            let kind = match draft.scope_kind {
                ReviewScopeKind::Course => "course",
                ReviewScopeKind::Material => "material",
                ReviewScopeKind::Plan => "plan",
            };
            require(
                manifest.course_id == course && draft.scope_id == scope && task.scope_kind == kind,
            )?;
            let ids = draft
                .parts
                .iter()
                .map(|p| &p.range.material_id)
                .collect::<std::collections::BTreeSet<_>>();
            for mid in ids {
                require(source.exists(params![mid, course, kind, scope])?)?;
            }
        }
        "skill" => {
            let req = serde_json::from_str::<Chapter>(&record.params_json)
                .map_err(|_| denied())?
                .request;
            require(
                req.skill_id == SKILL && req.scope_kind == task.scope_kind && req.scope_id == scope,
            )?;
            if let Some(sections) = req.section_ids {
                let mut lookup = db.prepare("SELECT material_id FROM section WHERE id=?")?;
                for sid in sections {
                    let mid: String = lookup
                        .query_row([sid], |r| r.get(0))
                        .optional()?
                        .ok_or_else(denied)?;
                    require(source.exists(params![mid, course, task.scope_kind, scope])?)?;
                }
            }
        }
        _ => return Err(denied()),
    }
    if let Some(aid) = &task.artifact_id {
        let valid=db.prepare("SELECT 1 FROM artifact a WHERE a.id=?1 AND a.task_id=?2 AND a.skill_id=?3 AND a.deleted_at IS NULL
            AND a.course_id=?4 AND a.stage='review' AND a.output_type='document'
            AND (?5<>'review_v1' OR EXISTS (SELECT 1 FROM rs_review_version v WHERE v.artifact_id=a.id AND v.task_id=a.task_id))")?
            .exists(params![aid,id,SKILL,course,task.kind])?;
        if !valid {
            task.artifact_id = None;
        }
    }
    task.error_message = None;
    Ok(task)
}

pub(super) fn bind(tx: &Transaction<'_>, session_id: &str, task_id: &str) -> AppResult<()> {
    authorized(tx, &session(tx, session_id)?, task_id)?;
    tx.execute(
        "INSERT INTO wa_guide(session_id,task_id) VALUES(?,?) ON CONFLICT(task_id) DO NOTHING",
        params![session_id, task_id],
    )?;
    require(
        tx.prepare("SELECT 1 FROM wa_guide WHERE session_id=? AND task_id=?")?
            .exists(params![session_id, task_id])?,
    )
}

pub(super) fn list(db: &Connection, session_id: &str) -> AppResult<Vec<TaskView>> {
    let tx = db
        .is_autocommit()
        .then(|| db.unchecked_transaction())
        .transpose()?;
    let db = tx.as_deref().unwrap_or(db);
    let s = session(db, session_id)?;
    let ids = db
        .prepare(
            "SELECT g.task_id FROM wa_guide g JOIN task t ON t.id=g.task_id
        WHERE g.session_id=? AND t.deleted_at IS NULL ORDER BY t.created_at DESC,t.id DESC",
        )?
        .query_map([session_id], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let mut result = Vec::new();
    for id in ids {
        match authorized(db, &s, &id) {
            Ok(task) => result.push(task),
            Err(e) if e.code == "tool_access_denied" => continue,
            Err(e) => return Err(e),
        }
    }
    if let Some(tx) = tx {
        tx.commit()?;
    }
    Ok(result)
}

pub(super) fn pause(state: &AppState, session_id: &str, task_id: &str) -> AppResult<TaskView> {
    let lease = state.begin_workspace_lease()?;
    let mut db = state.db_write_in_generation(lease.generation())?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    require(
        tx.prepare("SELECT 1 FROM wa_guide WHERE session_id=? AND task_id=?")?
            .exists(params![session_id, task_id])?,
    )?;
    let task = authorized(&tx, &session(&tx, session_id)?, task_id)?;
    require(task.kind == "review_v1")?;
    if task.status == TaskStatus::Paused {
        return Ok(task);
    }
    if task.status != TaskStatus::Running {
        return Err(AppError::task_invalid_state("Review is not running"));
    }
    let token = state
        .tasks
        .lock()
        .map_err(|_| AppError::unknown("Task registry unavailable"))?
        .get(task_id)
        .cloned()
        .ok_or_else(|| AppError::task_invalid_state("Review worker unavailable"))?;
    // Preserve all completed batches. An interrupted send may already have
    // been billed, so resume must go through the original one-use retry gate.
    let now = now_millis();
    require(tx.execute("UPDATE task SET status='paused',current_step_id=NULL,updated_at=?2,error_message=NULL,
         error_code=CASE WHEN EXISTS(SELECT 1 FROM task_step WHERE task_id=?1
             AND CASE WHEN json_valid(output_json) THEN json_extract(output_json,'$.sending') IS NOT NULL
                      ELSE output_json IS NOT NULL END) THEN 'review_quote_stale' ELSE NULL END
         WHERE id=?1 AND status='running' AND kind='review_v1' AND deleted_at IS NULL
           AND NOT EXISTS(SELECT 1 FROM task_step WHERE task_id=?1 AND status='failed')",
        params![task_id,now])?==1)?;
    tx.execute(
        "UPDATE task_step SET status='paused',updated_at=?2 WHERE task_id=?1 AND status='running'",
        params![task_id, now],
    )?;
    let result = repo::get_task_view(&tx, task_id)?;
    tx.commit()?;
    // Keep the database guard until cancellation. The runner owns the
    // registration until it exits, preventing a second worker from resuming.
    token.cancel();
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn seed(db: &Connection) -> AppResult<()> {
        db.execute_batch("INSERT INTO course(id,title,created_at,updated_at) VALUES('one','Math',1,1),('two','Math',1,1);
            INSERT INTO material(id,course_id,kind,title,file_path,sha256,parse_status,created_at,updated_at)
                VALUES('m','one','pdf','Math','m.pdf','rev','ready',1,1);
            INSERT INTO tutor_session(id,title,scope_type,scope_id,material_id,created_at,updated_at) VALUES
                ('chat','Learning','course','one',NULL,'1','1'),('other','Math','course','two',NULL,'1','1'),
                ('page','Reader','material','m','m','1','1'),('global','Chat','global',NULL,NULL,'1','1');
            INSERT INTO task(id,kind,skill_id,scope_kind,scope_id,title,status,total_steps,completed_steps,created_at,updated_at) VALUES
                ('guide','review_v1','ks.review.study-guide','material','m','Guide','running',2,1,1,1),
                ('chapter','skill','ks.review.study-guide','course','one','Chapter','running',1,0,2,2),
                ('fake','skill','ks.learn.lecture-notes','course','one','Other','running',1,0,3,3);
            INSERT INTO task_step(id,task_id,step_key,ord,title,step_kind,status,attempts,created_at,updated_at)
                VALUES('done','guide','overview',0,'Organize topics','overview','completed',1,1,1),
                     ('writing','guide','compose',1,'Write study guide','compose','running',1,1,1);")?;
        let chapter = json!({"request":{"skillId":SKILL,"scopeKind":"course","scopeId":"one"}});
        db.execute(
            "UPDATE task SET params_json=? WHERE id='chapter'",
            [chapter.to_string()],
        )?;
        let manifest=json!({"courseId":"one","draft":{"scopeKind":"material","scopeId":"m","parts":[
            {"range":{"materialId":"m","revision":"rev","startPage":1,"endPage":1},"style":"layered"}],
            "detail":"standard","outLang":"zh-CN","title":null,"customPrompt":null,"addonSkillIds":[],
            "forceReanalysis":false,"personal":null,"prepareRetests":false}}).to_string();
        let hash = format!("{:x}", Sha256::digest(manifest.as_bytes()));
        db.execute(
            "INSERT INTO rs_review_run VALUES('guide','request','quote',?,?,1)",
            params![hash, manifest],
        )?;
        Ok(())
    }

    #[test]
    fn link_is_idempotent_scoped_and_cannot_reassign_or_mutate_work() -> AppResult<()> {
        let mut db = crate::db::open_memory()?;
        seed(&db)?;
        let tx = db.transaction()?;
        let before = repo::get_task_view(&tx, "guide")?;
        assert!(bind(&tx, "other", "guide").is_err());
        assert!(bind(&tx, "page", "chapter").is_err());
        assert!(bind(&tx, "global", "fake").is_err());
        bind(&tx, "chat", "guide")?;
        bind(&tx, "chat", "guide")?;
        assert!(bind(&tx, "global", "guide").is_err());
        bind(&tx, "chat", "chapter")?;
        assert_eq!(repo::get_task_view(&tx, "guide")?, before);
        assert_eq!(list(&tx, "chat")?.len(), 2);
        tx.commit()?;
        db.execute("UPDATE task SET completed_steps=2,status='completed',artifact_id='not-a-real-artifact' WHERE id='guide'",[])?;
        let guides = list(&db, "chat")?;
        assert_eq!(guides[1].status, TaskStatus::Completed);
        assert!(guides[1].artifact_id.is_none());
        db.execute("UPDATE material SET course_id='two' WHERE id='m'", [])?;
        assert_eq!(list(&db, "chat")?.len(), 1);
        db.execute("UPDATE course SET is_implicit=2 WHERE id='one'", [])?;
        assert!(list(&db, "chat")?.is_empty());
        Ok(())
    }

    #[test]
    fn invalid_manifest_and_chapter_metadata_are_denied() -> AppResult<()> {
        let mut db = crate::db::open_memory()?;
        seed(&db)?;
        let tx = db.transaction()?;
        tx.execute("UPDATE rs_review_run SET digest='stale'", [])?;
        tx.execute("UPDATE task SET params_json='{}' WHERE id='chapter'", [])?;
        assert!(bind(&tx, "page", "guide").is_err());
        assert!(bind(&tx, "chat", "chapter").is_err());
        assert!(list(&tx, "chat")?.is_empty());
        Ok(())
    }

    #[test]
    fn pause_keeps_committed_work_and_requires_confirmation_for_inflight_sends() -> AppResult<()> {
        for pending in [false, true] {
            let temp = tempfile::tempdir()?;
            let state = crate::backup::tests::make_file_backed_state(temp.path());
            let journal =
                json!({"done":{"first":"verified"},"sending":pending.then_some("in-flight")})
                    .to_string();
            {
                let mut db = state.db_write()?;
                seed(&db)?;
                db.execute(
                    "UPDATE task_step SET output_json=? WHERE id='writing'",
                    [&journal],
                )?;
                let tx = db.transaction()?;
                bind(&tx, "page", "guide")?;
                bind(&tx, "chat", "chapter")?;
                tx.commit()?;
            }
            let token = crate::tasks::runner::register_resume_token(&state, "guide")?;
            assert!(pause(&state, "chat", "guide").is_err());
            assert!(pause(&state, "chat", "chapter").is_err());
            assert!(!token.is_cancelled());
            let view = pause(&state, "page", "guide")?;
            assert_eq!(view.status, TaskStatus::Paused);
            assert_eq!(
                view.error_code.as_deref(),
                pending.then_some("review_quote_stale")
            );
            assert!(token.is_cancelled());
            assert!(crate::tasks::runner::register_resume_token(&state, "guide").is_err());
            crate::tasks::runner::unregister_task_token(&state, "guide");
            let db = state.db_write()?;
            let records = repo::get_task_step_records(&db, "guide")?;
            assert_eq!(
                records[0].view.status,
                crate::tasks::TaskStepStatus::Completed
            );
            assert_eq!(records[1].view.status, crate::tasks::TaskStepStatus::Paused);
            assert_eq!(records[1].output_json.as_deref(), Some(journal.as_str()));
            assert_eq!(
                repo::task_get(&db, "guide")?.steps[1].error_code.as_deref(),
                pending.then_some("review_usage_uncertain")
            );
            let claim = repo::claim_task_for_resume(&db, "guide");
            if pending {
                assert_eq!(claim.unwrap_err().code, "review_quote_stale");
            } else {
                assert_eq!(claim?.status, TaskStatus::Running);
            }
        }
        Ok(())
    }
}
