//! Exact truth tables for fully specified sums of minterms. Recover a
//! grouping from the specification without inferring any missing diagram,
//! variable order, polarity or don't-care rows.
use regex::Regex;
use std::sync::LazyLock;

pub(super) struct Problem {
    function: char,
    pub(super) variables: Vec<char>,
    pub(super) ones: u64,
    free: u64,
}

#[derive(Clone, Copy)]
struct Group {
    keep: u32,
    bits: u32,
    rows: u64,
}

fn indices(set: u64) -> String {
    (0..64)
        .filter(|n| set & (1 << n) != 0)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

impl Problem {
    pub(super) fn read(source: &str) -> Option<Self> {
        static FORM: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
            r"^([A-Z])\(([A-Z](?:,[A-Z]){1,5})\)=[Σ∑]m\(([0-9]+(?:,[0-9]+)*)\)(?:\+[Σ∑][φϕd]\(([0-9]+(?:,[0-9]+)*)\))?$"
        ).unwrap()
        });
        let mut rows = source.lines().filter(|s| s.contains(['Σ', '∑']));
        let spec = rows
            .next()?
            .trim()
            .trim_start_matches('#')
            .split_whitespace()
            .collect::<String>();
        if rows.next().is_some() {
            return None;
        }
        let c = FORM.captures(&spec)?;
        let function = c[1].chars().next()?;
        let variables = c[2]
            .chars()
            .filter(|v| v.is_ascii_uppercase())
            .collect::<Vec<_>>();
        if variables
            .iter()
            .enumerate()
            .any(|(i, v)| *v == function || variables[..i].contains(v))
        {
            return None;
        }
        let bound = 1u32 << variables.len();
        let mask = |list: &str| -> Option<u64> {
            let mut set = 0u64;
            for n in list.split(',') {
                let row = n.parse::<u32>().ok()?;
                if row >= bound || set & (1 << row) != 0 {
                    return None;
                }
                set |= 1 << row;
            }
            Some(set)
        };
        let ones = mask(&c[3])?;
        let free = match c.get(4) {
            Some(m) => mask(m.as_str())?,
            None => 0,
        };
        (ones & free == 0).then_some(Self {
            function,
            variables,
            ones,
            free,
        })
    }

    fn cover(&self) -> Option<Vec<Group>> {
        let limit = 1u32 << self.variables.len();
        let allowed = self.ones | self.free;
        let mut choices = Vec::new();
        // Each variable is zero, one, or eliminated. With at most six
        // variables there are at most 729 distinct products.
        for keep in 0..limit {
            for bits in (0..limit).filter(|bits| bits & !keep == 0) {
                let mut rows = 0u64;
                for n in 0..limit {
                    if n & keep == bits {
                        rows |= 1 << n;
                    }
                }
                if rows & !allowed == 0 && rows & self.ones != 0 {
                    choices.push(Group { keep, bits, rows });
                }
            }
        }
        let mut result = Vec::new();
        let mut missing = self.ones;
        while missing != 0 {
            let best = *choices
                .iter()
                .filter(|g| g.rows & missing != 0)
                .max_by_key(|g| ((g.rows & missing).count_ones(), g.rows.count_ones()))?;
            result.push(best);
            missing &= !best.rows;
        }
        // Recheck the products on every constrained input independently
        // of the greedy ordering. Do not claim global minimality.
        for row in 0..limit {
            let bit = 1u64 << row;
            if self.free & bit == 0
                && result.iter().any(|g| row & g.keep == g.bits) != (self.ones & bit != 0)
            {
                return None;
            }
        }
        Some(result)
    }

    fn product(&self, group: &Group) -> String {
        if group.keep == 0 {
            return "1".into();
        }
        let mut term = String::new();
        for (i, v) in self.variables.iter().enumerate() {
            let bit = 1 << (self.variables.len() - 1 - i);
            if group.keep & bit != 0 {
                if group.bits & bit != 0 {
                    term.push(*v)
                } else {
                    term.push_str(&format!("\\overline{{{v}}}"))
                }
            }
        }
        term
    }
}

