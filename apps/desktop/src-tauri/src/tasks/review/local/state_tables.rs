//! Recover state transitions only from complete, consistent tables.
//! Input combinations are indexed by the printed header, independent of
//! row ordering. Unsupported conventions stay with the normal text path.

fn logic(row: &[&str], label: &str) -> Option<[bool; 2]> {
    let pair = match *row.last()? {
        "0" if label == "置0" => [false, false],
        "1" if label == "置1" => [true, true],
        "Q^{n}" if label == "保持" => [false, true],
        r"\overline{Q^{n}}" if label == "翻转" => [true, false],
        _ => return None,
    };
    Some(pair)
}

fn characteristic(kind: &str, rows: &[Vec<&str>], en: bool) -> Option<String> {
    let width = kind.len();
    let count = 1usize << width;
    if rows.len() != count + 1 {
        return None;
    }
    let mut table = vec![None; count];
    let mut disabled = false;
    for row in rows {
        if row.len() < width + 3 {
            return None;
        }
        let pair = logic(&row[..width + 2], &row[width + 2..].join(""))?;
        match row[0] {
            "0" if !disabled
                && row[1..=width].iter().all(|s| *s == "×")
                && pair == [false, true] =>
            {
                disabled = true
            }
            "1" => {
                let bits = row[1..=width].join("");
                if bits.len() != width || !bits.bytes().all(|b| b == b'0' || b == b'1') {
                    return None;
                }
                let n = usize::from_str_radix(&bits, 2).ok()?;
                if table[n].replace(pair).is_some() {
                    return None;
                }
            }
            _ => return None,
        }
    }
    // Prove the equation for both current states in every row, including
    // hold and toggle. A visually similar inverted column cannot pass.
    if !disabled {
        return None;
    }
    for (i, pair) in table.into_iter().enumerate() {
        for (q, actual) in [false, true].into_iter().zip(pair?) {
            let low = i & 1 != 0;
            let predict = match kind {
                "JK" => (i & 2 != 0 && !q) || (!low && q),
                "T" => low ^ q,
                "D" => low,
                _ => return None,
            };
            if predict != actual {
                return None;
            }
        }
    }
    let detail = match (kind, en) {
        ("JK", true) => {
            r"Read JK in order. 00 holds, 01 resets, 10 sets, and 11 toggles. When the old state is 0 the next state equals J. When it is 1 the next state equals NOT K. Thus $Q^{n+1}=J\overline{Q^{n}}+\overline{K}Q^{n}$."
        }
        ("JK", false) => {
            r"按 JK 的顺序，00 保持、01 清零、10 置一、11 翻转。现态为 0 时次态取 J，现态为 1 时次态取 K 的反，合并为 $Q^{n+1}=J\overline{Q^{n}}+\overline{K}Q^{n}$。"
        }
        ("T", true) => {
            r"T=0 holds and T=1 toggles, so $Q^{n+1}=T\oplus Q^{n}$. For T fixed at 1 each effective trigger complements the previous state."
        }
        ("T", false) => {
            r"T=0 时保持，T=1 时翻转，恰好是输入与现态的异或，故 $Q^{n+1}=T\oplus Q^{n}$。若 T 恒为 1，每次有效触发都对现态取反。"
        }
        ("D", true) => {
            r"The output follows D for the entire active level, $Q^{n+1}=D$. This is a transparent latch, not a sample at just one edge."
        }
        ("D", false) => {
            r"整个有效电平期间输出跟随 D，$Q^{n+1}=D$。这是透明锁存，分析波形时要看整个有效区间内 D 的变化。"
        }
        _ => return None,
    };
    let start = if en {
        "For CP=0 the current state is held. For CP=1 the table gives these transitions."
    } else {
        "CP=0 时保持现态。CP=1 时，按表中的输入组合判断次态。"
    };
    Some(format!("{start} {detail}"))
}

