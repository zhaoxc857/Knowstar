use std::collections::HashMap;
use std::path::Path;

use crate::error::{AppError, AppResult};
use crate::interactive::sandbox::{
    SANDBOX_CSP, find_html_tag_open, inline_sandbox_libs, reescape_ks_data_scripts,
    validate_and_sanitize_html,
};
use crate::tasks::ResolvedChunk;

use super::preprocess::{PreprocessTarget, preprocess_knowstar_doc};
use super::{ExportFormat, ExportResult};

fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn render_inline_markdown(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0usize;

    while i < chars.len() {
        // Inline code `...`
        if chars[i] == '`'
            && let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == '`')
        {
            let code: String = chars[i + 1..i + 1 + rel_end].iter().collect();
            out.push_str("<code>");
            out.push_str(&escape_html(&code));
            out.push_str("</code>");
            i += rel_end + 2;
            continue;
        }

        // Bold **...**
        if i + 1 < chars.len()
            && chars[i] == '*'
            && chars[i + 1] == '*'
            && let Some(rel_end) = (i + 2..chars.len().saturating_sub(1))
                .position(|idx| chars[idx] == '*' && chars[idx + 1] == '*')
        {
            let inner: String = chars[i + 2..i + 2 + rel_end].iter().collect();
            out.push_str("<strong>");
            out.push_str(&render_inline_markdown(&inner));
            out.push_str("</strong>");
            i += rel_end + 4;
            continue;
        }

        // Markdown link [label](url)
        if chars[i] == '['
            && let Some(close_bracket) = chars[i + 1..].iter().position(|&c| c == ']')
        {
            let b_end = i + 1 + close_bracket;
            if b_end + 1 < chars.len()
                && chars[b_end + 1] == '('
                && let Some(close_paren) = chars[b_end + 2..].iter().position(|&c| c == ')')
            {
                let label: String = chars[i + 1..b_end].iter().collect();
                let url: String = chars[b_end + 2..b_end + 2 + close_paren].iter().collect();
                let trimmed_url = url.trim();
                if trimmed_url.starts_with('#') {
                    out.push_str(&format!(
                        "<a href=\"{}\">{}</a>",
                        escape_html(trimmed_url),
                        escape_html(&label)
                    ));
                } else {
                    out.push_str(&escape_html(&label));
                }
                i = b_end + 2 + close_paren + 1;
                continue;
            }
        }

        out.push_str(&escape_html(&chars[i].to_string()));
        i += 1;
    }

    out
}

fn markdown_to_html_body(markdown: &str) -> String {
    let lines: Vec<&str> = markdown.lines().collect();
    let mut out = String::new();
    let mut i = 0usize;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        // Fenced code block
        if trimmed.starts_with("```") {
            let lang = trimmed.trim_start_matches('`').trim();
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() && !lines[i].trim().starts_with("```") {
                code_lines.push(lines[i]);
                i += 1;
            }
            if i < lines.len() {
                i += 1;
            }
            let code_body = escape_html(&code_lines.join("\n"));
            if lang.is_empty() {
                out.push_str(&format!("<pre><code>{code_body}</code></pre>\n"));
            } else {
                out.push_str(&format!(
                    "<pre><code class=\"language-{}\">{code_body}</code></pre>\n",
                    escape_html(lang)
                ));
            }
            continue;
        }

        // Horizontal rule
        if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            out.push_str("<hr />\n");
            i += 1;
            continue;
        }

        // Headings
        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            let text = trimmed[hashes + 1..].trim();
            out.push_str(&format!(
                "<h{hashes}>{}</h{hashes}>\n",
                render_inline_markdown(text)
            ));
            i += 1;
            continue;
        }

        // Blockquotes / Callouts
        if trimmed.starts_with('>') {
            let mut bq_lines = Vec::new();
            while i < lines.len() && lines[i].trim_start().starts_with('>') {
                let raw = lines[i].trim_start();
                let stripped = raw.strip_prefix("> ").or_else(|| raw.strip_prefix('>')).unwrap_or("");
                bq_lines.push(stripped);
                i += 1;
            }
            let inner_html: Vec<String> = bq_lines
                .iter()
                .filter(|l| !l.trim().is_empty())
                .map(|l| format!("<p>{}</p>", render_inline_markdown(l)))
                .collect();
            out.push_str(&format!("<blockquote>{}</blockquote>\n", inner_html.join("")));
            continue;
        }

        // Unordered list
        if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
            out.push_str("<ul>\n");
            while i < lines.len() {
                let t = lines[i].trim();
                if let Some(item) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
                    out.push_str(&format!("  <li>{}</li>\n", render_inline_markdown(item)));
                    i += 1;
                } else {
                    break;
                }
            }
            out.push_str("</ul>\n");
            continue;
        }

        // Ordered list
        if let Some((num_part, _)) = trimmed.split_once(". ")
            && !num_part.is_empty()
            && num_part.chars().all(|c| c.is_ascii_digit())
        {
            out.push_str("<ol>\n");
            while i < lines.len() {
                let t = lines[i].trim();
                if let Some((n, item)) = t.split_once(". ")
                    && !n.is_empty()
                    && n.chars().all(|c| c.is_ascii_digit())
                {
                    out.push_str(&format!("  <li>{}</li>\n", render_inline_markdown(item)));
                    i += 1;
                } else {
                    break;
                }
            }
            out.push_str("</ol>\n");
            continue;
        }

        // Paragraph
        let mut para = Vec::new();
        while i < lines.len() {
            let t = lines[i].trim();
            if t.is_empty()
                || t.starts_with('#')
                || t.starts_with("```")
                || t.starts_with('>')
                || t.starts_with("- ")
                || t.starts_with("* ")
                || t == "---"
            {
                break;
            }
            para.push(t);
            i += 1;
        }
        out.push_str(&format!("<p>{}</p>\n", render_inline_markdown(&para.join(" "))));
    }

    out
}

