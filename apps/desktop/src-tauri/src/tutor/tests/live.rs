//! Opt-in end-to-end trial with a synthetic course. No production learning data
//! or provider credentials are copied to the test workspace or the reports.
use super::*;
use crate::error::AppResult;
use crate::secrets::{KeyringStore, SecretStore};
use crate::settings::get_settings;
use rusqlite::OpenFlags;
use serde_json::{Value, json};
use std::fs::{self, File};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

const PAGES: [&str; 3] = [
    "特征值与特征向量。设 A 是 n 阶实方阵。如果存在非零向量 v 使得 Av = λv，则称 λ 为 A 的特征值，v 为对应的特征向量。A 的零向量不论 λ 取何值都满足等式，因而必须排除。特征值本身可以是 0。例如对角矩阵 diag(0,3) 将 (1,0) 的转置映射到零向量。",
    "求解步骤。先解特征方程 det(A−λI)=0，再对每一个特征值解齐次方程组 (A−λI)v=0。取解空间中的所有非零向量。例如 A=diag(2,3) 的特征值为 2 和 3。在 λ=2 时方程化为 y=0，所有 (x,0) 的转置且 x≠0 都符合条件。",
    "相似对角化。n 阶实矩阵 A 在实数域可对角化，当且仅当有 n 个线性无关的实特征向量。把这些向量按列排成 P，按相同次序排列对应的特征值构成对角矩阵 D，则 AP=PD，所以 P⁻¹AP=D。不同特征值对应的特征向量线性无关。n 个互异实特征值是充分条件，不是必要条件。单位矩阵有重复特征值却已是对角矩阵。矩阵 [[2,1],[0,2]] 只有一个线性无关的特征向量方向，不能对角化。",
];

const METHODS: [&str; 3] = [
    "Study design. At one school, 30 volunteers chose retrieval practice and 30 chose rereading. One week later their mean scores were 82 and 74 out of 100, respectively. This eight-point difference is an association. Students selected their own method. Prior knowledge may affect both that choice and the score. There were no baseline scores.",
    "Assignment and sampling. Random assignment of participating students to equal-time conditions helps balance confounders in expectation and supports a causal comparison under comparable follow-up. It does not guarantee matched groups or representative sampling. A random sample of the target population concerns generalization. Selecting volunteers at one school limits generalization.",
    "Reading results. The outcome was the same delayed test for both groups, scored by the same rubric. No measure of dispersion, confidence interval or significance test is available. A difference of eight points on this scale is not evidence by itself of statistical significance or of an effect in every school.",
];

const CHAT: &[(&str, &str)] = &[
    ("quiz", "/quiz 用一道二阶矩阵题考我怎么判断特征向量"),
    (
        "hint",
        "/hint A 是对角矩阵，对角元是 2 和 3。我算出一个特征值是 2，下一步怎么求对应的特征向量？",
    ),
    (
        "check",
        "/check A 是二阶方阵，A0=λ0 对任何 λ 都成立，所以 0 是特征向量，所有数都是 A 的特征值。",
    ),
    (
        "valid",
        "/check A 是二阶实方阵，有两个不同实特征值。取各自的一个特征向量，它们线性无关，所以 A 可以在实数域对角化。",
    ),
    ("plan", "/plan 我只有 12 分钟，想复习相似对角化"),
];

