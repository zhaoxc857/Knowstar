//! Local multiple choice is optional. Keep the explanation and the page's
//! lesson separate so that an unsupported exercise cannot erase a good lesson.
use crate::skills::executor::review::compose::{Group, safe};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashSet, sync::LazyLock};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Quiz {
    anchor: Anchor,
    stem: String,
    correct: String,
    wrong1: String,
    wrong2: String,
    wrong3: String,
    explanation: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Anchor {
    fact_id: String,
    quote: String,
}

fn compact(s: &str) -> String {
    s.replace(['−', '－'], "-")
        .replace('＋', "+")
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '$')
        .collect()
}

fn bad_width(stem: &str, correct: &str) -> bool {
    static WIDTH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|[^0-9])([1-9][0-9]?)\s*(?:位(?:二进制|有符号|无符号|补码|反码|原码)|[- ]?bits?\b)").unwrap()
    });
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b[01]{4,}\b").unwrap());
    let widths = WIDTH
        .captures_iter(stem)
        .filter_map(|c| c[1].parse::<usize>().ok())
        .collect::<HashSet<_>>();
    if widths.len() != 1 {
        return false;
    }
    let width = *widths.iter().next().unwrap();
    [stem, correct]
        .iter()
        .any(|s| WORD.find_iter(s).any(|w| w.len() != width))
}

fn contains_answer(quote: &str, correct: &str) -> bool {
    let a = compact(correct);
    if a.is_empty() {
        return false;
    }
    let src = compact(quote);
    let number = a
        .trim_start_matches(['+', '-'])
        .starts_with(|c: char| c.is_ascii_digit());
    src.match_indices(&a).any(|(start, _)| {
        if !number {
            return true;
        }
        let left = src[..start].chars().next_back();
        let right = src[start + a.len()..].chars().next();
        !left.is_some_and(|c| c.is_ascii_alphanumeric() || ".+-^_/{".contains(c))
            && !right.is_some_and(|c| c.is_ascii_alphanumeric() || ".^_/".contains(c))
    })
}

fn expects_bits(stem: &str, answer: &str) -> bool {
    static BITS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[01]{4,}").unwrap());
    BITS.is_match(stem)
        && [
            "求其",
            "对应的",
            "表示为",
            "二进制结果",
            "bit representation",
        ]
        .iter()
        .any(|s| stem.contains(s))
        && [
            "补码",
            "反码",
            "原码",
            "二进制",
            "binary",
            "bit representation",
        ]
        .iter()
        .any(|s| stem.contains(s))
        && !BITS.is_match(answer)
        && ![
            "操作",
            "方法",
            "如何",
            "需要",
            "步骤",
            "十进制",
            "规则",
            "过程",
            "运算",
        ]
        .iter()
        .any(|s| stem.contains(s))
}

// Reject a literal key that is a counterexample or a different kind of
// answer. Never try to fix the key by guessing which distractor was intended.
fn ambiguous(stem: &str, answer: &str, quote: &str) -> bool {
    static REVERSE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)不属于|不包括|不包含|不正确|错误的是|错误的说法|除了.+以外|[上该此]图|上述|本题|该(?:同步|异步|时序|组合)?电路|\b(?:except|which .* (?:not|incorrect|false))\b").unwrap()
    });
    static WRONG_KIND: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"取决于|保持|流入|流出|为[01]|等于|决定|依赖|应用广泛|表示|只有|需要|不能|可以")
            .unwrap()
    });
    REVERSE.is_match(stem)
        || (["哪种类型", "哪一类", "何种类型"]
            .iter()
            .any(|w| stem.contains(w))
            && WRONG_KIND.is_match(answer))
        || quote.split_once(answer).is_some_and(|(left, _)| {
            [
                "不再是",
                "不是",
                "而非",
                "并非",
                "不属于",
                "不包括",
                "不等于",
                "不能选用",
                "不可使用",
                "不得采用",
            ]
            .iter()
            .any(|n| left.ends_with(n))
        })
}

