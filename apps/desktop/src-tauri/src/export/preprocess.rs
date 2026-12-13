use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use crate::research::bibtex::AcademicBibliography;
use crate::tasks::ResolvedChunk;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreprocessTarget {
    Markdown,
    MarkdownZip,
    ObsidianMarkdown,
    PandocDocx,
    PandocTypst,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectedAsset {
    pub original_ref: String,
    pub source_path: PathBuf,
    pub archive_rel_path: String,
    pub transcoded_bytes: Option<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct PreprocessedDoc {
    pub markdown: String,
    pub missing_citations: usize,
    pub warnings: Vec<String>,
    pub assets: Vec<CollectedAsset>,
    pub used_academic_citekeys: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CalloutKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl CalloutKind {
    fn from_marker_ext(token: &str) -> Option<(Self, bool)> {
        match token.to_ascii_uppercase().as_str() {
            "NOTE" => Some((Self::Note, true)),
            "TIP" => Some((Self::Tip, true)),
            "IMPORTANT" => Some((Self::Important, true)),
            "WARNING" => Some((Self::Warning, true)),
            "CAUTION" => Some((Self::Caution, true)),
            "ABSTRACT" | "SUMMARY" | "TLDR" | "INFO" | "TODO" | "EXAMPLE" | "QUOTE" | "CITE" => {
                Some((Self::Note, false))
            }
            "HINT" | "SUCCESS" | "CHECK" | "DONE" => Some((Self::Tip, false)),
            "QUESTION" | "HELP" | "FAQ" => Some((Self::Important, false)),
            "ATTENTION" => Some((Self::Warning, false)),
            "FAILURE" | "FAIL" | "MISSING" | "DANGER" | "ERROR" | "BUG" => {
                Some((Self::Caution, false))
            }
            _ => None,
        }
    }

    fn gfm_tag(self) -> &'static str {
        match self {
            Self::Note => "NOTE",
            Self::Tip => "TIP",
            Self::Important => "IMPORTANT",
            Self::Warning => "WARNING",
            Self::Caution => "CAUTION",
        }
    }

    fn custom_style(self) -> &'static str {
        match self {
            Self::Note => "CalloutNote",
            Self::Tip => "CalloutTip",
            Self::Important => "CalloutImportant",
            Self::Warning => "CalloutWarning",
            Self::Caution => "CalloutCaution",
        }
    }

    fn label(self, is_zh: bool) -> &'static str {
        match (self, is_zh) {
            (Self::Note, true) => "注记",
            (Self::Tip, true) => "提示",
            (Self::Important, true) => "重要",
            (Self::Warning, true) => "警告",
            (Self::Caution, true) => "注意",
            (Self::Note, false) => "Note",
            (Self::Tip, false) => "Tip",
            (Self::Important, false) => "Important",
            (Self::Warning, false) => "Warning",
            (Self::Caution, false) => "Caution",
        }
    }
}

struct UsedCitation {
    index: usize,
    chunk: ResolvedChunk,
}

struct Scanner<'a> {
    citations: &'a HashMap<String, ResolvedChunk>,
    academic_bib: Option<&'a AcademicBibliography>,
    include_citations: bool,
    is_zh: bool,
    target: PreprocessTarget,
    has_asset_root: bool,
    allowed_asset_root: Option<PathBuf>,
    used_citation_map: HashMap<String, usize>,
    used_citations: Vec<UsedCitation>,
    used_academic_set: BTreeSet<String>,
    used_academic_order: Vec<String>,
    missing_citations: usize,
    warnings: BTreeSet<String>,
    assets_by_canonical: HashMap<PathBuf, String>,
    assets: Vec<CollectedAsset>,
    ref_defs: HashMap<String, String>,
}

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

