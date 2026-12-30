use tokio_util::sync::CancellationToken;

use crate::error::{AppError, AppResult};
use crate::llm::{ChatMessage, ChatProvider, ChatRole, TextCompletionRequest, Usage};

pub const MAX_REPAIR_RETRIES: usize = 2;

#[derive(Debug, Clone, Copy)]
struct FenceBlock {
    block_start: usize,
    content_start: usize,
    content_end: usize,
    block_end: usize,
    closed: bool,
}

fn parse_fence_blocks(s: &str) -> Vec<FenceBlock> {
    let mut blocks = Vec::new();
    let mut active: Option<(usize, usize, usize)> = None;
    let mut offset = 0usize;

    for line in s.split_inclusive('\n') {
        let line_start = offset;
        let line_end = offset + line.len();
        offset = line_end;

        let line_no_nl = line.trim_end_matches(['\r', '\n']);
        let after_indent = line_no_nl.trim_start_matches([' ', '\t']);
        let backticks = after_indent.bytes().take_while(|&b| b == b'`').count();

        if let Some((block_start, open_len, content_start)) = active {
            let rest_after_ticks = after_indent[backticks..].trim_matches([' ', '\t']);
            if backticks >= open_len && rest_after_ticks.is_empty() {
                blocks.push(FenceBlock {
                    block_start,
                    content_start,
                    content_end: line_start,
                    block_end: line_end,
                    closed: true,
                });
                active = None;
            }
        } else if backticks >= 3 {
            let info = &after_indent[backticks..];
            if !info.contains('`') {
                active = Some((line_start, backticks, line_end));
            }
        }
    }

    if let Some((block_start, _open_len, content_start)) = active {
        blocks.push(FenceBlock {
            block_start,
            content_start,
            content_end: s.len(),
            block_end: s.len(),
            closed: false,
        });
    }

    blocks
}

fn strip_single_line_fence(trimmed: &str) -> Option<&str> {
    if trimmed.contains('\n') {
        return None;
    }
    let open_len = trimmed.bytes().take_while(|&b| b == b'`').count();
    if open_len < 3 {
        return None;
    }
    let after_open = &trimmed[open_len..];
    let close_len = after_open
        .bytes()
        .rev()
        .take_while(|&b| b == b'`')
        .count();
    let body = if close_len >= open_len {
        &after_open[..after_open.len() - close_len]
    } else {
        after_open
    };
    let body_trimmed = body.trim();
    if let Some(json_start) = body_trimmed.find(['{', '[']) {
        let prefix = body_trimmed[..json_start].trim();
        if prefix.is_empty()
            || prefix
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Some(body_trimmed[json_start..].trim());
        }
    }
    Some(body_trimmed)
}

pub fn strip_code_fences(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return trimmed;
    }

    if let Some(single) = strip_single_line_fence(trimmed) {
        return single;
    }

    let blocks = parse_fence_blocks(trimmed);
    if blocks.is_empty() {
        return trimmed;
    }

    // If the response begins with an unclosed fence or consists solely of one fenced block,
    // unwrap it directly (ignoring any ``` inside JSON strings, since closing fences must
    // occupy their own standalone line with >= open_len backticks).
    let first = blocks[0];
    if first.block_start == 0 && (!first.closed || first.block_end == trimmed.len()) {
        return trimmed[first.content_start..first.content_end].trim();
    }

    // Otherwise, unwrap a fenced block only when it carries a JSON candidate that is at least
    // as strong as anything in the unwrapped text (so an earlier prose fence never discards
    // subsequent JSON).
    let outside_best = best_candidate_in_slice(trimmed);
    for block in &blocks {
        let inner = trimmed[block.content_start..block.content_end].trim();
        if !inner.contains(['{', '[']) {
            continue;
        }
        let inner_best = best_candidate_in_slice(inner);
        let unwrap = match (inner_best, outside_best) {
            (Some((ir, ispan)), Some((or, ospan))) => {
                ir > or
                    || (ir == or
                        && (ir != CandidateRank::MalformedSubstantial
                            || ispan.len() >= ospan.len()))
            }
            (Some(_), None) => true,
            _ => false,
        };
        if unwrap {
            return inner;
        }
    }

    trimmed
}

fn scan_balanced_span(s: &str, start: usize, open_ch: char, close_ch: char) -> Option<usize> {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;

    for (rel_idx, ch) in s[start..].char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }

        if ch == '"' {
            in_string = true;
        } else if ch == open_ch {
            depth += 1;
        } else if ch == close_ch {
            depth -= 1;
            if depth == 0 {
                return Some(start + rel_idx);
            }
        }
    }

    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum CandidateRank {
    /// Fallback valid JSON (e.g., single-element scalar array `[1]`, bare scalar, etc.)
    Tier3OtherValid = 1,
    /// Malformed or unclosed `{...}` or substantial `[...` (beats prose `[1]`)
    MalformedSubstantial = 2,
    /// Valid multi-element array (`items.len() >= 2`)
    Tier2MultiArray = 3,
    /// Structured JSON: `Object` or `Array` containing at least one `Object` or nested `Array`
    Tier1Structured = 4,
}

fn json_candidate_rank(val: &serde_json::Value) -> CandidateRank {
    match val {
        serde_json::Value::Object(map) if !map.is_empty() => CandidateRank::Tier1Structured,
        serde_json::Value::Array(items)
            if items
                .iter()
                .any(|v| matches!(v, serde_json::Value::Object(_) | serde_json::Value::Array(_))) =>
        {
            CandidateRank::Tier1Structured
        }
        serde_json::Value::Array(items) if items.len() >= 2 => CandidateRank::Tier2MultiArray,
        _ => CandidateRank::Tier3OtherValid,
    }
}

fn consume_json_string(s: &str) -> Option<&str> {
    let rest = s.strip_prefix('"')?;
    let mut escaped = false;
    for (idx, ch) in rest.char_indices() {
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            return Some(&rest[idx + ch.len_utf8()..]);
        } else if ch < ' ' {
            return None;
        }
    }
    None
}

fn consume_json_number(s: &str) -> Option<&str> {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    if bytes.get(i) == Some(&b'-') {
        i += 1;
    }
    match bytes.get(i) {
        Some(&b'0') => i += 1,
        Some(b'1'..=b'9') => {
            i += 1;
            while matches!(bytes.get(i), Some(b'0'..=b'9')) {
                i += 1;
            }
        }
        _ => return None,
    }
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        if !matches!(bytes.get(i), Some(b'0'..=b'9')) {
            return None;
        }
        while matches!(bytes.get(i), Some(b'0'..=b'9')) {
            i += 1;
        }
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        if !matches!(bytes.get(i), Some(b'0'..=b'9')) {
            return None;
        }
        while matches!(bytes.get(i), Some(b'0'..=b'9')) {
            i += 1;
        }
    }
    Some(&s[i..])
}

