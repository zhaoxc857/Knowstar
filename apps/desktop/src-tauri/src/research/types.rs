use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::materials::ParseStatus;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResearchProjectStatus {
    Active,
    Archived,
    Completed,
}

impl ResearchProjectStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Archived => "archived",
            Self::Completed => "completed",
        }
    }

    pub fn from_db(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "active" => Some(Self::Active),
            "archived" => Some(Self::Archived),
            "completed" => Some(Self::Completed),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaperReadStatus {
    Unread,
    Skimming,
    Reading,
    Finished,
    Revisit,
}

impl PaperReadStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unread => "unread",
            Self::Skimming => "skimming",
            Self::Reading => "reading",
            Self::Finished => "finished",
            Self::Revisit => "revisit",
        }
    }

    pub fn from_db(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "unread" => Some(Self::Unread),
            "skimming" => Some(Self::Skimming),
            "reading" => Some(Self::Reading),
            "finished" => Some(Self::Finished),
            "revisit" => Some(Self::Revisit),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectPaperRole {
    Core,
    Baseline,
    Survey,
    Related,
}

impl ProjectPaperRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Core => "core",
            Self::Baseline => "baseline",
            Self::Survey => "survey",
            Self::Related => "related",
        }
    }

    pub fn from_db(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "core" => Some(Self::Core),
            "baseline" => Some(Self::Baseline),
            "survey" => Some(Self::Survey),
            "related" => Some(Self::Related),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaperNoteKind {
    Insight,
    Method,
    Question,
    Critique,
    Equation,
    Todo,
}

impl PaperNoteKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Insight => "insight",
            Self::Method => "method",
            Self::Question => "question",
            Self::Critique => "critique",
            Self::Equation => "equation",
            Self::Todo => "todo",
        }
    }

    pub fn from_db(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "insight" => Some(Self::Insight),
            "method" => Some(Self::Method),
            "question" => Some(Self::Question),
            "critique" => Some(Self::Critique),
            "equation" => Some(Self::Equation),
            "todo" => Some(Self::Todo),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcademicProviderId {
    Arxiv,
    Dblp,
    Openalex,
    SemanticScholar,
    Crossref,
    Pubmed,
    Biorxiv,
}

impl AcademicProviderId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Arxiv => "arxiv",
            Self::Dblp => "dblp",
            Self::Openalex => "openalex",
            Self::SemanticScholar => "semantic_scholar",
            Self::Crossref => "crossref",
            Self::Pubmed => "pubmed",
            Self::Biorxiv => "biorxiv",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CitationExportFormat {
    Bibtex,
    Ris,
    Apa,
    Gbt7714,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CitationEdgeKind {
    Cites,
    CitedBy,
}

impl CitationEdgeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cites => "cites",
            Self::CitedBy => "cited_by",
        }
    }

    pub fn from_db(raw: &str) -> Option<Self> {
        match raw.trim() {
            "cites" => Some(Self::Cites),
            "cited_by" => Some(Self::CitedBy),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResearchProjectView {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub field: Option<String>,
    pub tags: Vec<String>,
    pub status: ResearchProjectStatus,
    pub paper_count: i64,
    pub finished_count: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResearchProjectInput {
    pub id: Option<String>,
    pub title: String,
    pub description: Option<String>,
    pub field: Option<String>,
    pub tags: Option<Vec<String>>,
    pub status: Option<ResearchProjectStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PaperSearchResult {
    pub external_id: String,
    pub source_provider: AcademicProviderId,
    pub sources: Vec<AcademicProviderId>,
    pub title: String,
    pub authors: Vec<String>,
    pub abstract_text: Option<String>,
    pub year: Option<i32>,
    pub venue: Option<String>,
    pub doi: Option<String>,
    pub arxiv_id: Option<String>,
    pub openalex_id: Option<String>,
    pub s2_id: Option<String>,
    pub url: Option<String>,
    pub pdf_url: Option<String>,
    pub is_open_access: bool,
    pub citation_count: i64,
    pub reference_count: i64,
    pub bibtex_raw: Option<String>,
    pub in_library_paper_id: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaperSearchInput {
    pub query: String,
    pub providers: Option<Vec<AcademicProviderId>>,
    pub year_from: Option<i32>,
    pub year_to: Option<i32>,
    pub open_access_only: Option<bool>,
    pub sort_by: Option<String>,
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSearchStatus {
    pub provider: AcademicProviderId,
    pub ok: bool,
    pub result_count: usize,
    pub error_code: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PaperSearchResponse {
    pub results: Vec<PaperSearchResult>,
    pub provider_statuses: Vec<ProviderSearchStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PaperView {
    pub id: String,
    pub material_id: Option<String>,
    pub material_parse_status: Option<ParseStatus>,
    pub title: String,
    pub authors: Vec<String>,
    pub abstract_text: Option<String>,
    pub year: Option<i32>,
    pub venue: Option<String>,
    pub doi: Option<String>,
    pub arxiv_id: Option<String>,
    pub openalex_id: Option<String>,
    pub s2_id: Option<String>,
    pub url: Option<String>,
    pub pdf_url: Option<String>,
    pub is_open_access: bool,
    pub citation_count: i64,
    pub reference_count: i64,
    pub bibtex_raw: Option<String>,
    pub read_status: PaperReadStatus,
    pub rating: i32,
    pub tags: Vec<String>,
    pub tldr_json: Option<String>,
    pub repro_checklist_json: Option<String>,
    pub source_provider: Option<String>,
    pub project_ids: Vec<String>,
    #[serde(default)]
    pub project_roles: BTreeMap<String, ProjectPaperRole>,
    pub note_count: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaperListFilter {
    pub project_id: Option<String>,
    pub read_status: Option<PaperReadStatus>,
    pub tag: Option<String>,
    pub search: Option<String>,
    pub has_pdf: Option<bool>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PaperListResponse {
    pub items: Vec<PaperView>,
    pub total: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaperCreateInput {
    pub project_id: Option<String>,
    pub role: Option<ProjectPaperRole>,
    pub title: String,
    pub authors: Option<Vec<String>>,
    pub abstract_text: Option<String>,
    pub year: Option<i32>,
    pub venue: Option<String>,
    pub doi: Option<String>,
    pub arxiv_id: Option<String>,
    pub openalex_id: Option<String>,
    pub s2_id: Option<String>,
    pub url: Option<String>,
    pub pdf_url: Option<String>,
    pub is_open_access: Option<bool>,
    pub citation_count: Option<i64>,
    pub reference_count: Option<i64>,
    pub bibtex_raw: Option<String>,
    pub tags: Option<Vec<String>>,
    pub source_provider: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaperUpdateInput {
    pub id: String,
    pub title: Option<String>,
    pub authors: Option<Vec<String>>,
    pub abstract_text: Option<String>,
    pub year: Option<i32>,
    pub venue: Option<String>,
    pub read_status: Option<PaperReadStatus>,
    pub rating: Option<i32>,
    pub tags: Option<Vec<String>>,
    pub tldr_json: Option<String>,
    pub repro_checklist_json: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[allow(clippy::large_enum_variant)]
pub enum PaperIngestEvent {
    Downloading {
        bytes_received: u64,
        total_bytes: Option<u64>,
    },
    Importing {
        stage: String,
        done: u64,
        total: u64,
    },
    Ready {
        paper: PaperView,
    },
    Error {
        code: String,
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PaperNoteView {
    pub id: String,
    pub paper_id: String,
    pub page_number: i32,
    pub quote_text: Option<String>,
    pub content_md: String,
    pub note_kind: PaperNoteKind,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaperNoteUpsertInput {
    pub id: Option<String>,
    pub paper_id: String,
    pub page_number: Option<i32>,
    pub quote_text: Option<String>,
    pub content_md: String,
    pub note_kind: Option<PaperNoteKind>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CitationExportInput {
    pub paper_ids: Vec<String>,
    pub format: CitationExportFormat,
    #[serde(default)]
    pub output_path: Option<String>,
    #[serde(default)]
    pub include_notes: Option<bool>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CitationExportResult {
    pub format: CitationExportFormat,
    pub content: String,
    pub count: usize,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BibImportInput {
    pub content: String,
    pub format_hint: Option<String>,
    pub project_id: Option<String>,
    pub import_attached_pdfs: Option<bool>,
    pub base_dir: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZoteroScanInput {
    pub zotero_dir: String,
    pub project_id: Option<String>,
    pub import_pdfs: Option<bool>,
    pub collection_name: Option<String>,
    #[serde(default)]
    pub collection_id: Option<i64>,
    #[serde(default)]
    pub import_notes: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ZoteroCollectionNode {
    pub id: i64,
    pub key: String,
    pub name: String,
    pub parent_id: Option<i64>,
    pub full_path: String,
    pub item_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ZoteroInspectResult {
    pub detected_dir: Option<String>,
    pub active_dir: Option<String>,
    pub valid: bool,
    pub collections: Vec<ZoteroCollectionNode>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZoteroPushInput {
    pub paper_ids: Vec<String>,
    #[serde(default)]
    pub include_notes: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ZoteroPushResult {
    pub pushed_count: usize,
    pub connector_reachable: bool,
    pub fallback_ris: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BatchPaperImportResult {
    pub imported_count: usize,
    pub deduplicated_count: usize,
    pub pdf_imported_count: usize,
    pub skipped_count: usize,
    pub papers: Vec<PaperView>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CitationGraphNode {
    pub node_id: String,
    pub paper_id: Option<String>,
    pub external_id: String,
    pub title: String,
    pub authors: Vec<String>,
    pub year: Option<i32>,
    pub doi: Option<String>,
    pub arxiv_id: Option<String>,
    pub url: Option<String>,
    pub pdf_url: Option<String>,
    pub abstract_text: Option<String>,
    pub citation_count: i64,
    pub status: String,
    pub hop: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CitationGraphEdge {
    pub id: String,
    pub source_node_id: String,
    pub target_node_id: String,
    pub edge_kind: CitationEdgeKind,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CitationGraphViewData {
    pub nodes: Vec<CitationGraphNode>,
    pub edges: Vec<CitationGraphEdge>,
    pub cached_at: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CitationGraphFetchInput {
    pub paper_id: Option<String>,
    pub project_id: Option<String>,
    pub force_refresh: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct S2ApiKeyStatus {
    pub has_key: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PaperTldrCard {
    #[serde(default)]
    pub research_question: String,
    #[serde(default)]
    pub core_hypothesis: String,
    #[serde(default)]
    pub methodology: String,
    #[serde(default)]
    pub datasets_and_baselines: Vec<String>,
    #[serde(default)]
    pub key_findings: Vec<String>,
    #[serde(default)]
    pub novelty: Vec<String>,
    #[serde(default)]
    pub limitations: Vec<String>,
    #[serde(default)]
    pub code_and_data_links: Vec<String>,
    #[serde(default)]
    pub generated_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReproChecklistItem {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub item: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub checked: bool,
    #[serde(default)]
    pub evidence_citation: Option<String>,
}
