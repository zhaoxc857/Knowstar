use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rusqlite::params;
use tokio_util::sync::CancellationToken;

use super::context::estimate_messages_tokens;
use super::retrieval::select_balanced_chunks;
use super::steps::{complete_text_with_garble_guard, resolve_and_read_controlled_vision_image};
use super::*;
use crate::db::{now_millis, open_memory};
use crate::error::AppResult;
use crate::llm::gateway::LlmGateway;
use crate::llm::{
    ChatMessage, ChatProvider, ChatRole, ModelCaps, MultimodalCompletionRequest,
    TextCompletionRequest, Usage,
};
use crate::materials::course_create;
use crate::providers::{ProviderInput, ProviderKind, set_model_caps, upsert_provider};
use crate::secrets::MemoryStore;
use crate::settings::{AppSettings, ModelRef, ModelRole, set_settings};
use crate::sidecar::SidecarManager;
use crate::skills::loader::SkillStepDef;
use crate::skills::template::split_system_user_messages;
use crate::state::AppState;

#[test]
fn review_synthesis_receives_titles_and_tasks_without_internal_ids_or_answer_keys() {
    let units = vec![
        serde_json::json!({"itemTitle":"Original title", "output":"## Chapter 3\nFact [[cite:src3|p.3]]\n:::question\nstem: Calculate\nanswer: SECRET\n:::"}),
        serde_json::json!({"itemTitle":"Chapter 5", "output":"Second fact"}),
    ];
    let text = super::steps::synthesis_source(&units, true);
    assert!(text.contains("## Chapter 3\nFact [[cite:src3|p.3]]\nCalculate"));
    assert!(text.contains("## Chapter 5\nSecond fact"));
    for forbidden in ["SECRET", "[P1]", "[P2]", "Original title"] {
        assert!(!text.contains(forbidden), "{text}");
    }
    let custom = super::steps::synthesis_source(&units, false);
    assert!(custom.starts_with("### [P1] Original title\n## Chapter 3"));
    assert!(custom.contains("answer: SECRET"));
}

#[test]
fn guide_overview_keeps_source_numbers_when_headings_are_topical() {
    let units = vec![
        serde_json::json!({"itemTitle":"第二章 — 电路", "output":"## 组合逻辑\n内容"}),
        serde_json::json!({"itemTitle":"第十章 — 时序", "output":"# 第十章 计数器\n内容"}),
        serde_json::json!({"itemTitle":"Chapter 12 — Vectors", "output":"## Chapter 3\nReview"}),
    ];
    let text = super::steps::synthesis_source(&units, true);
    assert!(text.contains("第二章 — 电路"), "{text}");
    assert!(text.contains("组合逻辑"), "{text}");
    assert_eq!(text.matches("第十章").count(), 1, "{text}");
    assert!(text.contains("Chapter 12 — Vectors"), "{text}");
    assert!(!text.contains("[P1]"));
}

#[test]
fn lecture_cannot_ground_a_citation_on_formatted_text_alone() {
    let ctx = serde_json::json!({
        "skillId": "ks.learn.lecture-notes", "out_lang": "en-US",
        "ctx": {"output": {"formattedContext": "[chunk:fake|p.7] Text", "chunks": []}}
    });
    let text = super::steps::ground_document("Claim [[cite:fake|p.7]]".into(), &ctx);
    assert_eq!(text, "Claim (unverified source)");
}

#[test]
fn lecture_metadata_renders_without_html_and_preserves_examples() {
    let ctx = serde_json::json!({"skillId":"ks.learn.lecture-notes"});
    let example = "~~~html\n<small>literal</small>\n~~~";
    let raw = format!("# Chapter 10\n\n<small>Volume 2 · p.3</small>\n\n{example}");
    let clean = super::steps::ground_document(raw.clone(), &ctx);
    assert_eq!(clean, format!("# Chapter 10\n\n*Volume 2 · p.3*\n\n{example}"));
    assert_eq!(super::steps::ground_document(clean.clone(), &ctx), clean);
    assert_eq!(super::steps::ground_document(raw.clone(), &serde_json::json!({})), raw);
}

fn make_chunk(id: &str, mid: &str, m_ord: i64, sid: &str, ord: i64, text: &str) -> RetrievedChunk {
    RetrievedChunk {
        id: id.to_string(),
        material_id: mid.to_string(),
        material_title: format!("Mat {mid}"),
        section_id: sid.to_string(),
        section_title: format!("Sec {sid}"),
        page_start: 1,
        page_end: 1,
        ord,
        material_ord: m_ord,
        text: text.to_string(),
    }
}

#[test]
fn chapter_order_aligns_course_picker_batches_and_retrieval_without_changing_plan_order() {
    use crate::materials::{StudyPlanInput, material_list, plan_upsert};
    let mut conn = open_memory().unwrap();
    let course = course_create(&conn, "Review order", None).unwrap();
    let titles = [
        "第十章",
        "补充材料 (1)",
        "第六章",
        "N3_逻辑门电路_P10",
        "第２章",
        "N3_逻辑门电路_P2 (1)",
        "第一章",
        "附录",
        "概率论 第四章（下）",
        "第四章（上）",
    ];
    for (i, title) in titles.iter().enumerate() {
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES (?1, ?2, 'pdf', ?3, ?1, ?1, 6, 'ready', ?4, ?4)",
            params![format!("m{i}"), course.id, title, i as i64],
        ).unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, ord, level, title, page_start, page_end)
             VALUES (?1, ?2, 0, 1, 'Topic', 1, 6)",
            params![format!("s{i}"), format!("m{i}")],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, material_id, section_id, ord, text, page_start, page_end, token_count)
             VALUES (?1, ?2, ?3, 0, 'Example', 1, 1, 4)",
            params![format!("c{i}"), format!("m{i}"), format!("s{i}")],
        ).unwrap();
    }
    let expected = ["m6", "m4", "m5", "m3", "m9", "m8", "m2", "m0", "m1", "m7"];
    let scope = resolve_scope_context(&conn, "course", &course.id, None).unwrap();
    assert_eq!(
        scope
            .materials
            .iter()
            .map(|m| m.0.as_str())
            .collect::<Vec<_>>(),
        expected
    );
    let picker = material_list(&conn, Some(&course.id), false).unwrap();
    assert_eq!(
        picker.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        expected
    );
    assert_eq!(material_list(&conn, None, false).unwrap()[0].id, "m9");
    let chunks = retrieve_chunks_sync(&conn, &scope, None, 0, false).unwrap();
    assert_eq!(
        chunks
            .iter()
            .map(|c| c.material_id.as_str())
            .collect::<Vec<_>>(),
        expected
    );

    let ids = ["s0".into(), "s6".into(), "s4".into(), "s6".into()];
    let custom = resolve_scope_context(&conn, "course", &course.id, Some(&ids)).unwrap();
    let batches = plan_section_batches(&custom.sections, 9000);
    assert_eq!(
        batches
            .iter()
            .map(|s| s.material_id.as_str())
            .collect::<Vec<_>>(),
        ["m6", "m4", "m0"]
    );
    let plan = plan_upsert(
        &mut conn,
        StudyPlanInput {
            id: None,
            title: "Review backwards".into(),
            goal: None,
            deadline: None,
            course_id: Some(course.id.clone()),
            material_ids: vec!["m0".into(), "m6".into()],
        },
    )
    .unwrap();
    let planned = resolve_scope_context(&conn, "plan", &plan.id, None).unwrap();
    assert_eq!(planned.sections[0].material_id, "m0");
}

