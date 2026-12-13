use super::sanitizers::{split_math_line_prefix, strip_leading_blockquote_prefixes};
use super::scanner::{
    count_repeating, find_closing_math, find_closing_ticks, is_fence_close, next_escaped_advance,
    parse_fence_open,
};

fn is_verbatim_brace_latex_cmd(cmd: &str) -> bool {
    matches!(
        cmd,
        "text"
            | "textbf"
            | "textit"
            | "textrm"
            | "textsf"
            | "texttt"
            | "textup"
            | "textsl"
            | "textsc"
            | "mathrm"
            | "mathbf"
            | "mathsf"
            | "mathtt"
            | "mbox"
            | "hbox"
            | "operatorname"
            | "begin"
            | "end"
    )
}

fn is_excluded_post_script_latex_cmd(cmd: &str) -> bool {
    matches!(
        cmd,
        "right"
            | "end"
            | "middle"
            | "big"
            | "Big"
            | "bigg"
            | "Bigg"
            | "bigr"
            | "Bigr"
            | "biggr"
            | "Biggr"
            | "bigm"
            | "Bigm"
            | "biggm"
            | "Biggm"
            | "quad"
            | "qquad"
            | "limits"
            | "nolimits"
            | "notag"
            | "nonumber"
            | "label"
            | "tag"
            | "hline"
            | "cr"
    )
}

fn find_matching_latex_brace(src: &str, open_brace_idx: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    if bytes.get(open_brace_idx) != Some(&b'{') {
        return None;
    }
    let mut k = open_brace_idx + 1;
    let mut depth = 1usize;
    while k < bytes.len() {
        if bytes[k] == b'\\' {
            k += next_escaped_advance(src, k);
            continue;
        }
        if bytes[k] == b'%' {
            while k < bytes.len() && bytes[k] != b'\n' {
                k += 1;
            }
            continue;
        }
        if bytes[k] == b'{' {
            depth += 1;
            k += 1;
            continue;
        }
        if bytes[k] == b'}' {
            depth -= 1;
            if depth == 0 {
                return Some(k);
            }
            k += 1;
            continue;
        }
        k += src[k..].chars().next().map(char::len_utf8).unwrap_or(1);
    }
    None
}

