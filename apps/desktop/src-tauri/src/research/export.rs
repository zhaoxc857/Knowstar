use std::path::PathBuf;

use rusqlite::Connection;

use crate::error::{AppError, AppResult};
use crate::export::{ExportFormat, ExportResult};
use crate::tasks::artifact_get;

fn has_unescaped_trailing_pipe(s: &str) -> bool {
    if !s.ends_with('|') {
        return false;
    }
    let backslashes = s[..s.len() - 1]
        .chars()
        .rev()
        .take_while(|&c| c == '\\')
        .count();
    backslashes % 2 == 0
}

fn parse_md_table_row(line: &str) -> Option<Vec<String>> {
    let trimmed = line.trim();
    if trimmed.is_empty() || !trimmed.contains('|') {
        return None;
    }
    let has_leading_pipe = trimmed.starts_with('|');
    let without_lead = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let inner = if has_unescaped_trailing_pipe(without_lead) {
        &without_lead[..without_lead.len() - 1]
    } else {
        without_lead
    };

    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut bracket_depth = 0usize;
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(&next) = chars.peek()
                && next == '|'
            {
                cur.push('|');
                chars.next();
                continue;
            }
            cur.push(ch);
            continue;
        }
        if ch == '[' {
            bracket_depth += 1;
            cur.push(ch);
        } else if ch == ']' {
            bracket_depth = bracket_depth.saturating_sub(1);
            cur.push(ch);
        } else if ch == '|' && bracket_depth == 0 {
            cells.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    cells.push(cur.trim().to_string());

    if has_leading_pipe || cells.len() >= 2 {
        Some(cells)
    } else {
        None
    }
}

fn is_separator_row(cells: &[String]) -> bool {
    !cells.is_empty()
        && cells.iter().all(|c| {
            let t = c.trim();
            t.contains('-') && t.chars().all(|ch| ch == '-' || ch == ':' || ch == ' ')
        })
}

pub fn extract_markdown_table(content_md: &str) -> AppResult<Vec<Vec<String>>> {
    let lines: Vec<&str> = content_md.lines().collect();
    for i in 0..lines.len() {
        let Some(header) = parse_md_table_row(lines[i]) else {
            continue;
        };
        if i + 1 >= lines.len() {
            continue;
        }
        let Some(sep) = parse_md_table_row(lines[i + 1]) else {
            continue;
        };
        if !is_separator_row(&sep) {
            continue;
        }

        let mut rows = vec![header];
        for line in &lines[i + 2..] {
            let Some(row) = parse_md_table_row(line) else {
                break;
            };
            if is_separator_row(&row) {
                continue;
            }
            rows.push(row);
        }
        if rows.len() >= 2 {
            return Ok(rows);
        }
    }
    Err(AppError::export_failed(
        "No valid Markdown comparison table found in artifact",
    ))
}

fn is_pure_negative_number(s: &str) -> bool {
    let Some(rest) = s.strip_prefix('-') else {
        return false;
    };
    let num_part = rest.strip_suffix('%').unwrap_or(rest);
    if num_part.is_empty() || !num_part.bytes().next().is_some_and(|b| b.is_ascii_digit()) {
        return false;
    }
    if !num_part
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-'))
    {
        return false;
    }
    num_part.parse::<f64>().is_ok_and(f64::is_finite)
}

fn needs_formula_escape(raw: &str) -> bool {
    if is_pure_negative_number(raw) {
        return false;
    }
    if raw.starts_with(['=', '+', '-', '@', '\t', '\r', '\n']) {
        return true;
    }
    let trimmed_spaces = raw.trim_start_matches(' ');
    trimmed_spaces.starts_with(['=', '+', '@'])
        || (trimmed_spaces.starts_with('-') && !is_pure_negative_number(trimmed_spaces))
}

fn csv_escape_cell(raw: &str) -> String {
    let sanitized = if needs_formula_escape(raw) {
        format!("'{raw}")
    } else {
        raw.to_string()
    };
    let needs_quotes = sanitized.contains(',')
        || sanitized.contains('"')
        || sanitized.contains('\n')
        || sanitized.contains('\r');
    if !needs_quotes {
        sanitized
    } else {
        format!("\"{}\"", sanitized.replace('"', "\"\""))
    }
}

