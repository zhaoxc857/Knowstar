use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::research::citations::fetch_citation_graph_with_endpoints;
use crate::research::library::{
    S2_API_KEY_SECRET_NAME, find_existing_paper_id, normalize_arxiv_id, normalize_doi,
    research_note_list, research_paper_get,
};
use crate::research::linter::run_manuscript_linters;
use crate::research::providers::{
    ParsedIdentifier, ProviderEndpoints, TtlLruCache, hash_optional_secret,
    lookup_by_identifier_with_endpoints, parse_paper_identifier, search_papers_with_endpoints,
};
use crate::research::types::{
    AcademicProviderId, CitationEdgeKind, CitationGraphFetchInput, PaperSearchInput,
};
use crate::research::workbench::{
    CharterStatus, ClaimAuditStatus, ClaimAuditUpsertInput, DatasetRole, DatasetSpecStatus,
    ExperimentPlanStatus, ManuscriptSection, ManuscriptSectionStatus, ResearchCharterUpsertInput,
    ResearchDatasetSpecUpsertInput, ResearchExperimentPlanUpsertInput,
    ResearchScreeningUpsertInput, ResultFactStatus, ScreeningStage, find_existing_dataset_spec,
    get_charter, list_claim_audits, list_dataset_specs, list_experiment_plans,
    list_manuscript_sections, list_result_facts, list_screening, sha256_hex, upsert_charter,
    upsert_claim_audit, upsert_dataset_spec, upsert_experiment_plan, upsert_screening,
};
use crate::tools::registry::{AgentTool, ToolAccess, ToolContext, ToolOutput, ToolRegistry};

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn opt_str<'a>(args: &'a serde_json::Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| args.get(*k).and_then(|v| v.as_str()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn tool_access_denied(msg: impl Into<String>) -> AppError {
    AppError::new("tool_access_denied", msg.into())
}

fn resolve_project_id(ctx: &ToolContext, args: &serde_json::Value) -> AppResult<String> {
    let sk = ctx.scope_kind.trim().to_ascii_lowercase();
    let sid = ctx.scope_id.trim();
    let arg_pid = opt_str(args, &["projectId", "project_id"]);

    if matches!(sk.as_str(), "research_project" | "project" | "researchproject") && !sid.is_empty()
    {
        if let Some(pid) = arg_pid
            && pid != sid
        {
            return Err(tool_access_denied(format!(
                "Cross-project access denied: active scope is project '{sid}', cannot target project '{pid}'"
            )));
        }
        return Ok(sid.to_string());
    }

    if !sid.is_empty()
        && matches!(
            sk.as_str(),
            "course" | "material" | "kp" | "knowledge_point" | "mistake" | "plan" | "study_plan"
        )
    {
        return Err(tool_access_denied(format!(
            "Cross-domain access denied: research project tool cannot run in '{}' scope",
            ctx.scope_kind
        )));
    }

    if let Some(pid) = arg_pid {
        return Ok(pid.to_string());
    }
    Err(AppError::invalid_input(
        "Missing projectId (and current tool context is not scoped to a research_project)",
    ))
}

fn ensure_paper_in_scope(
    conn: &rusqlite::Connection,
    ctx: &ToolContext,
    paper_id: &str,
) -> AppResult<()> {
    let sk = ctx.scope_kind.trim().to_ascii_lowercase();
    let sid = ctx.scope_id.trim();
    if sid.is_empty() || sk.is_empty() || sk == "global" {
        return Ok(());
    }
    match sk.as_str() {
        "paper" => {
            if paper_id != sid {
                return Err(tool_access_denied(format!(
                    "Cross-paper access denied: active scope is paper '{sid}', cannot access paper '{paper_id}'"
                )));
            }
            Ok(())
        }
        "research_project" | "project" | "researchproject" => {
            let linked: bool = conn.query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM research_project_paper
                     WHERE project_id = ?1 AND paper_id = ?2
                 ) OR EXISTS(
                     SELECT 1 FROM research_screening
                     WHERE project_id = ?1 AND paper_id = ?2
                 )",
                params![sid, paper_id],
                |r| r.get(0),
            )?;
            if !linked {
                return Err(tool_access_denied(format!(
                    "Cross-project access denied: paper '{paper_id}' does not belong to research project '{sid}'"
                )));
            }
            Ok(())
        }
        "course" | "material" | "kp" | "knowledge_point" | "mistake" | "plan" | "study_plan" => {
            Err(tool_access_denied(format!(
                "Cross-domain access denied: cannot access research paper '{paper_id}' in '{}' scope",
                ctx.scope_kind
            )))
        }
        _ => Ok(()),
    }
}

fn percent_decode_bytes(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            )
        {
            out.push(((h << 4) | l) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

fn percent_encode_path_segment(seg: &str) -> String {
    let mut out = String::with_capacity(seg.len());
    for &b in seg.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b':') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn encode_identifier_for_url_path(raw: &str, allow_path_slashes: bool) -> AppResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("URL identifier cannot be empty"));
    }
    if trimmed.chars().any(|c| c.is_control() || c == '\\') {
        return Err(AppError::invalid_input(
            "URL identifier contains forbidden control characters or backslashes",
        ));
    }

    let decoded = percent_decode_bytes(trimmed);
    if decoded
        .iter()
        .any(|&b| b < 0x20 || b == 0x7f || b == b'\\')
    {
        return Err(AppError::invalid_input(
            "URL identifier contains encoded control characters or backslashes",
        ));
    }
    for dec_seg in decoded.split(|&b| b == b'/') {
        if dec_seg == b"." || dec_seg == b".." {
            return Err(AppError::invalid_input(
                "URL identifier must not contain '.' or '..' path traversal segments",
            ));
        }
    }
    for raw_seg in trimmed.split('/') {
        if raw_seg == "." || raw_seg == ".." {
            return Err(AppError::invalid_input(
                "URL identifier must not contain '.' or '..' path traversal segments",
            ));
        }
        if allow_path_slashes && raw_seg.is_empty() {
            return Err(AppError::invalid_input(
                "URL identifier contains empty '/' path segment",
            ));
        }
    }

    if allow_path_slashes {
        let encoded_segments: Vec<String> = trimmed
            .split('/')
            .map(percent_encode_path_segment)
            .collect();
        Ok(encoded_segments.join("/"))
    } else {
        Ok(percent_encode_path_segment(trimmed))
    }
}

fn format_citation_neighbors_content(
    header: &str,
    references: &[serde_json::Value],
    citations: &[serde_json::Value],
    max_chars: usize,
) -> String {
    let mut out = String::with_capacity(max_chars.min(4_096));
    out.push_str(header);

    let sections = [
        ("Backward References (cited by seed)", references),
        ("Forward Citations (citing seed)", citations),
    ];

    for (section_title, items) in sections {
        if items.is_empty() {
            continue;
        }
        let section_hdr = format!("\n\n### {section_title} ({})\n", items.len());
        if out.chars().count() + section_hdr.chars().count() >= max_chars {
            break;
        }
        out.push_str(&section_hdr);

        for (idx, item) in items.iter().enumerate() {
            let ident = item
                .get("externalId")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .or_else(|| {
                    item.get("doi")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|d| format!("doi:{d}"))
                })
                .or_else(|| {
                    item.get("arxivId")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|a| format!("arxiv:{a}"))
                })
                .or_else(|| {
                    item.get("paperId")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned)
                })
                .unwrap_or_else(|| "unassigned-id".to_string());

            let title = item
                .get("title")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Untitled");
            let year = item
                .get("year")
                .and_then(|v| v.as_i64())
                .map(|y| y.to_string())
                .unwrap_or_else(|| "n.d.".to_string());
            let authors_list: Vec<&str> = item
                .get("authors")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|a| a.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .take(4)
                        .collect()
                })
                .unwrap_or_default();
            let authors_str = if authors_list.is_empty() {
                "Unknown authors".to_string()
            } else {
                authors_list.join(", ")
            };
            let venue = item
                .get("venue")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("unknown venue");
            let cite_cnt = item
                .get("citationCount")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let abstract_line = item
                .get("abstractSnippet")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| format!("\n   Abstract: {}", truncate_chars(s, 180)))
                .unwrap_or_default();

            let entry_str = format!(
                "{}. [{}] \"{}\" ({}, {}, citations={}) — {}{}\n",
                idx + 1,
                ident,
                title,
                year,
                venue,
                cite_cnt,
                authors_str,
                abstract_line
            );
            if out.chars().count() + entry_str.chars().count() + 80 > max_chars {
                let remaining = items.len() - idx;
                out.push_str(&format!(
                    "... (+{remaining} more neighbor(s) truncated due to output budget)\n"
                ));
                break;
            }
            out.push_str(&entry_str);
        }
    }

    out.trim_end().to_string()
}

fn parse_provider_id(raw: &str) -> Option<AcademicProviderId> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "arxiv" => Some(AcademicProviderId::Arxiv),
        "dblp" => Some(AcademicProviderId::Dblp),
        "openalex" => Some(AcademicProviderId::Openalex),
        "semantic_scholar" | "s2" | "semanticscholar" => Some(AcademicProviderId::SemanticScholar),
        "crossref" => Some(AcademicProviderId::Crossref),
        "pubmed" => Some(AcademicProviderId::Pubmed),
        "biorxiv" | "medrxiv" => Some(AcademicProviderId::Biorxiv),
        _ => None,
    }
}

fn normalize_title_key(title: &str) -> String {
    title
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

// ============================================================================
// 1. search_academic_providers (ReadOnly)
// ============================================================================

#[derive(Debug, Clone, Default)]
pub struct SearchAcademicProvidersTool {
    endpoints: ProviderEndpoints,
}

impl SearchAcademicProvidersTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_endpoints(endpoints: ProviderEndpoints) -> Self {
        Self { endpoints }
    }
}

#[async_trait]
impl AgentTool for SearchAcademicProvidersTool {
    fn name(&self) -> &'static str {
        "search_academic_providers"
    }

    fn description(&self) -> &'static str {
        "Search academic paper providers (arXiv, DBLP, OpenAlex, Semantic Scholar, Crossref, PubMed, bioRxiv) with optional year and open-access filters, returning deduplicated compact metadata hits."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Search query string (keywords, method names, benchmarks, or quoted phrases)."
                },
                "limit": {
                    "type": "integer",
                    "description": "Maximum results per provider (1-30, default 10).",
                    "minimum": 1,
                    "maximum": 30
                },
                "providers": {
                    "type": "array",
                    "items": {
                        "type": "string",
                        "enum": [
                            "arxiv",
                            "dblp",
                            "openalex",
                            "semantic_scholar",
                            "crossref",
                            "pubmed",
                            "biorxiv"
                        ]
                    },
                    "description": "Optional subset of providers to query. Defaults to the CS default providers (arXiv, DBLP, OpenAlex, Semantic Scholar, Crossref); include pubmed or biorxiv for biomedical venues."
                },
                "yearFrom": {
                    "type": "integer",
                    "description": "Optional inclusive minimum publication year."
                },
                "yearTo": {
                    "type": "integer",
                    "description": "Optional inclusive maximum publication year."
                },
                "openAccessOnly": {
                    "type": "boolean",
                    "description": "If true, restrict to open-access papers or papers with PDF URLs."
                },
                "sortBy": {
                    "type": "string",
                    "enum": ["relevance", "citations", "year"],
                    "description": "Optional sort order for merged hits."
                }
            },
            "required": ["query"]
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::ReadOnly
    }

    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> AppResult<ToolOutput> {
        let query = opt_str(&args, &["query"])
            .ok_or_else(|| {
                AppError::invalid_input("search_academic_providers requires non-empty 'query'")
            })?
            .to_string();

        let limit = args
            .get("limit")
            .and_then(|v| v.as_u64())
            .map(|n| n.clamp(1, 30) as u32)
            .unwrap_or(10);

        let providers: Option<Vec<AcademicProviderId>> = args
            .get("providers")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| item.as_str().and_then(parse_provider_id))
                    .collect::<Vec<_>>()
            })
            .filter(|v| !v.is_empty());

        let year_from = args
            .get("yearFrom")
            .or_else(|| args.get("year_from"))
            .and_then(|v| v.as_i64())
            .map(|y| y as i32);
        let year_to = args
            .get("yearTo")
            .or_else(|| args.get("year_to"))
            .and_then(|v| v.as_i64())
            .map(|y| y as i32);
        let open_access_only = args
            .get("openAccessOnly")
            .or_else(|| args.get("open_access_only"))
            .and_then(|v| v.as_bool());
        let sort_by = opt_str(&args, &["sortBy", "sort_by"]).map(ToOwned::to_owned);

        let resp = search_papers_with_endpoints(
            &ctx.state,
            PaperSearchInput {
                query: query.clone(),
                providers,
                year_from,
                year_to,
                open_access_only,
                sort_by,
                limit: Some(limit),
            },
            &self.endpoints,
        )
        .await?;

        let compact_hits: Vec<serde_json::Value> = resp
            .results
            .iter()
            .take(limit as usize * 2)
            .map(|r| {
                let authors_capped: Vec<String> = r.authors.iter().take(6).cloned().collect();
                let abstract_snippet = r
                    .abstract_text
                    .as_deref()
                    .map(|a| truncate_chars(a.trim(), 360));
                let canonical_ext_id = r
                    .doi
                    .as_ref()
                    .map(|d| format!("doi:{d}"))
                    .or_else(|| r.arxiv_id.as_ref().map(|a| format!("arxiv:{a}")))
                    .unwrap_or_else(|| r.external_id.clone());
                json!({
                    "externalId": canonical_ext_id,
                    "title": r.title,
                    "authors": authors_capped,
                    "year": r.year,
                    "venue": r.venue,
                    "doi": r.doi,
                    "arxivId": r.arxiv_id,
                    "openalexId": r.openalex_id,
                    "s2Id": r.s2_id,
                    "citationCount": r.citation_count,
                    "isOpenAccess": r.is_open_access,
                    "pdfUrl": r.pdf_url,
                    "abstractSnippet": abstract_snippet,
                    "inLibraryPaperId": r.in_library_paper_id,
                    "sources": r.sources,
                })
            })
            .collect();

        let summary_text = if compact_hits.is_empty() {
            format!(
                "No papers matched query '{query}'. Provider statuses: {}",
                serde_json::to_string(&resp.provider_statuses).unwrap_or_default()
            )
        } else {
            let mut lines = Vec::with_capacity(compact_hits.len() + 1);
            lines.push(format!(
                "Found {} deduplicated hit(s) for query '{}':",
                compact_hits.len(),
                query
            ));
            for (idx, h) in compact_hits.iter().enumerate() {
                let title = h.get("title").and_then(|v| v.as_str()).unwrap_or("");
                let year = h
                    .get("year")
                    .and_then(|v| v.as_i64())
                    .map(|y| y.to_string())
                    .unwrap_or_else(|| "n.d.".to_string());
                let venue = h.get("venue").and_then(|v| v.as_str()).unwrap_or("");
                let ext_id = h.get("externalId").and_then(|v| v.as_str()).unwrap_or("");
                let cites = h.get("citationCount").and_then(|v| v.as_i64()).unwrap_or(0);
                let in_lib = h
                    .get("inLibraryPaperId")
                    .and_then(|v| v.as_str())
                    .map(|id| format!(" [in_library:{id}]"))
                    .unwrap_or_default();
                let snippet = h
                    .get("abstractSnippet")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                lines.push(format!(
                    "{}. [{}] {} ({}, {}, cites={}){}{}",
                    idx + 1,
                    ext_id,
                    title,
                    year,
                    if venue.is_empty() { "unknown venue" } else { venue },
                    cites,
                    in_lib,
                    if snippet.is_empty() {
                        String::new()
                    } else {
                        format!("\n   Abstract: {snippet}")
                    }
                ));
            }
            lines.join("\n")
        };

        Ok(ToolOutput::ok(
            summary_text,
            Some(json!({
                "query": query,
                "hitCount": compact_hits.len(),
                "hits": compact_hits,
                "providerStatuses": resp.provider_statuses,
            })),
        ))
    }
}

// ============================================================================
// 2. fetch_citation_neighbors (ReadOnly)
// ============================================================================

#[derive(Debug, Clone, Default)]
pub struct FetchCitationNeighborsTool {
    endpoints: ProviderEndpoints,
}

impl FetchCitationNeighborsTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_endpoints(endpoints: ProviderEndpoints) -> Self {
        Self { endpoints }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct S2NeighborsCacheKey {
    s2_base_url: String,
    s2_lookup_id: String,
    want_refs: bool,
    want_cites: bool,
    limit: usize,
    s2_api_key_hash: Option<[u8; 32]>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CrossrefRetractionCacheKey {
    crossref_base_url: String,
    doi: String,
}

type S2NeighborsCacheValue = (Vec<serde_json::Value>, Vec<serde_json::Value>);
type S2NeighborsCache = Mutex<TtlLruCache<S2NeighborsCacheKey, S2NeighborsCacheValue>>;
type CrossrefRetractionCacheValue = (bool, Option<String>);
type CrossrefRetractionCache =
    Mutex<TtlLruCache<CrossrefRetractionCacheKey, CrossrefRetractionCacheValue>>;

static S2_NEIGHBORS_CACHE: OnceLock<S2NeighborsCache> = OnceLock::new();
static CROSSREF_RETRACTION_CACHE: OnceLock<CrossrefRetractionCache> = OnceLock::new();

fn s2_neighbors_cache() -> &'static S2NeighborsCache {
    S2_NEIGHBORS_CACHE
        .get_or_init(|| Mutex::new(TtlLruCache::new(256, Duration::from_secs(60 * 60))))
}

fn crossref_retraction_cache() -> &'static CrossrefRetractionCache {
    CROSSREF_RETRACTION_CACHE
        .get_or_init(|| Mutex::new(TtlLruCache::new(512, Duration::from_secs(24 * 60 * 60))))
}

