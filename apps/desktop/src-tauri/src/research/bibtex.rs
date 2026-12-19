use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use rusqlite::Connection;

use crate::error::{AppError, AppResult};
use crate::research::library::{
    extract_arxiv_id_from_url, load_notes_by_paper_ids, load_papers_by_ids, normalize_arxiv_id,
    normalize_doi,
};
use crate::research::types::{
    CitationExportFormat, CitationExportInput, CitationExportResult, PaperCreateInput,
    PaperNoteView, PaperView,
};

#[derive(Debug, Clone, Default)]
pub struct ParsedBibEntry {
    pub entry_type: String,
    pub citekey: String,
    pub title: String,
    pub authors: Vec<String>,
    pub year: Option<i32>,
    pub venue: Option<String>,
    pub doi: Option<String>,
    pub arxiv_id: Option<String>,
    pub url: Option<String>,
    pub pdf_url: Option<String>,
    pub abstract_text: Option<String>,
    pub tags: Vec<String>,
    pub attached_files: Vec<String>,
    pub raw_entry: String,
}

impl ParsedBibEntry {
    pub fn into_create_input(self, project_id: Option<String>) -> PaperCreateInput {
        PaperCreateInput {
            project_id,
            role: None,
            title: self.title,
            authors: Some(self.authors),
            abstract_text: self.abstract_text,
            year: self.year,
            venue: self.venue,
            doi: self.doi,
            arxiv_id: self.arxiv_id,
            openalex_id: None,
            s2_id: None,
            url: self.url,
            pdf_url: self.pdf_url.clone(),
            is_open_access: Some(self.pdf_url.is_some()),
            citation_count: Some(0),
            reference_count: Some(0),
            bibtex_raw: if self.raw_entry.trim().is_empty() {
                None
            } else {
                Some(self.raw_entry)
            },
            tags: Some(self.tags),
            source_provider: Some("bibtex".to_string()),
        }
    }
}

