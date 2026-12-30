//! Closed examples with an independently derived answer. Use the same
//! publication checks and verified page binding as the concept questions.
use super::{boolean, minterms::Problem, questions};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

pub(super) fn exercise(id: &str, claim: &str, en: bool) -> Option<Value> {
    minterm(id, claim, en)
        .or_else(|| gate(id, claim, en))
        .or_else(|| fanout(id, claim, en))
}

fn minterm(id: &str, claim: &str, en: bool) -> Option<Value> {
    let p = Problem::read(claim)?;
    let n = p.variables.len();
    let vars = p.variables.iter().collect::<String>();
    let quote = claim
        .lines()
        .find(|s| s.contains(['Σ', '∑']))?
        .trim_start_matches(['#', ' ']);
    // Prefer a useful row that reveals an accidental bit-order reversal.
    let index = (0..1usize << n)
        .filter(|i| p.ones & (1u64 << i) != 0)
        .max_by_key(|i| {
            (
                (i.reverse_bits() >> (usize::BITS - n as u32)) != *i,
                i.count_ones().min((n as u32) - i.count_ones()),
            )
        })?;
    let bits = format!("{index:0n$b}");
    let places = (0..n)
        .rev()
        .map(|i| (1usize << i).to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let powers = (0..n)
        .rev()
        .filter(|i| index & (1 << i) != 0)
        .map(|i| format!("2^{{{i}}}"))
        .collect::<Vec<_>>();
    let sum = if powers.is_empty() {
        "0".to_owned()
    } else {
        powers.join("+")
    };
    let (stem, explanation) = if en {
        (
            format!(
                "Number minterms from zero using {vars} from most to least significant. Which decimal minterm index matches the input {bits}?"
            ),
            format!(
                "The bit weights in {vars} order are {places}. Sum the weights for the ones in {bits}, giving ${sum}={index}$. This row occurs in the on-set."
            ),
        )
    } else {
        (
            format!(
                "最小项从 0 开始编号，变量 {vars} 依次对应从高到低的二进制位。输入为 {bits} 时，命中的最小项十进制编号是多少？"
            ),
            format!(
                "按 {vars} 的顺序，位权依次为 {places}。将 {bits} 中为 1 的位权相加，得到 ${sum}={index}$，对应原式的一个最小项。"
            ),
        )
    };
    let reversed = index.reverse_bits() >> (usize::BITS - n as u32);
    let mut alternatives = vec![index];
    for v in [reversed, index ^ 1, index ^ (1 << (n - 1)), index ^ 3] {
        if !alternatives.contains(&v) {
            alternatives.push(v);
        }
    }
    let choices = std::array::from_fn(|i| alternatives[i].to_string());
    questions::verified(id, claim, quote, stem, choices, explanation)
}

fn gate(id: &str, claim: &str, en: bool) -> Option<Value> {
    // Here the source label is itself the verified answer. Do not substitute
    // an unrelated translation for an absent source term.
    if en {
        return None;
    }
    let (explanation, mask) = boolean::named_gate(claim, false)?;
    let outputs = (0..4)
        .map(|i| if (1 << i) & mask != 0 { '1' } else { '0' })
        .collect::<String>();
    let mut labels = [(1, "或非门"), (7, "与非门"), (6, "异或门"), (9, "同或门")];
    let correct = labels.iter().position(|(m, _)| *m == mask)?;
    labels.swap(0, correct);
    let quote = claim
        .lines()
        .find(|s| s.contains(labels[0].1))?
        .trim_start_matches(['#', ' ']);
    let stem = format!(
        "按 00、01、10、11 的顺序给一个二输入逻辑门施加信号，测得输出依次为 {outputs}。这个门是哪一种？"
    );
    let choices = std::array::from_fn(|i| labels[i].1.to_string());
    questions::verified(id, claim, quote, stem, choices, explanation)
}

struct Capacity {
    source: String,
    load: String,
    count: u32,
}

fn capacities(claim: &str) -> Option<[Capacity; 2]> {
    static RATIO: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"^N_\{O([HL])\}=\\lvert\\frac\{I_\{O([HL])max\}\}\{(?:([1-9]\d?)×)?I_\{I([HL])max\}\}\\rvert=\\frac\{([0-9]+(?:\.[0-9]+)?)(mA|μA|µA)\}\{(?:([1-9]\d?)×)?([0-9]+(?:\.[0-9]+)?)(mA|μA|µA)\}([≈=])([0-9]+(?:\.[0-9]+)?)$"
    ).unwrap()
    });
    if !claim.contains("N_{OH}") || !claim.contains("N_{OL}") {
        return None;
    }
    let mut slots = [None, None];
    for line in claim
        .lines()
        .filter(|s| s.contains("N_{OH}") || s.contains("N_{OL}"))
    {
        let line = line.split_whitespace().collect::<String>();
        let c = RATIO.captures(&line)?;
        if c[1] != c[2]
            || c[2] != c[4]
            || c[6] != c[9]
            || c.get(3).map(|m| m.as_str()) != c.get(7).map(|m| m.as_str())
        {
            return None;
        }
        let factor = c.get(3).map_or("1", |m| m.as_str()).parse::<u64>().ok()?;
        let decimal = |s: &str| {
            let places = s.split_once('.').map_or(0, |(_, frac)| frac.len());
            if s.len() > 9 || places > 5 {
                return None;
            }
            Some((
                s.replace('.', "").parse::<u64>().ok()?,
                10u64.pow(places as u32),
            ))
        };
        let (a, scale_a) = decimal(&c[5])?;
        let (b, scale_b) = decimal(&c[8])?;
        let (printed, scale) = decimal(&c[11])?;
        // Divide rational numbers exactly. Floor the unrounded ratio,
        // not the displayed decimal, near an integer boundary.
        let top = a * scale_b;
        let bottom = b * scale_a * factor;
        let error = (top as u128 * scale as u128).abs_diff(bottom as u128 * printed as u128);
        if top == 0 || bottom == 0 || error > 0 && (&c[10] == "=" || 2 * error > bottom as u128) {
            return None;
        }
        let slot = &mut slots[usize::from(&c[1] == "H")];
        if slot.is_some() {
            return None;
        }
        let prefix = c
            .get(7)
            .map_or_else(String::new, |m| format!("{}×", m.as_str()));
        *slot = Some(Capacity {
            source: format!("{}{}", &c[5], &c[6]),
            load: format!("{prefix}{}{}", &c[8], &c[9]),
            count: (top / bottom).try_into().ok()?,
        });
    }
    let [low, high] = slots;
    Some([low?, high?])
}

