use super::scanner::{
    count_repeating, find_closing_ticks, is_fence_close, next_escaped_advance, parse_fence_open,
};

fn is_mermaid_first_line(trimmed: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "flowchart",
        "graph",
        "sequenceDiagram",
        "classDiagram",
        "stateDiagram",
        "erDiagram",
        "mindmap",
        "gantt",
        "pie",
        "gitGraph",
        "timeline",
        "journey",
        "quadrantChart",
        "sankey-beta",
        "xychart-beta",
    ];
    PREFIXES.iter().any(|kw| {
        trimmed.strip_prefix(kw).is_some_and(|rest| {
            rest.is_empty()
                || rest.starts_with(char::is_whitespace)
                || rest.starts_with('-')
                || rest.starts_with(':')
        })
    })
}

fn push_normalized_citation(out: &mut String, body: &str) -> bool {
    if body.contains(']') || body.contains('\n') || body.contains('\r') {
        return false;
    }
    if let Some((raw_id, raw_label)) = body.split_once('|') {
        let id = raw_id.trim();
        if id.is_empty() {
            return false;
        }
        out.push_str("[[cite:");
        out.push_str(id);
        out.push('|');
        out.push_str(raw_label.trim());
        out.push_str("]]");
        true
    } else {
        let id = body.trim();
        if id.is_empty() {
            return false;
        }
        out.push_str("[[cite:");
        out.push_str(id);
        out.push_str("]]");
        true
    }
}

pub(super) fn rescue_standalone_math_citations(segment: &str) -> String {
    if !segment.contains("[[cite:") || !segment.contains('$') {
        return segment.to_string();
    }
    let mut out = String::with_capacity(segment.len());
    let mut rest = segment;
    while let Some(dollar_idx) = rest.find('$') {
        out.push_str(&rest[..dollar_idx]);
        let after_open = &rest[dollar_idx + 1..];
        if let Some(stripped) = after_open.strip_prefix('$') {
            out.push_str("$$");
            rest = stripped;
            continue;
        }
        if let Some(close_rel) = after_open.find('$') {
            let inner = after_open[..close_rel].trim();
            if let Some(after_left) = inner.strip_prefix("\\left[")
                && let Some(before_right) = after_left.strip_suffix("\\right]")
            {
                let cite_inner = before_right.trim();
                let body = cite_inner
                    .strip_prefix("[[cite:")
                    .and_then(|s| s.strip_suffix("]]"))
                    .or_else(|| {
                        cite_inner
                            .strip_prefix("[cite:")
                            .and_then(|s| s.strip_suffix(']'))
                    });
                if let Some(b) = body
                    && push_normalized_citation(&mut out, b)
                {
                    rest = &after_open[close_rel + 1..];
                    continue;
                }
            } else if let Some(body) = inner
                .strip_prefix("[[cite:")
                .and_then(|s| s.strip_suffix("]]"))
                && push_normalized_citation(&mut out, body)
            {
                rest = &after_open[close_rel + 1..];
                continue;
            }
        }
        out.push('$');
        rest = after_open;
    }
    out.push_str(rest);
    out
}

fn replace_delimited_math(segment: &str, open: &str, close: &str, replacement_delim: &str) -> String {
    if !segment.contains(open) {
        return segment.to_string();
    }
    let mut out = String::with_capacity(segment.len());
    let mut rest = segment;
    while let Some(start) = rest.find(open) {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + open.len()..];
        if let Some(end) = after_open.find(close) {
            let inner = after_open[..end].trim();
            out.push_str(replacement_delim);
            out.push_str(inner);
            out.push_str(replacement_delim);
            rest = &after_open[end + close.len()..];
        } else {
            out.push_str(open);
            rest = after_open;
        }
    }
    out.push_str(rest);
    out
}

