//! Conservative checks for optional practice. Only reject a choice by
//! equivalence when we can parse its entire expression and its local domain.
use regex::Regex;
use std::{borrow::Cow, collections::HashSet, sync::LazyLock};

fn mentions(text: &str, words: &[&str]) -> bool {
    words.iter().any(|word| text.contains(word))
}

// Outcome identifiers belong in the course overview. Require both an
// administrative source and a question about the mapping itself, since a
// syllabus may also contain useful subject-matter examples.
pub(super) fn outcome_mapping(topic: &str, stem: &str) -> bool {
    static OUTCOMES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)毕业要求|课程目标|培养目标|",
            r"\b(?:course|program(?:me)?|graduation) (?:learning )?(?:objectives?|outcomes?|requirements?)\b",
        ))
        .unwrap()
    });
    static ASSESSMENT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)指标点|学习目标|教学目标|",
            r"(?:考核|评价|考查|评估).{0,20}(?:能力|任务|目标|要求)|",
            r"\blearning (?:objectives?|outcomes?)\b",
        ))
        .unwrap()
    });
    OUTCOMES.is_match(topic) && (OUTCOMES.is_match(stem) || ASSESSMENT.is_match(stem))
}

pub(super) fn missing_context(stem: &str) -> bool {
    static TABLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)(?:按照|按|依据|根据|采用|利用|参照)(?:给定|给出|所给|所述|材料所述)(?:的)?",
            r"(?:未使用状态转移|状态转移|真值表|状态表|比较规则|参数参考值|存储规则)",
            r"|(?:the given|the supplied|the above) (?:transition table|truth table|comparison rule)",
        )).unwrap()
    });
    static MODULE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"`[A-Za-z_][\w$]*(?:\([^`\n]*\))?`\s*模块(?:中|的)").unwrap());
    if TABLE.is_match(stem)
        && !mentions(
            stem,
            &[
                "：",
                ":",
                "→",
                "⇒",
                "|",
                "转到",
                "转为",
                "转移到",
                "跳转到",
                "当且仅当",
                r"\to ",
                r"\to{",
                r"\rightarrow",
                r"\ge",
                r"\le",
                "≥",
                "≤",
                ">",
                "<",
                "否则",
            ],
        )
    {
        return true;
    }
    // A custom module name and input values do not specify the output mapping.
    MODULE.is_match(stem)
        && mentions(
            stem,
            &["输出", "连续赋值", "敏感列表", "为何值", "哪项结论"],
        )
        && !mentions(
            stem,
            &[
                "assign ",
                "always",
                "case ",
                "module ",
                "真值表",
                "映射",
                "对应关系为",
                "定义为",
                "输出为输入",
                "函数为",
                "关系为",
                "表达式",
                "实现",
                "代码如下",
                "：",
                ":",
            ],
        )
}

fn math_body(text: &str) -> Cow<'_, str> {
    static SUB: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([_^])\{([a-zA-Z0-9])\}").unwrap());
    if let Some(inner) = text.strip_prefix('$').and_then(|s| s.strip_suffix('$'))
        && !inner.contains('$')
    {
        return SUB.replace_all(inner.trim(), "$1$2");
    }
    Cow::Borrowed(text)
}

fn missing_labels(stem: &str, options: &[&str]) -> bool {
    static DEVICE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(TG?)_?\{?([0-9]+)").unwrap());
    static SEGMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Z]{2}\s*段").unwrap());
    let transistors = mentions(stem, &["CMOS", "TTL", "ECL", "晶体管", "传输门", "三极管"]);
    if transistors && !DEVICE.is_match(stem) && options.iter().any(|o| DEVICE.is_match(o)) {
        return true;
    }
    // A collector resistor on one transistor doesn't locate a second
    // transistor in its emitter path. Local device numbers vary by diagram.
    if transistors
        && mentions(stem, &["导通程度", "导通增强", "导通减弱"])
        && options
            .iter()
            .any(|o| o.contains("发射极") && o.contains("等效电阻"))
        && !mentions(stem, &["发射极", "基极", "串联", "并联", "下拉", "上拉"])
    {
        let mut devices = DEVICE.captures_iter(stem);
        if let Some(first) = devices.next()
            && devices.any(|m| m[1] != first[1] || m[2] != first[2])
        {
            return true;
        }
    }
    // Named segments and the voltage at their boundary are diagram-specific.
    stem.contains("传输特性")
        && options.iter().any(|o| SEGMENT.is_match(o))
        && !SEGMENT.is_match(stem)
        && !mentions(
            stem,
            &[
                "分界", "临界", "边界", "阈值", "区间", "范围", "≥", "≤", r"\ge", r"\le", "<", ">",
            ],
        )
}

