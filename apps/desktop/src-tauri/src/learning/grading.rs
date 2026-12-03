use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::learning::practice::{QuestionView, question_get};
use crate::llm::repair::complete_json_with_repair;
use crate::providers;
use crate::settings::{self, ModelRole};
use crate::skills::executor::{resolve_role_target, validate_json_against_schema};
use crate::skills::loader::get_skill_bundle;
use crate::skills::template::{
    build_jinja_env, render_named_template, resolve_out_lang, split_system_user_messages,
};
use crate::state::AppState;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RubricCriterionItem {
    pub criterion: String,
    #[serde(default, alias = "max_points")]
    pub max_points: f64,
    #[serde(default, alias = "awarded_points")]
    pub awarded_points: Option<f64>,
    #[serde(default)]
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AttemptView {
    pub id: String,
    pub question_id: String,
    pub answer_json: String,
    pub is_correct: bool,
    pub score: f64,
    pub max_score: f64,
    pub feedback: String,
    pub grading_mode: String,
    pub rubric_breakdown: Vec<RubricCriterionItem>,
    pub mistake_id: Option<String>,
    pub original_score: Option<f64>,
    pub original_feedback: Option<String>,
    pub appealed: bool,
    pub appeal_reason: Option<String>,
    pub appealed_score: Option<f64>,
    pub appealed_feedback: Option<String>,
    pub appealed_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionSubmitRequest {
    pub question_id: String,
    pub answer_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttemptAppealRequest {
    pub attempt_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, Deserialize)]
struct LlmGradeResult {
    #[serde(alias = "isCorrect")]
    is_correct: bool,
    score: f64,
    feedback: String,
    #[serde(default, alias = "rubricBreakdown")]
    rubric_breakdown: Vec<RubricCriterionItem>,
}

fn is_objective_kind(kind: &str) -> bool {
    matches!(
        kind,
        "mcq" | "tf" | "single_choice" | "multi_choice" | "fill_blank"
    )
}

fn collapse_ws_lower(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn strip_option_prefix(raw: &str) -> Option<(char, String)> {
    let trimmed = raw.trim();
    let mut chars = trimmed.chars();
    let first = chars.next()?;
    let sep = chars.next()?;
    if first.is_ascii_alphabetic() && matches!(sep, '.' | ')' | ':' | '、') {
        let letter = first.to_ascii_uppercase();
        let rest = chars.as_str().trim().to_string();
        return Some((letter, rest));
    }
    None
}

fn canonical_tf_alias(norm: &str) -> &'static str {
    match norm {
        "true" | "t" | "yes" | "y" | "1" | "是" | "对" | "正确" => "__tf_true__",
        "false" | "f" | "no" | "n" | "0" | "否" | "错" | "错误" => "__tf_false__",
        _ => "",
    }
}

fn insert_tf_alias(set: &mut HashSet<String>, norm: &str) {
    let tf_alias = canonical_tf_alias(norm);
    if !tf_alias.is_empty() {
        set.insert(tf_alias.to_string());
    }
}

fn option_candidates(raw: &str, options: &[String], is_tf: bool) -> HashSet<String> {
    let mut set = HashSet::new();
    let norm = collapse_ws_lower(raw);
    if norm.is_empty() {
        return set;
    }
    set.insert(norm.clone());

    let tf_alias = if is_tf { canonical_tf_alias(&norm) } else { "" };
    if !tf_alias.is_empty() {
        set.insert(tf_alias.to_string());
    }

    if let Some((letter, rest)) = strip_option_prefix(raw) {
        set.insert(letter.to_ascii_lowercase().to_string());
        if !rest.is_empty() {
            let rest_norm = collapse_ws_lower(&rest);
            if is_tf {
                insert_tf_alias(&mut set, &rest_norm);
            }
            set.insert(rest_norm);
        }
    }

    // Map single letter A..Z <-> options[idx]
    if norm.len() == 1 {
        let ch = norm.chars().next().unwrap();
        if ch.is_ascii_alphabetic() {
            let idx = (ch.to_ascii_uppercase() as u8 - b'A') as usize;
            if let Some(opt) = options.get(idx) {
                let opt_norm = collapse_ws_lower(opt);
                if is_tf {
                    insert_tf_alias(&mut set, &opt_norm);
                }
                set.insert(opt_norm);
                if let Some((_, rest)) = strip_option_prefix(opt)
                    && !rest.is_empty()
                {
                    let rest_norm = collapse_ws_lower(&rest);
                    if is_tf {
                        insert_tf_alias(&mut set, &rest_norm);
                    }
                    set.insert(rest_norm);
                }
            }
        }
    }

    // Reverse map: if raw matches option text (or TF alias for tf questions) at index `idx`, also include its letter `a..z`
    for (idx, opt) in options.iter().enumerate() {
        let opt_norm = collapse_ws_lower(opt);
        let opt_rest_norm = strip_option_prefix(opt)
            .map(|(_, r)| collapse_ws_lower(&r))
            .unwrap_or_default();
        let tf_match = is_tf
            && !tf_alias.is_empty()
            && (tf_alias == canonical_tf_alias(&opt_norm)
                || (!opt_rest_norm.is_empty() && tf_alias == canonical_tf_alias(&opt_rest_norm)));
        if norm == opt_norm || (!opt_rest_norm.is_empty() && norm == opt_rest_norm) || tf_match {
            if idx < 26 {
                let letter = ((b'a' + (idx as u8)) as char).to_string();
                set.insert(letter);
            }
            if !opt_rest_norm.is_empty() {
                if is_tf {
                    insert_tf_alias(&mut set, &opt_rest_norm);
                }
                set.insert(opt_rest_norm);
            }
            if is_tf {
                insert_tf_alias(&mut set, &opt_norm);
            }
        }
    }

    set
}

fn matches_single_option(raw: &str, options: &[String]) -> bool {
    let norm = collapse_ws_lower(raw);
    if norm.is_empty() {
        return false;
    }
    let raw_rest = strip_option_prefix(raw)
        .map(|(_, r)| collapse_ws_lower(&r))
        .filter(|r| !r.is_empty());
    options.iter().any(|opt| {
        let opt_norm = collapse_ws_lower(opt);
        let opt_rest = strip_option_prefix(opt)
            .map(|(_, r)| collapse_ws_lower(&r))
            .filter(|r| !r.is_empty());
        opt_norm == norm
            || opt_rest.as_deref() == Some(norm.as_str())
            || raw_rest
                .as_deref()
                .is_some_and(|rr| opt_norm == rr || opt_rest.as_deref() == Some(rr))
    })
}

struct ExtractedAnswer {
    items: Vec<String>,
    from_array: bool,
}

fn extract_answer_from_value(val: &serde_json::Value) -> ExtractedAnswer {
    match val {
        serde_json::Value::String(s) => {
            let t = s.trim().to_string();
            if t.is_empty() {
                ExtractedAnswer {
                    items: Vec::new(),
                    from_array: false,
                }
            } else {
                ExtractedAnswer {
                    items: vec![t],
                    from_array: false,
                }
            }
        }
        serde_json::Value::Bool(b) => ExtractedAnswer {
            items: vec![if *b { "True" } else { "False" }.to_string()],
            from_array: false,
        },
        serde_json::Value::Number(n) => ExtractedAnswer {
            items: vec![n.to_string()],
            from_array: false,
        },
        serde_json::Value::Array(arr) => ExtractedAnswer {
            items: arr
                .iter()
                .filter_map(|v| match v {
                    serde_json::Value::String(s) => Some(s.clone()),
                    serde_json::Value::Number(n) => Some(n.to_string()),
                    serde_json::Value::Bool(b) => Some(b.to_string()),
                    _ => None,
                })
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            from_array: true,
        },
        serde_json::Value::Object(map) => {
            for key in ["selected", "blanks", "answers", "text", "answer", "value"] {
                if let Some(sub_val) = map.get(key) {
                    let sub = extract_answer_from_value(sub_val);
                    if !sub.items.is_empty() {
                        return sub;
                    }
                }
            }
            ExtractedAnswer {
                items: Vec::new(),
                from_array: false,
            }
        }
        serde_json::Value::Null => ExtractedAnswer {
            items: Vec::new(),
            from_array: false,
        },
    }
}

fn extract_answer_with_origin(answer_json: &str) -> ExtractedAnswer {
    let trimmed = answer_json.trim();
    if trimmed.is_empty() {
        return ExtractedAnswer {
            items: Vec::new(),
            from_array: false,
        };
    }
    match serde_json::from_str::<serde_json::Value>(trimmed) {
        Ok(val) => extract_answer_from_value(&val),
        Err(_) => ExtractedAnswer {
            items: vec![trimmed.to_string()],
            from_array: false,
        },
    }
}

fn extract_answer_strings(answer_json: &str) -> Vec<String> {
    extract_answer_with_origin(answer_json).items
}

fn split_multi_items(raw: &str) -> Vec<String> {
    if let Ok(serde_json::Value::Array(arr)) = serde_json::from_str::<serde_json::Value>(raw.trim())
    {
        return arr
            .into_iter()
            .filter_map(|v| match v {
                serde_json::Value::String(s) => Some(s),
                serde_json::Value::Number(n) => Some(n.to_string()),
                serde_json::Value::Bool(b) => Some(b.to_string()),
                _ => None,
            })
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
    }
    raw.split([',', ';', '|', '、'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn grade_objective(q: &QuestionView, answer_json: &str) -> AppResult<(bool, f64, String)> {
    let extracted = extract_answer_with_origin(answer_json);
    let user_parts = extracted.items;
    if user_parts.is_empty() {
        return Err(AppError::invalid_input("Answer cannot be empty"));
    }

    let is_correct = match q.kind.as_str() {
        "multi_choice" => {
            let user_items: Vec<String> = if extracted.from_array || user_parts.len() != 1 {
                user_parts.clone()
            } else if matches_single_option(&user_parts[0], &q.options) {
                vec![user_parts[0].clone()]
            } else {
                split_multi_items(&user_parts[0])
            };
            let expected_items: Vec<String> = if matches_single_option(&q.answer_key, &q.options) {
                vec![q.answer_key.trim().to_string()]
            } else {
                split_multi_items(&q.answer_key)
            };
            if user_items.is_empty() || expected_items.is_empty() {
                false
            } else {
                // Match each expected item to a distinct user item via candidate overlap
                let mut matched_expected = 0usize;
                let mut used_user: BTreeSet<usize> = BTreeSet::new();
                for exp in &expected_items {
                    let exp_cands = option_candidates(exp, &q.options, false);
                    for (ui, uval) in user_items.iter().enumerate() {
                        if used_user.contains(&ui) {
                            continue;
                        }
                        let u_cands = option_candidates(uval, &q.options, false);
                        if !exp_cands.is_disjoint(&u_cands) {
                            used_user.insert(ui);
                            matched_expected += 1;
                            break;
                        }
                    }
                }
                matched_expected == expected_items.len() && used_user.len() == user_items.len()
            }
        }
        "fill_blank" => {
            let user_joined = user_parts
                .iter()
                .map(|s| collapse_ws_lower(s))
                .collect::<Vec<_>>()
                .join(" | ");
            let alternatives: Vec<String> = q
                .answer_key
                .split("||")
                .map(collapse_ws_lower)
                .filter(|s| !s.is_empty())
                .collect();
            alternatives.iter().any(|alt| alt == &user_joined)
        }
        _ => {
            let is_tf = q.kind == "tf";
            let user_raw = user_parts.join(" ");
            let u_cands = option_candidates(&user_raw, &q.options, is_tf);
            let e_cands = option_candidates(&q.answer_key, &q.options, is_tf);
            !u_cands.is_disjoint(&e_cands)
        }
    };

    let score = if is_correct { 1.0 } else { 0.0 };
    let feedback = if is_correct {
        "Correct".to_string()
    } else {
        format!("Incorrect. Reference answer: {}", q.answer_key)
    };
    Ok((is_correct, score, feedback))
}

fn grade_objective_with_lang(
    q: &QuestionView,
    answer_json: &str,
    is_zh: bool,
) -> AppResult<(bool, f64, String)> {
    let (is_correct, score, en_feedback) = grade_objective(q, answer_json)?;
    let feedback = if is_zh {
        if is_correct {
            "回答正确".to_string()
        } else {
            format!("回答有误，参考答案：{}", q.answer_key)
        }
    } else {
        en_feedback
    };
    Ok((is_correct, score, feedback))
}

async fn run_subjective_llm_grade(
    state: &Arc<AppState>,
    q: &QuestionView,
    user_answer: &str,
    appeal_ctx: Option<(f64, &str, &str)>,
) -> AppResult<LlmGradeResult> {
    let (bundle, out_lang, target) = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let bundle = get_skill_bundle(&conn, "ks.practice.grade-subjective")?;
        let app_settings = settings::get_settings(&conn)?;
        let out_lang = resolve_out_lang(None, &app_settings)?;
        let target = resolve_role_target(&conn, state.secrets.as_ref(), ModelRole::Reasoner)?;
        (bundle, out_lang, target)
    };

    let env = build_jinja_env(&bundle.templates)?;
    let mut ctx = serde_json::json!({
        "out_lang": out_lang,
        "question": {
            "kind": q.kind,
            "stem": q.stem,
            "answer_key": q.answer_key,
            "rubric": q.rubric,
        },
        "user_answer": user_answer,
    });
    if let Some((orig_score, orig_fb, reason)) = appeal_ctx
        && let Some(obj) = ctx.as_object_mut()
    {
        obj.insert("original_score".into(), serde_json::json!(orig_score));
        obj.insert("original_feedback".into(), serde_json::json!(orig_fb));
        obj.insert("appeal_reason".into(), serde_json::json!(reason));
    }

    let tmpl_name = format!("prompts/grade.{out_lang}.md.j2");
    let rendered = render_named_template(&env, &tmpl_name, &ctx)?;
    let messages = split_system_user_messages(&rendered);

    let provider = state
        .llm
        .provider_for(&target.config, target.model_caps.clone());
    let caps = provider.capabilities(&target.model);
    let cancel = CancellationToken::new();

    let (parsed_val, usage) = complete_json_with_repair(
        provider.as_ref(),
        &target.model,
        &messages,
        caps.json,
        &cancel,
        |raw| validate_json_against_schema(Some("grade_result_v1"), raw),
    )
    .await?;

    if usage.prompt_tokens > 0 || usage.completion_tokens > 0 {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        providers::record_usage(
            &conn,
            &target.config.id,
            &target.model,
            target.role,
            &usage,
        )?;
    }

    let mut res: LlmGradeResult = serde_json::from_value(parsed_val)?;
    res.score = res.score.clamp(0.0, 1.0);
    let is_zh = out_lang.to_ascii_lowercase().starts_with("zh");
    res.feedback = crate::export::preprocess::normalize_knowstar_markdown(&res.feedback);
    for item in &mut res.rubric_breakdown {
        if let Some(ref mut c) = item.comment {
            *c = crate::export::preprocess::normalize_knowstar_markdown(c);
        }
    }
    if res.feedback.trim().is_empty() {
        res.feedback = if res.is_correct {
            if is_zh {
                "批改通过，回答正确。".to_string()
            } else {
                "Graded as correct.".to_string()
            }
        } else if is_zh {
            "有待完善，请结合参考答案与解析进行复盘。".to_string()
        } else {
            "Needs improvement.".to_string()
        };
    }
    Ok(res)
}

fn load_attempt_by_id(conn: &Connection, attempt_id: &str) -> AppResult<AttemptView> {
    let trimmed_id = attempt_id.trim();
    if trimmed_id.is_empty() {
        return Err(AppError::attempt_not_found(attempt_id));
    }
    let row: Option<_> = conn
        .query_row(
            "SELECT a.id, a.question_id, a.answer_json, a.is_correct, a.score, a.max_score,
                    a.feedback, a.grading_mode, a.rubric_breakdown_json, a.mistake_id,
                    a.original_score, a.original_feedback, a.appealed, a.appeal_reason,
                    a.appealed_score, a.appealed_feedback, a.appealed_at,
                    a.created_at, a.updated_at
             FROM attempt a
             JOIN question q ON q.id = a.question_id
             JOIN course c ON c.id = q.course_id
             LEFT JOIN material qm ON qm.id = q.material_id
             WHERE a.id = ?1
               AND a.deleted_at IS NULL
               AND q.deleted_at IS NULL
               AND c.deleted_at IS NULL
               AND (q.material_id IS NULL OR qm.deleted_at IS NULL)
               AND (q.material_id IS NOT NULL OR NOT EXISTS (SELECT 1 FROM question_kp qk_all WHERE qk_all.question_id = q.id) OR EXISTS (SELECT 1 FROM question_kp qk_act JOIN knowledge_point kp_act ON kp_act.id = qk_act.kp_id AND kp_act.deleted_at IS NULL LEFT JOIN material km_act ON km_act.id = kp_act.material_id WHERE qk_act.question_id = q.id AND (kp_act.material_id IS NULL OR km_act.deleted_at IS NULL)))",
            [trimmed_id],
            |r| {
                let rubric_raw: String = r.get(8)?;
                let rubric_breakdown: Vec<RubricCriterionItem> =
                    serde_json::from_str(&rubric_raw).unwrap_or_default();
                Ok(AttemptView {
                    id: r.get(0)?,
                    question_id: r.get(1)?,
                    answer_json: r.get(2)?,
                    is_correct: r.get::<_, i64>(3)? != 0,
                    score: r.get(4)?,
                    max_score: r.get(5)?,
                    feedback: r.get(6)?,
                    grading_mode: r.get(7)?,
                    rubric_breakdown,
                    mistake_id: r.get(9)?,
                    original_score: r.get(10)?,
                    original_feedback: r.get(11)?,
                    appealed: r.get::<_, i64>(12)? != 0,
                    appeal_reason: r.get(13)?,
                    appealed_score: r.get(14)?,
                    appealed_feedback: r.get(15)?,
                    appealed_at: r.get(16)?,
                    created_at: r.get(17)?,
                    updated_at: r.get(18)?,
                })
            },
        )
        .optional()?;
    row.ok_or_else(|| AppError::attempt_not_found(trimmed_id))
}

pub async fn question_submit_attempt(
    state: &Arc<AppState>,
    req: QuestionSubmitRequest,
) -> AppResult<AttemptView> {
    if req.answer_json.trim().is_empty() {
        return Err(AppError::invalid_input("answerJson cannot be empty"));
    }

    let (q, is_zh) = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let q = question_get(&conn, req.question_id.trim())?;
        let app_settings = settings::get_settings(&conn).ok();
        let lang = app_settings
            .as_ref()
            .and_then(|s| s.output_lang.as_deref().or(Some(s.ui_lang.as_str())))
            .unwrap_or("zh-CN");
        let is_zh = lang.to_ascii_lowercase().starts_with("zh");
        (q, is_zh)
    };

    let (is_correct, score, feedback, grading_mode, rubric_breakdown) =
        if is_objective_kind(&q.kind) {
            let (ok, s, fb) = grade_objective_with_lang(&q, &req.answer_json, is_zh)?;
            (ok, s, fb, "objective".to_string(), Vec::new())
        } else {
            let user_parts = extract_answer_strings(&req.answer_json);
            if user_parts.is_empty() {
                return Err(AppError::invalid_input("Answer cannot be empty"));
            }
            let user_text = user_parts.join("\n");
            let res = run_subjective_llm_grade(state, &q, &user_text, None).await?;
            (
                res.is_correct,
                res.score,
                res.feedback,
                "rubric".to_string(),
                res.rubric_breakdown,
            )
        };

    let attempt_id = Uuid::now_v7().to_string();
    let now = now_millis();
    let rubric_json = serde_json::to_string(&rubric_breakdown)?;

    let mut conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    let tx = conn.transaction()?;

    tx.execute(
        "INSERT INTO attempt (
            id, question_id, answer_json, is_correct, score, max_score,
            feedback, grading_mode, rubric_breakdown_json, appealed,
            created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, 1.0, ?6, ?7, ?8, 0, ?9, ?9)",
        params![
            &attempt_id,
            &q.id,
            &req.answer_json,
            i64::from(is_correct),
            score,
            &feedback,
            &grading_mode,
            &rubric_json,
            now,
        ],
    )?;

    if !is_correct {
        let mistake_id = Uuid::now_v7().to_string();
        let default_reason = if is_zh {
            "作答错误（待 AI 归因分析）"
        } else {
            "wrong_attempt"
        };
        tx.execute(
            "INSERT INTO mistake (
                id, course_id, question_id, attempt_id, kp_id, status,
                error_type, error_reason, stem, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, 'open', 'knowledge_gap', ?6, ?7, ?8, ?8)",
            params![
                &mistake_id,
                &q.course_id,
                &q.id,
                &attempt_id,
                &q.kp_id,
                default_reason,
                &q.stem,
                now,
            ],
        )?;
        tx.execute(
            "UPDATE attempt SET mistake_id = ?1 WHERE id = ?2",
            params![&mistake_id, &attempt_id],
        )?;
    }

    tx.commit()?;
    load_attempt_by_id(&conn, &attempt_id)
}

pub async fn attempt_appeal(
    state: &Arc<AppState>,
    req: AttemptAppealRequest,
) -> AppResult<AttemptView> {
    let reason = req.reason.trim().to_string();
    if reason.is_empty() {
        return Err(AppError::invalid_input("Appeal reason cannot be empty"));
    }

    let (attempt, q) = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let attempt = load_attempt_by_id(&conn, req.attempt_id.trim())?;
        let q = question_get(&conn, &attempt.question_id)?;
        (attempt, q)
    };

    let user_parts = extract_answer_strings(&attempt.answer_json);
    let user_text = if user_parts.is_empty() {
        attempt.answer_json.clone()
    } else {
        user_parts.join("\n")
    };

    let orig_score = attempt.original_score.unwrap_or(attempt.score);
    let orig_feedback = attempt
        .original_feedback
        .clone()
        .unwrap_or_else(|| attempt.feedback.clone());

    let res =
        run_subjective_llm_grade(state, &q, &user_text, Some((orig_score, &orig_feedback, &reason)))
            .await?;

    let now = now_millis();
    let rubric_json = if res.rubric_breakdown.is_empty() {
        serde_json::to_string(&attempt.rubric_breakdown)?
    } else {
        serde_json::to_string(&res.rubric_breakdown)?
    };

    let mut conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    let tx = conn.transaction()?;
    tx.execute(
        "UPDATE attempt
         SET original_score = COALESCE(original_score, score),
             original_feedback = COALESCE(original_feedback, feedback),
             appealed = 1,
             appeal_reason = ?2,
             appealed_score = ?3,
             appealed_feedback = ?4,
             appealed_at = ?5,
             score = ?3,
             feedback = ?4,
             is_correct = ?6,
             rubric_breakdown_json = ?7,
             updated_at = ?5
         WHERE id = ?1 AND deleted_at IS NULL",
        params![
            &attempt.id,
            &reason,
            res.score,
            &res.feedback,
            now,
            i64::from(res.is_correct),
            &rubric_json,
        ],
    )?;

    if res.is_correct {
        tx.execute(
            "UPDATE mistake
             SET status = 'resolved', updated_at = ?1
             WHERE attempt_id = ?2 AND status IN ('open', 'reviewed') AND deleted_at IS NULL",
            params![now, &attempt.id],
        )?;
    } else {
        tx.execute(
            "UPDATE mistake
             SET status = 'open', updated_at = ?1
             WHERE attempt_id = ?2 AND status = 'resolved' AND deleted_at IS NULL",
            params![now, &attempt.id],
        )?;
    }

    tx.commit()?;
    load_attempt_by_id(&conn, &attempt.id)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use rusqlite::params;
    use tempfile::tempdir;

    use super::*;
    use crate::db::open_db;
    use crate::llm::gateway::LlmGateway;
    use crate::materials::course_create;
    use crate::secrets::MemoryStore;
    use crate::sidecar::SidecarManager;

    fn sample_question(kind: &str, options: Vec<&str>, answer_key: &str) -> QuestionView {
        QuestionView {
            id: "q_sample".to_string(),
            course_id: "c_sample".to_string(),
            material_id: None,
            section_id: None,
            kp_id: None,
            kp_ids: Vec::new(),
            source: "ai".to_string(),
            kind: kind.to_string(),
            difficulty: "basic".to_string(),
            stem: "Sample stem".to_string(),
            options: options.into_iter().map(ToOwned::to_owned).collect(),
            answer_key: answer_key.to_string(),
            rubric: None,
            explanation: None,
            tags: Vec::new(),
            source_task_id: None,
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn objective_grading_scopes_tf_aliases_and_preserves_comma_multi_choice_options() {
        // 1. Numeric MCQ option "0" must NOT match "false"
        let mcq_num = sample_question("mcq", vec!["0", "1", "2"], "A");
        assert!(!grade_objective(&mcq_num, "\"false\"").unwrap().0);
        assert!(grade_objective(&mcq_num, "\"0\"").unwrap().0);
        assert!(grade_objective(&mcq_num, "\"A\"").unwrap().0);

        // 2. TF question still supports boolean aliases ("0", "1", "false", "true")
        let tf_q = sample_question("tf", vec!["True", "False"], "True");
        assert!(grade_objective(&tf_q, "\"1\"").unwrap().0);
        assert!(grade_objective(&tf_q, "\"true\"").unwrap().0);
        assert!(!grade_objective(&tf_q, "\"0\"").unwrap().0);
        assert!(!grade_objective(&tf_q, "\"false\"").unwrap().0);

        // 3. multi_choice option containing comma grades accurately when submitted as JSON string
        let mc_comma = sample_question("multi_choice", vec!["A. x = 1, 2", "B. x = 3"], "A");
        assert!(grade_objective(&mc_comma, "\"A. x = 1, 2\"").unwrap().0);
        assert!(grade_objective(&mc_comma, "\"x = 1, 2\"").unwrap().0);
        assert!(!grade_objective(&mc_comma, "\"B. x = 3\"").unwrap().0);

        // 4. multi_choice comma-separated string still splits when not matching a single option
        let mc_multi = sample_question("multi_choice", vec!["A. x = 1", "B. x = 2", "C. x = 3"], "A, B");
        assert!(grade_objective(&mc_multi, "\"A, B\"").unwrap().0);
        assert!(!grade_objective(&mc_multi, "\"A, C\"").unwrap().0);
    }

    #[tokio::test]
    async fn question_submit_attempt_trims_question_id() {
        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let conn = open_db(&data_dir.join("grading.db")).unwrap();
        let course = course_create(&conn, "Trim Grade Course", None).unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q_trim_1', ?1, 'mcq', 'basic', 'Pick zero', '[\"0\",\"1\",\"2\"]', 'A', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
        });

        let ok = question_submit_attempt(
            &state,
            QuestionSubmitRequest {
                question_id: "  q_trim_1  ".to_string(),
                answer_json: "\"0\"".to_string(),
            },
        )
        .await
        .unwrap();
        assert_eq!(ok.question_id, "q_trim_1");
        assert!(ok.is_correct);

        let false_mcq = question_submit_attempt(
            &state,
            QuestionSubmitRequest {
                question_id: "  q_trim_1  ".to_string(),
                answer_json: "\"false\"".to_string(),
            },
        )
        .await
        .unwrap();
        assert!(!false_mcq.is_correct);
    }

    #[tokio::test]
    async fn attempt_appeal_resolves_reviewed_mistake_and_restores_mastery() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        use crate::learning::{knowledge_graph_get, mistake_get, mistakes_list, MistakeListFilter};
        use crate::llm::ModelCaps;
        use crate::providers::{
            ProviderInput, ProviderKind, save_fetched_models, set_model_caps, upsert_provider,
        };
        use crate::settings::{AppSettings, ModelRef, ModelRole, Theme, set_settings};
        use crate::skills::seed_builtin_skills;
        use crate::tasks::{RunSkillRequest, noop_emitter, run_skill_task_to_completion};

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let conn = open_db(&data_dir.join("appeal_reviewed.db")).unwrap();
        seed_builtin_skills(&conn).unwrap();
        let server = MockServer::start().await;

        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
        });

        let (course_id, kp_id, q_id) = {
            let mut conn = state.db.lock().unwrap();
            let prov = upsert_provider(
                &conn,
                state.secrets.as_ref(),
                ProviderInput {
                    id: None,
                    name: "AppealMock".to_string(),
                    kind: ProviderKind::OpenaiCompatible,
                    base_url: server.uri(),
                    api_key: Some("sk-appeal-mock".to_string()),
                },
            )
            .unwrap();
            save_fetched_models(&mut conn, &prov.id, &["mock-main".to_string()]).unwrap();
            set_model_caps(
                &conn,
                &prov.id,
                "mock-main",
                &ModelCaps {
                    vision: false,
                    json: true,
                    tools: true,
                    reasoning: false,
                    context_window: Some(64_000),
                },
            )
            .unwrap();
            let mut roles = HashMap::new();
            roles.insert(
                ModelRole::Main,
                ModelRef {
                    provider_id: prov.id.clone(),
                    model: "mock-main".to_string(),
                },
            );
            set_settings(
                &conn,
                &AppSettings {
                    ui_lang: "en-US".to_string(),
                    output_lang: Some("en-US".to_string()),
                    theme: Theme::Light,
                    roles,
                    pandoc_path: None,
                    typst_path: None,
                },
            )
            .unwrap();

            let course = course_create(&conn, "Appeal After Classify", None).unwrap();
            let kp_id = Uuid::now_v7().to_string();
            let q_id = Uuid::now_v7().to_string();
            let now = now_millis();
            conn.execute(
                "INSERT INTO knowledge_point (id, course_id, title, summary, created_at, updated_at)
                 VALUES (?1, ?2, 'Mean Value Theorem', 'Differentiable function average slope', ?3, ?3)",
                params![kp_id, course.id, now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, rubric, created_at, updated_at)
                 VALUES (?1, ?2, 'short_answer', 'challenge', 'State and justify Rolle theorem.', '[]', 'Continuous on [a,b], differentiable on (a,b), f(a)=f(b)', 'Mention continuity and differentiability', ?3, ?3)",
                params![q_id, course.id, now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO question_kp (question_id, kp_id) VALUES (?1, ?2)",
                params![q_id, kp_id],
            )
            .unwrap();
            (course.id, kp_id, q_id)
        };

        let chat_json = |content: String| {
            serde_json::json!({
                "id": "chatcmpl-appeal-unit",
                "object": "chat.completion",
                "choices": [{
                    "index": 0,
                    "message": { "role": "assistant", "content": content },
                    "finish_reason": "stop"
                }],
                "usage": { "prompt_tokens": 50, "completion_tokens": 25, "total_tokens": 75 }
            })
        };

        let fail_grade =
            serde_json::json!({ "is_correct": false, "score": 0.3, "feedback": "Missing boundary check" })
                .to_string();
        let classify_json = serde_json::json!({
            "error_type": "concept_unclear",
            "error_reason": "omitted_boundary_condition",
            "diagnosis": "Omitted f(a)=f(b) check"
        })
        .to_string();
        let pass_grade =
            serde_json::json!({ "is_correct": true, "score": 1.0, "feedback": "Appeal accepted" })
                .to_string();

        for body in [fail_grade, classify_json, pass_grade] {
            Mock::given(method("POST"))
                .and(path("/chat/completions"))
                .respond_with(ResponseTemplate::new(200).set_body_json(chat_json(body)))
                .up_to_n_times(1)
                .mount(&server)
                .await;
        }

        let att = question_submit_attempt(
            &state,
            QuestionSubmitRequest {
                question_id: q_id,
                answer_json: serde_json::json!("f'(c)=0 for some c in (a,b)").to_string(),
            },
        )
        .await
        .unwrap();
        assert!(!att.is_correct);

        let mistake_id = mistakes_list(
            &state.db.lock().unwrap(),
            &MistakeListFilter {
                course_id: Some(course_id.clone()),
                status: Some("open".to_string()),
                ..Default::default()
            },
        )
        .unwrap()[0]
            .id
            .clone();

        run_skill_task_to_completion(
            Arc::clone(&state),
            RunSkillRequest {
                skill_id: "ks.mistakes.classify".to_string(),
                scope_kind: "mistake".to_string(),
                scope_id: mistake_id.clone(),
                section_ids: None,
                detail: None,
                out_lang: None,
                custom_prompt: None,
                title: None,
            },
            noop_emitter(),
        )
        .await
        .unwrap();

        assert_eq!(
            mistake_get(&state.db.lock().unwrap(), &mistake_id)
                .unwrap()
                .status,
            "reviewed"
        );

        let appealed = attempt_appeal(
            &state,
            AttemptAppealRequest {
                attempt_id: att.id,
                reason: "Boundary f(a)=f(b) was stated in the opening line.".to_string(),
            },
        )
        .await
        .unwrap();
        assert!(appealed.is_correct);
        assert!((appealed.score - 1.0).abs() < 1e-6);

        let resolved = mistake_get(&state.db.lock().unwrap(), &mistake_id).unwrap();
        assert_eq!(resolved.status, "resolved");

        let graph = knowledge_graph_get(&state.db.lock().unwrap(), &course_id).unwrap();
        let node = graph.nodes.iter().find(|n| n.id == kp_id).unwrap();
        assert_eq!(node.open_mistake_count, 0);
        assert!((node.mastery_score - 1.0).abs() < 1e-6);
    }
}
