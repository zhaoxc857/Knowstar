//! Reconcile a worked example only when its quantities and conventions are
//! explicit on a single page. Never infer an initial value or device rating.
use regex::Regex;
use std::sync::LazyLock;

fn compact(s: &str) -> String {
    s.replace(['−', '－'], "-")
        .replace('＋', "+")
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '$')
        .collect()
}

fn reset(src: &str, body: &str, en: bool) -> Option<String> {
    if !src.contains("复位信号")
        || !src.contains("加计数")
        || !(src.contains("从全0开始") || src.contains("从0000状态开始"))
        || !src.contains("模")
        || src.contains("减计数")
    {
        return None;
    }
    let immediate = src.contains("异步复位");
    if immediate == src.contains("同步复位") {
        return None;
    }
    let note = if immediate && src.contains("第M+1个状态") && src.contains("立即") {
        if en {
            "Counting up from zero, decode value M, the (M+1)th state. Asynchronous reset acts immediately. The extra state is transient, leaving M stable states."
        } else {
            "从 0 加计数时，译码值为 $M$，对应第 M+1 个状态。异步复位立即生效，该状态只短暂出现，稳定计数值为 $0$ 到 $M-1$。"
        }
    } else if !immediate && src.contains("第M个状态") && src.contains("有效边沿") {
        if en {
            "Counting up from zero, decode the Mth state, whose value is $M-1$. It lasts a full cycle. Synchronous reset takes effect on the next active clock edge."
        } else {
            "从 0 加计数，计数值 $M-1$ 才是第 M 个状态。此时产生同步复位信号，当前状态仍占一个完整周期，到下一个时钟有效沿才清零。"
        }
    } else {
        return None;
    };
    // An ordinal and the corresponding *value* differ by one. Don't keep
    // dependent sentences once their premise has been replaced. Carry over
    // only a self-contained worked example with values visible on this page.
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9]+").unwrap());
    let values = NUMBER
        .find_iter(src)
        .map(|n| n.as_str())
        .collect::<Vec<_>>();
    let example = body
        .split_inclusive(['。', '！', '\n'])
        .map(str::trim)
        .find(|part| {
            let text = compact(part);
            let numbers = NUMBER
                .find_iter(&text)
                .map(|n| n.as_str())
                .collect::<Vec<_>>();
            (text.starts_with("例如") || text.starts_with("For example"))
                && !text.contains(['M', 'N', '第'])
                && numbers.len() >= 2
                && numbers.iter().all(|n| values.contains(n))
        });
    Some(if let Some(detail) = example {
        format!("{note} {detail}")
    } else {
        note.into()
    })
}

fn preset(src: &str, en: bool) -> Option<String> {
    if !src.contains("异步预置") || !src.contains("同步预置") || !src.contains("模值") {
        return None;
    }
    let spec = src.replace(['：', ':'], "");
    let (a, s) = spec.split_once("同步预置")?;
    let rest = s.strip_prefix("加计数预置值=N-M减计数预置值=M-1")?;
    if !a.ends_with("异步预置加计数预置值=N-(M+1)减计数预置值=M")
        || rest.starts_with(|c: char| c.is_ascii_digit() || "+-*/".contains(c))
    {
        return None;
    }
    static NUM: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^([1-9][0-9]{0,5})(?:[^0-9.+*/-]|$)").unwrap());
    let read = |key: &str| {
        if spec.matches(key).count() != 1 {
            return None;
        }
        NUM.captures(spec.split_once(key)?.1)?[1]
            .parse::<u32>()
            .ok()
    };
    let (n, m) = (read("N=")?, read("M=")?);
    if m >= n {
        return None;
    }
    let (a, s, end) = (n - m - 1, n - m, n - 1);
    Some(if en {
        format!(
            "Assume modulus $N$ and a cycle of $M$ stable states, using the terminal count for loading. When counting up, asynchronous loading makes the terminal count transient. Load $N-(M+1)={n}-({m}+1)={a}$. With synchronous loading the terminal count {end} lasts a cycle, so load $N-M={n}-{m}={s}$. When counting down, start at $M$ for asynchronous loading and $M-1$ for synchronous loading."
        )
    } else {
        format!(
            "最大模值为 $N$，目标循环有 $M$ 个稳定状态。用终端状态触发预置时，加计数的最大状态值为 $N-1={end}$。异步预置使终端状态一到就跳回，起点为 $N-(M+1)={n}-({m}+1)={a}$。同步预置保留终端状态一拍，起点为 $N-M={n}-{m}={s}$。减计数时，终端状态是 0，异步预置从 $M$ 开始，同步预置从 $M-1$ 开始。"
        )
    })
}

