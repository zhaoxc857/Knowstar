use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::research::bibtex::{AcademicBibliography, build_academic_bibliography};
use crate::research::library::list_papers_unbounded;
use crate::research::workbench::{
    ManuscriptSection, ResultFact, ResultFactStatus, get_charter, list_manuscript_sections,
    list_result_facts,
};

pub use crate::epistemic::LintSeverity;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LintIssue {
    pub severity: LintSeverity,
    pub code: String,
    pub section_id: Option<String>,
    pub section_title: Option<String>,
    pub line: Option<usize>,
    pub message: String,
    pub snippet: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ManuscriptLintReport {
    pub project_id: String,
    pub target_venue: String,
    pub section_count: usize,
    pub error_count: usize,
    pub warning_count: usize,
    pub info_count: usize,
    pub issues: Vec<LintIssue>,
}

/// Pure-Rust, zero-LLM deterministic manuscript linter suite:
/// 1. Broken citations (`[[cite:<chunkId>|p.<N>]]`, `\cite{key}`, `@citekey`)
/// 2. Unbound numeric literals in empirical/results prose
/// 3. Table-vs-prose & `{{fact:N###}}` value drift / missing / pending facts
/// 4. Undefined acronyms & glossary drift
/// 5. CS top-venue checklist guard (`neurips | iclr | acl | ieee`)
pub fn run_manuscript_linters(
    conn: &Connection,
    project_id: &str,
) -> AppResult<ManuscriptLintReport> {
    let pid = project_id.trim();
    if pid.is_empty() {
        return Err(AppError::invalid_input("projectId cannot be empty"));
    }
    let project_exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM research_project WHERE id = ?1 AND deleted_at IS NULL)",
            [pid],
            |r| r.get::<_, i64>(0),
        )
        .map(|v| v != 0)?;
    if !project_exists {
        return Err(AppError::research_project_not_found(pid));
    }

    let charter = get_charter(conn, pid)?;
    let target_venue = charter
        .as_ref()
        .map(|c| c.target_venue.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "neurips".to_string());

    let sections = list_manuscript_sections(conn, pid)?;
    let facts = list_result_facts(conn, pid)?;
    let papers = list_papers_unbounded(conn, Some(pid))?;
    let bib = build_academic_bibliography(&papers);

    let mut issues: Vec<LintIssue> = Vec::new();

    check_broken_citations(conn, &sections, &bib, &mut issues)?;
    check_fact_bindings_and_table_drift(&sections, &facts, &mut issues);
    check_unbound_numeric_literals(&sections, &facts, &mut issues);
    check_undefined_acronyms(&sections, &mut issues);
    check_venue_checklist(&target_venue, &sections, &mut issues);

    let error_count = issues
        .iter()
        .filter(|i| i.severity == LintSeverity::Error)
        .count();
    let warning_count = issues
        .iter()
        .filter(|i| i.severity == LintSeverity::Warning)
        .count();
    let info_count = issues
        .iter()
        .filter(|i| i.severity == LintSeverity::Info)
        .count();

    Ok(ManuscriptLintReport {
        project_id: pid.to_string(),
        target_venue,
        section_count: sections.len(),
        error_count,
        warning_count,
        info_count,
        issues,
    })
}

// ============================================================================
// Markdown Line Helpers (Code Fence, Inline Code, Math Stripping)
// ============================================================================

struct ProseLine<'a> {
    line_no: usize,
    raw: &'a str,
    without_inline_code: String,
    is_table_row: bool,
    is_heading: bool,
}

fn iter_non_code_lines(md: &str) -> Vec<ProseLine<'_>> {
    let mut out = Vec::new();
    let mut in_fence = false;
    let mut fence_char = '`';
    let mut fence_len = 0usize;

    for (idx, line) in md.lines().enumerate() {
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
        let is_heading = trimmed.starts_with('#');
        let is_table_row = trimmed.starts_with('|') && trimmed.matches('|').count() >= 2;
        out.push(ProseLine {
            line_no: idx + 1,
            raw: line,
            without_inline_code: strip_inline_code(line),
            is_table_row,
            is_heading,
        });
    }
    out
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
            let start_content = i + ticks;
            let mut j = start_content;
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
                    continue;
                }
                j += 1;
            }
            if let Some(end_idx) = found_end {
                out.push(' ');
                i = end_idx;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn strip_math_segments(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() && bytes[i + 1] == b'$' {
            out.push_str("\\$");
            i += 2;
            continue;
        }
        if bytes[i] == b'$' {
            let delim_len = if i + 1 < bytes.len() && bytes[i + 1] == b'$' {
                2
            } else {
                1
            };
            let mut j = i + delim_len;
            let mut closed = None;
            while j < bytes.len() {
                if bytes[j] == b'\\' && j + 1 < bytes.len() {
                    j += 2;
                    continue;
                }
                if delim_len == 2 && j + 1 < bytes.len() && bytes[j] == b'$' && bytes[j + 1] == b'$'
                {
                    closed = Some(j + 2);
                    break;
                } else if delim_len == 1 && bytes[j] == b'$' {
                    closed = Some(j + 1);
                    break;
                }
                j += 1;
            }
            if let Some(end_pos) = closed {
                out.push(' ');
                i = end_pos;
                continue;
            }
        }
        let ch = line[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn truncate_snippet(raw: &str, max_chars: usize) -> String {
    let t = raw.trim();
    if t.chars().count() <= max_chars {
        t.to_string()
    } else {
        let s: String = t.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{s}…")
    }
}

// ============================================================================
// Check 1: Broken Citations (`[[cite:<chunkId>|p.<N>]]`, `\cite{}`, `@citekey`)
// ============================================================================

fn extract_chunk_citations(line: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut rest = line;
    while let Some(pos) = rest.find("[[cite:") {
        let after = &rest[pos + 7..];
        let Some(end) = after.find("]]") else {
            break;
        };
        let inner = &after[..end];
        let chunk_id = inner.split('|').next().unwrap_or("").trim();
        if !chunk_id.is_empty() {
            ids.push(chunk_id.to_string());
        }
        rest = &after[end + 2..];
    }
    ids
}

fn extract_latex_citations(line: &str) -> Vec<String> {
    const CMDS: &[&str] = &[
        "\\citep",
        "\\citet",
        "\\citealt",
        "\\citealp",
        "\\citeauthor",
        "\\citeyear",
        "\\autocite",
        "\\textcite",
        "\\cite",
    ];
    let mut keys = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            let tail = &line[i..];
            let matched = CMDS.iter().copied().find(|cmd| {
                if let Some(after) = tail.strip_prefix(cmd) {
                    after
                        .chars()
                        .next()
                        .is_some_and(|c| matches!(c, '{' | '[' | '*' | ' '))
                } else {
                    false
                }
            });
            if let Some(cmd) = matched {
                let mut pos = i + cmd.len();
                if pos < bytes.len() && bytes[pos] == b'*' {
                    pos += 1;
                }
                // Skip optional `[...]` arguments (at most 2, e.g. \citep[see][p. 4]{key})
                for _ in 0..2 {
                    while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
                        pos += 1;
                    }
                    if pos < bytes.len() && bytes[pos] == b'[' {
                        if let Some(rel_end) = line[pos + 1..].find(']') {
                            pos = pos + 1 + rel_end + 1;
                        } else {
                            break;
                        }
                    } else {
                        break;
                    }
                }
                while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
                    pos += 1;
                }
                if pos < bytes.len()
                    && bytes[pos] == b'{'
                    && let Some(rel_end) = line[pos + 1..].find('}')
                {
                    let inner = &line[pos + 1..pos + 1 + rel_end];
                    for raw_key in inner.split(',') {
                        let k = raw_key.trim();
                        if !k.is_empty() {
                            keys.push(k.to_string());
                        }
                    }
                    i = pos + 1 + rel_end + 1;
                    continue;
                }
            }
        }
        i += line[i..].chars().next().map_or(1, char::len_utf8);
    }
    keys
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

