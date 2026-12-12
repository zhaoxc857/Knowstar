use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use zip::CompressionMethod;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::error::{AppError, AppResult};
use crate::research::bibtex::AcademicBibliography;
use crate::tasks::ResolvedChunk;

use super::{AcademicVenue, ExportFormat, ExportResult};

const TEMPLATE_GENERIC: &str = include_str!("../../assets/latex/generic.tex");
const TEMPLATE_NEURIPS: &str = include_str!("../../assets/latex/neurips.tex");
const TEMPLATE_ICLR: &str = include_str!("../../assets/latex/iclr.tex");
const TEMPLATE_ACL: &str = include_str!("../../assets/latex/acl.tex");
const TEMPLATE_IEEE: &str = include_str!("../../assets/latex/ieee.tex");

#[derive(Debug, Clone)]
pub struct BundledFigure {
    pub archive_rel_path: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct ConvertedLatex {
    pub main_tex: String,
    pub references_bib: String,
    pub readme_txt: String,
    pub figures: Vec<BundledFigure>,
    pub used_citekeys: Vec<String>,
    pub missing_citations: usize,
    pub warnings: Vec<String>,
}

impl AcademicVenue {
    pub fn template_str(self) -> &'static str {
        match self {
            Self::Generic => TEMPLATE_GENERIC,
            Self::Neurips => TEMPLATE_NEURIPS,
            Self::Iclr => TEMPLATE_ICLR,
            Self::Acl => TEMPLATE_ACL,
            Self::Ieee => TEMPLATE_IEEE,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Generic => "Generic Article",
            Self::Neurips => "NeurIPS",
            Self::Iclr => "ICLR",
            Self::Acl => "ACL / EMNLP",
            Self::Ieee => "IEEE Conference (IEEEtran)",
        }
    }

    pub fn bib_style(self) -> &'static str {
        match self {
            Self::Ieee => "IEEEtran",
            Self::Generic | Self::Neurips | Self::Iclr | Self::Acl => "plainnat",
        }
    }

    pub fn uses_numeric_cite(self) -> bool {
        matches!(self, Self::Ieee)
    }

    pub fn typst_bib_style(self, out_lang: &str) -> &'static str {
        match self {
            Self::Ieee => "ieee",
            Self::Neurips | Self::Iclr | Self::Acl => "chicago-author-date",
            Self::Generic => {
                if out_lang.to_ascii_lowercase().starts_with("zh") {
                    "gb-7714-2015-numeric"
                } else {
                    "ieee"
                }
            }
        }
    }
}

pub fn escape_latex_prose(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 16);
    for ch in raw.chars() {
        push_escaped_latex_char(&mut out, ch);
    }
    out
}

fn push_escaped_latex_char(out: &mut String, ch: char) {
    match ch {
        '\\' => out.push_str("\\textbackslash{}"),
        '{' => out.push_str("\\{"),
        '}' => out.push_str("\\}"),
        '%' => out.push_str("\\%"),
        '&' => out.push_str("\\&"),
        '#' => out.push_str("\\#"),
        '_' => out.push_str("\\_"),
        '$' => out.push_str("\\$"),
        '~' => out.push_str("\\textasciitilde{}"),
        '^' => out.push_str("\\textasciicircum{}"),
        _ => out.push(ch),
    }
}

fn escape_latex_url(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    for ch in raw.chars() {
        match ch {
            '%' => out.push_str("\\%"),
            '#' => out.push_str("\\#"),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '\\' => out.push('/'),
            _ => out.push(ch),
        }
    }
    out
}

fn contains_cjk(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(
            c as u32,
            0x3000..=0x303F
                | 0x3400..=0x4DBF
                | 0x4E00..=0x9FFF
                | 0xF900..=0xFAFF
                | 0xFF00..=0xFFEF
        )
    })
}

fn listings_language(raw_info: &str) -> Option<&'static str> {
    let token = raw_info.split_whitespace().next().unwrap_or("");
    match token.to_ascii_lowercase().as_str() {
        "python" | "py" => Some("Python"),
        "c" => Some("C"),
        "cpp" | "c++" | "cxx" => Some("C++"),
        "java" => Some("Java"),
        "sql" => Some("SQL"),
        "tex" | "latex" => Some("TeX"),
        "bash" => Some("bash"),
        "sh" | "shell" => Some("sh"),
        "matlab" => Some("Matlab"),
        "r" => Some("R"),
        "html" => Some("HTML"),
        "xml" => Some("XML"),
        _ => None,
    }
}

fn looks_like_academic_citekey(token: &str) -> bool {
    if token.len() < 5 || token.len() > 80 {
        return false;
    }
    let mut chars = token.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_alphabetic() {
        return false;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':')) {
        return false;
    }
    // Heuristic: contains a 4-digit publication year (19xx or 20xx)
    let bytes = token.as_bytes();
    bytes.windows(4).any(|w| {
        w.iter().all(|b| b.is_ascii_digit())
            && ((w[0] == b'1' && w[1] == b'9') || (w[0] == b'2' && w[1] == b'0'))
    })
}

fn format_latex_locator(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !matches!(c, '[' | ']' | '{' | '}' | '\r' | '\n'))
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some(rest) = trimmed.strip_prefix("p.") {
        let num = rest.trim();
        if !num.is_empty() {
            return format!("p.~{}", escape_latex_prose(num));
        }
    } else if let Some(rest) = trimmed.strip_prefix("pp.") {
        let num = rest.trim();
        if !num.is_empty() {
            return format!("pp.~{}", escape_latex_prose(num));
        }
    }
    escape_latex_prose(trimmed)
}

struct StudyRef {
    chunk: ResolvedChunk,
}

struct LatexConverter<'a> {
    citations: &'a HashMap<String, ResolvedChunk>,
    bibliography: Option<&'a AcademicBibliography>,
    include_citations: bool,
    venue: AcademicVenue,
    is_zh: bool,
    has_asset_root: bool,
    allowed_asset_root: Option<PathBuf>,
    used_bib_set: BTreeSet<String>,
    used_bib_order: Vec<String>,
    study_ref_map: HashMap<String, usize>,
    study_refs: Vec<StudyRef>,
    missing_citations: usize,
    warnings: BTreeSet<String>,
    figures_by_canonical: HashMap<PathBuf, String>,
    figures: Vec<BundledFigure>,
    ref_defs: HashMap<String, String>,
}

impl<'a> LatexConverter<'a> {
    fn new(
        citations: &'a HashMap<String, ResolvedChunk>,
        bibliography: Option<&'a AcademicBibliography>,
        include_citations: bool,
        venue: AcademicVenue,
        out_lang: &str,
        allowed_asset_root: Option<&Path>,
    ) -> Self {
        let has_asset_root = allowed_asset_root.is_some();
        let canonical_root = allowed_asset_root.and_then(|p| std::fs::canonicalize(p).ok());
        Self {
            citations,
            bibliography: bibliography.filter(|b| !b.is_empty()),
            include_citations,
            venue,
            is_zh: out_lang.to_ascii_lowercase().starts_with("zh"),
            has_asset_root,
            allowed_asset_root: canonical_root,
            used_bib_set: BTreeSet::new(),
            used_bib_order: Vec::new(),
            study_ref_map: HashMap::new(),
            study_refs: Vec::new(),
            missing_citations: 0,
            warnings: BTreeSet::new(),
            figures_by_canonical: HashMap::new(),
            figures: Vec::new(),
            ref_defs: HashMap::new(),
        }
    }

    fn add_warning(&mut self, code: &str) {
        self.warnings.insert(code.to_string());
    }

    fn record_bib_key(&mut self, key: &str) {
        if self.used_bib_set.insert(key.to_string()) {
            self.used_bib_order.push(key.to_string());
        }
    }

    fn format_parenthetical_cite(&self, keys: &[String], locator: Option<&str>) -> String {
        let cmd = if self.venue.uses_numeric_cite() {
            "\\cite"
        } else {
            "\\citep"
        };
        let joined = keys.join(", ");
        if let Some(loc) = locator.filter(|l| !l.is_empty()) {
            format!("{cmd}[{loc}]{{{joined}}}")
        } else {
            format!("{cmd}{{{joined}}}")
        }
    }

    fn format_narrative_cite(&self, key: &str) -> String {
        if self.venue.uses_numeric_cite() {
            format!("\\cite{{{key}}}")
        } else {
            format!("\\citet{{{key}}}")
        }
    }

