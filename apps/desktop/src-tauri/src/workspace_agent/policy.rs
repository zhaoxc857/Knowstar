use super::*;

fn invalid() -> AppError {
    err("proposal_invalid")
}

fn number(s: &str) -> Option<i64> {
    match s {
        "一" => Some(1),
        "二" | "两" => Some(2),
        "三" => Some(3),
        "四" => Some(4),
        "五" => Some(5),
        "六" => Some(6),
        "七" => Some(7),
        "八" => Some(8),
        "九" => Some(9),
        "十" => Some(10),
        _ => s.parse().ok(),
    }
}

pub(super) fn local_plan(text: &str) -> AppResult<Value> {
    let parse = |pat: &str| {
        regex::Regex::new(pat)
            .ok()?
            .captures(text)
            .and_then(|c| number(&c[1]))
    };
    let days = parse(r"(?:^|[^\d.])([一二两三四五六七八九十]|\d{1,2})天")
        .or_else(|| parse(r"(?i)(?:^|[^\d.])(\d{1,2})\s+days?\b"))
        .filter(|d| (1..=90).contains(d))
        .ok_or_else(invalid)?;
    let minutes=parse(r"每(?:天|日)(?:最多|不超过|安排|学习|复习|约|用时|\s)*([一二两三四五六七八九十]|\d{1,4})分(?:钟)?")
        .or_else(||parse(r"每(?:天|日)(?:最多|不超过|安排|学习|复习|约|用时|\s)*([一二两三四五六七八九十]|\d{1,2})小时").map(|h|h*60))
        .or_else(||text.contains("每天半小时").then_some(30))
        .or_else(||parse(r"(?i)(?:^|[^\d.])(\d{1,4})\s*(?:minutes?|mins?)\s+(?:(?:per|a|each)\s+day|daily)\b"))
        .or_else(||parse(r"(?i)(?:^|[^\d.])(\d{1,2})\s*(?:hours?|hrs?)\s+(?:(?:per|a|each)\s+day|daily)\b").map(|h|h*60))
        .ok_or_else(invalid)?;
    let lower = text.to_ascii_lowercase();
    let offset = if text.contains("后天") || lower.contains("day after tomorrow") {
        2
    } else if text.contains("明天") || lower.contains("tomorrow") {
        1
    } else {
        0
    };
    let start = chrono::Local::now().date_naive() + chrono::Duration::days(offset);
    // The transcript preserves formatting. The plan title is a single-line field.
    let title: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(100)
        .collect();
    Ok(
        json!({"kind":"plan","title":title,"startDay":start.to_string(),"minutes":vec![minutes;days as usize]}),
    )
}

fn follow_up(run: &Run, text: &str) -> AppResult<Value> {
    let mut intent = run.payload["intent"].clone();
    if intent["kind"] != "plan" || text.len() > 2000 {
        return Err(invalid());
    }
    let mut changed = false;
    let day = r"第([一二两三四五六七八九十]|\d{1,2})[天日]";
    let day_index = |s: &str| {
        number(s)
            .filter(|d| *d > 0)
            .map(|d| d as usize - 1)
            .ok_or_else(invalid)
    };
    let english = text.to_ascii_lowercase();
    if let Some(c) = regex::Regex::new(&format!(r"{day}(?:时间)?(?:减少|少|缩短)(半小时|\d+分钟)"))
        .unwrap()
        .captures(text)
        .or_else(|| regex::Regex::new(r"\b(?:shorten|reduce|cut)\s+day\s+(\d{1,2}|one|two|three)\s+by\s+(\d+)\s*(?:minutes?|mins?)\b").unwrap().captures(&english))
    {
        let i = match &c[1] {
            "one"=>0, "two"=>1, "three"=>2, value=>day_index(value)?
        };
        let delta = if &c[2] == "半小时" {
            30
        } else {
            c[2].trim_end_matches("分钟")
                .parse::<i64>()
                .map_err(|_| invalid())?
        };
        let current = intent["minutes"][i].as_i64().ok_or_else(invalid)?;
        if delta <= 0 || delta >= current {
            return Err(invalid());
        }
        intent["minutes"][i] = json!(current - delta);
        changed = true;
    }
    if let Some(c) = regex::Regex::new(&format!(
        r"错题(?:练习|复习)?(?:挪|移|移到|移动|调|放|安排)(?:到|至|在)?{day}"
    ))
    .unwrap()
    .captures(text)
    {
        let i = day_index(&c[1])?;
        if intent["minutes"][i].is_null() {
            return Err(invalid());
        }
        let date = chrono::NaiveDate::parse_from_str(
            intent["startDay"].as_str().ok_or_else(invalid)?,
            "%Y-%m-%d",
        )
        .map_err(|_| invalid())?
            + chrono::Duration::days(i as i64);
        let rows = run.payload["preview"]["changes"]
            .as_array()
            .ok_or_else(invalid)?;
        let candidates = rows
            .iter()
            .filter(|r| r["minutes"].is_number())
            .enumerate()
            .filter(|(_, r)| {
                let title = r["after"].as_str().unwrap_or_default();
                title.contains("错题") || title.to_ascii_lowercase().contains("mistake")
            })
            .collect::<Vec<_>>();
        let [(index, row)] = candidates.as_slice() else {
            return Err(invalid());
        };
        let mut moves = intent["moves"].as_array().cloned().unwrap_or_default();
        moves.retain(|m| m["index"] != *index);
        moves.push(json!({"index":index,"minutes":row["minutes"],"day":date.to_string()}));
        intent["moves"] = Value::Array(moves);
        changed = true;
    }
    changed.then_some(intent).ok_or_else(invalid)
}