fn rescue_standalone_math_citations(segment: &str) -> String {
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

fn count_blockquote_depth(prefix: &str) -> usize {
    prefix.bytes().filter(|&b| b == b'>').count()
}

fn strip_leading_blockquote_depth(line: &str, depth: usize) -> Option<&str> {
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

fn has_callout_prefix(line: &str) -> bool {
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

fn has_html_img_prefix(s: &str) -> bool {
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

fn is_structural_markdown_boundary(after_prefix: &str) -> bool {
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

fn split_math_line_prefix(line: &str) -> (&str, String, &str) {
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

fn strip_leading_blockquote_prefixes(s: &str) -> &str {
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

impl<'a> Scanner<'a> {
    fn new(
        citations: &'a HashMap<String, ResolvedChunk>,
        academic_bib: Option<&'a AcademicBibliography>,
        include_citations: bool,
        out_lang: &str,
        target: PreprocessTarget,
        allowed_asset_root: Option<&Path>,
    ) -> Self {
        let has_asset_root = allowed_asset_root.is_some();
        let canonical_root = allowed_asset_root.and_then(|p| std::fs::canonicalize(p).ok());
        Self {
            citations,
            academic_bib: academic_bib.filter(|b| !b.is_empty()),
            include_citations,
            is_zh: out_lang.to_ascii_lowercase().starts_with("zh"),
            target,
            has_asset_root,
            allowed_asset_root: canonical_root,
            used_citation_map: HashMap::new(),
            used_citations: Vec::new(),
            used_academic_set: BTreeSet::new(),
            used_academic_order: Vec::new(),
            missing_citations: 0,
            warnings: BTreeSet::new(),
            assets_by_canonical: HashMap::new(),
            assets: Vec::new(),
            ref_defs: HashMap::new(),
        }
    }

    fn record_academic_key(&mut self, key: &str) {
        if self.used_academic_set.insert(key.to_string()) {
            self.used_academic_order.push(key.to_string());
        }
    }

    fn pandoc_academic_citations_active(&self) -> bool {
        matches!(
            self.target,
            PreprocessTarget::PandocTypst | PreprocessTarget::PandocDocx
        ) && self.include_citations
            && self.academic_bib.is_some()
    }

    fn markdown_academic_citations_active(&self) -> bool {
        matches!(
            self.target,
            PreprocessTarget::Markdown
                | PreprocessTarget::MarkdownZip
                | PreprocessTarget::ObsidianMarkdown
        ) && self.include_citations
            && self.academic_bib.is_some()
    }

    fn add_warning(&mut self, code: &str) {
        self.warnings.insert(code.to_string());
    }

    fn process(&mut self, input: &str) -> String {
        let mut out_lines = self.process_body_lines(input);

        if self.include_citations && !self.used_citations.is_empty() {
            while out_lines.last().is_some_and(|l| l.is_empty()) {
                out_lines.pop();
            }
            out_lines.push(String::new());
            out_lines.extend(self.render_study_references_lines());
        }

        if self.markdown_academic_citations_active()
            && let Some(bib) = self.academic_bib
        {
            let selected = select_academic_bib_entries(bib, &self.used_academic_order);
            if !selected.is_empty() {
                while out_lines.last().is_some_and(|l| l.is_empty()) {
                    out_lines.pop();
                }
                out_lines.push(String::new());
                let heading = match (self.used_citations.is_empty(), self.is_zh) {
                    (true, true) => "## 参考文献",
                    (true, false) => "## References",
                    (false, true) => "## 学术参考文献",
                    (false, false) => "## Academic References",
                };
                out_lines.push(heading.to_string());
                out_lines.push(String::new());
                for entry in selected {
                    out_lines.push(format_academic_bib_markdown_item(entry));
                }
            }
        }

        let mut result = out_lines.join("\n");
        if !result.ends_with('\n') {
            result.push('\n');
        }
        if self.target == PreprocessTarget::PandocTypst {
            result = sanitize_latex_math_for_pandoc_typst(&result);
        }
        result
    }

    fn render_study_references_lines(&self) -> Vec<String> {
        if self.used_citations.is_empty() {
            return Vec::new();
        }
        let mut lines = Vec::with_capacity(self.used_citations.len() + 4);
        lines.push(if self.is_zh {
            "## 参考来源".to_string()
        } else {
            "## References".to_string()
        });
        lines.push(String::new());
        lines.push(if self.is_zh {
            "| 序号 | 资料 | 章节 | 页码 | 摘录 |".to_string()
        } else {
            "| # | Material | Section | Pages | Excerpt |".to_string()
        });
        lines.push("| --- | --- | --- | --- | --- |".to_string());

        for used in &self.used_citations {
            let c = &used.chunk;
            let pages = if c.page_start == c.page_end {
                format!("p.{}", c.page_start)
            } else {
                format!("p.{}-{}", c.page_start, c.page_end)
            };
            lines.push(format!(
                "| [{}] | {} | {} | {} | {} |",
                used.index,
                escape_md_cell(&c.material_title),
                escape_md_cell(&c.section_title),
                pages,
                escape_md_cell(&c.snippet),
            ));
        }
        lines
    }

    fn process_body_lines(&mut self, input: &str) -> Vec<String> {
        let normalized = normalize_knowstar_markdown(input);
        let lines: Vec<&str> = normalized.split('\n').collect();
        self.ref_defs = collect_markdown_ref_defs(&lines);
        let mut out_lines: Vec<String> = Vec::with_capacity(lines.len());

        let mut i = 0;
        let mut prev_blank = true;

        while i < lines.len() {
            let line = lines[i];
            let trimmed_start = line.trim_start();
            let trimmed = line.trim();

            // 1. Fenced code blocks (``` or ~~~, length >= 3)
            if let Some((fence_ch, fence_len, info)) = parse_fence_open(trimmed_start) {
                let mut block_body = Vec::new();
                let mut j = i + 1;
                let mut closed = false;
                while j < lines.len() {
                    if is_fence_close(lines[j].trim_start(), fence_ch, fence_len) {
                        closed = true;
                        break;
                    }
                    block_body.push(lines[j]);
                    j += 1;
                }
                let next_i = if closed { j + 1 } else { lines.len() };
                let info_lang = info.split_whitespace().next().unwrap_or("").to_ascii_lowercase();

                if info_lang == "mermaid" {
                    let body_str = block_body.join("\n");
                    match self.target {
                        PreprocessTarget::Markdown
                        | PreprocessTarget::MarkdownZip
                        | PreprocessTarget::ObsidianMarkdown => {
                            out_lines.push(line.to_string());
                            for b in &block_body {
                                out_lines.push((*b).to_string());
                            }
                            if closed {
                                out_lines.push(lines[j].to_string());
                            }
                        }
                        PreprocessTarget::PandocDocx | PreprocessTarget::PandocTypst => {
                            self.add_warning("mermaid_kept_as_source");
                            let title = if self.is_zh {
                                "Mermaid 图表源码"
                            } else {
                                "Mermaid Diagram (Source)"
                            };
                            out_lines.push("::: {custom-style=\"CalloutNote\"}".to_string());
                            out_lines.push(format!("**{title}**"));
                            out_lines.push(String::new());
                            out_lines.push("```text".to_string());
                            out_lines.push(body_str);
                            out_lines.push("```".to_string());
                            out_lines.push(":::".to_string());
                        }
                    }
                } else if info_lang == "ks-question" {
                    let body_str = block_body.join("\n");
                    self.emit_question_block(&body_str, &mut out_lines);
                } else {
                    // Protected code block: copy verbatim without citation/image rewrites
                    out_lines.push(line.to_string());
                    for b in &block_body {
                        out_lines.push((*b).to_string());
                    }
                    if closed {
                        out_lines.push(lines[j].to_string());
                    }
                }

                i = next_i;
                prev_blank = false;
                continue;
            }

            // 2. :::question ... ::: container
            if is_question_open(trimmed) {
                let mut block_body = Vec::new();
                let mut j = i + 1;
                let mut closed = false;
                while j < lines.len() {
                    if is_directive_close(lines[j].trim()) {
                        closed = true;
                        break;
                    }
                    block_body.push(lines[j]);
                    j += 1;
                }
                if closed {
                    let body_str = block_body.join("\n");
                    self.emit_question_block(&body_str, &mut out_lines);
                    i = j + 1;
                    prev_blank = false;
                    continue;
                }
            }

            // 3. Display math block ($$ ... $$)
            if let Some(after_open) = trimmed_start.strip_prefix("$$") {
                let open_end = line.len() - after_open.len();
                if find_closing_math(line, open_end, 2).is_some() {
                    out_lines.push(self.process_inline(line));
                    i += 1;
                    prev_blank = false;
                    continue;
                }
                let mut found_close: Option<(usize, usize)> = None;
                let mut j = i + 1;
                while j < lines.len() {
                    let cand_ts = lines[j].trim_start();
                    if parse_fence_open(cand_ts).is_some()
                        || is_structural_markdown_boundary(cand_ts)
                    {
                        break;
                    }
                    if let Some(close_pos) = find_closing_math(lines[j], 0, 2) {
                        found_close = Some((j, close_pos));
                        break;
                    }
                    j += 1;
                }
                if let Some((close_idx, close_pos)) = found_close {
                    out_lines.push(line.to_string());
                    for mid in &lines[i + 1..close_idx] {
                        out_lines.push((*mid).to_string());
                    }
                    let split_at = close_pos + 2;
                    let prefix = &lines[close_idx][..split_at];
                    let suffix = &lines[close_idx][split_at..];
                    if suffix.is_empty() {
                        out_lines.push(lines[close_idx].to_string());
                    } else {
                        let processed_suffix = self.process_inline(suffix);
                        if processed_suffix.trim().is_empty() && suffix != processed_suffix {
                            out_lines.push(prefix.to_string());
                        } else {
                            out_lines.push(format!("{prefix}{processed_suffix}"));
                        }
                    }
                    i = close_idx + 1;
                    prev_blank = false;
                    continue;
                }
                // Unclosed `$$`: fall through to regular inline processing so trailing
                // citations/images remain validated and are never swallowed.
            }

            // 4. Indented code block (4 spaces or tab after blank line)
            if prev_blank && (line.starts_with("    ") || line.starts_with('\t')) {
                out_lines.push(line.to_string());
                let mut j = i + 1;
                while j < lines.len() {
                    let next = lines[j];
                    if next.trim().is_empty() || next.starts_with("    ") || next.starts_with('\t') {
                        out_lines.push(next.to_string());
                        j += 1;
                    } else {
                        break;
                    }
                }
                i = j;
                prev_blank = false;
                continue;
            }

            // 5. HTML block (comment or block tag at line start)
            if is_html_block_start(trimmed_start) {
                if trimmed_start.starts_with("<!--") {
                    out_lines.push(line.to_string());
                    if !trimmed_start.contains("-->") {
                        let mut j = i + 1;
                        while j < lines.len() {
                            out_lines.push(lines[j].to_string());
                            if lines[j].contains("-->") {
                                j += 1;
                                break;
                            }
                            j += 1;
                        }
                        i = j;
                    } else {
                        i += 1;
                    }
                    prev_blank = false;
                    continue;
                }
                let mut html_lines = vec![line];
                let mut j = i + 1;
                while j < lines.len() && !lines[j].trim().is_empty() {
                    html_lines.push(lines[j]);
                    j += 1;
                }
                let joined_block = html_lines.join("\n");
                let sanitized_block = self.rewrite_html_imgs_in_fragment(&joined_block);
                for sl in sanitized_block.split('\n') {
                    out_lines.push(sl.to_string());
                }
                i = j;
                prev_blank = false;
                continue;
            }

            // 6. GitHub / Obsidian-style Callout block (> [!TYPE][+|-] [title])
            if let Some(header) = parse_callout_header(trimmed_start) {
                let mut quote_lines = Vec::new();
                let mut j = i + 1;
                while j < lines.len() {
                    let q_trimmed = lines[j].trim_start();
                    if let Some(rest) = strip_blockquote_prefix(q_trimmed) {
                        quote_lines.push(rest);
                        j += 1;
                    } else {
                        break;
                    }
                }
                self.emit_callout_block(header, &quote_lines, &mut out_lines);
                i = j;
                prev_blank = false;
                continue;
            }

            // 7. Regular line: process inline spans (citations + Markdown/HTML images)
            if has_unclosed_html_img(line) {
                let mut combined = line.to_string();
                let mut end_idx = i;
                while has_unclosed_html_img(&combined)
                    && end_idx + 1 < lines.len()
                    && !lines[end_idx + 1].trim().is_empty()
                    && parse_fence_open(lines[end_idx + 1].trim_start()).is_none()
                    && end_idx - i < 16
                {
                    end_idx += 1;
                    combined.push(' ');
                    combined.push_str(lines[end_idx].trim());
                }
                out_lines.push(self.process_inline(&combined));
                prev_blank = false;
                i = end_idx + 1;
                continue;
            }

            let processed_line = self.process_inline(line);
            if !trimmed.is_empty() && processed_line.trim().is_empty() {
                i += 1;
                continue;
            }
            out_lines.push(processed_line);
            prev_blank = trimmed.is_empty();
            i += 1;
        }

        out_lines
    }

    fn emit_callout_block(
        &mut self,
        header: ParsedCalloutHeader<'_>,
        raw_body: &[&str],
        out_lines: &mut Vec<String>,
    ) {
        let kind = header.kind;
        let title_processed = header
            .custom_title
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|t| self.process_inline(t));

        let mut body_processed: Vec<String> = Vec::with_capacity(raw_body.len());
        let mut in_fence: Option<(char, usize)> = None;
        let mut in_math = false;
        for &l in raw_body {
            let l_trimmed = l.trim_start();
            if let Some((fence_ch, fence_len)) = in_fence {
                body_processed.push(l.to_string());
                if is_fence_close(l_trimmed, fence_ch, fence_len) {
                    in_fence = None;
                }
                continue;
            }
            if in_math {
                if let Some(close_pos) = find_closing_math(l, 0, 2) {
                    let split_at = close_pos + 2;
                    let prefix = &l[..split_at];
                    let suffix = &l[split_at..];
                    if suffix.is_empty() {
                        body_processed.push(l.to_string());
                    } else {
                        let processed_suffix = self.process_inline(suffix);
                        if processed_suffix.trim().is_empty() && suffix != processed_suffix {
                            body_processed.push(prefix.to_string());
                        } else {
                            body_processed.push(format!("{prefix}{processed_suffix}"));
                        }
                    }
                    in_math = false;
                } else {
                    body_processed.push(l.to_string());
                }
                continue;
            }
            if let Some((fence_ch, fence_len, _info)) = parse_fence_open(l_trimmed) {
                body_processed.push(l.to_string());
                in_fence = Some((fence_ch, fence_len));
                continue;
            }
            if let Some(after_open) = l_trimmed.strip_prefix("$$") {
                let open_end = l.len() - after_open.len();
                if find_closing_math(l, open_end, 2).is_none() {
                    body_processed.push(l.to_string());
                    in_math = true;
                    continue;
                }
            }
            body_processed.push(self.process_inline(l));
        }
        while body_processed.first().is_some_and(|l| l.trim().is_empty()) {
            body_processed.remove(0);
        }
        while body_processed.last().is_some_and(|l| l.trim().is_empty()) {
            body_processed.pop();
        }

        match self.target {
            PreprocessTarget::ObsidianMarkdown => {
                let tag = header.raw_tag.to_ascii_lowercase();
                let fold = header
                    .fold_marker
                    .map(|c| c.to_string())
                    .unwrap_or_default();
                if let Some(title) = title_processed {
                    out_lines.push(format!("> [!{tag}]{fold} {title}"));
                } else {
                    out_lines.push(format!("> [!{tag}]{fold}"));
                }
                for line in body_processed {
                    if line.is_empty() {
                        out_lines.push(">".to_string());
                    } else {
                        out_lines.push(format!("> {line}"));
                    }
                }
            }
            PreprocessTarget::Markdown | PreprocessTarget::MarkdownZip => {
                if header.is_gfm && header.fold_marker.is_none() {
                    out_lines.push(format!("> [!{}]", kind.gfm_tag()));
                    if let Some(title) = title_processed {
                        out_lines.push(format!("> **{title}**"));
                        if !body_processed.is_empty() {
                            out_lines.push(">".to_string());
                        }
                    }
                } else {
                    let tag = header.raw_tag.to_ascii_lowercase();
                    let fold = header
                        .fold_marker
                        .map(|c| c.to_string())
                        .unwrap_or_default();
                    if let Some(title) = title_processed {
                        out_lines.push(format!("> [!{tag}]{fold} {title}"));
                    } else {
                        out_lines.push(format!("> [!{tag}]{fold}"));
                    }
                }
                for line in body_processed {
                    if line.is_empty() {
                        out_lines.push(">".to_string());
                    } else {
                        out_lines.push(format!("> {line}"));
                    }
                }
            }
            PreprocessTarget::PandocDocx | PreprocessTarget::PandocTypst => {
                let default_label = kind.label(self.is_zh);
                let header = match title_processed {
                    Some(title) => format!("**{default_label} — {title}**"),
                    None => format!("**{default_label}**"),
                };
                out_lines.push(format!("::: {{custom-style=\"{}\"}}", kind.custom_style()));
                out_lines.push(header);
                if !body_processed.is_empty() {
                    out_lines.push(String::new());
                    out_lines.extend(body_processed);
                }
                out_lines.push(":::".to_string());
            }
        }
    }

    fn emit_question_block(&mut self, raw: &str, out_lines: &mut Vec<String>) {
        self.add_warning("question_rendered_as_card");
        if let Some(q) = parse_question_block(raw) {
            let badge = if self.is_zh { "练习题" } else { "Question" };
            let mut meta_parts = Vec::new();
            if let Some(ref qt) = q.q_type {
                meta_parts.push(qt.clone());
            }
            if let Some(ref diff) = q.difficulty {
                meta_parts.push(if self.is_zh {
                    format!("难度 {diff}")
                } else {
                    format!("Difficulty {diff}")
                });
            }
            let header = if meta_parts.is_empty() {
                format!("**[{badge}]**")
            } else {
                format!("**[{badge} · {}]**", meta_parts.join(" · "))
            };

            match self.target {
                PreprocessTarget::Markdown
                | PreprocessTarget::MarkdownZip
                | PreprocessTarget::ObsidianMarkdown => {
                    out_lines.push(format!("> {header} {}", self.process_inline(&q.stem)));
                    if !q.options.is_empty() {
                        out_lines.push(">".to_string());
                        for opt in &q.options {
                            out_lines.push(format!("> - {}", self.process_inline(opt)));
                        }
                    }
                    if let Some(ref ans) = q.answer {
                        let ans_label = if self.is_zh { "参考答案" } else { "Answer" };
                        out_lines.push(">".to_string());
                        out_lines.push(format!("> **{ans_label}**: {}", self.process_inline(ans)));
                    }
                    if let Some(ref exp) = q.explanation {
                        let exp_label = if self.is_zh { "解析" } else { "Explanation" };
                        out_lines.push(format!("> **{exp_label}**: {}", self.process_inline(exp)));
                    }
                }
                PreprocessTarget::PandocDocx | PreprocessTarget::PandocTypst => {
                    out_lines.push("::: {custom-style=\"CalloutNote\"}".to_string());
                    out_lines.push(format!("{header} {}", self.process_inline(&q.stem)));
                    if !q.options.is_empty() {
                        out_lines.push(String::new());
                        for opt in &q.options {
                            out_lines.push(format!("- {}", self.process_inline(opt)));
                        }
                    }
                    if let Some(ref ans) = q.answer {
                        let ans_label = if self.is_zh { "参考答案" } else { "Answer" };
                        out_lines.push(String::new());
                        out_lines.push(format!("**{ans_label}**: {}", self.process_inline(ans)));
                    }
                    if let Some(ref exp) = q.explanation {
                        let exp_label = if self.is_zh { "解析" } else { "Explanation" };
                        out_lines.push(String::new());
                        out_lines.push(format!("**{exp_label}**: {}", self.process_inline(exp)));
                    }
                    out_lines.push(":::".to_string());
                }
            }
        } else {
            out_lines.push("```text".to_string());
            out_lines.push(raw.trim().to_string());
            out_lines.push("```".to_string());
        }
    }

    fn process_inline(&mut self, line: &str) -> String {
        let mut out = String::with_capacity(line.len());
        let bytes = line.as_bytes();
        let mut idx = 0;

        while idx < bytes.len() {
            // 1. Inline code span (`...`)
            if bytes[idx] == b'`' {
                let tick_len = count_repeating(bytes, idx, b'`');
                if let Some(close_pos) = find_closing_ticks(bytes, idx + tick_len, tick_len) {
                    out.push_str(&line[idx..close_pos + tick_len]);
                    idx = close_pos + tick_len;
                    continue;
                }
                out.push_str(&line[idx..idx + tick_len]);
                idx += tick_len;
                continue;
            }

            // 2. Escaped dollar or inline math ($...$ or $$...$$)
            if bytes[idx] == b'\\' && idx + 1 < bytes.len() {
                let ch_len = line[idx + 1..]
                    .chars()
                    .next()
                    .map(char::len_utf8)
                    .unwrap_or(1);
                out.push_str(&line[idx..idx + 1 + ch_len]);
                idx += 1 + ch_len;
                continue;
            }

            if bytes[idx] == b'$' {
                let dollar_len = count_repeating(bytes, idx, b'$');
                if dollar_len <= 2
                    && let Some(close_pos) = find_closing_math(line, idx + dollar_len, dollar_len)
                {
                    out.push_str(&line[idx..close_pos + dollar_len]);
                    idx = close_pos + dollar_len;
                    continue;
                }
                out.push_str(&line[idx..idx + dollar_len]);
                idx += dollar_len;
                continue;
            }

            // 3. Inline HTML <img ...> interception (validated identically to Markdown images)
            if bytes[idx] == b'<'
                && let Some(img) = parse_html_img_tag(&line[idx..])
            {
                let rewritten = self.handle_html_img(&img);
                out.push_str(&rewritten);
                idx += img.consumed;
                continue;
            }

            // 3.5. Other inline HTML tag/comment (<...>)
            if bytes[idx] == b'<'
                && (line[idx..].starts_with("<!--")
                    || line[idx + 1..]
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_alphabetic() || c == '/'))
            {
                let end_marker = if line[idx..].starts_with("<!--") { "-->" } else { ">" };
                if let Some(rel_end) = line[idx..].find(end_marker) {
                    let end = idx + rel_end + end_marker.len();
                    out.push_str(&line[idx..end]);
                    idx = end;
                    continue;
                }
            }

            // 4. KnowStar citation [[cite:<id>|<label>]]
            if line[idx..].starts_with("[[cite:")
                && let Some(rel_end) = line[idx + 7..].find("]]")
                && !line[idx + 7..idx + 7 + rel_end].contains('\n')
            {
                let inner = &line[idx + 7..idx + 7 + rel_end];
                let (raw_id, raw_label) = match inner.split_once('|') {
                    Some((id, label)) => (id.trim(), label.trim()),
                    None => (inner.trim(), ""),
                };
                let replacement = self.resolve_citation(raw_id, raw_label);
                if replacement.is_empty() {
                    let after_cite = &line[idx + 7 + rel_end + 2..];
                    let next_char = after_cite.chars().next();
                    if out.ends_with(' ')
                        && next_char.is_none_or(|c| c == ' ' || is_closing_or_punct(c))
                    {
                        out.pop();
                    }
                } else {
                    out.push_str(&replacement);
                }
                idx = idx + 7 + rel_end + 2;
                continue;
            }

            // 5. Markdown image ![alt](target) or reference image ![alt][ref] / ![alt][] / ![alt]
            if line[idx..].starts_with("![") {
                if let Some((alt, raw_dest, consumed)) = parse_md_image(&line[idx..]) {
                    let rewritten = self.handle_image(&alt, &raw_dest);
                    out.push_str(&rewritten);
                    idx += consumed;
                    continue;
                }
                if let Some((alt, raw_dest, consumed)) =
                    parse_md_ref_image(&line[idx..], &self.ref_defs)
                {
                    let rewritten = self.handle_image(&alt, &raw_dest);
                    out.push_str(&rewritten);
                    idx += consumed;
                    continue;
                }
            }

            // 5.5. Bracketed academic citations [@key, p. 3; @key2] for Markdown targets
            if bytes[idx] == b'['
                && self.markdown_academic_citations_active()
                && let Some((rendered_cite, consumed)) =
                    self.try_rewrite_markdown_bracket_cite(&line[idx..])
            {
                out.push_str(&rendered_cite);
                idx += consumed;
                continue;
            }

            // 6. Academic @citekey normalization & escaping of unknown @identifiers for Pandoc +citations / Markdown
            if bytes[idx] == b'@' && self.pandoc_academic_citations_active() {
                let prev_src = line[..idx].chars().next_back();
                let can_start_citation = match prev_src {
                    None => true,
                    Some(c)
                        if c.is_ascii_alphanumeric()
                            || matches!(c, '_' | '.' | '+' | '/' | '%' | '=' | '@' | '\\') =>
                    {
                        false
                    }
                    Some('-') => {
                        // Allow Pandoc author-suppressed citations like `[-@key]` or ` -@key`
                        let mut rev = line[..idx].chars().rev();
                        let _ = rev.next(); // '-'
                        matches!(rev.next(), None | Some(' ' | '\t' | '[' | ';' | '('))
                    }
                    _ => true,
                };
                if can_start_citation
                    && let Some(ident_len) = scan_pandoc_citekey(&line[idx + 1..])
                {
                    let ident = &line[idx + 1..idx + 1 + ident_len];
                    let followed_by_at = line[idx + 1 + ident_len..].starts_with('@');
                    if !followed_by_at
                        && let Some(canonical) = self
                            .academic_bib
                            .and_then(|b| b.resolve_key(ident))
                            .map(ToOwned::to_owned)
                    {
                        self.record_academic_key(&canonical);
                        out.push('@');
                        out.push_str(&canonical);
                        if line[idx + 1 + ident_len..]
                            .chars()
                            .next()
                            .is_some_and(|c| !c.is_ascii() && c.is_alphabetic())
                        {
                            out.push(' ');
                        }
                    } else {
                        out.push_str("\\@");
                        out.push_str(ident);
                    }
                    idx += 1 + ident_len;
                    continue;
                }
            }

            if bytes[idx] == b'@' && self.markdown_academic_citations_active() {
                let prev_src = line[..idx].chars().next_back();
                let boundary_ok = prev_src.is_none_or(|c| {
                    !c.is_ascii_alphanumeric()
                        && !matches!(c, '_' | '.' | '+' | '-' | '/' | '%' | '=' | '@' | '\\')
                });
                if boundary_ok && let Some(ident_len) = scan_pandoc_citekey(&line[idx + 1..]) {
                    let ident = &line[idx + 1..idx + 1 + ident_len];
                    let followed_by_at = line[idx + 1 + ident_len..].starts_with('@');
                    if !followed_by_at
                        && let Some(canonical) = self
                            .academic_bib
                            .and_then(|b| b.resolve_key(ident))
                            .map(ToOwned::to_owned)
                    {
                        self.record_academic_key(&canonical);
                        out.push_str(&format!("[@{canonical}](#ref-{canonical})"));
                        idx += 1 + ident_len;
                        continue;
                    }
                }
            }

            let ch = line[idx..].chars().next().unwrap();
            out.push(ch);
            idx += ch.len_utf8();
        }

        out
    }

    fn resolve_citation(&mut self, chunk_id: &str, raw_label: &str) -> String {
        if !self.include_citations || chunk_id.is_empty() {
            return String::new();
        }

        if let Some(chunk) = self.citations.get(chunk_id) {
            if self.pandoc_academic_citations_active()
                && let Some(citekey) = self
                    .academic_bib
                    .and_then(|b| b.material_to_citekey.get(&chunk.material_id))
                    .cloned()
            {
                self.record_academic_key(&citekey);
                let locator = if !raw_label.is_empty() {
                    sanitize_pandoc_locator(raw_label)
                } else if chunk.page_start > 0 {
                    format!("p. {}", chunk.page_start)
                } else {
                    String::new()
                };
                return if locator.is_empty() {
                    format!("[@{citekey}]")
                } else {
                    format!("[@{citekey}, {locator}]")
                };
            }

            if self.markdown_academic_citations_active()
                && let Some(citekey) = self
                    .academic_bib
                    .and_then(|b| b.material_to_citekey.get(&chunk.material_id))
                    .cloned()
            {
                self.record_academic_key(&citekey);
            }

            let ref_idx = if let Some(&existing) = self.used_citation_map.get(chunk_id) {
                existing
            } else {
                let next_idx = self.used_citations.len() + 1;
                self.used_citation_map.insert(chunk_id.to_string(), next_idx);
                self.used_citations.push(UsedCitation {
                    index: next_idx,
                    chunk: chunk.clone(),
                });
                next_idx
            };

            let display = if !raw_label.is_empty() {
                raw_label.to_string()
            } else {
                format!("p.{}", chunk.page_start)
            };
            format!("[{display}][{ref_idx}]")
        } else {
            if self.pandoc_academic_citations_active()
                && let Some(citekey) = self
                    .academic_bib
                    .and_then(|b| {
                        b.paper_to_citekey
                            .get(chunk_id)
                            .map(String::as_str)
                            .or_else(|| b.resolve_key(chunk_id))
                    })
                    .map(ToOwned::to_owned)
            {
                self.record_academic_key(&citekey);
                let locator = sanitize_pandoc_locator(raw_label);
                return if locator.is_empty() {
                    format!("[@{citekey}]")
                } else {
                    format!("[@{citekey}, {locator}]")
                };
            }

            if self.markdown_academic_citations_active()
                && let Some(citekey) = self
                    .academic_bib
                    .and_then(|b| {
                        b.paper_to_citekey
                            .get(chunk_id)
                            .map(String::as_str)
                            .or_else(|| b.resolve_key(chunk_id))
                    })
                    .map(ToOwned::to_owned)
            {
                self.record_academic_key(&citekey);
                let locator = sanitize_pandoc_locator(raw_label);
                return if locator.is_empty() {
                    format!("[@{citekey}](#ref-{citekey})")
                } else {
                    format!("[@{citekey}, {locator}](#ref-{citekey})")
                };
            }

            self.missing_citations += 1;
            self.add_warning("missing_citations_omitted");
            if !raw_label.is_empty() {
                format!("[{raw_label}]")
            } else {
                String::new()
            }
        }
    }

    fn try_rewrite_markdown_bracket_cite(&mut self, s: &str) -> Option<(String, usize)> {
        if !s.starts_with('[') {
            return None;
        }
        let close = s[1..].find(']')?;
        let inner = s[1..1 + close].trim();
        if inner.is_empty() || !inner.contains('@') {
            return None;
        }
        let after = &s[1 + close + 1..];
        if after.starts_with('(') || after.starts_with('[') {
            return None;
        }
        let bib = self.academic_bib?;
        let parts: Vec<&str> = inner.split(';').collect();
        let mut rendered_items: Vec<(String, String)> = Vec::with_capacity(parts.len());

        for part in &parts {
            let p = part.trim();
            let p_no_minus = p.strip_prefix('-').unwrap_or(p).trim_start();
            let after_at = p_no_minus.strip_prefix('@')?;
            let ident_len = scan_pandoc_citekey(after_at)?;
            let ident = &after_at[..ident_len];
            let tail = &after_at[ident_len..];
            if !tail.is_empty()
                && !tail.starts_with(',')
                && !tail.starts_with(char::is_whitespace)
            {
                return None;
            }
            if tail.contains('@') {
                return None;
            }
            let canonical = bib.resolve_key(ident)?.to_string();
            let loc = sanitize_pandoc_locator(tail.trim().strip_prefix(',').unwrap_or(tail));
            let link = if loc.is_empty() {
                format!("[@{canonical}](#ref-{canonical})")
            } else {
                format!("[@{canonical}, {loc}](#ref-{canonical})")
            };
            rendered_items.push((canonical, link));
        }
        if rendered_items.is_empty() {
            return None;
        }
        for (key, _) in &rendered_items {
            self.record_academic_key(key);
        }
        let out = if rendered_items.len() == 1 {
            rendered_items.into_iter().next().unwrap().1
        } else {
            let links: Vec<String> = rendered_items.into_iter().map(|(_, l)| l).collect();
            format!("({})", links.join("; "))
        };
        Some((out, 1 + close + 1))
    }

    fn rewrite_html_imgs_in_fragment(&mut self, fragment: &str) -> String {
        if !fragment.to_ascii_lowercase().contains("<img") {
            return fragment.to_string();
        }
        let mut out = String::with_capacity(fragment.len() + 32);
        let bytes = fragment.as_bytes();
        let mut idx = 0usize;
        while idx < bytes.len() {
            if fragment[idx..].starts_with("<!--")
                && let Some(end_rel) = fragment[idx + 4..].find("-->")
            {
                let end = idx + 4 + end_rel + 3;
                out.push_str(&fragment[idx..end]);
                idx = end;
                continue;
            }
            if bytes[idx] == b'<'
                && let Some(img) = parse_html_img_tag(&fragment[idx..])
            {
                let rewritten = self.handle_html_img(&img);
                if !rewritten.is_empty() {
                    out.push_str("\n\n");
                    out.push_str(&rewritten);
                    out.push_str("\n\n");
                }
                idx += img.consumed;
                continue;
            }
            let ch = fragment[idx..].chars().next().unwrap();
            out.push(ch);
            idx += ch.len_utf8();
        }
        out
    }

    fn handle_html_img(&mut self, img: &ParsedHtmlImg) -> String {
        let clean_alt: String = img
            .alt
            .chars()
            .filter(|&c| c != '\r' && c != '\n')
            .collect();
        let Some(raw_src) = img.src.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
            self.add_warning("asset_skipped");
            return fallback_image_text(&clean_alt);
        };
        let lower = raw_src.to_ascii_lowercase();
        if lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("//")
            || lower.starts_with("ftp://")
            || lower.starts_with("javascript:")
            || lower.starts_with("vbscript:")
            || raw_src.starts_with('#')
        {
            self.add_warning("asset_skipped");
            return fallback_image_text(&clean_alt);
        }
        let title_owned = img
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|t| format!("\"{}\"", t.replace('"', "\\\"").replace(['\r', '\n'], " ")));
        if lower.starts_with("data:") {
            let Ok(normalized_uri) = super::image_util::process_typst_data_uri(raw_src) else {
                self.add_warning("asset_skipped");
                return fallback_image_text(&clean_alt);
            };
            let dest_with_title = match title_owned {
                Some(ref t) => format!("{normalized_uri} {t}"),
                None => normalized_uri,
            };
            return self.handle_image(&clean_alt, &dest_with_title);
        }
        let dest_with_title = match title_owned {
            Some(ref t) => {
                if raw_src.chars().any(char::is_whitespace) {
                    format!("<{raw_src}> {t}")
                } else {
                    format!("{raw_src} {t}")
                }
            }
            None => {
                if raw_src.chars().any(char::is_whitespace) {
                    format!("<{raw_src}>")
                } else {
                    raw_src.to_string()
                }
            }
        };
        self.handle_image(&clean_alt, &dest_with_title)
    }

    fn handle_image(&mut self, alt: &str, raw_dest: &str) -> String {
        let dest_trimmed = raw_dest.trim();
        let (path_token, title_suffix) = split_image_dest_and_title(dest_trimmed);
        let lower = path_token.to_ascii_lowercase();

        if path_token.is_empty() {
            self.add_warning("asset_skipped");
            return fallback_image_text(alt);
        }

        if lower.starts_with("http://")
            || lower.starts_with("https://")
            || path_token.starts_with('#')
        {
            return match self.target {
                PreprocessTarget::Markdown
                | PreprocessTarget::MarkdownZip
                | PreprocessTarget::ObsidianMarkdown => {
                    format!("![{alt}]({dest_trimmed})")
                }
                PreprocessTarget::PandocDocx | PreprocessTarget::PandocTypst => {
                    self.add_warning("asset_skipped");
                    fallback_image_text(alt)
                }
            };
        }

        if lower.starts_with("data:") {
            return match self.target {
                PreprocessTarget::Markdown
                | PreprocessTarget::MarkdownZip
                | PreprocessTarget::ObsidianMarkdown => {
                    if lower.starts_with("data:image/svg")
                        && super::image_util::process_typst_data_uri(path_token).is_err()
                    {
                        self.add_warning("asset_skipped");
                        fallback_image_text(alt)
                    } else {
                        format!("![{alt}]({dest_trimmed})")
                    }
                }
                PreprocessTarget::PandocDocx => {
                    match super::image_util::process_typst_data_uri(path_token) {
                        Ok(rewritten_uri) => {
                            if let Some(title) = title_suffix {
                                format!("![{alt}]({rewritten_uri} {title})")
                            } else {
                                format!("![{alt}]({rewritten_uri})")
                            }
                        }
                        Err(_) => {
                            self.add_warning("asset_skipped");
                            fallback_image_text(alt)
                        }
                    }
                }
                PreprocessTarget::PandocTypst => {
                    match super::image_util::process_typst_data_uri(path_token) {
                        Ok(rewritten_uri) => {
                            if let Some(b64_svg) =
                                rewritten_uri.strip_prefix("data:image/svg+xml;base64,")
                                && let Ok(svg_bytes) = STANDARD.decode(b64_svg)
                            {
                                let next_idx = self.assets.len() + 1;
                                let rel = format!("assets/{next_idx}_inline.svg");
                                self.assets.push(CollectedAsset {
                                    original_ref: "data:image/svg+xml".to_string(),
                                    source_path: PathBuf::from(&rel),
                                    archive_rel_path: rel.clone(),
                                    transcoded_bytes: Some(svg_bytes),
                                });
                                return if let Some(title) = title_suffix {
                                    format!("![{alt}]({rel} {title})")
                                } else {
                                    format!("![{alt}]({rel})")
                                };
                            }
                            if let Some(title) = title_suffix {
                                format!("![{alt}]({rewritten_uri} {title})")
                            } else {
                                format!("![{alt}]({rewritten_uri})")
                            }
                        }
                        Err(_) => {
                            self.add_warning("asset_skipped");
                            fallback_image_text(alt)
                        }
                    }
                }
            };
        }

        let candidate_path = resolve_local_image_candidate(
            path_token,
            self.has_asset_root,
            self.allowed_asset_root.as_deref(),
        );
        let Some(src_path) = candidate_path else {
            self.add_warning("asset_skipped");
            return fallback_image_text(alt);
        };

        let Ok(canonical_src) = std::fs::canonicalize(&src_path) else {
            self.add_warning("asset_skipped");
            return fallback_image_text(alt);
        };

        if self.has_asset_root {
            let allowed = self
                .allowed_asset_root
                .as_ref()
                .is_some_and(|root| canonical_src.starts_with(root));
            if !allowed {
                self.add_warning("asset_skipped");
                return fallback_image_text(alt);
            }
        }

        if !canonical_src.is_file() {
            self.add_warning("asset_skipped");
            return fallback_image_text(alt);
        }

        let ext_hint = canonical_src
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase());
        if !matches!(
            ext_hint.as_deref(),
            Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "svg")
        ) {
            self.add_warning("asset_skipped");
            return fallback_image_text(alt);
        }

        let rel_path = if let Some(existing) = self.assets_by_canonical.get(&canonical_src) {
            existing.clone()
        } else {
            let Ok(raw_bytes) = super::image_util::read_bounded_local_image(&canonical_src) else {
                self.add_warning("asset_skipped");
                return fallback_image_text(alt);
            };
            let Ok(prepared) =
                super::image_util::prepare_typst_local_image(&raw_bytes, ext_hint.as_deref())
            else {
                self.add_warning("asset_skipped");
                return fallback_image_text(alt);
            };

            let next_idx = self.assets.len() + 1;
            let base_file_name = canonical_src
                .file_name()
                .and_then(|n| n.to_str())
                .map(sanitize_asset_filename)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("image_{next_idx}.png"));

            let (file_name, transcoded_bytes) = match self.target {
                PreprocessTarget::PandocTypst | PreprocessTarget::PandocDocx => {
                    let adjusted_name = if ext_hint.as_deref() == Some(prepared.ext) {
                        base_file_name
                    } else {
                        Path::new(&base_file_name)
                            .with_extension(prepared.ext)
                            .to_string_lossy()
                            .into_owned()
                    };
                    (adjusted_name, prepared.transcoded_png)
                }
                PreprocessTarget::Markdown
                | PreprocessTarget::MarkdownZip
                | PreprocessTarget::ObsidianMarkdown => (base_file_name, None),
            };

            let rel = format!("assets/{next_idx}_{file_name}");
            self.assets_by_canonical
                .insert(canonical_src.clone(), rel.clone());
            self.assets.push(CollectedAsset {
                original_ref: path_token.to_string(),
                source_path: canonical_src.clone(),
                archive_rel_path: rel.clone(),
                transcoded_bytes,
            });
            rel
        };

        let rewritten_dest = match self.target {
            PreprocessTarget::MarkdownZip
            | PreprocessTarget::ObsidianMarkdown
            | PreprocessTarget::PandocDocx
            | PreprocessTarget::PandocTypst => rel_path,
            PreprocessTarget::Markdown => {
                let stripped = strip_windows_verbatim_prefix(&canonical_src);
                if stripped.chars().any(char::is_whitespace) {
                    format!("<{stripped}>")
                } else {
                    stripped
                }
            }
        };

        if let Some(title) = title_suffix {
            format!("![{alt}]({rewritten_dest} {title})")
        } else {
            format!("![{alt}]({rewritten_dest})")
        }
    }
}

