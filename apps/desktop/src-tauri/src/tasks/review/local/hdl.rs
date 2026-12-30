//! Sized Verilog examples. Accept only isolated literals and single
//! operations with explicit bit widths and binary inputs, never general code.

use regex::Regex;
use std::sync::LazyLock;

// "//..." and "/*...*/" are also path-like. Translate only these two
// stand-alone placeholders when the page itself teaches these comments.
// All other strings are left for the standard pre-publication checks.
pub(super) fn comments<'a>(src: &str, text: &'a str, en: bool) -> std::borrow::Cow<'a, str> {
    if !src.contains("注释") || !src.contains("Verilog") || !text.contains('/') {
        return text.into();
    }
    static PLACEHOLDER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"//\.{3,6}|/\*\.{3,6}\*/").unwrap());
    PLACEHOLDER.replace_all(text, |c: &regex::Captures<'_>| {
        let m = c.get(0).unwrap();
        let delimiter = |v: char| v.is_whitespace() || "，。；：、（）‘’“”".contains(v);
        let block = m.as_str().starts_with("/*");
        if (m.start() > 0 && !text[..m.start()].ends_with(delimiter))
            || (m.end() < text.len() && !text[m.end()..].starts_with(delimiter))
            || !PLACEHOLDER
                .find_iter(src)
                .any(|s| s.as_str().starts_with("/*") == block)
        {
            return m.as_str().to_owned();
        }
        match (block, en) {
            (true, true) => "block comments",
            (true, false) => "块注释",
            (false, true) => "line comments",
            (false, false) => "行注释",
        }
        .to_owned()
    })
}

struct Number {
    width: usize,
    value: u64,
    scalar: i64,
}

fn number(s: &str) -> Option<Number> {
    static LITERAL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(-?)([1-9][0-9]?)'([bBoOdDhH])([0-9A-Fa-f]+(?:_[0-9A-Fa-f]+)*)$").unwrap()
    });
    let c = LITERAL.captures(s)?;
    let width = c[2].parse::<usize>().ok()?;
    if width > 32 {
        return None;
    }
    let radix = match c[3].to_ascii_lowercase().as_str() {
        "b" => 2,
        "o" => 8,
        "d" => 10,
        "h" => 16,
        _ => return None,
    };
    let value = u64::from_str_radix(&c[4].replace('_', ""), radix).ok()?;
    let limit = 1u64 << width;
    let negative = &c[1] == "-";
    if value >= limit || negative && value > limit / 2 {
        return None;
    }
    Some(Number {
        width,
        value: if negative {
            (limit - value) % limit
        } else {
            value
        },
        scalar: if negative {
            -(value as i64)
        } else {
            value as i64
        },
    })
}

fn operation(expr: &str, en: bool) -> Option<String> {
    static OP: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^([0-9]+'[bB][01_]+)\s*(\^|<<|>>)\s*([0-9]+'[bB][01_]+|[0-9]{1,2})$").unwrap()
    });
    if let Some(s) = expr.strip_prefix('~') {
        let Number { value, width, .. } = number(s.trim_start())?;
        let result = !value & ((1 << width) - 1);
        return Some(format!("{expr} → {result:0width$b}"));
    }
    let c = OP.captures(expr)?;
    let a = number(&c[1])?;
    let mut width = a.width;
    let v = a.value;
    if &c[2] == "^" {
        let b = number(&c[3])?;
        width = width.max(b.width);
        let w = b.value;
        let result = v ^ w;
        return Some(format!(
            "{expr} → {v:0width$b} XOR {w:0width$b} = {result:0width$b}"
        ));
    }
    let k = c[3].parse::<usize>().ok()?;
    if !(1..=width).contains(&k) {
        return None;
    }
    if &c[2] == ">>" {
        return Some(format!("{expr} → {:0width$b}", v >> k));
    }
    let wide = width + k;
    let full = v << k;
    let narrow = full & ((1 << width) - 1);
    Some(if en {
        format!(
            "{expr} gives {narrow:0width$b} in a {width}-bit expression, or {full:0wide$b} in a {wide}-bit assignment context"
        )
    } else {
        format!(
            "{expr} 按 {width} 位求值为 {narrow:0width$b}，在 {wide} 位赋值上下文中才保留为 {full:0wide$b}"
        )
    })
}