    fn convert_markdown(&mut self, markdown: &str) -> (Option<String>, String) {
        let normalized = markdown.replace("\r\n", "\n").replace('\r', "\n");
        let lines: Vec<&str> = normalized.split('\n').collect();
        self.ref_defs = collect_ref_defs(&lines);

        let mut extracted_abstract: Option<String> = None;
        let mut out = String::with_capacity(normalized.len() + 256);
        let mut i = 0usize;

        while i < lines.len() {
            let line = lines[i];
            let trimmed_start = line.trim_start();
            let trimmed = line.trim();

            if trimmed.is_empty() {
                i += 1;
                continue;
            }

            // Skip pure Markdown reference link definitions ([ref]: url)
            if parse_ref_def_line(trimmed_start).is_some() {
                i += 1;
                continue;
            }

            // 1. Fenced code block (``` or ~~~)
            if let Some((fence_ch, fence_len, info)) = parse_fence_open(trimmed_start) {
                let mut code_lines = Vec::new();
                let mut j = i + 1;
                while j < lines.len() {
                    if is_fence_close(lines[j].trim_start(), fence_ch, fence_len) {
                        j += 1;
                        break;
                    }
                    code_lines.push(lines[j]);
                    j += 1;
                }
                let info_lang = info.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
                if info_lang == "ks-question" {
                    self.add_warning("question_rendered_as_card");
                    self.emit_quote_block(&code_lines, Some("Question"), &mut out);
                } else {
                    if info_lang == "mermaid" {
                        self.add_warning("mermaid_kept_as_source");
                    }
                    let raw_body = code_lines.join("\n").replace("\\end{lstlisting}", "\\end{lstl{}isting}");
                    if let Some(lang) = listings_language(info) {
                        out.push_str(&format!("\\begin{{lstlisting}}[language={lang}]\n"));
                    } else {
                        out.push_str("\\begin{lstlisting}\n");
                    }
                    out.push_str(&raw_body);
                    if !raw_body.ends_with('\n') && !raw_body.is_empty() {
                        out.push('\n');
                    }
                    out.push_str("\\end{lstlisting}\n\n");
                }
                i = j;
                continue;
            }

            // 2. :::question ... ::: directive
            if trimmed.to_ascii_lowercase().starts_with(":::question") {
                let mut q_lines = Vec::new();
                let mut j = i + 1;
                let mut closed = false;
                while j < lines.len() {
                    if lines[j].trim() == ":::" {
                        closed = true;
                        j += 1;
                        break;
                    }
                    q_lines.push(lines[j]);
                    j += 1;
                }
                if closed {
                    self.add_warning("question_rendered_as_card");
                    self.emit_quote_block(
                        &q_lines,
                        Some(if self.is_zh { "练习题" } else { "Question" }),
                        &mut out,
                    );
                    i = j;
                    continue;
                }
            }

            // 3. Display math block ($$ ... $$ or \[ ... \]) preserved verbatim
            if let Some(after_open) = trimmed_start.strip_prefix("$$") {
                if let Some(close_rel) = find_closing_dollars(after_open, 2) {
                    let math_inner = &after_open[..close_rel];
                    let suffix = &after_open[close_rel + 2..];
                    out.push_str("$$");
                    out.push_str(math_inner);
                    out.push_str("$$");
                    if !suffix.trim().is_empty() {
                        out.push(' ');
                        out.push_str(&self.render_inline(suffix.trim()));
                    }
                    out.push_str("\n\n");
                    i += 1;
                    continue;
                }
                let mut j = i + 1;
                let mut found_close: Option<(usize, usize)> = None;
                while j < lines.len() {
                    let cand_ts = lines[j].trim_start();
                    let cand_t = lines[j].trim();
                    if parse_fence_open(cand_ts).is_some()
                        || parse_atx_heading(cand_t).is_some()
                        || is_horizontal_rule(cand_t)
                    {
                        break;
                    }
                    if let Some(close_pos) = find_closing_dollars(lines[j], 2) {
                        found_close = Some((j, close_pos));
                        break;
                    }
                    j += 1;
                }
                if let Some((close_idx, close_pos)) = found_close {
                    out.push_str(line);
                    out.push('\n');
                    for mid in &lines[i + 1..close_idx] {
                        out.push_str(mid);
                        out.push('\n');
                    }
                    let prefix = &lines[close_idx][..close_pos + 2];
                    let suffix = &lines[close_idx][close_pos + 2..];
                    out.push_str(prefix);
                    if !suffix.trim().is_empty() {
                        out.push(' ');
                        out.push_str(&self.render_inline(suffix.trim()));
                    }
                    out.push_str("\n\n");
                    i = close_idx + 1;
                    continue;
                }
                out.push_str(&self.render_inline(trimmed));
                out.push_str("\n\n");
                i += 1;
                continue;
            }

            if trimmed_start.starts_with("\\[") {
                if trimmed_start.contains("\\]") {
                    out.push_str(line);
                    out.push_str("\n\n");
                    i += 1;
                    continue;
                }
                out.push_str(line);
                out.push('\n');
                let mut j = i + 1;
                while j < lines.len() {
                    out.push_str(lines[j]);
                    out.push('\n');
                    if lines[j].contains("\\]") {
                        j += 1;
                        break;
                    }
                    j += 1;
                }
                out.push('\n');
                i = j;
                continue;
            }

            // 4. Headings (#..######)
            if let Some((level, heading_text)) = parse_atx_heading(trimmed) {
                let heading_plain = heading_text.trim();
                if extracted_abstract.is_none()
                    && level <= 2
                    && (heading_plain.eq_ignore_ascii_case("abstract") || heading_plain == "摘要")
                {
                    let mut abs_paragraphs: Vec<String> = Vec::new();
                    let mut cur_para: Vec<String> = Vec::new();
                    let mut j = i + 1;
                    while j < lines.len() && lines[j].trim().is_empty() {
                        j += 1;
                    }
                    while j < lines.len() {
                        let candidate = lines[j].trim();
                        if candidate.is_empty() {
                            if !cur_para.is_empty() {
                                abs_paragraphs.push(cur_para.join(" "));
                                cur_para.clear();
                            }
                            j += 1;
                            continue;
                        }
                        if parse_atx_heading(candidate).is_some()
                            || is_horizontal_rule(candidate)
                            || parse_fence_open(lines[j].trim_start()).is_some()
                        {
                            break;
                        }
                        cur_para.push(self.render_inline(candidate));
                        j += 1;
                    }
                    if !cur_para.is_empty() {
                        abs_paragraphs.push(cur_para.join(" "));
                    }
                    if !abs_paragraphs.is_empty() {
                        extracted_abstract = Some(abs_paragraphs.join("\n\n"));
                        i = j;
                        continue;
                    }
                }

                let rendered = self.render_inline(heading_plain);
                let cmd = match level {
                    1 => "\\section",
                    2 => "\\subsection",
                    3 => "\\subsubsection",
                    4 => "\\paragraph",
                    _ => "\\subparagraph",
                };
                out.push_str(&format!("{cmd}{{{rendered}}}\n\n"));
                i += 1;
                continue;
            }

            // 5. Horizontal rule
            if is_horizontal_rule(trimmed) {
                out.push_str("\\par\\noindent\\rule{\\linewidth}{0.4pt}\\par\n\n");
                i += 1;
                continue;
            }

            // 6. Markdown Pipe Table -> booktabs table
            if i + 1 < lines.len()
                && line.contains('|')
                && let Some(aligns) = parse_table_separator(lines[i + 1])
            {
                let headers = split_pipe_table_row(line);
                if headers.len() >= 2 && aligns.len() >= 2 {
                    let col_count = headers.len().max(aligns.len());
                    let mut col_spec = String::with_capacity(col_count);
                    for col_idx in 0..col_count {
                        col_spec.push(*aligns.get(col_idx).unwrap_or(&'l'));
                    }
                    let mut rows = Vec::new();
                    let mut j = i + 2;
                    while j < lines.len() {
                        let r = lines[j].trim();
                        if r.is_empty() || !r.contains('|') {
                            break;
                        }
                        rows.push(split_pipe_table_row(r));
                        j += 1;
                    }

                    let use_resize = col_count >= 5;
                    out.push_str("\\begin{table}[htbp]\n  \\centering\n");
                    if use_resize {
                        out.push_str("  \\resizebox{\\linewidth}{!}{%\n");
                    }
                    out.push_str(&format!("  \\begin{{tabular}}{{{col_spec}}}\n"));
                    out.push_str("    \\toprule\n");
                    let rendered_headers: Vec<String> = (0..col_count)
                        .map(|idx| {
                            let cell = headers.get(idx).map(String::as_str).unwrap_or("");
                            format!("\\textbf{{{}}}", self.render_inline(cell))
                        })
                        .collect();
                    out.push_str(&format!("    {} \\\\\n", rendered_headers.join(" & ")));
                    out.push_str("    \\midrule\n");
                    for row in rows {
                        let rendered_cells: Vec<String> = (0..col_count)
                            .map(|idx| {
                                let cell = row.get(idx).map(String::as_str).unwrap_or("");
                                self.render_inline(cell)
                            })
                            .collect();
                        out.push_str(&format!("    {} \\\\\n", rendered_cells.join(" & ")));
                    }
                    out.push_str("    \\bottomrule\n");
                    out.push_str("  \\end{tabular}\n");
                    if use_resize {
                        out.push_str("  }\n");
                    }
                    out.push_str("\\end{table}\n\n");
                    i = j;
                    continue;
                }
            }

            // 7. Standalone image paragraph (Markdown or HTML <img>) -> LaTeX figure environment
            if let Some((alt, dest)) = parse_standalone_image(trimmed, &self.ref_defs) {
                let block = self.handle_image(&alt, &dest, true);
                out.push_str(&block);
                out.push_str("\n\n");
                i += 1;
                continue;
            }
            if trimmed.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("<img")) {
                let mut joined = trimmed.to_string();
                let mut end_line = i;
                while super::preprocess::has_unclosed_html_img(&joined)
                    && end_line + 1 < lines.len()
                    && !lines[end_line + 1].trim().is_empty()
                {
                    end_line += 1;
                    joined.push(' ');
                    joined.push_str(lines[end_line].trim());
                }
                if let Some(parsed) = super::preprocess::parse_html_img_tag(&joined)
                    && parsed.consumed == joined.len()
                {
                    let block = self.handle_html_img(&parsed, true);
                    if !block.is_empty() {
                        out.push_str(&block);
                        out.push_str("\n\n");
                    }
                    i = end_line + 1;
                    continue;
                }
            }

            // 8. Blockquotes & GitHub Callouts
            if trimmed_start.starts_with('>') {
                let mut quote_lines = Vec::new();
                let mut j = i;
                while j < lines.len() && lines[j].trim_start().starts_with('>') {
                    let raw = lines[j].trim_start();
                    let stripped = raw
                        .strip_prefix("> ")
                        .or_else(|| raw.strip_prefix('>'))
                        .unwrap_or("");
                    quote_lines.push(stripped);
                    j += 1;
                }
                if let Some((callout_title, body_start)) =
                    parse_callout_first_line(&quote_lines, self.is_zh)
                {
                    self.emit_quote_block(&quote_lines[body_start..], Some(&callout_title), &mut out);
                } else {
                    self.emit_quote_block(&quote_lines, None, &mut out);
                }
                i = j;
                continue;
            }

            // 9. Lists (unordered & ordered, with nesting)
            if parse_list_item(line).is_some() {
                let mut j = i;
                let mut stack: Vec<(usize, bool)> = Vec::new();
                while j < lines.len() {
                    let cur = lines[j];
                    if cur.trim().is_empty() {
                        // Look ahead: if next non-empty line is still a list item, keep going
                        if j + 1 < lines.len() && parse_list_item(lines[j + 1]).is_some() {
                            j += 1;
                            continue;
                        }
                        break;
                    }
                    let Some((indent, is_ordered, item_text)) = parse_list_item(cur) else {
                        break;
                    };
                    while let Some(&(top_indent, top_ordered)) = stack.last() {
                        if indent < top_indent || (indent == top_indent && is_ordered != top_ordered)
                        {
                            out.push_str(if top_ordered {
                                "\\end{enumerate}\n"
                            } else {
                                "\\end{itemize}\n"
                            });
                            stack.pop();
                        } else {
                            break;
                        }
                    }
                    if stack.last().is_none_or(|&(top_indent, _)| indent > top_indent) {
                        out.push_str(if is_ordered {
                            "\\begin{enumerate}\n"
                        } else {
                            "\\begin{itemize}\n"
                        });
                        stack.push((indent, is_ordered));
                    }
                    let rendered_item = self.render_list_item_text(item_text);
                    out.push_str(&format!("  \\item {rendered_item}\n"));
                    j += 1;
                }
                while let Some((_, top_ordered)) = stack.pop() {
                    out.push_str(if top_ordered {
                        "\\end{enumerate}\n"
                    } else {
                        "\\end{itemize}\n"
                    });
                }
                out.push('\n');
                i = j;
                continue;
            }

            // 10. Regular paragraph
            let mut para_lines = Vec::new();
            let mut j = i;
            while j < lines.len() {
                let cur = lines[j];
                let cur_trim = cur.trim();
                if cur_trim.is_empty() {
                    break;
                }
                if j > i
                    && (parse_atx_heading(cur_trim).is_some()
                        || parse_fence_open(cur.trim_start()).is_some()
                        || cur.trim_start().starts_with("$$")
                        || cur.trim_start().starts_with("\\[")
                        || cur.trim_start().starts_with('>')
                        || is_horizontal_rule(cur_trim)
                        || parse_list_item(cur).is_some()
                        || parse_standalone_image(cur_trim, &self.ref_defs).is_some()
                        || (j + 1 < lines.len()
                            && cur.contains('|')
                            && parse_table_separator(lines[j + 1]).is_some()))
                {
                    break;
                }
                let mut combined = cur_trim.to_string();
                while super::preprocess::has_unclosed_html_img(&combined)
                    && j + 1 < lines.len()
                    && !lines[j + 1].trim().is_empty()
                {
                    j += 1;
                    combined.push(' ');
                    combined.push_str(lines[j].trim());
                }
                para_lines.push(self.render_inline(&combined));
                j += 1;
            }
            if !para_lines.is_empty() {
                out.push_str(&para_lines.join("\n"));
                out.push_str("\n\n");
            }
            i = j;
        }