fn meta(text: &str) -> bool {
    static META: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|[^a-z0-9])f[0-9]+(?:$|[^a-z0-9])|quizSources|factId|wrong[1-3]|题干|正确选项|错误选项|选项中|根据提示|原样摘|原文中未|以上都|以上皆|以上各|all of the above|none of the above").unwrap()
    });
    META.is_match(text)
}

pub(super) fn verified(
    id: &str,
    claim: &str,
    quote: &str,
    stem: String,
    choices: [String; 4],
    explanation: String,
) -> Option<Value> {
    let [correct, wrong1, wrong2, wrong3] = choices;
    check_quiz(
        Quiz {
            anchor: Anchor {
                fact_id: id.to_owned(),
                quote: quote.to_owned(),
            },
            stem,
            correct,
            wrong1,
            wrong2,
            wrong3,
            explanation,
        },
        claim,
    )
}

fn check_quiz(mut q: Quiz, claim: &str) -> Option<Value> {
    // One quotation can cross a line or text-box boundary. Normalize only
    // whitespace, never a missing term, exponent, negation or bracket.
    q.anchor.quote = q
        .anchor
        .quote
        .replace(r"\n", " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    static SOURCE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:根据|依据|按照|由|according to|based on)\s*f[0-9]+[，,：: ]+").unwrap()
    });
    q.explanation = SOURCE.replace(q.explanation.trim(), "").into_owned();
    let quote = compact(&q.anchor.quote);
    let answer = compact(&q.correct);
    let stem = q.stem.trim();
    static FIGURE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)如图|[上下该此附右左]图|图\s*[(（]?[a-z0-9]|图中|[上下该此附]表|所示(?:电路|波形)|\b(?:figure|fig\.|diagram above|table below)\b").unwrap()
    });
    if !(5..=160).contains(&quote.chars().count())
        || FIGURE.is_match(stem)
        || ambiguous(stem, &answer, &quote)
        || meta(stem)
        || meta(&q.explanation)
        || !compact(claim).contains(&quote)
        || answer.is_empty()
        || !contains_answer(&quote, &answer)
        || expects_bits(stem, &answer)
        || (answer.chars().count() >= 2 && contains_answer(stem, &answer))
        || stem.chars().count() < 8
        || bad_width(stem, &q.correct)
        || safe(stem, true).is_err()
        || safe(&q.anchor.quote, true).is_err()
        || safe(&q.explanation, false).is_err()
        || q.explanation.contains("需核对")
        || super::quality::check(claim, &q.explanation, false) != q.explanation
    {
        return None;
    }
    static LETTER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:选项|答案(?:是|为)?|option|choice)\s*[A-D1-4]|(?:^|\s)[A-D][.、]\s")
            .unwrap()
    });
    if LETTER.is_match(stem) || LETTER.is_match(&q.explanation) {
        return None;
    }
    let mut choices = [q.correct, q.wrong1, q.wrong2, q.wrong3];
    let mut seen = HashSet::new();
    for option in &choices {
        if safe(option, true).is_err()
            || LETTER.is_match(option)
            || !seen.insert(compact(option).to_lowercase())
        {
            return None;
        }
    }
    // Vary the position without letting the model assign its own answer key.
    // Replay of an accepted request must reproduce exactly the same ordering.
    let index = stem
        .bytes()
        .fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b))) as usize
        % 4;
    choices.swap(0, index);
    let letters = ["A", "B", "C", "D"];
    let options = letters
        .iter()
        .zip(&choices)
        .map(|(letter, option)| format!("{letter}. {}", option.trim()))
        .collect::<Vec<_>>();
    Some(json!({
        "factId": q.anchor.fact_id, "kind": "single_choice", "difficulty": "basic",
        "stem": stem, "options": options, "answer_key": letters[index],
        "rubric": null, "explanation": format!("{}\n\n“{}”", q.explanation.trim(), q.anchor.quote.trim())
    }))
}