fn looks_like_academic_citekey(token: &str) -> bool {
    if is_pandoc_crossref_key(token) {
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
    // Academic citekeys almost always contain a 4-digit year (19xx/20xx) or digits after author prefix
    let bytes = token.as_bytes();
    for w in bytes.windows(4) {
        if w.iter().all(u8::is_ascii_digit)
            && ((w[0] == b'1' && w[1] == b'9') || (w[0] == b'2' && w[1] == b'0'))
        {
            return true;
        }
    }
    // Also catch short author+2digit year keys like `Vaswani17` or `He16`
    let has_alpha = token.chars().any(|c| c.is_ascii_alphabetic());
    let digit_count = token.chars().filter(|c| c.is_ascii_digit()).count();
    has_alpha && digit_count >= 2 && !token.contains('.')
}

fn extract_at_citations(line: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let bytes = line.as_bytes();
    let mut bracket_depth = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'[' => bracket_depth += 1,
            b']' => bracket_depth = bracket_depth.saturating_sub(1),
            b'@' => {
                // Reject email addresses (`foo@bar.com`) and escaped `\@`
                let prev_char = if i > 0 {
                    line[..i].chars().next_back()
                } else {
                    None
                };
                let boundary_ok = match prev_char {
                    None => true,
                    Some(c) => {
                        !c.is_ascii_alphanumeric()
                            && !matches!(c, '.' | '_' | '%' | '+' | '-' | '\\')
                    }
                };
                if boundary_ok && let Some(ident) = scan_citekey_ident(&line[i + 1..]) {
                    let in_pandoc_bracket = bracket_depth > 0
                        && matches!(prev_char, Some('[' | ';' | ' ' | '\t' | ','));
                    let is_valid_candidate = !is_pandoc_crossref_key(ident)
                        && (in_pandoc_bracket || looks_like_academic_citekey(ident));
                    if is_valid_candidate {
                        keys.push(ident.to_string());
                        i += 1 + ident.len();
                        continue;
                    }
                }
            }
            _ => {}
        }
        i += line[i..].chars().next().map_or(1, char::len_utf8);
    }
    keys
}

fn check_broken_citations(
    conn: &Connection,
    sections: &[ManuscriptSection],
    bib: &AcademicBibliography,
    issues: &mut Vec<LintIssue>,
) -> AppResult<()> {
    // First pass: collect all referenced chunk IDs for a single batch SQL lookup
    let mut referenced_chunks: HashSet<String> = HashSet::new();
    let mut chunk_occurrences: Vec<(&ManuscriptSection, usize, String, String)> = Vec::new();

    for sec in sections {
        for pl in iter_non_code_lines(&sec.draft_md) {
            let line = &pl.without_inline_code;
            for cid in extract_chunk_citations(line) {
                referenced_chunks.insert(cid.clone());
                chunk_occurrences.push((sec, pl.line_no, cid, truncate_snippet(pl.raw, 120)));
            }

            // Check LaTeX & Pandoc `@citekey` citations against linked project papers
            let mut bib_keys = extract_latex_citations(line);
            bib_keys.extend(extract_at_citations(line));
            for key in bib_keys {
                if bib.resolve_key(&key).is_none() {
                    issues.push(LintIssue {
                        severity: LintSeverity::Error,
                        code: "broken_bib_citation".to_string(),
                        section_id: Some(sec.id.clone()),
                        section_title: Some(sec.title.clone()),
                        line: Some(pl.line_no),
                        message: format!(
                            "Citation key '{key}' does not match any paper linked to this research project"
                        ),
                        snippet: Some(truncate_snippet(pl.raw, 120)),
                    });
                }
            }
        }
    }

    if !referenced_chunks.is_empty() {
        let mut unique_chunks: Vec<String> = referenced_chunks.into_iter().collect();
        unique_chunks.sort_unstable();
        unique_chunks.dedup();
        let mut valid_chunks: HashSet<String> = HashSet::with_capacity(unique_chunks.len());
        for batch in unique_chunks.chunks(200) {
            let placeholders = vec!["?"; batch.len()].join(", ");
            let bind: Vec<SqlValue> = batch.iter().cloned().map(SqlValue::Text).collect();
            let sql = format!(
                "SELECT ch.id
                 FROM chunk ch
                 JOIN material m ON m.id = ch.material_id
                 WHERE ch.id IN ({placeholders}) AND m.deleted_at IS NULL"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(bind), |r| r.get::<_, String>(0))?;
            for r in rows {
                valid_chunks.insert(r?);
            }
        }

        for (sec, line_no, cid, snippet) in chunk_occurrences {
            if !valid_chunks.contains(&cid) {
                issues.push(LintIssue {
                    severity: LintSeverity::Error,
                    code: "broken_chunk_citation".to_string(),
                    section_id: Some(sec.id.clone()),
                    section_title: Some(sec.title.clone()),
                    line: Some(line_no),
                    message: format!(
                        "Chunk citation '[[cite:{cid}]]' references a missing or deleted chunk"
                    ),
                    snippet: Some(snippet),
                });
            }
        }
    }

    Ok(())
}

// ============================================================================
// Numeric Parsing Helpers (Shared by Check 2 & Check 3)
// ============================================================================

#[derive(Debug, Clone)]
struct ExtractedNumber {
    raw: String,
    value: f64,
    start: usize,
    end: usize,
    is_percent: bool,
    has_decimal: bool,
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
    let tok = &raw[s..end];
    tok.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn extract_fact_markers(line: &str) -> Vec<(String, usize, usize)> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    while let Some(rel) = line[offset..].find("{{fact:") {
        let start = offset + rel;
        let after = &line[start + 7..];
        let Some(end_rel) = after.find("}}") else {
            break;
        };
        let code = after[..end_rel].trim().to_string();
        let end = start + 7 + end_rel + 2;
        if !code.is_empty() {
            out.push((code, start, end));
        }
        offset = end;
    }
    out
}

fn extract_candidate_numbers(line: &str) -> Vec<ExtractedNumber> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        let is_sign = (bytes[i] == b'+' || bytes[i] == b'-')
            && i + 1 < len
            && bytes[i + 1].is_ascii_digit();
        let is_digit = bytes[i].is_ascii_digit();
        if !is_sign && !is_digit {
            i += 1;
            continue;
        }

        // Check left boundary: don't match digits glued inside words/identifiers (e.g. `N001`, `v2.1`, `GPT-4.0`, `Llama-3.1`)
        if i > 0 {
            let prev = bytes[i - 1];
            if prev.is_ascii_alphanumeric() || matches!(prev, b'_' | b'/' | b':') {
                i += 1;
                continue;
            }
            // Model names like `GPT-4.0` or `Llama-3.1` have `<letter>-<digit>`
            if prev == b'-' && i >= 2 && bytes[i - 2].is_ascii_alphabetic() {
                i += 1;
                continue;
            }
        }

        let start = i;
        let has_sign = is_sign;
        if has_sign {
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
        // Skip semver strings like `3.10.2`
        if dot_count > 1 {
            continue;
        }
        let num_end = i;
        // Skip scientific notation hyperparameters like `1e-4`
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

        // Reject if immediately followed by letter/underscore (e.g. `2x`, `16GB`, `32B`, `4k`) unless `%`
        if !is_percent && end < len && (bytes[end].is_ascii_alphabetic() || bytes[end] == b'_') {
            continue;
        }

        let raw_num = &line[start..num_end];
        let Ok(val) = raw_num.parse::<f64>() else {
            continue;
        };
        if !val.is_finite() {
            continue;
        }

        let has_decimal = dot_count == 1;
        let is_signed_delta = has_sign && (has_decimal || is_percent);

        // Keep percentages, decimals, or signed deltas (ignore plain integers like "3 datasets" or "2024")
        if is_percent || has_decimal || is_signed_delta {
            out.push(ExtractedNumber {
                raw: line[start..end].to_string(),
                value: val,
                start,
                end,
                is_percent,
                has_decimal,
            });
        }
    }

    out
}