        // If non-paper study citations were used (fallback for study notes), append a clean booktabs table
        if self.include_citations && !self.study_refs.is_empty() {
            let heading = if self.is_zh {
                "参考来源"
            } else {
                "Source References"
            };
            out.push_str(&format!("\\section*{{{heading}}}\n"));
            out.push_str("\\begin{enumerate}\n");
            for sref in &self.study_refs {
                let c = &sref.chunk;
                let pages = if c.page_start == c.page_end {
                    format!("p.~{}", c.page_start)
                } else {
                    format!("pp.~{}--{}", c.page_start, c.page_end)
                };
                out.push_str(&format!(
                    "  \\item \\textbf{{{}}} ({}, {}): {}\n",
                    escape_latex_prose(&c.material_title),
                    escape_latex_prose(&c.section_title),
                    pages,
                    escape_latex_prose(&c.snippet),
                ));
            }
            out.push_str("\\end{enumerate}\n\n");
        }

        (extracted_abstract, out.trim_end().to_string())
    }

    fn emit_quote_block(&mut self, raw_lines: &[&str], title: Option<&str>, out: &mut String) {
        out.push_str("\\begin{quote}\n");
        if let Some(t) = title {
            out.push_str(&format!("\\textbf{{{}}}\\par\n", self.render_inline(t)));
        }
        let mut rendered_lines = Vec::new();
        for &l in raw_lines {
            let trimmed = l.trim();
            if trimmed.is_empty() {
                if !rendered_lines.is_empty() {
                    out.push_str(&rendered_lines.join("\n"));
                    out.push_str("\\par\n");
                    rendered_lines.clear();
                }
            } else {
                rendered_lines.push(self.render_inline(trimmed));
            }
        }
        if !rendered_lines.is_empty() {
            out.push_str(&rendered_lines.join("\n"));
            out.push('\n');
        }
        out.push_str("\\end{quote}\n\n");
    }

    fn render_list_item_text(&mut self, raw: &str) -> String {
        if let Some(rest) = raw
            .strip_prefix("[x] ")
            .or_else(|| raw.strip_prefix("[X] "))
        {
            format!("\\texttt{{[x]}} {}", self.render_inline(rest))
        } else if let Some(rest) = raw.strip_prefix("[ ] ") {
            format!("\\texttt{{[ ]}} {}", self.render_inline(rest))
        } else {
            self.render_inline(raw)
        }
    }

    fn render_inline(&mut self, line: &str) -> String {
        let mut out = String::with_capacity(line.len() + 32);
        let bytes = line.as_bytes();
        let mut idx = 0usize;

        while idx < bytes.len() {
            // 1. Inline code span (`...`)
            if bytes[idx] == b'`' {
                let ticks = count_repeating(bytes, idx, b'`');
                if let Some(close_pos) = find_closing_ticks(bytes, idx + ticks, ticks) {
                    let inner = &line[idx + ticks..close_pos];
                    let trimmed_inner =
                        if inner.len() >= 2 && inner.starts_with(' ') && inner.ends_with(' ') {
                            &inner[1..inner.len() - 1]
                        } else {
                            inner
                        };
                    out.push_str("\\texttt{");
                    out.push_str(&escape_latex_prose(trimmed_inner));
                    out.push('}');
                    idx = close_pos + ticks;
                    continue;
                }
                for _ in 0..ticks {
                    out.push('`');
                }
                idx += ticks;
                continue;
            }

            // 2. Backslash sequences: \(...\), \[...\], or Markdown escaped punctuation
            if bytes[idx] == b'\\' && idx + 1 < bytes.len() {
                if line[idx..].starts_with("\\(")
                    && let Some(rel_end) = line[idx + 2..].find("\\)")
                {
                    let end = idx + 2 + rel_end + 2;
                    out.push_str(&line[idx..end]);
                    idx = end;
                    continue;
                }
                if line[idx..].starts_with("\\[")
                    && let Some(rel_end) = line[idx + 2..].find("\\]")
                {
                    let end = idx + 2 + rel_end + 2;
                    out.push_str(&line[idx..end]);
                    idx = end;
                    continue;
                }
                let next_byte = bytes[idx + 1];
                if next_byte.is_ascii_punctuation() {
                    push_escaped_latex_char(&mut out, next_byte as char);
                    idx += 2;
                    continue;
                }
            }

            // 3. Inline / single-line display math ($...$ or $$...$$) preserved verbatim!
            //    Rescue standalone LLM-wrapped citations like `$[[cite:ck_1|p.3]]$`.
            if bytes[idx] == b'$' {
                let dlen = count_repeating(bytes, idx, b'$');
                if dlen <= 2
                    && let Some(close_rel) = find_closing_dollars(&line[idx + dlen..], dlen)
                {
                    let inner = line[idx + dlen..idx + dlen + close_rel].trim();
                    if dlen == 1
                        && let Some(cite_body) = inner
                            .strip_prefix("[[cite:")
                            .and_then(|s| s.strip_suffix("]]"))
                        && !cite_body.contains("]]")
                    {
                        let (raw_id, raw_label) = match cite_body.split_once('|') {
                            Some((id, lbl)) => (id.trim(), lbl.trim()),
                            None => (cite_body.trim(), ""),
                        };
                        let replacement = self.resolve_knowstar_citation(raw_id, raw_label);
                        if !replacement.is_empty() {
                            out.push_str(&replacement);
                        }
                        idx = idx + dlen + close_rel + dlen;
                        continue;
                    }
                    let end = idx + dlen + close_rel + dlen;
                    out.push_str(&line[idx..end]);
                    idx = end;
                    continue;
                }
                for _ in 0..dlen {
                    out.push_str("\\$");
                }
                idx += dlen;
                continue;
            }

            // 4. KnowStar citation [[cite:<id>|<label>]]
            if line[idx..].starts_with("[[cite:")
                && let Some(rel_end) = line[idx + 7..].find("]]")
                && !line[idx + 7..idx + 7 + rel_end].contains('\n')
            {
                let inner = &line[idx + 7..idx + 7 + rel_end];
                let (raw_id, raw_label) = match inner.split_once('|') {
                    Some((id, lbl)) => (id.trim(), lbl.trim()),
                    None => (inner.trim(), ""),
                };
                let replacement = self.resolve_knowstar_citation(raw_id, raw_label);
                if replacement.is_empty() {
                    let after = &line[idx + 7 + rel_end + 2..];
                    if out.ends_with(' ')
                        && after
                            .chars()
                            .next()
                            .is_none_or(|c| c == ' ' || is_closing_punct(c))
                    {
                        out.pop();
                    }
                } else {
                    out.push_str(&replacement);
                }
                idx = idx + 7 + rel_end + 2;
                continue;
            }

            // 5. Inline image ![alt](dest) or ![alt][ref]
            if line[idx..].starts_with("![") {
                if let Some((alt, dest, consumed)) = parse_md_image(&line[idx..]) {
                    let rendered = self.handle_image(&alt, &dest, false);
                    out.push_str(&rendered);
                    idx += consumed;
                    continue;
                }
                if let Some((alt, dest, consumed)) =
                    parse_md_ref_image(&line[idx..], &self.ref_defs)
                {
                    let rendered = self.handle_image(&alt, &dest, false);
                    out.push_str(&rendered);
                    idx += consumed;
                    continue;
                }
            }

            // 5.5. Inline raw HTML <img ...>
            if bytes[idx] == b'<'
                && let Some(parsed) = super::preprocess::parse_html_img_tag(&line[idx..])
            {
                let rendered = self.handle_html_img(&parsed, false);
                out.push_str(&rendered);
                idx += parsed.consumed;
                continue;
            }

            // 6. Bracketed Pandoc citation [@key, p. 3; @key2]
            if bytes[idx] == b'['
                && self.include_citations
                && let Some((rendered_cite, consumed)) = self.try_parse_bracket_cite(&line[idx..])
            {
                out.push_str(&rendered_cite);
                idx += consumed;
                continue;
            }

            // 7. Markdown link [text](url)
            if bytes[idx] == b'['
                && let Some((text, url, consumed)) = parse_md_link(&line[idx..])
            {
                let rendered_text = self.render_inline(&text);
                let trimmed_url = url.trim();
                let lower = trimmed_url.to_ascii_lowercase();
                if lower.starts_with("http://") || lower.starts_with("https://") {
                    out.push_str(&format!(
                        "\\href{{{}}}{{{rendered_text}}}",
                        escape_latex_url(trimmed_url)
                    ));
                } else {
                    out.push_str(&rendered_text);
                }
                idx += consumed;
                continue;
            }

            // 8. Narrative @citekey in prose (strictly matched against linked bibliography)
            if bytes[idx] == b'@' && self.include_citations {
                let prev_src_char = line[..idx].chars().next_back();
                let boundary_ok = prev_src_char.is_none_or(|c| {
                    !c.is_ascii_alphanumeric()
                        && !matches!(c, '_' | '.' | '+' | '-' | '/' | '%' | '=' | '@' | '\\')
                });
                if boundary_ok && let Some(ident_len) = scan_citekey_ident(&line[idx + 1..]) {
                    let ident = &line[idx + 1..idx + 1 + ident_len];
                    let after_ident = &line[idx + 1 + ident_len..];
                    let resolved = if after_ident.starts_with('@') {
                        None
                    } else {
                        self.bibliography
                            .and_then(|b| b.resolve_key(ident))
                            .map(ToOwned::to_owned)
                    };
                    if let Some(key) = resolved {
                        self.record_bib_key(&key);
                        out.push_str(&self.format_narrative_cite(&key));
                        idx += 1 + ident_len;
                        continue;
                    }
                }
            }

            // 9. Bold+Italic (***...***), Bold (**...**), Italic (*...* or word-bounded _..._)
            if line[idx..].starts_with("***")
                && let Some(rel_end) = find_closing_delim(&line[idx + 3..], "***")
                && rel_end > 0
            {
                let inner = &line[idx + 3..idx + 3 + rel_end];
                out.push_str(&format!(
                    "\\textbf{{\\emph{{{}}}}}",
                    self.render_inline(inner)
                ));
                idx += 3 + rel_end + 3;
                continue;
            }

            if line[idx..].starts_with("**")
                && let Some(rel_end) = find_closing_delim(&line[idx + 2..], "**")
                && rel_end > 0
            {
                let inner = &line[idx + 2..idx + 2 + rel_end];
                out.push_str(&format!("\\textbf{{{}}}", self.render_inline(inner)));
                idx += 2 + rel_end + 2;
                continue;
            }

            if bytes[idx] == b'*'
                && idx + 1 < bytes.len()
                && !bytes[idx + 1].is_ascii_whitespace()
                && bytes[idx + 1] != b'*'
                && let Some(rel_end) = find_closing_single_star(&line[idx + 1..])
                && rel_end > 0
            {
                let inner = &line[idx + 1..idx + 1 + rel_end];
                out.push_str(&format!("\\emph{{{}}}", self.render_inline(inner)));
                idx += 1 + rel_end + 1;
                continue;
            }

            if bytes[idx] == b'_' {
                let prev_is_word = idx > 0
                    && line[..idx]
                        .chars()
                        .last()
                        .is_some_and(|c| c.is_alphanumeric());
                if !prev_is_word
                    && idx + 1 < bytes.len()
                    && !bytes[idx + 1].is_ascii_whitespace()
                    && bytes[idx + 1] != b'_'
                    && let Some(rel_end) = find_closing_word_underscore(&line[idx + 1..])
                    && rel_end > 0
                {
                    let inner = &line[idx + 1..idx + 1 + rel_end];
                    out.push_str(&format!("\\emph{{{}}}", self.render_inline(inner)));
                    idx += 1 + rel_end + 1;
                    continue;
                }
            }

            // 10. Regular prose character -> escape LaTeX special characters
            let ch = line[idx..].chars().next().unwrap();
            push_escaped_latex_char(&mut out, ch);
            idx += ch.len_utf8();
        }

        out
    }

    fn resolve_knowstar_citation(&mut self, chunk_id: &str, raw_label: &str) -> String {
        if !self.include_citations || chunk_id.is_empty() {
            return String::new();
        }

        if let Some(chunk) = self.citations.get(chunk_id) {
            if let Some(citekey) = self
                .bibliography
                .and_then(|b| b.material_to_citekey.get(&chunk.material_id))
                .cloned()
            {
                self.record_bib_key(&citekey);
                let locator = if !raw_label.is_empty() {
                    format_latex_locator(raw_label)
                } else if chunk.page_start > 0 {
                    format!("p.~{}", chunk.page_start)
                } else {
                    String::new()
                };
                return self.format_parenthetical_cite(
                    &[citekey],
                    if locator.is_empty() {
                        None
                    } else {
                        Some(&locator)
                    },
                );
            }

            // Fallback for non-paper study notes
            let ref_idx = if let Some(&existing) = self.study_ref_map.get(chunk_id) {
                existing
            } else {
                let next_idx = self.study_refs.len() + 1;
                self.study_ref_map.insert(chunk_id.to_string(), next_idx);
                self.study_refs.push(StudyRef {
                    chunk: chunk.clone(),
                });
                next_idx
            };
            let display = if !raw_label.is_empty() {
                escape_latex_prose(raw_label)
            } else {
                format!("p.~{}", chunk.page_start)
            };
            format!("[{display}]\\textsuperscript{{[{ref_idx}]}}")
        } else {
            if let Some(citekey) = self
                .bibliography
                .and_then(|b| {
                    b.paper_to_citekey
                        .get(chunk_id)
                        .map(String::as_str)
                        .or_else(|| b.resolve_key(chunk_id))
                })
                .map(ToOwned::to_owned)
            {
                self.record_bib_key(&citekey);
                let locator = format_latex_locator(raw_label);
                return self.format_parenthetical_cite(
                    &[citekey],
                    if locator.is_empty() {
                        None
                    } else {
                        Some(&locator)
                    },
                );
            }

            self.missing_citations += 1;
            self.add_warning("missing_citations_omitted");
            if !raw_label.is_empty() {
                format!("[{}]", escape_latex_prose(raw_label))
            } else {
                String::new()
            }
        }
    }

    fn try_parse_bracket_cite(&mut self, s: &str) -> Option<(String, usize)> {
        if !s.starts_with('[') {
            return None;
        }
        let close = s[1..].find(']')?;
        let inner = s[1..1 + close].trim();
        if inner.is_empty() || !inner.contains('@') {
            return None;
        }
        // Make sure it isn't a markdown link `[text](url)` or `[text][ref]`
        let after = &s[1 + close + 1..];
        if after.starts_with('(') || after.starts_with('[') {
            return None;
        }

        let parts: Vec<&str> = inner.split(';').collect();
        let mut keys: Vec<String> = Vec::new();
        let mut single_locator: Option<String> = None;
        let mut any_recognized = false;

        for part in &parts {
            let p = part.trim();
            let p_no_minus = p.strip_prefix('-').unwrap_or(p).trim_start();
            let after_at = p_no_minus.strip_prefix('@')?;
            let ident_len = scan_citekey_ident(after_at)?;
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
            let rest = tail.trim();
            let loc_raw = rest.strip_prefix(',').unwrap_or(rest).trim();

            if let Some(canonical) = self
                .bibliography
                .and_then(|b| b.resolve_key(ident))
                .map(ToOwned::to_owned)
            {
                any_recognized = true;
                keys.push(canonical);
            } else if looks_like_academic_citekey(ident) {
                any_recognized = true;
                keys.push(ident.to_string());
            } else {
                return None;
            }

            if parts.len() == 1 && !loc_raw.is_empty() {
                let loc = format_latex_locator(loc_raw);
                if !loc.is_empty() {
                    single_locator = Some(loc);
                }
            }
        }

        if !any_recognized || keys.is_empty() {
            return None;
        }
        for k in &keys {
            self.record_bib_key(k);
        }
        let rendered = self.format_parenthetical_cite(&keys, single_locator.as_deref());
        Some((rendered, 1 + close + 1))
    }

    fn handle_html_img(
        &mut self,
        parsed: &super::preprocess::ParsedHtmlImg,
        as_figure_block: bool,
    ) -> String {
        let clean_alt: String = parsed
            .alt
            .chars()
            .filter(|&c| c != '\r' && c != '\n')
            .collect();
        let Some(raw_src) = parsed.src.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
            self.add_warning("asset_skipped");
            return fallback_image_latex(&clean_alt);
        };
        let lower = raw_src.to_ascii_lowercase();
        if lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("//")
            || lower.starts_with("ftp://")
            || lower.starts_with("javascript:")
            || lower.starts_with("vbscript:")
            || raw_src.starts_with('#')
        {
            self.add_warning("asset_skipped");
            return fallback_image_latex(&clean_alt);
        }
        self.handle_image(&clean_alt, raw_src, as_figure_block)
    }

    fn handle_image(&mut self, alt: &str, raw_dest: &str, as_figure_block: bool) -> String {
        let dest_trimmed = raw_dest.trim();
        let (path_token, _) = split_image_dest_and_title(dest_trimmed);
        let lower = path_token.to_ascii_lowercase();

        if path_token.is_empty()
            || lower.starts_with("http://")
            || lower.starts_with("https://")
            || path_token.starts_with('#')
        {
            self.add_warning("asset_skipped");
            return fallback_image_latex(alt);
        }

        if lower.starts_with("data:") {
            let Ok(normalized_uri) = super::image_util::process_typst_data_uri(path_token) else {
                self.add_warning("asset_skipped");
                return fallback_image_latex(alt);
            };
            let Some((mime, b64_payload)) = normalized_uri
                .strip_prefix("data:")
                .and_then(|s| s.split_once(";base64,"))
            else {
                self.add_warning("asset_skipped");
                return fallback_image_latex(alt);
            };
            let ext = match mime {
                "image/png" => "png",
                "image/jpeg" | "image/jpg" => "jpg",
                _ => {
                    self.add_warning("asset_skipped");
                    return fallback_image_latex(alt);
                }
            };
            let Ok(bytes) = STANDARD.decode(b64_payload) else {
                self.add_warning("asset_skipped");
                return fallback_image_latex(alt);
            };
            let next_idx = self.figures.len() + 1;
            let rel = format!("figures/{next_idx}_inline.{ext}");
            self.figures.push(BundledFigure {
                archive_rel_path: rel.clone(),
                bytes,
            });
            return render_latex_image(&rel, alt, as_figure_block);
        }

        let Some(src_path) = super::preprocess::resolve_local_image_candidate(
            path_token,
            self.has_asset_root,
            self.allowed_asset_root.as_deref(),
        ) else {
            self.add_warning("asset_skipped");
            return fallback_image_latex(alt);
        };
        let Ok(canonical_src) = std::fs::canonicalize(&src_path) else {
            self.add_warning("asset_skipped");
            return fallback_image_latex(alt);
        };
        if self.has_asset_root {
            let allowed = self
                .allowed_asset_root
                .as_ref()
                .is_some_and(|root| canonical_src.starts_with(root));
            if !allowed {
                self.add_warning("asset_skipped");
                return fallback_image_latex(alt);
            }
        }
        if !canonical_src.is_file() {
            self.add_warning("asset_skipped");
            return fallback_image_latex(alt);
        }

        let ext_hint = canonical_src
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase());
        if !matches!(
            ext_hint.as_deref(),
            Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "svg")
        ) {
            self.add_warning("asset_skipped");
            return fallback_image_latex(alt);
        }

        let rel_path = if let Some(existing) = self.figures_by_canonical.get(&canonical_src) {
            existing.clone()
        } else {
            let Ok(raw_bytes) = super::image_util::read_bounded_local_image(&canonical_src) else {
                self.add_warning("asset_skipped");
                return fallback_image_latex(alt);
            };
            let Ok(prepared) =
                super::image_util::prepare_typst_local_image(&raw_bytes, ext_hint.as_deref())
            else {
                self.add_warning("asset_skipped");
                return fallback_image_latex(alt);
            };
            // pdflatex / xelatex only support PNG and JPEG natively (BMP/TIFF are transcoded to PNG above).
            if !matches!(prepared.ext, "png" | "jpg" | "jpeg") {
                self.add_warning("asset_skipped");
                return fallback_image_latex(alt);
            }

            let next_idx = self.figures.len() + 1;
            let base_file_name = canonical_src
                .file_name()
                .and_then(|n| n.to_str())
                .map(sanitize_figure_filename)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("figure_{next_idx}.png"));
            let adjusted_name = if ext_hint.as_deref() == Some(prepared.ext) {
                base_file_name
            } else {
                Path::new(&base_file_name)
                    .with_extension(prepared.ext)
                    .to_string_lossy()
                    .into_owned()
            };
            let rel = format!("figures/{next_idx}_{adjusted_name}");
            let bytes = prepared.transcoded_png.unwrap_or(raw_bytes);
            self.figures_by_canonical
                .insert(canonical_src, rel.clone());
            self.figures.push(BundledFigure {
                archive_rel_path: rel.clone(),
                bytes,
            });
            rel
        };

        render_latex_image(&rel_path, alt, as_figure_block)
    }
}