fn timing(src: &str, body: &str, en: bool) -> Option<String> {
    if !src.contains("最小时钟周期") || !src.contains("之和") {
        return None;
    }
    static TIME: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(t_\{WH\}|t_\{WL\}|f_\{max\})=([0-9]{1,5}(?:\.[0-9]{1,5})?)(ns|MHz)(?:[^a-zA-Z0-9/]|$)"
    ).unwrap()
    });
    let mut vars = [0.0; 3];
    for c in TIME.captures_iter(src) {
        let i = match (&c[1], &c[3]) {
            ("t_{WH}", "ns") => 0,
            ("t_{WL}", "ns") => 1,
            ("f_{max}", "MHz") => 2,
            _ => return None,
        };
        let value = c[2].parse::<f64>().ok()?;
        if value < 0.01 || vars[i] != 0.0 {
            return None;
        }
        vars[i] = value;
    }
    let [hi, lo, rated] = vars;
    if vars.contains(&0.0) {
        return None;
    }
    let period = hi + lo;
    let cap = 1000.0 / period;
    // Keep small nonzero values legible and give no more than two decimal
    // places for frequencies of order MHz. Never round the input widths.
    let rounded = |x: f64| {
        let places = if x >= 1.0 { 2 } else { 5 };
        format!("{x:.places$}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    };
    let p = format!("{period:.5}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned();
    let (f, limit) = (rounded(cap), rounded(cap.min(rated)));
    let note = if en {
        format!(
            "The minimum pulse widths require at least ${hi}+{lo}={p}$ ns per period. This bounds the frequency at $1000/{p}$ MHz (about {f} MHz). With the specified limit of {rated} MHz, the tighter bound is about {limit} MHz."
        )
    } else {
        format!(
            "把最短高、低电平时间相加，周期至少为 ${hi}+{lo}={p}$ ns。由脉宽得出的频率上界为 $1000/{p}$ MHz，约 {f} MHz。还要满足标称的 {rated} MHz 限制，这两项中更严格的上限约为 {limit} MHz。"
        )
    };
    // Keep setup/hold notes, remove the model's competing frequency
    // estimate. Re-applying the verifier must not add a second limit.
    if body.ends_with(&note) {
        return Some(body.into());
    }
    let extra = body
        .split_inclusive(['。', '！', '\n'])
        .filter(|s| {
            !s.contains("频率")
                && !s.to_ascii_lowercase().contains("hz")
                && !s.to_ascii_lowercase().contains("frequency")
                && !s.contains("f_max")
                && !s.contains("f_{max}")
        })
        .collect::<String>();
    Some(format!("{} {note}", extra.trim()).trim_start().to_owned())
}

// These rules amend a damaged diagram only if independent parts of
// the same page agree (gain and full-scale ratio, or two dimension
// ratios and the total chip count). Never pick a topology by filename.
fn converter_gain(src: &str, en: bool) -> Option<String> {
    let s = src.replace(['：', ':'], "");
    if ![
        "n位权电阻网络DAC",
        r"R_{F}=\frac{R}{2}",
        r"比例系数为-\frac{V_{REF}}{2^{n}}",
        r"0~\frac{2^{n}-1}{2^{n}}V_{REF}",
    ]
    .iter()
    .all(|p| s.contains(p))
    {
        return None;
    }
    Some(if en{
        r"Read the unsigned input as $D=\sum_{i=0}^{n-1}d_i 2^i$. With the highest bit connected through $R$, the inverting weighted-resistor network gives $v_O=-\frac{R_{F}}{R}\frac{V_{REF}D}{2^{n-1}}$. For $R_{F}=R/2$ this is $v_O=-\frac{V_{REF}D}{2^{n}}$. The largest input is $2^{n}-1$, so the maximum magnitude is $\frac{2^{n}-1}{2^n}|V_{REF}|$."
    }else{
        r"把无符号输入按位权相加，得到 $D=\sum_{i=0}^{n-1}d_i 2^i$。最高位支路电阻为 $R$ 时，反相加权求和给出 $v_O=-\frac{R_{F}}{R}\frac{V_{REF}D}{2^{n-1}}$。按原页条件 $R_{F}=R/2$，得到 $v_O=-\frac{V_{REF}D}{2^{n}}$。最大输入码为 $2^{n}-1$，输出绝对值最大为 $\frac{2^{n}-1}{2^n}|V_{REF}|$。"
    }.into())
}

fn memory_banks(s: &str, en: bool) -> Option<String> {
    if !["扩展字", "地址", "片选", "并联", "地址译码器"]
        .iter()
        .all(|w| s.contains(w))
    {
        return None;
    }
    static DIM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(字宽|字数)由([1-9][0-9]{0,8})→([1-9][0-9]{0,8})[：:]([1-9][0-9]{0,4})倍")
            .unwrap()
    });
    let mut dims = [None, None];
    for c in DIM.captures_iter(s) {
        let a = c[2].parse::<u64>().ok()?;
        let b = c[3].parse::<u64>().ok()?;
        let f = c[4].parse::<u64>().ok()?;
        let slot = usize::from(&c[1] == "字数");
        if a * f != b
            || f < 2
            || !a.is_power_of_two()
            || !f.is_power_of_two()
            || dims[slot].replace((a, b, f)).is_some()
        {
            return None;
        }
    }
    let (bits, wide, parallel) = dims[0]?;
    let (depth, words, groups) = dims[1]?;
    let total = groups * parallel;
    if ![
        format!("{groups}×{parallel}={total}片"),
        format!("{parallel}×{groups}={total}片"),
    ]
    .iter()
    .any(|count| s.contains(count))
    {
        return None;
    }
    Some(if en {
        format!(
            "To expand {depth}×{bits} into {words}×{wide}, put {wide}/{bits}={parallel} chips in a bank. Within each bank they share address and chip-select lines, with different data bits. Use {words}/{depth}={groups} banks. Decode the high address bits to enable one bank at a time. The total is {groups}×{parallel}={total} chips."
        )
    } else {
        format!(
            "将 {depth}×{bits} 扩为 {words}×{wide}。先扩字宽，每组需要 {wide}÷{bits}={parallel} 片。组内地址线和片选线分别并联，各片负责不同数据位。再扩字数，需要 {words}÷{depth}={groups} 组。用高位地址译码产生各组片选信号，每次只选中一组。共需 {groups}×{parallel}={total} 片。"
        )
    })
}