fn is_ignorable_number_context(line: &str, num: &ExtractedNumber) -> bool {
    // Ignore calendar years 1900..=2099
    if !num.is_percent && !num.has_decimal && (1900.0..=2099.0).contains(&num.value) {
        return true;
    }

    let prefix = line[..num.start].trim_end();
    let prefix_lower = prefix.to_ascii_lowercase();

    // Ignore structural document/version references before the number
    let last_token = prefix_lower
        .split(|c: char| c.is_whitespace() || matches!(c, '(' | '[' | ',' | ';' | ':'))
        .rfind(|s| !s.is_empty())
        .unwrap_or("");
    if matches!(
        last_token,
        "section"
            | "sec."
            | "sec"
            | "§"
            | "figure"
            | "fig."
            | "fig"
            | "table"
            | "tab."
            | "tab"
            | "equation"
            | "eq."
            | "eq"
            | "algorithm"
            | "alg."
            | "alg"
            | "appendix"
            | "app."
            | "chapter"
            | "theorem"
            | "lemma"
            | "proposition"
            | "definition"
            | "step"
            | "version"
            | "ver."
            | "python"
            | "cuda"
            | "pytorch"
            | "rust"
            | "p."
            | "pp."
    ) {
        return true;
    }

    // Ignore p-value statistical thresholds like `p < 0.05`, `p <= 0.01`, `p < 0.001`
    if (prefix_lower.ends_with("p <")
        || prefix_lower.ends_with("p <=")
        || prefix_lower.ends_with("p<")
        || prefix_lower.ends_with("p<="))
        && (num.value <= 0.10)
    {
        return true;
    }

    // Ignore explicit hyperparameter assignments (`lr = 0.001`, `dropout = 0.1`, `temperature = 0.7`, etc.)
    if let Some(before_eq) = prefix_lower.strip_suffix('=').map(str::trim_end) {
        let var = before_eq
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .rfind(|s| !s.is_empty())
            .unwrap_or("");
        if matches!(
            var,
            "lr" | "learning_rate"
                | "alpha"
                | "beta"
                | "beta1"
                | "beta2"
                | "gamma"
                | "lambda"
                | "tau"
                | "temperature"
                | "temp"
                | "dropout"
                | "weight_decay"
                | "eps"
                | "epsilon"
                | "top_p"
                | "top_k"
                | "momentum"
                | "clip"
                | "warmup"
        ) {
            return true;
        }
    }

    // Ignore numbers inside Markdown URLs `](https://...)` or `http://...`
    if let Some(http_idx) = prefix_lower.rfind("http")
        && !prefix_lower[http_idx..].contains(char::is_whitespace)
    {
        return true;
    }

    // Ignore numbers inside `[[cite:...]]`, `\cite{...}`, `[@...]`, or `{{fact:...}}`
    if let Some(open) = prefix.rfind("[[cite:")
        && !prefix[open..].contains("]]")
    {
        return true;
    }
    if let Some(open) = prefix.rfind("{{fact:")
        && !prefix[open..].contains("}}")
    {
        return true;
    }

    false
}

fn numbers_match(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-4 || ((a * 100.0) - b).abs() <= 1e-3 || (a - (b * 100.0)).abs() <= 1e-3
}

// ============================================================================
// Check 3: Table-vs-Prose & `{{fact:N###}}` Fact-Value Drift
// ============================================================================

fn split_md_table_cells(line: &str) -> Vec<&str> {
    let trimmed = line.trim();
    let inner = trimmed
        .strip_prefix('|')
        .unwrap_or(trimmed)
        .strip_suffix('|')
        .unwrap_or(trimmed);
    inner.split('|').map(str::trim).collect()
}

fn is_md_table_separator(line: &str) -> bool {
    let cells = split_md_table_cells(line);
    !cells.is_empty()
        && cells.iter().all(|c| {
            let t = c.trim();
            !t.is_empty() && t.chars().all(|ch| matches!(ch, '-' | ':' | ' '))
        })
}

