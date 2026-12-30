//! Compare the notation of an excerpt with its explanation before release.

use crate::skills::executor::review::compose::safe;
use regex::Regex;
use std::sync::LazyLock;

static EQUATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?:[A-Za-zΑ-ω](?:_\{[A-Za-z0-9+\-−]{1,12}\}|_[A-Za-z0-9]|[′'])?[ \t]*)?=[ \t]*[A-Za-z0-9Α-ω\\_{}().^+*/=×−≈⊕⨁⊙·\- \t]{1,160}"
).unwrap()
});

fn trim_equation(raw: &str) -> &str {
    static PROSE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)[ \t]+(?:is|in|at|as|if|and|or|for|of|to|on|has|when|with|where|which|the|that|means|then|so|can|does|will|gives|from|by|using|under|[a-z]{5,})\b").unwrap()
    });
    PROSE
        .find(raw)
        .map_or(raw, |m| &raw[..m.start()])
        .trim_end_matches([' ', '.', '\t'])
}

fn normalized(text: &str) -> String {
    text.replace(['−', '－', '–'], "-")
        .replace(r"\bar{", r"\overline{")
        .replace(r"\left", "")
        .replace(r"\right", "")
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '$' | '_' | '{' | '}'))
        .collect()
}

pub(in crate::tasks::review) fn equations(claim: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for m in EQUATION.find_iter(claim) {
        let eq = trim_equation(m.as_str()).trim_start();
        if eq.chars().count() < 4
            || eq.contains("==")
            || eq.matches('{').count() != eq.matches('}').count()
            || eq.matches('(').count() != eq.matches(')').count()
            || safe(eq, true).is_err()
            || out.contains(&eq)
        {
            continue;
        }
        out.push(eq);
        if out.len() >= 12 {
            break;
        }
    }
    out
}

fn assignment(text: &str, lhs: &str, value: &str, prose: bool) -> bool {
    let matches = |tail: &str| {
        tail.strip_prefix(value).is_some_and(|end| {
            !end.starts_with(|c: char| c.is_ascii_alphanumeric() || "·+-*/^=⊕⨁\\×′'(".contains(c))
        })
    };
    text.match_indices(lhs).any(|(offset, _)| {
        let prefix = &text[..offset];
        if prefix.ends_with(|c: char| c.is_ascii_alphanumeric() || c == '\\') {
            return false;
        }
        let right = &text[offset + lhs.len()..];
        right.strip_prefix('=').is_some_and(matches)
            || (prose
                && (right.starts_with('点') || prefix.ends_with('点'))
                && right.char_indices().take(17).any(|(i, c)| {
                    matches!(c, '即' | '为' | '是') && matches(&right[i + c.len_utf8()..])
                }))
    })
}

fn conflict(eq: &str, text: &str, source: &str) -> bool {
    static PRODUCT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^([1-9][0-9]{0,2})([a-zA-Z])$").unwrap());
    static SUM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^([A-Za-z0-9]+)-\(([A-Za-z0-9]+)([+-])([0-9A-Za-z]+)\)$").unwrap()
    });
    static POSITIVE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[0-9]+\.[0-9]+[A-Za-z]{1,4}$").unwrap());
    let Some((lhs, rhs)) = eq.split_once('=') else {
        return false;
    };
    let changed = |wrong: &str| text.contains(wrong) && !source.contains(wrong);
    if let Some(c) = PRODUCT.captures(rhs) {
        let power = format!("{}^{}", &c[1], &c[2]);
        if changed(&power)
            && (text.contains(&format!("{lhs}={power}")) || text.contains(&format!("为{power}")))
        {
            return true;
        }
    }
    if let Some(c) = SUM.captures(rhs)
        && changed(&format!("{}-{}{}{}", &c[1], &c[2], &c[3], &c[4]))
    {
        return true;
    }
    // Compare complete assignments, not substrings. In particular S=Q
    // does not match MS=Q or S=Q1. A leading term of an XOR is not the
    // entire result unless the sentence explicitly substitutes a value.
    let conditional = [
        "代入另一",
        "取值",
        "为零时",
        "为0时",
        "假设",
        "若令",
        "when",
        "assuming",
        "provided",
    ]
    .iter()
    .any(|w| text.contains(w));
    if !conditional && !lhs.is_empty() && !rhs.contains('=') {
        let contradicts = |value: &str| {
            !value.is_empty()
                && !assignment(source, lhs, value, false)
                && assignment(text, lhs, value, true)
        };
        let omitted = rhs.replace(r"\overline", "");
        if omitted != rhs
            && (contradicts(&omitted)
                || (rhs.starts_with(r"\overline")
                    && omitted
                        .split_once('^')
                        .is_some_and(|(base, _)| contradicts(base))))
        {
            return true;
        }
        if let Some((first, other)) = rhs.split_once(['⊕', '⨁'])
            && !other.is_empty()
            && contradicts(first)
        {
            return true;
        }
    }
    let result = rhs.rsplit('=').next().unwrap_or(rhs);
    POSITIVE.is_match(result) && changed(&format!("-{result}"))
}

