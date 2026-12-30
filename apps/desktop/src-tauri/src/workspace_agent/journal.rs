use super::*;
use crate::tasks::repo::{self, NewTaskStep};

pub(super) struct Run {
    pub id: String,
    pub attempt: String,
    pub scope: Value,
    pub phase: String,
    pub revision: i64,
    pub digest: String,
    pub expires: Option<i64>,
    pub payload: Value,
    pub seq: i64,
    pub created: i64,
    pub updated: i64,
}

pub(super) fn load(db: &Connection, id: &str) -> AppResult<Run> {
    let mut run=db.query_row("SELECT r.task_id,r.attempt_id,r.scope,r.phase,r.revision,r.digest,r.expires_at,r.payload,r.seq,r.created_at,r.updated_at,t.status
     FROM wa_run r JOIN task t ON t.id=r.task_id WHERE r.task_id=? AND t.kind='workspace_agent' AND t.deleted_at IS NULL",[id],|r|{
        let mut phase=r.get::<_,String>(3)?;
        let status=r.get::<_,String>(11)?;
        if status=="paused" && matches!(phase.as_str(),"queued"|"running"){phase=status;}
        Ok(Run{id:r.get(0)?,attempt:r.get(1)?,scope:Value::String(r.get(2)?),phase,revision:r.get(4)?,digest:r.get(5)?,expires:r.get(6)?,payload:Value::String(r.get(7)?),seq:r.get(8)?,created:r.get(9)?,updated:r.get(10)?})
    }).optional()?.ok_or_else(||err("proposal_invalid"))?;
    for v in [&mut run.scope, &mut run.payload] {
        *v = serde_json::from_str(v.as_str().unwrap_or_default())
            .map_err(|_| err("persist_failed"))?;
    }
    Ok(run)
}

pub(super) fn receipt(
    db: &Connection,
    id: &str,
    op: &str,
) -> AppResult<Option<(String, String, i64, Value)>> {
    let row = db
        .query_row(
            "SELECT id,digest,revision,delta FROM wa_receipt WHERE task_id=? AND operation=?",
            params![id, op],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, String>(3)?)),
        )
        .optional()?;
    row.map(|(id, digest, rev, data)| {
        Ok((
            id,
            digest,
            rev,
            serde_json::from_str(&data).map_err(|_| err("persist_failed"))?,
        ))
    })
    .transpose()
}

impl Run {
    pub fn create(
        tx: &Transaction,
        input: &WorkspaceStart,
        scope: Value,
        request_hash: &str,
        now: i64,
    ) -> AppResult<Self> {
        let id = uuid();
        let attempt = uuid();
        let title = input.user_text.trim().chars().take(80).collect::<String>();
        let (kind, owner) = if let Some(mid) = scope["materialId"].as_str() {
            ("material", mid)
        } else if let Some(pid) = scope["planId"].as_str() {
            ("plan", pid)
        } else {
            (
                "course",
                scope["courseIds"][0]
                    .as_str()
                    .ok_or_else(|| err("agent_scope_denied"))?,
            )
        };
        let steps = ["context", "preview", "commit"]
            .into_iter()
            .enumerate()
            .map(|(i, key)| NewTaskStep {
                id: uuid(),
                step_key: key.into(),
                ord: i as i64,
                title: key.into(),
                step_kind: "workspace_agent".into(),
                input_json: "{}".into(),
            })
            .collect::<Vec<_>>();
        repo::create_task_with_steps_in_tx(
            tx,
            &id,
            "workspace_agent",
            None,
            kind,
            owner,
            &title,
            "{}",
            0,
            0,
            0.,
            &steps,
            None,
        )?;
        let payload = json!({"userText":input.user_text,"risk":"L0","modelRole":input.model_role,"maxTokens":input.max_tokens.unwrap_or(8192),
            "maxCostCny":input.max_cost_cny,"message":"","selectionText":input.selection.as_ref().map(|x|&x.text)});
        tx.execute("INSERT INTO wa_run(task_id,session_id,client_request_id,input_digest,attempt_id,phase,scope,payload,local_day,created_at,updated_at)
            VALUES(?,?,?,?,?,'queued',?,?,?,?,?)",params![id,input.session_id,input.client_request_id,request_hash,attempt,scope.to_string(),payload.to_string(),local_day(),now,now])?;
        tx.execute(
            "UPDATE tutor_session SET updated_at=? WHERE id=?",
            params![crate::tutor::repo::now_iso(), input.session_id],
        )?;
        load(tx, &id)
    }

    pub fn checkpoint(&mut self, tx: &Transaction, phase: &str, now: i64) -> AppResult<()> {
        let ts = now.max(self.updated + 1);
        let (status, done, step_status) = match phase {
            "queued" => ("queued", 1, "pending"),
            "running" => ("running", 1, "running"),
            "paused" => ("paused", 1, "paused"),
            "failed" => ("failed", 1, "failed"),
            "awaiting_approval" | "stale" => ("awaiting_approval", 2, "paused"),
            "rejected" | "cancelled" => (
                "cancelled",
                if self.revision > 0 { 2 } else { 1 },
                "skipped",
            ),
            "completed" => ("completed", 2, "skipped"),
            "applied" | "undo_preview" | "undone" => ("completed", 3, "completed"),
            _ => return Err(err("proposal_invalid")),
        };
        let is_final = matches!(status, "completed" | "failed" | "cancelled");
        if self.payload.to_string().len() > 2_000_000 {
            return Err(err("proposal_invalid"));
        }
        if tx.execute("UPDATE wa_run SET attempt_id=?,phase=?,revision=?,digest=?,expires_at=?,payload=?,seq=seq+1,updated_at=?
            WHERE task_id=? AND seq=?",params![self.attempt,phase,self.revision,self.digest,self.expires,self.payload.to_string(),ts,self.id,self.seq])?!=1{return Err(err("proposal_stale"));}
        let code = self.payload["errorCode"].as_str();
        tx.execute("UPDATE task SET status=?1,completed_steps=?2,progress_pct=?3,updated_at=?4,finished_at=?5,error_code=?6,error_message=NULL,
            actual_prompt_tokens=COALESCE(?7,0),actual_completion_tokens=COALESCE(?8,0),actual_cost_cny=COALESCE(?9,0)
            WHERE id=?10",params![status,done,if status=="completed"{100.}else{done as f64*100./3.},ts,is_final.then_some(ts),code,
                self.payload["promptTokens"].as_i64(),self.payload["completionTokens"].as_i64(),self.payload["costCny"].as_f64(),self.id])?;
        tx.execute("UPDATE task_step SET status=CASE WHEN ord<?1 THEN 'completed' WHEN ord=?1 OR ?2='skipped' THEN ?2 ELSE 'pending' END,
            started_at=CASE WHEN ord<?1 OR (ord=?1 AND ?2='running') THEN COALESCE(started_at,?3) ELSE started_at END,
            finished_at=CASE WHEN ord<?1 THEN COALESCE(finished_at,?3) WHEN ord=?1 AND ?2='failed' THEN ?3 ELSE NULL END,
            attempts=CASE WHEN ord=1 AND ?2='running' THEN attempts+1 WHEN ord<?1 THEN max(attempts,1) ELSE attempts END,
            checkpoint_payload_json=CASE WHEN ord=2 AND ?4='awaiting_approval' THEN ?5 ELSE NULL END,
            error_code=CASE WHEN ord=?1 THEN ?6 ELSE NULL END,updated_at=?3,
            prompt_tokens=CASE WHEN ord=1 THEN COALESCE(?8,0) ELSE 0 END,completion_tokens=CASE WHEN ord=1 THEN COALESCE(?9,0) ELSE 0 END
            WHERE task_id=?7",params![done,step_status,ts,status,json!({"revision":self.revision,"digest":self.digest}).to_string(),code,self.id,
             self.payload["promptTokens"].as_i64(),self.payload["completionTokens"].as_i64()])?;
        self.updated = ts;
        self.seq += 1;
        self.phase = phase.into();
        Ok(())
    }