async fn fetch_external_s2_neighbors(
    http: &reqwest::Client,
    endpoints: &ProviderEndpoints,
    s2_api_key: Option<&str>,
    external_id: &str,
    want_refs: bool,
    want_cites: bool,
    limit: usize,
) -> AppResult<(Vec<serde_json::Value>, Vec<serde_json::Value>, Option<String>)> {
    let trimmed = external_id.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(|c| c.is_control() || c == '\\')
        || trimmed.split('/').any(|seg| seg == "." || seg == "..")
    {
        return Err(AppError::invalid_input(
            "Invalid externalId: contains empty, control, backslash, or '..' traversal characters",
        ));
    }
    let (s2_lookup_id, allow_slashes) = if let Some(doi) = normalize_doi(Some(trimmed))
        && (trimmed.to_ascii_lowercase().starts_with("doi:")
            || trimmed.to_ascii_lowercase().contains("doi.org/")
            || trimmed.starts_with("10."))
    {
        (format!("DOI:{doi}"), true)
    } else if let Some(aid) = normalize_arxiv_id(Some(trimmed))
        && (trimmed.to_ascii_lowercase().starts_with("arxiv:")
            || trimmed.to_ascii_lowercase().contains("arxiv.org/"))
    {
        (format!("ARXIV:{aid}"), true)
    } else {
        (trimmed.to_string(), false)
    };
    let encoded_lookup_id = encode_identifier_for_url_path(&s2_lookup_id, allow_slashes)?;

    let base = endpoints.s2_base_url.trim_end_matches('/');
    let cache_key = S2NeighborsCacheKey {
        s2_base_url: base.to_string(),
        s2_lookup_id: encoded_lookup_id.clone(),
        want_refs,
        want_cites,
        limit,
        s2_api_key_hash: hash_optional_secret(s2_api_key),
    };
    if let Ok(mut cache) = s2_neighbors_cache().lock()
        && let Some((refs, cites)) = cache.get(&cache_key)
    {
        return Ok((refs, cites, None));
    }

    let mut references = Vec::new();
    let mut citations = Vec::new();
    let mut error_note = None;

    let parse_s2_items = |arr: &[serde_json::Value], inner_key: &str| -> Vec<serde_json::Value> {
        arr.iter()
            .filter_map(|item| {
                let p = item.get(inner_key)?.as_object()?;
                let title = p.get("title")?.as_str()?.trim();
                if title.is_empty() {
                    return None;
                }
                let ext = p
                    .get("externalIds")
                    .and_then(|e| e.get("DOI"))
                    .and_then(|v| v.as_str())
                    .and_then(|d| normalize_doi(Some(d)))
                    .map(|d| format!("doi:{d}"))
                    .or_else(|| {
                        p.get("externalIds")
                            .and_then(|e| e.get("ArXiv"))
                            .and_then(|v| v.as_str())
                            .and_then(|a| normalize_arxiv_id(Some(a)))
                            .map(|a| format!("arxiv:{a}"))
                    })
                    .or_else(|| {
                        p.get("paperId")
                            .and_then(|v| v.as_str())
                            .map(|s| format!("s2:{s}"))
                    })
                    .unwrap_or_default();
                let authors: Vec<String> = p
                    .get("authors")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.get("name").and_then(|n| n.as_str()))
                            .take(6)
                            .map(ToOwned::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                Some(json!({
                    "externalId": ext,
                    "title": title,
                    "authors": authors,
                    "year": p.get("year").and_then(|v| v.as_i64()),
                    "venue": p.get("venue").and_then(|v| v.as_str()),
                    "citationCount": p.get("citationCount").and_then(|v| v.as_i64()).unwrap_or(0),
                    "abstractSnippet": p.get("abstract").and_then(|v| v.as_str()).map(|s| truncate_chars(s.trim(), 280)),
                }))
            })
            .take(limit)
            .collect()
    };

    for (enabled, path_seg, inner_key, target_vec) in [
        (want_refs, "references", "citedPaper", &mut references),
        (want_cites, "citations", "citingPaper", &mut citations),
    ] {
        if !enabled {
            continue;
        }
        let url = format!(
            "{base}/paper/{encoded_lookup_id}/{path_seg}?fields=title,authors,year,venue,externalIds,citationCount,abstract&limit={limit}"
        );
        let mut req = http.get(&url);
        if let Some(key) = s2_api_key.map(str::trim).filter(|s| !s.is_empty()) {
            req = req.header("x-api-key", key);
        }
        match req.send().await {
            Ok(resp) if resp.status().is_success() => {
                if let Ok(val) = resp.json::<serde_json::Value>().await
                    && let Some(arr) = val.get("data").and_then(|v| v.as_array())
                {
                    *target_vec = parse_s2_items(arr, inner_key);
                }
            }
            Ok(resp) => {
                error_note = Some(format!(
                    "S2 {path_seg} returned HTTP {}",
                    resp.status().as_u16()
                ));
            }
            Err(e) => {
                error_note = Some(format!("S2 {path_seg} request failed: {e}"));
            }
        }
    }

    if error_note.is_none()
        && let Ok(mut cache) = s2_neighbors_cache().lock()
    {
        cache.insert(cache_key, (references.clone(), citations.clone()));
    }

    Ok((references, citations, error_note))
}

#[async_trait]
impl AgentTool for FetchCitationNeighborsTool {
    fn name(&self) -> &'static str {
        "fetch_citation_neighbors"
    }

    fn description(&self) -> &'static str {
        "Fetch 1-hop backward references (cites) and forward citations (cited_by) for a paper ID or external DOI/arXiv/S2 identifier for citation snowballing."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "paperId": {
                    "type": "string",
                    "description": "Local KnowStar paper ID if already in library."
                },
                "externalId": {
                    "type": "string",
                    "description": "External DOI, arXiv ID, OpenAlex ID, or Semantic Scholar paper ID."
                },
                "direction": {
                    "type": "string",
                    "enum": ["both", "references", "citations"],
                    "description": "Which citation directions to return (default 'both')."
                },
                "limit": {
                    "type": "integer",
                    "description": "Maximum neighbors per direction (1-30, default 12).",
                    "minimum": 1,
                    "maximum": 30
                },
                "forceRefresh": {
                    "type": "boolean",
                    "description": "Bypass 24h local cache when querying a local paper."
                }
            }
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::ReadOnly
    }

    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> AppResult<ToolOutput> {
        let explicit_paper_id = opt_str(&args, &["paperId", "paper_id"]).map(ToOwned::to_owned);
        let external_id = opt_str(
            &args,
            &["externalId", "external_id", "doi", "arxivId", "arxiv_id", "identifier"],
        )
        .map(ToOwned::to_owned);

        if explicit_paper_id.is_none() && external_id.is_none() {
            return Err(AppError::invalid_input(
                "fetch_citation_neighbors requires 'paperId' or 'externalId'",
            ));
        }

        let direction = opt_str(&args, &["direction"]).unwrap_or("both");
        let want_refs = matches!(direction, "both" | "references");
        let want_cites = matches!(direction, "both" | "citations");
        let limit = args
            .get("limit")
            .and_then(|v| v.as_u64())
            .map(|n| n.clamp(1, 30) as usize)
            .unwrap_or(12);
        let force_refresh = args
            .get("forceRefresh")
            .or_else(|| args.get("force_refresh"))
            .and_then(|v| v.as_bool());

        if args.get("projectId").is_some() || args.get("project_id").is_some() {
            let _ = resolve_project_id(ctx, &args)?;
        }

        // Resolve local paper_id if external_id matches a paper in SQLite (short-lived lock)
        let local_paper_id = if let Some(pid) = explicit_paper_id {
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            ensure_paper_in_scope(&conn, ctx, &pid)?;
            Some(pid)
        } else if let Some(ref ext) = external_id {
            let doi = normalize_doi(Some(ext));
            let arxiv = normalize_arxiv_id(Some(ext));
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            find_existing_paper_id(&conn, doi.as_deref(), arxiv.as_deref(), None, None)?
                .filter(|pid| ensure_paper_in_scope(&conn, ctx, pid).is_ok())
        } else {
            None
        };

        if let Some(pid) = local_paper_id {
            let graph = fetch_citation_graph_with_endpoints(
                &ctx.state,
                CitationGraphFetchInput {
                    paper_id: Some(pid.clone()),
                    project_id: None,
                    force_refresh,
                },
                &self.endpoints,
            )
            .await?;

            let seed_node_id = format!("paper:{pid}");
            let nodes_map: std::collections::HashMap<&str, _> = graph
                .nodes
                .iter()
                .map(|n| (n.node_id.as_str(), n))
                .collect();

            let mut references = Vec::new();
            let mut citations = Vec::new();
            for edge in &graph.edges {
                if edge.source_node_id != seed_node_id {
                    continue;
                }
                let Some(target) = nodes_map.get(edge.target_node_id.as_str()) else {
                    continue;
                };
                let entry = json!({
                    "paperId": target.paper_id,
                    "externalId": target.external_id,
                    "title": target.title,
                    "authors": target.authors.iter().take(6).cloned().collect::<Vec<_>>(),
                    "year": target.year,
                    "doi": target.doi,
                    "arxivId": target.arxiv_id,
                    "citationCount": target.citation_count,
                    "status": target.status,
                    "abstractSnippet": target.abstract_text.as_deref().map(|a| truncate_chars(a.trim(), 280)),
                });
                match edge.edge_kind {
                    CitationEdgeKind::Cites if want_refs && references.len() < limit => {
                        references.push(entry);
                    }
                    CitationEdgeKind::CitedBy if want_cites && citations.len() < limit => {
                        citations.push(entry);
                    }
                    _ => {}
                }
            }

            let header = format!(
                "Citation neighbors for local paper '{pid}': {} backward reference(s), {} forward citation(s).",
                references.len(),
                citations.len()
            );
            let content =
                format_citation_neighbors_content(&header, &references, &citations, 10_000);
            return Ok(ToolOutput::ok(
                content,
                Some(json!({
                    "seedPaperId": pid,
                    "references": references,
                    "citations": citations,
                    "cachedAt": graph.cached_at,
                })),
            ));
        }

        // Fallback: query external S2 citation graph directly for unimported seed paper
        let ext = external_id.unwrap_or_default();
        let s2_api_key = ctx
            .state
            .secrets
            .get(S2_API_KEY_SECRET_NAME)
            .ok()
            .flatten();
        let (references, citations, error_note) = fetch_external_s2_neighbors(
            &ctx.state.http,
            &self.endpoints,
            s2_api_key.as_deref(),
            &ext,
            want_refs,
            want_cites,
            limit,
        )
        .await?;

        let header = format!(
            "Citation neighbors for external seed '{ext}': {} backward reference(s), {} forward citation(s){}",
            references.len(),
            citations.len(),
            error_note
                .as_deref()
                .map(|e| format!(" (note: {e})"))
                .unwrap_or_default()
        );
        let content = format_citation_neighbors_content(&header, &references, &citations, 10_000);
        Ok(ToolOutput::ok(
            content,
            Some(json!({
                "seedExternalId": ext,
                "references": references,
                "citations": citations,
                "note": error_note,
            })),
        ))
    }
}

// ============================================================================
// 3. read_paper_summary (ReadOnly)
// ============================================================================

pub struct ReadPaperSummaryTool;

#[async_trait]
impl AgentTool for ReadPaperSummaryTool {
    fn name(&self) -> &'static str {
        "read_paper_summary"
    }

    fn description(&self) -> &'static str {
        "Load paper metadata, abstract, TL;DR card, reproducibility checklist, and saved notes from KnowStar's local library (or project screening pool)."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "paperId": {
                    "type": "string",
                    "description": "Local KnowStar paper ID."
                },
                "screeningId": {
                    "type": "string",
                    "description": "Optional screening entry ID if the candidate is not yet in the paper library."
                },
                "externalId": {
                    "type": "string",
                    "description": "Optional DOI, arXiv ID, or external identifier to resolve a local paper."
                },
                "title": {
                    "type": "string",
                    "description": "Optional title to resolve a local paper or screening candidate."
                }
            }
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::ReadOnly
    }

    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> AppResult<ToolOutput> {
        let paper_id = opt_str(&args, &["paperId", "paper_id"]).map(ToOwned::to_owned);
        let screening_id = opt_str(&args, &["screeningId", "screening_id"]).map(ToOwned::to_owned);
        let external_id =
            opt_str(&args, &["externalId", "external_id", "doi", "arxivId"]).map(ToOwned::to_owned);
        let title = opt_str(&args, &["title"]).map(ToOwned::to_owned);

        if paper_id.is_none()
            && screening_id.is_none()
            && external_id.is_none()
            && title.is_none()
        {
            return Err(AppError::invalid_input(
                "read_paper_summary requires at least one of 'paperId', 'screeningId', 'externalId', or 'title'",
            ));
        }

        if args.get("projectId").is_some() || args.get("project_id").is_some() {
            let _ = resolve_project_id(ctx, &args)?;
        }

        let result_json = {
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;

            if let Some(ref sid) = screening_id
                && matches!(
                    ctx.scope_kind.trim().to_ascii_lowercase().as_str(),
                    "research_project" | "project" | "researchproject"
                )
                && !ctx.scope_id.trim().is_empty()
            {
                let owner_proj: Option<String> = conn
                    .query_row(
                        "SELECT project_id FROM research_screening WHERE id = ?1",
                        [sid],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(ref op) = owner_proj
                    && op != ctx.scope_id.trim()
                {
                    return Err(tool_access_denied(format!(
                        "Cross-project access denied: screening entry '{sid}' does not belong to active project '{}'",
                        ctx.scope_id.trim()
                    )));
                }
            }

            let resolved_paper_id = if let Some(pid) = paper_id {
                ensure_paper_in_scope(&conn, ctx, &pid)?;
                Some(pid)
            } else {
                let doi = external_id.as_deref().and_then(|e| normalize_doi(Some(e)));
                let arxiv = external_id
                    .as_deref()
                    .and_then(|e| normalize_arxiv_id(Some(e)));
                find_existing_paper_id(
                    &conn,
                    doi.as_deref(),
                    arxiv.as_deref(),
                    title.as_deref(),
                    None,
                )?
                .filter(|pid| ensure_paper_in_scope(&conn, ctx, pid).is_ok())
            };

            if let Some(pid) = resolved_paper_id {
                let paper = research_paper_get(&conn, &pid)?;
                let notes = research_note_list(&conn, &paper.id, None)?;
                let tldr_val: Option<serde_json::Value> = paper
                    .tldr_json
                    .as_deref()
                    .and_then(|raw| serde_json::from_str(raw).ok());
                let repro_val: Option<serde_json::Value> = paper
                    .repro_checklist_json
                    .as_deref()
                    .and_then(|raw| serde_json::from_str(raw).ok());

                let notes_compact: Vec<serde_json::Value> = notes
                    .iter()
                    .take(20)
                    .map(|n| {
                        json!({
                            "id": n.id,
                            "noteKind": n.note_kind,
                            "pageNumber": n.page_number,
                            "quoteText": n.quote_text.as_deref().map(|q| truncate_chars(q, 240)),
                            "contentMd": truncate_chars(&n.content_md, 400),
                        })
                    })
                    .collect();

                Some(json!({
                    "source": "library_paper",
                    "paper": {
                        "id": paper.id,
                        "title": paper.title,
                        "authors": paper.authors,
                        "year": paper.year,
                        "venue": paper.venue,
                        "doi": paper.doi,
                        "arxivId": paper.arxiv_id,
                        "abstractText": paper.abstract_text,
                        "readStatus": paper.read_status,
                        "citationCount": paper.citation_count,
                        "referenceCount": paper.reference_count,
                        "materialId": paper.material_id,
                        "tags": paper.tags,
                        "tldr": tldr_val,
                        "reproChecklist": repro_val,
                    },
                    "notes": notes_compact,
                }))
            } else if ctx.scope_kind.eq_ignore_ascii_case("research_project")
                && !ctx.scope_id.trim().is_empty()
            {
                let pool = list_screening(&conn, &ctx.scope_id, None)?;
                let matched = pool.into_iter().find(|s| {
                    screening_id.as_deref().is_some_and(|sid| s.id == sid)
                        || external_id.as_deref().is_some_and(|ext| {
                            s.external_id
                                .as_deref()
                                .is_some_and(|eid| eid.eq_ignore_ascii_case(ext))
                        })
                        || title
                            .as_deref()
                            .is_some_and(|t| normalize_title_key(&s.title) == normalize_title_key(t))
                });
                matched.map(|s| {
                    json!({
                        "source": "screening_candidate",
                        "screening": s,
                    })
                })
            } else {
                None
            }
        };

        match result_json {
            Some(payload) => {
                let text = serde_json::to_string_pretty(&payload)?;
                Ok(ToolOutput::ok(text, Some(payload)))
            }
            None => Ok(ToolOutput::ok(
                "Paper was not found in local library or project screening pool.",
                Some(json!({ "found": false })),
            )),
        }
    }
}

// ============================================================================
// 4. record_screening_candidate (MutateState)
// ============================================================================

pub struct RecordScreeningCandidateTool;

#[async_trait]
impl AgentTool for RecordScreeningCandidateTool {
    fn name(&self) -> &'static str {
        "record_screening_candidate"
    }

    fn description(&self) -> &'static str {
        "Upsert a PRISMA title/abstract screening candidate into research_screening with query provenance, proposed stage (candidate | ta_in | ta_out), and rationale (decided_by='agent')."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "projectId": {
                    "type": "string",
                    "description": "Research project ID (defaults to current scope)."
                },
                "id": {
                    "type": "string",
                    "description": "Optional existing screening record ID to update."
                },
                "paperId": {
                    "type": "string",
                    "description": "Optional linked local paper ID."
                },
                "externalId": {
                    "type": "string",
                    "description": "Verbatim DOI / arXiv / OpenAlex / S2 identifier."
                },
                "title": {
                    "type": "string",
                    "description": "Verbatim paper title from tool results."
                },
                "authors": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Author list from tool results."
                },
                "year": {
                    "type": "integer",
                    "description": "Publication year."
                },
                "venue": {
                    "type": "string",
                    "description": "Publication venue or journal."
                },
                "queryProvenance": {
                    "type": "string",
                    "description": "Exact search query or citation snowballing hop that surfaced this paper."
                },
                "stage": {
                    "type": "string",
                    "enum": ["candidate", "ta_in", "ta_out"],
                    "description": "Proposed PRISMA title/abstract stage (agents cannot finalize ft_in/ft_out)."
                },
                "reason": {
                    "type": "string",
                    "description": "Concise charter-grounded inclusion/exclusion rationale."
                }
            },
            "required": ["title"]
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::MutateState
    }

    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> AppResult<ToolOutput> {
        let project_id = resolve_project_id(ctx, &args)?;
        let title = opt_str(&args, &["title"])
            .ok_or_else(|| {
                AppError::invalid_input("record_screening_candidate requires non-empty 'title'")
            })?
            .to_string();

        let stage = match opt_str(&args, &["stage"]) {
            None | Some("candidate") => ScreeningStage::Candidate,
            Some("ta_in") => ScreeningStage::TaIn,
            Some("ta_out") => ScreeningStage::TaOut,
            Some(other) => {
                return Err(AppError::invalid_input(format!(
                    "Invalid agent screening stage '{other}': allowed stages are 'candidate', 'ta_in', or 'ta_out'"
                )));
            }
        };

        let explicit_id = opt_str(&args, &["id"]).map(ToOwned::to_owned);
        let explicit_paper_id = opt_str(&args, &["paperId", "paper_id"]).map(ToOwned::to_owned);
        let external_id = opt_str(&args, &["externalId", "external_id"]).map(ToOwned::to_owned);
        let authors: Option<Vec<String>> = args.get("authors").and_then(|v| v.as_array()).map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::trim).filter(|s| !s.is_empty()))
                .map(ToOwned::to_owned)
                .collect()
        });
        let year = args.get("year").and_then(|v| v.as_i64()).map(|y| y as i32);
        let venue = opt_str(&args, &["venue"]).map(ToOwned::to_owned);
        let query_provenance =
            opt_str(&args, &["queryProvenance", "query_provenance"]).map(ToOwned::to_owned);
        let reason = opt_str(&args, &["reason"]).map(ToOwned::to_owned);

        let saved = {
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;

            // Deduplicate against existing screening row in this project when id is omitted
            let resolved_id = if explicit_id.is_some() {
                explicit_id
            } else {
                let existing_pool = list_screening(&conn, &project_id, None)?;
                let title_key = normalize_title_key(&title);
                existing_pool
                    .into_iter()
                    .find(|row| {
                        external_id.as_deref().is_some_and(|ext| {
                            row.external_id
                                .as_deref()
                                .is_some_and(|rext| rext.eq_ignore_ascii_case(ext))
                        }) || normalize_title_key(&row.title) == title_key
                    })
                    .map(|row| row.id)
            };

            let resolved_paper_id = if explicit_paper_id.is_some() {
                explicit_paper_id
            } else {
                let doi = external_id.as_deref().and_then(|e| normalize_doi(Some(e)));
                let arxiv = external_id
                    .as_deref()
                    .and_then(|e| normalize_arxiv_id(Some(e)));
                find_existing_paper_id(&conn, doi.as_deref(), arxiv.as_deref(), Some(&title), year)?
            };

            upsert_screening(
                &conn,
                ResearchScreeningUpsertInput {
                    id: resolved_id,
                    project_id,
                    paper_id: resolved_paper_id,
                    external_id,
                    title,
                    authors,
                    year,
                    venue,
                    query_provenance,
                    stage: Some(stage),
                    reason,
                    decided_by: Some("agent".to_string()),
                },
            )?
        };

        Ok(ToolOutput::ok(
            format!(
                "Recorded screening candidate '{}' (id={}, stage={}, decided_by={}).",
                saved.title,
                saved.id,
                saved.stage.as_str(),
                saved.decided_by
            ),
            Some(serde_json::to_value(&saved)?),
        ))
    }
}