fn render_latex_image(rel_path: &str, alt: &str, as_figure_block: bool) -> String {
    let clean_alt = alt.trim();
    if as_figure_block {
        let mut block = String::from("\\begin{figure}[htbp]\n  \\centering\n");
        block.push_str(&format!(
            "  \\includegraphics[width=0.85\\linewidth]{{{rel_path}}}\n"
        ));
        if !clean_alt.is_empty() {
            block.push_str(&format!(
                "  \\caption{{{}}}\n",
                escape_latex_prose(clean_alt)
            ));
        }
        block.push_str("\\end{figure}");
        block
    } else {
        format!("\\includegraphics[width=0.8\\linewidth]{{{rel_path}}}")
    }
}

fn fallback_image_latex(alt: &str) -> String {
    let trimmed = alt.trim();
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("[{}]", escape_latex_prose(trimmed))
    }
}

fn build_readme(venue: AcademicVenue, has_cjk: bool, has_bib: bool) -> String {
    let compiler = if has_cjk { "xelatex" } else { "pdflatex" };
    let bib_step = if has_bib {
        format!(
            "  {compiler} main.tex\n  bibtex main\n  {compiler} main.tex\n  {compiler} main.tex\n"
        )
    } else {
        format!("  {compiler} main.tex\n  {compiler} main.tex\n")
    };
    let latexmk_flag = if has_cjk { "-xelatex" } else { "-pdf" };
    let cjk_note = if has_cjk {
        "\nCJK Note:\n  Chinese/CJK characters were detected. Compile with XeLaTeX (recommended)\n  so xeCJK renders CJK fonts cleanly.\n"
    } else {
        ""
    };
    format!(
        "KnowStar Academic LaTeX Bundle\n\
         ==============================\n\
         Venue Template : {}\n\
         Bibliography   : {} (references.bib)\n\
         \n\
         Files Included:\n\
         - main.tex         : Standalone LaTeX manuscript\n\
         - references.bib   : Deduplicated BibTeX references\n\
         - figures/         : Local figure assets (if any)\n\
         - README_BUILD.txt : Compilation instructions\n\
         \n\
         Quick Build (TeX Live / MiKTeX):\n\
         {}\n\
         Or using latexmk:\n\
           latexmk {latexmk_flag} main.tex\n\
         {}\n\
         Overleaf:\n\
           Upload this entire .zip archive directly to Overleaf (New Project -> Upload Project)\n\
           and set Main document to main.tex{}.\n",
        venue.display_name(),
        venue.bib_style(),
        bib_step,
        cjk_note,
        if has_cjk {
            " with Compiler = XeLaTeX"
        } else {
            ""
        }
    )
}

