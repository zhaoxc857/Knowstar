//! Review workflows with real imports, local job execution and a loopback provider.
use std::{
    collections::{HashMap, HashSet},
    ffi::{CStr, c_char, c_void},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use futures_util::future::BoxFuture;
use knowstar_lib::{
    db::open_db,
    db_pool::default_read_pool_size,
    error::{AppError, AppResult},
    export::{ExportArtifactRequest, ExportFormat, export_artifact},
    learning::review_api::{
        self as cards, GuideCardState, ReviewAttemptEventReq, ReviewGradeApplyReq,
        ReviewGradeQuoteReq, ReviewGuideStateReq,
    },
    materials::bundle::{BundleReq, bundle_create},
    materials::review_prepare::{
        ApplyReq, PrepareItem, PrepareReq, prepare_apply, prepare_estimate,
    },
    materials::{course_create, import::import_material, material_rename},
    review_contract::{ReviewDraft, ReviewQuote, ReviewStart},
    sidecar::{
        DocTree, EmbedParams, EmbedResponse, ParseParams, SidecarClient, SidecarInfo,
        SidecarProgress,
    },
    state::AppState,
    tasks::{TaskView, artifact_get, noop_emitter, repo::get_task_view, review},
};
use rusqlite::{Connection, ffi, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use wiremock::{
    Mock, MockServer, Request, ResponseTemplate,
    matchers::{method, path},
};

use super::{
    BridgePatch,
    driver_m3::{configure_mock, openai_chat_json, setup_mock_with_window},
    fixture_str,
};

pub(super) fn handles(id: &str) -> bool {
    matches!(
        id,
        "T3-M3-11"
            | "T3-M3-12"
            | "T4-M3-12"
            | "T4-M3-13"
            | "T4-M3-14"
            | "T4-M3-15"
            | "T4-M3-16"
            | "T4-M3-17"
            | "T4-M3-18"
            | "T4-M3-19"
            | "T4-M3-20"
            | "T4-M3-21"
            | "T4-M3-22"
            | "T4-M3-23"
    )
}

// Only the embedding RPC is replaced. These PPTX fixtures must exercise the native importer.
pub(super) struct OfflineEmbeddings;

impl SidecarClient for OfflineEmbeddings {
    fn ping(&self) -> BoxFuture<'_, AppResult<SidecarInfo>> {
        Box::pin(async { Err(AppError::new("offline", "No sidecar available")) })
    }
    fn parse(
        &self,
        _: ParseParams,
        _: Option<mpsc::UnboundedSender<SidecarProgress>>,
    ) -> BoxFuture<'_, AppResult<DocTree>> {
        Box::pin(async { Err(AppError::new("offline", "Expected native PPTX import")) })
    }
    fn embed(&self, params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>> {
        Box::pin(async move {
            let mut v = vec![0.0; 1024];
            v[0] = 1.0;
            Ok(EmbedResponse {
                dim: v.len(),
                embeddings: vec![v; params.texts.len()],
            })
        })
    }
}

// rusqlite's optional hooks feature is disabled. Observe read authorizations, even
// for queries with an empty result, without adding a dependency or changing the app.
static PERSONAL_READS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn audit(
    _: *mut c_void,
    action: i32,
    table: *const c_char,
    _: *const c_char,
    _: *const c_char,
    _: *const c_char,
) -> i32 {
    if action == ffi::SQLITE_READ && !table.is_null() {
        // SAFETY: SQLite supplies a NUL-terminated table name valid for this
        // callback. No pointer escapes, no allocation, lock or panicking operation.
        let name = unsafe { CStr::from_ptr(table) }.to_bytes();
        let private = [
            "attempt",
            "mistake",
            "mistake_variant",
            "learning_evidence",
            "material_annotation",
            "learning_quick_note",
            "learning_quick_note_ref",
            "learning_quick_note_attachment",
            "review_card",
            "review_log",
            "tutor_session",
            "tutor_message",
            "agent_memories",
            "tutor_write_receipt",
            "paper_note",
        ];
        if private
            .iter()
            .any(|t| name.eq_ignore_ascii_case(t.as_bytes()))
        {
            PERSONAL_READS.fetch_add(1, Ordering::SeqCst);
        }
    }
    ffi::SQLITE_OK
}

fn observe(db: &Connection) -> rusqlite::Result<()> {
    // SAFETY: The connection guard is held during registration. Both the function
    // and counter are static for the lifetime of every connection, with no user data.
    let code =
        unsafe { ffi::sqlite3_set_authorizer(db.handle(), Some(audit), std::ptr::null_mut()) };
    assert_eq!(code, ffi::SQLITE_OK);
    PERSONAL_READS.store(0, Ordering::SeqCst);
    let _: String = db.query_row("SELECT id FROM attempt LIMIT 1", [], |r| r.get(0))?;
    assert!(
        PERSONAL_READS.swap(0, Ordering::SeqCst) > 0,
        "SQL audit missed its positive control"
    );
    Ok(())
}

fn seed_and_observe(state: &AppState, draft: &ReviewDraft) -> AppResult<usize> {
    seed_private(
        state,
        &draft.scope_id,
        &draft.parts[0].range.material_id,
        &draft.parts[1].range.material_id,
    )
}

fn seed_private(state: &AppState, course: &str, first: &str, second: &str) -> AppResult<usize> {
    {
        let db = state.db_write()?;
        db.execute(
            "INSERT INTO question(id,course_id,material_id,kind,stem,created_at,updated_at)
             VALUES('q',?1,?2,'short_answer','KS_POOL_00',1,1)",
            params![course, first],
        )?;
        db.execute_batch(
            r#"INSERT INTO attempt(id,question_id,answer_json,is_correct,created_at,updated_at)
               VALUES('a','q','"KS_ANSWER_01"',0,1,1);"#,
        )?;
        db.execute(
            "INSERT INTO mistake(id,course_id,question_id,attempt_id,stem,created_at,updated_at)
             VALUES('m',?1,'q','a','KS_ALPHA_MISTAKES',1,1)",
            [course],
        )?;
        db.execute(
            "INSERT INTO learning_quick_note(id,material_id,material_title_snapshot,material_sha256,
             course_id,course_title_snapshot,title,body_markdown,revision,created_at,updated_at)
             VALUES('n',?1,'beta','b1',?2,'数电','笔记','KS_BETA_NOTES',1,1,1)",
            params![second,course],
        )?;
    }
    observe_all(state)
}

fn observe_all(state: &AppState) -> AppResult<usize> {
    {
        let db = state.db_write()?;
        observe(&db)?;
    }
    state.init_read_pool(&state.data_dir.join("knowstar.db"))?;
    // Keep all guards to prevent checking the same idle connection multiple times.
    let readers = (0..default_read_pool_size())
        .map(|_| state.db_read())
        .collect::<AppResult<Vec<_>>>()?;
    for db in &readers {
        observe(db)?;
    }
    Ok(1 + readers.len())
}

fn input(req: &Request) -> Value {
    let body: Value = req.body_json().expect("OpenAI JSON");
    assert!(matches!(
        body["model"].as_str(),
        Some("mock-main" | BATCH_MODEL)
    ));
    let last = body["messages"].as_array().unwrap().last().unwrap();
    serde_json::from_str(last["content"].as_str().unwrap()).expect("review request")
}

fn ids(facts: &Value) -> Vec<&Value> {
    facts
        .as_array()
        .unwrap()
        .iter()
        .map(|f| &f["factId"])
        .collect()
}

fn guide_reply(ask: &Value, fault: &str) -> Value {
    match ask["kind"].as_str().unwrap() {
        "analysis" => {
            let mut units = ask["units"]
                .as_array()
                .unwrap()
                .iter()
                .map(|u| {
                    let text = u["text"].as_str().unwrap();
                    let claim = if text.contains("KS_A08") {
                        "格雷码排列保证相邻格只差一位。"
                    } else if text.contains("KS_A10") {
                        "矩形圈组不能斜连。"
                    } else if text.contains("KS_B14") {
                        "跨边界例题中同一行首尾相邻。"
                    } else {
                        "按真值表逐格核对。"
                    };
                    let quote: String = text.trim().chars().take(16).collect();
                    json!({"sliceId":u["sliceId"],"facts":[{"topic":"卡诺图","condition":"",
                     "aliases":[],"claim":claim,"quote":quote}],"nonContentReason":null})
                })
                .collect::<Vec<_>>();
            match fault {
                "missing" => {
                    units.pop();
                }
                "duplicate" => units.push(units[0].clone()),
                _ => {}
            }
            json!({"units":units})
        }
        "overview" => json!({"topics":[{"topic":"卡诺图","groups":[
            {"condition":"","factIds":ids(&ask["facts"])}
        ]}]}),
        "compose" => {
            let mut blocks = Vec::new();
            for group in ask["groups"].as_array().unwrap() {
                let facts = &group["facts"];
                let body = facts
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|f| f["claim"].as_str().unwrap())
                    .collect::<String>();
                blocks.push(json!({"origin":"source","body":body,"factIds":ids(facts)}));
                blocks.push(
                    json!({"origin":"supplement","body":"补充练习：尝试交换行列。","factIds":[]}),
                );
            }
            json!({"blocks": blocks})
        }
        kind => panic!("Unexpected request kind {kind}"),
    }
}