fn escape_obvious_currency_dollars(segment: &str) -> String {
    if !segment.contains('$') {
        return segment.to_string();
    }
    const CURRENCY_SUFFIXES: &[&str] = &[
        "美元", "美金", "元", "万", "亿", "块", "/月", "/年", "/天", "/小时", "/次", "/百万", "/千",
        "USD", "CAD", "AUD", "HKD", "SGD", "CNY", "RMB",
    ];
    let bytes = segment.as_bytes();
    let mut out = String::with_capacity(segment.len() + 8);
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'$' {
            let escaped = i > 0 && bytes[i - 1] == b'\\';
            let prev_is_dollar = i > 0 && bytes[i - 1] == b'$';
            let next_is_dollar = i + 1 < bytes.len() && bytes[i + 1] == b'$';
            if !escaped && !prev_is_dollar && !next_is_dollar {
                let mut d = i + 1;
                let mut saw_digit = false;
                while d < bytes.len() && (bytes[d].is_ascii_digit() || bytes[d] == b',' || bytes[d] == b'.') {
                    if bytes[d].is_ascii_digit() {
                        saw_digit = true;
                    }
                    d += 1;
                }
                if saw_digit && d > i + 1 {
                    let after_digits = &segment[d..];
                    let trimmed_space = after_digits
                        .strip_prefix(' ')
                        .or_else(|| after_digits.strip_prefix('\t'))
                        .unwrap_or(after_digits);
                    let is_currency = CURRENCY_SUFFIXES.iter().any(|suf| {
                        let Some(rest) = trimmed_space.strip_prefix(suf) else {
                            return false;
                        };
                        if suf.is_ascii() {
                            !rest
                                .chars()
                                .next()
                                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
                        } else {
                            true
                        }
                    });
                    if is_currency {
                        out.push_str("\\$");
                        i += 1;
                        continue;
                    }
                }
            }
        }
        let ch = segment[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn repair_asymmetric_inline_math_dollars(segment: &str) -> String {
    if !segment.contains("$$") {
        return segment.to_string();
    }
    let bytes = segment.as_bytes();
    let mut math_runs: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += next_escaped_advance(segment, i);
            continue;
        }
        if bytes[i] == b'$' {
            let run = count_repeating(bytes, i, b'$');
            if run == 1 || run == 2 {
                math_runs.push((i, run));
            }
            i += run;
            continue;
        }
        i += segment[i..].chars().next().map(char::len_utf8).unwrap_or(1);
    }

    let mut ones = 0usize;
    let mut twos = 0usize;
    for &(_, len) in &math_runs {
        if len == 1 {
            ones += 1;
        } else {
            twos += 1;
        }
    }
    if ones == 0 || twos == 0 {
        return segment.to_string();
    }

    let mut collapse_indices: Vec<usize> = Vec::new();
    let mut ones_seen = 0usize;
    let mut p = 0usize;
    while p < math_runs.len() {
        if math_runs[p].1 == 1 {
            ones_seen += 1;
            p += 1;
            continue;
        }
        let mut q = p;
        while q < math_runs.len() && math_runs[q].1 == 2 {
            q += 1;
        }
        let group_len = q - p;
        if group_len % 2 == 1 {
            let open_parity = (ones_seen + collapse_indices.len()) % 2;
            let pick = if open_parity == 1 {
                math_runs[p].0
            } else {
                math_runs[q - 1].0
            };
            collapse_indices.push(pick);
        }
        p = q;
    }

    if collapse_indices.is_empty() || !(ones + collapse_indices.len()).is_multiple_of(2) {
        return segment.to_string();
    }

    let mut out = String::with_capacity(segment.len());
    let mut cursor = 0usize;
    for idx in collapse_indices {
        out.push_str(&segment[cursor..idx]);
        out.push('$');
        cursor = idx + 2;
    }
    out.push_str(&segment[cursor..]);
    out
}