fn excitation(labels: &str, rows: &[Vec<&str>], en: bool) -> Option<String> {
    if rows.len() != 4 {
        return None;
    }
    let mut transitions = [None, None, None, None];
    for row in rows {
        if row.len() != 4 || !row[2..].iter().all(|s| matches!(*s, "0" | "1" | "×")) {
            return None;
        }
        let n = match (row[0], row[1]) {
            ("0", "0") => 0,
            ("0", "1") => 1,
            ("1", "0") => 2,
            ("1", "1") => 3,
            _ => return None,
        };
        if transitions[n].replace(row[2..].join("")).is_some() {
            return None;
        }
    }
    let values = transitions
        .into_iter()
        .collect::<Option<Vec<_>>>()?
        .join("、");
    Some(if en {
        format!(
            "An excitation table works backwards from current and next state to required inputs. For 0→0, 0→1, 1→0, 1→1 the {labels} input pairs are {}, in that order. A × is a don't-care, so either 0 or 1 is allowed in that position.",
            values.replace('、', ", ")
        )
    } else {
        format!(
            "激励表由现态和目标次态反推输入。按 0→0、0→1、1→0、1→1 的顺序，{labels} 两列依次为 {values}。× 表示该位无关，可取 0 或 1。读表要先确定状态转换，再看表头中的输入顺序。"
        )
    })
}

fn edge_d(claim: &str, rows: &[Vec<&str>], en: bool) -> Option<String> {
    let edge = if claim.contains("正边沿") {
        "↑"
    } else if claim.contains("负边沿") {
        "↓"
    } else {
        return None;
    };
    if !claim.contains("异步") || !claim.contains("不能同时") || rows.len() != 6 {
        return None;
    }
    let mut slots = [false; 6];
    for row in rows {
        let slot = match row.as_slice() {
            ["0", "1", "×", "×", "1", "0"] => 0,
            ["1", "0", "×", "×", "0", "1"] => 1,
            ["0", "0", ..] if row[2..].join("").replace('＊', "*") == "××1*1*" => 2,
            ["1", "1", e, "0", "0", "1"] if *e == edge => 3,
            ["1", "1", e, "1", "1", "0"] if *e == edge => 4,
            ["1", "1", hold, "×", "Q^{n}", r"\overline{Q^{n}}"] if matches!(*hold, "0" | "1") => 5,
            _ => return None,
        };
        if std::mem::replace(&mut slots[slot], true) {
            return None;
        }
    }
    let rising = edge == "↑";
    Some(if en {
        let edge = if rising { "rising" } else { "falling" };
        format!(
            "The active-low asynchronous set and reset inputs take priority. Low set alone forces 1, low reset alone forces 0, and both low is forbidden. With both high, sample D on the {edge} edge of CP, $Q^{{n+1}}=D$. Hold the previous state between effective edges. The complementary output has the opposite value."
        )
    } else {
        let edge = if rising { "上升沿" } else { "下降沿" };
        format!(
            "先检查低有效的异步置位和复位。仅置位端为低时强制置 1，仅复位端为低时强制清 0，禁止两端同时为低。两端均为高时，在 CP {edge}采样 D，$Q^{{n+1}}=D$，其余时间保持现态。表中最后一列是互补输出。"
        )
    })
}