#[test]
fn chapter_order_in_one_book_moves_complete_subtrees_and_keeps_original_pages() {
    let conn = open_memory().unwrap();
    let course = course_create(&conn, "One book", None).unwrap();
    conn.execute(
        "INSERT INTO material (id,course_id,kind,title,file_path,sha256,page_count,parse_status,created_at,updated_at)
         VALUES ('book', ?1,'pdf','Book','book','book',20,'ready',1,1)", [&course.id],
    ).unwrap();
    conn.execute_batch(
        "INSERT INTO section (id,material_id,parent_id,ord,level,title,page_start,page_end) VALUES
            ('intro','book',NULL,0,1,'前言',1,1),
            ('ten','book',NULL,1,1,'第十章',2,9),
            ('ten-sub','book','ten',2,2,'Example',2,9),
            ('two','book',NULL,3,1,'第二章',10,18),
            ('two-sub','book','two',4,2,'Example',12,13),
            ('end','book',NULL,5,1,'附录',19,20);
         INSERT INTO chunk (id,material_id,section_id,ord,text,page_start,page_end,token_count) VALUES
            ('c1','book','ten-sub',1,'Later topic',2,2,10),
            ('c2','book','two-sub',2,'Earlier topic',12,12,10);",
    ).unwrap();
    let all = resolve_scope_context(&conn, "material", "book", None).unwrap();
    assert_eq!(
        all.sections
            .iter()
            .map(|s| s.id.as_str())
            .collect::<Vec<_>>(),
        ["intro", "two", "ten", "end"]
    );
    let ids = ["ten".into(), "two".into(), "two-sub".into()];
    let scope = resolve_scope_context(&conn, "material", "book", Some(&ids)).unwrap();
    let batches = plan_section_batches(&scope.sections, 9000);
    assert_eq!(batches[0].section_ids, ["two", "ten"]);
    assert_eq!((batches[0].page_start, batches[0].page_end), (2, 18));
    let chunks = retrieve_chunks_sync(&conn, &scope, Some(&batches[0]), 40, false).unwrap();
    assert_eq!(
        chunks
            .iter()
            .map(|c| (c.id.as_str(), c.page_start))
            .collect::<Vec<_>>(),
        [("c2", 12), ("c1", 2)]
    );
    let capped = retrieve_chunks_sync(&conn, &scope, None, 1, false).unwrap();
    assert_eq!(
        capped[0].id, "c2",
        "selection must honor chapter order before truncation"
    );
    let first = retrieve_chunks_sync(&conn, &scope, Some(&scope.sections[0]), 40, true).unwrap();
    assert_eq!(
        first.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        ["c2"]
    );
    let detail = crate::materials::material_get(&conn, "book").unwrap();
    assert_eq!(
        detail.sections[1].id, "ten",
        "the reader keeps the physical outline"
    );
    assert_eq!(
        serde_json::to_value(detail).unwrap()["generationOrder"],
        serde_json::json!([0, 3, 4, 1, 2, 5])
    );
}

#[test]
fn chapter_order_breaks_outline_ties_by_page_and_keeps_parent_coverage() {
    let conn = open_memory().unwrap();
    let course = course_create(&conn, "Tied outline", None).unwrap();
    conn.execute(
        "INSERT INTO material (id,course_id,kind,title,file_path,sha256,page_count,parse_status,created_at,updated_at)
         VALUES ('book', ?1,'pdf','Book','book','book',20,'ready',1,1)", [&course.id],
    ).unwrap();
    conn.execute_batch(
        "INSERT INTO section (id,material_id,parent_id,ord,level,title,page_start,page_end) VALUES
            ('a','book',NULL,0,1,'Methods',10,20),
            ('z','book',NULL,0,1,'Introduction',1,9),
            ('child','book','z',0,2,'Example',2,4);",
    )
    .unwrap();
    let selected = ["child".into(), "a".into(), "z".into()];
    let scope = resolve_scope_context(&conn, "material", "book", Some(&selected)).unwrap();
    let batches = plan_section_batches(&scope.sections, 9000);
    assert_eq!(batches[0].section_ids, ["z", "a"]);
    assert_eq!((batches[0].page_start, batches[0].page_end), (1, 20));
    let detail = crate::materials::material_get(&conn, "book").unwrap();
    assert_eq!(detail.sections[0].id, "z");
}

#[test]
fn select_balanced_chunks_distributes_across_materials_and_sections() {
    let mut all = Vec::new();
    for i in 0..30 {
        let sec = if i < 15 { "s1_a" } else { "s1_b" };
        all.push(make_chunk(&format!("c1_{i}"), "m1", 0, sec, i, "m1 text"));
    }
    for i in 0..30 {
        let sec = if i < 15 { "s2_a" } else { "s2_b" };
        all.push(make_chunk(&format!("c2_{i}"), "m2", 1, sec, i, "m2 text"));
    }

    let picked = select_balanced_chunks(all, &HashMap::new(), 12);
    assert_eq!(picked.len(), 12);
    assert_eq!(picked.iter().filter(|c| c.material_id == "m1").count(), 6);
    assert_eq!(picked.iter().filter(|c| c.material_id == "m2").count(), 6);
    assert_eq!(picked.iter().filter(|c| c.section_id == "s1_a").count(), 3);
    assert_eq!(picked.iter().filter(|c| c.section_id == "s1_b").count(), 3);
    assert_eq!(picked.iter().filter(|c| c.section_id == "s2_a").count(), 3);
    assert_eq!(picked.iter().filter(|c| c.section_id == "s2_b").count(), 3);
}