pub(super) fn verify(source: &str, body: &str, en: bool) -> String {
    if !["计数器", "最小时钟周期", "权电阻", "扩展字"]
        .iter()
        .any(|s| source.contains(s))
    {
        return body.to_owned();
    }
    let src = compact(source);
    if let Some(detail) = converter_gain(&src, en).or_else(|| memory_banks(&src, en)) {
        return detail;
    }
    if src.contains("计数器")
        && let Some(result) = reset(&src, body, en).or_else(|| preset(&src, en))
    {
        return result;
    }
    timing(&src, body, en).unwrap_or_else(|| body.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_printed_conversion_gain_and_a_maximum_are_not_interchangeable() {
        let source = r"n 位权电阻网络 DAC。R_{F}=\frac{R}{2}。输出与数字量成正比，比例系数为 −\frac{V_{REF}}{2^{n}}，绝对值的变化范围为0~\frac{2^{n}−1}{2^{n}}V_{REF}。";
        let body = verify(source, "幅值为参考电压乘以2的n次方。", false);
        assert!(
            body.contains("R_{F}")
                && body.contains("2^{n-1}")
                && body.contains("2^{n}-1")
                && !body.contains("幅值为参考电压乘以"),
            "{body}"
        );
        for wrong in [
            source.replace("−\\frac", "\\frac"),
            source.replace("{R}{2}", "{R}{4}"),
            source.replace("权电阻", "T型"),
            source.replace("−1", "+1"),
        ] {
            assert_eq!(verify(&wrong, "以原图为准。", false), "以原图为准。");
        }
    }

    #[test]
    fn distinguish_word_width_expansion_from_increasing_the_address_space() {
        let src = "当需要扩展字的宽度时，将多片的地址及片选并联。当需要扩展字数时外加地址译码器。字宽由 8→16 ：2 倍。字数由 32→128 ：4 倍。需要 4×2=8片";
        let body = verify(src, "所有片的片选端全部并联。", false);
        assert!(
            body.contains("组内")
                && body.contains("译码")
                && body.contains("8 片")
                && !body.contains("全部并联"),
            "{body}"
        );
        for wrong in [
            src.replace("8片", "16片"),
            src.replace("32→128", "32→129"),
            src.replace("片选", "输出"),
            src.replace("地址译码器", "控制器"),
        ] {
            assert_eq!(verify(&wrong, "按表核对。", true), "按表核对。");
        }
    }

    #[test]
    fn correcting_a_reset_keeps_concrete_worked_values_without_dangling_claims() {
        let s = "异步复位计数器，实现模 M 加计数。从全 0 开始，到第 M+1 个状态产生复位信号，立即回到初始状态。例如模 5 时译码值为 0101。";
        let q = "到第M个状态时清零。即终态会维持整个周期。例如模 5 时译码值为 0101。";
        let fixed = verify(s, q, false);
        assert!(
            fixed.contains("0101") && !fixed.contains("整个周期"),
            "{fixed}"
        );
        assert!(!verify(s, "第 M 个状态会立即清零。模 6 比如 0110。", false).contains("0110"));
        let english = verify(
            s,
            "Decode the Mth state. It always lasts a full clock cycle.",
            true,
        );
        assert!(!english.contains("a full clock cycle"));
    }

    #[test]
    fn the_timing_bound_does_not_reinforce_a_guessed_frequency() {
        let s =
            r"最小时钟周期为高低电平脉宽之和。参数 t_{WH}=20 ns，t_{WL}=10 ns， f_{max}=35 MHz。";
        let text = verify(s, "最大频率是50MHz。", false);
        assert!(
            text.contains("33.33 MHz") && !text.contains("50MHz"),
            "{text}"
        );
        assert_eq!(verify(s, &text, false), text);
    }

    #[test]
    fn distinguish_the_ordinal_position_from_the_encoded_count() {
        let source = "同步复位计数器，实现模 M 加计数。从全 0 开始，计数到 第 M 个状态 时产生复位信号，下一次时钟有效边沿才回到初始状态。";
        let raw = "在第 M-1 个状态发出复位信号。计数值为 M-1。";
        let body = verify(source, raw, false);
        assert!(
            !body.contains("第 M-1 个状态") && body.contains("第 M 个状态") && body.contains("M-1"),
            "{body}"
        );
        let alt = source
            .replace("同步复位", "异步复位")
            .replace("第 M", "第 M+1")
            .replace("下一次时钟有效边沿才", "立即");
        let body = verify(&alt, "第 M 个状态触发复位。", false);
        assert!(body.contains("第 M+1 个状态") && body.contains('短'));
        for bad in [
            source.replace("全 0", "1001"),
            source.replace("同步", ""),
            source.replace("计数器", "采样器"),
        ] {
            assert_eq!(verify(&bad, raw, false), raw);
        }
    }
    #[test]
    fn preserve_all_loading_cases_and_check_terminal_state() {
        let src = "计数器最大模值 N，计数模值 M。异步预置： 加计数 预置值=N−(M+1) 减计数 预置值=M\n同步预置： 加计数 预置值=N−M 减计数 预置值=M−1。例 N=16 ， M=9，使用预置法。";
        let body = verify(src, "只需从第一个值开始计数。", false);
        for word in ["异步", "同步", "16-(9+1)=6", "16-9=7", "M-1", "减计数"] {
            assert!(body.contains(word), "{word} in {body}");
        }
        for bad in [
            src.replace("N−(M+1)", "N−M+1"),
            src.replace("N=16", "N=6"),
            src.replace("同步预置", "异步预置"),
            src.replace("M=9", "M=8 和 M=9"),
        ] {
            assert_eq!(verify(&bad, "其他计算。", false), "其他计算。");
        }
    }
    #[test]
    fn distinguish_the_pulse_width_ceiling_from_the_rated_limit() {
        let source = r"触发器正常工作的最小时钟周期是 t_{WH} 与 t_{WL} 之和。器件 t_{WH}=16 ns， t_{WL}=9 ns， f_{max}=32 MHz。";
        let out = verify(source, "引脚时序需要满足器件手册。", false);
        for text in ["25", "40", "32", "MHz"] {
            assert!(out.contains(text), "{out}");
        }
        for bad in [
            source.replace("16 ns", "0 ns"),
            source.replace("9 ns", "9 V"),
            source.replace("16 ns", "16 ns，t_{WH}=2 ns"),
            source.replace("之和", "之差"),
        ] {
            assert_eq!(verify(&bad, "只保留这句。", false), "只保留这句。");
        }
    }
}