fn response(req: &Request, fault: &str) -> ResponseTemplate {
    let result = guide_reply(&input(req), fault);
    let mut envelope = openai_chat_json(&result.to_string());
    if fault == "truncated" {
        // Even syntactically valid JSON must be rejected on provider truncation.
        envelope["choices"][0]["finish_reason"] = json!("length");
    }
    ResponseTemplate::new(200).set_body_json(envelope)
}

fn inspect(posts: &[Request], expected: &Value) -> (Vec<Value>, Vec<String>) {
    let mut forbidden = Vec::new();
    let mut receipts = Vec::new();
    for post in posts {
        assert_eq!(post.method.as_str(), "POST");
        assert_eq!(post.url.path(), "/chat/completions");
        let raw = std::str::from_utf8(&post.body).unwrap();
        for token in expected["forbiddenTokens"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .chain([
                "image_url",
                "data:image",
                "file://",
                "knowstar.db",
                ".pptx",
                "sk-driver-m3",
                ":\\\\",
                "/Users/",
                "/home/",
            ])
        {
            if raw.contains(token) {
                forbidden.push(token.to_owned());
            }
        }
        let payload = input(post);
        let slices = payload["units"].as_array().into_iter().flatten().map(|u| {
            let text = u["text"].as_str().unwrap();
            json!({"sliceId":u["sliceId"],"sha256":format!("{:x}", Sha256::digest(text.as_bytes()))})
        }).collect::<Vec<_>>();
        let body: Value = post.body_json().unwrap();
        receipts.push(json!({"kind":payload["kind"],"slices":slices,"model":body["model"]}));
    }
    (receipts, forbidden)
}

pub(super) async fn run(
    id: &str,
    state: &Arc<AppState>,
    fixtures: &HashMap<String, PathBuf>,
    patch: &mut BridgePatch,
) -> Result<(), Box<dyn std::error::Error>> {
    if matches!(
        id,
        "T4-M3-19" | "T4-M3-20" | "T4-M3-21" | "T4-M3-22" | "T4-M3-23"
    ) {
        return calendar(id, state, fixtures, patch).await;
    }
    if matches!(id, "T4-M3-13" | "T3-M3-12") {
        return batch(id, state, fixtures, patch).await;
    }
    if id == "T4-M3-14" {
        return prepare(state, fixtures, patch).await;
    }
    // Force real batching in the engine. The number of markers in a slide
    // does not tell us how many distinct slices reached the provider.
    let learning = matches!(id, "T4-M3-15" | "T4-M3-17" | "T4-M3-18");
    let server = setup_mock_with_window(
        state,
        if learning || id == "T4-M3-16" {
            64_000
        } else {
            1920
        },
    )
    .await;
    let expected: Value =
        serde_json::from_slice(&std::fs::read(fixture_str(fixtures, "expected")?)?)?;
    let fault = fixture_str(fixtures, "fault").unwrap_or_default();
    if !learning && id != "T4-M3-16" {
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(move |req: &Request| response(req, &fault))
            .mount(&server)
            .await;
    }
    let course = {
        let db = state.db_write()?;
        course_create(&db, "数电", None)?
    };
    let mut draft: ReviewDraft = serde_json::from_str(include_str!(
        "../../../../../../apps/desktop/src/lib/review-fixtures/draft.json"
    ))?;
    draft.scope_id = course.id.clone();
    if learning {
        draft.parts.truncate(1);
        draft.parts[0].range.end_page = 8;
    }
    for part in &mut draft.parts {
        let file = fixture_str(fixtures, &part.range.material_id)?;
        let mat =
            import_material(state, file, Some(course.id.clone()), Some(false), |_| {}).await?;
        {
            // The importer derives a title from the first slide. Give it a distinct
            // file label so a page-one sentinel can never pass as a legitimate title.
            let mut db = state.db_write()?;
            material_rename(&mut db, &mat.id, &part.range.material_id)?;
        }
        part.range.material_id = mat.id;
        part.range.revision = state.db_read()?.query_row(
            "SELECT revision FROM rs_source WHERE material_id=?1 AND is_current=1",
            [&part.range.material_id],
            |r| r.get(0),
        )?;
    }
    if id == "T4-M3-18" {
        let index = fixture_str(fixtures, "fault")?.parse()?;
        return retests(state, patch, &server, &expected["practice"], draft, index).await;
    }
    if id == "T4-M3-17" {
        return stages(state, patch, &server, &expected["practice"], draft).await;
    }
    if learning {
        return grade(state, patch, &server, &expected, draft).await;
    }
    if id == "T4-M3-16" {
        return personal(state, patch, &server, &expected, draft).await;
    }
    let connections = seed_and_observe(state, &draft)?;
    let (quote, before, task) = generate(state, &server, &draft).await?;
    let requests = server.received_requests().await.unwrap();
    let (posts, forbidden) = inspect(&requests, &expected);
    let mut original_reads = 0;
    if let Some(id) = &task.artifact_id {
        let original = {
            let db = state.db_read()?;
            json!(artifact_get(&db, id)?)
        };
        let reopened = open_db(&state.data_dir.join("knowstar.db"))?;
        original_reads = PERSONAL_READS.load(Ordering::SeqCst);
        observe(&reopened)?;
        let restored = json!(artifact_get(&reopened, id)?);
        assert_eq!(original, restored);
        patch.artifacts = Some(vec![restored]);
        for (file, include_citations) in [("cited.md", true), ("plain.md", false)] {
            let result = export_artifact(
                state,
                ExportArtifactRequest {
                    artifact_ids: vec![id.clone()],
                    format: ExportFormat::Markdown,
                    output_path: state.data_dir.join(file).to_string_lossy().into_owned(),
                    include_citations,
                    title: None,
                },
            )
            .await?;
            assert_eq!(result.artifact_count, 1);
            assert_eq!(result.missing_citations, 0);
            assert!(result.bytes_written > 0);
        }
    }
    let after = server.received_requests().await.unwrap().len();
    patch.tasks = Some(vec![json!(task)]);
    patch.extra.insert(
        "review".into(),
        json!({
            "draft":draft, "quote":quote, "status":task.status,
            "preconfirmationRequests":before, "reopenRequests":after-requests.len(),
            "auditedConnections":connections + usize::from(task.artifact_id.is_some()),
            "personalReads": original_reads + PERSONAL_READS.load(Ordering::SeqCst),
            "posts":posts, "forbidden":forbidden,
        }),
    );
    Ok(())
}

fn history_records(state: &AppState, draft: &ReviewDraft) -> AppResult<usize> {
    let connections = seed_and_observe(state, draft)?;
    let db = state.db_write()?;
    let now = knowstar_lib::db::now_millis();
    let a = &draft.parts[0].range.material_id;
    let b = &draft.parts[1].range.material_id;
    db.execute("UPDATE question SET section_id=(SELECT id FROM section WHERE material_id=?1 AND page_start=8 AND page_end=8 LIMIT 1) WHERE id='q'",[a])?;
    db.execute(
        "UPDATE mistake SET created_at=?1,updated_at=?1,notes='KS_ANSWER_01' WHERE id='m'",
        [now],
    )?;
    // Hidden physical slide 2 makes visible slide 14 reader page 13.
    for (name, material, page) in [
        ("KS_ALPHA_NOTES", a, 8),
        ("KS_BETA_NOTES", b, 13),
        ("KS_OUTSIDE_NOTE", b, 12),
    ] {
        db.execute("INSERT INTO material_annotation(id,material_id,page,kind,note_text,created_at,updated_at)
            VALUES(?1,?2,?3,'note',?1,?4,?4)",params![name,material,page,now])?;
    }
    db.execute("UPDATE learning_quick_note SET body_markdown='KS_QUICK_NOTE_WHOLE',updated_at=?1 WHERE id='n'",[now])?;
    for (name, mat, page) in [
        ("KS_BETA_MISTAKES", b, 13),
        ("KS_OUTSIDE_MISTAKE", a, 11),
        ("KS_UNMAPPED_MISTAKE", a, -1),
    ] {
        db.execute("INSERT INTO question(id,course_id,material_id,section_id,kind,stem,created_at,updated_at)
            VALUES(?1,?2,?3,(SELECT id FROM section WHERE material_id=?3 AND page_start=?4 AND page_end=?4 LIMIT 1),'short_answer',?1,?5,?5)",
            params![name,draft.scope_id,mat,page,now])?;
        db.execute("INSERT INTO mistake(id,course_id,question_id,stem,created_at,updated_at) VALUES(?1,?2,?1,?1,?3,?3)",
            params![name,draft.scope_id,now])?;
    }
    PERSONAL_READS.store(0, Ordering::SeqCst);
    Ok(connections)
}

async fn personal(
    state: &Arc<AppState>,
    patch: &mut BridgePatch,
    server: &MockServer,
    expected: &Value,
    mut draft: ReviewDraft,
) -> Result<(), Box<dyn std::error::Error>> {
    let connections = history_records(state, &draft)?;
    let fails = AtomicUsize::new(0);
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(move |r: &Request| match input(r)["kind"].as_str() {
            Some("personal_notes") if fails.fetch_add(1, Ordering::SeqCst) == 0 => {
                reply(&json!({}))
            }
            Some("personal_notes" | "personal_mistakes") => {
                reply(&json!({"basis":"记录归纳","supplement":"补充建议"}))
            }
            _ => response(r, ""),
        })
        .mount(server)
        .await;
    let (quote, before, general) = generate(state, server, &draft).await?;
    let base = general.artifact_id.as_deref().unwrap();
    let detail = |id: &str| -> AppResult<Value> {
        let db = state.db_read()?;
        Ok(json!(artifact_get(&db, id)?))
    };
    let mut saved = vec![detail(base)?];
    let general_reads = PERSONAL_READS.load(Ordering::SeqCst);
    let posts = server.received_requests().await.unwrap();
    let (common, forbidden) = inspect(&posts, expected);
    assert!(forbidden.is_empty(), "{forbidden:?}");
    let mut rounds = vec![json!({"quote":quote,"before":before,"task":general})];
    let history = &expected["history"];
    for key in ["alphaOnly", "mixed"] {
        let mut selections = history["cases"][key]["selections"].clone();
        for item in selections.as_array_mut().unwrap() {
            let range = &mut item["ranges"][0];
            let part = &draft.parts[usize::from(range["materialId"] == "beta")];
            assert_eq!(range["startPage"], part.range.start_page);
            assert_eq!(range["endPage"], part.range.end_page);
            *range = json!(part.range);
        }
        draft.personal = Some(serde_json::from_value(
            json!({"baseArtifactId":base,"selections":selections}),
        )?);
        let (quote, before, task) = generate(state, server, &draft).await?;
        rounds.push(json!({"quote":quote,"before":before,"task":task}));
        let done = if key == "mixed" {
            assert_eq!(detail(base)?, saved[0]);
            let count = server.received_requests().await.unwrap().len();
            let step = {
                let db = state.db_read()?;
                knowstar_lib::tasks::repo::task_get(&db, &task.id)?
                    .steps
                    .into_iter()
                    .find(|s| s.status.as_str() == "failed")
                    .unwrap()
            };
            assert_eq!(step.step_kind, history["fault"]["kind"].as_str().unwrap());
            assert_eq!(step.error_code.as_deref(), Some("review_usage_uncertain"));
            assert!(
                knowstar_lib::tasks::retry_failed_task_to_completion(
                    state.clone(),
                    task.id.clone(),
                    noop_emitter()
                )
                .await
                .is_err()
            );
            assert_eq!(count, server.received_requests().await.unwrap().len());
            review::retry_uncertain(
                state.clone(),
                task.id.clone(),
                step.id,
                step.attempts,
                noop_emitter(),
            )
            .await?;
            let done = wait_for_job(state, task.id).await?;
            rounds.push(json!({"before":count,"task":done}));
            done
        } else {
            task
        };
        saved.push(detail(done.artifact_id.as_deref().unwrap())?);
    }
    let requests = server.received_requests().await.unwrap();
    let bodies = requests[posts.len()..]
        .iter()
        .map(|r| r.body_json::<Value>().unwrap())
        .collect::<Vec<_>>();
    {
        let db = state.db_write()?;
        db.execute("INSERT INTO attempt(id,question_id,answer_json,is_correct,created_at,updated_at) VALUES('later','KS_BETA_MISTAKES',?1,1,?2,?2)",
            params![history["afterPublish"]["token"].to_string(),knowstar_lib::db::now_millis()])?;
    }
    let reopened = open_db(&state.data_dir.join("knowstar.db"))?;
    for orig in &saved {
        assert_eq!(
            *orig,
            json!(artifact_get(
                &reopened,
                orig["summary"]["id"].as_str().unwrap()
            )?)
        );
    }
    assert_eq!(
        requests.len(),
        server.received_requests().await.unwrap().len()
    );
    patch.artifacts = Some(saved);
    patch.extra.insert("history".into(),json!({"connections":connections,"generalReads":general_reads,"common":common,"rounds":rounds,"bodies":bodies}));
    Ok(())
}

fn reply(value: &Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(openai_chat_json(&value.to_string()))
}

fn question(seed: &Value, fact: &Value) -> Value {
    json!({"factId":fact,"kind":"short_answer","difficulty":"basic","stem":seed["stem"],
           "options":[],"answer_key":seed["answerKey"],"rubric":"定位准确，理由完整。","explanation":null})
}

async fn publish_cards(
    state: &Arc<AppState>,
    server: &MockServer,
    draft: &ReviewDraft,
    seeds: Vec<Value>,
    reserve: Option<Value>,
) -> Result<(Value, Vec<GuideCardState>), Box<dyn std::error::Error>> {
    let prepared = reserve.is_some();
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(move |req: &Request| {
            let ask = input(req);
            if ask["kind"] == "retest" {
                let seed = reserve.as_ref().expect("retest consent");
                return reply(&json!({"questions":[question(seed,&ask["fact"]["factId"])]}));
            }
            let mut result = guide_reply(&ask, "");
            if ask["kind"] == "compose" {
                let fact = &ask["groups"][0]["facts"][0]["factId"];
                result["questions"] =
                    json!(seeds.iter().map(|s| question(s, fact)).collect::<Vec<_>>());
            }
            reply(&result)
        })
        .mount(server)
        .await;
    let (_, before, task) = generate(state, server, draft).await?;
    assert_eq!(before, 0);
    assert_eq!(json!(task.status), "completed", "{:?}", task.error_code);
    assert_eq!(
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| input(r)["kind"] == "retest")
            .count(),
        usize::from(prepared)
    );
    let id = task.artifact_id.unwrap();
    let artifact = {
        let db = state.db_read()?;
        json!(artifact_get(&db, &id)?)
    };
    let initial = cards::review_guide_state(
        state,
        ReviewGuideStateReq {
            artifact_id: Some(id),
            question_ids: None,
        },
    )?;
    server.reset().await;
    Ok((artifact, initial))
}

fn submit_card(
    state: &Arc<AppState>,
    artifact: &Value,
    card: &GuideCardState,
    seed: &Value,
) -> AppResult<GuideCardState> {
    let mut latest = card.clone();
    for event in seed["events"].as_array().unwrap() {
        let req = ReviewAttemptEventReq {
            question_id: card.question_id.clone(),
            artifact_id: Some(artifact["summary"]["id"].as_str().unwrap().into()),
            card_key: Some(card.card_key.clone()),
            session_id: seed["sessionId"].as_str().unwrap().into(),
            event_id: event["eventId"].as_str().unwrap().into(),
            kind: event["kind"].as_str().unwrap().into(),
            answer_json: (event["kind"] == "submit")
                .then(|| json!({"text":seed["answer"]}).to_string()),
            score: event["score"].as_f64(),
        };
        latest = cards::review_attempt_event(state, req.clone())?;
        assert_eq!(latest, cards::review_attempt_event(state, req)?);
    }
    Ok(latest)
}

fn progress(state: &AppState) -> AppResult<Value> {
    let db = state.db_read()?;
    let total: i64 = db.query_row("SELECT count(*) FROM attempt", [], |r| r.get(0))?;
    let mistakes = db
        .prepare("SELECT attempt_id FROM mistake WHERE status='open' ORDER BY created_at,rowid")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({"count":total,"mistakes":mistakes}))
}