fn render_template_single_pass(template: &str, replacements: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len() + 512);
    let mut rest = template;
    while let Some(open) = rest.find("{{") {
        out.push_str(&rest[..open]);
        let after_open = &rest[open..];
        if let Some((token, value)) = replacements
            .iter()
            .find(|(tok, _)| after_open.starts_with(*tok))
        {
            out.push_str(value);
            rest = &after_open[token.len()..];
        } else {
            out.push('{');
            rest = &after_open[1..];
        }
    }
    out.push_str(rest);
    out
}

#[allow(clippy::too_many_arguments)]
pub fn convert_markdown_to_latex(
    doc_title: &str,
    content_md: &str,
    citations: &HashMap<String, ResolvedChunk>,
    bibliography: Option<&AcademicBibliography>,
    include_citations: bool,
    venue: AcademicVenue,
    out_lang: &str,
    allowed_asset_root: Option<&Path>,
) -> ConvertedLatex {
    let mut converter = LatexConverter::new(
        citations,
        bibliography,
        include_citations,
        venue,
        out_lang,
        allowed_asset_root,
    );
    let (extracted_abstract, body_tex) = converter.convert_markdown(content_md);

    let has_cjk = contains_cjk(doc_title) || contains_cjk(content_md);
    let encoding_preamble = if has_cjk {
        "% CJK content detected: compile with XeLaTeX for best results.\n\
         \\usepackage{iftex}\n\
         \\ifXeTeX\n\
           \\usepackage{xeCJK}\n\
         \\else\n\
           \\usepackage[utf8]{inputenc}\n\
           \\usepackage[T1]{fontenc}\n\
           \\usepackage{CJKutf8}\n\
         \\fi"
    } else {
        "\\usepackage[utf8]{inputenc}\n\\usepackage[T1]{fontenc}"
    };

    let bib_content = if include_citations {
        if let Some(bib) = bibliography.filter(|b| !b.is_empty()) {
            bib.bibtex_content.clone()
        } else {
            "% No linked bibliography entries for this export.\n".to_string()
        }
    } else {
        "% Citations disabled for this export.\n".to_string()
    };

    let has_active_bib = include_citations
        && (!converter.used_bib_order.is_empty()
            || bibliography.is_some_and(|b| !b.is_empty()));

    let bibliography_block = if include_citations && !converter.used_bib_order.is_empty() {
        format!(
            "\\bibliographystyle{{{}}}\n\\bibliography{{references}}",
            venue.bib_style()
        )
    } else if include_citations && bibliography.is_some_and(|b| !b.is_empty()) {
        format!(
            "% Add \\cite{{...}} / \\citep{{...}} in the text to populate references.\n\\nocite{{*}}\n\\bibliographystyle{{{}}}\n\\bibliography{{references}}",
            venue.bib_style()
        )
    } else {
        "% No BibTeX bibliography entries cited.".to_string()
    };

    let escaped_title = escape_latex_prose(doc_title);
    let abstract_tex = extracted_abstract.unwrap_or_else(|| {
        if converter.is_zh {
            format!("本文档由 KnowStar 学术工作区导出：{}。", escaped_title)
        } else {
            format!("Draft manuscript exported from KnowStar: {}.", escaped_title)
        }
    });

    let author_str = "Anonymous Authors";
    let date_str = "\\today";
    let keywords_str = "Machine Learning, Research Synthesis, KnowStar";

    let main_tex = render_template_single_pass(
        venue.template_str(),
        &[
            ("{{ENCODING_PREAMBLE}}", encoding_preamble),
            ("{{TITLE}}", &escaped_title),
            ("{{AUTHOR}}", author_str),
            ("{{DATE}}", date_str),
            ("{{ABSTRACT}}", &abstract_tex),
            ("{{KEYWORDS}}", keywords_str),
            ("{{BODY}}", &body_tex),
            ("{{BIBLIOGRAPHY_BLOCK}}", &bibliography_block),
        ],
    );

    let readme_txt = build_readme(venue, has_cjk, has_active_bib);

    ConvertedLatex {
        main_tex,
        references_bib: bib_content,
        readme_txt,
        figures: converter.figures,
        used_citekeys: converter.used_bib_order,
        missing_citations: converter.missing_citations,
        warnings: converter.warnings.into_iter().collect(),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn export_latex_zip(
    doc_title: &str,
    content_md: &str,
    citations: &HashMap<String, ResolvedChunk>,
    bibliography: Option<&AcademicBibliography>,
    include_citations: bool,
    venue: AcademicVenue,
    out_lang: &str,
    output_path: &Path,
    artifact_count: usize,
    allowed_asset_root: Option<&Path>,
) -> AppResult<ExportResult> {
    let converted = convert_markdown_to_latex(
        doc_title,
        content_md,
        citations,
        bibliography,
        include_citations,
        venue,
        out_lang,
        allowed_asset_root,
    );

    let bytes_written = super::atomic_write_file(output_path, |file| {
        let mut zip = ZipWriter::new(&mut *file);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        zip.start_file("main.tex", options)
            .map_err(|e| AppError::export_failed(format!("ZIP start_file main.tex failed: {e}")))?;
        zip.write_all(converted.main_tex.as_bytes())
            .map_err(|e| AppError::export_failed(format!("ZIP write main.tex failed: {e}")))?;

        zip.start_file("references.bib", options).map_err(|e| {
            AppError::export_failed(format!("ZIP start_file references.bib failed: {e}"))
        })?;
        zip.write_all(converted.references_bib.as_bytes())
            .map_err(|e| {
                AppError::export_failed(format!("ZIP write references.bib failed: {e}"))
            })?;

        zip.start_file("README_BUILD.txt", options).map_err(|e| {
            AppError::export_failed(format!("ZIP start_file README_BUILD.txt failed: {e}"))
        })?;
        zip.write_all(converted.readme_txt.as_bytes())
            .map_err(|e| {
                AppError::export_failed(format!("ZIP write README_BUILD.txt failed: {e}"))
            })?;

        for fig in &converted.figures {
            zip.start_file(&fig.archive_rel_path, options)
                .map_err(|e| {
                    AppError::export_failed(format!(
                        "ZIP start_file {} failed: {e}",
                        fig.archive_rel_path
                    ))
                })?;
            zip.write_all(&fig.bytes).map_err(|e| {
                AppError::export_failed(format!(
                    "ZIP write {} failed: {e}",
                    fig.archive_rel_path
                ))
            })?;
        }

        zip.finish()
            .map_err(|e| AppError::export_failed(format!("Failed to finalize LaTeX ZIP: {e}")))?;
        Ok(())
    })?;

    Ok(ExportResult {
        output_path: output_path.to_string_lossy().into_owned(),
        format: ExportFormat::LatexZip,
        bytes_written,
        artifact_count,
        missing_citations: converted.missing_citations,
        warnings: converted.warnings,
    })
}

// --- Parsing helpers ---

fn count_repeating(bytes: &[u8], start: usize, target: u8) -> usize {
    let mut n = 0;
    while start + n < bytes.len() && bytes[start + n] == target {
        n += 1;
    }
    n
}

fn find_closing_ticks(bytes: &[u8], mut pos: usize, tick_len: usize) -> Option<usize> {
    while pos < bytes.len() {
        if bytes[pos] == b'`' {
            let run = count_repeating(bytes, pos, b'`');
            if run == tick_len {
                return Some(pos);
            }
            pos += run;
        } else {
            pos += 1;
        }
    }
    None
}

fn next_escaped_advance(s: &str, backslash_pos: usize) -> usize {
    1 + s[backslash_pos + 1..]
        .chars()
        .next()
        .map(char::len_utf8)
        .unwrap_or(0)
}

fn find_closing_dollars(s: &str, dollar_len: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        if bytes[pos] == b'\\' {
            pos += next_escaped_advance(s, pos);
            continue;
        }
        if bytes[pos] == b'$' {
            let run = count_repeating(bytes, pos, b'$');
            if run == dollar_len {
                return Some(pos);
            }
            pos += run;
        } else {
            pos += s[pos..].chars().next().map(char::len_utf8).unwrap_or(1);
        }
    }
    None
}

fn find_closing_delim(s: &str, delim: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        if bytes[pos] == b'\\' {
            pos += next_escaped_advance(s, pos);
            continue;
        }
        if bytes[pos] == b'`' {
            let ticks = count_repeating(bytes, pos, b'`');
            if let Some(close) = find_closing_ticks(bytes, pos + ticks, ticks) {
                pos = close + ticks;
                continue;
            }
        }
        if bytes[pos] == b'$' {
            let dlen = count_repeating(bytes, pos, b'$');
            if dlen <= 2
                && let Some(close_rel) = find_closing_dollars(&s[pos + dlen..], dlen)
            {
                pos = pos + dlen + close_rel + dlen;
                continue;
            }
        }
        if s[pos..].starts_with(delim) {
            return Some(pos);
        }
        pos += s[pos..].chars().next().map(char::len_utf8).unwrap_or(1);
    }
    None
}