fn find_first_unescaped_dollar_run_outside_code(line: &str) -> Option<(usize, usize)> {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let ticks = count_repeating(bytes, i, b'`');
            if let Some(close_pos) = find_closing_ticks(bytes, i + ticks, ticks) {
                i = close_pos + ticks;
                continue;
            }
            i += ticks;
            continue;
        }
        if bytes[i] == b'\\' {
            i += next_escaped_advance(line, i);
            continue;
        }
        if bytes[i] == b'$' {
            let run = count_repeating(bytes, i, b'$');
            return Some((i, run));
        }
        i += line[i..].chars().next().map(char::len_utf8).unwrap_or(1);
    }
    None
}

pub(super) fn count_blockquote_depth(prefix: &str) -> usize {
    prefix.bytes().filter(|&b| b == b'>').count()
}

pub(super) fn strip_leading_blockquote_depth(line: &str, depth: usize) -> Option<&str> {
    let mut rest = line;
    for _ in 0..depth {
        let bytes = rest.as_bytes();
        let mut k = 0usize;
        while k < bytes.len() && matches!(bytes[k], b' ' | b'\t') {
            k += 1;
        }
        if k >= bytes.len() || bytes[k] != b'>' {
            return None;
        }
        k += 1;
        if k < bytes.len() && matches!(bytes[k], b' ' | b'\t') {
            k += 1;
        }
        rest = &rest[k..];
    }
    Some(rest)
}

pub(super) fn has_callout_prefix(line: &str) -> bool {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut saw_gt = false;
    loop {
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b'>' {
            saw_gt = true;
            i += 1;
        } else {
            break;
        }
    }
    if !saw_gt {
        return false;
    }
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
        i += 1;
    }
    if !line[i..].starts_with("[!") {
        return false;
    }
    let after_bang = &bytes[i + 2..];
    let alpha_len = after_bang
        .iter()
        .take_while(|b| b.is_ascii_alphabetic())
        .count();
    alpha_len >= 2 && after_bang.get(alpha_len) == Some(&b']')
}

pub(super) fn has_html_img_prefix(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i + 4 <= bytes.len() {
        if bytes[i] == b'<'
            && s.get(i + 1..i + 4)
                .is_some_and(|tag| tag.eq_ignore_ascii_case("img"))
            && bytes
                .get(i + 4)
                .is_none_or(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'>'))
        {
            return true;
        }
        i += 1;
    }
    false
}

fn is_gfm_table_delimiter_line(unquoted: &str) -> bool {
    let trimmed = unquoted.trim();
    if !trimmed.contains('|') || !trimmed.contains('-') {
        return false;
    }
    let has_leading_pipe = trimmed.starts_with('|');
    let has_trailing_pipe = trimmed.ends_with('|') && !trimmed.ends_with("\\|");
    let mut core = if has_leading_pipe {
        &trimmed[1..]
    } else {
        trimmed
    };
    if has_trailing_pipe && core.ends_with('|') {
        core = &core[..core.len() - 1];
    }
    let cells: Vec<&str> = core.split('|').map(str::trim).collect();
    if cells.is_empty() {
        return false;
    }
    let valid_cell = |c: &str, min_dashes: usize| -> bool {
        if c.is_empty() {
            return false;
        }
        let inner = c.trim_start_matches(':').trim_end_matches(':');
        inner.len() >= min_dashes && inner.bytes().all(|b| b == b'-')
    };
    if cells.len() == 1 {
        return has_leading_pipe && has_trailing_pipe && valid_cell(cells[0], 3);
    }
    cells.iter().all(|c| valid_cell(c, 1))
}

fn is_thematic_break_line(rest_after_ws: &str) -> bool {
    let trimmed = rest_after_ws.trim_end();
    if trimmed.len() < 3 {
        return false;
    }
    let first = trimmed.as_bytes()[0];
    if !matches!(first, b'-' | b'*' | b'_') {
        return false;
    }
    trimmed
        .bytes()
        .all(|b| b == first || b == b' ' || b == b'\t')
        && trimmed.bytes().filter(|&b| b == first).count() >= 3
}