// ============================================================================
// 5. run_manuscript_linters (ReadOnly)
// ============================================================================

pub struct RunManuscriptLintersTool;

#[async_trait]
impl AgentTool for RunManuscriptLintersTool {
    fn name(&self) -> &'static str {
        "run_manuscript_linters"
    }

    fn description(&self) -> &'static str {
        "Run KnowStar's zero-token deterministic Rust manuscript linters (broken citations, unbound numbers, fact drift, undefined acronyms, CS venue checklist) and return structured issues."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "projectId": {
                    "type": "string",
                    "description": "Research project ID (defaults to current scope)."
                }
            }
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::ReadOnly
    }

    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> AppResult<ToolOutput> {
        let project_id = resolve_project_id(ctx, &args)?;
        let report = {
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            run_manuscript_linters(&conn, &project_id)?
        };
        let report_val = serde_json::to_value(&report)?;
        let content = format!(
            "Manuscript lint report (venue={}, sections={}, errors={}, warnings={}, info={}):\n{}",
            report.target_venue,
            report.section_count,
            report.error_count,
            report.warning_count,
            report.info_count,
            serde_json::to_string_pretty(&report.issues)?
        );
        Ok(ToolOutput::ok(content, Some(report_val)))
    }
}

// ============================================================================
// 6. lookup_result_facts (ReadOnly)
// ============================================================================

pub struct LookupResultFactsTool;

#[async_trait]
impl AgentTool for LookupResultFactsTool {
    fn name(&self) -> &'static str {
        "lookup_result_facts"
    }

    fn description(&self) -> &'static str {
        "Query verified deterministic result_fact rows for the research project, optionally filtered by factCodes, metric keyword, or status (observed | null | pending)."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "projectId": {
                    "type": "string",
                    "description": "Research project ID (defaults to current scope)."
                },
                "factCodes": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional list of fact codes (e.g. ['N001', 'N002'])."
                },
                "metric": {
                    "type": "string",
                    "description": "Optional case-insensitive substring filter on metric or condition."
                },
                "status": {
                    "type": "string",
                    "enum": ["observed", "null", "pending"],
                    "description": "Optional filter by result_fact status."
                }
            }
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::ReadOnly
    }

    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> AppResult<ToolOutput> {
        let project_id = resolve_project_id(ctx, &args)?;

        let mut code_filter: HashSet<String> = HashSet::new();
        if let Some(arr) = args
            .get("factCodes")
            .or_else(|| args.get("fact_codes"))
            .and_then(|v| v.as_array())
        {
            for item in arr {
                if let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    code_filter.insert(s.to_ascii_uppercase());
                }
            }
        }
        if let Some(single) = opt_str(&args, &["factCode", "fact_code"]) {
            code_filter.insert(single.to_ascii_uppercase());
        }

        let metric_kw = opt_str(&args, &["metric", "keyword", "query"])
            .map(|s| s.to_ascii_lowercase());
        let status_filter = match opt_str(&args, &["status"]) {
            Some(raw) => Some(ResultFactStatus::from_db(raw).map_err(|e| {
                AppError::invalid_input(format!("Invalid result_fact status filter: {}", e.message))
            })?),
            None => None,
        };

        let all_facts = {
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            list_result_facts(&conn, &project_id)?
        };

        let matched: Vec<_> = all_facts
            .into_iter()
            .filter(|f| {
                if !code_filter.is_empty() && !code_filter.contains(&f.fact_code.to_ascii_uppercase())
                {
                    return false;
                }
                if let Some(st) = status_filter
                    && f.status != st
                {
                    return false;
                }
                if let Some(ref kw) = metric_kw {
                    let in_metric = f.metric.to_ascii_lowercase().contains(kw);
                    let in_cond = f
                        .condition
                        .as_deref()
                        .is_some_and(|c| c.to_ascii_lowercase().contains(kw));
                    if !in_metric && !in_cond {
                        return false;
                    }
                }
                true
            })
            .collect();

        let text = if matched.is_empty() {
            "No matching result_fact rows found.".to_string()
        } else {
            let mut lines = Vec::with_capacity(matched.len() + 1);
            lines.push(format!("Matched {} result_fact row(s):", matched.len()));
            for f in &matched {
                let unc = f
                    .uncertainty
                    .as_deref()
                    .map(|u| format!(" {u}"))
                    .unwrap_or_default();
                let unit = f.unit.as_deref().unwrap_or("");
                let cond = f
                    .condition
                    .as_deref()
                    .map(|c| format!(" | cond={c}"))
                    .unwrap_or_default();
                let src = f
                    .source_file
                    .as_deref()
                    .map(|s| format!(" | src={s}"))
                    .unwrap_or_default();
                lines.push(format!(
                    "- [{}] {} = {}{}{} (status={}{}{})",
                    f.fact_code,
                    f.metric,
                    f.value,
                    unc,
                    unit,
                    f.status.as_str(),
                    cond,
                    src
                ));
            }
            lines.join("\n")
        };

        Ok(ToolOutput::ok(
            text,
            Some(json!({
                "count": matched.len(),
                "facts": matched,
            })),
        ))
    }
}

// ============================================================================
// 7. verify_doi_metadata (ReadOnly)
// ============================================================================

#[derive(Debug, Clone, Default)]
pub struct VerifyDoiMetadataTool {
    endpoints: ProviderEndpoints,
}

impl VerifyDoiMetadataTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_endpoints(endpoints: ProviderEndpoints) -> Self {
        Self { endpoints }
    }
}

async fn check_crossref_retraction_hint(
    http: &reqwest::Client,
    endpoints: &ProviderEndpoints,
    doi: &str,
) -> (bool, Option<String>) {
    let base = endpoints.crossref_base_url.trim_end_matches('/');
    let cache_key = CrossrefRetractionCacheKey {
        crossref_base_url: base.to_string(),
        doi: doi.to_ascii_lowercase(),
    };
    if let Ok(mut cache) = crossref_retraction_cache().lock()
        && let Some(hit) = cache.get(&cache_key)
    {
        return hit;
    }

    let Ok(encoded_doi) = encode_identifier_for_url_path(doi, true) else {
        return (false, None);
    };
    let url = format!("{base}/{encoded_doi}");
    let Ok(resp) = http.get(&url).send().await else {
        return (false, None);
    };
    if !resp.status().is_success() {
        return (false, None);
    }
    let Ok(body) = resp.json::<serde_json::Value>().await else {
        return (false, None);
    };
    let Some(msg) = body.get("message") else {
        return (false, None);
    };
    let mut result = (false, None);
    if let Some(updates) = msg.get("update-to").and_then(|v| v.as_array()) {
        for item in updates {
            let kind = item
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let label = item
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if kind.contains("retract") || label.contains("retract") {
                result = (
                    true,
                    Some("Crossref metadata contains a retraction update-to notice".to_string()),
                );
                break;
            }
        }
    }
    if !result.0
        && let Some(relations) = msg.get("relation").and_then(|v| v.as_object())
        && (relations.contains_key("is-retracted-by") || relations.contains_key("is-retraction-of"))
    {
        result = (
            true,
            Some("Crossref relation metadata indicates retraction".to_string()),
        );
    }
    if let Ok(mut cache) = crossref_retraction_cache().lock() {
        cache.insert(cache_key, result.clone());
    }
    result
}

#[async_trait]
impl AgentTool for VerifyDoiMetadataTool {
    fn name(&self) -> &'static str {
        "verify_doi_metadata"
    }

    fn description(&self) -> &'static str {
        "Verify a DOI or arXiv identifier against Crossref / OpenAlex / Semantic Scholar / arXiv metadata (with local library offline fallback), checking title, year, venue, and retraction hints."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "identifier": {
                    "type": "string",
                    "description": "DOI (e.g. '10.48550/arXiv.1706.03762' or 'https://doi.org/...') or arXiv ID (e.g. '1706.03762')."
                },
                "expectedTitle": {
                    "type": "string",
                    "description": "Optional expected paper title to compare against resolved metadata."
                },
                "expectedYear": {
                    "type": "integer",
                    "description": "Optional expected publication year to compare against resolved metadata."
                },
                "expectedVenue": {
                    "type": "string",
                    "description": "Optional expected venue to compare against resolved metadata."
                }
            },
            "required": ["identifier"]
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::ReadOnly
    }

    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> AppResult<ToolOutput> {
        let identifier = opt_str(&args, &["identifier", "doi", "arxivId", "arxiv_id"])
            .ok_or_else(|| {
                AppError::invalid_input(
                    "verify_doi_metadata requires non-empty 'identifier' (or 'doi'/'arxivId')",
                )
            })?
            .to_string();

        let expected_title = opt_str(&args, &["expectedTitle", "expected_title"]);
        let expected_year = args
            .get("expectedYear")
            .or_else(|| args.get("expected_year"))
            .and_then(|v| v.as_i64())
            .map(|y| y as i32);
        let expected_venue = opt_str(&args, &["expectedVenue", "expected_venue"]);

        let parsed = match parse_paper_identifier(&identifier) {
            Ok(p) => p,
            Err(err) => {
                let payload = json!({
                    "identifier": identifier,
                    "verified": false,
                    "offlineFallback": false,
                    "retractionHint": false,
                    "mismatches": [],
                    "error": err.message,
                });
                return Ok(ToolOutput::ok(
                    format!("Unrecognized DOI/arXiv identifier '{identifier}': {}", err.message),
                    Some(payload),
                ));
            }
        };

        // Check local library first (short-lived DB lock)
        let local_match = {
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            let (doi_q, arxiv_q) = match &parsed {
                ParsedIdentifier::Doi(d) => (Some(d.as_str()), None),
                ParsedIdentifier::Arxiv(a) => (None, Some(a.as_str())),
            };
            if let Some(pid) = find_existing_paper_id(&conn, doi_q, arxiv_q, None, None)? {
                research_paper_get(&conn, &pid).ok()
            } else {
                None
            }
        };

        let remote_res =
            lookup_by_identifier_with_endpoints(&ctx.state, &identifier, &self.endpoints).await;

        let (mut retraction_hint, mut retraction_reason) = match &parsed {
            ParsedIdentifier::Doi(doi) => {
                check_crossref_retraction_hint(&ctx.state.http, &self.endpoints, doi).await
            }
            ParsedIdentifier::Arxiv(_) => (false, None),
        };

        let mut mismatches: Vec<String> = Vec::new();
        let compare_metadata = |resolved_title: &str,
                                resolved_year: Option<i32>,
                                resolved_venue: Option<&str>,
                                out: &mut Vec<String>| {
            if let Some(exp_t) = expected_title {
                let norm_exp = normalize_title_key(exp_t);
                let norm_got = normalize_title_key(resolved_title);
                if !norm_exp.is_empty()
                    && norm_exp != norm_got
                    && !norm_got.contains(&norm_exp)
                    && !norm_exp.contains(&norm_got)
                {
                    out.push(format!(
                        "title_mismatch: expected '{exp_t}', resolved '{resolved_title}'"
                    ));
                }
            }
            if let Some(exp_y) = expected_year
                && let Some(got_y) = resolved_year
                && exp_y != got_y
            {
                out.push(format!("year_mismatch: expected {exp_y}, resolved {got_y}"));
            }
            if let Some(exp_v) = expected_venue
                && let Some(got_v) = resolved_venue
                && !got_v
                    .to_ascii_lowercase()
                    .contains(&exp_v.to_ascii_lowercase())
                && !exp_v
                    .to_ascii_lowercase()
                    .contains(&got_v.to_ascii_lowercase())
            {
                out.push(format!(
                    "venue_mismatch: expected '{exp_v}', resolved '{got_v}'"
                ));
            }
        };

        match remote_res {
            Ok(meta) => {
                if meta.title.to_ascii_lowercase().contains("retracted") {
                    retraction_hint = true;
                    if retraction_reason.is_none() {
                        retraction_reason =
                            Some("Resolved paper title contains 'retracted'".to_string());
                    }
                }
                compare_metadata(&meta.title, meta.year, meta.venue.as_deref(), &mut mismatches);

                let resolved_authors: Vec<String> =
                    meta.authors.iter().take(8).cloned().collect();
                let authors_str = if resolved_authors.is_empty() {
                    "unknown".to_string()
                } else {
                    resolved_authors.join(", ")
                };
                let year_str = meta
                    .year
                    .map(|y| y.to_string())
                    .unwrap_or_else(|| "unknown".to_string());
                let venue_str = meta.venue.as_deref().unwrap_or("unknown");
                let doi_str = meta.doi.as_deref().unwrap_or("none");
                let arxiv_str = meta.arxiv_id.as_deref().unwrap_or("none");
                let retraction_reason_str =
                    retraction_reason.as_deref().unwrap_or("none");
                let mismatches_str = if mismatches.is_empty() {
                    "none".to_string()
                } else {
                    mismatches.join("; ")
                };

                let payload = json!({
                    "identifier": identifier,
                    "verified": true,
                    "offlineFallback": false,
                    "isRetracted": retraction_hint,
                    "retractionHint": retraction_hint,
                    "retractionReason": retraction_reason,
                    "mismatches": mismatches,
                    "metadata": {
                        "title": meta.title,
                        "authors": resolved_authors,
                        "year": meta.year,
                        "venue": meta.venue,
                        "doi": meta.doi,
                        "arxivId": meta.arxiv_id,
                        "citationCount": meta.citation_count,
                        "sources": meta.sources,
                    },
                    "localLibraryPaperId": local_match.as_ref().map(|p| p.id.clone()),
                });
                let text = format!(
                    "Verified metadata for '{identifier}': title=\"{}\", authors=[{authors_str}], year={year_str}, venue=\"{venue_str}\", doi={doi_str}, arxivId={arxiv_str}, isRetracted={retraction_hint}, retractionReason=\"{retraction_reason_str}\", mismatches=[{mismatches_str}].",
                    meta.title,
                );
                Ok(ToolOutput::ok(text, Some(payload)))
            }
            Err(err) => {
                if let Some(local) = local_match {
                    if local.title.to_ascii_lowercase().contains("retracted") {
                        retraction_hint = true;
                        retraction_reason =
                            Some("Local paper title contains 'retracted'".to_string());
                    }
                    compare_metadata(
                        &local.title,
                        local.year,
                        local.venue.as_deref(),
                        &mut mismatches,
                    );
                    let authors_str = if local.authors.is_empty() {
                        "unknown".to_string()
                    } else {
                        local.authors.iter().take(8).cloned().collect::<Vec<_>>().join(", ")
                    };
                    let year_str = local
                        .year
                        .map(|y| y.to_string())
                        .unwrap_or_else(|| "unknown".to_string());
                    let venue_str = local.venue.as_deref().unwrap_or("unknown");
                    let doi_str = local.doi.as_deref().unwrap_or("none");
                    let arxiv_str = local.arxiv_id.as_deref().unwrap_or("none");
                    let retraction_reason_str =
                        retraction_reason.as_deref().unwrap_or("none");
                    let mismatches_str = if mismatches.is_empty() {
                        "none".to_string()
                    } else {
                        mismatches.join("; ")
                    };
                    let payload = json!({
                        "identifier": identifier,
                        "verified": false,
                        "offlineFallback": true,
                        "isRetracted": retraction_hint,
                        "retractionHint": retraction_hint,
                        "retractionReason": retraction_reason,
                        "mismatches": mismatches,
                        "error": err.message,
                        "localMatch": {
                            "paperId": local.id,
                            "title": local.title,
                            "authors": local.authors,
                            "year": local.year,
                            "venue": local.venue,
                            "doi": local.doi,
                            "arxivId": local.arxiv_id,
                        }
                    });
                    let text = format!(
                        "Remote verification failed for '{identifier}' ({}); offline local library fallback: title=\"{}\", authors=[{authors_str}], year={year_str}, venue=\"{venue_str}\", doi={doi_str}, arxivId={arxiv_str}, isRetracted={retraction_hint}, retractionReason=\"{retraction_reason_str}\", mismatches=[{mismatches_str}].",
                        err.message, local.title
                    );
                    Ok(ToolOutput::ok(text, Some(payload)))
                } else {
                    let payload = json!({
                        "identifier": identifier,
                        "verified": false,
                        "offlineFallback": true,
                        "isRetracted": false,
                        "retractionHint": false,
                        "retractionReason": serde_json::Value::Null,
                        "mismatches": [],
                        "error": err.message,
                    });
                    let text = format!(
                        "Could not verify '{}' remotely ({}) and no matching local library entry exists.",
                        identifier, err.message
                    );
                    Ok(ToolOutput::ok(text, Some(payload)))
                }
            }
        }
    }
}

// ============================================================================
// 8. record_claim_audit (MutateState)
// ============================================================================

pub struct RecordClaimAuditTool;