pub(super) fn distinct(stem: &str, options: &[&str]) -> bool {
    if missing_labels(stem, options) {
        return false;
    }
    if mentions(
        stem,
        &[
            "只改变一个输入",
            "只翻转一位",
            "改变且仅改变",
            "flip exactly one",
        ],
    ) && options.iter().any(|o| {
        matches!(
            *o,
            "保持所有输入不变" | "所有输入保持不变" | "不改变任何输入" | "No change"
        )
    }) {
        return false;
    }
    let normalized: Vec<_> = options.iter().map(|o| math_body(o)).collect();
    let mut seen = HashSet::new();
    if normalized
        .iter()
        .any(|s| s.is_empty() || !seen.insert(s.as_ref()))
    {
        return false;
    }
    if mentions(
        stem,
        &[
            "最简",
            "只用",
            "仅用",
            "只允许",
            "规定形式",
            "指定形式",
            "simplest",
            "using only",
        ],
    ) {
        return true;
    }
    if let Some(domain) = boolean_domain(stem) {
        let mut functions = HashSet::new();
        for choice in &normalized {
            if let Some(bits) = truth_set(choice, domain)
                && !functions.insert(bits)
            {
                return false;
            }
        }
    }
    if let Some(address) = fixed_address(stem) {
        let mut pins = HashSet::new();
        for choice in &normalized {
            if let Some(pin) = pin_function(choice, address)
                && !pins.insert(pin)
            {
                return false;
            }
        }
    }
    true
}

// A sum lists the true rows, a product the false rows. Never infer the
// number of variables from the largest listed index.
fn boolean_domain(stem: &str) -> Option<u64> {
    static DOMAIN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)(?:^|[^0-9一二三四五六七八九十])([1-6一二三四五六])\s*(?:个?变量|[- ]variable)",
        )
        .unwrap()
    });
    let mut domains = DOMAIN.captures_iter(stem);
    let n = match &domains.next()?[1] {
        "一" | "1" => 1,
        "二" | "2" => 2,
        "三" | "3" => 3,
        "四" | "4" => 4,
        "五" | "5" => 5,
        "六" | "6" => 6,
        _ => return None,
    };
    domains
        .next()
        .is_none()
        .then(|| u64::MAX >> (64 - (1 << n)))
}

fn truth_set(text: &str, domain: u64) -> Option<u64> {
    static TERMS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(\\sum\s+m|\\prod\s+M|[Σ∑]\s*m|[Π∏]\s*M)\s*\(([\d,，\s]+)\)$").unwrap()
    });
    let parts = TERMS.captures(text)?;
    let mut union = 0u64;
    for index in parts[2].split([',', '，']) {
        let bit = 1_u64.checked_shl(index.trim().parse().ok()?)?;
        if bit & domain == 0 {
            return None;
        }
        union |= bit;
    }
    Some(if parts[1].ends_with('m') {
        union
    } else {
        domain ^ union
    })
}

// Every bit represents a row of the four-variable truth table. A pin is
// observable only at its selected address. Keep the pin number in the key.
fn literal(symbol: char) -> Option<u16> {
    match symbol {
        'A' => Some(0xff00),
        'B' => Some(0xf0f0),
        'C' => Some(0xcccc),
        'D' => Some(0xaaaa),
        _ => None,
    }
}

fn fixed_address(stem: &str) -> Option<(u8, u16)> {
    if !mentions(stem, &["数据选择器", "多路选择器", "multiplexer"]) {
        return None;
    }
    // Only an explicitly named, fixed pair. Do not read a row order such
    // as AD=00,01,11,10 as a given address.
    static ADDRESS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:^|[^A-Za-z])([A-D]{2})\s*=\s*([01]{2})(?:\$?\s*的|\$?\s*时|\$?\s*下)")
            .unwrap()
    });
    let mut pairs = ADDRESS.captures_iter(stem);
    let pair = pairs.next()?;
    if pairs.next().is_some() || pair[1].as_bytes()[0] == pair[1].as_bytes()[1] {
        return None;
    }
    let pair_name = &pair[1];
    let declaration = stem.replace(['$', ' ', '\t', '\n'], "");
    if !(declaration.contains(&format!("{pair_name}作地址"))
        || declaration.contains(&format!("{pair_name}作为地址"))
        || declaration.contains(&format!("{pair_name}为地址"))
        || declaration.contains(&format!("地址变量{pair_name}="))
        || declaration.contains(&format!("地址{pair_name}=")))
    {
        return None;
    }
    let mut mask = u16::MAX;
    for (var, bit) in pair[1].chars().zip(pair[2].chars()) {
        let rows = literal(var)?;
        mask &= if bit == '1' { rows } else { !rows };
    }
    Some((u8::from_str_radix(&pair[2], 2).ok()?, mask))
}

fn pin_function(text: &str, (selected, mut rows): (u8, u16)) -> Option<(u8, u16)> {
    static PIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^D_([0-3])\s*=\s*(.+)$").unwrap());
    let parts = PIN.captures(text)?;
    let index = parts[1].parse::<u8>().ok()?;
    if index != selected {
        return None;
    }
    let mut rest = parts.get(2)?.as_str();
    if rest == "0" {
        return Some((index, 0));
    }
    if rest == "1" {
        return Some((index, rows));
    }
    while !rest.is_empty() {
        let negated = rest
            .strip_prefix(r"\overline{")
            .or_else(|| rest.strip_prefix(r"\bar{"));
        let input = negated.unwrap_or(rest);
        let values = literal(input.chars().next()?)?;
        // A literal is exactly one ASCII letter. A bar over an expression,
        // a sum, a subscripted symbol, etc. need a different parser.
        rest = &input[1..];
        if negated.is_some() {
            rest = rest.strip_prefix('}')?;
            rows &= !values;
        } else {
            rows &= values;
        }
        rest = rest.trim_start();
    }
    Some((index, rows))
}