// A lookup table is also a check on the model's arithmetic. Infer a
// conversion or a counter only when *all* addresses, including unused
// states, belong to the same labelled table and obey the same rule.
fn lookup(claim: &str, en: bool) -> Option<String> {
    if !claim.contains("ROM") || !claim.contains('|') {
        return None;
    }
    let flat = claim.split_whitespace().collect::<String>();
    let mut tables = 0;
    let mut rows = vec![];
    for line in claim.lines().map(str::trim).filter(|s| s.starts_with('|')) {
        let parts = line
            .strip_prefix('|')?
            .strip_suffix('|')?
            .split('|')
            .map(|s| s.split_whitespace().collect::<String>())
            .collect::<Vec<_>>();
        if parts.iter().all(|s| s == "---") {
            tables += 1;
        } else {
            rows.push(parts);
        }
    }
    if tables != 1 || rows.is_empty() {
        return None;
    }
    if matches!(rows[0].as_slice(),[a,b] if a=="二进制码" && b=="循环码") {
        return gray(&rows[1..], en);
    }
    let columns = |name: &str, width: usize| {
        (0..width)
            .rev()
            .map(|i| format!("{name}_{{{i}}}"))
            .collect::<String>()
    };
    let width = (2..=5).find(|&w| {
        flat.contains(&format!(
            "ROM地址{}存储数据{}",
            columns("A", w),
            columns("D", w + 1)
        ))
    })?;
    if !flat
        .replace(['，', '、', ','], "")
        .contains("当前状态输出下一状态")
    {
        return None;
    }
    let mut entries = Vec::new();
    let packed = matches!(rows[0].as_slice(),[a,b,c] if a.starts_with("ROM地址") && b.is_empty() && c.starts_with("存储数据"));
    for row in &rows[usize::from(packed)..] {
        if entries.len() == 1usize << width
            && row.join("").contains("输出")
            && row.join("").contains('状')
        {
            continue;
        }
        if packed {
            // PDF table extraction can group several rows in one cell,
            // with the same first cell repeated across a merged column.
            let [addr, duplicate, word] = row.as_slice() else {
                return None;
            };
            if addr != duplicate
                || addr.is_empty()
                || !addr.len().is_multiple_of(width)
                || addr.len() / width * (width + 1) != word.len()
                || !binary(addr)
                || !binary(word)
            {
                return None;
            }
            for i in 0..addr.len() / width {
                entries.push((
                    addr[i * width..(i + 1) * width].to_owned(),
                    word[i * (width + 1)..(i + 1) * (width + 1)].to_owned(),
                ));
            }
        } else if row.len() == 2 * width + 1 && row.iter().all(|s| s == "1" || s == "0") {
            entries.push((row[..width].join(""), row[width..].join("")));
        } else {
            return None;
        }
    }
    if entries.len() != 1usize << width {
        return None;
    }
    let mut words = Vec::new();
    for (i, (addr, word)) in entries.iter().enumerate() {
        if usize::from_str_radix(addr, 2).ok()? != i {
            return None;
        }
        words.push(usize::from_str_radix(word, 2).ok()?);
    }
    let last = words.iter().position(|&w| w == 1 << width)?;
    if last < 2 || !(0..last).all(|i| words[i] == i + 1) {
        return None;
    }
    let count = last + 1;
    let seq = format!("{}1", "0".repeat(last));
    let high = format!("{last:0width$b}");
    let word = &entries[last].1;
    let mut note = if en {
        format!(
            "Use the current state as the address. Read the high bit as the output and feed the low {width} bits back through the register. Addresses 0 through {} increment with output 0. Address {high} stores {word}, so the output is 1 before returning to zero. Starting at zero the {count}-cycle sequence is {seq}.",
            last - 1
        )
    } else {
        format!(
            "用现态作地址，读出字的最高位是输出，低 {width} 位经寄存器反馈为次态。地址 0 至 {} 的输出为 0，次态加一。地址 {high} 存的是 {word}，此时输出才为 1，下一拍回到全零。从零开始每 {count} 拍的输出序列为 {seq}。",
            last - 1
        )
    };
    if let Some(&target) = words.get(count) {
        if target > last || !words[count..].iter().all(|&w| w == target) {
            return None;
        }
        let next = format!("{target:0width$b}");
        if en {
            note.push_str(&format!(" Every unused address leads to valid state {next} in one step, so the circuit is self-starting."));
        } else {
            note.push_str(&format!("其余未用地址的次态均为有效状态 {next}，一个时钟有效沿后就能进入计数循环，保证自启动。"));
        }
    }
    Some(note)
}

fn binary(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| matches!(b, b'0' | b'1'))
}

fn gray(rows: &[Vec<String>], en: bool) -> Option<String> {
    let [input, output] = rows.first()?.as_slice() else {
        return None;
    };
    let width = input.len();
    let names = format!("{input}{output}");
    if !(2..=5).contains(&width)
        || output.len() != width
        || rows.len() != 1 + (1 << width)
        || !names
            .bytes()
            .all(|c| c.is_ascii_uppercase() && names.matches(c as char).count() == 1)
    {
        return None;
    }
    let mut pairs = vec![];
    for (i, row) in rows.iter().skip(1).enumerate() {
        let [addr, word] = row.as_slice() else {
            return None;
        };
        if addr.len() != width
            || word.len() != width
            || !binary(addr)
            || !binary(word)
            || usize::from_str_radix(addr, 2).ok()? != i
            || usize::from_str_radix(word, 2).ok()? != (i ^ (i >> 1))
        {
            return None;
        }
        pairs.push(format!("{addr}→{word}"));
    }
    let n = pairs.len();
    let table = pairs.join(if en { ", " } else { "、" });
    Some(if en {
        format!(
            "Treat {input} as a {width}-bit ROM address and store the {width}-bit Gray code {output} in each word. The capacity is {n}×{width}. Every row agrees with XOR of the unsigned input and a copy shifted right by one bit. In address order, {table}."
        )
    } else {
        format!(
            "把 {input} 作为地址，{output} 是每个地址写入的循环码，需要 {n}×{width} 位 ROM。逐行核对可知，输入与它逻辑右移一位的结果逐位异或，就得到对应的循环码。按地址顺序，{table}。"
        )
    })
}

