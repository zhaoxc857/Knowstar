use crate::export::bibliography::AcademicBibliography;

use super::sanitizers::rescue_standalone_math_citations;
use super::scanner::{
    Scanner, count_repeating, find_closing_ticks, is_closing_or_punct,
};
use super::{PreprocessTarget, UsedCitation};

// The reader uses the Markdown table as a citation index. Printed editions
// need the full width for an excerpt, kept next to its own source on a page.
fn print_text(text: &str) -> String {
    escape_text(&text.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (at, ch) in text.char_indices() {
        // Keep underscores within identifiers intact (Markdown and Anki).
        let infix = ch == '_'
            && text[..at].ends_with(|c: char| c.is_ascii_alphanumeric())
            && text[at + 1..].starts_with(|c: char| c.is_ascii_alphanumeric());
        if !infix && "\\*_`$|[]<>@~^{}#&".contains(ch) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

// Excerpts come directly from the course and may contain arbitrary Markdown.
// Preserve code, prices and unknown commands as text. Only emit delimited math
// for recognized formula spans, including the bare notation in PDF text layers.
fn study_excerpt(text: &str) -> String {
    use crate::export::latex::{map_notation, permitted};
    use std::sync::LazyLock;
    static MARKS: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"`[^`]*`|\$\$([^$]+)\$\$|\$([^$]+)\$|\\\((.+?)\\\)|\\\[(.+?)\\\]").unwrap()
    });
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let inline = |expr: &str| {
        if expr.contains(['|', '`', '<', '>']) {
            escape_text(expr)
        } else {
            format!("${expr}$")
        }
    };
    let bare = |s: &str| map_notation(s, escape_text, inline);
    let mut out = String::with_capacity(text.len());
    let mut start = 0;
    for m in MARKS.captures_iter(&text) {
        let Some(span) = m.get(0) else { continue };
        out.push_str(&bare(&text[start..span.start()]));
        let expr = m.iter().skip(1).flatten().next().map(|v| v.as_str());
        if let Some(expr) = expr.filter(|s| s.trim() == *s && permitted(s)) {
            out.push_str(&inline(&crate::export::latex::group_math_primes(expr)));
        } else {
            out.push_str(&escape_text(span.as_str()));
        }
        start = span.end();
    }
    out.push_str(&bare(&text[start..]));
    out
}

impl<'a> Scanner<'a> {
    pub(super) fn render_study_references_lines(&self) -> Vec<String> {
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
        if matches!(self.target, PreprocessTarget::PandocDocx | PreprocessTarget::PandocTypst) {
            for used in &self.used_citations {
                let c = &used.chunk;
                let (start, end) = (c.page_start, c.page_end);
                let pages = match (start > 0, self.is_zh, end > start) {
                    (false, _, _) => String::new(),
                    (_, true, true) => format!("第 {start}–{end} 页"),
                    (_, true, false) => format!("第 {start} 页"),
                    (_, false, true) => format!("pp. {start}–{end}"),
                    (_, false, false) => format!("p. {start}"),
                };
                let mut label = vec![print_text(&c.material_title)];
                if c.section_title.trim() != c.material_title.trim() {
                    label.push(study_excerpt(&c.section_title));
                }
                label.push(pages);
                label.retain(|field| !field.is_empty());
                let label = label.join(" · ");
                if self.target == PreprocessTarget::PandocTypst {
                    lines.push("::: {.ks-source}".into());
                }
                lines.push(format!(
                    "[**[{0}] {label}**]{{#ks_ref{0}}}  {1}",
                    used.index, study_excerpt(&c.snippet)
                ));
                if self.target == PreprocessTarget::PandocTypst {
                    lines.push(":::".into());
                }
                lines.push(String::new());
            }
            return lines;
        }
        lines.push(super::study_table_header(self.is_zh).to_string());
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
                print_text(&c.material_title),
                study_excerpt(&c.section_title),
                pages,
                study_excerpt(&c.snippet),
            ));
        }
        lines
    }

    pub(super) fn resolve_citation(&mut self, chunk_id: &str, raw_label: &str) -> String {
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
            if matches!(self.target, PreprocessTarget::PandocDocx | PreprocessTarget::PandocTypst) {
                // Keep the locator and its number together even in narrow table cells.
                // The Markdown and HTML readers still use the plain [label][index] syntax.
                let page = print_text(&display);
                return format!("[[{page}]\u{2060}[{ref_idx}]](#ks_ref{ref_idx})");
            }
            format!("[{display}][{ref_idx}]")
        } else {
            if self.pandoc_academic_citations_active()
                && let Some(citekey) = self
                    .academic_bib
                    .and_then(|b| {
                            b.resolve_key(chunk_id)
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
                            b.resolve_key(chunk_id)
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

    pub(super) fn try_rewrite_markdown_bracket_cite(&mut self, s: &str) -> Option<(String, usize)> {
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

pub(super) fn select_academic_bib_entries<'a>(
    bib: &'a AcademicBibliography,
    used_order: &[String],
) -> Vec<&'a crate::export::bibliography::BibEntryRecord> {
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

pub(super) fn format_academic_bib_markdown_item(entry: &crate::export::bibliography::BibEntryRecord) -> String {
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

pub(super) fn scan_pandoc_citekey(rest: &str) -> Option<usize> {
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

pub(super) fn sanitize_pandoc_locator(raw: &str) -> String {
    raw.chars()
        .filter(|c| !matches!(c, '[' | ']' | ';' | '\r' | '\n'))
        .collect::<String>()
        .trim()
        .to_string()
}