/// The model chooses a source ID, never a quotation. Derive the identical
/// excerpt for quoting the job, constraining the request and binding its key.
pub(super) fn statement(claim: &str) -> Option<String> {
    static SKIP: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)@|https?://|P\s*AGE\s*\d|I\s*NNOVATION|[{}<>\x60#|$=]|(?:[01]\s*){6}|教师|老师|博士|参考教材|教学|评分|目录|作业|实验报告|课内|自学|毕业|考核|出勤|考勤|课程目标|学习要求|学习方法|学习建议|上课|平时成绩|授课|指标点|^例\s*\d|^图\s*\d|^表\s*\d|syllabus|lecturer|homework|textbook|copyright|as shown").unwrap()
    });
    static DEPENDS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:[是而故但则使由]|通[，,]|有效（|特点[：:]|缺点是|优点是|工作状态反转|考虑到实际|该|本题|此时|这个|这种|它|上述|前述|可见|显然|其中|此电路|因此|于是|所以|对于该|当该|由此|this (?:circuit|figure|table)|it )|[上下该此附右左]图|[上下该此附]表|[上下]页|如图|图中|表中|如下|所示|见图|见表|划时代|应用最广泛|【例|[前后]序介绍|条件\s*[(（]\s*\d|[↑↓]|本节|本章|关键在于|本课程|我们|同学|请大家|第\s*\d+\s*[页章]|^(?:\d+[.)、]\s*)?\d+\.\d+").unwrap()
    });
    static RULE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)是|称|表示|只有|定义|采用|用于|规则|状态|可以|等效|使得|取决于|不能|相当|工作在|属于|要求|当.+时|为基础|叫做|简称|条件|必须|\b(?:is|are|can|means|if|when|uses|called|operates)\b").unwrap()
    });
    static DANGLING: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:电|的[\p{Han}]{1,3}(?:值|数|率)|(?:只|仅)有\s*\d+\s*[个位种]|经[\p{Han}\d]级|如下|如下图|包括|可以|存在|取决于|根据)$").unwrap()
    });
    static PRIORITY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)是指|称为|定义为|称作|叫做|简称|工作在|为基础|取决于|当.+时|只有.+才|\b(?:is called|is defined|means|when|only if)\b").unwrap()
    });

    // A single newline often splits a word. A paragraph break, bullet or
    // heading starts a new text box. Never manufacture a quote by skipping
    // a label, punctuation or intervening content inside a statement.
    let mut joined = String::new();
    for raw in claim.lines() {
        let line = raw.trim();
        let stripped = line.trim_start_matches(['#', '⚫', '●', '•', ' ']);
        if line.is_empty() || SKIP.is_match(stripped) {
            joined.push('\n');
            continue;
        }
        if line.starts_with('#') && !joined.is_empty() && !joined.ends_with('\n') {
            // A run of PDF lines marked as headings may wrap mid-word.
            // Leave the intervening '#' so neither fragment is a candidate.
            joined.push('#');
        } else if line != stripped {
            joined.push('\n');
        } else if !joined.is_empty() && !joined.ends_with('\n') {
            joined.push(' ');
        }
        joined.push_str(stripped);
    }
    joined
        .split(['。', '；', '\n', ';'])
        .map(|s| s.trim().trim_end_matches('.').trim())
        .filter(|s| {
            (10..=140).contains(&s.chars().count())
                && !s.ends_with([
                    '，', ',', '、', '：', ':', '？', '?', '…', '的', '是', '和', '或', '与', '为',
                    '及', '由', '对', '把', '将', '在', '从', '而', '使',
                ])
                && !DANGLING.is_match(s)
                && !DEPENDS.is_match(s)
                && !SKIP.is_match(s)
                && s.matches('（').count() == s.matches('）').count()
                && s.matches('(').count() == s.matches(')').count()
                && s.matches('“').count() == s.matches('”').count()
                && RULE.is_match(s)
                && s.chars().filter(|c| c.is_alphabetic()).count() >= 7
                && safe(s, true).is_ok()
        })
        .min_by_key(|s| (!PRIORITY.is_match(s), s.chars().count().abs_diff(36)))
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
}