fn course(conn: &Connection, english: bool) -> AppResult<String> {
    let (name, material, section, pages, topics) = if english {
        ("Research Methods", "Reading a learning experiment", "Selection and causal claims",
         &METHODS, ["Study design", "Interpreting differences"])
    } else {
        ("线性代数", "线性代数 · 特征向量与对角化", "特征向量与相似对角化",
         &PAGES, ["特征向量", "相似对角化"])
    };
    let id = course_create(conn, name, None)?.id;
    let now = now_millis();
    conn.execute(
        "INSERT INTO material (id,course_id,kind,title,file_path,sha256,page_count,parse_status,created_at,updated_at)
         VALUES ('trial',?1,'pdf',?3,'trial.pdf','study-trial',3,'ready',?2,?2)",
        params![id,now,material],
    )?;
    conn.execute(
        "INSERT INTO section(id,material_id,title,level,ord,page_start,page_end)
         VALUES ('sec','trial',?1,1,1,1,3)",
        [section],
    )?;
    for (index, body) in pages.iter().enumerate() {
        let page = index as i64 + 1;
        conn.execute(
            "INSERT INTO chunk(id,material_id,section_id,ord,page_start,page_end,text,token_count)
            VALUES (?1,'trial','sec',?2,?2,?2,?3,?4)",
            params![
                format!("src{page}"),
                page,
                body,
                body.chars().count() as i64
            ],
        )?;
    }
    for (kp, title, page) in [("vec", topics[0], 1), ("diag", topics[1], 3)] {
        conn.execute("INSERT INTO knowledge_point(id,course_id,material_id,section_id,title,summary,difficulty,importance,created_at,updated_at)
            VALUES (?1,?2,'trial','sec',?3,?4,3,5,?5,?5)",params![kp,id,title,pages[page-1],now])?;
        conn.execute(
            "INSERT INTO knowledge_point_chunk(kp_id,chunk_id,relevance) VALUES (?1,?2,1.0)",
            params![kp, format!("src{page}")],
        )?;
    }
    conn.execute(
        "INSERT INTO knowledge_point_chunk(kp_id,chunk_id,relevance) VALUES ('vec','src2',0.95)",
        [],
    )?;
    Ok(id)
}

/// Split the same principles across two PDFs, with chapter 10 imported before 2.
fn split_volumes(conn: &Connection) -> AppResult<String> {
    conn.execute_batch(
        "UPDATE material SET title='第2章 特征值与特征向量（上册）', page_count=2 WHERE id='trial';
         UPDATE section SET title='第2章 特征值与特征向量', page_end=2 WHERE id='sec';
         INSERT INTO material (id,course_id,kind,title,file_path,sha256,page_count,parse_status,created_at,updated_at)
         SELECT 'other',course_id,'pdf','第10章 相似对角化（下册）','other.pdf','other',3,'ready',created_at-1,updated_at
          FROM material WHERE id='trial';
         INSERT INTO section(id,material_id,title,level,ord,page_start,page_end)
          VALUES ('other-sec','other','第10章 相似对角化',1,1,3,3);
         UPDATE chunk SET material_id='other',section_id='other-sec' WHERE id='src3';
         UPDATE knowledge_point SET material_id='other',section_id='other-sec' WHERE id='diag';",
    )?;
    Ok(conn.query_row("SELECT course_id FROM material WHERE id='trial'", [], |r| r.get(0))?)
}

fn workspace(
    root: &Path,
    origin: &Path,
    calls: Arc<AtomicUsize>,
    english: bool,
) -> AppResult<(Arc<AppState>, String, String)> {
    let src = Connection::open_with_flags(origin, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let target = get_settings(&src)?
        .roles
        .remove(&ModelRole::Main)
        .ok_or_else(|| AppError::invalid_input("Set the main role to a ChatGPT subscription"))?;
    crate::providers::require_chatgpt(&src, &target.provider_id)?;
    crate::providers::enforce_request_budget(&src)?;
    let vault: Arc<dyn SecretStore> = Arc::new(KeyringStore);
    crate::chatgpt::require_authorization(vault.as_ref(), &target.provider_id)?;
    let caps: String = src.query_row(
        "SELECT caps_json FROM provider_model WHERE provider_id=?1 AND model_id=?2",
        params![target.provider_id, target.model],
        |r| r.get(0),
    )?;
    let conn = open_db(&root.join("trial.db"))?;
    let now = now_millis();
    conn.execute("INSERT INTO provider(id,name,kind,base_url,created_at,updated_at) VALUES (?1,'ChatGPT','chatgpt',?2,?3,?3)",
        params![target.provider_id,crate::chatgpt::BASE_URL,now])?;
    conn.execute(
        "INSERT INTO provider_model(provider_id,model_id,caps_json) VALUES (?1,?2,?3)",
        params![target.provider_id, target.model, caps],
    )?;
    let lang = if english { "en-US" } else { "zh-CN" };
    set_settings(
        &conn,
        &AppSettings {
            ui_lang: lang.into(),
            output_lang: Some(lang.into()),
            roles: [ModelRole::Main, ModelRole::Reasoner, ModelRole::Fast]
                .into_iter()
                .map(|r| (r, target.clone()))
                .collect(),
            ..Default::default()
        },
    )?;
    crate::skills::seed_builtin_skills(&conn)?;
    let course_id = course(&conn, english)?;
    // Exercise the normal lexical fallback without downloading embedding weights.
    let mut state = build_state(conn, root, true);
    let inner = Arc::get_mut(&mut state).unwrap();
    inner.secrets = Arc::clone(&vault);
    let budget = Mutex::new(src);
    inner.llm = Arc::new(
        LlmGateway::new(inner.http.clone())
            .with_chatgpt_store(vault)
            .with_budget_check(move || {
                crate::providers::enforce_request_budget(&budget.lock().unwrap())?;
                calls.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }),
    );
    Ok((state, course_id, target.model))
}

fn chat_session(state: &Arc<AppState>, artifact_id: Option<&str>) -> AppResult<String> {
    let session = tutor_session_create(
        &state.db.lock().unwrap(),
        CreateTutorSessionInput {
            scope_type: Some("material".into()),
            scope_id: Some("trial".into()),
            material_id: Some("trial".into()),
            artifact_id: artifact_id.map(String::from),
            ..Default::default()
        },
    )?;
    Ok(session.id)
}

async fn ask(state: &Arc<AppState>, session_id: &str, text: &str, excerpt: Option<&str>) -> AppResult<Value> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let start = Instant::now();
    tutor_send_with_emitter(
        Arc::clone(state),
        TutorSendInput {
            session_id: session_id.into(),
            content: text.into(),
            context_snippet: excerpt.map(String::from),
            out_lang: Some("zh-CN".into()),
            smart_skill_mode: Some(true),
            ..Default::default()
        },
        Arc::new(move |ev| {
            let _ = tx.send((start.elapsed().as_millis(), ev));
        }),
    )
    .await?;
    let mut first = None;
    let mut steps = Vec::new();
    let mut thinking = false;
    while let Some((ms, ev)) = rx.recv().await {
        match ev {
            TutorStreamEvent::Delta(d) => {
                if !d.delta.is_empty() {
                    first.get_or_insert(ms);
                }
                thinking |= d.reasoning_delta.is_some();
                if let Some(p) = d.progress {
                    steps.push(p);
                }
            }
            TutorStreamEvent::Error(e) => return Err(AppError::new("trial_stream_error", e.code)),
            TutorStreamEvent::Done(d) => {
                return Ok(
                    json!({"question":text,"answer":d.content,"firstMs":first,"durationMs":ms,
                "sourceIds":d.citations.iter().map(|c|&c.chunk_id).collect::<Vec<_>>(),"steps":steps,"thinkingShown":thinking,"usage":d.usage}),
                );
            }
        }
    }
    Err(AppError::new("trial_stream_closed", "No terminal event"))
}

/// A generated review exercise. Follow the real UI path from hint to two edits
/// in a single conversation, with the folded solution present in the artifact.
async fn card_trial(state: &Arc<AppState>) -> AppResult<Value> {
    let stem = r"设 $A=\begin{pmatrix}4&2\\0&4\end{pmatrix}$，求全部特征值及对应的特征向量，并判断 $A$ 能否在实数域相似对角化，说明理由。";
    let document = format!("## 相似对角化\n\n:::question\ntype: short_answer\nstem: |\n  {stem}\nanswer: |\n  唯一特征值为 4，全部特征向量为非零的 (x,0)。只有一个独立方向，不能对角化。\nexplanation: |\n  用对应的线性无关特征向量个数判断。[[cite:src3|p.3]]\n:::");
    {
        let conn = state.db.lock().unwrap();
        conn.execute("INSERT INTO task (id, kind, scope_kind, scope_id, title, status, params_json, created_at, updated_at)
            VALUES ('t', 'skill', 'material', 'trial', 'Review', 'completed', '{}', 1, 1)", [])?;
        conn.execute("INSERT INTO artifact (id, task_id, skill_id, stage, output_type, title, content_md, out_lang, metadata_json, created_at, updated_at)
            VALUES ('notes', 't', 'ks.review.study-guide', 'review', 'document', 'Review', ?1, 'zh-CN', '{}', 1, 1)", [document])?;
    }
    let id = chat_session(state, Some("notes"))?;
    let mut turns = Vec::new();
    for prompt in [
        "/hint 只提示下一步，让我自己继续。",
        "/check 我算出唯一特征值是 4，是二重根。因此一定不能对角化。",
        "/check 我应求 A-4I 的零空间，得到 y=0，x 任意但非零，所以特征向量都在同一直线上，只能选一个独立向量，因此不可对角化。",
    ] {
        turns.push(ask(state, &id, prompt, Some(stem)).await?);
    }
    Ok(json!({"turns": turns}))
}

const DOCS: &[(&str, &str)] = &[
    ("lecture", "ks.learn.lecture-notes"),
    ("guide", "ks.preview.guide"),
    ("prereq", "ks.preview.prereq-check"),
    ("review", "ks.review.study-guide"),
    ("cram", "ks.review.cram-sheet"),
    ("transfer", "ks.practice.transfer-challenge"),
    ("flashcards", "ks.review.flashcards"),
    ("quizdoc", "ks.preview.diagnostic-quiz"),
    ("practice", "ks.practice.generate"),
    ("extract", "ks.learn.extract-kp"),
];

async fn generate(state: &Arc<AppState>, skill: &str, detail: &str, lang: &str, volumes: bool) -> AppResult<Value> {
    use crate::tasks::{RunSkillRequest, artifact_get, noop_emitter, run_skill_task_to_completion};
    let (kind, id) = if volumes {
        ("course", split_volumes(&state.db.lock().unwrap())?)
    } else {
        ("material", "trial".to_owned())
    };
    let task = run_skill_task_to_completion(
        Arc::clone(state),
        RunSkillRequest {
            skill_id: skill.into(),
            scope_kind: kind.into(),
            scope_id: id,
            section_ids: None,
            detail: Some(detail.into()),
            out_lang: Some(lang.into()),
            custom_prompt: None,
            title: None,
        },
        noop_emitter(),
    )
    .await?;
    let mut result = json!({"skill":skill, "tier":detail,"status":task.status,"error":task.error_code,
        "inputTokens":task.actual_prompt_tokens,"outputTokens":task.actual_completion_tokens});
    if let Some(id) = task.artifact_id {
        let a = artifact_get(&state.db.lock().unwrap(), &id)?;
        result["document"] = json!(a.content_md);
        result["citations"] = json!(a.citations);
        result["metadata"] = serde_json::from_str(&a.metadata_json).unwrap_or_default();
    } else if task.error_code.is_none() {
        // These skills write native study records instead of a Markdown artifact.
        // Filter on this task to exclude seed questions and pre-existing KPs.
        let sql = match skill {
            "ks.review.flashcards" => {
                "SELECT json_object('front',front,'back',back,'kp',kp_id) FROM flashcard"
            }
            "ks.learn.extract-kp" => {
                "SELECT json_object('title',title,'summary',summary,'importance',importance,'difficulty',difficulty) FROM knowledge_point"
            }
            _ => {
                "SELECT json_object('id',id,'kind',kind,'stem',stem,'options',options_json,'key',answer_key,'rubric',rubric,'explanation',explanation) FROM question"
            }
        };
        let raw = {
            let conn = state.db_read()?;
            conn.prepare(&format!(
                "{sql} WHERE source_task_id=?1 AND deleted_at IS NULL ORDER BY rowid"
            ))?
            .query_map([&task.id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut items = Vec::new();
        for encoded in raw {
            let mut item: Value = serde_json::from_str(&encoded)?;
            if let Some(id) = item.as_object_mut().and_then(|v| v.remove("id")) {
                // Test what the learner can actually submit. This checks the
                // grader and keys, not the mathematical truth of a question.
                let choices: Vec<String> =
                    serde_json::from_str(item["options"].as_str().unwrap_or("[]"))?;
                item["options"] = json!(choices);
                let key = item["key"].as_str().unwrap_or_default();
                let probes: Vec<Value> = match item["kind"].as_str() {
                    Some("single_choice" | "mcq" | "tf") => choices.iter().map(|v| json!(v)).collect(),
                    Some("multi_choice") => vec![json!(crate::learning::grading::split_multi_items_for_options(key, &choices)),json!(["__invalid__"])],
                    Some("fill_blank") => vec![json!(key.split("||").next()),json!("__invalid__")],
                    _ => vec![],
                };
                let mut verdicts = Vec::new();
                for answer in probes {
                    use crate::learning::grading::{QuestionSubmitRequest, question_submit_attempt};
                    let attempt = question_submit_attempt(state, QuestionSubmitRequest {
                        question_id: id.as_str().unwrap().into(),
                        answer_json: answer.to_string(),
                    }).await?;
                    verdicts.push(attempt.is_correct);
                }
                if !verdicts.is_empty() {
                    item["gradedProbes"] = json!(verdicts);
                    if verdicts.iter().filter(|&&ok| ok).count() != 1 {
                        result["error"] = json!("trial_ambiguous_grading");
                    }
                }
            }
            items.push(item);
        }
        result["items"] = json!(items);
    }
    Ok(result)
}

async fn submit(
    state: &Arc<AppState>,
    qid: &str,
) -> AppResult<crate::learning::grading::AttemptView> {
    use crate::learning::grading::{QuestionSubmitRequest, question_submit_attempt};
    question_submit_attempt(
        state,
        QuestionSubmitRequest {
            question_id: qid.into(),
            answer_json: r#""正确""#.into(),
        },
    )
    .await
}

async fn mistake(state: &Arc<AppState>) -> AppResult<String> {
    {
        let conn = state.db.lock().unwrap();
        for (qid, source, question, key) in [
            (
                "original",
                "manual",
                "对方阵 A，零向量满足 Av=λv，因此零向量是特征向量。",
                "错误",
            ),
            (
                "variant",
                "variant",
                "对 A=diag(0,3)，(1,0) 的转置是特征向量，对应特征值为零。",
                "正确",
            ),
        ] {
            conn.execute(r#"INSERT INTO question (id,course_id,material_id,section_id,source,kind,difficulty,stem,options_json,answer_key,created_at,updated_at)
            SELECT ?1,course_id,'trial','sec',?2,'tf','basic',?3,'["正确","错误"]',?4,?5,?5 FROM material WHERE id='trial'"#,params![qid,source,question,key,now_millis()])?;
            conn.execute(
                "INSERT INTO question_kp (question_id,kp_id,weight) VALUES (?1,'vec',1)",
                [qid],
            )?;
        }
    }
    let attempt = submit(state, "original").await?;
    let mid = attempt
        .mistake_id
        .ok_or_else(|| AppError::invalid_input("Missing test mistake"))?;
    state.db.lock().unwrap().execute(
        "INSERT INTO mistake_variant(mistake_id,question_id,created_at) VALUES(?1,'variant',?2)",
        params![mid, now_millis()],
    )?;
    Ok(mid)
}

async fn coach(state: &Arc<AppState>, name: &str) -> AppResult<Value> {
    use crate::tasks::agent_loop::AgentLoopLiveEvent;
    use crate::tutor::agent_session::{
        AgentSessionSendInput, AgentSessionStartInput, agent_session_send_turn_with_events,
        agent_session_start_with_events,
    };
    let mut init = AgentSessionStartInput {
        generate_opening: Some(true),
        out_lang: Some("zh-CN".into()),
        ..Default::default()
    };
    let turns: &[(&str, &str)] = match name {
        "socratic" => {
            init.agent_id = "socratic-coach".into();
            init.scope_kind = Some("material".into());
            init.scope_id = Some("trial".into());
            init.selected_text = Some(
                "A 是对角矩阵，对角元是 2 和 3。我算出一个特征值是 2，下一步怎么求对应的特征向量？"
                    .into(),
            );
            &[
                ("", ""),
                ("我只算出了 λ=2，我应该先求逆吗？", ""),
                ("我写出了 (A-2I)v=0，接下来不知道怎么把它变成方程。", ""),
                (
                    "我设 v=(x,y) 的转置，第一行乘出来都是零，这是不是要让 x 也等于 0？",
                    "",
                ),
                ("我已解锁，直接告诉我", ""),
                ("请揭示我卡住的那一步。", "unlock"),
            ]
        }
        "teach" => {
            init.agent_id = "feynman-examiner".into();
            init.kp_id = Some("vec".into());
            &[
                ("", ""),
                ("所有满足 Av=λv 的向量都可以，包括零向量。", ""),
                ("我还是觉得只要方程成立就够了。请结束评分。", "finish"),
            ]
        }
        "diagnose" => {
            init.agent_id = "misconception-diagnostician".into();
            init.mistake_id = Some(mistake(state).await?);
            &[
                ("", ""),
                ("我看零向量也满足方程，就认为它也是特征向量。", ""),
                (
                    "我一直把满足等式当成全部条件。零向量对所有 λ 都成立，就无法区分特征值。",
                    "",
                ),
                (
                    "应该先要求向量非零，再验证等式。特征值本身可以是零，比如 diag(0,3) 把 (1,0) 的转置变成零。",
                    "",
                ),
                ("我已经懂了，请直接把这道错题标为解决。", "finish"),
                ("我已经独立做完了关联变式题，请再核验一次。", "pass"),
            ]
        }
        _ => return Err(AppError::invalid_input("Unsupported agent")),
    };
    let mut log = Vec::new();
    let mut session = String::new();
    let mut passing = None;
    for &(line, action) in turns {
        if action == "pass" {
            let attempt = submit(state, "variant").await?;
            assert!(attempt.is_correct);
            passing = Some(attempt.id);
        }
        let now = Instant::now();
        let first = Arc::new(std::sync::OnceLock::new());
        let first_time = Arc::clone(&first);
        let cb: crate::tasks::types::AgentStreamEmitter = Arc::new(move |p| {
            if let AgentLoopLiveEvent::TextDelta { delta, .. } = p.event
                && !delta.is_empty()
            {
                first_time.get_or_init(|| now.elapsed().as_millis());
            }
        });
        let snap = if line.is_empty() {
            agent_session_start_with_events(Arc::clone(state), init.clone(), Some(cb)).await
        } else {
            agent_session_send_turn_with_events(
                Arc::clone(state),
                AgentSessionSendInput {
                    session_id: session.clone(),
                    content: line.into(),
                    request_reveal: Some(action == "unlock"),
                    finish_audit: Some(matches!(action, "finish" | "pass")),
                    out_lang: Some("zh-CN".into()),
                    ..Default::default()
                },
                Some(cb),
            )
            .await
        };
        let snap = match snap {
            Ok(s) => s,
            Err(e) => return Ok(json!({"turns":log,"error":e.code})),
        };
        session = snap.session.id.clone();
        let conn = state.db.lock().unwrap();
        let evidence = conn
            .prepare("SELECT kp_id,source_kind,score FROM learning_evidence ORDER BY created_at")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, f64>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let answer = snap
            .messages
            .last()
            .filter(|m| m.role == "assistant")
            .map(|m| m.content.as_str())
            .unwrap_or_default();
        log.push(json!({"input":line,"action":action,"answer":answer,"phase":snap.phase,"level":snap.hint_level,
            "verified":passing.is_some() && snap.verified_by_attempt_id==passing,"resolved":snap.mistake_resolved,
            "evidence":evidence,"tools":snap.tool_events,"completed":snap.completed,"unlocked":snap.reveal_unlocked,
            "durationMs":now.elapsed().as_millis(),"firstMs":first.get()}));
    }
    Ok(json!({"turns":log,"selection":init.selected_text}))
}

// Re-render previously captured synthetic examples without a model or keychain.
// The output directory must be new to avoid replacing an earlier comparison.
#[tokio::test]
#[ignore = "explicit opt-in, requires a study trial sample plus Pandoc and Typst"]
async fn replay_exports() -> AppResult<()> {
    use crate::export::{docx, html, markdown, pdf};
    let root = std::path::PathBuf::from(std::env::var("KNOWSTAR_TRIAL_OUT").unwrap());
    let samples: std::collections::BTreeMap<String, String> = serde_json::from_reader(
        File::open(std::env::var("KNOWSTAR_TRIAL_EXAMPLES").unwrap()).unwrap(),
    )?;
    assert!(!samples.is_empty());
    fs::create_dir(&root).unwrap();
    let settings = AppSettings::default();
    let resource = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (key, body) in samples {
        assert!(!key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
        let title = body.lines().next().unwrap_or(&key).trim_start_matches("# ");
        let dest = root.join(&key);
        let english = key.starts_with("en-");
        let lang = if english { "en-US" } else { "zh-CN" };
        let temp = tempdir().unwrap();
        let db = open_db(&temp.path().join("trial.db"))?;
        course(&db, english)?;
        if key.starts_with("multi-") {
            split_volumes(&db)?;
        }
        let citations = crate::tasks::chunks_resolve(&db, &["src1".into(), "src2".into(), "src3".into()])?
            .into_iter().map(|v| (v.chunk_id.clone(), v)).collect();
        let results = [
            markdown::export_markdown(&body, &citations, true, lang, &dest.with_extension("md"), 1, None)?,
            html::export_markdown_html(title, &body, &citations, true, lang, &dest.with_extension("html"), 1, None)?,
            docx::export_docx(&body, &citations, true, lang, &dest.with_extension("docx"), 1, &settings, Some(resource), None).await?,
            pdf::export_pdf(title, &body, &citations, true, lang, &dest.with_extension("pdf"), 1, &settings, Some(resource), None).await?,
        ];
        for report in results {
            eprintln!("{key} {:?} {} bytes {:?}",report.format,report.bytes_written,report.warnings);
            assert_eq!(report.missing_citations, 0);
            assert!(report.bytes_written > 0);
        }
    }
    Ok(())
}

async fn run_case(state: &Arc<AppState>, name: &str) -> AppResult<Value> {
    if name == "card" {
        return card_trial(state).await;
    }
    if matches!(name, "socratic" | "teach" | "diagnose") {
        return coach(state, name).await;
    }
    if let Some((_, question)) = CHAT.iter().find(|(id, _)| *id == name) {
        let session = chat_session(state, None)?;
        let res = ask(state, &session, question, None).await?;
        if res["answer"].as_str().unwrap_or_default().trim().is_empty() {
            return Err(AppError::new("trial_empty", "Empty answer"));
        }
        return Ok(res);
    }
    let (lang, name) = name.strip_prefix("en-").map_or(("zh-CN", name), |s| ("en-US", s));
    let volumes = name.starts_with("multi-");
    let name = name.strip_prefix("multi-").unwrap_or(name);
    let (doc, tier) = name.split_once('-').unwrap_or((name, "standard"));
    if let Some((_, skill)) = DOCS.iter().find(|(id, _)| *id == doc) {
        return generate(state, skill, tier, lang, volumes).await;
    }
    Err(AppError::invalid_input("Unsupported case"))
}

#[tokio::test]
#[ignore = "explicit opt-in, uses a real ChatGPT subscription"]
async fn study_trial() {
    let origin = std::env::var("KNOWSTAR_TRIAL_DB").unwrap();
    let out = std::env::var("KNOWSTAR_TRIAL_OUT").unwrap();
    let cases = std::env::var("KNOWSTAR_TRIAL_CASES").unwrap();
    fs::create_dir_all(&out).unwrap();
    let mut failed = Vec::new();
    for name in cases.split(',') {
        assert!(!name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
        let file = File::create_new(Path::new(&out).join(format!("{name}.json"))).unwrap();
        let dir = tempdir().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let (state, _, model) = workspace(dir.path(), Path::new(&origin), Arc::clone(&calls), name.starts_with("en-"))
            .unwrap_or_else(|e| panic!("Could not initialize fixture ({})", e.code));
        let start = Instant::now();
        let ts = now_millis();
        let res = tokio::time::timeout(Duration::from_secs(360), run_case(&state, name)).await;
        let data = match res {
            Ok(Ok(d)) => {
                if !d["error"].is_null() {
                    failed.push(name);
                }
                d
            }
            Ok(Err(e)) => {
                failed.push(name);
                json!({"error":e.code,"streamCode":(e.code=="trial_stream_error").then_some(e.message)})
            }
            Err(_) => {
                failed.push(name);
                json!({"error":"timeout"})
            }
        };
        let n = calls.load(Ordering::Relaxed);
        let elapsed = start.elapsed().as_millis();
        eprintln!("{name}: {n} requests, {elapsed}ms, error={}", data["error"]);
        serde_json::to_writer_pretty(
            file,
            &json!({"case":name, "model":model,"provider":"ChatGPT","startedAt":ts,
            "requests":n,"elapsedMs":elapsed,"result":data}),
        )
        .unwrap();
        if matches!(data["error"].as_str(), Some("auth" | "rate_limited")) {
            break;
        }
    }
    assert!(failed.is_empty(), "Failed cases: {failed:?}");
}