/// Derive the combiner from explicit output polarity. Physical pin levels
/// are given a fresh symbol L, avoiding a double inversion when a slide
/// labels its pins with a bar. Never infer polarity from a part number.
fn decoder(claim: &str, en: bool) -> Option<String> {
    if !claim.contains("译码器") && !claim.to_ascii_lowercase().contains("decoder") {
        return None;
    }
    let s = claim.split_whitespace().collect::<String>();
    let active_low = s.contains("低电平有效译码器")
        || s.contains("译码器输出低电平有效")
        || s.contains("active-lowdecoder")
        || s.contains(r"\overline{Y_{i}}=0→Y_{i}=1=m_{i}");
    if !s.contains(['σ', 'Σ', '∑']) {
        return (s.contains("高电平译码") && s.contains("低电平译码")
            && s.contains("最小项的非") && s.contains("函数发生器")).then(|| if en {
                "Enable the decoder and map the address bits in variable order. To implement a sum of minterms, OR the selected active-high outputs. Active-low pins deliver the complements, so combine them with a NAND by De Morgan’s law.".to_string()
            } else {
                "译码器作函数发生器时，先使能并按变量顺序接地址线。实现最小项之和时，高电平有效的输出就是最小项，选中各路接或门。低电平有效的输出是最小项的非，按德摩根律将相同编号的各路接与非门，得到同一个函数。".to_string()
            });
    }
    if !active_low || s.contains("高电平有效") {
        return None;
    }
    // σ is a common PDF extraction of Σ. Accept it only inside an
    // unambiguous, complete minterm specification, never in prose.
    static SPEC: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"([A-Z]\([A-Z](?:,[A-Z]){1,5}\)=[Σ∑σ]m\([0-9]+(?:,[0-9]+)*\))").unwrap()
    });
    let mut spec = None;
    for line in claim.lines().filter(|line| line.contains(['σ', 'Σ', '∑'])) {
        let line = line.split_whitespace().collect::<String>();
        let found = SPEC.find(&line)?;
        let prefix = &line[..found.start()];
        let suffix = &line[found.end()..];
        if !(prefix.is_empty() || matches!(prefix, "解：" | "解:" | "Solution:"))
            || !(suffix.is_empty() || suffix.starts_with("=m_"))
            || suffix.contains(['σ', 'Σ', '∑'])
        {
            return None;
        }
        let canonical = found.as_str().replace(['σ', '∑'], "Σ");
        if spec.as_ref().is_some_and(|s| s != &canonical) {
            return None;
        }
        spec = Some(canonical);
    }
    let p = Problem::read(&spec?)?;
    if p.free != 0
        || !(2..=12).contains(&p.ones.count_ones())
        || p.function == 'L'
        || p.variables.contains(&'L')
    {
        return None;
    }
    let count = 1u32 << p.variables.len();
    let outputs = (0..count)
        .filter(|i| p.ones & (1 << i) != 0)
        .collect::<Vec<_>>();
    let pins = outputs
        .iter()
        .map(|i| format!("L_{{{i}}}"))
        .collect::<String>();
    for input in 0..count {
        let all_high = outputs.iter().all(|&pin| pin != input);
        if all_high == (p.ones & (1 << input) != 0) {
            return None;
        }
    }
    let vars = p.variables.iter().collect::<String>();
    let one = indices(p.ones);
    let f = p.function;
    Some(if en {
        format!(
            "Enable the decoder. Connect ${vars}$ to address bits from highest to lowest. Let $L_i=\\overline{{m_i}}$ be the actual level on active-low pin $i$. NAND outputs {one} together, ${f}=\\overline{{{pins}}}$. A selected address makes one input low. All other addresses leave all inputs high. Checked all {count} rows."
        )
    } else {
        format!(
            "先使能译码器，按 ${vars}$ 从高位到低位依次接地址线。设低有效输出端的实际电平为 $L_i=\\overline{{m_i}}$。把编号 {one} 的输出接到同一个与非门，得到 ${f}=\\overline{{{pins}}}$。地址在选中集合内时有一路为 0，与非门输出 1；其余地址使各路全为 1，输出 0。已核对全部 {count} 种输入。"
        )
    })
}