// Keep every condition in the source. The model nominates a concept and
// distractors, but never gets to rewrite the premise, unit or direction.
fn mask(quote: &str, data: &Value) -> Option<String> {
    static WEAK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:属于|根据|可以|一个|能够|不能|只有|存在|就是|必须|具有|没有|一般|通常|要求|可用|使用|采用|这样|相应|最.+|因为|所以|当.+时|十分|某一|所有|每个|出现|需要|取决于|较为|通过|看到|不同|相同|全部|进行|如何|包括|使得|因此|常用|称为|工作在|应该|应当|只能|而是|输出为|输入为|之一|常见|简单|重要|完全|直接|得到|作为|用于|特殊|性能|某个|使其)$").unwrap()
    });
    let term = data["correct"].as_str()?.trim();
    let key = compact(term);
    let len = key.chars().count();
    if !(2..=24).contains(&len)
        || !key.chars().any(char::is_alphabetic)
        || key.contains([
            '，', ',', '：', ':', '、', '。', '（', '）', '(', ')', '…', '？', '?',
        ])
        || key.ends_with([
            '的', '与', '和', '或', '是', '为', '在', '及', '将', '成', '把',
        ])
        || [
            "是",
            "不超过",
            "不少于",
            "不低于",
            "不高于",
            "大于",
            "小于",
            "必须",
            "取决于",
            "仅在",
            "从左",
            "从右",
            "多经过",
            "得到",
            "只有",
            "先将",
            "能否",
            "是否",
        ]
        .iter()
        .any(|p| key.starts_with(p))
        || WEAK.is_match(&key)
        || compact(quote).matches(&key).count() != 1
        || compact(quote).chars().count() < len + 6
    {
        return None;
    }
    let (left, right) = quote.split_once(term)?;
    let ascii = |c: char| c.is_ascii_alphanumeric() || c == '_';
    if (term.starts_with(ascii) && left.ends_with(ascii))
        || (term.ends_with(ascii) && right.starts_with(ascii))
        || right.starts_with([
            '层', '器', '门', '管', '极', '码', '端', '式', '型', '法', '值', '态', '区', '率',
        ])
        || left.ends_with(['最', '每', '令'])
    {
        return None;
    }
    // When the blank is a quantity rather than a term, require identical
    // units and distinct values. In particular 100 μA and 0.1 mA must
    // never be offered as different answers.
    static QUANTITY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^([0-9]+(?:\.[0-9]+)?)([a-zA-ZμµΩ%°]+)$").unwrap());
    if let Some(c) = QUANTITY.captures(&key) {
        let mut seen = vec![c[1].parse::<f64>().ok()?];
        for name in ["wrong1", "wrong2", "wrong3"] {
            let other = compact(data[name].as_str()?);
            let parts = QUANTITY.captures(&other)?;
            let value = parts[1].parse::<f64>().ok()?;
            if parts[2] != c[2] || seen.contains(&value) {
                return None;
            }
            seen.push(value);
        }
    }
    let longest = (len * 2 + 2).min(32);
    for field in ["wrong1", "wrong2", "wrong3"] {
        let option = compact(data[field].as_str()?);
        if !(len.div_ceil(3)..=longest).contains(&option.chars().count())
            || !option.chars().any(char::is_alphabetic)
            || option.contains(['，', ',', '：', ':', '、', '。', '…', '？', '?'])
            || option.contains(&key) && option.contains(['或', '和', '与'])
            || meta(&option)
        {
            return None;
        }
    }
    let blank = if quote
        .chars()
        .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
    {
        "（　　）"
    } else {
        "[…]"
    };
    Some(format!("{left}{blank}{right}"))
}