pub fn research_compare_matrix_export_csv(
    conn: &Connection,
    artifact_id: &str,
    output_path: &str,
) -> AppResult<ExportResult> {
    let out_trimmed = output_path.trim();
    if out_trimmed.is_empty() {
        return Err(AppError::invalid_input("outputPath must not be empty"));
    }
    let path = PathBuf::from(out_trimmed);
    if path.is_dir() {
        return Err(AppError::invalid_input(format!(
            "outputPath must be a file path, got directory: {}",
            path.display()
        )));
    }

    let artifact = artifact_get(conn, artifact_id)?;
    let rows = extract_markdown_table(&artifact.content_md)?;
    let col_count = rows.iter().map(|r| r.len()).max().unwrap_or(0);

    let mut csv = String::from("\u{FEFF}");
    for row in &rows {
        let mut padded = row.clone();
        padded.resize(col_count, String::new());
        let line = padded
            .iter()
            .map(|cell| csv_escape_cell(cell))
            .collect::<Vec<_>>()
            .join(",");
        csv.push_str(&line);
        csv.push_str("\r\n");
    }

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = csv.as_bytes();
    std::fs::write(&path, bytes)?;

    Ok(ExportResult {
        output_path: path.to_string_lossy().to_string(),
        format: ExportFormat::Markdown,
        bytes_written: bytes.len() as u64,
        artifact_count: 1,
        missing_citations: 0,
        warnings: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_markdown_table_parses_pipe_table_citations_escaped_pipes_and_optional_outer_pipes() {
        let md = r#"
## Comparison Matrix

| Paper & Year | Method | Datasets | Notes |
|---|---|---|---|
| Attention (2017) | Transformer [[cite:c1|p.3]] | WMT14, "en-de" | a \| b |
| BERT (2018) | MLM | GLUE | |
"#;
        let rows = extract_markdown_table(md).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0], vec!["Paper & Year", "Method", "Datasets", "Notes"]);
        assert_eq!(rows[1][1], "Transformer [[cite:c1|p.3]]");
        assert_eq!(rows[1][2], "WMT14, \"en-de\"");
        assert_eq!(rows[1][3], "a | b");
        assert_eq!(rows[2], vec!["BERT (2018)", "MLM", "GLUE", ""]);
        assert_eq!(csv_escape_cell(&rows[1][2]), "\"WMT14, \"\"en-de\"\"\"");

        let pipe_optional = "Paper | Method\n--- | ---\nGPT | Decoder\n";
        let rows2 = extract_markdown_table(pipe_optional).unwrap();
        assert_eq!(rows2.len(), 2);
        assert_eq!(rows2[1], vec!["GPT", "Decoder"]);
    }

    #[test]
    fn csv_escape_cell_neutralizes_formula_injection_while_preserving_negative_numbers() {
        assert_eq!(csv_escape_cell("=CMD|'/C calc'!A0"), "'=CMD|'/C calc'!A0");
        assert_eq!(csv_escape_cell("+SUM(A1:A2)"), "'+SUM(A1:A2)");
        assert_eq!(csv_escape_cell("-2+3"), "'-2+3");
        assert_eq!(csv_escape_cell("-cmd"), "'-cmd");
        assert_eq!(csv_escape_cell("@SUM(1+1)"), "'@SUM(1+1)");
        assert_eq!(csv_escape_cell("\t=1+1"), "'\t=1+1");
        assert_eq!(csv_escape_cell("\r=1+1"), "\"'\r=1+1\"");
        assert_eq!(
            csv_escape_cell("=HYPERLINK(\"http://x\", \"go\")"),
            "\"'=HYPERLINK(\"\"http://x\"\", \"\"go\"\")\""
        );

        // Pure negative numbers must not be prefixed with single quote
        assert_eq!(csv_escape_cell("-42"), "-42");
        assert_eq!(csv_escape_cell("-3.14"), "-3.14");
        assert_eq!(csv_escape_cell("-12.5%"), "-12.5%");
        assert_eq!(csv_escape_cell("-1.5e-4"), "-1.5e-4");
    }
}