fn process(claim: &str, en: bool) -> Option<String> {
    if !claim.contains("Verilog") {
        return None;
    }
    let has = |words: &[&str]| words.iter().all(|&w| claim.contains(w));
    if has(&[
        "module",
        "endmodule",
        "端口",
        "I/O",
        "顶层模块",
        "工程",
        "同名",
        "分号",
        "注释",
    ]) {
        return Some(if en{
            "A Verilog module starts with module and ends with endmodule. Declare its ports and their I/O directions before describing the logic. Terminate declarations and ordinary assignments with semicolons. Line and block comments document the code. Matching the project name to the top module is the project convention here."
        }else{
            "Verilog 模块从 module 开始，到 endmodule 结束。先给出模块名、端口列表和各端口的输入输出方向，再描述内部逻辑。声明和普通赋值语句以分号结束，可以用行注释或块注释说明代码。课件采用的工程约定是让工程文件与顶层模块同名。"
        }.into());
    }
    if has(&[
        "连续赋值",
        "过程赋值",
        "assign",
        "wire",
        "reg",
        "always",
        "阻塞赋值",
        "非阻塞赋值",
        "立即",
        "<=",
    ]) {
        return Some(if en{
            "A continuous assign drives a wire whenever the right side changes. In an always block a blocking assignment (=) updates the variable immediately, before the next statement. A nonblocking assignment (<=) evaluates its right side now and schedules the update for later in the time step. Typically use blocking assignments for combinational procedures and nonblocking assignments for clocked registers."
        }else{
            "连续赋值 assign 在过程块外持续驱动 wire，右侧一变就重新求值。过程块中给 reg 赋值时，阻塞赋值 (=) 立即更新，下一句能读到新值。非阻塞赋值 (<=) 先计算右侧，稍后在同一时间步安排的更新阶段写入。组合逻辑过程通常用阻塞赋值，时钟驱动的寄存器通常用非阻塞赋值。"
        }.into());
    }
    if !has(&["always", "case", "复位", "<="]) {
        return None;
    }
    // Identify an explicit asynchronous reset branch. Do not reconstruct
    // omitted state transitions or assume polarity from a signal name.
    static CLOCK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"\balways\s*@\s*\(\s*(posedge|negedge)\s+([a-zA-Z_]\w*)\s*(?:or\b|,)\s*(posedge|negedge)\s+([a-zA-Z_]\w*)\s*\)\s*if\s*\(\s*([!~]?)\s*([a-zA-Z_]\w*)\s*\)\s*([a-zA-Z_]\w*)\s*<=\s*([a-zA-Z_]\w*)\s*;\s*else\s*([a-zA-Z_]\w*)\s*<=\s*([a-zA-Z_]\w*)\s*;"
    ).unwrap()
    });
    let code = claim
        .lines()
        .map(|s| s.split("//").next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join(" ");
    let mut iter = CLOCK.captures_iter(&code);
    let c = iter.next()?;
    let clock = &c[2];
    let reset = &c[4];
    let q = &c[7];
    let start = &c[8];
    let next = &c[10];
    let low = &c[3] == "negedge";
    let edge = &c[1] == "posedge";
    let compact = code.split_whitespace().collect::<String>();
    let is_case = compact.contains(&format!("case({q})"));
    if iter.next().is_some()
        || c[4] != c[6]
        || c[7] != c[9]
        || low == c[5].is_empty()
        || clock == reset
        || q == next
        || !is_case
        || !compact.contains(&format!("{next}="))
        || !claim.contains("三个") && !claim.contains("第三个")
    {
        return None;
    }
    Some(if en {
        let polarity = if low { "active low" } else { "active high" };
        let timing = if edge { "rising" } else { "falling" };
        format!(
            "The reset {reset} is {polarity} and asynchronous. Its active edge sets {q} to {start} without waiting for {clock}. Otherwise a nonblocking assignment captures {next} on the {timing} edge of {clock}. The combinational block computes the next state. In the three-process pattern a separate block computes outputs. Include all signals read by combinational logic and assign on every path to avoid inferred latches."
        )
    } else {
        let polarity = if low { "低有效" } else { "高有效" };
        let timing = if edge { "上升沿" } else { "下降沿" };
        format!(
            "{reset} 是{polarity}的异步复位，进入有效电平时无需等待 {clock}，{q} 即复位为 {start}。未复位时在 {clock} 的{timing}用非阻塞赋值将 {next} 写入 {q}。第二块组合逻辑用 case 计算次态，三段式中的第三块负责输出。组合块的敏感列表应含所有读取信号，每条路径都应完整赋值，避免无意推断出锁存器。"
        )
    })
}