fn sanitize_latex_math_inner(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len() + 16);
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'%' {
            let start = i;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            if i < bytes.len() {
                i += 1;
            }
            out.push_str(&src[start..i]);
            continue;
        }

        if bytes[i] == b'\\' {
            if i + 1 >= bytes.len() {
                out.push('\\');
                break;
            }
            if !bytes[i + 1].is_ascii_alphabetic() {
                let step = next_escaped_advance(src, i);
                out.push_str(&src[i..i + step]);
                i += step;
                continue;
            }
            let mut cmd_end = i + 1;
            while cmd_end < bytes.len() && bytes[cmd_end].is_ascii_alphabetic() {
                cmd_end += 1;
            }
            let cmd = &src[i + 1..cmd_end];
            if is_verbatim_brace_latex_cmd(cmd) {
                out.push('\\');
                out.push_str(cmd);
                i = cmd_end;
                if cmd == "operatorname" && bytes.get(i) == Some(&b'*') {
                    out.push('*');
                    i += 1;
                }
                let ws_start = i;
                while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                    i += 1;
                }
                out.push_str(&src[ws_start..i]);
                if bytes.get(i) == Some(&b'{')
                    && let Some(close_brace) = find_matching_latex_brace(src, i)
                {
                    out.push_str(&src[i..=close_brace]);
                    i = close_brace + 1;
                }
                continue;
            }
            out.push('\\');
            match cmd {
                "bm" => out.push_str("boldsymbol"),
                "mathbbm" => out.push_str("mathbb"),
                _ => out.push_str(cmd),
            }
            i = cmd_end;
            continue;
        }

        if bytes[i] == b'{' {
            if let Some(close_brace) = find_matching_latex_brace(src, i) {
                out.push('{');
                out.push_str(&sanitize_latex_math_inner(&src[i + 1..close_brace]));
                out.push('}');
                i = close_brace + 1;
                continue;
            }
            out.push('{');
            i += 1;
            continue;
        }

        if bytes[i] == b'^' || bytes[i] == b'_' {
            loop {
                out.push(bytes[i] as char);
                i += 1;
                let ws_start = i;
                while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                out.push_str(&src[ws_start..i]);
                if i >= bytes.len() {
                    break;
                }

                if bytes[i] == b'{' {
                    if let Some(close_brace) = find_matching_latex_brace(src, i) {
                        out.push('{');
                        out.push_str(&sanitize_latex_math_inner(&src[i + 1..close_brace]));
                        out.push('}');
                        i = close_brace + 1;
                    } else {
                        out.push('{');
                        i += 1;
                        break;
                    }
                } else if bytes[i] == b'\\' {
                    if i + 1 < bytes.len() && bytes[i + 1].is_ascii_alphabetic() {
                        let mut cmd_end = i + 1;
                        while cmd_end < bytes.len() && bytes[cmd_end].is_ascii_alphabetic() {
                            cmd_end += 1;
                        }
                        let cmd = &src[i + 1..cmd_end];
                        let is_verbatim = is_verbatim_brace_latex_cmd(cmd);
                        out.push('\\');
                        match cmd {
                            "bm" => out.push_str("boldsymbol"),
                            "mathbbm" => out.push_str("mathbb"),
                            _ => out.push_str(cmd),
                        }
                        i = cmd_end;
                        if cmd == "operatorname" && bytes.get(i) == Some(&b'*') {
                            out.push('*');
                            i += 1;
                        }
                        while bytes.get(i) == Some(&b'{') {
                            let Some(close_brace) = find_matching_latex_brace(src, i) else {
                                break;
                            };
                            if is_verbatim {
                                out.push_str(&src[i..=close_brace]);
                            } else {
                                out.push('{');
                                out.push_str(&sanitize_latex_math_inner(&src[i + 1..close_brace]));
                                out.push('}');
                            }
                            i = close_brace + 1;
                        }
                    } else {
                        let step = next_escaped_advance(src, i);
                        out.push_str(&src[i..i + step]);
                        i += step;
                    }
                } else {
                    let ch = src[i..].chars().next().unwrap();
                    out.push(ch);
                    i += ch.len_utf8();
                }

                let mut peek = i;
                while peek < bytes.len() && matches!(bytes[peek], b' ' | b'\t') {
                    peek += 1;
                }
                if peek < bytes.len() && (bytes[peek] == b'^' || bytes[peek] == b'_') {
                    out.push_str(&src[i..peek]);
                    i = peek;
                    continue;
                }
                break;
            }

            if !src[i..].starts_with("{}") {
                let mut peek = i;
                while peek < bytes.len() && bytes[peek].is_ascii_whitespace() {
                    peek += 1;
                }
                let needs_empty_group = if peek < bytes.len() && bytes[peek].is_ascii_alphanumeric()
                {
                    true
                } else if peek + 1 < bytes.len()
                    && bytes[peek] == b'\\'
                    && bytes[peek + 1].is_ascii_alphabetic()
                {
                    let mut cmd_end = peek + 1;
                    while cmd_end < bytes.len() && bytes[cmd_end].is_ascii_alphabetic() {
                        cmd_end += 1;
                    }
                    let next_cmd = &src[peek + 1..cmd_end];
                    !is_excluded_post_script_latex_cmd(next_cmd)
                } else {
                    false
                };
                if needs_empty_group {
                    out.push_str("{}");
                }
            }
            continue;
        }

        let ch = src[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn sanitize_latex_math_on_line(line: &str) -> String {
    if !line.contains('$') {
        return line.to_string();
    }
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len() + 8);
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx] == b'`' {
            let ticks = count_repeating(bytes, idx, b'`');
            if let Some(close_pos) = find_closing_ticks(bytes, idx + ticks, ticks) {
                out.push_str(&line[idx..close_pos + ticks]);
                idx = close_pos + ticks;
                continue;
            }
            out.push_str(&line[idx..idx + ticks]);
            idx += ticks;
            continue;
        }
        if bytes[idx] == b'\\' && idx + 1 < bytes.len() {
            let step = next_escaped_advance(line, idx);
            out.push_str(&line[idx..idx + step]);
            idx += step;
            continue;
        }
        if bytes[idx] == b'$' {
            let dlen = count_repeating(bytes, idx, b'$');
            if dlen <= 2
                && let Some(close_pos) = find_closing_math(line, idx + dlen, dlen)
            {
                let inner = &line[idx + dlen..close_pos];
                out.push_str(&line[idx..idx + dlen]);
                out.push_str(&sanitize_latex_math_inner(inner));
                out.push_str(&line[close_pos..close_pos + dlen]);
                idx = close_pos + dlen;
                continue;
            }
            out.push_str(&line[idx..idx + dlen]);
            idx += dlen;
            continue;
        }
        let ch = line[idx..].chars().next().unwrap();
        out.push(ch);
        idx += ch.len_utf8();
    }
    out
}

