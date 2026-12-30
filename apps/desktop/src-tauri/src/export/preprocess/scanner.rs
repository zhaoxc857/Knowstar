use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use crate::export::bibliography::AcademicBibliography;
use crate::tasks::ResolvedChunk;

use super::citations::{format_academic_bib_markdown_item, scan_pandoc_citekey, select_academic_bib_entries};
use super::images::{
    collect_markdown_ref_defs, has_unclosed_html_img, parse_html_img_tag, parse_md_image,
    parse_md_ref_image,
};
use super::math::sanitize_latex_math_for_pandoc_typst;
use crate::export::latex::{group_math_primes, has_primed_index, primed_signal};
use super::sanitizers::{is_structural_markdown_boundary, normalize_knowstar_markdown};
use super::{CalloutKind, CollectedAsset, PreprocessTarget, UsedCitation, normalize_mermaid_source};

pub(super) struct Scanner<'a> {
    pub(super) citations: &'a HashMap<String, ResolvedChunk>,
    pub(super) academic_bib: Option<&'a AcademicBibliography>,
    pub(super) include_citations: bool,
    pub(super) is_zh: bool,
    pub(super) target: PreprocessTarget,
    pub(super) has_asset_root: bool,
    pub(super) allowed_asset_root: Option<PathBuf>,
    pub(super) mermaid_images: Option<&'a HashMap<String, String>>,
    pub(super) used_citation_map: HashMap<String, usize>,
    pub(super) used_citations: Vec<UsedCitation>,
    pub(super) used_academic_set: BTreeSet<String>,
    pub(super) used_academic_order: Vec<String>,
    pub(super) missing_citations: usize,
    pub(super) warnings: BTreeSet<String>,
    pub(super) assets_by_canonical: HashMap<PathBuf, String>,
    pub(super) assets: Vec<CollectedAsset>,
    pub(super) ref_defs: HashMap<String, String>,
    print_solutions: Vec<(Option<String>, Option<String>)>,
}

impl<'a> Scanner<'a> {
    pub(super) fn new(
        citations: &'a HashMap<String, ResolvedChunk>,
        academic_bib: Option<&'a AcademicBibliography>,
        include_citations: bool,
        out_lang: &str,
        target: PreprocessTarget,
        allowed_asset_root: Option<&Path>,
        mermaid_images: Option<&'a HashMap<String, String>>,
    ) -> Self {
        let has_asset_root = allowed_asset_root.is_some();
        let canonical_root = allowed_asset_root.and_then(|p| std::fs::canonicalize(p).ok());
        Self {
            citations,
            academic_bib: academic_bib.filter(|b| !b.is_empty()),
            include_citations,
            is_zh: out_lang.to_ascii_lowercase().starts_with("zh"),
            target,
            has_asset_root,
            allowed_asset_root: canonical_root,
            mermaid_images,
            used_citation_map: HashMap::new(),
            used_citations: Vec::new(),
            used_academic_set: BTreeSet::new(),
            used_academic_order: Vec::new(),
            missing_citations: 0,
            warnings: BTreeSet::new(),
            assets_by_canonical: HashMap::new(),
            assets: Vec::new(),
            ref_defs: HashMap::new(),
            print_solutions: Vec::new(),
        }
    }

    pub(super) fn record_academic_key(&mut self, key: &str) {
        if self.used_academic_set.insert(key.to_string()) {
            self.used_academic_order.push(key.to_string());
        }
    }

    pub(super) fn pandoc_academic_citations_active(&self) -> bool {
        matches!(
            self.target,
            PreprocessTarget::PandocTypst | PreprocessTarget::PandocDocx
        ) && self.include_citations
            && self.academic_bib.is_some()
    }

    pub(super) fn markdown_academic_citations_active(&self) -> bool {
        matches!(
            self.target,
            PreprocessTarget::Markdown
                | PreprocessTarget::MarkdownZip
                | PreprocessTarget::ObsidianMarkdown
        ) && self.include_citations
            && self.academic_bib.is_some()
    }

    pub(super) fn add_warning(&mut self, code: &str) {
        self.warnings.insert(code.to_string());
    }

    pub(super) fn process(&mut self, input: &str) -> String {
        let mut out_lines = self.process_body_lines(input);
        self.append_print_solutions(&mut out_lines);

        if self.include_citations && !self.used_citations.is_empty() {
            while out_lines.last().is_some_and(|l| l.is_empty()) {
                out_lines.pop();
            }
            out_lines.push(String::new());
            out_lines.extend(self.render_study_references_lines());
        }

        if self.markdown_academic_citations_active()
            && let Some(bib) = self.academic_bib
        {
            let selected = select_academic_bib_entries(bib, &self.used_academic_order);
            if !selected.is_empty() {
                while out_lines.last().is_some_and(|l| l.is_empty()) {
                    out_lines.pop();
                }
                out_lines.push(String::new());
                let heading = match (self.used_citations.is_empty(), self.is_zh) {
                    (true, true) => "## 参考文献",
                    (true, false) => "## References",
                    (false, true) => "## 学术参考文献",
                    (false, false) => "## Academic References",
                };
                out_lines.push(heading.to_string());
                out_lines.push(String::new());
                for entry in selected {
                    out_lines.push(format_academic_bib_markdown_item(entry));
                }
            }
        }

        let mut result = out_lines.join("\n");
        if !result.ends_with('\n') {
            result.push('\n');
        }
        if self.target == PreprocessTarget::PandocTypst {
            result = sanitize_latex_math_for_pandoc_typst(&result);
        }
        result
    }