fn inject_strict_csp_meta(html: &str) -> String {
    let csp_meta = format!(
        "<meta http-equiv=\"Content-Security-Policy\" content=\"{SANDBOX_CSP};\">"
    );
    if let Some((_, head_gt)) = find_html_tag_open(html, "head") {
        let insert_at = head_gt + 1;
        let mut out = String::with_capacity(html.len() + csp_meta.len() + 2);
        out.push_str(&html[..insert_at]);
        out.push('\n');
        out.push_str(&csp_meta);
        out.push_str(&html[insert_at..]);
        return out;
    }
    if let Some((_, html_gt)) = find_html_tag_open(html, "html") {
        let insert_at = html_gt + 1;
        let mut out = String::with_capacity(html.len() + csp_meta.len() + 20);
        out.push_str(&html[..insert_at]);
        out.push_str("\n<head>\n");
        out.push_str(&csp_meta);
        out.push_str("\n</head>");
        out.push_str(&html[insert_at..]);
        return out;
    }
    if let Some((_, doc_gt)) = find_html_tag_open(html, "!doctype") {
        let insert_at = doc_gt + 1;
        let mut out = String::with_capacity(html.len() + csp_meta.len() + 20);
        out.push_str(&html[..insert_at]);
        out.push_str("\n<head>\n");
        out.push_str(&csp_meta);
        out.push_str("\n</head>");
        out.push_str(&html[insert_at..]);
        return out;
    }
    if let Some((body_lt, _)) = find_html_tag_open(html, "body") {
        let mut out = String::with_capacity(html.len() + csp_meta.len() + 20);
        out.push_str(&html[..body_lt]);
        out.push_str("<head>\n");
        out.push_str(&csp_meta);
        out.push_str("\n</head>\n");
        out.push_str(&html[body_lt..]);
        return out;
    }
    format!("<head>\n{csp_meta}\n</head>\n{html}")
}

