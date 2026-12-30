//! Check only conventional, unscaled signed words. Unrecognized questions
//! (floating point, overflow, additional operations, etc.) are left alone.
use regex::Regex;
use std::sync::LazyLock;

static WIDTH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([0-9]+)\s*-?\s*(?:位|bits?\b)").unwrap());
static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9]+").unwrap());
static OP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([0-9]+)\s*([+-])\s*([0-9]+)").unwrap());
static AB: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"a\s*=\s*([01]+)\s*[,，、]\s*b\s*=\s*([01]+)[^0-9=]*?a\s*([+-])\s*b").unwrap()
});

fn decode(word: &str, width: usize) -> Option<i64> {
    if word.len() != width || !(4..=32).contains(&width) {
        return None;
    }
    let raw = i64::from_str_radix(word, 2).ok()?;
    Some(if word.starts_with('1') {
        raw - (1i64 << width)
    } else {
        raw
    })
}

fn simple_sum(stem: &str, width: usize) -> Option<i64> {
    let (x, op, y) = if let Some(c) = AB.captures(stem) {
        (
            decode(&c[1], width)?,
            c[3].to_owned(),
            decode(&c[2], width)?,
        )
    } else {
        let c = OP.captures(stem)?;
        if stem.contains(['*', '×', '%', '/', '.', '^'])
            || stem.matches(['+', '-']).count() != 1
            || !["计算", "求", "结果", "calculate", "evaluate"]
                .iter()
                .any(|s| stem.contains(s))
        {
            return None;
        }
        let parse = |v: &str| {
            if v.len() == width && v.bytes().all(|b| matches!(b, b'0' | b'1')) {
                decode(v, width)
            } else if v.len() < width {
                v.parse().ok()
            } else {
                None
            }
        };
        (parse(&c[1])?, c[2].to_owned(), parse(&c[3])?)
    };
    let z = if op == "+" {
        x.checked_add(y)?
    } else {
        x.checked_sub(y)?
    };
    let bound = 1i64 << (width - 1);
    [x, y, z]
        .iter()
        .all(|n| (-bound..bound).contains(n))
        .then_some(z)
}

fn mismatch(stem: &str, selected: &str) -> Option<bool> {
    let stem = stem
        .to_lowercase()
        .replace('’', "'")
        .replace(['−', '－'], "-")
        .replace('＋', "+");
    if !["补码", "two's complement", "twos complement"]
        .iter()
        .any(|s| stem.contains(s))
        || [
            "原码",
            "反码",
            "无符号",
            "小数",
            "定点",
            "浮点",
            "移位",
            "符号位",
            "取反",
            "相反",
            "绝对值",
            "溢出",
            "借位",
            "进位",
            "异或",
            "多少个",
            "多少位",
            "除",
            "减去",
            "乘",
            "范围",
            "absolute",
            "unsigned",
            "sign bit",
            "shift",
            "negat",
            "overflow",
            "carry",
            "fraction",
            "point",
            "bitwise",
            "modulo",
        ]
        .iter()
        .any(|s| stem.contains(s))
    {
        return None;
    }
    let selected = selected
        .trim()
        .trim_matches('$')
        .trim()
        .replace(['−', '－'], "-");
    let width = WIDTH
        .captures(&stem)
        .and_then(|c| c[1].parse::<usize>().ok());
    if width.is_some_and(|w| !(4..=32).contains(&w)) || WIDTH.find_iter(&stem).count() > 1 {
        return None;
    }
    let text = WIDTH.replace_all(&stem, " ");
    let mut it = NUMBER.find_iter(&text);
    let first = it.next()?;
    let decimal = ["十进制", "真值", "decimal"]
        .iter()
        .any(|s| stem.contains(s));
    if it.next().is_some() {
        if it.next().is_some() {
            return None;
        }
        let w = width?;
        let expected = simple_sum(&text, w)?;
        let given = if !decimal
            && selected.len() == w
            && selected.bytes().all(|b| matches!(b, b'0' | b'1'))
        {
            decode(&selected, w)?
        } else {
            selected.parse().ok()?
        };
        return Some(expected != given);
    }
    let word = first.as_str();
    if text.contains(['^', '*', '×', '÷', '/']) {
        return None;
    }
    if decimal && word.len() >= 4 && !text.contains(['+', '-']) {
        let expected = decode(word, width.unwrap_or(word.len()))?;
        return Some(expected != selected.parse::<i64>().ok()?);
    }
    if ["编码", "表示", "转换", "represent", "encode"]
        .iter()
        .any(|s| text.contains(s))
    {
        let expected = word.parse::<i64>().ok()?;
        let expected = if text[..first.start()].trim_end().ends_with('-') {
            -expected
        } else {
            expected
        };
        let w = width?;
        let bound = 1i64 << (w - 1);
        if (-bound..bound).contains(&expected) {
            return Some(decode(&selected, w)? != expected);
        }
    }
    None
}

pub(super) fn binary_mismatch(stem: &str, selected: &str) -> bool {
    mismatch(stem, selected).unwrap_or(false)
}

pub(super) fn bad_range(explanation: &str) -> bool {
    static BAD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)n位(?:有符号(?:二进制数)?)?补码[^。；\n]{0,10}(?:正数最大|最大正数|最大值)[为是:：]?([01.…]+)?[（(]?2\^(?:n|\{n\}|\(n\))-1(?:[^0-9+-]|$)"
    ).unwrap()
    });
    let plain = explanation
        .replace([' ', '$'], "")
        .replace(['−', '－'], "-");
    BAD.is_match(&plain)
}
