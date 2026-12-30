use super::*;
use crate::llm::{ImageUrlDetail, MultimodalMessage, ToolCall, ToolChatMessage, ToolDef, Usage};
use crate::secrets::MemoryStore;

fn provider() -> ChatGptProvider {
    ChatGptProvider::new(
        "account".into(),
        Arc::new(MemoryStore::new()),
        HashMap::new(),
        Arc::new(Semaphore::new(1)),
        None,
        ChatGptProvider::http_client(),
    )
}

// No external HTTP. Feed actual reqwest responses through the SSE reader.
fn stream(events: &[Value]) -> Response {
    let data = events
        .iter()
        .map(|v| format!("data: {v}\r\n\r\n"))
        .collect::<String>();
    tauri::http::Response::builder()
        .status(200)
        .header("x-request-id", "req_test")
        .body(data)
        .unwrap()
        .into()
}

#[test]
fn catalog_preserves_account_order_and_public_model_names() {
    let p = provider();
    let request = p.request(None, "fixture").unwrap();
    assert_eq!(request.method(), reqwest::Method::GET);
    assert_eq!(request.url().as_str(), "https://api.openai.com/v1/models");
    let models = p
        .catalog(json!({"models":[
            {"slug":"private","visibility":"hide"},
            {"slug":"z","visibility":"list","display_name":"Model Z",
             "input_modalities":["text","image"],"context_window":12345},
            {"slug":"a","visibility":"list","display_name":"Model A"},
            {"slug":"unknown"},
            {"slug":"z","visibility":"list"}
        ]}))
        .unwrap();
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].id, "z");
    assert_eq!(models[0].display_name.as_deref(), Some("Model Z"));
    assert!(models[0].caps.vision);
    assert_eq!(models[0].caps.context_window, Some(12345));
    assert_eq!(models[1].id, "a");
}

#[test]
fn inference_uses_only_the_public_endpoint_and_supported_preview_fields() {
    let body = text_body(
        "model",
        vec![ChatMessage::system("Explain"), ChatMessage::user("Why?")],
        true,
    )
    .unwrap();
    let request = provider().request(Some(&body), "fixture-secret").unwrap();
    assert_eq!(request.method(), reqwest::Method::POST);
    assert_eq!(
        request.url().as_str(),
        "https://api.openai.com/v1/responses"
    );
    assert_eq!(
        request.headers()[header::AUTHORIZATION],
        "Bearer fixture-secret"
    );
    assert!(request.headers()[header::AUTHORIZATION].is_sensitive());
    assert!(!format!("{request:?}").contains("fixture-secret"));
    assert_eq!(body["store"], false);
    assert_eq!(body["stream"], true);
    assert_eq!(body["model"], "model");
    assert_eq!(body["input"][1]["role"], "developer");
    assert_eq!(body["text"]["format"]["type"], "json_object");
    for field in [
        "messages",
        "previous_response_id",
        "temperature",
        "max_output_tokens",
        "max_tokens",
    ] {
        assert!(body.get(field).is_none());
    }
    let mm = multimodal_body(MultimodalCompletionRequest {
        model: "v".into(),
        temperature: Some(1.0),
        max_tokens: Some(32),
        messages: vec![MultimodalMessage {
            role: ChatRole::User,
            content: MultimodalContent::Parts(vec![
                VisionContentPart::Text {
                    text: "Read this".into(),
                },
                VisionContentPart::ImageUrl {
                    image_url: ImageUrlDetail {
                        url: "data:image/png;base64,QUJD".into(),
                    },
                },
            ]),
        }],
    })
    .unwrap();
    assert_eq!(mm["input"][0]["content"][0]["type"], "input_text");
    assert_eq!(mm["input"][0]["content"][1]["type"], "input_image");
    assert_eq!(
        mm["input"][0]["content"][1]["image_url"],
        "data:image/png;base64,QUJD"
    );
    assert!(mm.get("temperature").is_none() && mm.get("max_output_tokens").is_none());
}

