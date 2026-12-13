fn is_illegal_text_control_char(ch: char) -> bool {
    let cp = ch as u32;
    (cp < 0x20 && !matches!(ch, '\n' | '\r' | '\t' | '\x08' | '\x0c'))
        || (0x7F..=0x9F).contains(&cp)
}

fn is_zero_width_or_bidi_noise(ch: char) -> bool {
    let cp = ch as u32;
    matches!(cp, 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0xFEFF)
}

fn is_private_use_char(ch: char) -> bool {
    let cp = ch as u32;
    (0xE000..=0xF8FF).contains(&cp)
}

fn is_extended_latin_mojibake_char(ch: char) -> bool {
    let cp = ch as u32;
    (0x00A1..=0x00FF).contains(&cp)
}

fn count_ext_latin_clusters(s: &str) -> (usize, usize) {
    let mut clusters = 0usize;
    let mut total = 0usize;
    let mut run = 0usize;
    for ch in s.chars() {
        if is_extended_latin_mojibake_char(ch) {
            total += 1;
            run += 1;
        } else {
            if run >= 2 {
                clusters += 1;
            }
            run = 0;
        }
    }
    if run >= 2 {
        clusters += 1;
    }
    (clusters, total)
}

fn is_meaningful_study_char(ch: char) -> bool {
    if ch.is_ascii_alphanumeric() {
        return true;
    }
    let cp = ch as u32;
    matches!(
        cp,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x3040..=0x30FF
            | 0x0370..=0x03FF
            | 0x2200..=0x22FF
    )
}

/// Sanitizes source RAG chunks before injecting them into LLM prompts so corrupted PDF CMap
/// bytes, PUA glyphs, or severe mojibake lines cannot trigger LLM token degeneration.
pub fn sanitize_source_chunk_for_prompt(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|&ch| {
            ch != '\u{FFFD}'
                && !is_private_use_char(ch)
                && !is_zero_width_or_bidi_noise(ch)
                && !(ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
        })
        .collect();

    let mut kept_lines: Vec<&str> = Vec::new();
    for line in cleaned.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            kept_lines.push("");
            continue;
        }
        let non_ws: Vec<char> = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
        let n = non_ws.len();
        if n >= 24 {
            let (clusters, ext_total) = count_ext_latin_clusters(trimmed);
            if clusters >= 3 && ext_total * 5 >= n {
                continue;
            }
            let is_md_border = trimmed
                .chars()
                .all(|c| matches!(c, '|' | '-' | ':' | '=' | '*' | '_' | ' ' | '\t'));
            if n >= 40 && !is_md_border {
                let meaningful = non_ws.iter().copied().filter(|&c| is_meaningful_study_char(c)).count();
                if meaningful * 4 < n {
                    continue;
                }
            }
        }
        kept_lines.push(line);
    }

    kept_lines.join("\n").trim().to_string()
}

fn classify_unrelated_script(ch: char) -> Option<u8> {
    let cp = ch as u32;
    match cp {
        0x0400..=0x04FF => Some(1),  // Cyrillic
        0x0600..=0x06FF => Some(2),  // Arabic
        0x0900..=0x097F => Some(3),  // Devanagari
        0x0980..=0x09FF => Some(4),  // Bengali
        0x0A00..=0x0DFF => Some(5),  // Indic (Gurmukhi..Malayalam)
        0x0E00..=0x0E7F => Some(6),  // Thai
        0x0F00..=0x0FFF => Some(7),  // Tibetan
        0x1000..=0x109F => Some(8),  // Myanmar
        0x10A0..=0x10FF => Some(9),  // Georgian
        0x1200..=0x137F => Some(10), // Ethiopic
        0x1780..=0x17FF => Some(11), // Khmer
        0xAC00..=0xD7AF => Some(12), // Hangul
        _ => None,
    }
}

fn is_markdown_fence_delimiter(trimmed: &str) -> Option<(char, usize)> {
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let len = trimmed.chars().take_while(|&c| c == first).count();
    if len < 3 {
        return None;
    }
    if first == '`' && trimmed[len..].contains('`') {
        return None;
    }
    Some((first, len))
}

fn is_markdown_fence_close(trimmed: &str, ch: char, open_len: usize) -> bool {
    let len = trimmed.chars().take_while(|&c| c == ch).count();
    len >= open_len && trimmed[len..].trim().is_empty()
}

fn find_inline_substring_repeat_loop(line: &str, min_repeats: usize) -> Option<(usize, usize, usize)> {
    let chars: Vec<char> = line.chars().collect();
    let n = chars.len();
    if n < 32 {
        return None;
    }
    let max_pat = (n / min_repeats).min(80);
    if max_pat < 4 {
        return None;
    }
    let mut i = 0usize;
    while i + 4 * min_repeats <= n {
        let mut matched_span: Option<(usize, usize)> = None;
        for pat_len in 4..=max_pat {
            if i + pat_len * min_repeats > n {
                break;
            }
            let pat = &chars[i..i + pat_len];
            // Skip pure Markdown table/rule spacing patterns
            if pat.iter().all(|c| matches!(c, ' ' | '-' | '|' | '=' | '*' | '_' | '.')) {
                continue;
            }
            let mut reps = 1usize;
            while i + (reps + 1) * pat_len <= n
                && chars[i + reps * pat_len..i + (reps + 1) * pat_len] == *pat
            {
                reps += 1;
            }
            if reps >= min_repeats {
                matched_span = Some((pat_len, reps));
                break;
            }
        }
        if let Some((pat_len, reps)) = matched_span {
            return Some((i, pat_len, reps));
        }
        i += 1;
    }
    None
}