    pub(super) fn process_body_lines(&mut self, input: &str) -> Vec<String> {
        let normalized = normalize_knowstar_markdown(input);
        let lines: Vec<&str> = normalized.split('\n').collect();
        self.ref_defs = collect_markdown_ref_defs(&lines);
        let mut out_lines: Vec<String> = Vec::with_capacity(lines.len());

        let mut i = 0;
        let mut prev_blank = true;

        while i < lines.len() {
            let line = lines[i];
            let trimmed_start = line.trim_start();
            let trimmed = line.trim();

            // 1. Fenced code blocks (``` or ~~~, length >= 3)
            if let Some((fence_ch, fence_len, info)) = parse_fence_open(trimmed_start) {
                let mut block_body = Vec::new();
                let mut j = i + 1;
                let mut closed = false;
                while j < lines.len() {
                    if is_fence_close(lines[j].trim_start(), fence_ch, fence_len) {
                        closed = true;
                        break;
                    }
                    block_body.push(lines[j]);
                    j += 1;
                }
                let next_i = if closed { j + 1 } else { lines.len() };
                let info_lang = info.split_whitespace().next().unwrap_or("").to_ascii_lowercase();

                if info_lang == "mermaid" {
                    let body_str = block_body.join("\n");
                    match self.target {
                        PreprocessTarget::Markdown
                        | PreprocessTarget::MarkdownZip
                        | PreprocessTarget::ObsidianMarkdown => {
                            out_lines.push(line.to_string());
                            for b in &block_body {
                                out_lines.push((*b).to_string());
                            }
                            if closed {
                                out_lines.push(lines[j].to_string());
                            }
                        }
                        PreprocessTarget::PandocDocx | PreprocessTarget::PandocTypst => {
                            if let Some(asset_rel) = self.try_stage_mermaid_image(&body_str) {
                                out_lines.push(format!("![]({asset_rel})"));
                            } else {
                                self.add_warning("mermaid_kept_as_source");
                                let title = if self.is_zh {
                                    "Mermaid 图表源码"
                                } else {
                                    "Mermaid Diagram (Source)"
                                };
                                out_lines.push("::: {custom-style=\"CalloutNote\"}".to_string());
                                out_lines.push(format!("**{title}**"));
                                out_lines.push(String::new());
                                out_lines.push("```text".to_string());
                                out_lines.push(body_str);
                                out_lines.push("```".to_string());
                                out_lines.push(":::".to_string());
                            }
                        }
                    }
                } else if info_lang == "ks-question" {
                    let body_str = block_body.join("\n");
                    self.emit_question_block(&body_str, &mut out_lines);
                } else {
                    // Protected code block: copy verbatim without citation/image rewrites
                    out_lines.push(line.to_string());
                    for b in &block_body {
                        out_lines.push((*b).to_string());
                    }
                    if closed {
                        out_lines.push(lines[j].to_string());
                    }
                }

                i = next_i;
                prev_blank = false;
                continue;
            }

            // 2. :::question ... ::: container
            if is_question_open(trimmed) {
                let mut block_body = Vec::new();
                let mut j = i + 1;
                let mut closed = false;
                while j < lines.len() {
                    if is_directive_close(lines[j].trim()) {
                        closed = true;
                        break;
                    }
                    block_body.push(lines[j]);
                    j += 1;
                }
                if closed {
                    let body_str = block_body.join("\n");
                    self.emit_question_block(&body_str, &mut out_lines);
                    i = j + 1;
                    prev_blank = false;
                    continue;
                }
            }

            // 3. Display math block ($$ ... $$)
            if let Some(after_open) = trimmed_start.strip_prefix("$$") {
                let open_end = line.len() - after_open.len();
                if find_closing_math(line, open_end, 2).is_some() {
                    out_lines.push(self.process_inline(line));
                    i += 1;
                    prev_blank = false;
                    continue;
                }
                let mut found_close: Option<(usize, usize)> = None;
                let mut j = i + 1;
                while j < lines.len() {
                    let cand_ts = lines[j].trim_start();
                    if parse_fence_open(cand_ts).is_some()
                        || is_structural_markdown_boundary(cand_ts)
                    {
                        break;
                    }
                    if let Some(close_pos) = find_closing_math(lines[j], 0, 2) {
                        found_close = Some((j, close_pos));
                        break;
                    }
                    j += 1;
                }
                if let Some((close_idx, close_pos)) = found_close {
                    for math in &lines[i..close_idx] {
                        out_lines.push(group_math_primes(math).into_owned());
                    }
                    let split_at = close_pos + 2;
                    let prefix = group_math_primes(&lines[close_idx][..split_at]);
                    let suffix = &lines[close_idx][split_at..];
                    if suffix.is_empty() {
                        out_lines.push(prefix.into_owned());
                    } else {
                        let processed_suffix = self.process_inline(suffix);
                        if processed_suffix.trim().is_empty() && suffix != processed_suffix {
                            out_lines.push(prefix.to_string());
                        } else {
                            out_lines.push(format!("{prefix}{processed_suffix}"));
                        }
                    }
                    i = close_idx + 1;
                    prev_blank = false;
                    continue;
                }
                // Unclosed `$$`: fall through to regular inline processing so trailing
                // citations/images remain validated and are never swallowed.
            }

            // 4. Indented code block (4 spaces or tab after blank line)
            if prev_blank && (line.starts_with("    ") || line.starts_with('\t')) {
                out_lines.push(line.to_string());
                let mut j = i + 1;
                while j < lines.len() {
                    let next = lines[j];
                    if next.trim().is_empty() || next.starts_with("    ") || next.starts_with('\t') {
                        out_lines.push(next.to_string());
                        j += 1;
                    } else {
                        break;
                    }
                }
                i = j;
                prev_blank = false;
                continue;
            }

            // 5. HTML block (comment or block tag at line start)
            if is_html_block_start(trimmed_start) {
                if trimmed_start.starts_with("<!--") {
                    out_lines.push(line.to_string());
                    if !trimmed_start.contains("-->") {
                        let mut j = i + 1;
                        while j < lines.len() {
                            out_lines.push(lines[j].to_string());
                            if lines[j].contains("-->") {
                                j += 1;
                                break;
                            }
                            j += 1;
                        }
                        i = j;
                    } else {
                        i += 1;
                    }
                    prev_blank = false;
                    continue;
                }
                let mut html_lines = vec![line];
                let mut j = i + 1;
                while j < lines.len() && !lines[j].trim().is_empty() {
                    html_lines.push(lines[j]);
                    j += 1;
                }
                let joined_block = html_lines.join("\n");
                let sanitized_block = self.rewrite_html_imgs_in_fragment(&joined_block);
                for sl in sanitized_block.split('\n') {
                    out_lines.push(sl.to_string());
                }
                i = j;
                prev_blank = false;
                continue;
            }

            // 6. GitHub / Obsidian-style Callout block (> [!TYPE][+|-] [title])
            if let Some(header) = parse_callout_header(trimmed_start) {
                let mut quote_lines = Vec::new();
                let mut j = i + 1;
                while j < lines.len() {
                    let q_trimmed = lines[j].trim_start();
                    if let Some(rest) = strip_blockquote_prefix(q_trimmed) {
                        quote_lines.push(rest);
                        j += 1;
                    } else {
                        break;
                    }
                }
                self.emit_callout_block(header, &quote_lines, &mut out_lines);
                i = j;
                prev_blank = false;
                continue;
            }

            // 7. Regular line: process inline spans (citations + Markdown/HTML images)
            if has_unclosed_html_img(line) {
                let mut combined = line.to_string();
                let mut end_idx = i;
                while has_unclosed_html_img(&combined)
                    && end_idx + 1 < lines.len()
                    && !lines[end_idx + 1].trim().is_empty()
                    && parse_fence_open(lines[end_idx + 1].trim_start()).is_none()
                    && end_idx - i < 16
                {
                    end_idx += 1;
                    combined.push(' ');
                    combined.push_str(lines[end_idx].trim());
                }
                out_lines.push(self.process_inline(&combined));
                prev_blank = false;
                i = end_idx + 1;
                continue;
            }

            let processed_line = self.process_inline(line);
            if !trimmed.is_empty() && processed_line.trim().is_empty() {
                i += 1;
                continue;
            }
            out_lines.push(processed_line);
            prev_blank = trimmed.is_empty();
            i += 1;
        }

        out_lines
    }