#[test]
fn tool_rounds_include_namespace_and_link_results_by_call_id() {
    let body = tools_body(ToolCompletionRequest {
        model: "model".into(),
        messages: vec![
            ToolChatMessage::system("Guide me"),
            ToolChatMessage::user("Get notes"),
            ToolChatMessage::assistant_tool_calls(
                "",
                vec![ToolCall {
                    id: "call_1".into(),
                    name: "read".into(),
                    arguments_json: "{}".into(),
                }],
            ),
            ToolChatMessage::tool_result("call_1", "read", "found", false),
        ],
        tools: vec![ToolDef {
            name: "read".into(),
            description: "Read notes".into(),
            parameters_schema: json!({"type":"object"}),
        }],
        tool_choice: ToolChoice::Specific("read".into()),
        temperature: Some(0.1),
        max_tokens: Some(64),
    })
    .unwrap();
    assert_eq!(body["tools"][0]["type"], "namespace");
    assert_eq!(body["tools"][0]["tools"][0]["type"], "function");
    assert_eq!(body["tools"][0]["tools"][0]["name"], "read");
    assert_eq!(body["tool_choice"], "required");
    assert_eq!(body["input"][2]["namespace"], NAMESPACE);
    assert_eq!(body["input"][2]["type"], "function_call");
    assert_eq!(body["input"][3]["type"], "function_call_output");
    assert_eq!(body["input"][3]["call_id"], "call_1");
}

#[tokio::test]
async fn text_preserves_missing_usage_without_fabricating_counts() {
    for (usage, expected) in [
        (Value::Null, None),
        (json!({"input_tokens": 8}), None),
        (json!({"input_tokens": 0, "output_tokens": 0}), Some((0, 0))),
        (json!({"input_tokens": 8, "output_tokens": 1}), Some((8, 1))),
    ] {
        let response = stream(&[json!({"type":"response.completed",
            "response":{"status":"completed","usage":usage,
                "output":[{"type":"message","content":[{"type":"output_text","text":"ok"}]}]}})]);
        let text = as_text(events::read(response, Sink::Quiet).await.unwrap()).unwrap();
        assert_eq!(text.content, "ok");
        assert_eq!(
            text.usage.map(|u| (u.prompt_tokens, u.completion_tokens)),
            expected
        );
    }
}

