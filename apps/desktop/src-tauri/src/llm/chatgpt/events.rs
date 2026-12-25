use std::collections::{BTreeMap, HashMap};

use super::{NAMESPACE, api_error, request_id};
use crate::error::{AppError, AppResult};
use crate::llm::sse::{MAX_SSE_BUFFER_BYTES, SseEvent, SseParser};
use crate::llm::{ChatEvent, ToolCall, ToolCompletionResponse, ToolStreamEvent, Usage};
use reqwest::{Response, StatusCode};
use serde_json::Value;
use tokio::sync::mpsc;

pub(super) enum Sink<'a> {
    Quiet,
    Chat(&'a mpsc::UnboundedSender<ChatEvent>),
    Tools(&'a mpsc::UnboundedSender<ToolStreamEvent>),
}

impl Sink<'_> {
    fn delta(&self, content: &str, reasoning: bool) {
        if content.is_empty() {
            return;
        }
        let content = content.to_owned();
        match self {
            Self::Quiet => {}
            Self::Chat(tx) => {
                let _ = tx.send(if reasoning {
                    ChatEvent::Reasoning { content }
                } else {
                    ChatEvent::Delta { content }
                });
            }
            Self::Tools(tx) => {
                let _ = tx.send(if reasoning {
                    ToolStreamEvent::ReasoningDelta(content)
                } else {
                    ToolStreamEvent::TextDelta(content)
                });
            }
        }
    }

    fn done(&self, result: &ToolCompletionResponse, usage: Option<Usage>) {
        match self {
            Self::Quiet => {}
            Self::Chat(tx) => {
                let _ = tx.send(ChatEvent::Done { usage });
            }
            Self::Tools(tx) => {
                // Publish only fully assembled calls after completion. Mid-stream
                // failures (including plan limits) cannot trigger a partial action.
                for (index, call) in result.tool_calls.iter().enumerate() {
                    let _ = tx.send(ToolStreamEvent::ToolCallDelta {
                        index,
                        id: Some(call.id.clone()),
                        name: Some(call.name.clone()),
                        arguments_delta: call.arguments_json.clone(),
                    });
                }
                if let Some(usage) = usage {
                    let _ = tx.send(ToolStreamEvent::Usage(usage));
                }
                let _ = tx.send(ToolStreamEvent::Done(result.finish_reason.clone()));
            }
        }
    }
}

struct PendingCall {
    id: String,
    name: String,
    delta_arguments: String,
    full_arguments: Option<String>,
}

#[derive(Default)]
struct Output {
    text: String,
    summary: String,
    calls_by_id: HashMap<String, PendingCall>,
    index_to_call_id: BTreeMap<u64, String>,
    stream_order: Vec<String>,
}

impl Output {
    fn record_full_arguments(pending: &mut PendingCall, arguments: &str) -> AppResult<()> {
        if let Some(ref prev) = pending.full_arguments
            && prev != arguments
        {
            return Err(AppError::json_invalid(
                "Conflicting ChatGPT function call arguments",
            ));
        }
        if !pending.delta_arguments.is_empty() && pending.delta_arguments != arguments {
            return Err(AppError::json_invalid(
                "Conflicting ChatGPT function call arguments",
            ));
        }
        pending.full_arguments = Some(arguments.to_owned());
        Ok(())
    }

    fn item_at_index(&mut self, index: Option<u64>, item: &Value) -> AppResult<Option<String>> {
        if item["type"] != "function_call" {
            return Ok(None);
        }
        if let Some(namespace) = item["namespace"].as_str()
            && namespace != NAMESPACE
        {
            return Err(AppError::new(
                "chatgpt_model",
                "Unexpected ChatGPT tool namespace",
            ));
        }
        let field = |name: &str| {
            item[name]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| AppError::json_invalid("Incomplete ChatGPT function call"))
        };
        let call_id = field("call_id")?;
        let name = field("name")?;