    fn try_stage_mermaid_image(&mut self, raw_mermaid: &str) -> Option<String> {
        let map = self.mermaid_images?;
        let key = normalize_mermaid_source(raw_mermaid);
        let raw_uri = map.get(&key).map(String::as_str)?;
        let normalized_uri = crate::export::image_util::process_typst_data_uri(raw_uri).ok()?;
        let (mime, b64) = normalized_uri
            .strip_prefix("data:")
            .and_then(|s| s.split_once(";base64,"))?;
        let decoded = STANDARD.decode(b64).ok()?;
        let ext = match mime {
            "image/png" => "png",
            "image/svg+xml" => "svg",
            "image/jpeg" | "image/jpg" => "jpg",
            "image/webp" => "webp",
            "image/gif" => "gif",
            _ => return None,
        };
        let next_idx = self.assets.len() + 1;
        let rel = format!("assets/{next_idx}_mermaid.{ext}");
        self.assets.push(CollectedAsset {
            original_ref: "mermaid:rendered".to_string(),
            source_path: PathBuf::from(&rel),
            archive_rel_path: rel.clone(),
            transcoded_bytes: Some(decoded),
        });
        Some(rel)
    }

    fn emit_callout_block(
        &mut self,
        header: ParsedCalloutHeader<'_>,
        raw_body: &[&str],
        out_lines: &mut Vec<String>,
    ) {
        let kind = header.kind;
        let title_processed = header
            .custom_title
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|t| self.process_inline(t));