/// Detects severe garbled output, UTF-8/GBK mojibake, runaway repetition loops, or sudden
/// unrelated-script gibberish collapse in generated LLM documents.
pub fn detect_garbled_llm_output(text: &str, out_lang: Option<&str>) -> Option<&'static str> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }

    // 1. Replacement chars / PUA / illegal control chars
    let mut non_ws = 0usize;
    let mut bad_chars = 0usize;
    for ch in trimmed.chars() {
        if !ch.is_whitespace() {
            non_ws += 1;
        }
        if ch == '\u{FFFD}' || is_private_use_char(ch) || is_illegal_text_control_char(ch) {
            bad_chars += 1;
        }
    }
    if bad_chars >= 6 || (non_ws >= 40 && bad_chars.saturating_mul(50) >= non_ws) {
        return Some("replacement_or_control_chars");
    }

    // 2. Classic UTF-8/GBK double-encoding mojibake bursts
    if trimmed.matches("锟斤拷").count() >= 2 || trimmed.matches("烫烫烫").count() >= 2 {
        return Some("mojibake_sequence");
    }
    const UTF8_AS_LATIN1_TOKENS: &[&str] = &[
        "Ã¤", "Ã¥", "Ã¦", "Ã§", "Ã¨", "Ã©", "Ãª", "Ã«", "Ã¬", "Ã\u{AD}", "Ã®", "Ã¯", "çš„", "åœ¨",
        "ä¸º", "ä»¥", "æ˜¯", "äº†", "å’Œ",
    ];
    let mojibake_hits: usize = UTF8_AS_LATIN1_TOKENS
        .iter()
        .map(|tok| trimmed.matches(tok).count())
        .sum();
    if mojibake_hits >= 6 {
        return Some("mojibake_sequence");
    }

    let check_unrelated_script = out_lang.is_some_and(|l| {
        let lower = l.trim().to_ascii_lowercase();
        lower.starts_with("zh") || lower.starts_with("en")
    });

    // 3. Line/paragraph scan outside fenced code blocks
    let mut open_fence: Option<(char, usize)> = None;
    let mut prev_line_norm = String::new();
    let mut same_line_run = 0usize;
    let mut ext_clusters_total = 0usize;
    let mut ext_chars_total = 0usize;
    let mut para_buf = String::new();

    let flush_para = |para: &mut String| -> Option<&'static str> {
        if !check_unrelated_script || para.is_empty() {
            para.clear();
            return None;
        }
        let mut p_non_ws = 0usize;
        let mut unrelated_count = 0usize;
        let mut script_mask: u16 = 0;
        for ch in para.chars() {
            if !ch.is_whitespace() {
                p_non_ws += 1;
            }
            if let Some(script_id) = classify_unrelated_script(ch) {
                unrelated_count += 1;
                script_mask |= 1u16 << script_id;
            }
        }
        para.clear();
        let distinct_scripts = script_mask.count_ones();
        if unrelated_count >= 24
            && unrelated_count.saturating_mul(100) >= p_non_ws.saturating_mul(15)
            && (distinct_scripts >= 2 || unrelated_count >= 32)
        {
            return Some("unexpected_script_gibberish");
        }
        None
    };

    for line in trimmed.lines() {
        let line_trim = line.trim();
        if let Some((fch, flen)) = open_fence {
            if is_markdown_fence_close(line_trim, fch, flen) {
                open_fence = None;
            }
            continue;
        }
        if let Some(fence) = is_markdown_fence_delimiter(line_trim) {
            if let Some(reason) = flush_para(&mut para_buf) {
                return Some(reason);
            }
            open_fence = Some(fence);
            same_line_run = 0;
            prev_line_norm.clear();
            continue;
        }

        if line_trim.is_empty() {
            if let Some(reason) = flush_para(&mut para_buf) {
                return Some(reason);
            }
            continue;
        }

        para_buf.push_str(line_trim);
        para_buf.push(' ');

        let (c, t) = count_ext_latin_clusters(line_trim);
        ext_clusters_total += c;
        ext_chars_total += t;

        // Single non-decorative character repeated >= 45 times consecutively
        let mut last_ch: Option<char> = None;
        let mut ch_run = 0usize;
        for ch in line_trim.chars() {
            if Some(ch) == last_ch {
                ch_run += 1;
                if ch_run >= 45
                    && !matches!(
                        ch,
                        '-' | '=' | '*' | '_' | '#' | ' ' | '~' | '`' | '.' | '|' | '+' | '0'
                    )
                {
                    return Some("runaway_repetition");
                }
            } else {
                last_ch = Some(ch);
                ch_run = 1;
            }
        }

        // Consecutive duplicate non-empty lines (>= 8 in a row)
        let is_border = line_trim
            .chars()
            .all(|ch| matches!(ch, '|' | '-' | ':' | '=' | '*' | '_' | ' '));
        if !is_border && line_trim.chars().count() >= 8 {
            if line_trim == prev_line_norm {
                same_line_run += 1;
                if same_line_run >= 8 {
                    return Some("runaway_repetition");
                }
            } else {
                prev_line_norm.clear();
                prev_line_norm.push_str(line_trim);
                same_line_run = 1;
            }
        } else {
            same_line_run = 0;
            prev_line_norm.clear();
        }

        // Inline consecutive phrase repeat loop (>= 8 consecutive repeats)
        if line_trim.chars().count() >= 48
            && find_inline_substring_repeat_loop(line_trim, 8).is_some()
        {
            return Some("runaway_repetition");
        }
    }

    if let Some(reason) = flush_para(&mut para_buf) {
        return Some(reason);
    }

    if ext_clusters_total >= 4 && ext_chars_total >= 12 {
        return Some("mojibake_sequence");
    }

    None
}