fn preview(db: &Connection, scope: &Value, intent: &Value, now: i64) -> AppResult<Value> {
    if intent.to_string().len() > 160_000 {
        return Err(invalid());
    }
    let p = match intent["kind"].as_str() {
        Some("plan") => crate::learning::agent_plan::preview(db, scope, intent, now)?,
        Some("note" | "addNote" | "practice" | "flashcard") => {
            crate::quick_notes::agent::preview(db, scope, intent, now)?
        }
        _ => return Err(err("tool_access_denied")),
    };
    if !p["version"].is_string()
        || !p["conflicts"].is_array()
        || p["changes"].as_array().is_none_or(|c| c.len() > 1200)
    {
        return Err(invalid());
    }
    Ok(p)
}

fn blocked(p: &Value) -> bool {
    p["conflicts"].as_array().is_none_or(|v| !v.is_empty())
}

fn seal(run: &Run, view: &Value, op: &str) -> String {
    hash(&json!([
        1,
        op,
        run.id,
        run.attempt,
        run.revision,
        run.scope,
        run.payload["intent"],
        view,
        run.expires
    ]))
}

pub(super) fn propose(
    tx: &Transaction,
    run: &mut Run,
    intent: Value,
    direct: bool,
    now: i64,
) -> AppResult<()> {
    if intent == json!({"kind":"read"}) {
        let info = scope::context(tx, &run.scope)?;
        let en = crate::settings::get_settings(tx)?.ui_lang.starts_with("en");
        run.payload["message"] = json!(
            info["courses"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| {
                    let (title, records, plans, tasks) = (
                        c["title"].as_str().unwrap_or(""),
                        &c["evidence"],
                        &c["plans"],
                        &c["tasks"],
                    );
                    if en {
                        format!("{title} · {plans} plans · {tasks} tasks · {records} study records")
                    } else {
                        format!("{title} · {plans} 个计划 · {tasks} 项任务 · {records} 条学习记录")
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
        );
        run.payload["intent"] = intent;
        return run.checkpoint(tx, "completed", now);
    }
    let p = preview(tx, &run.scope, &intent, now)?;
    let safe = direct
        && run.revision == 0
        && run.payload["model"].is_null()
        && run.scope["courseIds"]
            .as_array()
            .is_some_and(|ids| ids.len() == 1)
        && matches!(
            intent["kind"].as_str(),
            Some("addNote" | "practice" | "flashcard")
        )
        && p["changes"]
            .as_array()
            .is_some_and(|c| c.len() == 1 && c[0]["before"].is_null())
        && !blocked(&p);
    run.revision += 1;
    run.expires = Some(now + 86_400_000);
    run.payload["intent"] = intent;
    run.payload["errorCode"] = Value::Null;
    run.payload["risk"] = json!(if safe { "L1" } else { "L2" });
    run.digest = seal(run, &p, "apply");
    run.payload["preview"] = p;
    run.checkpoint(tx, "awaiting_approval", now)?;
    if safe {
        commit(tx, run, now)?;
    }
    Ok(())
}

fn commit(tx: &Transaction, run: &mut Run, now: i64) -> AppResult<()> {
    let intent = &run.payload["intent"];
    let p = &run.payload["preview"];
    if blocked(p) {
        return Err(err("domain_conflict"));
    }
    let fresh = preview(tx, &run.scope, intent, now)?;
    if &fresh != p || blocked(&fresh) || seal(run, &fresh, "apply") != run.digest {
        return Err(err("proposal_stale"));
    }
    let delta = if intent["kind"] == "plan" {
        crate::learning::agent_plan::apply(tx, &run.scope, &fresh, now)?
    } else {
        crate::quick_notes::agent::apply(tx, &run.scope, &fresh, now)?
    };
    if delta["refs"].as_array().is_none_or(Vec::is_empty) {
        return Err(err("persist_failed"));
    }
    run.record(tx, "apply", &delta, now)?;
    run.payload["deltaHash"] = json!(hash(&("apply", &run.id, run.revision, &run.digest, &delta)));
    run.expires = None;
    run.checkpoint(tx, "applied", now)
}

fn reverse(tx: &Transaction, run: &Run, now: i64, commit: bool) -> AppResult<Value> {
    let (_, digest, revision, delta) =
        journal::receipt(tx, &run.id, "apply")?.ok_or_else(invalid)?;
    if run.payload["deltaHash"] != hash(&("apply", &run.id, revision, &digest, &delta)) {
        return Err(err("undo_conflict"));
    }
    if run.payload["intent"]["kind"] == "plan" {
        crate::learning::agent_plan::undo(tx, &run.scope, &delta, now, commit)
    } else {
        crate::quick_notes::agent::undo(tx, &run.scope, &delta, now, commit)
    }
}

pub(super) fn action(
    tx: &Transaction,
    run: &mut Run,
    input: &WorkspaceAction,
    generation: u64,
    now: i64,
) -> AppResult<()> {
    let op = input.action.as_str();
    let status = run.phase.clone();
    let matches = |rev: i64, digest: &str| {
        input.revision == Some(rev) && input.digest.as_deref() == Some(digest)
    };
    if matches!(op, "apply" | "undo")
        && let Some((_, d, v, _)) = journal::receipt(tx, &run.id, op)?
    {
        return if matches(v, &d) {
            Ok(())
        } else {
            Err(err("proposal_stale"))
        };
    }
    if !matches!(op, "undoPreview" | "undo") && run.scope["workspaceEpoch"] != scope::epoch(tx)? {
        return Err(err("workspace_changed"));
    }
    if op == "cancel"
        && matches!(
            status.as_str(),
            "running" | "queued" | "paused" | "failed" | "awaiting_approval" | "stale"
        )
    {
        return run.checkpoint(tx, "cancelled", now);
    }
    if op == "pause" && matches!(status.as_str(), "running" | "queued") {
        return run.checkpoint(tx, "paused", now);
    }
    if matches!(op, "resume" | "retry")
        && ((op == "resume" && status == "paused") || (op == "retry" && status == "failed"))
    {
        scope::recheck(tx, &run.scope, generation, true)?;
        run.attempt = uuid();
        run.payload["errorCode"] = Value::Null;
        return run.checkpoint(tx, "queued", now);
    }
    if op != "undoPreview" && !matches(run.revision, &run.digest) {
        return Err(err("proposal_stale"));
    }
    if op == "reject" && matches!(status.as_str(), "awaiting_approval" | "stale") {
        return run.checkpoint(tx, "rejected", now);
    }
    if matches!(op, "apply" | "undo") && run.expires.is_none_or(|t| t <= now) {
        return Err(err("approval_expired"));
    }
    let inverse = matches!(op, "undoPreview" | "undo");
    scope::recheck(tx, &run.scope, generation, !inverse)?;
    if input.note_dirty == Some(true)
        && matches!(
            run.payload["intent"]["kind"].as_str(),
            Some("note" | "addNote")
        )
    {
        return Err(err("domain_conflict"));
    }
    match (op, status.as_str()) {
        ("revise", "awaiting_approval" | "stale") => {
            let intent = match &input.intent {
                Some(v) => v.clone(),
                None => follow_up(run, input.user_text.as_deref().ok_or_else(invalid)?)?,
            };
            if intent["kind"] != run.payload["intent"]["kind"] {
                return Err(invalid());
            }
            propose(tx, run, intent, false, now)
        }
        ("apply", "awaiting_approval") => commit(tx, run, now),
        ("undoPreview", "applied" | "undo_preview") => {
            let p = reverse(tx, run, now, false)?;
            run.revision += 1;
            run.expires = Some(now + 900_000);
            run.digest = seal(run, &p, "undo");
            run.payload["preview"] = p;
            run.checkpoint(tx, "undo_preview", now)
        }
        ("undo", "undo_preview") => {
            let p = reverse(tx, run, now, false)?;
            if p != run.payload["preview"] || blocked(&p) || seal(run, &p, "undo") != run.digest {
                return Err(err("undo_conflict"));
            }
            let delta = reverse(tx, run, now, true)?;
            if blocked(&delta) {
                return Err(err("undo_conflict"));
            }
            run.record(tx, "undo", &delta, now)?;
            run.expires = None;
            run.checkpoint(tx, "undone", now)
        }
        _ => Err(err("approval_required")),
    }
}