fn check_fact_bindings_and_table_drift(
    sections: &[ManuscriptSection],
    facts: &[ResultFact],
    issues: &mut Vec<LintIssue>,
) {
    let fact_map: HashMap<String, &ResultFact> = facts
        .iter()
        .map(|f| (f.fact_code.trim().to_ascii_uppercase(), f))
        .collect();

    // Track explicit numeric values paired with each fact_code in tables vs prose
    let mut table_values_by_fact: HashMap<String, Vec<(f64, String, usize, String)>> =
        HashMap::new();
    let mut prose_values_by_fact: HashMap<String, Vec<(f64, String, usize, String)>> =
        HashMap::new();

    for sec in sections {
        let lines = iter_non_code_lines(&sec.draft_md);

        // 3A. Check every `{{fact:N###}}` marker
        for pl in &lines {
            let line = &pl.without_inline_code;
            let markers = extract_fact_markers(line);
            if markers.is_empty() {
                continue;
            }
            let candidates = extract_candidate_numbers(line);

            for (raw_code, m_start, m_end) in markers {
                let norm_code = raw_code.trim().to_ascii_uppercase();
                let Some(&fact) = fact_map.get(&norm_code) else {
                    issues.push(LintIssue {
                        severity: LintSeverity::Error,
                        code: "missing_result_fact".to_string(),
                        section_id: Some(sec.id.clone()),
                        section_title: Some(sec.title.clone()),
                        line: Some(pl.line_no),
                        message: format!(
                            "Fact marker '{{{{fact:{raw_code}}}}}' does not exist in project result_fact ledger"
                        ),
                        snippet: Some(truncate_snippet(pl.raw, 120)),
                    });
                    continue;
                };

                match fact.status {
                    ResultFactStatus::Pending => {
                        issues.push(LintIssue {
                            severity: LintSeverity::Warning,
                            code: "pending_result_fact".to_string(),
                            section_id: Some(sec.id.clone()),
                            section_title: Some(sec.title.clone()),
                            line: Some(pl.line_no),
                            message: format!(
                                "Fact '{{{{fact:{raw_code}}}}}' ({}) is still marked 'pending'",
                                fact.metric
                            ),
                            snippet: Some(truncate_snippet(pl.raw, 120)),
                        });
                    }
                    ResultFactStatus::Null => {
                        issues.push(LintIssue {
                            severity: LintSeverity::Warning,
                            code: "null_result_fact".to_string(),
                            section_id: Some(sec.id.clone()),
                            section_title: Some(sec.title.clone()),
                            line: Some(pl.line_no),
                            message: format!(
                                "Fact '{{{{fact:{raw_code}}}}}' ({}) has status 'null' (missing observation)",
                                fact.metric
                            ),
                            snippet: Some(truncate_snippet(pl.raw, 120)),
                        });
                    }
                    ResultFactStatus::Observed => {
                        let canonical_val = parse_first_f64(&fact.value);
                        let canonical_unc = fact.uncertainty.as_deref().and_then(parse_first_f64);

                        // Find any numeric literal immediately adjacent (within 16 chars before or after,
                        // staying within the same Markdown table cell if in a table)
                        let adjacent_num = candidates.iter().find(|n| {
                            if is_ignorable_number_context(line, n) {
                                return false;
                            }
                            let close_before = n.end <= m_start
                                && m_start - n.end <= 16
                                && !line[n.end..m_start].contains('|');
                            let close_after = n.start >= m_end
                                && n.start - m_end <= 16
                                && !line[m_end..n.start].contains('|');
                            close_before || close_after
                        });

                        if let Some(adj) = adjacent_num {
                            if pl.is_table_row {
                                table_values_by_fact.entry(norm_code.clone()).or_default().push((
                                    adj.value,
                                    sec.id.clone(),
                                    pl.line_no,
                                    adj.raw.clone(),
                                ));
                            } else {
                                prose_values_by_fact.entry(norm_code.clone()).or_default().push((
                                    adj.value,
                                    sec.id.clone(),
                                    pl.line_no,
                                    adj.raw.clone(),
                                ));
                            }

                            if let Some(canon) = canonical_val {
                                let matches_canon = numbers_match(adj.value, canon);
                                let matches_unc = canonical_unc
                                    .is_some_and(|u| (adj.value - u).abs() <= 1e-4);
                                if !matches_canon && !matches_unc {
                                    issues.push(LintIssue {
                                        severity: LintSeverity::Error,
                                        code: "fact_value_drift".to_string(),
                                        section_id: Some(sec.id.clone()),
                                        section_title: Some(sec.title.clone()),
                                        line: Some(pl.line_no),
                                        message: format!(
                                            "Numeric literal '{}' next to '{{{{fact:{raw_code}}}}}' conflicts with verified result_fact value '{}' ({})",
                                            adj.raw, fact.value, fact.metric
                                        ),
                                        snippet: Some(truncate_snippet(pl.raw, 120)),
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }

        // 3B. Check Markdown tables without `{{fact:...}}` markers against verified `(condition, metric)` facts
        let mut idx = 0usize;
        while idx + 2 < lines.len() {
            if lines[idx].is_table_row
                && lines[idx + 1].is_table_row
                && is_md_table_separator(&lines[idx + 1].without_inline_code)
            {
                let headers = split_md_table_cells(&lines[idx].without_inline_code);
                let mut row_i = idx + 2;
                while row_i < lines.len() && lines[row_i].is_table_row {
                    let row_line = &lines[row_i];
                    let cells = split_md_table_cells(&row_line.without_inline_code);
                    if let Some(&row_label) = cells.first() {
                        let row_label_l = row_label.to_ascii_lowercase();
                        for (col_idx, cell) in cells.iter().enumerate().skip(1) {
                            if cell.contains("{{fact:") {
                                continue;
                            }
                            let Some(&col_header) = headers.get(col_idx) else {
                                continue;
                            };
                            let col_l = col_header.to_ascii_lowercase();
                            let Some(cell_val) = parse_first_f64(cell) else {
                                continue;
                            };

                            // Find observed facts matching both metric header AND row condition
                            let matching_facts: Vec<&ResultFact> = facts
                                .iter()
                                .filter(|f| {
                                    f.status == ResultFactStatus::Observed
                                        && f.metric.eq_ignore_ascii_case(col_l.trim())
                                        && f.condition.as_deref().is_some_and(|c| {
                                            let cl = c.to_ascii_lowercase();
                                            cl == row_label_l
                                                || cl.contains(&format!("={row_label_l}"))
                                        })
                                })
                                .collect();
                            if !matching_facts.is_empty()
                                && !matching_facts.iter().any(|f| {
                                    parse_first_f64(&f.value)
                                        .is_some_and(|fv| numbers_match(cell_val, fv))
                                })
                            {
                                let expected = &matching_facts[0];
                                issues.push(LintIssue {
                                    severity: LintSeverity::Error,
                                    code: "table_prose_drift".to_string(),
                                    section_id: Some(sec.id.clone()),
                                    section_title: Some(sec.title.clone()),
                                    line: Some(row_line.line_no),
                                    message: format!(
                                        "Table cell '{cell}' for ({row_label}, {col_header}) conflicts with verified result_fact {} = '{}'",
                                        expected.fact_code, expected.value
                                    ),
                                    snippet: Some(truncate_snippet(row_line.raw, 120)),
                                });
                            }
                        }
                    }
                    row_i += 1;
                }
                idx = row_i;
                continue;
            }
            idx += 1;
        }
    }

    // 3C. Cross-check table vs prose for the same fact_code
    let section_titles: HashMap<&str, &str> = sections
        .iter()
        .map(|s| (s.id.as_str(), s.title.as_str()))
        .collect();
    for (code, t_vals) in &table_values_by_fact {
        if let Some(p_vals) = prose_values_by_fact.get(code) {
            for (tv, _t_sec, _t_line, t_raw) in t_vals {
                for (pv, p_sec, p_line, p_raw) in p_vals {
                    if !numbers_match(*tv, *pv) {
                        issues.push(LintIssue {
                            severity: LintSeverity::Error,
                            code: "table_prose_drift".to_string(),
                            section_id: Some(p_sec.clone()),
                            section_title: section_titles
                                .get(p_sec.as_str())
                                .map(|s| (*s).to_string()),
                            line: Some(*p_line),
                            message: format!(
                                "Prose value '{p_raw}' for '{{{{fact:{code}}}}}' conflicts with table value '{t_raw}'"
                            ),
                            snippet: None,
                        });
                    }
                }
            }
        }
    }
}

// ============================================================================
// Check 2: Unbound Numeric Literals
// ============================================================================

fn is_empirical_section(sec: &ManuscriptSection) -> bool {
    let hay = format!(
        "{} {}",
        sec.slug.to_ascii_lowercase(),
        sec.title.to_ascii_lowercase()
    );
    [
        "abstract",
        "result",
        "eval",
        "experiment",
        "ablation",
        "benchmark",
        "finding",
        "performance",
        "conclusion",
        "discussion",
        "summary",
        "intro",
        "overview",
        "摘要",
        "实验",
        "结果",
        "评估",
        "消融",
        "结论",
        "引言",
    ]
    .iter()
    .any(|kw| hay.contains(kw))
}

fn is_non_empirical_excluded_section(sec: &ManuscriptSection) -> bool {
    let hay = format!(
        "{} {}",
        sec.slug.to_ascii_lowercase(),
        sec.title.to_ascii_lowercase()
    );
    [
        "reference",
        "bibliograph",
        "acknowledg",
        "ethic",
        "broader",
        "checklist",
        "license",
        "参考文献",
    ]
    .iter()
    .any(|kw| hay.contains(kw))
}

fn check_unbound_numeric_literals(
    sections: &[ManuscriptSection],
    facts: &[ResultFact],
    issues: &mut Vec<LintIssue>,
) {
    let has_any_empirical = sections.iter().any(is_empirical_section);

    // Collect all verified (observed) numeric values + uncertainties
    let mut verified_numbers: Vec<f64> = Vec::new();
    for fact in facts {
        if fact.status == ResultFactStatus::Observed {
            if let Some(v) = parse_first_f64(&fact.value) {
                verified_numbers.push(v);
            }
            if let Some(u) = fact.uncertainty.as_deref().and_then(parse_first_f64) {
                verified_numbers.push(u);
            }
        }
    }

    for sec in sections {
        let should_scan = if has_any_empirical {
            is_empirical_section(sec)
        } else {
            !is_non_empirical_excluded_section(sec)
        };
        if !should_scan {
            continue;
        }

        for pl in iter_non_code_lines(&sec.draft_md) {
            if pl.is_heading {
                continue;
            }
            let line = &pl.without_inline_code;
            let markers = extract_fact_markers(line);
            let candidates = extract_candidate_numbers(line);

            for num in candidates {
                if is_ignorable_number_context(line, &num) {
                    continue;
                }
                // Check if bound to a `{{fact:...}}` marker nearby (within 24 chars, same table cell)
                let is_bound_to_marker = markers.iter().any(|(_, ms, me)| {
                    let near_before =
                        num.end <= *ms && *ms - num.end <= 24 && !line[num.end..*ms].contains('|');
                    let near_after =
                        num.start >= *me && num.start - *me <= 24 && !line[*me..num.start].contains('|');
                    near_before || near_after
                });
                if is_bound_to_marker {
                    continue;
                }
                // Check if matches any verified (observed) result_fact
                let matches_verified = verified_numbers
                    .iter()
                    .any(|&fv| numbers_match(num.value, fv));
                if matches_verified {
                    continue;
                }

                issues.push(LintIssue {
                    severity: LintSeverity::Warning,
                    code: "unbound_numeric_literal".to_string(),
                    section_id: Some(sec.id.clone()),
                    section_title: Some(sec.title.clone()),
                    line: Some(pl.line_no),
                    message: format!(
                        "Numeric literal '{}' is not bound to a '{{{{fact:N###}}}}' marker and does not match any verified result_fact",
                        num.raw
                    ),
                    snippet: Some(truncate_snippet(pl.raw, 120)),
                });
            }
        }
    }
}

// ============================================================================
// Check 4: Undefined Acronyms / Glossary Drift
// ============================================================================

fn is_standard_cs_acronym(acr: &str) -> bool {
    matches!(
        acr,
        "CPU"
            | "GPU"
            | "TPU"
            | "NPU"
            | "RAM"
            | "ROM"
            | "SSD"
            | "HDD"
            | "VRAM"
            | "API"
            | "SDK"
            | "CLI"
            | "GUI"
            | "IDE"
            | "URL"
            | "URI"
            | "HTTP"
            | "HTTPS"
            | "HTML"
            | "CSS"
            | "XML"
            | "JSON"
            | "YAML"
            | "TOML"
            | "CSV"
            | "TSV"
            | "SQL"
            | "PDF"
            | "PNG"
            | "JPG"
            | "JPEG"
            | "SVG"
            | "RGB"
            | "UTF"
            | "ASCII"
            | "IEEE"
            | "ACM"
            | "ACL"
            | "EMNLP"
            | "NAACL"
            | "EACL"
            | "ICLR"
            | "ICML"
            | "CVPR"
            | "ICCV"
            | "ECCV"
            | "AAAI"
            | "IJCAI"
            | "SIGIR"
            | "KDD"
            | "WWW"
            | "OSDI"
            | "SOSP"
            | "NSDI"
            | "USENIX"
            | "MIT"
            | "USA"
            | "EUR"
            | "USD"
            | "CNY"
            | "FAQ"
            | "TODO"
            | "TBD"
            | "DOI"
            | "ISSN"
            | "ISBN"
            | "UUID"
            | "SHA"
            | "RSA"
            | "AES"
            | "TLS"
            | "SSL"
            | "TCP"
            | "UDP"
            | "DNS"
            | "IPC"
            | "RPC"
            | "REST"
            | "CRUD"
            | "POSIX"
            | "SIMD"
            | "CUDA"
            | "NCCL"
            | "FP16"
            | "FP32"
            | "BF16"
            | "INT8"
            | "INT4"
            | "FLOP"
            | "FLOPS"
            | "GFLOP"
            | "TFLOP"
            | "TOPS"
            | "MACS"
            | "RMS"
            | "STD"
            | "MIN"
            | "MAX"
            | "AVG"
            | "SUM"
            | "VAR"
            | "AUC"
            | "ROC"
            | "MSE"
            | "MAE"
            | "RMSE"
            | "BLEU"
            | "ROUGE"
            | "METEOR"
            | "CIDER"
            | "BERT"
            | "GPT"
            | "CLIP"
            | "MNIST"
            | "CIFAR"
            | "GLUE"
            | "MMLU"
            | "GSM"
            | "HEX"
            | "EOF"
            | "NAN"
            | "INF"
            | "NULL"
            | "TRUE"
            | "FALSE"
            | "AND"
            | "NOT"
            | "FOR"
            | "THE"
            | "ALL"
            | "ANY"
            | "SET"
            | "GET"
            | "PUT"
            | "POST"
            | "DEL"
            | "ADD"
            | "SUB"
            | "MUL"
            | "DIV"
            | "MOD"
            | "LOG"
            | "EXP"
            | "SIN"
            | "COS"
            | "TAN"
            | "III"
            | "VII"
            | "VIII"
            | "XII"
            | "FIG"
            | "TAB"
            | "SEC"
            | "EQN"
            | "ALG"
            | "APP"
            | "REF"
            | "VOL"
            | "NUM"
            | "EST"
            | "ETC"
            | "NLP"
            | "OOD"
            | "CNN"
            | "RNN"
            | "MLP"
            | "SGD"
            | "GPUA"
    )
}

fn normalize_acronym_token(raw: &str) -> Option<String> {
    let trimmed = raw.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    if trimmed.is_empty() {
        return None;
    }
    let core = trimmed.strip_suffix('s').unwrap_or(trimmed);
    let len = core.len();
    if !(3..=10).contains(&len) {
        return None;
    }
    if core.chars().all(|c| c.is_ascii_uppercase()) {
        Some(core.to_string())
    } else {
        None
    }
}

fn collect_inline_acronym_definitions(line: &str, defined: &mut HashSet<String>) {
    // Pattern A: `Full Phrase Here (ACR)`
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while let Some(rel) = line[i..].find('(') {
        let open = i + rel;
        if let Some(close_rel) = line[open + 1..].find(')') {
            let close = open + 1 + close_rel;
            let inside = line[open + 1..close].trim();
            if let Some(acr) = normalize_acronym_token(inside) {
                // Verify at least two words precede `(` on this line (e.g. "Retrieval-Augmented Generation (RAG)")
                let before = line[..open].trim();
                let word_count = before
                    .split(|c: char| c.is_whitespace() || c == '-')
                    .filter(|w| w.chars().any(|c| c.is_ascii_alphabetic()))
                    .count();
                if word_count >= 2 {
                    defined.insert(acr);
                }
            } else {
                // Pattern B: `ACR (Full Phrase Here)`
                let before = line[..open].trim_end();
                if let Some(prev_word) = before.split_whitespace().last()
                    && let Some(acr) = normalize_acronym_token(prev_word)
                {
                    let inside_words = inside
                        .split(|c: char| c.is_whitespace() || c == '-')
                        .filter(|w| w.chars().any(|c| c.is_ascii_alphabetic()))
                        .count();
                    if inside_words >= 2 {
                        defined.insert(acr);
                    }
                }
            }
            i = close + 1;
        } else {
            break;
        }
    }

    // Pattern C: Glossary bullet/line `ACR: Full Name` or `ACR — Full Name`
    let trimmed = line.trim_start_matches(['-', '*', ' ', '\t']);
    for sep in [": ", " — ", " -- ", " stands for ", " denotes "] {
        if let Some((lhs, rhs)) = trimmed.split_once(sep)
            && let Some(acr) = normalize_acronym_token(lhs.trim())
            && rhs.split_whitespace().count() >= 2
        {
            defined.insert(acr);
        }
    }
    let _ = bytes;
}

fn strip_citations_and_markers(line: &str) -> String {
    let mut s = line.to_string();
    for (open, close) in [("[[cite:", "]]"), ("{{fact:", "}}")] {
        while let Some(start) = s.find(open) {
            if let Some(end_rel) = s[start + open.len()..].find(close) {
                let end = start + open.len() + end_rel + close.len();
                s.replace_range(start..end, " ");
            } else {
                break;
            }
        }
    }
    s
}

fn check_undefined_acronyms(sections: &[ManuscriptSection], issues: &mut Vec<LintIssue>) {
    let mut defined: HashSet<String> = HashSet::new();

    // 1. Glossary keys from every section
    for sec in sections {
        for key in sec.glossary.keys() {
            let trimmed = key.trim();
            if !trimmed.is_empty() {
                defined.insert(trimmed.to_ascii_uppercase());
            }
        }
    }

    // 2. Inline definitions and occurrence counts across sections
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut first_seen: HashMap<String, (&ManuscriptSection, usize, String)> = HashMap::new();

    for sec in sections {
        for pl in iter_non_code_lines(&sec.draft_md) {
            if pl.is_heading {
                continue;
            }
            let cleaned = strip_math_segments(&strip_citations_and_markers(&pl.without_inline_code));
            collect_inline_acronym_definitions(&cleaned, &mut defined);

            // Skip all-caps shout lines (e.g., table banners or section labels)
            let alpha_chars: usize = cleaned.chars().filter(|c| c.is_ascii_alphabetic()).count();
            let upper_chars: usize = cleaned.chars().filter(|c| c.is_ascii_uppercase()).count();
            if alpha_chars >= 12 && upper_chars * 100 / alpha_chars >= 85 {
                continue;
            }

            for raw_tok in cleaned.split(|c: char| {
                c.is_whitespace()
                    || matches!(
                        c,
                        '(' | ')' | '[' | ']' | '{' | '}' | ',' | '.' | ';' | ':' | '/' | '|' | '"' | '\'' | '\\'
                    )
            }) {
                if raw_tok.starts_with("http") || raw_tok.contains('@') {
                    continue;
                }
                if let Some(acr) = normalize_acronym_token(raw_tok) {
                    *counts.entry(acr.clone()).or_insert(0) += 1;
                    first_seen
                        .entry(acr)
                        .or_insert_with(|| (sec, pl.line_no, truncate_snippet(pl.raw, 120)));
                }
            }
        }
    }

    let mut undefined_keys: Vec<String> = counts
        .into_iter()
        .filter(|(acr, count)| {
            *count >= 2 && !defined.contains(acr) && !is_standard_cs_acronym(acr)
        })
        .map(|(acr, _)| acr)
        .collect();
    undefined_keys.sort();

    for acr in undefined_keys {
        if let Some((sec, line_no, snippet)) = first_seen.get(&acr) {
            issues.push(LintIssue {
                severity: LintSeverity::Warning,
                code: "undefined_acronym".to_string(),
                section_id: Some(sec.id.clone()),
                section_title: Some(sec.title.clone()),
                line: Some(*line_no),
                message: format!(
                    "Acronym '{acr}' is used multiple times without a glossary entry or inline 'Full Name ({acr})' definition"
                ),
                snippet: Some(snippet.clone()),
            });
        }
    }
}

// ============================================================================
// Check 5: CS Top-Venue Checklist Guard
// ============================================================================

struct VenueRequirement {
    label: &'static str,
    keywords: &'static [&'static str],
    severity: LintSeverity,
}

fn check_venue_checklist(
    target_venue: &str,
    sections: &[ManuscriptSection],
    issues: &mut Vec<LintIssue>,
) {
    let mut heading_corpus: Vec<String> = Vec::new();
    for sec in sections {
        heading_corpus.push(sec.slug.to_ascii_lowercase());
        heading_corpus.push(sec.title.to_ascii_lowercase());
        for line in sec.draft_md.lines() {
            let t = line.trim_start();
            if t.starts_with('#') {
                heading_corpus.push(t.trim_start_matches('#').trim().to_ascii_lowercase());
            }
        }
    }

    let has_any = |keywords: &[&str]| -> bool {
        heading_corpus
            .iter()
            .any(|h| keywords.iter().any(|kw| h.contains(kw)))
    };

    let mut reqs: Vec<VenueRequirement> = vec![
        VenueRequirement {
            label: "Abstract",
            keywords: &["abstract", "摘要"],
            severity: LintSeverity::Warning,
        },
        VenueRequirement {
            label: "References",
            keywords: &["reference", "bibliography", "参考文献"],
            severity: LintSeverity::Warning,
        },
    ];

    match target_venue {
        "neurips" => {
            reqs.push(VenueRequirement {
                label: "Limitations",
                keywords: &["limitation", "局限"],
                severity: LintSeverity::Warning,
            });
            reqs.push(VenueRequirement {
                label: "Broader Impact / Paper Checklist",
                keywords: &[
                    "broader impact",
                    "broader_impact",
                    "societal impact",
                    "checklist",
                    "ethics",
                    "社会影响",
                ],
                severity: LintSeverity::Warning,
            });
        }
        "iclr" => {
            reqs.push(VenueRequirement {
                label: "Reproducibility Statement",
                keywords: &["reproducib", "可复现"],
                severity: LintSeverity::Warning,
            });
            reqs.push(VenueRequirement {
                label: "Ethics Statement",
                keywords: &["ethic", "broader impact", "伦理"],
                severity: LintSeverity::Warning,
            });
        }
        "acl" => {
            reqs.push(VenueRequirement {
                label: "Limitations (mandatory for ACL ARR)",
                keywords: &["limitation", "局限"],
                severity: LintSeverity::Error,
            });
            reqs.push(VenueRequirement {
                label: "Ethics Statement",
                keywords: &["ethic", "伦理"],
                severity: LintSeverity::Info,
            });
        }
        "ieee" => {
            reqs.push(VenueRequirement {
                label: "Introduction",
                keywords: &["intro", "引言"],
                severity: LintSeverity::Warning,
            });
            reqs.push(VenueRequirement {
                label: "Conclusion",
                keywords: &["conclusion", "结论"],
                severity: LintSeverity::Warning,
            });
        }
        _ => {}
    }

    for req in reqs {
        if !has_any(req.keywords) {
            issues.push(LintIssue {
                severity: req.severity,
                code: "venue_missing_section".to_string(),
                section_id: None,
                section_title: None,
                line: None,
                message: format!(
                    "Target venue '{}' expects a '{}' section, but none was found in manuscript sections",
                    target_venue.to_uppercase(),
                    req.label
                ),
                snippet: None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use rusqlite::params;

    use super::*;
    use crate::db::{now_millis, open_memory};
    use crate::materials::course_create;
    use crate::research::library::{research_paper_create, research_project_upsert};
    use crate::research::types::{PaperCreateInput, ResearchProjectInput};
    use crate::research::workbench::{
        ManuscriptSectionStatus, ManuscriptSectionUpsertInput, ResearchCharterUpsertInput,
        ResultFactStatus, ResultFactUpsertInput, upsert_charter, upsert_manuscript_section,
        upsert_result_fact,
    };

    fn seed_project_with_chunk_and_paper(conn: &Connection) -> (String, String) {
        let now = now_millis();
        let proj = research_project_upsert(
            conn,
            ResearchProjectInput {
                title: "Linter Test Paper".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        let _paper = research_paper_create(
            conn,
            PaperCreateInput {
                project_id: Some(proj.id.clone()),
                title: "Attention Is All You Need".to_string(),
                authors: Some(vec!["Ashish Vaswani".to_string()]),
                year: Some(2017),
                bibtex_raw: Some("@inproceedings{Vaswani17,\n  title={Attention}\n}".to_string()),
                ..Default::default()
            },
        )
        .unwrap();

        let course = course_create(conn, "Ref Course", None).unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('mat_1', ?1, 'pdf', 'Paper PDF', '/tmp/p.pdf', 'sha1', 10, 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('sec_1', 'mat_1', NULL, 0, 1, 'Intro', 1, 2)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, token_count)
             VALUES ('ck_valid_1', 'sec_1', 'mat_1', 0, 'Valid chunk evidence', 1, 1, 12)",
            [],
        )
        .unwrap();

        (proj.id, "ck_valid_1".to_string())
    }

    #[test]
    fn clean_manuscript_has_zero_false_positives() {
        let conn = open_memory().unwrap();
        let (project_id, valid_chunk) = seed_project_with_chunk_and_paper(&conn);

        upsert_charter(
            &conn,
            ResearchCharterUpsertInput {
                project_id: project_id.clone(),
                target_venue: Some("acl".to_string()),
                ..Default::default()
            },
        )
        .unwrap();

        upsert_result_fact(
            &conn,
            ResultFactUpsertInput {
                project_id: project_id.clone(),
                fact_code: Some("N001".to_string()),
                metric: "Accuracy".to_string(),
                value: "94.2".to_string(),
                uncertainty: Some("±0.3".to_string()),
                unit: Some("%".to_string()),
                condition: Some("Ours".to_string()),
                status: Some(ResultFactStatus::Observed),
                ..Default::default()
            },
        )
        .unwrap();

        let mut glossary = BTreeMap::new();
        glossary.insert("DPO".to_string(), "Direct Preference Optimization".to_string());

        upsert_manuscript_section(
            &conn,
            ManuscriptSectionUpsertInput {
                project_id: project_id.clone(),
                ord: Some(0),
                slug: "abstract".to_string(),
                title: "Abstract".to_string(),
                draft_md: Some(format!(
                    "We introduce Retrieval-Augmented Verification (RAV) and evaluate on GPU clusters in 2024.\n\
                     RAV builds on @vaswani2017attention and \\citep{{Vaswani17}} [[cite:{valid_chunk}|p.1]].\n\
                     Using DPO, RAV achieves 94.2% ({{{{fact:N001}}}}) accuracy (p < 0.05).\n\
                     Contact alice@example.com for artifacts; see Section 3.2 and Figure 2.1."
                )),
                glossary: Some(glossary),
                status: Some(ManuscriptSectionStatus::Draft),
                ..Default::default()
            },
        )
        .unwrap();

        upsert_manuscript_section(
            &conn,
            ManuscriptSectionUpsertInput {
                project_id: project_id.clone(),
                ord: Some(1),
                slug: "results".to_string(),
                title: "Results".to_string(),
                draft_md: Some(
                    "In Table 1.2, RAV with DPO reaches 94.2% ({{fact:N001}}) using Python 3.11 and lr = 0.001.\n\
                     | Model | Accuracy |\n\
                     | --- | --- |\n\
                     | Ours | 94.2% {{fact:N001}} |\n\
                     ```python\n\
                     # Code blocks like 99.9% or @unknown2024 and UNDEFACR must be ignored\n\
                     score = 99.9\n\
                     ```"
                    .to_string(),
                ),
                status: Some(ManuscriptSectionStatus::Draft),
                ..Default::default()
            },
        )
        .unwrap();

        upsert_manuscript_section(
            &conn,
            ManuscriptSectionUpsertInput {
                project_id: project_id.clone(),
                ord: Some(2),
                slug: "limitations".to_string(),
                title: "Limitations".to_string(),
                draft_md: Some("We discuss limitations here.".to_string()),
                ..Default::default()
            },
        )
        .unwrap();

        upsert_manuscript_section(
            &conn,
            ManuscriptSectionUpsertInput {
                project_id: project_id.clone(),
                ord: Some(3),
                slug: "ethics".to_string(),
                title: "Ethics Statement".to_string(),
                draft_md: Some("We follow ACL ethics guidelines.".to_string()),
                ..Default::default()
            },
        )
        .unwrap();

        upsert_manuscript_section(
            &conn,
            ManuscriptSectionUpsertInput {
                project_id: project_id.clone(),
                ord: Some(4),
                slug: "references".to_string(),
                title: "References".to_string(),
                draft_md: Some("Vaswani et al., 2017.".to_string()),
                ..Default::default()
            },
        )
        .unwrap();

        let report = run_manuscript_linters(&conn, &project_id).unwrap();
        assert!(
            report.issues.is_empty(),
            "Clean manuscript should produce 0 lint issues, got: {:?}",
            report.issues
        );
    }

    #[test]
    fn detects_all_five_deterministic_linter_categories() {
        let conn = open_memory().unwrap();
        let (project_id, _) = seed_project_with_chunk_and_paper(&conn);

        upsert_charter(
            &conn,
            ResearchCharterUpsertInput {
                project_id: project_id.clone(),
                target_venue: Some("acl".to_string()),
                ..Default::default()
            },
        )
        .unwrap();

        upsert_result_fact(
            &conn,
            ResultFactUpsertInput {
                project_id: project_id.clone(),
                fact_code: Some("N001".to_string()),
                metric: "Accuracy".to_string(),
                value: "94.2".to_string(),
                unit: Some("%".to_string()),
                condition: Some("Ours".to_string()),
                status: Some(ResultFactStatus::Observed),
                ..Default::default()
            },
        )
        .unwrap();
        upsert_result_fact(
            &conn,
            ResultFactUpsertInput {
                project_id: project_id.clone(),
                fact_code: Some("N002".to_string()),
                metric: "F1".to_string(),
                value: "TBD".to_string(),
                status: Some(ResultFactStatus::Pending),
                ..Default::default()
            },
        )
        .unwrap();

        // Single results section violating all 5 checks:
        // 1. Broken chunk citation + broken @citekey + broken \cite{}
        // 2. Unbound numeric literal (87.6% and +4.2)
        // 3. Fact drift (96.5% next to {{fact:N001}}), pending fact {{fact:N002}}, missing {{fact:N999}}, and table conflict
        // 4. Undefined acronym ZQTX used twice
        // 5. Missing ACL mandatory Limitations + Abstract + References
        upsert_manuscript_section(
            &conn,
            ManuscriptSectionUpsertInput {
                project_id: project_id.clone(),
                ord: Some(0),
                slug: "results".to_string(),
                title: "Results".to_string(),
                draft_md: Some(
                    "As shown in [[cite:ck_missing|p.3]], @ghost2025paper, and \\citep{missing2024}.\n\
                     Our ZQTX module boosts accuracy by +4.2 to 87.6% on the test set.\n\
                     ZQTX also reports 96.5% ({{fact:N001}}), {{fact:N002}}, and {{fact:N999}}.\n\
                     | Model | Accuracy |\n\
                     | --- | --- |\n\
                     | Ours | 91.0% |"
                        .to_string(),
                ),
                status: Some(ManuscriptSectionStatus::Draft),
                ..Default::default()
            },
        )
        .unwrap();

        let report = run_manuscript_linters(&conn, &project_id).unwrap();
        let codes: HashSet<&str> = report.issues.iter().map(|i| i.code.as_str()).collect();

        assert!(codes.contains("broken_chunk_citation"), "missing broken_chunk_citation: {codes:?}");
        assert!(codes.contains("broken_bib_citation"), "missing broken_bib_citation: {codes:?}");
        assert!(codes.contains("unbound_numeric_literal"), "missing unbound_numeric_literal: {codes:?}");
        assert!(codes.contains("fact_value_drift"), "missing fact_value_drift: {codes:?}");
        assert!(codes.contains("pending_result_fact"), "missing pending_result_fact: {codes:?}");
        assert!(codes.contains("missing_result_fact"), "missing missing_result_fact: {codes:?}");
        assert!(codes.contains("table_prose_drift"), "missing table_prose_drift: {codes:?}");
        assert!(codes.contains("undefined_acronym"), "missing undefined_acronym: {codes:?}");
        assert!(codes.contains("venue_missing_section"), "missing venue_missing_section: {codes:?}");

        // ACL Limitations violation must be Error severity
        assert!(
            report.issues.iter().any(|i| {
                i.code == "venue_missing_section"
                    && i.severity == LintSeverity::Error
                    && i.message.contains("Limitations")
            }),
            "ACL missing Limitations should be Error severity"
        );
        assert!(report.error_count >= 5);
        assert!(report.warning_count >= 4);
    }

    #[test]
    fn neurips_iclr_ieee_venue_guards_check_expected_sections() {
        let conn = open_memory().unwrap();
        let (project_id, _) = seed_project_with_chunk_and_paper(&conn);

        for (venue, expected_sub) in [
            ("neurips", "Broader Impact"),
            ("iclr", "Reproducibility"),
            ("ieee", "Conclusion"),
        ] {
            upsert_charter(
                &conn,
                ResearchCharterUpsertInput {
                    project_id: project_id.clone(),
                    target_venue: Some(venue.to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
            let report = run_manuscript_linters(&conn, &project_id).unwrap();
            assert!(
                report.issues.iter().any(|i| {
                    i.code == "venue_missing_section" && i.message.contains(expected_sub)
                }),
                "Expected venue '{venue}' to flag missing '{expected_sub}', got {:?}",
                report.issues
            );
        }
    }

    #[test]
    fn r2_08_fact_markers_resolve_case_insensitively_without_false_missing_error() {
        let conn = open_memory().unwrap();
        let (project_id, _) = seed_project_with_chunk_and_paper(&conn);

        upsert_charter(
            &conn,
            ResearchCharterUpsertInput {
                project_id: project_id.clone(),
                target_venue: Some("generic".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        upsert_result_fact(
            &conn,
            ResultFactUpsertInput {
                project_id: project_id.clone(),
                fact_code: Some("N001".to_string()),
                metric: "Accuracy".to_string(),
                value: "94.2".to_string(),
                unit: Some("%".to_string()),
                status: Some(ResultFactStatus::Observed),
                ..Default::default()
            },
        )
        .unwrap();
        upsert_manuscript_section(
            &conn,
            ManuscriptSectionUpsertInput {
                project_id: project_id.clone(),
                ord: Some(0),
                slug: "results".to_string(),
                title: "Results".to_string(),
                draft_md: Some(
                    "Lowercase {{fact:n001}} (94.2%) and uppercase {{fact:N001}} (94.2%) both resolve."
                        .to_string(),
                ),
                status: Some(ManuscriptSectionStatus::Draft),
                ..Default::default()
            },
        )
        .unwrap();

        let report = run_manuscript_linters(&conn, &project_id).unwrap();
        assert!(
            !report.issues.iter().any(|i| i.code == "missing_result_fact"),
            "lowercase {{fact:n001}} must not trigger missing_result_fact: {:?}",
            report.issues
        );
    }

    #[test]
    fn linter_resolves_citations_beyond_500_project_papers_without_truncation() {
        let conn = open_memory().unwrap();
        let (project_id, _) = seed_project_with_chunk_and_paper(&conn);
        let now = crate::db::now_millis();
        for idx in 1..=510 {
            let pid = format!("p_bulk_{idx:04}");
            let title = if idx == 1 {
                "Earliest Paper Beyond Five Hundred".to_string()
            } else {
                format!("Bulk Paper {idx:04}")
            };
            let authors_json = if idx == 1 {
                "[\"Zelda Turing\"]"
            } else {
                "[\"Bulk Author\"]"
            };
            conn.execute(
                "INSERT INTO paper (id, title, authors_json, year, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 2021, ?4, ?4)",
                rusqlite::params![pid, title, authors_json, now + i64::from(idx)],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO research_project_paper (project_id, paper_id, role, added_at)
                 VALUES (?1, ?2, 'related', ?3)",
                rusqlite::params![&project_id, pid, now + i64::from(idx)],
            )
            .unwrap();
        }

        upsert_charter(
            &conn,
            ResearchCharterUpsertInput {
                project_id: project_id.clone(),
                target_venue: Some("generic".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        upsert_manuscript_section(
            &conn,
            ManuscriptSectionUpsertInput {
                project_id: project_id.clone(),
                ord: Some(0),
                slug: "related".to_string(),
                title: "Related Work".to_string(),
                draft_md: Some(
                    "The oldest paper beyond the 500-item cap \\cite{turing2021earliest} (@turing2021earliest) resolves."
                        .to_string(),
                ),
                status: Some(ManuscriptSectionStatus::Draft),
                ..Default::default()
            },
        )
        .unwrap();

        let report = run_manuscript_linters(&conn, &project_id).unwrap();
        assert!(
            !report
                .issues
                .iter()
                .any(|i| i.code == "broken_bib_citation"),
            "Paper #511 citekey must not be truncated out: {:?}",
            report.issues
        );
    }

    #[test]
    fn check_broken_citations_chunks_over_200_chunk_ids_accurately() {
        let conn = open_memory().unwrap();
        let proj = research_project_upsert(
            &conn,
            ResearchProjectInput {
                title: "Chunk Citation Batching >200".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        let now = crate::db::now_millis();
        conn.execute(
            "INSERT INTO course (id, title, created_at, updated_at) VALUES ('c_lint', 'Lint', ?1, ?1)",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, lang, text_content, created_at, updated_at)
             VALUES ('m_lint', 'c_lint', 'pdf', 'Doc', '/tmp/doc.pdf', 'sha_lint', 1, 'ready', 'en', 'body', ?1, ?1)",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, ord, level, title, page_start, page_end)
             VALUES ('s_lint', 'm_lint', 0, 1, 'Intro', 1, 1)",
            [],
        )
        .unwrap();

        let mut cite_tokens = Vec::with_capacity(425);
        for idx in 1..=424 {
            let cid = format!("ck_valid_{idx:04}");
            conn.execute(
                "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
                 VALUES (?1, 'm_lint', 's_lint', ?2, 1, 1, 'evidence', 10)",
                rusqlite::params![cid, idx],
            )
            .unwrap();
            cite_tokens.push(format!("[[cite:{cid}|p.1]]"));
        }
        cite_tokens.push("[[cite:ck_missing_9999|p.1]]".to_string());

        upsert_charter(
            &conn,
            ResearchCharterUpsertInput {
                project_id: proj.id.clone(),
                target_venue: Some("generic".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        upsert_manuscript_section(
            &conn,
            ManuscriptSectionUpsertInput {
                project_id: proj.id.clone(),
                ord: Some(0),
                slug: "survey".to_string(),
                title: "Survey".to_string(),
                draft_md: Some(format!("Grounded synthesis {}.", cite_tokens.join(" "))),
                status: Some(ManuscriptSectionStatus::Draft),
                ..Default::default()
            },
        )
        .unwrap();

        let report = run_manuscript_linters(&conn, &proj.id).unwrap();
        let broken: Vec<_> = report
            .issues
            .iter()
            .filter(|i| i.code == "broken_chunk_citation")
            .collect();
        assert_eq!(broken.len(), 1);
        assert!(broken[0].message.contains("ck_missing_9999"));
    }
}