#[tokio::test]
async fn completed_text_stream_is_not_repeated_and_reports_usage() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let response = stream(&[
        json!({"type":"response.output_text.delta","delta":"你好"}),
        json!({"type":"response.completed","response":{"status":"completed",
            "usage":{"input_tokens":42,"output_tokens":5},
            "output":[{"type":"message","content":[{"type":"output_text","text":"你好"}]}]}}),
    ]);
    let result = events::read(response, Sink::Chat(&tx)).await.unwrap();
    assert_eq!(as_text(result).unwrap().content, "你好");
    assert_eq!(
        rx.try_recv().unwrap(),
        ChatEvent::Delta {
            content: "你好".into()
        }
    );
    assert_eq!(
        rx.try_recv().unwrap(),
        ChatEvent::Done {
            usage: Some(Usage {
                prompt_tokens: 42,
                completion_tokens: 5
            })
        }
    );
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn calls_are_assembled_once_before_dispatch() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let (tx, mut rx) = mpsc::unbounded_channel();
    let item = json!({
        "type": "function_call",
        "id": "fc_1",
        "call_id": "call_99",
        "name": "write_note",
        "namespace": NAMESPACE,
        "arguments": "{\"body\":\"once\"}"
    });
    // Stream call_99 at output_index=2 (after reasoning/message indices 0..1),
    // while response.completed lists call_99 at response.output[0].
    let response = stream(&[
        json!({"type":"response.reasoning_summary_text.delta","output_index":0,"delta":"Thinking..."}),
        json!({"type":"response.output_item.added","output_index":2,"item":{
            "type":"function_call","call_id":"call_99","name":"write_note","arguments":""}}),
        json!({"type":"response.function_call_arguments.delta","output_index":2,"delta":"{\"body\":"}),
        json!({"type":"response.function_call_arguments.delta","output_index":2,"delta":"\"once\"}"}),
        json!({"type":"response.function_call_arguments.done","output_index":2,"arguments":"{\"body\":\"once\"}"}),
        json!({"type":"response.output_item.done","output_index":2,"item":item}),
        json!({"type":"response.completed","response":{"status":"completed","output":[item]}}),
    ]);
    let result = events::read(response, Sink::Tools(&tx))
        .await
        .unwrap()
        .response;
    assert_eq!(result.tool_calls.len(), 1);
    assert_eq!(result.tool_calls[0].id, "call_99");
    assert_eq!(result.tool_calls[0].name, "write_note");
    assert_eq!(result.tool_calls[0].arguments_json, "{\"body\":\"once\"}");

    // Mock write executor counter: must write exactly once from result and once from Sink::Tools.
    let result_writes = AtomicUsize::new(0);
    for call in &result.tool_calls {
        if call.name == "write_note" {
            result_writes.fetch_add(1, Ordering::SeqCst);
        }
    }
    assert_eq!(result_writes.load(Ordering::SeqCst), 1);

    assert!(matches!(
        rx.try_recv(),
        Ok(ToolStreamEvent::ReasoningDelta(ref s)) if s == "Thinking..."
    ));
    let sink_writes = AtomicUsize::new(0);
    let mut saw_done = false;
    while let Ok(ev) = rx.try_recv() {
        match ev {
            ToolStreamEvent::ToolCallDelta {
                index,
                id,
                name,
                arguments_delta,
            } => {
                assert_eq!(index, 0);
                assert_eq!(id.as_deref(), Some("call_99"));
                assert_eq!(name.as_deref(), Some("write_note"));
                assert_eq!(arguments_delta, "{\"body\":\"once\"}");
                sink_writes.fetch_add(1, Ordering::SeqCst);
            }
            ToolStreamEvent::Done(reason) => {
                assert_eq!(reason.as_deref(), Some("tool_calls"));
                saw_done = true;
            }
            other => panic!("unexpected ToolStreamEvent: {other:?}"),
        }
    }
    assert!(saw_done);
    assert_eq!(sink_writes.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn reordered_tool_calls_preserve_final_output_order_without_argument_crosstalk() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let call_a = json!({
        "type": "function_call",
        "call_id": "call_a",
        "name": "first_streamed",
        "namespace": NAMESPACE,
        "arguments": "{\"step\":1}"
    });
    let call_b = json!({
        "type": "function_call",
        "call_id": "call_b",
        "name": "second_streamed",
        "namespace": NAMESPACE,
        "arguments": "{\"step\":2}"
    });
    let response = stream(&[
        json!({"type":"response.output_item.added","output_index":3,"item":{
            "type":"function_call","call_id":"call_a","name":"first_streamed","arguments":""}}),
        json!({"type":"response.function_call_arguments.delta","output_index":3,"delta":"{\"step\":1}"}),
        json!({"type":"response.output_item.added","output_index":1,"item":{
            "type":"function_call","call_id":"call_b","name":"second_streamed","arguments":""}}),
        json!({"type":"response.function_call_arguments.delta","output_index":1,"delta":"{\"step\":2}"}),
        json!({"type":"response.output_item.done","output_index":3,"item":call_a}),
        json!({"type":"response.output_item.done","output_index":1,"item":call_b}),
        json!({"type":"response.completed","response":{"status":"completed","output":[call_b, call_a]}}),
    ]);
    let result = events::read(response, Sink::Tools(&tx))
        .await
        .unwrap()
        .response;
    assert_eq!(result.tool_calls.len(), 2);
    assert_eq!(result.tool_calls[0].id, "call_b");
    assert_eq!(result.tool_calls[0].name, "second_streamed");
    assert_eq!(result.tool_calls[0].arguments_json, "{\"step\":2}");
    assert_eq!(result.tool_calls[1].id, "call_a");
    assert_eq!(result.tool_calls[1].name, "first_streamed");
    assert_eq!(result.tool_calls[1].arguments_json, "{\"step\":1}");

    assert_eq!(
        rx.try_recv().unwrap(),
        ToolStreamEvent::ToolCallDelta {
            index: 0,
            id: Some("call_b".into()),
            name: Some("second_streamed".into()),
            arguments_delta: "{\"step\":2}".into(),
        }
    );
    assert_eq!(
        rx.try_recv().unwrap(),
        ToolStreamEvent::ToolCallDelta {
            index: 1,
            id: Some("call_a".into()),
            name: Some("first_streamed".into()),
            arguments_delta: "{\"step\":1}".into(),
        }
    );
    assert!(matches!(rx.try_recv(), Ok(ToolStreamEvent::Done(_))));
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn distinct_call_ids_with_identical_arguments_are_both_preserved() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let (tx, mut rx) = mpsc::unbounded_channel();
    let call_1 = json!({
        "type": "function_call",
        "call_id": "call_1",
        "name": "read",
        "namespace": NAMESPACE,
        "arguments": "{\"q\":\"same\"}"
    });
    let call_2 = json!({
        "type": "function_call",
        "call_id": "call_2",
        "name": "read",
        "namespace": NAMESPACE,
        "arguments": "{\"q\":\"same\"}"
    });
    let response = stream(&[
        json!({"type":"response.output_item.added","output_index":1,"item":{
            "type":"function_call","call_id":"call_1","name":"read","arguments":""}}),
        json!({"type":"response.function_call_arguments.delta","output_index":1,"delta":"{\"q\":\"same\"}"}),
        json!({"type":"response.output_item.added","output_index":2,"item":{
            "type":"function_call","call_id":"call_2","name":"read","arguments":""}}),
        json!({"type":"response.function_call_arguments.delta","output_index":2,"delta":"{\"q\":\"same\"}"}),
        json!({"type":"response.completed","response":{"status":"completed","output":[call_1, call_2]}}),
    ]);
    let result = events::read(response, Sink::Tools(&tx))
        .await
        .unwrap()
        .response;
    assert_eq!(result.tool_calls.len(), 2);
    assert_eq!(result.tool_calls[0].id, "call_1");
    assert_eq!(result.tool_calls[0].arguments_json, "{\"q\":\"same\"}");
    assert_eq!(result.tool_calls[1].id, "call_2");
    assert_eq!(result.tool_calls[1].arguments_json, "{\"q\":\"same\"}");

    let dispatched = AtomicUsize::new(0);
    while let Ok(ev) = rx.try_recv() {
        if matches!(ev, ToolStreamEvent::ToolCallDelta { .. }) {
            dispatched.fetch_add(1, Ordering::SeqCst);
        }
    }
    assert_eq!(dispatched.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn empty_function_call_arguments_normalize_to_empty_json_object() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let call_empty = json!({
        "type": "function_call",
        "call_id": "call_zero",
        "name": "ping",
        "namespace": NAMESPACE,
        "arguments": ""
    });
    let call_ws = json!({
        "type": "function_call",
        "call_id": "call_ws",
        "name": "status",
        "namespace": NAMESPACE,
        "arguments": "   "
    });
    let response = stream(&[
        json!({"type":"response.output_item.added","output_index":0,"item":call_empty}),
        json!({"type":"response.function_call_arguments.done","output_index":0,"arguments":""}),
        json!({"type":"response.output_item.done","output_index":0,"item":call_empty}),
        json!({"type":"response.output_item.added","output_index":1,"item":call_ws}),
        json!({"type":"response.completed","response":{"status":"completed","output":[call_empty, call_ws]}}),
    ]);
    let result = events::read(response, Sink::Tools(&tx))
        .await
        .unwrap()
        .response;
    assert_eq!(result.tool_calls.len(), 2);
    assert_eq!(result.tool_calls[0].arguments_json, "{}");
    assert_eq!(result.tool_calls[1].arguments_json, "{}");
    assert_eq!(
        rx.try_recv().unwrap(),
        ToolStreamEvent::ToolCallDelta {
            index: 0,
            id: Some("call_zero".into()),
            name: Some("ping".into()),
            arguments_delta: "{}".into(),
        }
    );
    assert_eq!(
        rx.try_recv().unwrap(),
        ToolStreamEvent::ToolCallDelta {
            index: 1,
            id: Some("call_ws".into()),
            name: Some("status".into()),
            arguments_delta: "{}".into(),
        }
    );
}

#[tokio::test]
async fn completed_stream_item_needs_no_terminal_output_or_repeated_arguments() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let item = json!({"type":"function_call","call_id":"call_1","name":"read"});
    let result = events::read(
        stream(&[
            json!({"type":"response.output_item.added","output_index":3,"item":item}),
            json!({"type":"response.function_call_arguments.delta","output_index":3,"delta":"{\"q\":1}"}),
            json!({"type":"response.output_item.done","output_index":3,"item":item}),
            json!({"type":"response.completed","response":{"status":"completed"}}),
        ]),
        Sink::Tools(&tx),
    )
    .await
    .unwrap()
    .response;
    assert_eq!(result.tool_calls.len(), 1);
    assert_eq!(result.tool_calls[0].arguments_json, "{\"q\":1}");
    assert!(matches!(
        rx.try_recv(),
        Ok(ToolStreamEvent::ToolCallDelta { id: Some(id), .. }) if id == "call_1"
    ));
    assert!(matches!(rx.try_recv(), Ok(ToolStreamEvent::Done(_))));
}

