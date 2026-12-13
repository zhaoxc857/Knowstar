use crate::llm::repair::extract_json_str;

use super::types::{
    FlashcardsEnvelope, KnowledgePointsEnvelope, QuestionsEnvelope, normalize_question_difficulty,
    normalize_question_kind,
};

pub fn validate_json_against_schema(
    schema_name: Option<&str>,
    raw: &str,
) -> Result<serde_json::Value, String> {
    let candidate = extract_json_str(raw);
    let val: serde_json::Value =
        serde_json::from_str(candidate).map_err(|e| format!("Invalid JSON: {e}"))?;

    match schema_name {
        Some("knowledge_points_v1") => {
            let parsed: KnowledgePointsEnvelope = serde_json::from_value(val.clone())
                .map_err(|e| format!("Schema 'knowledge_points_v1' mismatch: {e}"))?;
            if parsed.knowledge_points.is_empty() {
                return Err("knowledgePoints array cannot be empty".to_string());
            }
            for (i, kp) in parsed.knowledge_points.iter().enumerate() {
                if kp.title.trim().is_empty() {
                    return Err(format!("knowledgePoints[{i}].title cannot be empty"));
                }
                if !(1..=5).contains(&kp.difficulty) {
                    return Err(format!(
                        "knowledgePoints[{i}].difficulty must be between 1 and 5"
                    ));
                }
                if !(1..=5).contains(&kp.importance) {
                    return Err(format!(
                        "knowledgePoints[{i}].importance must be between 1 and 5"
                    ));
                }
            }
            Ok(val)
        }
        Some("questions_v1") => {
            let parsed: QuestionsEnvelope = serde_json::from_value(val.clone())
                .map_err(|e| format!("Schema 'questions_v1' mismatch: {e}"))?;
            if parsed.questions.is_empty() {
                return Err("questions array cannot be empty".to_string());
            }
            for (i, q) in parsed.questions.iter().enumerate() {
                if q.stem.trim().is_empty() {
                    return Err(format!("questions[{i}].stem cannot be empty"));
                }
                let norm_kind = normalize_question_kind(&q.kind)
                    .ok_or_else(|| format!("questions[{i}].kind '{}' is invalid", q.kind))?;
                if normalize_question_difficulty(&q.difficulty).is_none() {
                    return Err(format!(
                        "questions[{i}].difficulty '{}' is invalid",
                        q.difficulty
                    ));
                }
                if q.answer_key.trim().is_empty() {
                    return Err(format!("questions[{i}].answer_key cannot be empty"));
                }

                match norm_kind {
                    "mcq" | "single_choice" => {
                        let valid_opts = q.options.iter().filter(|o| !o.trim().is_empty()).count();
                        if valid_opts < 2 {
                            return Err(format!(
                                "questions[{i}].options must contain at least 2 non-empty choices"
                            ));
                        }
                        if !answer_item_matches_options(&q.answer_key, &q.options) {
                            return Err(format!(
                                "questions[{i}].answer_key '{}' does not match any option",
                                q.answer_key
                            ));
                        }
                    }
                    "multi_choice" => {
                        let valid_opts = q.options.iter().filter(|o| !o.trim().is_empty()).count();
                        if valid_opts < 2 {
                            return Err(format!(
                                "questions[{i}].options must contain at least 2 non-empty choices"
                            ));
                        }
                        let items =
                            crate::learning::grading::split_multi_items_for_options(&q.answer_key, &q.options);
                        if items.is_empty()
                            || items
                                .iter()
                                .any(|item| !answer_item_matches_options(item, &q.options))
                        {
                            return Err(format!(
                                "questions[{i}].answer_key '{}' contains invalid multi_choice selection",
                                q.answer_key
                            ));
                        }
                    }
                    "tf" => {
                        if !q.options.is_empty() {
                            let valid_opts = q.options.iter().filter(|o| !o.trim().is_empty()).count();
                            if valid_opts < 2 {
                                return Err(format!(
                                    "questions[{i}].options must contain at least 2 non-empty choices"
                                ));
                            }
                            if !answer_item_matches_options(&q.answer_key, &q.options)
                                && !is_tf_alias_str(&q.answer_key)
                            {
                                return Err(format!(
                                    "questions[{i}].answer_key '{}' does not match tf options",
                                    q.answer_key
                                ));
                            }
                        } else if !is_tf_alias_str(&q.answer_key) {
                            return Err(format!(
                                "questions[{i}].answer_key '{}' is not a valid true/false value",
                                q.answer_key
                            ));
                        }
                    }
                    "short_answer" | "calculation" | "proof"
                        if q.rubric.as_deref().is_none_or(|r| r.trim().is_empty()) =>
                    {
                        return Err(format!(
                            "questions[{i}].rubric is required for subjective kind '{norm_kind}'"
                        ));
                    }
                    _ => {}
                }
            }
            Ok(val)
        }
        Some("prereq_check_v1") => {
            let obj = val
                .as_object()
                .ok_or_else(|| "Schema 'prereq_check_v1' expects a JSON object".to_string())?;
            let has_array = ["prerequisites", "items", "gaps"]
                .iter()
                .any(|k| obj.get(*k).is_some_and(|v| v.is_array()));
            if !has_array {
                return Err(
                    "Schema 'prereq_check_v1' requires a 'prerequisites' (or 'items'/'gaps') array"
                        .to_string(),
                );
            }
            Ok(val)
        }
        Some("grade_result_v1") => {
            let obj = val
                .as_object()
                .ok_or_else(|| "Schema 'grade_result_v1' expects a JSON object".to_string())?;
            let has_correct = obj
                .get("is_correct")
                .or_else(|| obj.get("isCorrect"))
                .is_some_and(|v| v.is_boolean());
            if !has_correct {
                return Err("Schema 'grade_result_v1' requires boolean 'is_correct'".to_string());
            }
            let score = obj
                .get("score")
                .and_then(|v| v.as_f64())
                .ok_or_else(|| "Schema 'grade_result_v1' requires numeric 'score'".to_string())?;
            if !(0.0..=1.0).contains(&score) {
                return Err("Schema 'grade_result_v1' requires score between 0.0 and 1.0".to_string());
            }
            let has_feedback = obj
                .get("feedback")
                .is_some_and(|v| v.as_str().is_some());
            if !has_feedback {
                return Err("Schema 'grade_result_v1' requires string 'feedback'".to_string());
            }
            Ok(val)
        }
        Some("mistake_classification_v1") => {
            let obj = val
                .as_object()
                .ok_or_else(|| "Schema 'mistake_classification_v1' expects a JSON object".to_string())?;
            if let Some(arr) = obj.get("classifications").and_then(|v| v.as_array()) {
                if arr.is_empty() {
                    return Err("classifications array cannot be empty".to_string());
                }
                for (i, item) in arr.iter().enumerate() {
                    let et = item
                        .get("error_type")
                        .or_else(|| item.get("errorType"))
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| format!("classifications[{i}].error_type is required"))?;
                    if crate::learning::mistakes::normalize_error_type(et).is_none() {
                        return Err(format!("classifications[{i}].error_type '{et}' is invalid"));
                    }
                }
                return Ok(val);
            }
            let et = obj
                .get("error_type")
                .or_else(|| obj.get("errorType"))
                .and_then(|v| v.as_str())
                .ok_or_else(|| "Schema 'mistake_classification_v1' requires 'error_type'".to_string())?;
            if crate::learning::mistakes::normalize_error_type(et).is_none() {
                return Err(format!("Schema 'mistake_classification_v1' invalid error_type: {et}"));
            }
            Ok(val)
        }
        Some("flashcards_v1") => {
            let parsed: FlashcardsEnvelope = serde_json::from_value(val.clone())
                .map_err(|e| format!("Schema 'flashcards_v1' mismatch: {e}"))?;
            if parsed.flashcards.is_empty() {
                return Err("flashcards array cannot be empty".to_string());
            }
            for (i, card) in parsed.flashcards.iter().enumerate() {
                if card.front.trim().is_empty() {
                    return Err(format!("flashcards[{i}].front cannot be empty"));
                }
                if card.back.trim().is_empty() {
                    return Err(format!("flashcards[{i}].back cannot be empty"));
                }
            }
            Ok(val)
        }
        Some(other) => {
            if !val.is_object() && !val.is_array() {
                return Err(format!(
                    "Expected JSON object or array for schema '{other}'"
                ));
            }
            Ok(val)
        }
        None => Ok(val),
    }
}

