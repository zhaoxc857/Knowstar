//! Use complete truth tables or algebraic steps proved from one source.
//! Never execute generated code or fill out an incomplete or ambiguous table.
use std::collections::BTreeSet;

fn compact(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

fn literal(v: char, invert: bool) -> String {
    if invert {
        format!("\\overline{{{v}}}")
    } else {
        v.to_string()
    }
}

fn indices(rows: &[usize]) -> String {
    rows.iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

/// Each input must occur exactly once in a single-output truth table.
/// The displayed order of the variables fixes the binary index.
fn table(claim: &str, en: bool) -> Option<String> {
    let key = claim.to_lowercase();
    if !["最小项", "最大项", "minterm", "maxterm"]
        .iter()
        .any(|t| key.contains(t))
    {
        return None;
    }
    let blocks = claim.split("\n\n").map(compact).collect::<Vec<_>>();
    let mut found = None;
    for (pos, head) in blocks.iter().enumerate() {
        if !(3..=6).contains(&head.len())
            || !head.bytes().all(|c| c.is_ascii_uppercase())
            || head.chars().collect::<BTreeSet<_>>().len() != head.len()
        {
            continue;
        }
        let width = head.len() - 1;
        let size = 1 << width;
        let rows = blocks[pos + 1..]
            .iter()
            .take_while(|s| s.len() == head.len() && s.bytes().all(|c| matches!(c, b'0' | b'1')))
            .collect::<Vec<_>>();
        if rows.len() != size {
            continue;
        }
        if found.is_some() {
            return None;
        }
        let mut values = vec![None; size];
        for row in rows {
            let n = usize::from_str_radix(&row[..width], 2).ok()?;
            if values[n].replace(row.as_bytes()[width] == b'1').is_some() {
                return None;
            }
        }
        let (ones, zeros): (Vec<_>, Vec<_>) = (0..size).partition(|&i| values[i] == Some(true));
        let yes = *ones.first()?;
        let no = *zeros.first()?;
        let (vars, f) = head.split_at(width);
        let term = |n: usize, max: bool| {
            vars.chars()
                .enumerate()
                .map(|(i, v)| {
                    let high = n & (1 << (width - i - 1)) != 0;
                    literal(v, high == max)
                })
                .collect::<Vec<_>>()
                .join(if max { "+" } else { "" })
        };
        let a = term(yes, false);
        let b = term(no, true);
        let form = format!(
            "{f}=\\sum m({})=\\prod M({})",
            indices(&ones),
            indices(&zeros)
        );
        let intro = claim
            .split("\n\n")
            .take(pos)
            .map(|s| s.trim().trim_start_matches('#').trim())
            .find(|s| {
                (s.starts_with("例") || s.starts_with("Example"))
                    && s.chars().count() <= 100
                    && !s.contains(['$', '\\', '<', '>', '\n', '~', '\u{60}'])
            });
        let mut body = if en {
            format!(
                "Read ${vars}$ from most to least significant. OR the minterms for output 1, and AND the maxterms for output 0. Both give ${form}$. Row {yes} ({yes:0width$b}) gives $m_{{{yes}}}={a}$, true only there. Row {no} ({no:0width$b}) gives $M_{{{no}}}={b}$, false only there."
            )
        } else {
            format!(
                "按 ${vars}$ 从高位到低位编号。输出为 1 的行取最小项再相或，输出为 0 的行取最大项再相与，两种写法为 ${form}$。例如第 {yes} 项（{yes:0width$b}）对应 $m_{{{yes}}}={a}$，仅该行取 1。第 {no} 项（{no:0width$b}）对应 $M_{{{no}}}={b}$，仅该行取 0。"
            )
        };
        if let Some(line) = intro.filter(|s| en == s.starts_with("Example")) {
            let sentence = line.trim_end_matches(['。', '.']);
            let stop = if en { "." } else { "。" };
            body = format!("{sentence}{stop} {body}");
        }
        found = Some(body);
    }
    found
}

// A u64 stores all possible outputs for at most six inputs. Juxtaposition
// means AND, + means OR. Unknown notation invalidates the whole expression.
struct Space {
    columns: Vec<(char, u64)>,
    rows: u32,
    all: u64,
}

impl Space {
    fn new(expr: &str) -> Option<Self> {
        let inputs = expr
            .chars()
            .filter(char::is_ascii_uppercase)
            .collect::<BTreeSet<_>>();
        if !(1..=6).contains(&inputs.len()) || expr.len() > 300 {
            return None;
        }
        let rows = 1u32 << inputs.len();
        let all = u64::MAX >> (64 - rows);
        let columns = inputs
            .into_iter()
            .enumerate()
            .map(|(k, v)| {
                (
                    v,
                    (0..rows)
                        .filter(|i| (i >> k) & 1 != 0)
                        .fold(0u64, |a, i| a | (1 << i)),
                )
            })
            .collect();
        Some(Self { columns, rows, all })
    }

    fn eval(&self, expr: &str) -> Option<u64> {
        if expr.len() > 300 || !expr.is_ascii() {
            return None;
        }
        let mut rest = expr;
        let result = self.parse(&mut rest, 0)?;
        rest.is_empty().then_some(result)
    }

    fn parse(&self, rest: &mut &str, depth: u8) -> Option<u64> {
        if depth > 10 {
            return None;
        }
        let mut sum = 0;
        let mut product = self.all;
        let mut have = false;
        while let Some(c) = rest.chars().next() {
            if c == ')' || c == '}' {
                break;
            }
            if c == '+' {
                if !have {
                    return None;
                }
                sum |= product;
                product = self.all;
                have = false;
                *rest = &rest[1..];
                continue;
            }
            let value = if let Some(sub) = rest.strip_prefix('(') {
                *rest = sub;
                let a = self.parse(rest, depth + 1)?;
                *rest = rest.strip_prefix(')')?;
                a
            } else if let Some(sub) = rest.strip_prefix(r"\overline{") {
                *rest = sub;
                let a = self.parse(rest, depth + 1)?;
                *rest = rest.strip_prefix('}')?;
                self.all ^ a
            } else {
                *rest = &rest[1..];
                match c {
                    '0' => 0,
                    '1' => self.all,
                    _ => self.columns.iter().find(|(name, _)| *name == c)?.1,
                }
            };
            product &= value;
            have = true;
        }
        have.then_some(sum | product)
    }
}

/// An equation marked for proof is trusted only after comparing both sides
/// for every input. Omit OCR fragments and unverified steps.
fn proof(claim: &str, en: bool) -> Option<String> {
    if !claim.contains("证明") && !claim.contains("求证") && !claim.contains("Prove") {
        return None;
    }
    let equation = claim.lines().map(compact).find(|s| {
        s.split_once('=').is_some_and(|(a, b)| {
            a.len() > 1 && !b.is_empty() && a.contains('+') && b.contains('+') && s.is_ascii()
        })
    })?;
    let (left, right) = equation.split_once('=')?;
    let space = Space::new(&equation)?;
    let bits = space.eval(left)?;
    if space.eval(right)? != bits {
        return None;
    }
    let mut steps = vec![right.to_owned()];
    for line in claim.lines().map(compact) {
        if let Some(v) = line.strip_prefix('=')
            && steps.len() < 5
            && v != left
            && !steps.iter().any(|s| s == v)
            && space.eval(v) == Some(bits)
        {
            steps.push(v.to_owned());
        }
    }
    if steps.len() < 2 {
        return None;
    }
    steps.push(left.to_owned());
    let chain = steps.join("=");
    let n = space.rows;
    let k = bits.count_ones();
    let method = if claim.contains("吸收律") && claim.contains("分配律") {
        if en {
            "Expand by distributivity, combine repeated factors and absorb terms already covered. "
        } else {
            "先按分配律展开，合并重复的因子，再利用吸收律消去已被覆盖的项。"
        }
    } else {
        ""
    };
    Some(if en {
        format!(
            "To verify ${equation}$, start from the right. {method}${chain}$. All {n} input assignments agree at each step, with {k} high outputs."
        )
    } else {
        format!(
            "验证 ${equation}$ 时从右边入手。{method}逐步得到 ${chain}$。对全部 {n} 组输入逐行核对，每一步的结果都相同，其中 {k} 组输出为 1。"
        )
    })
}

fn absorption(claim: &str, en: bool) -> Option<String> {
    if !claim.contains("吸收法") && !claim.contains("absorption law") {
        return None;
    }
    let mut formulas = claim.lines().map(compact).filter(|s| {
        s.split_once('=').is_some_and(|(lhs, rhs)| {
            lhs.len() == 1
                && lhs.as_bytes()[0].is_ascii_uppercase()
                && !rhs.contains(['(', ')', '='])
                && rhs.contains('+')
                && !rhs.contains(lhs)
        })
    });
    let formula = formulas.next()?;
    if formulas.any(|s| s != formula) {
        return None;
    }
    let (f, rhs) = formula.split_once('=')?;
    let space = Space::new(rhs)?;
    let expected = space.eval(rhs)?;
    let mut terms = rhs
        .split('+')
        .map(|s| Some((s, space.eval(s)?)))
        .collect::<Option<Vec<_>>>()?;
    let mut cuts = Vec::new();
    for i in (0..terms.len()).rev() {
        let (name, bits) = terms[i];
        let rest = terms
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .fold(0, |acc, (_, (_, v))| acc | v);
        if rest == expected && terms.len() > 1 {
            let covers = terms
                .iter()
                .enumerate()
                .filter(|(j, (_, v))| *j != i && bits & v != 0)
                .map(|(_, (s, _))| *s)
                .collect::<Vec<_>>();
            if covers.is_empty() {
                return None;
            }
            cuts.push((name, covers.join("+")));
            terms.remove(i);
        }
    }
    if cuts.is_empty() || cuts.len() > 5 {
        return None;
    }
    let reduced = terms.iter().map(|(s, _)| *s).collect::<Vec<_>>().join("+");
    if space.eval(&reduced)? != expected {
        return None;
    }
    let n = space.rows;
    let mut body = if en {
        format!(
            "Absorption uses $X+XY=X$ because whenever $XY$ is 1, $X$ is already 1. For ${formula}$, remove one redundant term at a time. "
        )
    } else {
        format!(
            "吸收律 $X+XY=X$ 成立，因为 $XY$ 为 1 的输入已被 $X$ 覆盖。对 ${formula}$，一次只消去一个冗余项。"
        )
    };
    for (name, other) in cuts {
        if en {
            body.push_str(&format!("Whenever ${name}$ is 1, ${other}$ is also 1. "))
        } else {
            body.push_str(&format!(
                "当 ${name}$ 为 1 时，${other}$ 已为 1，故可消去 ${name}$。"
            ))
        }
    }
    if en {
        body.push_str(&format!(
            "This gives ${f}={reduced}$ with identical outputs on all {n} rows."
        ));
    } else {
        body.push_str(&format!(
            "得到 ${f}={reduced}$，全部 {n} 组输入上的输出均与原式一致。"
        ));
    }
    Some(body)
}

fn gate(mask: u8, a: &str, b: &str) -> Option<(String, &'static str, &'static str)> {
    Some(match mask {
        8 => (format!("{a}{b}"), "与门", "AND"),
        7 => (format!("\\overline{{{a}{b}}}"), "与非门", "NAND"),
        14 => (format!("{a}+{b}"), "或门", "OR"),
        1 => (format!("\\overline{{{a}+{b}}}"), "或非门", "NOR"),
        6 => (format!("{a}\\oplus {b}"), "异或门", "XOR"),
        9 => (format!("\\overline{{{a}\\oplus {b}}}"), "同或门", "XNOR"),
        _ => return None,
    })
}

/// A missing inline image can leave two adjacent letters where a gate
/// symbol belonged. Derive the operator from all four rows, and require
/// the gate name in the source to agree with the result.
pub(super) fn named_gate(claim: &str, en: bool) -> Option<(String, u8)> {
    if !claim.contains("真值表") {
        return None;
    }
    let gates = [("同或门", 9), ("异或门", 6), ("与非门", 7), ("或非门", 1)];
    let mut names = gates.iter().filter(|(name, _)| claim.contains(name));
    let &(name, expected) = names.next()?;
    if names.next().is_some() {
        return None;
    }
    let parts = claim.split("\n\n").map(compact).collect::<Vec<_>>();
    let mut body = None;
    for (i, head) in parts.iter().enumerate() {
        if head.len() != 3
            || !head.bytes().all(|v| v.is_ascii_uppercase())
            || head.chars().collect::<BTreeSet<_>>().len() != 3
        {
            continue;
        }
        let rows = parts[i + 1..]
            .iter()
            .take_while(|r| r.len() == 3 && r.bytes().all(|b| matches!(b, b'0' | b'1')))
            .collect::<Vec<_>>();
        if rows.len() != 4 {
            continue;
        }
        let mut seen = 0u8;
        let mut bits = 0u8;
        for row in rows {
            let mask = 1u8 << u8::from_str_radix(&row[..2], 2).ok()?;
            if seen & mask != 0 {
                return None;
            }
            seen |= mask;
            if row.ends_with('1') {
                bits |= mask;
            }
        }
        if bits != expected || body.is_some() {
            return None;
        }
        let a = &head[0..1];
        let b = &head[1..2];
        let f = &head[2..];
        let (op, zh, eng) = gate(bits, a, b)?;
        if zh != name {
            return None;
        }
        let high = (0..4)
            .filter(|i| bits & (1 << i) != 0)
            .map(|i| format!("{i:02b}"))
            .collect::<Vec<_>>()
            .join(", ");
        body = Some(if en {
            format!(
                "For ${a}{b}$, the only input pairs giving output 1 are {high}. All other pairs give 0. The four rows identify {eng}, ${f}={op}$."
            )
        } else {
            format!(
                "按 ${a}{b}$ 的顺序读真值表，只有输入为 {high} 时输出 1，其他组合输出 0。核对四种输入后可得{zh}的表达式 ${f}={op}$。"
            )
        });
    }
    body.map(|explanation| (explanation, expected))
}

pub(super) fn explain(claim: &str, en: bool) -> Option<String> {
    outputs(claim, en)
        .or_else(|| named_gate(claim, en).map(|(text, _)| text))
        .or_else(|| table(claim, en))
        .or_else(|| {
            let logic = ["逻辑代数", "代数化简", "boolean algebra", "Boolean algebra"];
            if !logic.iter().any(|s| claim.contains(s)) {
                return None;
            }
            proof(claim, en).or_else(|| absorption(claim, en))
        })
}

/// Accept only a grouped pair of inputs, followed by separately named
/// output columns. Row order does not affect the derived logic.
fn outputs(claim: &str, en: bool) -> Option<String> {
    if !claim.contains('|') || !["门", "gate", "Gate"].iter().any(|s| claim.contains(s)) {
        return None;
    }
    let cells = |s: &str| -> Vec<String> {
        s.trim()
            .strip_prefix('|')
            .and_then(|s| s.strip_suffix('|'))
            .into_iter()
            .flat_map(|s| s.split('|'))
            .map(compact)
            .collect()
    };
    let mut data = None;
    for block in claim.split("\n\n") {
        let mut lines = block.lines();
        let names = cells(lines.next().unwrap_or_default());
        if !(3..=5).contains(&names.len())
            || names[0].len() != 2
            || !names[0].chars().all(|c| c.is_ascii_uppercase())
        {
            continue;
        }
        let a = &names[0][..1];
        let b = &names[0][1..];
        if data.is_some()
            || a == b
            || names.iter().collect::<BTreeSet<_>>().len() != names.len()
            || names[1..].iter().any(|name| {
                name == a
                    || name == b
                    || name.is_empty()
                    || name.len() > 3
                    || !name.as_bytes()[0].is_ascii_uppercase()
                    || !name[1..].bytes().all(|c| c.is_ascii_digit())
            })
        {
            return None;
        }
        let bars = cells(lines.next()?);
        if bars.len() != names.len() || !bars.iter().all(|s| s == "---") {
            return None;
        }
        let mut seen = 0u8;
        let mut bits = vec![0u8; names.len() - 1];
        for line in lines {
            let row = cells(line);
            if row.len() != names.len() || !matches!(row[0].as_str(), "00" | "01" | "10" | "11") {
                return None;
            }
            let mask = 1u8 << u8::from_str_radix(&row[0], 2).ok()?;
            if seen & mask != 0 {
                return None;
            }
            seen |= mask;
            for (bit, cell) in bits.iter_mut().zip(&row[1..]) {
                match cell.as_str() {
                    "0" => (),
                    "1" => *bit |= mask,
                    _ => return None,
                }
            }
        }
        if seen != 15 {
            return None;
        }
        let mut body = if en {
            format!("Read the output columns separately for ${a}{b}$ in the order 00, 01, 10, 11.")
        } else {
            format!("按 ${a}{b}$ 为 00、01、10、11 的顺序，逐列判断输出。")
        };
        for (name, mask) in names[1..].iter().zip(bits) {
            let f = if name.len() == 1 {
                name.clone()
            } else {
                format!("{}_{{{}}}", &name[..1], &name[1..])
            };
            let (expr, zh, eng) = gate(mask, a, b)?;
            let values: String = (0..4)
                .map(|i| if (mask >> i) & 1 == 1 { '1' } else { '0' })
                .collect();
            if en {
                body.push_str(&format!(
                    " ${f}$ reads {values}, so it is {eng}, ${f}={expr}$."
                ));
            } else {
                body.push_str(&format!(
                    " ${f}$ 依次为 {values}，对应{zh}，即 ${f}={expr}$。"
                ));
            }
        }
        data = Some(body);
    }
    data
}

/// Reject only fully parsed identities in a Boolean lesson. Definitions,
/// conditional equations and examples of errors are not identities.
pub(super) fn false_identity(sentence: &str) -> bool {
    if !sentence.contains('=')
        || !sentence.contains('+')
        || [
            "不成立",
            "错误",
            "反例",
            "条件",
            "假设",
            "若",
            "incorrect",
            "false",
            "invalid",
            " if ",
        ]
        .iter()
        .any(|s| sentence.contains(s))
    {
        return false;
    }
    let is_term = |x: char| {
        x.is_ascii_uppercase()
            || matches!(
                x,
                '0' | '1'
                    | '+'
                    | '('
                    | ')'
                    | '{'
                    | '}'
                    | '='
                    | '\\'
                    | 'o'
                    | 'v'
                    | 'e'
                    | 'r'
                    | 'l'
                    | 'i'
                    | 'n'
            )
    };
    sentence
        .split(|c: char| !is_term(c) && c != ' ')
        .any(|part| {
            let part = compact(part);
            let Some((a, b)) = part.split_once('=') else {
                return false;
            };
            if !a.contains('+') || !a.chars().any(|v| v.is_ascii_uppercase() && b.contains(v)) {
                return false;
            }
            let Some(space) = Space::new(&part) else {
                return false;
            };
            matches!((space.eval(a),space.eval(b)),(Some(lhs),Some(rhs)) if lhs!=rhs)
        })
}

/// A checked formula does not justify an invented worked example. Validate
/// simultaneous scalar assignments only. If two cases overlap or an input
/// is missing, there is no unique row to compare.
pub(super) fn invalid_values(claim: &str, sentence: &str) -> bool {
    use std::collections::BTreeMap;
    use std::sync::LazyLock;

    if !claim.contains('=')
        || sentence.matches('=').count() < 2
        || [
            "不成立",
            "错误",
            "反例",
            "假设",
            "incorrect",
            "false",
            "counterexample",
        ]
        .iter()
        .any(|s| sentence.contains(s))
    {
        return false;
    }
    static BIND: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"([A-Z])\s*=\s*([01])").unwrap());
    let raw = sentence.replace('$', "");
    let mut bindings = BTreeMap::new();
    for c in BIND.captures_iter(&raw) {
        let m = c.get(0).unwrap();
        if raw[..m.start()].ends_with(|x: char| x.is_ascii_alphanumeric() || "_^{".contains(x))
            || raw[m.end()..]
                .starts_with(|x: char| x.is_ascii_alphanumeric() || ".+-_*/^=".contains(x))
        {
            continue;
        }
        if bindings
            .insert(c[1].as_bytes()[0] as char, &c[2] == "1")
            .is_some()
        {
            return false;
        }
    }
    if bindings.len() < 2 {
        return false;
    }
    let mut invalid = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut duplicate = BTreeSet::new();
    for line in claim.lines().filter(|line| line.contains('=')) {
        let formula = compact(line.trim_start_matches([' ', '#'])).replace(['$', '·', '∙'], "");
        let Some((lhs, rhs)) = formula.split_once('=') else {
            continue;
        };
        if lhs.len() != 1 || !lhs.as_bytes()[0].is_ascii_uppercase() {
            continue;
        }
        let y = lhs.as_bytes()[0] as char;
        let Some(value) = bindings.get(&y) else {
            continue;
        };
        if !seen.insert(y) {
            duplicate.insert(y);
            continue;
        }
        if rhs.contains(y) {
            continue;
        }
        let Some(space) = Space::new(rhs) else {
            continue;
        };
        let Some(mask) = space.eval(rhs) else {
            continue;
        };
        let row = space
            .columns
            .iter()
            .enumerate()
            .try_fold(0usize, |bits, (i, (x, _))| {
                bindings.get(x).map(|v| bits | (usize::from(*v) << i))
            });
        if let Some(row) = row
            && (mask & (1u64 << row) != 0) != *value
        {
            invalid.insert(y);
        }
    }
    invalid.difference(&duplicate).next().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_fully_specified_values_against_explicit_source_equations() {
        let src = "逻辑电路图\n\nY=\\overline{AC+B}\n\nZ=A\\overline{B}";
        assert!(invalid_values(src, "若 A=1，B=0，C=1，则 Y=1。"));
        assert!(invalid_values(src, "若 A=1，B=0，C=1，则 Y=0，Z=0。"));
        for ok in [
            "如果 A=1，B=0，则 Y=1。",
            "若 A=1，B=0，C=1，则 Y=0，Z=1。",
            "若 A=1，B=0，C=1，则 Y=0，交换后 Y=1。",
            "若 A=1，B=0，C=1，则 Y=10。",
            "若 A=1，B=0，C=1，则 Y=1 是错误的。",
        ] {
            assert!(!invalid_values(src, ok), "{ok}");
        }
        assert!(!invalid_values(
            &format!("{src}\n\nY=A+B"),
            "A=1，B=0，C=1，Y=1。"
        ));
    }

    #[test]
    fn duplicated_input_equations_preserve_unambiguous_absorption() {
        let s = "逻辑代数 吸收法\nF=AB+ABC\n例\nF=AB+ABC";
        assert!(explain(s, false).unwrap().contains("F=AB"));
        assert!(explain(&format!("{s}\nF=AB+AC"), false).is_none());
    }

    #[test]
    fn missing_gate_symbol_can_be_checked_with_a_complete_truth_table() {
        let s = "同或门 真值表\n\nX Y Z\n\n0 0 1\n\n1 0 0\n\n1 1 1\n\n0 1 0";
        let body = explain(s, false).unwrap();
        assert!(body.contains("同或") && body.contains(r"Z=\overline{X\oplus Y}"));
        assert!(explain(&s.replace("0 1 0", "0 1 1"), false).is_none());
        assert!(explain(&s.replace("0 1 0", "0 0 1"), false).is_none());
    }

    const PAIR: &str = "两输入逻辑门\n\n| A B | F1 | F2 |\n| --- | --- | --- |\n| 1 0 | 0 | 1 |\n| 0 0 | 1 | 0 |\n| 0 1 | 0 | 1 |\n| 1 1 | 0 | 1 |";

    #[test]
    fn separate_outputs_of_a_complete_table_even_when_rows_are_unsorted() {
        let body = explain(PAIR, false).unwrap();
        assert!(body.contains(r"F_{1}=\overline{A+B}"));
        assert!(body.contains("F_{2}=A+B"));
        assert!(body.contains("或非") && body.contains("或门"));
        let xor = PAIR
            .replace("1 1 | 0 | 1", "1 1 | 1 | 0")
            .replace("F1", "D")
            .replace("F2", "E");
        let body = explain(&xor, true).unwrap();
        assert!(body.contains("XNOR") && body.contains("XOR"));
        assert!(body.contains(r"E=A\oplus B"));
        for invalid in [
            PAIR.replace("1 1", "0 1"),
            PAIR.replace("1 0 | 0", "1 0 | X"),
            PAIR.replace("A B", "A A"),
            PAIR.replace("F2", "F1"),
            PAIR.replace("F2", "A"),
            PAIR.replace("F2", "ready)"),
            PAIR.replace("1 1 | 0 | 1 |", "1 1 | 0 | 1 |\n| 1 1 | 0 | 0 |"),
            format!("{PAIR}\n\n{PAIR}"),
            PAIR.replace("逻辑门", "样例"),
        ] {
            assert!(explain(&invalid, false).is_none(), "{invalid}");
        }
    }

    #[test]
    fn a_false_boolean_identity_in_prose_is_not_allowed_to_reach_the_student() {
        assert!(false_identity("利用代数公式 A+AB=A+B 化简。"));
        assert!(false_identity(r"由 $X+\overline{X}Y=X$ 可知。"));
        for valid in [
            r"利用 $A+\overline{A}B=A+B$ 化简。",
            r"根据 $X+XY=X$。",
            "函数 F=A+B 可由门实现。",
            "给定 A=B，B=0。",
            "N=10，故取 10。",
            "A+AB=A+B 不成立。",
            "F(A,B)=A+B。",
            "A+B=C+D。",
        ] {
            assert!(!false_identity(valid), "{valid}");
        }
    }
}