fn is_display_math_hard_boundary(
    lines: &[&str],
    j: usize,
    cont_prefix: &str,
    bq_depth: usize,
) -> bool {
    let raw = lines[j];
    if has_callout_prefix(raw) {
        return true;
    }
    let Some(unquoted) = strip_leading_blockquote_depth(raw, bq_depth) else {
        return true;
    };
    if unquoted.trim().is_empty() {
        return true;
    }
    if parse_fence_open(unquoted.trim_start()).is_some() {
        return true;
    }
    let after_cont = raw.strip_prefix(cont_prefix).unwrap_or(unquoted);
    let lead_ws = after_cont
        .bytes()
        .take_while(|&b| b == b' ' || b == b'\t')
        .count();
    if lead_ws <= 3 {
        let rest_after_ws = &after_cont[lead_ws..];
        if rest_after_ws.starts_with('#') {
            let hashes = rest_after_ws.bytes().take_while(|&b| b == b'#').count();
            if (1..=6).contains(&hashes)
                && rest_after_ws
                    .as_bytes()
                    .get(hashes)
                    .is_none_or(|&b| b == b' ' || b == b'\t')
            {
                return true;
            }
        }
        if is_thematic_break_line(rest_after_ws) {
            return true;
        }
        if rest_after_ws.starts_with(":::") {
            return true;
        }
    }
    if unquoted.contains("![") || has_html_img_prefix(unquoted) {
        return true;
    }
    if unquoted.contains('|')
        && j + 1 < lines.len()
        && let Some(next_unq) = strip_leading_blockquote_depth(lines[j + 1], bq_depth)
        && is_gfm_table_delimiter_line(next_unq)
    {
        return true;
    }
    false
}

fn format_display_math_continuation_line(
    raw_mid: &str,
    cont_prefix: &str,
    bq_depth: usize,
) -> String {
    if cont_prefix.is_empty() || raw_mid.starts_with(cont_prefix) {
        return raw_mid.to_string();
    }
    let unquoted = strip_leading_blockquote_depth(raw_mid, bq_depth).unwrap_or(raw_mid);
    let trimmed = unquoted.trim_start();
    if trimmed.is_empty() {
        cont_prefix.trim_end().to_string()
    } else {
        format!("{cont_prefix}{trimmed}")
    }
}

pub(super) fn is_structural_markdown_boundary(after_prefix: &str) -> bool {
    let trimmed = after_prefix.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.starts_with('#') {
        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes)
            && trimmed
                .as_bytes()
                .get(hashes)
                .is_none_or(|&b| b == b' ' || b == b'\t')
        {
            return true;
        }
    }
    is_thematic_break_line(trimmed)
}

fn normalize_inline_math_line(line: &str) -> String {
    if !line.contains("\\(")
        && !line.contains("\\[")
        && !line.contains("[[cite:")
        && !line.contains('$')
    {
        return line.to_string();
    }
    let mut out = String::with_capacity(line.len());
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut plain_start = 0usize;

    let flush_plain = |seg: &str, dst: &mut String| {
        if seg.is_empty() {
            return;
        }
        let step1 = rescue_standalone_math_citations(seg);
        let step2 = replace_delimited_math(&step1, "\\[", "\\]", "$$");
        let step3 = replace_delimited_math(&step2, "\\(", "\\)", "$");
        let step4 = escape_obvious_currency_dollars(&step3);
        let step5 = repair_asymmetric_inline_math_dollars(&step4);
        dst.push_str(&step5);
    };

    while i < bytes.len() {
        if bytes[i] == b'`' {
            let mut ticks = 0usize;
            while i + ticks < bytes.len() && bytes[i + ticks] == b'`' {
                ticks += 1;
            }
            let closer = "`".repeat(ticks);
            if let Some(rel_close) = line[i + ticks..].find(&closer) {
                flush_plain(&line[plain_start..i], &mut out);
                let end = i + ticks + rel_close + ticks;
                out.push_str(&line[i..end]);
                i = end;
                plain_start = end;
                continue;
            }
            i += ticks;
            continue;
        }
        let ch_len = line[i..].chars().next().map(char::len_utf8).unwrap_or(1);
        i += ch_len;
    }
    flush_plain(&line[plain_start..], &mut out);
    out
}