        let mut body_processed: Vec<String> = Vec::with_capacity(raw_body.len());
        let mut in_fence: Option<(char, usize)> = None;
        let mut in_math = false;
        for &l in raw_body {
            let l_trimmed = l.trim_start();
            if let Some((fence_ch, fence_len)) = in_fence {
                body_processed.push(l.to_string());
                if is_fence_close(l_trimmed, fence_ch, fence_len) {
                    in_fence = None;
                }
                continue;
            }
            if in_math {
                if let Some(close_pos) = find_closing_math(l, 0, 2) {
                    let split_at = close_pos + 2;
                    let prefix = &l[..split_at];
                    let suffix = &l[split_at..];
                    if suffix.is_empty() {
                        body_processed.push(l.to_string());
                    } else {
                        let processed_suffix = self.process_inline(suffix);
                        if processed_suffix.trim().is_empty() && suffix != processed_suffix {
                            body_processed.push(prefix.to_string());
                        } else {
                            body_processed.push(format!("{prefix}{processed_suffix}"));
                        }
                    }
                    in_math = false;
                } else {
                    body_processed.push(l.to_string());
                }
                continue;
            }
            if let Some((fence_ch, fence_len, _info)) = parse_fence_open(l_trimmed) {
                body_processed.push(l.to_string());
                in_fence = Some((fence_ch, fence_len));
                continue;
            }
            if let Some(after_open) = l_trimmed.strip_prefix("$$") {
                let open_end = l.len() - after_open.len();
                if find_closing_math(l, open_end, 2).is_none() {
                    body_processed.push(l.to_string());
                    in_math = true;
                    continue;
                }
            }
            body_processed.push(self.process_inline(l));
        }
        while body_processed.first().is_some_and(|l| l.trim().is_empty()) {
            body_processed.remove(0);
        }
        while body_processed.last().is_some_and(|l| l.trim().is_empty()) {
            body_processed.pop();
        }