const MAX_CONTAINER_LOOKAHEAD_DEPTH: usize = 8;

fn is_json_value_delimiter(rest: &str) -> bool {
    rest.is_empty() || rest.starts_with(|c: char| c.is_whitespace() || c == ',' || c == ']')
}

fn consume_json_scalar_token(s: &str) -> Option<&str> {
    let rest = if s.starts_with('"') {
        consume_json_string(s)?
    } else if let Some(r) = s.strip_prefix("true") {
        r
    } else if let Some(r) = s.strip_prefix("false") {
        r
    } else if let Some(r) = s.strip_prefix("null") {
        r
    } else {
        consume_json_number(s)?
    };

    if is_json_value_delimiter(rest) {
        Some(rest)
    } else {
        None
    }
}

fn starts_like_json_container(span: &str) -> bool {
    starts_like_json_container_depth(span, 0)
}

fn starts_like_json_container_depth(span: &str, depth: usize) -> bool {
    if depth >= MAX_CONTAINER_LOOKAHEAD_DEPTH {
        return false;
    }

    if let Some(rest) = span.strip_prefix('{') {
        let after_ws = rest.trim_start();
        if let Some(after_key) = consume_json_string(after_ws) {
            return after_key.trim_start().starts_with(':');
        }
        return false;
    }

    if let Some(rest) = span.strip_prefix('[') {
        let after_ws = rest.trim_start();
        if after_ws.starts_with('{') || after_ws.starts_with('[') {
            return starts_like_json_container_depth(after_ws, depth + 1);
        }

        let Some(tail) = consume_json_scalar_token(after_ws) else {
            return false;
        };
        let after_token = tail.trim_start();
        if after_token.starts_with(']') {
            return true;
        }
        if let Some(after_comma) = after_token.strip_prefix(',') {
            let second = after_comma.trim_start();
            if second.is_empty() || second.starts_with(']') {
                return true;
            }
            if second.starts_with('{') || second.starts_with('[') {
                return starts_like_json_container_depth(second, depth + 1);
            }
            if let Some(second_tail) = consume_json_scalar_token(second) {
                let after_second = second_tail.trim_start();
                return after_second.is_empty() || after_second.starts_with([',', ']']);
            }
        }
        return false;
    }

    false
}

fn is_substantial_malformed(span: &str) -> bool {
    let inner = if let Some(rest) = span.strip_prefix('{') {
        rest.strip_suffix('}').unwrap_or(rest).trim()
    } else if let Some(rest) = span.strip_prefix('[') {
        rest.strip_suffix(']').unwrap_or(rest).trim()
    } else {
        return false;
    };

    !inner.is_empty() && inner.contains(['"', ':', ',', '{', '['])
}

fn best_candidate_in_slice(s: &str) -> Option<(CandidateRank, &str)> {
    let mut best: Option<(CandidateRank, &str)> = None;
    let mut pos = 0usize;

    while pos < s.len() {
        let Some((rel_start, open_ch, close_ch)) =
            s[pos..].char_indices().find_map(|(i, ch)| match ch {
                '{' => Some((i, '{', '}')),
                '[' => Some((i, '[', ']')),
                _ => None,
            })
        else {
            break;
        };

        let start = pos + rel_start;
        if let Some(end) = scan_balanced_span(s, start, open_ch, close_ch) {
            let span = &s[start..=end];
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(span) {
                update_best_candidate(&mut best, json_candidate_rank(&val), span);
                pos = end + close_ch.len_utf8();
            } else if starts_like_json_container(span) {
                if is_substantial_malformed(span) {
                    update_best_candidate(&mut best, CandidateRank::MalformedSubstantial, span);
                }
                pos = end + close_ch.len_utf8();
            } else {
                pos = start + open_ch.len_utf8();
            }
        } else {
            let span = &s[start..];
            if starts_like_json_container(span) {
                if is_substantial_malformed(span) {
                    update_best_candidate(&mut best, CandidateRank::MalformedSubstantial, span);
                }
                break;
            } else {
                pos = start + open_ch.len_utf8();
            }
        }
    }

    best
}

fn update_best_candidate<'a>(
    best: &mut Option<(CandidateRank, &'a str)>,
    rank: CandidateRank,
    span: &'a str,
) {
    let replace = match *best {
        None => true,
        Some((best_rank, best_span)) => {
            if rank > best_rank {
                true
            } else if rank == best_rank {
                match rank {
                    CandidateRank::MalformedSubstantial => span.len() > best_span.len(),
                    // For all valid JSON tiers, pick the earliest valid span (first in output).
                    CandidateRank::Tier1Structured
                    | CandidateRank::Tier2MultiArray
                    | CandidateRank::Tier3OtherValid => false,
                }
            } else {
                false
            }
        }
    };
    if replace {
        *best = Some((rank, span));
    }
}

fn first_delimiter_candidate(s: &str) -> Option<&str> {
    let (start, open_ch, close_ch) = s.char_indices().find_map(|(i, ch)| match ch {
        '{' => Some((i, '{', '}')),
        '[' => Some((i, '[', ']')),
        _ => None,
    })?;
    if let Some(end) = scan_balanced_span(s, start, open_ch, close_ch) {
        Some(&s[start..=end])
    } else {
        Some(&s[start..])
    }
}

/// Extracts the first/best string-aware balanced JSON object (`{...}`) or array (`[...]`),
/// stripping optional markdown code fences and surrounding commentary.
pub fn extract_json_str(raw: &str) -> &str {
    let cleaned = strip_code_fences(raw);
    let trimmed = raw.trim();

    let best_cleaned = best_candidate_in_slice(cleaned);
    let best = if cleaned != trimmed
        && !matches!(
            best_cleaned,
            Some((
                CandidateRank::Tier1Structured
                    | CandidateRank::Tier2MultiArray
                    | CandidateRank::MalformedSubstantial,
                _
            ))
        ) {
        let best_trimmed = best_candidate_in_slice(trimmed);
        match (best_cleaned, best_trimmed) {
            (Some((cr, cs)), Some((tr, ts))) => {
                if tr > cr {
                    Some((tr, ts))
                } else {
                    Some((cr, cs))
                }
            }
            (None, Some(t)) => Some(t),
            (c, None) => c,
        }
    } else {
        best_cleaned
    };

    best.map(|(_, span)| span)
        .or_else(|| first_delimiter_candidate(cleaned))
        .unwrap_or(cleaned)
}

const MAX_REPAIR_EXCERPT_CHARS: usize = 3_000;

fn truncate_repair_excerpt(raw: &str) -> String {
    let char_count = raw.chars().count();
    if char_count <= MAX_REPAIR_EXCERPT_CHARS {
        return raw.to_string();
    }
    let head_end = raw
        .char_indices()
        .nth(1_800)
        .map(|(i, _)| i)
        .unwrap_or(raw.len());
    let tail_start = raw
        .char_indices()
        .nth(char_count.saturating_sub(1_000))
        .map(|(i, _)| i)
        .unwrap_or(0);
    format!(
        "{}\n...[truncated {} chars]...\n{}",
        &raw[..head_end],
        char_count - 2_800,
        &raw[tail_start..]
    )
}