#[tokio::test]
async fn incomplete_or_misrouted_tool_calls_dispatch_zero_tools() {
    let added = json!({"type":"response.output_item.added","output_index":0,"item":{
        "type":"function_call","id":"fc_1","call_id":"call_1","name":"write","arguments":""}});
    let finished = json!({"type":"response.completed","response":{"status":"completed","output":[
        {"type":"function_call","id":"fc_1","call_id":"call_1","name":"write","arguments":"{}"}
    ]}});
    for (label, input) in [
        (
            "missing output index",
            vec![
                added.clone(),
                json!({"type":"response.function_call_arguments.delta","delta":"{}"}),
                finished.clone(),
            ],
        ),
        (
            "conflicting item id",
            vec![
                added.clone(),
                json!({"type":"response.function_call_arguments.done","item_id":"fc_2","output_index":0,"arguments":"{}"}),
                finished.clone(),
            ],
        ),
        (
            "conflicting call id",
            vec![
                added.clone(),
                json!({"type":"response.function_call_arguments.delta","call_id":"call_2","output_index":0,"delta":"{}"}),
                finished.clone(),
            ],
        ),
        (
            "one item assigned to two calls",
            vec![
                added.clone(),
                json!({"type":"response.output_item.done","output_index":1,"item":{
                "type":"function_call","id":"fc_1","call_id":"call_2","name":"write","arguments":"{}"}}),
                finished.clone(),
            ],
        ),
        (
            "unfinished call alongside a valid one",
            vec![
                added.clone(),
                json!({"type":"response.output_item.added","output_index":1,"item":{
                "type":"function_call","call_id":"call_2","name":"write","arguments":""}}),
                finished,
            ],
        ),
        (
            "explicitly incomplete terminal item",
            vec![
                added.clone(),
                json!({"type":"response.completed","response":{"status":"completed","output":[{
                "type":"function_call","status":"incomplete","call_id":"call_1","name":"write","arguments":"{}"}]}}),
            ],
        ),
        (
            "empty terminal arguments contradict deltas",
            vec![
                added,
                json!({"type":"response.function_call_arguments.delta","output_index":0,"delta":"{\"k\":1}"}),
                json!({"type":"response.completed","response":{"status":"completed","output":[{
                "type":"function_call","call_id":"call_1","name":"write","arguments":""}]}}),
            ],
        ),
    ] {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let err = events::read(stream(&input), Sink::Tools(&tx))
            .await
            .expect_err(label);
        assert_eq!(err.code, "json_invalid", "{label}");
        assert!(rx.try_recv().is_err(), "unexpected dispatch for {label}");
    }
}

