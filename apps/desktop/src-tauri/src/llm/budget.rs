use super::{ChatRole, ToolCompletionRequest, ToolCompletionResponse};
use crate::error::{AppError, AppResult};
use crate::rag::chunker::estimate_tokens;
use crate::skills::executor::trim_str_to_max_tokens;

/// Include the tool schemas, call arguments, result IDs and per-message framing.
fn input_tokens(req: &ToolCompletionRequest) -> AppResult<usize> {
    let wire = serde_json::to_string(&(&req.messages, &req.tools, &req.tool_choice))?;
    Ok(estimate_tokens(&wire) + 32 + req.messages.len() * 4)
}

/// Retain both the initial task and the trailing directive or latest question.
fn shorten(text: &str, budget: usize) -> String {
    if estimate_tokens(text) <= budget {
        return text.to_string();
    }
    let prefix = trim_str_to_max_tokens(text, budget / 2);
    let reversed: String = text.chars().rev().take(budget * 2).collect();
    let suffix: String = trim_str_to_max_tokens(&reversed, (budget / 2).saturating_sub(6))
        .chars()
        .rev()
        .collect();
    format!("{prefix}\n[…]\n{suffix}")
}

/// Fit one generation in both the model window and the unspent agent budget.
/// Never trim structured call IDs or JSON arguments independently of their tool results.
pub(crate) fn fit_tool_request(
    req: &mut ToolCompletionRequest,
    window: u32,
    remaining: u64,
) -> AppResult<usize> {
    let capacity = remaining.min(window as u64) as usize;
    let exhausted = || {
        AppError::new(
            "context_budget_exceeded",
            "The remaining token budget cannot fit an agent request and its response.",
        )
    };
    if capacity < 128 {
        return Err(exhausted());
    }
    let requested = req.max_tokens.unwrap_or(4096).max(1) as usize;
    let mut used = input_tokens(req)?;
    let reserve = requested.min(capacity / 4);
    let limit = capacity - reserve;
    if used > limit {
        // Make space before shrinking the current question. Only omit optional
        // tool definitions when the complete catalog itself cannot fit.
        if !req.tools.is_empty()
            && matches!(req.tool_choice, super::ToolChoice::Auto)
            && estimate_tokens(&serde_json::to_string(&req.tools)?) > limit / 2
        {
            req.tools.clear();
            req.tool_choice = super::ToolChoice::None;
        }
        let last_user = req.messages.iter().rposition(|m| m.role == ChatRole::User);
        // Keep a stable system prefix between turns, including tiny local models.
        for msg in req
            .messages
            .iter_mut()
            .filter(|m| m.role == ChatRole::System)
        {
            if estimate_tokens(&msg.content) > limit / 2 {
                msg.content = shorten(&msg.content, limit / 2);
            }
        }
        let order: Vec<_> = (0..req.messages.len())
            .filter(|&i| Some(i) != last_user && req.messages[i].role != ChatRole::System)
            .chain(last_user)
            .collect();
        used = input_tokens(req)?;
        for i in order {
            if used <= limit {
                break;
            }
            let msg = &mut req.messages[i];
            let before = estimate_tokens(&msg.content);
            let keep = before.saturating_sub(used - limit + 4).max(32);
            if before > keep {
                msg.content = shorten(&msg.content, keep);
                used = input_tokens(req)?;
            }
        }
    }
    let output = requested.min(capacity.saturating_sub(used));
    if output < requested.min(32) {
        return Err(exhausted());
    }
    req.max_tokens = Some(output as u32);
    Ok(used)
}

pub(crate) fn estimate_tool_response_usage(resp: &mut ToolCompletionResponse, input: usize) {
    if resp.usage.prompt_tokens == 0 {
        resp.usage.prompt_tokens = input as u64;
    }
    if resp.usage.completion_tokens == 0 {
        let text = resp.content.as_deref().unwrap_or_default();
        let reasoning = resp.reasoning.as_deref().unwrap_or_default();
        let calls = if resp.tool_calls.is_empty() {
            String::new()
        } else {
            serde_json::to_string(&resp.tool_calls).unwrap_or_default()
        };
        resp.usage.completion_tokens =
            (estimate_tokens(text) + estimate_tokens(reasoning) + estimate_tokens(&calls)) as u64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::{ToolCall, ToolChatMessage, ToolChoice, ToolDef};

    #[test]
    fn estimated_usage_fills_only_missing_counts() {
        let mut response = ToolCompletionResponse {
            content: Some("回答".into()),
            reasoning: Some("推理".into()),
            tool_calls: vec![],
            usage: Default::default(),
            finish_reason: None,
        };
        estimate_tool_response_usage(&mut response, 123);
        assert_eq!(response.usage.prompt_tokens, 123);
        assert_eq!(response.usage.completion_tokens, 6);
        estimate_tool_response_usage(&mut response, 456);
        assert_eq!(response.usage.prompt_tokens, 123);
    }

    #[test]
    fn budget_includes_tools_history_and_output_on_first_and_later_turns() {
        let mut req = ToolCompletionRequest {
            model: "sample".into(),
            messages: vec![
                ToolChatMessage::system("Guide me"),
                ToolChatMessage::user(format!("{}\n\n最新问题", "长资料".repeat(5000))),
                ToolChatMessage::assistant_tool_calls(
                    "",
                    vec![ToolCall {
                        id: "id".into(),
                        name: "read".into(),
                        arguments_json: "{}".into(),
                    }],
                ),
                ToolChatMessage::tool_result("id", "read", "长结果".repeat(600), false),
            ],
            tools: vec![ToolDef {
                name: "read".into(),
                description: "Fetch notes".into(),
                parameters_schema: serde_json::json!({"type":"object"}),
            }],
            tool_choice: ToolChoice::Auto,
            temperature: None,
            max_tokens: Some(2048),
        };
        let estimate = fit_tool_request(&mut req, 2048, 1200).unwrap();
        assert!(estimate + req.max_tokens.unwrap() as usize <= 1200);
        assert!(req.messages[1].content.ends_with("最新问题"));
        assert_eq!(req.messages[2].tool_calls.as_ref().unwrap()[0].id, "id");
        assert_eq!(req.messages[3].tool_call_id.as_deref(), Some("id"));
        assert!(fit_tool_request(&mut req, 2048, 25).is_err());
    }
}