// The driver has no production clock override. Move only the fixture's original
// submission and its ordered events; regrading and the unseen variant run live.
fn age_submission(state: &AppState, session: &str, at: i64) -> AppResult<()> {
    let mut db = state.db_write()?;
    let tx = db.transaction()?;
    assert_eq!(tx.execute("UPDATE attempt SET created_at=?1, updated_at=?1 WHERE id=(SELECT attempt_id FROM rs_card_session WHERE id=?2)",params![at,session])?,1);
    assert_eq!(
        tx.execute(
            "UPDATE rs_card_session SET submitted_at=?1,created_at=?1,updated_at=?1 WHERE id=?2",
            params![at, session]
        )?,
        1
    );
    assert!(
        tx.execute(
            "UPDATE rs_card_event SET created_at=?1 WHERE session_id=?2",
            params![at, session]
        )? > 0
    );
    tx.commit()?;
    Ok(())
}

fn scope_for(
    state: &AppState,
    draft: &ReviewDraft,
    card: &GuideCardState,
) -> AppResult<cards::ReviewStagesReq> {
    let kp: String = state.db_read()?.query_row(
        "SELECT kp_id FROM question_kp WHERE question_id=?1",
        [&card.question_id],
        |r| r.get(0),
    )?;
    Ok(cards::ReviewStagesReq {
        course_id: draft.scope_id.clone(),
        kp_ids: vec![kp],
        material_id: Some(draft.parts[0].range.material_id.clone()),
        plan_id: None,
    })
}