pub(super) fn explain(claim: &str, en: bool) -> Option<String> {
    if let Some(body) = decoder(claim, en) {
        return Some(body);
    }
    let text = claim.to_lowercase();
    if !["卡诺图", "逻辑函数化简", "karnaugh", "k-map"]
        .iter()
        .any(|s| text.contains(s))
    {
        return None;
    }
    // A minterm cover alone would omit a requested circuit, pin mapping
    // or restriction on which gates can be used.
    if [
        "与非门",
        "或非门",
        "实现函数",
        "数据选择器",
        "multiplexer",
        "nand gate",
        "nor gate",
        "implement",
    ]
    .iter()
    .any(|word| text.contains(word))
    {
        return None;
    }
    let p = Problem::read(claim)?;
    let groups = p.cover()?;
    let width = p.variables.len();
    let variables = p.variables.iter().collect::<String>();
    let one = indices(p.ones);
    let unspecified = if p.free == 0 {
        String::new()
    } else if en {
        format!(" Rows {} are don't-cares.", indices(p.free))
    } else {
        format!("第 {} 项为任意项，需要时可并入。", indices(p.free))
    };
    let formula = groups
        .iter()
        .map(|g| p.product(g))
        .collect::<Vec<_>>()
        .join("+");
    let rows = (1u32 << width) - p.free.count_ones();
    let f = p.function;
    let example = groups.iter().max_by_key(|g| g.rows.count_ones())?;
    let group = indices(example.rows);
    let product = p.product(example);
    Some(if en {
        format!(
            "Number rows in ${variables}$ order, most significant bit first. Place ones at {one}.{unspecified} Group adjacent cells and keep only fixed variables. For example, rows {group} give ${product}$. A cover is ${f}={formula}$. Checked all {rows} specified rows."
        )
    } else {
        format!(
            "按 ${variables}$ 从高位到低位编号，最小项 {one} 置 1。{unspecified}圈组时只保留组内不变的变量。例如第 {group} 项对应 ${product}$。一种覆盖为 ${f}={formula}$。已对 {rows} 个确定输入逐行验算。"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simplification_does_not_replace_implementation_or_device_constraints() {
        for goal in [
            "两级与非门",
            "两级或非门",
            "用指定器件实现函数",
            "数据选择器",
        ] {
            let source = format!("{goal} 卡诺图\nF(X,Y,Z)=Σm(0,1,3,7)");
            assert!(explain(&source, false).is_none(), "{source}");
        }
    }

    #[test]
    fn decode_whole_active_low_product_with_order_and_enable_explicit() {
        let general = "译码器作函数发生器，高电平译码的输出对应最小项，低电平译码对应最小项的非。";
        let body = explain(general, false).unwrap();
        assert!(body.contains("或门") && body.contains("与非门"));
        let source = "用低电平有效译码器实现函数\nZ(X, Y, W)= σ m(1, 2, 5)\n解：Z(X,Y,W)= σ m(1,2,5)=m_{1}+m_{2}+m_{5}";
        let worked = explain(source, false).unwrap();
        assert!(worked.contains(r"Z=\overline{L_{1}L_{2}L_{5}}"), "{worked}");
        assert!(worked.contains("XYW") && worked.contains("使能"));
        assert!(worked.contains("8") && worked.contains("与非门"));
        let inverted = source
            .replace("低电平有效", "")
            .replace("解：", "\\overline{Y_{i}} = 0→Y_{i} = 1= m_{i}\n解：");
        assert_eq!(explain(&inverted, true), explain(source, true));
        for invalid in [
            source.replace("低电平有效", ""),
            source.replace("低电平有效", "高电平有效"),
            source.replacen("1,2,5", "1,3,5", 1),
            source.replace("5)", "9)"),
            source.replace("σ m", "σ M"),
            source.replace("5)", "5)+∑d(3)"),
            source.replace("译码器", "编码器"),
            format!("{source}\nV(X,Y,W)=∑m(4,5)"),
        ] {
            assert!(explain(&invalid, false).is_none(), "{invalid}");
        }
    }

    #[test]
    fn prove_cover_on_all_specified_rows_even_when_the_model_invents_a_group() {
        for (spec, width, expected, free) in [
            (
                "F(A,B,C,D)=∑m(0,2,5,6,7,9,10,14,15)",
                4,
                vec![0, 2, 5, 6, 7, 9, 10, 14, 15],
                vec![],
            ),
            (
                "F(A,B,C,D)=∑m(5,6,7,8,9)+∑ϕ(10,11,12,13,14,15)",
                4,
                vec![5, 6, 7, 8, 9],
                vec![10, 11, 12, 13, 14, 15],
            ),
            ("Y(C,B,A)=Σm(3,5,6,7)", 3, vec![3, 5, 6, 7], vec![]),
            ("Z(P,Q)=Σm(0,1,2,3)", 2, vec![0, 1, 2, 3], vec![]),
        ] {
            let claim = format!("卡诺图化简法\n{spec}\n解：");
            let problem = Problem::read(&claim).unwrap();
            let groups = problem.cover().unwrap();
            for row in 0..1u32 << width {
                if free.contains(&row) {
                    continue;
                }
                let value = groups.iter().any(|g| row & g.keep == g.bits);
                assert_eq!(value, expected.contains(&row), "{spec} {row}");
            }
            let text = explain(&claim, false).unwrap();
            assert!(text.contains("逐行") && !text.contains("算法保证最简"));
            assert!(explain(&claim, true).unwrap().contains("rows"));
        }
    }

    #[test]
    fn no_assumptions_on_incomplete_ambiguous_or_unsupported_pages() {
        for bad in [
            "F(A,B)=∑M(1,2)",
            "F(A,A)=∑m(0,3)",
            "F(A,B)=∑m(0,2,4)",
            "F(A,B)=∑m(0,2)+∑φ(1,2)",
            "F(A,B)=∑m(0,2)+?",
            "F(A,B)=∑m(0,2)\nX(A,B)=∑m(1)",
            "F(A,B)=∑m(1,2)\n+∑φ(0)",
            "F(A,B)=∑m(1,2,2)",
            "F(A,B,C,D,E,G,H,I)=∑m(0,255)",
        ] {
            assert!(explain(&format!("卡诺图\n{bad}"), false).is_none(), "{bad}");
        }
        assert!(explain("F(A,B)=∑m(1,2)", false).is_none());
    }
}