pub(super) fn split_math_line_prefix(line: &str) -> (&str, String, &str) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut cont_prefix = String::new();

    loop {
        let ws_start = i;
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        if i > ws_start {
            cont_prefix.push_str(&line[ws_start..i]);
        }

        if i < bytes.len() && bytes[i] == b'>' {
            let bq_start = i;
            i += 1;
            if i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                i += 1;
            }
            cont_prefix.push_str(&line[bq_start..i]);
            continue;
        }

        if i < bytes.len() && matches!(bytes[i], b'-' | b'*' | b'+') {
            let marker_start = i;
            if i + 1 < bytes.len() && matches!(bytes[i + 1], b' ' | b'\t') {
                i += 1;
                while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                    i += 1;
                }
                for _ in marker_start..i {
                    cont_prefix.push(' ');
                }
                continue;
            }
        }

        if i < bytes.len() && bytes[i].is_ascii_digit() {
            let marker_start = i;
            let mut d_end = i;
            while d_end < bytes.len() && bytes[d_end].is_ascii_digit() && d_end - marker_start < 9 {
                d_end += 1;
            }
            if d_end < bytes.len()
                && matches!(bytes[d_end], b'.' | b')')
                && d_end + 1 < bytes.len()
                && matches!(bytes[d_end + 1], b' ' | b'\t')
            {
                i = d_end + 1;
                while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                    i += 1;
                }
                for _ in marker_start..i {
                    cont_prefix.push(' ');
                }
                continue;
            }
        }

        break;
    }

    (&line[..i], cont_prefix, &line[i..])
}

pub(super) fn strip_leading_blockquote_prefixes(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
        i += 1;
    }
    if i >= bytes.len() || bytes[i] != b'>' {
        return s;
    }
    while i < bytes.len() && bytes[i] == b'>' {
        i += 1;
        if i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
    }
    &s[i..]
}

fn split_lines_with_sep(input: &str) -> Vec<(&str, &str)> {
    if input.is_empty() {
        return vec![("", "")];
    }
    let mut lines = Vec::new();
    for chunk in input.split_inclusive('\n') {
        if let Some(content) = chunk.strip_suffix("\r\n") {
            lines.push((content, "\r\n"));
        } else if let Some(content) = chunk.strip_suffix('\n') {
            lines.push((content, "\n"));
        } else {
            lines.push((chunk, ""));
        }
    }
    lines
}

fn repair_line_latex_control_chars(line: &str) -> String {
    if !line.contains(['\x0c', '\x08', '\t', '\r']) {
        return line.to_string();
    }
    let bytes = line.as_bytes();
    let mut lead_end = 0usize;
    while lead_end < bytes.len() && matches!(bytes[lead_end], b' ' | b'\t') {
        lead_end += 1;
    }
    let mut out = String::with_capacity(line.len() + 16);
    out.push_str(&line[..lead_end]);
    for (idx, ch) in line[lead_end..].char_indices() {
        let rest = &line[lead_end + idx + ch.len_utf8()..];
        match ch {
            '\x0c' if rest.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) => {
                out.push_str("\\f");
            }
            '\x08' if rest.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) => {
                out.push_str("\\b");
            }
            '\r' if !rest.starts_with('\n') => {
                const R_CMDS: &[&str] = &[
                    "ight", "ho", "angle", "ceil", "floor", "m{", "ef", "eq", "em",
                ];
                if R_CMDS.iter().any(|p| rest.starts_with(p)) {
                    out.push_str("\\r");
                } else {
                    out.push(ch);
                }
            }
            '\t' => {
                const T_CMDS: &[&str] = &[
                    "imes", "ext", "heta", "au", "ilde", "riangle", "op", "frac", "o ", "o$",
                    "o\\", "an", "anh",
                ];
                if T_CMDS.iter().any(|p| rest.starts_with(p)) {
                    out.push_str("\\t");
                } else {
                    out.push(ch);
                }
            }
            _ => out.push(ch),
        }
    }
    out
}

