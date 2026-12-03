use std::collections::HashMap;

use minijinja::{Environment, UndefinedBehavior};

use crate::error::{AppError, AppResult};
use crate::llm::{ChatMessage, ChatRole};
use crate::settings::AppSettings;
use crate::skills::registry::SHARED_DETAIL_PARTIALS;

pub fn resolve_out_lang(param_lang: Option<&str>, settings: &AppSettings) -> AppResult<String> {
    let candidate = match param_lang.map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("@ui") => settings
            .output_lang
            .clone()
            .unwrap_or_else(|| settings.ui_lang.clone()),
        Some(explicit) => explicit.to_string(),
    };
    if matches!(candidate.as_str(), "zh-CN" | "en-US") {
        Ok(candidate)
    } else {
        Err(AppError::invalid_input(format!(
            "Unsupported out_lang: {candidate}"
        )))
    }
}

pub fn build_jinja_env(templates: &HashMap<String, String>) -> AppResult<Environment<'static>> {
    let mut env = Environment::new();
    env.set_undefined_behavior(UndefinedBehavior::Lenient);

    for &(name, src) in SHARED_DETAIL_PARTIALS {
        env.add_template_owned(name.to_string(), src.to_string())
            .map_err(|e| {
                AppError::skill_invalid(format!("Invalid shared partial '{name}': {e}"))
            })?;
    }

    for (name, src) in templates {
        env.add_template_owned(name.clone(), src.clone())
            .map_err(|e| {
                AppError::skill_invalid(format!("Invalid skill template '{name}': {e}"))
            })?;
    }

    Ok(env)
}

pub fn render_named_template(
    env: &Environment<'_>,
    template_name: &str,
    ctx: &serde_json::Value,
) -> AppResult<String> {
    let tmpl = env.get_template(template_name).map_err(|e| {
        AppError::skill_invalid(format!("Template '{template_name}' not found: {e}"))
    })?;
    tmpl.render(ctx).map_err(|e| {
        AppError::skill_invalid(format!("Failed rendering template '{template_name}': {e}"))
    })
}

pub fn render_inline_template(
    env: &Environment<'_>,
    source: &str,
    ctx: &serde_json::Value,
) -> AppResult<String> {
    env.render_str(source, ctx).map_err(|e| {
        AppError::skill_invalid(format!("Failed rendering inline expression '{source}': {e}"))
    })
}

pub fn eval_when(
    env: &Environment<'_>,
    when_expr: &str,
    ctx: &serde_json::Value,
) -> AppResult<bool> {
    let trimmed = when_expr.trim();
    if trimmed.is_empty() {
        return Ok(true);
    }
    let expr_src = if let Some(inner) = trimmed
        .strip_prefix("{{")
        .and_then(|s| s.strip_suffix("}}"))
    {
        inner.trim()
    } else {
        trimmed
    };

    let expr = env.compile_expression(expr_src).map_err(|e| {
        AppError::skill_invalid(format!("Invalid 'when' expression '{when_expr}': {e}"))
    })?;
    let val = expr.eval(ctx).map_err(|e| {
        AppError::skill_invalid(format!("Failed evaluating 'when' expression '{when_expr}': {e}"))
    })?;
    Ok(val.is_true())
}

pub fn split_system_user_messages(rendered: &str) -> Vec<ChatMessage> {
    const KS_USER_MARKER: &str = "<!-- KS_USER -->";
    const KS_SYSTEM_MARKER: &str = "<!-- KS_SYSTEM -->";
    const USER_MARKER: &str = "<!-- USER -->";
    const SYSTEM_MARKER: &str = "<!-- SYSTEM -->";

    let split = rendered
        .rsplit_once(KS_USER_MARKER)
        .map(|(sys_raw, user_raw)| (sys_raw, user_raw, KS_SYSTEM_MARKER))
        .or_else(|| {
            rendered
                .split_once(USER_MARKER)
                .map(|(sys_raw, user_raw)| (sys_raw, user_raw, SYSTEM_MARKER))
        });

    if let Some((sys_raw, user_raw, sys_marker)) = split {
        let sys_clean = sys_raw.replace(sys_marker, "").trim().to_string();
        let user_clean = user_raw.trim().to_string();
        let mut msgs = Vec::new();
        if !sys_clean.is_empty() {
            msgs.push(ChatMessage {
                role: ChatRole::System,
                content: sys_clean,
            });
        }
        if !user_clean.is_empty() {
            msgs.push(ChatMessage {
                role: ChatRole::User,
                content: user_clean,
            });
        }
        if msgs.is_empty() {
            msgs.push(ChatMessage {
                role: ChatRole::User,
                content: rendered.trim().to_string(),
            });
        }
        msgs
    } else {
        vec![ChatMessage {
            role: ChatRole::User,
            content: rendered.trim().to_string(),
        }]
    }
}