/// Only replace an unambiguous contradiction with the exact source formula.
/// Never generate a new equation or try to solve a damaged expression.
pub(super) fn check(claim: &str, body: &str, english: bool) -> String {
    let eqs = equations(claim);
    if eqs.is_empty() {
        return body.to_owned();
    }
    let source = normalized(claim);
    let mut out = String::new();
    let mut replaced = std::collections::HashSet::new();
    for sentence in body.split_inclusive(['。', '！', '？', '\n']) {
        let text = normalized(sentence);
        let wrong = eqs
            .iter()
            .filter(|eq| conflict(&normalized(eq), &text, &source))
            .collect::<Vec<_>>();
        if wrong.is_empty() {
            out.push_str(sentence);
            continue;
        }
        if let [eq] = wrong.as_slice()
            && eq.contains(['⊕', '⨁'])
            && let Some((before, tail)) = sentence.split_once('$')
            && let Some((inside, after)) = tail.split_once('$')
            && !after.contains('$')
            && conflict(&normalized(eq), &normalized(inside), &source)
        {
            // Retain a worked binary sequence only where it is actually
            // printed on this page. A different result needs a fresh check.
            static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9]+").unwrap());
            let values = WORD
                .find_iter(after)
                .map(|m| m.as_str())
                .collect::<Vec<_>>();
            if values.iter().any(|s| s.len() >= 3)
                && values
                    .iter()
                    .all(|s| s.bytes().all(|b| matches!(b, b'0' | b'1')) && source.contains(s))
            {
                out.push_str(&format!("{before}${eq}${after}"));
                continue;
            }
        }
        for eq in wrong {
            if !replaced.insert(*eq) {
                continue;
            }
            let formula = eq.trim_start_matches('=').trim();
            if english {
                out.push_str(&format!("The source gives ${formula}$. "));
            } else {
                out.push_str(&format!("原页公式为 ${formula}$。"));
            }
        }
        if sentence.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

// Some small models return correct inline TeX without math delimiters.
// Wrap only complete, isolated equations. Never rewrite code, fenced math,
// or existing spans. The caller validates the original and final strings.
pub(super) fn present(body: &str) -> String {
    if !body.contains('=')
        || !body.contains(['\\', '^', '_'])
        || body.contains(['\u{60}'])
        || body.contains("$$")
        || !body.matches('$').count().is_multiple_of(2)
    {
        return body.to_string();
    }
    let mut result = String::new();
    let mut cursor = 0;
    for m in EQUATION.find_iter(body) {
        let eq = trim_equation(m.as_str());
        let before = &body[..m.start()];
        if eq.starts_with('=')
            || !eq.contains(['\\', '_', '^'])
            || eq.contains("==")
            || eq.contains("  ")
            || eq.matches('{').count() != eq.matches('}').count()
            || eq.matches('(').count() != eq.matches(')').count()
            || !before.matches('$').count().is_multiple_of(2)
            || before.ends_with(|c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '\\'))
        {
            continue;
        }
        result.push_str(&body[cursor..m.start()]);
        result.push('$');
        result.push_str(eq);
        result.push('$');
        cursor = m.start() + eq.len();
    }
    result.push_str(&body[cursor..]);
    result
}

fn unsupported_device(sentence: &str, src: &str) -> bool {
    if src.contains("数据分配器")
        && ["高电平", "低电平", "高阻", "译码器", "使能端"]
            .iter()
            .any(|&s| sentence.contains(s) && !src.contains(s))
    {
        return true;
    }
    if src.contains("传输门")
        && sentence.contains("电阻")
        && ["ronp", "ronn", "vthp", "vthn"].iter().any(|&v| {
            normalized(sentence).to_ascii_lowercase().contains(v)
                && !normalized(src).to_ascii_lowercase().contains(v)
        })
    {
        return true;
    }
    false
}

