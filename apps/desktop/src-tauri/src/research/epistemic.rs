use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::research::bibtex::build_academic_bibliography;
use crate::research::library::{normalize_doi, research_paper_list};
use crate::research::linter::LintSeverity;
use crate::research::types::PaperListFilter;
use crate::research::workbench::{ResultFact, ResultFactStatus, list_result_facts, list_screening};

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
            for cmd in ["citep*", "citet*", "citep", "citet", "citeauthor", "cite"] {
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
    // Mask out `{{fact:...}}`, `[[cite:...]]`, `\cite{...}`, and `$...$` first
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

    // 1. Collect verified DB DOIs, bibliography keys, and result_facts
    let mut db_dois: HashSet<String> = HashSet::new();
    {
        let mut stmt =
            conn.prepare("SELECT doi FROM paper WHERE deleted_at IS NULL AND doi IS NOT NULL")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        for r in rows {
            let raw = r?;
            if let Some(norm) = normalize_doi(Some(&raw)) {
                db_dois.insert(norm);
            }
            db_dois.insert(raw.trim().to_ascii_lowercase());
        }
    }

    let papers = if let Some(pid) = pid_opt {
        if let Ok(screenings) = list_screening(conn, pid, None) {
            for sc in screenings {
                if let Some(ext) = sc.external_id {
                    for doi in extract_explicit_dois(&ext) {
                        if let Some(norm) = normalize_doi(Some(&doi)) {
                            db_dois.insert(norm);
                        }
                        db_dois.insert(doi.to_ascii_lowercase());
                    }
                }
            }
        }
        research_paper_list(
            conn,
            Some(PaperListFilter {
                project_id: Some(pid.to_string()),
                limit: Some(1_000),
                ..Default::default()
            }),
        )
        .map(|r| r.items)
        .unwrap_or_default()
    } else {
        research_paper_list(
            conn,
            Some(PaperListFilter {
                limit: Some(1_000),
                ..Default::default()
            }),
        )
        .map(|r| r.items)
        .unwrap_or_default()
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
    let mut tool_fact_codes: HashSet<String> = HashSet::new();
    let mut tool_chunk_ids: HashSet<String> = HashSet::new();
    for &tool_txt in observed_tool_texts {
        for doi in extract_explicit_dois(tool_txt) {
            if let Some(norm) = normalize_doi(Some(&doi)) {
                tool_dois.insert(norm);
            }
            tool_dois.insert(doi.to_ascii_lowercase());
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
        let binds: Vec<SqlValue> = unique.into_iter().map(SqlValue::Text).collect();
        let sql = format!(
            "SELECT ch.id
             FROM chunk ch
             JOIN material m ON m.id = ch.material_id
             WHERE ch.id IN ({placeholders}) AND m.deleted_at IS NULL"
        );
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
                        updated_line = updated_line.replace(&doi, &replacement);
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
                        updated_line = updated_line.replace(&full_tok, &replacement);
                    }
                }

                // (c) Fake \cite{key} firewall
                for (full_macro, keys) in extract_latex_cite_tokens(&clean) {
                    let bad_keys: Vec<String> = keys
                        .into_iter()
                        .filter(|k| bib.resolve_key(k).is_none())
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
                        updated_line = updated_line.replace(&full_macro, &replacement);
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
                        updated_line = updated_line.replace(&full_fact, &replacement);
                    }
                }

                // (e) Auto-badge speculative conjecture lines without blocking output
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
                    if let Some(bullet_rest) = trimmed.strip_prefix("- ") {
                        let indent_len = raw_line.len() - trimmed.len();
                        updated_line =
                            format!("{}- {}{}", &raw_line[..indent_len], badge, bullet_rest);
                    } else {
                        updated_line = format!("{badge}{updated_line}");
                    }
                }
            }
            EpistemicMode::Grounded => {
                let mut line_has_valid_lit_citation = false;
                let mut line_has_valid_observed_fact_marker = false;

                // (a) Strict DB resolution on DOIs
                for doi in extract_explicit_dois(&clean) {
                    let norm =
                        normalize_doi(Some(&doi)).unwrap_or_else(|| doi.to_ascii_lowercase());
                    let lower = doi.to_ascii_lowercase();
                    if db_dois.contains(&norm) || db_dois.contains(&lower) {
                        line_has_valid_lit_citation = true;
                    } else {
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

                // (b) Strict DB resolution on [[cite:chunkId]]
                for (full_tok, cid) in extract_chunk_cite_tokens(&clean) {
                    if db_valid_chunks.contains(&cid) {
                        line_has_valid_lit_citation = true;
                    } else {
                        violations.push(EpistemicViolation {
                            code: "unresolved_grounded_citation".to_string(),
                            severity: LintSeverity::Error,
                            token: Some(full_tok.clone()),
                            raw: Some(full_tok.clone()),
                            line: Some(line_no),
                            message: format!(
                                "Grounded chunk citation '{full_tok}' does not resolve to an active chunk"
                            ),
                            snippet: Some(truncate_snippet(raw_line, 120)),
                        });
                    }
                }

                // (c) Strict DB resolution on \cite{key}
                for (full_macro, keys) in extract_latex_cite_tokens(&clean) {
                    let mut all_ok = true;
                    for k in keys {
                        if bib.resolve_key(&k).is_none() {
                            all_ok = false;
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
                    if all_ok {
                        line_has_valid_lit_citation = true;
                    }
                }

                // (d) Strict `{{fact:N###}}` verification
                for (full_fact, code) in extract_fact_tokens(&clean) {
                    if code.starts_with("PENDING") {
                        continue;
                    }
                    match facts_by_code.get(&code) {
                        Some(fact) if fact.status == ResultFactStatus::Observed => {
                            line_has_valid_observed_fact_marker = true;
                        }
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

                // (e) Unbound empirical metric check on quantitative result lines
                let is_heading = trimmed.starts_with('#');
                let has_pending_marker = clean.contains("[TBD]")
                    || clean.contains("[待实测]")
                    || clean.contains("[Pending Run]")
                    || clean.contains("{{fact:PENDING");
                if !is_heading
                    && !line_has_valid_lit_citation
                    && !line_has_valid_observed_fact_marker
                    && !has_pending_marker
                    && line_has_empirical_result_cue(&clean)
                {
                    for (raw_num, val) in extract_empirical_numbers_from_prose(&clean) {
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
}