fn push_repair_turn(
    conversation: &mut Vec<ChatMessage>,
    previous_content: String,
    feedback: String,
) {
    let assistant_content = if previous_content.trim().is_empty() {
        "[empty response]".to_string()
    } else {
        truncate_repair_excerpt(&previous_content)
    };
    conversation.push(ChatMessage {
        role: ChatRole::Assistant,
        content: assistant_content,
    });
    conversation.push(ChatMessage {
        role: ChatRole::User,
        content: feedback,
    });
}

fn has_closing_math_in_json_string(mut iter: std::iter::Peekable<std::str::Chars<'_>>, delim_len: usize) -> bool {
    while let Some(ch) = iter.next() {
        if ch == '"' {
            return false;
        }
        if ch == '\\' {
            let _ = iter.next();
            continue;
        }
        if ch == '$' {
            let mut run = 1usize;
            while iter.peek() == Some(&'$') {
                iter.next();
                run += 1;
            }
            if run == delim_len {
                return true;
            }
        }
    }
    false
}

fn is_unambiguous_latex_control_cmd(
    esc_ch: char,
    cmd_rest: &str,
    after_cmd: Option<char>,
) -> bool {
    if cmd_rest.is_empty() {
        return false;
    }
    match esc_ch {
        'f' => matches!(cmd_rest, "rac" | "orall" | "lat" | "rown"),
        'b' => {
            matches!(
                cmd_rest,
                "eta"
                    | "inom"
                    | "oxed"
                    | "mod"
                    | "ackslash"
                    | "ullet"
                    | "ot"
                    | "igcup"
                    | "igcap"
                    | "igoplus"
                    | "igotimes"
                    | "igsqcup"
                    | "igvee"
                    | "igwedge"
                    | "igl"
                    | "igr"
                    | "iggl"
                    | "iggr"
            ) || (matches!(cmd_rest, "egin" | "ar") && after_cmd == Some('{'))
        }
        'n' => matches!(
            cmd_rest,
            "eq"
                | "abla"
                | "u"
                | "otin"
                | "atural"
                | "earrow"
                | "warrow"
                | "exists"
                | "leq"
                | "geq"
                | "prec"
                | "succ"
                | "sim"
                | "cong"
                | "equiv"
                | "subset"
                | "supset"
                | "subseteq"
                | "supseteq"
                | "parallel"
                | "vdash"
        ),
        't' => matches!(
            cmd_rest,
            "heta"
                | "au"
                | "imes"
                | "frac"
                | "ilde"
                | "riangle"
                | "riangleq"
                | "riangleleft"
                | "riangleright"
                | "herefore"
                | "ext"
                | "extbf"
                | "extit"
                | "extrm"
                | "extsf"
                | "exttt"
        ),
        'r' => {
            matches!(
                cmd_rest,
                "ightarrow"
                    | "ightleftarrows"
                    | "ightleftharpoons"
                    | "ightharpoonup"
                    | "ightharpoondown"
                    | "ightsquigarrow"
                    | "ho"
                    | "angle"
                    | "ceil"
                    | "floor"
                    | "Vert"
                    | "vert"
            ) || (cmd_rest == "ight"
                && after_cmd.is_some_and(|c| {
                    matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | '|' | '.' | '\\' | '/')
                }))
        }
        _ => false,
    }
}

fn is_math_scoped_latex_control_cmd(esc_ch: char, cmd_rest: &str) -> bool {
    if cmd_rest.is_empty() {
        return false;
    }
    match esc_ch {
        'f' => matches!(cmd_rest, "box"),
        'b' => matches!(cmd_rest, "ar" | "ig" | "igg" | "f" | "m" | "old" | "oldsymbol" | "ox" | "rev"),
        'n' => matches!(cmd_rest, "ot" | "eg" | "orm" | "i" | "mid" | "less" | "gtr"),
        't' => matches!(cmd_rest, "op" | "o" | "an" | "anh"),
        'r' => matches!(cmd_rest, "ight" | "m"),
        _ => false,
    }
}

/// Repairs invalid single-backslash LaTeX escapes (e.g. `\log`, `\sum`, `\alpha`, `\left`, `\,`)
/// inside JSON string literals when an LLM omits double-escaping, while avoiding false positives
/// on ordinary JSON control escapes followed by English words (such as `\nnote` or `\topen`).
pub fn repair_unescaped_latex_in_json(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 32);
    let mut chars = raw.chars().peekable();
    let mut in_string = false;
    let mut math_delim_len: Option<usize> = None;

    while let Some(ch) = chars.next() {
        if !in_string {
            if ch == '"' {
                in_string = true;
                math_delim_len = None;
            }
            out.push(ch);
            continue;
        }

        if ch == '"' {
            in_string = false;
            math_delim_len = None;
            out.push(ch);
            continue;
        }

        if ch == '$' {
            match math_delim_len {
                Some(2) if chars.peek() == Some(&'$') => {
                    chars.next();
                    out.push_str("$$");
                    math_delim_len = None;
                    continue;
                }
                Some(1) if chars.peek() != Some(&'$') => {
                    out.push('$');
                    math_delim_len = None;
                    continue;
                }
                None => {
                    if chars.peek() == Some(&'$') {
                        let mut after = chars.clone();
                        after.next();
                        if after.peek() != Some(&'$') && has_closing_math_in_json_string(after, 2) {
                            chars.next();
                            out.push_str("$$");
                            math_delim_len = Some(2);
                            continue;
                        }
                    } else if has_closing_math_in_json_string(chars.clone(), 1) {
                        out.push('$');
                        math_delim_len = Some(1);
                        continue;
                    }
                }
                _ => {}
            }
            out.push('$');
            continue;
        }

        if ch == '\\' {
            match chars.peek().copied() {
                Some('"' | '\\' | '/') => {
                    out.push('\\');
                    if let Some(next) = chars.next() {
                        out.push(next);
                    }
                }
                Some('b' | 'f' | 'n' | 'r' | 't') => {
                    let mut clone = chars.clone();
                    let esc_ch = clone.next().unwrap();
                    let mut cmd_rest = String::new();
                    let mut after_cmd = None;
                    for c in clone {
                        if c.is_ascii_alphabetic() {
                            cmd_rest.push(c);
                        } else {
                            after_cmd = Some(c);
                            break;
                        }
                    }
                    let looks_like_latex =
                        is_unambiguous_latex_control_cmd(esc_ch, &cmd_rest, after_cmd)
                            || (math_delim_len.is_some()
                                && is_math_scoped_latex_control_cmd(esc_ch, &cmd_rest));
                    if looks_like_latex {
                        out.push_str("\\\\");
                    } else {
                        out.push('\\');
                    }
                    if let Some(next) = chars.next() {
                        out.push(next);
                    }
                }
                Some('u') => {
                    let mut clone = chars.clone();
                    clone.next(); // consume 'u'
                    let hex_ok = (0..4).all(|_| clone.next().is_some_and(|c| c.is_ascii_hexdigit()));
                    if hex_ok {
                        out.push('\\');
                    } else {
                        out.push_str("\\\\");
                    }
                    if let Some(next) = chars.next() {
                        out.push(next);
                    }
                }
                Some(_) => {
                    // Invalid JSON escape like `\log`, `\sum`, `\pi`, `\{`, `\,` -> double the backslash
                    out.push_str("\\\\");
                    if let Some(next) = chars.next() {
                        out.push(next);
                    }
                }
                None => {
                    out.push_str("\\\\");
                }
            }
            continue;
        }

        out.push(ch);
    }

    out
}