#[async_trait]
impl AgentTool for RecordClaimAuditTool {
    fn name(&self) -> &'static str {
        "record_claim_audit"
    }

    fn description(&self) -> &'static str {
        "Persist an adversarial claim audit verdict into claim_audit (strictly validating audit_status in supported|overclaimed|unsupported|contradicted|unverified). Never edits manuscript prose."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "projectId": {
                    "type": "string",
                    "description": "Research project ID (defaults to current scope)."
                },
                "id": {
                    "type": "string",
                    "description": "Optional existing claim_audit ID."
                },
                "sectionId": {
                    "type": "string",
                    "description": "Optional manuscript_section ID where this claim appears."
                },
                "claimCode": {
                    "type": "string",
                    "description": "Short claim identifier (e.g. 'C1', 'C002')."
                },
                "claimText": {
                    "type": "string",
                    "description": "Exact claim sentence or statement audited."
                },
                "claimHash": {
                    "type": "string",
                    "description": "Optional SHA-256 hash of claimText (auto-computed if omitted)."
                },
                "auditStatus": {
                    "type": "string",
                    "enum": ["supported", "overclaimed", "unsupported", "contradicted", "unverified"],
                    "description": "Strict adversarial verdict enum."
                },
                "evidenceLinks": {
                    "type": "array",
                    "items": {},
                    "description": "Cited chunk IDs, fact codes, or DOI verification references checked."
                },
                "auditorNote": {
                    "type": "string",
                    "description": "Concise adversarial explanation and remediation guidance."
                },
                "reviewItems": {
                    "type": "array",
                    "items": {},
                    "description": "Optional structured remediation items."
                }
            },
            "required": ["claimCode", "claimText", "auditStatus"]
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::MutateState
    }

    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> AppResult<ToolOutput> {
        let project_id = resolve_project_id(ctx, &args)?;
        let claim_code = opt_str(&args, &["claimCode", "claim_code"])
            .ok_or_else(|| AppError::invalid_input("record_claim_audit requires 'claimCode'"))?
            .to_string();
        let claim_text = opt_str(&args, &["claimText", "claim_text"])
            .ok_or_else(|| AppError::invalid_input("record_claim_audit requires 'claimText'"))?
            .to_string();

        let raw_status = opt_str(&args, &["auditStatus", "audit_status"]).ok_or_else(|| {
            AppError::invalid_input(
                "record_claim_audit requires 'auditStatus' (supported|overclaimed|unsupported|contradicted|unverified)",
            )
        })?;
        let audit_status = ClaimAuditStatus::from_db(raw_status).map_err(|_| {
            AppError::invalid_input(format!(
                "Invalid audit_status '{raw_status}': expected one of supported|overclaimed|unsupported|contradicted|unverified"
            ))
        })?;

        let explicit_id = opt_str(&args, &["id"]).map(ToOwned::to_owned);
        let section_id = opt_str(&args, &["sectionId", "section_id"]).map(ToOwned::to_owned);
        let claim_hash = opt_str(&args, &["claimHash", "claim_hash"])
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| sha256_hex(claim_text.trim().as_bytes()));
        let evidence_links = args
            .get("evidenceLinks")
            .or_else(|| args.get("evidence_links"))
            .cloned();
        let auditor_note = opt_str(&args, &["auditorNote", "auditor_note"]).map(ToOwned::to_owned);
        let review_items = args
            .get("reviewItems")
            .or_else(|| args.get("review_items"))
            .cloned();

        let saved = {
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;

            // Validate section_id belongs to this project if provided; drop invalid FK gracefully
            let validated_section_id = if let Some(ref sid) = section_id {
                let exists: bool = conn
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM manuscript_section WHERE id = ?1 AND project_id = ?2)",
                        params![sid, &project_id],
                        |r| r.get::<_, i64>(0),
                    )
                    .map(|v| v != 0)?;
                if exists { Some(sid.clone()) } else { None }
            } else {
                None
            };

            // Reuse existing claim_audit row scoped by (project_id, section_id, claim_hash | claim_code)
            let resolved_id = if explicit_id.is_some() {
                explicit_id
            } else if let Some(ref sid) = validated_section_id {
                let by_hash: Option<String> = conn
                    .query_row(
                        "SELECT id FROM claim_audit WHERE project_id = ?1 AND section_id = ?2 AND claim_hash = ?3 LIMIT 1",
                        params![&project_id, sid, &claim_hash],
                        |r| r.get(0),
                    )
                    .optional()?;
                if by_hash.is_some() {
                    by_hash
                } else {
                    conn.query_row(
                        "SELECT id FROM claim_audit WHERE project_id = ?1 AND section_id = ?2 AND claim_code = ?3 LIMIT 1",
                        params![&project_id, sid, &claim_code],
                        |r| r.get(0),
                    )
                    .optional()?
                }
            } else {
                let by_hash: Option<String> = conn
                    .query_row(
                        "SELECT id FROM claim_audit WHERE project_id = ?1 AND section_id IS NULL AND claim_hash = ?2 LIMIT 1",
                        params![&project_id, &claim_hash],
                        |r| r.get(0),
                    )
                    .optional()?;
                if by_hash.is_some() {
                    by_hash
                } else {
                    conn.query_row(
                        "SELECT id FROM claim_audit WHERE project_id = ?1 AND section_id IS NULL AND claim_code = ?2 LIMIT 1",
                        params![&project_id, &claim_code],
                        |r| r.get(0),
                    )
                    .optional()?
                }
            };

            upsert_claim_audit(
                &conn,
                ClaimAuditUpsertInput {
                    id: resolved_id,
                    project_id,
                    section_id: validated_section_id,
                    claim_code,
                    claim_text,
                    claim_hash: Some(claim_hash),
                    evidence_links,
                    audit_status: Some(audit_status),
                    auditor_note,
                    review_items,
                },
            )?
        };

        Ok(ToolOutput::ok(
            format!(
                "Recorded claim audit {} (status={}, hash={}).",
                saved.claim_code,
                saved.audit_status.as_str(),
                &saved.claim_hash[..saved.claim_hash.len().min(12)]
            ),
            Some(serde_json::to_value(&saved)?),
        ))
    }
}

// ============================================================================
// 9. propose_section_draft (MutateState — resets [claim:C#] audits to unverified)
// ============================================================================

/// Extracts all explicit `[claim:C#]` markers from drafted markdown prose (skipping fenced code
/// blocks and heading lines), returning `(claim_code, claim_text, claim_hash)` tuples compatible
/// with `extract_manuscript_claims` in `research::agents_runner`.
pub fn extract_explicit_claims_from_markdown(draft_md: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let mut seen_keys: HashSet<(String, String)> = HashSet::new();
    let mut in_fence = false;

    for raw_line in draft_md.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        // Collect all `[claim:...]` spans on this line
        let mut markers: Vec<(usize, usize, String)> = Vec::new();
        let mut offset = 0usize;
        while let Some(rel) = trimmed[offset..].find("[claim:") {
            let start = offset + rel;
            let after = &trimmed[start + "[claim:".len()..];
            let Some(end_rel) = after.find(']') else {
                break;
            };
            let code = after[..end_rel].trim();
            let end = start + "[claim:".len() + end_rel + 1;
            if !code.is_empty() {
                markers.push((start, end, code.to_string()));
            }
            offset = end;
        }

        if markers.is_empty() {
            continue;
        }

        if markers.len() == 1 {
            let (start, end, ref code) = markers[0];
            let before_marker = trimmed[..start].trim();
            let after_marker = trimmed[end..].trim();
            let combined = match (before_marker.is_empty(), after_marker.is_empty()) {
                (true, false) => after_marker.to_string(),
                (false, true) => before_marker.to_string(),
                (false, false) => format!("{before_marker} {after_marker}"),
                (true, true) => trimmed.to_string(),
            };
            let clean = combined.trim().to_string();
            if !clean.is_empty() {
                let hash = sha256_hex(clean.as_bytes());
                if seen_keys.insert((code.clone(), hash.clone())) {
                    out.push((code.clone(), clean, hash));
                }
            }
        } else {
            fn strip_bullet_prefix(s: &str) -> &str {
                let t = s.trim_start_matches(['>', '-', '*', '+']).trim_start();
                if let Some(dot_idx) = t.find(['.', ')'])
                    && dot_idx > 0
                    && t[..dot_idx].chars().all(|c| c.is_ascii_digit())
                {
                    return t[dot_idx + 1..].trim_start();
                }
                t
            }
            fn split_postfix_gap(gap: &str) -> (&str, &str) {
                let ts = gap.trim_start();
                if ts.is_empty() {
                    return ("", "");
                }
                let is_clause_punct = |c: char| {
                    matches!(
                        c,
                        '.' | '。' | ';' | '；' | ',' | '，' | '!' | '！' | '?' | '？'
                    )
                };
                if let Some(first) = ts.chars().next()
                    && is_clause_punct(first)
                {
                    let rest = ts.trim_start_matches(is_clause_punct).trim();
                    return ("", rest);
                }

                // Scan for the first top-level sentence/clause separator after any trailing citation
                // such as `[[cite:chk1|p.1]]. Next statement...`
                let mut depth: i32 = 0;
                let char_indices: Vec<(usize, char)> = gap.char_indices().collect();
                for (pos, &(byte_idx, ch)) in char_indices.iter().enumerate() {
                    match ch {
                        '[' | '{' | '(' => depth += 1,
                        ']' | '}' | ')' => depth = (depth - 1).max(0),
                        _ if depth == 0 && is_clause_punct(ch) => {
                            let next_ch = char_indices.get(pos + 1).map(|&(_, c)| c);
                            let is_decimal = ch == '.'
                                && next_ch.is_some_and(|nc| nc.is_ascii_digit() || nc.is_ascii_alphabetic());
                            if !is_decimal {
                                let split_end = byte_idx + ch.len_utf8();
                                let tail = gap[..split_end].trim();
                                let head = gap[split_end..]
                                    .trim_start_matches(is_clause_punct)
                                    .trim();
                                return (tail, head);
                            }
                        }
                        _ => {}
                    }
                }
                ("", gap.trim())
            }

            let raw_leading = trimmed[..markers[0].0].trim();
            let leading_prose = strip_bullet_prefix(raw_leading);
            if leading_prose.is_empty() {
                // Prefix style: `[claim:C1] Statement one. [claim:C2] Statement two.`
                for (idx, (_start, end, code)) in markers.iter().enumerate() {
                    let next_start = markers.get(idx + 1).map_or(trimmed.len(), |m| m.0);
                    let clean = trimmed[*end..next_start].trim().to_string();
                    if !clean.is_empty() {
                        let hash = sha256_hex(clean.as_bytes());
                        if seen_keys.insert((code.clone(), hash.clone())) {
                            out.push((code.clone(), clean, hash));
                        }
                    }
                }
            } else {
                // Postfix style: `Statement one [claim:C1]. Statement two [claim:C2].`
                let mut current_head = raw_leading.to_string();
                for (idx, (_start, end, code)) in markers.iter().enumerate() {
                    let (tail_for_curr, next_head) =
                        if let Some(next_marker) = markers.get(idx + 1) {
                            let gap = &trimmed[*end..next_marker.0];
                            let (t, h) = split_postfix_gap(gap);
                            (t.to_string(), h.to_string())
                        } else {
                            let after_last = trimmed[*end..].trim();
                            let only_punct = after_last.chars().all(|c| {
                                matches!(
                                    c,
                                    '.' | '。' | ';' | '；' | ',' | '，' | '!' | '！' | '?' | '？'
                                )
                            });
                            if after_last.is_empty() || only_punct {
                                (String::new(), String::new())
                            } else {
                                (after_last.to_string(), String::new())
                            }
                        };

                    let combined = match (current_head.trim().is_empty(), tail_for_curr.is_empty())
                    {
                        (false, false) => format!("{} {}", current_head.trim(), tail_for_curr),
                        (false, true) => current_head.trim().to_string(),
                        (true, false) => tail_for_curr,
                        (true, true) => String::new(),
                    };
                    if !combined.is_empty() {
                        let hash = sha256_hex(combined.as_bytes());
                        if seen_keys.insert((code.clone(), hash.clone())) {
                            out.push((code.clone(), combined, hash));
                        }
                    }
                    current_head = next_head;
                }
            }
        }
    }

    out
}

pub struct ProposeSectionDraftTool;

#[async_trait]
impl AgentTool for ProposeSectionDraftTool {
    fn name(&self) -> &'static str {
        "propose_section_draft"
    }

    fn description(&self) -> &'static str {
        "Persist a grounded manuscript section draft into manuscript_section (incrementing version and setting status='draft') and strictly insert/reset all [claim:C#] markers in the prose to claim_audit.audit_status='unverified' for independent verification."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "projectId": {
                    "type": "string",
                    "description": "Research project ID (defaults to current tool scope)."
                },
                "sectionId": {
                    "type": "string",
                    "description": "Target manuscript_section ID (or slug within the project)."
                },
                "draftMd": {
                    "type": "string",
                    "description": "Complete drafted Markdown/LaTeX prose for the section using {{fact:N###}}, [[cite:<chunkId>|p.<N>]] or \\cite{key}, and [claim:C#] markers."
                },
                "glossary": {
                    "type": "object",
                    "additionalProperties": { "type": "string" },
                    "description": "Optional acronym/term definitions to merge into the section glossary."
                },
                "rationale": {
                    "type": "string",
                    "description": "Optional brief drafting rationale or summary of evidence bindings."
                }
            },
            "required": ["sectionId", "draftMd"]
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::MutateState
    }

    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> AppResult<ToolOutput> {
        let project_id = resolve_project_id(ctx, &args)?;
        let section_ref = opt_str(&args, &["sectionId", "section_id", "slug"])
            .ok_or_else(|| AppError::invalid_input("propose_section_draft requires 'sectionId'"))?
            .to_string();
        let draft_md = opt_str(&args, &["draftMd", "draft_md", "contentMd", "content"])
            .ok_or_else(|| {
                AppError::invalid_input("propose_section_draft requires non-empty 'draftMd'")
            })?
            .to_string();
        let rationale = opt_str(&args, &["rationale"]).map(ToOwned::to_owned);

        let glossary_patch: Option<BTreeMap<String, String>> =
            args.get("glossary").and_then(|v| v.as_object()).map(|obj| {
                obj.iter()
                    .filter_map(|(k, val)| {
                        let k_t = k.trim();
                        let v_t = val.as_str()?.trim();
                        if k_t.is_empty() || v_t.is_empty() {
                            None
                        } else {
                            Some((k_t.to_string(), v_t.to_string()))
                        }
                    })
                    .collect()
            });

        let parsed_claims = extract_explicit_claims_from_markdown(&draft_md);

        let (updated_section, reset_claims) = {
            let mut conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            let tx = conn.transaction()?;
            let sections = list_manuscript_sections(&tx, &project_id)?;
            let existing = sections
                .into_iter()
                .find(|s| s.id == section_ref || s.slug.eq_ignore_ascii_case(&section_ref))
                .ok_or_else(|| {
                    AppError::invalid_input(format!(
                        "Manuscript section '{section_ref}' not found in project '{project_id}'"
                    ))
                })?;

            if existing.status == ManuscriptSectionStatus::Locked {
                return Err(AppError::invalid_input(format!(
                    "Manuscript section '{}' ({}) is locked and cannot be drafted or modified",
                    existing.title, existing.id
                )));
            }

            let mut merged_glossary = existing.glossary.clone();
            if let Some(patch) = glossary_patch {
                for (k, v) in patch {
                    merged_glossary.insert(k, v);
                }
            }
            let glossary_json = serde_json::to_string(&merged_glossary)?;
            let new_version = existing.version + 1;
            let now = now_millis();

            tx.execute(
                "UPDATE manuscript_section
                 SET draft_md = ?1, glossary_json = ?2, version = ?3, status = 'draft', updated_at = ?4
                 WHERE id = ?5 AND project_id = ?6",
                params![
                    &draft_md,
                    &glossary_json,
                    new_version,
                    now,
                    &existing.id,
                    &project_id
                ],
            )?;

            let updated_section = ManuscriptSection {
                id: existing.id.clone(),
                project_id: existing.project_id.clone(),
                parent_id: existing.parent_id.clone(),
                ord: existing.ord,
                slug: existing.slug.clone(),
                title: existing.title.clone(),
                outline: existing.outline.clone(),
                draft_md: draft_md.clone(),
                glossary: merged_glossary,
                version: new_version,
                status: ManuscriptSectionStatus::Draft,
                updated_at: now,
            };

            let mut reset_claims = Vec::with_capacity(parsed_claims.len());
            for (claim_code, claim_text, claim_hash) in &parsed_claims {
                let existing_audit_id: Option<String> = tx
                    .query_row(
                        "SELECT id FROM claim_audit
                         WHERE project_id = ?1 AND section_id = ?2 AND claim_code = ?3
                         LIMIT 1",
                        params![&project_id, &updated_section.id, claim_code],
                        |r| r.get(0),
                    )
                    .optional()?
                    .or_else(|| {
                        tx.query_row(
                            "SELECT id FROM claim_audit
                             WHERE project_id = ?1 AND section_id = ?2 AND claim_hash = ?3
                             LIMIT 1",
                            params![&project_id, &updated_section.id, claim_hash],
                            |r| r.get(0),
                        )
                        .optional()
                        .ok()
                        .flatten()
                    });

                let audit = upsert_claim_audit(
                    &tx,
                    ClaimAuditUpsertInput {
                        id: existing_audit_id,
                        project_id: project_id.clone(),
                        section_id: Some(updated_section.id.clone()),
                        claim_code: claim_code.clone(),
                        claim_text: claim_text.clone(),
                        claim_hash: Some(claim_hash.clone()),
                        evidence_links: Some(json!([])),
                        audit_status: Some(ClaimAuditStatus::Unverified),
                        auditor_note: None,
                        review_items: Some(json!([])),
                    },
                )?;
                reset_claims.push(audit);
            }

            // Purge stale claim_audit rows for this section whose claim_code is no longer in draft_md
            let active_codes: HashSet<&str> = parsed_claims
                .iter()
                .map(|(code, _, _)| code.as_str())
                .collect();
            let existing_section_audits =
                list_claim_audits(&tx, &project_id, Some(&updated_section.id))?;
            for old in existing_section_audits {
                if !active_codes.contains(old.claim_code.as_str()) {
                    tx.execute(
                        "DELETE FROM claim_audit WHERE id = ?1 AND project_id = ?2",
                        params![&old.id, &project_id],
                    )?;
                }
            }

            tx.commit()?;
            (updated_section, reset_claims)
        };

        let text = format!(
            "Saved draft for section '{}' (id={}, v{}, status=draft) and registered/reset {} [claim:C#] audit row(s) strictly to 'unverified'.",
            updated_section.title,
            updated_section.id,
            updated_section.version,
            reset_claims.len()
        );
        Ok(ToolOutput::ok(
            text,
            Some(json!({
                "section": updated_section,
                "resetClaimCount": reset_claims.len(),
                "claims": reset_claims,
                "rationale": rationale,
            })),
        ))
    }
}

// ============================================================================
// 10. propose_charter_patch (ProposeWrite — HARD LOCK GUARD when locked)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposedCharterPatchRecord {
    pub applied: bool,
    pub locked: bool,
    pub patch: serde_json::Value,
    pub rationale: Option<String>,
}

static TASK_CHARTER_PATCH_CACHE: OnceLock<Mutex<HashMap<String, ProposedCharterPatchRecord>>> =
    OnceLock::new();

fn record_task_charter_patch(task_id: Option<&str>, record: ProposedCharterPatchRecord) {
    let Some(tid) = task_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return;
    };
    let cache = TASK_CHARTER_PATCH_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut map) = cache.lock() {
        if map.len() > 256 {
            map.clear();
        }
        map.insert(tid.to_string(), record);
    }
}