fn unescape_latex(raw: &str) -> String {
    let mut s = raw.to_string();
    let replacements = [
        // Braced command after backslash: \"{o}, \'{e}, \`{a}, \^{o}, \~{n}, \c{c}
        (r#"\"{a}"#, "ä"),
        (r#"\"{e}"#, "ë"),
        (r#"\"{i}"#, "ï"),
        (r#"\"{o}"#, "ö"),
        (r#"\"{u}"#, "ü"),
        (r#"\"{A}"#, "Ä"),
        (r#"\"{E}"#, "Ë"),
        (r#"\"{I}"#, "Ï"),
        (r#"\"{O}"#, "Ö"),
        (r#"\"{U}"#, "Ü"),
        (r#"\'{a}"#, "á"),
        (r#"\'{e}"#, "é"),
        (r#"\'{i}"#, "í"),
        (r#"\'{o}"#, "ó"),
        (r#"\'{u}"#, "ú"),
        (r#"\'{A}"#, "Á"),
        (r#"\'{E}"#, "É"),
        (r#"\'{I}"#, "Í"),
        (r#"\'{O}"#, "Ó"),
        (r#"\'{U}"#, "Ú"),
        (r#"\`{a}"#, "à"),
        (r#"\`{e}"#, "è"),
        (r#"\`{i}"#, "ì"),
        (r#"\`{o}"#, "ò"),
        (r#"\`{u}"#, "ù"),
        (r#"\`{A}"#, "À"),
        (r#"\`{E}"#, "È"),
        (r#"\`{I}"#, "Ì"),
        (r#"\`{O}"#, "Ò"),
        (r#"\`{U}"#, "Ù"),
        (r#"\^{a}"#, "â"),
        (r#"\^{e}"#, "ê"),
        (r#"\^{i}"#, "î"),
        (r#"\^{o}"#, "ô"),
        (r#"\^{u}"#, "û"),
        (r#"\^{A}"#, "Â"),
        (r#"\^{E}"#, "Ê"),
        (r#"\^{I}"#, "Î"),
        (r#"\^{O}"#, "Ô"),
        (r#"\^{U}"#, "Û"),
        (r#"\~{a}"#, "ã"),
        (r#"\~{n}"#, "ñ"),
        (r#"\~{o}"#, "õ"),
        (r#"\~{A}"#, "Ã"),
        (r#"\~{N}"#, "Ñ"),
        (r#"\~{O}"#, "Õ"),
        (r#"\c{c}"#, "ç"),
        (r#"\c{C}"#, "Ç"),
        // Outer-braced forms: {\"o}, {\'e}, {\^o}, {\~n}, {\`a}
        (r#"{\"a}"#, "ä"),
        (r#"{\"e}"#, "ë"),
        (r#"{\"i}"#, "ï"),
        (r#"{\"o}"#, "ö"),
        (r#"{\"u}"#, "ü"),
        (r#"{\"A}"#, "Ä"),
        (r#"{\"E}"#, "Ë"),
        (r#"{\"I}"#, "Ï"),
        (r#"{\"O}"#, "Ö"),
        (r#"{\"U}"#, "Ü"),
        (r#"{\'a}"#, "á"),
        (r#"{\'e}"#, "é"),
        (r#"{\'i}"#, "í"),
        (r#"{\'o}"#, "ó"),
        (r#"{\'u}"#, "ú"),
        (r#"{\`a}"#, "à"),
        (r#"{\`e}"#, "è"),
        (r#"{\^o}"#, "ô"),
        (r#"{\~n}"#, "ñ"),
        // Unbraced forms
        (r#"\"a"#, "ä"),
        (r#"\"e"#, "ë"),
        (r#"\"i"#, "ï"),
        (r#"\"o"#, "ö"),
        (r#"\"u"#, "ü"),
        (r#"\"A"#, "Ä"),
        (r#"\"O"#, "Ö"),
        (r#"\"U"#, "Ü"),
        (r#"\'a"#, "á"),
        (r#"\'e"#, "é"),
        (r#"\'i"#, "í"),
        (r#"\'o"#, "ó"),
        (r#"\'u"#, "ú"),
        (r#"\`a"#, "à"),
        (r#"\`e"#, "è"),
        (r#"\^o"#, "ô"),
        (r#"\~n"#, "ñ"),
        (r#"\&"#, "&"),
        (r#"\%"#, "%"),
        (r#"\_"#, "_"),
        (r#"\$"#, "$"),
        ("--", "–"),
    ];
    for (pat, rep) in replacements {
        s = s.replace(pat, rep);
    }
    let mut cleaned = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch != '{' && ch != '}' {
            cleaned.push(ch);
        }
    }
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn format_single_author(raw: &str) -> String {
    let clean = unescape_latex(raw.trim());
    if clean.is_empty() {
        return String::new();
    }
    if let Some((last, first)) = clean.split_once(',') {
        let f = first.trim();
        let l = last.trim();
        if f.is_empty() {
            l.to_string()
        } else if l.is_empty() {
            f.to_string()
        } else {
            format!("{f} {l}")
        }
    } else {
        clean
    }
}

fn parse_bibtex_authors(raw: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut brace_depth = 0usize;
    let mut in_quotes = false;
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && i + 1 < chars.len() {
            current.push(ch);
            current.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if ch == '{' {
            brace_depth += 1;
            current.push(ch);
            i += 1;
            continue;
        }
        if ch == '}' {
            brace_depth = brace_depth.saturating_sub(1);
            current.push(ch);
            i += 1;
            continue;
        }
        if ch == '"' && brace_depth == 0 {
            in_quotes = !in_quotes;
            current.push(ch);
            i += 1;
            continue;
        }
        if brace_depth == 0 && !in_quotes && ch.is_whitespace() {
            let mut j = i;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if j + 3 <= chars.len()
                && chars[j].eq_ignore_ascii_case(&'a')
                && chars[j + 1].eq_ignore_ascii_case(&'n')
                && chars[j + 2].eq_ignore_ascii_case(&'d')
                && chars.get(j + 3).is_some_and(|c| c.is_whitespace())
            {
                parts.push(format_single_author(&current));
                current.clear();
                let mut k = j + 3;
                while k < chars.len() && chars[k].is_whitespace() {
                    k += 1;
                }
                i = k;
                continue;
            }
        }
        current.push(ch);
        i += 1;
    }
    if !current.trim().is_empty() {
        parts.push(format_single_author(&current));
    }
    parts.into_iter().filter(|a| !a.is_empty()).collect()
}

fn parse_year_str(raw: &str) -> Option<i32> {
    let mut digits = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
            if digits.len() == 4 {
                if let Ok(y) = digits.parse::<i32>()
                    && (1400..=2100).contains(&y)
                {
                    return Some(y);
                }
                digits.clear();
            }
        } else {
            digits.clear();
        }
    }
    None
}

pub(crate) fn sanitize_http_paper_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let parsed = reqwest::Url::parse(trimmed).ok()?;
    if !matches!(parsed.scheme(), "https" | "http") {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host = parsed.host_str()?;
    if host.is_empty() {
        return None;
    }
    Some(parsed.to_string())
}

fn has_disallowed_attachment_uri_scheme(raw: &str) -> bool {
    let trimmed = raw.trim_start();
    let bytes = trimmed.as_bytes();
    let mut i = 0usize;
    while i < bytes.len()
        && (bytes[i].is_ascii_alphabetic()
            || (i > 0 && (bytes[i].is_ascii_digit() || matches!(bytes[i], b'+' | b'-' | b'.'))))
    {
        i += 1;
    }
    // Single ASCII letter followed by ':' is a Windows drive prefix like `C:\...`, not a URI scheme.
    if i >= 2 && bytes.get(i) == Some(&b':') {
        let scheme = &trimmed[..i];
        if scheme.eq_ignore_ascii_case("file")
            || scheme.eq_ignore_ascii_case("javascript")
            || scheme.eq_ignore_ascii_case("vbscript")
            || scheme.eq_ignore_ascii_case("data")
            || scheme.eq_ignore_ascii_case("http")
            || scheme.eq_ignore_ascii_case("https")
            || bytes.get(i + 1..i + 3) == Some(b"//")
        {
            return true;
        }
    }
    false
}

fn parse_bibtex_file_field(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for item in raw.split(';') {
        let trimmed = item.trim();
        if trimmed.is_empty() || has_disallowed_attachment_uri_scheme(trimmed) {
            continue;
        }
        // Better BibTeX / JabRef formats:
        // "Description:/path/to/file.pdf:PDF"
        // ":C\:\\Users\\foo\\paper.pdf:PDF"
        // "/path/to/file.pdf"
        let unescaped = trimmed.replace(r"\:", ":").replace(r"\\", r"\");
        let segments: Vec<&str> = trimmed.split(':').collect();
        let candidate = if segments.len() >= 3 {
            // Join middle segments in case Windows drive letter `C:` appears inside!
            // e.g. `:C\:\foo\bar.pdf:PDF` or `desc:C:\foo\bar.pdf:PDF`
            let middle = segments[1..segments.len() - 1].join(":");
            middle.replace(r"\:", ":").replace(r"\\", r"\")
        } else if segments.len() == 2 && segments[0].len() != 1 {
            segments[1].replace(r"\:", ":").replace(r"\\", r"\")
        } else {
            unescaped
        };
        let cleaned = candidate.trim().to_string();
        if !cleaned.is_empty() && !has_disallowed_attachment_uri_scheme(&cleaned) {
            out.push(cleaned);
        }
    }
    out
}

fn skip_ws(chars: &[char], idx: &mut usize) {
    while *idx < chars.len() && chars[*idx].is_whitespace() {
        *idx += 1;
    }
}

fn parse_bibtex_value(chars: &[char], idx: &mut usize) -> AppResult<String> {
    skip_ws(chars, idx);
    if *idx >= chars.len() {
        return Ok(String::new());
    }
    let mut out = String::new();
    loop {
        skip_ws(chars, idx);
        if *idx >= chars.len() {
            break;
        }
        let ch = chars[*idx];
        if ch == '{' {
            *idx += 1;
            let mut depth = 1usize;
            while *idx < chars.len() && depth > 0 {
                let c = chars[*idx];
                if c == '\\' && *idx + 1 < chars.len() {
                    out.push(c);
                    out.push(chars[*idx + 1]);
                    *idx += 2;
                    continue;
                }
                if c == '{' {
                    depth += 1;
                    out.push(c);
                } else if c == '}' {
                    depth -= 1;
                    if depth > 0 {
                        out.push(c);
                    }
                } else {
                    out.push(c);
                }
                *idx += 1;
            }
            if depth != 0 {
                return Err(AppError::bibtex_parse_failed("Unclosed '{' in BibTeX value"));
            }
        } else if ch == '"' {
            *idx += 1;
            let mut depth = 0usize;
            let mut closed = false;
            while *idx < chars.len() {
                let c = chars[*idx];
                if c == '\\' && *idx + 1 < chars.len() {
                    out.push(c);
                    out.push(chars[*idx + 1]);
                    *idx += 2;
                    continue;
                }
                if c == '{' {
                    depth += 1;
                    out.push(c);
                } else if c == '}' {
                    depth = depth.saturating_sub(1);
                    out.push(c);
                } else if c == '"' && depth == 0 {
                    *idx += 1;
                    closed = true;
                    break;
                } else {
                    out.push(c);
                }
                *idx += 1;
            }
            if !closed {
                return Err(AppError::bibtex_parse_failed("Unclosed '\"' in BibTeX value"));
            }
        } else {
            while *idx < chars.len()
                && chars[*idx] != ','
                && chars[*idx] != '#'
                && chars[*idx] != '}'
                && chars[*idx] != ')'
            {
                out.push(chars[*idx]);
                *idx += 1;
            }
        }

        skip_ws(chars, idx);
        if *idx < chars.len() && chars[*idx] == '#' {
            *idx += 1;
            continue;
        }
        break;
    }
    Ok(out.trim().to_string())
}

pub fn parse_bibtex(input: &str) -> AppResult<Vec<ParsedBibEntry>> {
    let chars: Vec<char> = input.chars().collect();
    let mut idx = 0usize;
    let mut entries = Vec::new();

    while idx < chars.len() {
        while idx < chars.len() && chars[idx] != '@' {
            idx += 1;
        }
        if idx >= chars.len() {
            break;
        }
        let entry_start = idx;
        idx += 1;
        let type_start = idx;
        while idx < chars.len() && (chars[idx].is_ascii_alphanumeric() || chars[idx] == '_' || chars[idx] == '-') {
            idx += 1;
        }
        let entry_type: String = chars[type_start..idx]
            .iter()
            .collect::<String>()
            .to_ascii_lowercase();
        skip_ws(&chars, &mut idx);
        if idx >= chars.len() || (chars[idx] != '{' && chars[idx] != '(') {
            continue;
        }
        let close_delim = if chars[idx] == '{' { '}' } else { ')' };
        idx += 1;

        if matches!(entry_type.as_str(), "comment" | "preamble" | "string") {
            let open_delim = if close_delim == '}' { '{' } else { '(' };
            let mut depth = 1usize;
            while idx < chars.len() && depth > 0 {
                if chars[idx] == open_delim {
                    depth += 1;
                } else if chars[idx] == close_delim {
                    depth -= 1;
                }
                idx += 1;
            }
            continue;
        }

        skip_ws(&chars, &mut idx);
        let key_start = idx;
        while idx < chars.len() && chars[idx] != ',' && chars[idx] != close_delim {
            idx += 1;
        }
        let citekey: String = chars[key_start..idx].iter().collect::<String>().trim().to_string();
        if idx < chars.len() && chars[idx] == ',' {
            idx += 1;
        }

        let mut fields: HashMap<String, String> = HashMap::new();
        while idx < chars.len() {
            skip_ws(&chars, &mut idx);
            if idx >= chars.len() {
                return Err(AppError::bibtex_parse_failed(format!(
                    "Unexpected EOF inside @{entry_type}{{{citekey}}}"
                )));
            }
            if chars[idx] == close_delim {
                idx += 1;
                break;
            }
            let name_start = idx;
            while idx < chars.len()
                && chars[idx] != '='
                && chars[idx] != ','
                && chars[idx] != close_delim
            {
                idx += 1;
            }
            let field_name: String = chars[name_start..idx]
                .iter()
                .collect::<String>()
                .trim()
                .to_ascii_lowercase();
            if idx >= chars.len() {
                return Err(AppError::bibtex_parse_failed("Unexpected EOF in BibTeX field"));
            }
            if chars[idx] == close_delim {
                idx += 1;
                break;
            }
            if chars[idx] == ',' {
                idx += 1;
                continue;
            }
            idx += 1; // skip '='
            let val = parse_bibtex_value(&chars, &mut idx)?;
            if !field_name.is_empty() {
                fields.insert(field_name, val);
            }
            skip_ws(&chars, &mut idx);
            if idx < chars.len() && chars[idx] == ',' {
                idx += 1;
            }
        }

        let raw_entry: String = chars[entry_start..idx].iter().collect();
        let title = fields
            .get("title")
            .map(|s| unescape_latex(s))
            .unwrap_or_default();
        if title.trim().is_empty() {
            continue;
        }
        let authors = fields
            .get("author")
            .map(|s| parse_bibtex_authors(s))
            .unwrap_or_default();
        let year = fields
            .get("year")
            .or_else(|| fields.get("date"))
            .and_then(|s| parse_year_str(s));
        let venue = fields
            .get("journal")
            .or_else(|| fields.get("booktitle"))
            .or_else(|| fields.get("publisher"))
            .or_else(|| fields.get("school"))
            .map(|s| unescape_latex(s))
            .filter(|s| !s.is_empty());
        let doi = normalize_doi(fields.get("doi").map(String::as_str));
        let explicit_url = fields
            .get("url")
            .and_then(|s| sanitize_http_paper_url(s));
        let arxiv_id = normalize_arxiv_id(
            fields
                .get("eprint")
                .or_else(|| fields.get("arxivid"))
                .map(String::as_str),
        )
        .or_else(|| extract_arxiv_id_from_url(explicit_url.as_deref()));
        let url = explicit_url.or_else(|| {
            doi.as_ref()
                .and_then(|d| sanitize_http_paper_url(&format!("https://doi.org/{d}")))
        });
        let pdf_url = fields
            .get("pdf")
            .and_then(|s| sanitize_http_paper_url(s))
            .or_else(|| {
                url.as_ref()
                    .filter(|u| u.to_ascii_lowercase().ends_with(".pdf"))
                    .cloned()
            })
            .or_else(|| {
                arxiv_id
                    .as_ref()
                    .and_then(|aid| {
                        sanitize_http_paper_url(&format!("https://arxiv.org/pdf/{aid}.pdf"))
                    })
            });
        let abstract_text = fields
            .get("abstract")
            .map(|s| unescape_latex(s))
            .filter(|s| !s.is_empty());
        let tags = fields
            .get("keywords")
            .map(|k| {
                k.split([',', ';'])
                    .map(|t| unescape_latex(t.trim()))
                    .filter(|t| !t.is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let attached_files = fields
            .get("file")
            .map(|f| parse_bibtex_file_field(f))
            .unwrap_or_default();

        entries.push(ParsedBibEntry {
            entry_type,
            citekey,
            title,
            authors,
            year,
            venue,
            doi,
            arxiv_id,
            url,
            pdf_url,
            abstract_text,
            tags,
            attached_files,
            raw_entry,
        });
    }

    Ok(entries)
}

pub fn parse_ris(input: &str) -> AppResult<Vec<ParsedBibEntry>> {
    let mut entries = Vec::new();
    let mut cur: Option<ParsedBibEntry> = None;
    let mut last_tag: Option<String> = None;

    for raw_line in input.lines() {
        let line = raw_line.trim_end_matches('\r');
        if let (Some(tag_raw), Some("  -")) = (line.get(..2), line.get(2..5))
            && (line.len() == 5 || line.get(5..6) == Some(" "))
        {
            let tag = tag_raw.to_ascii_uppercase();
            let val = line.get(6..).unwrap_or("").trim();
            last_tag = Some(tag.clone());
            if tag == "TY" {
                if let Some(prev) = cur.take()
                    && !prev.title.trim().is_empty()
                {
                    entries.push(prev);
                }
                cur = Some(ParsedBibEntry {
                    entry_type: val.to_ascii_lowercase(),
                    ..Default::default()
                });
                continue;
            }
            if tag == "ER" {
                if let Some(prev) = cur.take()
                    && !prev.title.trim().is_empty()
                {
                    entries.push(prev);
                }
                last_tag = None;
                continue;
            }
            let Some(ref mut entry) = cur else {
                continue;
            };
            match tag.as_str() {
                "TI" | "T1" => {
                    if entry.title.is_empty() {
                        entry.title = val.to_string();
                    }
                }
                "AU" | "A1" => {
                    let a = format_single_author(val);
                    if !a.is_empty() {
                        entry.authors.push(a);
                    }
                }
                "PY" | "Y1" => {
                    if entry.year.is_none() {
                        entry.year = parse_year_str(val);
                    }
                }
                "JO" | "JF" | "T2" => {
                    if entry.venue.is_none() && !val.is_empty() {
                        entry.venue = Some(val.to_string());
                    }
                }
                "DO" => {
                    if entry.doi.is_none() {
                        entry.doi = normalize_doi(Some(val));
                    }
                }
                "UR" => {
                    let safe_url = sanitize_http_paper_url(val);
                    if entry.url.is_none()
                        && let Some(ref u) = safe_url
                    {
                        entry.url = Some(u.clone());
                    }
                    if entry.arxiv_id.is_none() {
                        entry.arxiv_id = extract_arxiv_id_from_url(safe_url.as_deref());
                    }
                }
                "AB" => {
                    if !val.is_empty() {
                        match entry.abstract_text {
                            Some(ref mut ab) => {
                                ab.push(' ');
                                ab.push_str(val);
                            }
                            None => entry.abstract_text = Some(val.to_string()),
                        }
                    }
                }
                "KW" => {
                    if !val.is_empty() {
                        entry.tags.push(val.to_string());
                    }
                }
                "L1" if !val.is_empty() => {
                    if let Some(safe_pdf) = sanitize_http_paper_url(val) {
                        if entry.pdf_url.is_none() {
                            entry.pdf_url = Some(safe_pdf);
                        }
                    } else if !has_disallowed_attachment_uri_scheme(val) {
                        entry.attached_files.push(val.to_string());
                    }
                }
                _ => {}
            }
        } else if let (Some(entry), Some(tag)) = (cur.as_mut(), last_tag.as_deref()) {
            let cont = line.trim();
            if !cont.is_empty() {
                match tag {
                    "AB" => {
                        if let Some(ref mut ab) = entry.abstract_text {
                            ab.push(' ');
                            ab.push_str(cont);
                        }
                    }
                    "TI" | "T1" => {
                        entry.title.push(' ');
                        entry.title.push_str(cont);
                    }
                    _ => {}
                }
            }
        }
    }

    if let Some(prev) = cur.take()
        && !prev.title.trim().is_empty()
    {
        entries.push(prev);
    }

    Ok(entries)
}

pub fn parse_bibliography(
    content: &str,
    format_hint: Option<&str>,
) -> AppResult<Vec<ParsedBibEntry>> {
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return Err(AppError::bibtex_parse_failed("Input content is empty"));
    }
    let hint = format_hint
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_else(|| "auto".to_string());

    let entries = match hint.as_str() {
        "ris" => parse_ris(trimmed)?,
        "bibtex" | "bib" => parse_bibtex(trimmed)?,
        _ => {
            if trimmed.starts_with("TY  -") || trimmed.contains("\nTY  -") {
                parse_ris(trimmed)?
            } else if trimmed.contains('@') {
                parse_bibtex(trimmed)?
            } else {
                let ris = parse_ris(trimmed)?;
                if !ris.is_empty() {
                    ris
                } else {
                    parse_bibtex(trimmed)?
                }
            }
        }
    };

    if entries.is_empty() {
        return Err(AppError::bibtex_parse_failed(
            "No valid BibTeX or RIS entries found",
        ));
    }
    Ok(entries)
}

fn contains_cjk(text: &str) -> bool {
    text.chars()
        .any(|c| matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF))
}

fn split_name_parts(author: &str) -> (String, Vec<String>) {
    let trimmed = author.trim();
    if let Some((last, first)) = trimmed.split_once(',') {
        let given: Vec<String> = first
            .split_whitespace()
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        return (last.trim().to_string(), given);
    }
    let tokens: Vec<String> = trimmed
        .split_whitespace()
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    if tokens.is_empty() {
        (String::new(), Vec::new())
    } else if tokens.len() == 1 {
        (tokens[0].clone(), Vec::new())
    } else {
        let last = tokens.last().cloned().unwrap_or_default();
        let given = tokens[..tokens.len() - 1].to_vec();
        (last, given)
    }
}

fn make_citekey(paper: &PaperView) -> String {
    let first_author_last = paper
        .authors
        .first()
        .map(|a| {
            let (last, _) = split_name_parts(a);
            last.chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect::<String>()
                .to_ascii_lowercase()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "paper".to_string());
    let year_part = paper
        .year
        .map(|y| y.to_string())
        .unwrap_or_else(|| "nd".to_string());
    let first_word = paper
        .title
        .split_whitespace()
        .map(|w| {
            w.chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect::<String>()
                .to_ascii_lowercase()
        })
        .find(|w| w.len() >= 2 && !matches!(w.as_str(), "the" | "and" | "for" | "with" | "via"))
        .unwrap_or_else(|| "work".to_string());
    format!("{first_author_last}{year_part}{first_word}")
}

pub fn paper_citekey(paper: &PaperView) -> String {
    make_citekey(paper)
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

fn escape_academic_bibtex_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\textbackslash{}"),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '%' => out.push_str("\\%"),
            '&' => out.push_str("\\&"),
            '#' => out.push_str("\\#"),
            '_' => out.push_str("\\_"),
            '\r' => {}
            '\n' | '\t' => out.push(' '),
            c if c.is_ascii_control() => {}
            _ => out.push(ch),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn sanitize_citekey_token(raw: &str, fallback_paper: &PaperView) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':' | '.'))
        .collect();
    if cleaned
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && cleaned.len() <= 128
    {
        cleaned
    } else {
        make_citekey(fallback_paper)
    }
}

fn is_conference_venue(venue: &str) -> bool {
    let lower = venue.to_ascii_lowercase();
    const CONF_MARKERS: &[&str] = &[
        "neurips",
        "nips",
        "iclr",
        "icml",
        "acl",
        "emnlp",
        "naacl",
        "eacl",
        "coling",
        "cvpr",
        "iccv",
        "eccv",
        "aaai",
        "ijcai",
        "kdd",
        "www",
        "sigir",
        "sigmod",
        "vldb",
        "osdi",
        "sosp",
        "nsdi",
        "usenix",
        "sigcomm",
        "micro",
        "isca",
        "hpca",
        "pldi",
        "popl",
        "icse",
        "fse",
        "ccs",
        "ndss",
        "chi",
        "uist",
        "proceedings",
        "conference",
        "symposium",
        "workshop",
    ];
    CONF_MARKERS.iter().any(|m| {
        lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|tok| tok == *m)
    })
}

pub fn format_academic_bibtex_entry(paper: &PaperView, citekey: &str) -> String {
    let venue_trimmed = paper
        .venue
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let entry_type = match venue_trimmed {
        Some(v) if is_conference_venue(v) => "inproceedings",
        Some(_) => "article",
        None => "misc",
    };

    let safe_citekey = sanitize_citekey_token(citekey, paper);
    let mut lines = vec![format!("@{entry_type}{{{safe_citekey},")];
    lines.push(format!(
        "  title = {{{{{}}}}},",
        escape_academic_bibtex_text(&paper.title)
    ));
    if !paper.authors.is_empty() {
        let escaped_authors: Vec<String> = paper
            .authors
            .iter()
            .map(|a| escape_academic_bibtex_text(a))
            .filter(|a| !a.is_empty())
            .collect();
        if !escaped_authors.is_empty() {
            lines.push(format!("  author = {{{}}},", escaped_authors.join(" and ")));
        }
    }
    if let Some(year) = paper.year {
        lines.push(format!("  year = {{{year}}},"));
    }
    if let Some(venue) = venue_trimmed {
        let field = if entry_type == "inproceedings" {
            "booktitle"
        } else {
            "journal"
        };
        lines.push(format!(
            "  {field} = {{{}}},",
            escape_academic_bibtex_text(venue)
        ));
    } else if let Some(ref arxiv) = paper.arxiv_id {
        let trimmed = escape_bibtex_field(arxiv.trim());
        if !trimmed.is_empty() {
            lines.push(format!(
                "  howpublished = {{arXiv preprint arXiv:{trimmed}}},"
            ));
        }
    }
    if let Some(ref doi) = paper.doi {
        let trimmed = escape_bibtex_field(doi.trim());
        if !trimmed.is_empty() {
            lines.push(format!("  doi = {{{trimmed}}},"));
        }
    }
    if let Some(ref arxiv) = paper.arxiv_id {
        let trimmed = escape_bibtex_field(arxiv.trim());
        if !trimmed.is_empty() {
            lines.push(format!("  eprint = {{{trimmed}}},"));
            lines.push("  archivePrefix = {arXiv},".to_string());
        }
    }
    if let Some(ref url) = paper.url {
        let trimmed = escape_bibtex_field(url.trim());
        if !trimmed.is_empty() {
            lines.push(format!("  url = {{{trimmed}}},"));
        }
    }
    lines.push("}".to_string());
    lines.join("\n")
}

#[derive(Debug, Clone, Default)]
pub struct BibEntryRecord {
    pub paper_id: String,
    pub material_id: Option<String>,
    pub citekey: String,
    pub aliases: Vec<String>,
    pub bibtex_entry: String,
}

#[derive(Debug, Clone, Default)]
pub struct AcademicBibliography {
    pub entries: Vec<BibEntryRecord>,
    pub bibtex_content: String,
    pub material_to_citekey: HashMap<String, String>,
    pub paper_to_citekey: HashMap<String, String>,
    pub alias_to_citekey: HashMap<String, String>,
    pub citekeys: HashSet<String>,
}

impl AcademicBibliography {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn resolve_key(&self, raw: &str) -> Option<&str> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(exact) = self.citekeys.get(trimmed) {
            return Some(exact.as_str());
        }
        if let Some(mapped) = self.alias_to_citekey.get(trimmed) {
            return Some(mapped.as_str());
        }
        let lower = trimmed.to_ascii_lowercase();
        self.alias_to_citekey.get(&lower).map(String::as_str)
    }

    pub fn filter_to_keys(&self, used_keys: &[String]) -> String {
        if used_keys.is_empty() {
            return self.bibtex_content.clone();
        }
        let wanted: HashSet<&str> = used_keys.iter().map(String::as_str).collect();
        let selected: Vec<&str> = self
            .entries
            .iter()
            .filter(|e| wanted.contains(e.citekey.as_str()))
            .map(|e| e.bibtex_entry.as_str())
            .collect();
        if selected.is_empty() {
            self.bibtex_content.clone()
        } else {
            let mut joined = selected.join("\n\n");
            joined.push('\n');
            joined
        }
    }
}

pub fn build_academic_bibliography(papers: &[PaperView]) -> AcademicBibliography {
    let mut bib = AcademicBibliography::default();
    let mut seen_paper_ids: HashSet<String> = HashSet::new();
    let mut used_citekeys: HashSet<String> = HashSet::new();

    for paper in papers {
        if !seen_paper_ids.insert(paper.id.clone()) {
            continue;
        }
        let base_key = make_citekey(paper);
        let mut citekey = base_key.clone();
        if used_citekeys.contains(&citekey) {
            let mut suffix_idx = 2usize;
            loop {
                let candidate = format!("{base_key}{suffix_idx}");
                if !used_citekeys.contains(&candidate) {
                    citekey = candidate;
                    break;
                }
                suffix_idx += 1;
            }
        }
        used_citekeys.insert(citekey.clone());

        let mut aliases = Vec::new();
        if let Some(ref raw) = paper.bibtex_raw
            && let Some(raw_key) = extract_raw_bibtex_citekey(raw)
            && raw_key != citekey
        {
            aliases.push(raw_key);
        }

        let bibtex_entry = format_academic_bibtex_entry(paper, &citekey);
        bib.paper_to_citekey
            .insert(paper.id.clone(), citekey.clone());
        if let Some(ref mid) = paper.material_id {
            bib.material_to_citekey
                .entry(mid.clone())
                .or_insert_with(|| citekey.clone());
        }
        bib.alias_to_citekey
            .entry(citekey.to_ascii_lowercase())
            .or_insert_with(|| citekey.clone());
        for alias in &aliases {
            bib.alias_to_citekey
                .entry(alias.clone())
                .or_insert_with(|| citekey.clone());
            bib.alias_to_citekey
                .entry(alias.to_ascii_lowercase())
                .or_insert_with(|| citekey.clone());
        }
        bib.citekeys.insert(citekey.clone());
        bib.entries.push(BibEntryRecord {
            paper_id: paper.id.clone(),
            material_id: paper.material_id.clone(),
            citekey,
            aliases,
            bibtex_entry,
        });
    }

    if !bib.entries.is_empty() {
        let mut joined = bib
            .entries
            .iter()
            .map(|e| e.bibtex_entry.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        joined.push('\n');
        bib.bibtex_content = joined;
    }

    bib
}

pub(crate) fn escape_bibtex_field(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    let mut prev_nl_space = false;
    for ch in raw.chars() {
        match ch {
            '\r' | '\n' | '\t' => {
                if !prev_nl_space {
                    out.push(' ');
                    prev_nl_space = true;
                }
            }
            c if c.is_ascii_control() => {}
            '\\' => {
                prev_nl_space = false;
                out.push_str("\\\\");
            }
            '{' => {
                prev_nl_space = false;
                out.push_str("\\{");
            }
            '}' => {
                prev_nl_space = false;
                out.push_str("\\}");
            }
            c => {
                prev_nl_space = false;
                out.push(c);
            }
        }
    }
    out
}

fn sanitize_ris_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = false;
    for ch in raw.chars() {
        if ch == '\r' || ch == '\n' || ch.is_ascii_control() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            prev_space = ch == ' ';
            out.push(ch);
        }
    }
    out.trim().to_string()
}

pub fn format_bibtex(paper: &PaperView) -> String {
    format_bibtex_inner(paper, None)
}

fn extract_tldr_summary(paper: &PaperView) -> Option<String> {
    let raw = paper
        .tldr_json
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let text = match serde_json::from_str::<serde_json::Value>(raw) {
        Ok(serde_json::Value::String(s)) => s,
        Ok(serde_json::Value::Object(map)) => {
            for key in ["tldr", "summary", "oneLiner", "one_liner", "text"] {
                if let Some(s) = map.get(key).and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
                    return Some(
                        s.replace('\r', "")
                            .replace('\n', " ")
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" "),
                    );
                }
            }
            let parts: Vec<String> = map
                .values()
                .filter_map(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect();
            if parts.is_empty() {
                raw.to_string()
            } else {
                parts.join("; ")
            }
        }
        _ => raw.to_string(),
    };
    let clean = text
        .replace('\r', "")
        .replace('\n', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if clean.is_empty() { None } else { Some(clean) }
}

fn format_note_line(note: &PaperNoteView) -> String {
    let clean_content = note
        .content_md
        .replace('\r', "")
        .replace('\n', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let quote = note
        .quote_text
        .as_deref()
        .map(|q| {
            q.replace('\r', "")
                .replace('\n', " ")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|q| !q.is_empty());
    match quote {
        Some(q) if q != clean_content => format!("[p.{}] \"{q}\" — {clean_content}", note.page_number),
        Some(q) => format!("[p.{}] \"{q}\"", note.page_number),
        None => format!("[p.{}] {clean_content}", note.page_number),
    }
}

fn format_bibtex_inner(paper: &PaperView, notes: Option<&[PaperNoteView]>) -> String {
    let key = paper
        .bibtex_raw
        .as_deref()
        .and_then(extract_raw_bibtex_citekey)
        .unwrap_or_else(|| make_citekey(paper));
    let mut lines = vec![format!("@article{{{key},")];
    lines.push(format!("  title = {{{}}},", escape_bibtex_field(&paper.title)));
    if !paper.authors.is_empty() {
        lines.push(format!(
            "  author = {{{}}},",
            escape_bibtex_field(&paper.authors.join(" and "))
        ));
    }
    if let Some(year) = paper.year {
        lines.push(format!("  year = {{{year}}},"));
    }
    if let Some(ref venue) = paper.venue {
        lines.push(format!("  journal = {{{}}},", escape_bibtex_field(venue)));
    }
    if let Some(ref doi) = paper.doi {
        lines.push(format!("  doi = {{{}}},", escape_bibtex_field(doi)));
    }
    if let Some(ref arxiv) = paper.arxiv_id {
        lines.push(format!("  eprint = {{{}}},", escape_bibtex_field(arxiv)));
        lines.push("  archivePrefix = {arXiv},".to_string());
    }
    if let Some(ref url) = paper.url {
        lines.push(format!("  url = {{{}}},", escape_bibtex_field(url)));
    }
    if let Some(ref abs) = paper.abstract_text {
        lines.push(format!("  abstract = {{{}}},", escape_bibtex_field(abs)));
    }
    if let Some(note_rows) = notes {
        if !paper.tags.is_empty() {
            lines.push(format!(
                "  keywords = {{{}}},",
                escape_bibtex_field(&paper.tags.join(", "))
            ));
        }
        let mut annote_parts = Vec::new();
        if let Some(tldr) = extract_tldr_summary(paper) {
            annote_parts.push(format!("TL;DR: {tldr}"));
        }
        for note in note_rows {
            let line = format_note_line(note);
            if !line.trim().is_empty() {
                annote_parts.push(line);
            }
        }
        if !annote_parts.is_empty() {
            lines.push(format!(
                "  annote = {{{}}},",
                escape_bibtex_field(&annote_parts.join(" | "))
            ));
        }
    }
    lines.push("}".to_string());
    lines.join("\n")
}

pub fn format_ris(paper: &PaperView) -> String {
    format_ris_inner(paper, None)
}

fn format_ris_inner(paper: &PaperView, notes: Option<&[PaperNoteView]>) -> String {
    let mut lines = vec!["TY  - JOUR".to_string()];
    lines.push(format!("TI  - {}", sanitize_ris_value(&paper.title)));
    for a in &paper.authors {
        let clean = sanitize_ris_value(a);
        if !clean.is_empty() {
            lines.push(format!("AU  - {clean}"));
        }
    }
    if let Some(year) = paper.year {
        lines.push(format!("PY  - {}", sanitize_ris_value(&year.to_string())));
    }
    if let Some(ref venue) = paper.venue {
        let clean = sanitize_ris_value(venue);
        if !clean.is_empty() {
            lines.push(format!("JO  - {clean}"));
        }
    }
    if let Some(ref doi) = paper.doi {
        let clean = sanitize_ris_value(doi);
        if !clean.is_empty() {
            lines.push(format!("DO  - {clean}"));
        }
    }
    if let Some(ref url) = paper.url {
        let clean = sanitize_ris_value(url);
        if !clean.is_empty() {
            lines.push(format!("UR  - {clean}"));
        }
    }
    if let Some(ref abs) = paper.abstract_text {
        let clean = sanitize_ris_value(abs);
        if !clean.is_empty() {
            lines.push(format!("AB  - {clean}"));
        }
    }
    for t in &paper.tags {
        let clean = sanitize_ris_value(t);
        if !clean.is_empty() {
            lines.push(format!("KW  - {clean}"));
        }
    }
    if let Some(note_rows) = notes {
        if let Some(tldr) = extract_tldr_summary(paper) {
            let clean = sanitize_ris_value(&format!("TL;DR: {tldr}"));
            if !clean.is_empty() {
                lines.push(format!("N1  - {clean}"));
            }
        }
        for note in note_rows {
            let clean = sanitize_ris_value(&format_note_line(note));
            if !clean.is_empty() {
                lines.push(format!("N1  - {clean}"));
            }
        }
    }
    lines.push("ER  -".to_string());
    lines.join("\n")
}

fn format_apa_author(author: &str) -> String {
    if contains_cjk(author) {
        return author.trim().to_string();
    }
    let (last, given) = split_name_parts(author);
    if given.is_empty() {
        return last;
    }
    let initials: Vec<String> = given
        .iter()
        .filter_map(|g| g.chars().next())
        .map(|c| format!("{}.", c.to_ascii_uppercase()))
        .collect();
    format!("{last}, {}", initials.join(" "))
}

pub fn format_apa7(paper: &PaperView) -> String {
    let authors_str = match paper.authors.len() {
        0 => "Unknown Author".to_string(),
        1 => format_apa_author(&paper.authors[0]),
        2 => format!(
            "{}, & {}",
            format_apa_author(&paper.authors[0]),
            format_apa_author(&paper.authors[1])
        ),
        n if n <= 20 => {
            let formatted: Vec<String> = paper.authors.iter().map(|a| format_apa_author(a)).collect();
            let head = formatted[..n - 1].join(", ");
            format!("{head}, & {}", formatted[n - 1])
        }
        n => {
            let first19: Vec<String> = paper.authors[..19]
                .iter()
                .map(|a| format_apa_author(a))
                .collect();
            format!(
                "{}, ... {}",
                first19.join(", "),
                format_apa_author(&paper.authors[n - 1])
            )
        }
    };

    let year_str = paper
        .year
        .map(|y| y.to_string())
        .unwrap_or_else(|| "n.d.".to_string());
    let title = paper.title.trim().trim_end_matches('.');
    let mut out = format!("{authors_str} ({year_str}). {title}.");
    if let Some(ref venue) = paper.venue {
        out.push_str(&format!(" *{venue}*."));
    }
    if let Some(ref doi) = paper.doi {
        out.push_str(&format!(" https://doi.org/{doi}"));
    } else if let Some(ref url) = paper.url {
        out.push_str(&format!(" {url}"));
    }
    out
}

fn format_gbt_author(author: &str) -> String {
    if contains_cjk(author) {
        return author.trim().to_string();
    }
    let (last, given) = split_name_parts(author);
    if given.is_empty() {
        return last.to_ascii_uppercase();
    }
    let initials: String = given
        .iter()
        .filter_map(|g| g.chars().next())
        .map(|c| c.to_ascii_uppercase())
        .collect::<Vec<_>>()
        .into_iter()
        .map(|c| c.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    format!("{} {initials}", last.to_ascii_uppercase())
}

pub fn format_gbt7714(paper: &PaperView) -> String {
    let has_cjk = contains_cjk(&paper.title) || paper.authors.iter().any(|a| contains_cjk(a));
    let authors_str = if paper.authors.is_empty() {
        if has_cjk {
            "佚名".to_string()
        } else {
            "Anonymous".to_string()
        }
    } else if paper.authors.len() <= 3 {
        paper
            .authors
            .iter()
            .map(|a| format_gbt_author(a))
            .collect::<Vec<_>>()
            .join(", ")
    } else {
        let first3 = paper.authors[..3]
            .iter()
            .map(|a| format_gbt_author(a))
            .collect::<Vec<_>>()
            .join(", ");
        if has_cjk {
            format!("{first3}, 等")
        } else {
            format!("{first3}, et al.")
        }
    };

    let doc_type = if paper.url.is_some() || paper.doi.is_some() {
        "[J/OL]"
    } else {
        "[J]"
    };
    let title = paper.title.trim().trim_end_matches('.');
    let mut out = format!("{authors_str}. {title}{doc_type}.");
    match (paper.venue.as_deref(), paper.year) {
        (Some(v), Some(y)) => out.push_str(&format!(" {v}, {y}.")),
        (Some(v), None) => out.push_str(&format!(" {v}.")),
        (None, Some(y)) => out.push_str(&format!(" {y}.")),
        (None, None) => {}
    }
    if let Some(ref doi) = paper.doi {
        out.push_str(&format!(" DOI:{doi}."));
    } else if let Some(ref url) = paper.url {
        out.push_str(&format!(" {url}."));
    }
    out
}

fn is_windows_reserved_device_stem(component: &str) -> bool {
    let trimmed = component.trim_matches(' ').trim_end_matches([' ', '.']);
    let stem = trimmed.split(['.', ':']).next().unwrap_or("").trim();
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "CONIN$"
            | "CONOUT$"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
            | "COM\u{00b9}"
            | "COM\u{00b2}"
            | "COM\u{00b3}"
            | "LPT\u{00b9}"
            | "LPT\u{00b2}"
            | "LPT\u{00b3}"
    )
}

fn atomic_write_citation_file(raw_out: &str, bytes: &[u8]) -> AppResult<()> {
    if raw_out.contains('\0') {
        return Err(AppError::invalid_input(
            "outputPath must not contain NUL bytes",
        ));
    }
    let trimmed = raw_out.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("outputPath must not be empty"));
    }
    if trimmed.starts_with(r"\\.\")
        || trimmed.starts_with(r"\\?\")
        || trimmed.starts_with("//./")
        || trimmed.starts_with("//?/")
    {
        return Err(AppError::invalid_input(format!(
            "outputPath must not target a device namespace: {trimmed}"
        )));
    }

    let path = PathBuf::from(trimmed);
    let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
        return Err(AppError::invalid_input(format!(
            "outputPath must specify a valid file name: {trimmed}"
        )));
    };
    if file_name.trim_end_matches([' ', '.']).is_empty() {
        return Err(AppError::invalid_input(format!(
            "outputPath file name must not be empty: {trimmed}"
        )));
    }

    for comp in path.components() {
        if let Component::Normal(seg) = comp {
            let Some(seg_str) = seg.to_str() else {
                return Err(AppError::invalid_input(
                    "outputPath contains non-UTF-8 path component",
                ));
            };
            if seg_str.contains(':') {
                return Err(AppError::invalid_input(format!(
                    "outputPath must not contain NTFS alternate data stream: {trimmed}"
                )));
            }
            if is_windows_reserved_device_stem(seg_str) {
                return Err(AppError::invalid_input(format!(
                    "outputPath must not use reserved Windows device name: {seg_str}"
                )));
            }
        }
    }

    if let Ok(meta) = std::fs::symlink_metadata(&path) {
        if meta.file_type().is_symlink() {
            return Err(AppError::invalid_input(format!(
                "outputPath must not be a symlink: {}",
                path.display()
            )));
        }
        if meta.is_dir() {
            return Err(AppError::invalid_input(format!(
                "outputPath must be a file path, got directory: {}",
                path.display()
            )));
        }
        if !meta.is_file() {
            return Err(AppError::invalid_input(format!(
                "outputPath is not a regular file: {}",
                path.display()
            )));
        }
    }

    let parent: &Path = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => {
            if let Ok(pmeta) = std::fs::symlink_metadata(p)
                && pmeta.file_type().is_symlink()
            {
                return Err(AppError::invalid_input(format!(
                    "outputPath parent directory must not be a symlink: {}",
                    p.display()
                )));
            }
            std::fs::create_dir_all(p)?;
            p
        }
        _ => Path::new("."),
    };

    let mut tmp = tempfile::Builder::new()
        .prefix(".ks-citations-")
        .suffix(".tmp")
        .tempfile_in(parent)
        .map_err(|e| {
            AppError::export_failed(format!(
                "Failed creating temporary citation file in {}: {e}",
                parent.display()
            ))
        })?;
    tmp.as_file_mut().write_all(bytes)?;
    tmp.as_file_mut().flush()?;

    if let Ok(meta) = std::fs::symlink_metadata(&path) {
        if meta.file_type().is_symlink() {
            return Err(AppError::invalid_input(format!(
                "outputPath must not be a symlink: {}",
                path.display()
            )));
        }
        if meta.is_dir() {
            return Err(AppError::invalid_input(format!(
                "outputPath must be a file path, got directory: {}",
                path.display()
            )));
        }
    }

    tmp.into_temp_path().persist(&path).map_err(|e| {
        AppError::export_failed(format!(
            "Failed persisting citation export to {}: {}",
            path.display(),
            e.error
        ))
    })?;
    Ok(())
}

pub fn research_citations_export(
    conn: &Connection,
    input: CitationExportInput,
) -> AppResult<CitationExportResult> {
    if input.paper_ids.is_empty() {
        return Err(AppError::invalid_input("paperIds must not be empty"));
    }
    let include_notes = input.include_notes.unwrap_or(false);
    let want_notes = include_notes
        && matches!(
            input.format,
            CitationExportFormat::Bibtex | CitationExportFormat::Ris
        );
    let papers_map = load_papers_by_ids(conn, &input.paper_ids)?;
    for pid in &input.paper_ids {
        if !papers_map.contains_key(pid) {
            return Err(AppError::paper_not_found(pid));
        }
    }
    let notes_map = if want_notes {
        load_notes_by_paper_ids(conn, &input.paper_ids)?
    } else {
        HashMap::new()
    };
    let mut formatted = Vec::with_capacity(input.paper_ids.len());
    for pid in &input.paper_ids {
        let paper = papers_map
            .get(pid)
            .ok_or_else(|| AppError::paper_not_found(pid))?;
        let notes_slice = if want_notes {
            Some(notes_map.get(&paper.id).map_or(&[][..], Vec::as_slice))
        } else {
            None
        };
        let item = match input.format {
            CitationExportFormat::Bibtex => format_bibtex_inner(paper, notes_slice),
            CitationExportFormat::Ris => format_ris_inner(paper, notes_slice),
            CitationExportFormat::Apa => format_apa7(paper),
            CitationExportFormat::Gbt7714 => format_gbt7714(paper),
        };
        formatted.push(item);
    }

    let content = match input.format {
        CitationExportFormat::Bibtex | CitationExportFormat::Ris => formatted.join("\n\n"),
        CitationExportFormat::Apa => formatted.join("\n"),
        CitationExportFormat::Gbt7714 => formatted
            .into_iter()
            .enumerate()
            .map(|(idx, line)| format!("[{}] {line}", idx + 1))
            .collect::<Vec<_>>()
            .join("\n"),
    };

    if let Some(ref raw_out) = input.output_path {
        atomic_write_citation_file(raw_out, content.as_bytes())?;
    }

    Ok(CitationExportResult {
        format: input.format,
        content,
        count: input.paper_ids.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bibtex_and_ris_parse_and_format_roundtrip() {
        let bib = r#"
@inproceedings{vaswani2017attention,
  title = {{Attention Is All You Need}},
  author = {Vaswani, Ashish and Shazeer, Noam and Parmar, Niki and Uszkoreit, Jakob},
  booktitle = {Advances in Neural Information Processing Systems},
  year = {2017},
  doi = {10.5555/3295222.3295349},
  eprint = {1706.03762},
  keywords = {transformer, attention; deep learning},
  file = {Full Text:/tmp/vaswani.pdf:PDF}
}
"#;
        let parsed = parse_bibliography(bib, Some("auto")).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].title, "Attention Is All You Need");
        assert_eq!(parsed[0].authors.len(), 4);
        assert_eq!(parsed[0].authors[0], "Ashish Vaswani");
        assert_eq!(parsed[0].year, Some(2017));
        assert_eq!(parsed[0].arxiv_id.as_deref(), Some("1706.03762"));
        assert_eq!(parsed[0].attached_files, vec!["/tmp/vaswani.pdf"]);

        let ris = "TY  - JOUR\nTI  - Deep Residual Learning\nAU  - He, Kaiming\nAU  - Zhang, Xiangyu\nPY  - 2016/06/01\nJO  - CVPR\nDO  - 10.1109/CVPR.2016.90\nAB  - 第一行中文摘要\n第二行中文摘要继续\nER  -\n";
        let ris_parsed = parse_bibliography(ris, Some("auto")).unwrap();
        assert_eq!(ris_parsed.len(), 1);
        assert_eq!(ris_parsed[0].title, "Deep Residual Learning");
        assert_eq!(ris_parsed[0].year, Some(2016));
        assert_eq!(ris_parsed[0].doi.as_deref(), Some("10.1109/cvpr.2016.90"));
        assert_eq!(
            ris_parsed[0].abstract_text.as_deref(),
            Some("第一行中文摘要 第二行中文摘要继续")
        );

        let multiline_bib = r#"
@article{schrodinger1935,
  title = {Quantum Mechanics},
  author = {Schr\"{o}dinger, Erwin and
    Einstein, Albert},
  year = {1935}
}
"#;
        let ml_parsed = parse_bibliography(multiline_bib, Some("bibtex")).unwrap();
        assert_eq!(ml_parsed.len(), 1);
        assert_eq!(
            ml_parsed[0].authors,
            vec!["Erwin Schrödinger", "Albert Einstein"]
        );
    }

    #[test]
    fn research_citations_export_writes_file_when_output_path_given_and_rejects_dir() {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open_memory().unwrap();
        let paper = crate::research::research_paper_create(
            &conn,
            PaperCreateInput {
                title: "Attention Is All You Need".to_string(),
                authors: Some(vec!["Ashish Vaswani".to_string()]),
                year: Some(2017),
                venue: Some("NeurIPS".to_string()),
                ..Default::default()
            },
        )
        .unwrap();

        let out_file = dir.path().join("nested").join("refs.bib");
        let res = research_citations_export(
            &conn,
            CitationExportInput {
                paper_ids: vec![paper.id.clone()],
                format: CitationExportFormat::Bibtex,
                output_path: Some(out_file.to_string_lossy().to_string()),
                include_notes: None,
            },
        )
        .unwrap();
        assert_eq!(res.count, 1);
        assert!(out_file.is_file());
        let written = std::fs::read_to_string(&out_file).unwrap();
        assert_eq!(written, res.content);
        assert!(written.contains("Attention Is All You Need"));

        let err = research_citations_export(
            &conn,
            CitationExportInput {
                paper_ids: vec![paper.id],
                format: CitationExportFormat::Bibtex,
                output_path: Some(dir.path().to_string_lossy().to_string()),
                include_notes: None,
            },
        )
        .unwrap_err();
        assert_eq!(err.code, "invalid_input");
    }

    #[test]
    fn research_citations_export_include_notes_appends_keywords_annote_and_ris_n1() {
        use crate::research::library::{research_note_upsert, research_paper_update};
        use crate::research::types::{PaperNoteKind, PaperNoteUpsertInput, PaperUpdateInput};

        let conn = crate::db::open_memory().unwrap();
        let paper = crate::research::research_paper_create(
            &conn,
            PaperCreateInput {
                title: "Scaling Laws for Neural Language Models".to_string(),
                authors: Some(vec!["Jared Kaplan".to_string()]),
                year: Some(2020),
                venue: Some("arXiv".to_string()),
                tags: Some(vec!["scaling".to_string(), "llm".to_string()]),
                bibtex_raw: Some("@article{Kaplan2020Scaling,\n  title={Scaling}\n}".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        let _ = research_paper_update(
            &conn,
            PaperUpdateInput {
                id: paper.id.clone(),
                tldr_json: Some(r#"{"summary":"Performance scales smoothly as a power-law."}"#.to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        let _ = research_note_upsert(
            &conn,
            PaperNoteUpsertInput {
                id: None,
                paper_id: paper.id.clone(),
                page_number: Some(4),
                quote_text: Some("Compute is the primary bottleneck.".to_string()),
                content_md: "Matches {power-law} slope.".to_string(),
                note_kind: Some(PaperNoteKind::Insight),
            },
        )
        .unwrap();

        let bib_plain = research_citations_export(
            &conn,
            CitationExportInput {
                paper_ids: vec![paper.id.clone()],
                format: CitationExportFormat::Bibtex,
                output_path: None,
                include_notes: Some(false),
            },
        )
        .unwrap();
        assert!(bib_plain.content.starts_with("@article{Kaplan2020Scaling,"));
        assert!(!bib_plain.content.contains("annote ="));
        assert!(!bib_plain.content.contains("keywords ="));

        let bib_rich = research_citations_export(
            &conn,
            CitationExportInput {
                paper_ids: vec![paper.id.clone()],
                format: CitationExportFormat::Bibtex,
                output_path: None,
                include_notes: Some(true),
            },
        )
        .unwrap();
        assert!(bib_rich.content.contains("keywords = {scaling, llm},"));
        assert!(bib_rich.content.contains("annote = {TL;DR: Performance scales smoothly as a power-law."));
        assert!(bib_rich.content.contains(r"Matches \{power-law\} slope."));

        let ris_rich = research_citations_export(
            &conn,
            CitationExportInput {
                paper_ids: vec![paper.id],
                format: CitationExportFormat::Ris,
                output_path: None,
                include_notes: Some(true),
            },
        )
        .unwrap();
        assert!(ris_rich.content.contains("KW  - scaling"));
        assert!(ris_rich.content.contains("N1  - TL;DR: Performance scales smoothly as a power-law."));
        assert!(ris_rich.content.contains("N1  - [p.4] \"Compute is the primary bottleneck.\" — Matches {power-law} slope."));
    }

    #[test]
    fn build_academic_bibliography_dedups_disambiguates_and_resolves_aliases() {
        let conn = crate::db::open_memory().unwrap();
        let p1 = crate::research::research_paper_create(
            &conn,
            PaperCreateInput {
                title: "Attention Is All You Need".to_string(),
                authors: Some(vec!["Ashish Vaswani".to_string(), "Noam Shazeer".to_string()]),
                year: Some(2017),
                venue: Some("NeurIPS".to_string()),
                bibtex_raw: Some("@inproceedings{Vaswani17,\n  title={Attention}\n}".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        let p2 = crate::research::research_paper_create(
            &conn,
            PaperCreateInput {
                title: "Attention & 100% Scaling_Laws #2".to_string(),
                authors: Some(vec!["Ashish Vaswani".to_string()]),
                year: Some(2017),
                venue: Some("Journal of ML".to_string()),
                ..Default::default()
            },
        )
        .unwrap();

        let bib = build_academic_bibliography(&[p1.clone(), p1.clone(), p2.clone()]);
        assert_eq!(bib.entries.len(), 2, "duplicate paper id must be deduplicated");
        assert_eq!(bib.entries[0].citekey, "vaswani2017attention");
        assert_eq!(bib.entries[1].citekey, "vaswani2017attention2");
        assert_eq!(bib.resolve_key("Vaswani17"), Some("vaswani2017attention"));
        assert_eq!(bib.resolve_key("vaswani17"), Some("vaswani2017attention"));
        assert!(bib.entries[0].bibtex_entry.starts_with("@inproceedings{vaswani2017attention,"));
        assert!(bib.entries[0].bibtex_entry.contains("booktitle = {NeurIPS}"));
        assert!(bib.entries[1].bibtex_entry.starts_with("@article{vaswani2017attention2,"));
        assert!(bib.entries[1].bibtex_entry.contains(r"Attention \& 100\% Scaling\_Laws \#2"));
    }

    #[cfg(windows)]
    fn create_test_reparse_or_symlink(link_path: &Path, file_target: &Path, dir_target: &Path) {
        if std::os::windows::fs::symlink_file(file_target, link_path).is_ok() {
            return;
        }
        let status = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &link_path.to_string_lossy(),
                &dir_target.to_string_lossy(),
            ])
            .output()
            .expect("failed running mklink /J");
        assert!(
            status.status.success(),
            "mklink /J failed: {}",
            String::from_utf8_lossy(&status.stderr)
        );
    }

    #[cfg(unix)]
    fn create_test_reparse_or_symlink(link_path: &Path, file_target: &Path, _dir_target: &Path) {
        std::os::unix::fs::symlink(file_target, link_path).unwrap();
    }

    #[test]
    fn bibtex_export_prevents_trailing_backslash_and_brace_newline_breakout() {
        use crate::research::library::research_note_upsert;
        use crate::research::types::{PaperNoteKind, PaperNoteUpsertInput};

        let conn = crate::db::open_memory().unwrap();
        let paper = crate::research::research_paper_create(
            &conn,
            PaperCreateInput {
                title: " Trail\\".to_string(),
                authors: Some(vec!["Alice}\\".to_string()]),
                year: Some(2025),
                venue: Some("NeurIPS\\".to_string()),
                doi: Some("10.1/x}\n@article{injected,".to_string()),
                arxiv_id: Some("2401.00001}\n@article{injected2,".to_string()),
                url: Some("https://example.com/p}\n@article{injected3,".to_string()),
                abstract_text: Some("Abstract ending with \\".to_string()),
                tags: Some(vec!["tag\\".to_string(), "brace}\n@article{inj4,".to_string()]),
                ..Default::default()
            },
        )
        .unwrap();

        let _ = research_note_upsert(
            &conn,
            PaperNoteUpsertInput {
                id: None,
                paper_id: paper.id.clone(),
                page_number: Some(1),
                quote_text: None,
                content_md: "Note ending in \\".to_string(),
                note_kind: Some(PaperNoteKind::Insight),
            },
        )
        .unwrap();

        let exported = research_citations_export(
            &conn,
            CitationExportInput {
                paper_ids: vec![paper.id.clone()],
                format: CitationExportFormat::Bibtex,
                output_path: None,
                include_notes: Some(true),
            },
        )
        .unwrap();

        let reparsed = parse_bibtex(&exported.content).unwrap();
        assert_eq!(
            reparsed.len(),
            1,
            "exported BibTeX must parse as exact 1 entry without breakout: {}",
            exported.content
        );

        // Also verify format_academic_bibtex_entry with adversarial PaperView metadata
        let mut adversarial_view = crate::research::research_paper_get(&conn, &paper.id).unwrap();
        adversarial_view.doi = Some("10.1/x}\n@article{injected,\n  title={Evil},".to_string());
        adversarial_view.arxiv_id = Some("2401.00001\\".to_string());
        adversarial_view.url = Some("https://example.com/a}\n@article{injected2,\n  title={Evil2},".to_string());
        let academic = format_academic_bibtex_entry(&adversarial_view, "bad}\n@article{injkey,");
        let reparsed_academic = parse_bibtex(&academic).unwrap();
        assert_eq!(
            reparsed_academic.len(),
            1,
            "academic BibTeX entry must parse as exact 1 entry: {academic}"
        );
    }

    #[test]
    fn ris_export_prevents_newline_record_and_tag_injection() {
        use crate::research::library::research_note_upsert;
        use crate::research::types::{PaperNoteKind, PaperNoteUpsertInput};

        let conn = crate::db::open_memory().unwrap();
        let paper = crate::research::research_paper_create(
            &conn,
            PaperCreateInput {
                title: "Real Title\nER  -\nTY  - JOUR\nTI  - Forged Record\nL1  - file:///C:/secret.pdf"
                    .to_string(),
                authors: Some(vec!["Doe, Jane\r\nER  -\r\nTY  - JOUR\r\nTI  - Forged Author".to_string()]),
                year: Some(2025),
                venue: Some("ICLR\nER  -\nTY  - JOUR\nTI  - Forged Venue".to_string()),
                tags: Some(vec!["ml\nER  -\nTY  - JOUR\nTI  - Forged Tag".to_string()]),
                ..Default::default()
            },
        )
        .unwrap();

        let _ = research_note_upsert(
            &conn,
            PaperNoteUpsertInput {
                id: None,
                paper_id: paper.id.clone(),
                page_number: Some(2),
                quote_text: None,
                content_md: "Legit note\nER  -\nTY  - JOUR\nTI  - Forged Note".to_string(),
                note_kind: Some(PaperNoteKind::Insight),
            },
        )
        .unwrap();

        let exported = research_citations_export(
            &conn,
            CitationExportInput {
                paper_ids: vec![paper.id],
                format: CitationExportFormat::Ris,
                output_path: None,
                include_notes: Some(true),
            },
        )
        .unwrap();

        let ty_count = exported
            .content
            .lines()
            .filter(|line| line.starts_with("TY  -"))
            .count();
        let er_count = exported
            .content
            .lines()
            .filter(|line| line.starts_with("ER  -"))
            .count();
        let l1_count = exported
            .content
            .lines()
            .filter(|line| line.starts_with("L1  -"))
            .count();
        assert_eq!(ty_count, 1, "expected exact 1 TY record start: {}", exported.content);
        assert_eq!(er_count, 1, "expected exact 1 ER record end: {}", exported.content);
        assert_eq!(l1_count, 0, "forged L1 attachment tag must never appear: {}", exported.content);

        let reparsed = parse_ris(&exported.content).unwrap();
        assert_eq!(reparsed.len(), 1);
    }

    #[test]
    fn bibtex_and_ris_sanitize_non_http_and_credentialed_urls_to_none() {
        let evil_bib = r#"
@article{evil2025,
  title = {Adversarial URL Schemes},
  author = {Attacker, Eve},
  year = {2025},
  url = {javascript:alert(1)},
  pdf = {data:application/pdf;base64,JVBERi0=},
  file = {file:///C:/secret.pdf}
}
@article{cred2025,
  title = {Credentialed URL},
  url = {https://user:secret@arxiv.org/abs/2401.00001},
  pdf = {http://admin@example.com/paper.pdf}
}
@article{good2025,
  title = {Valid HTTPS URL},
  url = {https://arxiv.org/abs/2401.00001}
}
"#;
        let parsed_bib = parse_bibtex(evil_bib).unwrap();
        assert_eq!(parsed_bib.len(), 3);
        assert_eq!(parsed_bib[0].url, None);
        assert_eq!(parsed_bib[0].pdf_url, None);
        assert!(parsed_bib[0].attached_files.is_empty());

        assert_eq!(parsed_bib[1].url, None);
        assert_eq!(parsed_bib[1].pdf_url, None);
        assert_eq!(parsed_bib[1].arxiv_id, None);

        assert_eq!(
            parsed_bib[2].url.as_deref(),
            Some("https://arxiv.org/abs/2401.00001")
        );
        assert_eq!(
            parsed_bib[2].pdf_url.as_deref(),
            Some("https://arxiv.org/pdf/2401.00001.pdf")
        );

        let evil_ris = "\
TY  - JOUR
TI  - Adversarial RIS Entry
UR  - javascript:alert(1)
L1  - file:///C:/secret.pdf
ER  -
TY  - JOUR
TI  - File URL RIS Entry
UR  - file:///etc/passwd
L1  - vbscript:msgbox(1)
ER  -
";
        let parsed_ris = parse_ris(evil_ris).unwrap();
        assert_eq!(parsed_ris.len(), 2);
        assert_eq!(parsed_ris[0].url, None);
        assert_eq!(parsed_ris[0].pdf_url, None);
        assert!(parsed_ris[0].attached_files.is_empty());
        assert_eq!(parsed_ris[1].url, None);
        assert_eq!(parsed_ris[1].pdf_url, None);
        assert!(parsed_ris[1].attached_files.is_empty());
    }

    #[test]
    fn research_citations_export_rejects_empty_nul_reserved_devices_and_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open_memory().unwrap();
        let paper = crate::research::research_paper_create(
            &conn,
            PaperCreateInput {
                title: "Atomic Export Safety".to_string(),
                authors: Some(vec!["Grace Hopper".to_string()]),
                year: Some(2024),
                ..Default::default()
            },
        )
        .unwrap();

        for bad_out in [
            "".to_string(),
            "   ".to_string(),
            format!("{}\0evil.bib", dir.path().display()),
            dir.path().join("CON.bib").to_string_lossy().to_string(),
            dir.path().join("aux.ris").to_string_lossy().to_string(),
            dir.path().join("NUL").to_string_lossy().to_string(),
            dir.path().join("PRN.txt").to_string_lossy().to_string(),
            dir.path().join("COM1.bib").to_string_lossy().to_string(),
            dir.path().join("LPT9.bib").to_string_lossy().to_string(),
            dir.path().join("refs.bib:ads").to_string_lossy().to_string(),
        ] {
            let err = research_citations_export(
                &conn,
                CitationExportInput {
                    paper_ids: vec![paper.id.clone()],
                    format: CitationExportFormat::Bibtex,
                    output_path: Some(bad_out.clone()),
                    include_notes: None,
                },
            )
            .unwrap_err();
            assert_eq!(err.code, "invalid_input", "expected invalid_input for {bad_out:?}");
        }

        let target_file = dir.path().join("victim.txt");
        std::fs::write(&target_file, "DO_NOT_OVERWRITE").unwrap();
        let target_dir = dir.path().join("victim_dir");
        std::fs::create_dir_all(&target_dir).unwrap();
        let link_out = dir.path().join("symlink_out.bib");
        create_test_reparse_or_symlink(&link_out, &target_file, &target_dir);
        assert!(
            std::fs::symlink_metadata(&link_out)
                .unwrap()
                .file_type()
                .is_symlink()
        );

        let sym_err = research_citations_export(
            &conn,
            CitationExportInput {
                paper_ids: vec![paper.id],
                format: CitationExportFormat::Bibtex,
                output_path: Some(link_out.to_string_lossy().to_string()),
                include_notes: None,
            },
        )
        .unwrap_err();
        assert_eq!(sym_err.code, "invalid_input");
        assert_eq!(std::fs::read_to_string(&target_file).unwrap(), "DO_NOT_OVERWRITE");
    }
}