        match self.target {
            PreprocessTarget::ObsidianMarkdown => {
                let tag = header.raw_tag.to_ascii_lowercase();
                let fold = header
                    .fold_marker
                    .map(|c| c.to_string())
                    .unwrap_or_default();
                if let Some(title) = title_processed {
                    out_lines.push(format!("> [!{tag}]{fold} {title}"));
                } else {
                    out_lines.push(format!("> [!{tag}]{fold}"));
                }
                for line in body_processed {
                    if line.is_empty() {
                        out_lines.push(">".to_string());
                    } else {
                        out_lines.push(format!("> {line}"));
                    }
                }
            }
            PreprocessTarget::Markdown | PreprocessTarget::MarkdownZip => {
                if header.is_gfm && header.fold_marker.is_none() {
                    out_lines.push(format!("> [!{}]", kind.gfm_tag()));
                    if let Some(title) = title_processed {
                        out_lines.push(format!("> **{title}**"));
                        if !body_processed.is_empty() {
                            out_lines.push(">".to_string());
                        }
                    }
                } else {
                    let tag = header.raw_tag.to_ascii_lowercase();
                    let fold = header
                        .fold_marker
                        .map(|c| c.to_string())
                        .unwrap_or_default();
                    if let Some(title) = title_processed {
                        out_lines.push(format!("> [!{tag}]{fold} {title}"));
                    } else {
                        out_lines.push(format!("> [!{tag}]{fold}"));
                    }
                }
                for line in body_processed {
                    if line.is_empty() {
                        out_lines.push(">".to_string());
                    } else {
                        out_lines.push(format!("> {line}"));
                    }
                }
            }
            PreprocessTarget::PandocDocx | PreprocessTarget::PandocTypst => {
                let default_label = kind.label(self.is_zh);
                let header = match title_processed {
                    Some(title) => format!("**{default_label} — {title}**"),
                    None => format!("**{default_label}**"),
                };
                out_lines.push(format!("::: {{custom-style=\"{}\"}}", kind.custom_style()));
                out_lines.push(header);
                if !body_processed.is_empty() {
                    out_lines.push(String::new());
                    out_lines.extend(body_processed);
                }
                out_lines.push(":::".to_string());
            }
        }
    }

    // Resolve solution citations here so numbers follow their printed reading order.
    fn append_print_solutions(&mut self, lines: &mut Vec<String>) {
        if self.print_solutions.is_empty() {
            return;
        }
        let (heading, question, why) = if self.is_zh {
            ("参考答案与解析", "练习题", "解析")
        } else {
            ("Answer key", "Question", "Explanation")
        };
        lines.push(format!("\n## {heading} {{.ks-answer-key}}\n"));
        for (i, (answer, explanation)) in std::mem::take(&mut self.print_solutions).into_iter().enumerate() {
            lines.push(format!("### {question} {}\n", i + 1));
            if let Some(value) = answer {
                lines.push(self.process_inline(&value));
                lines.push(String::new());
            }
            if let Some(value) = explanation {
                let body = self.process_inline(&value);
                    let sep = if body.contains('\n') || body.starts_with('$') { "\n\n" } else { " " };
                lines.push(format!("**{why}**{sep}{body}"));
                lines.push(String::new());
            }
        }
    }

    fn emit_question_block(&mut self, raw: &str, out_lines: &mut Vec<String>) {
        self.add_warning("question_rendered_as_card");
        if let Some(q) = parse_question_block(raw) {
            let badge = if self.is_zh { "练习题" } else { "Question" };
            let print_key = matches!(self.target, PreprocessTarget::PandocTypst | PreprocessTarget::PandocDocx)
                && (q.answer.is_some() || q.explanation.is_some());
            let badge = if print_key {
                format!("{badge} {}", self.print_solutions.len() + 1)
            } else if let Some(number) = q.review_number {
                format!("{badge} {number}")
            } else {
                badge.to_owned()
            };
            let mut meta_parts = Vec::new();
            if let Some(ref qt) = q.q_type {
                meta_parts.push(question_label(qt, self.is_zh).to_owned());
            }
            if let Some(ref diff) = q.difficulty {
                let diff = question_label(diff, self.is_zh);
                meta_parts.push(if self.is_zh {
                    format!("难度 {diff}")
                } else {
                    format!("Difficulty {diff}")
                });
            }
            let header = if meta_parts.is_empty() {
                format!("**[{badge}]**")
            } else {
                format!("**[{badge} · {}]**", meta_parts.join(" · "))
            };

            let mut parts = vec![format!("{header} {}", self.process_inline(&q.stem))];
            if !q.options.is_empty() {
                parts.push(String::new());
                for opt in &q.options {
                    parts.push(format!("- {}", self.process_inline(opt)));
                }
            }
            if print_key {
                // Reserve more writing room for long derivations, not short recall checks.
                let extended = q.options.is_empty()
                    && q.answer.as_ref().is_some_and(|s| s.chars().nth(300).is_some());
                self.print_solutions.push((q.answer, q.explanation));
                let extra = if extended { " .ks-extended" } else { "" };
                out_lines.push(format!("::: {{.ks-exercise{extra} custom-style=\"CalloutNote\"}}"));
                out_lines.extend(parts);
                out_lines.push(":::".to_string());
                return;
            }

            for (label, value) in [
                (if self.is_zh { "参考答案" } else { "Answer" }, q.answer),
                (if self.is_zh { "解析" } else { "Explanation" }, q.explanation),
            ] {
                if let Some(value) = value {
                    parts.push(String::new());
                    let body = self.process_inline(value.trim());
                    let sep = if body.contains('\n') || body.starts_with("$") { "\n\n" } else { " " };
                    parts.push(format!("**{label}**:{sep}{body}"));
                }
            }

            match self.target {
                PreprocessTarget::Markdown
                | PreprocessTarget::MarkdownZip
                | PreprocessTarget::ObsidianMarkdown => {
                    // Offline HTML recognizes a contiguous Markdown quote as one card.
                    // Quote blank lines and entire display equations as well.
                    for part in parts {
                        out_lines.extend(part.split('\n').map(|line| {
                            if line.is_empty() { ">".to_string() } else { format!("> {line}") }
                        }));
                    }
                }
                PreprocessTarget::PandocDocx | PreprocessTarget::PandocTypst => {
                    out_lines.push("::: {.ks-prompt custom-style=\"CalloutNote\"}".to_string());
                    out_lines.extend(parts);
                    out_lines.push(":::".to_string());
                }
            }
        } else {
            out_lines.push("```text".to_string());
            out_lines.push(raw.trim().to_string());
            out_lines.push("```".to_string());
        }
    }

    fn process_inline(&mut self, line: &str) -> String {
        let has_primes = has_primed_index(line);
        let mut out = String::with_capacity(line.len());
        let bytes = line.as_bytes();
        let mut idx = 0;

        while idx < bytes.len() {
            // 1. Inline code span (`...`)
            if bytes[idx] == b'`' {
                let tick_len = count_repeating(bytes, idx, b'`');
                if let Some(close_pos) = find_closing_ticks(bytes, idx + tick_len, tick_len) {
                    out.push_str(&line[idx..close_pos + tick_len]);
                    idx = close_pos + tick_len;
                    continue;
                }
                out.push_str(&line[idx..idx + tick_len]);
                idx += tick_len;
                continue;
            }

            // 2. Escaped dollar or inline math ($...$ or $$...$$)
            if bytes[idx] == b'\\' && idx + 1 < bytes.len() {
                let ch_len = line[idx + 1..]
                    .chars()
                    .next()
                    .map(char::len_utf8)
                    .unwrap_or(1);
                out.push_str(&line[idx..idx + 1 + ch_len]);
                idx += 1 + ch_len;
                continue;
            }

            if bytes[idx] == b'$' {
                let dollar_len = count_repeating(bytes, idx, b'$');
                if dollar_len <= 2
                    && let Some(close_pos) = find_closing_math(line, idx + dollar_len, dollar_len)
                {
                    out.push_str(&group_math_primes(&line[idx..close_pos + dollar_len]));
                    idx = close_pos + dollar_len;
                    continue;
                }
                out.push_str(&line[idx..idx + dollar_len]);
                idx += dollar_len;
                continue;
            }

            // 3. Inline HTML <img ...> interception (validated identically to Markdown images)
            if bytes[idx] == b'<'
                && let Some(img) = parse_html_img_tag(&line[idx..])
            {
                let rewritten = self.handle_html_img(&img);
                out.push_str(&rewritten);
                idx += img.consumed;
                continue;
            }

            // 3.5. Other inline HTML tag/comment (<...>)
            if bytes[idx] == b'<'
                && (line[idx..].starts_with("<!--")
                    || line[idx + 1..]
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_alphabetic() || c == '/'))
            {
                let end_marker = if line[idx..].starts_with("<!--") { "-->" } else { ">" };
                if let Some(rel_end) = line[idx..].find(end_marker) {
                    let end = idx + rel_end + end_marker.len();
                    out.push_str(&line[idx..end]);
                    idx = end;
                    continue;
                }
            }

            // 4. KnowStar citation [[cite:<id>|<label>]]
            if line[idx..].starts_with("[[cite:")
                && let Some(rel_end) = line[idx + 7..].find("]]")
                && !line[idx + 7..idx + 7 + rel_end].contains('\n')
            {
                let inner = &line[idx + 7..idx + 7 + rel_end];
                let (raw_id, raw_label) = super::citation_parts(inner);
                let replacement = self.resolve_citation(raw_id, raw_label.unwrap_or_default());
                if replacement.is_empty() {
                    let after_cite = &line[idx + 7 + rel_end + 2..];
                    let next_char = after_cite.chars().next();
                    if out.ends_with(' ')
                        && next_char.is_none_or(|c| c == ' ' || is_closing_or_punct(c))
                    {
                        out.pop();
                    }
                } else {
                    out.push_str(&replacement);
                }
                idx = idx + 7 + rel_end + 2;
                continue;
            }

            // 5. Markdown image ![alt](target) or reference image ![alt][ref] / ![alt][] / ![alt]
            if line[idx..].starts_with("![") {
                if let Some((alt, raw_dest, consumed)) = parse_md_image(&line[idx..]) {
                    let rewritten = self.handle_image(&alt, &raw_dest);
                    out.push_str(&rewritten);
                    idx += consumed;
                    continue;
                }
                if let Some((alt, raw_dest, consumed)) =
                    parse_md_ref_image(&line[idx..], &self.ref_defs)
                {
                    let rewritten = self.handle_image(&alt, &raw_dest);
                    out.push_str(&rewritten);
                    idx += consumed;
                    continue;
                }
            }

            // 5.5. Bracketed academic citations [@key, p. 3; @key2] for Markdown targets
            if bytes[idx] == b'['
                && self.markdown_academic_citations_active()
                && let Some((rendered_cite, consumed)) =
                    self.try_rewrite_markdown_bracket_cite(&line[idx..])
            {
                out.push_str(&rendered_cite);
                idx += consumed;
                continue;
            }

            // 6. Academic @citekey normalization & escaping of unknown @identifiers for Pandoc +citations / Markdown
            if bytes[idx] == b'@' && self.pandoc_academic_citations_active() {
                let prev_src = line[..idx].chars().next_back();
                let can_start_citation = match prev_src {
                    None => true,
                    Some(c)
                        if c.is_ascii_alphanumeric()
                            || matches!(c, '_' | '.' | '+' | '/' | '%' | '=' | '@' | '\\') =>
                    {
                        false
                    }
                    Some('-') => {
                        // Allow Pandoc author-suppressed citations like `[-@key]` or ` -@key`
                        let mut rev = line[..idx].chars().rev();
                        let _ = rev.next(); // '-'
                        matches!(rev.next(), None | Some(' ' | '\t' | '[' | ';' | '('))
                    }
                    _ => true,
                };
                if can_start_citation
                    && let Some(ident_len) = scan_pandoc_citekey(&line[idx + 1..])
                {
                    let ident = &line[idx + 1..idx + 1 + ident_len];
                    let followed_by_at = line[idx + 1 + ident_len..].starts_with('@');
                    if !followed_by_at
                        && let Some(canonical) = self
                            .academic_bib
                            .and_then(|b| b.resolve_key(ident))
                            .map(ToOwned::to_owned)
                    {
                        self.record_academic_key(&canonical);
                        out.push('@');
                        out.push_str(&canonical);
                        if line[idx + 1 + ident_len..]
                            .chars()
                            .next()
                            .is_some_and(|c| !c.is_ascii() && c.is_alphabetic())
                        {
                            out.push(' ');
                        }
                    } else {
                        out.push_str("\\@");
                        out.push_str(ident);
                    }
                    idx += 1 + ident_len;
                    continue;
                }
            }

            if bytes[idx] == b'@' && self.markdown_academic_citations_active() {
                let prev_src = line[..idx].chars().next_back();
                let boundary_ok = prev_src.is_none_or(|c| {
                    !c.is_ascii_alphanumeric()
                        && !matches!(c, '_' | '.' | '+' | '-' | '/' | '%' | '=' | '@' | '\\')
                });
                if boundary_ok && let Some(ident_len) = scan_pandoc_citekey(&line[idx + 1..]) {
                    let ident = &line[idx + 1..idx + 1 + ident_len];
                    let followed_by_at = line[idx + 1 + ident_len..].starts_with('@');
                    if !followed_by_at
                        && let Some(canonical) = self
                            .academic_bib
                            .and_then(|b| b.resolve_key(ident))
                            .map(ToOwned::to_owned)
                    {
                        self.record_academic_key(&canonical);
                        out.push_str(&format!("[@{canonical}](#ref-{canonical})"));
                        idx += 1 + ident_len;
                        continue;
                    }
                }
            }

            // Protect bare indices from Markdown emphasis. Skip paths,
            // identifiers, link destinations and explicit escapes.
            if has_primes
                && !line[..idx].ends_with(|c: char| c.is_ascii_alphanumeric() || r"_\@^/.".contains(c))
                && !line[..idx].ends_with("](")
                && let Some((expr, size)) = primed_signal(&line[idx..])
            {
                out.push('$');
                out.push_str(&expr);
                out.push('$');
                idx += size;
                continue;
            }
            let ch = line[idx..].chars().next().unwrap();
            out.push(ch);
            idx += ch.len_utf8();
        }

        out
    }

}

