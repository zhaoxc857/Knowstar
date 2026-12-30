//! Extra checks for newly generated practice sets only. Saved questions and
//! imported exams keep the grading and option formats in the original file.
mod choice;
pub(super) mod local;
mod signed;
pub(crate) use choice::conflicting_choice;
use serde_json::{Value, json};
use signed::binary_mismatch;

use super::types::normalize_question_kind;

pub(super) fn targets(ctx: &Value, step: &str) -> Option<Value> {
    let practice = match (ctx["skillId"].as_str()?, step) {
        ("ks.practice.generate", "generate") => true,
        ("ks.preview.diagnostic-quiz", "quiz") => false,
        _ => return None,
    };
    let mut out = ctx
        .get("adaptivePracticeTargets")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));
    if practice && ctx["practiceMatrix"].is_object() {
        out["count"] = ctx["count"].clone();
        if ctx["practiceMatrix"]["types"]
            .as_array()
            .is_some_and(|v| !v.is_empty())
            || ctx["practiceMatrix"]["weights"]["questionTypeWeights"]
                .as_object()
                .is_some_and(|v| !v.is_empty())
        {
            out["typeAllocation"] = ctx["typeAllocation"].clone();
        }
    }
    Some(out)
}

fn kind(q: &Value) -> Option<&'static str> {
    Some(match normalize_question_kind(q["kind"].as_str()?)? {
        "mcq" => "single_choice",
        other => other,
    })
}

pub(super) fn wrong_quota(targets: &Value, questions: &[Value]) -> bool {
    targets["typeAllocation"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|entry| {
            let n = questions.iter().filter(|q| kind(q) == kind(entry)).count();
            entry["count"].as_u64() != Some(n as u64)
        })
}

