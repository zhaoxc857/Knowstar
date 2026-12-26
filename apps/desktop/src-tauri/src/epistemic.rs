use std::collections::HashSet;

use rusqlite::{Connection, params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LintSeverity {
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EpistemicMode {
    #[default]
    Exploration,
    Grounded,
}

impl EpistemicMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Exploration => "exploration",
            Self::Grounded => "grounded",
        }
    }

    pub fn from_db(raw: &str) -> AppResult<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "exploration" => Ok(Self::Exploration),
            "grounded" => Ok(Self::Grounded),
            other => Err(AppError::invalid_input(format!(
                "Invalid epistemicMode '{other}': expected 'exploration' or 'grounded'"
            ))),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EpistemicViolation {
    pub code: String,
    pub severity: LintSeverity,
    pub token: Option<String>,
    pub raw: Option<String>,
    pub line: Option<usize>,
    pub message: String,
    pub snippet: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EpistemicValidationReport {
    pub mode: EpistemicMode,
    pub passed: bool,
    pub error_count: usize,
    pub warning_count: usize,
    pub info_count: usize,
    pub violations: Vec<EpistemicViolation>,
    pub sanitized_text: String,
}

/// The tutor can explore alternative explanations or stay grounded in course material.
pub fn build_epistemic_contract_block(mode: EpistemicMode, out_lang: &str) -> String {
    let zh = out_lang.to_ascii_lowercase().starts_with("zh");
    let instruction = match (mode, zh) {
        (EpistemicMode::Exploration, true) => {
            "启发学生尝试不同思路，明确标记[待验证假设]。引用必须来自已读取的教材片段或工具结果，请勿虚构来源。"
        }
        (EpistemicMode::Exploration, false) => {
            "Explore alternative solutions and label hypotheses as [Unverified hypothesis]. Use only sources observed in course material or tool results."
        }
        (EpistemicMode::Grounded, true) => {
            "根据当前课程资料讲解，使用 [[cite:chunkId|p.N]] 标明真实出处。区分原文、推导和示例。资料不足时说明缺少什么，禁止编造引文。"
        }
        (EpistemicMode::Grounded, false) => {
            "Explain from the current course material. Cite real excerpts with [[cite:chunkId|p.N]]. Distinguish quotations from reasoning and examples. Identify missing evidence explicitly."
        }
    };
    format!(
        "<epistemic_contract mode=\"{}\">\n{}\n</epistemic_contract>",
        mode.as_str(),
        instruction
    )
}

pub fn normalize_doi(raw: Option<&str>) -> Option<String> {
    let mut s = raw?.trim().to_string();
    if s.is_empty() {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    for prefix in [
        "https://doi.org/",
        "http://doi.org/",
        "https://dx.doi.org/",
        "http://dx.doi.org/",
        "doi:",
    ] {
        if lower.starts_with(prefix) {
            s = s[prefix.len()..].trim().to_string();
            break;
        }
    }
    let cleaned = s.trim().to_ascii_lowercase();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

pub fn normalize_arxiv_id(raw: Option<&str>) -> Option<String> {
    let mut s = raw?.trim().to_string();
    if s.is_empty() {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    for prefix in [
        "https://arxiv.org/abs/",
        "http://arxiv.org/abs/",
        "https://arxiv.org/pdf/",
        "http://arxiv.org/pdf/",
        "arxiv:",
    ] {
        if lower.starts_with(prefix) {
            s = s[prefix.len()..].trim().to_string();
            break;
        }
    }
    if s.to_ascii_lowercase().ends_with(".pdf") {
        s.truncate(s.len() - 4);
    }
    // Strip trailing query or fragment
    if let Some((before, _)) = s.split_once('?') {
        s = before.to_string();
    }
    if let Some((before, _)) = s.split_once('#') {
        s = before.to_string();
    }
    // Lowercase before stripping version suffix like v1/V2
    s = s.trim().to_ascii_lowercase();
    if let Some(v_pos) = s.rfind('v') {
        let suffix = &s[v_pos + 1..];
        if !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit()) {
            let prefix = &s[..v_pos];
            if prefix.contains('.') || prefix.contains('/') {
                s = prefix.to_string();
            }
        }
    }
    let cleaned = s.trim().to_string();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

pub fn extract_raw_bibtex_citekey(bibtex_raw: &str) -> Option<String> {
    let at_pos = bibtex_raw.find('@')?;
    let rest = &bibtex_raw[at_pos + 1..];
    let open_pos = rest.find(['{', '('])?;
    let after_open = &rest[open_pos + 1..];
    let comma_pos = after_open.find(',')?;
    let key = after_open[..comma_pos].trim();
    if key.is_empty() || key.len() > 128 {
        return None;
    }
    let mut chars = key.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':' | '.')) {
        return None;
    }
    Some(key.to_string())
}

fn detect_fence_opener(trimmed: &str) -> Option<(char, usize)> {
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    if count >= 3 {
        Some((first, count))
    } else {
        None
    }
}

fn strip_inline_code(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '`' {
            let mut ticks = 0usize;
            while i + ticks < chars.len() && chars[i + ticks] == '`' {
                ticks += 1;
            }
            let mut j = i + ticks;
            let mut found_end = None;
            while j < chars.len() {
                if chars[j] == '`' {
                    let mut end_ticks = 0usize;
                    while j + end_ticks < chars.len() && chars[j + end_ticks] == '`' {
                        end_ticks += 1;
                    }
                    if end_ticks == ticks {
                        found_end = Some(j + end_ticks);
                        break;
                    }
                    j += end_ticks;
                } else {
                    j += 1;
                }
            }
            if let Some(next_i) = found_end {
                out.push(' ');
                i = next_i;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn replace_outside_inline_code(line: &str, target: &str, replacement: &str) -> String {
    if target.is_empty() || !line.contains(target) {
        return line.to_string();
    }
    if !line.contains('`') {
        return line.replace(target, replacement);
    }
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len() + replacement.len());
    let mut seg_start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let mut ticks = 0usize;
            while i + ticks < bytes.len() && bytes[i + ticks] == b'`' {
                ticks += 1;
            }
            let mut j = i + ticks;
            let mut found_end = None;
            while j < bytes.len() {
                if bytes[j] == b'`' {
                    let mut end_ticks = 0usize;
                    while j + end_ticks < bytes.len() && bytes[j + end_ticks] == b'`' {
                        end_ticks += 1;
                    }
                    if end_ticks == ticks {
                        found_end = Some(j + end_ticks);
                        break;
                    }
                    j += end_ticks;
                } else {
                    j += 1;
                }
            }
            if let Some(code_end) = found_end {
                out.push_str(&line[seg_start..i].replace(target, replacement));
                out.push_str(&line[i..code_end]);
                seg_start = code_end;
                i = code_end;
                continue;
            }
        }
        i += 1;
    }
    out.push_str(&line[seg_start..].replace(target, replacement));
    out
}

fn truncate_snippet(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    let mut chars = trimmed.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

/// Extracts raw DOI substrings (e.g. `10.1145/3442188.3445922`) from text.
pub fn extract_explicit_dois(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    while i + 7 < len {
        if bytes[i] == b'1' && bytes[i + 1] == b'0' && bytes[i + 2] == b'.' {
            let left_ok = if i == 0 {
                true
            } else {
                let prev = bytes[i - 1];
                !prev.is_ascii_alphanumeric() && prev != b'.'
            };
            if left_ok {
                let mut j = i + 3;
                while j < len && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                let registrant_len = j - (i + 3);
                if (4..=9).contains(&registrant_len) && j < len && bytes[j] == b'/' {
                    let suffix_start = j + 1;
                    let mut k = suffix_start;
                    while k < len {
                        let b = bytes[k];
                        if b.is_ascii_alphanumeric()
                            || matches!(b, b'-' | b'.' | b'_' | b';' | b'(' | b')' | b'/' | b':')
                        {
                            k += 1;
                        } else {
                            break;
                        }
                    }
                    if k > suffix_start {
                        let mut raw_doi = &text[i..k];
                        while let Some(last) = raw_doi.chars().next_back() {
                            if matches!(last, '.' | ',' | ';' | ':' | ')') {
                                // Keep balanced `)` if DOI itself contains `(`
                                if last == ')'
                                    && raw_doi.matches('(').count() >= raw_doi.matches(')').count()
                                {
                                    break;
                                }
                                raw_doi = &raw_doi[..raw_doi.len() - last.len_utf8()];
                            } else {
                                break;
                            }
                        }
                        if raw_doi
                            .find('/')
                            .is_some_and(|slash| slash + 1 < raw_doi.len())
                        {
                            out.push(raw_doi.to_string());
                            i = k;
                            continue;
                        }
                    }
                }
            }
        }
        i += 1;
    }
    out
}

fn extract_chunk_cite_tokens(line: &str) -> Vec<(String, String)> {
    // Returns (full_token `[[cite:...]]`, chunk_id)
    let mut out = Vec::new();
    let mut offset = 0usize;
    while let Some(rel) = line[offset..].find("[[cite:") {
        let start = offset + rel;
        let after = &line[start + 7..];
        let Some(end_rel) = after.find("]]") else {
            break;
        };
        let end = start + 7 + end_rel + 2;
        let full = line[start..end].to_string();
        let inner = &after[..end_rel];
        let cid = inner.split('|').next().unwrap_or("").trim().to_string();
        if !cid.is_empty() {
            out.push((full, cid));
        }
        offset = end;
    }
    out
}

fn extract_latex_cite_tokens(line: &str) -> Vec<(String, Vec<String>)> {
    // Returns (full_macro `\cite{a,b}`, vec![keys])
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            let rest = &line[i + 1..];
            for cmd in [
                "citep*",
                "citet*",
                "citealt*",
                "citealp*",
                "citep",
                "citet",
                "citealt",
                "citealp",
                "citeauthor",
                "citeyear",
                "autocite",
                "textcite",
                "cite",
            ] {
                if let Some(after_cmd) = rest.strip_prefix(cmd) {
                    let mut trim_opt = after_cmd;
                    // Optional `[p. 4]` pre/post notes
                    while trim_opt.starts_with('[') {
                        if let Some(close_br) = trim_opt.find(']') {
                            trim_opt = &trim_opt[close_br + 1..];
                        } else {
                            break;
                        }
                    }
                    if let Some(inside_start) = trim_opt.strip_prefix('{')
                        && let Some(close_brace) = inside_start.find('}')
                    {
                        let consumed = 1
                            + cmd.len()
                            + (after_cmd.len() - trim_opt.len())
                            + 1
                            + close_brace
                            + 1;
                        let full = line[i..i + consumed].to_string();
                        let keys: Vec<String> = inside_start[..close_brace]
                            .split(',')
                            .map(str::trim)
                            .filter(|k| !k.is_empty())
                            .map(ToOwned::to_owned)
                            .collect();
                        if !keys.is_empty() {
                            out.push((full, keys));
                        }
                        i += consumed;
                        break;
                    }
                }
            }
        }
        i += line[i..].chars().next().map_or(1, char::len_utf8);
    }
    out
}

fn parse_arxiv_id_body(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    // 1. New-style: YYMM.NNNN[N[N]][vD+]
    if bytes.len() >= 9 && bytes[0..4].iter().all(u8::is_ascii_digit) && bytes[4] == b'.' {
        let mut j = 5usize;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        let num_digits = j - 5;
        if (4..=6).contains(&num_digits) {
            let mut end = j;
            if end < bytes.len() && (bytes[end] == b'v' || bytes[end] == b'V') {
                let mut v_end = end + 1;
                while v_end < bytes.len() && bytes[v_end].is_ascii_digit() {
                    v_end += 1;
                }
                let v_digits = v_end - (end + 1);
                if (1..=3).contains(&v_digits) {
                    end = v_end;
                }
            }
            if end == bytes.len() || !bytes[end].is_ascii_alphanumeric() {
                return Some(end);
            }
        }
    }

    // 2. Old-style: <archive>[.<subject>]/YYMMNNN[vD+]
    let mut arch_end = 0usize;
    while arch_end < bytes.len()
        && (bytes[arch_end].is_ascii_alphabetic() || bytes[arch_end] == b'-')
    {
        arch_end += 1;
    }
    if (2..=16).contains(&arch_end) {
        let mut slash_pos = arch_end;
        if slash_pos + 3 < bytes.len()
            && bytes[slash_pos] == b'.'
            && bytes[slash_pos + 1].is_ascii_alphabetic()
            && bytes[slash_pos + 2].is_ascii_alphabetic()
        {
            slash_pos += 3;
        }
        if slash_pos + 8 <= bytes.len()
            && bytes[slash_pos] == b'/'
            && bytes[slash_pos + 1..slash_pos + 8]
                .iter()
                .all(u8::is_ascii_digit)
        {
            let mut end = slash_pos + 8;
            if end < bytes.len() && (bytes[end] == b'v' || bytes[end] == b'V') {
                let mut v_end = end + 1;
                while v_end < bytes.len() && bytes[v_end].is_ascii_digit() {
                    v_end += 1;
                }
                let v_digits = v_end - (end + 1);
                if (1..=3).contains(&v_digits) {
                    end = v_end;
                }
            }
            if end == bytes.len() || !bytes[end].is_ascii_alphanumeric() {
                return Some(end);
            }
        }
    }
    None
}

/// Extracts explicit `arXiv:...` tokens and `https?://arxiv.org/(abs|pdf)/...` URLs,
/// returning `(raw_matched_token, normalized_arxiv_id)`.
pub fn extract_explicit_arxiv_ids(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    while i < len {
        let left_url_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        if left_url_ok {
            let mut matched_url = None;
            for prefix in [
                "https://arxiv.org/abs/",
                "http://arxiv.org/abs/",
                "https://arxiv.org/pdf/",
                "http://arxiv.org/pdf/",
            ] {
                if i + prefix.len() < len
                    && bytes[i..i + prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
                {
                    let id_start = i + prefix.len();
                    if let Some(body_len) = parse_arxiv_id_body(&text[id_start..]) {
                        let mut raw_end = id_start + body_len;
                        if raw_end + 4 <= len
                            && bytes[raw_end..raw_end + 4].eq_ignore_ascii_case(b".pdf")
                            && (raw_end + 4 == len || !bytes[raw_end + 4].is_ascii_alphanumeric())
                        {
                            raw_end += 4;
                        }
                        if let Some(norm) =
                            normalize_arxiv_id(Some(&text[id_start..id_start + body_len]))
                        {
                            matched_url = Some((text[i..raw_end].to_string(), norm, raw_end));
                        }
                    }
                    break;
                }
            }
            if let Some((raw, norm, next_i)) = matched_url {
                out.push((raw, norm));
                i = next_i;
                continue;
            }
        }

        if i + 6 < len && bytes[i..i + 6].eq_ignore_ascii_case(b"arxiv:") {
            let left_ok = if i == 0 {
                true
            } else {
                let prev = bytes[i - 1];
                !prev.is_ascii_alphanumeric() && !matches!(prev, b'\\' | b'/')
            };
            if left_ok {
                let mut id_start = i + 6;
                if id_start < len && bytes[id_start] == b' ' {
                    id_start += 1;
                }
                if id_start < len
                    && let Some(body_len) = parse_arxiv_id_body(&text[id_start..])
                    && let Some(norm) =
                        normalize_arxiv_id(Some(&text[id_start..id_start + body_len]))
                {
                    let raw_end = id_start + body_len;
                    out.push((text[i..raw_end].to_string(), norm));
                    i = raw_end;
                    continue;
                }
            }
        }

        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }
    out
}

fn scan_citekey_ident(rest: &str) -> Option<&str> {
    let mut chars = rest.char_indices();
    let (_, first) = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    let mut end = first.len_utf8();
    for (idx, ch) in chars {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | ':' | '.') {
            end = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    let token = rest[..end].trim_end_matches(['.', ':', '-']);
    if token.len() < 2 { None } else { Some(token) }
}

fn is_pandoc_crossref_key(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    lower.starts_with("fig:")
        || lower.starts_with("tbl:")
        || lower.starts_with("sec:")
        || lower.starts_with("eq:")
        || lower.starts_with("lst:")
        || lower.starts_with("alg:")
        || lower.starts_with("thm:")
        || lower.starts_with("app:")
}

fn looks_like_domain_handle(token: &str) -> bool {
    if let Some((_, ext)) = token.rsplit_once('.') {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "com"
                | "org"
                | "edu"
                | "net"
                | "gov"
                | "io"
                | "ai"
                | "cn"
                | "uk"
                | "de"
                | "fr"
                | "jp"
                | "ac"
        )
    } else {
        false
    }
}

fn looks_like_academic_citekey(token: &str) -> bool {
    if is_pandoc_crossref_key(token) || looks_like_domain_handle(token) {
        return false;
    }
    let lower = token.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "override"
            | "param"
            | "return"
            | "returns"
            | "author"
            | "todo"
            | "deprecated"
            | "dataclass"
            | "property"
            | "staticmethod"
            | "classmethod"
            | "abstractmethod"
            | "all"
            | "here"
            | "channel"
            | "media"
            | "import"
            | "keyframes"
    ) {
        return false;
    }
    let bytes = token.as_bytes();
    for w in bytes.windows(4) {
        if w.iter().all(u8::is_ascii_digit)
            && ((w[0] == b'1' && w[1] == b'9') || (w[0] == b'2' && w[1] == b'0'))
        {
            return true;
        }
    }
    let has_alpha = token.chars().any(|c| c.is_ascii_alphabetic());
    let digit_count = token.chars().filter(|c| c.is_ascii_digit()).count();
    has_alpha && digit_count >= 2 && !token.contains('.')
}

fn mask_math_and_latex_cites(line: &str) -> String {
    let mut buf = line.as_bytes().to_vec();
    let len = buf.len();
    let mut i = 0usize;
    while i < len {
        if buf[i] == b'\\' && i + 1 < len && buf[i + 1] == b'$' {
            i += 2;
            continue;
        }
        if buf[i] == b'$' {
            let delim = if i + 1 < len && buf[i + 1] == b'$' {
                2
            } else {
                1
            };
            let mut j = i + delim;
            let mut closed = None;
            while j < len {
                if buf[j] == b'\\' && j + 1 < len {
                    j += 2;
                    continue;
                }
                if delim == 2 && j + 1 < len && buf[j] == b'$' && buf[j + 1] == b'$' {
                    closed = Some(j + 2);
                    break;
                } else if delim == 1 && buf[j] == b'$' {
                    closed = Some(j + 1);
                    break;
                }
                j += 1;
            }
            if let Some(end_pos) = closed {
                buf[i..end_pos].fill(b' ');
                i = end_pos;
                continue;
            }
        }
        i += 1;
    }
    let mut masked = String::from_utf8(buf).unwrap_or_else(|_| line.to_string());
    for (full, _) in extract_latex_cite_tokens(line) {
        let blank = " ".repeat(full.len());
        masked = masked.replace(&full, &blank);
    }
    masked
}

fn extract_at_cite_tokens(line: &str) -> Vec<(String, String)> {
    // Returns (`@citekey`, `citekey`) while skipping emails, code, math, and LaTeX commands
    let masked = mask_math_and_latex_cites(line);
    let mut out = Vec::new();
    let bytes = masked.as_bytes();
    let mut bracket_depth = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'[' => bracket_depth += 1,
            b']' => bracket_depth = bracket_depth.saturating_sub(1),
            b'@' => {
                let prev_char = if i > 0 {
                    masked[..i].chars().next_back()
                } else {
                    None
                };
                let boundary_ok = match prev_char {
                    None => true,
                    Some(c) => {
                        !c.is_ascii_alphanumeric()
                            && !matches!(c, '.' | '_' | '%' | '+' | '-' | '\\' | '/' | ':')
                    }
                };
                if boundary_ok && let Some(ident) = scan_citekey_ident(&masked[i + 1..]) {
                    let after_ident = &masked[i + 1 + ident.len()..];
                    let in_pandoc_bracket = bracket_depth > 0
                        && matches!(prev_char, Some('[' | ';' | ' ' | '\t' | ','));
                    let is_valid = !after_ident.starts_with('@')
                        && !is_pandoc_crossref_key(ident)
                        && !looks_like_domain_handle(ident)
                        && (in_pandoc_bracket || looks_like_academic_citekey(ident));
                    if is_valid {
                        out.push((format!("@{ident}"), ident.to_string()));
                        i += 1 + ident.len();
                        continue;
                    }
                }
            }
            _ => {}
        }
        i += masked[i..].chars().next().map_or(1, char::len_utf8);
    }
    out
}

