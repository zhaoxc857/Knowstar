use super::*;
use crate::{
    review_contract::{ReviewDraft, ReviewStart},
    tasks::review::{manifest, quote, run},
};

use crate::{
    error::AppResult,
    review_contract::{SourceRange, SourceUnit},
};
use serde_json::{Value, json};

fn wire_input(req: &Request) -> Value {
    let payload: Value = serde_json::from_slice(&req.body).unwrap();
    serde_json::from_str(payload["messages"][1]["content"].as_str().unwrap()).unwrap()
}

struct Reply(&'static str);
impl Respond for Reply {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let data = wire_input(req);
        if self.0 == "timeout" {
            return ResponseTemplate::new(503);
        }
        let answer = match data["kind"].as_str().unwrap() {
            "analysis" => {
                // Simulate a model that keeps a valid alpha quote, but
                // misattributes beta's text if it has both in one prompt.
                let mixed =
                    self.0 == "misattribute" && data["units"].to_string().contains("beta-3");
                let other_page =
                    self.0 == "cross-page" && data["units"].to_string().contains("KS_A10");
                let mut units=data["units"].as_array().unwrap().iter().map(|u|{
                    let original=u["text"].as_str().unwrap();
                    let quote=if self.0=="forged"{"FORBIDDEN".into()}else{original.chars().take(24).collect::<String>()};
                    if self.0 == "verbatim" {
                        return json!({"sliceId":u["sliceId"],"facts":[{"topic":"归并排序","aliases":[],"condition":"","claim":original,"quote":quote}],"nonContentReason":null});
                    }
                    let topic=if original.contains("beta"){"Merge sort"}else{"归并排序"};
                    let cond=if original.contains("alpha-3 "){"链表"}else{"数组"};
                    let claim=if self.0=="refreshed"{"刷新分治"}else if original.contains("beta"){"归并应用例题"}else{"分治"};
                    let claim = if mixed && original.contains("alpha-") { "示例：卡诺图 beta-3 归并排序" } else { claim };
                    let cond = if other_page && original.contains("alpha-2 ") { "KS_A10" } else { cond };
                    let claim = if other_page && original.contains("alpha-2 ") { "圈组不能斜连。" } else { claim };
                    json!({"sliceId":u["sliceId"],"facts":[{"topic":topic,"aliases":["Merge sort"],"condition":cond,"claim":claim,"quote":quote}],"nonContentReason":null})
                }).collect::<Vec<_>>();
                if self.0 == "missing" {
                    units.pop();
                }
                json!({"units":units})
            }
            "overview" => {
                let mut ids = data["facts"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|f| f["factId"].clone())
                    .collect::<Vec<_>>();
                if self.0 == "duplicate" {
                    ids.push(ids[0].clone());
                }
                json!({"topics":[{"topic":"归并排序","groups":[{"condition":"","factIds":ids}]}]})
            }
            "compose" => {
                let mut blocks = vec![];
                for g in data["groups"].as_array().unwrap() {
                    let ids = g["facts"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|f| f["factId"].clone())
                        .collect::<Vec<_>>();
                    let body = if self.0 == "unsafe" {
                        "[[cite:forged|p.1]]"
                    } else if self.0 == "misattribute" && g["facts"].to_string().contains("beta-3")
                    {
                        "示例：卡诺图 beta-3 归并排序。"
                    } else if self.0 == "cross-page" && g["facts"].to_string().contains("KS_A10") {
                        "KS_A10 圈组不能斜连。"
                    } else {
                        "分治。"
                    };
                    blocks.push(json!({"origin":"source","body":body,"factIds":ids}));
                    blocks.push(json!({"origin":"supplement","body":"推导。","factIds":[]}));
                }
                if self.0.starts_with("cards") {
                    let mut questions = vec![];
                    for g in data["groups"].as_array().unwrap() {
                        for fact in g["facts"].as_array().unwrap() {
                            let mut q = json!({"factId":fact["factId"],"kind":"single_choice","difficulty":"easy",
                                "stem":format!("自测 {}",fact["factId"]),"options":["A. 分治","B. 归纳"],
                                "answer_key":"A","rubric":null,"explanation":"HIDDEN-explanation"});
                            match self.0 {
                                "cards-id" => q["kpId"] = json!("forged"),
                                "cards-fact" => q["factId"] = json!("forged"),
                                "cards-answer" => q["answer_key"] = json!("Z"),
                                "cards-rubric" => q["kind"] = json!("proof"),
                                _ => {}
                            }
                            questions.push(q);
                        }
                    }
                    json!({"blocks":blocks,"questions":questions})
                } else {
                    json!({"blocks":blocks})
                }
            }
            "retest" => {
                let id = &data["fact"]["factId"];
                if self.0 == "cards-shortage" {
                    json!({"questions":[]})
                } else if self.0 == "cards-duplicate" {
                    json!({"questions":[{"factId":id,"kind":"proof","difficulty":"basic","stem":format!("自　测   {id}"),
                        "options":[],"answer_key":"HIDDEN","rubric":"HIDDEN","explanation":null}]})
                } else {
                    json!({"questions":[{"factId":id,"kind":"proof","difficulty":"challenge","stem": format!("HIDDEN-test-{id}"),
                        "options":[],"answer_key":"HIDDEN-key","rubric":"HIDDEN-rubric","explanation":null}]})
                }
            }
            "personal_mistakes" | "personal_notes" | "personal_mastery" | "personal_attempts" => {
                json!({"basis":"PRIVATE 记录分析","supplement":"加强练习"})
            }
            "verify" => json!({"ok":self.0!="badverify"}),
            _ => panic!("Unexpected call"),
        };
        let mut content = answer.to_string();
        if self.0 == "truncated" {
            content.pop();
        }
        let mut body = json!({"id":"local","model":"deepseek-chat","object":"chat.completion","created":1,
            "choices":[{"index":0,"message":{"role":"assistant","content":content},"finish_reason":"stop"}]});
        if self.0 != "unknown" {
            body["usage"] = json!({"prompt_tokens":12,"completion_tokens":5,"total_tokens":17});
        }
        ResponseTemplate::new(200).set_body_json(body)
    }
}

async fn mock(mode: &'static str) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(Reply(mode))
        .mount(&server)
        .await;
    server
}
fn sample(_: &Connection, r: &[SourceRange]) -> AppResult<Vec<SourceUnit>> {
    Ok(manifest::sample(r))
}
fn long(_: &Connection, r: &[SourceRange]) -> AppResult<Vec<SourceUnit>> {
    let mut v = manifest::sample(r);
    v[0].text = "分治归并排序".repeat(2900);
    Ok(v)
}
type Resolve = fn(&Connection, &[SourceRange]) -> AppResult<Vec<SourceUnit>>;
fn prepare(state: &Arc<AppState>, draft: &ReviewDraft, resolve: Resolve) -> String {
    let mut db = state.db.lock().unwrap();
    let quote = quote::estimate_with(&db, state.secrets.as_ref(), draft, resolve).unwrap();
    let req = ReviewStart {
        request_id: "test".into(),
        quote_id: quote.quote_id,
        digest: quote.digest,
    };
    run::claim_with(&mut db, state.secrets.as_ref(), &req, resolve)
        .unwrap()
        .0
        .id
}
async fn analyze(
    state: &Arc<AppState>,
    task: &str,
    resolve: Resolve,
    emit: TaskEmitter,
) -> AppResult<()> {
    let lease = state.begin_workspace_lease().unwrap();
    let cancel = CancellationToken::new();
    let worker = run::Worker {
        resolve,
        retry: None,
        state,
        id: task,
        cancel: &cancel,
        lease: &lease,
        emit: &emit,
    };
    worker.analyze_selected().await
}