#[tokio::test]
async fn execute_retrieve_step_prioritizes_kp_ids_honors_sections_and_caps_context_window() {
    let dir = tempfile::tempdir().unwrap();
    let conn = open_memory().unwrap();
    let now = now_millis();
    let course = course_create(&conn, "Practice Scope", None).unwrap();

    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES ('m1', ?1, 'pdf', 'M1', '/tmp/m1.pdf', 'sha1', 4, 'ready', ?2, ?2)",
        params![course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES ('sec1', 'm1', NULL, 0, 1, 'Sec 1', 1, 2),
                ('sec2', 'm1', NULL, 1, 1, 'Sec 2', 3, 4)",
        [],
    )
    .unwrap();
    let big_body = "Detailed explanation of theorem and proof. ".repeat(120);
    for i in 0..8 {
        let sid = if i < 4 { "sec1" } else { "sec2" };
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
             VALUES (?1, ?2, 'm1', ?3, ?4, 1, 1, NULL, 500)",
            params![format!("chk_{i}"), sid, i, format!("Chunk {i}: {big_body}")],
        )
        .unwrap();
    }
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, created_at, updated_at)
         VALUES ('kp_sec2', ?1, 'm1', 'sec2', 'Sec 2 KP', 'Summary', ?2, ?2)",
        params![course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point_chunk (kp_id, chunk_id, relevance) VALUES ('kp_sec2', 'chk_7', 0.99)",
        [],
    )
    .unwrap();

    // Configure small context_window (4000 -> 55% = 2200 token budget)
    let secrets = MemoryStore::new();
    let prov = upsert_provider(
        &conn,
        &secrets,
        ProviderInput {
            id: None,
            name: "Test".to_string(),
            kind: ProviderKind::OpenaiCompatible,
            base_url: "http://127.0.0.1:9".to_string(),
            api_key: Some("sk-test".to_string()),
        },
    )
    .unwrap();
    set_model_caps(
        &conn,
        &prov.id,
        "small-cw",
        &ModelCaps {
            vision: false,
            json: true,
            tools: false,
            reasoning: false,
            context_window: Some(4000),
        },
    )
    .unwrap();
    let mut roles = HashMap::new();
    roles.insert(
        ModelRole::Main,
        ModelRef {
            provider_id: prov.id,
            model: "small-cw".to_string(),
        },
    );
    set_settings(
        &conn,
        &AppSettings {
            roles,
            ..AppSettings::default()
        },
    )
    .unwrap();

    let http = crate::http_client();
    let state = Arc::new(AppState {
        db: std::sync::Mutex::new(conn),
        secrets: Arc::new(secrets),
        http: http.clone(),
        llm: Arc::new(LlmGateway::new(http)),
        streams: Arc::new(std::sync::Mutex::new(HashMap::new())),
        tasks: Arc::new(std::sync::Mutex::new(HashMap::new())),
        sidecar: Arc::new(SidecarManager::new(None)),
        data_dir: dir.path().to_path_buf(),
        resource_dir: None,
        app_version: "0.1.0".to_string(),
        import_locks: Arc::new(std::sync::Mutex::new(HashMap::new())),
    });

    // 1. Scope restricted to sec2 -> only sec2 chunks
    let scope_sec2 = {
        let conn = state.db.lock().unwrap();
        resolve_scope_context(&conn, "section", "sec2", None).unwrap()
    };
    let step = SkillStepDef {
        id: "ctx".to_string(),
        step_use: crate::skills::loader::StepKind::Retrieve,
        over: None,
        role: None,
        prompt: None,
        when: None,
        with: serde_yaml_ng::from_str("top_k: 8\ninclude_neighbors: false\n").unwrap(),
        output: None,
        steps: Vec::new(),
    };
    let env = minijinja::Environment::new();
    let out_sec2 = execute_retrieve_step(
        &state,
        &scope_sec2,
        &step,
        None,
        &env,
        &serde_json::json!({}),
    )
    .await
    .unwrap();
    let sec2_ids: Vec<String> = out_sec2["chunks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["sectionId"].as_str().unwrap().to_string())
        .collect();
    assert!(!sec2_ids.is_empty());
    assert!(sec2_ids.iter().all(|s| s == "sec2"));

    // 2. kpIds scoping + context_window capping (< 8 chunks, includes chk_7)
    let scope_mat = {
        let conn = state.db.lock().unwrap();
        resolve_scope_context(&conn, "material", "m1", None).unwrap()
    };
    let mut step_small = step.clone();
    step_small.with = serde_yaml_ng::from_str("top_k: 8\nmax_context_tokens: 1500\n").unwrap();
    let out_kp = execute_retrieve_step(
        &state,
        &scope_mat,
        &step_small,
        None,
        &env,
        &serde_json::json!({ "kpIds": ["kp_sec2"] }),
    )
    .await
    .unwrap();
    let returned = out_kp["chunks"].as_array().unwrap();
    assert!(!returned.is_empty() && returned.len() < 8, "len={}", returned.len());
    assert!(returned.iter().any(|c| c["id"] == "chk_7"));

    // A selected chapter excludes both a stale direct link and an adjacent
    // chunk across its boundary. A focused practice set cannot pad to top_k.
    {
        let conn = state.db.lock().unwrap();
        conn.execute(
            "INSERT INTO knowledge_point_chunk (kp_id, chunk_id, relevance)
             VALUES ('kp_sec2','chk_3',1.0), ('kp_sec2','chk_4',0.99)",
            [],
        )
        .unwrap();
    }
    let mut expanded = step.clone();
    expanded.with =
        serde_yaml_ng::from_str("top_k: 8\ninclude_neighbors: true\nmax_context_tokens: 32000\n")
            .unwrap();
    let practice = serde_json::json!({"skillId":"ks.practice.generate","kpIds":["kp_sec2"]});
    let output = execute_retrieve_step(&state, &scope_sec2, &expanded, None, &env, &practice)
        .await
        .unwrap();
    let items = output["chunks"].as_array().unwrap();
    assert!(items.iter().any(|c| c["id"] == "chk_4"));
    assert!(items.iter().all(|c| c["sectionId"] == "sec2"));
    state
        .db
        .lock()
        .unwrap()
        .execute(
            "DELETE FROM knowledge_point_chunk WHERE chunk_id = 'chk_3'",
            [],
        )
        .unwrap();
    let output = execute_retrieve_step(&state, &scope_mat, &expanded, None, &env, &practice)
        .await
        .unwrap();
    let items = output["chunks"].as_array().unwrap();
    assert!(items.iter().any(|c| c["id"] == "chk_5"));
    assert!(items.iter().all(|c| c["sectionId"] == "sec2"));
}

#[tokio::test]
async fn execute_retrieve_step_interleaves_multi_material_under_small_context_window() {
    let dir = tempfile::tempdir().unwrap();
    let conn = open_memory().unwrap();
    let now = now_millis();
    let course = course_create(&conn, "MultiMat Scope", None).unwrap();

    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES ('m1', ?1, 'pdf', 'Mat 1', '/tmp/m1.pdf', 'sha1', 4, 'ready', ?2, ?2),
                ('m2', ?1, 'pdf', 'Mat 2', '/tmp/m2.pdf', 'sha2', 4, 'ready', ?2, ?2)",
        params![course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES ('s1', 'm1', NULL, 0, 1, 'Sec 1', 1, 2),
                ('s2', 'm2', NULL, 0, 1, 'Sec 2', 1, 2)",
        [],
    )
    .unwrap();

    let big_body = "Matrix decomposition and eigenvalue theory explanation. ".repeat(35);
    for i in 0..4 {
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
             VALUES (?1, 's1', 'm1', ?2, ?3, 1, 1, NULL, 500)",
            params![format!("m1_chk_{i}"), i, format!("M1 chunk {i}: {big_body}")],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
             VALUES (?1, 's2', 'm2', ?2, ?3, 1, 1, NULL, 500)",
            params![format!("m2_chk_{i}"), i, format!("M2 chunk {i}: {big_body}")],
        )
        .unwrap();
    }

    let http = crate::http_client();
    let state = Arc::new(AppState {
        db: std::sync::Mutex::new(conn),
        secrets: Arc::new(MemoryStore::new()),
        http: http.clone(),
        llm: Arc::new(LlmGateway::new(http)),
        streams: Arc::new(std::sync::Mutex::new(HashMap::new())),
        tasks: Arc::new(std::sync::Mutex::new(HashMap::new())),
        sidecar: Arc::new(SidecarManager::new(None)),
        data_dir: dir.path().to_path_buf(),
        resource_dir: None,
        app_version: "0.1.0".to_string(),
        import_locks: Arc::new(std::sync::Mutex::new(HashMap::new())),
    });

    let scope = {
        let conn = state.db.lock().unwrap();
        resolve_scope_context(&conn, "course", &course.id, None).unwrap()
    };
    let step = SkillStepDef {
        id: "ctx".to_string(),
        step_use: crate::skills::loader::StepKind::Retrieve,
        over: None,
        role: None,
        prompt: None,
        when: None,
        with: serde_yaml_ng::from_str("top_k: 8\ninclude_neighbors: false\nmax_context_tokens: 1500\n").unwrap(),
        output: None,
        steps: Vec::new(),
    };
    let env = minijinja::Environment::new();
    let out = execute_retrieve_step(
        &state,
        &scope,
        &step,
        None,
        &env,
        &serde_json::json!({}),
    )
    .await
    .unwrap();

    let chunks = out["chunks"].as_array().unwrap();
    assert!(chunks.len() >= 2 && chunks.len() < 8, "len={}", chunks.len());
    assert!(chunks.iter().any(|c| c["materialId"] == "m1"));
    assert!(chunks.iter().any(|c| c["materialId"] == "m2"));

    // Verify canonical (material_ord, ord, id) order after truncation
    let mats: Vec<&str> = chunks
        .iter()
        .map(|c| c["materialId"].as_str().unwrap())
        .collect();
    let first_m2 = mats.iter().position(|m| *m == "m2").unwrap();
    assert!(mats[..first_m2].iter().all(|m| *m == "m1"));
    assert!(mats[first_m2..].iter().all(|m| *m == "m2"));
}