pub fn preprocess_knowstar_doc(
    markdown: &str,
    citations: &HashMap<String, ResolvedChunk>,
    include_citations: bool,
    out_lang: &str,
    target: PreprocessTarget,
    allowed_asset_root: Option<&Path>,
) -> PreprocessedDoc {
    preprocess_knowstar_doc_with_bib(
        markdown,
        citations,
        None,
        include_citations,
        out_lang,
        target,
        allowed_asset_root,
    )
}

pub fn preprocess_knowstar_doc_with_bib(
    markdown: &str,
    citations: &HashMap<String, ResolvedChunk>,
    academic_bib: Option<&AcademicBibliography>,
    include_citations: bool,
    out_lang: &str,
    target: PreprocessTarget,
    allowed_asset_root: Option<&Path>,
) -> PreprocessedDoc {
    let mut scanner = Scanner::new(
        citations,
        academic_bib,
        include_citations,
        out_lang,
        target,
        allowed_asset_root,
    );
    let rendered = scanner.process(markdown);
    PreprocessedDoc {
        markdown: rendered,
        missing_citations: scanner.missing_citations,
        warnings: scanner.warnings.into_iter().collect(),
        assets: scanner.assets,
        used_academic_citekeys: scanner.used_academic_order,
    }
}

pub(crate) fn preprocess_anki_card_pair(
    front_raw: &str,
    back_raw: &str,
    citations: &HashMap<String, ResolvedChunk>,
    out_lang: &str,
) -> (String, String, String) {
    let mut scanner = Scanner::new(
        citations,
        None,
        true,
        out_lang,
        PreprocessTarget::Markdown,
        None,
    );
    let front_lines = scanner.process_body_lines(front_raw);
    let back_lines = scanner.process_body_lines(back_raw);
    let ref_lines = scanner.render_study_references_lines();
    (
        front_lines.join("\n"),
        back_lines.join("\n"),
        ref_lines.join("\n"),
    )
}