pub(super) fn explain(claim: &str, en: bool) -> Option<String> {
    if let Some(detail) = process(claim, en) {
        return Some(detail);
    }
    if !claim.contains('\'') || !claim.contains("//") {
        return None;
    }
    let ops = claim.contains("运算符");
    if !ops && !(claim.contains("常量") && claim.contains("进制")) {
        return None;
    }
    let mut items = Vec::new();
    let mut negative = false;
    for line in claim.lines().map(str::trim) {
        let expr = line
            .split_once("//")
            .map_or(line, |(code, _)| code.trim_end());
        if !expr.contains('\'')
            || !expr.starts_with(|ch: char| ch.is_ascii_digit() || matches!(ch, '~' | '-'))
        {
            continue;
        }
        if expr.len() > 72 || items.len() >= 8 {
            return None;
        }
        if ops {
            items.push(operation(expr.strip_suffix(';')?.trim_end(), en)?);
        } else {
            let Number {
                width,
                value,
                scalar,
            } = number(expr)?;
            negative |= scalar < 0;
            items.push(format!("{expr} → {value:0width$b} ({scalar})"));
        }
    }
    if items.len() < 2 {
        return None;
    }
    let mut body=match (en,ops){
        (true,true)=>"For these unsigned operands, align widths by zero extension before XOR. Logical shifts fill vacated bits with zero. Check the expression width before discarding high bits. ",
        (true,false)=>"Read the width first, then the base and digits. Here are the stored bits and decimal values. ",
        (false,true)=>"这些无符号操作数在异或前要先高位补零对齐。逻辑移位空位补零，是否丢失高位取决于求值位宽。",
        (false,false)=>"先看位宽，再按进制读取数字。箭头后给出该位宽下的二进制位串，括号内是对应的十进制数。",
    }.to_string();
    body.push_str(&items.join(if en { ". " } else { "。" }));
    body.push(if en { '.' } else { '。' });
    if negative {
        body.push_str(if en{" Place unary minus before the sized literal. The negative value uses two's complement at the stated width."}else{"负号写在整个位宽常量之前，负数按指定位宽取补码。"});
    }
    if claim.contains("'1 或 '0") && claim.contains("填充") {
        body.push_str(if en{" In SystemVerilog, '1 and '0 fill the destination width with ones and zeros respectively."}else{"SystemVerilog 的 '1 和 '0 分别用全一、全零填充目标位宽。"});
    }
    Some(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explain_both_assignment_kinds_only_when_the_page_teaches_both() {
        let s = "Verilog 的赋值语句\n1. 连续赋值语句 assign wire\n2. 过程赋值语句 always 内赋值 reg\n阻塞赋值，变量立即改变\n非阻塞赋值 <= 组合逻辑";
        let text = explain(s, false).unwrap();
        for word in ["assign", "wire", "阻塞赋值", "非阻塞赋值", "立即", "更新"] {
            assert!(text.contains(word), "{text}");
        }
        assert!(explain(&s.replace("过程赋值", ""), false).is_none());
        assert!(explain(&s.replace("非阻塞", ""), true).is_none());
    }

    #[test]
    fn edge_names_follow_the_signal_test_and_the_list_not_its_caption() {
        let text = "Verilog 三个 always 块时钟复位。always @(negedge tick or posedge clear) if(clear) state <= RESET; else state <= next; always @(state) case(state) A: next = B; endcase";
        let out = explain(text, false).unwrap();
        for s in [
            "下降沿",
            "clear",
            "高有效",
            "异步",
            "非阻塞",
            "组合逻辑",
            "输出",
        ] {
            assert!(out.contains(s), "{out}");
        }
        for wrong in [
            text.replace("if(clear)", "if(!clear)"),
            text.replace("posedge clear", "posedge pulse"),
            text.replace("state <= next", "counter <= next"),
            text.replace("negedge tick", "*"),
        ] {
            assert!(explain(&wrong, false).is_none(), "{wrong}");
        }
    }

    #[test]
    fn literals_do_not_turn_the_project_naming_convention_into_a_language_rule() {
        let src = "Verilog 程序，module 和 endmodule，以工程文件和顶层模块同名为例，先定义端口和 I/O 说明，再给功能。分号。注释。";
        let text = explain(src, false).unwrap();
        assert!(text.contains("端口") && text.contains("工程") && text.contains("约定"));
        assert!(explain(&src.replace("endmodule", ""), false).is_none());
    }

    #[test]
    fn only_translate_literal_comment_placeholders_in_a_programming_lesson() {
        let src = "Verilog 模块与注释。可用 /*.....*/ 和 //... 进行注释。";
        let text = "注释形式为 /*...*/ 或 //... 。";
        let fixed = comments(src, text, false);
        assert!(fixed.contains("行注释") && fixed.contains("块注释") && !fixed.contains('/'));
        assert_eq!(comments("路径", text, false), text);
        for other in [
            "//example.org/a.js",
            "file:///tmp/a",
            "//.../test",
            "/*...*/test",
            "//...exe",
            "a//...",
        ] {
            assert_eq!(comments(src, other, false), other);
        }
    }

    #[test]
    fn preserve_width_radix_and_sign_in_literal_examples() {
        let src = "常量与进制示例\n3'b01\n// 二进制，001\n8'hBD\n// 十六进制\n-6'd3\n// 补码";
        let body = explain(src, false).unwrap();
        for expected in [
            "3'b01", "001", "8'hBD", "10111101", "189", "-6'd3", "111101",
        ] {
            assert!(body.contains(expected), "{body}");
        }
        for bad in [
            src.replace("8'h", "7'h"),
            src.replace("'b01", "'b0z"),
            src.replace("6'd3", "6'd-3"),
            src.replace("6'd3", "6'd99"),
            src.replace("3'b01", "0'b01"),
            src.replace("8'hBD", "256'hBD"),
        ] {
            assert!(explain(&bad, false).is_none(), "{bad}");
        }
    }

    #[test]
    fn separate_the_expression_width_from_a_wider_assignment_context() {
        let src = "位运算符举例\n~3'b101;\n// 取反\n3'b011 ^ 5'b00110;\n// 结果\n3'b110 << 1;\n// 左移\n5'b00011 >> 1;\n// 右移";
        let body = explain(src, false).unwrap();
        for bit in ["010", "00011", "00101", "100", "1100", "00001"] {
            assert!(body.contains(bit), "{body}");
        }
        for bad in [
            src.replace("00110", "001x0"),
            src.replace("<<", "<<<"),
            src.replace("'b011", "'sb011"),
            src.replace(">> 1", ">> n"),
            src.replace("3'b110", "3'b10110"),
        ] {
            assert!(explain(&bad, false).is_none(), "{bad}");
        }
    }
}