#[tokio::test]
async fn execute_retrieve_step_with_query_interleaves_multi_material_under_small_window() {
    let dir = tempfile::tempdir().unwrap();
    let conn = open_memory().unwrap();
    let now = now_millis();
    let course = course_create(&conn, "Query MultiMat Scope", None).unwrap();

    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES ('m1', ?1, 'pdf', 'Mat 1', '/tmp/m1.pdf', 'sha1', 4, 'ready', ?2, ?2),
                ('m2', ?1, 'pdf', 'Mat 2', '/tmp/m2.pdf', 'sha2', 4, 'ready', ?2, ?2),
                ('m3', ?1, 'pdf', 'Mat 3', '/tmp/m3.pdf', 'sha3', 4, 'ready', ?2, ?2)",
        params![course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES ('s1_a', 'm1', NULL, 0, 1, 'M1 Sec A', 1, 2),
                ('s1_b', 'm1', NULL, 1, 1, 'M1 Sec B', 3, 4),
                ('s2_a', 'm2', NULL, 0, 1, 'M2 Sec A', 1, 2),
                ('s2_b', 'm2', NULL, 1, 1, 'M2 Sec B', 3, 4),
                ('s3_a', 'm3', NULL, 0, 1, 'M3 Sec A', 1, 2),
                ('s3_b', 'm3', NULL, 1, 1, 'M3 Sec B', 3, 4)",
        [],
    )
    .unwrap();

    let eigen_body = "Eigenvalue spectral theorem proof and matrix analysis. ".repeat(35);
    let other_body = "Graph theory connectivity and spanning trees overview. ".repeat(35);
    for i in 0..4 {
        let s1 = if i < 2 { "s1_a" } else { "s1_b" };
        let s2 = if i < 2 { "s2_a" } else { "s2_b" };
        let s3 = if i < 2 { "s3_a" } else { "s3_b" };
        let m1_text = if i == 3 {
            format!("M1 chunk {i}: {eigen_body}")
        } else {
            format!("M1 chunk {i}: {other_body}")
        };
        let m3_text = if i == 3 {
            format!("M3 chunk {i}: {eigen_body}")
        } else {
            format!("M3 chunk {i}: {other_body}")
        };
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
             VALUES (?1, ?2, 'm1', ?3, ?4, 1, 1, NULL, 550)",
            params![format!("m1_chk_{i}"), s1, i, m1_text],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
             VALUES (?1, ?2, 'm2', ?3, ?4, 1, 1, NULL, 550)",
            params![format!("m2_chk_{i}"), s2, i, format!("M2 chunk {i}: {other_body}")],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
             VALUES (?1, ?2, 'm3', ?3, ?4, 1, 1, NULL, 550)",
            params![format!("m3_chk_{i}"), s3, i, m3_text],
        )
        .unwrap();
    }

    let http = crate::http_client();
    let state = Arc::new(AppState {
        db: std::sync::Mutex::new(conn),
        secrets: Arc::new(MemoryStore::new()),
        http: http.clone(),
        llm: Arc::new(LlmGateway::new(http)),
        streams: Arc::new(std::sync::Mutex::new(HashMap::new())),
        tasks: Arc::new(std::sync::Mutex::new(HashMap::new())),
        sidecar: Arc::new(SidecarManager::new(None)),
        data_dir: dir.path().to_path_buf(),
        resource_dir: None,
        app_version: "0.1.0".to_string(),
        import_locks: Arc::new(std::sync::Mutex::new(HashMap::new())),
    });

    let scope = {
        let conn = state.db.lock().unwrap();
        resolve_scope_context(&conn, "course", &course.id, None).unwrap()
    };
    let step = SkillStepDef {
        id: "ctx".to_string(),
        step_use: crate::skills::loader::StepKind::Retrieve,
        over: None,
        role: None,
        prompt: None,
        when: None,
        with: serde_yaml_ng::from_str(
            "top_k: 6\ninclude_neighbors: false\nmax_context_tokens: 1500\nquery: \"Eigenvalue\"\n",
        )
        .unwrap(),
        output: None,
        steps: Vec::new(),
    };
    let env = minijinja::Environment::new();
    let out = execute_retrieve_step(
        &state,
        &scope,
        &step,
        None,
        &env,
        &serde_json::json!({ "kpIds": [] }),
    )
    .await
    .unwrap();

    let chunks = out["chunks"].as_array().unwrap();
    assert!(chunks.len() >= 2 && chunks.len() <= 6, "len={}", chunks.len());
    let unique_mats: HashSet<&str> = chunks
        .iter()
        .map(|c| c["materialId"].as_str().unwrap())
        .collect();
    assert!(
        unique_mats.len() >= 2,
        "expected chunks from multiple materials, got {unique_mats:?}"
    );
    let mats: Vec<&str> = chunks
        .iter()
        .map(|c| c["materialId"].as_str().unwrap())
        .collect();
    assert!(
        mats.windows(2).all(|w| w[0] <= w[1]),
        "expected canonical (material_ord, ord, id) ordering, got {mats:?}"
    );
}

#[test]
fn validate_questions_v1_rejects_invalid_options_answer_keys_and_missing_rubric() {
    // Valid questions pass
    let valid = serde_json::json!({
        "questions": [
            {
                "kind": "multi_choice",
                "difficulty": "basic",
                "stem": "Pick A and C",
                "options": ["Option 1", "Option 2", "Option 3"],
                "answer_key": "AC"
            },
            {
                "kind": "short_answer",
                "difficulty": "intermediate",
                "stem": "Explain why",
                "options": [],
                "answer_key": "Because...",
                "rubric": "1. State core reason (1.0)"
            }
        ]
    })
    .to_string();
    assert!(validate_json_against_schema(Some("questions_v1"), &valid).is_ok());

    // Missing answer_key rejected
    let empty_key = serde_json::json!({
        "questions": [{
            "kind": "fill_blank",
            "difficulty": "basic",
            "stem": "x = ___",
            "options": [],
            "answer_key": "   "
        }]
    })
    .to_string();
    assert!(validate_json_against_schema(Some("questions_v1"), &empty_key).is_err());

    // Choice question with <2 options rejected
    let one_opt = serde_json::json!({
        "questions": [{
            "kind": "mcq",
            "difficulty": "basic",
            "stem": "Pick one",
            "options": ["Only one"],
            "answer_key": "A"
        }]
    })
    .to_string();
    assert!(validate_json_against_schema(Some("questions_v1"), &one_opt).is_err());

    // Choice question with out-of-range answer_key rejected
    let bad_key = serde_json::json!({
        "questions": [{
            "kind": "single_choice",
            "difficulty": "basic",
            "stem": "Pick one",
            "options": ["Opt A", "Opt B"],
            "answer_key": "D"
        }]
    })
    .to_string();
    assert!(validate_json_against_schema(Some("questions_v1"), &bad_key).is_err());

    // Subjective question without rubric rejected
    let no_rubric = serde_json::json!({
        "questions": [{
            "kind": "proof",
            "difficulty": "challenge",
            "stem": "Prove theorem",
            "options": [],
            "answer_key": "QED"
        }]
    })
    .to_string();
    assert!(validate_json_against_schema(Some("questions_v1"), &no_rubric).is_err());
}

