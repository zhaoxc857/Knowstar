//! Local-only prompts. No provider, task creation or grading path is available here.
use super::*;
use chrono::{Local, Timelike};

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspacePreferences {
    pub morning: bool,
    pub evening: bool,
    pub due: bool,
    pub exam: bool,
    pub morning_hour: u32,
    pub evening_hour: u32,
    pub quiet_start: u32,
    pub quiet_end: u32,
    pub max_daily: u32,
    pub daily_tokens: u64,
}

impl Default for WorkspacePreferences {
    fn default() -> Self {
        Self {
            morning: false,
            evening: false,
            due: false,
            exam: false,
            morning_hour: 8,
            evening_hour: 20,
            quiet_start: 22,
            quiet_end: 7,
            max_daily: 3,
            daily_tokens: 65536,
        }
    }
}
const PREF: &str = "workspace_agent.preferences.v1";

pub(super) fn get(db: &Connection) -> AppResult<WorkspacePreferences> {
    let raw = db
        .query_row("SELECT value FROM kv WHERE key=?", [PREF], |r| {
            r.get::<_, String>(0)
        })
        .optional()?;
    raw.map(|s| serde_json::from_str(&s).map_err(|_| err("proposal_invalid")))
        .unwrap_or_else(|| Ok(WorkspacePreferences::default()))
}

#[tauri::command]
pub fn workspace_agent_preferences(
    state: State<'_, Arc<AppState>>,
    input: Option<WorkspacePreferences>,
) -> AppResult<WorkspacePreferences> {
    let lease = state.begin_workspace_lease()?;
    if let Some(p) = input {
        if [p.morning_hour, p.evening_hour, p.quiet_start, p.quiet_end]
            .iter()
            .any(|h| *h > 23)
            || !(1..=4).contains(&p.max_daily)
            || p.daily_tokens > 1_000_000
        {
            return Err(err("proposal_invalid"));
        }
        let db = state.db_write_in_generation(lease.generation())?;
        db.execute("INSERT INTO kv(key,value,updated_at) VALUES(?,?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",
            params![PREF,serde_json::to_string(&p)?,now_millis()])?;
        Ok(p)
    } else {
        get(&*state.db_read()?)
    }
}