fn count(state: &Arc<AppState>, table: &str) -> i64 {
    state
        .db
        .lock()
        .unwrap()
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

#[tokio::test]
async fn b4_all_slices_exact_once_and_resume() {
    let server = mock("success").await;
    let dir = tempdir().unwrap();
    let (state, draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
    let task = prepare(&state, &draft, sample);
    analyze(&state, &task, sample, noop_emitter())
        .await
        .unwrap();
    let requests = server.received_requests().await.unwrap();
    assert_eq!(count(&state, "rs_review_analysis"), 46);
    let seen = requests
        .iter()
        .flat_map(|r| {
            let msg = wire_input(r);
            assert!(!msg.to_string().contains("FORBIDDEN"));
            msg["units"]
                .as_array()
                .unwrap()
                .iter()
                .map(|u| u["text"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let expected = manifest::sample(
        &draft.parts[..2]
            .iter()
            .map(|p| p.range.clone())
            .collect::<Vec<_>>(),
    )
    .into_iter()
    .filter(|u| u.text != "FORBIDDEN")
    .map(|u| u.text)
    .collect::<Vec<_>>();
    assert_eq!(seen, expected);
    analyze(&state, &task, sample, noop_emitter())
        .await
        .unwrap();
    assert_eq!(
        server.received_requests().await.unwrap().len(),
        requests.len()
    );
    assert_eq!(count(&state, "llm_usage"), requests.len() as i64);
}

#[tokio::test]
async fn b4_invalid_evidence_stays_unpublished_and_no_paid_retry() {
    for (mode, code) in [
        ("missing", "review_incomplete"),
        ("forged", "review_output_invalid"),
        ("truncated", "review_output_invalid"),
        ("timeout", "review_quote_stale"),
    ] {
        let server = mock(mode).await;
        let dir = tempdir().unwrap();
        let (state, draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
        let task = prepare(&state, &draft, sample);
        assert_eq!(
            analyze(&state, &task, sample, noop_emitter())
                .await
                .unwrap_err()
                .code,
            code
        );
        assert_eq!(
            analyze(&state, &task, sample, noop_emitter())
                .await
                .unwrap_err()
                .code,
            "review_quote_stale"
        );
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
        assert_eq!(count(&state, "rs_review_analysis"), 0);
        assert_eq!(count(&state, "artifact"), 0);
        assert_eq!(count(&state, "llm_usage"), i64::from(mode != "timeout"));
    }
}

#[tokio::test]
async fn b4_split_page_checkpoint_is_atomic() {
    for rollback in [true, false] {
        let server = mock("unknown").await;
        let dir = tempdir().unwrap();
        let (state, mut draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
        draft.parts.truncate(1);
        draft.parts[0].range.end_page = 2;
        let task = prepare(&state, &draft, long);
        let token = CancellationToken::new();
        let stop = token.clone();
        let emit: TaskEmitter = Arc::new(move |event| {
            if matches!(event, TaskEvent::StepCompleted { .. }) {
                stop.cancel()
            }
        });
        let lease = state.begin_workspace_lease().unwrap();
        let worker = run::Worker {
            resolve: long,
            retry: None,
            state: &state,
            id: &task,
            cancel: &token,
            lease: &lease,
            emit: &emit,
        };
        assert_eq!(
            worker.analyze_selected().await.err().unwrap().code,
            "cancelled"
        );
        assert_eq!(count(&state, "rs_review_analysis"), 0);
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
        {
            let db = state.db.lock().unwrap();
            recover_interrupted_tasks(&db).unwrap();
            crate::tasks::repo::claim_task_for_resume(&db, &task).unwrap();
            if rollback {
                db.execute_batch("CREATE TRIGGER reject_done BEFORE UPDATE OF status ON task_step WHEN NEW.status='completed' BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
            }
        }
        let result = analyze(&state, &task, long, noop_emitter()).await;
        assert_eq!(result.is_err(), rollback);
        assert_eq!(count(&state, "rs_review_analysis"), i64::from(!rollback));
        assert_eq!(count(&state, "llm_usage"), 0);
        let reqs = server.received_requests().await.unwrap();
        assert_eq!(reqs.len(), 2);
        assert_ne!(
            wire_input(&reqs[0])["units"][0]["sliceId"],
            wire_input(&reqs[1])["units"][0]["sliceId"]
        );
    }
}

#[tokio::test]
async fn b3_cancel_during_hanging_request_flags_uncertain_usage() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(20)))
        .mount(&server)
        .await;
    let dir = tempdir().unwrap();
    let (state, draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
    let task = prepare(&state, &draft, sample);
    let token = crate::tasks::runner::register_resume_token(&state, &task).unwrap();
    let lease = state.begin_workspace_lease().unwrap();
    let emitter = noop_emitter();
    let worker = run::Worker {
        resolve: sample,
        retry: None,
        state: &state,
        id: &task,
        cancel: &token,
        lease: &lease,
        emit: &emitter,
    };
    let cancel = async {
        while server.received_requests().await.unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        cancel_task(&state, &task, &emitter).unwrap()
    };
    let (r, v) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(worker.analyze_selected(), cancel)
    })
    .await
    .unwrap();
    crate::tasks::runner::unregister_task_token(&state, &task);
    assert!(r.is_err());
    assert_eq!(v.status, TaskStatus::Cancelled);
    assert_eq!(v.error_code.as_deref(), Some("review_quote_stale"));
    assert!(
        resume_task_to_completion(state.clone(), task, emitter)
            .await
            .is_err()
    );
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    assert_eq!(count(&state, "artifact"), 0);
}

use crate::review_contract::ReviewStyle;
use crate::review_contract::{QuoteKind, ReviewDetail, ReviewLanguage, ReviewMeta, ReviewQuote};
use crate::tasks::{TaskView, review};

#[tokio::test]
async fn b6_cold_styles_share_every_analysis_input() {
    let mut previous = None;
    for (style, detail) in [
        (ReviewStyle::Layered, ReviewDetail::Standard),
        (ReviewStyle::Primer, ReviewDetail::Brief),
        (ReviewStyle::Cram, ReviewDetail::Brief),
        (ReviewStyle::Exam, ReviewDetail::Deep),
    ] {
        let server = mock("success").await;
        let dir = tempdir().unwrap();
        let (state, mut draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
        if detail == ReviewDetail::Deep {
            configure_deepseek_roles(&state, &server.uri(), Some(&server.uri()), "en-US", None);
            draft.out_lang = ReviewLanguage::EnUs;
        }
        for part in &mut draft.parts {
            part.style = style;
        }
        draft.detail = detail;
        let (req, _) = real_fixture(&state, &draft);
        let id = review::start(state.clone(), req, noop_emitter())
            .unwrap()
            .id;
        let done = finished(&state, &id).await;
        assert_eq!(done.status, TaskStatus::Completed, "{done:?}");
        let posted = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(wire_input)
            .collect::<Vec<_>>();
        let units = posted
            .iter()
            .filter(|v| v["kind"] == "analysis")
            .cloned()
            .collect::<Vec<_>>();
        // Each of the 45 readable alpha pages and beta is independently reusable.
        assert_eq!(units.len(), 46);
        assert!(
            units
                .iter()
                .all(|b| b["units"].as_array().unwrap().len() == 1)
        );
        assert!(units[..45].iter().all(|b| !b.to_string().contains("beta-")));
        assert!(units[45].to_string().contains("beta-3"));
        assert!(json!(units).to_string().contains("alpha-48"));
        assert!(!json!(posted).to_string().contains("FORBIDDEN"));
        if let Some(prev) = previous.replace(units.clone()) {
            assert_eq!(units, prev);
        }
        assert_eq!(
            posted.iter().any(|v| v["kind"] == "verify"),
            detail == ReviewDetail::Deep
        );
        let compose = posted.iter().find(|v| v["kind"] == "compose").unwrap();
        let name = json!(style);
        assert!(compose["styleRules"][name.as_str().unwrap()].is_string());
        assert_eq!(compose["outLang"], json!(draft.out_lang));
        assert_eq!(compose["detail"], json!(detail));
        assert!(
            compose["groups"]
                .as_array()
                .unwrap()
                .iter()
                .all(|g| g["style"] == name)
        );
        let groups = compose["groups"].as_array().unwrap();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0]["facts"].as_array().unwrap().len(), 2);
        let db = state.db.lock().unwrap();
        let snapshot: String = db
            .query_row("SELECT source_json FROM rs_review_version", [], |row| {
                row.get(0)
            })
            .unwrap();
        let v: Value = serde_json::from_str(&snapshot).unwrap();
        assert_eq!(
            v["topics"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|topic| topic["keys"].as_array().unwrap())
                .count(),
            48
        );
    }
}

#[tokio::test]
async fn b6_mixed_topic_keeps_style_and_citations_in_selection_order() {
    for en in [false, true] {
        let server = mock("success").await;
        let dir = tempdir().unwrap();
        let (state, mut draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
        draft.parts.truncate(2);
        draft.parts[0].range.end_page = 2;
        draft.parts[0].style = ReviewStyle::Primer;
        draft.parts[1].style = ReviewStyle::Exam;
        if en {
            draft.out_lang = ReviewLanguage::EnUs;
            draft.parts.reverse();
        }
        let (req, _) = real_fixture(&state, &draft);
        let mut conflicting = draft.clone();
        let mut clash = conflicting.parts[0].clone();
        clash.style = ReviewStyle::Cram;
        conflicting.parts.push(clash);
        assert_eq!(
            review::estimate(
                &state.db.lock().unwrap(),
                state.secrets.as_ref(),
                &conflicting
            )
            .unwrap_err()
            .code,
            "review_scope_invalid"
        );
        let id = review::start(state.clone(), req, noop_emitter())
            .unwrap()
            .id;
        let done = finished(&state, &id).await;
        assert_eq!(done.status, TaskStatus::Completed, "{done:?}");
        let db = state.db.lock().unwrap();
        let doc = artifact_get(&db, done.artifact_id.as_ref().unwrap()).unwrap();
        let md = doc.content_md;
        assert_eq!(md.matches("## 归并排序").count(), 1);
        let labels = if en {
            ["### Exam practice", "### Primer"]
        } else {
            ["### 零基础速成", "### 题型应试"]
        };
        let snapshot: String = db
            .query_row("SELECT source_json FROM rs_review_version", [], |row| {
                row.get(0)
            })
            .unwrap();
        let v: Value = serde_json::from_str(&snapshot).unwrap();
        assert_eq!(v["topics"].as_array().unwrap().len(), 2);
        let (first, second) = md.split_once(labels[1]).unwrap();
        assert!(first.contains(labels[0]));
        for (i, part) in draft.parts.iter().enumerate() {
            let t = &v["topics"][i];
            assert_eq!(t["style"], json!(part.style));
            let refs = t["keys"].as_array().unwrap();
            assert!(!refs.is_empty());
            for k in refs {
                let r = v["refs"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|r| &r["key"] == k)
                    .unwrap();
                assert_eq!(r["materialId"], part.range.material_id);
                assert_eq!(r["page"], part.range.start_page);
                assert!([first, second][i].contains(&k.to_string()));
            }
        }
    }
}

fn estimate_real(state: &Arc<AppState>, draft: &ReviewDraft) -> ReviewQuote {
    review::estimate(&state.db.lock().unwrap(), state.secrets.as_ref(), draft).unwrap()
}

fn from_quote(q: &ReviewQuote) -> ReviewStart {
    ReviewStart {
        request_id: uuid::Uuid::now_v7().to_string(),
        quote_id: q.quote_id.clone(),
        digest: q.digest.clone(),
    }
}

fn check_reuse(q: &ReviewQuote, reused: u64, full: bool) {
    q.validate().unwrap();
    let analysis = q
        .lines
        .iter()
        .find(|l| l.kind == QuoteKind::Analysis)
        .unwrap();
    assert_eq!(analysis.reused_units, reused);
    assert_eq!(analysis.prompt_tokens == 0, full);
    assert_eq!(analysis.completion_tokens == 0, full);
    if full {
        assert_eq!(analysis.cost_cny, Some(0.0));
    }
    assert_ne!(
        q.targets.iter().any(|t| t.kind == QuoteKind::Analysis),
        full
    );
    for kind in [QuoteKind::Overview, QuoteKind::Compose] {
        let line = q.lines.iter().find(|l| l.kind == kind).unwrap();
        assert!(line.prompt_tokens > 0 && line.completion_tokens > 0);
    }
}

async fn send_quote(state: &Arc<AppState>, q: &ReviewQuote) -> TaskView {
    let req = from_quote(q);
    let id = review::start(state.clone(), req.clone(), noop_emitter())
        .unwrap()
        .id;
    let done = finished(state, &id).await;
    assert_eq!(
        review::start(state.clone(), req, noop_emitter()).unwrap(),
        done
    );
    done
}

async fn posted(server: &MockServer, offset: usize) -> Vec<Value> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .skip(offset)
        .map(wire_input)
        .collect()
}

fn model_override_fixture(
    dir: &Path,
    default_url: &str,
    selected_url: &str,
) -> (Arc<AppState>, ReviewDraft) {
    let (state, mut draft) = setup(open_memory().unwrap(), dir, default_url);
    configure_deepseek_roles(&state, default_url, Some(default_url), "zh-CN", None);
    draft.detail = ReviewDetail::Deep;
    draft.parts.truncate(2);
    draft.parts[0].range.end_page = 2;
    let db = state.db.lock().unwrap();
    let provider = upsert_provider(
        &db,
        state.secrets.as_ref(),
        ProviderInput {
            id: None,
            name: "Selected for this review".into(),
            kind: ProviderKind::OpenaiCompatible,
            base_url: selected_url.into(),
            api_key: Some("test-key".into()),
        },
    )
    .unwrap();
    let model = "selected-chat";
    set_model_caps(
        &db,
        &provider.id,
        model,
        &crate::providers::guess_model_caps(model),
    )
    .unwrap();
    draft.model_override = Some(ModelRef {
        provider_id: provider.id,
        model: model.into(),
    });
    drop(db);
    (state, draft)
}

#[tokio::test]
async fn b2_model_override_pins_quote_execution_verification_and_cache() {
    let defaults = mock("success").await;
    let selected = mock("success").await;
    let dir = tempdir().unwrap();
    let (state, draft) = model_override_fixture(dir.path(), &defaults.uri(), &selected.uri());
    let settings = || crate::settings::get_settings(&state.db.lock().unwrap()).unwrap();
    let before = settings();
    let chosen = draft.model_override.as_ref().unwrap();
    let (_, quote) = real_fixture(&state, &draft);
    assert_eq!(quote.targets.len(), 3);
    assert!(
        quote
            .targets
            .iter()
            .all(|t| t.provider_id == chosen.provider_id && t.model_id == chosen.model)
    );
    assert!(quote.lines.iter().all(|line| line.cost_cny.is_none()));
    assert!(selected.received_requests().await.unwrap().is_empty());
    assert_eq!(
        send_quote(&state, &quote).await.status,
        TaskStatus::Completed
    );
    let sent = selected.received_requests().await.unwrap();
    let kinds = sent
        .iter()
        .map(|req| {
            let body: Value = serde_json::from_slice(&req.body).unwrap();
            assert_eq!(body["model"], chosen.model);
            wire_input(req)["kind"].clone()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        kinds,
        ["analysis", "analysis", "overview", "compose", "verify"]
    );
    assert!(defaults.received_requests().await.unwrap().is_empty());
    assert_eq!(settings(), before);
    check_reuse(&estimate_real(&state, &draft), 2, true);

    let mut default_draft = draft.clone();
    default_draft.model_override = None;
    let default_quote = estimate_real(&state, &default_draft);
    check_reuse(&default_quote, 0, false);
    assert_ne!(quote.digest, default_quote.digest);
    for role in [ModelRole::Main, ModelRole::Reasoner] {
        let binding = &before.roles[&role];
        assert!(
            default_quote
                .targets
                .iter()
                .any(|t| t.kind == QuoteKind::Compose
                    && t.provider_id == binding.provider_id
                    && t.model_id == binding.model)
        );
    }
    assert_eq!(
        send_quote(&state, &default_quote).await.status,
        TaskStatus::Completed
    );
    let sent = defaults.received_requests().await.unwrap();
    assert_eq!(sent.len(), 5);
    for req in &sent {
        let role = if wire_input(req)["kind"] == "verify" {
            ModelRole::Reasoner
        } else {
            ModelRole::Main
        };
        assert_eq!(
            serde_json::from_slice::<Value>(&req.body).unwrap()["model"],
            before.roles[&role].model
        );
    }
    assert_eq!(settings(), before);
}

#[tokio::test]
async fn b3_model_override_withdrawn_before_confirm_or_between_calls_never_falls_back() {
    for before_confirm in [true, false] {
        let defaults = mock("success").await;
        let selected = mock("success").await;
        let dir = tempdir().unwrap();
        let (state, draft) = model_override_fixture(dir.path(), &defaults.uri(), &selected.uri());
        let (req, _) = real_fixture(&state, &draft);
        let owner = state.clone();
        let chosen = draft.model_override.clone().unwrap();
        let withdraw = move || {
            assert_eq!(
                owner
                    .db
                    .lock()
                    .unwrap()
                    .execute(
                        "DELETE FROM provider_model WHERE provider_id=?1 AND model_id=?2",
                        params![chosen.provider_id, chosen.model],
                    )
                    .unwrap(),
                1
            );
        };
        if before_confirm {
            withdraw();
            assert_eq!(
                review::start(state.clone(), req, noop_emitter())
                    .unwrap_err()
                    .code,
                "review_quote_stale"
            );
            assert_eq!(count(&state, "task"), 0);
        } else {
            let emit: TaskEmitter = Arc::new(move |event| {
                if matches!(event, TaskEvent::StepStarted { step_key, .. } if step_key == "analysis-1")
                {
                    withdraw();
                }
            });
            let id = review::start(state.clone(), req, emit).unwrap().id;
            let failed = finished(&state, &id).await;
            assert_eq!(failed.error_code.as_deref(), Some("review_quote_stale"));
        }
        assert!(
            review::estimate(&state.db.lock().unwrap(), state.secrets.as_ref(), &draft).is_err()
        );
        assert!(defaults.received_requests().await.unwrap().is_empty());
        assert_eq!(
            selected.received_requests().await.unwrap().len(),
            usize::from(!before_confirm)
        );
        assert_eq!(count(&state, "artifact"), 0);
    }
}

#[tokio::test]
async fn b6_direct_source_teaches_each_style_without_losing_content() {
    let mut baseline = None;
    for (style, marker) in [
        (ReviewStyle::Layered, "boundary case"),
        (ReviewStyle::Primer, "one reason per step"),
        (ReviewStyle::Cram, "checklist"),
        (ReviewStyle::Exam, "recognition cues"),
    ] {
        let server = mock("success").await;
        let dir = tempdir().unwrap();
        let (state, mut draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
        draft.direct_source = Some(true);
        for part in &mut draft.parts {
            part.style = style;
        }
        let (_, quote) = real_fixture(&state, &draft);
        let done = send_quote(&state, &quote).await;
        assert_eq!(done.status, TaskStatus::Completed, "{done:?}");
        let sent = posted(&server, 0).await;
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0]["kind"], "overview");
        if let Some(previous) = baseline.replace(sent[0].clone()) {
            assert_eq!(sent[0], previous);
        }
        let compose = &sent[1];
        assert_eq!(compose["kind"], "compose");
        let name = json!(style);
        let rules = compose["styleRules"].as_object().unwrap();
        assert_eq!(rules.len(), 1);
        assert!(
            rules[name.as_str().unwrap()]
                .as_str()
                .unwrap()
                .contains(marker)
        );
        let groups = compose["groups"].as_array().unwrap();
        assert!(groups.iter().all(|g| g["style"] == name));
        assert_eq!(
            groups
                .iter()
                .map(|g| g["facts"].as_array().unwrap().len())
                .sum::<usize>(),
            46
        );
        let raw = &server.received_requests().await.unwrap()[1];
        let body: Value = serde_json::from_slice(&raw.body).unwrap();
        let system = body["messages"][0]["content"].as_str().unwrap();
        for rule in [
            "OCR",
            "units",
            "distractors",
            "explanation",
            "exam frequency",
        ] {
            assert!(system.contains(rule), "{rule}");
        }
    }
}

#[tokio::test]
async fn b5_direct_source_splits_before_overview_for_small_writing_windows() {
    let server = mock("success").await;
    let dir = tempdir().unwrap();
    let (state, mut draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
    draft.direct_source = Some(true);
    draft.custom_prompt = Some("重".repeat(200));
    state
        .db
        .lock()
        .unwrap()
        .execute_batch(
            "UPDATE provider_model SET caps_json=json_set(caps_json,'$.contextWindow',4096);
         INSERT INTO rs_chapter VALUES ('alpha','a1','ch','ai','A',2,2,0);",
        )
        .unwrap();
    let text = "数".repeat(1160);
    let req = one_page(&state, draft, &text);
    assert!(server.received_requests().await.unwrap().is_empty());
    let id = review::start(state.clone(), req, noop_emitter())
        .unwrap()
        .id;
    let done = finished(&state, &id).await;
    assert_eq!(done.status, TaskStatus::Completed, "{done:?}");
    let mut written = String::new();
    for request in server.received_requests().await.unwrap() {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        let tokens = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| crate::rag::chunker::estimate_tokens(m["content"].as_str().unwrap()) + 8)
            .sum::<usize>();
        assert!(tokens + body["max_tokens"].as_u64().unwrap() as usize <= 4096);
        let data = wire_input(&request);
        if data["kind"] == "compose" {
            for group in data["groups"].as_array().unwrap() {
                for fact in group["facts"].as_array().unwrap() {
                    written.push_str(fact["claim"].as_str().unwrap());
                }
            }
        }
    }
    assert_eq!(written, text);
}

#[tokio::test]
async fn b5_direct_source_covers_selected_pages_and_binds_only_in_scope_chapters() {
    let server = mock("success").await;
    let dir = tempdir().unwrap();
    let (state, mut draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
    draft.direct_source = Some(true);
    let (old, _) = real_fixture(&state, &draft);
    state
        .db
        .lock()
        .unwrap()
        .execute_batch(
            "INSERT INTO rs_chapter VALUES
        ('alpha','a1','local','local','Local',2,2,0),
        ('alpha','a1','chapter','ai','Selected chapter',2,8,1),
        ('alpha','a1','outside','manual','FORBIDDEN',1,3,2),
        ('alpha','a1','hidden','manual','FORBIDDEN',8,10,3);",
        )
        .unwrap();
    assert_eq!(
        review::start(state.clone(), old, noop_emitter())
            .unwrap_err()
            .code,
        "review_quote_stale"
    );
    let quote = estimate_real(&state, &draft);
    check_reuse(&quote, 0, true);
    assert!(server.received_requests().await.unwrap().is_empty());
    let task = send_quote(&state, &quote).await;
    assert_eq!(task.status, TaskStatus::Completed, "{task:?}");
    let calls = posted(&server, 0).await;
    assert_eq!(
        calls
            .iter()
            .map(|v| v["kind"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["overview", "compose"]
    );
    assert!(!json!(calls).to_string().contains("FORBIDDEN"));
    let facts = calls[0]["facts"].as_array().unwrap();
    let expected = manifest::sample(
        &draft.parts[..2]
            .iter()
            .map(|p| p.range.clone())
            .collect::<Vec<_>>(),
    )
    .into_iter()
    .filter(|u| u.text != "FORBIDDEN")
    .map(|u| u.text)
    .collect::<Vec<_>>();
    let claims = facts
        .iter()
        .map(|f| f["claim"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(claims, expected);
    assert_eq!(claims.len(), 46);
    assert!(facts[..7].iter().all(|f| f["topic"] == "Selected chapter"));
    assert_eq!(count(&state, "rs_review_analysis"), 0);
    let db = state.db.lock().unwrap();
    let body_copies: i64 = db.query_row(
        "SELECT (SELECT count(*) FROM task_step WHERE input_json LIKE '%alpha-2%' OR output_json LIKE '%alpha-2%')
               + (SELECT count(*) FROM rs_review_run WHERE manifest_json LIKE '%alpha-2%')
               + (SELECT count(*) FROM artifact WHERE content_md LIKE '%alpha-2%')",
        [], |row| row.get(0)).unwrap();
    assert_eq!(body_copies, 0);
}

#[tokio::test]
async fn b7_direct_source_fills_only_missing_pages_and_preserves_forced_analysis() {
    let defaults = mock("success").await;
    let selected = mock("success").await;
    let dir = tempdir().unwrap();
    let (state, mut draft) = model_override_fixture(dir.path(), &defaults.uri(), &selected.uri());
    draft.direct_source = Some(true);
    draft.force_reanalysis = true;
    let (_, forced) = real_fixture(&state, &draft);
    check_reuse(&forced, 0, false);
    assert_eq!(
        send_quote(&state, &forced).await.status,
        TaskStatus::Completed
    );
    assert_eq!(count(&state, "rs_review_analysis"), 2);
    state
        .db
        .lock()
        .unwrap()
        .execute(
            "DELETE FROM rs_review_analysis WHERE material_id='beta'",
            [],
        )
        .unwrap();
    draft.force_reanalysis = false;
    let mixed = estimate_real(&state, &draft);
    check_reuse(&mixed, 1, true);
    let offset = posted(&selected, 0).await.len();
    assert_eq!(
        send_quote(&state, &mixed).await.status,
        TaskStatus::Completed
    );
    let calls = posted(&selected, offset).await;
    assert_eq!(
        calls
            .iter()
            .map(|v| v["kind"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["overview", "compose", "verify"]
    );
    assert_eq!(calls[0]["facts"][0]["claim"], "分治");
    assert_eq!(calls[0]["facts"][1]["claim"], "卡诺图 beta-3 归并排序");
    draft.model_override = None;
    let switched = estimate_real(&state, &draft);
    check_reuse(&switched, 0, true);
    assert_eq!(
        send_quote(&state, &switched).await.status,
        TaskStatus::Completed
    );
    let calls = posted(&defaults, 0).await;
    assert_eq!(
        calls
            .iter()
            .map(|v| v["kind"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["overview", "compose", "verify"]
    );
    assert_eq!(count(&state, "rs_review_analysis"), 1);
}

#[tokio::test]
async fn b5_direct_source_rebuilds_long_raw_text_for_confirmed_retry_within_budget() {
    let server = MockServer::start().await;
    let first = AtomicBool::new(true);
    Mock::given(method("POST"))
        .respond_with(move |req: &Request| {
            let fail = wire_input(req)["kind"] == "compose" && first.swap(false, Ordering::SeqCst);
            Reply(if fail { "timeout" } else { "success" }).respond(req)
        })
        .mount(&server)
        .await;
    let dir = tempdir().unwrap();
    let (state, mut draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
    draft.direct_source = Some(true);
    draft.parts.truncate(1);
    draft.parts[0].range.end_page = 2;
    let text = format!(
        "  https://example.invalid/raw\n{}末尾证据",
        "排序与分治。".repeat(3500)
    );
    let req = one_page(&state, draft.clone(), &text);
    let quote = estimate_real(&state, &draft);
    let id = review::start(state.clone(), req, noop_emitter())
        .unwrap()
        .id;
    assert_eq!(finished(&state, &id).await.status, TaskStatus::Failed);
    let step = task_get(&state.db.lock().unwrap(), &id)
        .unwrap()
        .steps
        .into_iter()
        .find(|s| s.step_kind == "compose")
        .unwrap();
    review::retry_uncertain(
        state.clone(),
        id.clone(),
        step.id,
        step.attempts,
        noop_emitter(),
    )
    .await
    .unwrap();
    let done = finished(&state, &id).await;
    assert_eq!(done.status, TaskStatus::Completed, "{done:?}");
    let sent = server.received_requests().await.unwrap();
    let mut recovered = String::new();
    let mut written = String::new();
    let mut retried = false;
    let mut prompt = 0;
    let mut output = 0;
    for (i, request) in sent.iter().enumerate() {
        let data = wire_input(request);
        if data["kind"] == "overview" {
            for f in data["facts"].as_array().unwrap() {
                recovered.push_str(f["claim"].as_str().unwrap());
            }
        } else {
            assert_eq!(data["kind"], "compose");
            if !retried {
                assert_eq!(data, wire_input(&sent[i + 1]));
                retried = true;
                continue;
            }
            for g in data["groups"].as_array().unwrap() {
                for f in g["facts"].as_array().unwrap() {
                    written.push_str(f["claim"].as_str().unwrap());
                }
            }
        }
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        prompt += body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| {
                crate::rag::chunker::estimate_tokens(m["content"].as_str().unwrap()) as u64 + 8
            })
            .sum::<u64>();
        output += body["max_tokens"].as_u64().unwrap();
    }
    assert!(retried);
    assert_eq!(recovered, text);
    assert_eq!(written, text);
    assert!(prompt <= quote.lines.iter().map(|l| l.prompt_tokens).sum::<u64>());
    assert!(output <= quote.lines.iter().map(|l| l.completion_tokens).sum::<u64>());
    assert_eq!(count(&state, "rs_review_analysis"), 0);
}

#[tokio::test]
async fn b5_direct_source_deep_packs_chapters_that_cannot_fit_in_pairs() {
    check_deep_chapter_packing(false).await;
}

#[tokio::test]
async fn b5_direct_source_deep_packs_fully_cached_chapters() {
    check_deep_chapter_packing(true).await;
}

async fn check_deep_chapter_packing(cached: bool) {
    let server = mock("verbatim").await;
    let dir = tempdir().unwrap();
    let (state, mut draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
    configure_deepseek_roles(&state, &server.uri(), Some(&server.uri()), "zh-CN", None);
    draft.detail = ReviewDetail::Deep;
    draft.parts.truncate(1);
    draft.parts[0].range.start_page = 1;
    draft.parts[0].range.end_page = 40;
    {
        let db = state.db.lock().unwrap();
        db.execute(
            "WITH RECURSIVE pages(p) AS (VALUES(1) UNION ALL SELECT p+1 FROM pages WHERE p<40)
             INSERT INTO rs_page SELECT 'alpha','a1',p,p,'ready',p || ?1,NULL,'d' || p,'[]','[]' FROM pages",
            ["归并排序".repeat(285)]
        ).unwrap();
        db.execute(
            "INSERT INTO rs_chapter VALUES('alpha','a1','a','ai','归并排序',1,40,0)",
            [],
        )
        .unwrap();
    }
    if cached {
        draft.direct_source = None;
        draft.force_reanalysis = true;
        let initial = send_quote(&state, &estimate_real(&state, &draft)).await;
        assert_eq!(initial.status, TaskStatus::Completed, "{initial:?}");
        assert_eq!(count(&state, "rs_review_analysis"), 40);
    }
    draft.direct_source = Some(true);
    draft.force_reanalysis = false;
    let offset = server.received_requests().await.unwrap().len();
    let quote = estimate_real(&state, &draft);
    check_reuse(&quote, if cached { 40 } else { 0 }, true);
    let done = send_quote(&state, &quote).await;
    let calls = posted(&server, offset).await;
    let count_kind = |kind: &str| calls.iter().filter(|v| v["kind"] == kind).count();
    assert_eq!(count_kind("analysis"), 0);
    assert_eq!(
        done.status,
        TaskStatus::Completed,
        "{done:?}, overview={}, compose={}",
        count_kind("overview"),
        count_kind("compose")
    );
    assert_eq!(count_kind("overview"), 10);
    assert!(count_kind("compose") < 10);
    assert_eq!(count_kind("compose"), count_kind("verify"));
    let mut written = calls
        .iter()
        .filter(|v| v["kind"] == "compose")
        .flat_map(|v| v["groups"].as_array().unwrap())
        .flat_map(|g| g["facts"].as_array().unwrap())
        .map(|f| f["factId"].as_str().unwrap())
        .collect::<Vec<_>>();
    let mut expected = (1..=40).map(|i| format!("f{i}")).collect::<Vec<_>>();
    if cached {
        // Cached claims may be clustered independently of source page order.
        written.sort_unstable();
        expected.sort_unstable();
    }
    assert_eq!(written, expected);
}

#[tokio::test]
async fn b5_direct_source_batches_824_pages_without_page_requests() {
    let server = mock("success").await;
    let dir = tempdir().unwrap();
    let (state, mut draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
    draft.direct_source = Some(true);
    draft.parts.truncate(1);
    draft.parts[0].range.start_page = 1;
    draft.parts[0].range.end_page = 825;
    let paragraph = "归并排序先将待排序序列分为两半，再对左右两段递归排序。合并时分别从两段取出较小的首元素，在相等时优先取左侧以保持稳定性。";
    {
        let db = state.db.lock().unwrap();
        db.execute_batch(
            "UPDATE rs_source SET page_count=825 WHERE material_id='alpha';
             UPDATE material SET page_count=825 WHERE id='alpha';
             INSERT INTO rs_page VALUES('alpha','a1',825,825,'partial','  ',NULL,'d825','[]','[]');"
        ).unwrap();
        db.execute(
            "WITH RECURSIVE pages(p) AS (VALUES(1) UNION ALL SELECT p+1 FROM pages WHERE p<824)
             INSERT INTO rs_page SELECT 'alpha','a1',p,p,'ready',p || ?1,NULL,'d' || p,'[]','[]' FROM pages",
            [paragraph.repeat(3)]
        ).unwrap();
        db.execute_batch(
            "WITH RECURSIVE chapters(n) AS (VALUES(0) UNION ALL SELECT n+1 FROM chapters WHERE n<25)
             INSERT INTO rs_chapter SELECT 'alpha','a1','ch-' || n,'ai','归并排序 ' || n,
             32*n+1,MIN(32*n+32,824),n FROM chapters;"
        ).unwrap();
    }
    let quote = estimate_real(&state, &draft);
    check_reuse(&quote, 0, true);
    let id = review::start(state.clone(), from_quote(&quote), noop_emitter())
        .unwrap()
        .id;
    let done = tokio::time::timeout(Duration::from_secs(120), async {
        while state.tasks.lock().unwrap().contains_key(&id) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        task_get(&state.db.lock().unwrap(), &id).unwrap().task
    })
    .await
    .unwrap();
    assert_eq!(done.status, TaskStatus::Completed, "{done:?}");
    let mut overview = 0;
    let mut compose = 0;
    let mut read = Vec::new();
    let mut written = Vec::new();
    let claim = |f: &Value| f["claim"].as_str().unwrap().to_owned();
    for call in posted(&server, 0).await {
        match call["kind"].as_str().unwrap() {
            "overview" => {
                overview += 1;
                read.extend(call["facts"].as_array().unwrap().iter().map(claim));
            }
            "compose" => {
                compose += 1;
                for g in call["groups"].as_array().unwrap() {
                    written.extend(g["facts"].as_array().unwrap().iter().map(claim));
                }
            }
            kind => panic!("unexpected direct-source request {kind}"),
        }
    }
    eprintln!("824 synthetic pages: {overview} overview + {compose} compose");
    assert!(overview + compose < 100);
    let expected = (1..=824)
        .map(|page| format!("{page}{}", paragraph.repeat(3)))
        .collect::<Vec<_>>();
    assert_eq!(read, expected);
    assert_eq!(written, expected);
    assert_eq!(count(&state, "rs_review_analysis"), 0);
}

#[tokio::test]
async fn b3_tariff_change_stops_before_next_affected_request() {
    use std::sync::atomic::AtomicI64;
    // Thursday, Beijing time. A quote can expire on a price drop as well.
    let morning = 3_600_000;
    let noon = 14_400_000;
    for (switch_after, allowed, stopped, stable_main, boundary) in [
        (1, 1, "analysis-1", false, morning),
        (2, 2, "overview", false, morning),
        (3, 3, "compose", false, morning),
        (4, 4, "compose", false, morning),
        (1, 4, "compose", true, morning),
        (1, 1, "analysis-1", false, noon),
    ] {
        let server = MockServer::start().await;
        let clock = Arc::new(AtomicI64::new(boundary - 1));
        let next = clock.clone();
        let calls = AtomicUsize::new(0);
        Mock::given(method("POST"))
            .respond_with(move |req: &Request| {
                if calls.fetch_add(1, Ordering::SeqCst) + 1 == switch_after {
                    next.store(boundary, Ordering::SeqCst);
                }
                Reply("success").respond(req)
            })
            .mount(&server)
            .await;
        let dir = tempdir().unwrap();
        let (state, mut draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
        configure_deepseek_roles(&state, &server.uri(), Some(&server.uri()), "zh-CN", None);
        if stable_main {
            let db = state.db.lock().unwrap();
            let mut settings = crate::settings::get_settings(&db).unwrap();
            let target = settings.roles.get_mut(&ModelRole::Main).unwrap();
            target.model = "gpt-4o".into();
            db.execute(
                "UPDATE provider SET kind='openai_compatible' WHERE id=?1",
                [&target.provider_id],
            )
            .unwrap();
            set_settings(&db, &settings).unwrap();
        }
        draft.parts.truncate(2);
        draft.parts[0].range.end_page = 2;
        draft.detail = ReviewDetail::Deep;
        let claim = |request: &ReviewStart| {
            run::claim_with(
                &mut state.db.lock().unwrap(),
                state.secrets.as_ref(),
                request,
                crate::materials::review_source::resolve_sources,
            )
            .unwrap()
            .0
        };
        quote::PRICE_CLOCK
            .scope(clock, async {
                let lease = state.begin_workspace_lease().unwrap();
                let (req, initial) = real_fixture(&state, &draft);
                let task = claim(&req);
                let result = crate::tasks::runner::execute_task_loop(
                    &state,
                    &task.id,
                    CancellationToken::new(),
                    &lease,
                    noop_emitter(),
                )
                .await;
                let wire = posted(&server, 0).await;
                assert_eq!(wire.len(), allowed, "{stopped}");
                assert_eq!(result.unwrap_err().code, "review_quote_stale");
                let detail = task_get(&state.db.lock().unwrap(), &task.id).unwrap();
                assert_eq!(detail.task.status, TaskStatus::Failed);
                assert_eq!(
                    detail.task.error_code.as_deref(),
                    Some("review_quote_stale")
                );
                assert_eq!(detail.task.actual_prompt_tokens, allowed as u64 * 12);
                let failed = detail
                    .steps
                    .iter()
                    .find(|s| s.status == TaskStepStatus::Failed)
                    .unwrap();
                assert_eq!(failed.step_key, stopped);
                assert_eq!(failed.error_code.as_deref(), Some("review_quote_stale"));
                let stored: Option<String> = state
                    .db
                    .lock()
                    .unwrap()
                    .query_row(
                        "SELECT output_json FROM task_step WHERE id=?1",
                        [&failed.id],
                        |row| row.get(0),
                    )
                    .unwrap();
                let journal: Value =
                    serde_json::from_str(stored.as_deref().unwrap_or("{}")).unwrap();
                assert!(journal["sending"].is_null());
                assert_eq!(
                    journal["done"].as_object().map_or(0, |v| v.len()),
                    usize::from(allowed == 4)
                );
                assert_eq!(count(&state, "llm_usage"), allowed as i64);
                assert_eq!(count(&state, "artifact"), 0);
                let pages = allowed.min(2);
                assert_eq!(count(&state, "rs_review_analysis"), pages as i64);
                let fresh = estimate_real(&state, &draft);
                check_reuse(&fresh, pages as u64, pages == 2);
                let (before, after) = if boundary == noon { (4, 2) } else { (2, 4) };
                for (quote, rate) in [(&initial, before), (&fresh, after)] {
                    let line = quote.lines.last().unwrap();
                    let expected = (line.prompt_tokens + 4 * line.completion_tokens) * rate;
                    assert_eq!(line.cost_cny, Some(expected as f64 / 1_000_000.0));
                }
                let retry = claim(&from_quote(&fresh));
                let done = crate::tasks::runner::execute_task_loop(
                    &state,
                    &retry.id,
                    CancellationToken::new(),
                    &lease,
                    noop_emitter(),
                )
                .await
                .unwrap();
                assert_eq!(done.status, TaskStatus::Completed);
                let billed = posted(&server, allowed).await;
                assert_eq!(billed.len(), 5 - pages);
                assert_eq!(
                    billed.iter().filter(|v| v["kind"] == "analysis").count(),
                    2 - pages
                );
                assert_eq!(billed.last().unwrap()["kind"], "verify");
                assert_eq!(count(&state, "llm_usage"), (allowed + 5 - pages) as i64);
            })
            .await;
    }
}

#[tokio::test]
async fn b7_isolate_misattributed_content_after_removing_a_material() {
    let server = mock("misattribute").await;
    let dir = tempdir().unwrap();
    let (state, mut draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
    draft.parts.truncate(2);
    draft.parts[0].range.end_page = 2;
    let (_, cold) = real_fixture(&state, &draft);
    let both = send_quote(&state, &cold).await;
    assert_eq!(both.status, TaskStatus::Completed);
    let before = posted(&server, 0).await;
    draft.parts.truncate(1);
    let hot = estimate_real(&state, &draft);
    check_reuse(&hot, 1, true);
    let alpha = send_quote(&state, &hot).await;
    assert_eq!(alpha.status, TaskStatus::Completed);
    let later = posted(&server, before.len()).await;
    let doc = artifact_get(
        &state.db.lock().unwrap(),
        alpha.artifact_id.as_ref().unwrap(),
    )
    .unwrap();
    assert_eq!(later.len(), 2);
    let leaked = (
        json!(later).to_string().contains("beta-3"),
        doc.content_md.contains("beta-3"),
    );
    assert_eq!(leaked, (false, false));
    assert!(!doc.metadata_json.contains("beta"));
    assert_eq!(before.len(), 4);
    for (i, marker) in ["alpha-2", "beta-3"].iter().enumerate() {
        assert_eq!(before[i]["kind"], "analysis");
        let units = before[i]["units"].as_array().unwrap();
        assert_eq!(units.len(), 1);
        assert!(units[0]["text"].as_str().unwrap().contains(marker));
    }
    assert_eq!(both.actual_prompt_tokens, 4 * 12);
    assert_eq!(alpha.actual_prompt_tokens, 2 * 12);
    assert_eq!(count(&state, "llm_usage"), 6);
    assert_eq!(count(&state, "rs_review_analysis"), 2);
}

#[tokio::test]
async fn b7_page_isolation_after_narrowing_excludes_short_markers() {
    let server = mock("cross-page").await;
    let dir = tempdir().unwrap();
    let (state, mut draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
    draft.parts.truncate(2);
    draft.parts[0].range.end_page = 3;
    real_fixture(&state, &draft);
    draft.parts.truncate(1);
    state.db.lock().unwrap().execute(
        "UPDATE rs_page SET local_text='KS_A10 圈组不能斜连。' WHERE page=3 AND material_id='alpha'", []
    ).unwrap();
    let first = send_quote(&state, &estimate_real(&state, &draft)).await;
    assert_eq!(first.status, TaskStatus::Completed);
    let before = posted(&server, 0).await;
    draft.parts[0].range.end_page = 2;
    let hot = estimate_real(&state, &draft);
    check_reuse(&hot, 1, true);
    let later = send_quote(&state, &hot).await;
    assert_eq!(later.status, TaskStatus::Completed);
    let sent = posted(&server, before.len()).await;
    let doc = artifact_get(
        &state.db.lock().unwrap(),
        later.artifact_id.as_ref().unwrap(),
    )
    .unwrap();
    assert_eq!(sent.len(), 2);
    for marker in ["KS_A10", "圈组不能斜连。"] {
        assert!(json!(before).to_string().contains(marker));
        assert_eq!(
            (
                json!(sent).to_string().contains(marker),
                doc.content_md.contains(marker)
            ),
            (false, false)
        );
    }
    assert_eq!(before.len(), 4);
    assert_eq!(before[0]["units"].as_array().unwrap().len(), 1);
    assert_eq!(before[1]["units"].as_array().unwrap().len(), 1);
    assert_eq!(before[1]["units"][0]["text"], "KS_A10 圈组不能斜连。");
    assert_eq!(count(&state, "llm_usage"), 6);
}

#[tokio::test]
async fn b7_page_isolation_budgets_each_wire_batch() {
    for (text, limits) in [
        ("归并排序".to_owned(), vec![512]),
        ("归并排序".repeat(100), vec![1000]),
        ("归并排序".repeat(1400), vec![3200]),
        ("分治归并排序".repeat(2900), vec![3200, 3200]),
    ] {
        let server = mock("success").await;
        let dir = tempdir().unwrap();
        let (state, mut draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
        draft.parts.truncate(1);
        draft.parts[0].range.end_page = 2;
        one_page(&state, draft.clone(), &text);
        let quote = estimate_real(&state, &draft);
        let line = &quote.lines[0];
        assert_eq!(line.kind, QuoteKind::Analysis);
        assert_eq!(line.completion_tokens, limits.iter().sum::<u64>());
        assert_eq!(
            send_quote(&state, &quote).await.status,
            TaskStatus::Completed
        );
        let wire = server.received_requests().await.unwrap();
        assert_eq!(wire.len(), limits.len() + 2);
        let mut input = 0;
        let mut rebuilt = String::new();
        for (request, output) in wire.iter().zip(limits) {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            let msg = wire_input(request);
            assert_eq!(msg["kind"], "analysis");
            assert_eq!(body["max_tokens"], output);
            input += body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| {
                    crate::rag::chunker::estimate_tokens(m["content"].as_str().unwrap()) as u64 + 8
                })
                .sum::<u64>();
            let slices = msg["units"].as_array().unwrap();
            if text.len() > 5000 {
                assert!(slices.len() > 1);
            }
            for s in slices {
                rebuilt.push_str(s["text"].as_str().unwrap());
            }
        }
        assert_eq!(text, rebuilt);
        assert_eq!(line.prompt_tokens, input);
        let cost = crate::providers::estimate_usage_cost_cny(
            Some("deepseek"),
            "deepseek-chat",
            input,
            line.completion_tokens,
            quote::pricing_now(),
        );
        assert!((line.cost_cny.unwrap() - cost).abs() < 1e-9);
    }
}

#[tokio::test]
async fn b7_page_isolation_old_cache_and_frozen_run_require_a_new_quote() {
    use crate::skills::executor::review::Evidence;
    use sha2::{Digest, Sha256};
    let server = mock("success").await;
    let dir = tempdir().unwrap();
    let (state, mut draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
    draft.parts.truncate(1);
    draft.parts[0].range.end_page = 2;
    let text = "归并排序";
    let req = one_page(&state, draft.clone(), text);
    let id = review::start(state.clone(), req, noop_emitter())
        .unwrap()
        .id;
    let old = finished(&state, &id).await.artifact_id.unwrap();
    let hot = estimate_real(&state, &draft);
    check_reuse(&hot, 1, true);
    let task = {
        let mut db = state.db.lock().unwrap();
        let (task, _) = run::claim_with(
            &mut db,
            state.secrets.as_ref(),
            &from_quote(&hot),
            crate::materials::review_source::resolve_sources,
        )
        .unwrap();
        assert_eq!(recover_interrupted_tasks(&db).unwrap(), 1);
        let (key, engine, raw): (String, String, String) = db
            .query_row(
                "SELECT cache_key,engine_digest,facts_json FROM rs_review_analysis",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        let hash = |data: &[u8]| format!("{:x}", Sha256::digest(data));
        let legacy = hash(&serde_json::to_vec(&("facts-v3", "alpha", 2, "d2", engine)).unwrap());
        let entry: Value = serde_json::from_str(&raw).unwrap();
        let slices: Vec<Evidence> = serde_json::from_value(entry["slices"].clone()).unwrap();
        let digest = hash(&serde_json::to_vec(&(&legacy, text, &slices)).unwrap());
        let current = entry["digest"].as_str().unwrap();
        db.execute(
            "UPDATE rs_review_analysis SET cache_key=?1, facts_json=?2",
            params![legacy, raw.replace(current, &digest)],
        )
        .unwrap();
        let snapshot: String = db
            .query_row(
                "SELECT manifest_json FROM rs_review_run WHERE task_id=?1",
                [&task.id],
                |row| row.get(0),
            )
            .unwrap();
        let previous = snapshot.replace(&key, &legacy).replace(current, &digest);
        db.execute(
            "UPDATE rs_review_run SET manifest_json=?1,digest=?2 WHERE task_id=?3",
            params![previous, hash(previous.as_bytes()), task.id],
        )
        .unwrap();
        task.id
    };
    let _ = resume_task_to_completion(state.clone(), task.clone(), noop_emitter()).await;
    assert_eq!(
        finished(&state, &task).await.error_code.as_deref(),
        Some("review_quote_stale")
    );
    check_reuse(&estimate_real(&state, &draft), 0, false);
    assert_eq!(posted(&server, 0).await.len(), 3);
    assert!(artifact_get(&state.db.lock().unwrap(), &old).is_ok());
}

#[tokio::test]
async fn b7_hot_styles_and_reindex_only_charge_changed_page() {
    let server = mock("success").await;
    let dir = tempdir().unwrap();
    let (state, mut draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
    draft.parts.truncate(2);
    let (_, cold) = real_fixture(&state, &draft);
    let before = estimate_real(&state, &draft);
    check_reuse(&cold, 0, false);
    let first = send_quote(&state, &cold).await;
    let original = first.artifact_id.unwrap();
    let old_doc = artifact_get(&state.db.lock().unwrap(), &original).unwrap();
    assert_eq!(posted(&server, 0).await.len(), 48);
    assert_eq!(
        review::start(state.clone(), from_quote(&before), noop_emitter())
            .unwrap_err()
            .code,
        "review_quote_stale"
    );
    assert_eq!(count(&state, "task"), 1);
    let mut offset = 48;
    draft.custom_prompt = Some("new-writing-guidance".into());
    draft.out_lang = ReviewLanguage::EnUs;
    draft.detail = ReviewDetail::Brief;
    for style in [
        ReviewStyle::Layered,
        ReviewStyle::Cram,
        ReviewStyle::Exam,
        ReviewStyle::Primer,
    ] {
        for part in &mut draft.parts {
            part.style = style;
        }
        let q = estimate_real(&state, &draft);
        check_reuse(&q, 46, true);
        let done = send_quote(&state, &q).await;
        assert_eq!(done.status, TaskStatus::Completed, "{done:?}");
        let requests = posted(&server, offset).await;
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0]["kind"], "overview");
        assert_eq!(requests[1]["kind"], "compose");
        assert_eq!(requests[1]["groups"][0]["style"], json!(style));
        assert_eq!(done.actual_prompt_tokens, 24);
        offset += 2;
    }
    state.db.lock().unwrap().execute_batch("UPDATE rs_source SET is_current=0 WHERE material_id='alpha';
        INSERT INTO rs_source VALUES ('alpha','a2','a1','alpha','new',50,1,2);
        INSERT INTO rs_page SELECT material_id,'a2',page,reader_page,state,local_text,NULL,page_digest,'[]',warnings_json FROM rs_page WHERE material_id='alpha';
        UPDATE rs_page SET page_digest='revised', local_text='new text alpha-48' WHERE revision='a2' AND page=48;
        INSERT INTO rs_image VALUES('alpha','newImg','newDigest','private/path2','image/png',1);
        INSERT INTO rs_page_image VALUES('alpha','a2',2,0,'newImg','embedded');").unwrap();
    draft.parts[0].range.revision = "a2".into();
    draft.parts[1].style = ReviewStyle::Exam;
    let q = estimate_real(&state, &draft);
    check_reuse(&q, 45, false);
    let done = send_quote(&state, &q).await;
    let requests = posted(&server, offset).await;
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0]["units"].as_array().unwrap().len(), 1);
    assert_eq!(requests[0]["units"][0]["text"], "new text alpha-48");
    let current = artifact_get(&state.db.lock().unwrap(), &done.artifact_id.unwrap()).unwrap();
    let meta: Value = serde_json::from_str(&current.metadata_json).unwrap();
    let review: ReviewMeta = serde_json::from_value(meta["reviewV1"].clone()).unwrap();
    assert!(
        review
            .refs
            .iter()
            .any(|r| r.image_id.as_deref() == Some("newImg"))
    );
    assert!(review.refs.iter().all(|r| r.chunk_id.is_none()));
    assert!(current.content_md.contains("### Exam practice"));
    offset += 3;
    draft.parts.truncate(1);
    state
        .db
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO rs_chapter VALUES('alpha','a2','chap','manual','新目录',2,48,0)",
            [],
        )
        .unwrap();
    let q = estimate_real(&state, &draft);
    check_reuse(&q, 45, true);
    let done = send_quote(&state, &q).await;
    let current = artifact_get(&state.db.lock().unwrap(), &done.artifact_id.unwrap()).unwrap();
    assert!(!current.metadata_json.contains("beta"));
    assert!(
        !json!(posted(&server, offset).await)
            .to_string()
            .contains("归并应用例题")
    );
    let old = artifact_get(&state.db.lock().unwrap(), &original).unwrap();
    assert_eq!(old.content_md, old_doc.content_md);
    assert_eq!(old.metadata_json, old_doc.metadata_json);
    assert_eq!(count(&state, "rs_review_version"), 7);
    assert_eq!(count(&state, "llm_usage"), (offset + 2) as i64);
}

#[tokio::test]
async fn b7_sparse_misses_send_only_each_missing_page() {
    let server = mock("success").await;
    let dir = tempdir().unwrap();
    let (state, draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
    let (_, cold) = real_fixture(&state, &draft);
    assert_eq!(
        send_quote(&state, &cold).await.status,
        TaskStatus::Completed
    );
    let removed = state
        .db
        .lock()
        .unwrap()
        .execute(
            "DELETE FROM rs_review_analysis WHERE material_id='alpha' AND page IN (2,24,48)",
            [],
        )
        .unwrap();
    assert_eq!(removed, 3);
    let q = estimate_real(&state, &draft);
    check_reuse(&q, 43, false);
    let done = send_quote(&state, &q).await;
    assert_eq!(done.status, TaskStatus::Completed);
    let calls = posted(&server, 48).await;
    assert_eq!(calls.len(), 5);
    for (call, page) in calls.iter().zip([2, 24, 48]) {
        assert_eq!(call["kind"], "analysis");
        assert_eq!(call["units"].as_array().unwrap().len(), 1);
        assert_eq!(
            call["units"][0]["text"],
            format!("卡诺图 alpha-{page} 归并排序")
        );
    }
    assert_eq!(calls[3]["kind"], "overview");
    assert_eq!(calls[4]["kind"], "compose");
    assert_eq!(done.actual_prompt_tokens, 60);
}

#[tokio::test]
async fn b7_long_page_reuses_all_slices_and_rejects_damaged_frozen_input() {
    let server = mock("success").await;
    let dir = tempdir().unwrap();
    let (state, mut draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
    draft.parts.truncate(1);
    draft.parts[0].range.end_page = 2;
    let req = one_page(&state, draft.clone(), &"分治归并排序".repeat(2900));
    let id = review::start(state.clone(), req, noop_emitter())
        .unwrap()
        .id;
    assert_eq!(finished(&state, &id).await.status, TaskStatus::Completed);
    assert_eq!(posted(&server, 0).await.len(), 4);
    draft.parts[0].style = ReviewStyle::Primer;
    let hot = estimate_real(&state, &draft);
    check_reuse(&hot, 1, true);
    assert_eq!(send_quote(&state, &hot).await.status, TaskStatus::Completed);
    let next = estimate_real(&state, &draft);
    let task_id = {
        let mut db = state.db.lock().unwrap();
        let (task, claimed) = run::claim_with(
            &mut db,
            state.secrets.as_ref(),
            &from_quote(&next),
            crate::materials::review_source::resolve_sources,
        )
        .unwrap();
        assert!(claimed);
        assert_eq!(recover_interrupted_tasks(&db).unwrap(), 1);
        db.execute("UPDATE task_step SET input_json=replace(input_json,'分治','damaged') WHERE task_id=?1 AND step_key='overview'",[&task.id]).unwrap();
        task.id
    };
    let _ = resume_task_to_completion(state.clone(), task_id.clone(), noop_emitter()).await;
    let blocked = finished(&state, &task_id).await;
    assert_eq!(blocked.error_code.as_deref(), Some("review_quote_stale"));
    assert_eq!(posted(&server, 4).await.len(), 2);
    assert_eq!(count(&state, "rs_review_version"), 2);
}

#[tokio::test]
async fn b7_corruption_and_model_changes_invalidate_quotes_and_charge_misses_only() {
    let server = mock("success").await;
    let dir = tempdir().unwrap();
    let (state, draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
    let (_, cold) = real_fixture(&state, &draft);
    assert_eq!(
        send_quote(&state, &cold).await.status,
        TaskStatus::Completed
    );
    let hot = estimate_real(&state, &draft);
    state.db.lock().unwrap().execute("UPDATE rs_review_analysis SET facts_json=replace(facts_json,'分治','tamper') WHERE page=48",[]).unwrap();
    assert_eq!(
        review::start(state.clone(), from_quote(&hot), noop_emitter())
            .unwrap_err()
            .code,
        "review_quote_stale"
    );
    assert_eq!(count(&state, "task"), 1);
    let next = estimate_real(&state, &draft);
    check_reuse(&next, 45, false);
    assert_eq!(
        send_quote(&state, &next).await.status,
        TaskStatus::Completed
    );
    let sent = posted(&server, 48).await;
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[0]["units"].as_array().unwrap().len(), 1);
    assert!(!json!(sent).to_string().contains("tamper"));
    let hot = estimate_real(&state, &draft);
    check_reuse(&hot, 46, true);
    {
        let db = state.db.lock().unwrap();
        let mut settings = crate::settings::get_settings(&db).unwrap();
        settings.roles.get_mut(&ModelRole::Main).unwrap().model = "different-model".into();
        set_settings(&db, &settings).unwrap();
    }
    check_reuse(&estimate_real(&state, &draft), 0, false);
    assert_eq!(
        review::start(state.clone(), from_quote(&hot), noop_emitter())
            .unwrap_err()
            .code,
        "review_quote_stale"
    );
}

#[tokio::test]
async fn b7_late_cold_writer_preserves_refresh_but_repairs_damaged_evidence() {
    for corrupt in [false, true] {
        let server = MockServer::start().await;
        let calls = AtomicUsize::new(0);
        Mock::given(method("POST"))
            .respond_with(move |req: &Request| {
                let mode = match calls.fetch_add(1, Ordering::SeqCst) {
                    0..=2 => "refreshed",
                    5 => "unsafe",
                    _ => "success",
                };
                Reply(mode).respond(req)
            })
            .mount(&server)
            .await;
        let dir = tempdir().unwrap();
        let (state, mut draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
        draft.parts.truncate(1);
        draft.parts[0].range.end_page = 2;
        let text = "归并排序按分治法合并";
        let cold = one_page(&state, draft.clone(), text);
        let id = {
            let mut db = state.db.lock().unwrap();
            let (task, claimed) = run::claim_with(
                &mut db,
                state.secrets.as_ref(),
                &cold,
                crate::materials::review_source::resolve_sources,
            )
            .unwrap();
            assert!(claimed);
            assert_eq!(recover_interrupted_tasks(&db).unwrap(), 1);
            task.id
        };
        let mut force = draft.clone();
        force.force_reanalysis = true;
        let published = send_quote(&state, &estimate_real(&state, &force)).await;
        assert_eq!(published.status, TaskStatus::Completed);
        let fresh = estimate_real(&state, &draft);
        check_reuse(&fresh, 1, true);
        if corrupt {
            use crate::skills::executor::review::Evidence;
            // Keep the checksum internally consistent. Only slice validation
            // can detect this entry's forged extract.
            let db = state.db.lock().unwrap();
            let (key, raw): (String, String) = db
                .query_row(
                    "SELECT cache_key,facts_json FROM rs_review_analysis",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            let entry: Value = serde_json::from_str(&raw).unwrap();
            let mut slices: Vec<Evidence> =
                serde_json::from_value(entry["slices"].clone()).unwrap();
            slices[0].facts[0].quote = "篡改".into();
            use sha2::{Digest, Sha256};
            let digest = format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(&(key, text, &slices)).unwrap())
            );
            let damaged = json!({"digest":digest,"slices":slices});
            db.execute(
                "UPDATE rs_review_analysis SET facts_json=?1",
                [damaged.to_string()],
            )
            .unwrap();
        }
        let _ = resume_task_to_completion(state.clone(), id.clone(), noop_emitter()).await;
        let failed = finished(&state, &id).await;
        assert_eq!(failed.status, TaskStatus::Failed);
        assert_eq!(failed.actual_prompt_tokens, 3 * 12);
        let later = posted(&server, 3).await;
        assert_eq!(later.len(), 3);
        assert_eq!(later[0]["kind"], "analysis");
        assert_eq!(later[1]["facts"][0]["claim"], "分治");
        assert_eq!(later[2]["kind"], "compose");
        assert_eq!(count(&state, "rs_review_version"), 1);
        let hot = estimate_real(&state, &draft);
        check_reuse(&hot, 1, true);
        assert_eq!(fresh.digest == hot.digest, !corrupt);
        assert_eq!(send_quote(&state, &hot).await.status, TaskStatus::Completed);
        let reuse = posted(&server, 6).await;
        assert_eq!(reuse.len(), 2);
        assert_eq!(
            reuse[0]["facts"][0]["claim"],
            if corrupt { "分治" } else { "刷新分治" }
        );
        assert_eq!(count(&state, "llm_usage"), 8);
    }
}

#[tokio::test]
async fn b7_failed_forced_reanalysis_does_not_replace_previous_facts() {
    let server = MockServer::start().await;
    let changed = Arc::new(AtomicBool::new(false));
    let force = changed.clone();
    let fail = AtomicBool::new(true);
    Mock::given(method("POST"))
        .respond_with(move |req: &Request| {
            let payload = wire_input(req);
            let revised = force.load(Ordering::SeqCst);
            let mode =
                if revised && payload["kind"] == "compose" && fail.swap(false, Ordering::SeqCst) {
                    "unsafe"
                } else if revised {
                    "refreshed"
                } else {
                    "success"
                };
            Reply(mode).respond(req)
        })
        .mount(&server)
        .await;
    let dir = tempdir().unwrap();
    let (state, mut draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
    draft.parts.truncate(2);
    let (_, cold) = real_fixture(&state, &draft);
    let first = send_quote(&state, &cold).await;
    assert_eq!(first.status, TaskStatus::Completed);
    changed.store(true, Ordering::SeqCst);
    draft.parts.truncate(1);
    let cached = estimate_real(&state, &draft);
    let mut force = draft.clone();
    force.force_reanalysis = true;
    let q = estimate_real(&state, &force);
    check_reuse(&q, 0, false);
    let failed = send_quote(&state, &q).await;
    assert_eq!(failed.status, TaskStatus::Failed);
    assert_eq!(failed.error_code.as_deref(), Some("review_quote_stale"));
    assert_eq!(count(&state, "rs_review_version"), 1);
    assert_eq!(estimate_real(&state, &draft).digest, cached.digest);
    let requests = posted(&server, 48).await;
    assert_eq!(requests.len(), 47);
    assert_eq!(
        requests.iter().filter(|v| v["kind"] == "analysis").count(),
        45
    );
    assert!(!json!(requests).to_string().contains("beta"));
    let refreshed_count = || {
        state
            .db
            .lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM rs_review_analysis WHERE facts_json LIKE '%刷新分治%'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
    };
    assert_eq!(refreshed_count(), 0);
    let step = task_get(&state.db.lock().unwrap(), &failed.id)
        .unwrap()
        .steps
        .into_iter()
        .find(|s| s.status == TaskStepStatus::Failed)
        .unwrap();
    assert_eq!(step.step_kind, "compose");
    review::retry_uncertain(
        state.clone(),
        failed.id.clone(),
        step.id,
        step.attempts,
        noop_emitter(),
    )
    .await
    .unwrap();
    let done = finished(&state, &failed.id).await;
    assert_eq!(done.status, TaskStatus::Completed, "{done:?}");
    assert_eq!(done.actual_prompt_tokens, 48 * 12);
    assert_eq!(posted(&server, 95).await.len(), 1);
    assert_eq!(refreshed_count(), 45);
    assert_eq!(count(&state, "rs_review_version"), 2);
    assert_eq!(
        review::start(state.clone(), from_quote(&cached), noop_emitter())
            .unwrap_err()
            .code,
        "review_quote_stale"
    );
    assert!(
        artifact_get(
            &state.db.lock().unwrap(),
            first.artifact_id.as_ref().unwrap()
        )
        .is_ok()
    );
}

#[tokio::test]
async fn b7_frozen_facts_survive_cache_refresh_and_uncertain_retry() {
    for mixed in [false, true] {
        let server = MockServer::start().await;
        let n = AtomicUsize::new(0);
        Mock::given(method("POST"))
            .respond_with(move |req: &Request| {
                let fail =
                    wire_input(req)["kind"] == "compose" && n.fetch_add(1, Ordering::SeqCst) == 1;
                Reply(if fail { "unsafe" } else { "success" }).respond(req)
            })
            .mount(&server)
            .await;
        let dir = tempdir().unwrap();
        let (state, mut draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
        let (_, cold) = real_fixture(&state, &draft);
        assert_eq!(
            send_quote(&state, &cold).await.status,
            TaskStatus::Completed
        );
        if mixed {
            state
                .db
                .lock()
                .unwrap()
                .execute("DELETE FROM rs_review_analysis WHERE page=48", [])
                .unwrap();
        }
        draft.parts[1].style = ReviewStyle::Exam;
        let q = estimate_real(&state, &draft);
        check_reuse(&q, if mixed { 45 } else { 46 }, !mixed);
        let id = {
            let mut db = state.db.lock().unwrap();
            let (task, claimed) = run::claim_with(
                &mut db,
                state.secrets.as_ref(),
                &from_quote(&q),
                crate::materials::review_source::resolve_sources,
            )
            .unwrap();
            assert!(claimed);
            db.execute("DELETE FROM rs_review_analysis", []).unwrap();
            assert_eq!(recover_interrupted_tasks(&db).unwrap(), 1);
            task.id
        };
        let _ = resume_task_to_completion(state.clone(), id.clone(), noop_emitter()).await;
        let failed = finished(&state, &id).await;
        assert_eq!(failed.status, TaskStatus::Failed, "{failed:?}");
        let step = task_get(&state.db.lock().unwrap(), &id)
            .unwrap()
            .steps
            .into_iter()
            .find(|s| s.status == TaskStepStatus::Failed)
            .unwrap();
        assert_eq!(step.step_kind, "compose");
        state
            .db
            .lock()
            .unwrap()
            .execute("DELETE FROM rs_review_analysis", [])
            .unwrap();
        assert!(
            retry_failed_task_to_completion(state.clone(), id.clone(), noop_emitter())
                .await
                .is_err()
        );
        review::retry_uncertain(
            state.clone(),
            id.clone(),
            step.id,
            step.attempts,
            noop_emitter(),
        )
        .await
        .unwrap();
        let done = finished(&state, &id).await;
        assert_eq!(done.status, TaskStatus::Completed, "{done:?}");
        let calls = posted(&server, 48).await;
        let n = usize::from(mixed);
        assert_eq!(calls.len(), n + 3);
        assert_eq!(calls[n]["kind"], "overview");
        assert_eq!(calls[n + 1], calls[n + 2]);
        assert!(json!(calls[n + 1]).to_string().contains("归并应用例题"));
        assert_eq!(done.actual_prompt_tokens, 12 * (n + 3) as u64);
        assert_eq!(count(&state, "rs_review_analysis"), 0);
    }
}

fn real_fixture(state: &Arc<AppState>, draft: &ReviewDraft) -> (ReviewStart, ReviewQuote) {
    let db = state.db.lock().unwrap();
    for page in manifest::sample(
        &draft.parts[..2]
            .iter()
            .map(|p| p.range.clone())
            .collect::<Vec<_>>(),
    ) {
        let chunks = if page.page == 2 {
            json!(["c1", "outside", "missing"])
        } else {
            json!([])
        };
        db.execute(
            "INSERT INTO rs_page VALUES(?1,?2,?3,?4,?5,?6,NULL,?7,?8,'[]')",
            params![
                page.material_id,
                page.revision,
                page.page,
                page.reader_page,
                page.state,
                page.text,
                page.page_digest,
                chunks.to_string()
            ],
        )
        .unwrap();
    }
    db.execute_batch(
        r#"UPDATE material SET title='C:\private\排序' WHERE id='alpha';
        INSERT INTO section VALUES('selected','alpha',NULL,1,1,'内',2,2);
        INSERT INTO section VALUES('other','alpha',NULL,2,1,'外',1,1);
        INSERT INTO chunk VALUES('c1','selected','alpha',1,'分治',2,2,NULL,12);
        INSERT INTO chunk VALUES('outside','other','alpha',2,'禁止',1,2,NULL,12);
        INSERT INTO rs_image VALUES('alpha','img','digest','private/path','image/png',1);
        INSERT INTO rs_page_image VALUES('alpha','a1',2,0,'img','embedded');
        INSERT INTO rs_page_image VALUES('alpha','a1',2,1,'img','embedded');
    "#,
    )
    .unwrap();
    let quote = review::estimate(&db, state.secrets.as_ref(), draft).unwrap();
    (
        ReviewStart {
            quote_id: quote.quote_id.clone(),
            digest: quote.digest.clone(),
            request_id: "confirm".into(),
        },
        quote,
    )
}

async fn finished(state: &Arc<AppState>, task: &str) -> TaskView {
    tokio::time::timeout(Duration::from_secs(20), async {
        while state.tasks.lock().unwrap().contains_key(task) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        task_get(&state.db.lock().unwrap(), task).unwrap().task
    })
    .await
    .unwrap()
}

fn one_page(state: &Arc<AppState>, mut draft: ReviewDraft, text: &str) -> ReviewStart {
    draft.parts.truncate(1);
    draft.parts[0].range.end_page = 2;
    let db = state.db.lock().unwrap();
    db.execute(
        "INSERT INTO rs_page VALUES('alpha','a1',2,2,'ready',?1,NULL,'d2','[]','[]')",
        [text],
    )
    .unwrap();
    let q = review::estimate(&db, state.secrets.as_ref(), &draft).unwrap();
    ReviewStart {
        request_id: "one".into(),
        quote_id: q.quote_id,
        digest: q.digest,
    }
}

#[tokio::test]
async fn b5_no_personal_reads_during_review_generation_or_recovery() {
    use rusqlite::ffi;
    use std::ffi::{CStr, c_char, c_void};
    static READS: AtomicUsize = AtomicUsize::new(0);
    unsafe extern "C" fn audit(
        _: *mut c_void,
        action: i32,
        table: *const c_char,
        _: *const c_char,
        _: *const c_char,
        _: *const c_char,
    ) -> i32 {
        if action == ffi::SQLITE_READ && !table.is_null() {
            // SAFETY: SQLite supplies a NUL-terminated table name valid for this call.
            let table = unsafe { CStr::from_ptr(table) }.to_bytes();
            if table.eq_ignore_ascii_case(b"mistake") {
                READS.fetch_add(1, Ordering::SeqCst);
            }
        }
        ffi::SQLITE_OK
    }
    let server = mock("success").await;
    let dir = tempdir().unwrap();
    let (state, draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
    {
        let db = state.db.lock().unwrap();
        // SAFETY: The connection guard excludes concurrent use. The callback
        // and counter are static, and no userdata or SQLite pointers escape.
        let rc =
            unsafe { ffi::sqlite3_set_authorizer(db.handle(), Some(audit), std::ptr::null_mut()) };
        assert_eq!(rc, ffi::SQLITE_OK);
        db.prepare("SELECT id FROM mistake WHERE 0").unwrap();
        assert!(READS.swap(0, Ordering::SeqCst) > 0);
    }
    let (req, _) = real_fixture(&state, &draft);
    let task = review::start(state.clone(), req.clone(), noop_emitter()).unwrap();
    {
        let db = state.db.lock().unwrap();
        assert_eq!(task_get(&db, &task.id).unwrap().task.id, task.id);
        assert_eq!(task_list(&db, None, None).unwrap().len(), 1);
    }
    let done = finished(&state, &task.id).await;
    assert_eq!(done.status, TaskStatus::Completed);
    assert_eq!(
        review::start(state.clone(), req, noop_emitter()).unwrap(),
        done
    );
    let db = state.db.lock().unwrap();
    assert_eq!(recover_interrupted_tasks(&db).unwrap(), 0);
    assert_eq!(READS.swap(0, Ordering::SeqCst), 0, "review-only workspace");

    crate::db::ensure_research_library_course(&db).unwrap();
    db.execute(
        "INSERT INTO mistake(id,course_id,created_at,updated_at) VALUES
        ('legacy',?1,1,1),('hidden',?2,1,1)",
        [&draft.scope_id, crate::db::RESEARCH_LIBRARY_COURSE_ID],
    )
    .unwrap();
    db.execute(
        "INSERT INTO task(id,kind,scope_kind,scope_id,status,created_at,updated_at) VALUES
        ('m','skill','mistake','legacy','completed',1,1),
        ('h','skill','mistake','hidden','completed',1,1),
        ('fake','review_v1','mistake','legacy','running',1,1),
        ('research','review_v1','course',?1,'running',1,1)",
        [crate::db::RESEARCH_LIBRARY_COURSE_ID],
    )
    .unwrap();
    READS.store(0, Ordering::SeqCst);
    let detail = task_get(&db, &task.id).unwrap();
    assert_eq!(detail.task, done);
    assert!(detail.guide_units.is_none(), "page-based reviews cannot expose chapter rewrite controls");
    assert!(task_get(&db, "fake").is_err());
    assert!(task_get(&db, "research").is_err());
    assert_eq!(
        task_list(&db, Some("course"), Some(&draft.scope_id)).unwrap(),
        [done]
    );
    assert_eq!(recover_interrupted_tasks(&db).unwrap(), 0);
    assert_eq!(
        READS.load(Ordering::SeqCst),
        0,
        "review in a mixed workspace"
    );

    assert_eq!(task_get(&db, "m").unwrap().task.scope_id, "legacy");
    assert!(task_get(&db, "h").is_err());
    assert_eq!(task_list(&db, None, None).unwrap().len(), 2);
    db.execute("UPDATE task SET status='running' WHERE id IN ('m','h')", [])
        .unwrap();
    assert_eq!(recover_interrupted_tasks(&db).unwrap(), 1);
    assert_eq!(task_get(&db, "m").unwrap().task.status, TaskStatus::Paused);
    assert_eq!(
        db.query_row("SELECT status FROM task WHERE id='h'", [], |row| row
            .get::<_, String>(0))
            .unwrap(),
        "running"
    );
}

#[tokio::test]
async fn b5_cancel_between_batches_resumes_only_unfinished_work() {
    let server = mock("success").await;
    let dir = tempdir().unwrap();
    let (state, draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
    let req = one_page(&state, draft, &"分治归并排序".repeat(2900));
    let owner = state.clone();
    let reserved = Arc::new(AtomicBool::new(false));
    let observed = reserved.clone();
    let emit: TaskEmitter = Arc::new(move |event| {
        if let TaskEvent::StepCompleted {
            step_key, task_id, ..
        } = event
            && step_key == "analysis-0"
        {
            cancel_task(&owner, &task_id, &noop_emitter()).unwrap();
            observed.store(
                owner.tasks.lock().unwrap().contains_key(&task_id),
                Ordering::SeqCst,
            );
        }
    });
    let id = review::start(state.clone(), req, emit).unwrap().id;
    let stopped = finished(&state, &id).await;
    assert_eq!(stopped.status, TaskStatus::Cancelled);
    assert_eq!(stopped.error_code.as_deref(), Some("cancelled"));
    assert_eq!(stopped.completed_steps, 1);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    let detail = || task_get(&state.db.lock().unwrap(), &id).unwrap();
    let first = detail().steps.remove(0);
    assert_eq!(first.status, TaskStepStatus::Completed);
    assert_eq!(first.attempts, 1);
    let done = resume_task_to_completion(state.clone(), id.clone(), noop_emitter())
        .await
        .unwrap();
    assert!(
        reserved.load(Ordering::SeqCst),
        "the old worker owns the slot until exit"
    );
    assert_eq!(done.status, TaskStatus::Completed);
    assert_eq!(first, detail().steps[0]);
    assert_eq!(detail().steps[1].attempts, 1);
    let calls = server.received_requests().await.unwrap();
    let analyses = calls
        .iter()
        .map(wire_input)
        .filter(|v| v["kind"] == "analysis")
        .collect::<Vec<_>>();
    assert_eq!(analyses.len(), 2);
    assert_ne!(analyses[0], analyses[1]);
    assert_eq!(count(&state, "llm_usage"), calls.len() as i64);
    assert_eq!(done.actual_prompt_tokens, 12 * calls.len() as u64);

    let db = state.db.lock().unwrap();
    db.execute(
        "INSERT INTO task(id, kind, scope_kind, scope_id, status, error_code,created_at,updated_at)
          VALUES('old','skill','course','c','cancelled','cancelled',0,0)",
        [],
    )
    .unwrap();
    assert!(crate::tasks::repo::claim_task_for_resume(&db, "old").is_err());
}

#[tokio::test]
async fn b5_deleted_material_preserves_only_its_verified_review() {
    use crate::export::{ExportArtifactRequest, ExportFormat, export_artifact};
    use crate::review_contract::ReviewScopeKind;
    let server = mock("success").await;
    let dir = tempdir().unwrap();
    let (state, mut draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
    let cid = draft.scope_id.clone();
    draft.scope_kind = ReviewScopeKind::Material;
    draft.scope_id = "alpha".into();
    let range = SourceRange {
        end_page: 2,
        ..draft.parts[0].range.clone()
    };
    let req = one_page(&state, draft, "归并排序");
    let task = review::start(state.clone(), req, noop_emitter()).unwrap();
    let id = finished(&state, &task.id).await.artifact_id.unwrap();
    {
        let mut db = state.db.lock().unwrap();
        let doc = artifact_get(&db, &id).unwrap();
        assert_eq!(doc.summary.material_id.as_deref(), Some("alpha"));
        db.execute_batch("INSERT INTO artifact(id,course_id,material_id,skill_id,stage,output_type,title,content_md,out_lang,metadata_json,created_at,updated_at)
            SELECT 'legacy',course_id,material_id,skill_id,stage,output_type,title,content_md,out_lang,metadata_json,created_at,updated_at FROM artifact;").unwrap();
        crate::materials::material_delete(&mut db, "alpha").unwrap();
        assert!(crate::materials::review_source::resolve_sources(&db, &[range]).is_err());
        assert_eq!(
            artifacts_list(&db, Some(&cid), Some("alpha"), None, Some("review")).unwrap(),
            vec![doc.summary.clone()]
        );
        assert_eq!(artifact_get(&db, &id).unwrap(), doc);
        assert!(doc.content_md.contains(":::review-source"));
        assert!(artifact_get(&db, "legacy").is_err());
        assert!(artifact_delete(&db, "legacy").is_err());
    }
    let out = dir.path().join("retained.md");
    export_artifact(
        &state,
        ExportArtifactRequest {
            artifact_ids: vec![id.clone()],
            format: ExportFormat::Markdown,
            output_path: out.to_string_lossy().into(),
            include_citations: true,
            title: None,
        },
    )
    .await
    .unwrap();
    assert!(std::fs::read_to_string(out).unwrap().contains("分治"));
    let db = state.db.lock().unwrap();
    let other = course_create(&db, "其他课程", None).unwrap().id;
    let hidden = || {
        assert!(
            artifacts_list(&db, None, None, None, None)
                .unwrap()
                .is_empty()
        );
        assert!(artifact_get(&db, &id).is_err());
        assert!(artifact_delete(&db, &id).is_err());
    };
    db.execute(
        "UPDATE material SET course_id=?1 WHERE id='alpha'",
        [&other],
    )
    .unwrap();
    hidden();
    db.execute("UPDATE material SET course_id=?1 WHERE id='alpha'", [&cid])
        .unwrap();
    for (hide, restore) in [
        (
            "UPDATE course SET is_implicit=2",
            "UPDATE course SET is_implicit=0",
        ),
        (
            "UPDATE course SET deleted_at=1",
            "UPDATE course SET deleted_at=NULL",
        ),
        (
            "UPDATE artifact SET stage='research'",
            "UPDATE artifact SET stage='review'",
        ),
        (
            "UPDATE artifact SET skill_id='ks.research.old'",
            "UPDATE artifact SET skill_id='ks.review.study-guide'",
        ),
    ] {
        db.execute_batch(hide).unwrap();
        hidden();
        db.execute_batch(restore).unwrap();
    }
    artifact_delete(&db, &id).unwrap();
    hidden();
}

#[tokio::test]
async fn b5_retry_uncertain_only_resends_the_confirmed_long_page_batch() {
    let server = MockServer::start().await;
    let n = AtomicUsize::new(0);
    Mock::given(method("POST"))
        .respond_with(move |req: &Request| {
            let call = n.fetch_add(1, Ordering::SeqCst);
            Reply(if call == 1 || call == 2 {
                "truncated"
            } else {
                "success"
            })
            .respond(req)
        })
        .mount(&server)
        .await;
    let dir = tempdir().unwrap();
    let (state, draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
    let text = "分治归并排序".repeat(2900);
    let req = one_page(&state, draft, &text);
    let id = review::start(state.clone(), req, noop_emitter())
        .unwrap()
        .id;
    let failed = finished(&state, &id).await;
    assert_eq!(failed.status, TaskStatus::Failed);
    assert_eq!(failed.completed_steps, 1);
    assert_eq!(failed.error_code.as_deref(), Some("review_quote_stale"));
    let detail = || task_get(&state.db.lock().unwrap(), &id).unwrap();
    let original = detail();
    let first = &original.steps[0];
    let second = &original.steps[1];
    assert_eq!(second.status, TaskStepStatus::Failed);
    assert_eq!(second.error_code.as_deref(), Some("review_usage_uncertain"));
    assert_eq!(second.attempts, 1);
    assert_eq!(count(&state, "rs_review_analysis"), 0);
    let retry = |sid: String, attempts| {
        review::retry_uncertain(state.clone(), id.clone(), sid, attempts, noop_emitter())
    };
    assert!(retry(first.id.clone(), 1).await.is_err());
    assert!(retry(second.id.clone(), 0).await.is_err());
    assert!(retry(second.id.clone(), 2).await.is_err());
    assert!(
        retry_failed_task_to_completion(state.clone(), id.clone(), noop_emitter())
            .await
            .is_err()
    );
    assert!(
        resume_task_to_completion(state.clone(), id.clone(), noop_emitter())
            .await
            .is_err()
    );
    let sql = |stmt: &str| state.db.lock().unwrap().execute_batch(stmt).unwrap();
    sql("UPDATE rs_page SET local_text='different'");
    assert!(retry(second.id.clone(), 1).await.is_err());
    state
        .db
        .lock()
        .unwrap()
        .execute("UPDATE rs_page SET local_text=?1", [&text])
        .unwrap();
    let skill = |enabled| {
        crate::skills::skill_toggle(&state.db.lock().unwrap(), "ks.review.study-guide", enabled)
            .unwrap()
    };
    skill(false);
    assert!(retry(second.id.clone(), 1).await.is_err());
    skill(true);
    sql(
        "CREATE TRIGGER reject_retry BEFORE UPDATE OF status ON task WHEN NEW.status='running' BEGIN SELECT RAISE(ABORT,'private-trigger'); END;",
    );
    let err = retry(second.id.clone(), 1).await.unwrap_err();
    assert!(!err.message.contains("private-trigger"));
    sql("DROP TRIGGER reject_retry");
    assert_eq!(detail(), original);
    let journal = || {
        state
            .db
            .lock()
            .unwrap()
            .query_row("SELECT output_json FROM task_step WHERE ord=1", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap()
    };
    let pending = journal();
    sql(
        "UPDATE task_step SET output_json=json_set(output_json,'$.sending',printf('%064d',0)) WHERE ord=1",
    );
    assert!(retry(second.id.clone(), 1).await.is_err());
    state
        .db
        .lock()
        .unwrap()
        .execute(
            "UPDATE task_step SET output_json=?1 WHERE ord=1",
            [&pending],
        )
        .unwrap();
    sql(
        "UPDATE task_step SET output_json=(SELECT output_json FROM task_step WHERE ord=1) WHERE ord=2",
    );
    assert!(retry(second.id.clone(), 1).await.is_err());
    sql("UPDATE task_step SET output_json=NULL WHERE ord=2");
    assert_eq!(detail(), original);
    assert_eq!(journal(), pending);
    assert!(!state.tasks.lock().unwrap().contains_key(&id));
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
    let (a, b) = tokio::join!(retry(second.id.clone(), 1), retry(second.id.clone(), 1));
    assert_ne!(a.is_ok(), b.is_ok());
    assert_eq!(finished(&state, &id).await.status, TaskStatus::Failed);
    assert_eq!(detail().steps[1].attempts, 2);
    assert!(retry(second.id.clone(), 1).await.is_err());
    assert_eq!(server.received_requests().await.unwrap().len(), 3);
    assert_eq!(retry(second.id.clone(), 2).await.unwrap().id, id);
    let done = finished(&state, &id).await;
    assert_eq!(done.status, TaskStatus::Completed, "{done:?}");
    assert!(retry(second.id.clone(), 3).await.is_err());
    assert_eq!(count(&state, "rs_review_analysis"), 1);
    assert_eq!(count(&state, "artifact"), 1);
    let calls = server.received_requests().await.unwrap();
    let analysis = calls
        .iter()
        .map(wire_input)
        .filter(|m| m["kind"] == "analysis")
        .collect::<Vec<_>>();
    assert_eq!(analysis.len(), 4);
    assert_ne!(analysis[0], analysis[1]);
    assert_eq!(analysis[1], analysis[2]);
    assert_eq!(analysis[2], analysis[3]);
    assert_eq!(&detail().steps[0], first);
    assert_eq!(detail().steps[1].attempts, 3);
    assert_eq!(detail().steps[1].prompt_tokens, 36);
    assert_eq!(count(&state, "llm_usage"), calls.len() as i64);
    assert_eq!(done.actual_prompt_tokens, 12 * calls.len() as u64);
}

#[tokio::test]
async fn b5_retry_uncertain_preserves_compose_before_verify_on_pause_and_cancel() {
    for cancel in [false, true] {
        let server = MockServer::start().await;
        let n = AtomicUsize::new(0);
        Mock::given(method("POST"))
            .respond_with(move |req: &Request| {
                let fail =
                    wire_input(req)["kind"] == "verify" && n.fetch_add(1, Ordering::SeqCst) == 0;
                Reply(if fail { "badverify" } else { "success" }).respond(req)
            })
            .mount(&server)
            .await;
        let dir = tempdir().unwrap();
        let (state, mut draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
        configure_deepseek_roles(&state, &server.uri(), Some(&server.uri()), "en-US", None);
        draft.detail = ReviewDetail::Deep;
        let req = one_page(&state, draft, "归并排序");
        let id = review::start(state.clone(), req, noop_emitter())
            .unwrap()
            .id;
        assert_eq!(finished(&state, &id).await.status, TaskStatus::Failed);
        let step = {
            let mut db = state.db.lock().unwrap();
            db.execute_batch("UPDATE task SET status='running',error_code=NULL; UPDATE task_step SET status='running' WHERE status='failed'").unwrap();
            if cancel {
                crate::tasks::repo::mark_task_cancelled(&mut db, &id).unwrap();
            } else {
                recover_interrupted_tasks(&db).unwrap();
            }
            let detail = task_get(&db, &id).unwrap();
            assert_eq!(
                detail.task.error_code.as_deref(),
                Some("review_quote_stale")
            );
            detail
                .steps
                .into_iter()
                .find(|s| s.status == TaskStepStatus::Paused)
                .unwrap()
        };
        assert_eq!(step.step_kind, "compose");
        assert_eq!(step.error_code.as_deref(), Some("review_usage_uncertain"));
        assert!(
            retry_failed_task_to_completion(state.clone(), id.clone(), noop_emitter())
                .await
                .is_err()
        );
        assert!(
            resume_task_to_completion(state.clone(), id.clone(), noop_emitter())
                .await
                .is_err()
        );
        review::retry_uncertain(
            state.clone(),
            id.clone(),
            step.id,
            step.attempts,
            noop_emitter(),
        )
        .await
        .unwrap();
        let done = finished(&state, &id).await;
        assert_eq!(done.status, TaskStatus::Completed, "{done:?}");
        let kinds = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| wire_input(r)["kind"].clone())
            .collect::<Vec<_>>();
        assert_eq!(
            kinds,
            vec!["analysis", "overview", "compose", "verify", "verify"]
        );
        assert_eq!(count(&state, "llm_usage"), 5);
    }
}

#[tokio::test]
async fn b5_integrates_real_sources_once_within_confirmed_budget() {
    for english in [false, true] {
        let server = mock("success").await;
        let dir = tempdir().unwrap();
        let (state, mut draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
        if english {
            configure_deepseek_roles(&state, &server.uri(), Some(&server.uri()), "en-US", None);
            draft.out_lang = ReviewLanguage::EnUs;
            draft.detail = ReviewDetail::Deep;
        }
        draft.custom_prompt = Some("prompt-canary".into());
        let (req, quote) = real_fixture(&state, &draft);
        let done = Arc::new(AtomicUsize::new(0));
        let count_done = done.clone();
        let emit: TaskEmitter = Arc::new(move |e| {
            if matches!(e, TaskEvent::Completed { .. }) {
                count_done.fetch_add(1, Ordering::SeqCst);
            }
        });
        let task = review::start(state.clone(), req.clone(), emit.clone()).unwrap();
        assert_eq!(
            review::start(state.clone(), req.clone(), emit.clone())
                .unwrap()
                .id,
            task.id
        );
        let view = finished(&state, &task.id).await;
        assert_eq!(view.status, TaskStatus::Completed, "{view:?}");
        assert_eq!(view.completed_steps, view.total_steps);
        assert_eq!(review::start(state.clone(), req, emit).unwrap(), view);
        assert_eq!(done.load(Ordering::SeqCst), 1);
        assert_eq!(count(&state, "artifact"), 1);
        assert_eq!(count(&state, "rs_review_version"), 1);
        assert_eq!(count(&state, "rs_review_analysis"), 46);
        let posted = server.received_requests().await.unwrap();
        assert_eq!(posted.len(), count(&state, "llm_usage") as usize);
        assert_eq!(view.actual_prompt_tokens, 12 * posted.len() as u64);
        assert_eq!(view.actual_completion_tokens, 5 * posted.len() as u64);
        assert_eq!(
            posted.iter().any(|q| wire_input(q)["kind"] == "verify"),
            english
        );
        assert_eq!(quote.lines.len(), if english { 4 } else { 3 });
        assert_eq!(quote.lines.len(), quote.targets.len());
        let mut billed = 0;
        for (line, target) in quote.lines.iter().zip(&quote.targets) {
            assert_eq!(line.kind, target.kind);
            let mut pt = 0;
            let mut ct = 0;
            let mut cost = 0.;
            for request in &posted {
                let data = wire_input(request);
                let kind = match data["kind"].as_str().unwrap() {
                    "analysis" => QuoteKind::Analysis,
                    "overview" => QuoteKind::Overview,
                    "compose" | "verify" => QuoteKind::Compose,
                    _ => unreachable!(),
                };
                let payload: Value = serde_json::from_slice(&request.body).unwrap();
                if kind != line.kind || payload["model"] != target.model_id {
                    continue;
                }
                billed += 1;
                assert!(!data.to_string().contains("FORBIDDEN"));
                assert_eq!(
                    data.to_string().contains("prompt-canary"),
                    data["kind"] == "compose"
                );
                let prompt = payload["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|m| {
                        crate::rag::chunker::estimate_tokens(m["content"].as_str().unwrap()) as u64
                            + 8
                    })
                    .sum::<u64>();
                let output = payload["max_tokens"].as_u64().unwrap();
                assert!(prompt + output <= 64000);
                cost += crate::providers::estimate_usage_cost_cny(
                    Some("deepseek"),
                    payload["model"].as_str().unwrap(),
                    prompt,
                    output,
                    quote::pricing_now(),
                );
                pt += prompt;
                ct += output;
            }
            assert!(pt > 0 && pt <= line.prompt_tokens);
            assert!(ct > 0 && ct <= line.completion_tokens);
            if let Some(max) = line.cost_cny {
                assert!(cost <= max + 1e-8);
            }
        }
        assert_eq!(billed, posted.len());
        let db = state.db.lock().unwrap();
        let doc = artifact_get(&db, view.artifact_id.as_ref().unwrap()).unwrap();
        assert_eq!(doc.section_ids, vec!["selected"]);
        let meta: Value = serde_json::from_str(&doc.metadata_json).unwrap();
        assert_eq!(meta["citedChunkIds"], json!(["c1"]));
        let v: ReviewMeta = serde_json::from_value(meta["reviewV1"].clone()).unwrap();
        v.validate().unwrap();
        assert_eq!(v.digest, quote.digest);
        assert_eq!(v.coverage.len(), 47);
        assert_eq!(
            v.refs
                .iter()
                .filter(|r| r.image_id.as_deref() == Some("img"))
                .count(),
            2
        );
        assert!(v.refs.iter().all(|r| r.page != 9 && r.page != 11));
        assert!(v.refs.iter().any(|r| r.material_id == "beta"));
        assert_eq!(v.refs[0].material_title, "排序");
        let md = doc.content_md;
        assert_eq!(md.matches("## 归并排序").count(), 1);
        assert!(md.contains("链表") && md.contains("数组"));
        assert!(md.contains("[[cite:c1|p.2]]") && !md.contains("outside"));
        assert_eq!(md.matches("\n\n:::review-source\n{\"keys\":[").count(), 2);
        assert!(md.contains(if english {
            "**AI supplement**"
        } else {
            "**AI 补充**"
        }));
        let snapshot: String = db
            .query_row("SELECT source_json FROM rs_review_version", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&snapshot).unwrap()["parts"],
            meta["reviewV1"]["parts"]
        );
        for text in [snapshot, doc.metadata_json, md] {
            assert!(!text.contains("private") && !text.contains("prompt-canary"));
        }
    }
}

#[tokio::test]
async fn b5_atomic_publish_redacts_errors_and_retry_never_reposts() {
    let server = mock("success").await;
    let dir = tempdir().unwrap();
    let (state, draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
    let (req, _) = real_fixture(&state, &draft);
    state
        .db
        .lock()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER reject_version BEFORE INSERT ON rs_review_version
        BEGIN SELECT RAISE(ABORT,'private-error-canary'); END;",
        )
        .unwrap();
    let failures = Arc::new(AtomicUsize::new(0));
    let received = failures.clone();
    let emit: TaskEmitter = Arc::new(move |event| {
        if let TaskEvent::Failed { message, .. } | TaskEvent::StepFailed { message, .. } = event {
            assert!(!message.contains("private-error-canary"));
            received.fetch_add(1, Ordering::SeqCst);
        }
    });
    let task = review::start(state.clone(), req, emit).unwrap();
    let failed = finished(&state, &task.id).await;
    assert_eq!(failed.status, TaskStatus::Failed);
    assert_eq!(failures.load(Ordering::SeqCst), 2);
    assert_eq!(failed.completed_steps, failed.total_steps - 1);
    assert!(failed.artifact_id.is_none());
    assert!(
        !format!(
            "{:?}",
            task_get(&state.db.lock().unwrap(), &task.id).unwrap()
        )
        .contains("private-error-canary")
    );
    for table in ["artifact", "artifact_section", "rs_review_version"] {
        assert_eq!(count(&state, table), 0);
    }
    let requests = server.received_requests().await.unwrap().len();
    state
        .db
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER reject_version")
        .unwrap();
    let done = retry_failed_task_to_completion(state.clone(), task.id.clone(), noop_emitter())
        .await
        .unwrap();
    assert_eq!(done.status, TaskStatus::Completed);
    assert_eq!(done.completed_steps, done.total_steps);
    assert_eq!(count(&state, "artifact"), 1);
    assert_eq!(count(&state, "rs_review_version"), 1);
    assert!(
        retry_failed_task_to_completion(state.clone(), task.id, noop_emitter())
            .await
            .is_err()
    );
    assert_eq!(server.received_requests().await.unwrap().len(), requests);
}

#[tokio::test]
async fn b5_refuses_unverified_output_and_protects_usage_before_retry() {
    for mode in ["truncated", "duplicate", "unsafe", "badverify"] {
        let server = mock(mode).await;
        let dir = tempdir().unwrap();
        let (state, mut draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
        if mode == "badverify" {
            configure_deepseek_roles(&state, &server.uri(), Some(&server.uri()), "zh-CN", None);
            draft.detail = ReviewDetail::Deep;
        }
        let (req, _) = real_fixture(&state, &draft);
        let task = review::start(state.clone(), req, noop_emitter()).unwrap();
        let view = finished(&state, &task.id).await;
        assert_eq!(view.status, TaskStatus::Failed, "{mode}");
        assert_eq!(
            view.error_code.as_deref(),
            Some("review_quote_stale"),
            "{mode}"
        );
        let detail = task_get(&state.db.lock().unwrap(), &task.id).unwrap();
        let step = detail
            .steps
            .iter()
            .find(|s| s.status == TaskStepStatus::Failed)
            .unwrap();
        assert_eq!(step.error_code.as_deref(), Some("review_usage_uncertain"));
        assert_eq!(serde_json::to_value(step).unwrap()["reviewReplyRejected"], true);
        // Preserve the concrete validation error in storage for recovery.
        let stored = crate::tasks::repo::get_task_step_records(&state.db.lock().unwrap(), &task.id)
            .unwrap()
            .into_iter()
            .find(|s| s.view.id == step.id)
            .unwrap();
        assert_eq!(
            stored.view.error_code.as_deref(),
            Some(if mode == "duplicate" {
                "review_incomplete"
            } else {
                "review_output_invalid"
            })
        );
        assert!(step.prompt_tokens > 0 && step.completion_tokens > 0);
        let before = server.received_requests().await.unwrap().len();
        assert_eq!(count(&state, "llm_usage"), before as i64);
        assert!(
            retry_failed_task_to_completion(state.clone(), task.id, noop_emitter())
                .await
                .is_err()
        );
        assert_eq!(server.received_requests().await.unwrap().len(), before);
        assert_eq!(count(&state, "artifact"), 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn b5_source_revoked_while_first_batch_is_in_flight() {
    for delete in [true, false] {
        let server = MockServer::start().await;
        let entered = Arc::new(tokio::sync::Notify::new());
        let arrived = entered.clone();
        let (release, wait) = std::sync::mpsc::channel();
        let wait = Mutex::new(Some(wait));
        Mock::given(method("POST"))
            .respond_with(move |req: &Request| {
                if let Some(wait) = wait.lock().unwrap().take() {
                    assert_eq!(wire_input(req)["kind"], "analysis");
                    arrived.notify_one();
                    wait.recv_timeout(Duration::from_secs(10)).unwrap();
                }
                Reply("success").respond(req)
            })
            .mount(&server)
            .await;
        let dir = tempdir().unwrap();
        let (state, draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
        let (req, _) = real_fixture(&state, &draft);
        let id = review::start(state.clone(), req, noop_emitter())
            .unwrap()
            .id;
        tokio::time::timeout(Duration::from_secs(5), entered.notified())
            .await
            .unwrap();
        {
            let mut db = state.db.lock().unwrap();
            let detail = task_get(&db, &id).unwrap();
            assert_eq!(detail.steps[1].step_key, "analysis-1");
            assert_eq!(detail.steps[0].status, TaskStepStatus::Running);
            if delete {
                crate::materials::material_delete(&mut db, "alpha").unwrap();
            } else {
                db.execute_batch("BEGIN;
                    UPDATE rs_source SET is_current=0 WHERE material_id='alpha';
                    INSERT INTO rs_source VALUES ('alpha','a2','a1','alpha','new',50,1,2);
                    INSERT INTO rs_page SELECT material_id,'a2',page,reader_page,state,local_text,
                        NULL,page_digest,chunk_ids_json,warnings_json FROM rs_page WHERE material_id='alpha';
                    COMMIT;").unwrap();
            }
        }
        release.send(()).unwrap();
        let failed = finished(&state, &id).await;
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            1,
            "delete={delete}"
        );
        assert_eq!(failed.status, TaskStatus::Failed);
        assert_eq!(failed.error_code.as_deref(), Some("review_source_stale"));
        assert_eq!(
            (failed.actual_prompt_tokens, failed.actual_completion_tokens),
            (12, 5)
        );
        let detail = task_get(&state.db.lock().unwrap(), &id).unwrap();
        assert_eq!(detail.steps[0].status, TaskStepStatus::Failed);
        assert_eq!(
            detail.steps[0].error_code.as_deref(),
            Some("review_source_stale")
        );
        assert_eq!(detail.steps[0].prompt_tokens, 12);
        let journal: String = state
            .db
            .lock()
            .unwrap()
            .query_row(
                "SELECT output_json FROM task_step WHERE id=?1",
                [&detail.steps[0].id],
                |r| r.get(0),
            )
            .unwrap();
        let journal: Value = serde_json::from_str(&journal).unwrap();
        assert_eq!(journal["sending"], Value::Null);
        assert_eq!(journal["done"], json!({}));
        assert_eq!(detail.steps[1].attempts, 0);
        assert!(
            resume_task_to_completion(state.clone(), id.clone(), noop_emitter())
                .await
                .is_err()
        );
        assert!(
            retry_failed_task_to_completion(state.clone(), id.clone(), noop_emitter())
                .await
                .is_err()
        );
        assert!(
            review::retry_uncertain(
                state.clone(),
                id,
                detail.steps[0].id.clone(),
                1,
                noop_emitter()
            )
            .await
            .is_err()
        );
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
        assert_eq!(count(&state, "llm_usage"), 1);
        assert_eq!(count(&state, "rs_review_analysis"), 0);
        assert_eq!(count(&state, "artifact"), 0);
    }
}

#[tokio::test]
async fn b5_source_revoked_between_batches_stops_before_next_send() {
    for target in ["analysis-1", "overview", "compose"] {
        let server = mock("success").await;
        let dir = tempdir().unwrap();
        let (state, draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
        let (req, _) = real_fixture(&state, &draft);
        let owner = state.clone();
        let emit: TaskEmitter = Arc::new(move |event| {
            if let TaskEvent::StepStarted { step_key, .. } = event
                && step_key == target
            {
                owner
                    .db
                    .lock()
                    .unwrap()
                    .execute("UPDATE rs_page SET local_text='replaced' WHERE page=2", [])
                    .unwrap();
            }
        });
        let id = review::start(state.clone(), req, emit).unwrap().id;
        let failed = finished(&state, &id).await;
        let detail = task_get(&state.db.lock().unwrap(), &id).unwrap();
        let step = detail.steps.iter().find(|s| s.step_key == target).unwrap();
        assert_eq!(step.status, TaskStepStatus::Failed, "{target}");
        assert_eq!(step.error_code.as_deref(), Some("review_source_stale"));
        assert_eq!(step.prompt_tokens, 0);
        assert_eq!(failed.error_code.as_deref(), Some("review_source_stale"));
        let sent = server.received_requests().await.unwrap().len() as i64;
        assert_eq!(sent, step.ord);
        assert_eq!(count(&state, "llm_usage"), sent);
        assert_eq!(count(&state, "artifact"), 0);
    }
}

#[tokio::test]
async fn b5_last_moment_source_change_and_cancel_prevent_publication() {
    for cancel in [false, true] {
        let server = mock("success").await;
        let dir = tempdir().unwrap();
        let (state, draft) = setup(open_memory().unwrap(), dir.path(), &server.uri());
        let (req, _) = real_fixture(&state, &draft);
        let owner = state.clone();
        let emit: TaskEmitter = Arc::new(move |e| {
            if let TaskEvent::StepStarted {
                step_key, task_id, ..
            } = e
                && step_key == "publish"
            {
                if cancel {
                    cancel_task(&owner, &task_id, &noop_emitter()).unwrap();
                } else {
                    owner
                        .db
                        .lock()
                        .unwrap()
                        .execute("UPDATE rs_page SET local_text='changed' WHERE page=2", [])
                        .unwrap();
                }
            }
        });
        let task = review::start(state.clone(), req, emit).unwrap();
        let view = finished(&state, &task.id).await;
        assert_eq!(
            view.status,
            if cancel {
                TaskStatus::Cancelled
            } else {
                TaskStatus::Failed
            }
        );
        if !cancel {
            assert_eq!(view.error_code.as_deref(), Some("review_source_stale"));
        }
        assert_eq!(count(&state, "artifact"), 0);
        assert_eq!(count(&state, "rs_review_version"), 0);
    }
}

#[test]
fn b3_recovery_within_restore_rolls_back() {
    let mut db = open_memory().unwrap();
    db.execute(
        "INSERT INTO task(id,kind,scope_kind,scope_id,status,created_at,updated_at)
                VALUES('t','review_v1','course','c','running',1,1)",
        [],
    )
    .unwrap();
    let tx = db.transaction().unwrap();
    assert_eq!(recover_interrupted_tasks(&tx).unwrap(), 1);
    assert_eq!(task_get(&tx, "t").unwrap().task.status, TaskStatus::Paused);
    tx.rollback().unwrap();
    assert_eq!(task_get(&db, "t").unwrap().task.status, TaskStatus::Running);
}

#[test]
fn b3_replay_conflict() {
    let db = open_memory().unwrap();
    db.execute(
        "INSERT INTO task(id,kind,scope_kind,scope_id,status,created_at,updated_at)
                VALUES('t','review_v1','course','c','completed',1,1)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO rs_review_run VALUES('t','r','q','d','{}',1)",
        [],
    )
    .unwrap();
    let mut req = ReviewStart {
        request_id: "r".into(),
        quote_id: "q".into(),
        digest: "d".into(),
    };
    assert_eq!(run::existing(&db, &req).unwrap().unwrap().id, "t");
    req.digest = "changed".into();
    assert_eq!(
        run::existing(&db, &req).unwrap_err().code,
        "review_request_conflict"
    );
    req.request_id = "other".into();
    assert_eq!(
        run::existing(&db, &req).unwrap_err().code,
        "review_request_conflict"
    );
}

use crate::review_contract::{PersonalScope, PersonalSelection, ReviewRecordType};

fn personal_fixture(dir: &Path, url: &str) -> (Arc<AppState>, ReviewDraft) {
    let (state, mut draft) = setup(open_memory().unwrap(), dir, url);
    draft.parts.truncate(2);
    draft.parts[0].range.end_page = 2;
    real_fixture(&state, &draft);
    let db = state.db.lock().unwrap();
    db.execute_batch("INSERT INTO section VALUES('secB','beta',NULL,1,1,'乙',3,3);")
        .unwrap();
    for (mat, section, page) in [("alpha", "selected", 2), ("beta", "secB", 3)] {
        db.execute("INSERT INTO question(id,course_id,material_id,section_id,kind,stem,created_at,updated_at)
          VALUES(?1,?2,?1,?3,'single_choice','PRIVATE-question-'||?1,2,2)", params![mat,draft.scope_id,section]).unwrap();
        db.execute("INSERT INTO mistake(id,course_id,question_id,stem,error_reason,invariant_rule,notes,source_image_path,created_at,updated_at)
          VALUES(?1,?2,?1,'PRIVATE-question-'||?1,'PRIVATE-error-'||?1,'PRIVATE-rule-'||?1,'FORBIDDEN','FORBIDDEN',3,3)",params![mat,draft.scope_id]).unwrap();
        db.execute("INSERT INTO material_annotation(id,material_id,page,kind,note_text,created_at,updated_at)
          VALUES(?1,?1,?2,'note','PRIVATE-note-'||?1,3,3)",params![mat,page]).unwrap();
    }
    drop(db);
    draft.personal = Some(PersonalScope {
        base_artifact_id: None,
        selections: vec![
            PersonalSelection {
                record_type: ReviewRecordType::Mistakes,
                ranges: vec![draft.parts[0].range.clone()],
            },
            PersonalSelection {
                record_type: ReviewRecordType::Notes,
                ranges: vec![draft.parts[1].range.clone()],
            },
        ],
    });
    (state, draft)
}

#[tokio::test]
async fn b8_no_permission_product() {
    let dir = tempdir().unwrap();
    let server = mock("success").await;
    let (state, mut draft) = personal_fixture(dir.path(), &server.uri());
    let duplicate = draft.personal.as_ref().unwrap().selections[0].clone();
    draft.personal.as_mut().unwrap().selections.push(duplicate);
    let quote = estimate_real(&state, &draft);
    assert_eq!(
        quote.lines.len(),
        5,
        "must price mistakes and notes independently"
    );
    assert!(!serde_json::to_string(&quote).unwrap().contains("PRIVATE"));
    let done = send_quote(&state, &quote).await;
    assert_eq!(done.status, TaskStatus::Completed, "{done:?}");
    let posts = posted(&server, 0).await;
    assert_eq!(posts.len(), 6);
    assert!(!json!(posts[..4]).to_string().contains("PRIVATE"));
    for (kind, permitted, other) in [
        ("personal_mistakes", "PRIVATE-error-alpha", "PRIVATE-note-"),
        ("personal_notes", "PRIVATE-note-beta", "PRIVATE-error-"),
    ] {
        let payload = posts
            .iter()
            .find(|p| p["kind"] == kind)
            .unwrap()
            .to_string();
        assert_eq!(payload.matches(permitted).count(), 1);
        assert!(!payload.contains(other));
        for forbidden in [
            "FORBIDDEN",
            "PRIVATE-note-alpha",
            "PRIVATE-error-beta",
            "PRIVATE-question-beta",
        ] {
            assert!(!payload.contains(forbidden));
        }
    }
    let db = state.db.lock().unwrap();
    let personal = artifact_get(&db, done.artifact_id.as_ref().unwrap()).unwrap();
    assert!(personal.content_md.contains("记录依据") && personal.content_md.contains("AI 补充"));
    let base: String = db
        .query_row(
            "SELECT base_artifact_id FROM rs_review_version WHERE kind='personal' AND task_id=?1",
            [&done.id],
            |r| r.get(0),
        )
        .unwrap();
    let general = artifact_get(&db, &base).unwrap();
    assert!(!general.content_md.contains("PRIVATE") && !general.metadata_json.contains("PRIVATE"));
    assert!(
        !db.query_row(
            "SELECT manifest_json FROM rs_review_run WHERE task_id=?1",
            [done.id],
            |r| r.get::<_, String>(0)
        )
        .unwrap()
        .contains("PRIVATE")
    );
}

#[tokio::test]
async fn b8_append_rechecks_version_and_history_no_general_charge() {
    let server = mock("success").await;
    let dir = tempdir().unwrap();
    let (state, mut draft) = personal_fixture(dir.path(), &server.uri());
    let run = send_quote(&state, &estimate_real(&state, &draft)).await;
    let base: String = state
        .db
        .lock()
        .unwrap()
        .query_row(
            "SELECT artifact_id FROM rs_review_version WHERE kind='general'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let invalid = |d: &ReviewDraft| {
        review::estimate(&state.db.lock().unwrap(), state.secrets.as_ref(), d)
            .unwrap_err()
            .code
    };
    draft.personal.as_mut().unwrap().base_artifact_id = run.artifact_id;
    assert_eq!(invalid(&draft), "review_history_denied");
    draft.personal.as_mut().unwrap().base_artifact_id = Some(base.clone());
    draft.parts[0].style = ReviewStyle::Cram;
    assert_eq!(invalid(&draft), "review_history_denied");
    draft.parts[0].style = ReviewStyle::Layered;
    let original = artifact_get(&state.db.lock().unwrap(), &base)
        .unwrap()
        .content_md;
    let q = estimate_real(&state, &draft);
    assert_eq!(q.lines.len(), 2);
    assert_eq!(q.targets.len(), 2);
    assert_eq!(q.lines[0].kind, QuoteKind::PersonalMistakes);
    assert_eq!(q.lines[1].kind, QuoteKind::PersonalNotes);
    let new = send_quote(&state, &q).await;
    assert_eq!(new.status, TaskStatus::Completed, "{new:?}");
    assert_eq!(posted(&server, 6).await.len(), 2);
    assert_eq!(count(&state, "rs_review_version"), 3);
    assert_eq!(
        artifact_get(&state.db.lock().unwrap(), &base)
            .unwrap()
            .content_md,
        original
    );
    let old = estimate_real(&state, &draft);
    state.db.lock().unwrap().execute_batch("DELETE FROM material_annotation WHERE id='beta';UPDATE mistake SET deleted_at=5 WHERE id='alpha';").unwrap();
    assert_eq!(
        review::start(state.clone(), from_quote(&old), noop_emitter())
            .unwrap_err()
            .code,
        "review_quote_stale"
    );
    let empty = estimate_real(&state, &draft);
    assert!(empty.targets.is_empty());
    assert_eq!(empty.lines.len(), 2);
    assert!(
        empty
            .lines
            .iter()
            .all(|l| l.prompt_tokens == 0 && l.completion_tokens == 0 && l.cost_cny == Some(0.))
    );
    assert_eq!(
        review::start(state.clone(), from_quote(&empty), noop_emitter())
            .unwrap_err()
            .code,
        "review_history_denied"
    );
    state
        .db
        .lock()
        .unwrap()
        .execute("UPDATE artifact SET deleted_at=5 WHERE id=?1", [base])
        .unwrap();
    assert_eq!(invalid(&draft), "review_history_denied");
    assert_eq!(posted(&server, 8).await.len(), 0);
}

#[tokio::test]
async fn b8_failed_personal_keeps_general_retries_only_failed_request() {
    let server = MockServer::start().await;
    let failed = Arc::new(AtomicUsize::new(0));
    Mock::given(method("POST"))
        .respond_with(move |r: &Request| {
            if wire_input(r)["kind"] == "personal_notes"
                && failed.fetch_add(1, Ordering::SeqCst) == 0
            {
                ResponseTemplate::new(503)
            } else {
                Reply("success").respond(r)
            }
        })
        .mount(&server)
        .await;
    let dir = tempdir().unwrap();
    let (state, draft) = personal_fixture(dir.path(), &server.uri());
    let task = send_quote(&state, &estimate_real(&state, &draft)).await;
    assert_eq!(task.status, TaskStatus::Failed, "{task:?}");
    let base = task.artifact_id.clone().unwrap();
    let original = artifact_get(&state.db.lock().unwrap(), &base)
        .unwrap()
        .content_md;
    let step = task_get(&state.db.lock().unwrap(), &task.id)
        .unwrap()
        .steps
        .into_iter()
        .find(|s| s.status == TaskStepStatus::Failed)
        .unwrap();
    assert_eq!(step.step_kind, "personal_notes");
    assert_eq!(step.error_code.as_deref(), Some("review_usage_uncertain"));
    assert!(
        retry_failed_task_to_completion(state.clone(), task.id.clone(), noop_emitter())
            .await
            .is_err()
    );
    review::retry_uncertain(
        state.clone(),
        task.id.clone(),
        step.id,
        step.attempts,
        noop_emitter(),
    )
    .await
    .unwrap();
    let done = finished(&state, &task.id).await;
    assert_eq!(done.status, TaskStatus::Completed, "{done:?}");
    assert_ne!(done.artifact_id, task.artifact_id);
    assert_eq!(count(&state, "rs_review_version"), 2);
    assert_eq!(
        artifact_get(&state.db.lock().unwrap(), &base)
            .unwrap()
            .content_md,
        original
    );
    let retry = posted(&server, 6).await;
    assert_eq!(retry.len(), 1);
    assert_eq!(retry[0]["kind"], "personal_notes");
}

fn restrict_mastery_reads(db: &Connection) {
    use rusqlite::ffi;
    use std::ffi::{CStr, c_char, c_void};
    unsafe extern "C" fn deny_content(
        _: *mut c_void,
        action: i32,
        table: *const c_char,
        column: *const c_char,
        _: *const c_char,
        _: *const c_char,
    ) -> i32 {
        if action != ffi::SQLITE_READ || table.is_null() || column.is_null() {
            return ffi::SQLITE_OK;
        }
        // SAFETY: SQLite owns the names for the duration of this callback.
        let (t, c) = unsafe {
            (
                CStr::from_ptr(table).to_bytes(),
                CStr::from_ptr(column).to_bytes(),
            )
        };
        if matches!(
            (t, c),
            (
                b"mistake"
                    | b"material_annotation"
                    | b"learning_quick_note"
                    | b"learning_quick_note_ref",
                _
            ) | (
                b"question",
                b"stem" | b"answer_key" | b"rubric" | b"explanation" | b"options_json"
            ) | (b"knowledge_point", b"title")
                | (b"rs_card_session", b"answer_json")
                | (b"rs_card_event", b"payload_json")
                | (b"learning_evidence", b"metadata_json")
                | (
                    b"attempt",
                    b"answer_json"
                        | b"feedback"
                        | b"original_feedback"
                        | b"appealed_feedback"
                        | b"rubric_breakdown_json"
                )
        ) {
            return ffi::SQLITE_DENY;
        }
        ffi::SQLITE_OK
    }
    // SAFETY: Exclusive connection guard; the callback is static and has no userdata.
    assert_eq!(
        unsafe {
            ffi::sqlite3_set_authorizer(db.handle(), Some(deny_content), std::ptr::null_mut())
        },
        ffi::SQLITE_OK
    );
    for sql in [
        "SELECT answer_json FROM rs_card_session",
        "SELECT feedback FROM attempt",
        "SELECT stem FROM question",
        "SELECT note_text FROM material_annotation",
        "SELECT id FROM mistake",
        "SELECT metadata_json FROM learning_evidence",
    ] {
        assert!(db.prepare(sql).is_err(), "{sql}");
    }
}

#[tokio::test]
async fn b8_legacy_mastery_requires_the_same_point_question_and_time() {
    let dir = tempdir().unwrap();
    let server = mock("success").await;
    let (state, mut draft) = personal_fixture(dir.path(), &server.uri());
    draft.personal = None;
    let base = send_quote(&state, &estimate_real(&state, &draft)).await;
    draft.personal = Some(PersonalScope {
        base_artifact_id: Some(base.artifact_id.unwrap()),
        selections: vec![PersonalSelection {
            record_type: ReviewRecordType::Mastery,
            ranges: vec![draft.parts[0].range.clone()],
        }],
    });
    {
        let db = state.db.lock().unwrap();
        // Question beta links points on both pages. Reader page 3 has only had
        // its current physical-page mapping since t=8.
        db.execute_batch(r#"
            UPDATE rs_source SET created_at=8 WHERE material_id='beta';
            INSERT INTO rs_source VALUES('beta','old',NULL,'beta','test',50,0,1);
            INSERT INTO rs_page VALUES('beta','old',4,3,'ready','',NULL,'old','[]','[]');
            INSERT INTO knowledge_point(id,course_id,material_id,section_id,title,created_at,updated_at)
                SELECT id,course_id,material_id,section_id,'FORBIDDEN-title',2,2 FROM question;
            INSERT INTO knowledge_point(id,course_id,material_id,section_id,title,created_at,updated_at)
                SELECT column1,course_id,material_id,section_id,'FORBIDDEN-title',2,2 FROM question
                CROSS JOIN (VALUES('same'),('other'),('empty'),('early')) WHERE id='alpha';
            INSERT INTO question_kp VALUES ('alpha','alpha',1),('alpha','same',1),
                ('beta','alpha',1),('beta','beta',1),('beta','early',1);
            INSERT INTO learning_evidence(id,kp_id,source_kind,score,metadata_json,created_at) VALUES
                ('legacy','alpha','review',0.425,'FORBIDDEN-bad-json',3),
                ('bound','alpha','attempt',0.921,'{"questionId":"beta","answer":"FORBIDDEN"}',8),
                ('earlier','early','attempt',0.922,'{"questionId":"beta"}',7),
                ('wrong-kp','other','review',0.923,'{"questionId":"alpha"}',9),
                ('empty','empty','review',0.924,'{"questionId":""}',10),
                ('valid','same','attempt',0.56,'{"questionId":"alpha","note":"FORBIDDEN"}',4),
                ('future','same','attempt',0.925,'{"questionId":"alpha"}',9223372036854775807);
        "#).unwrap();
        restrict_mastery_reads(&db);
    }
    for (offset, score, stage) in [(4, 0.425, "weak"), (5, 0.921, "mastered")] {
        if offset == 5 {
            draft.personal.as_mut().unwrap().selections[0]
                .ranges
                .push(draft.parts[1].range.clone());
        }
        let quote = estimate_real(&state, &draft);
        let task = send_quote(&state, &quote).await;
        assert_eq!(task.status, TaskStatus::Completed, "{task:?}");
        let calls = posted(&server, offset).await;
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["kind"], "personal_mastery");
        assert_eq!(
            calls[0]["records"],
            json!([
                {"score":score,"stage":stage},{"score":0.56,"stage":"learning"}
            ])
        );
        assert!(!json!(calls).to_string().contains("FORBIDDEN"));
    }
}

#[tokio::test]
async fn b8_mastery_only_projects_current_fully_authorized_grades() {
    use crate::learning::{
        guide::{GuideCardSeed, bind_questions},
        review_api::{ReviewAttemptEventReq, review_attempt_event},
    };
    let dir = tempdir().unwrap();
    let server = mock("success").await;
    let (state, mut draft) = personal_fixture(dir.path(), &server.uri());
    draft.personal = None;
    let base = send_quote(&state, &estimate_real(&state, &draft))
        .await
        .artifact_id
        .unwrap();
    let mut questions = std::collections::BTreeMap::new();
    {
        let mut db = state.db.lock().unwrap();
        let tx = db.transaction().unwrap();
        for (name, mat, sec) in [
            ("verified", "alpha", "selected"),
            ("mixed", "alpha", "selected"),
            ("old", "alpha", "selected"),
            ("other", "alpha", "other"),
            ("unselected", "beta", "secB"),
        ] {
            tx.execute("INSERT INTO knowledge_point(id,course_id,material_id,section_id,title,created_at,updated_at)
                VALUES(?1,?2,?3,?4,'FORBIDDEN-title',1,1)", params![name, draft.scope_id, mat, sec]).unwrap();
            let seed = GuideCardSeed {
                card_key: name.into(),
                material_id: Some(mat.into()),
                section_id: Some(sec.into()),
                kp_ids: vec![name.into()],
                kind: "short_answer".into(),
                difficulty: "basic".into(),
                stem: format!("FORBIDDEN-stem-{name}"),
                options: vec![],
                answer_key: "FORBIDDEN-key".into(),
                rubric: Some("FORBIDDEN-rule".into()),
                explanation: None,
                purpose: "selfTest".into(),
            };
            let card = bind_questions(&tx, &base, &draft.scope_id, &[seed])
                .unwrap()
                .remove(0);
            questions.insert(name, card.question_id);
        }
        tx.commit().unwrap();
    }
    let grade = |name: &str, session: &str, value: f64| {
        for kind in ["submit", "selfGrade"] {
            review_attempt_event(
                &state,
                ReviewAttemptEventReq {
                    question_id: questions[name].clone(),
                    artifact_id: Some(base.clone()),
                    card_key: Some(name.into()),
                    session_id: session.into(),
                    event_id: format!("{session}-{kind}"),
                    kind: kind.into(),
                    answer_json: (kind == "submit")
                        .then(|| r#"{"text":"FORBIDDEN-answer"}"#.into()),
                    score: (kind == "selfGrade").then_some(value),
                },
            )
            .unwrap();
        }
    };
    grade("old", "old", 0.831);
    grade("verified", "first", 0.95);
    draft.personal = Some(PersonalScope {
        base_artifact_id: Some(base.clone()),
        selections: vec![PersonalSelection {
            record_type: ReviewRecordType::Mastery,
            ranges: vec![draft.parts[0].range.clone()],
        }],
    });
    // A reader mapping can change even when its current physical page is unchanged.
    state.db.lock().unwrap().execute_batch("
        UPDATE rs_card_session SET created_at=1,submitted_at=1,updated_at=1 WHERE id='old';
        UPDATE rs_card_event SET created_at=1 WHERE session_id='old';
        UPDATE attempt SET created_at=1,updated_at=1 WHERE id=(SELECT attempt_id FROM rs_card_session WHERE id='old');
        UPDATE rs_source SET created_at=3 WHERE material_id='alpha';
        INSERT INTO rs_source VALUES('alpha','older',NULL,'alpha','test',50,0,1);
        INSERT INTO rs_page VALUES('alpha','older',3,2,'ready','',NULL,'old','[]','[]');").unwrap();
    let before = estimate_real(&state, &draft);
    grade("verified", "second", 0.62);
    grade("other", "other", 0.813);
    grade("unselected", "unselected", 0.872);
    grade("mixed", "mixed", 0.921);
    {
        let db = state.db.lock().unwrap();
        db.execute(
            "INSERT INTO question_kp VALUES(?1,'other',1)",
            [&questions["mixed"]],
        )
        .unwrap();
        db.execute_batch("UPDATE attempt SET feedback='FORBIDDEN-feedback'")
            .unwrap();
        restrict_mastery_reads(&db);
    }
    let after = estimate_real(&state, &draft);
    assert_eq!(
        after.targets.len(),
        1,
        "authorized guide grades must be represented"
    );
    assert_eq!(after.targets[0].kind, QuoteKind::PersonalMastery);
    assert_eq!(before.targets.len(), 1);
    assert_eq!(
        review::start(state.clone(), from_quote(&before), noop_emitter())
            .unwrap_err()
            .code,
        "review_quote_stale"
    );
    let done = send_quote(&state, &after).await;
    assert_eq!(done.status, TaskStatus::Completed, "{done:?}");
    let calls = posted(&server, 4).await;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["kind"], "personal_mastery");
    assert_eq!(
        calls[0]["records"],
        json!([{"score":0.62,"stage":"independent"}])
    );
    for secret in ["FORBIDDEN", "PRIVATE", "0.831", "0.813", "0.872", "0.921"] {
        assert!(!json!(calls).to_string().contains(secret));
    }
}

#[tokio::test]
async fn b8_mastery_attempts_and_excerpt_projection() {
    let server = mock("success").await;
    let dir = tempdir().unwrap();
    let (state, mut draft) = personal_fixture(dir.path(), &server.uri());
    {
        let db = state.db.lock().unwrap();
        db.execute_batch("INSERT INTO knowledge_point(id,course_id,material_id,section_id,title,created_at,updated_at)
            SELECT id,course_id,material_id,section_id,'FORBIDDEN',3,3 FROM question;
            INSERT INTO question_kp SELECT id,id,1 FROM question;
            INSERT INTO learning_evidence(id,kp_id,source_kind,score,metadata_json,created_at)
            SELECT id,id,'review',CASE WHEN id='alpha' THEN 0.425 ELSE 0.921 END,'FORBIDDEN',4 FROM question;
            INSERT INTO attempt(id,question_id,answer_json,is_correct,feedback,created_at,updated_at)
            SELECT id,id,'FIRST-'||id,0,'FORBIDDEN',5,5 FROM question;
            INSERT INTO learning_quick_note SELECT 'n',id,title,sha256,course_id,'X','X','FORBIDDEN',1,4,4,NULL FROM material WHERE id='beta';
            INSERT INTO learning_quick_note_ref(id,note_id,kind,source_material_id,source_sha256,page_start,page_end,quote_snapshot,created_at)
            VALUES ('r','n','quote','beta','beta',3,3,'EXCERPT',4),('t','n','tutor','beta','beta',3,3,'FORBIDDEN',4),('o','n','page','beta','beta',2,3,'FORBIDDEN',4);
            INSERT INTO mistake(id,course_id,question_id,kp_id,stem,created_at,updated_at)
            SELECT 'cross',course_id,'alpha','beta','FORBIDDEN',5,5 FROM material WHERE id='alpha';").unwrap();
    }
    let selections = &mut draft.personal.as_mut().unwrap().selections;
    selections.push(PersonalSelection {
        record_type: ReviewRecordType::Mastery,
        ranges: vec![draft.parts[0].range.clone()],
    });
    selections.push(PersonalSelection {
        record_type: ReviewRecordType::Attempts,
        ranges: vec![draft.parts[1].range.clone()],
    });
    let q = estimate_real(&state, &draft);
    assert_eq!(q.targets.len(), 7);
    let task = send_quote(&state, &q).await;
    assert_eq!(task.status, TaskStatus::Completed);
    let calls = posted(&server, 4).await;
    assert_eq!(calls.len(), 4);
    let raw = json!(calls).to_string();
    for forbidden in ["FORBIDDEN", "0.921", "FIRST-alpha"] {
        assert!(!raw.contains(forbidden), "{raw}")
    }
    for (kind, allowed) in [
        ("personal_mastery", "0.425"),
        ("personal_attempts", "FIRST-beta"),
        ("personal_notes", "EXCERPT"),
    ] {
        for call in &calls {
            assert_eq!(call["kind"] == kind, call.to_string().contains(allowed));
        }
    }
    state
        .db
        .lock()
        .unwrap()
        .execute_batch("UPDATE section SET page_start=2 WHERE id='secB';")
        .unwrap();
    let after = estimate_real(&state, &draft);
    assert!(
        !after
            .targets
            .iter()
            .any(|t| t.kind == QuoteKind::PersonalAttempts)
    );
}

#[tokio::test]
async fn b8_revocation_between_steps_keeps_only_general() {
    let dir = tempdir().unwrap();
    let server = mock("success").await;
    let (state, draft) = personal_fixture(dir.path(), &server.uri());
    let q = estimate_real(&state, &draft);
    let cancel = state.clone();
    let emit: TaskEmitter = Arc::new(move |event| {
        if let TaskEvent::StepStarted { step_key, .. } = event
            && step_key == "personal_notes"
        {
            cancel
                .db
                .lock()
                .unwrap()
                .execute("DELETE FROM material_annotation WHERE id='beta'", [])
                .unwrap();
        }
    });
    let id = review::start(state.clone(), from_quote(&q), emit)
        .unwrap()
        .id;
    let done = finished(&state, &id).await;
    assert_eq!(done.status, TaskStatus::Failed);
    assert!(done.artifact_id.is_some());
    assert_eq!(done.error_code.as_deref(), Some("review_quote_stale"));
    assert_eq!(count(&state, "artifact"), 1);
    assert_eq!(count(&state, "rs_review_version"), 1);
    assert_eq!(posted(&server, 0).await.len(), 5);
    let _ = retry_failed_task_to_completion(state.clone(), id, noop_emitter()).await;
    assert!(posted(&server, 5).await.is_empty());
}

#[tokio::test]
async fn b8_rejects_hidden_scope_and_changed_reader_mapping() {
    let dir = tempdir().unwrap();
    let server = mock("success").await;
    let (state, mut draft) = personal_fixture(dir.path(), &server.uri());
    draft.personal.as_mut().unwrap().selections.remove(0);
    let mut hidden = draft.parts[0].clone();
    hidden.range.start_page = 9;
    hidden.range.end_page = 9;
    draft.parts.push(hidden.clone());
    draft.personal.as_mut().unwrap().selections[0]
        .ranges
        .push(hidden.range);
    let db = state.db.lock().unwrap();
    db.execute_batch(
        "INSERT INTO rs_page VALUES('alpha','a1',9,NULL,'hidden','',NULL,'h','[]','[]')",
    )
    .unwrap();
    assert_eq!(
        review::estimate(&db, state.secrets.as_ref(), &draft)
            .unwrap_err()
            .code,
        "review_history_denied"
    );
    draft.personal.as_mut().unwrap().selections[0].ranges.pop();
    db.execute_batch(
        "UPDATE rs_source SET is_current=0 WHERE material_id='beta';
         INSERT INTO rs_source VALUES('beta','b2','b1','beta','test',50,1,8);
         INSERT INTO rs_page VALUES('beta','b2',4,3,'ready','new',NULL,'x','[]','[]')",
    )
    .unwrap();
    for r in [
        &mut draft.personal.as_mut().unwrap().selections[0].ranges[0],
        &mut draft.parts[1].range,
    ] {
        r.start_page = 4;
        r.end_page = 4;
        r.revision = "b2".into();
    }
    let q = review::estimate(&db, state.secrets.as_ref(), &draft).unwrap();
    assert!(!q.targets.iter().any(|t| t.kind == QuoteKind::PersonalNotes));
    db.execute(
        "UPDATE material_annotation SET created_at=9 WHERE id='beta'",
        [],
    )
    .unwrap();
    let q = review::estimate(&db, state.secrets.as_ref(), &draft).unwrap();
    assert!(q.targets.iter().any(|t| t.kind == QuoteKind::PersonalNotes));
}

#[test]
fn b8_deny_invalid_base_before_history_queries() {
    use rusqlite::ffi;
    use std::ffi::{CStr, c_char, c_void};
    unsafe extern "C" fn deny_private(
        _: *mut c_void,
        action: i32,
        name: *const c_char,
        _: *const c_char,
        _: *const c_char,
        _: *const c_char,
    ) -> i32 {
        if action==ffi::SQLITE_READ && !name.is_null()
        // SAFETY: SQLite supplies a valid C table name for the duration of this callback.
        && matches!(unsafe{CStr::from_ptr(name)}.to_bytes(),b"mistake"|b"material_annotation"|b"learning_quick_note"|b"attempt"|b"learning_evidence")
        {
            return ffi::SQLITE_DENY;
        }
        ffi::SQLITE_OK
    }
    let dir = tempdir().unwrap();
    let (state, mut draft) = personal_fixture(dir.path(), "http://127.0.0.1:1");
    let db = state.db.lock().unwrap();
    // SAFETY: The guard excludes concurrent access, callback is static and has no userdata.
    assert_eq!(
        unsafe {
            ffi::sqlite3_set_authorizer(db.handle(), Some(deny_private), std::ptr::null_mut())
        },
        ffi::SQLITE_OK
    );
    assert!(db.prepare("SELECT id FROM mistake").is_err());
    draft.personal.as_mut().unwrap().base_artifact_id = Some("invalid".to_owned());
    assert_eq!(
        review::estimate(&db, state.secrets.as_ref(), &draft)
            .unwrap_err()
            .code,
        "review_history_denied"
    );
    draft.personal.as_mut().unwrap().base_artifact_id = None;
    let mut hidden = draft.parts[0].clone();
    hidden.range.start_page = 9;
    hidden.range.end_page = 9;
    draft.parts.push(hidden.clone());
    draft.personal.as_mut().unwrap().selections[1]
        .ranges
        .push(hidden.range);
    db.execute_batch(
        "INSERT INTO rs_page VALUES('alpha','a1',9,NULL,'hidden','',NULL,'h','[]','[]')",
    )
    .unwrap();
    assert_eq!(
        review::estimate(&db, state.secrets.as_ref(), &draft)
            .unwrap_err()
            .code,
        "review_history_denied"
    );
    draft.personal = None;
    review::estimate(&db, state.secrets.as_ref(), &draft).unwrap();
}

fn card_fixture(dir: &Path, url: &str) -> (Arc<AppState>, ReviewDraft) {
    let (state, mut draft) = setup(open_memory().unwrap(), dir, url);
    draft.parts.truncate(2);
    draft.parts[0].range.end_page = 2;
    real_fixture(&state, &draft);
    state
        .db
        .lock()
        .unwrap()
        .execute_batch(
            r#"
        INSERT INTO section VALUES('secB','beta',NULL,1,1,'乙',3,3);
        INSERT INTO chunk VALUES('cB','secB','beta',1,'例题',3,3,NULL,12);
        UPDATE rs_page SET chunk_ids_json='["cB"]' WHERE material_id='beta' AND page=3;
    "#,
        )
        .unwrap();
    (state, draft)
}

#[tokio::test]
async fn b9_no_retest_leak() {
    let dir = tempdir().unwrap();
    let server = mock("cards").await;
    let (state, mut draft) = card_fixture(dir.path(), &server.uri());
    configure_deepseek_roles(&state, &server.uri(), Some(&server.uri()), "zh-CN", None);
    let cold = estimate_real(&state, &draft);
    assert_eq!(cold.max_retest_count, 0);
    assert!(!cold.lines.iter().any(|l| l.kind == QuoteKind::Retest));
    let first = send_quote(&state, &cold).await;
    assert_eq!(first.status, TaskStatus::Completed, "{first:?}");
    assert_eq!(count(&state, "rs_guide_card"), 2);
    assert_eq!(count(&state, "rs_retest"), 0);
    assert_eq!(posted(&server, 0).await.len(), 4);

    draft.prepare_retests = true;
    draft.detail = ReviewDetail::Deep;
    let quote = estimate_real(&state, &draft);
    quote.validate().unwrap();
    assert_eq!(quote.max_retest_count, 2);
    let line = quote
        .lines
        .iter()
        .find(|l| l.kind == QuoteKind::Retest)
        .unwrap();
    assert!(line.prompt_tokens > 0 && line.completion_tokens > 0 && line.cost_cny.unwrap() > 0.);
    assert_eq!(
        quote
            .targets
            .iter()
            .filter(|t| t.kind == QuoteKind::Retest)
            .count(),
        1
    );
    let done = send_quote(&state, &quote).await;
    assert_eq!(done.status, TaskStatus::Completed, "{done:?}");
    let posts = posted(&server, 4).await;
    assert_eq!(
        posts
            .iter()
            .map(|v| v["kind"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["overview", "compose", "verify", "retest", "retest"]
    );
    assert!(!json!(posts).to_string().contains("HIDDEN"));
    assert_eq!(posts[3]["fact"]["claim"], "分治");
    assert_eq!(posts[4]["fact"]["claim"], "归并应用例题");
    assert_eq!(count(&state, "knowledge_point"), 2);
    assert_eq!(count(&state, "knowledge_point_chunk"), 2);
    assert_eq!(count(&state, "question"), 4);
    assert_eq!(count(&state, "rs_guide_card"), 6);
    assert_eq!(count(&state, "rs_retest"), 2);
    let db = state.db.lock().unwrap();
    assert_eq!(db.query_row("SELECT count(DISTINCT q.material_id) FROM question q JOIN rs_retest r ON r.question_id=q.id WHERE r.status='reserved' AND q.answer_key='HIDDEN-key'",[],|r|r.get::<_,i64>(0)).unwrap(),2);
    assert_eq!(
        db.query_row(
            "SELECT count(DISTINCT question_id) FROM rs_guide_card WHERE purpose='selfTest'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
    let aid = done.artifact_id.as_ref().unwrap();
    let art = artifact_get(&db, aid).unwrap();
    assert_eq!(art.content_md.matches("\n\n:::question\n").count(), 2);
    for block in art.content_md.split(":::question\n").skip(1) {
        let body: Value = serde_json::from_str(block.split_once("\n:::\n\n").unwrap().0).unwrap();
        assert_eq!(body.as_object().unwrap().len(), 5);
        assert_eq!(body["difficulty"], "basic");
        assert_eq!(body["type"], "single_choice");
        assert_eq!(body["options"], json!(["A. 分治", "B. 归纳"]));
        let key = body["cardKey"].as_str().unwrap();
        assert_eq!(db.query_row("SELECT count(*) FROM rs_guide_card WHERE artifact_id IN (?1,?2) AND card_key=?3 AND purpose='selfTest'",params![first.artifact_id,aid,key],|r|r.get::<_,i64>(0)).unwrap(),2);
    }
    for text in [
        art.content_md,
        art.metadata_json,
        format!("{:?}", task_get(&db, &done.id).unwrap()),
        db.query_row(
            "SELECT group_concat(source_json) FROM rs_review_version",
            [],
            |r| r.get::<_, String>(0),
        )
        .unwrap(),
        db.query_row(
            "SELECT group_concat(facts_json) FROM rs_review_analysis",
            [],
            |r| r.get::<_, String>(0),
        )
        .unwrap(),
    ] {
        for secret in [
            "HIDDEN",
            "answer_key",
            "answerKey",
            "rubric",
            "explanation",
            "question_id",
        ] {
            assert!(!text.contains(secret), "{secret} leaked");
        }
    }
}

#[tokio::test]
async fn b9_rollback_and_retry_binds_exactly_once() {
    let dir = tempdir().unwrap();
    let server = mock("cards").await;
    let (state, mut draft) = card_fixture(dir.path(), &server.uri());
    draft.prepare_retests = true;
    state
        .db
        .lock()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER stop_second BEFORE INSERT ON rs_guide_card
        WHEN (SELECT count(*) FROM rs_guide_card)=1 BEGIN SELECT RAISE(ABORT,'HIDDEN'); END;",
        )
        .unwrap();
    let failed = send_quote(&state, &estimate_real(&state, &draft)).await;
    assert_eq!(failed.status, TaskStatus::Failed);
    assert_eq!(posted(&server, 0).await.len(), 6);
    for table in [
        "artifact",
        "rs_review_version",
        "rs_guide_card",
        "question",
        "knowledge_point",
        "knowledge_point_chunk",
        "rs_retest",
    ] {
        assert_eq!(count(&state, table), 0, "{table}");
    }
    state
        .db
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER stop_second")
        .unwrap();
    let retried = retry_failed_task_to_completion(state.clone(), failed.id, noop_emitter())
        .await
        .unwrap();
    assert_eq!(retried.status, TaskStatus::Completed);
    assert_eq!(count(&state, "rs_review_version"), 1);
    assert_eq!(count(&state, "rs_guide_card"), 4);
    assert_eq!(count(&state, "rs_retest"), 2);
    assert_eq!(posted(&server, 0).await.len(), 6);
}

#[tokio::test]
async fn b9_rejects_forged_ids_invalid_choices_and_missing_rubric() {
    for mode in ["cards-id", "cards-fact", "cards-answer", "cards-rubric"] {
        let dir = tempdir().unwrap();
        let server = mock(mode).await;
        let (state, draft) = card_fixture(dir.path(), &server.uri());
        let failed = send_quote(&state, &estimate_real(&state, &draft)).await;
        assert_eq!(failed.status, TaskStatus::Failed);
        assert_eq!(count(&state, "artifact"), 0);
        assert_eq!(count(&state, "question"), 0);
    }
}

#[tokio::test]
async fn b9_shortage_has_no_extra_calls_or_reallocated_slots() {
    let dir = tempdir().unwrap();
    let server = mock("cards-shortage").await;
    let (state, mut draft) = card_fixture(dir.path(), &server.uri());
    state
        .db
        .lock()
        .unwrap()
        .execute(
            "UPDATE rs_page SET chunk_ids_json='[]' WHERE material_id='beta'",
            [],
        )
        .unwrap();
    draft.prepare_retests = true;
    let quote = estimate_real(&state, &draft);
    assert_eq!(quote.max_retest_count, 2);
    let done = send_quote(&state, &quote).await;
    assert_eq!(done.status, TaskStatus::Completed);
    assert_eq!(posted(&server, 0).await.len(), 5);
    assert_eq!(count(&state, "rs_guide_card"), 1);
    assert_eq!(count(&state, "rs_retest"), 0);
    let art = artifact_get(
        &state.db.lock().unwrap(),
        done.artifact_id.as_ref().unwrap(),
    )
    .unwrap();
    assert!(art.content_md.contains("来源") && art.content_md.contains("不足"));
}

#[tokio::test]
async fn b9_duplicate_retests_skip_same_batch_and_previous_versions() {
    for mode in ["cards", "cards-duplicate"] {
        let dir = tempdir().unwrap();
        let server = mock(mode).await;
        let (state, mut draft) = card_fixture(dir.path(), &server.uri());
        draft.prepare_retests = true;
        let task = send_quote(&state, &estimate_real(&state, &draft)).await;
        assert_eq!(task.status, TaskStatus::Completed, "{task:?}");
        if mode == "cards" {
            assert_eq!(count(&state, "rs_retest"), 2);
            state.db.lock().unwrap().execute("UPDATE question SET stem=replace(stem,'HIDDEN','HI　DD EN') WHERE id IN (SELECT question_id FROM rs_retest)",[]).unwrap();
            let second = send_quote(&state, &estimate_real(&state, &draft)).await;
            assert_eq!(second.status, TaskStatus::Completed, "{second:?}");
            assert_eq!(count(&state, "rs_retest"), 2);
            assert_eq!(count(&state, "question"), 4);
            assert!(
                artifact_get(
                    &state.db.lock().unwrap(),
                    second.artifact_id.as_ref().unwrap()
                )
                .unwrap()
                .content_md
                .contains("不足")
            );
        } else {
            assert_eq!(count(&state, "rs_retest"), 0);
            assert_eq!(count(&state, "question"), 2);
            assert!(
                artifact_get(
                    &state.db.lock().unwrap(),
                    task.artifact_id.as_ref().unwrap()
                )
                .unwrap()
                .content_md
                .contains("不足")
            );
        }
    }
}

#[tokio::test]
async fn b9_retry_uncertain_does_not_repost_retest_or_compose() {
    let server = MockServer::start().await;
    let failed = AtomicUsize::new(0);
    Mock::given(method("POST"))
        .respond_with(move |r: &Request| {
            let data = wire_input(r);
            if data["kind"] == "retest"
                && data["slot"] == 1
                && failed.fetch_add(1, Ordering::SeqCst) == 0
            {
                ResponseTemplate::new(503)
            } else {
                Reply("cards").respond(r)
            }
        })
        .mount(&server)
        .await;
    let dir = tempdir().unwrap();
    let (state, mut draft) = card_fixture(dir.path(), &server.uri());
    draft.prepare_retests = true;
    let task = send_quote(&state, &estimate_real(&state, &draft)).await;
    assert_eq!(task.status, TaskStatus::Failed);
    let step = task_get(&state.db.lock().unwrap(), &task.id)
        .unwrap()
        .steps
        .into_iter()
        .find(|s| s.status == TaskStepStatus::Failed)
        .unwrap();
    assert_eq!(step.step_kind, "retest");
    assert_eq!(step.error_code.as_deref(), Some("review_usage_uncertain"));
    assert!(
        retry_failed_task_to_completion(state.clone(), task.id.clone(), noop_emitter())
            .await
            .is_err()
    );
    assert_eq!(posted(&server, 0).await.len(), 6);
    assert_eq!(count(&state, "question"), 0);
    review::retry_uncertain(
        state.clone(),
        task.id.clone(),
        step.id,
        step.attempts,
        noop_emitter(),
    )
    .await
    .unwrap();
    let done = finished(&state, &task.id).await;
    assert_eq!(done.status, TaskStatus::Completed, "{done:?}");
    assert_eq!(count(&state, "rs_retest"), 2);
    let posts = posted(&server, 0).await;
    assert_eq!(posts.len(), 7);
    assert_eq!(posts[5], posts[6]);
}

#[tokio::test]
async fn b9_retest_then_personal_restart_keeps_both_publications() {
    let server = MockServer::start().await;
    let failures = AtomicUsize::new(0);
    Mock::given(method("POST"))
        .respond_with(move |r: &Request| {
            if wire_input(r)["kind"] == "personal_notes"
                && failures.fetch_add(1, Ordering::SeqCst) == 0
            {
                ResponseTemplate::new(503)
            } else {
                Reply("cards").respond(r)
            }
        })
        .mount(&server)
        .await;
    let dir = tempdir().unwrap();
    let (state, mut draft) = personal_fixture(dir.path(), &server.uri());
    draft.prepare_retests = true;
    let failed = send_quote(&state, &estimate_real(&state, &draft)).await;
    assert_eq!(failed.status, TaskStatus::Failed);
    assert!(failed.artifact_id.is_some());
    let step = task_get(&state.db.lock().unwrap(), &failed.id)
        .unwrap()
        .steps
        .into_iter()
        .find(|s| s.status == TaskStepStatus::Failed)
        .unwrap();
    assert_eq!(step.step_kind, "personal_notes");
    assert_eq!(count(&state, "rs_guide_card"), 2);
    assert_eq!(count(&state, "rs_retest"), 1);
    let before = posted(&server, 0).await.len();
    review::retry_uncertain(
        state.clone(),
        failed.id.clone(),
        step.id,
        step.attempts,
        noop_emitter(),
    )
    .await
    .unwrap();
    let done = finished(&state, &failed.id).await;
    assert_eq!(done.status, TaskStatus::Completed, "{done:?}");
    assert_eq!(count(&state, "rs_review_version"), 2);
    assert_eq!(count(&state, "rs_retest"), 1);
    assert_eq!(count(&state, "rs_guide_card"), 2);
    let posts = posted(&server, 0).await;
    assert_eq!(posts.len(), before + 1);
    assert_eq!(posts[before]["kind"], "personal_notes");
    assert!(!json!(posts).to_string().contains("HIDDEN"));
}

fn setup(conn: Connection, dir: &Path, url: &str) -> (Arc<AppState>, ReviewDraft) {
    let draft = manifest::fixture(&conn);
    seed_builtin_skills(&conn).unwrap();
    let state = build_state(conn, dir);
    configure_deepseek_roles(&state, url, None, "zh-CN", None);
    (state, draft)
}

fn confirm(state: &Arc<AppState>, draft: &ReviewDraft) -> ReviewStart {
    let db = state.db.lock().unwrap();
    let quote = quote::estimate_with(&db, state.secrets.as_ref(), draft, |_, r| {
        Ok(manifest::sample(r))
    })
    .unwrap();
    ReviewStart {
        request_id: uuid::Uuid::now_v7().to_string(),
        quote_id: quote.quote_id,
        digest: quote.digest,
    }
}

fn claim(
    state: &Arc<AppState>,
    req: &ReviewStart,
) -> crate::error::AppResult<(crate::tasks::TaskView, bool)> {
    run::claim_with(
        &mut state.db.lock().unwrap(),
        state.secrets.as_ref(),
        req,
        |_, r| Ok(manifest::sample(r)),
    )
}

#[test]
fn b3_uncertain_view_requires_stale_review_and_an_unresolved_send() {
    let dir = tempdir().unwrap();
    let (state, draft) = setup(open_memory().unwrap(), dir.path(), "http://127.0.0.1:1");
    let (task, _) = claim(&state, &confirm(&state, &draft)).unwrap();
    let db = state.db.lock().unwrap();
    let read = || {
        task_get(&db, &task.id).unwrap().steps[0]
            .error_code
            .clone()
            .unwrap()
    };
    let original = "review_output_invalid";
    db.execute_batch(
        "UPDATE task SET status='failed',error_code='review_quote_stale';
        UPDATE task_step SET status='failed',error_code='review_output_invalid' WHERE ord=0;",
    )
    .unwrap();
    for output in [
        None,
        Some("invalid"),
        Some(r#"{"sending":null,"done":{}}"#),
        Some(r#"{"sending":false,"done":{}}"#),
    ] {
        db.execute("UPDATE task_step SET output_json=?1 WHERE ord=0", [output])
            .unwrap();
        assert_eq!(read(), original);
    }
    db.execute(
        "UPDATE task_step SET output_json=json_object('sending',printf('%064d',1),'done',json('{}')),
         status='pending' WHERE ord=0",
        [],
    )
    .unwrap();
    assert_eq!(read(), original);
    db.execute_batch(
        "UPDATE task_step SET status='failed' WHERE ord=0;
         UPDATE task SET error_code='review_source_stale';",
    )
    .unwrap();
    assert_eq!(read(), original);
    db.execute(
        "UPDATE task SET kind='skill',error_code='review_quote_stale'",
        [],
    )
    .unwrap();
    assert_eq!(read(), original);
    db.execute("UPDATE task SET kind='review_v1'", []).unwrap();
    assert_eq!(read(), "review_usage_uncertain");
    let detail = || serde_json::to_value(task_get(&db, &task.id).unwrap()).unwrap();
    assert_eq!(detail()["steps"][0]["reviewReplyRejected"], true);
    db.execute("UPDATE task_step SET error_code='review_quote_stale' WHERE ord=0", []).unwrap();
    assert!(detail()["steps"][0].get("reviewReplyRejected").is_none());
    db.execute("UPDATE task_step SET error_code=?1 WHERE ord=0", [original]).unwrap();
    let stored: String = db
        .query_row("SELECT error_code FROM task_step WHERE ord=0", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(stored, original);
}

#[test]
fn b3_claim_once_and_reject_stale() {
    let dir = tempdir().unwrap();
    let (state, draft) = setup(open_memory().unwrap(), dir.path(), "http://127.0.0.1:1");
    let stale = confirm(&state, &draft);
    state
        .db
        .lock()
        .unwrap()
        .execute("UPDATE rs_review_quote SET expires_at=0", [])
        .unwrap();
    assert_eq!(
        claim(&state, &stale).unwrap_err().code,
        "review_quote_stale"
    );
    let change = confirm(&state, &draft);
    state
        .db
        .lock()
        .unwrap()
        .execute("UPDATE provider SET base_url='http://127.0.0.1:2'", [])
        .unwrap();
    assert_eq!(
        claim(&state, &change).unwrap_err().code,
        "review_quote_stale"
    );
    let fresh = confirm(&state, &draft);
    let (a, b) = std::thread::scope(|s| {
        let a = s.spawn(|| claim(&state, &fresh).unwrap());
        let b = s.spawn(|| claim(&state, &fresh).unwrap());
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_eq!(a.0.id, b.0.id);
    assert_ne!(a.1, b.1);
    let db = state.db.lock().unwrap();
    assert_eq!(task_list(&db, None, None).unwrap().len(), 1);
    db.execute(
        "UPDATE task_step SET status='running', output_json=?1 WHERE ord=0",
        [r#"{"sending":"subcall-1","done":{}}"#],
    )
    .unwrap();
    assert_eq!(recover_interrupted_tasks(&db).unwrap(), 1);
    let interrupted = task_get(&db, &a.0.id).unwrap();
    assert_eq!(
        interrupted.task.error_code.as_deref(),
        Some("review_quote_stale")
    );
    assert_eq!(interrupted.steps[0].status, TaskStepStatus::Paused);
    drop(db);
    assert!(!claim(&state, &fresh).unwrap().1);
}

#[tokio::test]
async fn b3_legacy_launch_and_recovery_blocked_before_claim() {
    let dir = tempdir().unwrap();
    let (state, draft) = setup(open_memory().unwrap(), dir.path(), "http://127.0.0.1:1");
    for slug in ["ks.review.study-guide", "ks.review.cram-sheet"] {
        let skill = crate::skills::get_skill_bundle(&state.db.lock().unwrap(), slug).unwrap();
        for skill_id in [slug.to_owned(), skill.row_id] {
            let request = RunSkillRequest {
                skill_id,
                scope_kind: "course".into(),
                scope_id: draft.scope_id.clone(),
                section_ids: None,
                detail: None,
                out_lang: None,
                custom_prompt: None,
                title: None,
            };
            assert_eq!(
                start_skill_task_bg(state.clone(), request, noop_emitter())
                    .await
                    .unwrap_err()
                    .code,
                "review_quote_stale"
            );
        }
    }
    let fresh = confirm(&state, &draft);
    let (view, _) = claim(&state, &fresh).unwrap();
    {
        let db = state.db.lock().unwrap();
        db.execute(
            "UPDATE task_step SET status='running',output_json=?1 WHERE ord=0",
            [r#"{"sending":"pending","done":{}}"#],
        )
        .unwrap();
        recover_interrupted_tasks(&db).unwrap();
    }
    for err in [
        resume_task_bg(state.clone(), view.id.clone(), noop_emitter()).await,
        retry_failed_task_bg(state.clone(), view.id.clone(), noop_emitter()).await,
        task_approve_checkpoint(&state, &view.id, "{}", noop_emitter()).await,
    ] {
        assert_eq!(err.unwrap_err().code, "review_quote_stale");
    }
    assert!(state.tasks.lock().unwrap().is_empty());
    let db = state.db.lock().unwrap();
    assert_eq!(
        task_get(&db, &view.id).unwrap().task.status,
        TaskStatus::Paused
    );
    assert_eq!(task_list(&db, None, None).unwrap().len(), 1);
}

#[tokio::test]
async fn b3_model_override_rechecks_provider_and_credentials_before_each_send() {
    for change in ["endpoint", "kind", "rotate", "revoke"] {
        let defaults = mock("success").await;
        let selected = mock("success").await;
        let dir = tempdir().unwrap();
        let (state, mut draft) =
            model_override_fixture(dir.path(), &defaults.uri(), &selected.uri());
        draft.direct_source = Some(true);
        let (req, _) = real_fixture(&state, &draft);
        let owner = state.clone();
        let provider_id = draft.model_override.unwrap().provider_id;
        let old_url = selected.uri();
        let other_url = defaults.uri();
        let emit: TaskEmitter = Arc::new(move |event| {
            if !matches!(event, TaskEvent::StepStarted { step_key, .. } if step_key == "compose") {
                return;
            }
            if change == "revoke" {
                owner.secrets.delete(&provider_id).unwrap();
                return;
            }
            upsert_provider(
                &owner.db.lock().unwrap(),
                owner.secrets.as_ref(),
                ProviderInput {
                    id: Some(provider_id.clone()),
                    name: "Selected for this review".into(),
                    kind: if change == "kind" {
                        ProviderKind::Local
                    } else {
                        ProviderKind::OpenaiCompatible
                    },
                    base_url: if change == "endpoint" {
                        other_url.clone()
                    } else {
                        old_url.clone()
                    },
                    api_key: (change == "rotate").then(|| "changed-test-key".into()),
                },
            )
            .unwrap();
        });
        let id = review::start(state.clone(), req, emit).unwrap().id;
        let failed = finished(&state, &id).await;
        assert_eq!(
            failed.error_code.as_deref(),
            Some("review_quote_stale"),
            "{change}"
        );
        let sent = posted(&selected, 0).await;
        assert_eq!(sent.len(), 1, "{change}");
        assert_eq!(sent[0]["kind"], "overview");
        assert!(defaults.received_requests().await.unwrap().is_empty());
        assert_eq!(count(&state, "artifact"), 0);
        let db = state.db.lock().unwrap();
        let sending: bool = db
            .query_row(
                "SELECT json_extract(output_json,'$.sending') IS NOT NULL FROM task_step
                 WHERE task_id=?1 AND step_kind='compose'",
                [&id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!sending, "{change}");
        let leaked: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM task_step
                           WHERE input_json LIKE '%test-key%' OR output_json LIKE '%test-key%')
                 OR EXISTS(SELECT 1 FROM rs_review_run WHERE manifest_json LIKE '%test-key%')
                 OR EXISTS(SELECT 1 FROM rs_review_quote WHERE manifest_json LIKE '%test-key%')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!leaked);
    }
}