pub fn export_interactive_html(
    raw_html: &str,
    output_path: &Path,
    artifact_count: usize,
) -> AppResult<ExportResult> {
    let reescaped = reescape_ks_data_scripts(raw_html);
    let sanitized = validate_and_sanitize_html(&reescaped)?;
    let inlined = inline_sandbox_libs(&sanitized.html)?;
    let with_csp = inject_strict_csp_meta(&inlined);

    std::fs::write(output_path, with_csp.as_bytes())
        .map_err(|e| AppError::export_failed(format!("Failed to write HTML export: {e}")))?;

    let bytes_written = std::fs::metadata(output_path)
        .map(|m| m.len())
        .unwrap_or(with_csp.len() as u64);

    let mut warnings = Vec::new();
    if !sanitized.stripped_external_refs.is_empty() {
        warnings.push("external_refs_stripped".to_string());
    }

    Ok(ExportResult {
        output_path: output_path.to_string_lossy().into_owned(),
        format: ExportFormat::Html,
        bytes_written,
        artifact_count,
        missing_citations: 0,
        warnings,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn export_markdown_html(
    title: &str,
    content_md: &str,
    citations: &HashMap<String, ResolvedChunk>,
    include_citations: bool,
    out_lang: &str,
    output_path: &Path,
    artifact_count: usize,
    allowed_asset_root: Option<&Path>,
) -> AppResult<ExportResult> {
    let preprocessed = preprocess_knowstar_doc(
        content_md,
        citations,
        include_citations,
        out_lang,
        PreprocessTarget::Markdown,
        allowed_asset_root,
    );

    let body_html = markdown_to_html_body(&preprocessed.markdown);
    let html_lang = if out_lang.to_ascii_lowercase().starts_with("zh") {
        "zh-CN"
    } else {
        "en"
    };
    let escaped_title = escape_html(title);

    let full_html = format!(
        r#"<!doctype html>
<html lang="{html_lang}">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>{escaped_title}</title>
  <style>
    :root {{ color-scheme: light dark; }}
    body {{
      font-family: "PingFang SC", "Hiragino Sans GB", "Microsoft YaHei", "Noto Sans SC", system-ui, -apple-system, sans-serif;
      max-width: 860px;
      margin: 2rem auto;
      padding: 0 1.25rem;
      line-height: 1.7;
      color: #1e293b;
      background: #ffffff;
    }}
    @media (prefers-color-scheme: dark) {{
      body {{ color: #e2e8f0; background: #0f172a; }}
      blockquote {{ background: #1e293b; border-left-color: #60a5fa; }}
      pre, code {{ background: #1e293b; }}
      hr {{ border-color: #334155; }}
    }}
    h1, h2, h3, h4 {{ line-height: 1.35; margin-top: 1.5em; }}
    blockquote {{
      margin: 1rem 0;
      padding: 0.75rem 1rem;
      border-left: 4px solid #3b82f6;
      background: #f8fafc;
      border-radius: 0 6px 6px 0;
    }}
    pre {{
      padding: 0.9rem 1rem;
      background: #f1f5f9;
      border-radius: 6px;
      overflow-x: auto;
    }}
    code {{
      font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
      font-size: 0.9em;
      padding: 0.1em 0.3em;
      background: #f1f5f9;
      border-radius: 4px;
    }}
    pre code {{ padding: 0; background: transparent; }}
    hr {{ border: none; border-top: 1px solid #e2e8f0; margin: 1.5rem 0; }}
  </style>
</head>
<body>
{body_html}
</body>
</html>
"#
    );

    std::fs::write(output_path, full_html.as_bytes())
        .map_err(|e| AppError::export_failed(format!("Failed to write HTML export: {e}")))?;

    let bytes_written = std::fs::metadata(output_path)
        .map(|m| m.len())
        .unwrap_or(full_html.len() as u64);

    Ok(ExportResult {
        output_path: output_path.to_string_lossy().into_owned(),
        format: ExportFormat::Html,
        bytes_written,
        artifact_count,
        missing_citations: preprocessed.missing_citations,
        warnings: preprocessed.warnings,
    })
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn export_interactive_html_inlines_whitelisted_libs_and_strips_external_scripts() {
        let dir = tempdir().unwrap();
        let out_file = dir.path().join("interactive.html");
        let raw = r#"<!doctype html>
<html>
<head>
  <link rel="stylesheet" href="ks-lib://katex">
  <script src="ks-lib://katex"></script>
  <script src="https://evil.com/steal.js"></script>
</head>
<body><div id="root">Offline Interactive</div></body>
</html>"#;

        let res = export_interactive_html(raw, &out_file, 1).unwrap();
        assert_eq!(res.format, ExportFormat::Html);
        assert!(res.warnings.contains(&"external_refs_stripped".to_string()));
        let written = std::fs::read_to_string(&out_file).unwrap();
        assert!(!written.contains("https://evil.com"));
        assert!(!written.contains("ks-lib://"));
        assert!(written.contains("data-ks-lib=\"katex\""));
        assert!(written.contains("Offline Interactive"));
        assert!(written.contains(&format!(
            "<meta http-equiv=\"Content-Security-Policy\" content=\"{SANDBOX_CSP};\">"
        )));
    }

    #[test]
    fn export_markdown_html_renders_offline_document_with_citations() {
        let dir = tempdir().unwrap();
        let out_file = dir.path().join("notes.html");
        let mut citations = HashMap::new();
        citations.insert(
            "ck_1".to_string(),
            ResolvedChunk {
                chunk_id: "ck_1".to_string(),
                material_id: "mat_1".to_string(),
                material_title: "Calculus".to_string(),
                section_id: "sec_1".to_string(),
                section_title: "Limits".to_string(),
                page_start: 2,
                page_end: 2,
                bbox_json: None,
                snippet: "Limit definition".to_string(),
            },
        );
        let res = export_markdown_html(
            "Lecture Notes",
            "# Lecture Notes\n\nKey theorem [[cite:ck_1|p.2]].\n",
            &citations,
            true,
            "en-US",
            &out_file,
            1,
            None,
        )
        .unwrap();
        assert_eq!(res.format, ExportFormat::Html);
        assert_eq!(res.missing_citations, 0);
        let html = std::fs::read_to_string(&out_file).unwrap();
        assert!(html.contains("<h1>Lecture Notes</h1>"));
        assert!(html.contains("Calculus"));
        assert!(!html.contains("http://"));
        assert!(!html.contains("https://"));
    }

    #[test]
    fn export_interactive_html_creates_head_instead_of_matching_header_and_reescapes_ks_data() {
        let dir = tempdir().unwrap();
        let out_file = dir.path().join("header_and_ks_data.html");
        let raw = r#"<!doctype html><html><header>Top</header><body><script type="application/json" id="ks-data">{"payload":"</script><script>alert(1)</script>"}</script><div>OK</div></body></html>"#;

        export_interactive_html(raw, &out_file, 1).unwrap();
        let written = std::fs::read_to_string(&out_file).unwrap();
        assert!(!written.contains("<header>\n<meta http-equiv=\"Content-Security-Policy\""));
        assert!(written.contains(&format!(
            "<head>\n<meta http-equiv=\"Content-Security-Policy\" content=\"{SANDBOX_CSP};\">\n</head>"
        )));
        assert!(!written.contains("</script><script>alert(1)</script>"));
        assert!(written.contains("\\u003c/script\\u003e\\u003cscript\\u003ealert(1)\\u003c/script\\u003e"));
    }
}