fn due(
    tx: &Transaction,
    p: &WorkspacePreferences,
    h: u32,
    today: &str,
    now: i64,
) -> AppResult<Vec<Value>> {
    let quiet = if p.quiet_start > p.quiet_end {
        h >= p.quiet_start || h < p.quiet_end
    } else {
        h >= p.quiet_start && h < p.quiet_end
    };
    if quiet {
        return Ok(vec![]);
    }
    let mut count: u32 = tx.query_row(
        "SELECT count(*) FROM wa_notification WHERE day=?",
        [today],
        |r| r.get(0),
    )?;
    let mut results = vec![];
    for (kind, enabled, when) in [
        ("morning", p.morning, p.morning_hour),
        ("evening", p.evening, p.evening_hour),
        ("due", p.due, p.morning_hour),
        ("exam", p.exam, p.morning_hour),
    ] {
        if count >= p.max_daily
            || !enabled
            || h < when
            || (kind == "morning" && h >= p.evening_hour)
        {
            continue;
        }
        if tx
            .prepare("SELECT 1 FROM wa_notification WHERE day=? AND kind=?")?
            .exists(params![today, kind])?
        {
            continue;
        }
        let active = crate::learning::review::ACTIVE_CARD_MATERIAL_SQL;
        let due_sql=format!("SELECT count(*) FROM review_card rc JOIN course c ON c.id=rc.course_id
            LEFT JOIN flashcard fc ON fc.id=rc.flashcard_id
            LEFT JOIN knowledge_point kp_raw ON kp_raw.id=coalesce(rc.kp_id,fc.kp_id)
            LEFT JOIN material km ON km.id=kp_raw.material_id
            WHERE rc.due_at<=? AND rc.deleted_at IS NULL AND c.deleted_at IS NULL AND c.is_implicit IN(0,1)
              AND c.id!='__research_library__' AND (rc.flashcard_id IS NULL OR fc.deleted_at IS NULL)
              AND (kp_raw.id IS NULL OR kp_raw.material_id IS NULL OR km.deleted_at IS NULL) AND {active}");
        let (sql,value)=match kind{
            "morning"|"evening"=>("SELECT count(*) FROM plan_daily_task t JOIN study_plan p ON p.id=t.plan_id JOIN course c ON p.course_id=c.id
              WHERE t.scheduled_date=? AND t.completed=0 AND t.deleted_at IS NULL AND p.deleted_at IS NULL AND c.deleted_at IS NULL
              AND c.is_implicit IN(0,1) AND c.id!='__research_library__' AND coalesce(t.course_id,c.id)=c.id",rusqlite::types::Value::Text(today.to_string())),
            "due"=>(due_sql.as_str(),rusqlite::types::Value::Integer(now)),
            _=>("SELECT count(*) FROM rs_course_policy p JOIN course c ON p.course_id=c.id WHERE p.exam_day BETWEEN ?1 AND date(?1,'+7 days')
              AND c.deleted_at IS NULL AND c.is_implicit IN(0,1) AND c.id!='__research_library__'",rusqlite::types::Value::Text(today.to_string()))
        };
        let n = tx.query_row(sql, [value], |r| r.get::<_, i64>(0))?;
        if n > 0 {
            tx.execute(
                "INSERT INTO wa_notification(day,kind,created_at) VALUES (?,?,?)",
                params![today, kind, now],
            )?;
            results.push(json!({"kind":kind,"count":n,"day":today}));
            count += 1;
        }
    }
    Ok(results)
}

#[tauri::command]
pub fn workspace_agent_reminders(
    state: State<'_, Arc<AppState>>,
) -> AppResult<Vec<serde_json::Value>> {
    let lease = state.begin_workspace_lease()?;
    let mut db = state.db_write_in_generation(lease.generation())?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let now = Local::now();
    let results = due(
        &tx,
        &get(&tx)?,
        now.hour(),
        &now.date_naive().to_string(),
        now.timestamp_millis(),
    )?;
    tx.commit()?;
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn morning_and_evening_count_only_real_unfinished_work_and_do_not_edit_it() -> AppResult<()> {
        let mut db = crate::db::open_memory()?;
        db.execute_batch("INSERT INTO course(id,title,created_at,updated_at) VALUES('c','Math',1,1);
            INSERT INTO tutor_session(id,title,scope_type,scope_id,created_at,updated_at)
            VALUES('chat','Math','course','c','1','1');
            INSERT INTO material(id,course_id,kind,title,file_path,sha256,page_count,parse_status,created_at,updated_at)
            VALUES('m','c','pdf','Math','fixture.pdf','mock',2,'ready',1,1)")?;
        let mut p = WorkspacePreferences {
            morning: true,
            evening: true,
            exam: true,
            ..Default::default()
        };
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let day = (chrono::Local::now().date_naive() + chrono::Duration::days(1)).to_string();
        let now = now_millis();
        let args = serde_json::from_value(json!({"sessionId":"chat","courseIds":["c"],
            "clientRequestId":"local-reminder","userText":"Plan",
            "intent":{"kind":"plan","title":"Math","startDay":day,"minutes":[45]}}))?;
        let (mut run, _) = start(&tx, None, &args, 0, now)?;
        assert!(due(&tx, &p, 9, &day, now)?.is_empty());
        let confirm = serde_json::from_value(
            json!({"taskId":run.id,"action":"apply","revision":run.revision,"digest":run.digest}),
        )?;
        policy::action(&tx, &mut run, &confirm, 0, now)?;
        let before = tx.total_changes();
        assert_eq!(
            due(&tx, &p, 9, &day, now)?,
            vec![json!({"kind":"morning","day":day,"count":1})]
        );
        p.evening = false;
        assert!(due(&tx, &p, 20, &day, now)?.is_empty());
        p.evening = true;
        assert_eq!(
            due(&tx, &p, 20, &day, now)?,
            vec![json!({"kind":"evening","day":day,"count":1})]
        );
        assert!(due(&tx, &p, 21, &day, now)?.is_empty());
        assert_eq!(tx.total_changes() - before, 2);
        assert_eq!(
            tx.query_row("SELECT count(*) FROM wa_notification", [], |r| r
                .get::<_, i64>(0))?,
            2
        );
        Ok(())
    }

    #[test]
    fn offline_reminders_obey_switches_quiet_hours_quota_and_restart() {
        let mut db = crate::db::open_memory().unwrap();
        db.execute_batch("INSERT INTO course(id,title,created_at,updated_at)VALUES('a','A',1,1);
        INSERT INTO review_card(id,course_id,front,back,due_at,created_at,updated_at)VALUES('r','a','f','b',1,1,1)").unwrap();
        let tx = db.transaction().unwrap();
        let mut p = get(&tx).unwrap();
        let day = "2027-02-20";
        assert!(due(&tx, &p, 10, day, 20).unwrap().is_empty());
        p.due = true;
        p.exam = true;
        p.max_daily = 1;
        assert!(due(&tx, &p, 23, day, 20).unwrap().is_empty());
        assert_eq!(
            due(&tx, &p, 10, day, 20).unwrap(),
            vec![json!({"kind":"due","count":1,"day":day})]
        );
        tx.commit().unwrap();
        let tx = db.transaction().unwrap();
        assert!(due(&tx, &p, 11, day, 22).unwrap().is_empty());
        p.due = false;
        assert!(due(&tx, &p, 11, "2027-02-21", 23).unwrap().is_empty());
        assert!(
            !tx.prepare("SELECT 1 FROM study_plan")
                .unwrap()
                .exists([])
                .unwrap()
        );
    }
}