fn collapse_inline_repeat_loops(line: &str) -> String {
    if line.chars().count() < 36 {
        return line.to_string();
    }
    let mut current = line.to_string();
    for _ in 0..4 {
        let Some((char_start, pat_len, reps)) = find_inline_substring_repeat_loop(&current, 6)
        else {
            break;
        };
        let chars: Vec<char> = current.chars().collect();
        let keep_end = char_start + pat_len;
        let skip_end = char_start + pat_len * reps;
        let mut rebuilt = String::with_capacity(current.len());
        for &ch in &chars[..keep_end] {
            rebuilt.push(ch);
        }
        for &ch in &chars[skip_end..] {
            rebuilt.push(ch);
        }
        current = rebuilt;
    }
    current
}

/// Cleans stray replacement/PUA/illegal control characters, collapses runaway repetition loops,
/// and auto-closes any unclosed fenced code blocks or `$$` display math blocks so a truncated or
/// noisy step output cannot corrupt downstream sections when concatenated.
pub fn sanitize_generated_markdown(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|&ch| {
            ch != '\u{FFFD}'
                && !is_private_use_char(ch)
                && !is_zero_width_or_bidi_noise(ch)
                && !is_illegal_text_control_char(ch)
        })
        .collect();

    let mut out_lines: Vec<String> = Vec::new();
    let mut open_fence: Option<(char, usize)> = None;
    let mut in_display_math = false;
    let mut prev_line = String::new();
    let mut dup_run = 0usize;

    for line in cleaned.split('\n') {
        let line_no_cr = line.trim_end_matches('\r');
        let trimmed = line_no_cr.trim();

        if let Some((fch, flen)) = open_fence {
            out_lines.push(line_no_cr.to_string());
            if is_markdown_fence_close(trimmed, fch, flen) {
                open_fence = None;
            }
            continue;
        }

        if let Some(fence) = is_markdown_fence_delimiter(trimmed) {
            if in_display_math {
                out_lines.push("$$".to_string());
                in_display_math = false;
            }
            open_fence = Some(fence);
            dup_run = 0;
            prev_line.clear();
            out_lines.push(line_no_cr.to_string());
            continue;
        }

        if trimmed == "$$" {
            in_display_math = !in_display_math;
            dup_run = 0;
            prev_line.clear();
            out_lines.push(line_no_cr.to_string());
            continue;
        }

        if in_display_math {
            let is_heading = trimmed.starts_with('#')
                && trimmed
                    .bytes()
                    .find(|&b| b != b'#')
                    .is_some_and(|b| b == b' ' || b == b'\t');
            let is_hr = trimmed.len() >= 3
                && (trimmed.bytes().all(|b| b == b'-' || b == b' ')
                    || trimmed.bytes().all(|b| b == b'*' || b == b' '))
                && trimmed.bytes().filter(|b| !b.is_ascii_whitespace()).count() >= 3;
            if is_heading || is_hr {
                out_lines.push("$$".to_string());
                in_display_math = false;
            }
        }

        let collapsed = if in_display_math {
            line_no_cr.to_string()
        } else {
            collapse_inline_repeat_loops(line_no_cr)
        };
        let collapsed_trim = collapsed.trim();

        let is_border = collapsed_trim
            .chars()
            .all(|ch| matches!(ch, '|' | '-' | ':' | '=' | '*' | '_' | ' '));
        if !in_display_math && !is_border && collapsed_trim.chars().count() >= 8 {
            if collapsed_trim == prev_line {
                dup_run += 1;
                if dup_run >= 6 {
                    continue;
                }
            } else {
                prev_line.clear();
                prev_line.push_str(collapsed_trim);
                dup_run = 1;
            }
        } else {
            dup_run = 0;
            prev_line.clear();
        }

        out_lines.push(collapsed);
    }

    if in_display_math {
        out_lines.push("$$".to_string());
    }
    if let Some((fch, flen)) = open_fence {
        out_lines.push(std::iter::repeat_n(fch, flen).collect());
    }

    out_lines.join("\n")
}