#[tokio::test]
async fn execute_retrieve_step_plan_scope_with_query_hits_cross_course_and_excludes_non_plan_materials() {
    use crate::materials::{StudyPlanInput, plan_upsert};

    let dir = tempfile::tempdir().unwrap();
    let mut conn = open_memory().unwrap();
    let now = now_millis();
    let c1 = course_create(&conn, "Course C1", None).unwrap();
    let c2 = course_create(&conn, "Course C2", None).unwrap();

    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES ('m1_plan', ?1, 'pdf', 'InPlanC1.pdf', '/tmp/m1p.pdf', 'sha1', 2, 'ready', ?3, ?3),
                ('m1_unrelated', ?1, 'pdf', 'OutOfPlanC1.pdf', '/tmp/m1u.pdf', 'sha2', 2, 'ready', ?3, ?3),
                ('m2_plan', ?2, 'pdf', 'InPlanC2.pdf', '/tmp/m2p.pdf', 'sha3', 8, 'ready', ?3, ?3)",
        params![c1.id, c2.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES ('sec_m1p', 'm1_plan', NULL, 0, 1, 'M1 Plan Sec', 1, 2),
                ('sec_m1u', 'm1_unrelated', NULL, 0, 1, 'M1 Unrelated Sec', 1, 2),
                ('sec_m2p', 'm2_plan', NULL, 0, 1, 'M2 Plan Sec', 1, 8)",
        [],
    )
    .unwrap();

    conn.execute(
        "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
         VALUES ('chk_m1p_0', 'sec_m1p', 'm1_plan', 0, 'Linear algebra overview inside plan C1.', 1, 1, NULL, 20),
                ('chk_m1u_hit', 'sec_m1u', 'm1_unrelated', 0, 'Quantum entanglement alpha from unrelated course material.', 1, 1, NULL, 20)",
        [],
    )
    .unwrap();
    for i in 0..6 {
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
             VALUES (?1, 'sec_m2p', 'm2_plan', ?2, ?3, ?4, ?4, NULL, 20)",
            params![
                format!("chk_m2p_{i}"),
                i,
                format!("Filler background chapter {i} in plan C2."),
                i + 1
            ],
        )
        .unwrap();
    }
    conn.execute(
        "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
         VALUES ('chk_m2p_hit', 'sec_m2p', 'm2_plan', 6, 'Quantum entanglement target inside plan material.', 7, 7, NULL, 20)",
        [],
    )
    .unwrap();

    let plan = plan_upsert(
        &mut conn,
        StudyPlanInput {
            id: None,
            title: "Cross Course Plan".to_string(),
            goal: None,
            deadline: None,
            course_id: Some(c1.id.clone()),
            material_ids: vec!["m1_plan".to_string(), "m2_plan".to_string()],
        },
    )
    .unwrap();

    let http = crate::http_client();
    let state = Arc::new(AppState {
        db: std::sync::Mutex::new(conn),
        secrets: Arc::new(MemoryStore::new()),
        http: http.clone(),
        llm: Arc::new(LlmGateway::new(http)),
        streams: Arc::new(std::sync::Mutex::new(HashMap::new())),
        tasks: Arc::new(std::sync::Mutex::new(HashMap::new())),
        sidecar: Arc::new(SidecarManager::new(None)),
        data_dir: dir.path().to_path_buf(),
        resource_dir: None,
        app_version: "0.1.0".to_string(),
        import_locks: Arc::new(std::sync::Mutex::new(HashMap::new())),
    });

    let scope = {
        let conn = state.db.lock().unwrap();
        resolve_scope_context(&conn, "plan", &plan.id, None).unwrap()
    };
    assert_eq!(scope.course_id.as_deref(), Some(c1.id.as_str()));
    assert_eq!(scope.plan_id.as_deref(), Some(plan.id.as_str()));

    let step = SkillStepDef {
        id: "ctx".to_string(),
        step_use: crate::skills::loader::StepKind::Retrieve,
        over: None,
        role: None,
        prompt: None,
        when: None,
        with: serde_yaml_ng::from_str(
            "top_k: 5\ninclude_neighbors: false\nquery: \"quantum entanglement\"\n",
        )
        .unwrap(),
        output: None,
        steps: Vec::new(),
    };
    let env = minijinja::Environment::new();
    let out = execute_retrieve_step(
        &state,
        &scope,
        &step,
        None,
        &env,
        &serde_json::json!({}),
    )
    .await
    .unwrap();

    let chunks = out["chunks"].as_array().unwrap();
    let chunk_ids: Vec<&str> = chunks.iter().map(|c| c["id"].as_str().unwrap()).collect();
    let mat_ids: Vec<&str> = chunks
        .iter()
        .map(|c| c["materialId"].as_str().unwrap())
        .collect();
    let sec_ids: Vec<&str> = out["sectionIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap())
        .collect();

    assert!(
        chunk_ids.contains(&"chk_m2p_hit"),
        "expected cross-course plan target chunk chk_m2p_hit, got {chunk_ids:?}"
    );
    assert!(
        !chunk_ids.contains(&"chk_m1u_hit"),
        "non-plan chunk chk_m1u_hit leaked into results: {chunk_ids:?}"
    );
    assert!(
        !mat_ids.contains(&"m1_unrelated"),
        "non-plan material m1_unrelated leaked into results: {mat_ids:?}"
    );
    assert!(!sec_ids.contains(&"sec_m1u"));
    assert!(
        out["formattedContext"]
            .as_str()
            .unwrap()
            .contains("chk_m2p_hit")
    );
    assert!(
        !out["formattedContext"]
            .as_str()
            .unwrap()
            .contains("chk_m1u_hit")
    );
}

#[test]
fn inject_addon_guidance_appends_to_system_and_skips_fact_check_and_grading() {
    let guidance = "#### Add-on Skill: community.obsidian-markdown\nUse [[wikilinks]].";
    let rendered = "<!-- KS_SYSTEM -->\nPrimary system\n<!-- KS_USER -->\nUser context";

    // 1. Normal markdown step injects into existing System message
    let mut msgs = split_system_user_messages(rendered);
    inject_addon_guidance_into_messages(
        &mut msgs,
        "draft",
        Some("ks.learn.lecture-notes"),
        "ks-markdown",
        Some("zh-CN"),
        rendered,
        Some(guidance),
    );
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].role, ChatRole::System);
    assert!(msgs[0].content.contains("### Optional Add-on Skill Guidelines"));
    assert!(msgs[0].content.contains("Use [[wikilinks]]."));
    assert!(msgs[0].content.contains("`zh-CN`"));
    assert!(msgs[0].content.contains("[[cite:<chunkId>|p.<page>]]"));
    assert!(!msgs[0].content.contains("JSON schema"));
    assert!(!msgs[1].content.contains("Optional Add-on Skill Guidelines"));

    // 2. JSON step appends JSON schema preservation rule
    let mut json_msgs = split_system_user_messages(rendered);
    inject_addon_guidance_into_messages(
        &mut json_msgs,
        "generate",
        Some("ks.practice.generate"),
        "json",
        Some("en-US"),
        rendered,
        Some(guidance),
    );
    assert!(json_msgs[0].content.contains("Strictly preserve the required JSON schema"));

    // 3. fact_check and check steps are skipped
    for skip_id in ["fact_check", "check"] {
        let mut fc_msgs = split_system_user_messages(rendered);
        inject_addon_guidance_into_messages(
            &mut fc_msgs,
            skip_id,
            Some("ks.learn.lecture-notes"),
            "ks-markdown",
            Some("en-US"),
            rendered,
            Some(guidance),
        );
        assert!(
            !fc_msgs[0].content.contains("Optional Add-on Skill Guidelines"),
            "expected step id '{skip_id}' to skip add-on guidance"
        );
    }

    // 4. ks.practice.grade-subjective is skipped
    let mut grade_msgs = split_system_user_messages(rendered);
    inject_addon_guidance_into_messages(
        &mut grade_msgs,
        "grade",
        Some("ks.practice.grade-subjective"),
        "json",
        Some("en-US"),
        rendered,
        Some(guidance),
    );
    assert!(!grade_msgs[0].content.contains("Optional Add-on Skill Guidelines"));

    // 5. Already-rendered guidance is not duplicated
    let rendered_with = format!("{rendered}\n{guidance}");
    let mut dup_msgs = split_system_user_messages(&rendered_with);
    inject_addon_guidance_into_messages(
        &mut dup_msgs,
        "draft",
        Some("ks.learn.lecture-notes"),
        "ks-markdown",
        Some("en-US"),
        &rendered_with,
        Some(guidance),
    );
    assert!(!dup_msgs[0].content.contains("Optional Add-on Skill Guidelines"));

    // 6. User-only message list gets a prepended System message
    let mut user_only = vec![ChatMessage {
        role: ChatRole::User,
        content: "Hello".to_string(),
    }];
    inject_addon_guidance_into_messages(
        &mut user_only,
        "run",
        Some("custom.foo"),
        "text",
        Some("en-US"),
        "Hello",
        Some(guidance),
    );
    assert_eq!(user_only.len(), 2);
    assert_eq!(user_only[0].role, ChatRole::System);
    assert!(user_only[0].content.contains("Use [[wikilinks]]."));
}