fn extract_bibtex_entry_keys_from_text(text: &str) -> Vec<String> {
    let mut keys = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with('@')
            && let Some(k) = extract_raw_bibtex_citekey(trimmed)
        {
            keys.push(k);
        }
    }
    keys
}

fn line_is_speculative(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    const EN_SPEC: &[&str] = &[
        "we hypothesize",
        "we conjecture",
        "conjecture that",
        "speculate that",
        "hypothetical mechanism",
        "plausible hypothesis",
    ];
    const ZH_SPEC: &[&str] = &[
        "我们猜想",
        "本文猜想",
        "核心猜想",
        "不妨假设",
        "推测可能",
        "机制猜想",
    ];
    EN_SPEC.iter().any(|p| lower.contains(p)) || ZH_SPEC.iter().any(|p| line.contains(p))
}

fn line_has_hypothesis_badge(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    line.contains("[待验证假设]")
        || line.contains("[探索构想]")
        || lower.contains("[hypothesis]")
        || lower.contains("[idea]")
        || lower.contains("[unverified hypothesis]")
}

pub fn validate_epistemic_output(
    conn: &Connection,
    mode: EpistemicMode,
    text: &str,
    observed_tool_texts: &[&str],
    out_lang: &str,
) -> AppResult<EpistemicValidationReport> {
    let is_zh = out_lang.to_ascii_lowercase().starts_with("zh");
    // Collect identifiers observed in tool outputs during the current agent loop run
    let mut tool_dois: HashSet<String> = HashSet::new();
    let mut tool_arxiv_ids: HashSet<String> = HashSet::new();
    let mut tool_citekeys: HashSet<String> = HashSet::new();
    let mut tool_chunk_ids: HashSet<String> = HashSet::new();
    for &tool_txt in observed_tool_texts {
        for doi in extract_explicit_dois(tool_txt) {
            if let Some(norm) = normalize_doi(Some(&doi)) {
                if let Some(ax_tail) = norm.strip_prefix("10.48550/arxiv.")
                    && let Some(norm_ax) = normalize_arxiv_id(Some(ax_tail))
                {
                    tool_arxiv_ids.insert(norm_ax);
                }
                tool_dois.insert(norm);
            }
            tool_dois.insert(doi.to_ascii_lowercase());
        }
        for (_, norm_ax) in extract_explicit_arxiv_ids(tool_txt) {
            tool_dois.insert(format!("10.48550/arxiv.{norm_ax}"));
            tool_arxiv_ids.insert(norm_ax);
        }
        for (_, keys) in extract_latex_cite_tokens(tool_txt) {
            for k in keys {
                tool_citekeys.insert(k.to_ascii_lowercase());
                tool_citekeys.insert(k);
            }
        }
        for (_, key) in extract_at_cite_tokens(tool_txt) {
            tool_citekeys.insert(key.to_ascii_lowercase());
            tool_citekeys.insert(key);
        }
        for key in extract_bibtex_entry_keys_from_text(tool_txt) {
            tool_citekeys.insert(key.to_ascii_lowercase());
            tool_citekeys.insert(key);
        }
        for (_, cid) in extract_chunk_cite_tokens(tool_txt) {
            tool_chunk_ids.insert(cid);
        }
    }

    // Batch-verify any `[[cite:chunkId]]` tokens referenced in `text` against active `chunk` rows
    let mut referenced_chunk_ids: HashSet<String> = HashSet::new();
    {
        let mut in_fence = false;
        let mut fence_char = '`';
        let mut fence_len = 0usize;
        for line in text.lines() {
            let trimmed = line.trim_start();
            if let Some((fc, fl)) = detect_fence_opener(trimmed) {
                if !in_fence {
                    in_fence = true;
                    fence_char = fc;
                    fence_len = fl;
                    continue;
                } else if fc == fence_char && fl >= fence_len && trimmed[fl..].trim().is_empty() {
                    in_fence = false;
                    continue;
                }
            }
            if in_fence {
                continue;
            }
            let clean = strip_inline_code(line);
            for (_, cid) in extract_chunk_cite_tokens(&clean) {
                referenced_chunk_ids.insert(cid);
            }
        }
    }

    let mut db_valid_chunks: HashSet<String> = HashSet::new();
    if !referenced_chunk_ids.is_empty() {
        let unique: Vec<String> = referenced_chunk_ids.into_iter().collect();
        let placeholders = vec!["?"; unique.len()].join(", ");
        let binds: Vec<SqlValue> = unique.into_iter().map(SqlValue::Text).collect();
        let sql = format!(
            "SELECT ch.id
                 FROM chunk ch
                 JOIN material m ON m.id = ch.material_id
                 JOIN course c ON c.id = m.course_id
                 WHERE ch.id IN ({placeholders})
                   AND m.deleted_at IS NULL
                   AND c.is_implicit != 2 AND c.deleted_at IS NULL"
        );
        let mut stmt = conn.prepare(&sql)?;
        db_valid_chunks = stmt
            .query_map(params_from_iter(binds), |r| r.get::<_, String>(0))?
            .collect::<Result<HashSet<_>, _>>()?;
    }

    // Line-by-line deterministic validation & sanitization
    let mut violations: Vec<EpistemicViolation> = Vec::new();
    let mut sanitized_lines: Vec<String> = Vec::new();
    let mut in_fence = false;
    let mut fence_char = '`';
    let mut fence_len = 0usize;

    let raw_lines: Vec<&str> = text.split('\n').collect();
    for (idx, &raw_line) in raw_lines.iter().enumerate() {
        let line_no = idx + 1;
        let trimmed = raw_line.trim_start();
        if let Some((fc, fl)) = detect_fence_opener(trimmed) {
            if !in_fence {
                in_fence = true;
                fence_char = fc;
                fence_len = fl;
                sanitized_lines.push(raw_line.to_string());
                continue;
            } else if fc == fence_char && fl >= fence_len && trimmed[fl..].trim().is_empty() {
                in_fence = false;
                sanitized_lines.push(raw_line.to_string());
                continue;
            }
        }
        if in_fence {
            sanitized_lines.push(raw_line.to_string());
            continue;
        }

        let clean = strip_inline_code(raw_line);
        let mut updated_line = raw_line.to_string();

        match mode {
            EpistemicMode::Exploration => {
                // (a) Fake DOI firewall
                for doi in extract_explicit_dois(&clean) {
                    let norm =
                        normalize_doi(Some(&doi)).unwrap_or_else(|| doi.to_ascii_lowercase());
                    let lower = doi.to_ascii_lowercase();
                    let is_known = tool_dois.contains(&norm) || tool_dois.contains(&lower);
                    if !is_known {
                        violations.push(EpistemicViolation {
                            code: "fabricated_identifier_in_exploration".to_string(),
                            severity: LintSeverity::Error,
                            token: Some(doi.clone()),
                            raw: Some(doi.clone()),
                            line: Some(line_no),
                            message: format!(
                                "Unverified DOI '{doi}' was not observed in tool outputs"
                            ),
                            snippet: Some(truncate_snippet(raw_line, 120)),
                        });
                        let replacement = if is_zh {
                            format!("[拦截未核实标识: {doi}]")
                        } else {
                            format!("[Blocked Unverified ID: {doi}]")
                        };
                        updated_line =
                            replace_outside_inline_code(&updated_line, &doi, &replacement);
                    }
                }

                // (a2) Fake arXiv identifier firewall
                for (raw_arxiv, norm_arxiv) in extract_explicit_arxiv_ids(&clean) {
                    let is_known = tool_arxiv_ids.contains(&norm_arxiv);
                    if !is_known {
                        violations.push(EpistemicViolation {
                            code: "fabricated_identifier_in_exploration".to_string(),
                            severity: LintSeverity::Error,
                            token: Some(raw_arxiv.clone()),
                            raw: Some(raw_arxiv.clone()),
                            line: Some(line_no),
                            message: format!(
                                "Unverified arXiv identifier '{raw_arxiv}' was not observed in tool outputs"
                            ),
                            snippet: Some(truncate_snippet(raw_line, 120)),
                        });
                        let replacement = if is_zh {
                            format!("[拦截未核实标识: {raw_arxiv}]")
                        } else {
                            format!("[Blocked Unverified ID: {raw_arxiv}]")
                        };
                        updated_line =
                            replace_outside_inline_code(&updated_line, &raw_arxiv, &replacement);
                    }
                }

                // (b) Fake [[cite:chunkId]] firewall
                for (full_tok, cid) in extract_chunk_cite_tokens(&clean) {
                    if !db_valid_chunks.contains(&cid) && !tool_chunk_ids.contains(&cid) {
                        violations.push(EpistemicViolation {
                            code: "fabricated_identifier_in_exploration".to_string(),
                            severity: LintSeverity::Error,
                            token: Some(full_tok.clone()),
                            raw: Some(full_tok.clone()),
                            line: Some(line_no),
                            message: format!(
                                "Chunk citation '{full_tok}' does not exist in active database chunks"
                            ),
                            snippet: Some(truncate_snippet(raw_line, 120)),
                        });
                        let replacement = if is_zh {
                            format!("[拦截未核实标识: {cid}]")
                        } else {
                            format!("[Blocked Unverified ID: {cid}]")
                        };
                        updated_line =
                            replace_outside_inline_code(&updated_line, &full_tok, &replacement);
                    }
                }

                // (c) Fake \cite{key} firewall
                for (full_macro, keys) in extract_latex_cite_tokens(&clean) {
                    let bad_keys: Vec<String> = keys
                        .into_iter()
                        .filter(|k| {
                            !tool_citekeys.contains(k)
                                && !tool_citekeys.contains(&k.to_ascii_lowercase())
                        })
                        .collect();
                    if !bad_keys.is_empty() {
                        let joined = bad_keys.join(", ");
                        violations.push(EpistemicViolation {
                            code: "fabricated_identifier_in_exploration".to_string(),
                            severity: LintSeverity::Error,
                            token: Some(full_macro.clone()),
                            raw: Some(full_macro.clone()),
                            line: Some(line_no),
                            message: format!(
                                "BibTeX citation '{full_macro}' references unknown key(s): {joined}"
                            ),
                            snippet: Some(truncate_snippet(raw_line, 120)),
                        });
                        let replacement = if is_zh {
                            format!("[拦截未核实标识: {joined}]")
                        } else {
                            format!("[Blocked Unverified ID: {joined}]")
                        };
                        updated_line =
                            replace_outside_inline_code(&updated_line, &full_macro, &replacement);
                    }
                }

                // (c2) Fake @citekey firewall
                for (full_at, key) in extract_at_cite_tokens(&clean) {
                    let key_lower = key.to_ascii_lowercase();
                    let is_known =
                        tool_citekeys.contains(&key) || tool_citekeys.contains(&key_lower);
                    if !is_known {
                        violations.push(EpistemicViolation {
                            code: "fabricated_identifier_in_exploration".to_string(),
                            severity: LintSeverity::Error,
                            token: Some(full_at.clone()),
                            raw: Some(full_at.clone()),
                            line: Some(line_no),
                            message: format!(
                                "Academic citation '{full_at}' references unknown key '{key}' not observed in tool outputs"
                            ),
                            snippet: Some(truncate_snippet(raw_line, 120)),
                        });
                        let replacement = if is_zh {
                            format!("[拦截未核实标识: {full_at}]")
                        } else {
                            format!("[Blocked Unverified ID: {full_at}]")
                        };
                        updated_line =
                            replace_outside_inline_code(&updated_line, &full_at, &replacement);
                    }
                }

                // (e) Auto-badge speculative conjecture lines without rolling back sanitized tokens
                let is_heading = trimmed.starts_with('#');
                let is_table = trimmed.starts_with('|');
                if !is_heading
                    && !is_table
                    && line_is_speculative(&clean)
                    && !line_has_hypothesis_badge(&clean)
                {
                    violations.push(EpistemicViolation {
                        code: "untagged_speculative_hypothesis".to_string(),
                        severity: LintSeverity::Info,
                        token: None,
                        raw: None,
                        line: Some(line_no),
                        message: "Speculative conjecture auto-tagged with hypothesis marker"
                            .to_string(),
                        snippet: Some(truncate_snippet(raw_line, 120)),
                    });
                    let badge = if is_zh {
                        "[待验证假设] "
                    } else {
                        "[Hypothesis] "
                    };
                    let updated_trimmed = updated_line.trim_start();
                    let indent_len = updated_line.len() - updated_trimmed.len();
                    let indent = &updated_line[..indent_len];
                    if let Some(bullet_rest) = updated_trimmed.strip_prefix("- ") {
                        updated_line = format!("{indent}- {badge}{bullet_rest}");
                    } else if let Some(bullet_rest) = updated_trimmed.strip_prefix("* ") {
                        updated_line = format!("{indent}* {badge}{bullet_rest}");
                    } else if let Some(bullet_rest) = updated_trimmed.strip_prefix("+ ") {
                        updated_line = format!("{indent}+ {badge}{bullet_rest}");
                    } else {
                        updated_line = format!("{badge}{updated_line}");
                    }
                }
            }
            EpistemicMode::Grounded => {
                // (a) Require DOI evidence from the current session
                for doi in extract_explicit_dois(&clean) {
                    let norm =
                        normalize_doi(Some(&doi)).unwrap_or_else(|| doi.to_ascii_lowercase());
                    let lower = doi.to_ascii_lowercase();
                    if !tool_dois.contains(&norm) && !tool_dois.contains(&lower) {
                        violations.push(EpistemicViolation {
                            code: "unresolved_grounded_citation".to_string(),
                            severity: LintSeverity::Error,
                            token: Some(doi.clone()),
                            raw: Some(doi.clone()),
                            line: Some(line_no),
                            message: format!(
                                "Grounded mode requires DOI '{doi}' to exist in active database records"
                            ),
                            snippet: Some(truncate_snippet(raw_line, 120)),
                        });
                    }
                }

                // (a2) Strict DB resolution on arXiv identifiers
                for (raw_arxiv, norm_arxiv) in extract_explicit_arxiv_ids(&clean) {
                    if !tool_arxiv_ids.contains(&norm_arxiv) {
                        violations.push(EpistemicViolation {
                            code: "unresolved_grounded_citation".to_string(),
                            severity: LintSeverity::Error,
                            token: Some(raw_arxiv.clone()),
                            raw: Some(raw_arxiv.clone()),
                            line: Some(line_no),
                            message: format!(
                                "Grounded mode requires arXiv identifier '{raw_arxiv}' to exist in active database records"
                            ),
                            snippet: Some(truncate_snippet(raw_line, 120)),
                        });
                    }
                }

                // (b) Strict DB resolution on [[cite:chunkId]]
                for (full_tok, cid) in extract_chunk_cite_tokens(&clean) {
                    if !db_valid_chunks.contains(&cid) {
                        violations.push(EpistemicViolation {
                            code: "unresolved_grounded_citation".to_string(),
                            severity: LintSeverity::Error,
                            token: Some(full_tok.clone()),
                            raw: Some(full_tok.clone()),
                            line: Some(line_no),
                            message: format!(
                                "Grounded chunk citation '{full_tok}' does not resolve to an active course chunk"
                            ),
                            snippet: Some(truncate_snippet(raw_line, 120)),
                        });
                    }
                }

                // (c) Strict DB resolution on \cite{key}
                for (full_macro, keys) in extract_latex_cite_tokens(&clean) {
                    for k in keys {
                        if !tool_citekeys.contains(&k.to_ascii_lowercase()) {
                            violations.push(EpistemicViolation {
                                code: "unresolved_grounded_citation".to_string(),
                                severity: LintSeverity::Error,
                                token: Some(k.clone()),
                                raw: Some(k.clone()),
                                line: Some(line_no),
                                message: format!(
                                    "Grounded citation key '{k}' in '{full_macro}' is not linked to course evidence"
                                ),
                                snippet: Some(truncate_snippet(raw_line, 120)),
                            });
                        }
                    }
                }

                // (c2) Strict DB resolution on @citekey
                for (full_at, key) in extract_at_cite_tokens(&clean) {
                    if !tool_citekeys.contains(&key.to_ascii_lowercase()) {
                        violations.push(EpistemicViolation {
                            code: "unresolved_grounded_citation".to_string(),
                            severity: LintSeverity::Error,
                            token: Some(full_at.clone()),
                            raw: Some(full_at.clone()),
                            line: Some(line_no),
                            message: format!(
                                "Grounded citation '{full_at}' is not linked to course evidence"
                            ),
                            snippet: Some(truncate_snippet(raw_line, 120)),
                        });
                    }
                }
            }
        }

        sanitized_lines.push(updated_line);
    }

    let error_count = violations
        .iter()
        .filter(|v| v.severity == LintSeverity::Error)
        .count();
    let warning_count = violations
        .iter()
        .filter(|v| v.severity == LintSeverity::Warning)
        .count();
    let info_count = violations
        .iter()
        .filter(|v| v.severity == LintSeverity::Info)
        .count();

    Ok(EpistemicValidationReport {
        mode,
        passed: error_count == 0,
        error_count,
        warning_count,
        info_count,
        violations,
        sanitized_text: sanitized_lines.join("\n"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tutor_checks_sources_without_a_project_library() {
        let db = crate::db::open_memory().unwrap();
        let reply = "Example [[cite:missing]] doi:10.1234/example";
        let audit =
            validate_epistemic_output(&db, EpistemicMode::Grounded, reply, &[], "en-US").unwrap();
        assert!(!audit.passed);
        let audit = validate_epistemic_output(
            &db,
            EpistemicMode::Exploration,
            reply,
            &["doi:10.1234/example"],
            "en-US",
        )
        .unwrap();
        assert_eq!(audit.error_count, 1);
        assert!(!audit.sanitized_text.contains("[[cite:missing]]"));
        assert!(audit.sanitized_text.contains("10.1234/example"));
    }
}