pub(super) fn parse_fence_open(trimmed_start: &str) -> Option<(char, usize, &str)> {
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

pub(super) fn is_fence_close(trimmed_start: &str, fence_ch: char, open_len: usize) -> bool {
    let len = trimmed_start
        .bytes()
        .take_while(|&b| b == fence_ch as u8)
        .count();
    len >= open_len && trimmed_start[len..].trim().is_empty()
}

pub(super) fn is_question_open(trimmed: &str) -> bool {
    if !trimmed.to_ascii_lowercase().starts_with(":::question") {
        return false;
    }
    let rest = &trimmed[":::question".len()..];
    rest.is_empty() || rest.starts_with(char::is_whitespace)
}

/// Build the learner-facing part of a document *before* applying any excerpt limit.
/// Only expose the question and choices. Incomplete or malformed cards contribute
/// nothing, while ordinary code fences (including example YAML) stay verbatim.
pub(crate) fn without_question_solutions(text: &str) -> String {
    use super::sanitizers::strip_leading_blockquote_prefixes as unquote;
    let mut visible = String::with_capacity(text.len());
    let mut lines = text.split_inclusive('\n');
    while let Some(line) = lines.next() {
        let start = unquote(line).trim();
        let fence = parse_fence_open(start);
        let card = is_question_open(start) || fence.is_some_and(|(_, _, info)| {
            info.split_whitespace().next().is_some_and(|lang| lang.eq_ignore_ascii_case("ks-question"))
        });
        if !card {
            visible.push_str(line);
            if let Some((ch, n, _)) = fence {
                for code in lines.by_ref() {
                    visible.push_str(code);
                    if is_fence_close(unquote(code).trim(), ch, n) {
                        break;
                    }
                }
            }
            continue;
        }
        let mut raw = String::new();
        for next in lines.by_ref() {
            let body = unquote(next);
            let closed = match fence {
                Some((ch, n, _)) => is_fence_close(body.trim(), ch, n),
                None => is_directive_close(body.trim()),
            };
            if !closed {
                raw.push_str(body);
                continue;
            }
            if let Some(q) = parse_question_block(&raw) {
                visible.push_str(&q.stem);
                visible.push('\n');
                for choice in q.options {
                    visible.push_str(&choice);
                    visible.push('\n');
                }
            }
            break;
        }
    }
    visible
}

fn is_directive_close(trimmed: &str) -> bool {
    trimmed == ":::"
}

pub(super) fn is_html_block_start(trimmed_start: &str) -> bool {
    if trimmed_start.starts_with("<!--") {
        return true;
    }
    let lower = trimmed_start.to_ascii_lowercase();
    for tag in [
        "<div", "<table", "<pre", "<script", "<style", "<details", "<section", "<article",
        "<figure",
    ] {
        if lower.starts_with(tag)
            && lower[tag.len()..]
                .chars()
                .next()
                .is_none_or(|c| c == '>' || c.is_whitespace())
        {
            return true;
        }
    }
    false
}

pub(super) fn strip_blockquote_prefix(trimmed_start: &str) -> Option<&str> {
    if let Some(rest) = trimmed_start.strip_prefix("> ") {
        Some(rest)
    } else if let Some(rest) = trimmed_start.strip_prefix('>') {
        Some(rest)
    } else {
        None
    }
}

struct ParsedCalloutHeader<'a> {
    kind: CalloutKind,
    raw_tag: &'a str,
    is_gfm: bool,
    fold_marker: Option<char>,
    custom_title: Option<&'a str>,
}