/// Restores LaTeX commands corrupted when an LLM emitted single-escaped JSON strings
/// (`\frac` -> `\x0crac`, `\beta` -> `\x08eta`, `\times` -> `\times`, `\right` -> `\x0dight`).
/// Intentionally never rewrites `\n` (`\x0a`) so `\not` / `\nothing` and prose newlines stay safe.
/// Skips fenced code blocks, indented code blocks, and leading line indentation.
pub fn repair_json_latex_control_chars(input: &str) -> String {
    if !input.contains(['\x0c', '\x08', '\t', '\r']) {
        return input.to_string();
    }
    let lines = split_lines_with_sep(input);
    let mut out = String::with_capacity(input.len() + 16);
    let mut i = 0usize;
    let mut prev_blank = true;

    while i < lines.len() {
        let (content, sep) = lines[i];
        let trimmed_start = content.trim_start();

        // 1. Skip fenced code blocks (``` or ~~~)
        if let Some((fence_ch, fence_len, _)) = parse_fence_open(trimmed_start) {
            out.push_str(content);
            out.push_str(sep);
            let mut j = i + 1;
            while j < lines.len() {
                let (next_content, next_sep) = lines[j];
                out.push_str(next_content);
                out.push_str(next_sep);
                if is_fence_close(next_content.trim_start(), fence_ch, fence_len) {
                    j += 1;
                    break;
                }
                j += 1;
            }
            i = j;
            prev_blank = false;
            continue;
        }

        // 2. Skip 4-space / tab-indented code blocks after blank line
        if prev_blank && (content.starts_with("    ") || content.starts_with('\t')) {
            out.push_str(content);
            out.push_str(sep);
            let mut j = i + 1;
            while j < lines.len() {
                let (next_content, next_sep) = lines[j];
                if next_content.trim().is_empty()
                    || next_content.starts_with("    ")
                    || next_content.starts_with('\t')
                {
                    out.push_str(next_content);
                    out.push_str(next_sep);
                    j += 1;
                } else {
                    break;
                }
            }
            i = j;
            prev_blank = false;
            continue;
        }

        out.push_str(&repair_line_latex_control_chars(content));
        out.push_str(sep);
        prev_blank = content.trim().is_empty();
        i += 1;
    }

    out
}