fn fanout(id: &str, claim: &str, en: bool) -> Option<Value> {
    let [low, high] = capacities(claim)?;
    let (l, h) = (low.count, high.count);
    let n = l.min(h);
    if !(1..=100_000).contains(&n) {
        return None;
    }
    let quote = claim
        .lines()
        .map(|s| s.trim_start_matches(['#', ' ']))
        .find(|s| s.contains("驱动") && s.contains("最多") && s.contains(&n.to_string()))?;
    let (stem, explanation) = if en {
        (
            format!(
                "At low and high levels a gate can supply current magnitudes of {} and {} respectively. Each load requires {} at low level and {} at high level. What is the largest whole number of these loads it can drive at both levels?",
                low.source, high.source, low.load, high.load
            ),
            format!(
                "Divide each current limit by the corresponding current per load and round down. Low level allows {l} loads, high level {h}. Both limits apply, so use {n}."
            ),
        )
    } else {
        (
            format!(
                "某逻辑门低、高电平的输出电流上限（取绝对值）分别为 {}、{}。每个负载低电平需 {}，高电平需 {}。在两种电平下均需正常工作，最多能带几个这样的负载？",
                low.source, high.source, low.load, high.load
            ),
            format!(
                "各电平允许的电流除以对应的单个负载电流，再向下取整。低电平可带 {l} 个，高电平可带 {h} 个，取两者中的较小值 {n}。"
            ),
        )
    };
    let last = l.max(h);
    let choices = [n, n - 1, n + 1, if last > n + 1 { last } else { n + 2 }].map(|v| v.to_string());
    questions::verified(id, claim, quote, stem, choices, explanation)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn answer(q: &Value) -> &str {
        let i = (q["answer_key"].as_str().unwrap().as_bytes()[0] - b'A') as usize;
        &q["options"][i].as_str().unwrap()[3..]
    }

    #[test]
    fn exercises_are_recomputed_and_bound_to_one_source() {
        let ff = r"卡诺图法
F(X,Y,Z)=∑m(5)+∑ϕ(1,4)";
        for en in [false, true] {
            let q = exercise("f18", ff, en).unwrap();
            assert_eq!(q["factId"], "f18");
            assert_eq!(answer(&q), "5");
            assert!(q["stem"].as_str().unwrap().contains("101"));
            assert!(q["explanation"].as_str().unwrap().contains("∑m(5)"));
        }
        for bad in ["F(A,B,B)=∑m(5)", "F(A,B,C)=∑m(8)", "F(A,B,C)=∑m(2)+∑ϕ(2)"] {
            assert!(exercise("f18", bad, false).is_none());
        }
    }
    #[test]
    fn gate_needs_both_its_name_and_all_four_rows() {
        let src = "复合逻辑运算\n\n异或门（异或逻辑）\n\n真值表\n\nA B F\n\n1 0 1\n\n0 0 0\n\n1 1 0\n\n0 1 1";
        let q = exercise("f3", src, false).unwrap();
        assert_eq!(answer(&q), "异或门");
        assert!(q["stem"].as_str().unwrap().contains("0110"));
        assert!(exercise("f3", &src.replace("1 0 1", "1 0 0"), false).is_none());
        assert!(exercise("f3", &src.replace("异或门", "同或门"), false).is_none());
    }
    #[test]
    fn fanout_requires_both_current_ratios_and_confirmed_result() {
        let src = r"TTL 与非门
N_{OL}=\lvert\frac{I_{OLmax}}{I_{ILmax}}\rvert=\frac{3mA}{0.3mA}=10
N_{OH}=\lvert\frac{I_{OHmax}}{3×I_{IHmax}}\rvert=\frac{390μA}{3×15μA}≈8.67
与非门最多可驱动 8 个同类负载";
        for en in [true, false] {
            let q = exercise("f4", src, en).unwrap();
            assert_eq!(answer(&q), "8");
            for part in ["3mA", "0.3mA", "390μA", "3×15μA"] {
                assert!(q["stem"].as_str().unwrap().contains(part));
            }
        }
        for bad in ["8.67", "3×15", "0.3mA", "驱动 8", "I_{ILmax}"] {
            assert!(
                exercise("f4", &src.replace(bad, "7"), false).is_none(),
                "{bad}"
            );
        }
    }
}