pub(crate) fn materialize_data_uri_images_for_pandoc(
    markdown: &str,
    start_asset_idx: usize,
) -> (String, Vec<CollectedAsset>, bool) {
    if !markdown.to_ascii_lowercase().contains("data:") {
        return (markdown.to_string(), Vec::new(), false);
    }
    let lines: Vec<&str> = markdown.split('\n').collect();
    let mut out_lines = Vec::with_capacity(lines.len());
    let mut extra_assets = Vec::new();
    let mut next_idx = start_asset_idx;
    let mut any_skipped = false;
    let mut i = 0usize;
    let mut prev_blank = true;

    while i < lines.len() {
        let line = lines[i];
        let trimmed_start = line.trim_start();
        if let Some((fence_ch, fence_len, _)) = parse_fence_open(trimmed_start) {
            out_lines.push(line.to_string());
            i += 1;
            while i < lines.len() {
                out_lines.push(lines[i].to_string());
                if is_fence_close(lines[i].trim_start(), fence_ch, fence_len) {
                    i += 1;
                    break;
                }
                i += 1;
            }
            prev_blank = false;
            continue;
        }
        if prev_blank && (line.starts_with("    ") || line.starts_with('\t')) {
            out_lines.push(line.to_string());
            i += 1;
            while i < lines.len()
                && (lines[i].trim().is_empty()
                    || lines[i].starts_with("    ")
                    || lines[i].starts_with('\t'))
            {
                out_lines.push(lines[i].to_string());
                i += 1;
            }
            prev_blank = false;
            continue;
        }

        let bytes = line.as_bytes();
        let mut idx = 0usize;
        let mut out = String::with_capacity(line.len());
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
            if bytes[idx] == b'$' {
                let dlen = count_repeating(bytes, idx, b'$');
                if dlen <= 2
                    && let Some(close_pos) = find_closing_math(line, idx + dlen, dlen)
                {
                    out.push_str(&line[idx..close_pos + dlen]);
                    idx = close_pos + dlen;
                    continue;
                }
                out.push_str(&line[idx..idx + dlen]);
                idx += dlen;
                continue;
            }
            if line[idx..].starts_with("![")
                && let Some((alt, raw_dest, consumed)) = parse_md_image(&line[idx..])
            {
                let (path_token, title_suffix) = split_image_dest_and_title(raw_dest.trim());
                if path_token
                    .get(..5)
                    .is_some_and(|p| p.eq_ignore_ascii_case("data:"))
                {
                    if let Ok(normalized_uri) = super::image_util::process_typst_data_uri(path_token)
                        && let Some((mime, b64)) = normalized_uri
                            .strip_prefix("data:")
                            .and_then(|s| s.split_once(";base64,"))
                        && let Ok(decoded) = STANDARD.decode(b64)
                    {
                        let ext = match mime {
                            "image/png" => "png",
                            "image/jpeg" | "image/jpg" => "jpg",
                            "image/gif" => "gif",
                            "image/webp" => "webp",
                            "image/svg+xml" => "svg",
                            _ => "png",
                        };
                        next_idx += 1;
                        let rel = format!("assets/{next_idx}_inline.{ext}");
                        extra_assets.push(CollectedAsset {
                            original_ref: "data:image".to_string(),
                            source_path: PathBuf::from(&rel),
                            archive_rel_path: rel.clone(),
                            transcoded_bytes: Some(decoded),
                        });
                        if let Some(t) = title_suffix {
                            out.push_str(&format!("![{alt}]({rel} {t})"));
                        } else {
                            out.push_str(&format!("![{alt}]({rel})"));
                        }
                    } else {
                        any_skipped = true;
                        out.push_str(&fallback_image_text(&alt));
                    }
                    idx += consumed;
                    continue;
                }
            }
            let ch = line[idx..].chars().next().unwrap();
            out.push(ch);
            idx += ch.len_utf8();
        }
        out_lines.push(out);
        prev_blank = line.trim().is_empty();
        i += 1;
    }

    (out_lines.join("\n"), extra_assets, any_skipped)
}

pub(crate) fn strip_knowstar_cite_tokens_plain(input: &str) -> String {
    let rescued = rescue_standalone_math_citations(input);
    if !rescued.contains("[[cite:") {
        return rescued;
    }
    let mut out = String::with_capacity(rescued.len());
    let bytes = rescued.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx] == b'`' {
            let ticks = count_repeating(bytes, idx, b'`');
            if let Some(close_pos) = find_closing_ticks(bytes, idx + ticks, ticks) {
                out.push_str(&rescued[idx..close_pos + ticks]);
                idx = close_pos + ticks;
                continue;
            }
            out.push_str(&rescued[idx..idx + ticks]);
            idx += ticks;
            continue;
        }
        if rescued[idx..].starts_with("[[cite:")
            && let Some(rel_end) = rescued[idx + 7..].find("]]")
            && !rescued[idx + 7..idx + 7 + rel_end].contains('\n')
        {
            let after = &rescued[idx + 7 + rel_end + 2..];
            if out.ends_with(' ')
                && after
                    .chars()
                    .next()
                    .is_none_or(|c| c == ' ' || c == '\n' || c == '\r' || is_closing_or_punct(c))
            {
                out.pop();
            }
            idx = idx + 7 + rel_end + 2;
            continue;
        }
        let ch = rescued[idx..].chars().next().unwrap();
        out.push(ch);
        idx += ch.len_utf8();
    }
    out
}

fn select_academic_bib_entries<'a>(
    bib: &'a AcademicBibliography,
    used_order: &[String],
) -> Vec<&'a crate::research::bibtex::BibEntryRecord> {
    if used_order.is_empty() {
        return bib.entries.iter().collect();
    }
    let mut out = Vec::with_capacity(used_order.len());
    for key in used_order {
        if let Some(entry) = bib.entries.iter().find(|e| &e.citekey == key) {
            out.push(entry);
        }
    }
    if out.is_empty() {
        bib.entries.iter().collect()
    } else {
        out
    }
}

fn extract_simple_bib_field(bibtex_entry: &str, field_name: &str) -> Option<String> {
    for line in bibtex_entry.lines() {
        let trimmed = line.trim();
        let Some((lhs, rhs)) = trimmed.split_once('=') else {
            continue;
        };
        if !lhs.trim().eq_ignore_ascii_case(field_name) {
            continue;
        }
        let mut val = rhs.trim().trim_end_matches(',').trim();
        while (val.starts_with('{') && val.ends_with('}'))
            || (val.starts_with('"') && val.ends_with('"'))
        {
            if val.len() < 2 {
                break;
            }
            val = &val[1..val.len() - 1];
        }
        let cleaned = val
            .replace("\\textbackslash{}", "\\")
            .replace("\\{", "{")
            .replace("\\}", "}")
            .replace("\\%", "%")
            .replace("\\&", "&")
            .replace("\\#", "#")
            .replace("\\_", "_");
        let compact = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
        if !compact.is_empty() {
            return Some(compact);
        }
    }
    None
}

fn format_academic_bib_markdown_item(entry: &crate::research::bibtex::BibEntryRecord) -> String {
    let title = extract_simple_bib_field(&entry.bibtex_entry, "title")
        .unwrap_or_else(|| entry.citekey.clone());
    let authors = extract_simple_bib_field(&entry.bibtex_entry, "author")
        .map(|a| a.replace(" and ", ", "));
    let year = extract_simple_bib_field(&entry.bibtex_entry, "year")
        .unwrap_or_else(|| "n.d.".to_string());
    let venue = extract_simple_bib_field(&entry.bibtex_entry, "booktitle")
        .or_else(|| extract_simple_bib_field(&entry.bibtex_entry, "journal"))
        .or_else(|| extract_simple_bib_field(&entry.bibtex_entry, "howpublished"));
    let doi = extract_simple_bib_field(&entry.bibtex_entry, "doi");
    let url = extract_simple_bib_field(&entry.bibtex_entry, "url");

    let mut line = format!("- **[{}]** ", entry.citekey);
    if let Some(a) = authors {
        line.push_str(&format!("{a} ({year}). "));
    } else {
        line.push_str(&format!("({year}). "));
    }
    let clean_title = title.trim_end_matches('.');
    line.push_str(&format!("*{clean_title}*."));
    if let Some(v) = venue {
        line.push_str(&format!(" {}.", v.trim_end_matches('.')));
    }
    if let Some(d) = doi {
        let d_clean = d
            .trim_start_matches("https://doi.org/")
            .trim_start_matches("http://doi.org/");
        line.push_str(&format!(" https://doi.org/{d_clean}"));
    } else if let Some(u) = url {
        let lower = u.to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            line.push_str(&format!(" {u}"));
        }
    }
    line
}

pub(crate) struct ParsedHtmlImg {
    pub src: Option<String>,
    pub alt: String,
    pub title: Option<String>,
    pub consumed: usize,
}