pub fn take_proposed_charter_patch(task_id: &str) -> Option<ProposedCharterPatchRecord> {
    let cache = TASK_CHARTER_PATCH_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    cache.lock().ok()?.remove(task_id.trim())
}

fn parse_optional_json_or_string_list(
    args: &serde_json::Value,
    keys: &[&str],
) -> AppResult<Option<serde_json::Value>> {
    let Some(val) = keys.iter().find_map(|k| args.get(*k)) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        if trimmed.starts_with('{') || trimmed.starts_with('[') {
            let parsed: serde_json::Value = serde_json::from_str(trimmed).map_err(|e| {
                AppError::invalid_input(format!(
                    "Invalid JSON string for '{}': {e}",
                    keys[0]
                ))
            })?;
            return Ok(Some(parsed));
        }
        return Ok(Some(json!([trimmed])));
    }
    Ok(Some(val.clone()))
}

fn parse_optional_json_value(
    args: &serde_json::Value,
    keys: &[&str],
) -> AppResult<Option<serde_json::Value>> {
    let Some(val) = keys.iter().find_map(|k| args.get(*k)) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let parsed: serde_json::Value = serde_json::from_str(trimmed).map_err(|e| {
            AppError::invalid_input(format!(
                "Invalid JSON string for '{}': {e}",
                keys[0]
            ))
        })?;
        return Ok(Some(parsed));
    }
    Ok(Some(val.clone()))
}

fn merge_json_objects(
    existing: Option<&serde_json::Value>,
    patch: serde_json::Value,
) -> serde_json::Value {
    match (existing.and_then(|v| v.as_object()), patch) {
        (Some(base), serde_json::Value::Object(delta)) => {
            let mut merged = base.clone();
            for (k, v) in delta {
                merged.insert(k, v);
            }
            serde_json::Value::Object(merged)
        }
        (_, other) => other,
    }
}

pub struct ProposeCharterPatchTool;

#[async_trait]
impl AgentTool for ProposeCharterPatchTool {
    fn name(&self) -> &'static str {
        "propose_charter_patch"
    }

    fn description(&self) -> &'static str {
        "Propose a structured patch to research_charter (rq, subQuestions, scopeIn, scopeOut, screeningCriteria, hypotheses, protocol, targetVenue). HARD LOCK GUARD: if research_charter.status == 'locked', physically refuses mutation (charter_locked) and returns the proposal as a non-mutating recommendation only."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "projectId": {
                    "type": "string",
                    "description": "Research project ID (defaults to current tool scope)."
                },
                "rq": {
                    "type": "string",
                    "description": "Refined primary research question."
                },
                "subQuestions": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Updated list of falsifiable sub-questions."
                },
                "scopeIn": {
                    "type": "string",
                    "description": "Explicit in-scope boundaries."
                },
                "scopeOut": {
                    "type": "string",
                    "description": "Explicit out-of-scope exclusions."
                },
                "screeningCriteria": {
                    "type": "object",
                    "description": "Structured PRISMA inclusion/exclusion screening criteria object."
                },
                "hypotheses": {
                    "description": "Structured testable hypotheses array or object."
                },
                "protocol": {
                    "type": "object",
                    "description": "Structured experimental protocol (datasets, baselines, ablations, metrics, statistical controls)."
                },
                "targetVenue": {
                    "type": "string",
                    "description": "Optional target CS venue (neurips|iclr|acl|ieee|generic)."
                },
                "rationale": {
                    "type": "string",
                    "description": "Concise rationale explaining why these charter changes tighten scope or fix protocol flaws."
                }
            }
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::ProposeWrite
    }

    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> AppResult<ToolOutput> {
        let project_id = resolve_project_id(ctx, &args)?;
        let rq = opt_str(&args, &["rq"]).map(ToOwned::to_owned);
        let scope_in = opt_str(&args, &["scopeIn", "scope_in"]).map(ToOwned::to_owned);
        let scope_out = opt_str(&args, &["scopeOut", "scope_out"]).map(ToOwned::to_owned);
        let target_venue = opt_str(&args, &["targetVenue", "target_venue"]).map(ToOwned::to_owned);
        let rationale = opt_str(&args, &["rationale"]).map(ToOwned::to_owned);

        let sub_questions: Option<Vec<String>> = match parse_optional_json_or_string_list(
            &args,
            &["subQuestions", "sub_questions", "sub_questions_json"],
        )? {
            Some(serde_json::Value::Array(arr)) => Some(
                arr.into_iter()
                    .filter_map(|item| {
                        item.as_str()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(ToOwned::to_owned)
                    })
                    .collect(),
            ),
            Some(_) => {
                return Err(AppError::invalid_input(
                    "propose_charter_patch 'subQuestions' must be an array of strings",
                ));
            }
            None => None,
        };

        let screening_criteria = parse_optional_json_value(
            &args,
            &[
                "screeningCriteria",
                "screening_criteria",
                "screening_criteria_json",
            ],
        )?;
        let hypotheses =
            parse_optional_json_or_string_list(&args, &["hypotheses", "hypotheses_json"])?;
        let protocol = parse_optional_json_value(&args, &["protocol", "protocol_json"])?;

        let mut patch_map = serde_json::Map::new();
        if let Some(ref v) = rq {
            patch_map.insert("rq".to_string(), json!(v));
        }
        if let Some(ref v) = sub_questions {
            patch_map.insert("subQuestions".to_string(), json!(v));
        }
        if let Some(ref v) = scope_in {
            patch_map.insert("scopeIn".to_string(), json!(v));
        }
        if let Some(ref v) = scope_out {
            patch_map.insert("scopeOut".to_string(), json!(v));
        }
        if let Some(ref v) = screening_criteria {
            patch_map.insert("screeningCriteria".to_string(), v.clone());
        }
        if let Some(ref v) = hypotheses {
            patch_map.insert("hypotheses".to_string(), v.clone());
        }
        if let Some(ref v) = protocol {
            patch_map.insert("protocol".to_string(), v.clone());
        }
        if let Some(ref v) = target_venue {
            patch_map.insert("targetVenue".to_string(), json!(v));
        }

        if patch_map.is_empty() {
            return Err(AppError::invalid_input(
                "propose_charter_patch requires at least one charter field to update",
            ));
        }
        let patch_json = serde_json::Value::Object(patch_map);

        let result = {
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            let existing = get_charter(&conn, &project_id)?;

            // HARD LOCK GUARD: physically refuse mutation when research_charter.status == 'locked'
            if let Some(ref locked_charter) = existing
                && locked_charter.status == CharterStatus::Locked
            {
                record_task_charter_patch(
                    ctx.task_id.as_deref(),
                    ProposedCharterPatchRecord {
                        applied: false,
                        locked: true,
                        patch: patch_json.clone(),
                        rationale: rationale.clone(),
                    },
                );
                let msg = format!(
                    "charter_locked: Research charter for project '{project_id}' has status='locked'; mutation physically refused. Returning proposed patch as a non-mutating recommendation only: {}",
                    serde_json::to_string(&patch_json).unwrap_or_default()
                );
                return Ok(ToolOutput::ok(
                    msg,
                    Some(json!({
                        "applied": false,
                        "locked": true,
                        "code": "charter_locked",
                        "recommendationOnly": true,
                        "proposedPatch": patch_json,
                        "rationale": rationale,
                        "charter": locked_charter,
                    })),
                ));
            }

            let merged_criteria = screening_criteria
                .map(|delta| merge_json_objects(existing.as_ref().map(|c| &c.screening_criteria), delta));
            let merged_protocol = protocol
                .map(|delta| merge_json_objects(existing.as_ref().map(|c| &c.protocol), delta));

            upsert_charter(
                &conn,
                ResearchCharterUpsertInput {
                    project_id: project_id.clone(),
                    rq,
                    sub_questions,
                    scope_in,
                    scope_out,
                    screening_criteria: merged_criteria,
                    hypotheses,
                    protocol: merged_protocol,
                    target_venue,
                    status: Some(CharterStatus::Draft),
                    epistemic_mode: None,
                },
            )?
        };

        record_task_charter_patch(
            ctx.task_id.as_deref(),
            ProposedCharterPatchRecord {
                applied: true,
                locked: false,
                patch: patch_json.clone(),
                rationale: rationale.clone(),
            },
        );

        let text = format!(
            "Applied structured patch to draft research_charter for project '{}' (status={}).",
            result.project_id,
            result.status.as_str()
        );
        Ok(ToolOutput::ok(
            text,
            Some(json!({
                "applied": true,
                "locked": false,
                "recommendationOnly": false,
                "proposedPatch": patch_json,
                "rationale": rationale,
                "charter": result,
            })),
        ))
    }
}

// ============================================================================
// 11. Stage 3 & Stage 4 Dataset / Experiment Blackboard Tools
// ============================================================================

pub struct ListDatasetSpecsTool;

#[async_trait]
impl AgentTool for ListDatasetSpecsTool {
    fn name(&self) -> &'static str {
        "list_dataset_specs"
    }

    fn description(&self) -> &'static str {
        "List all dataset specifications registered on the active research project blackboard (roles, schemas, split strategies, leakage checks, licenses, and draft/validated/frozen status)."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "projectId": {
                    "type": "string",
                    "description": "Optional research project ID (defaults to active research_project scope)."
                },
                "role": {
                    "type": "string",
                    "enum": ["primary", "benchmark", "synthetic", "evaluation"],
                    "description": "Optional dataset role filter."
                },
                "status": {
                    "type": "string",
                    "enum": ["draft", "validated", "frozen"],
                    "description": "Optional status filter."
                }
            }
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::ReadOnly
    }

    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> AppResult<ToolOutput> {
        let project_id = resolve_project_id(ctx, &args)?;
        let role_filter = opt_str(&args, &["role"]).map(str::to_ascii_lowercase);
        let status_filter = opt_str(&args, &["status"]).map(str::to_ascii_lowercase);

        let mut specs = {
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            list_dataset_specs(&conn, &project_id)?
        };

        if let Some(ref rf) = role_filter {
            specs.retain(|s| s.role.as_str() == rf);
        }
        if let Some(ref sf) = status_filter {
            specs.retain(|s| s.status.as_str() == sf);
        }

        if specs.is_empty() {
            return Ok(ToolOutput::ok(
                format!("No dataset specs registered yet for project '{project_id}'."),
                Some(json!({ "count": 0, "specs": [] })),
            ));
        }

        let lines: Vec<String> = specs
            .iter()
            .map(|s| {
                format!(
                    "- [{} | role={} | status={}] {} (provenance: {}, sampleTarget: {}, license: {})\n  schema={}\n  split={}\n  leakageChecks={}",
                    s.id,
                    s.role.as_str(),
                    s.status.as_str(),
                    s.name,
                    s.source_provenance.as_deref().unwrap_or("-"),
                    s.sample_size_target.as_deref().unwrap_or("-"),
                    s.license.as_deref().unwrap_or("-"),
                    s.schema_json,
                    s.split_strategy_json,
                    s.leakage_checks_json,
                )
            })
            .collect();

        Ok(ToolOutput::ok(
            lines.join("\n"),
            Some(json!({
                "count": specs.len(),
                "specs": specs,
            })),
        ))
    }
}

pub struct UpsertDatasetSpecTool;

#[async_trait]
impl AgentTool for UpsertDatasetSpecTool {
    fn name(&self) -> &'static str {
        "upsert_dataset_spec"
    }

    fn description(&self) -> &'static str {
        "Create or update a structured dataset specification in research_dataset_spec. Honors the hard frozen lock guard: if an existing dataset spec has status='frozen', refuses mutation and returns a non-mutating dataset_spec_frozen advisory."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "projectId": {
                    "type": "string",
                    "description": "Optional research project ID (defaults to active scope)."
                },
                "id": {
                    "type": "string",
                    "description": "Optional existing dataset spec ID."
                },
                "name": {
                    "type": "string",
                    "description": "Unique dataset or benchmark name within the project."
                },
                "role": {
                    "type": "string",
                    "enum": ["primary", "benchmark", "synthetic", "evaluation"],
                    "description": "Dataset role in the research protocol."
                },
                "sourceProvenance": {
                    "type": "string",
                    "description": "Real benchmark citation/repository provenance or collection methodology."
                },
                "schema": {
                    "type": "object",
                    "description": "Structured JSON object describing fields, types, and label invariants."
                },
                "splitStrategy": {
                    "type": "object",
                    "description": "Structured JSON object specifying train/val/test ratios, dedup keys, and entity/temporal grouping."
                },
                "leakageChecks": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Checklist of concrete train-test decontamination and label-leakage guards."
                },
                "biasNotes": {
                    "type": "string",
                    "description": "Selection bias, domain skew, and OOD limitations."
                },
                "qualityRubric": {
                    "type": "string",
                    "description": "Filtering rules and inter-annotator agreement rubric."
                },
                "sampleSizeTarget": {
                    "type": "string",
                    "description": "Verified benchmark size or proposed target sample count."
                },
                "license": {
                    "type": "string",
                    "description": "Dataset license or usage terms."
                },
                "status": {
                    "type": "string",
                    "enum": ["draft", "validated"],
                    "description": "Validation lifecycle state ('draft' or 'validated'; freezing to 'frozen' requires explicit human confirmation in the UI)."
                }
            },
            "required": ["name"]
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::MutateState
    }

    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> AppResult<ToolOutput> {
        let project_id = resolve_project_id(ctx, &args)?;
        let name = opt_str(&args, &["name"])
            .ok_or_else(|| AppError::invalid_input("upsert_dataset_spec requires non-empty 'name'"))?
            .to_string();
        let id_opt = opt_str(&args, &["id"]).map(ToOwned::to_owned);
        let role = match opt_str(&args, &["role"]) {
            Some(r) => Some(DatasetRole::from_db(r)?),
            None => None,
        };
        let status = match opt_str(&args, &["status"]) {
            Some(s) => {
                let parsed = DatasetSpecStatus::from_db(s)?;
                if parsed == DatasetSpecStatus::Frozen {
                    return Err(tool_access_denied(
                        "Agents cannot freeze a dataset spec directly (status='frozen' requires explicit human confirmation in the UI); use 'draft' or 'validated'",
                    ));
                }
                Some(parsed)
            }
            None => None,
        };

        let schema = parse_optional_json_value(&args, &["schema", "schemaJson", "schema_json"])?;
        let split_strategy = parse_optional_json_value(
            &args,
            &["splitStrategy", "split_strategy", "splitStrategyJson", "split_strategy_json"],
        )?;
        let leakage_checks = parse_optional_json_or_string_list(
            &args,
            &["leakageChecks", "leakage_checks", "leakageChecksJson", "leakage_checks_json"],
        )?;

        let source_provenance = opt_str(&args, &["sourceProvenance", "source_provenance"]).map(ToOwned::to_owned);
        let bias_notes = opt_str(&args, &["biasNotes", "bias_notes"]).map(ToOwned::to_owned);
        let quality_rubric = opt_str(&args, &["qualityRubric", "quality_rubric"]).map(ToOwned::to_owned);
        let sample_size_target = opt_str(&args, &["sampleSizeTarget", "sample_size_target"]).map(ToOwned::to_owned);
        let license = opt_str(&args, &["license"]).map(ToOwned::to_owned);

        let conn = ctx
            .state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;

        // HARD FROZEN LOCK GUARD: agents may NEVER mutate or unfreeze a frozen dataset spec!
        if let Some(existing) =
            find_existing_dataset_spec(&conn, &project_id, id_opt.as_deref(), &name)?
            && existing.status == DatasetSpecStatus::Frozen
        {
            let msg = format!(
                "dataset_spec_frozen: Dataset spec '{}' (id={}) has status='frozen'; mutation physically refused. Present any proposed revisions as a non-mutating recommendation for human unfreeze.",
                existing.name, existing.id
            );
            return Ok(ToolOutput::ok(
                msg,
                Some(json!({
                    "applied": false,
                    "frozen": true,
                    "code": "dataset_spec_frozen",
                    "recommendationOnly": true,
                    "spec": existing,
                })),
            ));
        }

        let saved = upsert_dataset_spec(
            &conn,
            ResearchDatasetSpecUpsertInput {
                id: id_opt,
                project_id,
                name,
                role,
                source_provenance,
                schema,
                schema_json: None,
                split_strategy,
                split_strategy_json: None,
                leakage_checks,
                leakage_checks_json: None,
                bias_notes,
                quality_rubric,
                sample_size_target,
                license,
                status,
            },
        )?;

        Ok(ToolOutput::ok(
            format!(
                "Saved dataset spec '{}' (id={}, role={}, status={}).",
                saved.name,
                saved.id,
                saved.role.as_str(),
                saved.status.as_str()
            ),
            Some(json!({
                "applied": true,
                "frozen": false,
                "spec": saved,
            })),
        ))
    }
}

pub struct ListExperimentPlansTool;

#[async_trait]
impl AgentTool for ListExperimentPlansTool {
    fn name(&self) -> &'static str {
        "list_experiment_plans"
    }

    fn description(&self) -> &'static str {
        "List all experiment plans and empirical analyses registered in research_experiment_plan for the active research project."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "projectId": {
                    "type": "string",
                    "description": "Optional research project ID (defaults to active scope)."
                },
                "status": {
                    "type": "string",
                    "enum": ["planned", "running", "analyzed", "verified"],
                    "description": "Optional experiment plan status filter."
                }
            }
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::ReadOnly
    }

    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> AppResult<ToolOutput> {
        let project_id = resolve_project_id(ctx, &args)?;
        let status_filter = opt_str(&args, &["status"]).map(str::to_ascii_lowercase);

        let mut plans = {
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            list_experiment_plans(&conn, &project_id)?
        };

        if let Some(ref sf) = status_filter {
            plans.retain(|p| p.status.as_str() == sf);
        }

        if plans.is_empty() {
            return Ok(ToolOutput::ok(
                format!("No experiment plans registered yet for project '{project_id}'."),
                Some(json!({ "count": 0, "plans": [] })),
            ));
        }

        let lines: Vec<String> = plans
            .iter()
            .map(|p| {
                format!(
                    "- [{} | status={}] {} (hypothesis: {}, boundFacts: [{}])\n  baselines={}\n  ablations={}\n  metrics={}\n  stats={}",
                    p.id,
                    p.status.as_str(),
                    p.title,
                    p.hypothesis_ref.as_deref().unwrap_or("-"),
                    p.bound_fact_codes.join(", "),
                    p.baselines_json,
                    p.ablations_json,
                    p.metrics_json,
                    p.statistical_tests_json,
                )
            })
            .collect();

        Ok(ToolOutput::ok(
            lines.join("\n"),
            Some(json!({
                "count": plans.len(),
                "plans": plans,
            })),
        ))
    }
}

pub struct UpsertExperimentPlanTool;