/// Normalizes LLM-generated KnowStar Doc Markdown deterministically:
/// - Normalizes non-standalone `$$` display math blocks and bounds unclosed `$$`
/// - Converts `\(...\)` and `\[...\]` (including multi-line and blockquoted) to `$...$` / `$$...$$`
/// - Repairs asymmetric single-line inline math (`$ ... $$` / `$$ ... $`)
/// - Rescues standalone `$\left[[cite:id|label]\right]$` wrappers to `[[cite:id|label]]`
/// - Labels bare Mermaid fences as ```` ```mermaid ````
///
/// Preserves fenced code blocks, 4-space indented code blocks, and inline code spans.
pub fn normalize_knowstar_markdown(input: &str) -> String {
    let repaired = repair_json_latex_control_chars(input);
    let normalized = repaired.replace("\r\n", "\n");
    if !normalized.contains("\\(")
        && !normalized.contains("\\[")
        && !normalized.contains("\\]")
        && !normalized.contains("[[cite:")
        && !normalized.contains("```")
        && !normalized.contains('$')
    {
        return normalized;
    }

    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut i = 0usize;
    let mut prev_blank = true;

    while i < lines.len() {
        let line = lines[i];
        let trimmed_start = line.trim_start();

        // 1. Fenced code blocks
        if let Some((fence_ch, fence_len, info)) = parse_fence_open(trimmed_start) {
            let mut body = Vec::new();
            let mut j = i + 1;
            let mut closed = false;
            while j < lines.len() {
                if is_fence_close(lines[j].trim_start(), fence_ch, fence_len) {
                    closed = true;
                    break;
                }
                body.push(lines[j]);
                j += 1;
            }
            let first_non_empty = body
                .iter()
                .map(|l| l.trim())
                .find(|l| !l.is_empty())
                .unwrap_or("");
            if info.trim().is_empty() && fence_ch == '`' && is_mermaid_first_line(first_non_empty) {
                let indent = &line[..line.len() - trimmed_start.len()];
                out.push(format!("{indent}{}mermaid", "`".repeat(fence_len)));
            } else {
                out.push(line.to_string());
            }
            for b in body {
                out.push(b.to_string());
            }
            if closed {
                out.push(lines[j].to_string());
                i = j + 1;
            } else {
                i = lines.len();
            }
            prev_blank = false;
            continue;
        }

        // 2. Indented code blocks
        if prev_blank && (line.starts_with("    ") || line.starts_with('\t')) {
            out.push(line.to_string());
            let mut j = i + 1;
            while j < lines.len() {
                let next = lines[j];
                if next.trim().is_empty() || next.starts_with("    ") || next.starts_with('\t') {
                    out.push(next.to_string());
                    j += 1;
                } else {
                    break;
                }
            }
            i = j;
            prev_blank = false;
            continue;
        }

        // 3. Bounded-lookahead `$$` display math normalizer (R8-01 & R8-02)
        let (open_prefix, cont_prefix, after_prefix) = split_math_line_prefix(line);
        if let Some(after_open) = after_prefix.strip_prefix("$$")
            && !after_open.starts_with('$')
        {
            let first_run = find_first_unescaped_dollar_run_outside_code(after_open);
            if let Some((close_idx, 2)) = first_run {
                // Case A: Same-line `$$ <inner> $$ [<trailing>]`
                let inner = &after_open[..close_idx];
                let trailing = &after_open[close_idx + 2..];
                if trailing.trim().is_empty() {
                    out.push(format!("{open_prefix}$${inner}$$"));
                } else if !inner.trim().is_empty() {
                    out.push(format!("{open_prefix}$$"));
                    out.push(format!("{cont_prefix}{}", inner.trim()));
                    out.push(format!("{cont_prefix}$$"));
                    out.push(format!(
                        "{cont_prefix}{}",
                        normalize_inline_math_line(trailing.trim())
                    ));
                } else {
                    out.push(normalize_inline_math_line(line));
                }
                i += 1;
                prev_blank = false;
                continue;
            }

            if first_run.is_none() {
                // Case B: Multi-line `$$` or `$$ <firstLineFormula>` (no `$` on opening line)
                let bq_depth = count_blockquote_depth(&cont_prefix);
                let mut j = i + 1;
                let mut closed = false;

                while j < lines.len() {
                    if is_display_math_hard_boundary(&lines, j, &cont_prefix, bq_depth) {
                        break;
                    }
                    let has_full_cont =
                        !cont_prefix.is_empty() && lines[j].starts_with(&cont_prefix);
                    let line_body = if has_full_cont {
                        &lines[j][cont_prefix.len()..]
                    } else {
                        strip_leading_blockquote_depth(lines[j], bq_depth)
                            .unwrap_or(lines[j])
                            .trim_start()
                    };
                    if let Some((close_pos, 2)) =
                        find_first_unescaped_dollar_run_outside_code(line_body)
                    {
                        let before_close = if has_full_cont {
                            line_body[..close_pos].trim_end()
                        } else {
                            line_body[..close_pos].trim()
                        };
                        let after_close = line_body[close_pos + 2..].trim();

                        out.push(format!("{open_prefix}$$"));
                        if !after_open.trim().is_empty() {
                            out.push(format!("{cont_prefix}{}", after_open.trim()));
                        }
                        for &mid in &lines[i + 1..j] {
                            out.push(format_display_math_continuation_line(
                                mid,
                                &cont_prefix,
                                bq_depth,
                            ));
                        }
                        if !before_close.trim().is_empty() {
                            out.push(format!("{cont_prefix}{before_close}"));
                        }
                        out.push(format!("{cont_prefix}$$"));
                        if !after_close.is_empty() {
                            out.push(format!(
                                "{cont_prefix}{}",
                                normalize_inline_math_line(after_close)
                            ));
                        }
                        i = j + 1;
                        prev_blank = false;
                        closed = true;
                        break;
                    }
                    j += 1;
                }

                if closed {
                    continue;
                }

                if !after_open.trim().is_empty() {
                    out.push(format!(
                        "{open_prefix}\\$\\${}",
                        normalize_inline_math_line(after_open)
                    ));
                    i += 1;
                    prev_blank = false;
                    continue;
                }

                if j == i + 1 {
                    out.push(format!("{open_prefix}\\$\\$"));
                    i += 1;
                    prev_blank = false;
                    continue;
                }

                out.push(format!("{open_prefix}$$"));
                for &mid in &lines[i + 1..j] {
                    out.push(format_display_math_continuation_line(
                        mid,
                        &cont_prefix,
                        bq_depth,
                    ));
                }
                out.push(format!("{cont_prefix}$$"));
                i = j;
                prev_blank = false;
                continue;
            }
            // Case C: `after_open` has a single `$` (e.g. `$$x = 1$`) -> fall through to `normalize_inline_math_line`
        }

        // 4. Multi-line `\[ ... \]` display math (including blockquote `> ` and list prefixes)
        if let Some(after_open) = after_prefix.strip_prefix("\\[") {
            if let Some(close_pos) = after_open.find("\\]") {
                let inner = after_open[..close_pos].trim();
                let rest = &after_open[close_pos + 2..];
                if rest.trim().is_empty() {
                    out.push(format!("{open_prefix}$${inner}$${rest}"));
                } else {
                    out.push(format!("{open_prefix}$$"));
                    out.push(format!("{cont_prefix}{inner}"));
                    out.push(format!("{cont_prefix}$$"));
                    out.push(format!(
                        "{cont_prefix}{}",
                        normalize_inline_math_line(rest.trim())
                    ));
                }
                i += 1;
                prev_blank = false;
                continue;
            }
            let bq_depth = count_blockquote_depth(&cont_prefix);
            let mut close_line_idx: Option<(usize, usize)> = None;
            for (j, cand) in lines.iter().enumerate().skip(i + 1) {
                let cand_unquoted = strip_leading_blockquote_prefixes(cand).trim_start();
                if parse_fence_open(cand_unquoted).is_some() {
                    break;
                }
                if let Some(pos) = cand.find("\\]") {
                    close_line_idx = Some((j, pos));
                    break;
                }
            }
            if let Some((close_idx, close_pos)) = close_line_idx {
                out.push(format!("{open_prefix}$$"));
                if !after_open.trim().is_empty() {
                    out.push(format!("{cont_prefix}{}", after_open.trim()));
                }
                for &mid in &lines[i + 1..close_idx] {
                    out.push(format_display_math_continuation_line(
                        mid,
                        &cont_prefix,
                        bq_depth,
                    ));
                }
                let close_line = lines[close_idx];
                let before_close_stripped =
                    strip_leading_blockquote_prefixes(&close_line[..close_pos]).trim();
                if !before_close_stripped.is_empty() {
                    out.push(format!("{cont_prefix}{before_close_stripped}"));
                }
                let after_close = close_line[close_pos + 2..].trim();
                out.push(format!("{cont_prefix}$$"));
                if !after_close.is_empty() {
                    out.push(format!(
                        "{cont_prefix}{}",
                        normalize_inline_math_line(after_close)
                    ));
                }
                i = close_idx + 1;
                prev_blank = false;
                continue;
            }
        }

        out.push(normalize_inline_math_line(line));
        prev_blank = line.trim().is_empty();
        i += 1;
    }

    out.join("\n")
}
