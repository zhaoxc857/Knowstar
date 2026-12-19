use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::research::bibtex::{build_academic_bibliography, extract_raw_bibtex_citekey};
use crate::research::library::{
    extract_arxiv_id_from_url, list_papers_unbounded, normalize_arxiv_id, normalize_doi,
};
use crate::research::workbench::{ResultFact, ResultFactStatus, list_result_facts, list_screening};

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

    pub fn default_for_research_agent(agent_id: &str) -> Option<Self> {
        match agent_id.trim() {
            "literature-scout" | "research-design-advisor" | "dataset-architect" => {
                Some(Self::Exploration)
            }
            "experiment-analyst" | "manuscript-drafter" | "claim-citation-auditor" => {
                Some(Self::Grounded)
            }
            _ => None,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpistemicValidateInput {
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub course_id: Option<String>,
    #[serde(default)]
    pub mode: EpistemicMode,
    pub text: String,
    #[serde(default)]
    pub out_lang: Option<String>,
    #[serde(default)]
    pub observed_identifiers: Vec<String>,
}

pub fn build_epistemic_contract_block(mode: EpistemicMode, out_lang: &str) -> String {
    let is_zh = out_lang.to_ascii_lowercase().starts_with("zh");
    match (mode, is_zh) {
        (EpistemicMode::Exploration, true) => {
            "<epistemic_contract mode=\"exploration\">\n\
             当前处于【发散探索轨 (Exploration Mode)】：\n\
             1. 鼓励大胆提出跨学科类比、新颖架构假设、机制猜想与边界反例推演。\n\
             2. 所有尚未经文献或实验证实的机制猜想与方案构想，必须显式附带 `[待验证假设]` 或 `[探索构想]` 标签。\n\
             3. 【伪造标识防火墙】严禁凭空编造任何未在项目文献库或本轮工具返回中真实出现的具体 DOI（`10.xxxx/...`）、arXiv 编号、`[[cite:chunkId]]`、`\\cite{key}` 或 `{{fact:N###}}` 实验事实编号。\n\
             </epistemic_contract>"
                .to_string()
        }
        (EpistemicMode::Exploration, false) => {
            "<epistemic_contract mode=\"exploration\">\n\
             Active Track: [Exploration Mode — Creative Ideation + Fake-Identifier Firewall]\n\
             1. Bold cross-disciplinary analogies, novel architectural hypotheses, and failure-mode thought experiments are explicitly encouraged.\n\
             2. Tag every unverified conjecture or proposed mechanism explicitly with `[Hypothesis]` or `[Idea]`.\n\
             3. [Identifier Firewall] NEVER fabricate concrete DOIs (`10.xxxx/...`), arXiv IDs, `[[cite:chunkId]]`, `\\cite{key}`, or `{{fact:N###}}` identifiers that were not observed in project records or tool outputs.\n\
             </epistemic_contract>"
                .to_string()
        }
        (EpistemicMode::Grounded, true) => {
            "<epistemic_contract mode=\"grounded\">\n\
             当前处于【证据强约束轨 (Grounded Mode) — 零容忍溯源核验】：\n\
             1. 每一处文献论断或在先工作对比，必须严格绑定真实项目/课程分块 `[[cite:chunkId|p.N]]`、已关联文献引用键 `\\cite{key}` 或已入库 DOI。\n\
             2. 每一项实验定量指标与消融结论，必须 100% 绑定 `status='observed'` 的 `result_fact`（使用 `{{fact:N###}}` 或与事实台账完全一致的实测值）；尚未运行的指标必须标注 `[待实测]` 或 `{{fact:PENDING_CODE}}`，严禁猜测或外推任何数字、标准差或 p 值。\n\
             </epistemic_contract>"
                .to_string()
        }
        (EpistemicMode::Grounded, false) => {
            "<epistemic_contract mode=\"grounded\">\n\
             Active Track: [Grounded Mode — Zero-Tolerance Provenance Enforcement]\n\
             1. Every bibliographic reference or prior-art comparison MUST cite a real project/course chunk (`[[cite:chunkId|p.N]]`), linked BibTeX key (`\\cite{key}`), or verified database DOI.\n\
             2. Every quantitative empirical metric or ablation claim MUST bind to an `observed` `result_fact` (`{{fact:N###}}` or exact metric value present in `result_fact`). Unrun experiments MUST be written `[TBD]` or `{{fact:PENDING_CODE}}`—NEVER guess numbers, standard deviations, or p-values.\n\
             </epistemic_contract>"
                .to_string()
        }
    }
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
                        if raw_doi.find('/').is_some_and(|slash| slash + 1 < raw_doi.len()) {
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
    if bytes.len() >= 9
        && bytes[0..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'.'
    {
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
            "com" | "org" | "edu" | "net" | "gov" | "io" | "ai" | "cn" | "uk" | "de" | "fr"
                | "jp" | "ac"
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

fn extract_fact_tokens(line: &str) -> Vec<(String, String)> {
    // Returns (full_token `{{fact:N001}}`, normalized_upper_code)
    let mut out = Vec::new();
    let mut offset = 0usize;
    while let Some(rel) = line[offset..].find("{{fact:") {
        let start = offset + rel;
        let after = &line[start + 7..];
        let Some(end_rel) = after.find("}}") else {
            break;
        };
        let end = start + 7 + end_rel + 2;
        let full = line[start..end].to_string();
        let code = after[..end_rel].trim().to_ascii_uppercase();
        if !code.is_empty() {
            out.push((full, code));
        }
        offset = end;
    }
    out
}

fn parse_first_f64(raw: &str) -> Option<f64> {
    let mut start = None;
    let mut end = 0usize;
    let bytes = raw.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        let is_num_char = b.is_ascii_digit()
            || (start.is_none() && (b == b'+' || b == b'-'))
            || (start.is_some() && b == b'.');
        if is_num_char {
            if start.is_none() {
                start = Some(idx);
            }
            end = idx + 1;
        } else if start.is_some() {
            break;
        }
    }
    let s = start?;
    raw[s..end].parse::<f64>().ok().filter(|v| v.is_finite())
}

fn line_has_empirical_result_cue(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    const EN_CUES: &[&str] = &[
        "accuracy",
        "f1",
        "bleu",
        "rouge",
        "perplexity",
        "auc",
        "rmse",
        "mae",
        "outperform",
        "outperforms",
        "achieves",
        "achieved",
        "improves",
        "improvement",
        "ablation",
        "p-value",
        "latency",
        "throughput",
        "pass@1",
        "exact match",
    ];
    const ZH_CUES: &[&str] = &[
        "准确率",
        "精确率",
        "召回率",
        "实测",
        "实验表明",
        "实验结果",
        "优于",
        "超越",
        "提升",
        "消融",
        "显著性",
        "吞吐",
        "延迟",
    ];
    EN_CUES.iter().any(|c| lower.contains(c)) || ZH_CUES.iter().any(|c| line.contains(c))
}

fn extract_empirical_numbers_from_prose(line: &str) -> Vec<(String, f64)> {
    // Mask out `{{fact:...}}`, `[[cite:...]]`, `\cite{...}`, `@citekey`, `arXiv:...`, DOIs, and `$...$` first
    let mut masked = line.to_string();
    for (full, _) in extract_fact_tokens(line) {
        masked = masked.replace(&full, " ");
    }
    for (full, _) in extract_chunk_cite_tokens(line) {
        masked = masked.replace(&full, " ");
    }
    for (full, _) in extract_latex_cite_tokens(line) {
        masked = masked.replace(&full, " ");
    }
    for (full, _) in extract_at_cite_tokens(line) {
        masked = masked.replace(&full, " ");
    }
    for (full, _) in extract_explicit_arxiv_ids(line) {
        masked = masked.replace(&full, " ");
    }
    for doi in extract_explicit_dois(line) {
        masked = masked.replace(&doi, " ");
    }

    let mut out = Vec::new();
    let bytes = masked.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    while i < len {
        if bytes[i] == b'$' {
            i += 1;
            while i < len && bytes[i] != b'$' {
                i += 1;
            }
            i = (i + 1).min(len);
            continue;
        }
        let is_sign = (bytes[i] == b'+' || bytes[i] == b'-')
            && i + 1 < len
            && bytes[i + 1].is_ascii_digit();
        let is_digit = bytes[i].is_ascii_digit();
        if !is_sign && !is_digit {
            i += 1;
            continue;
        }
        if i > 0 {
            let prev = bytes[i - 1];
            if prev.is_ascii_alphanumeric() || matches!(prev, b'_' | b'/' | b':' | b'@') {
                i += 1;
                continue;
            }
            if prev == b'-' && i >= 2 && bytes[i - 2].is_ascii_alphabetic() {
                i += 1;
                continue;
            }
        }
        let start = i;
        if is_sign {
            i += 1;
        }
        while i < len && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let mut dot_count = 0usize;
        while i + 1 < len && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
            dot_count += 1;
            i += 1;
            while i < len && bytes[i].is_ascii_digit() {
                i += 1;
            }
        }
        if dot_count > 1 {
            continue;
        }
        let num_end = i;
        if i < len && (bytes[i] == b'e' || bytes[i] == b'E') {
            let mut j = i + 1;
            if j < len && (bytes[j] == b'+' || bytes[j] == b'-') {
                j += 1;
            }
            if j < len && bytes[j].is_ascii_digit() {
                while j < len && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                i = j;
                continue;
            }
        }
        let is_percent = i < len && bytes[i] == b'%';
        let end = if is_percent { i + 1 } else { num_end };
        if is_percent {
            i += 1;
        }
        if !is_percent && end < len && (bytes[end].is_ascii_alphabetic() || bytes[end] == b'_') {
            continue;
        }
        let Ok(val) = masked[start..num_end].parse::<f64>() else {
            continue;
        };
        if !val.is_finite() {
            continue;
        }
        // Ignore threshold p < 0.05 / p < 0.01
        let prefix_lower = masked[..start].trim_end().to_ascii_lowercase();
        if (prefix_lower.ends_with("p <")
            || prefix_lower.ends_with("p <=")
            || prefix_lower.ends_with("p<")
            || prefix_lower.ends_with("p<="))
            && val <= 0.10
        {
            continue;
        }
        // Ignore section/table/fig numbers
        let last_word = prefix_lower
            .split(|c: char| c.is_whitespace() || matches!(c, '(' | '[' | ',' | ';' | ':'))
            .rfind(|s| !s.is_empty())
            .unwrap_or("");
        if matches!(
            last_word,
            "section"
                | "sec."
                | "sec"
                | "table"
                | "tab."
                | "figure"
                | "fig."
                | "eq."
                | "equation"
                | "step"
                | "version"
                | "p."
        ) {
            continue;
        }
        if is_percent || dot_count == 1 {
            out.push((masked[start..end].to_string(), val));
        }
    }
    out
}

fn number_matches_observed_facts(val: f64, observed_values: &[f64]) -> bool {
    observed_values.iter().any(|&obs| {
        (val - obs).abs() <= 0.015
            || (val - obs * 100.0).abs() <= 0.05
            || (val * 100.0 - obs).abs() <= 0.05
    })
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
    const ZH_SPEC: &[&str] = &["我们猜想", "本文猜想", "核心猜想", "不妨假设", "推测可能", "机制猜想"];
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

fn collect_protected_spans(line: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let bytes = line.as_bytes();
    let len = bytes.len();

    // Protect `$...$` / `$$...$$`, `[[...]]`, `{{...}}`, and `[...]`
    let mut i = 0usize;
    while i < len {
        if bytes[i] == b'\\' && i + 1 < len {
            i += 1 + line[i + 1..].chars().next().map_or(0, char::len_utf8);
            continue;
        }
        if bytes[i] == b'$' {
            let delim = if i + 1 < len && bytes[i + 1] == b'$' {
                2
            } else {
                1
            };
            let mut j = i + delim;
            while j < len {
                if bytes[j] == b'\\' && j + 1 < len {
                    j += 1 + line[j + 1..].chars().next().map_or(0, char::len_utf8);
                    continue;
                }
                if delim == 2 && j + 1 < len && bytes[j] == b'$' && bytes[j + 1] == b'$' {
                    spans.push((i, j + 2));
                    i = j + 2;
                    break;
                } else if delim == 1 && bytes[j] == b'$' {
                    spans.push((i, j + 1));
                    i = j + 1;
                    break;
                }
                j += 1;
            }
            if i <= j && j >= len {
                break;
            }
            continue;
        }
        if i + 1 < len
            && bytes[i] == b'['
            && bytes[i + 1] == b'['
            && let Some(rel) = line[i + 2..].find("]]")
        {
            spans.push((i, i + 2 + rel + 2));
            i = i + 2 + rel + 2;
            continue;
        }
        if i + 1 < len
            && bytes[i] == b'{'
            && bytes[i + 1] == b'{'
            && let Some(rel) = line[i + 2..].find("}}")
        {
            spans.push((i, i + 2 + rel + 2));
            i = i + 2 + rel + 2;
            continue;
        }
        if bytes[i] == b'['
            && let Some(rel) = line[i + 1..].find(']')
        {
            spans.push((i, i + 1 + rel + 1));
            i = i + 1 + rel + 1;
            continue;
        }
        i += line[i..].chars().next().map_or(1, char::len_utf8);
    }

    // Protect explicit DOIs, arXiv IDs, LaTeX cite macros, and `@citekey` tokens
    let mut protect_substr = |tok: &str| {
        if tok.is_empty() {
            return;
        }
        let mut off = 0usize;
        while let Some(pos) = line[off..].find(tok) {
            let s = off + pos;
            let e = s + tok.len();
            spans.push((s, e));
            off = e;
        }
    };
    for doi in extract_explicit_dois(line) {
        protect_substr(&doi);
    }
    for (raw_ax, _) in extract_explicit_arxiv_ids(line) {
        protect_substr(&raw_ax);
    }
    for (macro_tok, _) in extract_latex_cite_tokens(line) {
        protect_substr(&macro_tok);
    }
    for (at_tok, _) in extract_at_cite_tokens(line) {
        protect_substr(&at_tok);
    }

    spans
}

fn ends_with_non_terminal_abbrev(prefix: &str) -> bool {
    let last_word = prefix
        .split(|c: char| c.is_whitespace() || matches!(c, '(' | '[' | '{' | ',' | ';' | ':' | '"'))
        .rfind(|s| !s.is_empty())
        .unwrap_or("");
    let lower = last_word.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "al" | "e.g"
            | "eg"
            | "i.e"
            | "ie"
            | "cf"
            | "vs"
            | "fig"
            | "figs"
            | "tab"
            | "tabs"
            | "sec"
            | "secs"
            | "eq"
            | "eqs"
            | "no"
            | "vol"
            | "pp"
            | "ch"
            | "dr"
            | "prof"
            | "inc"
            | "ltd"
            | "approx"
            | "ca"
            | "resp"
            | "wrt"
            | "w.r.t"
            | "st"
    )
}

fn split_prose_into_clauses(line: &str) -> Vec<&str> {
    let spans = collect_protected_spans(line);
    let is_protected = |idx: usize| spans.iter().any(|&(s, e)| s <= idx && idx < e);
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut clauses = Vec::new();
    let mut start = 0usize;

    for (idx, ch) in line.char_indices() {
        if is_protected(idx) {
            continue;
        }
        let split_here = match ch {
            '。' | '！' | '？' | '!' | '?' | ';' | '；' => true,
            '.' => {
                let prev_b = if idx > 0 { Some(bytes[idx - 1]) } else { None };
                let next_b = if idx + 1 < len {
                    Some(bytes[idx + 1])
                } else {
                    None
                };
                let is_ellipsis = prev_b == Some(b'.') || next_b == Some(b'.');
                let is_decimal = prev_b.is_some_and(|b| b.is_ascii_digit())
                    && next_b.is_some_and(|b| b.is_ascii_digit());
                let is_inline_ident = prev_b.is_some_and(|b| b.is_ascii_lowercase())
                    && next_b.is_some_and(|b| b.is_ascii_lowercase());
                let is_page_abbrev = (prev_b == Some(b'p') || prev_b == Some(b'P'))
                    && (idx == 1 || !bytes[idx - 2].is_ascii_alphabetic())
                    && line[idx + 1..]
                        .trim_start()
                        .bytes()
                        .next()
                        .is_some_and(|b| b.is_ascii_digit());
                !is_ellipsis
                    && !is_decimal
                    && !is_inline_ident
                    && !is_page_abbrev
                    && !ends_with_non_terminal_abbrev(&line[start..idx])
            }
            _ => false,
        };
        if split_here {
            let next_start = idx + ch.len_utf8();
            let seg = &line[start..next_start];
            if !seg.trim().is_empty() {
                clauses.push(seg);
            }
            start = next_start;
        }
    }
    if start < len && !line[start..].trim().is_empty() {
        clauses.push(&line[start..]);
    }
    if clauses.is_empty() {
        clauses.push(line);
    }
    clauses
}

pub fn validate_epistemic_output(
    conn: &Connection,
    project_id: Option<&str>,
    mode: EpistemicMode,
    text: &str,
    observed_tool_texts: &[&str],
    out_lang: &str,
) -> AppResult<EpistemicValidationReport> {
    let is_zh = out_lang.to_ascii_lowercase().starts_with("zh");
    let pid_opt = project_id.map(str::trim).filter(|s| !s.is_empty());

    // 1. Collect verified DB DOIs, arXiv IDs, bibliography keys, and result_facts
    let mut db_dois: HashSet<String> = HashSet::new();
    let mut db_arxiv_ids: HashSet<String> = HashSet::new();
    {
        let mut stmt = conn.prepare(
            "SELECT doi, arxiv_id, url, pdf_url FROM paper WHERE deleted_at IS NULL",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })?;
        for r in rows {
            let (doi_opt, arxiv_opt, url_opt, pdf_url_opt) = r?;
            if let Some(raw_doi) = doi_opt {
                if let Some(norm) = normalize_doi(Some(&raw_doi)) {
                    if let Some(ax_tail) = norm.strip_prefix("10.48550/arxiv.")
                        && let Some(norm_ax) = normalize_arxiv_id(Some(ax_tail))
                    {
                        db_arxiv_ids.insert(norm_ax);
                    }
                    db_dois.insert(norm);
                }
                db_dois.insert(raw_doi.trim().to_ascii_lowercase());
            }
            if let Some(raw_ax) = arxiv_opt
                && let Some(norm_ax) = normalize_arxiv_id(Some(&raw_ax))
            {
                db_dois.insert(format!("10.48550/arxiv.{norm_ax}"));
                db_arxiv_ids.insert(norm_ax);
            }
            for u in [url_opt.as_deref(), pdf_url_opt.as_deref()] {
                if let Some(norm_ax) = extract_arxiv_id_from_url(u) {
                    db_dois.insert(format!("10.48550/arxiv.{norm_ax}"));
                    db_arxiv_ids.insert(norm_ax);
                }
            }
        }
    }

    let papers = if let Some(pid) = pid_opt {
        if let Ok(screenings) = list_screening(conn, pid, None) {
            for sc in screenings {
                if let Some(ext) = sc.external_id {
                    for doi in extract_explicit_dois(&ext) {
                        if let Some(norm) = normalize_doi(Some(&doi)) {
                            if let Some(ax_tail) = norm.strip_prefix("10.48550/arxiv.")
                                && let Some(norm_ax) = normalize_arxiv_id(Some(ax_tail))
                            {
                                db_arxiv_ids.insert(norm_ax);
                            }
                            db_dois.insert(norm);
                        }
                        db_dois.insert(doi.to_ascii_lowercase());
                    }
                    for (_, norm_ax) in extract_explicit_arxiv_ids(&ext) {
                        db_dois.insert(format!("10.48550/arxiv.{norm_ax}"));
                        db_arxiv_ids.insert(norm_ax);
                    }
                    let trimmed_ext = ext.trim();
                    if let Some(body_len) = parse_arxiv_id_body(trimmed_ext)
                        && body_len == trimmed_ext.len()
                        && let Some(norm_ax) = normalize_arxiv_id(Some(trimmed_ext))
                    {
                        db_dois.insert(format!("10.48550/arxiv.{norm_ax}"));
                        db_arxiv_ids.insert(norm_ax);
                    }
                }
            }
        }
        list_papers_unbounded(conn, Some(pid)).unwrap_or_default()
    } else {
        list_papers_unbounded(conn, None).unwrap_or_default()
    };
    let bib = build_academic_bibliography(&papers);

    let facts: Vec<ResultFact> = match pid_opt {
        Some(pid) => list_result_facts(conn, pid).unwrap_or_default(),
        None => Vec::new(),
    };
    let mut facts_by_code: HashMap<String, &ResultFact> = HashMap::new();
    let mut observed_fact_numbers: Vec<f64> = Vec::new();
    for f in &facts {
        facts_by_code.insert(f.fact_code.trim().to_ascii_uppercase(), f);
        if f.status == ResultFactStatus::Observed {
            if let Some(n) = parse_first_f64(&f.value) {
                observed_fact_numbers.push(n);
            }
            if let Some(ref unc) = f.uncertainty
                && let Some(u) = parse_first_f64(unc)
            {
                observed_fact_numbers.push(u.abs());
            }
        }
    }

    // 2. Collect identifiers observed in tool outputs during the current agent loop run
    let mut tool_dois: HashSet<String> = HashSet::new();
    let mut tool_arxiv_ids: HashSet<String> = HashSet::new();
    let mut tool_citekeys: HashSet<String> = HashSet::new();
    let mut tool_fact_codes: HashSet<String> = HashSet::new();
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
        for (_, code) in extract_fact_tokens(tool_txt) {
            tool_fact_codes.insert(code);
        }
        for (_, cid) in extract_chunk_cite_tokens(tool_txt) {
            tool_chunk_ids.insert(cid);
        }
    }

    // 3. Batch-verify any `[[cite:chunkId]]` tokens referenced in `text` against active `chunk` rows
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
        let mut binds: Vec<SqlValue> = unique.into_iter().map(SqlValue::Text).collect();
        let sql = if let Some(pid) = pid_opt {
            binds.push(SqlValue::Text(pid.to_string()));
            format!(
                "SELECT ch.id
                 FROM chunk ch
                 JOIN material m ON m.id = ch.material_id
                 WHERE ch.id IN ({placeholders})
                   AND m.deleted_at IS NULL
                   AND EXISTS (
                       SELECT 1
                       FROM paper p
                       JOIN research_project_paper rpp ON rpp.paper_id = p.id
                       JOIN research_project rp ON rp.id = rpp.project_id
                       WHERE p.material_id = m.id
                         AND p.deleted_at IS NULL
                         AND rpp.project_id = ?
                         AND rp.deleted_at IS NULL
                   )"
            )
        } else {
            format!(
                "SELECT ch.id
                 FROM chunk ch
                 JOIN material m ON m.id = ch.material_id
                 LEFT JOIN course c ON c.id = m.course_id
                 WHERE ch.id IN ({placeholders})
                   AND m.deleted_at IS NULL
                   AND (c.id IS NULL OR c.deleted_at IS NULL)"
            )
        };
        let mut stmt = conn.prepare(&sql)?;
        db_valid_chunks = stmt
            .query_map(params_from_iter(binds), |r| r.get::<_, String>(0))?
            .collect::<Result<HashSet<_>, _>>()?;
    }

    // 4. Line-by-line deterministic validation & sanitization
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
                    let is_known = db_dois.contains(&norm)
                        || db_dois.contains(&lower)
                        || tool_dois.contains(&norm)
                        || tool_dois.contains(&lower);
                    if !is_known {
                        violations.push(EpistemicViolation {
                            code: "fabricated_identifier_in_exploration".to_string(),
                            severity: LintSeverity::Error,
                            token: Some(doi.clone()),
                            raw: Some(doi.clone()),
                            line: Some(line_no),
                            message: format!(
                                "Unverified DOI '{doi}' was not observed in project records or tool outputs"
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
                    let is_known = db_arxiv_ids.contains(&norm_arxiv)
                        || tool_arxiv_ids.contains(&norm_arxiv);
                    if !is_known {
                        violations.push(EpistemicViolation {
                            code: "fabricated_identifier_in_exploration".to_string(),
                            severity: LintSeverity::Error,
                            token: Some(raw_arxiv.clone()),
                            raw: Some(raw_arxiv.clone()),
                            line: Some(line_no),
                            message: format!(
                                "Unverified arXiv identifier '{raw_arxiv}' was not observed in project records or tool outputs"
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
                            bib.resolve_key(k).is_none()
                                && !tool_citekeys.contains(k)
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
                    let is_known = bib.resolve_key(&key).is_some()
                        || tool_citekeys.contains(&key)
                        || tool_citekeys.contains(&key_lower);
                    if !is_known {
                        violations.push(EpistemicViolation {
                            code: "fabricated_identifier_in_exploration".to_string(),
                            severity: LintSeverity::Error,
                            token: Some(full_at.clone()),
                            raw: Some(full_at.clone()),
                            line: Some(line_no),
                            message: format!(
                                "Academic citation '{full_at}' references unknown key '{key}' not observed in project records or tool outputs"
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

                // (d) Fake {{fact:N###}} firewall
                for (full_fact, code) in extract_fact_tokens(&clean) {
                    if code.starts_with("PENDING") {
                        continue;
                    }
                    if !facts_by_code.contains_key(&code) && !tool_fact_codes.contains(&code) {
                        violations.push(EpistemicViolation {
                            code: "fabricated_identifier_in_exploration".to_string(),
                            severity: LintSeverity::Error,
                            token: Some(full_fact.clone()),
                            raw: Some(full_fact.clone()),
                            line: Some(line_no),
                            message: format!(
                                "Result fact '{full_fact}' does not exist in project result_fact ledger"
                            ),
                            snippet: Some(truncate_snippet(raw_line, 120)),
                        });
                        let replacement = if is_zh {
                            format!("[拦截未核实标识: fact:{code}]")
                        } else {
                            format!("[Blocked Unverified ID: fact:{code}]")
                        };
                        updated_line =
                            replace_outside_inline_code(&updated_line, &full_fact, &replacement);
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
                // (a) Strict DB resolution on DOIs
                for doi in extract_explicit_dois(&clean) {
                    let norm =
                        normalize_doi(Some(&doi)).unwrap_or_else(|| doi.to_ascii_lowercase());
                    let lower = doi.to_ascii_lowercase();
                    if !db_dois.contains(&norm) && !db_dois.contains(&lower) {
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
                    if !db_arxiv_ids.contains(&norm_arxiv) {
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
                                "Grounded chunk citation '{full_tok}' does not resolve to an active project chunk"
                            ),
                            snippet: Some(truncate_snippet(raw_line, 120)),
                        });
                    }
                }

                // (c) Strict DB resolution on \cite{key}
                for (full_macro, keys) in extract_latex_cite_tokens(&clean) {
                    for k in keys {
                        if bib.resolve_key(&k).is_none() {
                            violations.push(EpistemicViolation {
                                code: "unresolved_grounded_citation".to_string(),
                                severity: LintSeverity::Error,
                                token: Some(k.clone()),
                                raw: Some(k.clone()),
                                line: Some(line_no),
                                message: format!(
                                    "Grounded citation key '{k}' in '{full_macro}' is not linked to project papers"
                                ),
                                snippet: Some(truncate_snippet(raw_line, 120)),
                            });
                        }
                    }
                }

                // (c2) Strict DB resolution on @citekey
                for (full_at, key) in extract_at_cite_tokens(&clean) {
                    if bib.resolve_key(&key).is_none() {
                        violations.push(EpistemicViolation {
                            code: "unresolved_grounded_citation".to_string(),
                            severity: LintSeverity::Error,
                            token: Some(full_at.clone()),
                            raw: Some(full_at.clone()),
                            line: Some(line_no),
                            message: format!(
                                "Grounded citation '{full_at}' is not linked to project papers"
                            ),
                            snippet: Some(truncate_snippet(raw_line, 120)),
                        });
                    }
                }

                // (d) Strict `{{fact:N###}}` verification (`{{fact:PENDING...}}` is never silently passed as observed)
                for (full_fact, code) in extract_fact_tokens(&clean) {
                    match facts_by_code.get(&code) {
                        Some(fact) if fact.status == ResultFactStatus::Observed => {}
                        Some(fact) if fact.status == ResultFactStatus::Pending => {
                            violations.push(EpistemicViolation {
                                code: "unresolved_or_pending_fact".to_string(),
                                severity: LintSeverity::Warning,
                                token: Some(full_fact.clone()),
                                raw: Some(full_fact),
                                line: Some(line_no),
                                message: format!(
                                    "Fact '{code}' has status='pending'; mark metric as [TBD] until observed"
                                ),
                                snippet: Some(truncate_snippet(raw_line, 120)),
                            });
                        }
                        _ if code.starts_with("PENDING") => {
                            violations.push(EpistemicViolation {
                                code: "unresolved_or_pending_fact".to_string(),
                                severity: LintSeverity::Warning,
                                token: Some(full_fact.clone()),
                                raw: Some(full_fact),
                                line: Some(line_no),
                                message: format!(
                                    "Placeholder '{{{{fact:{code}}}}}' is still pending observation and is not an observed result_fact"
                                ),
                                snippet: Some(truncate_snippet(raw_line, 120)),
                            });
                        }
                        _ => {
                            violations.push(EpistemicViolation {
                                code: "unresolved_or_pending_fact".to_string(),
                                severity: LintSeverity::Error,
                                token: Some(full_fact.clone()),
                                raw: Some(full_fact),
                                line: Some(line_no),
                                message: format!(
                                    "Fact '{code}' is missing or null in project result_fact ledger"
                                ),
                                snippet: Some(truncate_snippet(raw_line, 120)),
                            });
                        }
                    }
                }

                // (e) Clause/sentence-granularity unbound empirical metric check
                let is_heading = trimmed.starts_with('#');
                if !is_heading && line_has_empirical_result_cue(&clean) {
                    for clause in split_prose_into_clauses(&clean) {
                        let clause_has_valid_lit_citation = extract_explicit_dois(clause)
                            .iter()
                            .any(|doi| {
                                let norm = normalize_doi(Some(doi))
                                    .unwrap_or_else(|| doi.to_ascii_lowercase());
                                db_dois.contains(&norm)
                                    || db_dois.contains(&doi.to_ascii_lowercase())
                            })
                            || extract_explicit_arxiv_ids(clause)
                                .iter()
                                .any(|(_, norm_ax)| db_arxiv_ids.contains(norm_ax))
                            || extract_chunk_cite_tokens(clause)
                                .iter()
                                .any(|(_, cid)| db_valid_chunks.contains(cid))
                            || extract_latex_cite_tokens(clause).iter().any(|(_, keys)| {
                                !keys.is_empty()
                                    && keys.iter().all(|k| bib.resolve_key(k).is_some())
                            })
                            || extract_at_cite_tokens(clause)
                                .iter()
                                .any(|(_, key)| bib.resolve_key(key).is_some());

                        let clause_has_valid_observed_fact =
                            extract_fact_tokens(clause).iter().any(|(_, code)| {
                                !code.starts_with("PENDING")
                                    && facts_by_code
                                        .get(code)
                                        .is_some_and(|f| f.status == ResultFactStatus::Observed)
                            });

                        if !clause_has_valid_lit_citation && !clause_has_valid_observed_fact {
                            for (raw_num, val) in extract_empirical_numbers_from_prose(clause) {
                                if !number_matches_observed_facts(val, &observed_fact_numbers) {
                                    violations.push(EpistemicViolation {
                                        code: "unbound_empirical_metric".to_string(),
                                        severity: LintSeverity::Error,
                                        token: Some(raw_num.clone()),
                                        raw: Some(raw_num.clone()),
                                        line: Some(line_no),
                                        message: format!(
                                            "Empirical metric '{raw_num}' is not bound to any observed result_fact or verified literature citation"
                                        ),
                                        snippet: Some(truncate_snippet(raw_line, 120)),
                                    });
                                }
                            }
                        }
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
    use crate::db::{now_millis, open_memory};
    use crate::research::workbench::{ResultFactUpsertInput, upsert_result_fact};

    #[test]
    fn exploration_allows_tagged_hypotheses_and_scrubs_fabricated_identifiers() {
        let conn = open_memory().unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO research_project (id, title, status, created_at, updated_at)
             VALUES ('rp_ep', 'Epistemic Test', 'active', ?1, ?1)",
            [now],
        )
        .unwrap();

        let text = "We hypothesize that gated hyperbolic routing reduces memory latency by 40%.\n\
                    Prior study (doi: 10.9999/fake-hallucinated-2026) and {{fact:N999}} support this.\n\
                    Real tool hit 10.48550/arXiv.2401.12345 is preserved.";
        let report = validate_epistemic_output(
            &conn,
            Some("rp_ep"),
            EpistemicMode::Exploration,
            text,
            &["Found paper DOI: 10.48550/arXiv.2401.12345"],
            "en-US",
        )
        .unwrap();

        assert!(!report.passed);
        assert_eq!(report.error_count, 2); // fake DOI + fake fact N999
        assert_eq!(report.info_count, 1); // auto-tagged speculative hypothesis
        assert!(report.sanitized_text.contains("[Hypothesis] We hypothesize"));
        assert!(
            report
                .sanitized_text
                .contains("[Blocked Unverified ID: 10.9999/fake-hallucinated-2026]")
        );
        assert!(
            report
                .sanitized_text
                .contains("[Blocked Unverified ID: fact:N999]")
        );
        assert!(
            report
                .sanitized_text
                .contains("10.48550/arXiv.2401.12345")
        );

        // Pure creative hypothesis with zero fabricated IDs passes cleanly!
        let clean_idea = "[待验证假设] 跨模态稀疏注意力或许可借用图谱小波滤波来抑制长上下文噪声。";
        let ok_rep = validate_epistemic_output(
            &conn,
            Some("rp_ep"),
            EpistemicMode::Exploration,
            clean_idea,
            &[],
            "zh-CN",
        )
        .unwrap();
        assert!(ok_rep.passed);
        assert_eq!(ok_rep.error_count, 0);
    }

    #[test]
    fn grounded_mode_flags_unbound_metrics_and_passes_fact_bound_claims() {
        let conn = open_memory().unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO research_project (id, title, status, created_at, updated_at)
             VALUES ('rp_gr', 'Grounded Test', 'active', ?1, ?1)",
            [now],
        )
        .unwrap();

        upsert_result_fact(
            &conn,
            ResultFactUpsertInput {
                project_id: "rp_gr".to_string(),
                fact_code: Some("N001".to_string()),
                metric: "Accuracy".to_string(),
                value: "94.2".to_string(),
                unit: Some("%".to_string()),
                status: Some(ResultFactStatus::Observed),
                ..Default::default()
            },
        )
        .unwrap();

        let bad_text = "Our method achieves 98.7% accuracy and outperforms all baselines.";
        let bad_rep = validate_epistemic_output(
            &conn,
            Some("rp_gr"),
            EpistemicMode::Grounded,
            bad_text,
            &[],
            "en-US",
        )
        .unwrap();
        assert!(!bad_rep.passed);
        assert!(
            bad_rep
                .violations
                .iter()
                .any(|v| v.code == "unbound_empirical_metric")
        );

        let good_text =
            "Our method achieves {{fact:N001}} (94.2%) accuracy, while ablation B2 remains [TBD].";
        let good_rep = validate_epistemic_output(
            &conn,
            Some("rp_gr"),
            EpistemicMode::Grounded,
            good_text,
            &[],
            "en-US",
        )
        .unwrap();
        assert!(good_rep.passed, "violations={:?}", good_rep.violations);
    }

    #[test]
    fn exploration_bullet_hypothesis_badge_preserves_prior_sanitization_and_blocks_arxiv_at_cite() {
        let conn = open_memory().unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO research_project (id, title, status, created_at, updated_at)
             VALUES ('rp_bul', 'Bullet Sanitization Test', 'active', ?1, ?1)",
            [now],
        )
        .unwrap();

        let text = "  - We hypothesize that 10.9999/fake-bullet, arXiv:2599.12345, [[cite:fake_chunk]], @hallucinated2026key, and {{fact:N404}} hold (`foo@bar.com` and alice@stanford.edu stay untouched).";
        let report = validate_epistemic_output(
            &conn,
            Some("rp_bul"),
            EpistemicMode::Exploration,
            text,
            &[],
            "en-US",
        )
        .unwrap();

        assert!(!report.passed);
        assert_eq!(report.error_count, 5);
        assert!(
            report
                .sanitized_text
                .starts_with("  - [Hypothesis] We hypothesize that ")
        );
        assert!(!report.sanitized_text.contains("10.9999/fake-bullet] ") && !report.sanitized_text.contains("that 10.9999/fake-bullet"));
        assert!(
            report
                .sanitized_text
                .contains("[Blocked Unverified ID: 10.9999/fake-bullet]")
        );
        assert!(
            report
                .sanitized_text
                .contains("[Blocked Unverified ID: arXiv:2599.12345]")
        );
        assert!(
            report
                .sanitized_text
                .contains("[Blocked Unverified ID: fake_chunk]")
        );
        assert!(
            report
                .sanitized_text
                .contains("[Blocked Unverified ID: @hallucinated2026key]")
        );
        assert!(
            report
                .sanitized_text
                .contains("[Blocked Unverified ID: fact:N404]")
        );
        assert!(report.sanitized_text.contains("`foo@bar.com`"));
        assert!(report.sanitized_text.contains("alice@stanford.edu"));
    }

    #[test]
    fn grounded_mode_enforces_project_chunk_isolation_pending_facts_and_clause_granularity() {
        use crate::research::library::{
            RESEARCH_LIBRARY_COURSE_ID, ensure_research_library_course, research_paper_create,
            research_paper_link_material,
        };
        use crate::research::types::{PaperCreateInput, ProjectPaperRole};

        let conn = open_memory().unwrap();
        let now = now_millis();
        ensure_research_library_course(&conn).unwrap();
        for (pid, deleted) in [("rp_a", None), ("rp_b", None), ("rp_del", Some(now))] {
            conn.execute(
                "INSERT INTO research_project (id, title, status, created_at, updated_at, deleted_at)
                 VALUES (?1, ?1, 'active', ?2, ?2, ?3)",
                rusqlite::params![pid, now, deleted],
            )
            .unwrap();
        }

        // Seed material + chunk linked ONLY to rp_a (and rp_del), NOT rp_b
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('mat_a', ?1, 'pdf', 'Paper A', '/tmp/a.pdf', 'sha_a', 1, 'ready', ?2, ?2)",
            rusqlite::params![RESEARCH_LIBRARY_COURSE_ID, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('sec_a', 'mat_a', NULL, 0, 1, 'Intro', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, token_count)
             VALUES ('chk_a', 'sec_a', 'mat_a', 0, 'Baseline accuracy is 80.0%', 1, 1, 10)",
            [],
        )
        .unwrap();

        let paper_a = research_paper_create(
            &conn,
            PaperCreateInput {
                project_id: Some("rp_a".to_string()),
                role: Some(ProjectPaperRole::Core),
                title: "Attention Is All You Need".to_string(),
                authors: Some(vec!["Ashish Vaswani".to_string()]),
                year: Some(2017),
                arxiv_id: Some("1706.03762".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        research_paper_link_material(&conn, &paper_a.id, "mat_a").unwrap();
        conn.execute(
            "INSERT INTO research_project_paper (project_id, paper_id, role, added_at)
             VALUES ('rp_del', ?1, 'core', ?2)",
            rusqlite::params![paper_a.id, now],
        )
        .unwrap();

        // 1. Cross-project chunk citation in rp_b & soft-deleted rp_del must fail
        let cross_rep = validate_epistemic_output(
            &conn,
            Some("rp_b"),
            EpistemicMode::Grounded,
            "Prior study [[cite:chk_a|p.1]] and @vaswani2017attention and arXiv:2599.00001.",
            &[],
            "en-US",
        )
        .unwrap();
        assert!(!cross_rep.passed);
        assert_eq!(cross_rep.error_count, 3);

        let del_rep = validate_epistemic_output(
            &conn,
            Some("rp_del"),
            EpistemicMode::Grounded,
            "Soft-deleted project chunk [[cite:chk_a|p.1]] must not resolve.",
            &[],
            "en-US",
        )
        .unwrap();
        assert!(!del_rep.passed);

        // 2. Same-project valid chunk in clause 1 MUST NOT exempt fabricated metric in clause 2;
        //    and {{fact:PENDING_X}} must emit unresolved_or_pending_fact warning and not mask numbers.
        let mixed_clauses = "Baseline [[cite:chk_a|p.1]] (@vaswani2017attention, arXiv:1706.03762) reaches 80.0% accuracy; however, our model achieves 99.3% accuracy {{fact:PENDING_ACC}}.";
        let clause_rep = validate_epistemic_output(
            &conn,
            Some("rp_a"),
            EpistemicMode::Grounded,
            mixed_clauses,
            &[],
            "en-US",
        )
        .unwrap();
        assert!(!clause_rep.passed);
        assert!(
            clause_rep
                .violations
                .iter()
                .any(|v| v.code == "unbound_empirical_metric"
                    && v.token.as_deref() == Some("99.3%")),
            "expected 99.3% unbound error, got: {:?}",
            clause_rep.violations
        );
        assert!(
            clause_rep
                .violations
                .iter()
                .any(|v| v.code == "unresolved_or_pending_fact"
                    && v.token.as_deref() == Some("{{fact:PENDING_ACC}}")),
            "expected PENDING fact violation, got: {:?}",
            clause_rep.violations
        );
    }
}