#[test]
fn resolve_role_target_fast_uses_fast_when_configured_and_falls_back_to_main() {
    let conn = open_memory().unwrap();
    let secrets = MemoryStore::new();
    let prov = upsert_provider(
        &conn,
        &secrets,
        ProviderInput {
            id: None,
            name: "OpenAI".to_string(),
            kind: ProviderKind::OpenaiCompatible,
            base_url: "https://api.openai.com/v1".to_string(),
            api_key: Some("sk-test".to_string()),
        },
    )
    .unwrap();

    assert_eq!(parse_model_role(Some("fast")).unwrap(), ModelRole::Fast);

    // Only Main configured -> Fast automatically falls back to Main
    let mut roles = HashMap::new();
    roles.insert(
        ModelRole::Main,
        ModelRef {
            provider_id: prov.id.clone(),
            model: "gpt-4o".to_string(),
        },
    );
    set_settings(
        &conn,
        &AppSettings {
            roles: roles.clone(),
            ..AppSettings::default()
        },
    )
    .unwrap();

    let fallback = resolve_role_target(&conn, &secrets, ModelRole::Fast).unwrap();
    assert_eq!(fallback.role, ModelRole::Main);
    assert_eq!(fallback.model, "gpt-4o");

    // Once Fast is configured -> Fast resolves directly
    roles.insert(
        ModelRole::Fast,
        ModelRef {
            provider_id: prov.id,
            model: "gpt-4o-mini".to_string(),
        },
    );
    set_settings(
        &conn,
        &AppSettings {
            roles,
            ..AppSettings::default()
        },
    )
    .unwrap();

    let direct = resolve_role_target(&conn, &secrets, ModelRole::Fast).unwrap();
    assert_eq!(direct.role, ModelRole::Fast);
    assert_eq!(direct.model, "gpt-4o-mini");
}

#[test]
fn prompt_budget_respects_multibyte_boundaries_in_newline_search() {
    for text in ["汉", "🪐", "题目 🧑‍🎓 test\n解析"] {
        for budget in [96, 251, 750] {
            let mut messages = vec![ChatMessage {
                role: ChatRole::User,
                content: format!("{}\n\n请总结。", text.repeat(4000)),
            }];
            assert!(enforce_prompt_token_budget(&mut messages, budget));
            assert!(estimate_messages_tokens(&messages) <= budget);
            assert!(messages[0].content.ends_with("请总结。"));
        }
    }
}

#[test]
fn enforce_prompt_token_budget_trims_oversized_user_context_and_preserves_system_and_tail() {
    let mut small = vec![
        ChatMessage {
            role: ChatRole::System,
            content: "You are a helpful academic assistant.".to_string(),
        },
        ChatMessage {
            role: ChatRole::User,
            content: "Short question.".to_string(),
        },
    ];
    assert!(!enforce_prompt_token_budget(&mut small, 500));

    let huge_chunk = "Transformer self-attention computes scaled dot-product attention across tokens. 注意力机制支持并行计算。[[cite:chk_1|p.3]]\n"
        .repeat(120);
    let tail = "Write the final structured synthesis in English.";
    let mut msgs = vec![
        ChatMessage {
            role: ChatRole::System,
            content: "Preserve citations and KaTeX rules.".to_string(),
        },
        ChatMessage {
            role: ChatRole::User,
            content: format!("{huge_chunk}\n\n{tail}"),
        },
    ];
    let budget = compute_prompt_token_budget(1_000);
    assert_eq!(budget, 750);
    assert!(enforce_prompt_token_budget(&mut msgs, budget));
    assert!(
        estimate_messages_tokens(&msgs) <= budget,
        "expected trimmed prompt {} <= budget {}",
        estimate_messages_tokens(&msgs),
        budget
    );
    assert_eq!(msgs[0].content, "Preserve citations and KaTeX rules.");
    assert!(msgs[1].content.contains("context truncated to fit model context window"));
    assert!(msgs[1].content.ends_with(tail));
}

#[test]
fn single_material_outputs_never_bind_to_a_sibling_with_the_same_title() {
    let mut conn = open_memory().unwrap();
    let course = course_create(&conn, "Physics", None).unwrap();
    for file in ["a", "b"] {
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES (?1, ?2, 'pdf', 'Notes', ?1, ?1, 1, 'ready', 1, 1)",
            params![file, course.id],
        ).unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, ord, level, title, page_start, page_end)
             VALUES ('sec_' || ?1, ?1, 0, 1, 'Intro', 1, 1)",
            [file],
        ).unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at)
             VALUES ('kp_' || ?1, ?2, ?1, 'Force', 'F', 1, 1)",
            params![file, course.id],
        ).unwrap();
        conn.execute(
            "INSERT INTO mistake (id, course_id, kp_id, stem, error_type, status, created_at, updated_at)
             VALUES ('mis_' || ?1, ?2, 'kp_' || ?1, 'F?', 'knowledge_gap', 'open', 1, 1)",
            params![file, course.id],
        ).unwrap();
    }
    let scope = resolve_scope_context(&conn, "material", "b", None).unwrap();
    let questions = serde_json::from_value(serde_json::json!({"questions": [{
        "stem": "F?", "kind": "fill_blank", "answerKey": "ma",
        "kpId": "kp_a", "kpTitle": "Force", "sectionId": "sec_a"
    }]})).unwrap();
    persist_questions_from_skill(&mut conn, "task", "ks.practice.generate", &scope, &questions).unwrap();
    let (file, section, kp): (String, String, String) = conn.query_row(
        "SELECT q.material_id, q.section_id, qk.kp_id FROM question q JOIN question_kp qk ON q.id = qk.question_id",
        [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    ).unwrap();
    assert_eq!((file.as_str(), section.as_str(), kp.as_str()), ("b", "sec_b", "kp_b"));
    let cards = serde_json::from_value(serde_json::json!({"flashcards": [{
        "front": "F?", "back": "ma", "kpId": "kp_a", "kpTitle": "Force"
    }]})).unwrap();
    persist_flashcards_from_skill(&mut conn, "task", &scope, "en", &cards).unwrap();
    let kp: String = conn.query_row("SELECT kp_id FROM flashcard", [], |r| r.get(0)).unwrap();
    assert_eq!(kp, "kp_b");
    let classification = serde_json::json!({"classifications": [
        {"mistakeId": "mis_a", "errorType": "method_unknown"},
        {"mistakeId": "mis_b", "errorType": "method_unknown", "kpId": "kp_a", "kpTitle": "Force"}
    ]});
    assert_eq!(persist_mistake_classification(&mut conn, &scope, None, &classification).unwrap(), 1);
    let fixed: String = conn.query_row(
        "SELECT kp_id FROM mistake WHERE error_type = 'method_unknown'", [], |r| r.get(0),
    ).unwrap();
    assert_eq!(fixed, "kp_b");
}