#[async_trait]
impl AgentTool for UpsertExperimentPlanTool {
    fn name(&self) -> &'static str {
        "upsert_experiment_plan"
    }

    fn description(&self) -> &'static str {
        "Create or update an experiment matrix & empirical analysis record in research_experiment_plan. Every factCode in boundFactCodes is deterministically verified against the project's result_fact ledger."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "projectId": {
                    "type": "string",
                    "description": "Optional research project ID (defaults to active scope)."
                },
                "id": {
                    "type": "string",
                    "description": "Optional existing experiment plan ID."
                },
                "title": {
                    "type": "string",
                    "description": "Experiment plan or matrix title."
                },
                "hypothesisRef": {
                    "type": "string",
                    "description": "Target charter hypothesis identifier or statement."
                },
                "baselines": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Compute-fair baseline systems compared."
                },
                "ablations": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Component-isolation ablation variants."
                },
                "metrics": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Primary and secondary evaluation metrics."
                },
                "statisticalTests": {
                    "type": "object",
                    "description": "Multi-seed count, confidence interval, and significance test specification."
                },
                "boundFactCodes": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Verified result_fact codes (e.g. ['N001', 'N002']) bound to this analysis. Must exist in result_fact."
                },
                "interpretationMd": {
                    "type": "string",
                    "description": "Grounded markdown interpretation referencing {{fact:N###}} or [Pending Run]."
                },
                "anomalyNotes": {
                    "type": "string",
                    "description": "Failure-mode, negative-result, or outlier attribution."
                },
                "status": {
                    "type": "string",
                    "enum": ["planned", "running", "analyzed", "verified"],
                    "description": "Experiment lifecycle status."
                }
            },
            "required": ["title"]
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::MutateState
    }

    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> AppResult<ToolOutput> {
        let project_id = resolve_project_id(ctx, &args)?;
        let title = opt_str(&args, &["title"])
            .ok_or_else(|| {
                AppError::invalid_input("upsert_experiment_plan requires non-empty 'title'")
            })?
            .to_string();
        let id_opt = opt_str(&args, &["id"]).map(ToOwned::to_owned);
        let hypothesis_ref =
            opt_str(&args, &["hypothesisRef", "hypothesis_ref"]).map(ToOwned::to_owned);
        let interpretation_md =
            opt_str(&args, &["interpretationMd", "interpretation_md"]).map(ToOwned::to_owned);
        let anomaly_notes =
            opt_str(&args, &["anomalyNotes", "anomaly_notes"]).map(ToOwned::to_owned);
        let status = match opt_str(&args, &["status"]) {
            Some(s) => Some(ExperimentPlanStatus::from_db(s)?),
            None => None,
        };

        let baselines =
            parse_optional_json_or_string_list(&args, &["baselines", "baselinesJson", "baselines_json"])?;
        let ablations =
            parse_optional_json_or_string_list(&args, &["ablations", "ablationsJson", "ablations_json"])?;
        let metrics =
            parse_optional_json_or_string_list(&args, &["metrics", "metricsJson", "metrics_json"])?;
        let statistical_tests = parse_optional_json_value(
            &args,
            &[
                "statisticalTests",
                "statistical_tests",
                "statisticalTestsJson",
                "statistical_tests_json",
            ],
        )?;

        let bound_fact_codes: Option<Vec<String>> = args
            .get("boundFactCodes")
            .or_else(|| args.get("bound_fact_codes"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .collect()
            });

        let saved = {
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            upsert_experiment_plan(
                &conn,
                ResearchExperimentPlanUpsertInput {
                    id: id_opt,
                    project_id,
                    title,
                    hypothesis_ref,
                    baselines,
                    baselines_json: None,
                    ablations,
                    ablations_json: None,
                    metrics,
                    metrics_json: None,
                    statistical_tests,
                    statistical_tests_json: None,
                    bound_fact_codes,
                    bound_fact_codes_json: None,
                    interpretation_md,
                    anomaly_notes,
                    status,
                },
            )?
        };

        Ok(ToolOutput::ok(
            format!(
                "Saved experiment plan '{}' (id={}, status={}, boundFacts={}).",
                saved.title,
                saved.id,
                saved.status.as_str(),
                saved.bound_fact_codes.len()
            ),
            Some(json!({ "plan": saved })),
        ))
    }
}

// ============================================================================
// Registry Builder Extension (Core + Research Tools; ZERO prose-write tools)
// ============================================================================

pub fn register_research_tools(reg: &mut ToolRegistry, endpoints: ProviderEndpoints) {
    reg.register(Arc::new(SearchAcademicProvidersTool::with_endpoints(
        endpoints.clone(),
    )));
    reg.register(Arc::new(FetchCitationNeighborsTool::with_endpoints(
        endpoints.clone(),
    )));
    reg.register(Arc::new(ReadPaperSummaryTool));
    reg.register(Arc::new(RecordScreeningCandidateTool));
    reg.register(Arc::new(RunManuscriptLintersTool));
    reg.register(Arc::new(LookupResultFactsTool));
    reg.register(Arc::new(VerifyDoiMetadataTool::with_endpoints(endpoints)));
    reg.register(Arc::new(RecordClaimAuditTool));
    reg.register(Arc::new(ProposeSectionDraftTool));
    reg.register(Arc::new(ProposeCharterPatchTool));
    reg.register(Arc::new(ListDatasetSpecsTool));
    reg.register(Arc::new(UpsertDatasetSpecTool));
    reg.register(Arc::new(ListExperimentPlansTool));
    reg.register(Arc::new(UpsertExperimentPlanTool));
}

static DEFAULT_RESEARCH_TOOLS_REGISTRY: OnceLock<ToolRegistry> = OnceLock::new();

pub fn with_research_tools() -> ToolRegistry {
    DEFAULT_RESEARCH_TOOLS_REGISTRY
        .get_or_init(|| with_research_tools_and_endpoints(ProviderEndpoints::default()))
        .clone()
}

pub fn with_research_tools_and_endpoints(endpoints: ProviderEndpoints) -> ToolRegistry {
    let mut reg = ToolRegistry::with_core_tools();
    register_research_tools(&mut reg, endpoints);
    reg
}

impl ToolRegistry {
    pub fn with_research_tools() -> Self {
        with_research_tools()
    }