fn unescape_html_attr_entities(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'&'
            && let Some(semi_rel) = raw[i + 1..].find(';')
            && semi_rel <= 32
        {
            let entity = &raw[i + 1..i + 1 + semi_rel];
            let decoded = match entity {
                "amp" | "AMP" => Some('&'),
                "lt" | "LT" => Some('<'),
                "gt" | "GT" => Some('>'),
                "quot" | "QUOT" => Some('"'),
                "apos" | "APOS" => Some('\''),
                "nbsp" | "NBSP" => Some(' '),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    let hex = entity[2..].trim_start_matches('0');
                    let hex = if hex.is_empty() { "0" } else { hex };
                    u32::from_str_radix(hex, 16)
                        .ok()
                        .filter(|&cp| cp != 0)
                        .and_then(char::from_u32)
                }
                _ if entity.starts_with('#') => {
                    let dec = entity[1..].trim_start_matches('0');
                    let dec = if dec.is_empty() { "0" } else { dec };
                    dec.parse::<u32>()
                        .ok()
                        .filter(|&cp| cp != 0)
                        .and_then(char::from_u32)
                }
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                i += 1 + semi_rel + 1;
                continue;
            }
        }
        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub(crate) fn has_unclosed_html_img(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx] == b'`' {
            let ticks = count_repeating(bytes, idx, b'`');
            if let Some(close_pos) = find_closing_ticks(bytes, idx + ticks, ticks) {
                idx = close_pos + ticks;
                continue;
            }
            idx += ticks;
            continue;
        }
        if bytes[idx] == b'<'
            && s.get(idx + 1..idx + 4)
                .is_some_and(|tag| tag.eq_ignore_ascii_case("img"))
            && s[idx + 4..]
                .chars()
                .next()
                .is_none_or(|c| c.is_ascii_whitespace() || c == '/')
        {
            if let Some(img) = parse_html_img_tag(&s[idx..]) {
                idx += img.consumed;
                continue;
            }
            return true;
        }
        idx += s[idx..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

pub(crate) fn parse_html_img_tag(slice: &str) -> Option<ParsedHtmlImg> {
    if slice.len() < 5 || slice.as_bytes()[0] != b'<' {
        return None;
    }
    if !slice.get(1..4)?.eq_ignore_ascii_case("img") {
        return None;
    }
    let next_ch = slice[4..].chars().next()?;
    if !(next_ch.is_ascii_whitespace() || next_ch == '/' || next_ch == '>') {
        return None;
    }

    let bytes = slice.as_bytes();
    let mut k = 4usize;
    let mut quote: Option<u8> = None;
    let mut close_gt: Option<usize> = None;
    while k < bytes.len() {
        let b = bytes[k];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            close_gt = Some(k);
            break;
        }
        k += slice[k..].chars().next().map_or(1, char::len_utf8);
    }
    let gt = close_gt?;
    let attr_str = &slice[4..gt];
    let attr_bytes = attr_str.as_bytes();
    let mut p = 0usize;
    let mut src: Option<String> = None;
    let mut alt: Option<String> = None;
    let mut title: Option<String> = None;

    while p < attr_bytes.len() {
        while p < attr_bytes.len() && (attr_bytes[p].is_ascii_whitespace() || attr_bytes[p] == b'/')
        {
            p += 1;
        }
        if p >= attr_bytes.len() {
            break;
        }
        let name_start = p;
        while p < attr_bytes.len()
            && !attr_bytes[p].is_ascii_whitespace()
            && !matches!(attr_bytes[p], b'=' | b'/' | b'"' | b'\'')
        {
            p += attr_str[p..].chars().next().map_or(1, char::len_utf8);
        }
        if p == name_start {
            p += attr_str[p..].chars().next().map_or(1, char::len_utf8);
            continue;
        }
        let name = &attr_str[name_start..p];
        while p < attr_bytes.len() && attr_bytes[p].is_ascii_whitespace() {
            p += 1;
        }
        let val = if p < attr_bytes.len() && attr_bytes[p] == b'=' {
            p += 1;
            while p < attr_bytes.len() && attr_bytes[p].is_ascii_whitespace() {
                p += 1;
            }
            if p < attr_bytes.len() && (attr_bytes[p] == b'"' || attr_bytes[p] == b'\'') {
                let q = attr_bytes[p];
                p += 1;
                let v_start = p;
                while p < attr_bytes.len() && attr_bytes[p] != q {
                    p += attr_str[p..].chars().next().map_or(1, char::len_utf8);
                }
                let raw_v = &attr_str[v_start..p];
                if p < attr_bytes.len() {
                    p += 1;
                }
                unescape_html_attr_entities(raw_v)
            } else {
                let v_start = p;
                while p < attr_bytes.len() && !attr_bytes[p].is_ascii_whitespace() {
                    p += attr_str[p..].chars().next().map_or(1, char::len_utf8);
                }
                let mut raw_v = &attr_str[v_start..p];
                if p == attr_bytes.len() && raw_v.ends_with('/') {
                    raw_v = &raw_v[..raw_v.len() - 1];
                }
                unescape_html_attr_entities(raw_v)
            }
        } else {
            String::new()
        };

        if name.eq_ignore_ascii_case("src") && src.is_none() {
            src = Some(val);
        } else if name.eq_ignore_ascii_case("alt") && alt.is_none() {
            alt = Some(val);
        } else if name.eq_ignore_ascii_case("title") && title.is_none() {
            title = Some(val);
        }
    }

    Some(ParsedHtmlImg {
        src,
        alt: alt.unwrap_or_default(),
        title,
        consumed: gt + 1,
    })
}

fn scan_pandoc_citekey(rest: &str) -> Option<usize> {
    let mut chars = rest.char_indices();
    let (_, first) = chars.next()?;
    if !first.is_ascii_alphanumeric() && first != '_' {
        return None;
    }
    let mut end = first.len_utf8();
    for (idx, ch) in chars {
        if ch.is_ascii_alphanumeric()
            || matches!(
                ch,
                '_' | ':' | '#' | '$' | '%' | '&' | '-' | '+' | '?' | '<' | '>' | '~' | '/' | '.'
            )
        {
            end = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    let mut trimmed = &rest[..end];
    while let Some(last) = trimmed.chars().last() {
        if matches!(last, '.' | ',' | ';' | ':' | '?' | '!' | '-' | '+') {
            trimmed = &trimmed[..trimmed.len() - last.len_utf8()];
        } else {
            break;
        }
    }
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.len())
    }
}

fn sanitize_pandoc_locator(raw: &str) -> String {
    raw.chars()
        .filter(|c| !matches!(c, '[' | ']' | ';' | '\r' | '\n'))
        .collect::<String>()
        .trim()
        .to_string()
}

fn parse_fence_open(trimmed_start: &str) -> Option<(char, usize, &str)> {
    let first = trimmed_start.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let len = trimmed_start.bytes().take_while(|&b| b == first as u8).count();
    if len < 3 {
        return None;
    }
    let info = trimmed_start[len..].trim();
    if first == '`' && info.contains('`') {
        return None;
    }
    Some((first, len, info))
}

fn is_fence_close(trimmed_start: &str, fence_ch: char, open_len: usize) -> bool {
    let len = trimmed_start
        .bytes()
        .take_while(|&b| b == fence_ch as u8)
        .count();
    len >= open_len && trimmed_start[len..].trim().is_empty()
}

fn is_question_open(trimmed: &str) -> bool {
    if !trimmed.to_ascii_lowercase().starts_with(":::question") {
        return false;
    }
    let rest = &trimmed[":::question".len()..];
    rest.is_empty() || rest.starts_with(char::is_whitespace)
}

fn is_directive_close(trimmed: &str) -> bool {
    trimmed == ":::"
}

fn is_html_block_start(trimmed_start: &str) -> bool {
    if trimmed_start.starts_with("<!--") {
        return true;
    }
    let lower = trimmed_start.to_ascii_lowercase();
    for tag in [
        "<div", "<table", "<pre", "<script", "<style", "<details", "<section", "<article",
        "<figure",
    ] {
        if lower.starts_with(tag)
            && lower[tag.len()..]
                .chars()
                .next()
                .is_none_or(|c| c == '>' || c.is_whitespace())
        {
            return true;
        }
    }
    false
}

fn strip_blockquote_prefix(trimmed_start: &str) -> Option<&str> {
    if let Some(rest) = trimmed_start.strip_prefix("> ") {
        Some(rest)
    } else if let Some(rest) = trimmed_start.strip_prefix('>') {
        Some(rest)
    } else {
        None
    }
}

struct ParsedCalloutHeader<'a> {
    kind: CalloutKind,
    raw_tag: &'a str,
    is_gfm: bool,
    fold_marker: Option<char>,
    custom_title: Option<&'a str>,
}

fn parse_callout_header(trimmed_start: &str) -> Option<ParsedCalloutHeader<'_>> {
    let after_gt = strip_blockquote_prefix(trimmed_start)?.trim_start();
    if !after_gt.starts_with("[!") {
        return None;
    }
    let close_bracket = after_gt.find(']')?;
    let marker = &after_gt[2..close_bracket];
    let (kind, is_gfm) = CalloutKind::from_marker_ext(marker)?;
    let mut rest = &after_gt[close_bracket + 1..];
    let fold_marker = if let Some(after_fold) = rest.strip_prefix('+') {
        rest = after_fold;
        Some('+')
    } else if let Some(after_fold) = rest.strip_prefix('-') {
        rest = after_fold;
        Some('-')
    } else {
        None
    };
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let title = rest.trim();
    Some(ParsedCalloutHeader {
        kind,
        raw_tag: marker,
        is_gfm,
        fold_marker,
        custom_title: if title.is_empty() { None } else { Some(title) },
    })
}

fn count_repeating(bytes: &[u8], start: usize, target: u8) -> usize {
    let mut n = 0;
    while start + n < bytes.len() && bytes[start + n] == target {
        n += 1;
    }
    n
}

fn find_closing_ticks(bytes: &[u8], mut pos: usize, tick_len: usize) -> Option<usize> {
    while pos < bytes.len() {
        if bytes[pos] == b'`' {
            let run = count_repeating(bytes, pos, b'`');
            if run == tick_len {
                return Some(pos);
            }
            pos += run;
        } else {
            pos += 1;
        }
    }
    None
}

fn next_escaped_advance(s: &str, backslash_pos: usize) -> usize {
    1 + s[backslash_pos + 1..]
        .chars()
        .next()
        .map(char::len_utf8)
        .unwrap_or(0)
}

fn find_closing_math(line: &str, mut pos: usize, dollar_len: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    while pos < bytes.len() {
        if bytes[pos] == b'\\' {
            pos += next_escaped_advance(line, pos);
            continue;
        }
        if bytes[pos] == b'$' {
            let run = count_repeating(bytes, pos, b'$');
            if run == dollar_len {
                return Some(pos);
            }
            pos += run;
        } else {
            pos += line[pos..].chars().next().map(char::len_utf8).unwrap_or(1);
        }
    }
    None
}

fn is_closing_or_punct(c: char) -> bool {
    matches!(
        c,
        '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '。' | '，' | '；' | '：' | '！' | '？' | '）' | '、'
    )
}

fn parse_md_image(slice: &str) -> Option<(String, String, usize)> {
    let bytes = slice.as_bytes();
    if bytes.len() < 5 || !slice.starts_with("![") {
        return None;
    }
    let mut i = 2;
    let mut depth = 1usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += next_escaped_advance(slice, i);
            continue;
        }
        if bytes[i] == b'[' {
            depth += 1;
        } else if bytes[i] == b']' {
            depth -= 1;
            if depth == 0 {
                break;
            }
        }
        i += slice[i..].chars().next().map(char::len_utf8).unwrap_or(1);
    }
    if depth != 0 || i + 1 >= bytes.len() || bytes[i + 1] != b'(' {
        return None;
    }
    let alt = slice[2..i].to_string();
    let mut j = i + 2;
    let mut paren_depth = 1usize;
    while j < bytes.len() {
        if bytes[j] == b'\\' && j + 1 < bytes.len() {
            j += next_escaped_advance(slice, j);
            continue;
        }
        if bytes[j] == b'(' {
            paren_depth += 1;
        } else if bytes[j] == b')' {
            paren_depth -= 1;
            if paren_depth == 0 {
                let dest = slice[i + 2..j].to_string();
                return Some((alt, dest, j + 1));
            }
        }
        j += slice[j..].chars().next().map(char::len_utf8).unwrap_or(1);
    }
    None
}

fn normalize_ref_label(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn parse_ref_def_line(line: &str) -> Option<(String, String)> {
    let mut trimmed = line;
    let leading_spaces = trimmed.bytes().take_while(|&b| b == b' ').count();
    if leading_spaces > 3 {
        return None;
    }
    trimmed = &trimmed[leading_spaces..];
    while let Some(rest) = strip_blockquote_prefix(trimmed) {
        trimmed = rest.trim_start();
    }
    if !trimmed.starts_with('[') {
        return None;
    }
    let bytes = trimmed.as_bytes();
    let mut i = 1usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += next_escaped_advance(trimmed, i);
            continue;
        }
        if bytes[i] == b'[' {
            return None;
        }
        if bytes[i] == b']' {
            break;
        }
        i += trimmed[i..].chars().next().map(char::len_utf8).unwrap_or(1);
    }
    if i >= bytes.len() || bytes[i] != b']' || bytes.get(i + 1) != Some(&b':') {
        return None;
    }
    let label = normalize_ref_label(&trimmed[1..i]);
    if label.is_empty() {
        return None;
    }
    let dest_part = trimmed[i + 2..].trim();
    Some((label, dest_part.to_string()))
}

fn collect_markdown_ref_defs(lines: &[&str]) -> HashMap<String, String> {
    let mut defs = HashMap::new();
    let mut i = 0usize;
    let mut prev_blank = true;
    while i < lines.len() {
        let line = lines[i];
        let trimmed_start = line.trim_start();
        if let Some((fence_ch, fence_len, _)) = parse_fence_open(trimmed_start) {
            i += 1;
            while i < lines.len() {
                if is_fence_close(lines[i].trim_start(), fence_ch, fence_len) {
                    i += 1;
                    break;
                }
                i += 1;
            }
            prev_blank = false;
            continue;
        }
        if let Some(after_open) = trimmed_start.strip_prefix("$$") {
            let open_end = line.len() - after_open.len();
            if find_closing_math(line, open_end, 2).is_none() {
                i += 1;
                while i < lines.len() {
                    if find_closing_math(lines[i], 0, 2).is_some() {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                prev_blank = false;
                continue;
            }
        }
        if prev_blank && (line.starts_with("    ") || line.starts_with('\t')) {
            i += 1;
            while i < lines.len()
                && (lines[i].trim().is_empty()
                    || lines[i].starts_with("    ")
                    || lines[i].starts_with('\t'))
            {
                i += 1;
            }
            prev_blank = false;
            continue;
        }

        if let Some((label, mut dest)) = parse_ref_def_line(line) {
            if dest.is_empty()
                && i + 1 < lines.len()
                && !lines[i + 1].trim().is_empty()
            {
                dest = lines[i + 1].trim().to_string();
            }
            if !dest.is_empty() {
                defs.entry(label).or_insert(dest);
            }
        }

        prev_blank = line.trim().is_empty();
        i += 1;
    }
    defs
}

fn parse_md_ref_image(
    slice: &str,
    ref_defs: &HashMap<String, String>,
) -> Option<(String, String, usize)> {
    let bytes = slice.as_bytes();
    if bytes.len() < 3 || !slice.starts_with("![") {
        return None;
    }
    let mut i = 2usize;
    let mut depth = 1usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += next_escaped_advance(slice, i);
            continue;
        }
        if bytes[i] == b'[' {
            depth += 1;
        } else if bytes[i] == b']' {
            depth -= 1;
            if depth == 0 {
                break;
            }
        }
        i += slice[i..].chars().next().map(char::len_utf8).unwrap_or(1);
    }
    if depth != 0 || i >= bytes.len() {
        return None;
    }
    let alt = &slice[2..i];
    match bytes.get(i + 1) {
        Some(b'(') => None,
        Some(b'[') => {
            let mut k = i + 2;
            while k < bytes.len() {
                if bytes[k] == b'\\' && k + 1 < bytes.len() {
                    k += next_escaped_advance(slice, k);
                    continue;
                }
                if bytes[k] == b'[' {
                    return None;
                }
                if bytes[k] == b']' {
                    break;
                }
                k += slice[k..].chars().next().map(char::len_utf8).unwrap_or(1);
            }
            if k >= bytes.len() || bytes[k] != b']' {
                return None;
            }
            let raw_label = &slice[i + 2..k];
            let effective = if raw_label.trim().is_empty() {
                alt
            } else {
                raw_label
            };
            let key = normalize_ref_label(effective);
            let dest = ref_defs.get(&key)?.clone();
            Some((alt.to_string(), dest, k + 1))
        }
        _ => {
            let key = normalize_ref_label(alt);
            let dest = ref_defs.get(&key)?.clone();
            Some((alt.to_string(), dest, i + 1))
        }
    }
}