fn find_closing_single_star(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        if bytes[pos] == b'\\' {
            pos += next_escaped_advance(s, pos);
            continue;
        }
        if bytes[pos] == b'`' {
            let ticks = count_repeating(bytes, pos, b'`');
            if let Some(close) = find_closing_ticks(bytes, pos + ticks, ticks) {
                pos = close + ticks;
                continue;
            }
        }
        if bytes[pos] == b'$' {
            let dlen = count_repeating(bytes, pos, b'$');
            if dlen <= 2
                && let Some(close_rel) = find_closing_dollars(&s[pos + dlen..], dlen)
            {
                pos = pos + dlen + close_rel + dlen;
                continue;
            }
        }
        if bytes[pos] == b'*' {
            let run = count_repeating(bytes, pos, b'*');
            if run == 1 && pos > 0 && !bytes[pos - 1].is_ascii_whitespace() {
                return Some(pos);
            }
            pos += run;
            continue;
        }
        pos += s[pos..].chars().next().map(char::len_utf8).unwrap_or(1);
    }
    None
}

fn find_closing_word_underscore(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        if bytes[pos] == b'\\' {
            pos += next_escaped_advance(s, pos);
            continue;
        }
        if bytes[pos] == b'`' {
            let ticks = count_repeating(bytes, pos, b'`');
            if let Some(close) = find_closing_ticks(bytes, pos + ticks, ticks) {
                pos = close + ticks;
                continue;
            }
        }
        if bytes[pos] == b'$' {
            let dlen = count_repeating(bytes, pos, b'$');
            if dlen <= 2
                && let Some(close_rel) = find_closing_dollars(&s[pos + dlen..], dlen)
            {
                pos = pos + dlen + close_rel + dlen;
                continue;
            }
        }
        if bytes[pos] == b'_' {
            let run = count_repeating(bytes, pos, b'_');
            let next_is_word = pos + run < bytes.len()
                && s[pos + run..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_alphanumeric());
            if run == 1 && pos > 0 && !bytes[pos - 1].is_ascii_whitespace() && !next_is_word {
                return Some(pos);
            }
            pos += run;
            continue;
        }
        pos += s[pos..].chars().next().map(char::len_utf8).unwrap_or(1);
    }
    None
}

fn scan_citekey_ident(rest: &str) -> Option<usize> {
    let mut chars = rest.char_indices();
    let (_, first) = chars.next()?;
    if !first.is_ascii_alphanumeric() && first != '_' {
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
    let mut trimmed = &rest[..end];
    while let Some(last) = trimmed.chars().last() {
        if matches!(last, '.' | ':' | '-') {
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

fn is_closing_punct(c: char) -> bool {
    matches!(
        c,
        '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '。' | '，' | '；' | '：' | '！' | '？' | '）' | '、'
    )
}

fn parse_fence_open(trimmed_start: &str) -> Option<(char, usize, &str)> {
    let first = trimmed_start.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let len = trimmed_start.bytes().take_while(|&b| b == first as u8).count();
    if len < 3 {
        return None;
    }
    let info = trimmed_start[len..].trim();
    if first == '`' && info.contains('`') {
        return None;
    }
    Some((first, len, info))
}

fn is_fence_close(trimmed_start: &str, fence_ch: char, open_len: usize) -> bool {
    let len = trimmed_start
        .bytes()
        .take_while(|&b| b == fence_ch as u8)
        .count();
    len >= open_len && trimmed_start[len..].trim().is_empty()
}

fn parse_atx_heading(trimmed: &str) -> Option<(usize, &str)> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &trimmed[hashes..];
    if !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    let trimmed_rest = rest.trim();
    let without_trailing = trimmed_rest.trim_end_matches('#');
    let text = if without_trailing.len() < trimmed_rest.len() {
        if without_trailing.is_empty() {
            ""
        } else if without_trailing.ends_with([' ', '\t']) {
            without_trailing.trim_end()
        } else {
            trimmed_rest
        }
    } else {
        trimmed_rest
    };
    if text.is_empty() {
        None
    } else {
        Some((hashes, text))
    }
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.len() < 3 {
        return false;
    }
    let first = compact.chars().next().unwrap();
    matches!(first, '-' | '*' | '_') && compact.chars().all(|c| c == first)
}

fn split_pipe_table_row(line: &str) -> Vec<String> {
    let mut s = line.trim();
    if let Some(stripped) = s.strip_prefix('|') {
        s = stripped;
    }
    if let Some(stripped) = s.strip_suffix('|') {
        let trailing_slashes = stripped.bytes().rev().take_while(|&b| b == b'\\').count();
        if trailing_slashes % 2 == 0 {
            s = stripped;
        }
    }

    let mut cells = Vec::new();
    let mut current = String::new();
    let bytes = s.as_bytes();
    let mut i = 0usize;
    let mut cite_depth = 0usize;
    let mut in_code = false;
    let mut in_math = false;

    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'|' {
                current.push('|');
                i += 2;
                continue;
            }
            current.push('\\');
            let ch = s[i + 1..].chars().next().unwrap();
            current.push(ch);
            i += 1 + ch.len_utf8();
            continue;
        }
        if bytes[i] == b'`' {
            in_code = !in_code;
            current.push('`');
            i += 1;
            continue;
        }
        if !in_code && bytes[i] == b'$' {
            in_math = !in_math;
            current.push('$');
            i += 1;
            continue;
        }
        if !in_code && !in_math && s[i..].starts_with("[[") {
            cite_depth += 1;
            current.push_str("[[");
            i += 2;
            continue;
        }
        if !in_code && !in_math && s[i..].starts_with("]]") && cite_depth > 0 {
            cite_depth -= 1;
            current.push_str("]]");
            i += 2;
            continue;
        }
        if bytes[i] == b'|' && !in_code && !in_math && cite_depth == 0 {
            cells.push(current.trim().to_string());
            current.clear();
            i += 1;
            continue;
        }
        let ch = s[i..].chars().next().unwrap();
        current.push(ch);
        i += ch.len_utf8();
    }
    cells.push(current.trim().to_string());
    cells
}

fn parse_table_separator(line: &str) -> Option<Vec<char>> {
    let trimmed = line.trim();
    if !trimmed.contains('|') || !trimmed.contains('-') {
        return None;
    }
    let cells = split_pipe_table_row(trimmed);
    if cells.len() < 2 {
        return None;
    }
    let mut aligns = Vec::with_capacity(cells.len());
    for cell in cells {
        let c = cell.trim();
        if c.is_empty() {
            return None;
        }
        let left_colon = c.starts_with(':');
        let right_colon = c.ends_with(':');
        let inner = c.trim_start_matches(':').trim_end_matches(':');
        if inner.is_empty() || !inner.chars().all(|ch| ch == '-') {
            return None;
        }
        aligns.push(match (left_colon, right_colon) {
            (true, true) => 'c',
            (false, true) => 'r',
            _ => 'l',
        });
    }
    Some(aligns)
}

fn parse_list_item(line: &str) -> Option<(usize, bool, &str)> {
    let indent = line
        .bytes()
        .take_while(|&b| b == b' ' || b == b'\t')
        .map(|b| if b == b'\t' { 4 } else { 1 })
        .sum();
    let trimmed = line.trim_start();
    if let Some(rest) = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("+ "))
    {
        return Some((indent, false, rest.trim()));
    }
    let digit_end = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digit_end > 0
        && digit_end <= 9
        && let Some(after_digits) = trimmed.get(digit_end..)
        && let Some(rest) = after_digits
            .strip_prefix(". ")
            .or_else(|| after_digits.strip_prefix(") "))
    {
        return Some((indent, true, rest.trim()));
    }
    None
}

fn parse_callout_first_line(quote_lines: &[&str], is_zh: bool) -> Option<(String, usize)> {
    let first = quote_lines.first()?.trim();
    if !first.starts_with("[!") {
        return None;
    }
    let close = first.find(']')?;
    let marker = &first[2..close];
    let label = match (marker.to_ascii_uppercase().as_str(), is_zh) {
        ("NOTE", true) => "注记",
        ("TIP", true) => "提示",
        ("IMPORTANT", true) => "重要",
        ("WARNING", true) => "警告",
        ("CAUTION", true) => "注意",
        ("NOTE", false) => "Note",
        ("TIP", false) => "Tip",
        ("IMPORTANT", false) => "Important",
        ("WARNING", false) => "Warning",
        ("CAUTION", false) => "Caution",
        _ => return None,
    };
    let custom = first[close + 1..].trim();
    let title = if custom.is_empty() {
        label.to_string()
    } else {
        format!("{label} — {custom}")
    };
    Some((title, 1))
}

fn parse_ref_def_line(trimmed_start: &str) -> Option<(String, String)> {
    if !trimmed_start.starts_with('[') {
        return None;
    }
    let close = trimmed_start[1..].find("]:")?;
    let label = trimmed_start[1..1 + close].trim().to_ascii_lowercase();
    if label.is_empty() {
        return None;
    }
    let dest = trimmed_start[1 + close + 2..].trim();
    if dest.is_empty() {
        return None;
    }
    Some((label, dest.to_string()))
}

fn collect_ref_defs(lines: &[&str]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut in_fence: Option<(char, usize)> = None;
    for &line in lines {
        let trimmed = line.trim_start();
        if let Some((fch, flen)) = in_fence {
            if is_fence_close(trimmed, fch, flen) {
                in_fence = None;
            }
            continue;
        }
        if let Some((fch, flen, _)) = parse_fence_open(trimmed) {
            in_fence = Some((fch, flen));
            continue;
        }
        if let Some((k, v)) = parse_ref_def_line(trimmed) {
            map.entry(k).or_insert(v);
        }
    }
    map
}