pub(super) fn suspect_answer(q: &Value) -> bool {
    let explanation = q["explanation"].as_str().unwrap_or_default().to_lowercase();
    if signed::bad_range(&explanation)
        || [
            "难道我算错",
            "选项里没有",
            "选项中没有正确",
            "没有正确选项",
            "重新算一下",
            "我算错了",
            "i made a mistake",
            "no correct option",
            "let me recalculate",
        ]
        .iter()
        .any(|s| explanation.contains(s))
    {
        return true;
    }
    let key = q["answer_key"]
        .as_str()
        .or_else(|| q["answerKey"].as_str())
        .unwrap_or_default()
        .trim();
    let selected = match kind(q) {
        Some("single_choice") if key.len() == 1 && key.as_bytes()[0].is_ascii_alphabetic() => {
            let reason = q["explanation"].as_str().unwrap_or_default();
            if conflicting_choice(key, reason, |i| q["options"][i].as_str()) {
                return true;
            }
            let idx = (key.as_bytes()[0].to_ascii_uppercase() - b'A') as usize;
            q["options"][idx].as_str().unwrap_or_default()
        }
        Some("single_choice" | "fill_blank") => key,
        _ => return false,
    };
    binary_mismatch(q["stem"].as_str().unwrap_or_default(), selected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn input() -> Value {
        json!({"skillId":"ks.practice.generate", "practiceMatrix":{"types":["single_choice"]},
            "count":4,"difficulty":"basic","typeAllocation":[{"kind":"single_choice","count":4}]})
    }

    #[test]
    fn manual_count_and_type_allocation_survive_without_learner_history() {
        let t = targets(&input(), "generate").unwrap();
        assert_eq!(t["count"], 4);
        let single = json!({"kind":"single_choice","difficulty":"basic","options":["-38","-36"],"stem":"机器码","answer_key":"A"});
        let mut two = single.clone();
        two["stem"] = json!("根据输出判断输入");
        let err = super::super::steps::validate_generated_questions(
            &json!({"questions":[single,two]}),
            &t,
        )
        .unwrap_err();
        assert!(err.contains("exactly 4"));
        assert!(wrong_quota(
            &t,
            &[
                single.clone(),
                single.clone(),
                single.clone(),
                json!({"kind":"multi_choice"})
            ]
        ));
        assert!(!wrong_quota(
            &t,
            &[single.clone(), single.clone(), single.clone(), single]
        ));
        assert!(targets(&input(), "ctx").is_none());
        assert!(
            targets(
                &json!({"skillId":"ks.practice.parse-exam","count":4}),
                "generate"
            )
            .is_none()
        );
        assert_eq!(targets(&json!({"skillId":"ks.practice.generate","count":5,"adaptivePracticeTargets":{"count":3}}),"generate").unwrap()["count"],3);
    }

    #[test]
    fn signed_conversion_rejects_an_impossible_choice_without_guessing_other_tasks() {
        let s = "已知某 8 位补码数为 11011010，将其转换为十进制真值的结果是（）";
        assert!(binary_mismatch(s, "-36"));
        assert!(!binary_mismatch(s, "−38"));
        assert!(binary_mismatch(
            "Convert the 8-bit two's complement number 11011010 to decimal.",
            "36"
        ));
        assert!(binary_mismatch(
            "已知 6 位补码 101110，十进制真值是多少？",
            "-19"
        ));
        assert!(!binary_mismatch(
            "8 位有符号补码 00001101 对应的十进制数？",
            "13"
        ));
        assert!(!binary_mismatch(
            "把 8 位反码 11011010 转换为十进制。",
            "-37"
        ));
        assert!(!binary_mismatch(
            "8 位补码 11011010 和 00000010 相加得到的十进制结果？",
            "-36"
        ));
        assert!(!binary_mismatch(
            "将补码 11011010 加 2，对应的十进制值？",
            "-36"
        ));
        assert!(!binary_mismatch(
            "读取 8 位补码 11011010 的符号位，它表示负数吗？",
            "1"
        ));
    }

    #[test]
    fn validates_choice_against_key_and_rejects_unfinished_drafts() {
        let mut q = json!({"kind":"single_choice","stem":"8 位补码 11011010 的十进制真值为多少？",
            "options":["-38","-36"],"answer_key":"B","explanation":"从无符号值减 256。"});
        assert!(suspect_answer(&q));
        q["answer_key"] = json!("A");
        assert!(!suspect_answer(&q));
        q["explanation"] = json!("得到 -38。选项里没有 -38。难道我算错了？");
        assert!(suspect_answer(&q));
        q["explanation"] = json!("用 $218 - 256 = -38$。");
        assert!(!suspect_answer(&q));
        q["answer_key"] = json!("-36");
        assert!(suspect_answer(&q));
    }

    #[test]
    fn reject_unambiguous_signed_arithmetic_errors_and_incorrect_range_formula() {
        let bad = |stem: &str, key: &str, reason: &str| {
            suspect_answer(&json!({
                "kind":"single_choice","stem":stem,"answer_key":key,"explanation":reason
            }))
        };
        let simple = "计算8位有符号二进制补码下的 3 - 5，结果是多少？";
        assert!(bad(simple, "11111100", "得到 11111100。"));
        assert!(!bad(simple, "11111110", "和为 -2。"));
        assert!(!bad(simple, "-2", ""));
        let pair = "已知8位补码数 A = 11111010，B = 00000100，求 A + B 对应的十进制真值。";
        assert!(bad(pair, "-10", "该结果对应的真值为 -2。"));
        assert!(!bad(pair, "-2", ""));
        let reverse = "已知十进制数 -18，若将其转换为 8 位二进制补码表示，该编码结果是什么？";
        assert!(bad(reverse, "10010010", ""));
        assert!(!bad(reverse, "11101110", ""));
        let min = "8位有符号二进制数采用补码表示时，能表示的最小整数是？";
        assert!(bad(
            min,
            "-128",
            "n位补码中，正数最大为011...1 (2^n-1)，负数最小为100...0。"
        ));
        assert!(!bad(min, "-128", r"n 位补码最大正数为 $2^{n-1}-1$。"));
        assert!(!bad(min, "-128", "无符号数最大为2^n-1。"));
        assert!(!bad("8 位补码 127 + 1 发生溢出吗？", "1", ""));
        assert!(!bad("表示数值范围 -18 到 18 需要多少位补码？", "6", ""));
        assert!(!bad(
            "把 8 位补码 11011010 转换为十进制后取绝对值。",
            "38",
            ""
        ));
    }
}