fn split_image_dest_and_title(dest: &str) -> (&str, Option<&str>) {
    let trimmed = dest.trim();
    if let Some(after_lt) = trimmed.strip_prefix('<')
        && let Some(end_gt) = after_lt.find('>')
    {
        let path = &after_lt[..end_gt];
        let rest = after_lt[end_gt + 1..].trim();
        return (path, if rest.is_empty() { None } else { Some(rest) });
    }
    for (idx, ch) in trimmed.char_indices() {
        if ch.is_whitespace() {
            let path = &trimmed[..idx];
            let rest = trimmed[idx..].trim();
            return (path, if rest.is_empty() { None } else { Some(rest) });
        }
    }
    (trimmed, None)
}

fn fallback_image_text(alt: &str) -> String {
    if alt.is_empty() {
        String::new()
    } else {
        format!("[{alt}]")
    }
}

fn is_strictly_relative_path(path: &Path) -> bool {
    if path.is_absolute() || path.has_root() {
        return false;
    }
    matches!(
        path.components().next(),
        Some(
            std::path::Component::Normal(_)
                | std::path::Component::CurDir
                | std::path::Component::ParentDir
        )
    )
}

pub(crate) fn resolve_local_image_candidate(
    token: &str,
    has_asset_root: bool,
    allowed_asset_root: Option<&Path>,
) -> Option<PathBuf> {
    let trimmed = token.trim().trim_matches(|c| c == '<' || c == '>');
    if trimmed.is_empty() {
        return None;
    }
    if trimmed
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("file://"))
    {
        let rest = &trimmed[7..];
        let cleaned = if let Some(win) = rest.strip_prefix('/')
            && win.as_bytes().get(1) == Some(&b':')
        {
            win
        } else {
            rest
        };
        let p = PathBuf::from(cleaned);
        if p.is_absolute() {
            return Some(p);
        }
        if has_asset_root {
            if !is_strictly_relative_path(&p) {
                return None;
            }
            return allowed_asset_root.map(|root| root.join(&p));
        }
        return Some(p);
    }
    if trimmed.contains("://") {
        return None;
    }
    let p = PathBuf::from(trimmed);
    if p.is_absolute() {
        return Some(p);
    }
    if has_asset_root {
        if !is_strictly_relative_path(&p) {
            return None;
        }
        let root = allowed_asset_root?;
        let joined = root.join(&p);
        if joined.exists() {
            return Some(joined);
        }
        return None;
    }
    if p.exists() {
        Some(p)
    } else {
        None
    }
}

fn sanitize_asset_filename(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

pub(crate) fn strip_windows_verbatim_prefix(path: &Path) -> String {
    let s = path.to_string_lossy();
    #[cfg(windows)]
    {
        if let Some(unc_rest) = s.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{unc_rest}");
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return rest.to_string();
        }
    }
    s.into_owned()
}

fn escape_md_cell(text: &str) -> String {
    text.replace('\r', "")
        .replace('\n', " ")
        .replace('|', "\\|")
        .trim()
        .to_string()
}

struct ParsedQuestion {
    stem: String,
    options: Vec<String>,
    answer: Option<String>,
    explanation: Option<String>,
    q_type: Option<String>,
    difficulty: Option<String>,
}

fn value_to_string(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::String(s) => {
            let t = s.trim();
            if t.is_empty() { None } else { Some(t.to_string()) }
        }
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn normalize_question_map(map: &serde_json::Map<String, serde_json::Value>) -> Option<ParsedQuestion> {
    let stem = map
        .get("stem")
        .or_else(|| map.get("question"))
        .or_else(|| map.get("prompt"))
        .and_then(value_to_string)?;

    let options = map
        .get("options")
        .or_else(|| map.get("choices"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    if let Some(s) = value_to_string(item) {
                        return Some(s);
                    }
                    if let Some(obj) = item.as_object() {
                        let label = obj.get("label").and_then(value_to_string).unwrap_or_default();
                        let text = obj.get("text").and_then(value_to_string).unwrap_or_default();
                        if !label.is_empty() && !text.is_empty() {
                            return Some(format!("{label}. {text}"));
                        }
                        if !text.is_empty() {
                            return Some(text);
                        }
                        if !label.is_empty() {
                            return Some(label);
                        }
                    }
                    None
                })
                .collect()
        })
        .unwrap_or_default();

    Some(ParsedQuestion {
        stem,
        options,
        answer: map.get("answer").and_then(value_to_string),
        explanation: map.get("explanation").and_then(value_to_string),
        q_type: map.get("type").and_then(value_to_string),
        difficulty: map.get("difficulty").and_then(value_to_string),
    })
}