fn unsupported_limit(sentence: &str, src: &str) -> bool {
    static LIMIT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)(?:低于|超过|高于|小于|大于|快于|达到|占空比为|不超过|at most|at least|more than|less than)\s*[0-9]+(?:\.[0-9]+)?\s*(ns|μs|ms|GHz|MHz|kHz|mA|μA|mV|kΩ|pF|%|％)"
    ).unwrap()
    });
    LIMIT.captures_iter(sentence).any(|c| {
        let unit = c[1].to_lowercase();
        if matches!(unit.as_str(), "%" | "％") {
            return sentence.contains("占空比")
                && !src.contains("占空比")
                && !src.contains(['%', '％']);
        }
        !src.to_ascii_lowercase()
            .match_indices(&unit)
            .any(|(i, _)| src[..i].trim_end().ends_with(|x: char| x.is_ascii_digit()))
            && !sentence.contains(['=', '×', '/'])
    })
}

// Some PDF slides put the left hand side only on the first line. Preserve
// a final simplified expression when the parser has a complete unbroken
// chain of equalities. Never join across prose, columns, or an unknown macro.
fn derivation(source: &str) -> Option<String> {
    static VARIABLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[A-Za-z](?:_\{[0-9A-Za-z+-]{1,10}\})?(?:\^\{[0-9A-Za-z+-]{1,10}\})?$")
            .unwrap()
    });
    fn valid(s: &str) -> bool {
        if s.is_empty() || s.len() > 200 || s.ends_with(['^', '_', '+', '-', '·', '×']) {
            return false;
        }
        let plain = s.replace(r"\overline{", "{").replace(r"\bar{", "{");
        let mut stack = Vec::new();
        for c in plain.chars() {
            match c {
                '(' => stack.push(')'),
                '{' => stack.push('}'),
                ')' | '}' => {
                    if stack.pop() != Some(c) {
                        return false;
                    }
                }
                'A'..='Z'
                | 'a'..='z'
                | '0'..='9'
                | '+'
                | '-'
                | '_'
                | '^'
                | '·'
                | '×'
                | '⊕'
                | '⨁' => {}
                _ => return false,
            }
        }
        stack.is_empty()
    }
    let mut lines = source
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .peekable();
    let mut result = None;
    while let Some(line) = lines.next() {
        let Some((lhs, rhs)) = line.split_once('=') else {
            continue;
        };
        let name = lhs.trim();
        if !VARIABLE.is_match(name) || !lines.peek().is_some_and(|s| s.starts_with('=')) {
            continue;
        }
        let compact = |s: &str| s.replace([' ', '\t'], "");
        let mut last = compact(rhs);
        if !valid(&last) {
            return None;
        }
        let mut count = 0;
        while let Some(s) = lines.next_if(|s| s.starts_with('=')) {
            last = compact(&s[1..]);
            count += 1;
            if count > 8 || !valid(&last) {
                return None;
            }
        }
        if result.is_some() {
            return None;
        }
        if last.len() >= 4 && last.contains(['+', '-', '·', '×', '\\', '⊕', '⨁']) {
            result = Some(format!("{name}={last}"));
        }
    }
    result.filter(|eq| safe(eq, true).is_ok())
}