fn parse_md_image(s: &str) -> Option<(String, String, usize)> {
    if !s.starts_with("![") {
        return None;
    }
    let close_bracket = s[2..].find(']')?;
    let alt_end = 2 + close_bracket;
    let after_bracket = &s[alt_end + 1..];
    if !after_bracket.starts_with('(') {
        return None;
    }
    let mut depth = 0usize;
    let mut end_paren = None;
    for (rel, ch) in after_bracket[1..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                if depth == 0 {
                    end_paren = Some(rel);
                    break;
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    let close_paren = end_paren?;
    let alt = s[2..alt_end].to_string();
    let dest = after_bracket[1..1 + close_paren].to_string();
    let consumed = alt_end + 1 + 1 + close_paren + 1;
    Some((alt, dest, consumed))
}

fn parse_md_ref_image(s: &str, ref_defs: &HashMap<String, String>) -> Option<(String, String, usize)> {
    if !s.starts_with("![") {
        return None;
    }
    let close_bracket = s[2..].find(']')?;
    let alt_end = 2 + close_bracket;
    let alt = &s[2..alt_end];
    let after = &s[alt_end + 1..];
    if let Some(rest) = after.strip_prefix('[')
        && let Some(ref_close) = rest.find(']')
    {
        let ref_label = rest[..ref_close].trim();
        let lookup = if ref_label.is_empty() { alt.trim() } else { ref_label }.to_ascii_lowercase();
        let dest = ref_defs.get(&lookup)?.clone();
        let consumed = alt_end + 1 + 1 + ref_close + 1;
        return Some((alt.to_string(), dest, consumed));
    }
    None
}

fn parse_standalone_image(trimmed: &str, ref_defs: &HashMap<String, String>) -> Option<(String, String)> {
    if let Some((alt, dest, consumed)) = parse_md_image(trimmed)
        && consumed == trimmed.len()
    {
        return Some((alt, dest));
    }
    if let Some((alt, dest, consumed)) = parse_md_ref_image(trimmed, ref_defs)
        && consumed == trimmed.len()
    {
        return Some((alt, dest));
    }
    None
}

fn parse_md_link(s: &str) -> Option<(String, String, usize)> {
    if !s.starts_with('[') {
        return None;
    }
    let close_bracket = s[1..].find(']')?;
    let text_end = 1 + close_bracket;
    let after = &s[text_end + 1..];
    if !after.starts_with('(') {
        return None;
    }
    let close_paren = after[1..].find(')')?;
    let text = s[1..text_end].to_string();
    let url = after[1..1 + close_paren].to_string();
    let consumed = text_end + 1 + 1 + close_paren + 1;
    Some((text, url, consumed))
}

fn split_image_dest_and_title(raw: &str) -> (&str, Option<&str>) {
    let trimmed = raw.trim();
    if let Some(after_lt) = trimmed.strip_prefix('<')
        && let Some(close_gt) = after_lt.find('>')
    {
        let dest = &after_lt[..close_gt];
        let rest = after_lt[close_gt + 1..].trim();
        return (dest, if rest.is_empty() { None } else { Some(rest) });
    }
    if let Some(ws) = trimmed.find(|c: char| c.is_whitespace()) {
        let rest = trimmed[ws..].trim();
        if rest.starts_with('"') || rest.starts_with('\'') || rest.starts_with('(') {
            return (&trimmed[..ws], Some(rest));
        }
    }
    (trimmed, None)
}

fn sanitize_figure_filename(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use tempfile::tempdir;
    use zip::ZipArchive;

    use crate::research::bibtex::build_academic_bibliography;
    use crate::research::types::{PaperCreateInput, PaperView};

    use super::*;

    const VALID_1X1_PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8,
        0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92, 0xef, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    fn make_sample_paper(material_id: Option<&str>) -> PaperView {
        let conn = crate::db::open_memory().unwrap();
        let mut p = crate::research::research_paper_create(
            &conn,
            PaperCreateInput {
                title: "Attention Is All You Need".to_string(),
                authors: Some(vec![
                    "Ashish Vaswani".to_string(),
                    "Noam Shazeer".to_string(),
                ]),
                year: Some(2017),
                venue: Some("NeurIPS".to_string()),
                doi: Some("10.5555/3295222.3295349".to_string()),
                arxiv_id: Some("1706.03762".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        p.material_id = material_id.map(ToOwned::to_owned);
        p
    }

    #[test]
    fn converts_headings_math_tables_lists_code_and_escapes_prose_only() {
        let paper = make_sample_paper(Some("mat_tr"));
        let bib = build_academic_bibliography(&[paper]);
        let mut citations = HashMap::new();
        citations.insert(
            "ck_1".to_string(),
            ResolvedChunk {
                chunk_id: "ck_1".to_string(),
                material_id: "mat_tr".to_string(),
                material_title: "Attention Is All You Need".to_string(),
                section_id: "sec_1".to_string(),
                section_title: "Architecture".to_string(),
                page_start: 3,
                page_end: 3,
                bbox_json: None,
                snippet: "Scaled dot-product attention.".to_string(),
            },
        );

        let md = concat!(
            "# Introduction\n\n",
            "We achieve 95% accuracy & 2x speedup on #1 benchmark_v2 (~10^3 params) [[cite:ck_1|p.3]].\n\n",
            "Inline math stays verbatim: $\\alpha_i + \\beta^2 = 100\\%$ and `raw_code_%&#`.\n\n",
            "$$\n",
            "\\mathcal{L}(\\theta) = \\sum_{i=1}^N \\| y_i - f_\\theta(x_i) \\|_2^2\n",
            "$$\n\n",
            "## Methodology\n\n",
            "### Attention Block\n\n",
            "#### Implementation Details\n\n",
            "- **Bold item** and *italic item*\n",
            "- Narrative cite: @vaswani2017attention and bracket [@vaswani2017attention, p. 5]\n\n",
            "| Model | Score | Source |\n",
            "| :--- | :---: | ---: |\n",
            "| Transformer | 28.4% | [[cite:ck_1|p.3]] |\n\n",
            "```python\n",
            "def f(x_1): return x_1 % 2 # keep_verbatim\n",
            "```\n",
        );

        let neurips = convert_markdown_to_latex(
            "Transformer Study 100% & Analysis",
            md,
            &citations,
            Some(&bib),
            true,
            AcademicVenue::Neurips,
            "en-US",
            None,
        );

        assert!(neurips.main_tex.contains("\\section{Introduction}"));
        assert!(neurips.main_tex.contains("\\subsection{Methodology}"));
        assert!(neurips.main_tex.contains("\\subsubsection{Attention Block}"));
        assert!(neurips.main_tex.contains("\\paragraph{Implementation Details}"));

        // Prose escaping verified
        assert!(
            neurips
                .main_tex
                .contains(r"95\% accuracy \& 2x speedup on \#1 benchmark\_v2 (\textasciitilde{}10\textasciicircum{}3 params)")
        );
        // Math preserved verbatim (NOT escaped!)
        assert!(
            neurips
                .main_tex
                .contains(r"$\alpha_i + \beta^2 = 100\%$")
        );
        assert!(
            neurips
                .main_tex
                .contains(r"\mathcal{L}(\theta) = \sum_{i=1}^N \| y_i - f_\theta(x_i) \|_2^2")
        );
        // Code block preserved verbatim
        assert!(
            neurips
                .main_tex
                .contains("def f(x_1): return x_1 % 2 # keep_verbatim")
        );
        // Inline code escaped safely inside \texttt
        assert!(neurips.main_tex.contains(r"\texttt{raw\_code\_\%\&\#}"));
        // Booktabs table & pipe inside [[cite:ck_1|p.3]] preserved
        assert!(neurips.main_tex.contains("\\toprule"));
        assert!(neurips.main_tex.contains("\\midrule"));
        assert!(neurips.main_tex.contains("\\bottomrule"));
        assert!(neurips.main_tex.contains(r"28.4\% & \citep[p.~3]{vaswani2017attention}"));
        // NeurIPS uses natbib \citep / \citet + NeurIPS checklist
        assert!(neurips.main_tex.contains(r"\citet{vaswani2017attention}"));
        assert!(neurips.main_tex.contains(r"\citep[p.~5]{vaswani2017attention}"));
        assert!(neurips.main_tex.contains("NeurIPS Paper Checklist"));
        assert!(neurips.main_tex.contains(r"\bibliography{references}"));
        assert!(!neurips.main_tex.contains("{{"));

        // IEEE uses numeric \cite{} and IEEEtran style + IEEEkeywords
        let ieee = convert_markdown_to_latex(
            "IEEE Study",
            md,
            &citations,
            Some(&bib),
            true,
            AcademicVenue::Ieee,
            "en-US",
            None,
        );
        assert!(ieee.main_tex.contains(r"\documentclass[conference]{IEEEtran}"));
        assert!(ieee.main_tex.contains(r"\begin{IEEEkeywords}"));
        assert!(ieee.main_tex.contains(r"\bibliographystyle{IEEEtran}"));
        assert!(ieee.main_tex.contains(r"\cite[p.~3]{vaswani2017attention}"));
        assert!(!ieee.main_tex.contains(r"\citep{"));
        assert!(!ieee.main_tex.contains("{{"));
    }

    #[test]
    fn all_five_venue_templates_render_cleanly_without_unreplaced_placeholders() {
        let paper = make_sample_paper(Some("mat_1"));
        let bib = build_academic_bibliography(&[paper]);
        let md = "# Abstract\n\nConcise summary.\n\n# Method\n\nSee [@vaswani2017attention].\n";

        for (venue, expected_marker) in [
            (AcademicVenue::Neurips, "NeurIPS Paper Checklist"),
            (AcademicVenue::Iclr, "Reproducibility Statement"),
            (AcademicVenue::Acl, "\\section*{Limitations}"),
            (AcademicVenue::Ieee, "\\begin{IEEEkeywords}"),
            (AcademicVenue::Generic, "\\documentclass[11pt]{article}"),
        ] {
            let res = convert_markdown_to_latex(
                "Paper Title",
                md,
                &HashMap::new(),
                Some(&bib),
                true,
                venue,
                "en-US",
                None,
            );
            assert!(
                res.main_tex.contains(expected_marker),
                "venue {venue:?} missing expected marker {expected_marker}"
            );
            assert!(
                res.main_tex.contains("Concise summary."),
                "venue {venue:?} should extract Abstract block"
            );
            assert!(
                !res.main_tex.contains("{{"),
                "venue {venue:?} left unreplaced template placeholder"
            );
            assert!(
                res.references_bib.contains("@inproceedings{vaswani2017attention,"),
                "venue {venue:?} missing bib entry"
            );
        }
    }

    #[test]
    fn export_latex_zip_bundles_figures_bib_readme_and_blocks_ssrf_and_traversal() {
        let data_dir = tempdir().unwrap();
        let outside_dir = tempdir().unwrap();
        let out_dir = tempdir().unwrap();

        let good_png = data_dir.path().join("arch.png");
        let db_secret = data_dir.path().join("ks.db");
        let outside_png = outside_dir.path().join("secret.png");
        std::fs::write(&good_png, VALID_1X1_PNG).unwrap();
        std::fs::write(&db_secret, b"SQLite format 3\x00SECRET_DATA").unwrap();
        std::fs::write(&outside_png, VALID_1X1_PNG).unwrap();

        let paper = make_sample_paper(Some("mat_1"));
        let bib = build_academic_bibliography(&[paper]);

        let md = format!(
            concat!(
                "# Architecture\n\n",
                "See @vaswani2017attention.\n\n",
                "![System Diagram]({})\n\n",
                "![Remote SSRF](https://127.0.0.1/ssrf.png)\n\n",
                "![Outside Traversal]({})\n\n",
                "![DB Exfil]({})\n",
            ),
            good_png.display(),
            outside_png.display(),
            db_secret.display(),
        );

        let zip_path = out_dir.path().join("submission.zip");
        let res = export_latex_zip(
            "My ACL Paper",
            &md,
            &HashMap::new(),
            Some(&bib),
            true,
            AcademicVenue::Acl,
            "en-US",
            &zip_path,
            1,
            Some(data_dir.path()),
        )
        .unwrap();

        assert_eq!(res.format, ExportFormat::LatexZip);
        assert!(res.bytes_written > 0);
        assert!(res.warnings.contains(&"asset_skipped".to_string()));

        let mut archive = ZipArchive::new(std::fs::File::open(&zip_path).unwrap()).unwrap();
        let mut names = Vec::new();
        for i in 0..archive.len() {
            let entry = archive.by_index(i).unwrap();
            names.push(entry.name().unwrap().to_string());
        }
        assert!(names.contains(&"main.tex".to_string()));
        assert!(names.contains(&"references.bib".to_string()));
        assert!(names.contains(&"README_BUILD.txt".to_string()));
        assert!(names.iter().any(|n| n.starts_with("figures/") && n.ends_with("arch.png")));
        assert!(!names.iter().any(|n| n.contains("ks.db") || n.contains("secret.png")));

        let mut main_tex = String::new();
        archive.by_name("main.tex").unwrap().read_to_string(&mut main_tex).unwrap();
        assert!(main_tex.contains(r"\includegraphics[width=0.85\linewidth]{figures/1_arch.png}"));
        assert!(main_tex.contains("[Remote SSRF]"));
        assert!(main_tex.contains("[Outside Traversal]"));
        assert!(main_tex.contains("[DB Exfil]"));
        assert!(!main_tex.contains("127.0.0.1"));
        assert!(!main_tex.contains("ks.db"));
    }

    #[test]
    fn converts_nested_lists_blockquotes_underscores_and_rescues_math_wrapped_citations() {
        let paper = make_sample_paper(Some("mat_tr"));
        let bib = build_academic_bibliography(&[paper]);
        let mut citations = HashMap::new();
        citations.insert(
            "ck_1".to_string(),
            ResolvedChunk {
                chunk_id: "ck_1".to_string(),
                material_id: "mat_tr".to_string(),
                material_title: "Attention".to_string(),
                section_id: "sec_1".to_string(),
                section_title: "Intro".to_string(),
                page_start: 2,
                page_end: 2,
                bbox_json: None,
                snippet: "Snippet.".to_string(),
            },
        );

        let md = concat!(
            "Identifier snake_case_var stays escaped while _italic_ renders as emph $[[cite:ck_1|p.2]]$.\n\n",
            "> [!TIP] Key Takeaway\n",
            "> Always report 95% confidence intervals.\n\n",
            "1. First step\n",
            "   - Nested bullet\n",
            "2. Second step\n",
        );

        let res = convert_markdown_to_latex(
            "Notes",
            md,
            &citations,
            Some(&bib),
            true,
            AcademicVenue::Iclr,
            "en-US",
            None,
        );
        assert!(res.main_tex.contains(r"snake\_case\_var"));
        assert!(res.main_tex.contains(r"\emph{italic}"));
        assert!(res.main_tex.contains(r"\citep[p.~2]{vaswani2017attention}"));
        assert!(res.main_tex.contains(r"\begin{quote}"));
        assert!(res.main_tex.contains(r"95\% confidence intervals"));
        assert!(res.main_tex.contains(r"\begin{enumerate}"));
        assert!(res.main_tex.contains(r"\begin{itemize}"));
        assert!(res.main_tex.contains(r"\end{itemize}"));
        assert!(res.main_tex.contains(r"\end{enumerate}"));

        // include_citations: false strips citations cleanly
        let no_cite = convert_markdown_to_latex(
            "Notes",
            "Claim [[cite:ck_1|p.2]].",
            &citations,
            Some(&bib),
            false,
            AcademicVenue::Generic,
            "en-US",
            None,
        );
        assert!(!no_cite.main_tex.contains("vaswani2017attention"));
        assert!(no_cite.main_tex.contains("Claim."));
    }

    #[test]
    fn skips_non_tex_local_images_transcodes_bmp_and_preserves_literal_placeholders_in_code() {
        let data_dir = tempdir().unwrap();
        let svg_path = data_dir.path().join("vector.svg");
        let bmp_path = data_dir.path().join("bitmap.bmp");
        std::fs::write(
            &svg_path,
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="red"/></svg>"#,
        )
        .unwrap();
        std::fs::write(
            &bmp_path,
            super::super::image_util::test_helpers::sample_2x2_bmp(),
        )
        .unwrap();

        let paper = make_sample_paper(Some("mat_1"));
        let bib = build_academic_bibliography(&[paper]);
        let md = format!(
            concat!(
                "# Template Safety\n\n",
                "Cite @vaswani2017attention.\n\n",
                "![SvgSkipped]({})\n\n",
                "![BmpTranscoded]({})\n\n",
                "```text\n",
                "literal {{{{BIBLIOGRAPHY_BLOCK}}}} and {{{{TITLE}}}}\n",
                "```\n",
            ),
            svg_path.display(),
            bmp_path.display(),
        );

        let res = convert_markdown_to_latex(
            "Safety Paper",
            &md,
            &HashMap::new(),
            Some(&bib),
            true,
            AcademicVenue::Neurips,
            "en-US",
            Some(data_dir.path()),
        );

        assert!(res.warnings.contains(&"asset_skipped".to_string()));
        assert!(res.main_tex.contains("[SvgSkipped]"));
        assert!(!res.main_tex.contains("vector.svg"));
        assert!(
            res.figures
                .iter()
                .any(|f| f.archive_rel_path == "figures/1_bitmap.png")
        );
        assert!(
            res.main_tex
                .contains(r"\includegraphics[width=0.85\linewidth]{figures/1_bitmap.png}")
        );
        assert!(
            res.main_tex
                .contains("literal {{BIBLIOGRAPHY_BLOCK}} and {{TITLE}}"),
            "single-pass template replacement must never corrupt literal placeholders inside body"
        );
        assert!(res.main_tex.contains(r"\bibliography{references}"));
    }

    #[test]
    fn handles_multibyte_utf8_after_backslash_atx_csharp_multipara_abstract_emails_and_html_img() {
        use base64::Engine;
        use base64::engine::general_purpose::STANDARD;

        let data_dir = tempdir().unwrap();
        let outside_dir = tempdir().unwrap();
        let valid_png = data_dir.path().join("fig.png");
        let outside_png = outside_dir.path().join("leak.png");
        std::fs::write(&valid_png, VALID_1X1_PNG).unwrap();
        std::fs::write(&outside_png, VALID_1X1_PNG).unwrap();

        let bad_svg_b64 = STANDARD.encode(br#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#);

        let paper = make_sample_paper(Some("mat_1"));
        let bib = build_academic_bibliography(&[paper]);

        let md = format!(
            concat!(
                "# Abstract\n\n",
                "First abstract paragraph.\n\n",
                "Second abstract paragraph.\n\n",
                "# C#\n\n",
                "## Closing Hashes ##\n\n",
                "Paths: **C:\\中文** and ***D:\\目录*** and *a\\中* and _a\\中_ and $x\\text{{中}}$ and trailing **end\\**\n\n",
                "Emails & handles: support@company2024.com, user-1@vaswani2017attention.org, @user2024, @Override, and known @vaswani2017attention.\n\n",
                "<img src=\"{}\" alt=\"HtmlAllowed\" />\n\n",
                "Inline bad: <img src=\"https://127.0.0.1/ssrf.png\" alt=\"HtmlRemote\"> and <img src=\"{}\" alt=\"HtmlOutside\"> and <img src=\"data:image/svg+xml;base64,{}\" alt=\"HtmlEvilSvg\">\n",
            ),
            valid_png.display(),
            outside_png.display(),
            bad_svg_b64,
        );

        let res = convert_markdown_to_latex(
            "UTF-8 & Safety Regression",
            &md,
            &HashMap::new(),
            Some(&bib),
            true,
            AcademicVenue::Neurips,
            "zh-CN",
            Some(data_dir.path()),
        );

        assert!(
            res.main_tex
                .contains("First abstract paragraph.\n\nSecond abstract paragraph."),
            "multi-paragraph abstract must preserve paragraph separation: {}",
            res.main_tex
        );
        assert!(res.main_tex.contains(r"\section{C\#}"));
        assert!(res.main_tex.contains(r"\subsection{Closing Hashes}"));
        assert!(res.main_tex.contains(r"\textbf{C:\textbackslash{}中文}"));
        assert!(res.main_tex.contains(r"\textbf{\emph{D:\textbackslash{}目录}}"));
        assert!(res.main_tex.contains(r"\emph{a\textbackslash{}中}"));
        assert!(res.main_tex.contains("support@company2024.com"));
        assert!(res.main_tex.contains("user-1@vaswani2017attention.org"));
        assert!(res.main_tex.contains("@user2024"));
        assert!(!res.main_tex.contains(r"\citet{user2024}"));
        assert!(!res.main_tex.contains(r"\citet{company2024}"));
        assert!(res.main_tex.contains(r"\citet{vaswani2017attention}"));
        assert!(res.warnings.contains(&"asset_skipped".to_string()));
        assert!(res.main_tex.contains(r"\includegraphics[width=0.85\linewidth]{figures/1_fig.png}"));
        assert!(res.main_tex.contains("[HtmlRemote]"));
        assert!(res.main_tex.contains("[HtmlOutside]"));
        assert!(res.main_tex.contains("[HtmlEvilSvg]"));
        assert!(!res.main_tex.contains("127.0.0.1"));
        assert!(!res.main_tex.contains("leak.png"));
    }

    #[test]
    fn handles_cjk_starting_paragraphs_and_zh_cn_mistake_lines_without_panicking() {
        let citations = HashMap::new();
        let mut converter = LatexConverter::new(
            &citations,
            None,
            false,
            AcademicVenue::Generic,
            "zh-CN",
            None,
        );
        let md = concat!(
            "对于任意实对称矩阵 $A$，其特征值均为实数。\n\n",
            "图表.png 说明了收敛过程。\n\n",
            "**个人笔记**: 测试内容\n\n",
            "原文依据: 引用\n\n",
            "a图表\n",
        );
        let (_abstract, body) = converter.convert_markdown(md);
        assert!(body.contains("对于任意实对称矩阵 $A$，其特征值均为实数。"));
        assert!(body.contains("图表.png 说明了收敛过程。"));
        assert!(body.contains(r"\textbf{个人笔记}: 测试内容"));
        assert!(body.contains("原文依据: 引用"));
        assert!(body.contains("a图表"));
    }

    #[test]
    fn latex_resolves_relative_images_inside_asset_root_and_neutralizes_unclosed_display_math() {
        const VALID_1X1_PNG: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92,
            0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];

        let outer = tempdir().unwrap();
        let data_dir = outer.path().join("knowstar_data");
        let mat_dir = data_dir.join("materials");
        std::fs::create_dir_all(&mat_dir).unwrap();
        std::fs::write(mat_dir.join("chart.png"), VALID_1X1_PNG).unwrap();
        std::fs::write(outer.path().join("escape.png"), VALID_1X1_PNG).unwrap();

        let md = concat!(
            "![RelChart](materials/chart.png)\n\n",
            "![Escape](../escape.png)\n\n",
            "$$ unclosed_latex\n\n",
            "Trailing line after unclosed math.\n",
        );
        let res = convert_markdown_to_latex(
            "Rel & Unclosed",
            md,
            &HashMap::new(),
            None,
            false,
            AcademicVenue::Generic,
            "en-US",
            Some(&data_dir),
        );
        assert_eq!(res.figures.len(), 1);
        assert_eq!(res.figures[0].archive_rel_path, "figures/1_chart.png");
        assert!(res.main_tex.contains(r"\includegraphics[width=0.85\linewidth]{figures/1_chart.png}"));
        assert!(res.main_tex.contains("[Escape]"));
        assert!(res.main_tex.contains(r"\$\$ unclosed\_latex"));
        assert!(res.main_tex.contains("Trailing line after unclosed math."));
        assert!(res.warnings.contains(&"asset_skipped".to_string()));
    }
}