        if let Some(idx) = index {
            if let Some(prev_id) = self.index_to_call_id.get(&idx) {
                if prev_id != &call_id {
                    return Err(AppError::json_invalid(
                        "Conflicting ChatGPT function call index",
                    ));
                }
            } else {
                self.index_to_call_id.insert(idx, call_id.clone());
            }
        }

        if !self.calls_by_id.contains_key(&call_id) {
            self.stream_order.push(call_id.clone());
            self.calls_by_id.insert(
                call_id.clone(),
                PendingCall {
                    id: call_id.clone(),
                    name: name.clone(),
                    delta_arguments: String::new(),
                    full_arguments: None,
                },
            );
        }
        let pending = self
            .calls_by_id
            .get_mut(&call_id)
            .expect("call_id entry inserted above");
        if pending.name != name {
            return Err(AppError::json_invalid(
                "Conflicting ChatGPT function call name",
            ));
        }
        if let Some(arguments) = item["arguments"].as_str()
            && !arguments.is_empty()
        {
            Self::record_full_arguments(pending, arguments)?;
        }
        Ok(Some(call_id))
    }

    fn complete(&mut self, response: &Value, sink: &Sink<'_>) -> AppResult<ToolCompletionResponse> {
        let mut final_text = String::new();
        let mut final_order: Vec<String> = Vec::new();
        if let Some(items) = response["output"].as_array() {
            for item in items {
                if let Some(call_id) = self.item_at_index(None, item)?
                    && !final_order.contains(&call_id)
                {
                    final_order.push(call_id);
                }
                if item["type"] == "message"
                    && let Some(parts) = item["content"].as_array()
                {
                    for part in parts {
                        let content = match part["type"].as_str() {
                            Some("output_text") => part["text"].as_str(),
                            Some("refusal") => part["refusal"].as_str(),
                            _ => None,
                        };
                        if let Some(s) = content {
                            final_text.push_str(s);
                        }
                    }
                }
            }
        }
        for call_id in std::mem::take(&mut self.stream_order) {
            if !final_order.contains(&call_id) {
                final_order.push(call_id);
            }
        }
        if let Some(rest) = final_text.strip_prefix(self.text.as_str())
            && !rest.is_empty()
        {
            sink.delta(rest, false);
            self.text = final_text;
        }
        let mut calls_by_id = std::mem::take(&mut self.calls_by_id);
        self.index_to_call_id.clear();
        let mut calls = Vec::with_capacity(final_order.len());
        for call_id in final_order {
            if let Some(pending) = calls_by_id.remove(&call_id) {
                if let Some(ref full) = pending.full_arguments
                    && !pending.delta_arguments.is_empty()
                    && full != &pending.delta_arguments
                {
                    return Err(AppError::json_invalid(
                        "Conflicting ChatGPT function call arguments",
                    ));
                }
                let raw = pending.full_arguments.unwrap_or(pending.delta_arguments);
                let arguments_json = if raw.trim().is_empty() {
                    "{}".to_owned()
                } else {
                    raw
                };
                calls.push(ToolCall {
                    id: pending.id,
                    name: pending.name,
                    arguments_json,
                });
            }
        }
        if calls.is_empty() && self.text.is_empty() {
            return Err(AppError::http(
                "ChatGPT completed without text or tool calls",
            ));
        }
        let usage = response["usage"].as_object().map(|_| Usage {
            prompt_tokens: response["usage"]["input_tokens"].as_u64().unwrap_or(0),
            completion_tokens: response["usage"]["output_tokens"].as_u64().unwrap_or(0),
        });
        let result = ToolCompletionResponse {
            content: (!self.text.is_empty()).then(|| std::mem::take(&mut self.text)),
            reasoning: (!self.summary.is_empty()).then(|| std::mem::take(&mut self.summary)),
            finish_reason: Some(
                if calls.is_empty() {
                    "stop"
                } else {
                    "tool_calls"
                }
                .to_owned(),
            ),
            tool_calls: calls,
            usage: usage.clone().unwrap_or_default(),
        };
        sink.done(&result, usage);
        Ok(result)
    }

    fn event(
        &mut self,
        event: SseEvent,
        sink: &Sink<'_>,
        status: StatusCode,
        id: Option<&str>,
    ) -> AppResult<Option<ToolCompletionResponse>> {
        if event.data.trim() == "[DONE]" {
            return Err(interrupted());
        }
        let value: Value = serde_json::from_str(&event.data)
            .map_err(|_| AppError::json_invalid("Invalid ChatGPT event"))?;
        let kind = value["type"]
            .as_str()
            .or(event.event.as_deref())
            .unwrap_or_default();
        let index = value["output_index"].as_u64();
        let delta = value["delta"].as_str().unwrap_or_default();
        match kind {
            "response.output_text.delta" | "response.refusal.delta" => {
                self.text.push_str(delta);
                sink.delta(delta, false);
            }
            "response.reasoning_summary_text.delta" => {
                self.summary.push_str(delta);
                sink.delta(delta, true);
            }
            "response.output_item.added" | "response.output_item.done" => {
                let _ = self.item_at_index(index, &value["item"])?;
            }
            "response.function_call_arguments.delta" | "response.function_call_arguments.done" => {
                let idx = index.unwrap_or_default();
                let call_id = self
                    .index_to_call_id
                    .get(&idx)
                    .cloned()
                    .ok_or_else(|| AppError::json_invalid("ChatGPT function call arguments without item"))?;
                let pending = self
                    .calls_by_id
                    .get_mut(&call_id)
                    .ok_or_else(|| AppError::json_invalid("ChatGPT function call arguments without item"))?;
                if let Some(arguments) = value["arguments"].as_str() {
                    if arguments.is_empty() {
                        if !pending.delta_arguments.is_empty()
                            || pending.full_arguments.as_deref().is_some_and(|f| !f.is_empty())
                        {
                            return Err(AppError::json_invalid(
                                "Conflicting ChatGPT function call arguments",
                            ));
                        }
                    } else {
                        Self::record_full_arguments(pending, arguments)?;
                    }
                } else {
                    pending.delta_arguments.push_str(delta);
                }
            }
            "response.failed" | "error" => return Err(api_error(status, &value, id)),
            "response.incomplete" => {
                return Err(AppError::new(
                    "chatgpt_model",
                    "Incomplete ChatGPT response",
                ));
            }
            "response.cancelled" => {
                return Err(AppError::cancelled("ChatGPT generation cancelled"));
            }
            "response.completed" => {
                let response = &value["response"];
                if response["error"].is_object()
                    || response["status"]
                        .as_str()
                        .is_some_and(|s| s != "completed")
                {
                    return Err(api_error(status, &value, id));
                }
                return self.complete(response, sink).map(Some);
            }
            _ => {}
        }
        Ok(None)
    }
}

fn interrupted() -> AppError {
    AppError::network("ChatGPT stream ended before response.completed")
}

pub(super) async fn read(
    mut response: Response,
    sink: Sink<'_>,
) -> AppResult<ToolCompletionResponse> {
    let id = request_id(&response);
    let mut parser = SseParser::new();
    let mut output = Output::default();
    let mut bytes = 0usize;
    loop {
        let chunk = response.chunk().await.map_err(|_| interrupted())?;
        let events = match &chunk {
            Some(chunk) => {
                bytes = bytes.saturating_add(chunk.len());
                if bytes > MAX_SSE_BUFFER_BYTES {
                    return Err(AppError::http("ChatGPT stream too large"));
                }
                parser.try_push_events(chunk)?
            }
            None => parser.finish_events(),
        };
        for event in events {
            if let Some(result) = output.event(event, &sink, response.status(), id.as_deref())? {
                return Ok(result);
            }
        }
        if chunk.is_none() {
            return Err(interrupted());
        }
    }
}
