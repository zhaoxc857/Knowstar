//! Recompute only examples whose input and output bit strings can both be
//! recovered from a single page. Never infer a word length from its value.
use regex::Regex;
use std::sync::LazyLock;

fn extension(claim: &str, en: bool) -> Option<String> {
    if !claim.contains("补码") || !claim.contains("符号扩展") || claim.contains("无符号扩展")
    {
        return None;
    }
    // In a PDF the longer word may be split into two lines of the same box.
    let word = |s: &str| {
        let bits: String = s.chars().filter(|c| !c.is_whitespace()).collect();
        ((3..=64).contains(&bits.len()) && bits.bytes().all(|b| matches!(b, b'0' | b'1')))
            .then_some(bits)
    };
    let groups = claim.split("\n\n").filter_map(word).collect::<Vec<_>>();
    let lines = claim.lines().filter_map(word).collect::<Vec<_>>();
    for codes in [groups, lines] {
        if !(2..=12).contains(&codes.len()) {
            continue;
        }
        let n = codes.iter().map(String::len).min()?;
        let m = codes.iter().map(String::len).max()?;
        if n == m {
            continue;
        }
        let mut targets = codes.iter().filter(|s| s.len() == m).collect::<Vec<_>>();
        let mut pairs = Vec::new();
        for s in codes.iter().filter(|s| s.len() == n) {
            let value = s[..1].repeat(m - n) + s;
            let Some(i) = targets.iter().position(|t| **t == value) else {
                break;
            };
            targets.remove(i);
            pairs.push(format!(r"${s}\rightarrow {value}$"));
        }
        if !targets.is_empty() || 2 * pairs.len() != codes.len() {
            continue;
        }
        let pairs = pairs.join(if en { ", " } else { "，" });
        let mut out = if en {
            format!(
                "To extend a two's complement value from {n} to {m} bits, copy the original sign bit into the new high positions. The low bits and the signed value stay the same. {pairs}."
            )
        } else {
            format!(
                "把 {n} 位补码扩展到 {m} 位，在高位复制原符号位，原来的 {n} 位不变。正数补 0，负数补 1，数值不变。原例为 {pairs}。"
            )
        };
        if claim.contains("减法") || claim.contains("相减") {
            out.push_str(if en {" Include the sign bit in arithmetic. To subtract B, invert all bits of B and add 1 at the same width, then add this to A. Keep the specified width and check signed overflow separately."}
                else{"加减时符号位与数值位一起参与运算。计算 $A-B$ 时，将减数 $B$ 的补码连同符号位逐位取反再加 1，再与 $A$ 的补码相加。保留约定位宽，另行检查有符号溢出。"});
        }
        return Some(out);
    }
    None
}

pub(super) fn explain(claim: &str, en: bool) -> Option<String> {
    if let Some(checked) = extension(claim, en) {
        return Some(checked);
    }
    if !claim.contains("反码")
        || !(claim.contains("补码") || claim.contains("三种表示") && claim.contains("原码"))
    {
        return None;
    }
    static ASSIGN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"-([1-9][0-9]{0,8})的(原码|反码)(?:是|为)([01]{3,31})(?:[^0-9]|$)").unwrap()
    });
    let compact = claim
        .replace(['−', '－'], "-")
        .replace('＋', "+")
        .replace(char::is_whitespace, "");
    let mut cases = ASSIGN.captures_iter(&compact);
    let c = cases.next()?;
    if cases.next().is_some() {
        return None;
    }
    let magnitude: u32 = c[1].parse().ok()?;
    let n = c[3].len();
    let sign = 1u32 << (n - 1);
    if magnitude >= sign {
        return None;
    }
    let positive = format!("{magnitude:0n$b}");
    let signed = format!("{:0n$b}", sign | magnitude);
    let ones = format!("{:0n$b}", 2 * sign - 1 - magnitude);
    let twos = format!("{:0n$b}", 2 * sign - magnitude);
    let literal = |word: &str| {
        compact
            .split(|c: char| !c.is_ascii_digit())
            .any(|s| s == word)
    };
    if !literal(&positive) || !literal(&ones) {
        return None;
    }
    if &c[2] == "原码" && c[3] == signed && compact.contains("正整数") {
        return Some(if en {
            format!(
                "At {n} bits, +{magnitude} is {positive} in sign-magnitude, one's complement and two's complement. For −{magnitude}, sign-magnitude sets just the sign bit to 1, giving {signed}. One's complement flips all bits of {positive}, including the sign bit, giving {ones}."
            )
        } else {
            format!(
                "用 {n} 位表示 +{magnitude} 时，原码、反码和补码都是 {positive}，最高位 0 表示正号。表示 −{magnitude} 时，原码只把符号位置 1，得到 {signed}。反码则将对应正数 {positive} 的所有位连同符号位一起取反，得到 {ones}。"
            )
        });
    }
    if &c[2] != "反码"
        || c[3] != ones
        || !literal(&twos)
        || !compact.contains("最低位")
        || !compact.contains("互逆")
    {
        return None;
    }
    let mut out = if en {
        format!(
            "The {n}-bit one's complement of −{magnitude} is {ones}. Adding 1 gives its two's complement encoding {twos}. Starting at the low end of +{magnitude} ({positive}), keep the trailing zeros and the first one, then flip all higher bits. Negating {twos} at the same width recovers {positive}."
        )
    } else {
        format!(
            "{n} 位下，−{magnitude} 的反码为 {ones}，加 1 得到补码 {twos}。也可以从 +{magnitude} 的 {positive} 出发，保留最低位起的所有 0 和遇到的第一个 1，再将更高各位连同符号位一起取反。对 {twos} 再取补就回到 {positive}。"
        )
    };
    if compact.contains(&format!("补码形式{ones}再次取补")) {
        out.push_str(&if en {
            format!(
                " The reverse example misprints the one's complement {ones} in place of {twos}."
            )
        } else {
            format!("原页逆向示例误把反码 {ones} 写成补码，该步应从 {twos} 开始。")
        });
    }
    Some(out)
}