fn from_selection(id: &str, claim: &str, data: &Value) -> Option<Value> {
    if data["anchor"].as_str()? != id || id == "skip" {
        return None;
    }
    let mut bound = data.clone();
    let quote = statement(claim)?;
    bound["stem"] = Value::String(mask(&quote, data)?);
    bound["anchor"] = json!({"factId":id,"quote":quote});
    check_quiz(serde_json::from_value(bound).ok()?, claim)
}

pub(super) fn check(groups: &[Group], data: &Value) -> Option<Value> {
    let id = data["anchor"].as_str()?;
    let fact = groups
        .iter()
        .flat_map(|g| &g.facts)
        .find(|f| f.fact_id == id)?;
    from_selection(id, &fact.claim, data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_the_continuation_of_a_wrapped_rule_and_drop_dependent_fragments() {
        let rule = "只有收到有效信号的器件才能进入新状态，而没有收到信号\n的器件保持原状态不变。";
        assert_eq!(
            statement(rule),
            Some(rule.trim_end_matches('。').replace('\n', " "))
        );
        let en = "A bridge can forward Ethernet frames across\ntwo separate network segments.";
        assert_eq!(
            statement(en),
            Some(en.trim_end_matches('.').replace('\n', " "))
        );
        for s in [
            "该电路是一个具有八个状态的同步计数器",
            "毕业指标的考核要求是积极参加课堂讨论",
            "由上图可以看出两个输出信号始终相反",
            "此时有些触发器将保持原来的",
            "词语只是列出定义而没有具体指向，如下所示",
        ] {
            assert_eq!(statement(s), None, "{s}");
        }
    }

    #[test]
    fn restore_the_source_without_relying_on_a_model_paraphrase() {
        let claim = "透明网桥工作在数据链路层，可以根据目的地址转发帧。";
        let data = json!({"anchor":"f12","correct":"数据链路层","wrong1":"物理层",
            "wrong2":"网络层","wrong3":"传输层","explanation":"网桥根据帧头的目的地址决定是否转发。"});
        let result = from_selection("f12", claim, &data).unwrap();
        let stem = result["stem"].as_str().unwrap();
        assert!(!stem.contains("数据链路层"));
        assert!(stem.contains("透明网桥工作在") && stem.contains("可以根据目的地址转发帧"));
        for (k, v) in [
            ("wrong3", "物理 层"),
            ("correct", "链路"),
            ("correct", "可以"),
            ("wrong2", "以上都是"),
            ("wrong2", "数据链路层或网络层"),
            ("explanation", "根据原文 f12 的总结部分，可以确认该项。"),
        ] {
            let mut bad = data.clone();
            bad[k] = json!(v);
            assert!(from_selection("f12", claim, &bad).is_none(), "{k} {v}");
        }
        let mut duplicate = data;
        duplicate["correct"] = json!("网桥");
        assert!(from_selection("f12", "透明网桥与源路由网桥都是转发设备。", &duplicate).is_none());
    }

    #[test]
    fn reject_reversed_and_underspecified_questions_with_literal_evidence() {
        for (stem, answer, quote) in [
            (
                "下列哪一项不属于常见信号？",
                "脉冲信号",
                "常见信号包括脉冲信号",
            ),
            (
                "输出是哪种信号形式？",
                "电位信号",
                "输出不再是电位信号，而是脉冲信号",
            ),
            (
                "该同步电路的有效工作循环包含多少个状态？",
                "7",
                "状态表说明电路有 7 个状态构成循环",
            ),
            (
                "哪种类型的器件是由输出信号驱动的？",
                "取决于输出信号",
                "开关状态取决于输出信号",
            ),
        ] {
            let mut q = candidate();
            q.stem = stem.into();
            q.correct = answer.into();
            q.anchor.quote = quote.into();
            assert!(check_quiz(q, quote).is_none(), "{stem}");
        }
    }

    #[test]
    fn decline_clipped_context_quantifiers_and_dimensions() {
        for claim in [
            "是控制模拟信号传输的一种电子开关，开关的通断由信号控制",
            "工作状态反转，数据从右传送到左",
            "当信号满足要求时，可在输出端接一个小的滤波电\n\n容 C_{L}",
            "通，从触发器保持原状态，输出不变",
            "有效（但注意不能同时为零），其余时间应为一",
            "## 比较器的特点是速度快，只需经过两级的延迟\n## 就可得到输出",
        ] {
            assert_eq!(statement(claim), None, "{claim}");
        }
        let mut q = json!({"correct":"100μA","wrong1":"10μA","wrong2":"0.7V","wrong3":"1GHz"});
        let fact = "反向电流增加到 100μA 时对应的电压称为反向击穿电压";
        assert!(mask(fact, &q).is_none());
        q["wrong2"] = json!("150μA");
        q["wrong3"] = json!("200μA");
        assert!(mask(fact, &q).is_some());
        q["wrong1"] = json!("0.1mA");
        assert!(mask(fact, &q).is_none());
        let vague = json!({"correct":"不超过五个","wrong1":"任意多个","wrong2":"恰好四个","wrong3":"六个或更多"});
        assert!(
            mask(
                "当输入变量不超过五个时，采用卡诺图法来化简逻辑代数非常简便",
                &vague
            )
            .is_none()
        );
    }

    #[test]
    fn do_not_demand_a_rewritten_stem_in_the_term_selection_schema() {
        let schema = super::super::response_schema(&["f1"], &["f1"]);
        assert!(
            schema["properties"]["quiz"]["properties"]
                .get("stem")
                .is_none()
        );
    }

    fn candidate() -> Quiz {
        Quiz {
            anchor: Anchor {
                fact_id: "f1".into(),
                quote: "网桥工作在数据链路层".into(),
            },
            stem: "交换机进行以太网帧转发时使用的网桥功能属于哪一层？".into(),
            correct: "数据链路层".into(),
            wrong1: "物理层".into(),
            wrong2: "网络层".into(),
            wrong3: "传输层".into(),
            explanation: "网桥按帧头的目的 MAC 地址转发。".into(),
        }
    }

    #[test]
    fn select_complete_source_statements_without_page_furniture() {
        let text = "## 第三章 交换与转发\n授课教师 张老师 电子系\n透明网桥工作在数据链路层，\n可以根据地址转发数据帧。\n数字系统设计 P AGE 11";
        assert_eq!(
            statement(text).as_deref(),
            Some("透明网桥工作在数据链路层， 可以根据地址转发数据帧")
        );
        assert_eq!(
            statement(
                "## 课程简介\n李老师 li@example.org\nA B C D 1 1 0\n目录和教学要求及参考教材"
            ),
            None
        );
        assert_eq!(statement("本页只有标题\n当某个输入端连接电源时，"), None);
        assert_eq!(
            statement("A transparent bridge operates at the data link layer.").as_deref(),
            Some("A transparent bridge operates at the data link layer")
        );
    }

    #[test]
    fn bind_quiz_to_preselected_evidence_and_reject_unavailable_anchors() {
        let claim = "透明网桥工作在数据链路层。";
        let mut data = json!({"anchor":"f12","stem":"网桥处理以太网帧时属于哪一层？",
            "correct":"数据链路层","wrong1":"网络层","wrong2":"物理层","wrong3":"传输层",
            "explanation":"网桥按数据帧的目的地址转发。"});
        let result = from_selection("f12", claim, &data).unwrap();
        assert_eq!(result["factId"], "f12");
        assert!(
            result["explanation"]
                .as_str()
                .unwrap()
                .contains("透明网桥工作在数据链路层")
        );
        for bad in [
            json!("skip"),
            json!("f1"),
            json!({"factId":"f12","quote":"编造的引用"}),
        ] {
            data["anchor"] = bad;
            assert!(from_selection("f12", claim, &data).is_none());
        }
    }

    #[test]
    fn distinct_grounded_options_follow_the_computed_key() {
        let claim = "透明网桥工作在数据链路层。";
        let answer = check_quiz(candidate(), claim).unwrap();
        let key = answer["answer_key"].as_str().unwrap();
        assert_eq!(
            answer["options"][(key.as_bytes()[0] - b'A') as usize],
            format!("{key}. 数据链路层")
        );
        assert_eq!(answer, check_quiz(candidate(), claim).unwrap());
        assert!(check_quiz(candidate(), "网桥工作在网络层。").is_none());
        let mut dup = candidate();
        dup.wrong1 = "数 据链路层".into();
        assert!(check_quiz(dup, claim).is_none());
        let mut wrong = candidate();
        wrong.correct = "物理层".into();
        assert!(check_quiz(wrong, claim).is_none());
        let mut leak = candidate();
        leak.stem.push_str("答案为A");
        assert!(check_quiz(leak, claim).is_none());
        for prompt in [
            "图 c 中的网桥工作于哪一层？",
            "What layer is used in Figure 5?",
        ] {
            let mut ambiguous = candidate();
            ambiguous.stem = prompt.into();
            assert!(check_quiz(ambiguous, claim).is_none());
        }
    }

    #[test]
    fn multiline_evidence_matches_without_erasing_operators_or_exponents() {
        let mut q = candidate();
        q.anchor.quote = "由公式得\n1 0 1 1 1 0".to_string();
        q.correct = "101110".to_string();
        q.wrong1 = "101101".to_string();
        q.wrong2 = "110010".to_string();
        q.wrong3 = "010010".to_string();
        q.stem = "求十进制 -18 的 6 位补码。".to_string();
        q.explanation = "根据 f12，反码加 1 即可。".to_string();
        let valid = check_quiz(q, "由公式得 101110。").unwrap();
        assert!(!valid["explanation"].as_str().unwrap().contains("f12"));
        assert_ne!(compact("A*B"), compact("AB"));
        assert_ne!(compact("2^k"), compact("2k"));
        assert_ne!(compact("-2.93 V"), compact("2.93 V"));
    }

    #[test]
    fn rejects_unsupported_numeric_answers_and_mismatched_response_types() {
        for (quote, answer) in [
            ("输入为 1234，输出为 -3.8 V", "3.8 V"),
            ("除法结果为 1.45", "1"),
            ("小于 2^8 的整数", "8"),
            ("取值 110010", "10"),
            ("M = 2^k", "2"),
        ] {
            assert!(!contains_answer(quote, answer), "{quote}: {answer}");
        }
        for (quote, answer) in [
            ("最后得到10−6−1=3", "3"),
            ("范围为 1 到 5", "5"),
            ("结果为 2.93V", "2.93 V"),
            ("公式 M = 2k", "M=2k"),
            ("编码为 1 0 1 1 1 0", "101110"),
        ] {
            assert!(contains_answer(quote, answer), "{quote}: {answer}");
        }
        let mut q = candidate();
        q.stem = "已知一个负数的二进制反码为 101101，求其对应的补码表示形式。".into();
        q.anchor.quote = "负数的补码是其反码加 1".into();
        q.correct = "反码加 1".into();
        assert!(check_quiz(q, "负数的补码是其反码加 1").is_none());
    }

    #[test]
    fn a_six_bit_number_cannot_be_labeled_as_an_eight_bit_answer() {
        assert!(bad_width("求 -18 的 8 位补码", "101110"));
        assert!(bad_width("已知 8 位二进制表示为 010010", "11101110"));
        assert!(!bad_width("求 -18 的 8 位补码", "11101110"));
        assert!(!bad_width("求 -18 的 6 位补码", "101110"));
        assert!(bad_width("Find the 8-bit representation", "10001"));
    }
}