fn answer_item_matches_options(raw_item: &str, options: &[String]) -> bool {
    let trimmed = raw_item.trim();
    if trimmed.is_empty() {
        return false;
    }
    let norm = trimmed.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
    if norm.len() == 1 {
        let ch = norm.chars().next().unwrap();
        if ch.is_ascii_alphabetic() {
            let idx = (ch.to_ascii_uppercase() as u8 - b'A') as usize;
            return options.get(idx).is_some_and(|o| !o.trim().is_empty());
        }
    }
    if let Some((letter, rest)) = strip_opt_prefix_for_val(trimmed) {
        let idx = (letter.to_ascii_uppercase() as u8 - b'A') as usize;
        if options.get(idx).is_some_and(|o| !o.trim().is_empty()) {
            return true;
        }
        if !rest.is_empty()
            && options.iter().any(|opt| {
                let o_norm = opt.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
                let o_rest = strip_opt_prefix_for_val(opt)
                    .map(|(_, r)| r.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase())
                    .unwrap_or_default();
                let r_norm = rest.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
                o_norm == r_norm || (!o_rest.is_empty() && o_rest == r_norm)
            })
        {
            return true;
        }
    }
    options.iter().any(|opt| {
        let o_norm = opt.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
        let o_rest = strip_opt_prefix_for_val(opt)
            .map(|(_, r)| r.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase())
            .unwrap_or_default();
        !o_norm.is_empty() && (o_norm == norm || (!o_rest.is_empty() && o_rest == norm))
    })
}

fn strip_opt_prefix_for_val(raw: &str) -> Option<(char, String)> {
    let trimmed = raw.trim();
    let mut chars = trimmed.chars();
    let first = chars.next()?;
    let sep = chars.next()?;
    if first.is_ascii_alphabetic() && matches!(sep, '.' | ')' | ':' | '、') {
        return Some((first.to_ascii_uppercase(), chars.as_str().trim().to_string()));
    }
    None
}

fn is_tf_alias_str(raw: &str) -> bool {
    let norm = raw.trim().to_ascii_lowercase();
    matches!(
        norm.as_str(),
        "true" | "t" | "yes" | "y" | "1" | "是" | "对" | "正确"
            | "false" | "f" | "no" | "n" | "0" | "否" | "错" | "错误"
    )
}