pub async fn complete_json_with_repair<T, F>(
    provider: &dyn ChatProvider,
    model: &str,
    messages: &[ChatMessage],
    json_mode: bool,
    cancel: &CancellationToken,
    validate: F,
) -> AppResult<(T, Usage)>
where
    F: Fn(&str) -> Result<T, String> + Send + Sync,
{
    complete_json_with_repair_opts(
        provider,
        model,
        messages,
        json_mode,
        Some(0.2),
        None,
        cancel,
        validate,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn complete_json_with_repair_opts<T, F>(
    provider: &dyn ChatProvider,
    model: &str,
    messages: &[ChatMessage],
    json_mode: bool,
    temperature: Option<f32>,
    max_tokens: Option<u32>,
    cancel: &CancellationToken,
    validate: F,
) -> AppResult<(T, Usage)>
where
    F: Fn(&str) -> Result<T, String> + Send + Sync,
{
    let mut conversation = messages.to_vec();
    let mut total_usage = Usage::default();

    for attempt in 0..=MAX_REPAIR_RETRIES {
        if cancel.is_cancelled() {
            return Err(AppError::cancelled("Cancelled"));
        }

        let resp = provider
            .complete_text(
                TextCompletionRequest {
                    model: model.to_string(),
                    messages: conversation.clone(),
                    json_mode,
                    temperature,
                    max_tokens,
                },
                cancel.clone(),
            )
            .await?;

        if let Some(u) = resp.usage {
            total_usage.prompt_tokens = total_usage.prompt_tokens.saturating_add(u.prompt_tokens);
            total_usage.completion_tokens = total_usage
                .completion_tokens
                .saturating_add(u.completion_tokens);
        }

        let candidate = extract_json_str(&resp.content);
        let repaired_candidate;
        let effective_candidate = if serde_json::from_str::<serde_json::Value>(candidate).is_ok() {
            candidate
        } else {
            repaired_candidate = repair_unescaped_latex_in_json(candidate);
            if serde_json::from_str::<serde_json::Value>(&repaired_candidate).is_ok() {
                repaired_candidate.as_str()
            } else {
                candidate
            }
        };
        match serde_json::from_str::<serde_json::Value>(effective_candidate) {
            Ok(_) => match validate(effective_candidate) {
                Ok(parsed) => return Ok((parsed, total_usage)),
                Err(schema_err) => {
                    if attempt == MAX_REPAIR_RETRIES {
                        return Err(AppError::json_invalid(format!(
                            "JSON failed schema validation after {MAX_REPAIR_RETRIES} repair retries: {schema_err}"
                        )));
                    }
                    conversation = messages.to_vec();
                    push_repair_turn(
                        &mut conversation,
                        resp.content,
                        format!(
                            "Your previous JSON failed validation: {schema_err}. Please return ONLY corrected valid JSON matching the requested schema, with no markdown fences or extra prose."
                        ),
                    );
                }
            },
            Err(parse_err) => {
                if attempt == MAX_REPAIR_RETRIES {
                    return Err(AppError::json_invalid(format!(
                        "Malformed JSON after {MAX_REPAIR_RETRIES} repair retries: {parse_err}"
                    )));
                }
                conversation = messages.to_vec();
                push_repair_turn(
                    &mut conversation,
                    resp.content,
                    format!(
                        "Your previous response was not valid JSON ({parse_err}). Please return ONLY valid JSON matching the requested schema, with no markdown fences or extra prose."
                    ),
                );
            }
        }
    }

    Err(AppError::json_invalid("JSON repair retries exhausted"))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use serde::Deserialize;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    use super::*;
    use crate::llm::gateway::{LlmGateway, RetryConfig};
    use crate::llm::transport::DirectHttpTransport;
    use crate::providers::{ProviderConfig, ProviderKind};

    #[derive(Debug, Deserialize, PartialEq)]
    struct SampleOut {
        title: String,
        count: u32,
    }

    struct SequenceResponder {
        calls: Arc<AtomicUsize>,
        bodies: Vec<serde_json::Value>,
    }

    impl Respond for SequenceResponder {
        fn respond(&self, _req: &Request) -> ResponseTemplate {
            let idx = self.calls.fetch_add(1, Ordering::SeqCst);
            let body = self
                .bodies
                .get(idx)
                .unwrap_or_else(|| self.bodies.last().unwrap());
            ResponseTemplate::new(200).set_body_json(body)
        }
    }

    fn make_provider(uri: &str) -> Arc<dyn ChatProvider> {
        let gateway = LlmGateway::with_transport(
            Arc::new(DirectHttpTransport::new(crate::http_client())),
            RetryConfig::no_retry(),
            5,
        );
        gateway.provider_for(
            &ProviderConfig {
                id: "p1".to_string(),
                kind: ProviderKind::OpenaiCompatible,
                base_url: uri.to_string(),
                api_key: "sk-test".to_string(),
            },
            HashMap::new(),
        )
    }

    #[test]
    fn extract_json_str_ignores_braces_in_prose_and_strings() {
        let raw = r#"Sure! Note {do not match this} is prose:
```json
{"title": "Brace } inside string", "count": 2}
```
Trailing {extra} note."#;
        let extracted = extract_json_str(raw);
        let parsed: SampleOut = serde_json::from_str(extracted).unwrap();
        assert_eq!(
            parsed,
            SampleOut {
                title: "Brace } inside string".to_string(),
                count: 2
            }
        );
    }

    #[tokio::test]
    async fn complete_json_with_repair_succeeds_in_0_1_and_2_retries() {
        // 0 retries
        let server = MockServer::start().await;
        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceResponder {
                calls: Arc::clone(&calls),
                bodies: vec![serde_json::json!({
                    "choices": [{"message": {"content": "```json\n{\"title\":\"ok\",\"count\":1}\n```"}}],
                    "usage": {"prompt_tokens": 10, "completion_tokens": 5}
                })],
            })
            .mount(&server)
            .await;

        let provider = make_provider(&server.uri());
        let msgs = vec![ChatMessage {
            role: ChatRole::User,
            content: "Give JSON".to_string(),
        }];
        let (out, usage) = complete_json_with_repair(
            provider.as_ref(),
            "gpt-4o",
            &msgs,
            true,
            &CancellationToken::new(),
            |s| serde_json::from_str::<SampleOut>(s).map_err(|e| e.to_string()),
        )
        .await
        .unwrap();
        assert_eq!(out.count, 1);
        assert_eq!(usage, Usage { prompt_tokens: 10, completion_tokens: 5 });
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // 1 repair (malformed JSON then fixed)
        server.reset().await;
        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceResponder {
                calls: Arc::clone(&calls),
                bodies: vec![
                    serde_json::json!({
                        "choices": [{"message": {"content": "{not valid json"}}],
                        "usage": {"prompt_tokens": 12, "completion_tokens": 4}
                    }),
                    serde_json::json!({
                        "choices": [{"message": {"content": "{\"title\":\"fixed\",\"count\":2}"}}],
                        "usage": {"prompt_tokens": 20, "completion_tokens": 6}
                    }),
                ],
            })
            .mount(&server)
            .await;

        let (out, usage) = complete_json_with_repair(
            provider.as_ref(),
            "gpt-4o",
            &msgs,
            false,
            &CancellationToken::new(),
            |s| serde_json::from_str::<SampleOut>(s).map_err(|e| e.to_string()),
        )
        .await
        .unwrap();
        assert_eq!(out.title, "fixed");
        assert_eq!(usage, Usage { prompt_tokens: 32, completion_tokens: 10 });
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        // 2 repairs (schema mismatch twice, valid on 3rd)
        server.reset().await;
        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceResponder {
                calls: Arc::clone(&calls),
                bodies: vec![
                    serde_json::json!({
                        "choices": [{"message": {"content": "{\"title\":\"\",\"count\":0}"}}],
                        "usage": {"prompt_tokens": 10, "completion_tokens": 3}
                    }),
                    serde_json::json!({
                        "choices": [{"message": {"content": "{\"title\":\"ok\",\"count\":0}"}}],
                        "usage": {"prompt_tokens": 15, "completion_tokens": 4}
                    }),
                    serde_json::json!({
                        "choices": [{"message": {"content": "{\"title\":\"ok\",\"count\":3}"}}],
                        "usage": {"prompt_tokens": 20, "completion_tokens": 5}
                    }),
                ],
            })
            .mount(&server)
            .await;

        let (out, usage) = complete_json_with_repair(
            provider.as_ref(),
            "gpt-4o",
            &msgs,
            false,
            &CancellationToken::new(),
            |s| {
                let v: SampleOut = serde_json::from_str(s).map_err(|e| e.to_string())?;
                if v.title.is_empty() || v.count == 0 {
                    return Err("title must be non-empty and count > 0".to_string());
                }
                Ok(v)
            },
        )
        .await
        .unwrap();
        assert_eq!(out.count, 3);
        assert_eq!(usage, Usage { prompt_tokens: 45, completion_tokens: 12 });
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn complete_json_with_repair_fails_after_two_retries() {
        let server = MockServer::start().await;
        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceResponder {
                calls: Arc::clone(&calls),
                bodies: vec![serde_json::json!({
                    "choices": [{"message": {"content": "still broken {"}}],
                    "usage": {"prompt_tokens": 5, "completion_tokens": 2}
                })],
            })
            .mount(&server)
            .await;

        let provider = make_provider(&server.uri());
        let msgs = vec![ChatMessage {
            role: ChatRole::User,
            content: "Give JSON".to_string(),
        }];
        let err = complete_json_with_repair(
            provider.as_ref(),
            "gpt-4o",
            &msgs,
            false,
            &CancellationToken::new(),
            |s| serde_json::from_str::<SampleOut>(s).map_err(|e| e.to_string()),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "json_invalid");
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn strip_code_fences_and_extract_preserve_json_with_triple_backticks() {
        let raw = r#"{"title":"Python Demo","body":"```python\nprint(1)\n```"}"#;
        assert_eq!(strip_code_fences(raw), raw);
        let extracted = extract_json_str(raw);
        let parsed: serde_json::Value = serde_json::from_str(extracted).unwrap();
        assert_eq!(parsed["title"], "Python Demo");
        assert_eq!(parsed["body"], "```python\nprint(1)\n```");

        let fenced = "```json\n{\"title\":\"Python Demo\",\"body\":\"```python\\nprint(1)\\n```\"}\n```";
        let extracted_fenced = extract_json_str(fenced);
        let parsed_fenced: serde_json::Value = serde_json::from_str(extracted_fenced).unwrap();
        assert_eq!(parsed_fenced["title"], "Python Demo");
        assert_eq!(parsed_fenced["body"], "```python\nprint(1)\n```");
    }

    #[test]
    fn extract_json_str_skips_prose_brackets_and_braces() {
        let raw = "Note [1]: See {below} for output.\n{\"title\":\"T\",\"body\":\"B\"}";
        let extracted = extract_json_str(raw);
        assert_eq!(extracted, "{\"title\":\"T\",\"body\":\"B\"}");
        let parsed: serde_json::Value = serde_json::from_str(extracted).unwrap();
        assert_eq!(parsed["title"], "T");
        assert_eq!(parsed["body"], "B");

        let raw_array = "Note [1]: See {below}.\n[{\"title\":\"Ch1\"}]";
        assert_eq!(extract_json_str(raw_array), "[{\"title\":\"Ch1\"}]");
    }

    struct AnthropicEmptyRepairResponder {
        calls: Arc<AtomicUsize>,
    }

    impl Respond for AnthropicEmptyRepairResponder {
        fn respond(&self, req: &Request) -> ResponseTemplate {
            let idx = self.calls.fetch_add(1, Ordering::SeqCst);
            if idx == 0 {
                return ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "content": [{"type": "thinking", "thinking": "hmm"}],
                    "usage": {"input_tokens": 10, "output_tokens": 5}
                }));
            }

            let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            let msgs = body["messages"].as_array().unwrap();
            for m in msgs {
                if let Some(s) = m["content"].as_str()
                    && s.trim().is_empty()
                {
                    return ResponseTemplate::new(400).set_body_string(
                        "messages: text content blocks must be non-empty",
                    );
                }
            }

            ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "content": [{"type": "text", "text": "{\"title\":\"ok\",\"count\":4}"}],
                "usage": {"input_tokens": 18, "output_tokens": 7}
            }))
        }
    }

    #[tokio::test]
    async fn complete_json_with_repair_handles_empty_anthropic_response_without_empty_turn() {
        let server = MockServer::start().await;
        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .respond_with(AnthropicEmptyRepairResponder {
                calls: Arc::clone(&calls),
            })
            .mount(&server)
            .await;

        let gateway = LlmGateway::with_transport(
            Arc::new(DirectHttpTransport::new(crate::http_client())),
            RetryConfig::no_retry(),
            5,
        );
        let provider = gateway.provider_for(
            &ProviderConfig {
                id: "anth-1".to_string(),
                kind: ProviderKind::Anthropic,
                base_url: server.uri(),
                api_key: "sk-ant-test".to_string(),
            },
            HashMap::new(),
        );

        let msgs = vec![ChatMessage {
            role: ChatRole::User,
            content: "Give JSON".to_string(),
        }];
        let (out, usage) = complete_json_with_repair(
            provider.as_ref(),
            "claude-sonnet-4-20250514",
            &msgs,
            true,
            &CancellationToken::new(),
            |s| serde_json::from_str::<SampleOut>(s).map_err(|e| e.to_string()),
        )
        .await
        .unwrap();

        assert_eq!(
            out,
            SampleOut {
                title: "ok".to_string(),
                count: 4
            }
        );
        assert_eq!(
            usage,
            Usage {
                prompt_tokens: 28,
                completion_tokens: 12
            }
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn strip_code_fences_and_extract_handle_unclosed_outer_and_four_backtick_fences() {
        let unclosed_outer =
            "```json\n{\"title\":\"Demo\",\"body\":\"```python\\nprint(1)\\n```\\nMore text\"}";
        let stripped = strip_code_fences(unclosed_outer);
        assert_eq!(
            stripped,
            "{\"title\":\"Demo\",\"body\":\"```python\\nprint(1)\\n```\\nMore text\"}"
        );
        let extracted = extract_json_str(unclosed_outer);
        let parsed: serde_json::Value = serde_json::from_str(extracted).unwrap();
        assert_eq!(parsed["title"], "Demo");
        assert_eq!(parsed["body"], "```python\nprint(1)\n```\nMore text");

        let four_backticks =
            "````json\n{\"title\":\"Demo\",\"body\":\"```python\\nprint(1)\\n```\"}\n````";
        let stripped_four = strip_code_fences(four_backticks);
        assert_eq!(
            stripped_four,
            "{\"title\":\"Demo\",\"body\":\"```python\\nprint(1)\\n```\"}"
        );
        let parsed_four: serde_json::Value =
            serde_json::from_str(extract_json_str(four_backticks)).unwrap();
        assert_eq!(parsed_four["title"], "Demo");
        assert_eq!(parsed_four["body"], "```python\nprint(1)\n```");
    }

    #[test]
    fn strip_code_fences_and_extract_ignore_earlier_prose_fences() {
        let raw = "Example input:\n```\nhello\n```\nOutput JSON:\n{\"title\":\"Real\",\"count\":7}";
        assert_eq!(strip_code_fences(raw), raw);
        let parsed: SampleOut = serde_json::from_str(extract_json_str(raw)).unwrap();
        assert_eq!(
            parsed,
            SampleOut {
                title: "Real".to_string(),
                count: 7
            }
        );

        let leading_prose_fence =
            "```\nhello\n```\nOutput JSON:\n{\"title\":\"Real\",\"count\":7}";
        let parsed_leading: SampleOut =
            serde_json::from_str(extract_json_str(leading_prose_fence)).unwrap();
        assert_eq!(parsed_leading.count, 7);

        let prose_braces_fence =
            "Example:\n```\n{placeholder}\n```\nOutput JSON:\n{\"title\":\"Real\",\"count\":7}";
        let parsed_braces: SampleOut =
            serde_json::from_str(extract_json_str(prose_braces_fence)).unwrap();
        assert_eq!(parsed_braces.title, "Real");
    }

    #[test]
    fn extract_json_str_prefers_malformed_json_over_prose_footnote() {
        let malformed_obj = "Note [1]: Here is your JSON:\n{\"title\": \"T\", \"count\": 2,}";
        assert_eq!(
            extract_json_str(malformed_obj),
            "{\"title\": \"T\", \"count\": 2,}"
        );

        let truncated_arr = "Note [1]: [10, 20";
        assert_eq!(extract_json_str(truncated_arr), "[10, 20");
    }

    #[tokio::test]
    async fn complete_json_with_repair_repairs_truncated_array_after_prose_footnote() {
        let server = MockServer::start().await;
        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceResponder {
                calls: Arc::clone(&calls),
                bodies: vec![
                    serde_json::json!({
                        "choices": [{"message": {"content": "Note [1]: [10, 20"}}],
                        "usage": {"prompt_tokens": 10, "completion_tokens": 4}
                    }),
                    serde_json::json!({
                        "choices": [{"message": {"content": "[10, 20, 30]"}}],
                        "usage": {"prompt_tokens": 18, "completion_tokens": 6}
                    }),
                ],
            })
            .mount(&server)
            .await;

        let provider = make_provider(&server.uri());
        let msgs = vec![ChatMessage {
            role: ChatRole::User,
            content: "Return JSON array of u32".to_string(),
        }];
        let (out, usage) = complete_json_with_repair(
            provider.as_ref(),
            "gpt-4o",
            &msgs,
            false,
            &CancellationToken::new(),
            |s| serde_json::from_str::<Vec<u32>>(s).map_err(|e| e.to_string()),
        )
        .await
        .unwrap();
        assert_eq!(out, vec![10, 20, 30]);
        assert_eq!(
            usage,
            Usage {
                prompt_tokens: 28,
                completion_tokens: 10
            }
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn extract_json_str_prefers_first_structured_json_and_multi_element_array() {
        let trailing_example = "{\"title\":\"Real\",\"count\":1}\nNote: do not output an example like {\"title\":\"Wrong Example Payload\",\"count\":999,\"extra\":\"more prose padding\"}";
        let parsed: SampleOut = serde_json::from_str(extract_json_str(trailing_example)).unwrap();
        assert_eq!(
            parsed,
            SampleOut {
                title: "Real".to_string(),
                count: 1
            }
        );

        let string_tag_before_array = "See [\"section\"] below: [1, 2, 3]";
        assert_eq!(extract_json_str(string_tag_before_array), "[1, 2, 3]");
        let arr: Vec<u32> =
            serde_json::from_str(extract_json_str(string_tag_before_array)).unwrap();
        assert_eq!(arr, vec![1, 2, 3]);

        assert_eq!(extract_json_str("Answer: [42]"), "[42]");
    }

    #[tokio::test]
    async fn complete_json_with_repair_retries_truncated_outer_json_with_valid_nested_child() {
        let truncated_outer = "{\"title\":\"Outer\",\"nested\":{\"title\":\"Inner\",\"count\":99},\"count\":";
        assert_eq!(extract_json_str(truncated_outer), truncated_outer);

        let server = MockServer::start().await;
        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceResponder {
                calls: Arc::clone(&calls),
                bodies: vec![
                    serde_json::json!({
                        "choices": [{"message": {"content": truncated_outer}}],
                        "usage": {"prompt_tokens": 10, "completion_tokens": 5}
                    }),
                    serde_json::json!({
                        "choices": [{"message": {"content": "{\"title\":\"Outer\",\"count\":1}"}}],
                        "usage": {"prompt_tokens": 18, "completion_tokens": 6}
                    }),
                ],
            })
            .mount(&server)
            .await;

        let provider = make_provider(&server.uri());
        let msgs = vec![ChatMessage {
            role: ChatRole::User,
            content: "Return JSON".to_string(),
        }];
        let (out, usage) = complete_json_with_repair(
            provider.as_ref(),
            "gpt-4o",
            &msgs,
            true,
            &CancellationToken::new(),
            |s| serde_json::from_str::<SampleOut>(s).map_err(|e| e.to_string()),
        )
        .await
        .unwrap();
        assert_eq!(
            out,
            SampleOut {
                title: "Outer".to_string(),
                count: 1
            }
        );
        assert_eq!(
            usage,
            Usage {
                prompt_tokens: 28,
                completion_tokens: 11
            }
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn complete_json_with_repair_does_not_drop_chapters_on_truncated_outline_envelope() {
        #[derive(Debug, Deserialize, PartialEq)]
        #[serde(rename_all = "camelCase")]
        struct TestOutlineItem {
            title: String,
            level: u8,
            page_start: i32,
            page_end: Option<i32>,
        }
        #[derive(Debug, Deserialize)]
        struct TestOutlineEnvelope {
            outline: Vec<TestOutlineItem>,
        }

        let truncated_book = "{\"title\":\"Book\",\"outline\":[{\"title\":\"Ch1\",\"level\":1,\"pageStart\":1,\"pageEnd\":4}],\"trailing\":";
        assert_eq!(extract_json_str(truncated_book), truncated_book);

        let truncated_env = "{\"outline\":[{\"title\":\"Ch1\",\"level\":1,\"pageStart\":1,\"pageEnd\":4}],\"appendix\":[{\"title\":\"Ch2\",\"level\":1,\"pageStart\":5";
        let repaired_env = "{\"outline\":[{\"title\":\"Ch1\",\"level\":1,\"pageStart\":1,\"pageEnd\":4},{\"title\":\"Ch2\",\"level\":1,\"pageStart\":5,\"pageEnd\":8}]}";

        let server = MockServer::start().await;
        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceResponder {
                calls: Arc::clone(&calls),
                bodies: vec![
                    serde_json::json!({
                        "choices": [{"message": {"content": truncated_env}}],
                        "usage": {"prompt_tokens": 12, "completion_tokens": 6}
                    }),
                    serde_json::json!({
                        "choices": [{"message": {"content": repaired_env}}],
                        "usage": {"prompt_tokens": 22, "completion_tokens": 9}
                    }),
                ],
            })
            .mount(&server)
            .await;

        let provider = make_provider(&server.uri());
        let msgs = vec![ChatMessage {
            role: ChatRole::User,
            content: "Extract outline".to_string(),
        }];
        let (items, _) = complete_json_with_repair(
            provider.as_ref(),
            "gpt-4o",
            &msgs,
            true,
            &CancellationToken::new(),
            |s| {
                if let Ok(env) = serde_json::from_str::<TestOutlineEnvelope>(s) {
                    Ok(env.outline)
                } else if let Ok(arr) = serde_json::from_str::<Vec<TestOutlineItem>>(s) {
                    Ok(arr)
                } else {
                    Err("invalid outline".to_string())
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "Ch1");
        assert_eq!(items[1].title, "Ch2");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn extract_json_str_finds_valid_json_inside_stray_prose_braces_and_brackets() {
        let stray_braces = "Note {unclosed prefix:\n{\"title\":\"Real\",\"count\":7}\nend}";
        assert_eq!(
            extract_json_str(stray_braces),
            "{\"title\":\"Real\",\"count\":7}"
        );
        let parsed: SampleOut = serde_json::from_str(extract_json_str(stray_braces)).unwrap();
        assert_eq!(
            parsed,
            SampleOut {
                title: "Real".to_string(),
                count: 7
            }
        );

        let stray_brackets = "[see {\"title\":\"Real\",\"count\":7}]";
        assert_eq!(
            extract_json_str(stray_brackets),
            "{\"title\":\"Real\",\"count\":7}"
        );

        let stray_numbered_brackets = "[1: see {\"title\":\"Real\",\"count\":7}]";
        assert_eq!(
            extract_json_str(stray_numbered_brackets),
            "{\"title\":\"Real\",\"count\":7}"
        );

        let stray_before_truncated = "Note {unclosed prefix: [10, 20";
        assert_eq!(extract_json_str(stray_before_truncated), "[10, 20");
    }

    #[test]
    fn extract_json_str_ranks_empty_object_below_real_json_and_malformed_array() {
        let empty_before_real = "Do not return {} — return:\n{\"title\":\"Real\",\"count\":1}";
        assert_eq!(
            extract_json_str(empty_before_real),
            "{\"title\":\"Real\",\"count\":1}"
        );

        let empty_before_malformed = "If empty use {}, otherwise:\n[10, 20";
        assert_eq!(extract_json_str(empty_before_malformed), "[10, 20");

        let empty_before_array = "Do not return {} — return:\n[1, 2, 3]";
        assert_eq!(extract_json_str(empty_before_array), "[1, 2, 3]");

        assert_eq!(extract_json_str("Answer: {}"), "{}");
    }

    #[test]
    fn extract_json_str_preserves_malformed_json_across_unescaped_fence_line() {
        let unclosed_unescaped = "```json\n{\"title\":\"Demo\",\"body\":\"line1\n```\nline2\"}";
        assert_eq!(
            extract_json_str(unclosed_unescaped),
            "{\"title\":\"Demo\",\"body\":\"line1\n```\nline2\"}"
        );

        let closed_unescaped = "```json\n{\"title\":\"Demo\",\"body\":\"line1\n```\nline2\"}\n```";
        assert_eq!(
            extract_json_str(closed_unescaped),
            "{\"title\":\"Demo\",\"body\":\"line1\n```\nline2\"}"
        );

        let normal_malformed_closed = "```json\n{\"a\": 1,\n```";
        assert_eq!(extract_json_str(normal_malformed_closed), "{\"a\": 1,");
    }

    #[test]
    fn extract_json_str_skips_bracketed_prose_with_scalar_comma_or_brace_prose() {
        let expected = "{\"title\":\"Real\",\"count\":1}";

        assert_eq!(
            extract_json_str("[10, see {\"title\":\"Real\",\"count\":1}]"),
            expected
        );
        assert_eq!(
            extract_json_str("[true, see {\"title\":\"Real\",\"count\":1}]"),
            expected
        );
        assert_eq!(
            extract_json_str("[\"Note\", see {\"title\":\"Real\",\"count\":1}]"),
            expected
        );
        assert_eq!(
            extract_json_str("See [10, see {\"title\":\"Real\",\"count\":1}"),
            expected
        );
        assert_eq!(
            extract_json_str("[{prose} see {\"title\":\"Real\",\"count\":1}]"),
            expected
        );
        assert_eq!(
            extract_json_str("[10, {prose} {\"title\":\"Real\",\"count\":1}]"),
            expected
        );
        assert_eq!(
            extract_json_str("[10, 20 see {\"title\":\"Real\",\"count\":1}]"),
            expected
        );
        assert_eq!(
            extract_json_str("[10, truefalse, {\"title\":\"Real\",\"count\":1}]"),
            expected
        );
        assert_eq!(
            extract_json_str("[10, 01, {\"title\":\"Real\",\"count\":1}]"),
            expected
        );

        // Preserve malformed outer spans for genuine truncated/corrupted JSON arrays.
        assert_eq!(extract_json_str("[10, 20"), "[10, 20");
        assert_eq!(extract_json_str("[10,"), "[10,");
        assert_eq!(extract_json_str("[10,]"), "[10,]");
        let scalar_then_obj = "[10, {\"title\":\"Inner\",\"count\":99}, \"x\"";
        assert_eq!(extract_json_str(scalar_then_obj), scalar_then_obj);
        let obj_trailing = "[{\"title\":\"Ch1\",\"level\":1,\"pageStart\":1,\"pageEnd\":4} trailing garbage]";
        assert_eq!(extract_json_str(obj_trailing), obj_trailing);
        let truncated_objs = "[{\"title\":\"Ch1\",\"level\":1,\"pageStart\":1,\"pageEnd\":4},{\"title\":\"Ch2\"";
        assert_eq!(extract_json_str(truncated_objs), truncated_objs);
        let nested_arr = "[[1, 2], [{\"title\":\"Inner\",\"count\":99}], [";
        assert_eq!(extract_json_str(nested_arr), nested_arr);

        // Depth cap prevents deep recursion on adversarial nested brackets.
        let deep_prose = format!("{}{}", "[".repeat(1024), "{prose} {\"title\":\"Real\",\"count\":1}");
        assert_eq!(extract_json_str(&deep_prose), expected);
    }

    #[tokio::test]
    async fn complete_json_with_repair_extracts_json_from_bracketed_prose_with_scalar_comma() {
        let server = MockServer::start().await;
        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceResponder {
                calls: Arc::clone(&calls),
                bodies: vec![serde_json::json!({
                    "choices": [{"message": {"content": "Note [10, see {\"title\":\"Real\",\"count\":1}]"}}],
                    "usage": {"prompt_tokens": 11, "completion_tokens": 7}
                })],
            })
            .mount(&server)
            .await;

        let provider = make_provider(&server.uri());
        let msgs = vec![ChatMessage {
            role: ChatRole::User,
            content: "Return JSON".to_string(),
        }];
        let (out, usage) = complete_json_with_repair(
            provider.as_ref(),
            "gpt-4o",
            &msgs,
            false,
            &CancellationToken::new(),
            |s| serde_json::from_str::<SampleOut>(s).map_err(|e| e.to_string()),
        )
        .await
        .unwrap();
        assert_eq!(
            out,
            SampleOut {
                title: "Real".to_string(),
                count: 1
            }
        );
        assert_eq!(
            usage,
            Usage {
                prompt_tokens: 11,
                completion_tokens: 7
            }
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn complete_json_with_repair_keeps_only_latest_bounded_failure_turn_and_repairs_latex_n() {
        let repaired = repair_unescaped_latex_in_json(r#"{"eq": "\nabla \cdot E + \nu \neq 0\nline2"}"#);
        let parsed: serde_json::Value = serde_json::from_str(&repaired).unwrap();
        assert_eq!(parsed["eq"], "\\nabla \\cdot E + \\nu \\neq 0\nline2");

        let server = MockServer::start().await;
        let big_bad = "x".repeat(6000);
        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceResponder {
                calls: Arc::clone(&calls),
                bodies: vec![
                    serde_json::json!({
                        "choices": [{"message": {"content": format!("BAD_ZERO_{big_bad}")}}],
                        "usage": {"prompt_tokens": 10, "completion_tokens": 5}
                    }),
                    serde_json::json!({
                        "choices": [{"message": {"content": format!("BAD_ONE_{big_bad}")}}],
                        "usage": {"prompt_tokens": 10, "completion_tokens": 5}
                    }),
                    serde_json::json!({
                        "choices": [{"message": {"content": "{\"title\":\"ok\",\"count\":3}"}}],
                        "usage": {"prompt_tokens": 10, "completion_tokens": 5}
                    }),
                ],
            })
            .mount(&server)
            .await;

        let provider = make_provider(&server.uri());
        let msgs = vec![ChatMessage {
            role: ChatRole::User,
            content: "Return JSON".to_string(),
        }];
        let (out, _usage) = complete_json_with_repair(
            provider.as_ref(),
            "gpt-4o",
            &msgs,
            false,
            &CancellationToken::new(),
            |s| serde_json::from_str::<SampleOut>(s).map_err(|e| e.to_string()),
        )
        .await
        .unwrap();
        assert_eq!(out.count, 3);

        let reqs = server.received_requests().await.unwrap();
        assert_eq!(reqs.len(), 3);
        let req2: serde_json::Value = serde_json::from_slice(&reqs[2].body).unwrap();
        let req2_msgs = req2["messages"].as_array().unwrap();
        assert_eq!(req2_msgs.len(), 3);
        let body_str = String::from_utf8_lossy(&reqs[2].body);
        assert!(!body_str.contains("BAD_ZERO_"));
        assert!(body_str.contains("BAD_ONE_"));
        assert!(body_str.contains("[truncated"));
    }

    #[test]
    fn repair_unescaped_latex_preserves_prose_newlines_and_tabs_while_fixing_math() {
        let raw = r#"{"prose": "line1\nnote: check\note\topen\nnormal\ttextbook\bargain col1\top", "math": "$A^\top \to B + \frac{\beta}{\tau} \times \binom{n}{k} \rightarrow \rho + \theta \text{ ok}$"}"#;
        let repaired = repair_unescaped_latex_in_json(raw);
        let parsed: serde_json::Value = serde_json::from_str(&repaired).unwrap();
        assert_eq!(
            parsed["prose"].as_str().unwrap(),
            "line1\nnote: check\note\topen\nnormal\ttextbook\u{0008}argain col1\top"
        );
        assert_eq!(
            parsed["math"].as_str().unwrap(),
            r"$A^\top \to B + \frac{\beta}{\tau} \times \binom{n}{k} \rightarrow \rho + \theta \text{ ok}$"
        );
    }
}