async fn stages(
    state: &Arc<AppState>,
    patch: &mut BridgePatch,
    server: &MockServer,
    practice: &Value,
    mut draft: ReviewDraft,
) -> Result<(), Box<dyn std::error::Error>> {
    let seeds = &practice["submissions"];
    let (guide, initial) = publish_cards(
        state,
        server,
        &draft,
        vec![seeds[0].clone(), seeds[1].clone()],
        None,
    )
    .await?;
    let scope = scope_for(state, &draft, &initial[0])?;
    let read = || -> AppResult<Value> {
        let rows = cards::review_stages(state, scope.clone())?;
        let db = state.db_read()?;
        let graph = knowstar_lib::learning::knowledge_graph_get(&db, &draft.scope_id)?;
        let node = graph
            .nodes
            .into_iter()
            .find(|n| n.id == scope.kp_ids[0])
            .unwrap();
        Ok(json!({"rows":rows,"node":node}))
    };
    let helped = submit_card(state, &guide, &initial[1], &seeds[1])?;
    let mut timeline = vec![read()?];
    let first = submit_card(state, &guide, &initial[0], &seeds[0])?;
    let monday = knowstar_lib::db::now_millis()
        - (practice["observations"][2]["atMs"].as_i64().unwrap()
            - practice["startMs"].as_i64().unwrap());
    age_submission(state, "s2", monday - 1)?;
    age_submission(state, "s1", monday)?;
    timeline.push(read()?);
    draft.parts[0].style = knowstar_lib::review_contract::ReviewStyle::Exam;
    let (exam, same) = publish_cards(
        state,
        server,
        &draft,
        vec![practice["otherStyle"].clone()],
        None,
    )
    .await?;
    assert_eq!(same[0].question_id, first.question_id);
    let quote = cards::review_grade_quote(
        state,
        ReviewGradeQuoteReq {
            attempt_ids: vec![first.attempt_id.clone().unwrap()],
        },
    )?;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(|_: &Request| {
            reply(&json!({"is_correct":true,"score":0.95,"feedback":"准确"}))
        })
        .mount(server)
        .await;
    cards::review_grade_apply(
        state,
        ReviewGradeApplyReq {
            quote_id: quote.quote_id,
            attempt_ids: quote.attempt_ids,
        },
    )
    .await?;
    let posts = server.received_requests().await.unwrap();
    assert_eq!(posts.len(), 1);
    assert!(std::str::from_utf8(&posts[0].body)?.contains(seeds[0]["answer"].as_str().unwrap()));
    timeline.push(read()?);
    server.reset().await;
    draft.parts[0].style = knowstar_lib::review_contract::ReviewStyle::Cram;
    let variant = &practice["revision"];
    let (changed, unseen) =
        publish_cards(state, server, &draft, vec![variant.clone()], None).await?;
    assert_eq!(unseen[0].status, "new");
    let retained = submit_card(state, &changed, &unseen[0], variant)?;
    timeline.push(read()?);
    patch.artifacts = Some(vec![guide, exam, changed]);
    patch.extra.insert("stages".into(),json!({"scope":scope,"timeline":timeline,"monday":monday,"assisted":helped,"first":first,"same":same[0],"variant":retained}));
    Ok(())
}

fn seed_pool(
    state: &Arc<AppState>,
    scope: &cards::ReviewStagesReq,
    pool: &[Value],
) -> AppResult<()> {
    {
        let db = state.db_write()?;
        for item in pool {
            let id = item["questionId"].as_str().unwrap();
            assert_eq!(db.execute("INSERT INTO question(id,course_id,material_id,section_id,kind,difficulty,stem,options_json,answer_key,created_at,updated_at)
                SELECT ?1,course_id,material_id,section_id,'short_answer','basic',?2,'[]',?3,?4,?4 FROM knowledge_point WHERE id=?5",
                params![id,item["stem"].as_str(),item["answerKey"].as_str(),knowstar_lib::db::now_millis(),scope.kp_ids[0]])?,1);
            db.execute(
                "INSERT INTO question_kp(question_id,kp_id) VALUES(?1,?2)",
                params![id, scope.kp_ids[0]],
            )?;
        }
    }
    cards::review_attempt_event(
        state,
        ReviewAttemptEventReq {
            question_id: "pool-1".into(),
            session_id: "revealed".into(),
            event_id: "revealed".into(),
            kind: "reveal".into(),
            artifact_id: None,
            card_key: None,
            answer_json: None,
            score: None,
        },
    )?;
    Ok(())
}

fn public_bank(state: &AppState, course: &str) -> AppResult<Value> {
    use knowstar_lib::learning::{question_get, questions_list};
    let db = state.db_read()?;
    let questions = questions_list(&db, Some(course), None, None)?;
    let reserved = db
        .prepare("SELECT question_id FROM rs_retest WHERE status='reserved'")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for id in &reserved {
        assert!(!questions.iter().any(|q| q.id == *id));
        assert!(question_get(&db, id).is_err());
    }
    Ok(
        json!({"reserved":reserved,"public":questions.iter().map(|q|q.id.clone()).collect::<Vec<_>>() }),
    )
}

async fn check_coach(state: &Arc<AppState>, kp: &str, bank: &Value) {
    use knowstar_lib::{
        llm::ToolCall,
        tools::{ToolContext, ToolRegistry},
    };
    let registry = ToolRegistry::with_learning_tools();
    let ctx = ToolContext {
        state: state.clone(),
        scope_kind: "kp".into(),
        scope_id: kp.into(),
        session_id: None,
        task_id: None,
        agent_id: "socratic-coach".into(),
    };
    for question in bank["reserved"].as_array().unwrap() {
        for name in ["log_scaffolding_session", "queue_variant_drill"] {
            let args = json!({"kp_id":kp,"question_id":question,"score":0.5,"focus_concept":"卡诺图","hints_used":1});
            let call = ToolCall {
                id: "probe".into(),
                name: name.into(),
                arguments_json: args.to_string(),
            };
            let result = registry.dispatch_allowed(&[name.into()], &call, &ctx).await;
            assert_eq!(result.err().map(|e| e.code), Some("tool_access_denied"));
        }
    }
}