    pub fn with_research_tools_and_endpoints(endpoints: ProviderEndpoints) -> Self {
        with_research_tools_and_endpoints(endpoints)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use serde_json::json;
    use tempfile::tempdir;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::agents::{AgentRegistry, is_prose_write_tool};
    use crate::db::open_memory;
    use crate::llm::ToolCall;
    use crate::llm::gateway::LlmGateway;
    use crate::research::library::{
        research_note_upsert, research_paper_create, research_project_upsert,
    };
    use crate::research::types::{PaperCreateInput, PaperNoteKind, PaperNoteUpsertInput, ResearchProjectInput};
    use crate::research::workbench::{
        ManuscriptSectionUpsertInput, ResultFactUpsertInput, list_claim_audits,
        upsert_manuscript_section, upsert_result_fact,
    };
    use crate::secrets::MemoryStore;
    use crate::sidecar::SidecarManager;
    use crate::state::AppState;

    fn test_state() -> (Arc<AppState>, tempfile::TempDir) {
        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let http = reqwest::Client::new();
        let llm = Arc::new(LlmGateway::new(http.clone()));
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http,
            llm,
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
        });
        (state, dir)
    }

    fn seed_project(state: &Arc<AppState>, title: &str) -> String {
        let conn = state.db.lock().unwrap();
        research_project_upsert(
            &conn,
            ResearchProjectInput {
                title: title.to_string(),
                ..Default::default()
            },
        )
        .unwrap()
        .id
    }

    fn project_ctx(state: &Arc<AppState>, project_id: &str, agent_id: &str) -> ToolContext {
        ToolContext {
            state: Arc::clone(state),
            scope_kind: "research_project".to_string(),
            scope_id: project_id.to_string(),
            session_id: None,
            task_id: None,
            agent_id: agent_id.to_string(),
        }
    }

    #[test]
    fn registry_covers_all_research_agent_manifest_tools_with_zero_prose_writers() {
        let reg = ToolRegistry::with_research_tools();
        let agents = AgentRegistry::builtin();

        for name in reg.registered_names() {
            if name != "propose_section_draft" {
                assert!(
                    !is_prose_write_tool(&name),
                    "Research tool registry must contain ZERO direct prose-write tools beyond gated propose_section_draft (found {name})"
                );
            }
        }
        let auditor = agents.get("claim-citation-auditor").unwrap();
        for tool in &auditor.allowed_tools {
            assert!(
                !is_prose_write_tool(tool),
                "claim-citation-auditor must hold ZERO prose-write tools (found {tool})"
            );
        }

        for agent_id in [
            "literature-scout",
            "claim-citation-auditor",
            "manuscript-drafter",
            "research-design-advisor",
        ] {
            let manifest = agents.get(agent_id).unwrap();
            let defs = reg.tool_defs_for_allowlist(&manifest.allowed_tools);
            assert_eq!(
                defs.len(),
                manifest.allowed_tools.len(),
                "Every allowed_tool for '{agent_id}' must be registered in ToolRegistry::with_research_tools()"
            );
        }
    }

    #[tokio::test]
    async fn search_academic_providers_and_verify_doi_work_via_wiremock_and_offline_fallback() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/works"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "results": [
                    {
                        "id": "https://openalex.org/W123456",
                        "title": "FlashAttention-3: Fast and Accurate Attention",
                        "publication_year": 2024,
                        "doi": "https://doi.org/10.48550/arxiv.2407.08608",
                        "cited_by_count": 420,
                        "authorships": [
                            { "author": { "display_name": "Jay Shah" } },
                            { "author": { "display_name": "Tri Dao" } }
                        ],
                        "primary_location": {
                            "source": { "display_name": "NeurIPS" }
                        }
                    },
                    {
                        "id": "https://openalex.org/W999999",
                        "title": "Ancient Attention Survey",
                        "publication_year": 2018,
                        "cited_by_count": 12
                    }
                ]
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/crossref/10.1000/retracted.1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "message": {
                    "DOI": "10.1000/retracted.1",
                    "title": ["Retracted: Fake Benchmark Gains"],
                    "issued": { "date-parts": [[2023]] },
                    "container-title": ["ICML"],
                    "author": [{ "given": "Jane", "family": "Doe" }],
                    "update-to": [{ "type": "retraction", "label": "Retraction" }]
                }
            })))
            .mount(&server)
            .await;

        let endpoints = ProviderEndpoints {
            arxiv_base_url: format!("{}/arxiv", server.uri()),
            openalex_base_url: format!("{}/works", server.uri()),
            s2_base_url: format!("{}/s2", server.uri()),
            crossref_base_url: format!("{}/crossref", server.uri()),
            max_retry_wait_ms: 10,
        };
        let reg = ToolRegistry::with_research_tools_and_endpoints(endpoints);
        let (state, _dir) = test_state();
        let project_id = seed_project(&state, "Attention Study");

        // 1. Search with yearFrom=2023
        let ctx = project_ctx(&state, &project_id, "literature-scout");
        let call = ToolCall {
            id: "c1".to_string(),
            name: "search_academic_providers".to_string(),
            arguments_json: json!({
                "query": "FlashAttention",
                "providers": ["openalex"],
                "yearFrom": 2023,
                "limit": 5
            })
            .to_string(),
        };
        let out = reg
            .dispatch_allowed(&["search_academic_providers".to_string()], &call, &ctx)
            .await
            .unwrap();
        assert!(!out.is_error);
        let hits = out.structured.unwrap()["hits"].as_array().unwrap().clone();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["year"], 2024);
        assert_eq!(hits[0]["title"], "FlashAttention-3: Fast and Accurate Attention");

        // 2. Verify retracted DOI with mismatch check
        let auditor_ctx = project_ctx(&state, &project_id, "claim-citation-auditor");
        let verify_call = ToolCall {
            id: "c2".to_string(),
            name: "verify_doi_metadata".to_string(),
            arguments_json: json!({
                "identifier": "10.1000/retracted.1",
                "expectedYear": 2024
            })
            .to_string(),
        };
        let verify_out = reg
            .dispatch_allowed(&["verify_doi_metadata".to_string()], &verify_call, &auditor_ctx)
            .await
            .unwrap();
        let verify_val = verify_out.structured.unwrap();
        assert_eq!(verify_val["verified"], true);
        assert_eq!(verify_val["retractionHint"], true);
        assert!(
            verify_val["mismatches"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m.as_str().unwrap().contains("year_mismatch"))
        );

        // 3. Offline/missing DOI falls back cleanly without failing tool execution
        let offline_call = ToolCall {
            id: "c3".to_string(),
            name: "verify_doi_metadata".to_string(),
            arguments_json: json!({ "identifier": "10.9999/nonexistent.404" }).to_string(),
        };
        let offline_out = reg
            .dispatch_allowed(
                &["verify_doi_metadata".to_string()],
                &offline_call,
                &auditor_ctx,
            )
            .await
            .unwrap();
        assert!(!offline_out.is_error);
        assert_eq!(offline_out.structured.unwrap()["verified"], false);
    }

    #[tokio::test]
    async fn screening_paper_summary_linters_facts_and_claim_audit_tools_enforce_schemas_and_rbac() {
        let (state, _dir) = test_state();
        let project_id = seed_project(&state, "Transformer Efficiency");
        let (paper_id, section_id) = {
            let conn = state.db.lock().unwrap();
            let paper = research_paper_create(
                &conn,
                PaperCreateInput {
                    project_id: Some(project_id.clone()),
                    title: "Sparse Flash Kernels".to_string(),
                    authors: Some(vec!["Alice Lin".to_string()]),
                    abstract_text: Some("We accelerate sparse attention by 2.4x.".to_string()),
                    year: Some(2025),
                    venue: Some("NeurIPS".to_string()),
                    doi: Some("10.1000/sparse.2025".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
            conn.execute(
                "UPDATE paper SET tldr_json = ?1, repro_checklist_json = ?2 WHERE id = ?3",
                params![
                    r#"{"problem":"Attention O(N^2)","method":"Block sparse"}"#,
                    r#"[{"item":"Code released","status":"yes"}]"#,
                    &paper.id
                ],
            )
            .unwrap();
            research_note_upsert(
                &conn,
                PaperNoteUpsertInput {
                    id: None,
                    paper_id: paper.id.clone(),
                    note_kind: Some(PaperNoteKind::Method),
                    page_number: Some(3),
                    quote_text: None,
                    content_md: "Uses fused SRAM tiling.".to_string(),
                },
            )
            .unwrap();
            upsert_result_fact(
                &conn,
                ResultFactUpsertInput {
                    project_id: project_id.clone(),
                    fact_code: Some("N001".to_string()),
                    metric: "Top-1 Accuracy".to_string(),
                    value: "94.2".to_string(),
                    uncertainty: Some("±0.3".to_string()),
                    unit: Some("%".to_string()),
                    condition: Some("ImageNet-1K".to_string()),
                    status: Some(ResultFactStatus::Observed),
                    ..Default::default()
                },
            )
            .unwrap();
            let sec = upsert_manuscript_section(
                &conn,
                ManuscriptSectionUpsertInput {
                    project_id: project_id.clone(),
                    slug: "experiments".to_string(),
                    title: "Experiments".to_string(),
                    draft_md: Some(
                        "Our model achieves {{fact:N001}} accuracy and 88.5% on unseen data [[cite:missing_ck|p.2]]."
                            .to_string(),
                    ),
                    ..Default::default()
                },
            )
            .unwrap();
            (paper.id, sec.id)
        };

        let reg = ToolRegistry::with_research_tools();
        let scout_ctx = project_ctx(&state, &project_id, "literature-scout");
        let auditor_ctx = project_ctx(&state, &project_id, "claim-citation-auditor");
        let agents = AgentRegistry::builtin();
        let scout_allowed = &agents.get("literature-scout").unwrap().allowed_tools;
        let auditor_allowed = &agents.get("claim-citation-auditor").unwrap().allowed_tools;

        // read_paper_summary loads tldr, repro checklist, and paper_note
        let summary_out = reg
            .dispatch_allowed(
                scout_allowed,
                &ToolCall {
                    id: "s1".to_string(),
                    name: "read_paper_summary".to_string(),
                    arguments_json: json!({ "paperId": paper_id }).to_string(),
                },
                &scout_ctx,
            )
            .await
            .unwrap();
        let sval = summary_out.structured.unwrap();
        assert_eq!(sval["paper"]["tldr"]["method"], "Block sparse");
        assert_eq!(sval["notes"].as_array().unwrap().len(), 1);

        // record_screening_candidate upserts ta_in with decided_by='agent' and rejects ft_in
        let rec_out = reg
            .dispatch_allowed(
                scout_allowed,
                &ToolCall {
                    id: "s2".to_string(),
                    name: "record_screening_candidate".to_string(),
                    arguments_json: json!({
                        "externalId": "doi:10.1000/sparse.2025",
                        "title": "Sparse Flash Kernels",
                        "year": 2025,
                        "stage": "ta_in",
                        "queryProvenance": "query:sparse attention",
                        "reason": "Matches efficiency RQ"
                    })
                    .to_string(),
                },
                &scout_ctx,
            )
            .await
            .unwrap();
        assert_eq!(rec_out.structured.unwrap()["decidedBy"], "agent");

        let bad_stage = reg
            .dispatch_allowed(
                scout_allowed,
                &ToolCall {
                    id: "s3".to_string(),
                    name: "record_screening_candidate".to_string(),
                    arguments_json: json!({
                        "title": "Should Fail",
                        "stage": "ft_in"
                    })
                    .to_string(),
                },
                &scout_ctx,
            )
            .await
            .unwrap_err();
        assert_eq!(bad_stage.code, "invalid_input");

        // Auditor runs run_manuscript_linters & lookup_result_facts & record_claim_audit
        let lint_out = reg
            .dispatch_allowed(
                auditor_allowed,
                &ToolCall {
                    id: "a1".to_string(),
                    name: "run_manuscript_linters".to_string(),
                    arguments_json: "{}".to_string(),
                },
                &auditor_ctx,
            )
            .await
            .unwrap();
        assert!(lint_out.structured.unwrap()["errorCount"].as_u64().unwrap() >= 1);

        let facts_out = reg
            .dispatch_allowed(
                auditor_allowed,
                &ToolCall {
                    id: "a2".to_string(),
                    name: "lookup_result_facts".to_string(),
                    arguments_json: json!({ "factCodes": ["N001"] }).to_string(),
                },
                &auditor_ctx,
            )
            .await
            .unwrap();
        assert_eq!(facts_out.structured.unwrap()["count"], 1);

        let audit_out = reg
            .dispatch_allowed(
                auditor_allowed,
                &ToolCall {
                    id: "a3".to_string(),
                    name: "record_claim_audit".to_string(),
                    arguments_json: json!({
                        "sectionId": section_id,
                        "claimCode": "C1",
                        "claimText": "Our model achieves 94.2% accuracy.",
                        "auditStatus": "supported",
                        "evidenceLinks": ["fact:N001"],
                        "auditorNote": "Matches N001 exactly."
                    })
                    .to_string(),
                },
                &auditor_ctx,
            )
            .await
            .unwrap();
        assert_eq!(audit_out.structured.unwrap()["auditStatus"], "supported");

        // Invalid audit_status rejected strictly
        let bad_audit = reg
            .dispatch_allowed(
                auditor_allowed,
                &ToolCall {
                    id: "a4".to_string(),
                    name: "record_claim_audit".to_string(),
                    arguments_json: json!({
                        "claimCode": "C2",
                        "claimText": "Bogus",
                        "auditStatus": "totally_fine"
                    })
                    .to_string(),
                },
                &auditor_ctx,
            )
            .await
            .unwrap_err();
        assert_eq!(bad_audit.code, "invalid_input");

        // RBAC denial: auditor cannot invoke record_screening_candidate or any prose-write tool
        let denied = reg
            .dispatch_allowed(
                auditor_allowed,
                &ToolCall {
                    id: "a5".to_string(),
                    name: "record_screening_candidate".to_string(),
                    arguments_json: json!({ "title": "Sneaky" }).to_string(),
                },
                &auditor_ctx,
            )
            .await
            .unwrap_err();
        assert_eq!(denied.code, "tool_access_denied");

        let denied_write = reg
            .dispatch_allowed(
                auditor_allowed,
                &ToolCall {
                    id: "a6".to_string(),
                    name: "write_manuscript_section".to_string(),
                    arguments_json: "{}".to_string(),
                },
                &auditor_ctx,
            )
            .await
            .unwrap_err();
        assert_eq!(denied_write.code, "tool_access_denied");

        let conn = state.db.lock().unwrap();
        let stored_audits = list_claim_audits(&conn, &project_id, None).unwrap();
        assert_eq!(stored_audits.len(), 1);
    }

    #[tokio::test]
    async fn propose_section_draft_resets_claims_to_unverified_and_blocks_self_approval() {
        let (state, _dir) = test_state();
        let (project_id, section_id) = {
            let conn = state.db.lock().unwrap();
            let p = research_project_upsert(
                &conn,
                ResearchProjectInput {
                    title: "Draft Tool Test".to_string(),
                    ..Default::default()
                },
            )
            .unwrap();
            let sec = upsert_manuscript_section(
                &conn,
                ManuscriptSectionUpsertInput {
                    project_id: p.id.clone(),
                    slug: "method".to_string(),
                    title: "Method".to_string(),
                    draft_md: Some("[claim:C1] Old supported claim.".to_string()),
                    status: Some(ManuscriptSectionStatus::Audited),
                    ..Default::default()
                },
            )
            .unwrap();
            upsert_claim_audit(
                &conn,
                ClaimAuditUpsertInput {
                    id: None,
                    project_id: p.id.clone(),
                    section_id: Some(sec.id.clone()),
                    claim_code: "C1".to_string(),
                    claim_text: "Old supported claim.".to_string(),
                    claim_hash: None,
                    evidence_links: Some(json!(["fact:N001"])),
                    audit_status: Some(ClaimAuditStatus::Supported),
                    auditor_note: Some("Previously approved".to_string()),
                    review_items: None,
                },
            )
            .unwrap();
            (p.id, sec.id)
        };

        let reg = ToolRegistry::with_research_tools();
        let agents = AgentRegistry::builtin();
        let drafter_allowed = &agents.get("manuscript-drafter").unwrap().allowed_tools;
        let auditor_allowed = &agents.get("claim-citation-auditor").unwrap().allowed_tools;

        let drafter_ctx = project_ctx(&state, &project_id, "manuscript-drafter");
        let auditor_ctx = project_ctx(&state, &project_id, "claim-citation-auditor");

        // Drafter persists new draft -> version increments, status resets to draft, C1 & C2 set strictly to unverified!
        let out = reg
            .dispatch_allowed(
                drafter_allowed,
                &ToolCall {
                    id: "d1".to_string(),
                    name: "propose_section_draft".to_string(),
                    arguments_json: json!({
                        "sectionId": section_id,
                        "draftMd": "[claim:C1] Updated method reaches {{fact:N001}} accuracy.\n[claim:C2] Latency drops by {{fact:N002}}.",
                        "glossary": { "SFA": "Sparse Flash Attention" }
                    })
                    .to_string(),
                },
                &drafter_ctx,
            )
            .await
            .unwrap();
        let payload = out.structured.unwrap();
        assert_eq!(payload["section"]["version"], 2);
        assert_eq!(payload["section"]["status"], "draft");
        assert_eq!(payload["resetClaimCount"], 2);

        // Drafter is physically denied record_claim_audit (cannot self-approve!)
        let denied_self_audit = reg
            .dispatch_allowed(
                drafter_allowed,
                &ToolCall {
                    id: "d2".to_string(),
                    name: "record_claim_audit".to_string(),
                    arguments_json: json!({
                        "claimCode": "C1",
                        "claimText": "Updated method",
                        "auditStatus": "supported"
                    })
                    .to_string(),
                },
                &drafter_ctx,
            )
            .await
            .unwrap_err();
        assert_eq!(denied_self_audit.code, "tool_access_denied");

        // Auditor is physically denied propose_section_draft
        let denied_auditor_draft = reg
            .dispatch_allowed(
                auditor_allowed,
                &ToolCall {
                    id: "a_deny".to_string(),
                    name: "propose_section_draft".to_string(),
                    arguments_json: json!({
                        "sectionId": section_id,
                        "draftMd": "Unauthorized edit"
                    })
                    .to_string(),
                },
                &auditor_ctx,
            )
            .await
            .unwrap_err();
        assert_eq!(denied_auditor_draft.code, "tool_access_denied");

        let conn = state.db.lock().unwrap();
        let audits = list_claim_audits(&conn, &project_id, Some(&section_id)).unwrap();
        assert_eq!(audits.len(), 2);
        assert!(audits.iter().all(|a| a.audit_status == ClaimAuditStatus::Unverified));
        assert!(audits.iter().all(|a| a.auditor_note.is_none()));
    }

    #[tokio::test]
    async fn propose_charter_patch_updates_draft_and_hard_blocks_locked_charter() {
        let (state, _dir) = test_state();
        let project_id = {
            let conn = state.db.lock().unwrap();
            let p = research_project_upsert(
                &conn,
                ResearchProjectInput {
                    title: "Charter Patch Test".to_string(),
                    ..Default::default()
                },
            )
            .unwrap();
            upsert_charter(
                &conn,
                ResearchCharterUpsertInput {
                    project_id: p.id.clone(),
                    rq: Some("Broad initial RQ".to_string()),
                    protocol: Some(json!({ "datasets": ["LongBench"] })),
                    status: Some(CharterStatus::Draft),
                    ..Default::default()
                },
            )
            .unwrap();
            p.id
        };

        let reg = ToolRegistry::with_research_tools();
        let agents = AgentRegistry::builtin();
        let advisor_allowed = &agents.get("research-design-advisor").unwrap().allowed_tools;
        let ctx = project_ctx(&state, &project_id, "research-design-advisor");

        // 1. Draft charter accepts structured patch & merges protocol keys
        let out_draft = reg
            .dispatch_allowed(
                advisor_allowed,
                &ToolCall {
                    id: "cp_1".to_string(),
                    name: "propose_charter_patch".to_string(),
                    arguments_json: json!({
                        "rq": "Does sparse routing cut prefill latency by >30% at 128k context?",
                        "subQuestions": ["What is accuracy retention on Needle-in-a-Haystack?"],
                        "scopeOut": "Training from scratch",
                        "hypotheses": [{"id": "H1", "statement": ">=30% latency reduction"}],
                        "protocol": {"ablations": ["dense-baseline", "random-routing"]}
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        let body1 = out_draft.structured.unwrap();
        assert_eq!(body1["applied"], true);
        assert_eq!(body1["locked"], false);

        {
            let conn = state.db.lock().unwrap();
            let c = get_charter(&conn, &project_id).unwrap().unwrap();
            assert_eq!(
                c.rq.as_deref(),
                Some("Does sparse routing cut prefill latency by >30% at 128k context?")
            );
            assert_eq!(c.protocol["datasets"], json!(["LongBench"]));
            assert_eq!(
                c.protocol["ablations"],
                json!(["dense-baseline", "random-routing"])
            );

            // Lock the charter!
            upsert_charter(
                &conn,
                ResearchCharterUpsertInput {
                    project_id: project_id.clone(),
                    status: Some(CharterStatus::Locked),
                    ..Default::default()
                },
            )
            .unwrap();
        }

        // 2. Locked charter physically refuses mutation (`charter_locked`) and returns non-mutating recommendation only!
        let out_locked = reg
            .dispatch_allowed(
                advisor_allowed,
                &ToolCall {
                    id: "cp_2".to_string(),
                    name: "propose_charter_patch".to_string(),
                    arguments_json: json!({
                        "rq": "OVERWRITTEN RQ THAT MUST NOT PERSIST",
                        "protocol": { "seeds": [42, 43, 44] },
                        "rationale": "Recommend 3 seeds for statistical significance"
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert!(out_locked.content.contains("charter_locked"));
        let body2 = out_locked.structured.unwrap();
        assert_eq!(body2["applied"], false);
        assert_eq!(body2["locked"], true);
        assert_eq!(body2["code"], "charter_locked");
        assert_eq!(body2["recommendationOnly"], true);
        assert_eq!(
            body2["proposedPatch"]["rq"],
            "OVERWRITTEN RQ THAT MUST NOT PERSIST"
        );

        // Verify DB remained 100% untouched!
        let conn = state.db.lock().unwrap();
        let c_after = get_charter(&conn, &project_id).unwrap().unwrap();
        assert_eq!(c_after.status, CharterStatus::Locked);
        assert_eq!(
            c_after.rq.as_deref(),
            Some("Does sparse routing cut prefill latency by >30% at 128k context?")
        );
        assert!(c_after.protocol.get("seeds").is_none());
    }

    #[test]
    fn parse_provider_id_and_schema_expose_p2_providers() {
        assert_eq!(parse_provider_id("dblp"), Some(AcademicProviderId::Dblp));
        assert_eq!(parse_provider_id("DBLP"), Some(AcademicProviderId::Dblp));
        assert_eq!(parse_provider_id("pubmed"), Some(AcademicProviderId::Pubmed));
        assert_eq!(parse_provider_id("biorxiv"), Some(AcademicProviderId::Biorxiv));
        assert_eq!(parse_provider_id("medrxiv"), Some(AcademicProviderId::Biorxiv));

        let tool = SearchAcademicProvidersTool::new();
        let schema = tool.parameters_schema();
        let enums: Vec<&str> = schema["properties"]["providers"]["items"]["enum"]
            .as_array()
            .expect("providers enum array")
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        for expected in ["dblp", "pubmed", "biorxiv"] {
            assert!(
                enums.contains(&expected),
                "expected '{expected}' in search_academic_providers schema enum"
            );
        }
    }

    #[tokio::test]
    async fn r2_07_record_claim_audit_and_propose_section_draft_isolate_sections_and_purge_stale_claims() {
        let (state, _dir) = test_state();
        let (project_id, sec_a_id, sec_b_id) = {
            let conn = state.db.lock().unwrap();
            let p = research_project_upsert(
                &conn,
                ResearchProjectInput {
                    title: "Section Isolation & Purge".to_string(),
                    ..Default::default()
                },
            )
            .unwrap();
            let sa = upsert_manuscript_section(
                &conn,
                ManuscriptSectionUpsertInput {
                    project_id: p.id.clone(),
                    ord: Some(0),
                    slug: "intro".to_string(),
                    title: "Intro".to_string(),
                    draft_md: Some("[claim:C1] Shared claim text.\n[claim:C2] Obsolete second claim.".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
            let sb = upsert_manuscript_section(
                &conn,
                ManuscriptSectionUpsertInput {
                    project_id: p.id.clone(),
                    ord: Some(1),
                    slug: "method".to_string(),
                    title: "Method".to_string(),
                    draft_md: Some("[claim:C1] Shared claim text.".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
            (p.id, sa.id, sb.id)
        };

        let reg = ToolRegistry::with_research_tools();
        let agents = AgentRegistry::builtin();
        let auditor_allowed = &agents.get("claim-citation-auditor").unwrap().allowed_tools;
        let drafter_allowed = &agents.get("manuscript-drafter").unwrap().allowed_tools;
        let auditor_ctx = project_ctx(&state, &project_id, "claim-citation-auditor");
        let drafter_ctx = project_ctx(&state, &project_id, "manuscript-drafter");

        let shared_hash = sha256_hex("Shared claim text.".as_bytes());

        // Record identical claim_hash in sec_a and sec_b -> must create TWO separate rows!
        for (cid, sid, status) in [
            ("r_a", &sec_a_id, "supported"),
            ("r_b", &sec_b_id, "overclaimed"),
        ] {
            reg.dispatch_allowed(
                auditor_allowed,
                &ToolCall {
                    id: cid.to_string(),
                    name: "record_claim_audit".to_string(),
                    arguments_json: json!({
                        "sectionId": sid,
                        "claimCode": "C1",
                        "claimText": "Shared claim text.",
                        "claimHash": shared_hash,
                        "auditStatus": status,
                    })
                    .to_string(),
                },
                &auditor_ctx,
            )
            .await
            .unwrap();
        }
        // Also record C2 in sec_a so we can verify stale purge on redraft
        reg.dispatch_allowed(
            auditor_allowed,
            &ToolCall {
                id: "r_a2".to_string(),
                name: "record_claim_audit".to_string(),
                arguments_json: json!({
                    "sectionId": sec_a_id,
                    "claimCode": "C2",
                    "claimText": "Obsolete second claim.",
                    "auditStatus": "supported",
                })
                .to_string(),
            },
            &auditor_ctx,
        )
        .await
        .unwrap();

        {
            let conn = state.db.lock().unwrap();
            let a_audits = list_claim_audits(&conn, &project_id, Some(&sec_a_id)).unwrap();
            let b_audits = list_claim_audits(&conn, &project_id, Some(&sec_b_id)).unwrap();
            assert_eq!(a_audits.len(), 2);
            assert_eq!(b_audits.len(), 1);
            assert_eq!(b_audits[0].audit_status, ClaimAuditStatus::Overclaimed);
        }

        // Redraft sec_a keeping only C1 -> C1 resets to unverified, C2 is purged, sec_b remains untouched!
        reg.dispatch_allowed(
            drafter_allowed,
            &ToolCall {
                id: "d_redraft".to_string(),
                name: "propose_section_draft".to_string(),
                arguments_json: json!({
                    "sectionId": sec_a_id,
                    "draftMd": "[claim:C1] Shared claim text."
                })
                .to_string(),
            },
            &drafter_ctx,
        )
        .await
        .unwrap();

        let conn = state.db.lock().unwrap();
        let a_after = list_claim_audits(&conn, &project_id, Some(&sec_a_id)).unwrap();
        let b_after = list_claim_audits(&conn, &project_id, Some(&sec_b_id)).unwrap();
        assert_eq!(a_after.len(), 1);
        assert_eq!(a_after[0].claim_code, "C1");
        assert_eq!(a_after[0].audit_status, ClaimAuditStatus::Unverified);
        assert_eq!(b_after.len(), 1);
        assert_eq!(b_after[0].audit_status, ClaimAuditStatus::Overclaimed);
    }

    #[tokio::test]
    async fn r2_09_read_paper_summary_matches_external_id_case_insensitively() {
        let (state, _dir) = test_state();
        let project_id = seed_project(&state, "Case Insensitive Screening");
        {
            let conn = state.db.lock().unwrap();
            upsert_screening(
                &conn,
                ResearchScreeningUpsertInput {
                    id: None,
                    project_id: project_id.clone(),
                    paper_id: None,
                    external_id: Some("DOI:10.48550/ArXiv.2407.08608".to_string()),
                    title: "FlashAttention-3 Case Study".to_string(),
                    authors: Some(vec!["Jay Shah".to_string()]),
                    year: Some(2024),
                    venue: Some("NeurIPS".to_string()),
                    query_provenance: Some("openalex:fa3".to_string()),
                    stage: Some(ScreeningStage::Candidate),
                    reason: None,
                    decided_by: Some("agent".to_string()),
                },
            )
            .unwrap();
        }

        let reg = ToolRegistry::with_research_tools();
        let agents = AgentRegistry::builtin();
        let scout_allowed = &agents
            .get("literature-scout")
            .unwrap()
            .allowed_tools;
        let ctx = project_ctx(&state, &project_id, "literature-scout");

        let out = reg
            .dispatch_allowed(
                scout_allowed,
                &ToolCall {
                    id: "rps_case".to_string(),
                    name: "read_paper_summary".to_string(),
                    arguments_json: json!({
                        "externalId": "doi:10.48550/arxiv.2407.08608"
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        let val = out.structured.unwrap();
        assert_eq!(val["source"], "screening_candidate");
        assert_eq!(val["screening"]["title"], "FlashAttention-3 Case Study");
    }

    #[tokio::test]
    async fn r2_10_propose_section_draft_rejects_locked_section() {
        let (state, _dir) = test_state();
        let (project_id, locked_id) = {
            let conn = state.db.lock().unwrap();
            let p = research_project_upsert(
                &conn,
                ResearchProjectInput {
                    title: "Locked Draft Guard".to_string(),
                    ..Default::default()
                },
            )
            .unwrap();
            let sec = upsert_manuscript_section(
                &conn,
                ManuscriptSectionUpsertInput {
                    project_id: p.id.clone(),
                    ord: Some(0),
                    slug: "intro".to_string(),
                    title: "Intro".to_string(),
                    draft_md: Some("Locked immutable prose.".to_string()),
                    status: Some(ManuscriptSectionStatus::Locked),
                    ..Default::default()
                },
            )
            .unwrap();
            (p.id, sec.id)
        };

        let reg = ToolRegistry::with_research_tools();
        let agents = AgentRegistry::builtin();
        let drafter_allowed = &agents
            .get("manuscript-drafter")
            .unwrap()
            .allowed_tools;
        let ctx = project_ctx(&state, &project_id, "manuscript-drafter");

        let err = reg
            .dispatch_allowed(
                drafter_allowed,
                &ToolCall {
                    id: "d_lock".to_string(),
                    name: "propose_section_draft".to_string(),
                    arguments_json: json!({
                        "sectionId": locked_id,
                        "draftMd": "Attempted overwrite"
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "invalid_input");
        assert!(err.message.contains("locked"));

        let conn = state.db.lock().unwrap();
        let sections = list_manuscript_sections(&conn, &project_id).unwrap();
        assert_eq!(sections[0].draft_md, "Locked immutable prose.");
        assert_eq!(sections[0].status, ManuscriptSectionStatus::Locked);
    }

    #[tokio::test]
    async fn r2_11_propose_charter_patch_coerces_plain_strings_and_rejects_malformed_json() {
        let (state, _dir) = test_state();
        let project_id = {
            let conn = state.db.lock().unwrap();
            let p = research_project_upsert(
                &conn,
                ResearchProjectInput {
                    title: "Hypotheses Coercion".to_string(),
                    ..Default::default()
                },
            )
            .unwrap();
            upsert_charter(
                &conn,
                ResearchCharterUpsertInput {
                    project_id: p.id.clone(),
                    status: Some(CharterStatus::Draft),
                    ..Default::default()
                },
            )
            .unwrap();
            p.id
        };

        let reg = ToolRegistry::with_research_tools();
        let agents = AgentRegistry::builtin();
        let advisor_allowed = &agents
            .get("research-design-advisor")
            .unwrap()
            .allowed_tools;
        let ctx = project_ctx(&state, &project_id, "research-design-advisor");

        let ok_out = reg
            .dispatch_allowed(
                advisor_allowed,
                &ToolCall {
                    id: "cp_plain".to_string(),
                    name: "propose_charter_patch".to_string(),
                    arguments_json: json!({
                        "hypotheses": "H1: Sparse routing reduces prefill latency by >= 30%",
                        "subQuestions": "Q1: What is accuracy drop at 128k?"
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(ok_out.structured.unwrap()["applied"], true);

        {
            let conn = state.db.lock().unwrap();
            let c = get_charter(&conn, &project_id).unwrap().unwrap();
            assert_eq!(
                c.hypotheses,
                json!(["H1: Sparse routing reduces prefill latency by >= 30%"])
            );
            assert_eq!(
                c.sub_questions,
                vec!["Q1: What is accuracy drop at 128k?".to_string()]
            );
        }

        // Malformed JSON starting with '[' or '{' still returns invalid_input
        let err = reg
            .dispatch_allowed(
                advisor_allowed,
                &ToolCall {
                    id: "cp_bad".to_string(),
                    name: "propose_charter_patch".to_string(),
                    arguments_json: json!({
                        "hypotheses": "[unclosed json array"
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "invalid_input");
    }

    #[tokio::test]
    async fn m2_unscoped_record_claim_audit_does_not_overwrite_section_scoped_row() {
        let (state, _dir) = test_state();
        let (project_id, sec_a_id) = {
            let conn = state.db.lock().unwrap();
            let p = research_project_upsert(
                &conn,
                ResearchProjectInput {
                    title: "Unscoped Claim Isolation".to_string(),
                    ..Default::default()
                },
            )
            .unwrap();
            let sec = upsert_manuscript_section(
                &conn,
                ManuscriptSectionUpsertInput {
                    project_id: p.id.clone(),
                    ord: Some(0),
                    slug: "intro".to_string(),
                    title: "Intro".to_string(),
                    draft_md: Some("[claim:C1] Original section A claim.".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
            upsert_claim_audit(
                &conn,
                ClaimAuditUpsertInput {
                    id: None,
                    project_id: p.id.clone(),
                    section_id: Some(sec.id.clone()),
                    claim_code: "C1".to_string(),
                    claim_text: "Original section A claim.".to_string(),
                    claim_hash: None,
                    evidence_links: Some(json!(["chunk:ck_1"])),
                    audit_status: Some(ClaimAuditStatus::Supported),
                    auditor_note: Some("Section A verified".to_string()),
                    review_items: None,
                },
            )
            .unwrap();
            (p.id, sec.id)
        };

        let reg = ToolRegistry::with_research_tools();
        let agents = AgentRegistry::builtin();
        let auditor_allowed = &agents.get("claim-citation-auditor").unwrap().allowed_tools;
        let ctx = project_ctx(&state, &project_id, "claim-citation-auditor");

        // Unscoped record_claim_audit (sectionId omitted) with same claimCode="C1"
        let out = reg
            .dispatch_allowed(
                auditor_allowed,
                &ToolCall {
                    id: "u_c1".to_string(),
                    name: "record_claim_audit".to_string(),
                    arguments_json: json!({
                        "claimCode": "C1",
                        "claimText": "Unscoped global claim text.",
                        "auditStatus": "overclaimed",
                        "auditorNote": "Unscoped verdict"
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert!(!out.is_error);

        let conn = state.db.lock().unwrap();
        let sec_a_audits = list_claim_audits(&conn, &project_id, Some(&sec_a_id)).unwrap();
        assert_eq!(sec_a_audits.len(), 1);
        assert_eq!(sec_a_audits[0].section_id.as_deref(), Some(sec_a_id.as_str()));
        assert_eq!(sec_a_audits[0].claim_text, "Original section A claim.");
        assert_eq!(sec_a_audits[0].audit_status, ClaimAuditStatus::Supported);

        let all_audits = list_claim_audits(&conn, &project_id, None).unwrap();
        assert_eq!(all_audits.len(), 2);
        let unscoped = all_audits.iter().find(|a| a.section_id.is_none()).unwrap();
        assert_eq!(unscoped.claim_text, "Unscoped global claim text.");
        assert_eq!(unscoped.audit_status, ClaimAuditStatus::Overclaimed);
    }

    #[tokio::test]
    async fn verify_doi_and_s2_neighbors_caches_hit_bypass_errors_and_respect_s2_key() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use wiremock::Respond;

        let server = MockServer::start().await;
        let doi = "10.1000/r2.cache.verify";

        // Crossref returns 500 on 1st retraction check (or 2nd request), then 200.
        // Note: lookup_by_identifier_with_endpoints calls GET /crossref/{doi} (1st) and
        // check_crossref_retraction_hint calls GET /crossref/{doi} (2nd).
        struct CrossrefSeq {
            hits: AtomicUsize,
        }
        impl Respond for CrossrefSeq {
            fn respond(&self, _req: &wiremock::Request) -> ResponseTemplate {
                let n = self.hits.fetch_add(1, Ordering::SeqCst);
                if n == 1 {
                    // Fail the 1st check_crossref_retraction_hint call so it must NOT be cached
                    ResponseTemplate::new(500)
                } else {
                    ResponseTemplate::new(200).set_body_json(json!({
                        "message": {
                            "DOI": "10.1000/r2.cache.verify",
                            "title": ["Cached Verification Study"],
                            "issued": { "date-parts": [[2025]] },
                            "container-title": ["ICLR"],
                            "relation": { "is-retracted-by": [{ "id": "10.1000/retract" }] }
                        }
                    }))
                }
            }
        }

        let cr_hits = Arc::new(AtomicUsize::new(0));
        struct CountingCrossref(Arc<AtomicUsize>);
        impl Respond for CountingCrossref {
            fn respond(&self, req: &wiremock::Request) -> ResponseTemplate {
                CrossrefSeq {
                    hits: AtomicUsize::new(self.0.fetch_add(1, Ordering::SeqCst)),
                }
                .respond(req)
            }
        }

        Mock::given(method("GET"))
            .and(path(format!("/crossref/{doi}")))
            .respond_with(CountingCrossref(Arc::clone(&cr_hits)))
            .mount(&server)
            .await;

        let s2_neighbors_hits = Arc::new(AtomicUsize::new(0));
        struct S2NeighborsResponder(Arc<AtomicUsize>);
        impl Respond for S2NeighborsResponder {
            fn respond(&self, _req: &wiremock::Request) -> ResponseTemplate {
                let n = self.0.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    // First attempt fails -> must NOT be cached
                    ResponseTemplate::new(429)
                } else {
                    ResponseTemplate::new(200).set_body_json(json!({
                        "data": [{
                            "citedPaper": {
                                "paperId": "s2_ref_1",
                                "title": "Foundational Prior Work",
                                "year": 2022,
                                "citationCount": 120
                            }
                        }]
                    }))
                }
            }
        }

        Mock::given(method("GET"))
            .and(path("/s2/paper/DOI:10.1000/r2.cache.neighbors/references"))
            .respond_with(S2NeighborsResponder(Arc::clone(&s2_neighbors_hits)))
            .mount(&server)
            .await;

        let (state, _dir) = test_state();
        let endpoints = ProviderEndpoints {
            arxiv_base_url: format!("{}/arxiv", server.uri()),
            openalex_base_url: format!("{}/openalex", server.uri()),
            s2_base_url: format!("{}/s2", server.uri()),
            crossref_base_url: format!("{}/crossref", server.uri()),
            max_retry_wait_ms: 1,
        };
        let reg = ToolRegistry::with_research_tools_and_endpoints(endpoints);
        let ctx = project_ctx(&state, "proj-cache", "claim-citation-auditor");

        // 1st verify_doi_metadata: lookup succeeds (hit 0), retraction check returns 500 (hit 1, NOT cached)
        let v1 = reg
            .dispatch_allowed(
                &["verify_doi_metadata".to_string()],
                &ToolCall {
                    id: "vd1".to_string(),
                    name: "verify_doi_metadata".to_string(),
                    arguments_json: json!({ "identifier": doi }).to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        let s1 = v1.structured.unwrap();
        assert_eq!(s1["verified"], true);
        assert_eq!(s1["retractionHint"], false);
        assert_eq!(cr_hits.load(Ordering::SeqCst), 2);

        // 2nd verify_doi_metadata: lookup hits 24h cache (0 HTTP), retraction check retries (hit 2 -> 200 retracted!) and caches
        let v2 = reg
            .dispatch_allowed(
                &["verify_doi_metadata".to_string()],
                &ToolCall {
                    id: "vd2".to_string(),
                    name: "verify_doi_metadata".to_string(),
                    arguments_json: json!({ "identifier": format!("https://doi.org/{doi}") }).to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        let s2 = v2.structured.unwrap();
        assert_eq!(s2["verified"], true);
        assert_eq!(s2["retractionHint"], true);
        assert_eq!(cr_hits.load(Ordering::SeqCst), 3);

        // 3rd verify_doi_metadata with different expectedTitle: BOTH lookup AND retraction hit cache (0 HTTP calls!), mismatch still evaluated live!
        let v3 = reg
            .dispatch_allowed(
                &["verify_doi_metadata".to_string()],
                &ToolCall {
                    id: "vd3".to_string(),
                    name: "verify_doi_metadata".to_string(),
                    arguments_json: json!({
                        "identifier": doi,
                        "expectedTitle": "Completely Different Title"
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        let s3 = v3.structured.unwrap();
        assert_eq!(s3["retractionHint"], true);
        assert!(!s3["mismatches"].as_array().unwrap().is_empty());
        assert_eq!(cr_hits.load(Ordering::SeqCst), 3);

        // External S2 neighbors: 1st call returns 429 (error_note set, NOT cached)
        let n1 = reg
            .dispatch_allowed(
                &["fetch_citation_neighbors".to_string()],
                &ToolCall {
                    id: "fn1".to_string(),
                    name: "fetch_citation_neighbors".to_string(),
                    arguments_json: json!({
                        "externalId": "10.1000/r2.cache.neighbors",
                        "direction": "references",
                        "limit": 5
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert!(n1.structured.unwrap()["note"].as_str().is_some());
        assert_eq!(s2_neighbors_hits.load(Ordering::SeqCst), 1);

        // 2nd call succeeds and caches
        let n2 = reg
            .dispatch_allowed(
                &["fetch_citation_neighbors".to_string()],
                &ToolCall {
                    id: "fn2".to_string(),
                    name: "fetch_citation_neighbors".to_string(),
                    arguments_json: json!({
                        "externalId": "10.1000/r2.cache.neighbors",
                        "direction": "references",
                        "limit": 5
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        let ns2 = n2.structured.unwrap();
        assert!(ns2["note"].is_null());
        assert_eq!(ns2["references"].as_array().unwrap().len(), 1);
        assert_eq!(s2_neighbors_hits.load(Ordering::SeqCst), 2);

        // 3rd call hits cache (still 2 HTTP calls)
        let n3 = reg
            .dispatch_allowed(
                &["fetch_citation_neighbors".to_string()],
                &ToolCall {
                    id: "fn3".to_string(),
                    name: "fetch_citation_neighbors".to_string(),
                    arguments_json: json!({
                        "externalId": "doi:10.1000/r2.cache.neighbors",
                        "direction": "references",
                        "limit": 5
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(n3.structured.unwrap()["references"].as_array().unwrap().len(), 1);
        assert_eq!(s2_neighbors_hits.load(Ordering::SeqCst), 2);

        // Setting an S2 API key changes the cache key -> triggers a fresh fetch
        state
            .secrets
            .set(S2_API_KEY_SECRET_NAME, "s2-secret-key-1")
            .unwrap();
        let _ = reg
            .dispatch_allowed(
                &["fetch_citation_neighbors".to_string()],
                &ToolCall {
                    id: "fn4".to_string(),
                    name: "fetch_citation_neighbors".to_string(),
                    arguments_json: json!({
                        "externalId": "10.1000/r2.cache.neighbors",
                        "direction": "references",
                        "limit": 5
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(s2_neighbors_hits.load(Ordering::SeqCst), 3);

        // ToolRegistry::with_research_tools() caching parity
        let rt1 = ToolRegistry::with_research_tools();
        let rt2 = ToolRegistry::with_research_tools();
        assert_eq!(rt1.len(), rt2.len());
        assert_eq!(rt1.registered_names(), rt2.registered_names());
    }

    #[tokio::test]
    async fn p0_fixes_citation_neighbors_content_same_line_claims_url_encoding_dataset_freeze_and_project_idor() {
        // 1. Same-line multiple postfix & prefix [claim:C#] markers preserve each sentence distinctly
        let postfix_md = "Our router cuts latency by 34% {{fact:N001}} [claim:C1]. Peak memory stays under 2% {{fact:N002}} [claim:C2].";
        let claims = extract_explicit_claims_from_markdown(postfix_md);
        assert_eq!(claims.len(), 2);
        assert_eq!(claims[0].0, "C1");
        assert!(claims[0].1.contains("cuts latency by 34%") && !claims[0].1.contains("Peak memory"));
        assert_eq!(claims[1].0, "C2");
        assert!(claims[1].1.contains("Peak memory stays under 2%"));

        let prefix_md = "[claim:C1] First prefix claim. [claim:C2] Second prefix claim.";
        let p_claims = extract_explicit_claims_from_markdown(prefix_md);
        assert_eq!(p_claims.len(), 2);
        assert_eq!(p_claims[0].1, "First prefix claim.");
        assert_eq!(p_claims[1].1, "Second prefix claim.");

        // 2. URL identifier percent-encoding & path traversal / control char rejection
        assert!(encode_identifier_for_url_path("10.1000/../admin", true).is_err());
        assert!(encode_identifier_for_url_path("10.1000/%2e%2e/admin", true).is_err());
        assert!(encode_identifier_for_url_path("s2_id\r\nX-Inject: 1", false).is_err());
        let encoded_sici =
            encode_identifier_for_url_path("DOI:10.1002/(SICI)1097<1>?a=1#b", true).unwrap();
        assert_eq!(encoded_sici, "DOI:10.1002/%28SICI%291097%3C1%3E%3Fa%3D1%23b");

        // 3. fetch_citation_neighbors & verify_doi_metadata populate full details into ToolOutput.content
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/s2/paper/DOI:10.1000/snowball.seed/references"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [{
                    "citedPaper": {
                        "paperId": "s2_nb_1",
                        "externalIds": { "DOI": "10.1000/prior.work" },
                        "title": "FlashAttention Snowball Neighbor",
                        "authors": [{ "name": "Tri Dao" }],
                        "year": 2023,
                        "venue": "ICLR",
                        "citationCount": 512,
                        "abstract": "IO-aware exact attention algorithm."
                    }
                }]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/crossref/10.1000/full.verify"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "message": {
                    "DOI": "10.1000/full.verify",
                    "title": ["Verified Bibliographic Paper"],
                    "issued": { "date-parts": [[2024]] },
                    "container-title": ["NeurIPS"],
                    "author": [{ "given": "Alice", "family": "Smith" }],
                    "update-to": [{ "type": "retraction", "label": "Retraction notice" }]
                }
            })))
            .mount(&server)
            .await;

        let endpoints = ProviderEndpoints {
            arxiv_base_url: format!("{}/arxiv", server.uri()),
            openalex_base_url: format!("{}/openalex", server.uri()),
            s2_base_url: format!("{}/s2", server.uri()),
            crossref_base_url: format!("{}/crossref", server.uri()),
            max_retry_wait_ms: 5,
        };
        let reg = ToolRegistry::with_research_tools_and_endpoints(endpoints);
        let (state, _dir) = test_state();
        let proj_a = seed_project(&state, "Project A");
        let proj_b = seed_project(&state, "Project B");
        let paper_b = {
            let conn = state.db.lock().unwrap();
            research_paper_create(
                &conn,
                PaperCreateInput {
                    project_id: Some(proj_b.clone()),
                    title: "Secret Project B Paper".to_string(),
                    ..Default::default()
                },
            )
            .unwrap()
            .id
        };

        let ctx_a = project_ctx(&state, &proj_a, "literature-scout");
        let nb_out = reg
            .dispatch_allowed(
                &["fetch_citation_neighbors".to_string()],
                &ToolCall {
                    id: "nb1".to_string(),
                    name: "fetch_citation_neighbors".to_string(),
                    arguments_json: json!({
                        "externalId": "10.1000/snowball.seed",
                        "direction": "references"
                    })
                    .to_string(),
                },
                &ctx_a,
            )
            .await
            .unwrap();
        assert!(nb_out.content.contains("doi:10.1000/prior.work"));
        assert!(nb_out.content.contains("FlashAttention Snowball Neighbor"));
        assert!(nb_out.content.contains("Tri Dao"));
        assert!(nb_out.content.contains("ICLR"));
        assert!(nb_out.content.contains("citations=512"));

        let vd_out = reg
            .dispatch_allowed(
                &["verify_doi_metadata".to_string()],
                &ToolCall {
                    id: "vd_full".to_string(),
                    name: "verify_doi_metadata".to_string(),
                    arguments_json: json!({
                        "identifier": "10.1000/full.verify",
                        "expectedYear": 2021
                    })
                    .to_string(),
                },
                &ctx_a,
            )
            .await
            .unwrap();
        assert!(vd_out.content.contains("Alice Smith"));
        assert!(vd_out.content.contains("NeurIPS"));
        assert!(vd_out.content.contains("isRetracted=true"));
        assert!(vd_out.content.contains("retractionReason="));
        assert!(vd_out.content.contains("year_mismatch"));

        // 4. Cross-project projectId & paperId IDOR rejected with tool_access_denied
        let cross_proj_err = reg
            .dispatch_allowed(
                &["list_dataset_specs".to_string()],
                &ToolCall {
                    id: "idor1".to_string(),
                    name: "list_dataset_specs".to_string(),
                    arguments_json: json!({ "projectId": proj_b }).to_string(),
                },
                &ctx_a,
            )
            .await
            .unwrap_err();
        assert_eq!(cross_proj_err.code, "tool_access_denied");

        let cross_paper_err = reg
            .dispatch_allowed(
                &["read_paper_summary".to_string()],
                &ToolCall {
                    id: "idor2".to_string(),
                    name: "read_paper_summary".to_string(),
                    arguments_json: json!({ "paperId": paper_b }).to_string(),
                },
                &ctx_a,
            )
            .await
            .unwrap_err();
        assert_eq!(cross_paper_err.code, "tool_access_denied");

        // 5. Agent cannot set upsert_dataset_spec status='frozen' directly
        let freeze_err = reg
            .dispatch_allowed(
                &["upsert_dataset_spec".to_string()],
                &ToolCall {
                    id: "frz1".to_string(),
                    name: "upsert_dataset_spec".to_string(),
                    arguments_json: json!({
                        "name": "ImageNet-Clean",
                        "status": "frozen"
                    })
                    .to_string(),
                },
                &ctx_a,
            )
            .await
            .unwrap_err();
        assert_eq!(freeze_err.code, "tool_access_denied");
    }
}