/// Keep legible, substituted equations when a model gives only the final
/// number. This is restricted to a small, inert subset of source notation.
pub(super) fn lesson(claim: &str, raw: &str, english: bool) -> String {
    static SUBSTITUTION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[a-zA-Z](?:_\{[a-zA-Z]+\})?[=≥≤]\\frac\{[A-Za-z0-9_'′×{}+−\-]+\}\{[A-Za-z0-9_'′×{}+−\-]+\}=\\frac\{[0-9A-Za-zΑ-ω.+×−\-]+\}\{[0-9A-Za-zΑ-ω.+×−\-]+\}[≈=][0-9.]+[A-Za-zΑ-ω]*$").unwrap()
    });
    let mut out = present(&check(claim, raw, english));
    let formulas = claim
        .lines()
        .map(str::trim)
        .filter(|s| {
            s.contains(r"\frac")
                && s.len() < 240
                && (SUBSTITUTION.is_match(s)
                    || (s.contains(r"\lvert\frac")
                        && s.contains(r"\rvert=")
                        && SUBSTITUTION.is_match(
                            &s.replacen(r"\lvert\frac", r"\frac", 1)
                                .replacen(r"\rvert=", "=", 1),
                        )))
                && s.matches('{').count() == s.matches('}').count()
                && safe(s, true).is_ok()
        })
        .take(3)
        .collect::<Vec<_>>();
    let logic = [
        "逻辑代数",
        "逻辑功能",
        "卡诺图",
        "逻辑电路",
        "逻辑函数",
        "Boolean algebra",
        "Karnaugh",
    ]
    .iter()
    .any(|word| claim.contains(word));
    let circuit = !formulas.is_empty()
        || [
            "门电路",
            "二极管",
            "场效应管",
            "CMOS",
            "TTL",
            "译码器",
            "数据分配器",
            "ECL",
            "logic gate",
            "transistor",
        ]
        .iter()
        .any(|word| claim.contains(word));
    if logic || circuit {
        let mut verified = String::new();
        for sentence in out.split_inclusive(['。', '！', '？', '\n']) {
            if super::boolean::invalid_values(claim, sentence)
                || logic && super::boolean::false_identity(sentence)
                || unsupported_device(sentence, claim)
                || unsupported_limit(sentence, claim)
            {
                continue;
            }
            if !circuit
                || ![
                    "串联",
                    "并联",
                    "三态",
                    "缓冲器",
                    "in series",
                    "in parallel",
                    "tri-state",
                ]
                .iter()
                .any(|word| {
                    sentence.contains(word)
                        && !claim.contains(word)
                        && !(*word == "并联" && claim.contains("输出可直接连接"))
                })
            {
                verified.push_str(sentence);
            }
        }
        out = verified;
    }
    if !formulas.is_empty() {
        for eq in formulas {
            if !normalized(&out).contains(&normalized(eq)) {
                out.push_str(if english {
                    " Source calculation: "
                } else {
                    " 原页代入式为 "
                });
                out.push('$');
                out.push_str(eq);
                out.push('$');
                out.push(if english { '.' } else { '。' });
            }
        }
    }
    if let Some(result) = derivation(claim)
        && !normalized(&out).contains(&normalized(&result))
    {
        if english {
            out.push_str(&format!(" The last step gives ${result}$."));
        } else {
            out.push_str(&format!(" 化简得到 ${result}$。"));
        }
    }
    if claim.contains("对偶规则")
        && claim.contains('0')
        && claim.contains('1')
        && claim.contains("变为")
    {
        for bad in ["常数不变", "常量不变", "常数保持不变", "常量保持不变"] {
            out = out.replace(bad, "常量 0 和 1 互换");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retain_source_verified_worked_values_around_a_single_truncated_display() {
        let src = r"反馈 D_{1}=X_{0}^{n}⨁X_{3}^{n}。由 101 开始得到 1011。";
        let raw = r"采用 $D_1=X_0^n$，由 101 开始得到 1011。";
        let result = check(src, raw, false);
        assert!(result.contains("1011") && result.contains("⨁"), "{result}");
        assert!(!check(src, &raw.replace("1011", "1010"), false).contains("1010"));
    }
    #[test]
    fn no_extra_component_behaviour_when_the_slide_only_specifies_a_route() {
        let src = "数据分配器根据地址选中一路输出，功能与数据选择器相反。";
        let raw = "地址选择输出路径。未选中的其余端口保持高电平。输入固定为0时退化为译码器。";
        assert_eq!(lesson(src, raw, false), "地址选择输出路径。");
        assert_eq!(lesson(&format!("{src}{raw}"), raw, false), raw);
        let next = "CMOS 传输门作为双向模拟开关。";
        assert_eq!(
            lesson(next, "控制端决定通断。电阻为 R_onP + R_onN。", false),
            "控制端决定通断。"
        );
    }

    #[test]
    fn exact_output_names_and_complete_right_hand_sides_are_required() {
        for (eq, good) in [
            (r"S=\overline{Q}", "另一项 MS=Q。"),
            (r"S=\overline{Q}", "另一个条件下 S=Q1。"),
            (r"N=\overline{X+Y}", "若令 X=0，代入另一条件 N=X+Y。"),
            (
                r"D_{0}=\overline{Q_{k-1}^{n}}",
                r"其他变量 $DD_0=Q_{k-1}^n$。",
            ),
            (
                r"D_{1}=X_{0}^{n}⨁X_{3}^{n}",
                r"在其他段 $D_1=X_0^n\oplus X_3^n$。",
            ),
        ] {
            assert_eq!(check(eq, good, false), good, "{eq}");
        }
        for (eq, bad) in [
            (r"S=\overline{Q}", "推导 $S=Q$ 可得。"),
            (
                r"D_{1}=X_{0}^{n}⨁X_{3}^{n}",
                r"先有 $AD_1=X_0^n$，再取 $D_1=X_0^n$。",
            ),
        ] {
            assert_ne!(check(eq, bad, false), bad, "{eq}");
        }
    }

    #[test]
    fn retain_the_last_line_of_a_complete_multiline_derivation() {
        let claim = "触发器的特征方程\n\nY^{n+1}=\\overline{A·B}\n\n=\\overline{A}+\\overline{B}\n\n=J\\overline{Y^{n}}+\\overline{K}Y^{n}\n\n只在有效沿使用。";
        let expected = r"Y^{n+1}=J\overline{Y^{n}}+\overline{K}Y^{n}";
        let body = lesson(claim, "代入后得到次态方程。", false);
        assert!(body.contains(expected), "{body}");
        assert_eq!(lesson(claim, &body, false), body);
        for bad in [
            claim.replace("=\\overline{A}+", "另列条件\n="),
            claim.replace("=J", "=\\input{a}+J"),
            claim.replace("=J", "=}J"),
            claim.replace("=J", "=J\n="),
            claim.replace("=J", "2=J"),
        ] {
            assert!(!lesson(&bad, "代入后得到次态方程。", false).contains(expected));
        }
    }

    #[test]
    fn correct_dropped_polarities_and_a_lost_feedback_term_without_masking_examples() {
        for (formula, bad) in [
            (r"N=\overline{X+Y}", "输出点 N 对应或非运算，即 X+Y。"),
            (
                r"S=\overline{J\overline{Q^{n}}}",
                r"代入 $S=JQ^n$ 后得到结果。",
            ),
            (r"D_{1}=X_{0}^{n}⨁X_{3}^{n}", r"由 $D_1=X_0^n$ 计算。"),
        ] {
            let text = check(formula, bad, false);
            assert_ne!(text, bad, "{formula}");
            assert!(text.contains(formula), "{text}");
        }
        for (formula, ok) in [
            (r"N=\overline{X+Y}", "另一个变量 Z=X+Y。"),
            (r"N=\overline{X+Y}", r"表达式 $N=\overline{X+Y}$。"),
            (
                r"D_{1}=X_{0}^{n}⨁X_{3}^{n}",
                r"等价地 $D_1=X_0^n\oplus X_3^n$。",
            ),
            (
                r"D_{1}=X_{0}^{n}⨁X_{3}^{n}",
                r"代入另一项为零时，$D_1=X_0^n$。",
            ),
        ] {
            assert_eq!(check(formula, ok, false), ok);
        }
    }

    #[test]
    fn remove_uncited_performance_claims_but_keep_explained_conversions() {
        let src = "该门电路具有两个输出端，可以实现线或功能。";
        let body = "允许线或。传播延迟低于5ns，是最快的门电路。";
        assert_eq!(lesson(src, body, false), "允许线或。");
        assert_eq!(
            lesson(&format!("{src} INNOVATIONS …"), body, false),
            "允许线或。"
        );
        for (claim, text) in [
            ("传输线延迟低于5 ns。", body),
            ("该信号的幅度为0.15V。", "换算后是150mV。"),
            ("门电路测量点在0.1倍峰值。", "应使用幅度的10%。"),
            ("门电路的高低脉宽各有标注。", "合计周期为 $2+3=5$ ns。"),
        ] {
            assert_eq!(lesson(claim, text, false), text);
        }
    }

    #[test]
    fn filters_only_unproved_circuit_claims_and_refuted_boolean_steps() {
        let logic = "组合逻辑电路设计，写出表达式并作卡诺图化简。";
        let raw = "先列真值表。由 A+AB=A+B 可知可化简。加六进行修正。";
        assert_eq!(lesson(logic, raw, false), "先列真值表。加六进行修正。");
        let series = "二极管门电路的工作条件。";
        assert_eq!(
            lesson(
                series,
                "满足导通条件时输出高电平。两只二极管必须串联。",
                false
            ),
            "满足导通条件时输出高电平。"
        );
        assert!(lesson("两只晶体管串联的门电路。", "两个开关应串联。", false).contains("串联"));
        assert!(lesson("矩阵代数的线性方程。", "设 A+AB=A+B。", false).contains("A+B"));
    }

    #[test]
    fn keep_english_prose_outside_math_and_preserve_numeric_substitution() {
        assert_eq!(
            present(r"The capacity M=2^{n} is measured in words."),
            r"The capacity $M=2^{n}$ is measured in words."
        );
        let source = r"N_{H}=\frac{I_{H}}{2×I_{i}}=\frac{100μA}{2×15μA}≈3.33";
        assert!(equations(source).contains(&source));
        let (text, _) = super::super::lesson(source, "最多带三个输入端。", false);
        assert!(text.contains(r"\frac{100μA}"));
    }

    #[test]
    fn include_only_paired_magnitudes_in_numeric_substitution() {
        let pair = r"N_{H}=\lvert\frac{I_{O}}{3×I_{i}}\rvert=\frac{390μA}{3×15μA}≈8.67";
        let detail = lesson(pair, "最多可接八个门。", false);
        assert!(detail.contains(&format!("${pair}$")));
        for half in [r"\lvert", r"\rvert"] {
            let one = pair.replace(half, "");
            assert!(!lesson(&one, "检查原始条件。", false).contains("390"));
        }
    }

    #[test]
    fn only_wraps_balanced_bare_tex_not_code_or_existing_math() {
        let wire = r"反馈 $D_0 = \overline{Q_{k-1}^n}$，保留 $D_i = Q_{i-1}^n$。";
        assert_eq!(
            present(r"反馈 D_0 = \overline{Q_{k-1}^n}，保留 $D_i = Q_{i-1}^n$。"),
            wire
        );
        assert_eq!(present(wire), wire);
        for plain in [
            r"报价 ¥3",
            "代码 `D_0 = Q_i`。",
            r"寄存器 D_0 = \overline{Q_i。",
            r"if (x<=y) a = b;",
            "寄存器 $D_0 = Q_i 不闭合",
        ] {
            assert_eq!(present(plain), plain);
        }
    }

    #[test]
    fn preserves_the_distinction_between_a_coefficient_and_a_power() {
        let slide = "k 个触发器构成的扭环计数器有 2k 个状态。模值 M= 2k ，比环形计数器多一倍";
        let bad = "计数器的模值 $M = 2^k$。每次只变一位。";
        let checked = check(slide, bad, false);
        assert!(!checked.contains("2^k"));
        assert!(checked.contains("2k"));
        assert!(checked.contains("每次只变一位"));
        let other = "用 n 个触发器可表示 2^{n} 个状态。";
        let correct = "有 $2^n$ 个状态。";
        assert_eq!(check(other, correct, false), correct);
    }

    #[test]
    fn an_overbar_and_subtraction_of_a_sum_are_not_optional() {
        let raw = r"反馈信号 D_{0} = \overline{Q_{k−1}^{n}}";
        let bad = "反馈方程是 $D_0=Q_{k-1}$。";
        let fixed = check(raw, bad, false);
        assert!(fixed.contains(r"\overline"));
        assert!(!fixed.contains("D_0=Q_"));
        let raw = "预置值 = N−(M+ 1)\n另一个预置值 = N−M";
        let wrong = "The preset value is $N-M+1$.";
        let corrected = check(raw, wrong, true);
        assert!(!corrected.contains("N-M+1"));
        assert!(corrected.contains("N−(M+ 1)"));
        assert_eq!(check("A=P-(B+1) 或 A=P-B+1", "A=P-B+1", true), "A=P-B+1");
    }

    #[test]
    fn refusing_unseen_sign_changes_does_not_rewrite_outside_the_equation() {
        let slide = r"V_{o}=−\frac{(−10)}{2^{8}}(2^{6}+2^{3}+2^{1}+2^{0})=2.93V";
        let checked = check(slide, "代入得到 -2.93 V。输入为二进制数。", false);
        assert!(!checked.contains("-2.93"));
        assert!(checked.contains("2.93V"));
        assert!(checked.contains("输入为二进制数"));
        assert_eq!(
            check("温度范围 -3V 至 +3V", "下限 -3V。", false),
            "下限 -3V。"
        );
    }
}