#[tokio::test]
async fn contradictory_duplicate_tool_call_records_fail_and_dispatch_zero_tools() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let conflicting_cases: Vec<(&str, Vec<Value>)> = vec![
        (
            "same call_id with conflicting function name",
            vec![
                json!({"type":"response.output_item.added","output_index":0,"item":{
                    "type":"function_call","call_id":"call_dup","name":"read","arguments":""}}),
                json!({"type":"response.completed","response":{"status":"completed","output":[{
                    "type":"function_call","call_id":"call_dup","name":"write","namespace":NAMESPACE,"arguments":"{}"}]}}),
            ],
        ),
        (
            "same streaming output_index rebound to different call_id",
            vec![
                json!({"type":"response.output_item.added","output_index":0,"item":{
                    "type":"function_call","call_id":"call_1","name":"read","arguments":""}}),
                json!({"type":"response.output_item.done","output_index":0,"item":{
                    "type":"function_call","call_id":"call_2","name":"read","arguments":"{}"}}),
                json!({"type":"response.completed","response":{"status":"completed","output":[{
                    "type":"function_call","call_id":"call_1","name":"read","arguments":"{}"}]}}),
            ],
        ),
        (
            "completed full arguments contradicting streamed non-empty deltas",
            vec![
                json!({"type":"response.output_item.added","output_index":0,"item":{
                    "type":"function_call","call_id":"call_mismatch","name":"write","arguments":""}}),
                json!({"type":"response.function_call_arguments.delta","output_index":0,"delta":"{\"a\":1}"}),
                json!({"type":"response.completed","response":{"status":"completed","output":[{
                    "type":"function_call","call_id":"call_mismatch","name":"write","namespace":NAMESPACE,"arguments":"{\"a\":2}"}]}}),
            ],
        ),
        (
            "two items in response.completed with same call_id and conflicting arguments",
            vec![
                json!({"type":"response.completed","response":{"status":"completed","output":[
                    {"type":"function_call","call_id":"call_c","name":"write","namespace":NAMESPACE,"arguments":"{\"a\":1}"},
                    {"type":"function_call","call_id":"call_c","name":"write","namespace":NAMESPACE,"arguments":"{\"a\":2}"}
                ]}}),
            ],
        ),
    ];

    let writes = AtomicUsize::new(0);
    for (label, case_events) in conflicting_cases {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let res = events::read(stream(&case_events), Sink::Tools(&tx)).await;
        let err = res.expect_err(&format!("expected error for case: {label}"));
        assert_eq!(
            err.code, "json_invalid",
            "unexpected error code for {label}: {err:?}"
        );
        while let Ok(ev) = rx.try_recv() {
            if matches!(ev, ToolStreamEvent::ToolCallDelta { .. }) {
                writes.fetch_add(1, Ordering::SeqCst);
            }
        }
    }
    assert_eq!(writes.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn cancelled_or_interrupted_tool_streams_dispatch_zero_tools() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let writes = AtomicUsize::new(0);

    // 1. response.cancelled after partial tool deltas
    let (tx_cancel, mut rx_cancel) = mpsc::unbounded_channel();
    let cancelled = events::read(
        stream(&[
            json!({"type":"response.output_item.added","output_index":0,"item":{
                "type":"function_call","call_id":"call_cancel","name":"write_note","arguments":""}}),
            json!({"type":"response.function_call_arguments.delta","output_index":0,"delta":"{\"x\":1"}),
            json!({"type":"response.cancelled"}),
        ]),
        Sink::Tools(&tx_cancel),
    )
    .await
    .unwrap_err();
    assert_eq!(cancelled.code, "cancelled");
    while let Ok(ev) = rx_cancel.try_recv() {
        if matches!(ev, ToolStreamEvent::ToolCallDelta { .. }) {
            writes.fetch_add(1, Ordering::SeqCst);
        }
    }

    // 2. [DONE] before response.completed
    let (tx_done, mut rx_done) = mpsc::unbounded_channel();
    let raw_done: Response = tauri::http::Response::builder()
        .status(200)
        .body(concat!(
            "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"call_id\":\"call_int\",\"name\":\"write_note\",\"arguments\":\"\"}}\r\n\r\n",
            "data: {\"type\":\"response.function_call_arguments.delta\",\"output_index\":0,\"delta\":\"{}\"}\r\n\r\n",
            "data: [DONE]\r\n\r\n",
        ))
        .unwrap()
        .into();
    let err_done = events::read(raw_done, Sink::Tools(&tx_done))
        .await
        .unwrap_err();
    assert_eq!(err_done.code, "network");
    while let Ok(ev) = rx_done.try_recv() {
        if matches!(ev, ToolStreamEvent::ToolCallDelta { .. }) {
            writes.fetch_add(1, Ordering::SeqCst);
        }
    }

    // 3. EOF before response.completed
    let (tx_eof, mut rx_eof) = mpsc::unbounded_channel();
    let err_eof = events::read(
        stream(&[
            json!({"type":"response.output_item.added","output_index":0,"item":{
                "type":"function_call","call_id":"call_eof","name":"write_note","arguments":""}}),
            json!({"type":"response.function_call_arguments.delta","output_index":0,"delta":"{}"}),
        ]),
        Sink::Tools(&tx_eof),
    )
    .await
    .unwrap_err();
    assert_eq!(err_eof.code, "network");
    while let Ok(ev) = rx_eof.try_recv() {
        if matches!(ev, ToolStreamEvent::ToolCallDelta { .. }) {
            writes.fetch_add(1, Ordering::SeqCst);
        }
    }

    assert_eq!(writes.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn partial_failed_or_incomplete_streams_are_never_successful() {
    let delta = json!({"type":"response.output_text.delta","delta":"partial"});
    let failure = json!({"type":"response.failed","response":{"error":{
        "code":"subscription_sharing_usage_limit_exceeded","message":"secret must not be logged"}}});
    let (tx, mut rx) = mpsc::unbounded_channel();
    let err = events::read(stream(&[delta.clone(), failure]), Sink::Chat(&tx))
        .await
        .unwrap_err();
    assert_eq!(err.code, "chatgpt_limit");
    assert!(err.message.contains("req_test"));
    assert!(!err.message.contains("secret"));
    assert!(matches!(rx.try_recv(), Ok(ChatEvent::Delta { .. })));
    assert!(rx.try_recv().is_err());
    for event in [
        delta,
        json!({"type":"response.incomplete"}),
        json!({"type":"error","code":"other"}),
    ] {
        assert!(events::read(stream(&[event]), Sink::Quiet).await.is_err());
    }
}

#[test]
fn errors_are_actionable_without_logging_admission_bodies() {
    for (status, code, kind) in [
        (
            401,
            "subscription_sharing_invalid_user",
            "chatgpt_reconnect",
        ),
        (
            403,
            "subscription_sharing_user_not_eligible",
            "chatgpt_permission",
        ),
        (
            429,
            "subscription_sharing_usage_limit_exceeded",
            "chatgpt_limit",
        ),
        (503, "subscription_sharing_usage_unavailable", "http"),
        (
            400,
            "subscription_sharing_unsupported_capability",
            "chatgpt_model",
        ),
    ] {
        let err = api_error(
            StatusCode::from_u16(status).unwrap(),
            &json!({"error":{"code":code,"param":"tools[0]","message":"sensitive"}}),
            None,
        );
        assert_eq!(err.code, kind);
        assert!(err.message.contains("tools[0]"));
        assert!(!err.message.contains("sensitive"));
    }
    let err = api_error(StatusCode::FORBIDDEN, &json!({"detail":"sensitive"}), None);
    assert_eq!(err.code, "chatgpt_permission");
    assert!(!err.message.contains("sensitive"));
}

#[tokio::test]
async fn rechecks_budget_on_the_only_401_retry_and_never_for_discovery() {
    use std::future::ready;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let checks = Arc::new(AtomicUsize::new(0));
    let requests = AtomicUsize::new(0);
    let mut provider = provider();
    let count = Arc::clone(&checks);
    provider.budget_check = Some(Arc::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }));
    let error = provider
        .exchange(
            Some(&body("m", vec![])),
            |old| {
                let value = match old {
                    None => "first",
                    Some(rejected) => {
                        assert_eq!(rejected, "first");
                        "second"
                    }
                };
                ready(Ok(value.to_owned()))
            },
            |request| {
                let expected = match requests.fetch_add(1, Ordering::SeqCst) {
                    0 => "Bearer first",
                    1 => "Bearer second",
                    _ => panic!("unexpected replay"),
                };
                assert_eq!(request.headers()[header::AUTHORIZATION], expected);
                ready(Ok(tauri::http::Response::builder()
                    .status(401)
                    .body("{}")
                    .unwrap()
                    .into()))
            },
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "chatgpt_reconnect");
    assert_eq!(requests.load(Ordering::SeqCst), 2);
    assert_eq!(checks.load(Ordering::SeqCst), 2);
    provider.budget_check = Some(Arc::new(|| Err(AppError::new("budget_exceeded", "stop"))));
    let response = provider
        .exchange(
            None,
            |_| ready(Ok("first".into())),
            |_| ready(Ok(stream(&[]))),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let blocked = provider
        .exchange(
            Some(&body("m", vec![])),
            |_| ready(Ok("first".into())),
            |_| ready(Ok(stream(&[]))),
        )
        .await
        .unwrap_err();
    assert_eq!(blocked.code, "budget_exceeded");
}

#[tokio::test]
async fn cancelling_queued_generation_never_reads_credentials_or_starts_http() {
    let provider = provider();
    let _guard = provider.limiter.acquire().await.unwrap();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let err = provider
        .infer(body("m", vec![]), cancel, Sink::Quiet)
        .await
        .unwrap_err();
    assert_eq!(err.code, "cancelled");
}

#[tokio::test]
async fn setup_failure_is_not_an_interrupted_response_and_does_not_replay() {
    use std::future::ready;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let posts = AtomicUsize::new(0);
    let provider = provider().for_review();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let result = provider.exchange(
        Some(&body("m", vec![])),
        |_| ready(Ok("synthetic".into())),
        |_| {
            posts.fetch_add(1, Ordering::SeqCst);
            client.get("http://127.0.0.1:0").send()
        },
    ).await.unwrap_err();
    assert_eq!(result.code, "chatgpt_unreachable");
    assert_eq!(posts.load(Ordering::SeqCst), 1);
    assert!(!result.message.contains("127.0.0.1"));
}

#[tokio::test]
async fn review_401_never_replays_a_generation() {
    use std::future::ready;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let posts = AtomicUsize::new(0);
    let p = provider().for_review();
    let error = p.exchange(
        Some(&body("m", vec![])),
        |old| {
            assert!(old.is_none());
            ready(Ok("synthetic".into()))
        },
        |_| {
            posts.fetch_add(1, Ordering::SeqCst);
            ready(Ok(tauri::http::Response::builder().status(401).body("{}").unwrap().into()))
        },
    ).await.unwrap_err();
    assert_eq!(error.code, "chatgpt_reconnect");
    assert_eq!(posts.load(Ordering::SeqCst), 1);
}