pub(super) fn explain(claim: &str, en: bool) -> Option<String> {
    if let Some(result) = lookup(claim, en) {
        return Some(result);
    }
    if !claim.contains("触发器") && !claim.contains("激励表") && !claim.contains("锁存器")
    {
        return None;
    }
    let blocks = claim
        .split("\n\n")
        .map(|block| block.split_whitespace().collect::<Vec<_>>())
        .collect::<Vec<_>>();
    let mut answer = None;
    for (i, head) in blocks.iter().enumerate() {
        let end = blocks[i + 1..]
            .iter()
            .take_while(|r| matches!(r.first(), Some(&"0" | &"1")))
            .count();
        let rows = &blocks[i + 1..i + 1 + end];
        let body = match head.as_slice() {
            ["CP", "J", "K", "Q^{n+1}", "功能说明"] => characteristic("JK", rows, en),
            ["CP", k @ ("D" | "T"), "Q^{n+1}", "功能说明"] => characteristic(k, rows, en),
            ["Q^{n}", "Q^{n+1}", a, b]
                if claim.contains("激励表")
                    && matches!((*a, *b), ("S", "R") | ("R", "S") | ("J", "K")) =>
            {
                excitation(&format!("{a}{b}"), rows, en)
            }
            [
                r"\overline{S_{D}}",
                r"\overline{R_{D}}",
                "CP",
                "D",
                "Q",
                "Q",
            ] => edge_d(claim, rows, en),
            _ => continue,
        };
        if answer.replace(body?).is_some() {
            return None;
        }
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_every_row_before_using_the_gray_code_rule() {
        let table = "ROM 使用二进制码作地址，转换成循环码。\n| 二进制码 | 循环码 |\n| --- | --- |\n| A B C | Y Z W |\n| 0 0 0 | 0 0 0 |\n| 0 0 1 | 0 0 1 |\n| 0 1 0 | 0 1 1 |\n| 0 1 1 | 0 1 0 |\n| 1 0 0 | 1 1 0 |\n| 1 0 1 | 1 1 1 |\n| 1 1 0 | 1 0 1 |\n| 1 1 1 | 1 0 0 |";
        let text = explain(table, false).unwrap();
        assert!(
            text.contains("异或") && text.contains("101→111") && text.contains("8×3"),
            "{text}"
        );
        for bad in [
            table.replace("0 1 0 | 0 1 1", "0 1 0 | 0 0 1"),
            table.replace("1 0 1 | 1 1 1", "1 0 0 | 1 1 1"),
            table.replace("循环码", "补码"),
            table.replace("A B C", "Y Z W"),
            table.replace("\n| 0 0 0 | 0 0 0 |", ""),
        ] {
            assert!(explain(&bad, false).is_none(), "{bad}");
        }
    }

    #[test]
    fn distinguish_the_output_of_the_current_address_from_the_next_state() {
        let table = r"ROM 地址 A_{1} A_{0} 存储数据 D_{2} D_{1} D_{0}。当前状态，输出，下一状态。D_{2} 作为输出。
| 0 | 0 | 0 | 0 | 1 |
| --- | --- | --- | --- | --- |
| 0 | 1 | 0 | 1 | 0 |
| 1 | 0 | 1 | 0 | 0 |
| 1 | 1 | 0 | 0 | 1 |";
        let text = explain(table, false).unwrap();
        assert!(
            text.contains("10")
                && text.contains("100")
                && text.contains("001")
                && text.contains("01")
                && text.contains("自启动"),
            "{text}"
        );
        let flat = r"ROM 地址 A_{1} A_{0} 存储数据 D_{2} D_{1} D_{0}。当前状态，输出，下一状态。D_{2} 作为输出。
| ROM 地址 | | 存储数据 |
| --- | --- | --- |
| 00 01 10 | 00 01 10 | 001 010 100 |
| 11 | 11 | 001 |";
        assert_eq!(explain(flat, false).unwrap(), text);
        for bad in [
            table.replace("1 | 0 | 1 | 0 | 0 |", "1 | 0 | 0 | 1 | 0 |"),
            table.replace("D_{2} D_{1}", "D_{1} D_{2}"),
            table.replace("ROM", "加法器"),
            table.replace("1 | 1 | 0 | 0 | 1 |", "1 | 1 | 0 | 1 | 1 |"),
            flat.replacen("00 01 10", "00 10 10", 1),
            flat.replace("001 010", "001 01"),
        ] {
            assert!(explain(&bad, false).is_none(), "{bad}");
        }
    }

    const JK: &str = "触发器功能表\n\nCP J K Q^{n+1} 功能说明\n\n0 × × Q^{n} 保持\n\n1 0 0 Q^{n} 保持\n\n1 0 1 0 置 0\n\n1 1 0 1 置 1\n\n1 1 1 \\overline{Q^{n}} 翻转";
    const D: &str = "触发器功能表\n\nCP\nD\nQ^{n+1}\n功能说明\n\n0\n×\nQ^{n}\n保持\n\n1\n1\n1\n置 1\n\n1\n0\n0\n置 0";
    const T: &str = "触发器功能表\n\nCP T Q^{n+1} 功能说明\n\n0 × Q^{n} 保持\n\n1 0 Q^{n} 保持\n\n1 1 \\overline{Q^{n}} 翻转";
    const EDGE: &str = "正边沿型D触发器，异步置位，不能同时为 0\n\n\\overline{S_{D}} \\overline{R_{D}} CP D Q Q\n\n0 1 × × 1 0\n\n1 0 × × 0 1\n\n0 0 × × 1 ＊ 1 ＊\n\n1 1 ↑ 1 1 0\n\n1 1 ↑ 0 0 1\n\n1 1 0 × Q^{n} \\overline{Q^{n}}";
    const EX: &str = "激励表\n\nQ^{n}\nQ^{n+1}\nS\nR\n\n0 0 0 ×\n\n0 1 1 0\n\n1 0 0 1\n\n1 1 × 0";

    #[test]
    fn compute_a_characteristic_equation_from_all_control_combinations() {
        let jk = explain(JK, false).unwrap();
        assert!(jk.contains("01") && jk.contains("翻转") && jk.contains("CP=0"));
        assert!(jk.contains(r"J\overline{Q^{n}}+\overline{K}Q^{n}"));
        assert!(explain(T, true).unwrap().contains(r"T\oplus Q^{n}"));
        assert!(explain(D, false).unwrap().contains("跟随"));
        assert!(explain(EX, false).unwrap().contains("×0"));
        assert!(explain(EX, true).unwrap().contains("don't-care"));
        let body = explain(EDGE, false).unwrap();
        assert!(body.contains("上升沿") && body.contains("Q^{n+1}=D") && body.contains("禁止"));
    }

    #[test]
    fn no_inference_from_an_incomplete_ambiguous_or_contradictory_table() {
        for bad in [
            JK.replace("1 1 0 1", "1 1 0 0"),
            JK.replace("1 1 0 1", "1 0 1 1"),
            JK.replace("翻转", "保持"),
            JK.replace("J K", "X Y"),
            format!("{D}\n\n1 0 1 置 1"),
            format!("{JK}\n\n{D}"),
            EX.replace("1 1 × 0", "1 0 × 0"),
            EX.replace("×", "?"),
            EDGE.replace("↑", "↓"),
            EDGE.replace("↑ 0 0", "↑ 0 1"),
            EDGE.replace("正边沿型", "负边沿型"),
            EDGE.replace("0 1 × × 1 0", "0 1 × × 0 1"),
        ] {
            assert!(explain(&bad, false).is_none(), "{bad}");
        }
    }
}