#[test]
fn persist_mistake_classification_preserves_open_status_without_premature_closure() {
    let mut conn = open_memory().unwrap();
    let now = now_millis();
    let course = crate::materials::course_create(&conn, "Calculus", None).unwrap();
    conn.execute(
        "INSERT INTO mistake (id, course_id, stem, error_type, status, created_at, updated_at)
         VALUES ('mis_open_1', ?1, 'Compute d/dx sin(x^2)', 'knowledge_gap', 'open', ?2, ?2)",
        params![course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO mistake (id, course_id, stem, error_type, status, created_at, updated_at)
         VALUES ('mis_res_1', ?1, 'Compute d/dx e^x', 'knowledge_gap', 'resolved', ?2, ?2)",
        params![course.id, now],
    )
    .unwrap();

    let scope = ScopeContext {
        scope_kind: "course".to_string(),
        course_id: Some(course.id),
        material_id: None,
        plan_id: None,
        default_title: "Calculus".to_string(),
        materials: Vec::new(),
        sections: Vec::new(),
        order: Default::default(),
        section_ranks: Default::default(),
    };
    let payload = serde_json::json!({
        "classifications": [
            {
                "mistake_id": "mis_open_1",
                "error_type": "method_unknown",
                "error_reason": "Missed chain rule inner factor",
                "diagnosis": "Apply d/dx f(g(x)) = f'(g(x))g'(x)."
            },
            {
                "mistake_id": "mis_res_1",
                "error_type": "calculation_error",
                "error_reason": "Sign slip",
                "diagnosis": "Double-check derivative sign."
            }
        ]
    });

    let updated = persist_mistake_classification(&mut conn, &scope, None, &payload).unwrap();
    assert_eq!(updated, 2);

    let (status1, etype1, diag1): (String, String, Option<String>) = conn
        .query_row(
            "SELECT status, error_type, diagnosis FROM mistake WHERE id = 'mis_open_1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(status1, "open", "classification must not prematurely close an open mistake");
    assert_eq!(etype1, "method_unknown");
    assert!(diag1.unwrap().contains("f'(g(x))"));

    let status2: String = conn
        .query_row(
            "SELECT status FROM mistake WHERE id = 'mis_res_1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(status2, "resolved");
}

#[tokio::test]
async fn p0_1_vision_step_enforces_data_dir_confinement_size_cap_and_magic_headers() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path();
    let materials_dir = data_dir.join("materials");
    let mistakes_dir = data_dir.join("mistakes");
    std::fs::create_dir_all(&materials_dir).unwrap();
    std::fs::create_dir_all(&mistakes_dir).unwrap();

    // Write ks.db inside data_dir (outside materials/ and mistakes/), a fake .png text file, and a real PNG
    let ks_db_path = data_dir.join("ks.db");
    std::fs::write(&ks_db_path, b"SQLite format 3\0secret database payload").unwrap();

    let fake_png = materials_dir.join("disguised.png");
    std::fs::write(&fake_png, b"SQLite format 3\0not an image").unwrap();

    let real_png = mistakes_dir.join("valid.png");
    let mut png_bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    png_bytes.extend_from_slice(&[0u8; 32]);
    std::fs::write(&real_png, &png_bytes).unwrap();

    let mut total = 0u64;
    // 1. Reject reading ks.db inside data_dir
    let db_err = resolve_and_read_controlled_vision_image(
        data_dir,
        &ks_db_path.to_string_lossy(),
        &mut total,
    )
    .await
    .unwrap_err();
    assert_eq!(db_err.code, "invalid_input");

    // 2. Reject '..' traversal attempt
    let trav_err = resolve_and_read_controlled_vision_image(
        data_dir,
        "materials/../ks.db",
        &mut total,
    )
    .await
    .unwrap_err();
    assert_eq!(trav_err.code, "invalid_input");

    // 3. Reject disguised non-image file inside materials/
    let magic_err = resolve_and_read_controlled_vision_image(
        data_dir,
        &fake_png.to_string_lossy(),
        &mut total,
    )
    .await
    .unwrap_err();
    assert_eq!(magic_err.code, "invalid_input");

    // 4. Allow valid PNG inside mistakes/
    let (ok_bytes, mime) = resolve_and_read_controlled_vision_image(
        data_dir,
        "mistakes/valid.png",
        &mut total,
    )
    .await
    .unwrap();
    assert_eq!(mime, "image/png");
    assert_eq!(ok_bytes, png_bytes);
}

#[tokio::test]
async fn retrieve_query_honors_section_subtree_and_persistence_enforces_scope_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let mut conn = open_memory().unwrap();
    let now = now_millis();
    let c1 = course_create(&conn, "Course 1", None).unwrap();
    let c2 = course_create(&conn, "Course 2", None).unwrap();

    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES ('m_c1', ?1, 'pdf', 'C1.pdf', '/tmp/c1.pdf', 'h1', 4, 'ready', ?3, ?3),
                ('m_c2', ?2, 'pdf', 'C2.pdf', '/tmp/c2.pdf', 'h2', 4, 'ready', ?3, ?3)",
        params![&c1.id, &c2.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES ('sec_1', 'm_c1', NULL, 0, 1, 'Chapter 1', 1, 2),
                ('sec_2', 'm_c1', NULL, 1, 1, 'Chapter 2', 3, 4),
                ('sec_c2', 'm_c2', NULL, 0, 1, 'Other Course Sec', 1, 2)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, token_count)
         VALUES ('chk_s1_0', 'sec_1', 'm_c1', 0, 'Intro to Chapter 1 context neighbor.', 1, 1, 20),
                ('chk_s1_1', 'sec_1', 'm_c1', 1, 'Banach contraction mapping fixed point theorem in Chapter 1.', 1, 1, 20),
                ('chk_s2_0', 'sec_2', 'm_c1', 2, 'Banach contraction mapping out-of-section Chapter 2.', 3, 3, 20),
                ('chk_c2_0', 'sec_c2', 'm_c2', 0, 'Other course secret chunk.', 1, 1, 20)",
        [],
    )
    .unwrap();

    // Pre-seed 2 existing KPs in Course 1 and a mistake in Course 2
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, difficulty, importance, tags_json, created_at, updated_at)
         VALUES ('kp_old_1', ?1, 'm_c1', 'Old KP 1', 'S1', 2, 2, '[]', ?2, ?2),
                ('kp_old_2', ?1, 'm_c1', 'Old KP 2', 'S2', 2, 2, '[]', ?2, ?2)",
        params![&c1.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO mistake (id, course_id, stem, error_type, status, created_at, updated_at)
         VALUES ('mis_c2_secret', ?1, 'Secret stem', 'knowledge_gap', 'open', ?2, ?2)",
        params![&c2.id, now],
    )
    .unwrap();

    // 1. persist_knowledge_points returns exact persisted_kps.len() (1, NOT 3!) and rejects cross-course chunk chk_c2_0
    let scope_c1 = resolve_scope_context(&conn, "material", "m_c1", Some(&["sec_1".to_string()])).unwrap();
    let kp_count = persist_knowledge_points(
        &mut conn,
        "task_kp_1",
        &scope_c1,
        &KnowledgePointsEnvelope {
            knowledge_points: vec![KnowledgePointPayloadItem {
                title: "Banach Fixed Point".to_string(),
                summary: "Contraction mapping".to_string(),
                difficulty: 3,
                importance: 5,
                tags: vec!["analysis".to_string()],
                chunk_ids: vec!["chk_s1_1".to_string(), "chk_c2_0".to_string()],
                prerequisites: Vec::new(),
                section_id: None,
            }],
        },
    )
    .unwrap();
    assert_eq!(kp_count, 1, "must return persisted_kps.len(), not pre-existing course KP count");
    let leaked_link: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM knowledge_point_chunk WHERE chunk_id = 'chk_c2_0')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!leaked_link, "cross-course chunk must never be linked");

    // 2. persist_mistake_classification refuses to mutate Course 2 mistake when scoped to Course 1
    let updated_mis = persist_mistake_classification(
        &mut conn,
        &scope_c1,
        None,
        &serde_json::json!({
            "mistake_id": "mis_c2_secret",
            "error_type": "calculation_error",
            "diagnosis": "Unauthorized cross-course overwrite"
        }),
    )
    .unwrap();
    assert_eq!(updated_mis, 0);

    // 3. execute_retrieve_step with query + scope.sections=['sec_1'] + include_neighbors=true
    let http = crate::http_client();
    let state = Arc::new(AppState {
        db: std::sync::Mutex::new(conn),
        secrets: Arc::new(MemoryStore::new()),
        http: http.clone(),
        llm: Arc::new(LlmGateway::new(http)),
        streams: Arc::new(std::sync::Mutex::new(HashMap::new())),
        tasks: Arc::new(std::sync::Mutex::new(HashMap::new())),
        sidecar: Arc::new(SidecarManager::new(None)),
        data_dir: dir.path().to_path_buf(),
        resource_dir: None,
        app_version: "0.1.0".to_string(),
        import_locks: Arc::new(std::sync::Mutex::new(HashMap::new())),
    });
    let step = SkillStepDef {
        id: "ctx".to_string(),
        step_use: crate::skills::loader::StepKind::Retrieve,
        over: None,
        role: None,
        prompt: None,
        when: None,
        with: serde_yaml_ng::from_str(
            "top_k: 4\ninclude_neighbors: true\nquery: \"Banach contraction\"\n",
        )
        .unwrap(),
        output: None,
        steps: Vec::new(),
    };
    let env = minijinja::Environment::new();
    let out = execute_retrieve_step(
        &state,
        &scope_c1,
        &step,
        None,
        &env,
        &serde_json::json!({}),
    )
    .await
    .unwrap();
    let chunk_ids: Vec<&str> = out["chunks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert!(chunk_ids.contains(&"chk_s1_1"));
    assert!(
        chunk_ids.contains(&"chk_s1_0"),
        "expected neighbor chunk chk_s1_0 to be expanded: {chunk_ids:?}"
    );
    assert!(
        !chunk_ids.contains(&"chk_s2_0"),
        "out-of-section chunk chk_s2_0 must be excluded by scope.sections: {chunk_ids:?}"
    );
}