fn parse_question_block(raw: &str) -> Option<ParsedQuestion> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(trimmed)
        && let Some(q) = normalize_question_map(&map)
    {
        return Some(q);
    }

    if let Ok(serde_json::Value::Object(map)) =
        serde_yaml_ng::from_str::<serde_json::Value>(trimmed)
        && let Some(q) = normalize_question_map(&map)
    {
        return Some(q);
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn sample_citations() -> HashMap<String, ResolvedChunk> {
        let mut map = HashMap::new();
        map.insert(
            "ck_11111111-2222-3333-4444-555555555555".to_string(),
            ResolvedChunk {
                chunk_id: "ck_11111111-2222-3333-4444-555555555555".to_string(),
                material_id: "mat_99999999-8888-7777-6666-555555555555".to_string(),
                material_title: "Linear Algebra".to_string(),
                section_id: "sec_1".to_string(),
                section_title: "Chapter 1 | Vectors".to_string(),
                page_start: 4,
                page_end: 5,
                bbox_json: None,
                snippet: "A vector space is closed\nunder addition.".to_string(),
            },
        );
        map
    }

    #[test]
    fn preprocess_citations_with_and_without_flag() {
        let cites = sample_citations();
        let md = concat!(
            "# Vectors\n\n",
            "Key definition [[cite:ck_11111111-2222-3333-4444-555555555555|p.4]] and missing [[cite:ck_missing|p.9]].\n\n",
            "Inline `[[cite:ck_11111111-2222-3333-4444-555555555555|code]]` and math $x + [[cite:ck_11111111-2222-3333-4444-555555555555|m]]$ untouched.\n\n",
            "```rust\nlet x = \"[[cite:ck_11111111-2222-3333-4444-555555555555|fenced]]\";\n```\n",
        );

        let with_cites = preprocess_knowstar_doc(
            md,
            &cites,
            true,
            "en-US",
            PreprocessTarget::Markdown,
            None,
        );
        assert_eq!(with_cites.missing_citations, 1);
        assert!(with_cites.warnings.contains(&"missing_citations_omitted".to_string()));
        assert!(with_cites.markdown.contains("Key definition [p.4][1] and missing [p.9]."));
        assert!(with_cites.markdown.contains("## References"));
        assert!(with_cites.markdown.contains("Chapter 1 \\| Vectors"));
        // Protected spans remain untouched
        assert!(with_cites.markdown.contains("Inline `[[cite:ck_11111111-2222-3333-4444-555555555555|code]]`"));
        assert!(with_cites.markdown.contains("$x + [[cite:ck_11111111-2222-3333-4444-555555555555|m]]$"));

        // Without protected spans, zero UUID leakage when citations included or stripped
        let clean_md = "Prose [[cite:ck_11111111-2222-3333-4444-555555555555|p.4]]. Next [[cite:ck_11111111-2222-3333-4444-555555555555|p.5]] word.";
        let out_incl = preprocess_knowstar_doc(
            clean_md,
            &cites,
            true,
            "zh-CN",
            PreprocessTarget::Markdown,
            None,
        );
        assert!(!out_incl.markdown.contains("ck_11111111"));
        assert!(!out_incl.markdown.contains("mat_99999999"));
        assert!(out_incl.markdown.contains("## 参考来源"));

        let out_stripped = preprocess_knowstar_doc(
            clean_md,
            &cites,
            false,
            "en-US",
            PreprocessTarget::Markdown,
            None,
        );
        assert!(!out_stripped.markdown.contains("ck_11111111"));
        assert!(!out_stripped.markdown.contains("## References"));
        assert_eq!(out_stripped.markdown.trim(), "Prose. Next word.");
    }

    #[test]
    fn preprocess_callouts_all_five_kinds_and_custom_title() {
        let md = concat!(
            "> [!NOTE] Custom Note Title\n> Body one\n\n",
            "> [!TIP]\n> Body tip\n\n",
            "> [!IMPORTANT] Key Point\n> Body imp\n\n",
            "> [!WARNING]\n> Body warn\n\n",
            "> [!CAUTION] Danger\n> Body caut\n",
        );

        let pandoc_out = preprocess_knowstar_doc(
            md,
            &HashMap::new(),
            true,
            "en-US",
            PreprocessTarget::PandocDocx,
            None,
        );
        assert!(pandoc_out.markdown.contains("::: {custom-style=\"CalloutNote\"}\n**Note — Custom Note Title**\n\nBody one\n:::"));
        assert!(pandoc_out.markdown.contains("::: {custom-style=\"CalloutTip\"}\n**Tip**\n\nBody tip\n:::"));
        assert!(pandoc_out.markdown.contains("::: {custom-style=\"CalloutImportant\"}\n**Important — Key Point**"));
        assert!(pandoc_out.markdown.contains("::: {custom-style=\"CalloutWarning\"}\n**Warning**"));
        assert!(pandoc_out.markdown.contains("::: {custom-style=\"CalloutCaution\"}\n**Caution — Danger**"));

        let md_out = preprocess_knowstar_doc(
            md,
            &HashMap::new(),
            true,
            "en-US",
            PreprocessTarget::Markdown,
            None,
        );
        assert!(md_out.markdown.contains("> [!NOTE]\n> **Custom Note Title**\n>\n> Body one"));

        let obs_md = concat!(
            "> [!abstract]- Executive Summary\n> Folded body\n\n",
            "> [!question]+ Open Problem\n> Expanded body\n\n",
            "> [!NOTE] Custom Note Title\n> Body one\n",
        );
        let obs_out = preprocess_knowstar_doc(
            obs_md,
            &HashMap::new(),
            true,
            "en-US",
            PreprocessTarget::ObsidianMarkdown,
            None,
        );
        assert!(obs_out.markdown.contains("> [!abstract]- Executive Summary\n> Folded body"));
        assert!(obs_out.markdown.contains("> [!question]+ Open Problem\n> Expanded body"));
        assert!(obs_out.markdown.contains("> [!note] Custom Note Title\n> Body one"));
    }

    #[test]
    fn preprocess_questions_json_and_yaml_and_mermaid() {
        let md = concat!(
            "```ks-question\n{\"stem\":\"What is 1+1?\",\"options\":[\"1\",\"2\"],\"answer\":\"2\",\"explanation\":\"Basic math\"}\n```\n\n",
            ":::question\nstem: Define rank\noptions:\n  - A. Row space dim\n  - B. Zero\nanswer: A\n:::\n\n",
            "```mermaid\ngraph TD;\nA-->B;\n```\n",
        );

        let out = preprocess_knowstar_doc(
            md,
            &HashMap::new(),
            true,
            "en-US",
            PreprocessTarget::PandocTypst,
            None,
        );
        assert!(out.markdown.contains("What is 1+1?"));
        assert!(out.markdown.contains("Define rank"));
        assert!(out.markdown.contains("Mermaid Diagram (Source)"));
        assert!(out.warnings.contains(&"question_rendered_as_card".to_string()));
        assert!(out.warnings.contains(&"mermaid_kept_as_source".to_string()));
    }

    #[test]
    fn preprocess_collects_bounded_assets_and_blocks_traversal() {
        const VALID_1X1_PNG: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92,
            0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];
        let root = tempdir().unwrap();
        let outside = tempdir().unwrap();
        let inside_img = root.path().join("slide_1.png");
        let outside_img = outside.path().join("secret.png");
        std::fs::write(&inside_img, VALID_1X1_PNG).unwrap();
        std::fs::write(&outside_img, VALID_1X1_PNG).unwrap();

        let md = format!(
            "![Inside]({})\n![Outside]({})\n",
            inside_img.display(),
            outside_img.display()
        );
        let out = preprocess_knowstar_doc(
            &md,
            &HashMap::new(),
            true,
            "en-US",
            PreprocessTarget::MarkdownZip,
            Some(root.path()),
        );
        assert_eq!(out.assets.len(), 1);
        assert_eq!(out.assets[0].archive_rel_path, "assets/1_slide_1.png");
        assert!(out.markdown.contains("![Inside](assets/1_slide_1.png)"));
        assert!(!out.markdown.contains(&outside_img.to_string_lossy().into_owned()));
        assert!(out.warnings.contains(&"asset_skipped".to_string()));
    }

    #[test]
    fn preprocess_single_line_and_multiline_display_math_trailing_citations() {
        let cites = sample_citations();
        let ck = "ck_11111111-2222-3333-4444-555555555555";
        let md = format!(
            "$$a^2 + b^2 = c^2$$ [[cite:{ck}|p.12]]\n\n$$\nx^2\n$$ [[cite:{ck}|p.13]]\n"
        );

        let with_cites = preprocess_knowstar_doc(
            &md,
            &cites,
            true,
            "en-US",
            PreprocessTarget::Markdown,
            None,
        );
        assert!(
            !with_cites.markdown.contains("ck_11111111"),
            "must not leak raw chunk UUID: {}",
            with_cites.markdown
        );
        assert!(with_cites.markdown.contains("$$\na^2 + b^2 = c^2\n$$\n[p.12][1]"));
        assert!(with_cites.markdown.contains("$$\nx^2\n$$\n[p.13][1]"));
        assert!(with_cites.markdown.contains("## References"));

        let without_cites = preprocess_knowstar_doc(
            &md,
            &cites,
            false,
            "en-US",
            PreprocessTarget::Markdown,
            None,
        );
        assert!(
            !without_cites.markdown.contains("ck_11111111"),
            "must not leak raw chunk UUID when include_citations=false: {}",
            without_cites.markdown
        );
        assert!(without_cites.markdown.contains("$$\na^2 + b^2 = c^2\n$$\n"));
        assert!(without_cites.markdown.contains("$$\nx^2\n$$\n"));
        assert!(!without_cites.markdown.contains("## References"));
    }

    #[test]
    fn preprocess_callout_fenced_code_preserves_literal_citations() {
        let cites = sample_citations();
        let ck = "ck_11111111-2222-3333-4444-555555555555";
        let md = format!(
            "> [!NOTE] Snippet\n> ```rust\n> let s = \"[[cite:{ck}|p.14]]\";\n> ```\n> Outside [[cite:{ck}|p.15]].\n"
        );

        let out = preprocess_knowstar_doc(
            &md,
            &cites,
            true,
            "en-US",
            PreprocessTarget::PandocDocx,
            None,
        );
        assert!(out.markdown.contains(&format!("let s = \"[[cite:{ck}|p.14]]\";")));
        assert!(out.markdown.contains("Outside [p.15][1]."));
    }

    #[test]
    fn preprocess_nonexistent_asset_root_fails_closed() {
        let img_dir = tempdir().unwrap();
        let img = img_dir.path().join("figure.png");
        std::fs::write(&img, b"PNGDATA").unwrap();

        let missing_root = img_dir.path().join("does_not_exist");
        let md = format!("![Fig]({})\n", img.display());
        let out = preprocess_knowstar_doc(
            &md,
            &HashMap::new(),
            true,
            "en-US",
            PreprocessTarget::Markdown,
            Some(&missing_root),
        );
        assert!(out.assets.is_empty());
        assert!(out.warnings.contains(&"asset_skipped".to_string()));
        assert_eq!(out.markdown.trim(), "[Fig]");
    }

    #[test]
    fn preprocess_markdown_strips_verbatim_prefix_and_pandoc_uses_rel_path() {
        const VALID_1X1_PNG: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92,
            0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];
        let root = tempdir().unwrap();
        let img = root.path().join("diagram.png");
        std::fs::write(&img, VALID_1X1_PNG).unwrap();
        let md = format!("![Diagram]({})\n", img.display());

        let md_out = preprocess_knowstar_doc(
            &md,
            &HashMap::new(),
            true,
            "en-US",
            PreprocessTarget::Markdown,
            Some(root.path()),
        );
        assert!(!md_out.markdown.contains(r"\\?\"));

        for target in [PreprocessTarget::PandocDocx, PreprocessTarget::PandocTypst] {
            let out = preprocess_knowstar_doc(
                &md,
                &HashMap::new(),
                true,
                "en-US",
                target,
                Some(root.path()),
            );
            assert!(out.markdown.contains("![Diagram](assets/1_diagram.png)"));
        }
    }

    #[test]
    fn preprocess_unresolvable_missing_and_directory_images_fallback_to_alt() {
        let data_dir = tempdir().unwrap();
        let valid_data_png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";
        let md = format!(
            concat!(
                "![MissingWin](C:\\nonexistent\\missing.png)\n",
                "![MissingFwd](C:/nonexistent/missing.png)\n",
                "![RelWin](..\\outside\\secret.png)\n",
                "![RelFwd](../outside/secret.png)\n",
                "![Dir]({})\n",
                "![](C:\\nonexistent\\empty_alt.png)\n",
                "![Remote](https://example.com/a.png)\n",
                "![Anchor](#anchor)\n",
                "![InlineInvalid](data:image/png;base64,AAAA)\n",
                "![InlineValid]({})\n",
            ),
            data_dir.path().display(),
            valid_data_png,
        );

        for root in [Some(data_dir.path()), None] {
            for target in [
                PreprocessTarget::Markdown,
                PreprocessTarget::MarkdownZip,
                PreprocessTarget::ObsidianMarkdown,
                PreprocessTarget::PandocDocx,
                PreprocessTarget::PandocTypst,
            ] {
                let out = preprocess_knowstar_doc(
                    &md,
                    &HashMap::new(),
                    false,
                    "en-US",
                    target,
                    root,
                );
                assert!(out.assets.is_empty());
                assert!(out.warnings.contains(&"asset_skipped".to_string()));
                assert!(out.markdown.contains("[MissingWin]"));
                assert!(out.markdown.contains("[MissingFwd]"));
                assert!(out.markdown.contains("[RelWin]"));
                assert!(out.markdown.contains("[RelFwd]"));
                assert!(out.markdown.contains("[Dir]"));
                assert!(!out.markdown.contains("missing.png"));
                assert!(!out.markdown.contains("secret.png"));
                assert!(!out.markdown.contains("empty_alt.png"));
                assert!(!out.markdown.contains("![Dir]"));
                assert!(out.markdown.contains(&format!("![InlineValid]({valid_data_png})")));
                match target {
                    PreprocessTarget::Markdown
                    | PreprocessTarget::MarkdownZip
                    | PreprocessTarget::ObsidianMarkdown => {
                        assert!(out.markdown.contains("![Remote](https://example.com/a.png)"));
                        assert!(out.markdown.contains("![Anchor](#anchor)"));
                        assert!(out.markdown.contains("![InlineInvalid](data:image/png;base64,AAAA)"));
                    }
                    PreprocessTarget::PandocDocx | PreprocessTarget::PandocTypst => {
                        assert!(!out.markdown.contains("https://example.com/a.png"));
                        assert!(out.markdown.contains("[Remote]"));
                        assert!(!out.markdown.contains("(#anchor)"));
                        assert!(out.markdown.contains("[Anchor]"));
                        assert!(!out.markdown.contains("data:image/png;base64,AAAA"));
                        assert!(out.markdown.contains("[InlineInvalid]"));
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn preprocess_empty_image_dest_degrades_to_alt_and_compiles_typst_pdf() {
        use crate::export::discovery::{resolve_pandoc, resolve_typst};
        use crate::export::docx::export_docx;
        use crate::export::pdf::export_pdf;
        use crate::export::ExportFormat;
        use crate::settings::AppSettings;

        let md = concat!(
            "# Title with \"quotes\" #hash $math$ [brackets]\n\n",
            "Empty: ![alt]()\n\n",
            "Angle: ![ang](<> \"t\")\n\n",
            "Special Alt: ![Quote \"x\" #2 $y$ [z]]()\n\n",
            "Nameless: ![]()\n",
        );

        for target in [
            PreprocessTarget::Markdown,
            PreprocessTarget::MarkdownZip,
            PreprocessTarget::PandocDocx,
            PreprocessTarget::PandocTypst,
        ] {
            let out = preprocess_knowstar_doc(md, &HashMap::new(), false, "en-US", target, None);
            assert!(out.warnings.contains(&"asset_skipped".to_string()));
            assert!(out.markdown.contains("[alt]"));
            assert!(out.markdown.contains("[ang]"));
            assert!(out.markdown.contains("[Quote \"x\" #2 $y$ [z]]"));
            assert!(!out.markdown.contains("![alt]()"));
            assert!(!out.markdown.contains("![ang]"));
            assert!(!out.markdown.contains("![]()"));
        }

        let settings = AppSettings::default();
        if resolve_pandoc(&settings, None).is_err() || resolve_typst(&settings, None).is_err() {
            if std::env::var_os("CI").is_some() {
                return;
            }
            panic!("both pandoc and typst must be available locally to run real PDF/DOCX export test");
        }

        let dir = tempdir().unwrap();
        let doc_title = "Special \"Title\" #1 $x$ [Bracket]";

        let out_pdf = dir.path().join("empty_img_special.pdf");
        let pdf_res = export_pdf(
            doc_title,
            md,
            &HashMap::new(),
            false,
            "en-US",
            &out_pdf,
            1,
            &settings,
            None,
            None,
        )
        .await
        .expect("export_pdf must compile when image destination is empty");
        assert_eq!(pdf_res.format, ExportFormat::Pdf);
        assert!(pdf_res.warnings.contains(&"asset_skipped".to_string()));
        let pdf_bytes = std::fs::read(&out_pdf).unwrap();
        assert!(pdf_bytes.starts_with(b"%PDF-"));

        let out_docx = dir.path().join("empty_img_special.docx");
        let docx_res = export_docx(
            md,
            &HashMap::new(),
            false,
            "en-US",
            &out_docx,
            1,
            &settings,
            None,
            None,
        )
        .await
        .expect("export_docx must succeed when image destination is empty");
        assert_eq!(docx_res.format, ExportFormat::Docx);
        assert!(docx_res.warnings.contains(&"asset_skipped".to_string()));
        assert!(std::fs::metadata(&out_docx).unwrap().len() > 0);
    }

    #[test]
    fn normalize_knowstar_markdown_fixes_latex_delimiters_citations_mermaid_and_control_chars() {
        let raw = concat!(
            "将 \\(N\\) 点分解为 \\(N/2\\) 点 $\\left[[cite:ck1|p.4]\\right]$。\n\n",
            "\\[\nN=2^M\n\\]\n\n",
            "> \\[\n> x=[1,2]\n> \\]\n\n",
            "```\nflowchart TD\nA --> B\n```\n\n",
            "Inline code `\\(literal\\)` and math $x + [[cite:fake|p.2]]$.\n",
            "Corrupted: $\x0crac{N}{2}$ and $\x08eta$ and $a\times b$."
        );
        let norm = normalize_knowstar_markdown(raw);
        assert!(norm.contains("将 $N$ 点分解为 $N/2$ 点 [[cite:ck1|p.4]]。"));
        assert!(norm.contains("$$\nN=2^M\n$$"));
        assert!(norm.contains("> $$\n> x=[1,2]\n> $$"));
        assert!(norm.contains("```mermaid\nflowchart TD"));
        assert!(norm.contains("`\\(literal\\)`"));
        assert!(norm.contains("$x + [[cite:fake|p.2]]$"));
        assert!(norm.contains("$\\frac{N}{2}$"));
        assert!(norm.contains("$\\beta$"));
        assert!(norm.contains("$a\\times b$"));
    }

    #[test]
    fn normalize_knowstar_markdown_rescues_standalone_citations_and_list_indented_display_math() {
        let raw = concat!(
            "Standalone $[[cite:ck1|p.4]]$ and bare $[[cite:ck2]]$ but keep $x + [[cite:fake|p.2]]$ and $[[cite:a|1]] + [[cite:b|2]]$ and $[[cite:]]$.\n\n",
            "- \\[\n  a^2 + b^2 = c^2\n  \\]\n\n",
            "1. \\[\n   E = mc^2\n   \\]\n\n",
            "> - \\[\n>   y = mx + b\n>   \\]\n\n",
            "- \\[ z = 1 \\]\n",
            "Keep \\not and \\nothing untouched."
        );
        let norm = normalize_knowstar_markdown(raw);
        assert!(norm.contains("Standalone [[cite:ck1|p.4]] and bare [[cite:ck2]]"));
        assert!(norm.contains("$x + [[cite:fake|p.2]]$"));
        assert!(norm.contains("$[[cite:a|1]] + [[cite:b|2]]$"));
        assert!(norm.contains("$[[cite:]]$"));
        assert!(norm.contains("- $$\n  a^2 + b^2 = c^2\n  $$"));
        assert!(norm.contains("1. $$\n   E = mc^2\n   $$"));
        assert!(norm.contains("> - $$\n>   y = mx + b\n>   $$"));
        assert!(norm.contains("- $$z = 1$$"));
        assert!(norm.contains("Keep \\not and \\nothing untouched."));
    }

    #[test]
    fn normalize_knowstar_markdown_preserves_closing_math_operators_fences_and_lazy_list_indent() {
        assert_eq!(
            normalize_knowstar_markdown("- \\[\n  a = b\n  + c \\]"),
            "- $$\n  a = b\n  + c\n  $$"
        );
        assert_eq!(
            normalize_knowstar_markdown("- \\[\n  a = b\n  - c \\]"),
            "- $$\n  a = b\n  - c\n  $$"
        );
        assert_eq!(
            normalize_knowstar_markdown("1. \\[\n   a = b\n   + 1.5 \\]"),
            "1. $$\n   a = b\n   + 1.5\n   $$"
        );
        assert_eq!(
            normalize_knowstar_markdown("> - \\[\n>   a = b\n> - c \\]"),
            "> - $$\n>   a = b\n>   - c\n>   $$"
        );

        let unclosed_before_fence = "- \\[\n  x = 1\n\n```tex\n\\]\n```";
        assert_eq!(
            normalize_knowstar_markdown(unclosed_before_fence),
            unclosed_before_fence
        );

        let unclosed_before_tilde = "\\[\n  x = 1\n\n~~~tex\n\\]\n~~~";
        assert_eq!(
            normalize_knowstar_markdown(unclosed_before_tilde),
            unclosed_before_tilde
        );

        let math_inside_fence = "```tex\n\\[\nx = 1\n\\]\n```";
        assert_eq!(normalize_knowstar_markdown(math_inside_fence), math_inside_fence);

        assert_eq!(
            normalize_knowstar_markdown("- \\[\na^2 + b^2 = c^2\n\\]"),
            "- $$\n  a^2 + b^2 = c^2\n  $$"
        );
        assert_eq!(
            normalize_knowstar_markdown("1. \\[\nE = mc^2\n\\]"),
            "1. $$\n   E = mc^2\n   $$"
        );
        assert_eq!(
            normalize_knowstar_markdown("> - \\[\n> y = mx + b\n> \\]"),
            "> - $$\n>   y = mx + b\n>   $$"
        );
        assert_eq!(
            normalize_knowstar_markdown("- \\[\n  a^2 + b^2 = c^2\n  \\]"),
            "- $$\n  a^2 + b^2 = c^2\n  $$"
        );
    }

    #[test]
    fn repair_json_latex_control_chars_skips_fenced_and_tab_indented_code_blocks() {
        let tab_block = "Text:\n\n\tlet x = 1\n\tand y = 2\n\tto_do()\n\ttext_val = 3";
        assert_eq!(repair_json_latex_control_chars(tab_block), tab_block);
        assert_eq!(normalize_knowstar_markdown(tab_block), tab_block);

        let leading_tab_no_blank = "Text:\n\tand y = 2\n\tto_do()\n\ttext_val = 3";
        assert_eq!(
            repair_json_latex_control_chars(leading_tab_no_blank),
            leading_tab_no_blank
        );

        let mixed = concat!(
            "Line 1\r\n",
            "Prose $\x0crac{1}{2}$, $\x08eta$, $a\times b$, $\text{ok}$, $x\to y$, $\rho$, $\right$ and \\not \\nothing \\\\nothing.\n\n",
            "```python\n\tlet x = 1\n\tand y = 2\n\tbad = \"\x0crac\"\n```\n\n",
            "~~~sh\n\tand z = 3\n~~~"
        );
        let repaired = repair_json_latex_control_chars(mixed);
        assert!(repaired.contains("Line 1\r\n"));
        assert!(repaired.contains(
            "Prose $\\frac{1}{2}$, $\\beta$, $a\\times b$, $\\text{ok}$, $x\\to y$, $\\rho$, $\\right$ and \\not \\nothing \\\\nothing."
        ));
        assert!(repaired.contains("```python\n\tlet x = 1\n\tand y = 2\n\tbad = \"\x0crac\"\n```"));
        assert!(repaired.contains("~~~sh\n\tand z = 3\n~~~"));
    }

    #[test]
    fn preprocess_validates_reference_style_images_and_preserves_reference_links() {
        use base64::Engine;
        use base64::engine::general_purpose::STANDARD;

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let bmp_path = data_dir.join("ref_bmp.bmp");
        std::fs::write(&bmp_path, super::super::image_util::test_helpers::sample_2x2_bmp())
            .unwrap();

        let bad_svg = STANDARD.encode(br#"<svg xmlns="http://www.w3.org/2000/svg"><image href="http://127.0.0.1:9/x.png"/></svg>"#);
        let good_svg = STANDARD.encode(br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="red"/></svg>"#);

        let md = format!(
            concat!(
                "Missing asset: ![MissingRef][miss]\n\n",
                "Bad SVG ref: ![BadSvg][badsvg]\n\n",
                "Good SVG ref: ![GoodSvg][goodsvg]\n\n",
                "Local BMP ref: ![LocalBmp][bmpref]\n\n",
                "Collapsed ref: ![bmpref][]\n\n",
                "Normal ref link: [Visit Docs][docs]\n\n",
                "[miss]: assets/nonexistent.png\n",
                "[badsvg]: data:image/svg+xml;base64,{}\n",
                "[goodsvg]: data:image/svg+xml;base64,{}\n",
                "[bmpref]: {}\n",
                "[docs]: https://example.com/docs\n",
            ),
            bad_svg,
            good_svg,
            bmp_path.display(),
        );

        let out = preprocess_knowstar_doc(
            &md,
            &HashMap::new(),
            false,
            "en-US",
            PreprocessTarget::PandocTypst,
            Some(&data_dir),
        );

        assert!(out.warnings.contains(&"asset_skipped".to_string()));
        assert!(out.markdown.contains("Missing asset: [MissingRef]"));
        assert!(out.markdown.contains("Bad SVG ref: [BadSvg]"));
        assert!(!out.markdown.contains("![MissingRef]"));
        assert!(!out.markdown.contains("![BadSvg]"));
        assert!(!out.markdown.contains("![GoodSvg][goodsvg]"));
        assert!(out.markdown.contains("Normal ref link: [Visit Docs][docs]"));
        assert!(out.markdown.contains("[docs]: https://example.com/docs"));
        // Valid SVG and transcoded BMP must both be staged in assets/
        assert_eq!(out.assets.len(), 2);
        assert!(out.assets.iter().any(|a| a.archive_rel_path.ends_with("_inline.svg")));
        assert!(out.assets.iter().any(|a| a.archive_rel_path.ends_with(".png")));
    }

    #[test]
    fn preprocess_blocks_non_image_and_corrupt_local_files_across_all_targets() {
        const VALID_1X1_PNG: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92,
            0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];

        let dir = tempdir().unwrap();
        let db_file = dir.path().join("ks.db");
        let log_file = dir.path().join("sidecar.log");
        let disguised_png = dir.path().join("fake.db");
        let corrupt_png = dir.path().join("corrupt.png");
        let valid_png = dir.path().join("valid.png");
        std::fs::write(&db_file, b"SQLite format 3\x00SECRET").unwrap();
        std::fs::write(&log_file, b"2026 log line").unwrap();
        std::fs::write(&disguised_png, VALID_1X1_PNG).unwrap();
        std::fs::write(&corrupt_png, b"corrupt-png-bytes").unwrap();
        std::fs::write(&valid_png, VALID_1X1_PNG).unwrap();

        let md = format!(
            "![Db]({})\n![Log]({})\n![Disguised]({})\n![Corrupt]({})\n![Valid]({})\n",
            db_file.display(),
            log_file.display(),
            disguised_png.display(),
            corrupt_png.display(),
            valid_png.display(),
        );

        for target in [
            PreprocessTarget::Markdown,
            PreprocessTarget::MarkdownZip,
            PreprocessTarget::PandocDocx,
            PreprocessTarget::PandocTypst,
        ] {
            let out = preprocess_knowstar_doc(
                &md,
                &HashMap::new(),
                false,
                "en-US",
                target,
                Some(dir.path()),
            );
            assert!(out.warnings.contains(&"asset_skipped".to_string()));
            assert!(out.markdown.contains("[Db]"));
            assert!(out.markdown.contains("[Log]"));
            assert!(out.markdown.contains("[Disguised]"));
            assert!(out.markdown.contains("[Corrupt]"));
            assert!(!out.markdown.contains("ks.db"));
            assert!(!out.markdown.contains("sidecar.log"));
            assert!(!out.markdown.contains("fake.db"));
            assert!(!out.markdown.contains("corrupt.png"));
            assert_eq!(out.assets.len(), 1, "only valid.png should be collected for {target:?}");
            assert_eq!(out.assets[0].archive_rel_path, "assets/1_valid.png");
        }
    }

    #[test]
    fn preprocess_intercepts_inline_and_block_html_img_tags_across_all_targets() {
        use base64::Engine;
        use base64::engine::general_purpose::STANDARD;

        const VALID_1X1_PNG: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92,
            0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];

        let root = tempdir().unwrap();
        let outside = tempdir().unwrap();
        let ok_img = root.path().join("ok.png");
        let secret_img = outside.path().join("secret.png");
        let db_file = root.path().join("ks.db");
        std::fs::write(&ok_img, VALID_1X1_PNG).unwrap();
        std::fs::write(&secret_img, VALID_1X1_PNG).unwrap();
        std::fs::write(&db_file, b"SQLite format 3\x00SECRET").unwrap();

        let evil_svg = STANDARD.encode(br#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject><iframe src="http://127.0.0.1"/></foreignObject></svg>"#);

        let md = format!(
            concat!(
                "Inline remote: <img src=\"&#x68;ttps://evil.example/track.png\" alt=\"Track > 1\" />\n\n",
                "<div>\n  <img\n    src=\"{}\"\n    alt=\"OutsideBlock\" />\n</div>\n\n",
                "<figure><img src=\"{}\" alt=\"DbBlock\"/></figure>\n\n",
                "Evil SVG: <img src=\"data:image/svg+xml;base64,{}\" alt=\"EvilSvgHtml\">\n\n",
                "Allowed: <img src=\"{}\" alt=\"OkHtml\" />\n",
            ),
            secret_img.display(),
            db_file.display(),
            evil_svg,
            ok_img.display(),
        );

        for target in [
            PreprocessTarget::Markdown,
            PreprocessTarget::MarkdownZip,
            PreprocessTarget::PandocDocx,
            PreprocessTarget::PandocTypst,
        ] {
            let out = preprocess_knowstar_doc(
                &md,
                &HashMap::new(),
                false,
                "en-US",
                target,
                Some(root.path()),
            );
            assert!(out.warnings.contains(&"asset_skipped".to_string()));
            assert!(!out.markdown.to_ascii_lowercase().contains("<img"));
            assert!(!out.markdown.contains("evil.example"));
            assert!(!out.markdown.contains("secret.png"));
            assert!(!out.markdown.contains("ks.db"));
            assert!(!out.markdown.contains(&evil_svg));
            assert!(out.markdown.contains("[Track > 1]"));
            assert!(out.markdown.contains("[OutsideBlock]"));
            assert!(out.markdown.contains("[DbBlock]"));
            assert!(out.markdown.contains("[EvilSvgHtml]"));
            assert_eq!(out.assets.len(), 1);
            assert_eq!(out.assets[0].archive_rel_path, "assets/1_ok.png");
        }
    }

    #[test]
    fn normalize_knowstar_markdown_closes_unclosed_display_math_and_escapes_currency() {
        let md = concat!(
            "$$\n",
            "x^2 + y^2 = z^2\n",
            "## 第二章 成本分析\n\n",
            "API 成本从 $10美元 或 $50 美元 降至 $0.14/百万 token（$0.14 /百万 token，约 $20 USD），同时保持 $E = mc^2$ 正确渲染。\n"
        );
        let norm = normalize_knowstar_markdown(md);
        assert!(norm.contains("x^2 + y^2 = z^2\n$$\n## 第二章 成本分析"));
        assert!(norm.contains("\\$10美元"));
        assert!(norm.contains("\\$50 美元"));
        assert!(norm.contains("\\$0.14/百万"));
        assert!(norm.contains("\\$0.14 /百万"));
        assert!(norm.contains("\\$20 USD"));
        assert!(norm.contains("$E = mc^2$"));
    }

    #[test]
    fn preprocess_resolves_relative_image_paths_against_allowed_asset_root_and_blocks_traversal() {
        const VALID_1X1_PNG: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92,
            0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];

        let outer = tempdir().unwrap();
        let data_dir = outer.path().join("knowstar_data");
        let mat_dir = data_dir.join("materials");
        std::fs::create_dir_all(&mat_dir).unwrap();
        std::fs::write(mat_dir.join("sample_diagram.png"), VALID_1X1_PNG).unwrap();
        std::fs::write(outer.path().join("outside_secret.png"), VALID_1X1_PNG).unwrap();

        let md = concat!(
            "![Inside](materials/sample_diagram.png)\n\n",
            "![Escape](../outside_secret.png)\n\n",
            "$$ unclosed_formula\n",
            "![AfterUnclosed](../outside_secret.png)\n",
        );

        let out = preprocess_knowstar_doc(
            md,
            &HashMap::new(),
            false,
            "zh-CN",
            PreprocessTarget::MarkdownZip,
            Some(&data_dir),
        );

        assert_eq!(out.assets.len(), 1);
        assert_eq!(out.assets[0].archive_rel_path, "assets/1_sample_diagram.png");
        assert!(out.markdown.contains("![Inside](assets/1_sample_diagram.png)"));
        assert!(out.markdown.contains("[Escape]"));
        assert!(out.markdown.contains("[AfterUnclosed]"));
        assert!(!out.markdown.contains("outside_secret.png"));
        assert!(out.warnings.contains(&"asset_skipped".to_string()));
    }

    #[test]
    fn preprocess_handles_multibyte_utf8_image_targets_without_panicking() {
        let md = "![图解](图表.png)\n\n![属](属性)\n\n![边界](a图表)\n";
        let out = preprocess_knowstar_doc(
            md,
            &HashMap::new(),
            false,
            "zh-CN",
            PreprocessTarget::Markdown,
            None,
        );
        assert!(out.warnings.contains(&"asset_skipped".to_string()));
        assert!(out.markdown.contains("[图解]"));
        assert!(out.markdown.contains("[属]"));
        assert!(out.markdown.contains("[边界]"));
    }

    #[test]
    fn normalize_knowstar_markdown_handles_chebyshev_parity_asymmetric_inline_and_boundaries() {
        let doc = concat!(
            "$$ a = b\n$$\n\n",
            "$$\n",
            "P\\{|X-\\mu|<\\varepsilon\\}\\ge 1-\\frac{\\sigma^2}{\\varepsilon^2} $$ 证明思路 $P\\{|X-\\mu|\\ge\\varepsilon\\}\\le\\frac{\\sigma^2}{\\varepsilon^2}$ 结合 $P(A)=1-P(\\bar{A})$ 导出 [[cite:ck_1|p.42]]。\n\n",
            "$$ c = d\n+ e $$\n\n",
            "$$\nformula\n$$ [[cite:ck_1|p.4]]\n\n",
            "$$ E = mc^2 $$ [[cite:ck_1|p.6]]\n\n",
            "$$\na^2 + b^2 = c^2\n\n下一段正文\n\n",
            "非对称 $x = 1$$ 之后 $y = 2$ 以及 $$u = 3$ 之后 $v = 4$。\n\n",
            "```tex\n$$\nP $$ text\n```\n",
        );

        let norm = normalize_knowstar_markdown(doc);
        assert!(norm.contains("$$\na = b\n$$"));
        assert!(norm.contains(
            "$$\nP\\{|X-\\mu|<\\varepsilon\\}\\ge 1-\\frac{\\sigma^2}{\\varepsilon^2}\n$$\n证明思路 $P\\{|X-\\mu|\\ge\\varepsilon\\}\\le\\frac{\\sigma^2}{\\varepsilon^2}$ 结合 $P(A)=1-P(\\bar{A})$ 导出 [[cite:ck_1|p.42]]。"
        ));
        assert!(norm.contains("$$\nc = d\n+ e\n$$"));
        assert!(norm.contains("$$\nformula\n$$\n[[cite:ck_1|p.4]]"));
        assert!(norm.contains("$$\nE = mc^2\n$$\n[[cite:ck_1|p.6]]"));
        assert!(norm.contains("$$\na^2 + b^2 = c^2\n$$\n\n下一段正文"));
        assert!(norm.contains("非对称 $x = 1$ 之后 $y = 2$ 以及 $u = 3$ 之后 $v = 4$。"));
        assert!(norm.contains("```tex\n$$\nP $$ text\n```"));
    }

    #[test]
    fn sanitize_latex_math_for_pandoc_typst_separates_scripts_rewrites_bm_and_skips_text_and_code() {
        let md = concat!(
            "Inline $x_k = \\frac{(-1)^k 2^k}{k},\\quad p_k = 1 / 2^k$ and $(-1)^{k} 2^k + (-1)^n n^2 + (-1)^k \\alpha_k + f(x)_i y_i + (-1)^2 2^k$.\n\n",
            "Macros $\\bm{w}^T \\mathbbm{1}$ and text $\\text{a^k 2 and \\bm{z}} + \\mathrm{x^k 2}$.\n\n",
            "Inline code `$(-1)^k 2^k$` untouched.\n\n",
            "```tex\n$(-1)^k 2^k + \\bm{x}$\n```\n",
        );

        let out = preprocess_knowstar_doc(
            md,
            &HashMap::new(),
            false,
            "en-US",
            PreprocessTarget::PandocTypst,
            None,
        );

        assert!(out.markdown.contains("(-1)^k{} 2^k"));
        assert!(out.markdown.contains("(-1)^{k}{} 2^k"));
        assert!(out.markdown.contains("(-1)^n{} n^2"));
        assert!(out.markdown.contains("(-1)^k{} \\alpha_k"));
        assert!(out.markdown.contains("f(x)_i{} y_i"));
        assert!(out.markdown.contains("(-1)^2{} 2^k"));
        assert!(out.markdown.contains("$\\boldsymbol{w}^T{} \\mathbb{1}$"));
        assert!(out.markdown.contains("\\text{a^k 2 and \\bm{z}}"));
        assert!(out.markdown.contains("\\mathrm{x^k 2}"));
        assert!(out.markdown.contains("`$(-1)^k 2^k$`"));
        assert!(out.markdown.contains("```tex\n$(-1)^k 2^k + \\bm{x}$\n```"));
    }
}