    pub fn record(&self, tx: &Transaction, op: &str, delta: &Value, now: i64) -> AppResult<()> {
        tx.execute("INSERT INTO wa_receipt(id,task_id,operation,revision,digest,attempt_id,delta,committed_at) VALUES(?,?,?,?,?,?,?,?)",
            params![uuid(),self.id,op,self.revision,self.digest,self.attempt,delta.to_string(),now])?;
        Ok(())
    }

    pub fn view(&self, db: &Connection) -> AppResult<Value> {
        let task = repo::get_task_view(db, &self.id)?;
        let applied = receipt(db, &self.id, "apply")?;
        let undone = receipt(db, &self.id, "undo")?;
        let data = &self.payload;
        let preview = &data["preview"];
        let list = |key: &str| preview[key].as_array().cloned().unwrap_or_default();
        let mut changes = list("changes");
        for c in &mut changes {
            if let Some(fields) = c.as_object_mut() {
                fields.retain(|k, _| {
                    matches!(
                        k.as_str(),
                        "id" | "type" | "before" | "after" | "day" | "minutes" | "startMinute"
                    )
                });
            }
        }
        let refs = applied
            .as_ref()
            .and_then(|r| r.3["refs"].as_array())
            .cloned()
            .unwrap_or_default();
        Ok(
            json!({"taskId":self.id,"sessionId":self.scope["sessionId"],"attemptId":self.attempt,"seq":self.seq,
            "userText":data["userText"],"message":data["message"],"status":task.status,"phase":self.phase,
            "scope":self.scope,"risk":data["risk"],"intent":data["intent"],"revision":self.revision,"digest":self.digest,
            "expiresAt":self.expires,"changes":changes,"conflicts":list("conflicts"),"omitted":list("omitted"),"days":list("days"),
            "receiptId":applied.map(|a|a.0),"undoReceiptId":undone.map(|a|a.0),"refs":refs,
            "model":data["model"],"tokens":data["tokens"],"maxTokens":data["maxTokens"],"costCny":data["costCny"],
            "mode":data["mode"],"usageSource":data["usageSource"],"estimatedInputTokens":data["estimatedInputTokens"],
            "promptTokens":data["promptTokens"],"completionTokens":data["completionTokens"],
            "estimatedCostCny":data["estimatedCostCny"],"maxCostCny":data["maxCostCny"],"attemptNumber":data["attemptNumber"],
            "createdAt":self.created,"updatedAt":self.updated,"errorCode":task.error_code}),
        )
    }
}