fn parse_callout_header(trimmed_start: &str) -> Option<ParsedCalloutHeader<'_>> {
    let after_gt = strip_blockquote_prefix(trimmed_start)?.trim_start();
    if !after_gt.starts_with("[!") {
        return None;
    }
    let close_bracket = after_gt.find(']')?;
    let marker = &after_gt[2..close_bracket];
    let (kind, is_gfm) = CalloutKind::from_marker_ext(marker)?;
    let mut rest = &after_gt[close_bracket + 1..];
    let fold_marker = if let Some(after_fold) = rest.strip_prefix('+') {
        rest = after_fold;
        Some('+')
    } else if let Some(after_fold) = rest.strip_prefix('-') {
        rest = after_fold;
        Some('-')
    } else {
        None
    };
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let title = rest.trim();
    Some(ParsedCalloutHeader {
        kind,
        raw_tag: marker,
        is_gfm,
        fold_marker,
        custom_title: if title.is_empty() { None } else { Some(title) },
    })
}

pub(super) fn count_repeating(bytes: &[u8], start: usize, target: u8) -> usize {
    let mut n = 0;
    while start + n < bytes.len() && bytes[start + n] == target {
        n += 1;
    }
    n
}

pub(super) fn find_closing_ticks(bytes: &[u8], mut pos: usize, tick_len: usize) -> Option<usize> {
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

pub(super) fn next_escaped_advance(s: &str, backslash_pos: usize) -> usize {
    1 + s[backslash_pos + 1..]
        .chars()
        .next()
        .map(char::len_utf8)
        .unwrap_or(0)
}

pub(super) fn find_closing_math(line: &str, mut pos: usize, dollar_len: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    while pos < bytes.len() {
        if bytes[pos] == b'\\' {
            pos += next_escaped_advance(line, pos);
            continue;
        }
        if bytes[pos] == b'$' {
            let run = count_repeating(bytes, pos, b'$');
            if run == dollar_len {
                return Some(pos);
            }
            pos += run;
        } else {
            pos += line[pos..].chars().next().map(char::len_utf8).unwrap_or(1);
        }
    }
    None
}

pub(super) fn is_closing_or_punct(c: char) -> bool {
    matches!(
        c,
        '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '。' | '，' | '；' | '：' | '！' | '？' | '）' | '、'
    )
}

fn question_label(raw: &str, zh: bool) -> &str {
    let (cn, en) = match raw {
        "short_answer" => ("简答题", "Short answer"),
        "single_choice" => ("单选题", "Single choice"),
        "multi_choice" => ("多选题", "Multiple answers"),
        "mcq" => ("选择题", "Multiple choice"),
        "tf" => ("判断题", "True or false"),
        "fill_blank" => ("填空题", "Fill in the blank"),
        "calculation" => ("计算题", "Calculation"),
        "proof" => ("证明题", "Proof"),
        "basic" => ("基础", "Basic"),
        "intermediate" => ("进阶", "Intermediate"),
        "challenge" => ("挑战", "Challenge"),
        _ => return raw,
    };
    if zh { cn } else { en }
}

struct ParsedQuestion {
    stem: String,
    review_number: Option<u64>,
    options: Vec<String>,
    answer: Option<String>,
    explanation: Option<String>,
    q_type: Option<String>,
    difficulty: Option<String>,
}

fn value_to_string(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::String(s) => {
            let t = s.trim();
            if t.is_empty() { None } else { Some(t.to_string()) }
        }
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn normalize_question_map(map: &serde_json::Map<String, serde_json::Value>) -> Option<ParsedQuestion> {
    let stem = map
        .get("stem")
        .or_else(|| map.get("question"))
        .or_else(|| map.get("prompt"))
        .and_then(value_to_string)?;

    let options = map
        .get("options")
        .or_else(|| map.get("choices"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    if let Some(s) = value_to_string(item) {
                        return Some(s);
                    }
                    if let Some(obj) = item.as_object() {
                        let label = obj.get("label").and_then(value_to_string).unwrap_or_default();
                        let text = obj.get("text").and_then(value_to_string).unwrap_or_default();
                        if !label.is_empty() && !text.is_empty() {
                            return Some(format!("{label}. {text}"));
                        }
                        if !text.is_empty() {
                            return Some(text);
                        }
                        if !label.is_empty() {
                            return Some(label);
                        }
                    }
                    None
                })
                .collect()
        })
        .unwrap_or_default();

    Some(ParsedQuestion {
        stem,
        review_number: map.get("reviewNumber").and_then(serde_json::Value::as_u64).filter(|n| *n > 0),
        options,
        answer: map.get("answer").and_then(value_to_string),
        explanation: map.get("explanation").and_then(value_to_string),
        q_type: map.get("type").and_then(value_to_string),
        difficulty: map.get("difficulty").and_then(value_to_string),
    })
}

fn parse_question_block(raw: &str) -> Option<ParsedQuestion> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(trimmed)
        && let Some(q) = normalize_question_map(&map)
    {
        return Some(q);
    }

    if let Ok(serde_json::Value::Object(map)) =
        serde_yaml_ng::from_str::<serde_json::Value>(trimmed)
        && let Some(q) = normalize_question_map(&map)
    {
        return Some(q);
    }

    None
}