pub(crate) fn sanitize_latex_math_for_pandoc_typst(markdown: &str) -> String {
    if !markdown.contains('$') {
        return markdown.to_string();
    }
    let has_trailing_newline = markdown.ends_with('\n');
    let body = if has_trailing_newline {
        &markdown[..markdown.len() - 1]
    } else {
        markdown
    };
    let lines: Vec<&str> = body.split('\n').collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut i = 0usize;
    let mut prev_blank = true;

    while i < lines.len() {
        let line = lines[i];
        let trimmed_start = line.trim_start();

        if let Some((fence_ch, fence_len, _)) = parse_fence_open(trimmed_start) {
            out.push(line.to_string());
            let mut j = i + 1;
            while j < lines.len() {
                out.push(lines[j].to_string());
                if is_fence_close(lines[j].trim_start(), fence_ch, fence_len) {
                    j += 1;
                    break;
                }
                j += 1;
            }
            i = j;
            prev_blank = false;
            continue;
        }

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

        let (_, cont_prefix, after_prefix) = split_math_line_prefix(line);
        if after_prefix.trim() == "$$" {
            let mut close_idx = None;
            let mut j = i + 1;
            while j < lines.len() {
                let cand_unquoted = strip_leading_blockquote_prefixes(lines[j]).trim_start();
                if parse_fence_open(cand_unquoted).is_some() {
                    break;
                }
                let (_, _, cand_after) = split_math_line_prefix(lines[j]);
                if cand_after.trim() == "$$" {
                    close_idx = Some(j);
                    break;
                }
                j += 1;
            }
            if let Some(end_j) = close_idx {
                out.push(line.to_string());
                let mut prefixes: Vec<&str> = Vec::with_capacity(end_j - i - 1);
                let mut bodies: Vec<&str> = Vec::with_capacity(end_j - i - 1);
                for &mid in &lines[i + 1..end_j] {
                    if !cont_prefix.is_empty() && mid.starts_with(&cont_prefix) {
                        prefixes.push(&mid[..cont_prefix.len()]);
                        bodies.push(&mid[cont_prefix.len()..]);
                    } else if cont_prefix.contains('>') {
                        let stripped = strip_leading_blockquote_prefixes(mid);
                        let p_len = mid.len() - stripped.len();
                        prefixes.push(&mid[..p_len]);
                        bodies.push(stripped);
                    } else {
                        prefixes.push("");
                        bodies.push(mid);
                    }
                }
                let joined_math = bodies.join("\n");
                let sanitized_math = sanitize_latex_math_inner(&joined_math);
                for (idx_line, s_line) in sanitized_math.split('\n').enumerate() {
                    let pref = prefixes.get(idx_line).copied().unwrap_or(cont_prefix.as_str());
                    out.push(format!("{pref}{s_line}"));
                }
                out.push(lines[end_j].to_string());
                i = end_j + 1;
                prev_blank = false;
                continue;
            }
        }

        out.push(sanitize_latex_math_on_line(line));
        prev_blank = line.trim().is_empty();
        i += 1;
    }

    let mut joined = out.join("\n");
    if has_trailing_newline {
        joined.push('\n');
    }
    joined
}