async fn retests(
    state: &Arc<AppState>,
    patch: &mut BridgePatch,
    server: &MockServer,
    practice: &Value,
    mut draft: ReviewDraft,
    index: usize,
) -> Result<(), Box<dyn std::error::Error>> {
    let case = &practice["retests"][index];
    let prepared = case["prepared"].as_bool().unwrap();
    let pool = practice["pool"].as_array().unwrap();
    draft.prepare_retests = prepared;
    let first = &practice["submissions"][0];
    let (guide, cards) = publish_cards(
        state,
        server,
        &draft,
        vec![first.clone()],
        prepared.then(|| pool[3].clone()),
    )
    .await?;
    let scope = scope_for(state, &draft, &cards[0])?;
    submit_card(state, &guide, &cards[0], first)?;
    let mut guides = vec![guide];
    if prepared {
        draft.parts[0].style = knowstar_lib::review_contract::ReviewStyle::Exam;
        let (next, copy) = publish_cards(
            state,
            server,
            &draft,
            vec![first.clone()],
            Some(pool[4].clone()),
        )
        .await?;
        assert_eq!(copy[0].question_id, cards[0].question_id);
        guides.push(next);
    }
    seed_pool(state, &scope, &pool[..if prepared { 2 } else { 3 }])?;
    let req = cards::ReviewRetestQuoteReq {
        course_id: scope.course_id.clone(),
        kp_id: scope.kp_ids[0].clone(),
        material_id: scope.material_id.clone(),
        plan_id: None,
        difficulty: Some("basic".into()),
        count: case["count"].as_u64().unwrap() as usize,
        existing_only: case["existingOnly"].as_bool(),
    };
    let before = public_bank(state, &scope.course_id)?;
    check_coach(state, &req.kp_id, &before).await;
    if prepared {
        let early = cards::review_retest_quote(state, req.clone())?;
        assert_eq!(early.available, 1);
        age_submission(
            state,
            "s1",
            knowstar_lib::db::now_millis() - 96 * 3600 * 1000,
        )?;
    }
    let quote = cards::review_retest_quote(state, req.clone())?;
    assert!(server.received_requests().await.unwrap().is_empty());
    Mock::given(method("POST")).and(path("/chat/completions")).respond_with(|_:&Request|reply(&json!({"questions":[{
        "kind":"short_answer","stem":"KS_TOP_UP 圈组时相邻条件是什么？","answerKey":"只改变一个变量。",
        "options":[],"rubric":"指出变量个数。","explanation":null
    }]}))).mount(server).await;
    let apply = cards::ReviewRetestApplyReq {
        quote_id: quote.quote_id.clone(),
    };
    let batch = cards::review_retest_apply(state, apply.clone()).await?;
    assert_eq!(batch, cards::review_retest_apply(state, apply).await?);
    let after = public_bank(state, &scope.course_id)?;
    check_coach(state, &req.kp_id, &after).await;
    let ids = guides
        .iter()
        .map(|g| g["summary"]["id"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    let exported = export_artifact(
        state,
        ExportArtifactRequest {
            artifact_ids: ids,
            format: ExportFormat::Markdown,
            output_path: state
                .data_dir
                .join("retests.md")
                .to_string_lossy()
                .into_owned(),
            include_citations: false,
            title: None,
        },
    )
    .await?;
    assert_eq!(exported.artifact_count as usize, guides.len());
    let launch = cards::ReviewRetestStartReq {
        batch_id: batch.batch_id.clone(),
    };
    let started = cards::review_retest_start(state, launch.clone())?;
    assert_eq!(started, cards::review_retest_start(state, launch)?);
    let calls = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(input)
        .collect::<Vec<_>>();
    patch.artifacts = Some(guides);
    patch.extra.insert("retests".into(),json!({"req":req,"before":before,"after":after,"quote":quote,"batch":batch,"started":started,"calls":calls}));
    Ok(())
}

async fn grade(
    state: &Arc<AppState>,
    patch: &mut BridgePatch,
    server: &MockServer,
    expected: &Value,
    draft: ReviewDraft,
) -> Result<(), Box<dyn std::error::Error>> {
    let seeds = expected["practice"]["submissions"].as_array().unwrap();
    let (artifact, initial) = publish_cards(state, server, &draft, seeds.clone(), None).await?;
    assert_eq!(initial.len(), 10);
    let mut attempts = Vec::new();
    for (card, seed) in initial.iter().zip(seeds) {
        let saved = submit_card(state, &artifact, card, seed)?;
        attempts.push(saved.attempt_id.unwrap());
    }
    let submitted = cards::review_guide_state(
        state,
        ReviewGuideStateReq {
            artifact_id: Some(artifact["summary"]["id"].as_str().unwrap().to_owned()),
            question_ids: None,
        },
    )?;
    let mut snapshots = vec![progress(state)?];
    let estimate =
        |attempt_ids| cards::review_grade_quote(state, ReviewGradeQuoteReq { attempt_ids });
    let chosen = vec![attempts[2].clone(), attempts[6].clone()];
    let first = estimate(chosen.clone())?;
    let rival = estimate(vec![chosen[0].clone()])?;
    let apply = |quote: &cards::GradeQuote| {
        cards::review_grade_apply(
            state,
            ReviewGradeApplyReq {
                quote_id: quote.quote_id.clone(),
                attempt_ids: quote.attempt_ids.clone(),
            },
        )
    };
    let errors = AtomicUsize::new(0);
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(move |req: &Request| {
            if req
                .body
                .windows(b"KS_ANSWER_07".len())
                .any(|s| s == b"KS_ANSWER_07")
                && errors.fetch_add(1, Ordering::SeqCst) == 0
            {
                return reply(&json!({"invalid":true}));
            }
            reply(&json!({"is_correct":true,"score":0.9,"feedback":"Good conclusion"}))
        })
        .mount(server)
        .await;
    assert!(server.received_requests().await.unwrap().is_empty());
    // Both quotes cover answer 3. Poll the pair first so the competitor observes its claim.
    let (items, competing) = tokio::join!(biased;apply(&first),apply(&rival));
    let items = items?;
    let competing = competing?;
    assert_eq!(items, apply(&first).await?);
    snapshots.push(progress(state)?);
    let cursor = server.received_requests().await.unwrap().len();
    let retry = estimate(vec![chosen[1].clone()])?;
    assert_eq!(cursor, server.received_requests().await.unwrap().len());
    let retried = apply(&retry).await?;
    assert_eq!(retried, apply(&retry).await?);
    snapshots.push(progress(state)?);
    let requests = server.received_requests().await.unwrap();
    let answers = requests
        .iter()
        .map(|r| {
            let raw = std::str::from_utf8(&r.body).unwrap();
            let found = seeds
                .iter()
                .filter(|s| raw.contains(s["answer"].as_str().unwrap()))
                .collect::<Vec<_>>();
            assert_eq!(found.len(), 1);
            assert!(raw.contains(found[0]["answerKey"].as_str().unwrap()));
            found[0]["answer"].clone()
        })
        .collect::<Vec<_>>();
    patch.artifacts = Some(vec![artifact]);
    patch.extra.insert(
        "grading".into(),
        json!({"initial":initial,"submitted":submitted,"attempts":attempts,
        "quotes":[first,retry],"results":[items,retried],"rival":competing,"snapshots":snapshots,
        "sentAnswers":[&answers[..cursor],&answers[cursor..]]}),
    );
    Ok(())
}

async fn generate(
    state: &Arc<AppState>,
    server: &MockServer,
    draft: &ReviewDraft,
) -> Result<(ReviewQuote, usize, TaskView), Box<dyn std::error::Error>> {
    let lease = state.begin_workspace_lease()?;
    let (quote, before, task_id): (_, _, String) = lease
        .scope(async {
            let quote = {
                let db = state.db_write()?;
                review::estimate(&db, state.secrets.as_ref(), draft)?
            };
            let before = server.received_requests().await.unwrap().len();
            let req = ReviewStart {
                request_id: uuid::Uuid::now_v7().to_string(),
                digest: quote.digest.clone(),
                quote_id: quote.quote_id.clone(),
            };
            let start = |req| review::start(Arc::clone(state), req, noop_emitter());
            let task = start(req.clone())?;
            assert_eq!(
                start(req.clone())?.id,
                task.id,
                "double confirmation must replay"
            );
            let changed = ReviewStart {
                digest: "0".repeat(64),
                ..req
            };
            assert_eq!(start(changed).unwrap_err().code, "review_request_conflict");
            Ok::<_, AppError>((quote, before, task.id))
        })
        .await?;
    Ok((quote, before, wait_for_job(state, task_id).await?))
}

async fn wait_for_job(
    state: &AppState,
    task_id: String,
) -> Result<TaskView, Box<dyn std::error::Error>> {
    let task = tokio::time::timeout(Duration::from_secs(90), async {
        while state.tasks.lock().unwrap().contains_key(&task_id) {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let db = state.db_read()?;
        get_task_view(&db, &task_id)
    })
    .await??;
    Ok(task)
}

// This synthetic ID matches the application's built-in price table. All HTTP
// goes to wiremock. The reported usage is from its fixed response envelope.
const BATCH_MODEL: &str = "mock-gpt-4.1-mini";

// B1 resolves physical pages from the same selection on both sides of the
// calendar mutation. Quotes are persisted separately from the read-only preview.
fn calendar_coverage(
    state: &AppState,
    db: &Connection,
) -> Result<Value, Box<dyn std::error::Error>> {
    let mut draft: ReviewDraft = serde_json::from_str(include_str!(
        "../../../../../../apps/desktop/src/lib/review-fixtures/draft.json"
    ))?;
    draft.parts.truncate(1);
    let range = &mut draft.parts[0].range;
    (range.material_id, range.revision) = db.query_row(
        "SELECT material_id,revision FROM rs_source WHERE is_current=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let quote = review::estimate(db, state.secrets.as_ref(), &draft)?;
    let raw: String = db.query_row(
        "SELECT manifest_json FROM rs_review_quote WHERE id=?1",
        [&quote.quote_id],
        |r| r.get(0),
    )?;
    let manifest: Value = serde_json::from_str(&raw)?;
    Ok(json!({"pages": manifest["pages"], "analysis": manifest["analysis"]}))
}

fn calendar_retest(db: &Connection, input: &Value, out: &mut Value) -> AppResult<()> {
    use knowstar_lib::learning::{
        home_today_tasks, plan_daily_task_update_status, plan_daily_tasks_list,
    };

    let key = input["first"].as_str().unwrap();
    let day = input["today"].as_str();
    out["linkedPlans"] = json!(db.query_row::<i64, _, _>(
        "SELECT COUNT(DISTINCT source_id) FROM rs_task_link WHERE occurrence_key=?1",
        [key],
        |r| r.get(0)
    )?);
    let snapshot = || -> AppResult<Value> {
        Ok(json!({
            "home":home_today_tasks(db,day)?,
            "daily":plan_daily_tasks_list(db,"daily")?,
            "sprint":plan_daily_tasks_list(db,"sprint")?,
            "attempts":db.query_row::<i64,_,_>("SELECT count(*) FROM attempt",[],|r|r.get(0))?,
            "logs":db.query_row::<i64,_,_>("SELECT count(*) FROM review_log",[],|r|r.get(0))?,
        }))
    };
    let start = snapshot()?;
    let sprint: String = db.query_row(
        "SELECT t.id FROM plan_daily_task t JOIN rs_task_slot s ON s.task_id=t.id
         WHERE t.plan_id='sprint' AND s.occurrence_key=?1 AND t.deleted_at IS NULL",
        [key],
        |r| r.get(0),
    )?;
    let mut checks = vec![];
    for (task, done) in [
        ("daily-first", true),
        (sprint.as_str(), true),
        (sprint.as_str(), false),
        ("daily-first", true),
    ] {
        let changed = plan_daily_task_update_status(db, task, done)?;
        checks.push(json!({"task":task,"done":done,"changed":changed,"snapshot":snapshot()?}));
    }
    out["start"] = start;
    out["checks"] = json!(checks);
    Ok(())
}

fn semester(state: &Arc<AppState>, input: &Value) -> Result<Value, Box<dyn std::error::Error>> {
    use knowstar_lib::learning::{
        course_mode::change_mode, home_today_tasks, plan_daily_task_update_status, plan_store,
        review_due_cards,
    };
    let mut out = json!({"events":[]});
    let now = input["now"].as_i64().unwrap();
    for req in input["events"].as_array().unwrap() {
        let card = cards::review_attempt_event(state, serde_json::from_value(req.clone())?)?;
        // The event API uses wall time but the plan uses a synthetic local noon.
        // Keep the recorded answers and help sequence visible to both clocks.
        if req["kind"] == "selfGrade" && knowstar_lib::db::now_millis() > now {
            age_submission(state, req["sessionId"].as_str().unwrap(), now - 1)?;
        }
        out["events"]
            .as_array_mut()
            .unwrap()
            .push(json!({"req":req,"card":card}));
    }
    let stage_req = json!({"courseId":"digital","kpIds":["kmap","timing"]});
    out["stages"] = json!(cards::review_stages(
        state,
        serde_json::from_value(stage_req.clone())?
    )?);
    out["stageReq"] = stage_req;
    let mut db = state.db_write()?;
    let scope = serde_json::from_value(input["scope"].clone())?;
    let day = input["day"].as_str().unwrap();
    if let Some(mut req) = input.get("modeRequest").cloned() {
        let initial = plan_store::state(&db, &scope, now)?;
        if req["version"].is_null() {
            req["version"] = json!(initial.version);
        }
        out["initial"] = json!(initial);
        out["modeRequest"] = req.clone();
        let typed: cards::ReviewCourseModeReq = serde_json::from_value(req)?;
        let before = db.total_changes();
        let result = change_mode(&mut db, typed, now);
        out["modeWrites"] = json!(db.total_changes() - before);
        match result {
            Ok(view) => out["modeResult"] = json!(view),
            Err(error) => out["modeError"] = json!({"code":error.code,"message":error.message}),
        }
    }
    if let Some(task) = input["complete"].as_str() {
        out["completed"] = json!(plan_daily_task_update_status(&db, task, true)?);
    }
    out["scope"] = input["scope"].clone();
    out["day"] = json!(day);
    out["state"] = json!(plan_store::state(&db, &scope, now)?);
    out["home"] = json!(home_today_tasks(&db, Some(day))?);
    out["summary"] = json!(knowstar_lib::home_summary::home_dashboard_summary_at(
        &db, now, None
    )?);
    out["manualCards"] = json!(review_due_cards(&db, Some("digital"), None, None, None)?);
    if input["switch"] == true {
        use knowstar_lib::backup::snapshot::{
            build_workspace_snapshot_zip, restore_workspace_from_zip_bytes,
        };
        let (zip, manifest) = build_workspace_snapshot_zip(&db, &state.data_dir, "q5-test", false)?;
        // Only restore into a fresh directory owned by this synthetic scenario.
        let root = state.data_dir.join("alternate");
        std::fs::create_dir(&root)?;
        let destination = root.join("t4_m3_23_data");
        std::fs::create_dir(&destination)?;
        let mut other = open_db(&destination.join("knowstar.db"))?;
        out["empty"] = json!(plan_store::state(&other, &scope, now)?);
        let result = restore_workspace_from_zip_bytes(&mut other, &destination, &zip, &[])?;
        assert_eq!(result.manifest, manifest);
        out["restoredFiles"] = json!(result.restored_files);
    }
    Ok(out)
}

async fn calendar(
    id: &str,
    state: &Arc<AppState>,
    fixtures: &HashMap<String, PathBuf>,
    patch: &mut BridgePatch,
) -> Result<(), Box<dyn std::error::Error>> {
    let input: Value = serde_json::from_slice(&std::fs::read(fixture_str(fixtures, "calendar")?)?)?;
    let phase = fixture_str(fixtures, "phase")?;
    let server = if phase == "seed" {
        setup_mock_with_window(state, 64_000).await
    } else {
        restore_provider(state).await?
    };
    let mut out = json!({});
    if phase == "seed" {
        let now = knowstar_lib::db::now_millis();
        for (course, file) in input["files"].as_object().unwrap() {
            state.db_write()?.execute(
                "INSERT INTO course(id,title,created_at,updated_at) VALUES(?1,?1,?2,?2)",
                params![course, now],
            )?;
            import_material(
                state,
                file.as_str().unwrap().to_string(),
                Some(course.clone()),
                Some(false),
                |_| {},
            )
            .await?;
        }
    } else if matches!(id, "T4-M3-22" | "T4-M3-23") {
        out = semester(state, &input)?;
    } else {
        let now = input["now"].as_i64().unwrap();
        if id == "T4-M3-19" && phase == "run" {
            for kind in ["hint", "submit", "selfGrade"] {
                let card = cards::review_attempt_event(
                    state,
                    ReviewAttemptEventReq {
                        question_id: "q0".into(),
                        artifact_id: None,
                        card_key: None,
                        session_id: "sprint-assisted".into(),
                        event_id: format!("assisted-{kind}"),
                        kind: kind.into(),
                        answer_json: (kind == "submit")
                            .then(|| json!({"text":"KS_CORRECT"}).to_string()),
                        score: (kind == "selfGrade").then_some(1.0),
                    },
                )?;
                assert!(card.assisted);
            }
            // Preserve the real hint, submission and grade. As in the semester
            // scenario, an evening test run must not postdate the noon plan.
            if knowstar_lib::db::now_millis() > now {
                age_submission(state, "sprint-assisted", now - 1)?;
            }
        }
        let mut db = state.db_write()?;
        use knowstar_lib::learning::plan_store;
        let scope = serde_json::from_value(input["scope"].clone())?;
        out["scope"] = input["scope"].clone();
        if phase == "restart" {
            out["state"] = json!(plan_store::state(&db, &scope, now)?);
        } else {
            if id == "T4-M3-19" {
                out["beforeCoverage"] = calendar_coverage(state, &db)?;
            }
            let before = db.total_changes();
            out["initial"] = json!(plan_store::state(&db, &scope, now)?);
            let mut draft = input["draft"].clone();
            draft["version"] = out["initial"]["version"].clone();
            out["draft"] = draft.clone();
            out["preview"] = json!(plan_store::preview(
                &db,
                &serde_json::from_value(draft.clone())?,
                now
            )?);
            if let Some(focused) = input.get("focused") {
                let mut focused = focused.clone();
                focused["version"] = out["initial"]["version"].clone();
                out["focusDraft"] = focused.clone();
                out["focused"] = json!(plan_store::preview(
                    &db,
                    &serde_json::from_value(focused)?,
                    now
                )?);
            }
            if let Some(cutoff) = input["cutoff"].as_i64() {
                let start = db.total_changes();
                let late_state = plan_store::state(&db, &scope, cutoff)?;
                let mut late = input["draft"].clone();
                late["version"] = json!(late_state.version);
                out["cutoffPreview"] = json!(plan_store::preview(
                    &db,
                    &serde_json::from_value(late)?,
                    cutoff
                )?);
                out["cutoffWrites"] = json!(db.total_changes() - start);
            }
            let mut digest = out["preview"]["digest"].clone();
            if let Some(alternate) = input.get("alternative") {
                draft = alternate.clone();
                draft["version"] = out["initial"]["version"].clone();
                out["alternative"] = draft.clone();
                out["changed"] = json!(plan_store::preview(
                    &db,
                    &serde_json::from_value(draft.clone())?,
                    now
                )?);
                digest = out["changed"]["digest"].clone();
            }
            out["previewWrites"] = json!(db.total_changes() - before);
            let request = json!({"draft": draft, "digest": digest});
            let apply = serde_json::from_value(request.clone())?;
            out["request"] = request;
            let result = plan_store::apply(&mut db, &apply, now)?;
            if input["conflict"] == true {
                out["conflictWrites"] = json!(db.total_changes() - before);
                out["conflictResult"] = json!(result);
            } else {
                out["published"] = json!(result);
                if id == "T4-M3-19" {
                    out["plannedMinutes"] = json!(db.query_row::<i64,_,_>(
                        "SELECT SUM(s.minutes) FROM plan_daily_task t JOIN rs_task_slot s ON t.id=s.task_id
                         WHERE t.plan_id='sprint' AND t.deleted_at IS NULL", [], |r| r.get(0))?);
                    out["afterCoverage"] = calendar_coverage(state, &db)?;
                } else if id == "T4-M3-20" {
                    calendar_retest(&db, &input, &mut out)?;
                }
            }
            out["state"] = json!(plan_store::state(&db, &scope, now)?);
        }
    }
    out["requests"] = json!(server.received_requests().await.unwrap().len());
    patch.extra.insert("calendar".into(), out);
    Ok(())
}

async fn restore_provider(state: &AppState) -> Result<MockServer, Box<dyn std::error::Error>> {
    let (id, url): (String, String) = state.db_read()?.query_row(
        "SELECT id, base_url FROM provider WHERE name='DriverM3Mock'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    // Keep the provider, settings, model and endpoint unchanged. Only the driver's
    // process-local secret store needs its synthetic key back after a restart.
    let port: u16 = url
        .strip_prefix("http://127.0.0.1:")
        .ok_or("not loopback")?
        .parse()?;
    let listener = std::net::TcpListener::bind(("127.0.0.1", port))?;
    let server = MockServer::builder().listener(listener).start().await;
    assert_eq!(url, server.uri());
    state.secrets.set(&id, "sk-driver-m3")?;
    Ok(server)
}

async fn batch(
    scenario: &str,
    state: &Arc<AppState>,
    fixtures: &HashMap<String, PathBuf>,
    patch: &mut BridgePatch,
) -> Result<(), Box<dyn std::error::Error>> {
    let retry_damaged = scenario == "T4-M3-13";
    let restart = !retry_damaged && fixture_str(fixtures, "phase")? == "warm";
    let server = if restart {
        restore_provider(state).await?
    } else {
        let server = MockServer::start().await;
        configure_mock(state, &server, 64_000, BATCH_MODEL, false);
        server
    };
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(|req: &Request| response(req, ""))
        .mount(&server)
        .await;
    let path = PathBuf::from(fixture_str(fixtures, "expected")?);
    let mut expected: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    let folder = path.parent().unwrap();
    let staging = tempfile::tempdir_in(&state.data_dir)?;
    let mut keys: Vec<String> = serde_json::from_value(expected["batch"]["keys"].clone())?;
    let damaged: HashMap<String, String> = if retry_damaged {
        serde_json::from_value(expected["batch"]["damaged"].clone())?
    } else {
        let size = fixture_str(fixtures, "size")?.parse::<usize>()?;
        assert!(matches!(size, 2 | 15));
        keys.truncate(size);
        HashMap::new()
    };
    let mut draft: ReviewDraft = serde_json::from_str(include_str!(
        "../../../../../../apps/desktop/src/lib/review-fixtures/draft.json"
    ))?;
    let mut part = draft.parts[0].clone();
    draft.parts.clear();
    let mut events = Vec::new();
    let mut rounds = Vec::new();
    let mut connections = 0;
    let mut cursor = 0;
    if restart {
        let db = state.db_read()?;
        let (raw, old_id): (String, String) = db.query_row(
            "SELECT json_extract(r.manifest_json,'$.draft'),v.artifact_id
             FROM rs_review_run r JOIN rs_review_version v USING(task_id)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        draft = serde_json::from_str(&raw)?;
        patch
            .extra
            .insert("original".into(), json!(artifact_get(&db, &old_id)?));
        drop(db);
        connections = observe_all(state)?;
    }
    for &retry in if retry_damaged {
        &[false, true][..]
    } else {
        &[false][..]
    } {
        let mut allowed = HashSet::<String>::new();
        for (index, key) in keys.iter().enumerate() {
            let spec = &expected["materials"][key];
            if retry || !damaged.contains_key(key) {
                for page in spec["pages"].as_array().unwrap() {
                    if page["state"] != "hidden" {
                        allowed.extend(serde_json::from_value::<Vec<String>>(
                            page["tokens"].clone(),
                        )?);
                    }
                }
            }
            if restart || (retry && !damaged.contains_key(key)) {
                continue;
            }
            let original = spec["file"].as_str().unwrap();
            let source = if retry {
                original
            } else {
                damaged.get(key).map(String::as_str).unwrap_or(original)
            };
            let input = staging.path().join(format!("deck-{index}.pptx"));
            std::fs::copy(folder.join(source), &input)?;
            let result = import_material(
                state,
                input.to_string_lossy().into_owned(),
                retry.then(|| draft.scope_id.clone()),
                Some(false),
                |_| {},
            )
            .await;
            let mat = match result {
                Ok(mat) => mat,
                Err(e) if !retry && damaged.contains_key(key) => {
                    events.push(json!({"key":key,"error":e.code}));
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            events.push(json!({"key":key,"id":mat.id}));
            let mut db = state.db_write()?;
            material_rename(&mut db, &mat.id, key)?;
            part.range.material_id = mat.id;
            part.range.start_page = 1;
            (part.range.revision, part.range.end_page) = db.query_row(
                "SELECT revision, page_count FROM rs_source WHERE material_id=?1 AND is_current=1",
                [&part.range.material_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            draft.parts.push(part.clone());
        }
        if !restart && !retry {
            let mut db = state.db_write()?;
            let request = || BundleReq {
                request_id: "batch".into(),
                title: "数电".into(),
                material_ids: draft
                    .parts
                    .iter()
                    .map(|p| p.range.material_id.clone())
                    .collect(),
            };
            let course = bundle_create(&mut db, request())?;
            assert_eq!(bundle_create(&mut db, request())?.id, course.id);
            drop(db);
            draft.scope_id = course.id;
            connections = seed_and_observe(state, &draft)?;
        }
        expected["forbiddenTokens"]
            .as_array_mut()
            .unwrap()
            .retain(|t| !allowed.contains(t.as_str().unwrap()));
        let started = Instant::now();
        let (quote, before, task) = generate(state, &server, &draft).await?;
        let generation_ms = started.elapsed().as_millis();
        let unconfirmed = before - cursor;
        let requests = server.received_requests().await.unwrap();
        let (posts, forbidden) = inspect(&requests[cursor..], &expected);
        cursor = requests.len();
        let db = state.db_read()?;
        let id = task
            .artifact_id
            .as_ref()
            .ok_or_else(|| format!("batch failed: {:?}", task.error_code))?;
        let artifact = json!(artifact_get(&db, id)?);
        if let Some(old) = patch.extra.get("original") {
            let old_id = old["summary"]["id"].as_str().unwrap();
            assert_eq!(
                *old,
                json!(artifact_get(&db, old_id)?),
                "old version changed"
            );
        }
        let artifacts = patch.artifacts.get_or_insert_with(Vec::new);
        artifacts.push(artifact);
        // Reload every previously completed version after each subsequent import and run.
        for saved in artifacts {
            let id = saved["summary"]["id"].as_str().unwrap();
            assert_eq!(*saved, json!(artifact_get(&db, id)?), "old version changed");
        }
        patch.tasks.get_or_insert_with(Vec::new).push(json!(task));
        rounds.push(json!({"draft":draft, "quote":quote,"status": task.status, "posts":posts,
            "auditedConnections":connections, "forbidden":forbidden, "preconfirmationRequests":unconfirmed,
            "generationMs": generation_ms,"personalReads":PERSONAL_READS.swap(0, Ordering::SeqCst)}));
    }
    assert_eq!(server.received_requests().await.unwrap().len(), cursor);
    patch.extra.insert("imports".into(), json!(events));
    patch.extra.insert("rounds".into(), json!(rounds));
    Ok(())
}

fn prepare_reply(req: &Request, faults: &AtomicUsize) -> ResponseTemplate {
    let body: Value = req.body_json().unwrap();
    let content = &body["messages"].as_array().unwrap().last().unwrap()["content"];
    let text = if let Some(raw) = content.as_str() {
        if raw.contains("KS_UNIT06_01") && faults.fetch_add(1, Ordering::SeqCst) == 0 {
            "invalid outline".to_owned()
        } else {
            json!({"outline":[{"title":"异或运算","level":1,"pageStart":1,"pageEnd":8}]})
                .to_string()
        }
    } else {
        "recognized".to_owned()
    };
    ResponseTemplate::new(200).set_body_json(openai_chat_json(&text))
}

fn prepare_receipt(req: &Request) -> Value {
    assert_eq!(req.method.as_str(), "POST");
    assert_eq!(req.url.path(), "/chat/completions");
    let body: Value = req.body_json().unwrap();
    assert_eq!(body["model"], BATCH_MODEL);
    let raw = std::str::from_utf8(&req.body).unwrap();
    for forbidden in [
        "KS_UNIT05_",
        "KS_UNIT07_",
        "KS_ALPHA_MISTAKES",
        "KS_BETA_NOTES",
        "KS_ANSWER_01",
        "KS_POOL_00",
        "file://",
        "knowstar.db",
        ".pptx",
        "sk-driver-m3",
    ] {
        assert!(!raw.contains(forbidden), "unexpected preparation input");
    }
    let messages = body["messages"].as_array().unwrap();
    let content = &messages.last().unwrap()["content"];
    let hash = |s: &str| format!("{:x}", Sha256::digest(s.as_bytes()));
    if let Some(text) = content.as_str() {
        assert_eq!(messages.len(), 2);
        let ask: Value = serde_json::from_str(text).unwrap();
        let pages = ask["pages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| json!([p[0], hash(p[1].as_str().unwrap())]))
            .collect::<Vec<_>>();
        json!({"kind":"outline","pages":pages})
    } else {
        assert_eq!(messages.len(), 1);
        assert_eq!(content.as_array().unwrap().len(), 2);
        assert_eq!(content[0]["type"], "text");
        assert_eq!(content[1]["type"], "image_url");
        let uri = content[1]["image_url"]["url"].as_str().unwrap();
        json!({"kind":"page","prompt":content[0]["text"],"sha256":hash(uri)})
    }
}

fn revisions(state: &AppState) -> AppResult<HashMap<String, String>> {
    let db = state.db_read()?;
    let mut stmt = db.prepare("SELECT material_id,revision FROM rs_source WHERE is_current=1")?;
    Ok(stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

async fn prepare(
    state: &Arc<AppState>,
    fixtures: &HashMap<String, PathBuf>,
    patch: &mut BridgePatch,
) -> Result<(), Box<dyn std::error::Error>> {
    let server = MockServer::start().await;
    configure_mock(state, &server, 64_000, BATCH_MODEL, true);
    let faults = AtomicUsize::new(0);
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(move |req: &Request| prepare_reply(req, &faults))
        .mount(&server)
        .await;
    let path = PathBuf::from(fixture_str(fixtures, "expected")?);
    let expected: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    let spec = &expected["batch"]["prepare"];
    let weak: Vec<String> = serde_json::from_value(spec["weakOutlines"].clone())?;
    let selected: Vec<String> = serde_json::from_value(spec["outlineTargets"].clone())?;
    let (picture, page): (String, i32) = serde_json::from_value(spec["picturePage"].clone())?;
    let (many, other): (String, i32) = serde_json::from_value(spec["manyPage"].clone())?;
    let course = {
        let db = state.db_write()?;
        course_create(&db, "数电", None)?
    };
    let mut ids = HashMap::new();
    for key in weak.iter().chain([&picture, &many]) {
        let file = path
            .parent()
            .unwrap()
            .join(expected["materials"][key]["file"].as_str().unwrap());
        let mat = import_material(
            state,
            file.to_string_lossy().into_owned(),
            Some(course.id.clone()),
            Some(false),
            |_| {},
        )
        .await?;
        let mut db = state.db_write()?;
        material_rename(&mut db, &mat.id, key)?;
        ids.insert(key.clone(), mat.id);
    }
    let connections = seed_private(state, &course.id, &ids[&picture], &ids[&many])?;
    let mut rounds = Vec::new();
    let mut cursor = 0;
    for targets in [
        vec![
            (&selected[0], None),
            (&selected[1], None),
            (&picture, Some(page)),
        ],
        vec![(&selected[1], None)],
        vec![(&many, Some(other))],
    ] {
        let before = revisions(state)?;
        let request = PrepareReq {
            model_override: None,
            items: targets
                .into_iter()
                .map(|(key, page)| PrepareItem {
                    material_id: ids[key].clone(),
                    revision: before[&ids[key]].clone(),
                    outline: page.is_none(),
                    pages: page.into_iter().collect(),
                    detail_pages: vec![],
                })
                .collect(),
        };
        let input = json!(request);
        let quote = prepare_estimate(state, request)?;
        assert_eq!(server.received_requests().await.unwrap().len(), cursor);
        let confirmation = ApplyReq {
            quote_id: quote.quote_id.clone(),
            digest: quote.digest.clone(),
        };
        let result = prepare_apply(state, confirmation.clone()).await?;
        let sent = server.received_requests().await.unwrap();
        assert_eq!(prepare_apply(state, confirmation).await?, result);
        assert_eq!(server.received_requests().await.unwrap().len(), sent.len());
        let posts = sent[cursor..]
            .iter()
            .map(prepare_receipt)
            .collect::<Vec<_>>();
        cursor = sent.len();
        rounds.push(
            json!({"before":before,"request":input,"quote":quote,"result":result,
             "posts":posts,"after":revisions(state)?,
             "personalReads":PERSONAL_READS.swap(0,Ordering::SeqCst)}),
        );
    }
    patch
        .extra
        .insert("auditedConnections".into(), json!(connections));
    patch.extra.insert("rounds".into(), json!(rounds));
    Ok(())
}
