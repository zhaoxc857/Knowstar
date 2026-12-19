mod citations;
mod images;
mod math;
mod sanitizers;
mod scanner;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::research::bibtex::AcademicBibliography;
use crate::tasks::ResolvedChunk;

pub use sanitizers::{normalize_knowstar_markdown, repair_json_latex_control_chars};
pub(crate) use citations::strip_knowstar_cite_tokens_plain;
pub(crate) use images::{
    ParsedHtmlImg, has_unclosed_html_img, materialize_data_uri_images_for_pandoc,
    parse_html_img_tag, resolve_local_image_candidate, strip_windows_verbatim_prefix,
};
#[allow(unused_imports)]
pub(crate) use math::sanitize_latex_math_for_pandoc_typst;

use scanner::Scanner;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreprocessTarget {
    Markdown,
    MarkdownZip,
    ObsidianMarkdown,
    PandocDocx,
    PandocTypst,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectedAsset {
    pub original_ref: String,
    pub source_path: PathBuf,
    pub archive_rel_path: String,
    pub transcoded_bytes: Option<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct PreprocessedDoc {
    pub markdown: String,
    pub missing_citations: usize,
    pub warnings: Vec<String>,
    pub assets: Vec<CollectedAsset>,
    pub used_academic_citekeys: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CalloutKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl CalloutKind {
    fn from_marker_ext(token: &str) -> Option<(Self, bool)> {
        match token.to_ascii_uppercase().as_str() {
            "NOTE" => Some((Self::Note, true)),
            "TIP" => Some((Self::Tip, true)),
            "IMPORTANT" => Some((Self::Important, true)),
            "WARNING" => Some((Self::Warning, true)),
            "CAUTION" => Some((Self::Caution, true)),
            "ABSTRACT" | "SUMMARY" | "TLDR" | "INFO" | "TODO" | "EXAMPLE" | "QUOTE" | "CITE" => {
                Some((Self::Note, false))
            }
            "HINT" | "SUCCESS" | "CHECK" | "DONE" => Some((Self::Tip, false)),
            "QUESTION" | "HELP" | "FAQ" => Some((Self::Important, false)),
            "ATTENTION" => Some((Self::Warning, false)),
            "FAILURE" | "FAIL" | "MISSING" | "DANGER" | "ERROR" | "BUG" => {
                Some((Self::Caution, false))
            }
            _ => None,
        }
    }

    fn gfm_tag(self) -> &'static str {
        match self {
            Self::Note => "NOTE",
            Self::Tip => "TIP",
            Self::Important => "IMPORTANT",
            Self::Warning => "WARNING",
            Self::Caution => "CAUTION",
        }
    }

    fn custom_style(self) -> &'static str {
        match self {
            Self::Note => "CalloutNote",
            Self::Tip => "CalloutTip",
            Self::Important => "CalloutImportant",
            Self::Warning => "CalloutWarning",
            Self::Caution => "CalloutCaution",
        }
    }

    fn label(self, is_zh: bool) -> &'static str {
        match (self, is_zh) {
            (Self::Note, true) => "注记",
            (Self::Tip, true) => "提示",
            (Self::Important, true) => "重要",
            (Self::Warning, true) => "警告",
            (Self::Caution, true) => "注意",
            (Self::Note, false) => "Note",
            (Self::Tip, false) => "Tip",
            (Self::Important, false) => "Important",
            (Self::Warning, false) => "Warning",
            (Self::Caution, false) => "Caution",
        }
    }
}

struct UsedCitation {
    index: usize,
    chunk: ResolvedChunk,
}

pub fn preprocess_knowstar_doc(
    markdown: &str,
    citations: &HashMap<String, ResolvedChunk>,
    include_citations: bool,
    out_lang: &str,
    target: PreprocessTarget,
    allowed_asset_root: Option<&Path>,
) -> PreprocessedDoc {
    preprocess_knowstar_doc_with_bib(
        markdown,
        citations,
        None,
        include_citations,
        out_lang,
        target,
        allowed_asset_root,
    )
}

pub fn normalize_mermaid_source(src: &str) -> String {
    src.replace("\r\n", "\n").trim().to_string()
}

pub fn preprocess_knowstar_doc_with_bib(
    markdown: &str,
    citations: &HashMap<String, ResolvedChunk>,
    academic_bib: Option<&AcademicBibliography>,
    include_citations: bool,
    out_lang: &str,
    target: PreprocessTarget,
    allowed_asset_root: Option<&Path>,
) -> PreprocessedDoc {
    preprocess_knowstar_doc_with_options(
        markdown,
        citations,
        academic_bib,
        include_citations,
        out_lang,
        target,
        allowed_asset_root,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn preprocess_knowstar_doc_with_options(
    markdown: &str,
    citations: &HashMap<String, ResolvedChunk>,
    academic_bib: Option<&AcademicBibliography>,
    include_citations: bool,
    out_lang: &str,
    target: PreprocessTarget,
    allowed_asset_root: Option<&Path>,
    mermaid_images: Option<&HashMap<String, String>>,
) -> PreprocessedDoc {
    let mut scanner = Scanner::new(
        citations,
        academic_bib,
        include_citations,
        out_lang,
        target,
        allowed_asset_root,
        mermaid_images,
    );
    let rendered = scanner.process(markdown);
    PreprocessedDoc {
        markdown: rendered,
        missing_citations: scanner.missing_citations,
        warnings: scanner.warnings.into_iter().collect(),
        assets: scanner.assets,
        used_academic_citekeys: scanner.used_academic_order,
    }
}

pub(crate) fn preprocess_anki_card_pair(
    front_raw: &str,
    back_raw: &str,
    citations: &HashMap<String, ResolvedChunk>,
    out_lang: &str,
) -> (String, String, String) {
    let mut scanner = Scanner::new(
        citations,
        None,
        true,
        out_lang,
        PreprocessTarget::Markdown,
        None,
        None,
    );
    let front_lines = scanner.process_body_lines(front_raw);
    let back_lines = scanner.process_body_lines(back_raw);
    let ref_lines = scanner.render_study_references_lines();
    (
        front_lines.join("\n"),
        back_lines.join("\n"),
        ref_lines.join("\n"),
    )
}