#[test]
fn sanitize_source_chunk_strips_pua_replacement_and_mojibake_lines() {
    let dirty = concat!(
        "正常中文教材段落：特征值满足 $Av = \\lambda v$。\n",
        "ÐÅÏ¢ÂÛÃû³Æ ÄÚÈÝ¸ÅÊö ÏµÍ³¸´Ï°Ö¸ÄÏ ¡¢£¤¥¦\n",
        "残留噪声\u{FFFD}\u{E001}\u{200B}与有效文本保留。"
    );
    let clean = sanitize_source_chunk_for_prompt(dirty);
    assert!(clean.contains("正常中文教材段落"));
    assert!(!clean.contains("ÐÅÏ¢ÂÛ"));
    assert!(!clean.contains('\u{FFFD}'));
    assert!(!clean.contains('\u{E001}'));
    assert!(clean.contains("残留噪声与有效文本保留。"));
}

#[test]
fn detect_garbled_llm_output_catches_corruption_without_false_positives() {
    let valid_doc = concat!(
        "# 线性代数核心复习\n\n",
        "设矩阵 $A$ 的特征值为 $\\lambda, \\alpha, \\beta, \\Sigma, \\Delta$。\n\n",
        "```python\n",
        "def eigen(a):\n    return a\n",
        "```\n\n",
        "| 概念 | 说明 |\n| --- | --- |\n| 正交矩阵 | $Q^T Q = I$ |\n"
    );
    assert_eq!(detect_garbled_llm_output(valid_doc, Some("zh-CN")), None);

    let mojibake = "正文开始：锟斤拷锟斤拷锟斤拷出现大段编码错误。";
    assert_eq!(
        detect_garbled_llm_output(mojibake, Some("zh-CN")),
        Some("mojibake_sequence")
    );

    let repeat_phrase = "核心结论：".to_string() + &"特征值分解重要结论".repeat(10);
    assert_eq!(
        detect_garbled_llm_output(&repeat_phrase, Some("zh-CN")),
        Some("runaway_repetition")
    );

    let foreign_collapse = "本节总结：\n\nهذا نص عربي عشوائي طويل جداً مع พยัญชนะไทยมั่วๆ และ кириллица текст";
    assert_eq!(
        detect_garbled_llm_output(foreign_collapse, Some("zh-CN")),
        Some("unexpected_script_gibberish")
    );
}

#[test]
fn sanitize_generated_markdown_collapses_repetition_and_closes_dangling_blocks() {
    let broken = concat!(
        "## 第一章 推导\n\n",
        "$$\n",
        "E = mc^2\n",
        "## 第二章 正常正文\n\n",
        "重复的复习总结句。\n",
        "重复的复习总结句。\n",
        "重复的复习总结句。\n",
        "重复的复习总结句。\n",
        "重复的复习总结句。\n",
        "重复的复习总结句。\n",
        "重复的复习总结句。\n",
        "```mermaid\n",
        "flowchart TD\n  A --> B"
    );
    let fixed = sanitize_generated_markdown(broken);
    assert!(fixed.contains("E = mc^2\n$$\n## 第二章 正常正文"));
    assert!(fixed.matches("重复的复习总结句。").count() < 6);
    assert!(fixed.ends_with("```"));
}

#[tokio::test]
async fn complete_text_with_garble_guard_retries_once_and_accumulates_usage() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FlakyGarbleProvider {
        calls: AtomicUsize,
        temps: std::sync::Mutex<Vec<Option<f32>>>,
    }

    #[async_trait::async_trait]
    impl ChatProvider for FlakyGarbleProvider {
        fn id(&self) -> &str {
            "flaky"
        }
        fn kind(&self) -> crate::providers::ProviderKind {
            crate::providers::ProviderKind::Deepseek
        }
        fn capabilities(&self, _model: &str) -> ModelCaps {
            ModelCaps {
                vision: false,
                json: true,
                tools: false,
                reasoning: false,
                context_window: Some(64_000),
            }
        }
        async fn list_models(&self) -> AppResult<Vec<crate::llm::ModelInfo>> {
            Ok(Vec::new())
        }
        async fn chat_stream(
            &self,
            _req: crate::llm::ChatStreamRequest,
            _cancel: CancellationToken,
            _tx: tokio::sync::mpsc::UnboundedSender<crate::llm::ChatEvent>,
        ) -> AppResult<Option<Usage>> {
            Ok(None)
        }
        async fn complete_text(
            &self,
            req: TextCompletionRequest,
            _cancel: CancellationToken,
        ) -> AppResult<crate::llm::CompletionResponse> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            self.temps.lock().unwrap().push(req.temperature);
            if n == 0 {
                Ok(crate::llm::CompletionResponse {
                    content: "复习重点：".to_string() + &"崩溃乱码重复循环".repeat(12),
                    usage: Some(Usage {
                        prompt_tokens: 100,
                        completion_tokens: 80,
                    }),
                })
            } else {
                Ok(crate::llm::CompletionResponse {
                    content: "## 干净的复习笔记\n\n公式：$a^2 + b^2 = c^2$。".to_string(),
                    usage: Some(Usage {
                        prompt_tokens: 120,
                        completion_tokens: 40,
                    }),
                })
            }
        }
        async fn complete_multimodal(
            &self,
            _req: MultimodalCompletionRequest,
            _cancel: CancellationToken,
        ) -> AppResult<crate::llm::CompletionResponse> {
            unreachable!()
        }
    }

    let provider = FlakyGarbleProvider {
        calls: AtomicUsize::new(0),
        temps: std::sync::Mutex::new(Vec::new()),
    };
    let cancel = CancellationToken::new();
    let (text, usage) = complete_text_with_garble_guard(
        &provider,
        "deepseek-chat",
        vec![ChatMessage::system("sys"), ChatMessage::user("user")],
        Some("zh-CN"),
        "draft",
        true,
        &cancel,
    )
    .await
    .unwrap();

    assert_eq!(provider.calls.load(Ordering::SeqCst), 2);
    assert_eq!(*provider.temps.lock().unwrap(), vec![Some(0.3), Some(0.1)]);
    assert!(text.contains("## 干净的复习笔记"));
    assert_eq!(usage.prompt_tokens, 220);
    assert_eq!(usage.completion_tokens, 120);
}
